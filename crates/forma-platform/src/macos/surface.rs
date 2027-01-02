//! Cocoa 表面:实现 [`Surface`](forma_runtime::Surface) 与
//! [`PresentTarget`](forma_runtime::PresentTarget),把 NSWindow 事件翻译为
//! [`NativeEvent`](forma_runtime::native::NativeEvent),并用 `NSBitmapImageRep`
//! 直贴 CPU RGBA8 帧(无逐帧 PNG 编解码;开启 `gpu` feature 且设置
//! `FORMA_GPU=1` 时走 Metal `GpuWindowBackend`)。
//!
//! 坐标约定:AppKit 窗口坐标原点在左下,y 轴向上;安全层沿用 UI 的左上原点,
//! 因此在翻译时翻转 y(§NativeEvent 契约)。

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use forma_kernel::{
    ClipboardPayload, CursorIcon, DragDropEvent, EventType, FormaError, KeyModifiers, Modifiers,
    NativeBackdrop, PixelBuffer, PointerButton, PointerSample, Rect, ScrollDelta,
};
use forma_runtime::native::{NativeEvent, NativeKey};
use forma_runtime::{
    AxAction, ImeCursorRect, ImeEvent, PlatformCapabilities, PresentFrame, PresentOutcome,
    PresentTarget, ShellEvent, Size, Surface, WindowId, WindowSpec,
};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibilityElement, NSApplication, NSEventType, NSImageView, NSVisualEffectMaterial,
    NSVisualEffectView, NSWindow, NSWindowOrderingMode,
};
use objc2_quartz_core::CAMetalLayer;

use crate::common::accesskit_decode::{decode_tree_update, merge_ax_update};
use crate::macos::ffi;

/// 一个 Cocoa 窗口的内部状态(测试与诊断可读;字段修改仍走安全方法)。
///
/// 字段声明顺序具有安全性含义:Rust 按自上而下顺序 `Drop`,故 `gpu_backend` 必须排在
/// `gpu_layer`/`view`/`container`/`window` 之前,避免先释放 `CAMetalLayer` 导致悬垂 UAF。
pub struct MacWindow {
    /// GPU 窗口后端(M5d §3;须最先析构以保证 `gpu_layer` 寿命覆盖 `wgpu::Surface`)。
    #[cfg(feature = "gpu")]
    pub gpu_backend: Option<forma_render::GpuWindowBackend>,
    /// Last `recovery_generation()` for which `CAMetalLayer` colorspace was applied (`SPEC-V4-06-R2`).
    #[cfg(feature = "gpu")]
    pub gpu_recovery_gen: u64,
    /// 原生窗口。
    pub window: Retained<NSWindow>,
    /// 内容容器(效果视图与图像视图的父视图)。
    pub container: Retained<objc2_app_kit::NSView>,
    /// CPU 帧承载视图。
    pub view: Retained<NSImageView>,
    /// 合成器背景视图(E-M12j;`None` 表示未挂接)。
    pub effect: Option<Retained<NSVisualEffectView>>,
    /// GPU 金属层(M5b §5;`FORMA_GPU=1` 时挂接)。
    pub gpu_layer: Option<Retained<CAMetalLayer>>,
    /// 逻辑宽。
    pub width: f32,
    /// 逻辑高。
    pub height: f32,
    /// 缩放系数。
    pub scale: f32,
    /// 是否为当前 key window(焦点状态)。
    pub focused: bool,
    /// 是否打开。
    pub open: bool,
    /// 待消费脏区(M6a §7):`present_frame` 写入、`blit` 取走一次;
    /// `None` = 整帧上屏。
    pub pending_damage: Option<Vec<forma_kernel::Rect>>,
}

/// macOS 表面:单进程多窗口,主线程驱动。
pub struct MacSurface {
    mtm: MainThreadMarker,
    surface_id: u64,
    app: Retained<NSApplication>,
    menu_target: Retained<ffi::FormaMenuTarget>,
    /// 本表面是否通过 `apply_menu` 接管过应用主菜单(`Drop` 时仅在此情况下清空)。
    menu_installed: bool,
    windows: BTreeMap<u64, MacWindow>,
    pending_shell: VecDeque<ShellEvent>,
    pending_native: Vec<NativeEvent>,
    active: Option<WindowId>,
    /// AccessKit 载荷通路是否已被成功解码过(ADR-010)。
    accesskit_snapshot: bool,
    /// AX 元素表(增量合并,保留未变更节点并移除 deleted)。
    ax_elements: Vec<AxElement>,
    /// 节点 ID → 原始内核 `Role as u8`（区分映射为同一 AppKit 角色的 `Radio` 与 `Tab`）。
    ax_roles: BTreeMap<u64, u8>,
    /// 当前无障碍焦点节点 ID。
    ax_focus: Option<u64>,
    /// 最近一次键盘事件修饰键掩码。
    last_modifiers: KeyModifiers,
    /// 最近一次指针事件按键。
    last_pointer_button: Option<PointerButton>,
    /// 逐事件保留的指针按键快照。
    pending_pointer_buttons: Vec<(WindowId, PointerButton, f32, f32, bool)>,
    /// 逐事件保留的键盘修饰键快照。
    pending_key_modifiers: Vec<(WindowId, Option<NativeKey>, KeyModifiers, bool)>,
    /// 挂起的 VoiceOver 反向动作队列。
    pending_ax_actions: Vec<(forma_kernel::NodeId, AxAction)>,
    /// 挂起的 IME 事件队列。
    pending_ime_events: Vec<ImeEvent>,
    /// 每窗口跨应用拖放状态机与事件队列。
    drag_trackers: BTreeMap<u64, crate::common::drag_drop::DragDropTracker>,
    /// Recent left-mouse-down NSEvent paired with owning window (outbound `start_drag`).
    last_mouse_down_event: Option<(WindowId, Retained<objc2_app_kit::NSEvent>)>,
    /// Retained `NSDraggingSource` delegates alive until `endedAtPoint:operation:` or window close.
    active_drag_sources: BTreeMap<u64, Vec<Retained<ffi::FormaDragSource>>>,
    /// 每窗口装饰规格与实时可交互命中矩形（逻辑 dp）。
    chrome_specs: BTreeMap<u64, (forma_kernel::WindowChromeSpec, Vec<forma_kernel::Rect>)>,
    /// 活跃系统菜单栏状态项与对应的派发器/弹出菜单（避免悬垂或引用环）。
    tray_items: BTreeMap<u64, ffi::MacTrayItem>,
    /// 处于全窗毛玻璃背景模式的窗口 ID（随窗口缩放同步 `setFrame`）。
    backdrop_full_windows: std::collections::BTreeSet<u64>,
    /// 父窗口到子弹出面板 (`NSPanel`) 的映射，父窗关闭时级联销毁。
    popup_children: BTreeMap<u64, Vec<WindowId>>,
    /// 壳层句柄 ID 递增器。
    next_shell_id: u64,
    /// 跨线程 `TrayHandle::drop` 入队的待销毁 ID，主线程消费。
    pending_tray_removals: std::sync::Arc<std::sync::Mutex<Vec<u64>>>,
    /// 活跃 Carbon 全局热键：surface handle ID → `(EventHotKeyRef usize, Carbon u32 id)`。
    hotkey_items: BTreeMap<u64, (usize, u32)>,
    /// Carbon `u32` `EventHotKeyID.id` → surface `u64` ID 显式反向映射。
    hotkey_carbon_to_surface: BTreeMap<u32, u64>,
    /// 下一个 Carbon `u32` 热键 ID。
    next_carbon_hotkey_id: u32,
    /// 跨线程 `GlobalHotkeyHandle::drop` 入队的待注销 ID，主线程消费。
    pending_hotkey_removals: std::sync::Arc<std::sync::Mutex<Vec<u64>>>,
    /// 主线程已排空的全局热键触发队列（有界 FIFO）。
    pending_hotkey_triggers: VecDeque<u64>,
    /// Queued shell events (e.g. `DeepLinkOpened` forwarded from `application:openURLs:`).
    pending_shell_events: VecDeque<crate::shell::ShellEvent>,
    /// 已通过 `PresentTarget::register_font_bytes` 注册的字体字节缓存(供懒加载 GPU 后端重放)。
    registered_fonts: BTreeMap<u64, std::sync::Arc<[u8]>>,
    vsync: crate::macos::MacVsyncDriver,
    last_vsync_ns: Option<u64>,
    #[cfg(feature = "gpu")]
    gpu_fallback_cpu: bool,
    #[cfg(feature = "gpu")]
    consecutive_gpu_failures: u8,
}

use forma_kernel::{AxRelation, LiveRegion, RiskTier};

/// 映射后的 macOS 无障碍元素属性(E-M12q §2;rect 为 f32 故只实现 `PartialEq`)。
#[derive(Clone, Debug, PartialEq)]
pub struct AxElement {
    /// 节点 id(`index<<32 | generation`)。
    pub id: u64,
    /// AX 角色串。
    pub role: &'static str,
    /// 无障碍名称。
    pub label: String,
    /// 状态摘要(位序逗号分隔;空位集为空串)。
    pub states: String,
    /// 默认动作。
    pub action: &'static str,
    /// 节点布局矩形镜像(ADR-010):`[x, y, width, height]`,窗口内容
    /// 左上原点逻辑像素;`None` = 容器矩形占位。
    pub rect: Option<[f32; 4]>,
    /// 实时播报策略(`SPEC-V4-06-R4`)。
    pub live_region: LiveRegion,
    /// 出向语义关系(`(AxRelation, target_packed_id)`)。
    pub relations: Vec<(AxRelation, u64)>,
    /// 节点 Agent 工具动作元数据(`(name, description, risk)`)。
    pub agent_actions: Vec<(String, String, RiskTier)>,
}

/// 内核 `Role as u8` → AX 角色串(E-M12q §2;覆盖 0..=26,越界回退 `AXGroup`)。
#[must_use]
pub fn ax_role_string(role: u8) -> &'static str {
    match role {
        0 => "AXButton",
        1 => "AXTextField",
        2 => "AXSwitch",
        3 => "AXCheckBox",
        4 => "AXRadioButton",
        5 => "AXLink",
        6 => "AXSlider",
        7 => "AXRadioButton",
        8 => "AXTabGroup",
        9 => "AXGroup",
        10 => "AXImage",
        11 => "AXStaticText",
        12 => "AXHeading",
        13 => "AXList",
        14 => "AXRow",
        15 => "AXGroup", // Navigation
        16 => "AXGroup", // Generic
        17 => "AXProgressIndicator",
        18 => "AXGroup", // Alert
        19 => "AXMenu",
        20 => "AXMenuItem",
        21 => "AXOutline",
        22 => "AXGrid",
        23 => "AXComboBox",
        24 => "AXHelpTag",
        25 => "AXTabGroup", // TabList
        26 => "AXGroup",    // Status
        _ => "AXGroup",
    }
}

/// `AxStates` 位集 → 状态摘要(E-M12q §2 / `SPEC-V4-06-R4`):按位序拼接 bits `0..=13`,空集为空串。
#[must_use]
pub fn ax_states_summary(states: u16) -> String {
    let names = [
        "focused",
        "disabled",
        "checked",
        "expanded",
        "selected",
        "required",
        "readonly",
        "multiselectable",
        "invalid",
        "busy",
        "pressed",
        "indeterminate",
        "has_popup",
        "modal",
    ];
    names
        .iter()
        .enumerate()
        .filter(|(bit, _)| states & (1 << bit) != 0)
        .map(|(_, name)| *name)
        .collect::<Vec<_>>()
        .join(",")
}

/// 内核 `ActionIntent as u8` → AX 默认动作(E-M12q §2;越界回退 `AXPress`)。
#[must_use]
pub fn ax_intent_action(intent: u8) -> &'static str {
    match intent {
        1 => "AXShowMenu",
        _ => "AXPress",
    }
}

/// 节点矩形 → 容器屏幕矩形(ADR-010):`rect` 为窗口内容左上原点逻辑像素,
/// `container` 为容器屏幕矩形(macOS 左下原点);y 翻转落位。
fn node_screen_frame(container: [f64; 4], rect: Option<[f32; 4]>) -> [f64; 4] {
    match rect {
        None => container,
        Some([x, y, w, h]) => [
            container[0] + f64::from(x),
            container[1] + container[3] - f64::from(y + h),
            f64::from(w),
            f64::from(h),
        ],
    }
}

/// 判断状态摘要串中是否包含精确状态词（按 `,` 分隔，避免子串误匹配）。
fn ax_has_state(states: &str, needle: &str) -> bool {
    states.split(',').any(|s| s == needle)
}

fn format_ax_help(el: &AxElement) -> Option<String> {
    if el.agent_actions.is_empty() {
        return None;
    }
    let parts: Vec<String> = el
        .agent_actions
        .iter()
        .map(|(name, desc, risk)| {
            let tier = match risk {
                RiskTier::ReadOnly => "read_only",
                RiskTier::ReversibleMutation => "reversible",
                RiskTier::Destructive => "destructive",
            };
            if desc.is_empty() {
                format!("{name} ({tier})")
            } else {
                format!("{name}: {desc} ({tier})")
            }
        })
        .collect();
    Some(parts.join("; "))
}

/// 推导元素的 `accessibilityValue`（仅对可勾选控件 `Switch`/`Checkbox`/`Radio` 输出 `"1"` / `"0"`；
/// `Tab` 虽在 AppKit 中映射为 `AXRadioButton`，但不得输出复选值，其余保持 `None`）。
fn ax_element_value(el: &AxElement, raw_role: Option<u8>) -> Option<&'static str> {
    use forma_kernel::Role;
    let checkable = raw_role.is_some_and(|role| {
        role == Role::Switch as u8 || role == Role::Checkbox as u8 || role == Role::Radio as u8
    });
    if checkable {
        Some(if ax_has_state(&el.states, "checked") {
            "1"
        } else {
            "0"
        })
    } else {
        None
    }
}

/// Partitions outgoing `AxRelation` entries into AppKit `titleUIElement` (`LabelledBy`) and
/// `linkedUIElements` (`DescribedBy`, `ErrorMessage`, `Controls`), ignoring self/missing targets.
pub(crate) fn partition_ax_relations(
    owner_id: u64,
    relations: &[(AxRelation, u64)],
    live_ids: &BTreeMap<u64, usize>,
) -> (Option<usize>, Vec<usize>) {
    let mut title_idx = None;
    let mut linked = Vec::new();
    for &(kind, target_id) in relations {
        if target_id == owner_id {
            continue;
        }
        let Some(&target_idx) = live_ids.get(&target_id) else {
            continue;
        };
        match kind {
            AxRelation::LabelledBy => {
                if title_idx.is_none() {
                    title_idx = Some(target_idx);
                } else if !linked.contains(&target_idx) {
                    linked.push(target_idx);
                }
            }
            AxRelation::DescribedBy | AxRelation::ErrorMessage | AxRelation::Controls => {
                if !linked.contains(&target_idx) {
                    linked.push(target_idx);
                }
            }
        }
    }
    (title_idx, linked)
}

/// Returns whether a backdrop `region` covers the full logical window within `0.5 dp`.
pub(crate) fn is_full_window_backdrop(region: Rect, window_width: f32, window_height: f32) -> bool {
    region.x.abs() <= 0.5
        && region.y.abs() <= 0.5
        && (region.width - window_width).abs() <= 0.5
        && (region.height - window_height).abs() <= 0.5
}

/// Deduplicates non-empty `agent_actions` names for projection onto `NSAccessibilityCustomAction`.
pub(crate) fn extract_custom_action_names(
    agent_actions: &[(String, String, RiskTier)],
) -> Vec<String> {
    let mut names = Vec::new();
    for (name, _desc, _risk) in agent_actions {
        if !name.is_empty() && !names.contains(name) {
            names.push(name.clone());
        }
    }
    names
}

/// 把 AX 元素表转成 `NSAccessibilityElement` 列表(集中 unsafe 写入至 `ffi`)。
fn build_ax_elements(
    mtm: MainThreadMarker,
    parent: &objc2_app_kit::NSView,
    elements: &[AxElement],
    roles: &BTreeMap<u64, u8>,
    focus: Option<u64>,
    frame: objc2_foundation::NSRect,
) -> Vec<Retained<NSAccessibilityElement>> {
    let container = [
        frame.origin.x,
        frame.origin.y,
        frame.size.width,
        frame.size.height,
    ];
    let built: Vec<Retained<ffi::FormaAxElement>> = elements
        .iter()
        .map(|e| {
            let [fx, fy, fw, fh] = node_screen_frame(container, e.rect);
            let el = ffi::FormaAxElement::new(mtm, e.id);
            let identifier = format!("forma-ax-{}", e.id);
            let help = format_ax_help(e);
            ffi::configure_ax_element(
                &el,
                parent,
                e.role,
                &e.label,
                objc2_foundation::NSRect::new(
                    objc2_foundation::NSPoint::new(fx, fy),
                    objc2_foundation::NSSize::new(fw, fh),
                ),
                !ax_has_state(&e.states, "disabled"),
                focus == Some(e.id),
                ax_has_state(&e.states, "selected"),
                ax_element_value(e, roles.get(&e.id).copied()),
                help.as_deref(),
                &identifier,
            );
            let custom_names = extract_custom_action_names(&e.agent_actions);
            if !custom_names.is_empty() {
                ffi::configure_ax_custom_actions(mtm, &el, e.id, &custom_names);
            }
            el
        })
        .collect();
    let id_to_idx: BTreeMap<u64, usize> = elements
        .iter()
        .enumerate()
        .map(|(idx, e)| (e.id, idx))
        .collect();
    for (idx, e) in elements.iter().enumerate() {
        if e.relations.is_empty() {
            continue;
        }
        let (title_idx, linked_indices) = partition_ax_relations(e.id, &e.relations, &id_to_idx);
        let title_el: Option<&NSAccessibilityElement> = title_idx.map(|i| built[i].as_ref());
        let linked_els: Vec<&NSAccessibilityElement> = linked_indices
            .into_iter()
            .map(|i| built[i].as_ref())
            .collect();
        ffi::configure_ax_relations(&built[idx], title_el, &linked_els);
    }
    built
        .into_iter()
        .map(|el| {
            // FormaAxElement inherits directly from NSAccessibilityElement.
            objc2::rc::Retained::into_super(el)
        })
        .collect()
}

impl MacSurface {
    /// 初始化 AppKit 应用(常规激活策略 + 完成启动)。
    #[must_use]
    pub fn new(mtm: MainThreadMarker) -> Self {
        crate::install_system_locale_provider();
        let app = ffi::make_app(mtm);
        let menu_target = ffi::FormaMenuTarget::new(mtm);
        Self {
            mtm,
            surface_id: ffi::alloc_surface_id(),
            app,
            menu_target,
            menu_installed: false,
            windows: BTreeMap::new(),
            pending_shell: VecDeque::new(),
            pending_native: Vec::new(),
            active: None,
            accesskit_snapshot: false,
            ax_elements: Vec::new(),
            ax_roles: BTreeMap::new(),
            ax_focus: None,
            last_modifiers: KeyModifiers::default(),
            last_pointer_button: None,
            pending_pointer_buttons: Vec::new(),
            pending_key_modifiers: Vec::new(),
            pending_ax_actions: Vec::new(),
            pending_ime_events: Vec::new(),
            drag_trackers: BTreeMap::new(),
            last_mouse_down_event: None,
            active_drag_sources: BTreeMap::new(),
            chrome_specs: BTreeMap::new(),
            tray_items: BTreeMap::new(),
            backdrop_full_windows: std::collections::BTreeSet::new(),
            popup_children: BTreeMap::new(),
            next_shell_id: 1,
            pending_tray_removals: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
            hotkey_items: BTreeMap::new(),
            hotkey_carbon_to_surface: BTreeMap::new(),
            next_carbon_hotkey_id: 1,
            pending_hotkey_removals: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
            pending_hotkey_triggers: VecDeque::new(),
            pending_shell_events: VecDeque::new(),
            registered_fonts: BTreeMap::new(),
            vsync: crate::macos::MacVsyncDriver::new(),
            last_vsync_ns: None,
            #[cfg(feature = "gpu")]
            gpu_fallback_cpu: false,
            #[cfg(feature = "gpu")]
            consecutive_gpu_failures: 0,
        }
    }

    /// 返回 macOS VSync 驱动只读引用（`SPEC-V4-01-R4`）。
    #[must_use]
    pub const fn vsync_driver(&self) -> &crate::macos::MacVsyncDriver {
        &self.vsync
    }

    /// 返回 macOS VSync 驱动可变引用（`SPEC-V4-01-R4`）。
    pub fn vsync_driver_mut(&mut self) -> &mut crate::macos::MacVsyncDriver {
        &mut self.vsync
    }

    /// Most recent monotonic VSync timestamp observed during `poll()`.
    #[must_use]
    pub const fn last_vsync_ns(&self) -> Option<u64> {
        self.last_vsync_ns
    }

    /// Probes the live window's DisplayP3/EDR `GpuWindowConfig` (for `tests/macos_main_thread.rs`).
    #[cfg(feature = "gpu")]
    #[doc(hidden)]
    #[must_use]
    pub fn window_gpu_config_for_test(
        &self,
        id: WindowId,
    ) -> Option<forma_render::GpuWindowConfig> {
        self.windows
            .get(&id.0)
            .map(|w| ffi::window_gpu_config(&w.window))
    }

    /// 更新 IME 候选窗光标矩形（`FormaContentView` 的 `NSTextInputClient::firstRectForCharacterRange:actualRange:` 读取该值）。
    pub fn update_ime_caret_rect(&self, rect: ImeCursorRect) {
        if let Some(active_id) = self.active {
            ffi::set_ime_cursor_rect_for_window(active_id.0, rect);
        } else {
            ffi::set_ime_cursor_rect(rect);
        }
    }

    /// 更新当前活动窗口的 IME 命中测试快照(`NSTextInputClient::characterIndexForPoint:`)。
    pub fn update_ime_hit_test(&self, snapshot: Option<forma_runtime::ImeHitTestSnapshot>) {
        if let Some(active_id) = self.active {
            ffi::set_ime_hit_test_for_window(active_id.0, snapshot);
        }
    }

    /// 排空来自 `FormaContentView` (`NSTextInputClient`) 的挂起 IME 与文本输入事件。
    fn drain_ime_dispatches(&mut self) {
        for (raw_id, dispatch) in ffi::take_mac_ime_dispatches() {
            let id = WindowId(raw_id);
            let event = match dispatch {
                ffi::MacImeDispatch::CompositionBegan => ShellEvent::CompositionBegan { id },
                ffi::MacImeDispatch::CompositionUpdated { preedit, .. } => {
                    ShellEvent::CompositionUpdated { id, text: preedit }
                }
                ffi::MacImeDispatch::CompositionEnded(text) => {
                    ShellEvent::CompositionEnded { id, text }
                }
                ffi::MacImeDispatch::CompositionCancelled => {
                    ShellEvent::CompositionCancelled { id }
                }
                ffi::MacImeDispatch::TextInput(text) => ShellEvent::TextInput { id, text },
                ffi::MacImeDispatch::Command { key, modifiers } => {
                    self.pending_key_modifiers
                        .push((id, Some(key), modifiers, true));
                    self.pending_native.push(NativeEvent::KeyPressed {
                        id,
                        key,
                        shift: modifiers.contains(KeyModifiers::SHIFT),
                    });
                    continue;
                }
            };
            self.pending_shell.push_back(event);
        }
        self.pending_ime_events.extend(ffi::take_ime_events());
    }

    /// Drain queued executable `NSAccessibilityCustomAction` invocations (stale IDs filtered).
    #[must_use]
    pub fn take_custom_ax_actions(&mut self) -> Vec<(forma_kernel::NodeId, String)> {
        let live: Vec<u64> = self.ax_elements.iter().map(|e| e.id).collect();
        let mut out = Vec::new();
        for (raw_id, action_name) in ffi::take_ax_custom_actions() {
            if let Some((node_id, _)) =
                crate::resolve_a11y_reverse_action(raw_id, &live, AxAction::Press)
            {
                out.push((node_id, action_name));
            }
        }
        out
    }

    /// 排空已触发的 VoiceOver 反向动作（已过滤过期节点 ID）。
    #[must_use]
    pub fn take_semantic_actions(&mut self) -> Vec<(forma_kernel::NodeId, AxAction)> {
        let live: Vec<u64> = self.ax_elements.iter().map(|e| e.id).collect();
        for (raw_id, action) in ffi::take_ax_actions() {
            if let Some(resolved) = crate::resolve_a11y_reverse_action(raw_id, &live, action) {
                self.pending_ax_actions.push(resolved);
            }
        }
        core::mem::take(&mut self.pending_ax_actions)
    }

    /// 排空已采集的 macOS IME 预编辑/提交/取消事件。
    #[must_use]
    pub fn take_ime_events(&mut self) -> Vec<ImeEvent> {
        self.drain_ime_dispatches();
        core::mem::take(&mut self.pending_ime_events)
    }

    /// 最近一次键盘事件携带的完整修饰键位掩码。
    #[must_use]
    pub const fn last_modifiers(&self) -> KeyModifiers {
        self.last_modifiers
    }

    /// 最近一次指针事件携带的按键。
    #[must_use]
    pub const fn last_pointer_button(&self) -> Option<PointerButton> {
        self.last_pointer_button
    }

    /// 排空逐事件保留的指针按键队列 `(window, button, x, y, pressed)`。
    pub fn take_pointer_button_events(&mut self) -> Vec<(WindowId, PointerButton, f32, f32, bool)> {
        core::mem::take(&mut self.pending_pointer_buttons)
    }

    /// 排空逐事件保留的键盘修饰键队列 `(window, key, modifiers, pressed)`。
    pub fn take_key_modifier_events(
        &mut self,
    ) -> Vec<(WindowId, Option<NativeKey>, KeyModifiers, bool)> {
        core::mem::take(&mut self.pending_key_modifiers)
    }

    /// 排空已触发的原生菜单命令 ID。
    #[must_use]
    pub fn take_menu_commands(&self) -> Vec<String> {
        ffi::take_menu_commands()
    }

    fn apply_backdrop_to_window(
        &mut self,
        id: WindowId,
        region: Rect,
        radius: f32,
        material: NativeBackdrop,
    ) -> bool {
        let Some(w) = self.windows.get_mut(&id.0) else {
            return false;
        };
        let ns_material = match material {
            NativeBackdrop::None => {
                if let Some(effect) = w.effect.take() {
                    effect.removeFromSuperview();
                }
                self.backdrop_full_windows.remove(&id.0);
                return true;
            }
            NativeBackdrop::Acrylic => NSVisualEffectMaterial::UnderWindowBackground,
            NativeBackdrop::Mica => NSVisualEffectMaterial::Sidebar,
        };
        let is_full = is_full_window_backdrop(region, w.width, w.height);
        let effect = match &w.effect {
            Some(effect) => {
                ffi::set_effect_autoresizing(effect, is_full);
                effect.clone()
            }
            None => {
                let effect = ffi::make_effect_view(self.mtm, ns_material, is_full);
                w.container.addSubview_positioned_relativeTo(
                    &effect,
                    NSWindowOrderingMode::Below,
                    Some(&w.view),
                );
                w.effect = Some(effect.clone());
                effect
            }
        };
        effect.setMaterial(ns_material);
        effect.setFrame(appkit_rect(region, w.height));
        if radius > 0.0 {
            ffi::set_rounded(&effect, radius);
        }
        if is_full {
            self.backdrop_full_windows.insert(id.0);
        } else {
            self.backdrop_full_windows.remove(&id.0);
        }
        true
    }

    /// 应用合成器背景意图到全部打开窗口(E-M12j)。
    pub fn apply_backdrop(&mut self, region: Rect, radius: f32, material: NativeBackdrop) -> bool {
        let ids: Vec<u64> = self.windows.keys().copied().collect();
        for id in ids {
            let _ = self.apply_backdrop_to_window(WindowId(id), region, radius, material);
        }
        true
    }

    /// 应用全局菜单树并绑定真实 [`ffi::FormaMenuTarget`] 回调。
    pub fn apply_menu(&mut self, tree: &forma_kernel::CommandTree) {
        let window_id = self.active.map_or(0, |w| w.0);
        let menu = ffi::build_menu(self.mtm, &self.menu_target, window_id, tree);
        self.app.setMainMenu(Some(&menu));
        self.menu_installed = true;
    }

    /// 检测当前 macOS 应用有效外观是否为深色模式。
    #[must_use]
    pub fn is_dark_mode(&self) -> bool {
        ffi::is_dark_mode(self.mtm)
    }

    /// 读取当前 macOS `NSWorkspace` 无障碍偏好快照。
    #[must_use]
    pub fn read_accessibility_snapshot(&self) -> crate::macos::bridge::SignalSnapshot {
        ffi::read_accessibility_snapshot(self.mtm)
    }

    /// 应用窗口壳层规格（标题、无边框/透明标题栏、拖拽区与背景材质）到当前活动窗口。
    pub fn apply_window_chrome(&mut self, spec: &forma_kernel::WindowChromeSpec) -> bool {
        let Some(id) = self.active else {
            return false;
        };
        if !self.is_open(id) {
            return false;
        }
        <Self as crate::shell::OsShell>::apply_window_chrome(self, id, spec).is_ok()
    }

    /// 应用一条 AccessKit 语义更新(通过共享解码器增量合并,保留未变更节点并处理 removed/focus)。
    pub fn apply_accesskit(&mut self, update: &forma_kernel::AccessKitTreeUpdate) {
        if let Some(decoded) = decode_tree_update(&update.serialized) {
            self.accesskit_snapshot = true;
            let prev_elements = self.ax_elements.clone();
            let prev_roles = self.ax_roles.clone();
            let prev_focus = self.ax_focus;
            for &removed in &decoded.removed {
                self.ax_roles.remove(&removed);
            }
            for node in &decoded.changed {
                self.ax_roles.insert(node.id, node.role);
            }
            merge_ax_update(
                &mut self.ax_elements,
                &mut self.ax_focus,
                &decoded,
                |n| AxElement {
                    id: n.id,
                    role: ax_role_string(n.role),
                    label: n.name.clone(),
                    states: ax_states_summary(n.states),
                    action: ax_intent_action(n.intent),
                    rect: n.rect,
                    live_region: n.live_region,
                    relations: n.relations_tuples(),
                    agent_actions: n.agent_action_tuples(),
                },
                |el| el.id,
            );
            let layout_changed = self.ax_elements != prev_elements || self.ax_roles != prev_roles;
            let focus_changed = self.ax_focus != prev_focus;
            let announcements: Vec<(String, LiveRegion)> = decoded
                .changed
                .iter()
                .filter(|n| n.live_region != LiveRegion::Off && !n.name.is_empty())
                .filter(|n| {
                    prev_elements
                        .iter()
                        .find(|prev| prev.id == n.id)
                        .is_none_or(|prev| prev.label != n.name)
                })
                .map(|n| (n.name.clone(), n.live_region))
                .collect();
            if layout_changed || focus_changed {
                self.attach_ax_children(layout_changed, focus_changed);
            }
            if let Some(id) = self.active
                && let Some(win) = self.windows.get(&id.0).filter(|w| w.open)
            {
                for (text, live) in announcements {
                    let priority = if live == LiveRegion::Assertive {
                        90
                    } else {
                        50
                    };
                    ffi::post_ax_announcement(&win.container, &text, priority);
                }
            }
        }
    }

    /// 最近一次 AccessKit 载荷是否成功通过解码(ADR-010 通路状态探针)。
    #[must_use]
    pub fn accesskit_live(&self) -> bool {
        self.accesskit_snapshot
    }

    /// AX 元素表快照(owned 返回)。
    #[must_use]
    pub fn accessibility_elements(&self) -> Vec<AxElement> {
        self.ax_elements.clone()
    }

    /// 当前无障碍焦点节点 ID。
    #[must_use]
    pub fn accessibility_focus(&self) -> Option<u64> {
        self.ax_focus
    }

    /// Queries the live AppKit `NSAccessibility` tree attached to `id`'s container view.
    ///
    /// Intentionally looks up `self.windows.get(&id.0)` without filtering on `win.open` so
    /// post-close queries verify cleanup returns an empty `Vec` (`SPEC-V5-05-R4`).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `id` is unknown or a child cannot be decoded.
    #[doc(hidden)]
    pub fn query_ns_accessibility_tree(
        &self,
        id: WindowId,
    ) -> Result<Vec<ffi::MacAxNodeSnapshot>, FormaError> {
        let win = self
            .windows
            .get(&id.0)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "窗口不存在".to_owned(),
            })?;
        ffi::snapshot_ax_children(&win.container)
    }

    /// Fires `accessibilityPerformPress` on the live `FormaAxElement` matching `identifier`.
    ///
    /// Raw actions remain queued until `resolve_a11y_reverse_action` validates them inside
    /// [`Self::take_semantic_actions`].
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if the window is closed/unknown, no matching
    /// `FormaAxElement` exists, or `accessibilityPerformPress` returns `false`.
    #[doc(hidden)]
    pub fn perform_ns_accessibility_press(
        &mut self,
        id: WindowId,
        identifier: &str,
    ) -> Result<(), FormaError> {
        let win = self.windows.get(&id.0).filter(|w| w.open).ok_or_else(|| {
            FormaError::InvalidOperation {
                reason: "窗口未打开".to_owned(),
            }
        })?;
        ffi::perform_ax_press_by_identifier(&win.container, identifier)
    }

    /// Fires the named `NSAccessibilityCustomAction` on the live `FormaAxElement` matching `identifier`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if the window is closed/unknown or the custom action is missing.
    #[doc(hidden)]
    pub fn perform_ns_accessibility_custom_action(
        &mut self,
        id: WindowId,
        identifier: &str,
        action_name: &str,
    ) -> Result<(), FormaError> {
        let win = self.windows.get(&id.0).filter(|w| w.open).ok_or_else(|| {
            FormaError::InvalidOperation {
                reason: "窗口未打开".to_owned(),
            }
        })?;
        ffi::perform_ax_custom_action_by_identifier(&win.container, identifier, action_name)
    }

    /// 把 `ax_elements` 挂到活动窗口容器，并按变化类型发布 VoiceOver 通知。
    fn attach_ax_children(&mut self, layout_changed: bool, focus_changed: bool) {
        let Some(id) = self.active else {
            return;
        };
        let Some(win) = self.windows.get(&id.0).filter(|w| w.open) else {
            return;
        };
        let frame = win.window.convertRectToScreen(win.container.bounds());
        let elements = build_ax_elements(
            self.mtm,
            &win.container,
            &self.ax_elements,
            &self.ax_roles,
            self.ax_focus,
            frame,
        );
        ffi::set_accessibility_children(&win.container, &elements);
        if layout_changed {
            ffi::post_ax_layout_changed(&win.container);
        }
        if focus_changed {
            let focused_el = self
                .ax_focus
                .and_then(|focused_id| self.ax_elements.iter().position(|e| e.id == focused_id))
                .and_then(|idx| elements.get(idx))
                .map(Retained::as_ref);
            ffi::post_ax_focus_changed(&win.container, focused_el);
        }
    }

    /// 窗口内部状态(测试与诊断只读入口)。
    #[must_use]
    pub fn window_state(&self, id: WindowId) -> Option<&MacWindow> {
        self.windows.get(&id.0)
    }

    /// 取走累积的 [`NativeEvent`] 输入事件(翻译自 AppKit 事件)。
    pub fn take_native(&mut self) -> Vec<NativeEvent> {
        core::mem::take(&mut self.pending_native)
    }

    /// 轮询 OS 事件队列,翻译为 ShellEvent 与输入事件。
    fn pump_os(&mut self) {
        for _ in 0..200 {
            let Some(event) = ffi::next_event(&self.app, 0.002) else {
                break;
            };
            ffi::clear_consumed_keydown();
            ffi::send_event(&self.app, &event);
            let consumed_keydown =
                ffi::event_type(&event) == NSEventType::KeyDown && ffi::take_consumed_keydown();
            self.drain_ime_dispatches();
            if consumed_keydown {
                self.last_modifiers = ffi::event_modifiers(&event);
                continue;
            }
            self.translate(&event);
        }
        self.drain_ime_dispatches();
        self.drain_raw_drag_drop_events();
        self.detect_window_changes();
    }

    fn drain_raw_drag_drop_events(&mut self) {
        let ids: Vec<u64> = self.windows.keys().copied().collect();
        for win_id in ids {
            let raw = ffi::take_drag_drop_events_for_window(win_id);
            if raw.is_empty() {
                continue;
            }
            let tracker = self.drag_trackers.entry(win_id).or_default();
            for ev in raw {
                let _ = tracker.push(ev);
            }
        }
    }

    /// 读取系统富剪贴板载荷（`NSPasteboard::generalPasteboard`）。
    #[must_use]
    pub fn read_clipboard_payload(&self) -> Option<ClipboardPayload> {
        ffi::read_pasteboard_payload(self.mtm)
    }

    /// 写入系统富剪贴板载荷（`NSPasteboard::generalPasteboard`）。
    ///
    /// # Errors
    /// 载荷非法或 AppKit 写入失败时返回 [`FormaError`]。
    pub fn write_clipboard_payload(
        &mut self,
        payload: &ClipboardPayload,
    ) -> Result<(), FormaError> {
        ffi::write_pasteboard_payload(self.mtm, payload)
    }

    /// 排空指定窗口的跨应用拖放事件（按窗口 ID 隔离）。
    pub fn drain_drag_drop_events(&mut self, id: WindowId) -> Vec<DragDropEvent> {
        self.drain_raw_drag_drop_events();
        self.drag_trackers
            .get_mut(&id.0)
            .map(crate::common::drag_drop::DragDropTracker::drain)
            .unwrap_or_default()
    }

    /// Constructs and translates a live AppKit `NSEvent` into `pending_native` (for `tests/macos_main_thread.rs`).
    #[doc(hidden)]
    pub fn translate_mouse_event_for_test(
        &mut self,
        is_down: bool,
        x: f64,
        y: f64,
        pressure: f32,
    ) -> bool {
        let ev_type = if is_down {
            NSEventType::LeftMouseDown
        } else {
            NSEventType::MouseMoved
        };
        let Some(event) = ffi::make_mouse_event_for_test(ev_type, x, y, pressure) else {
            return false;
        };
        self.translate(&event);
        true
    }

    fn translate(&mut self, event: &objc2_app_kit::NSEvent) {
        let target_id = ffi::event_window(event, self.mtm)
            .and_then(|ev_win| {
                self.windows
                    .iter()
                    .find(|(_, w)| {
                        w.open
                            && core::ptr::eq(Retained::as_ptr(&w.window), Retained::as_ptr(&ev_win))
                    })
                    .map(|(&raw, _)| WindowId(raw))
            })
            .or(self.active);
        let Some(id) = target_id else {
            return;
        };
        let Some(window) = self.windows.get_mut(&id.0) else {
            return;
        };
        let height = window.height;
        let (x, y_up) = ffi::event_point(event);
        let y = height - y_up;
        let mods = ffi::event_modifiers(event);
        let structured_mods = Modifiers::from_key_modifiers(mods);
        let make_sample = |button: Option<PointerButton>, x: f32, y: f32| {
            let (tilt_x, tilt_y) = ffi::event_tilt(event);
            PointerSample {
                pointer_id: 0,
                kind: ffi::event_pointer_kind(event),
                button,
                buttons_mask: ffi::event_buttons_mask(),
                x,
                y,
                pressure: ffi::event_pressure(event),
                tilt_x,
                tilt_y,
                twist: ffi::event_rotation(event),
            }
            .sanitized()
        };
        let native = match ffi::event_type(event) {
            NSEventType::LeftMouseDown
            | NSEventType::RightMouseDown
            | NSEventType::OtherMouseDown => {
                if ffi::event_type(event) == NSEventType::LeftMouseDown
                    && let Some((spec, interactive_rects)) = self.chrome_specs.get(&id.0)
                {
                    let size = forma_kernel::Size {
                        width: window.width,
                        height: window.height,
                    };
                    if forma_kernel::resolve_chrome_hit_zone(spec, size, (x, y), interactive_rects)
                        == forma_kernel::ChromeHitZone::Drag
                    {
                        ffi::perform_window_drag(&window.window, event);
                        return;
                    }
                }
                let button = ffi::event_button(event);
                if ffi::event_type(event) == NSEventType::LeftMouseDown {
                    use objc2::Message as _;
                    self.last_mouse_down_event = Some((id, event.retain()));
                }
                self.last_pointer_button = Some(button);
                self.pending_pointer_buttons.push((id, button, x, y, true));
                Some(NativeEvent::Pointer {
                    id,
                    event_type: EventType::PointerDown,
                    sample: make_sample(Some(button), x, y),
                    modifiers: structured_mods,
                })
            }
            NSEventType::LeftMouseUp | NSEventType::RightMouseUp | NSEventType::OtherMouseUp => {
                if ffi::event_type(event) == NSEventType::LeftMouseUp {
                    self.last_mouse_down_event = None;
                }
                let button = ffi::event_button(event);
                self.last_pointer_button = Some(button);
                self.pending_pointer_buttons.push((id, button, x, y, false));
                Some(NativeEvent::Pointer {
                    id,
                    event_type: EventType::PointerUp,
                    sample: make_sample(Some(button), x, y),
                    modifiers: structured_mods,
                })
            }
            NSEventType::LeftMouseDragged
            | NSEventType::RightMouseDragged
            | NSEventType::OtherMouseDragged
            | NSEventType::MouseMoved => Some(NativeEvent::Pointer {
                id,
                event_type: EventType::PointerMove,
                sample: make_sample(None, x, y),
                modifiers: structured_mods,
            }),
            NSEventType::ScrollWheel => Some(NativeEvent::Scroll {
                id,
                x,
                y,
                delta: ScrollDelta {
                    dx: ffi::event_scroll_x(event),
                    dy: ffi::event_scroll_y_canonical(event),
                    phase: ffi::event_scroll_phase(event),
                },
                modifiers: structured_mods,
            }),
            NSEventType::KeyDown => {
                let mods = ffi::event_modifiers(event);
                self.last_modifiers = mods;
                let mapped = map_key(event);
                self.pending_key_modifiers.push((id, mapped, mods, true));
                if let Some(key) = mapped {
                    Some(NativeEvent::KeyPressed {
                        id,
                        key,
                        shift: ffi::event_shift(event),
                    })
                } else if should_emit_text_input(mods) {
                    // 使用 characters() 处理 Shift 与死键组合;Cmd/Ctrl 快捷键不得注入文本。
                    let chars = ffi::event_key_chars(event).unwrap_or_default();
                    if !chars.is_empty() && chars != " " && !chars.chars().all(char::is_control) {
                        self.pending_shell
                            .push_back(ShellEvent::TextInput { id, text: chars });
                    }
                    None
                } else {
                    None
                }
            }
            NSEventType::KeyUp => {
                let mods = ffi::event_modifiers(event);
                self.last_modifiers = mods;
                let mapped = map_key(event);
                self.pending_key_modifiers.push((id, mapped, mods, false));
                mapped.map(|key| NativeEvent::KeyReleased {
                    id,
                    key,
                    shift: ffi::event_shift(event),
                })
            }
            _ => None,
        };
        if let Some(native) = native {
            self.pending_native.push(native);
        }
    }

    /// 检测窗口可见性、焦点(`isKeyWindow`)与尺寸变化,同步 `self.active`。
    fn detect_window_changes(&mut self) {
        let mut new_key_window = None;
        let mut closed_ids = Vec::new();
        for (raw, window) in &mut self.windows {
            if !window.open {
                continue;
            }
            let id = WindowId(*raw);
            let visible = ffi::window_visible(&window.window);
            let miniaturized = ffi::window_miniaturized(&window.window);
            let app_hidden = ffi::app_hidden(&self.app);
            if should_treat_as_closed(visible, miniaturized, app_hidden) {
                // 先释放 GPU surface、效果视图与菜单项,避免外部关窗后残留 swapchain 或悬垂回调。
                #[cfg(feature = "gpu")]
                {
                    window.gpu_backend = None;
                }
                if let Some(effect) = window.effect.take() {
                    effect.removeFromSuperview();
                }
                ffi::set_accessibility_children(&window.container, &[]);
                ffi::clear_menu_for_window(*raw);
                window.open = false;
                window.focused = false;
                closed_ids.push(*raw);
                if self.active == Some(id) {
                    self.active = None;
                }
                self.pending_shell
                    .push_back(ShellEvent::CloseRequested { id });
                continue;
            }
            let is_key = ffi::window_is_key(&window.window);
            if is_key != window.focused {
                window.focused = is_key;
                self.pending_shell.push_back(ShellEvent::FocusChanged {
                    id,
                    focused: is_key,
                });
            }
            if is_key {
                new_key_window = Some(id);
            }
            let scale = ffi::window_backing_scale(&window.window);
            let scale_changed = (scale - window.scale).abs() > f32::EPSILON;
            if scale_changed {
                window.scale = scale;
            }
            let frame = window.window.frame();
            let content = window.window.contentRectForFrameRect(frame);
            let width = content.size.width as f32;
            let height = content.size.height as f32;
            let size_changed =
                (width - window.width).abs() > 0.5 || (height - window.height).abs() > 0.5;
            if size_changed || scale_changed {
                window.width = width;
                window.height = height;
                if size_changed
                    && self.backdrop_full_windows.contains(raw)
                    && let Some(effect) = window.effect.as_ref()
                {
                    effect.setFrame(appkit_rect(
                        Rect {
                            x: 0.0,
                            y: 0.0,
                            width,
                            height,
                        },
                        height,
                    ));
                }
                let (phys_w, phys_h) = ffi::physical_dims(width, height, window.scale);
                if let Some(layer) = window.gpu_layer.as_ref() {
                    ffi::set_layer_drawable_size(layer, f64::from(phys_w), f64::from(phys_h));
                    #[cfg(feature = "gpu")]
                    if scale_changed {
                        ffi::set_layer_contents_scale(layer, f64::from(window.scale));
                    }
                }
                #[cfg(feature = "gpu")]
                if let Some(backend) = window.gpu_backend.as_mut() {
                    let bw = (phys_w as u32).min(u32::from(u16::MAX)) as u16;
                    let bh = (phys_h as u32).min(u32::from(u16::MAX)) as u16;
                    backend.resize(bw, bh);
                }
                if size_changed {
                    self.pending_shell.push_back(ShellEvent::Resized {
                        id,
                        width: width.round().max(1.0) as u32,
                        height: height.round().max(1.0) as u32,
                        scale_factor: window.scale,
                    });
                } else {
                    self.pending_shell.push_back(ShellEvent::ScaleChanged {
                        id,
                        scale_factor: window.scale,
                    });
                }
            }
        }
        if !closed_ids.is_empty() {
            let any_open = self.windows.values().any(|w| w.open);
            for raw in closed_ids {
                self.backdrop_full_windows.remove(&raw);
                ffi::clear_ime_state_for_window(raw, !any_open);
            }
        }
        if let Some(key_id) = new_key_window {
            self.active = Some(key_id);
        }
    }

    /// 已挂金属层的窗口数。
    #[must_use]
    pub fn gpu_attached_windows(&self) -> usize {
        self.windows
            .values()
            .filter(|w| w.gpu_layer.is_some())
            .count()
    }

    /// 返回指定窗口 GPU 交换链因瞬态 `Occluded` / `Timeout` 跳过的呈现帧累计次数。
    #[must_use]
    pub fn gpu_skipped_present_count(&self, window: WindowId) -> u64 {
        #[cfg(feature = "gpu")]
        {
            self.windows
                .get(&window.0)
                .and_then(|w| w.gpu_backend.as_ref())
                .map_or(0, forma_render::GpuWindowBackend::skipped_present_count)
        }
        #[cfg(not(feature = "gpu"))]
        {
            let _ = window;
            0
        }
    }

    /// Returns the raw kernel `Role as u8` recorded for `node_id` (for `tests/macos_main_thread.rs`).
    #[doc(hidden)]
    #[must_use]
    pub fn ax_role_for_node(&self, node_id: u64) -> Option<u8> {
        self.ax_roles.get(&node_id).copied()
    }

    /// Attaches a `CAMetalLayer` sized via `ffi::physical_dims` and scaled via
    /// `ffi::set_layer_contents_scale` to `id` (for `tests/macos_main_thread.rs`).
    #[cfg(feature = "gpu")]
    #[doc(hidden)]
    pub fn attach_gpu_layer_for_test(&mut self, id: WindowId) -> bool {
        let Some(window) = self.windows.get_mut(&id.0) else {
            return false;
        };
        let (phys_w, phys_h) = ffi::physical_dims(window.width, window.height, window.scale);
        let layer = ffi::make_metal_layer(f64::from(phys_w), f64::from(phys_h));
        ffi::set_layer_contents_scale(&layer, f64::from(window.scale));
        ffi::attach_layer(&window.view, &layer);
        window.gpu_layer = Some(layer);
        true
    }

    /// Clears `gpu_layer` (and `gpu_backend` when `feature = "gpu"`) on `id`
    /// (for `tests/macos_main_thread.rs`).
    #[doc(hidden)]
    pub fn clear_gpu_for_test(&mut self, id: WindowId) -> bool {
        let Some(window) = self.windows.get_mut(&id.0) else {
            return false;
        };
        window.gpu_layer = None;
        #[cfg(feature = "gpu")]
        {
            window.gpu_backend = None;
        }
        true
    }

    /// 把一帧提交到指定窗口(GPU 优先,CPU 使用 `NSBitmapImageRep` 直贴 RGBA8)。
    fn blit(&mut self, id: WindowId, frame: &PixelBuffer) -> Result<(), FormaError> {
        #[cfg(feature = "gpu")]
        let fallback_cpu = self.gpu_fallback_cpu;
        #[cfg(feature = "gpu")]
        let mut gpu_attach_failed = false;
        #[cfg(feature = "gpu")]
        let mut gpu_present_failure: Option<bool> = None;
        #[cfg(feature = "gpu")]
        let mut gpu_present_ok = false;
        let window = self
            .windows
            .get_mut(&id.0)
            .filter(|w| w.open)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "窗口未打开或已关闭".to_owned(),
            })?;
        #[cfg(feature = "gpu")]
        if window.gpu_layer.is_some() && !fallback_cpu {
            let (phys_w, phys_h) = ffi::physical_dims(window.width, window.height, window.scale);
            let target_w = (phys_w as u32).min(u32::from(u16::MAX)) as u16;
            let target_h = (phys_h as u32).min(u32::from(u16::MAX)) as u16;
            let dims_match =
                frame.width == u32::from(target_w) && frame.height == u32::from(target_h);
            if dims_match {
                if window.gpu_backend.is_none() {
                    let layer =
                        window
                            .gpu_layer
                            .as_ref()
                            .ok_or_else(|| FormaError::InvalidOperation {
                                reason: String::from("GPU 分派竞态:金属层已撤下"),
                            })?;
                    let config = ffi::window_gpu_config(&window.window);
                    match ffi::attach_gpu_window(layer, target_w, target_h, config) {
                        Ok(mut backend) => {
                            ffi::configure_metal_layer_color_space(
                                layer,
                                backend.effective_color_space(),
                            );
                            window.gpu_recovery_gen = backend.recovery_generation();
                            for (&font_id, bytes) in &self.registered_fonts {
                                backend
                                    .register_font_bytes(font_id, std::sync::Arc::clone(bytes))?;
                            }
                            window.gpu_backend = Some(backend);
                        }
                        Err(_) => {
                            gpu_attach_failed = true;
                        }
                    }
                }
                let damage = window.pending_damage.take();
                if let Some(backend) = window.gpu_backend.as_mut() {
                    let ok = match damage.as_deref() {
                        Some(rects) => backend.present_bitmap_damaged(frame, rects).is_ok(),
                        None => backend.present_bitmap(frame).is_ok(),
                    };
                    if backend.recovery_generation() != window.gpu_recovery_gen {
                        if let Some(layer) = window.gpu_layer.as_ref() {
                            ffi::configure_metal_layer_color_space(
                                layer,
                                backend.effective_color_space(),
                            );
                        }
                        window.gpu_recovery_gen = backend.recovery_generation();
                    }
                    if ok {
                        gpu_present_ok = true;
                    } else {
                        let exhausted = backend.device_recovery_state()
                            == forma_render::DeviceRecoveryState::FailedFallbackCpu;
                        window.gpu_backend = None;
                        gpu_present_failure = Some(exhausted);
                    }
                }
            } else {
                // Skip GPU bitmap attach when caller frame size does not match Retina physical dims.
                let _ = window.pending_damage.take();
            }
        }
        #[cfg(feature = "gpu")]
        if gpu_present_ok {
            self.consecutive_gpu_failures = 0;
            return Ok(());
        }
        #[cfg(feature = "gpu")]
        if gpu_attach_failed {
            crate::common::record_gpu_surface_failure(
                &mut self.consecutive_gpu_failures,
                &mut self.gpu_fallback_cpu,
                false,
            );
        } else if let Some(exhausted) = gpu_present_failure {
            crate::common::record_gpu_surface_failure(
                &mut self.consecutive_gpu_failures,
                &mut self.gpu_fallback_cpu,
                exhausted,
            );
        }
        let win_w = if window.width.is_finite() {
            window.width.round().max(0.0) as u32
        } else {
            0
        };
        let win_h = if window.height.is_finite() {
            window.height.round().max(0.0) as u32
        } else {
            0
        };
        ffi::show_rgba(
            &window.view,
            &window.window,
            frame,
            win_w,
            win_h,
            window.scale,
        )
    }
}

impl MacSurface {
    fn drain_tray_removals(&mut self) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let ids: Vec<u64> = self
            .pending_tray_removals
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for id in ids {
            if let Some(tray) = self.tray_items.remove(&id) {
                ffi::remove_status_item(mtm, self.surface_id, id, &tray);
            }
        }
        let hk_ids: Vec<u64> = self
            .pending_hotkey_removals
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for id in hk_ids {
            if let Some((hk_ref, carbon_id)) = self.hotkey_items.remove(&id) {
                self.hotkey_carbon_to_surface.remove(&carbon_id);
                ffi::unregister_global_hotkey(mtm, hk_ref);
            }
        }
    }
}

impl Drop for MacSurface {
    fn drop(&mut self) {
        self.drain_tray_removals();
        if let Some(mtm) = MainThreadMarker::new() {
            for (id, tray) in core::mem::take(&mut self.tray_items) {
                ffi::remove_status_item(mtm, self.surface_id, id, &tray);
            }
            for (_id, (hk_ref, _carbon_id)) in core::mem::take(&mut self.hotkey_items) {
                ffi::unregister_global_hotkey(mtm, hk_ref);
            }
            self.hotkey_carbon_to_surface.clear();
        }
        // `apply_menu` uses window id 0 when no active window is selected.
        ffi::clear_menu_for_window(0);
        let on_main = MainThreadMarker::new().is_some();
        let total = self.windows.len();
        for (idx, (&window_id, window)) in self.windows.iter().enumerate() {
            if on_main {
                ffi::set_accessibility_children(&window.container, &[]);
            }
            ffi::clear_menu_for_window(window_id);
            ffi::clear_ime_state_for_window(window_id, idx + 1 == total);
            ffi::clear_drag_drop_events_for_window(window_id);
        }
        ffi::remove_tray_shell_events_for_surface(self.surface_id);
        if self.menu_installed && on_main {
            // Detach main menu before `menu_target` drops so menu items cannot target freed memory.
            self.app.setMainMenu(None);
        }
    }
}

impl Surface for MacSurface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        let id = ffi::alloc_window_id();
        let (window, container, view) = ffi::make_window(
            self.mtm,
            id,
            &spec.title,
            spec.width as f32,
            spec.height as f32,
        )?;
        let scale =
            ffi::resolve_scale_factor(ffi::window_backing_scale_raw(&window), spec.scale_factor);
        #[cfg(any(feature = "cpu", feature = "gpu"))]
        let gpu_layer = if forma_render::gpu_env_requested() {
            let (phys_w, phys_h) = ffi::physical_dims(spec.width as f32, spec.height as f32, scale);
            let layer = ffi::make_metal_layer(f64::from(phys_w), f64::from(phys_h));
            #[cfg(feature = "gpu")]
            ffi::set_layer_contents_scale(&layer, f64::from(scale));
            ffi::attach_layer(&view, &layer);
            Some(layer)
        } else {
            None
        };
        #[cfg(not(any(feature = "cpu", feature = "gpu")))]
        let gpu_layer = None;
        let focused = ffi::window_is_key(&window);
        self.windows.insert(
            id,
            MacWindow {
                window,
                container,
                view,
                effect: None,
                gpu_layer,
                #[cfg(feature = "gpu")]
                gpu_backend: None,
                #[cfg(feature = "gpu")]
                gpu_recovery_gen: 0,
                width: spec.width as f32,
                height: spec.height as f32,
                scale,
                focused,
                open: true,
                pending_damage: None,
            },
        );
        let window_id = WindowId(id);
        self.active = Some(window_id);
        self.pending_shell
            .push_back(ShellEvent::Opened { id: window_id });
        Ok(window_id)
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        use crate::VsyncDriver;

        self.drain_tray_removals();
        if let Some(ts) = self.vsync_driver_mut().poll_tick_ns() {
            self.last_vsync_ns = Some(ts);
        }
        // Non-blocking atomic store in `cv_display_link_request_frame`.
        self.vsync_driver_mut().request_next_tick();
        self.pump_os();
        for carbon_id in ffi::drain_hotkey_events() {
            if let Some(&surface_id) = self.hotkey_carbon_to_surface.get(&carbon_id) {
                if self.pending_hotkey_triggers.len() >= 256 {
                    let _ = self.pending_hotkey_triggers.pop_front();
                }
                self.pending_hotkey_triggers.push_back(surface_id);
            }
        }
        self.pending_shell.drain(..).collect()
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        if !self.windows.contains_key(&id.0) {
            return Err(FormaError::InvalidOperation {
                reason: "窗口未打开".to_owned(),
            });
        }
        // Cascade-close child NSPanel popups in LIFO order before closing the owner window.
        if let Some(children) = self.popup_children.remove(&id.0) {
            for child in children.into_iter().rev() {
                if self.windows.get(&child.0).is_some_and(|w| w.open) {
                    let _ = self.close(child);
                }
            }
        }
        for list in self.popup_children.values_mut() {
            list.retain(|child| *child != id);
        }
        let Some(window) = self.windows.get_mut(&id.0) else {
            return Err(FormaError::InvalidOperation {
                reason: "窗口未打开".to_owned(),
            });
        };
        let mut closed = false;
        if window.open {
            // 先释放 GPU surface 与效果视图,再关闭持有 CAMetalLayer 的原生窗口。
            #[cfg(feature = "gpu")]
            {
                window.gpu_backend = None;
            }
            if let Some(effect) = window.effect.take() {
                effect.removeFromSuperview();
            }
            ffi::set_accessibility_children(&window.container, &[]);
            ffi::window_close(&window.window);
            ffi::clear_menu_for_window(id.0);
            window.open = false;
            window.focused = false;
            closed = true;
        }
        if closed {
            let any_open = self.windows.values().any(|w| w.open);
            ffi::clear_ime_state_for_window(id.0, !any_open);
            ffi::clear_drag_drop_events_for_window(id.0);
            self.drag_trackers.remove(&id.0);
            self.active_drag_sources.remove(&id.0);
            if self
                .last_mouse_down_event
                .as_ref()
                .is_some_and(|(w, _)| *w == id)
            {
                self.last_mouse_down_event = None;
            }
            self.chrome_specs.remove(&id.0);
            self.backdrop_full_windows.remove(&id.0);
        }
        if self.active == Some(id) {
            self.active = self
                .windows
                .iter()
                .find(|(_, w)| w.open)
                .map(|(&raw, _)| WindowId(raw));
        }
        self.pending_shell
            .push_back(ShellEvent::CloseRequested { id });
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let window = self
            .windows
            .get(&id.0)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "窗口未打开".to_owned(),
            })?;
        ffi::window_set_title(&window.window, title);
        Ok(())
    }

    fn update_ime_hit_test(
        &mut self,
        id: WindowId,
        snapshot: Option<forma_runtime::ImeHitTestSnapshot>,
    ) {
        ffi::set_ime_hit_test_for_window(id.0, snapshot);
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        if !self.windows.contains_key(&id.0) {
            return Err(FormaError::InvalidOperation {
                reason: "窗口未打开".to_owned(),
            });
        }
        self.pending_shell
            .push_back(ShellEvent::RedrawRequested { id });
        Ok(())
    }

    fn size(&self, id: WindowId) -> Option<Size<f32>> {
        self.windows.get(&id.0).map(|w| Size {
            width: w.width,
            height: w.height,
        })
    }

    fn scale_factor(&self, id: WindowId) -> Option<f32> {
        self.windows.get(&id.0).map(|w| w.scale)
    }

    fn is_open(&self, id: WindowId) -> bool {
        self.windows.get(&id.0).is_some_and(|w| w.open)
    }

    fn capabilities(&self) -> PlatformCapabilities {
        let mut base = PlatformCapabilities::PRESENT_PIXELS
            | PlatformCapabilities::MULTI_WINDOW
            | PlatformCapabilities::IME
            | PlatformCapabilities::ACCESSIBILITY
            | PlatformCapabilities::NATIVE_MENU
            | PlatformCapabilities::CLIPBOARD
            | PlatformCapabilities::CURSOR
            | PlatformCapabilities::WINDOW_CHROME
            | PlatformCapabilities::NATIVE_POPUP
            | PlatformCapabilities::FILE_DIALOG
            | PlatformCapabilities::GLOBAL_HOTKEY
            | PlatformCapabilities::SYSTEM_TRAY;
        if ffi::notifications_available() {
            base |= PlatformCapabilities::NOTIFICATIONS;
        }
        if cfg!(feature = "gpu") {
            base | PlatformCapabilities::GPU_SURFACE
        } else {
            base
        }
    }

    fn set_cursor(&mut self, id: WindowId, cursor: CursorIcon) -> Result<(), FormaError> {
        if !self.windows.contains_key(&id.0) {
            return Err(FormaError::InvalidOperation {
                reason: "窗口未打开".to_owned(),
            });
        }
        ffi::set_cursor(self.mtm, cursor);
        Ok(())
    }
}

impl crate::shell::OsShell for MacSurface {
    fn apply_window_chrome(
        &mut self,
        window: WindowId,
        spec: &forma_kernel::WindowChromeSpec,
    ) -> Result<(), FormaError> {
        let Some(win) = self.windows.get(&window.0) else {
            return Err(FormaError::InvalidOperation {
                reason: "窗口未打开".to_owned(),
            });
        };
        if !win.open {
            return Err(FormaError::InvalidOperation {
                reason: "窗口已关闭".to_owned(),
            });
        }
        let (width, height) = (win.width, win.height);
        ffi::apply_window_chrome_flags(&win.window, spec);
        self.set_title(window, &spec.title)?;
        let _ = self.apply_backdrop_to_window(
            window,
            Rect {
                x: 0.0,
                y: 0.0,
                width,
                height,
            },
            0.0,
            spec.backdrop,
        );
        let entry = self
            .chrome_specs
            .entry(window.0)
            .or_insert_with(|| (spec.clone(), Vec::new()));
        entry.0 = spec.clone();
        Ok(())
    }

    fn set_chrome_interactive_rects(
        &mut self,
        window: WindowId,
        rects: &[forma_kernel::Rect],
    ) -> Result<(), FormaError> {
        if !self.windows.get(&window.0).is_some_and(|w| w.open) {
            return Err(FormaError::InvalidOperation {
                reason: "窗口未打开".to_owned(),
            });
        }
        let entry = self
            .chrome_specs
            .entry(window.0)
            .or_insert_with(|| (forma_kernel::WindowChromeSpec::default(), Vec::new()));
        entry.1 = rects.to_vec();
        Ok(())
    }

    fn open_popup(
        &mut self,
        parent: WindowId,
        spec: &crate::shell::NativePopupSpec,
    ) -> Result<crate::shell::NativePopupHandle, FormaError> {
        let Some(parent_win) = self.windows.get(&parent.0).filter(|w| w.open) else {
            return Err(FormaError::InvalidOperation {
                reason: "父窗口未打开".to_owned(),
            });
        };
        let parent_frame = parent_win.window.frame();
        let x = parent_frame.origin.x + f64::from(spec.anchor.x);
        let y = parent_frame.origin.y + parent_frame.size.height
            - f64::from(spec.anchor.y + spec.anchor.height + spec.height as f32);
        let scale = parent_win.scale;
        let id = ffi::alloc_window_id();
        let (window, container, view) =
            ffi::create_popup_panel(self.mtm, id, spec.width as f32, spec.height as f32, x, y)?;
        self.windows.insert(
            id,
            MacWindow {
                #[cfg(feature = "gpu")]
                gpu_backend: None,
                #[cfg(feature = "gpu")]
                gpu_recovery_gen: 0,
                window,
                container,
                view,
                effect: None,
                gpu_layer: None,
                width: spec.width as f32,
                height: spec.height as f32,
                scale,
                focused: false,
                open: true,
                pending_damage: None,
            },
        );
        let popup_id = WindowId(id);
        self.popup_children
            .entry(parent.0)
            .or_default()
            .push(popup_id);
        Ok(crate::shell::NativePopupHandle {
            window: popup_id,
            parent,
        })
    }

    fn create_tray(
        &mut self,
        spec: &crate::shell::TraySpec,
    ) -> Result<crate::shell::TrayHandle, FormaError> {
        let id = self.next_shell_id;
        let tray = ffi::create_status_item(self.mtm, self.surface_id, id, spec)?;
        self.next_shell_id = self.next_shell_id.saturating_add(1);
        self.tray_items.insert(id, tray);
        Ok(crate::shell::TrayHandle::new(
            id,
            Some(std::sync::Arc::clone(&self.pending_tray_removals)),
        ))
    }

    fn remove_tray(&mut self, mut handle: crate::shell::TrayHandle) -> Result<(), FormaError> {
        let id = handle.id();
        if let Some(tray) = self.tray_items.remove(&id) {
            ffi::remove_status_item(self.mtm, self.surface_id, id, &tray);
        }
        handle.mark_removed();
        Ok(())
    }

    fn save_file_dialog(
        &mut self,
        authorized: bool,
        spec: &crate::shell::SaveFileDialogSpec,
    ) -> Result<Option<String>, FormaError> {
        if !authorized {
            return Err(forma_runtime::capability_denied(
                "file_dialog",
                "save file dialog denied for unauthorized context",
            ));
        }
        spec.validate()?;
        Ok(ffi::run_save_panel_dialog(self.mtm, spec))
    }

    fn register_global_hotkey(
        &mut self,
        spec: &crate::shell::GlobalHotkeySpec,
    ) -> Result<crate::shell::GlobalHotkeyHandle, FormaError> {
        spec.validate()?;
        let carbon_id = self.next_carbon_hotkey_id;
        let hk_ref = ffi::register_global_hotkey(self.mtm, carbon_id, &spec.shortcut)?;
        let id = self.next_shell_id;
        self.next_shell_id = self.next_shell_id.saturating_add(1);
        self.next_carbon_hotkey_id = self.next_carbon_hotkey_id.wrapping_add(1).max(1);
        self.hotkey_items.insert(id, (hk_ref, carbon_id));
        self.hotkey_carbon_to_surface.insert(carbon_id, id);
        Ok(crate::shell::GlobalHotkeyHandle::new(
            id,
            spec.shortcut.clone(),
            Some(std::sync::Arc::clone(&self.pending_hotkey_removals)),
        ))
    }

    fn unregister_global_hotkey(
        &mut self,
        mut handle: crate::shell::GlobalHotkeyHandle,
    ) -> Result<(), FormaError> {
        let id = handle.id();
        if let Some((hk_ref, carbon_id)) = self.hotkey_items.remove(&id) {
            self.hotkey_carbon_to_surface.remove(&carbon_id);
            ffi::unregister_global_hotkey(self.mtm, hk_ref);
        }
        handle.mark_removed();
        Ok(())
    }

    fn send_notification(
        &mut self,
        spec: &crate::shell::NotificationSpec,
    ) -> Result<(), FormaError> {
        ffi::send_notification(self.mtm, spec)
    }

    fn query_permission(
        &self,
        kind: crate::shell::PermissionKind,
    ) -> Result<crate::shell::PermissionStatus, FormaError> {
        match kind {
            crate::shell::PermissionKind::Notifications => {
                ffi::query_notification_permission(self.mtm)
            }
            other => Err(forma_runtime::capability_denied(
                "permissions",
                format!("macOS permission query unsupported for {other:?}"),
            )),
        }
    }

    fn request_permission(
        &mut self,
        kind: crate::shell::PermissionKind,
    ) -> Result<crate::shell::PermissionStatus, FormaError> {
        match kind {
            crate::shell::PermissionKind::Notifications => {
                ffi::request_notification_permission(self.mtm)
            }
            other => Err(forma_runtime::capability_denied(
                "permissions",
                format!("macOS permission request unsupported for {other:?}"),
            )),
        }
    }

    /// Forwarded from `NSApplicationDelegate::application:openURLs:`; validates URI syntax
    /// and queues [`crate::shell::ShellEvent::DeepLinkOpened`].
    fn dispatch_deep_link(&mut self, uri: &str) -> Result<(), FormaError> {
        crate::shell::enqueue_deep_link(&mut self.pending_shell_events, uri)
    }

    fn start_drag(
        &mut self,
        window: WindowId,
        payload: &forma_kernel::ClipboardPayload,
    ) -> Result<(), FormaError> {
        crate::common::drag_drop::validate_outbound_drag_payload(payload)?;
        let Some(mac_win) = self.windows.get(&window.0) else {
            return Err(forma_runtime::capability_denied(
                "drag_drop",
                "macOS window not open for outbound drag",
            ));
        };
        if !mac_win.open {
            return Err(forma_runtime::capability_denied(
                "drag_drop",
                "macOS window closed for outbound drag",
            ));
        }
        let Some((ev_win, event)) = self.last_mouse_down_event.as_ref() else {
            return Err(forma_runtime::capability_denied(
                "drag_drop",
                "no active LeftMouseDown NSEvent for outbound drag",
            ));
        };
        let win_matches = *ev_win == window
            && event
                .window(self.mtm)
                .is_some_and(|ew| Retained::as_ptr(&ew) == Retained::as_ptr(&mac_win.window));
        if !win_matches {
            return Err(forma_runtime::capability_denied(
                "drag_drop",
                "active LeftMouseDown NSEvent does not belong to target window",
            ));
        }
        let source = ffi::start_dragging_session(self.mtm, &mac_win.container, event, payload)?;
        let bucket = self.active_drag_sources.entry(window.0).or_default();
        bucket.retain(|s| !s.is_ended());
        bucket.push(source);
        Ok(())
    }

    fn drain_shell_events(&mut self) -> Vec<crate::shell::ShellEvent> {
        let mut events = ffi::drain_tray_shell_events_for_surface(self.surface_id);
        for hotkey_id in self.pending_hotkey_triggers.drain(..) {
            events.push(crate::shell::ShellEvent::GlobalHotkeyTriggered { hotkey_id });
        }
        events.extend(self.pending_shell_events.drain(..));
        events
    }
}

impl MacSurface {
    /// Take queued global hotkey trigger IDs drained since the last poll (bounded FIFO).
    pub fn take_hotkey_triggers(&mut self) -> Vec<u64> {
        self.pending_hotkey_triggers.drain(..).collect()
    }

    /// Inspect live `NSStatusItem` state for `tray_id` (for `tests/macos_main_thread.rs`).
    #[doc(hidden)]
    #[must_use]
    pub fn tray_item_state_for_test(&self, tray_id: u64) -> Option<ffi::MacTrayStateSnapshot> {
        let tray = self.tray_items.get(&tray_id)?;
        Some(ffi::snapshot_status_item(self.mtm, tray))
    }

    /// Simulate primary activation on the live `NSStatusBarButton` (for `tests/macos_main_thread.rs`).
    #[doc(hidden)]
    pub fn trigger_tray_action_for_test(&self, tray_id: u64) -> bool {
        let Some(tray) = self.tray_items.get(&tray_id) else {
            return false;
        };
        ffi::trigger_status_item_action(self.mtm, tray)
    }

    /// Simulate clicking menu entry `index` on the live `NSStatusItem`'s retained popup menu.
    #[doc(hidden)]
    pub fn trigger_tray_menu_item_for_test(&self, tray_id: u64, index: usize) -> bool {
        let Some(tray) = self.tray_items.get(&tray_id) else {
            return false;
        };
        ffi::trigger_status_item_menu_action(tray, index)
    }

    /// Expose `should_popup_tray_menu` to integration tests (`tests/macos_main_thread.rs`).
    #[doc(hidden)]
    #[must_use]
    pub const fn should_popup_tray_menu_for_test(
        is_right_mouse_up: bool,
        has_control_modifier: bool,
    ) -> bool {
        ffi::should_popup_tray_menu(is_right_mouse_up, has_control_modifier)
    }

    /// Applies a queued cursor icon on the main thread (invoked by `MacShellBridge::drain_into`).
    pub(crate) fn apply_cursor(&self, cursor: CursorIcon) {
        ffi::set_cursor(self.mtm, cursor);
    }
}

impl PresentTarget for MacSurface {
    fn size(&self, window: WindowId) -> Option<Size<f32>> {
        self.windows.get(&window.0).map(|w| Size {
            width: w.width,
            height: w.height,
        })
    }

    #[cfg(feature = "gpu")]
    fn supports_scene_direct(&self) -> bool {
        crate::common::scene_direct_supported(
            self.windows
                .values()
                .any(|w| w.open && w.gpu_layer.is_some()),
            self.gpu_fallback_cpu,
        )
    }

    fn register_font_bytes(
        &mut self,
        font_id: u64,
        bytes: std::sync::Arc<[u8]>,
    ) -> Result<(), FormaError> {
        if font_id == 0 {
            return Err(FormaError::InvalidOperation {
                reason: String::from("font_id must be non-zero"),
            });
        }
        #[cfg(feature = "gpu")]
        for win in self.windows.values_mut() {
            if let Some(backend) = win.gpu_backend.as_mut() {
                backend.register_font_bytes(font_id, std::sync::Arc::clone(&bytes))?;
            }
        }
        self.registered_fonts.insert(font_id, bytes);
        Ok(())
    }

    fn present_frame(
        &mut self,
        window: WindowId,
        frame: PresentFrame,
    ) -> Result<PresentOutcome, FormaError> {
        self.drain_tray_removals();
        let (pixels, damage) = match frame {
            PresentFrame::CpuPixels { pixels, damage } => (pixels, damage),
            PresentFrame::SceneDirect { scene, damage, .. } => {
                #[cfg(feature = "gpu")]
                {
                    if self.gpu_fallback_cpu {
                        return Err(FormaError::CapabilityDenied {
                            extension: String::from("render-gpu-window"),
                            reason: String::from("macOS GPU recovery exhausted; fallback to CPU"),
                        });
                    }
                    let target = self
                        .windows
                        .get_mut(&window.0)
                        .filter(|w| w.open && w.gpu_layer.is_some())
                        .ok_or_else(|| FormaError::CapabilityDenied {
                            extension: String::from("render-gpu-window"),
                            reason: String::from("window has no active CAMetalLayer"),
                        })?;
                    if target.gpu_backend.is_none() {
                        let layer = target.gpu_layer.as_ref().ok_or_else(|| {
                            FormaError::InvalidOperation {
                                reason: String::from("GPU 分派竞态:金属层已撤下"),
                            }
                        })?;
                        let (phys_w, phys_h) =
                            ffi::physical_dims(target.width, target.height, target.scale);
                        let width = (phys_w as u32).min(u32::from(u16::MAX)) as u16;
                        let height = (phys_h as u32).min(u32::from(u16::MAX)) as u16;
                        let config = ffi::window_gpu_config(&target.window);
                        let mut backend = match ffi::attach_gpu_window(layer, width, height, config)
                        {
                            Ok(backend) => backend,
                            Err(err) => {
                                crate::common::record_gpu_surface_failure(
                                    &mut self.consecutive_gpu_failures,
                                    &mut self.gpu_fallback_cpu,
                                    false,
                                );
                                return Err(err);
                            }
                        };
                        ffi::configure_metal_layer_color_space(
                            layer,
                            backend.effective_color_space(),
                        );
                        target.gpu_recovery_gen = backend.recovery_generation();
                        for (&font_id, bytes) in &self.registered_fonts {
                            backend.register_font_bytes(font_id, std::sync::Arc::clone(bytes))?;
                        }
                        target.gpu_backend = Some(backend);
                    }
                    // `GpuWindowBackend::present_frame*` returns `Result<FrameStats, FormaError>`
                    // and increments `skipped_present_count` on transient `Occluded`/`Timeout`.
                    let (outcome, exhausted) = if let Some(backend) = target.gpu_backend.as_mut() {
                        let skipped_before = backend.skipped_present_count();
                        let res = if damage.is_empty() {
                            backend.present_frame(&scene).map(|_| ())
                        } else {
                            backend.present_frame_damaged(&scene, &damage).map(|_| ())
                        };
                        if backend.recovery_generation() != target.gpu_recovery_gen {
                            if let Some(layer) = target.gpu_layer.as_ref() {
                                ffi::configure_metal_layer_color_space(
                                    layer,
                                    backend.effective_color_space(),
                                );
                            }
                            target.gpu_recovery_gen = backend.recovery_generation();
                        }
                        let exhausted = backend.device_recovery_state()
                            == forma_render::DeviceRecoveryState::FailedFallbackCpu;
                        (
                            res.map(|()| {
                                scene_direct_present_outcome(
                                    skipped_before,
                                    backend.skipped_present_count(),
                                    damage.len(),
                                )
                            }),
                            exhausted,
                        )
                    } else {
                        return Err(FormaError::CapabilityDenied {
                            extension: String::from("render-gpu-window"),
                            reason: String::from("GPU backend unavailable"),
                        });
                    };
                    if outcome.is_err() {
                        target.gpu_backend = None;
                        crate::common::record_gpu_surface_failure(
                            &mut self.consecutive_gpu_failures,
                            &mut self.gpu_fallback_cpu,
                            exhausted,
                        );
                    } else {
                        self.consecutive_gpu_failures = 0;
                    }
                    return outcome;
                }
                #[cfg(not(feature = "gpu"))]
                {
                    let _ = (scene, damage);
                    return Err(FormaError::CapabilityDenied {
                        extension: "platform.macos".to_owned(),
                        reason: "MacSurface does not support SceneDirect without gpu feature"
                            .to_owned(),
                    });
                }
            }
        };
        if damage.is_empty() {
            self.blit(window, &pixels)?;
            return Ok(PresentOutcome::PresentedFull);
        }
        let target = self
            .windows
            .get_mut(&window.0)
            .filter(|w| w.open)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "窗口未打开或已关闭".to_owned(),
            })?;
        let rects = u32::try_from(damage.len()).unwrap_or(u32::MAX);
        target.pending_damage = Some(damage);
        self.blit(window, &pixels)?;
        Ok(PresentOutcome::PresentedPartial { rects })
    }
}

/// 判断窗口是否应视为已关闭（最小化到程序坞或应用被隐藏不算关闭）。
pub(crate) fn should_treat_as_closed(visible: bool, miniaturized: bool, app_hidden: bool) -> bool {
    !visible && !miniaturized && !app_hidden
}

/// 将 `SceneDirect` 呈现前后的跳帧计数差与脏区数量映射为 [`PresentOutcome`]。
#[cfg(feature = "gpu")]
fn scene_direct_present_outcome(
    skipped_before: u64,
    skipped_after: u64,
    damage_len: usize,
) -> PresentOutcome {
    if skipped_after > skipped_before {
        PresentOutcome::SkippedStatic
    } else if damage_len == 0 {
        PresentOutcome::PresentedFull
    } else {
        PresentOutcome::PresentedPartial {
            rects: u32::try_from(damage_len).unwrap_or(u32::MAX),
        }
    }
}

/// 判断给定修饰键下的按键是否应发出 `TextInput`（`Cmd`/`Ctrl` 快捷键禁止注入文本）。
pub(crate) fn should_emit_text_input(mods: KeyModifiers) -> bool {
    !mods.contains(KeyModifiers::META) && !mods.contains(KeyModifiers::CTRL)
}

/// NSEvent → 内核键位。
fn map_key(event: &objc2_app_kit::NSEvent) -> Option<NativeKey> {
    map_macos_key_code(
        ffi::event_key_chars_unmodified(event).as_deref(),
        ffi::event_key_code(event),
    )
}

/// 纯函数:macOS `charactersIgnoringModifiers` 与 keyCode → `Option<NativeKey>`。
pub(crate) fn map_macos_key_code(chars: Option<&str>, key_code: u16) -> Option<NativeKey> {
    match chars {
        Some("\t") => return Some(NativeKey::Tab),
        Some("\r") | Some("\n") => return Some(NativeKey::Enter),
        Some(" ") => return Some(NativeKey::Space),
        Some("\u{1b}") => return Some(NativeKey::Escape),
        Some("\u{7f}") => return Some(NativeKey::Backspace),
        Some("\u{f728}") => return Some(NativeKey::Delete),
        Some("\u{f729}") => return Some(NativeKey::Home),
        Some("\u{f72b}") => return Some(NativeKey::End),
        _ => {}
    }
    match key_code {
        123 => Some(NativeKey::ArrowLeft),
        124 => Some(NativeKey::ArrowRight),
        125 => Some(NativeKey::ArrowDown),
        126 => Some(NativeKey::ArrowUp),
        36 => Some(NativeKey::Enter),
        48 => Some(NativeKey::Tab),
        49 => Some(NativeKey::Space),
        51 => Some(NativeKey::Backspace),
        53 => Some(NativeKey::Escape),
        115 => Some(NativeKey::Home),
        117 => Some(NativeKey::Delete),
        119 => Some(NativeKey::End),
        _ => None,
    }
}

/// 轮询间隔(秒):无事件时的等待上限。
pub const POLL_INTERVAL: Duration = Duration::from_millis(2);

/// 内核左上原点 `Rect` → AppKit 左下原点 `NSRect`(y 翻转)。
fn appkit_rect(region: Rect, window_height: f32) -> objc2_foundation::NSRect {
    objc2_foundation::NSRect {
        origin: objc2_foundation::NSPoint {
            x: region.x as f64,
            y: (window_height - region.y - region.height) as f64,
        },
        size: objc2_foundation::NSSize {
            width: region.width as f64,
            height: region.height as f64,
        },
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use crate::common::accesskit_decode::{
        DecodedNode, DecodedTreeUpdate, decode_tree_update, merge_ax_update,
    };
    use crate::macos::ffi;
    use forma_kernel::{AccessibilityTree, NodeId, Role};

    fn node(index: u32) -> NodeId {
        NodeId {
            index,
            generation: 7,
        }
    }

    #[test]
    fn metal_layer_reports_requested_drawable_size() {
        let layer = ffi::make_metal_layer(320.0, 240.0);
        let size = layer.drawableSize();
        assert!((size.width - 320.0).abs() < f64::EPSILON);
        assert!((size.height - 240.0).abs() < f64::EPSILON);
        assert!(ffi::layer_ptr(&layer) != 0);
    }

    #[test]
    fn macos_accesskit_delta_preserves_unchanged_and_removes_deleted() {
        let mut elements: Vec<super::AxElement> = Vec::new();
        let mut focus = None;

        let map_el = |n: &DecodedNode| super::AxElement {
            id: n.id,
            role: super::ax_role_string(n.role),
            label: n.name.clone(),
            states: super::ax_states_summary(n.states),
            action: super::ax_intent_action(n.intent),
            rect: n.rect,
            live_region: n.live_region,
            relations: n.relations_tuples(),
            agent_actions: n.agent_action_tuples(),
        };

        let first = DecodedTreeUpdate {
            changed: vec![
                DecodedNode {
                    id: 10,
                    role: Role::Button as u8,
                    name: "确定".to_owned(),
                    states: 0,
                    intent: 0,
                    rect: Some([0.0, 0.0, 80.0, 32.0]),
                    live_region: forma_kernel::LiveRegion::Off,
                    relations: Vec::new(),
                    agent_actions: Vec::new(),
                },
                DecodedNode {
                    id: 20,
                    role: Role::Checkbox as u8,
                    name: "记住".to_owned(),
                    states: 0,
                    intent: 0,
                    rect: None,
                    live_region: forma_kernel::LiveRegion::Off,
                    relations: Vec::new(),
                    agent_actions: Vec::new(),
                },
            ],
            removed: Vec::new(),
            focus: Some(10),
        };
        merge_ax_update(&mut elements, &mut focus, &first, map_el, |e| e.id);
        assert_eq!(elements.len(), 2);
        assert_eq!(focus, Some(10));

        let delta = DecodedTreeUpdate {
            changed: vec![DecodedNode {
                id: 30,
                role: Role::Switch as u8,
                name: "暗色".to_owned(),
                states: 0,
                intent: 0,
                rect: None,
                live_region: forma_kernel::LiveRegion::Off,
                relations: Vec::new(),
                agent_actions: Vec::new(),
            }],
            removed: vec![10],
            focus: None,
        };
        merge_ax_update(&mut elements, &mut focus, &delta, map_el, |e| e.id);

        assert_eq!(elements.len(), 2);
        assert_eq!(elements[0].id, 20);
        assert_eq!(elements[0].label, "记住");
        assert_eq!(elements[1].id, 30);
        assert_eq!(elements[1].label, "暗色");
        assert_eq!(focus, None);
    }

    #[test]
    fn shared_decoder_works_for_macos_v4_with_extended_roles_states_and_metadata() {
        use forma_kernel::{AxAgentAction, AxRelation, AxStates, LiveRegion, RiskTier};

        let mut tree = AccessibilityTree::default();
        let btn = node(1);
        let lbl = node(2);
        tree.register(btn, Role::ProgressBar, "同步中").unwrap();
        tree.register(lbl, Role::ListItem, "条目").unwrap();
        tree.update_states(
            btn,
            AxStates::INVALID
                .union(AxStates::BUSY)
                .union(AxStates::MODAL),
        )
        .unwrap();
        tree.set_live_region(btn, Some(LiveRegion::Polite));
        tree.set_relation(btn, AxRelation::LabelledBy, Some(lbl))
            .unwrap();
        tree.set_agent_actions(
            btn,
            vec![AxAgentAction {
                name: String::from("retry"),
                description: String::from("重试"),
                risk: RiskTier::ReversibleMutation,
            }],
        );
        let update = tree.take_tree_update().unwrap();
        let bytes = forma_runtime::encode_tree_update(&update, &tree);
        let decoded = decode_tree_update(&bytes).unwrap();
        let packed_btn = (u64::from(btn.index) << 32) | u64::from(btn.generation);
        let packed_lbl = (u64::from(lbl.index) << 32) | u64::from(lbl.generation);
        let raw = decoded.changed.iter().find(|n| n.id == packed_btn).unwrap();
        assert_eq!(super::ax_role_string(Role::ListItem as u8), "AXRow");
        assert_eq!(
            super::ax_role_string(Role::ProgressBar as u8),
            "AXProgressIndicator"
        );
        assert_eq!(super::ax_role_string(Role::MenuItem as u8), "AXMenuItem");
        assert_eq!(super::ax_role_string(Role::ComboBox as u8), "AXComboBox");
        assert_eq!(super::ax_role_string(Role::Tooltip as u8), "AXHelpTag");
        assert_eq!(super::ax_states_summary(raw.states), "invalid,busy,modal");
        assert_eq!(raw.live_region, LiveRegion::Polite);
        assert_eq!(
            raw.relations_tuples(),
            vec![(AxRelation::LabelledBy, packed_lbl)]
        );
        assert_eq!(
            raw.agent_action_tuples(),
            vec![(
                String::from("retry"),
                String::from("重试"),
                RiskTier::ReversibleMutation
            )]
        );
    }

    #[test]
    fn ax_role_and_states_mapping() {
        assert_eq!(super::ax_role_string(Role::Button as u8), "AXButton");
        assert_eq!(super::ax_role_string(Role::Switch as u8), "AXSwitch");
        assert_eq!(super::ax_role_string(Role::Checkbox as u8), "AXCheckBox");
        assert_eq!(super::ax_states_summary(0), "");
        assert_eq!(
            super::ax_states_summary(forma_kernel::AxStates::FOCUSED.bits()),
            "focused"
        );
        assert_eq!(super::ax_intent_action(1), "AXShowMenu");
        assert_eq!(super::ax_intent_action(0), "AXPress");
    }

    #[test]
    fn node_screen_frame_flips_y_and_falls_back_to_container() {
        let container = [0.0, 0.0, 200.0, 100.0];
        assert_eq!(
            super::node_screen_frame(container, Some([10.0, 20.0, 30.0, 40.0])),
            [10.0, 40.0, 30.0, 40.0]
        );
        assert_eq!(super::node_screen_frame(container, None), container);
    }

    #[test]
    fn macos_keymap_maps_all_navigation_and_editing_keys() {
        use super::map_macos_key_code;
        use forma_runtime::native::NativeKey;

        assert_eq!(map_macos_key_code(Some("\t"), 0), Some(NativeKey::Tab));
        assert_eq!(map_macos_key_code(Some("\r"), 0), Some(NativeKey::Enter));
        assert_eq!(map_macos_key_code(Some(" "), 0), Some(NativeKey::Space));
        assert_eq!(
            map_macos_key_code(Some("\u{1b}"), 0),
            Some(NativeKey::Escape)
        );
        assert_eq!(
            map_macos_key_code(Some("\u{7f}"), 0),
            Some(NativeKey::Backspace)
        );
        assert_eq!(
            map_macos_key_code(Some("\u{f728}"), 0),
            Some(NativeKey::Delete)
        );
        assert_eq!(
            map_macos_key_code(Some("\u{f729}"), 0),
            Some(NativeKey::Home)
        );
        assert_eq!(
            map_macos_key_code(Some("\u{f72b}"), 0),
            Some(NativeKey::End)
        );

        assert_eq!(map_macos_key_code(None, 123), Some(NativeKey::ArrowLeft));
        assert_eq!(map_macos_key_code(None, 124), Some(NativeKey::ArrowRight));
        assert_eq!(map_macos_key_code(None, 125), Some(NativeKey::ArrowDown));
        assert_eq!(map_macos_key_code(None, 126), Some(NativeKey::ArrowUp));
        assert_eq!(map_macos_key_code(None, 51), Some(NativeKey::Backspace));
        assert_eq!(map_macos_key_code(None, 117), Some(NativeKey::Delete));
        assert_eq!(map_macos_key_code(None, 115), Some(NativeKey::Home));
        assert_eq!(map_macos_key_code(None, 119), Some(NativeKey::End));
        assert_eq!(map_macos_key_code(None, 0), None);
    }

    #[test]
    fn should_treat_as_closed_ignores_minimized_and_hidden_windows() {
        use super::should_treat_as_closed;

        assert!(!should_treat_as_closed(true, false, false));
        assert!(!should_treat_as_closed(false, true, false));
        assert!(!should_treat_as_closed(false, false, true));
        assert!(!should_treat_as_closed(false, true, true));
        assert!(should_treat_as_closed(false, false, false));
    }

    #[test]
    fn should_emit_text_input_suppresses_meta_and_ctrl_shortcuts() {
        use super::should_emit_text_input;
        use forma_kernel::KeyModifiers;

        assert!(should_emit_text_input(KeyModifiers::default()));
        assert!(should_emit_text_input(KeyModifiers::from_bits(
            KeyModifiers::SHIFT
        )));
        assert!(should_emit_text_input(KeyModifiers::from_bits(
            KeyModifiers::ALT
        )));
        assert!(should_emit_text_input(KeyModifiers::from_bits(
            KeyModifiers::SHIFT | KeyModifiers::ALT
        )));
        assert!(!should_emit_text_input(KeyModifiers::from_bits(
            KeyModifiers::META
        )));
        assert!(!should_emit_text_input(KeyModifiers::from_bits(
            KeyModifiers::CTRL
        )));
        assert!(!should_emit_text_input(KeyModifiers::from_bits(
            KeyModifiers::META | KeyModifiers::SHIFT
        )));
        assert!(!should_emit_text_input(KeyModifiers::from_bits(
            KeyModifiers::CTRL | KeyModifiers::ALT
        )));
    }

    #[test]
    fn ax_has_state_and_element_value_match_exact_tokens() {
        use super::{AxElement, ax_element_value, ax_has_state};

        assert!(ax_has_state("disabled", "disabled"));
        assert!(ax_has_state("focused,selected", "selected"));
        assert!(!ax_has_state("multiselectable", "selected"));
        assert!(!ax_has_state("", "disabled"));

        let checkbox = |states: &str| AxElement {
            id: 1,
            role: "AXCheckBox",
            label: "Accept".to_owned(),
            states: states.to_owned(),
            action: "AXPress",
            rect: None,
            live_region: forma_kernel::LiveRegion::Off,
            relations: Vec::new(),
            agent_actions: Vec::new(),
        };
        assert_eq!(
            ax_element_value(&checkbox("checked"), Some(Role::Checkbox as u8)),
            Some("1")
        );
        assert_eq!(
            ax_element_value(&checkbox(""), Some(Role::Checkbox as u8)),
            Some("0")
        );
        assert_eq!(
            ax_element_value(
                &AxElement {
                    role: "AXSwitch",
                    ..checkbox("checked")
                },
                Some(Role::Switch as u8),
            ),
            Some("1")
        );
        assert_eq!(
            ax_element_value(
                &AxElement {
                    role: "AXSwitch",
                    ..checkbox("")
                },
                Some(Role::Switch as u8),
            ),
            Some("0")
        );
        assert_eq!(
            ax_element_value(
                &AxElement {
                    role: "AXRadioButton",
                    ..checkbox("checked")
                },
                Some(Role::Radio as u8),
            ),
            Some("1")
        );
        assert_eq!(
            ax_element_value(
                &AxElement {
                    role: "AXRadioButton",
                    ..checkbox("")
                },
                Some(Role::Radio as u8),
            ),
            Some("0")
        );
        // Tab maps to "AXRadioButton" in AppKit but must not emit a checkbox value.
        assert_eq!(
            ax_element_value(
                &AxElement {
                    role: "AXRadioButton",
                    ..checkbox("selected")
                },
                Some(Role::Tab as u8),
            ),
            None
        );
        assert_eq!(
            ax_element_value(
                &AxElement {
                    role: "AXRadioButton",
                    ..checkbox("")
                },
                Some(Role::Tab as u8),
            ),
            None
        );
        assert_eq!(
            ax_element_value(
                &AxElement {
                    role: "AXButton",
                    ..checkbox("checked")
                },
                Some(Role::Button as u8),
            ),
            None
        );
        assert_eq!(ax_element_value(&checkbox("checked"), None), None);
    }

    #[cfg(feature = "gpu")]
    #[test]
    fn scene_direct_outcome_maps_transient_skip_to_skipped_static() {
        use forma_runtime::PresentOutcome;

        assert_eq!(
            super::scene_direct_present_outcome(2, 3, 0),
            PresentOutcome::SkippedStatic
        );
        assert_eq!(
            super::scene_direct_present_outcome(2, 3, 4),
            PresentOutcome::SkippedStatic
        );
        assert_eq!(
            super::scene_direct_present_outcome(2, 2, 0),
            PresentOutcome::PresentedFull
        );
        assert_eq!(
            super::scene_direct_present_outcome(2, 2, 3),
            PresentOutcome::PresentedPartial { rects: 3 }
        );
    }

    #[test]
    fn mac_vsync_driver_new_reports_valid_refresh_hz_and_drops_cleanly() {
        use crate::VsyncDriver;
        use crate::macos::MacVsyncDriver;

        let driver = MacVsyncDriver::new();
        assert!(driver.target_refresh_hz().is_finite() && driver.target_refresh_hz() > 0.0);
        drop(driver);
    }

    #[test]
    fn macos_status_item_icon_menu_click() {
        assert!(ffi::decode_tray_icon(b"").is_none());
        assert!(ffi::decode_tray_icon(b"corrupt-image-bytes").is_none());
        let valid_png: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        assert!(ffi::decode_tray_icon(valid_png).is_some());
        let [t1, t2] = ffi::tray_menu_table_roundtrip_probe(1, 100, 7, 2, 100, 9);
        assert_eq!(t1, Some((1, 100, 7)));
        assert_eq!(t2, None);
        assert!(!ffi::should_popup_tray_menu(false, false));
        assert!(ffi::should_popup_tray_menu(true, false));
        assert!(ffi::should_popup_tray_menu(false, true));
        assert!(ffi::should_popup_tray_menu(true, true));
    }

    #[test]
    fn macos_backdrop_resize() {
        use forma_kernel::Rect;

        let full = Rect {
            x: 0.0,
            y: 0.0,
            width: 320.0,
            height: 240.0,
        };
        let sub = Rect {
            x: 10.0,
            y: 12.0,
            width: 100.0,
            height: 40.0,
        };
        assert!(super::is_full_window_backdrop(full, 320.0, 240.0));
        assert!(!super::is_full_window_backdrop(sub, 320.0, 240.0));
        let resized = super::appkit_rect(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 500.0,
                height: 400.0,
            },
            400.0,
        );
        assert!((resized.size.width - 500.0).abs() < f64::EPSILON);
        assert!((resized.size.height - 400.0).abs() < f64::EPSILON);
    }

    #[test]
    fn macos_frameless_hides_traffic_lights() {
        use forma_kernel::WindowChromeSpec;

        let frameless = WindowChromeSpec {
            decorations: false,
            ..WindowChromeSpec::with_title("Frameless")
        };
        let decorated = WindowChromeSpec::with_title("Decorated");
        assert!(!ffi::should_show_traffic_lights(&frameless));
        assert!(ffi::should_show_traffic_lights(&decorated));
    }

    #[test]
    fn macos_ime_substring_and_replacement() {
        use objc2_foundation::{NSNotFound, NSRange};

        let sample = "你好世界";
        assert_eq!(
            ffi::utf16_range_to_utf8_bounds(sample, 1, 2),
            Some((3, 9, 1, 3))
        );
        // Interior zero-length range at scalar boundary must NOT jump to the end.
        assert_eq!(
            ffi::utf16_range_to_utf8_bounds(sample, 1, 0),
            Some((3, 3, 1, 1))
        );
        assert_eq!(
            ffi::utf16_range_to_utf8_bounds(sample, 0, 0),
            Some((0, 0, 0, 0))
        );
        assert_eq!(
            ffi::utf16_range_to_utf8_bounds(sample, 4, 0),
            Some((12, 12, 4, 4))
        );
        assert_eq!(ffi::utf16_range_to_utf8_bounds(sample, 20, 4), None);

        // Surrogate pair "😀" occupies UTF-16 range [1, 3) and must never be split.
        let emoji = "a😀b";
        let (bs, be, us, ue) = ffi::utf16_range_to_utf8_bounds(emoji, 2, 1).unwrap();
        assert_eq!(&emoji[bs..be], "😀");
        assert_eq!((us, ue), (1, 3));
        assert_eq!(
            ffi::utf16_range_to_utf8_bounds(emoji, 1, 0),
            Some((1, 1, 1, 1))
        );
        assert_eq!(
            ffi::utf16_range_to_utf8_bounds(emoji, 2, 0),
            Some((1, 5, 1, 3))
        );
        assert_eq!(
            ffi::utf16_range_to_utf8_bounds(emoji, 3, 0),
            Some((5, 5, 3, 3))
        );

        assert_eq!(
            ffi::apply_utf16_replacement(sample, NSRange::new(1, 2), "啊"),
            ("你啊界".to_owned(), 1)
        );
        assert_eq!(
            ffi::apply_utf16_replacement(sample, NSRange::new(1, 0), "X"),
            ("你X好世界".to_owned(), 1)
        );
        // Out-of-bounds non-NSNotFound replacementRange must NOT silently append.
        assert_eq!(
            ffi::apply_utf16_replacement(sample, NSRange::new(99, 2), "Z"),
            (sample.to_owned(), 4)
        );
        assert_eq!(
            ffi::utf16_range_to_utf8_bounds(sample, 99, 2),
            None,
            "OOB range must be rejected before committing active preedit"
        );
        // Handler-level regression check: OOB insertText:replacementRange: keeps preedit active.
        assert!(ffi::probe_oob_insert_keeps_preedit(
            9_999_001,
            "你好世界",
            "Z",
            99,
            2
        ));
        assert_eq!(
            ffi::apply_utf16_replacement(sample, NSRange::new(NSNotFound as usize, 0), "新"),
            ("新".to_owned(), 0)
        );
    }

    #[test]
    fn macos_ax_relations() {
        use forma_kernel::{AxRelation, RiskTier};
        use std::collections::BTreeMap;

        let live = BTreeMap::from([(1u64, 0usize), (2, 1), (3, 2), (4, 3), (5, 4)]);
        let relations = vec![
            (AxRelation::LabelledBy, 2),
            (AxRelation::DescribedBy, 3),
            (AxRelation::ErrorMessage, 4),
            (AxRelation::Controls, 5),
            (AxRelation::Controls, 1),     // self-ref ignored
            (AxRelation::DescribedBy, 99), // missing target ignored
            (AxRelation::DescribedBy, 3),  // duplicate ignored
        ];
        assert_eq!(
            super::partition_ax_relations(1, &relations, &live),
            (Some(1), vec![2, 3, 4])
        );
        let actions = vec![
            (
                "retry".to_owned(),
                "Retry request".to_owned(),
                RiskTier::ReversibleMutation,
            ),
            (
                String::new(),
                "Empty ignored".to_owned(),
                RiskTier::ReadOnly,
            ),
            (
                "retry".to_owned(),
                "Duplicate ignored".to_owned(),
                RiskTier::ReadOnly,
            ),
            (
                "delete".to_owned(),
                "Delete".to_owned(),
                RiskTier::Destructive,
            ),
        ];
        assert_eq!(
            super::extract_custom_action_names(&actions),
            vec!["retry".to_owned(), "delete".to_owned()]
        );
    }
}
