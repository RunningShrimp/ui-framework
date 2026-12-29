//! FormaUI 统一跨平台壳层后端(ADR-018):纯 `rlib` 聚合 macOS、Win32、Linux(GTK4)、
//! iOS、Android、HarmonyOS 与 Web(Canvas2D)七端实现。
//!
//! 安全边界(ADR-018 §5):
//! - 全 crate 默认 `unsafe_code = "deny"`;
//! - 仅各原生平台子模块的 `ffi.rs` 允许 `#![allow(unsafe_code)]`;
//! - `web` 子模块零 `unsafe`;
//! - 非目标平台编译为签名一致、能力恒返回 `CapabilityDenied` 的空壳,纯 Rust 逻辑全平台可测。

use std::num::NonZeroUsize;

/// 安全的非空不透明原生窗口句柄(禁止在 crate 外由安全代码伪造地址)。
///
/// 外部仅能通过目标平台提供的 `unsafe fn window_handle_from_raw(ptr)` 构造。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpaqueWindowHandle(NonZeroUsize);

impl OpaqueWindowHandle {
    #[cfg_attr(
        not(any(
            target_os = "android",
            all(target_os = "linux", target_env = "ohos"),
            all(target_os = "linux", any(feature = "gtk", feature = "gtk-ffi")),
            test
        )),
        allow(dead_code)
    )]
    pub(crate) const fn from_raw_addr(addr: usize) -> Option<Self> {
        match NonZeroUsize::new(addr) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// 获取底层非零地址(仅供平台 `ffi.rs` 还原原生指针)。
    #[must_use]
    pub const fn addr(self) -> usize {
        self.0.get()
    }
}

/// 安全的非空不透明原生层句柄(如 `CALayer`,禁止外部安全代码伪造地址)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpaqueLayerHandle(NonZeroUsize);

impl OpaqueLayerHandle {
    #[cfg_attr(not(any(target_os = "ios", test)), allow(dead_code))]
    pub(crate) const fn from_raw_addr(addr: usize) -> Option<Self> {
        match NonZeroUsize::new(addr) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// 获取底层非零地址(仅供平台 `ffi.rs` 还原原生指针)。
    #[must_use]
    pub const fn addr(self) -> usize {
        self.0.get()
    }
}

/// 安全的非空不透明原生输入队列句柄(如 `AInputQueue`,禁止外部安全代码伪造地址)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpaqueInputQueueHandle(NonZeroUsize);

impl OpaqueInputQueueHandle {
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    pub(crate) const fn from_raw_addr(addr: usize) -> Option<Self> {
        match NonZeroUsize::new(addr) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// 获取底层非零地址(仅供平台 `ffi.rs` 还原原生指针)。
    #[must_use]
    pub const fn addr(self) -> usize {
        self.0.get()
    }
}

/// 安全的非空不透明原生帧缓冲句柄(如 `CVPixelBuffer`,禁止外部安全代码伪造地址)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpaqueBufferHandle(NonZeroUsize);

impl OpaqueBufferHandle {
    #[cfg_attr(not(any(target_os = "ios", test)), allow(dead_code))]
    pub(crate) const fn from_raw_addr(addr: usize) -> Option<Self> {
        match NonZeroUsize::new(addr) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// 获取底层非零地址(仅供平台 `ffi.rs` 还原原生指针)。
    #[must_use]
    pub const fn addr(self) -> usize {
        self.0.get()
    }
}

/// Android NDK 平台后端。
pub mod android;
/// 跨平台后端共享的零 `unsafe` 辅助模块(空壳宏、像素拷贝与窗口表核心)。
pub(crate) mod common;
/// HarmonyOS NativeWindow 平台后端。
pub mod harmonyos;
/// iOS CoreVideo/CoreFoundation 平台后端。
pub mod ios;
/// Linux GTK4 桌面平台后端。
pub mod linux;
/// macOS Cocoa/AppKit 平台后端。
pub mod macos;
/// Web Canvas2D/WebGPU 平台后端(零 `unsafe`)。
pub mod web;
/// Windows Win32 平台后端。
pub mod win32;

/// 桌面 CJK 输入法纯安全状态机（macOS / Win32 / Linux / Wayland 共用，SPEC-V3-02-R2）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImeBridgeState {
    composing: bool,
    preedit: String,
    cursor_utf16: u32,
    cursor_rect: Option<forma_runtime::ImeCursorRect>,
    committed: Vec<String>,
    undo_snapshots: Vec<String>,
    text: String,
}

impl ImeBridgeState {
    /// 构造空闲输入法状态机。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            composing: false,
            preedit: String::new(),
            cursor_utf16: 0,
            cursor_rect: None,
            committed: Vec::new(),
            undo_snapshots: Vec::new(),
            text: String::new(),
        }
    }

    /// 更新预编辑文本；空串视为取消组合并清理高亮，不污染撤销栈。
    pub fn set_preedit(&mut self, text: &str, cursor_utf16: u32) -> forma_runtime::ImeEvent {
        if text.is_empty() {
            let was_composing = self.composing || !self.preedit.is_empty();
            self.composing = false;
            self.preedit.clear();
            self.cursor_utf16 = 0;
            if was_composing {
                return forma_runtime::ImeEvent::Cancel;
            }
            return forma_runtime::ImeEvent::Preedit(String::new());
        }
        self.composing = true;
        self.preedit = text.to_owned();
        self.cursor_utf16 = cursor_utf16.min(text.encode_utf16().count() as u32);
        forma_runtime::ImeEvent::Preedit(self.preedit.clone())
    }

    /// 提交最终文本（单步入撤销栈），并清空当前预编辑。
    pub fn commit(&mut self, text: &str) -> forma_runtime::ImeEvent {
        self.undo_snapshots.push(self.text.clone());
        self.text.push_str(text);
        self.committed.push(text.to_owned());
        self.composing = false;
        self.preedit.clear();
        self.cursor_utf16 = 0;
        forma_runtime::ImeEvent::Commit(text.to_owned())
    }

    /// 显式取消组合并保留原文本与撤销栈。
    pub fn cancel(&mut self) -> forma_runtime::ImeEvent {
        self.composing = false;
        self.preedit.clear();
        self.cursor_utf16 = 0;
        forma_runtime::ImeEvent::Cancel
    }

    /// 撤销最近一次提交。
    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_snapshots.pop() else {
            return false;
        };
        self.text = prev;
        true
    }

    /// 更新来自引擎 P7 的候选窗光标矩形。
    pub fn set_cursor_rect(&mut self, rect: forma_runtime::ImeCursorRect) {
        self.cursor_rect = Some(rect);
    }

    /// 当前是否处于预编辑组合态。
    #[must_use]
    pub const fn is_composing(&self) -> bool {
        self.composing
    }

    /// 当前预编辑文本副本。
    #[must_use]
    pub fn preedit(&self) -> String {
        self.preedit.clone()
    }

    /// 当前 UTF-16 光标偏移。
    #[must_use]
    pub const fn cursor_utf16(&self) -> u32 {
        self.cursor_utf16
    }

    /// 当前文本内容副本。
    #[must_use]
    pub fn text(&self) -> String {
        self.text.clone()
    }

    /// 最新候选窗光标矩形。
    #[must_use]
    pub const fn cursor_rect(&self) -> Option<forma_runtime::ImeCursorRect> {
        self.cursor_rect
    }

    /// 已提交历史条数。
    #[must_use]
    pub fn undo_depth(&self) -> usize {
        self.undo_snapshots.len()
    }
}

/// 跨端剪贴板写入守卫：校验授权上下文与 `<= 4 MiB` 字节上限（SPEC-V3-02-R3）。
///
/// # Errors
/// 未授权返回 [`forma_kernel::FormaError::CapabilityDenied`]；
/// 载荷超过 [`forma_kernel::MAX_CLIPBOARD_BYTES`] 返回 [`forma_kernel::FormaError::InvalidOperation`]。
pub fn guard_clipboard_write(authorized: bool, text: &str) -> Result<(), forma_kernel::FormaError> {
    if !authorized {
        return Err(forma_runtime::capability_denied(
            "clipboard",
            "clipboard write denied for unauthorized context",
        ));
    }
    forma_kernel::validate_clipboard_text(text)
}

/// 跨端文件对话框授权守卫（SPEC-V3-02-R3）。
///
/// # Errors
/// 未授权返回 [`forma_kernel::FormaError::CapabilityDenied`]。
pub fn guard_file_dialog(
    authorized: bool,
    req: &forma_kernel::FileDialogRequest,
) -> Result<(), forma_kernel::FormaError> {
    if !authorized {
        return Err(forma_runtime::capability_denied(
            "file_dialog",
            "file dialog denied for unauthorized context",
        ));
    }
    if req.title.is_empty() {
        return Err(forma_kernel::FormaError::InvalidOperation {
            reason: "file dialog title must not be empty".to_owned(),
        });
    }
    Ok(())
}

/// 过滤并解析原生无障碍反向动作；过期/未挂载节点 ID 安全忽略返回 `None`（SPEC-V3-02-R4）。
#[must_use]
pub fn resolve_a11y_reverse_action(
    node_id: u64,
    live_nodes: &[u64],
    action: forma_runtime::AxAction,
) -> Option<(forma_kernel::NodeId, forma_runtime::AxAction)> {
    if !live_nodes.contains(&node_id) {
        return None;
    }
    let unpacked = forma_kernel::NodeId {
        index: (node_id >> 32) as u32,
        generation: node_id as u32,
    };
    Some((unpacked, action))
}

/// 跨端 VSync 帧节拍调度器（桌面 display-link / frame callback 纯安全抽象）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VsyncScheduler {
    interval_ns: u64,
    last_present_ns: Option<u64>,
}

impl VsyncScheduler {
    /// 按目标刷新率（Hz）构造调度器；非法值钳制为 `60 Hz`。
    #[must_use]
    pub const fn new(refresh_hz: u32) -> Self {
        let hz = if refresh_hz == 0 { 60 } else { refresh_hz };
        Self {
            interval_ns: 1_000_000_000 / hz as u64,
            last_present_ns: None,
        }
    }

    /// 返回单帧目标间隔（纳秒）。
    #[must_use]
    pub const fn interval_ns(&self) -> u64 {
        self.interval_ns
    }

    /// 判断 `now_ns` 是否已到达下一呈现节拍。
    #[must_use]
    pub const fn should_present(&self, now_ns: u64) -> bool {
        match self.last_present_ns {
            None => true,
            Some(prev) => now_ns.saturating_sub(prev) >= self.interval_ns,
        }
    }

    /// 记录本次呈现时间戳并返回下一理想截止时间（纳秒）。
    pub fn mark_presented(&mut self, now_ns: u64) -> u64 {
        self.last_present_ns = Some(now_ns);
        now_ns.saturating_add(self.interval_ns)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn opaque_handles_reject_zero_address() {
        assert!(OpaqueWindowHandle::from_raw_addr(0).is_none());
        assert!(OpaqueLayerHandle::from_raw_addr(0).is_none());
        assert!(OpaqueInputQueueHandle::from_raw_addr(0).is_none());
        assert!(OpaqueBufferHandle::from_raw_addr(0).is_none());
        assert_eq!(
            OpaqueWindowHandle::from_raw_addr(0x1000).unwrap().addr(),
            0x1000
        );
    }

    #[test]
    fn cjk_ime_preedit_commit_and_cancel_preserve_undo_history() {
        let mut ime = ImeBridgeState::new();
        assert_eq!(
            ime.set_preedit("zhong", 5),
            forma_runtime::ImeEvent::Preedit("zhong".into())
        );
        assert!(ime.is_composing());
        assert_eq!(
            ime.set_preedit("中", 1),
            forma_runtime::ImeEvent::Preedit("中".into())
        );
        assert_eq!(
            ime.commit("中"),
            forma_runtime::ImeEvent::Commit("中".into())
        );
        assert!(!ime.is_composing());
        assert_eq!(ime.text(), "中");
        assert_eq!(ime.undo_depth(), 1);

        // Cancel via empty preedit leaves text and undo stack clean.
        assert_eq!(
            ime.set_preedit("ni", 2),
            forma_runtime::ImeEvent::Preedit("ni".into())
        );
        assert_eq!(ime.set_preedit("", 0), forma_runtime::ImeEvent::Cancel);
        assert!(!ime.is_composing());
        assert_eq!(ime.text(), "中");
        assert_eq!(ime.undo_depth(), 1);
        assert!(ime.undo());
        assert_eq!(ime.text(), "");
    }

    #[test]
    fn a11y_reverse_press_dispatches_target_and_ignores_stale_node_id() {
        let live = [(5u64 << 32) | 2];
        let hit = resolve_a11y_reverse_action(live[0], &live, forma_runtime::AxAction::Press);
        assert_eq!(
            hit,
            Some((
                forma_kernel::NodeId {
                    index: 5,
                    generation: 2,
                },
                forma_runtime::AxAction::Press,
            ))
        );
        assert!(
            resolve_a11y_reverse_action((9u64 << 32) | 1, &live, forma_runtime::AxAction::Press)
                .is_none()
        );
    }

    #[test]
    fn vsync_scheduler_paces_frames_at_refresh_interval() {
        let mut sched = VsyncScheduler::new(60);
        assert!(sched.should_present(0));
        let next = sched.mark_presented(1_000_000);
        assert!(!sched.should_present(1_000_000 + 1_000_000));
        assert!(sched.should_present(next));
    }
}
