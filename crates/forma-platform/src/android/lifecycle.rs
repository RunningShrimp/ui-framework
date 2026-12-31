//! Android 窗口生命周期绑定状态机与安全事件桥(纯逻辑,全平台可测,`SPEC-04-AC4`)。
//!
//! 防止 `APP_CMD_TERM_WINDOW → INIT_WINDOW` 挂起恢复时复用已释放的旧 `ANativeWindow` 指针(UAF),
//! 并集中托管零 `unsafe` 的触控、按键、IME、预测性返回、安全区、Material You 环境事件与
//! AccessKit / TalkBack 语义桥接状态。

use std::collections::VecDeque;

use forma_kernel::{
    AccessKitTreeUpdate, AxRelation, ColorScheme, ContrastMode, FoldPosture, FormaError,
    LiveRegion, NodeId, RiskTier,
};
use forma_runtime::native::NativeEvent;
use forma_runtime::{AxAction, ImeEvent, WindowId};

use crate::OpaqueWindowHandle;
use crate::android::keymap::map_android_key;
use crate::common::accesskit_decode::{decode_tree_update, merge_ax_update};

/// Android 有界事件队列上限(FIFO,队满丢弃最旧)。
pub const MAX_ANDROID_EVENT_QUEUE: usize = 256;
/// Minimum accepted Android display density ratio (`SPEC-V4-05-R1`).
pub const MIN_ANDROID_DPR: f32 = 0.5;
/// Maximum accepted Android display density ratio (`SPEC-V4-05-R1`).
pub const MAX_ANDROID_DPR: f32 = 8.0;

/// Clamp a valid positive Android DPR into `[MIN_ANDROID_DPR, MAX_ANDROID_DPR]`; map invalid values to `1.0`.
#[must_use]
pub fn sanitize_display_density(dpr: f32) -> f32 {
    if dpr.is_finite() && dpr > 0.0 {
        dpr.clamp(MIN_ANDROID_DPR, MAX_ANDROID_DPR)
    } else {
        1.0
    }
}

/// Coalesce a batch of Android environment events into one idempotent [`forma_runtime::ThemeProvider::update`] call.
///
/// `DynamicAccentChanged` is handled separately by the host and ignored by this theme-only helper.
pub fn apply_android_environment_events(
    provider: &mut forma_runtime::ThemeProvider,
    events: &[AndroidEnvironmentEvent],
) -> bool {
    let mut next = provider.appearance();
    for event in events {
        match *event {
            AndroidEnvironmentEvent::ColorSchemeChanged(scheme) => next.scheme = scheme,
            AndroidEnvironmentEvent::ContrastModeChanged(contrast) => next.contrast = contrast,
            AndroidEnvironmentEvent::ReducedMotionChanged(reduced) => next.reduced_motion = reduced,
            AndroidEnvironmentEvent::DynamicAccentChanged(_) => {}
        }
    }
    provider.update(next)
}

/// Android 系统栏、刘海与输入法安全区插值(逻辑 dp,拒绝负数与非有限值)。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AndroidSafeInsets {
    /// 顶部插值(状态栏 / 刘海,dp)。
    pub top: f32,
    /// 右侧插值(横屏系统栏 / 刘海,dp)。
    pub right: f32,
    /// 底部插值(导航栏 / IME,dp)。
    pub bottom: f32,
    /// 左侧插值(横屏系统栏 / 刘海,dp)。
    pub left: f32,
}

impl AndroidSafeInsets {
    /// 构造并校验安全区插值;任一分量非有限或为负时返回 `None`。
    #[must_use]
    pub fn new(top: f32, right: f32, bottom: f32, left: f32) -> Option<Self> {
        if [top, right, bottom, left]
            .iter()
            .all(|v| v.is_finite() && *v >= 0.0)
        {
            Some(Self {
                top,
                right,
                bottom,
                left,
            })
        } else {
            None
        }
    }
}

/// Android 环境偏好与 Material You 动态取色事件(有界 FIFO,上限 256)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AndroidEnvironmentEvent {
    /// 深浅配色方案变化。
    ColorSchemeChanged(ColorScheme),
    /// 高对比度 / 强制色模式变化。
    ContrastModeChanged(ContrastMode),
    /// 减少动效偏好变化。
    ReducedMotionChanged(bool),
    /// Material You 动态强调色变化(RGBA8)。
    DynamicAccentChanged([u8; 4]),
}

/// 供 Android TalkBack `AccessibilityNodeProvider` 消费的无障碍节点快照。
#[derive(Clone, Debug, PartialEq)]
pub struct AndroidAxElement {
    /// 节点 ID(`index << 32 | generation`)。
    pub id: u64,
    /// 角色编码(`forma_kernel::Role as u8`)。
    pub role: u8,
    /// 无障碍名称(UTF-8)。
    pub name: String,
    /// 状态位(`forma_kernel::AxStates::bits`)。
    pub states: u16,
    /// 动作意图编码(`forma_kernel::ActionIntent as u8`)。
    pub intent: u8,
    /// 可选逻辑矩形 `[x, y, width, height]`。
    pub rect: Option<[f32; 4]>,
    /// 实时播报策略(`SPEC-V4-06-R4`)。
    pub live_region: LiveRegion,
    /// 出向语义关系(`(AxRelation, target_packed_id)`)。
    pub relations: Vec<(AxRelation, u64)>,
    /// 节点 Agent 工具动作元数据(`(name, description, risk)`)。
    pub agent_actions: Vec<(String, String, RiskTier)>,
}

fn push_bounded<T>(queue: &mut VecDeque<T>, item: T) {
    while queue.len() >= MAX_ANDROID_EVENT_QUEUE {
        let _ = queue.pop_front();
    }
    queue.push_back(item);
}

/// Maximum UTF-16 code units buffered inside [`AndroidEditorBuffer`].
pub const MAX_ANDROID_EDITOR_UTF16_UNITS: usize = 65_536;

/// Host/JNI bridge for Android `ClipboardManager` and `View.startDragAndDrop` (`SPEC-V5-05-R3`).
pub trait AndroidClipboardBridge: Send + Sync {
    /// Read current clipboard payload from Android `ClipboardManager`.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if bridge/focus/permission unavailable, or
    /// [`FormaError::InvalidOperation`] on malformed payloads.
    fn read_clipboard(&self) -> Result<forma_kernel::ClipboardPayload, FormaError>;

    /// Write validated clipboard payload to Android `ClipboardManager`.
    ///
    /// # Errors
    /// Returns [`FormaError`] if the JNI host rejects or fails to enqueue the write.
    fn write_clipboard(&self, payload: &forma_kernel::ClipboardPayload) -> Result<(), FormaError>;

    /// Initiate OS drag-and-drop (`View.startDragAndDrop`, API 24+).
    ///
    /// # Errors
    /// Returns [`FormaError`] if unsupported, payload invalid, or enqueue fails.
    fn start_drag_drop(&self, payload: &forma_kernel::ClipboardPayload) -> Result<(), FormaError>;
}

/// Empty-buffer-safe UTF-16 editor state mirroring `FormaInputConnection.java`.
///
/// Uses `i128` intermediate math for Android's relative `newCursorPosition` rule
/// (`> 0`: `end + pos - 1`; `<= 0`: `start + pos`) and snaps split UTF-16 surrogate pairs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AndroidEditorBuffer {
    text: String,
    sel_start: usize,
    sel_end: usize,
    composing: Option<(usize, usize)>,
}

impl AndroidEditorBuffer {
    /// Construct an empty editor buffer with caret at offset `0`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            text: String::new(),
            sel_start: 0,
            sel_end: 0,
            composing: None,
        }
    }

    /// Current UTF-8 text snapshot.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Current `(sel_start, sel_end)` UTF-16 range.
    #[must_use]
    pub const fn selection_utf16(&self) -> (usize, usize) {
        (self.sel_start, self.sel_end)
    }

    /// Current active `(comp_start, comp_end)` UTF-16 composing region, if any.
    #[must_use]
    pub const fn composing_utf16(&self) -> Option<(usize, usize)> {
        self.composing
    }

    /// Replace full text (e.g., on snapshot restore) and collapse caret to the end.
    pub fn replace_all(&mut self, value: &str) {
        let truncated = truncate_utf16(&self.text_filter(value), MAX_ANDROID_EDITOR_UTF16_UNITS);
        let len = utf16_len(&truncated);
        self.text = truncated;
        self.sel_start = len;
        self.sel_end = len;
        self.composing = None;
    }

    fn text_filter(&self, value: &str) -> String {
        let _ = self;
        value.chars().filter(|c| !c.is_control()).collect()
    }

    /// Clamp and order `(start, end)` into valid UTF-16 scalar boundaries without underflow.
    #[must_use]
    pub fn clamp_utf16_range(text: &str, start: i32, end: i32) -> (usize, usize) {
        let len = utf16_len(text) as i64;
        let a = i64::from(start).clamp(0, len) as usize;
        let b = i64::from(end).clamp(0, len) as usize;
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        (snap_utf16_backward(text, lo), snap_utf16_forward(text, hi))
    }

    /// Set the active UTF-16 selection range (clamped and surrogate-safe).
    pub fn set_selection(&mut self, start: i32, end: i32) {
        let (lo, hi) = Self::clamp_utf16_range(&self.text, start, end);
        self.sel_start = lo;
        self.sel_end = hi;
    }

    /// Mark an active UTF-16 composing region; empty or invalid ranges clear composing state.
    pub fn set_composing_region(&mut self, start: i32, end: i32) {
        let (lo, hi) = Self::clamp_utf16_range(&self.text, start, end);
        self.composing = (lo < hi).then_some((lo, hi));
    }

    /// Replace the active composing region (or selection) and apply Android's `newCursorPosition`.
    pub fn commit_text(&mut self, incoming: &str, new_cursor_pos: i32) {
        let (rep_lo, rep_hi) = self.composing.unwrap_or((self.sel_start, self.sel_end));
        let filtered = self.text_filter(incoming);
        let (ins_start, ins_end) = self.replace_utf16_range_inner(rep_lo, rep_hi, &filtered);
        self.composing = None;
        let target = android_new_cursor_pos(ins_start, ins_end, new_cursor_pos, &self.text);
        self.sel_start = target;
        self.sel_end = target;
    }

    /// Update the active composing text (or selection) and apply Android's `newCursorPosition`.
    pub fn set_composing_text(&mut self, incoming: &str, new_cursor_pos: i32) {
        let (rep_lo, rep_hi) = self.composing.unwrap_or((self.sel_start, self.sel_end));
        let filtered = self.text_filter(incoming);
        let (ins_start, ins_end) = self.replace_utf16_range_inner(rep_lo, rep_hi, &filtered);
        self.composing = (ins_start < ins_end).then_some((ins_start, ins_end));
        let target = android_new_cursor_pos(ins_start, ins_end, new_cursor_pos, &self.text);
        self.sel_start = target;
        self.sel_end = target;
    }

    /// Finish composing once, returning the committed composing substring (if non-empty).
    pub fn finish_composing_text(&mut self) -> Option<String> {
        let (lo, hi) = self.composing.take()?;
        if lo >= hi {
            return None;
        }
        let s = utf16_slice(&self.text, lo, hi);
        if s.is_empty() {
            None
        } else {
            self.sel_start = hi;
            self.sel_end = hi;
            Some(s)
        }
    }

    /// Cancel active composing text, removing the uncommitted preedit range.
    pub fn cancel_composing_text(&mut self) {
        if let Some((lo, hi)) = self.composing.take() {
            let _ = self.replace_utf16_range_inner(lo, hi, "");
            self.sel_start = lo.min(utf16_len(&self.text));
            self.sel_end = self.sel_start;
        }
    }

    /// Delete up to `before`/`after` UTF-16 code units around the selection, surrogate-safely.
    /// Returns the actual `(deleted_before, deleted_after)` UTF-16 unit counts.
    pub fn delete_surrounding_utf16(&mut self, before: i32, after: i32) -> (usize, usize) {
        let len = utf16_len(&self.text);
        if len == 0 {
            return (0, 0);
        }
        let before_req = i64::from(before).max(0) as usize;
        let after_req = i64::from(after).max(0) as usize;

        let raw_del_start = self.sel_start.saturating_sub(before_req);
        let del_start = snap_utf16_backward(&self.text, raw_del_start);
        let deleted_before = self.sel_start.saturating_sub(del_start);

        let raw_del_end = self.sel_end.saturating_add(after_req).min(len);
        let del_end = snap_utf16_forward(&self.text, raw_del_end);
        let deleted_after = del_end.saturating_sub(self.sel_end);

        if deleted_before == 0 && deleted_after == 0 {
            return (0, 0);
        }
        let sel_mid = utf16_slice(&self.text, self.sel_start, self.sel_end);
        let prefix = utf16_slice(&self.text, 0, del_start);
        let suffix = utf16_slice(&self.text, del_end, len);
        let sel_mid_len = utf16_len(&sel_mid);
        self.text = format!("{prefix}{sel_mid}{suffix}");
        self.sel_start = del_start;
        self.sel_end = del_start.saturating_add(sel_mid_len);
        self.composing = None;
        (deleted_before, deleted_after)
    }

    /// Return up to `n` UTF-16 units before the selection start (empty for `n <= 0`).
    #[must_use]
    pub fn text_before_cursor(&self, n: i32) -> String {
        if n <= 0 || self.text.is_empty() || self.sel_start == 0 {
            return String::new();
        }
        let req = i64::from(n) as usize;
        let lo = snap_utf16_backward(&self.text, self.sel_start.saturating_sub(req));
        utf16_slice(&self.text, lo, self.sel_start)
    }

    /// Return up to `n` UTF-16 units after the selection end (empty for `n <= 0`).
    #[must_use]
    pub fn text_after_cursor(&self, n: i32) -> String {
        let len = utf16_len(&self.text);
        if n <= 0 || len == 0 || self.sel_end >= len {
            return String::new();
        }
        let req = i64::from(n) as usize;
        let hi = snap_utf16_forward(&self.text, self.sel_end.saturating_add(req).min(len));
        utf16_slice(&self.text, self.sel_end, hi)
    }

    /// Delete active selection or one grapheme/codepoint before the caret (for `KEYCODE_DEL`).
    pub fn delete_backward(&mut self) -> bool {
        if self.sel_start < self.sel_end {
            let (lo, _) = self.replace_utf16_range_inner(self.sel_start, self.sel_end, "");
            self.sel_start = lo;
            self.sel_end = lo;
            self.composing = None;
            return true;
        }
        if self.sel_start == 0 || self.text.is_empty() {
            return false;
        }
        let before = utf16_slice(&self.text, 0, self.sel_start);
        let Some(last) = before.chars().next_back() else {
            return false;
        };
        let step = last.len_utf16();
        let (lo, _) =
            self.replace_utf16_range_inner(self.sel_start.saturating_sub(step), self.sel_start, "");
        self.sel_start = lo;
        self.sel_end = lo;
        self.composing = None;
        true
    }

    fn replace_utf16_range_inner(&mut self, lo: usize, hi: usize, insert: &str) -> (usize, usize) {
        let total = utf16_len(&self.text);
        let start = snap_utf16_backward(&self.text, lo.min(total));
        let end = snap_utf16_forward(&self.text, hi.max(start).min(total));
        let existing_kept = total.saturating_sub(end.saturating_sub(start));
        let room = MAX_ANDROID_EDITOR_UTF16_UNITS.saturating_sub(existing_kept);
        let bounded = truncate_utf16(insert, room);
        let ins_len = utf16_len(&bounded);
        let prefix = utf16_slice(&self.text, 0, start);
        let suffix = utf16_slice(&self.text, end, total);
        self.text = format!("{prefix}{bounded}{suffix}");
        (start, start.saturating_add(ins_len))
    }
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn utf16_to_byte(s: &str, target_utf16: usize, snap_forward: bool) -> usize {
    let mut u16_pos = 0usize;
    for (byte_idx, ch) in s.char_indices() {
        if u16_pos == target_utf16 {
            return byte_idx;
        }
        let next = u16_pos.saturating_add(ch.len_utf16());
        if target_utf16 < next {
            return if snap_forward {
                byte_idx.saturating_add(ch.len_utf8())
            } else {
                byte_idx
            };
        }
        u16_pos = next;
    }
    s.len()
}

fn snap_utf16_backward(s: &str, offset: usize) -> usize {
    let byte = utf16_to_byte(s, offset, false);
    utf16_len(&s[..byte])
}

fn snap_utf16_forward(s: &str, offset: usize) -> usize {
    let byte = utf16_to_byte(s, offset, true);
    utf16_len(&s[..byte])
}

fn utf16_slice(s: &str, lo: usize, hi: usize) -> String {
    let start = utf16_to_byte(s, lo, false);
    let end = utf16_to_byte(s, hi.max(lo), true);
    s[start..end].to_owned()
}

fn truncate_utf16(s: &str, max_units: usize) -> String {
    let mut used = 0usize;
    let mut end_byte = 0usize;
    for (byte_idx, ch) in s.char_indices() {
        let len = ch.len_utf16();
        if used.saturating_add(len) > max_units {
            break;
        }
        used = used.saturating_add(len);
        end_byte = byte_idx.saturating_add(ch.len_utf8());
    }
    s[..end_byte].to_owned()
}

fn android_new_cursor_pos(
    ins_start: usize,
    ins_end: usize,
    new_cursor_pos: i32,
    text: &str,
) -> usize {
    let raw: i128 = if new_cursor_pos > 0 {
        (ins_end as i128) + i128::from(new_cursor_pos) - 1
    } else {
        (ins_start as i128) + i128::from(new_cursor_pos)
    };
    let clamped = raw.clamp(0, utf16_len(text) as i128) as usize;
    snap_utf16_backward(text, clamped)
}

/// Android JNI-ready 零 `unsafe` 状态桥(由 `AndroidSurface` 内嵌并供宿主单测直接覆盖)。
#[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
#[derive(Debug, Default)]
pub(crate) struct AndroidBridgeState {
    ime_events: VecDeque<ImeEvent>,
    back_invoked_count: u32,
    safe_area: AndroidSafeInsets,
    fold_posture: FoldPosture,
    env_events: VecDeque<AndroidEnvironmentEvent>,
    ax_elements: Vec<AndroidAxElement>,
    ax_focus: Option<u64>,
    semantic_actions: VecDeque<(u64, AxAction)>,
    clipboard_bridge: crate::common::stub::BridgeSlot<dyn AndroidClipboardBridge>,
}

#[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
impl AndroidBridgeState {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 翻译触控事件(`0=down, 1=move, 2=up, 3=cancel→released`),非有限坐标或未知 kind 返回 `None`。
    pub(crate) fn translate_touch(id: WindowId, kind: u8, x: f32, y: f32) -> Option<NativeEvent> {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        match kind {
            0 => Some(NativeEvent::PointerPressed { id, x, y }),
            1 => Some(NativeEvent::PointerMoved { id, x, y }),
            2 | 3 => Some(NativeEvent::PointerReleased { id, x, y }),
            _ => None,
        }
    }

    /// 翻译按键事件(复用 `map_android_key`;未知键码返回 `None`)。
    pub(crate) fn translate_key(
        id: WindowId,
        keycode: i32,
        shift: bool,
        pressed: bool,
    ) -> Option<NativeEvent> {
        let key = map_android_key(keycode)?;
        Some(if pressed {
            NativeEvent::KeyPressed { id, key, shift }
        } else {
            NativeEvent::KeyReleased { id, key, shift }
        })
    }

    pub(crate) fn push_text_input(&mut self, text: impl Into<String>) {
        push_bounded(&mut self.ime_events, ImeEvent::Commit(text.into()));
    }

    pub(crate) fn push_composition_began(&mut self) {
        push_bounded(&mut self.ime_events, ImeEvent::Begin);
    }

    pub(crate) fn push_composition_updated(&mut self, text: impl Into<String>) {
        push_bounded(&mut self.ime_events, ImeEvent::Preedit(text.into()));
    }

    pub(crate) fn push_composition_ended(&mut self, text: impl Into<String>) {
        push_bounded(&mut self.ime_events, ImeEvent::Commit(text.into()));
    }

    pub(crate) fn push_composition_cancelled(&mut self) {
        push_bounded(&mut self.ime_events, ImeEvent::Cancel);
    }

    pub(crate) fn take_ime_events(&mut self) -> Vec<ImeEvent> {
        self.ime_events.drain(..).collect()
    }

    pub(crate) fn push_back_invoked(&mut self) {
        self.back_invoked_count = self.back_invoked_count.saturating_add(1);
    }

    pub(crate) fn take_back_invoked_count(&mut self) -> u32 {
        core::mem::take(&mut self.back_invoked_count)
    }

    pub(crate) fn set_safe_area(&mut self, insets: AndroidSafeInsets) {
        if let Some(valid) =
            AndroidSafeInsets::new(insets.top, insets.right, insets.bottom, insets.left)
        {
            self.safe_area = valid;
        }
    }

    pub(crate) const fn safe_area(&self) -> AndroidSafeInsets {
        self.safe_area
    }

    pub(crate) fn set_fold_posture(&mut self, posture: FoldPosture) -> Result<(), FormaError> {
        posture.validate()?;
        self.fold_posture = posture.canonicalized();
        Ok(())
    }

    pub(crate) const fn fold_posture(&self) -> FoldPosture {
        self.fold_posture
    }

    pub(crate) fn push_environment_event(&mut self, event: AndroidEnvironmentEvent) {
        push_bounded(&mut self.env_events, event);
    }

    pub(crate) fn take_environment_events(&mut self) -> Vec<AndroidEnvironmentEvent> {
        self.env_events.drain(..).collect()
    }

    pub(crate) fn apply_accesskit(&mut self, update: &AccessKitTreeUpdate) {
        if let Some(decoded) = decode_tree_update(&update.serialized) {
            merge_ax_update(
                &mut self.ax_elements,
                &mut self.ax_focus,
                &decoded,
                |n| AndroidAxElement {
                    id: n.id,
                    role: n.role,
                    name: n.name.clone(),
                    states: n.states,
                    intent: n.intent,
                    rect: n.rect,
                    live_region: n.live_region,
                    relations: n.relations_tuples(),
                    agent_actions: n.agent_action_tuples(),
                },
                |el| el.id,
            );
        }
    }

    pub(crate) fn accessibility_elements(&self) -> Vec<AndroidAxElement> {
        self.ax_elements.clone()
    }

    pub(crate) const fn accessibility_focus(&self) -> Option<u64> {
        self.ax_focus
    }

    pub(crate) fn push_semantic_action(&mut self, node_id: u64, action: AxAction) {
        push_bounded(&mut self.semantic_actions, (node_id, action));
    }

    pub(crate) fn take_semantic_actions(&mut self) -> Vec<(NodeId, AxAction)> {
        let live: Vec<u64> = self.ax_elements.iter().map(|e| e.id).collect();
        self.semantic_actions
            .drain(..)
            .filter_map(|(node_id, action)| {
                crate::resolve_a11y_reverse_action(node_id, &live, action)
            })
            .collect()
    }

    pub(crate) fn set_clipboard_bridge(
        &mut self,
        bridge: Option<std::sync::Arc<dyn AndroidClipboardBridge>>,
    ) {
        self.clipboard_bridge.set(bridge);
    }

    pub(crate) fn read_clipboard_payload(
        &self,
    ) -> Result<forma_kernel::ClipboardPayload, FormaError> {
        let Some(bridge) = self.clipboard_bridge.as_deref() else {
            return Err(forma_runtime::capability_denied(
                "clipboard",
                "Android ClipboardManager bridge not attached",
            ));
        };
        let payload = bridge.read_clipboard()?;
        crate::common::drag_drop::validate_platform_clipboard_payload(&payload)?;
        Ok(payload)
    }

    pub(crate) fn write_clipboard_payload(
        &self,
        payload: &forma_kernel::ClipboardPayload,
    ) -> Result<(), FormaError> {
        crate::common::drag_drop::validate_platform_clipboard_payload(payload)?;
        let Some(bridge) = self.clipboard_bridge.as_deref() else {
            return Err(forma_runtime::capability_denied(
                "clipboard",
                "Android ClipboardManager bridge not attached",
            ));
        };
        bridge.write_clipboard(payload)
    }

    pub(crate) fn start_drag_drop(
        &self,
        payload: &forma_kernel::ClipboardPayload,
    ) -> Result<(), FormaError> {
        crate::common::drag_drop::validate_platform_clipboard_payload(payload)?;
        let Some(bridge) = self.clipboard_bridge.as_deref() else {
            return Err(forma_runtime::capability_denied(
                "drag_drop",
                "Android startDragAndDrop bridge not attached",
            ));
        };
        bridge.start_drag_drop(payload)
    }
}

/// Android 宿主窗口绑定动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LifecycleAction {
    /// 无需变更当前绑定状态。
    None,
    /// 旧窗口已销毁,必须立即丢弃当前 `HostState` / `AndroidSurface`。
    DropWindow,
    /// 新窗口已就绪,必须用新句柄重新绑定并启动渲染。
    BindWindow(OpaqueWindowHandle),
}

/// 窗口绑定生命周期状态。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowLifecycleState {
    active_window: Option<OpaqueWindowHandle>,
    destroy_requested: bool,
}

impl WindowLifecycleState {
    /// 构造初始等待窗口状态。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            active_window: None,
            destroy_requested: false,
        }
    }

    /// 当前绑定的安全窗口句柄(若有)。
    #[must_use]
    pub const fn active_window(&self) -> Option<OpaqueWindowHandle> {
        self.active_window
    }

    /// 是否收到销毁退出请求。
    #[must_use]
    pub const fn destroy_requested(&self) -> bool {
        self.destroy_requested
    }

    /// 处理 `APP_CMD_INIT_WINDOW`。
    pub fn on_init_window(&mut self, handle: Option<OpaqueWindowHandle>) -> LifecycleAction {
        match handle {
            Some(next) if self.active_window != Some(next) => {
                self.active_window = Some(next);
                LifecycleAction::BindWindow(next)
            }
            _ => LifecycleAction::None,
        }
    }

    /// 处理 `APP_CMD_TERM_WINDOW`:立即清空旧窗口句柄并返回 `DropWindow`。
    pub fn on_term_window(&mut self) -> LifecycleAction {
        if self.active_window.take().is_some() {
            LifecycleAction::DropWindow
        } else {
            LifecycleAction::None
        }
    }

    /// 处理 `APP_CMD_DESTROY`。
    pub fn on_destroy(&mut self) -> LifecycleAction {
        self.destroy_requested = true;
        if self.active_window.take().is_some() {
            LifecycleAction::DropWindow
        } else {
            LifecycleAction::None
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn android_resume_lifecycle_rebinds_window_without_stale_ptr() {
        let mut lc = WindowLifecycleState::new();
        let w1 = OpaqueWindowHandle::from_raw_addr(0x1111_0000).unwrap();
        let w2 = OpaqueWindowHandle::from_raw_addr(0x2222_0000).unwrap();

        // 首次 INIT_WINDOW 绑定 w1。
        assert_eq!(lc.on_init_window(Some(w1)), LifecycleAction::BindWindow(w1));
        assert_eq!(lc.active_window(), Some(w1));

        // 重复 INIT_WINDOW(相同句柄)不触发无谓重建。
        assert_eq!(lc.on_init_window(Some(w1)), LifecycleAction::None);

        // 挂起 TERM_WINDOW 立即清除旧句柄。
        assert_eq!(lc.on_term_window(), LifecycleAction::DropWindow);
        assert_eq!(lc.active_window(), None);

        // 再次 TERM_WINDOW 幂等。
        assert_eq!(lc.on_term_window(), LifecycleAction::None);

        // 恢复 INIT_WINDOW(新句柄 w2)干净重绑,不保留 w1。
        assert_eq!(lc.on_init_window(Some(w2)), LifecycleAction::BindWindow(w2));
        assert_eq!(lc.active_window(), Some(w2));
        assert_ne!(lc.active_window(), Some(w1));

        // DESTROY 置位退出并清理窗口。
        assert_eq!(lc.on_destroy(), LifecycleAction::DropWindow);
        assert!(lc.destroy_requested());
        assert_eq!(lc.active_window(), None);
    }

    #[test]
    fn android_touch_translation_validates_kind_and_finite_coords() {
        let id = WindowId(7);
        assert_eq!(
            AndroidBridgeState::translate_touch(id, 0, 10.0, 20.0),
            Some(NativeEvent::PointerPressed {
                id,
                x: 10.0,
                y: 20.0
            })
        );
        assert_eq!(
            AndroidBridgeState::translate_touch(id, 1, 12.0, 24.0),
            Some(NativeEvent::PointerMoved {
                id,
                x: 12.0,
                y: 24.0
            })
        );
        assert_eq!(
            AndroidBridgeState::translate_touch(id, 2, 15.0, 25.0),
            Some(NativeEvent::PointerReleased {
                id,
                x: 15.0,
                y: 25.0
            })
        );
        assert_eq!(
            AndroidBridgeState::translate_touch(id, 3, 15.0, 25.0),
            Some(NativeEvent::PointerReleased {
                id,
                x: 15.0,
                y: 25.0
            })
        );
        assert_eq!(AndroidBridgeState::translate_touch(id, 4, 1.0, 2.0), None);
        assert_eq!(
            AndroidBridgeState::translate_touch(id, 0, f32::NAN, 2.0),
            None
        );
        assert_eq!(
            AndroidBridgeState::translate_touch(id, 1, 1.0, f32::INFINITY),
            None
        );
        assert_eq!(
            AndroidBridgeState::translate_touch(id, 2, f32::NEG_INFINITY, 2.0),
            None
        );
    }

    #[test]
    fn android_key_translation_handles_press_release_and_unknown() {
        use crate::android::keymap::AKEYCODE_ENTER;
        use forma_runtime::native::NativeKey;

        let id = WindowId(3);
        assert_eq!(
            AndroidBridgeState::translate_key(id, AKEYCODE_ENTER, true, true),
            Some(NativeEvent::KeyPressed {
                id,
                key: NativeKey::Enter,
                shift: true
            })
        );
        assert_eq!(
            AndroidBridgeState::translate_key(id, AKEYCODE_ENTER, false, false),
            Some(NativeEvent::KeyReleased {
                id,
                key: NativeKey::Enter,
                shift: false
            })
        );
        assert_eq!(
            AndroidBridgeState::translate_key(id, 9999, false, true),
            None
        );
    }

    #[test]
    fn android_ime_sequence_and_bounded_queue() {
        let mut bridge = AndroidBridgeState::new();
        bridge.push_composition_began();
        bridge.push_composition_updated("ni");
        bridge.push_composition_ended("你");
        bridge.push_text_input("好");
        bridge.push_composition_cancelled();
        assert_eq!(
            bridge.take_ime_events(),
            vec![
                ImeEvent::Begin,
                ImeEvent::Preedit("ni".to_owned()),
                ImeEvent::Commit("你".to_owned()),
                ImeEvent::Commit("好".to_owned()),
                ImeEvent::Cancel,
            ]
        );
        assert!(bridge.take_ime_events().is_empty());

        for i in 0..(MAX_ANDROID_EVENT_QUEUE + 10) {
            bridge.push_text_input(format!("m{i}"));
        }
        let drained = bridge.take_ime_events();
        assert_eq!(drained.len(), MAX_ANDROID_EVENT_QUEUE);
        assert_eq!(drained.first(), Some(&ImeEvent::Commit("m10".to_owned())));
        assert_eq!(
            drained.last(),
            Some(&ImeEvent::Commit(format!(
                "m{}",
                MAX_ANDROID_EVENT_QUEUE + 9
            )))
        );
    }

    #[test]
    fn android_predictive_back_saturates_and_resets_on_take() {
        let mut bridge = AndroidBridgeState::new();
        assert_eq!(bridge.take_back_invoked_count(), 0);
        bridge.push_back_invoked();
        bridge.push_back_invoked();
        assert_eq!(bridge.take_back_invoked_count(), 2);
        assert_eq!(bridge.take_back_invoked_count(), 0);

        bridge.back_invoked_count = u32::MAX;
        bridge.push_back_invoked();
        assert_eq!(bridge.take_back_invoked_count(), u32::MAX);
    }

    #[test]
    fn android_safe_area_rejects_negative_and_non_finite_insets() {
        let mut bridge = AndroidBridgeState::new();
        assert_eq!(bridge.safe_area(), AndroidSafeInsets::default());
        assert_eq!(AndroidSafeInsets::new(-1.0, 0.0, 0.0, 0.0), None);
        assert_eq!(AndroidSafeInsets::new(0.0, f32::NAN, 0.0, 0.0), None);
        assert_eq!(AndroidSafeInsets::new(0.0, 0.0, f32::INFINITY, 0.0), None);
        assert_eq!(
            AndroidSafeInsets::new(0.0, 0.0, 0.0, f32::NEG_INFINITY),
            None
        );

        let valid = AndroidSafeInsets::new(48.0, 0.0, 24.0, 0.0).unwrap();
        bridge.set_safe_area(valid);
        assert_eq!(bridge.safe_area(), valid);

        // Struct-literal invalid values must not overwrite the previous valid insets.
        bridge.set_safe_area(AndroidSafeInsets {
            top: -5.0,
            right: 0.0,
            bottom: 10.0,
            left: 0.0,
        });
        bridge.set_safe_area(AndroidSafeInsets {
            top: 0.0,
            right: f32::NAN,
            bottom: 10.0,
            left: 0.0,
        });
        assert_eq!(bridge.safe_area(), valid);
    }

    #[test]
    fn android_fold_posture_validates_and_canonicalizes_zero_hinge() {
        let mut bridge = AndroidBridgeState::new();
        assert_eq!(bridge.fold_posture(), FoldPosture::default());

        let zero_hinge = FoldPosture {
            is_foldable: true,
            state: forma_kernel::FoldState::HalfOpened,
            hinge_rect: Some(forma_kernel::Rect {
                x: 390.0,
                y: 0.0,
                width: 0.0,
                height: 800.0,
            }),
        };
        bridge.set_fold_posture(zero_hinge).unwrap();
        assert_eq!(bridge.fold_posture().hinge_rect, None);

        let bad = FoldPosture {
            is_foldable: true,
            state: forma_kernel::FoldState::HalfOpened,
            hinge_rect: Some(forma_kernel::Rect {
                x: 390.0,
                y: 0.0,
                width: -2.0,
                height: 800.0,
            }),
        };
        assert!(bridge.set_fold_posture(bad).is_err());
        assert_eq!(
            bridge.fold_posture().state,
            forma_kernel::FoldState::HalfOpened
        );
        assert_eq!(bridge.fold_posture().hinge_rect, None);
    }

    #[test]
    fn android_environment_queue_supports_material_you_and_caps_at_256() {
        let mut bridge = AndroidBridgeState::new();
        bridge.push_environment_event(AndroidEnvironmentEvent::ColorSchemeChanged(
            ColorScheme::Dark,
        ));
        bridge.push_environment_event(AndroidEnvironmentEvent::ContrastModeChanged(
            ContrastMode::High,
        ));
        bridge.push_environment_event(AndroidEnvironmentEvent::ReducedMotionChanged(true));
        bridge.push_environment_event(AndroidEnvironmentEvent::DynamicAccentChanged([
            0x67, 0x50, 0xA4, 0xFF,
        ]));
        assert_eq!(
            bridge.take_environment_events(),
            vec![
                AndroidEnvironmentEvent::ColorSchemeChanged(ColorScheme::Dark),
                AndroidEnvironmentEvent::ContrastModeChanged(ContrastMode::High),
                AndroidEnvironmentEvent::ReducedMotionChanged(true),
                AndroidEnvironmentEvent::DynamicAccentChanged([0x67, 0x50, 0xA4, 0xFF]),
            ]
        );

        for i in 0..(MAX_ANDROID_EVENT_QUEUE + 5) {
            bridge.push_environment_event(AndroidEnvironmentEvent::DynamicAccentChanged([
                (i & 0xFF) as u8,
                ((i >> 8) & 0xFF) as u8,
                0,
                0xFF,
            ]));
        }
        let drained = bridge.take_environment_events();
        assert_eq!(drained.len(), MAX_ANDROID_EVENT_QUEUE);
        assert_eq!(
            drained.first(),
            Some(&AndroidEnvironmentEvent::DynamicAccentChanged([
                5, 0, 0, 0xFF
            ]))
        );
        assert_eq!(
            drained.last(),
            Some(&AndroidEnvironmentEvent::DynamicAccentChanged([
                4, 1, 0, 0xFF
            ]))
        );
    }

    #[test]
    fn android_accesskit_decode_focus_removal_and_bounded_actions() {
        use forma_kernel::{AccessibilityTree, Rect, Role};

        let mut tree = AccessibilityTree::default();
        let n1 = NodeId {
            index: 1,
            generation: 2,
        };
        let n2 = NodeId {
            index: 2,
            generation: 3,
        };
        tree.register(n1, Role::Button, "Save").unwrap();
        tree.register(n2, Role::Switch, "Dark").unwrap();
        tree.update_rect(
            n1,
            Rect {
                x: 4.0,
                y: 8.0,
                width: 100.0,
                height: 44.0,
            },
        )
        .unwrap();
        tree.set_live_region(n1, Some(LiveRegion::Assertive));
        tree.set_relation(n1, AxRelation::LabelledBy, Some(n2))
            .unwrap();
        tree.set_agent_actions(
            n1,
            vec![forma_kernel::AxAgentAction {
                name: String::from("tap"),
                description: String::from("Activate"),
                risk: RiskTier::ReversibleMutation,
            }],
        );
        let _ = tree.set_focus(Some(n1));
        let update = tree.take_tree_update().unwrap();
        let packed_n1 = (u64::from(n1.index) << 32) | u64::from(n1.generation);
        let packed_n2 = (u64::from(n2.index) << 32) | u64::from(n2.generation);

        let mut bridge = AndroidBridgeState::new();
        bridge.apply_accesskit(&AccessKitTreeUpdate {
            serialized: forma_runtime::encode_tree_update(&update, &tree),
        });
        assert_eq!(bridge.accessibility_elements().len(), 2);
        assert_eq!(bridge.accessibility_focus(), Some(packed_n1));
        let el1 = bridge
            .accessibility_elements()
            .into_iter()
            .find(|e| e.id == packed_n1)
            .unwrap();
        assert_eq!(el1.live_region, LiveRegion::Assertive);
        assert_eq!(el1.relations, vec![(AxRelation::LabelledBy, packed_n2)]);
        assert_eq!(el1.agent_actions.len(), 1);

        // Corrupt payloads must be ignored without mutating existing snapshot.
        bridge.apply_accesskit(&AccessKitTreeUpdate {
            serialized: vec![99, 0, 1, 2],
        });
        assert_eq!(bridge.accessibility_elements().len(), 2);
        assert_eq!(bridge.accessibility_focus(), Some(packed_n1));

        // Removing the focused node clears focus; stale actions are filtered out.
        tree.unregister(n1).unwrap();
        let remove_update = tree.take_tree_update().unwrap();
        bridge.apply_accesskit(&AccessKitTreeUpdate {
            serialized: forma_runtime::encode_tree_update(&remove_update, &tree),
        });
        assert_eq!(bridge.accessibility_elements().len(), 1);
        assert_eq!(bridge.accessibility_focus(), None);

        bridge.push_semantic_action(packed_n1, AxAction::Press);
        bridge.push_semantic_action(packed_n2, AxAction::Press);
        assert_eq!(bridge.take_semantic_actions(), vec![(n2, AxAction::Press)]);

        for i in 0..(MAX_ANDROID_EVENT_QUEUE + 8) {
            bridge.push_semantic_action(packed_n2, AxAction::SetValue(format!("v{i}")));
        }
        let actions = bridge.take_semantic_actions();
        assert_eq!(actions.len(), MAX_ANDROID_EVENT_QUEUE);
        assert_eq!(
            actions.first(),
            Some(&(n2, AxAction::SetValue("v8".to_owned())))
        );
        assert_eq!(
            actions.last(),
            Some(&(
                n2,
                AxAction::SetValue(format!("v{}", MAX_ANDROID_EVENT_QUEUE + 7))
            ))
        );
    }

    #[test]
    fn android_sanitize_density_and_env_batch_dedup() {
        assert_eq!(sanitize_display_density(0.0), 1.0);
        assert_eq!(sanitize_display_density(-2.0), 1.0);
        assert_eq!(sanitize_display_density(f32::NAN), 1.0);
        assert_eq!(sanitize_display_density(f32::INFINITY), 1.0);
        assert_eq!(sanitize_display_density(0.1), MIN_ANDROID_DPR);
        assert_eq!(sanitize_display_density(16.0), MAX_ANDROID_DPR);

        let mut provider = forma_runtime::ThemeProvider::new(
            forma_runtime::Platform::Android,
            ColorScheme::Light,
            ContrastMode::Standard,
        );
        assert!(apply_android_environment_events(
            &mut provider,
            &[
                AndroidEnvironmentEvent::ColorSchemeChanged(ColorScheme::Dark),
                AndroidEnvironmentEvent::ColorSchemeChanged(ColorScheme::Dark),
                AndroidEnvironmentEvent::DynamicAccentChanged([0xAA, 0xBB, 0xCC, 0xFF]),
            ],
        ));
        assert_eq!(provider.recompute_count(), 2);
        assert!(!apply_android_environment_events(
            &mut provider,
            &[AndroidEnvironmentEvent::ColorSchemeChanged(
                ColorScheme::Dark
            )],
        ));
        assert_eq!(provider.recompute_count(), 2);
    }

    #[test]
    fn android_clipboard_bridge_roundtrips_and_validates_payload() {
        use std::sync::{Arc, Mutex};

        use forma_kernel::{ClipboardPayload, MAX_CLIPBOARD_BYTES};

        struct MockAndroidClipboard {
            stored: Mutex<ClipboardPayload>,
            dragged: Mutex<Option<ClipboardPayload>>,
        }
        impl AndroidClipboardBridge for MockAndroidClipboard {
            fn read_clipboard(&self) -> Result<ClipboardPayload, FormaError> {
                Ok(self
                    .stored
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone())
            }
            fn write_clipboard(&self, payload: &ClipboardPayload) -> Result<(), FormaError> {
                *self
                    .stored
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = payload.clone();
                Ok(())
            }
            fn start_drag_drop(&self, payload: &ClipboardPayload) -> Result<(), FormaError> {
                *self
                    .dragged
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(payload.clone());
                Ok(())
            }
        }

        let mut state = AndroidBridgeState::new();
        let payload = ClipboardPayload {
            plain_text: Some("hello".to_owned()),
            html: Some("<b>hello</b>".to_owned()),
            image_rgba: None,
            file_uris: vec!["content://com.example/doc/1".to_owned()],
        };
        assert!(matches!(
            state.read_clipboard_payload(),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            state.write_clipboard_payload(&payload),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            state.start_drag_drop(&payload),
            Err(FormaError::CapabilityDenied { .. })
        ));

        let mock = Arc::new(MockAndroidClipboard {
            stored: Mutex::new(ClipboardPayload::default()),
            dragged: Mutex::new(None),
        });
        state.set_clipboard_bridge(Some(Arc::clone(&mock) as Arc<dyn AndroidClipboardBridge>));

        let nul_payload = ClipboardPayload::from_plain_text("bad\0text");
        assert!(matches!(
            state.write_clipboard_payload(&nul_payload),
            Err(FormaError::InvalidOperation { .. })
        ));
        let oversized = ClipboardPayload::from_plain_text("x".repeat(MAX_CLIPBOARD_BYTES + 1));
        assert!(matches!(
            state.start_drag_drop(&oversized),
            Err(FormaError::InvalidOperation { .. })
        ));

        state.write_clipboard_payload(&payload).unwrap();
        assert_eq!(state.read_clipboard_payload().unwrap(), payload);
        state.start_drag_drop(&payload).unwrap();
        assert_eq!(
            *mock
                .dragged
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            Some(payload)
        );
    }

    #[test]
    fn android_editor_buffer_empty_and_extreme_ranges_never_underflow() {
        let mut buf = AndroidEditorBuffer::new();
        assert_eq!(buf.text_before_cursor(100), "");
        assert_eq!(buf.text_after_cursor(100), "");
        assert_eq!(buf.delete_surrounding_utf16(10, 10), (0, 0));
        assert_eq!(buf.delete_surrounding_utf16(i32::MAX, i32::MIN), (0, 0));
        buf.set_selection(-5, 5);
        assert_eq!(buf.selection_utf16(), (0, 0));
        buf.set_composing_region(0, 10);
        assert_eq!(buf.finish_composing_text(), None);
        buf.set_composing_text("", -10);
        assert_eq!(buf.text(), "");
        buf.commit_text("a", i32::MIN);
        assert_eq!(buf.text(), "a");
        assert_eq!(buf.selection_utf16(), (0, 0));
        buf.commit_text("b", i32::MAX);
        assert_eq!(buf.text(), "ba");
        assert_eq!(buf.selection_utf16(), (2, 2));
        assert_eq!(buf.text_before_cursor(i32::MAX), "ba");
        assert_eq!(buf.text_after_cursor(i32::MAX), "");
        assert_eq!(buf.text_before_cursor(i32::MIN), "");
    }

    #[test]
    fn android_editor_buffer_relative_new_cursor_position_and_surrogates() {
        let mut buf = AndroidEditorBuffer::new();
        buf.commit_text("xy", 1);
        buf.set_selection(1, 1);
        // newCursorPosition > 0: end + pos - 1 => 3 + 2 - 1 = 4
        buf.commit_text("ab", 2);
        assert_eq!(buf.text(), "xaby");
        assert_eq!(buf.selection_utf16(), (4, 4));
        // newCursorPosition <= 0: start + pos => 4 + (-1) = 3
        buf.commit_text("!", -1);
        assert_eq!(buf.text(), "xaby!");
        assert_eq!(buf.selection_utf16(), (3, 3));

        // Surrogate pair safety: "a😀b" (UTF-16 offsets: a=0..1, 😀=1..3, b=3..4)
        let mut s = AndroidEditorBuffer::new();
        s.commit_text("a😀b", 1);
        s.set_selection(3, 3);
        assert_eq!(s.delete_surrounding_utf16(1, 0), (2, 0));
        assert_eq!(s.text(), "ab");
        assert_eq!(s.selection_utf16(), (1, 1));

        // Composing text commits active substring once and clears composing range.
        s.set_composing_text("ni", 1);
        assert_eq!(s.finish_composing_text().as_deref(), Some("ni"));
        assert_eq!(s.finish_composing_text(), None);
        assert_eq!(s.text(), "anib");
    }

    #[test]
    fn android_editor_buffer_set_composing_region_preserves_text_and_clears_when_collapsed() {
        let mut buf = AndroidEditorBuffer::new();
        buf.commit_text("hello", 1);
        buf.set_composing_region(0, 5);
        assert_eq!(buf.text(), "hello");
        assert_eq!(buf.composing_utf16(), Some((0, 5)));

        // Collapsed/empty range clears composing state without dropping text.
        buf.set_composing_region(2, 2);
        assert_eq!(buf.text(), "hello");
        assert_eq!(buf.composing_utf16(), None);

        // Out-of-bounds indices clamp cleanly and finish_composing_text does not duplicate.
        buf.set_composing_region(-5, 99);
        assert_eq!(buf.composing_utf16(), Some((0, 5)));
        assert_eq!(buf.finish_composing_text().as_deref(), Some("hello"));
        assert_eq!(buf.text(), "hello");
        assert_eq!(buf.composing_utf16(), None);
    }
}
