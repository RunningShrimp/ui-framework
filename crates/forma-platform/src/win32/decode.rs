//! Win32 坐标解包、修饰键/按键/触控/UIA 映射与 UTF-16 代理对解码(纯逻辑,全平台可测)。

#[cfg(any(windows, test))]
use std::collections::BTreeMap;
use std::collections::{BTreeSet, VecDeque};

use forma_kernel::{
    AxRelation, AxStates, ColorScheme, ContrastMode, EnvironmentSignal, FormaError, KeyModifiers,
    LiveRegion, NativeBackdrop, NodeId, PointerButton, RiskTier, Role, TouchBatch, TouchPoint,
};
use forma_runtime::AxAction;
#[cfg(any(windows, test))]
use forma_runtime::ImeCursorRect;

use crate::common::accesskit_decode::{decode_tree_update, merge_ax_update};

/// Win32 标准 100% 缩放 DPI 基准。
pub const DEFAULT_DPI: u32 = 96;

/// Win32 环境偏好变化事件队列容量上限(FIFO,队满丢弃最旧)。
pub const MAX_ENV_EVENT_QUEUE: usize = 256;

/// Win32 UIA 反向语义动作队列容量上限(FIFO,队满丢弃最旧)。
pub const MAX_AX_ACTION_QUEUE: usize = 256;

/// Win32 `FNERR_BUFFERTOOSMALL` (`0x3003`).
pub const FNERR_BUFFERTOOSMALL_CODE: u32 = 0x3003;
/// Win32 `FNERR_INVALIDFILENAME` (`0x3002`).
pub const FNERR_INVALIDFILENAME_CODE: u32 = 0x3002;
/// Win32 `FNERR_SUBCLASSFAILURE` (`0x3001`).
pub const FNERR_SUBCLASSFAILURE_CODE: u32 = 0x3001;
/// Win32 `CDERR_DIALOGFAILURE` (`0xFFFF`).
pub const CDERR_DIALOGFAILURE_CODE: u32 = 0xFFFF;

/// UIA `UIA_InvokePatternId` (compile-time asserted against `windows-sys` in `ffi.rs`).
pub const UIA_INVOKE_PATTERN_ID: i32 = 10000;
/// UIA `UIA_ValuePatternId` (compile-time asserted against `windows-sys` in `ffi.rs`).
pub const UIA_VALUE_PATTERN_ID: i32 = 10002;
/// UIA `UIA_SelectionItemPatternId` (compile-time asserted against `windows-sys` in `ffi.rs`).
pub const UIA_SELECTION_ITEM_PATTERN_ID: i32 = 10010;
/// UIA `UIA_TogglePatternId` (compile-time asserted against `windows-sys` in `ffi.rs`).
pub const UIA_TOGGLE_PATTERN_ID: i32 = 10015;

/// UIA `ToggleState_Off` (compile-time asserted in `ffi.rs`).
pub const TOGGLE_STATE_OFF: i32 = 0;
/// UIA `ToggleState_On` (compile-time asserted in `ffi.rs`).
pub const TOGGLE_STATE_ON: i32 = 1;
/// UIA `ToggleState_Indeterminate` (compile-time asserted in `ffi.rs`).
pub const TOGGLE_STATE_INDETERMINATE: i32 = 2;

/// Maximum UTF-16 code units read from `IValueProvider::SetValue(PCWSTR)`.
#[cfg(any(windows, test))]
pub const MAX_UIA_VALUE_UNITS: usize = 65_536;

/// Supported Win32 UI Automation control pattern kinds (`SPEC-V4-02-R3`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiaPatternKind {
    /// `IInvokeProvider` (`UIA_InvokePatternId`).
    Invoke,
    /// `IValueProvider` (`UIA_ValuePatternId`).
    Value,
    /// `IToggleProvider` (`UIA_TogglePatternId`).
    Toggle,
    /// `ISelectionItemProvider` (`UIA_SelectionItemPatternId`).
    SelectionItem,
}

/// Formats a Win32 `CommDlgExtendedError()` code into a concise diagnostic message.
#[must_use]
pub const fn format_commdlg_error(code: u32) -> &'static str {
    match code {
        FNERR_BUFFERTOOSMALL_CODE => "FNERR_BUFFERTOOSMALL: file dialog buffer too small",
        FNERR_INVALIDFILENAME_CODE => "FNERR_INVALIDFILENAME: invalid file name",
        FNERR_SUBCLASSFAILURE_CODE => "FNERR_SUBCLASSFAILURE: subclass failure",
        CDERR_DIALOGFAILURE_CODE => "CDERR_DIALOGFAILURE: dialog creation failed",
        0x0001 => "CDERR_STRUCTSIZE: invalid OPENFILENAMEW struct size",
        0x0002 => "CDERR_INITIALIZATION: dialog initialization failed",
        0x0009 => "CDERR_MEMALLOCFAILURE: memory allocation failed",
        0x000A => "CDERR_MEMLOCKFAILURE: memory lock failed",
        _ => "GetOpenFileNameW failed",
    }
}

/// Maps `(GetOpenFileNameW return, CommDlgExtendedError(), parsed_paths)`:
/// - `ok != 0` -> `Ok(paths)`
/// - `ok == 0 && commdlg_err == 0` -> `Ok(Vec::new())` (user cancelled)
/// - `ok == 0 && commdlg_err != 0` -> `Err(FormaError::Platform { code, message })`
///
/// # Errors
/// Returns [`FormaError::Platform`] when `ok == 0` and `commdlg_err != 0`.
pub fn map_open_file_dialog_result(
    ok: i32,
    commdlg_err: u32,
    paths: Vec<String>,
) -> Result<Vec<String>, FormaError> {
    if ok != 0 {
        return Ok(paths);
    }
    if commdlg_err == 0 {
        return Ok(Vec::new());
    }
    Err(FormaError::Platform {
        code: commdlg_err,
        message: format_commdlg_error(commdlg_err).to_owned(),
    })
}

/// Classifies a Win32 `UIA_PATTERN_ID` into one of the four implemented provider patterns.
#[must_use]
pub const fn classify_uia_pattern_id(pattern_id: i32) -> Option<UiaPatternKind> {
    match pattern_id {
        UIA_INVOKE_PATTERN_ID => Some(UiaPatternKind::Invoke),
        UIA_VALUE_PATTERN_ID => Some(UiaPatternKind::Value),
        UIA_TOGGLE_PATTERN_ID => Some(UiaPatternKind::Toggle),
        UIA_SELECTION_ITEM_PATTERN_ID => Some(UiaPatternKind::SelectionItem),
        _ => None,
    }
}

/// Maps `AxStates` bitflags to Win32 UIA `ToggleState` (`INDETERMINATE` > `CHECKED` > `OFF`).
#[must_use]
pub const fn uia_toggle_state_from_ax_states(states: u16) -> i32 {
    if (states & AxStates::INDETERMINATE.bits()) != 0 {
        TOGGLE_STATE_INDETERMINATE
    } else if (states & AxStates::CHECKED.bits()) != 0 {
        TOGGLE_STATE_ON
    } else {
        TOGGLE_STATE_OFF
    }
}

/// Returns `true` when `AxStates::SELECTED` is set.
#[must_use]
pub const fn uia_is_selected_from_ax_states(states: u16) -> bool {
    (states & AxStates::SELECTED.bits()) != 0
}

/// Returns `true` when `AxStates::READONLY` is set.
#[must_use]
pub const fn uia_is_read_only_from_ax_states(states: u16) -> bool {
    (states & AxStates::READONLY.bits()) != 0
}

/// Decodes a bounded UTF-16 slice up to the first NUL or `max_units`.
#[must_use]
pub fn decode_bounded_utf16_z(units: &[u16], max_units: usize) -> String {
    let limit = units.len().min(max_units);
    let end = units[..limit].iter().position(|&u| u == 0).unwrap_or(limit);
    String::from_utf16_lossy(&units[..end])
}

/// UIA `UIA_WindowControlTypeId` 常量值(与 `windows-sys` 编译期断言一致)。
pub const UIA_WINDOW_CONTROL_TYPE_ID: i32 = 50032;

/// Maps `LiveRegion` to Windows UIA `LiveSetting` (`Off=0`, `Polite=1`, `Assertive=2`).
#[must_use]
pub const fn uia_live_setting(live: LiveRegion) -> i32 {
    match live {
        LiveRegion::Off => 0,
        LiveRegion::Polite => 1,
        LiveRegion::Assertive => 2,
    }
}

/// Formats agent-action metadata for `UIA_FullDescriptionPropertyId` (metadata only, never executes).
#[must_use]
pub fn format_uia_full_description(agent_actions: &[(String, String, RiskTier)]) -> String {
    agent_actions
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
        .collect::<Vec<_>>()
        .join("; ")
}

/// 映射后的 Win32 UI Automation 元素快照。
#[derive(Clone, Debug, PartialEq)]
pub struct Win32AxElement {
    /// 打包节点 ID(`index << 32 | generation`)。
    pub id: u64,
    /// `forma_kernel::Role as u8` 原始角色字节。
    pub role: u8,
    /// UIA `ControlType` 常量 ID(`UIA_*ControlTypeId`)。
    pub control_type_id: i32,
    /// 无障碍名称(UTF-8)。
    pub name: String,
    /// 原始 `AxStates` 位集。
    pub states: u16,
    /// 是否聚焦。
    pub focused: bool,
    /// 是否启用。
    pub enabled: bool,
    /// 是否勾选/选中。
    pub checked: bool,
    /// 行动意图(`ActionIntent as u8`)。
    pub intent: u8,
    /// 节点逻辑矩形 `[x, y, width, height]`(左上原点逻辑像素)。
    pub rect: Option<[f32; 4]>,
    /// 实时播报策略(`SPEC-V4-06-R4`)。
    pub live_region: LiveRegion,
    /// 出向语义关系(`(AxRelation, target_packed_id)`)。
    pub relations: Vec<(AxRelation, u64)>,
    /// 节点 Agent 工具动作元数据(`(name, description, risk)`)。
    pub agent_actions: Vec<(String, String, RiskTier)>,
}

/// 将 `forma_kernel::Role as u8` 映射为 UIA `UIA_*ControlTypeId` 常量。
///
/// UIA 没有独立 Switch 控件类型，按 Chromium/AccessKit 惯例映射为 `UIA_ButtonControlTypeId`；
/// 未知角色回退 `UIA_GroupControlTypeId`。
#[must_use]
pub const fn uia_control_type_id(role: u8) -> i32 {
    if role == Role::Button as u8 || role == Role::Switch as u8 {
        50000 // UIA_ButtonControlTypeId
    } else if role == Role::TextInput as u8 {
        50004 // UIA_EditControlTypeId
    } else if role == Role::Checkbox as u8 {
        50002 // UIA_CheckBoxControlTypeId
    } else if role == Role::Radio as u8 {
        50013 // UIA_RadioButtonControlTypeId
    } else if role == Role::Link as u8 {
        50005 // UIA_HyperlinkControlTypeId
    } else if role == Role::Slider as u8 {
        50015 // UIA_SliderControlTypeId
    } else if role == Role::Tab as u8 {
        50019 // UIA_TabItemControlTypeId
    } else if role == Role::TabPanel as u8 {
        50033 // UIA_PaneControlTypeId
    } else if role == Role::Dialog as u8 {
        UIA_WINDOW_CONTROL_TYPE_ID // UIA_WindowControlTypeId
    } else if role == Role::Image as u8 {
        50006 // UIA_ImageControlTypeId
    } else if role == Role::Text as u8 || role == Role::Heading as u8 {
        50020 // UIA_TextControlTypeId
    } else if role == Role::List as u8 {
        50008 // UIA_ListControlTypeId
    } else if role == Role::ListItem as u8 {
        50007 // UIA_ListItemControlTypeId
    } else if role == Role::ProgressBar as u8 {
        50012 // UIA_ProgressBarControlTypeId
    } else if role == Role::Menu as u8 {
        50009 // UIA_MenuControlTypeId
    } else if role == Role::MenuItem as u8 {
        50011 // UIA_MenuItemControlTypeId
    } else if role == Role::Tree as u8 {
        50023 // UIA_TreeControlTypeId
    } else if role == Role::Grid as u8 {
        50028 // UIA_DataGridControlTypeId
    } else if role == Role::ComboBox as u8 {
        50003 // UIA_ComboBoxControlTypeId
    } else if role == Role::Tooltip as u8 {
        50022 // UIA_ToolTipControlTypeId
    } else if role == Role::TabList as u8 {
        50018 // UIA_TabControlTypeId
    } else if role == Role::Status as u8 {
        50017 // UIA_StatusBarControlTypeId
    } else {
        // Navigation, Generic, Alert, and out-of-range discriminants fall back to Group.
        50026 // UIA_GroupControlTypeId
    }
}

/// 单次 AccessKit v3 增量合并产生的 UIA 通知提示。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AxUpdateDelta {
    /// 元素列表或属性发生变化(应触发 `UIA_LayoutInvalidatedEventId`)。
    pub layout_changed: bool,
    /// 焦点节点发生变化(应触发 `UIA_AutomationFocusChangedEventId`)。
    pub focus_changed: bool,
}

/// Win32 UIA 语义树状态容器(纯逻辑,全平台可测)。
#[derive(Clone, Debug, Default)]
pub struct Win32HostAxState {
    elements: Vec<Win32AxElement>,
    focus: Option<u64>,
    semantic_actions: VecDeque<(u64, AxAction)>,
}

impl Win32HostAxState {
    /// 构造空语义树状态。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            elements: Vec::new(),
            focus: None,
            semantic_actions: VecDeque::new(),
        }
    }

    /// 解码并增量应用一条 AccessKit v4 语义更新载荷。
    ///
    /// # Errors
    /// 载荷版本不符、截断、非法 UTF-8、越界判别值或含非有限浮点矩形时返回 [`FormaError::InvalidOperation`],
    /// 且不修改既有状态。
    pub fn apply_accesskit(&mut self, bytes: &[u8]) -> Result<AxUpdateDelta, FormaError> {
        let Some(decoded) = decode_tree_update(bytes) else {
            return Err(FormaError::InvalidOperation {
                reason: "AccessKit v4 语义更新载荷非法".to_owned(),
            });
        };
        let prev_elements = self.elements.clone();
        let prev_focus = self.focus;
        merge_ax_update(
            &mut self.elements,
            &mut self.focus,
            &decoded,
            |node| Win32AxElement {
                id: node.id,
                role: node.role,
                control_type_id: uia_control_type_id(node.role),
                name: node.name.clone(),
                states: node.states,
                focused: (node.states & AxStates::FOCUSED.bits()) != 0,
                enabled: (node.states & AxStates::DISABLED.bits()) == 0,
                checked: (node.states & AxStates::CHECKED.bits()) != 0,
                intent: node.intent,
                rect: node.rect,
                live_region: node.live_region,
                relations: node.relations_tuples(),
                agent_actions: node.agent_action_tuples(),
            },
            |el| el.id,
        );
        Ok(AxUpdateDelta {
            layout_changed: self.elements != prev_elements,
            focus_changed: self.focus != prev_focus,
        })
    }

    /// 返回当前无障碍元素快照列表。
    #[must_use]
    pub fn elements(&self) -> Vec<Win32AxElement> {
        self.elements.clone()
    }

    /// 返回当前无障碍焦点节点 ID。
    #[must_use]
    pub const fn focus(&self) -> Option<u64> {
        self.focus
    }

    /// 返回当前聚焦且仍存活的元素快照(owned)。
    #[must_use]
    pub fn focused_element(&self) -> Option<Win32AxElement> {
        let focused_id = self.focus?;
        self.elements.iter().find(|el| el.id == focused_id).cloned()
    }

    /// 入队一条 UIA 反向语义动作(有界 FIFO,容量 [`MAX_AX_ACTION_QUEUE`])。
    pub fn push_semantic_action(&mut self, raw_node_id: u64, action: AxAction) {
        push_bounded_fifo(
            &mut self.semantic_actions,
            (raw_node_id, action),
            MAX_AX_ACTION_QUEUE,
        );
    }

    /// 排空并校验 UIA 反向语义动作队列,过滤掉已注销节点 ID。
    #[must_use]
    pub fn take_semantic_actions(&mut self, live_nodes: &[u64]) -> Vec<(NodeId, AxAction)> {
        self.semantic_actions
            .drain(..)
            .filter_map(|(raw_id, action)| {
                crate::resolve_a11y_reverse_action(raw_id, live_nodes, action)
            })
            .collect()
    }

    /// 清空全部元素与焦点状态(不丢弃外部已排队动作)。
    pub fn clear(&mut self) {
        self.elements.clear();
        self.focus = None;
    }
}

/// Win32 `SPI_SETHIGHCONTRAST` 常量值(与 `windows-sys` 编译期断言一致)。
pub const SPI_SETHIGHCONTRAST_CODE: u32 = 67;
/// Win32 `SPI_SETANIMATION` 常量值(与 `windows-sys` 编译期断言一致)。
pub const SPI_SETANIMATION_CODE: u32 = 73;
/// Win32 `SPI_SETCLIENTAREAANIMATION` 常量值(与 `windows-sys` 编译期断言一致)。
pub const SPI_SETCLIENTAREAANIMATION_CODE: u32 = 4163;

/// Win32 `WM_SETTINGCHANGE` 翻译后的环境偏好变化事件(对齐 `web::WebEnvironmentEvent`)。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EnvironmentEvent {
    /// 系统配色方案变化(`AppsUseLightTheme` / `ImmersiveColorSet`)。
    ColorSchemeChanged(ColorScheme),
    /// 可直接注入引擎的环境偏好信号(高对比度、减少动效等)。
    Signal(EnvironmentSignal),
}

/// `WM_SETTINGCHANGE` 影响的系统偏好轴分类结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SettingChangeFlags {
    /// 配色方案/深浅主题变化(`ImmersiveColorSet`)。
    pub theme: bool,
    /// 高对比度模式变化(`SPI_SETHIGHCONTRAST` / `"HighContrast"`)。
    pub high_contrast: bool,
    /// 客户区动画/减少动效偏好变化(`SPI_SETCLIENTAREAANIMATION` / `SPI_SETANIMATION`)。
    pub reduced_motion: bool,
}

impl SettingChangeFlags {
    /// 是否命中任意已订阅轴。
    #[must_use]
    pub const fn any(self) -> bool {
        self.theme || self.high_contrast || self.reduced_motion
    }
}

/// 将 `AppsUseLightTheme` DWORD 解析为是否为深色模式(`0` 为深色,非零为浅色)。
#[must_use]
pub const fn decode_apps_use_light_theme(dword: u32) -> bool {
    dword == 0
}

/// 分类 `WM_SETTINGCHANGE(wparam, setting_name)` 影响的偏好轴(纯逻辑,全平台可测)。
#[must_use]
pub fn classify_setting_change(wparam: u32, setting_name: Option<&str>) -> SettingChangeFlags {
    let theme = setting_name.is_some_and(|s| s.eq_ignore_ascii_case("ImmersiveColorSet"));
    let high_contrast = wparam == SPI_SETHIGHCONTRAST_CODE
        || setting_name.is_some_and(|s| s.eq_ignore_ascii_case("HighContrast"));
    let reduced_motion = matches!(
        wparam,
        SPI_SETCLIENTAREAANIMATION_CODE | SPI_SETANIMATION_CODE
    );
    SettingChangeFlags {
        theme,
        high_contrast,
        reduced_motion,
    }
}

/// 按 `WM_SETTINGCHANGE` 分类结果与最新 OS 偏好值生成对应环境事件列表。
#[must_use]
pub fn setting_change_events(
    flags: SettingChangeFlags,
    dark_mode: bool,
    high_contrast: bool,
    reduced_motion: bool,
) -> Vec<EnvironmentEvent> {
    let mut out = Vec::new();
    if flags.theme {
        out.push(EnvironmentEvent::ColorSchemeChanged(if dark_mode {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        }));
    }
    if flags.high_contrast {
        out.push(EnvironmentEvent::Signal(
            EnvironmentSignal::ContrastModeChanged(if high_contrast {
                ContrastMode::ForcedColors
            } else {
                ContrastMode::Standard
            }),
        ));
    }
    if flags.reduced_motion {
        out.push(EnvironmentEvent::Signal(
            EnvironmentSignal::ReducedMotionChanged(reduced_motion),
        ));
    }
    out
}

/// 向有界 FIFO 队列尾部追加元素;队满时丢弃最旧元素。
pub fn push_bounded_fifo<T>(queue: &mut VecDeque<T>, item: T, cap: usize) {
    if cap == 0 {
        return;
    }
    while queue.len() >= cap {
        let _ = queue.pop_front();
    }
    queue.push_back(item);
}

/// Source of a non-control `WM_COMMAND` message (`lparam == 0 && LOWORD(wparam) != 0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WmCommandSource {
    /// Menu item click (`HIWORD(wparam) == 0`).
    Menu,
    /// Accelerator table invocation (`HIWORD(wparam) == 1`, e.g. `TranslateAcceleratorW`).
    Accelerator,
}

/// Decode a `WM_COMMAND` message generated by a menu click (`notify_code == 0`) or
/// accelerator table (`notify_code == 1`), rejecting control notifications (`notify_code >= 2`
/// or `lparam != 0`) and zero IDs.
#[must_use]
pub const fn decode_wm_command(wparam: usize, lparam: isize) -> Option<(WmCommandSource, u16)> {
    let notify_code = (wparam >> 16) as u16;
    let id = (wparam & 0xFFFF) as u16;
    if lparam != 0 || id == 0 {
        return None;
    }
    match notify_code {
        0 => Some((WmCommandSource::Menu, id)),
        1 => Some((WmCommandSource::Accelerator, id)),
        _ => None,
    }
}

/// 解码 `WM_COMMAND` 菜单项 ID(`HIWORD(wparam) == 0 && lparam == 0 && LOWORD(wparam) != 0`)。
#[must_use]
pub const fn decode_wm_command_menu_id(wparam: usize, lparam: isize) -> Option<u16> {
    match decode_wm_command(wparam, lparam) {
        Some((WmCommandSource::Menu, id)) => Some(id),
        _ => None,
    }
}

/// 格式化 Win32 菜单项标签:转义标签中的字面 `&` 以免误触发助记符,并按 `\t` 追加快捷键提示。
#[must_use]
pub fn format_menu_label(label: &str, shortcut: Option<&str>) -> String {
    let escaped = label.replace('&', "&&");
    match shortcut.filter(|s| !s.is_empty()) {
        Some(s) => format!("{escaped}\t{s}"),
        None => escaped,
    }
}

/// 将 Win32 DPI 换算为逻辑缩放因子(`0` 回退为 `1.0`,避免除零)。
#[must_use]
pub fn scale_from_dpi(dpi: u32) -> f32 {
    let eff = if dpi == 0 { DEFAULT_DPI } else { dpi };
    eff as f32 / DEFAULT_DPI as f32
}

/// 将逻辑像素尺寸按 DPI 换算为物理像素(四舍五入,零值保持为 `0`,正值至少 `1`)。
#[must_use]
pub fn logical_to_physical(v: u32, dpi: u32) -> u32 {
    if v == 0 {
        return 0;
    }
    let eff = if dpi == 0 { DEFAULT_DPI } else { dpi };
    let scaled = (f64::from(v) * f64::from(eff) / f64::from(DEFAULT_DPI)).round();
    scaled.clamp(1.0, u32::MAX as f64) as u32
}

/// 将有符号物理像素坐标按 DPI 换算为逻辑像素(支持多屏负坐标)。
#[must_use]
pub fn physical_to_logical(px: i32, dpi: u32) -> f32 {
    px as f32 / scale_from_dpi(dpi)
}

/// Convert physical Win32 client coordinates `(x, y)` to logical dp using [`scale_from_dpi`].
#[must_use]
pub fn logical_point_from_physical(x: i32, y: i32, dpi: u32) -> (f32, f32) {
    (physical_to_logical(x, dpi), physical_to_logical(y, dpi))
}

/// Convert physical Win32 client size `(w, h)` to logical dp using [`scale_from_dpi`].
#[must_use]
pub fn logical_size_from_physical(w: i32, h: i32, dpi: u32) -> forma_kernel::Size<f32> {
    let scale = scale_from_dpi(dpi);
    forma_kernel::Size {
        width: w.max(0) as f32 / scale,
        height: h.max(0) as f32 / scale,
    }
}

/// Decision returned by [`classify_win32_nchittest`] for `WM_NCHITTEST`.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Win32NcHitResult {
    /// Defer to `DefWindowProcW` (preserves native caption, min/max/close buttons, and frame).
    DefWindowProc,
    /// Return `HTCLIENT`.
    Client,
    /// Return `HTCAPTION`.
    Caption,
    /// Return the corresponding `HTTOP*`/`HTBOTTOM*`/`HTLEFT`/`HTRIGHT` resize code.
    Resize(forma_kernel::ResizeEdge),
}

/// Classify a Win32 `WM_NCHITTEST` hit in logical client coordinates.
///
/// When `spec.decorations` is `true`, non-client points outside `[0, w) × [0, h)` (such as the
/// native caption bar, min/max/close buttons, and outer frame) always defer to `DefWindowProcW`.
/// Inside the client area with `transparent_titlebar: true`, only `Drag` (`HTCAPTION`) or
/// interactive rects overlapping `spec.drag_regions` (`HTCLIENT`) are intercepted.
#[must_use]
pub fn classify_win32_nchittest(
    spec: &forma_kernel::WindowChromeSpec,
    window_size: forma_kernel::Size<f32>,
    logical_pt: (f32, f32),
    interactive_rects: &[forma_kernel::Rect],
) -> Win32NcHitResult {
    if spec.decorations {
        if !spec.transparent_titlebar {
            return Win32NcHitResult::DefWindowProc;
        }
        let (x, y) = logical_pt;
        let w = window_size.width;
        let h = window_size.height;
        if !w.is_finite()
            || !h.is_finite()
            || !x.is_finite()
            || !y.is_finite()
            || w <= 0.0
            || h <= 0.0
            || x < 0.0
            || y < 0.0
            || x >= w
            || y >= h
        {
            return Win32NcHitResult::DefWindowProc;
        }
        let in_drag_region = spec
            .drag_regions
            .iter()
            .any(|rect| forma_kernel::rect_contains_point(*rect, x, y));
        return match forma_kernel::resolve_chrome_hit_zone(
            spec,
            window_size,
            logical_pt,
            interactive_rects,
        ) {
            forma_kernel::ChromeHitZone::Drag => Win32NcHitResult::Caption,
            forma_kernel::ChromeHitZone::Client if in_drag_region => Win32NcHitResult::Client,
            _ => Win32NcHitResult::DefWindowProc,
        };
    }
    match forma_kernel::resolve_chrome_hit_zone(spec, window_size, logical_pt, interactive_rects) {
        forma_kernel::ChromeHitZone::Client => Win32NcHitResult::Client,
        forma_kernel::ChromeHitZone::Drag => Win32NcHitResult::Caption,
        forma_kernel::ChromeHitZone::Resize(edge) => Win32NcHitResult::Resize(edge),
    }
}

/// Compute Win32 capabilities based on active tray presence and Toast availability so
/// `NOTIFICATIONS` is never faked.
#[cfg_attr(not(windows), allow(dead_code))]
#[must_use]
pub fn win32_shell_capabilities(
    has_tray_item: bool,
    toast_available: bool,
    gpu_enabled: bool,
) -> forma_runtime::PlatformCapabilities {
    use forma_runtime::PlatformCapabilities;

    let mut caps = PlatformCapabilities::PRESENT_PIXELS
        | PlatformCapabilities::MULTI_WINDOW
        | PlatformCapabilities::IME
        | PlatformCapabilities::CLIPBOARD
        | PlatformCapabilities::NATIVE_MENU
        | PlatformCapabilities::ACCESSIBILITY
        | PlatformCapabilities::CURSOR
        | PlatformCapabilities::WINDOW_CHROME
        | PlatformCapabilities::NATIVE_POPUP
        | PlatformCapabilities::FILE_DIALOG
        | PlatformCapabilities::GLOBAL_HOTKEY
        | PlatformCapabilities::SYSTEM_TRAY;
    if has_tray_item || toast_available {
        caps |= PlatformCapabilities::NOTIFICATIONS;
    }
    if gpu_enabled {
        caps |= PlatformCapabilities::GPU_SURFACE;
    }
    caps
}

/// `HRESULT_FROM_WIN32(ERROR_CANCELLED)` (`0x8007_04C7`).
pub const HRESULT_ERROR_CANCELLED: i32 = 0x8007_04C7u32 as i32;

/// Maximum encoded icon bytes accepted for Win32 custom tray `HICON` decoding (1 MiB).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub const MAX_TRAY_ICON_BYTES: usize = 1_048_576;

/// Win32 `FVIRTKEY` accelerator flag (compile-time asserted in `ffi.rs`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub const WIN32_FVIRTKEY: u8 = 0x01;
/// Win32 `FSHIFT` accelerator flag (compile-time asserted in `ffi.rs`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub const WIN32_FSHIFT: u8 = 0x04;
/// Win32 `FCONTROL` accelerator flag (compile-time asserted in `ffi.rs`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub const WIN32_FCONTROL: u8 = 0x08;
/// Win32 `FALT` accelerator flag (compile-time asserted in `ffi.rs`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub const WIN32_FALT: u8 = 0x10;

/// Supported encoded image format for Win32 custom tray icon bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayIconFormat {
    /// PNG bytes decoded natively by `CreateIconFromResourceEx` (Vista+).
    Png,
}

/// Pure-safe accelerator table entry mirroring Win32 `ACCEL`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Win32AccelEntry {
    /// `FVIRTKEY` | optional `FSHIFT`/`FCONTROL`/`FALT`.
    pub f_virt: u8,
    /// Virtual-key code (`VK_*`).
    pub key: u16,
    /// Non-zero menu command ID matching `Win32TrayMenuItem::command_id`.
    pub cmd: u16,
}

/// Normalized Win32 tray popup menu entry built from [`crate::shell::TrayMenuItem`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Win32TrayMenuItem {
    /// Caller-assigned stable item identifier echoed in [`crate::shell::ShellEvent::MenuItemTriggered`].
    pub id: u64,
    /// 1-based `u16`-safe Win32 command ID (`0` for separators).
    pub command_id: u32,
    /// Escaped label with optional `\t<Shortcut>` suffix.
    pub label: String,
    /// Whether the menu item is enabled.
    pub enabled: bool,
    /// Whether this entry renders as `MF_SEPARATOR`.
    pub separator: bool,
    /// Optional parsed `ACCEL` binding for enabled non-separator items.
    pub accel: Option<Win32AccelEntry>,
}

/// Result of a live Win32 UIA `IRawElementProviderSimple` + `IInvokeProvider::Invoke` probe.
#[cfg(windows)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Win32UiaProbeResult {
    /// Whether `SendMessageW(hwnd, WM_GETOBJECT, 0, UiaRootObjectId)` returned non-zero.
    pub wm_getobject_nonzero: bool,
    /// `UIA_NamePropertyId` string value.
    pub name: String,
    /// `UIA_ControlTypePropertyId` integer value.
    pub control_type_id: i32,
    /// `UIA_IsEnabledPropertyId` boolean value.
    pub is_enabled: bool,
    /// `UIA_HasKeyboardFocusPropertyId` boolean value.
    pub has_keyboard_focus: bool,
    /// `HRESULT` returned by `IInvokeProvider::Invoke`.
    pub invoke_hr: i32,
}

/// Win32 `S_OK` (`0x0000_0000`, compile-time asserted against `windows-sys` in `ffi.rs`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) const WIN32_S_OK: i32 = 0;
/// Win32 `S_FALSE` (`0x0000_0001`, compile-time asserted against `windows-sys` in `ffi.rs`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) const WIN32_S_FALSE: i32 = 1;
/// Win32 `RPC_E_CHANGED_MODE` (`0x8001_0106`, compile-time asserted in `ffi.rs`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) const WIN32_RPC_E_CHANGED_MODE: i32 = 0x8001_0106u32 as i32;
/// Win32 `E_INVALIDARG` (`0x8007_0057`, compile-time asserted in `ffi.rs`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) const WIN32_E_INVALIDARG: i32 = 0x8007_0057u32 as i32;
/// Win32 `E_FAIL` (`0x8000_4005`, compile-time asserted in `ffi.rs`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) const WIN32_E_FAIL: i32 = 0x8000_4005u32 as i32;

/// Returns `true` iff `RoInitialize` acquired a WinRT apartment reference that must be
/// balanced with `RoUninitialize` (`S_OK` or `S_FALSE`; `SPEC-V6-01-R6`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
#[must_use]
pub(crate) const fn should_ro_uninitialize(hr: i32) -> bool {
    hr == WIN32_S_OK || hr == WIN32_S_FALSE
}

/// Atomically replaces a retained COM sink slot without losing the old sink on missing
/// `AddRef`, borrow conflicts, or `AddRef` panics (`SPEC-V6-01-R6`).
///
/// Drops the `RefCell` borrow before invoking `release` so re-entrant `IUnknown::Release`
/// callbacks cannot trigger a `BorrowMutError`. Generic over `T: Copy` to preserve raw
/// pointer provenance end-to-end without `usize` round-trips.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn replace_retained_sink_slot<T: Copy>(
    slot: &std::cell::RefCell<Option<T>>,
    new_sink: T,
    add_ref: Option<impl FnOnce(T)>,
    release: impl FnOnce(T),
) -> Result<(), i32> {
    let Some(add_ref_fn) = add_ref else {
        return Err(WIN32_E_INVALIDARG);
    };
    let Ok(mut guard) = slot.try_borrow_mut() else {
        return Err(WIN32_E_FAIL);
    };
    add_ref_fn(new_sink);
    let old = guard.replace(new_sink);
    drop(guard);
    if let Some(prev) = old {
        release(prev);
    }
    Ok(())
}

/// Returns `true` iff `CoInitializeEx` acquired a COM apartment reference that must be
/// balanced with `CoUninitialize` (`S_OK` or `S_FALSE`; never `RPC_E_CHANGED_MODE`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
#[must_use]
pub(crate) const fn should_balance_com_init(hr: i32) -> bool {
    should_ro_uninitialize(hr)
}

/// Build a single `COMDLG_FILTERSPEC` name/pattern pair for `IFileOpenDialog::SetFileTypes`.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
#[must_use]
pub fn build_open_dialog_filter_specs(extensions: &[String]) -> Option<(String, String)> {
    let patterns: Vec<String> = extensions
        .iter()
        .map(|ext| {
            ext.replace('\0', "")
                .trim()
                .trim_start_matches(['*', '.'])
                .to_owned()
        })
        .filter(|ext| !ext.is_empty())
        .map(|ext| format!("*.{ext}"))
        .collect();
    if patterns.is_empty() {
        return None;
    }
    Some(("Allowed Files".to_owned(), patterns.join(";")))
}

/// Distinguish user cancel (`Ok(false)`) from COM failure (`Err`) and selection (`Ok(true)`).
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] for any negative `HRESULT` other than
/// [`HRESULT_ERROR_CANCELLED`].
pub fn map_file_dialog_show_hresult(dialog_name: &str, hr: i32) -> Result<bool, FormaError> {
    if hr >= 0 {
        Ok(true)
    } else if hr == HRESULT_ERROR_CANCELLED {
        Ok(false)
    } else {
        Err(FormaError::InvalidOperation {
            reason: format!("{dialog_name}::Show failed (hr=0x{:08x})", hr as u32),
        })
    }
}

/// Distinguish user cancel (`Ok(false)`) from COM failure (`Err`) and selection (`Ok(true)`).
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] for any negative `HRESULT` other than
/// [`HRESULT_ERROR_CANCELLED`].
pub fn map_save_dialog_show_hresult(hr: i32) -> Result<bool, FormaError> {
    map_file_dialog_show_hresult("IFileSaveDialog", hr)
}

/// Decoded Win32 `NOTIFYICON_VERSION_4` tray callback event kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Win32TrayCallbackKind {
    /// Context menu requested (`WM_CONTEXTMENU` / `WM_RBUTTONUP`).
    ContextMenu,
    /// Primary tray activation (`NIN_SELECT` / `NIN_KEYSELECT` / `WM_LBUTTONUP`).
    Activate,
}

/// Owned event emitted by a Win32 system-tray icon or popup context menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Win32TrayEvent {
    /// Primary click/keyboard activation on tray icon `uid`.
    Activated {
        /// Tray icon `uID` (masked to 16 bits under `NOTIFYICON_VERSION_4`).
        uid: u32,
    },
    /// User chose `command_id` from tray icon `uid`'s popup menu.
    MenuCommand {
        /// Tray icon `uID` (masked to 16 bits under `NOTIFYICON_VERSION_4`).
        uid: u32,
        /// Selected menu command identifier.
        command_id: u32,
    },
}

/// Map `LOWORD(lparam)` from `WM_FORMA_TRAY` into a [`Win32TrayCallbackKind`], gated on
/// `NOTIFYICON_VERSION_4` negotiation so duplicate mouse-up and v4 callbacks are never emitted.
#[must_use]
pub const fn decode_tray_callback_event(
    lparam: isize,
    is_v4: bool,
) -> Option<Win32TrayCallbackKind> {
    let msg = (lparam & 0xFFFF) as u32;
    if is_v4 {
        match msg {
            0x007B => Some(Win32TrayCallbackKind::ContextMenu),
            0x0400 | 0x0401 => Some(Win32TrayCallbackKind::Activate),
            _ => None,
        }
    } else {
        match msg {
            0x0205 => Some(Win32TrayCallbackKind::ContextMenu),
            0x0202 => Some(Win32TrayCallbackKind::Activate),
            _ => None,
        }
    }
}

/// Extract `(uid, event_kind)` from a `NOTIFYICON_VERSION_4` callback `lparam`.
#[must_use]
pub const fn decode_tray_v4_lparam(lparam: isize) -> (u32, Option<Win32TrayCallbackKind>) {
    let uid = ((lparam >> 16) & 0xFFFF) as u32;
    (uid, decode_tray_callback_event(lparam, true))
}

/// Resolve `(uid, event_kind)` using per-tray `is_v4` negotiation state:
/// - v4 icons carry `uID` in `HIWORD(lparam)` and handle `WM_CONTEXTMENU`/`NIN_*SELECT` only;
/// - legacy icons carry `uID` in `wparam` and handle `WM_RBUTTONUP`/`WM_LBUTTONUP` only.
#[must_use]
pub fn resolve_tray_callback(
    wparam: usize,
    lparam: isize,
    lookup_is_v4: impl Fn(u32) -> Option<bool>,
) -> Option<(u32, Win32TrayCallbackKind)> {
    let v4_uid = ((lparam >> 16) & 0xFFFF) as u32;
    if lookup_is_v4(v4_uid) == Some(true) {
        return decode_tray_callback_event(lparam, true).map(|kind| (v4_uid, kind));
    }
    let legacy_uid = (wparam & 0xFFFF) as u32;
    if lookup_is_v4(legacy_uid) == Some(false) {
        return decode_tray_callback_event(lparam, false).map(|kind| (legacy_uid, kind));
    }
    None
}

fn escape_xml_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// Build an XML-escaped `ToastGeneric` payload for WinRT `ToastNotificationManager`.
#[must_use]
pub fn build_win32_toast_xml(spec: &crate::shell::NotificationSpec) -> String {
    let mut xml = String::from("<toast><visual><binding template=\"ToastGeneric\"><text>");
    xml.push_str(&escape_xml_text(&spec.title));
    xml.push_str("</text>");
    if let Some(sub) = spec
        .subtitle
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        xml.push_str("<text>");
        xml.push_str(&escape_xml_text(sub));
        xml.push_str("</text>");
    }
    xml.push_str("<text>");
    xml.push_str(&escape_xml_text(&spec.body));
    xml.push_str("</text></binding></visual>");
    if spec.silent {
        xml.push_str("<audio silent=\"true\"/>");
    }
    xml.push_str("</toast>");
    xml
}

/// Maximum UTF-16 code units buffered inside [`TsfCompositionTracker`].
pub const MAX_TSF_BUFFER_UNITS: usize = 16_384;

/// State transition produced by [`TsfCompositionTracker`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TsfImeTransition {
    /// Composition session opened.
    Start,
    /// Active preedit text changed.
    Preedit(String),
    /// Composition committed with final text.
    Commit(String),
    /// Composition cancelled without commit.
    Cancel,
}

/// Pure-safe UTF-16 composition buffer and span tracker for Win32 TSF `ITextStoreACP`.
#[derive(Clone, Debug, Default)]
pub struct TsfCompositionTracker {
    buf: Vec<u16>,
    comp_span: Option<(usize, usize)>,
    sel: (usize, usize),
}

impl TsfCompositionTracker {
    /// Construct an empty composition tracker.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            buf: Vec::new(),
            comp_span: None,
            sel: (0, 0),
        }
    }

    /// Current UTF-16 buffer length in code units.
    #[must_use]
    pub fn len_units(&self) -> usize {
        self.buf.len()
    }

    /// Read slice `[start, end)` clamped to buffer bounds.
    #[must_use]
    pub fn slice_units(&self, start: usize, end: usize) -> &[u16] {
        let s = start.min(self.buf.len());
        let e = end.min(self.buf.len()).max(s);
        &self.buf[s..e]
    }

    /// Current selection `(start, end)` in UTF-16 code units.
    #[must_use]
    pub const fn selection(&self) -> (usize, usize) {
        self.sel
    }

    /// Update selection clamped to buffer bounds.
    pub fn set_selection(&mut self, start: usize, end: usize) {
        let len = self.buf.len();
        let s = start.min(len);
        let e = end.min(len).max(s);
        self.sel = (s, e);
    }

    /// Begin a composition session if none is active.
    pub fn start_composition(&mut self) -> Option<TsfImeTransition> {
        if self.comp_span.is_some() {
            return None;
        }
        let pos = self.sel.0.min(self.buf.len());
        self.comp_span = Some((pos, pos));
        Some(TsfImeTransition::Start)
    }

    /// Replace UTF-16 range `[start, end)` with `text` (UTF-8), enforcing [`MAX_TSF_BUFFER_UNITS`].
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if resulting buffer exceeds [`MAX_TSF_BUFFER_UNITS`].
    pub fn replace_range(
        &mut self,
        start: usize,
        end: usize,
        text: &str,
    ) -> Result<Option<TsfImeTransition>, FormaError> {
        let units: Vec<u16> = text.encode_utf16().collect();
        self.replace_range_utf16(start, end, &units)
    }

    /// Replace UTF-16 range `[start, end)` with raw UTF-16 code units.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if resulting buffer exceeds [`MAX_TSF_BUFFER_UNITS`].
    pub fn replace_range_utf16(
        &mut self,
        start: usize,
        end: usize,
        units: &[u16],
    ) -> Result<Option<TsfImeTransition>, FormaError> {
        let s = start.min(self.buf.len());
        let e = end.min(self.buf.len()).max(s);
        let new_len = self
            .buf
            .len()
            .saturating_sub(e - s)
            .saturating_add(units.len());
        if new_len > MAX_TSF_BUFFER_UNITS {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "TSF composition buffer {new_len} exceeds cap {MAX_TSF_BUFFER_UNITS}"
                ),
            });
        }
        self.buf.splice(s..e, units.iter().copied());
        let new_end = s + units.len();
        self.sel = (new_end, new_end);
        if let Some((cs, ce)) = self.comp_span {
            let ns = cs.min(s);
            let ne = ce.max(e).saturating_sub(e - s).saturating_add(units.len());
            self.comp_span = Some((ns, ne.min(self.buf.len())));
            let text = String::from_utf16_lossy(&self.buf[ns..ne.min(self.buf.len())]);
            return Ok(Some(TsfImeTransition::Preedit(text)));
        }
        if !units.is_empty() {
            return Ok(Some(TsfImeTransition::Commit(String::from_utf16_lossy(
                units,
            ))));
        }
        Ok(None)
    }

    /// Finish the active composition session (`commit == true` emits [`TsfImeTransition::Commit`]).
    pub fn end_composition(&mut self, commit: bool) -> Option<TsfImeTransition> {
        let (cs, ce) = self.comp_span.take()?;
        let s = cs.min(self.buf.len());
        let e = ce.min(self.buf.len()).max(s);
        let text = String::from_utf16_lossy(&self.buf[s..e]);
        self.buf.clear();
        self.sel = (0, 0);
        if commit && !text.is_empty() {
            Some(TsfImeTransition::Commit(text))
        } else {
            Some(TsfImeTransition::Cancel)
        }
    }
}

/// Hard cap on live relation targets returned per UIA relation property.
#[cfg(any(windows, test))]
pub const MAX_UIA_RELATION_TARGETS: usize = 64;

/// UIA element-relation property kind (`SPEC-V5-05-R2`).
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Win32UiaRelationKind {
    /// `UIA_LabeledByPropertyId` (`30018`) mapped from [`AxRelation::LabelledBy`].
    LabeledBy,
    /// `UIA_DescribedByPropertyId` (`30105`) mapped from `DescribedBy | ErrorMessage`.
    DescribedBy,
    /// `UIA_ControllerForPropertyId` (`30104`) mapped from [`AxRelation::Controls`].
    ControllerFor,
}

/// Resolve live, deduplicated, bounded target node IDs for a UIA relation property.
#[cfg(any(windows, test))]
#[must_use]
pub fn uia_relation_targets(
    relations: &[(AxRelation, u64)],
    live_elements: &BTreeMap<u64, Win32AxElement>,
    kind: Win32UiaRelationKind,
) -> Vec<u64> {
    let mut out = Vec::new();
    for &(rel, target_id) in relations {
        let matches = match kind {
            Win32UiaRelationKind::LabeledBy => rel == AxRelation::LabelledBy,
            Win32UiaRelationKind::DescribedBy => {
                matches!(rel, AxRelation::DescribedBy | AxRelation::ErrorMessage)
            }
            Win32UiaRelationKind::ControllerFor => rel == AxRelation::Controls,
        };
        if matches && live_elements.contains_key(&target_id) && !out.contains(&target_id) {
            out.push(target_id);
            if kind == Win32UiaRelationKind::LabeledBy || out.len() >= MAX_UIA_RELATION_TARGETS {
                break;
            }
        }
    }
    out
}

/// Format Win32 balloon notification body text (includes optional non-empty subtitle).
#[cfg_attr(not(windows), allow(dead_code))]
#[must_use]
pub fn format_win32_balloon_body(subtitle: Option<&str>, body: &str) -> String {
    match subtitle.map(str::trim).filter(|s| !s.is_empty()) {
        Some(sub) if body.is_empty() => sub.to_owned(),
        Some(sub) => format!("{sub}\n{body}"),
        None => body.to_owned(),
    }
}

/// Compute physical Win32 popup origin/size from logical anchor coordinates and DPI.
#[cfg_attr(not(windows), allow(dead_code))]
#[must_use]
pub fn scale_win32_popup_geometry(
    anchor_x: f32,
    anchor_y_bottom: f32,
    width: u32,
    height: u32,
    dpi: u32,
) -> (i32, i32, u32, u32) {
    let scale = scale_from_dpi(dpi);
    let phys_x = (f64::from(anchor_x) * f64::from(scale)).round();
    let phys_y = (f64::from(anchor_y_bottom) * f64::from(scale)).round();
    let x = phys_x.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
    let y = phys_y.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
    (
        x,
        y,
        logical_to_physical(width.max(1), dpi),
        logical_to_physical(height.max(1), dpi),
    )
}

/// Parse an ASCII global hotkey descriptor (e.g. `"Ctrl+Alt+K"`) into Win32 `(modifiers, vk)`.
#[cfg_attr(not(windows), allow(dead_code))]
#[must_use]
pub fn parse_win32_hotkey(shortcut: &str) -> Option<(u32, u32)> {
    const MOD_ALT: u32 = 0x0001;
    const MOD_CONTROL: u32 = 0x0002;
    const MOD_SHIFT: u32 = 0x0004;
    const MOD_WIN: u32 = 0x0008;
    let mut parts: Vec<&str> = shortcut.split('+').map(str::trim).collect();
    if parts.len() < 2 {
        return None;
    }
    let key = parts.pop()?;
    let mut mods = 0u32;
    for tok in parts {
        match tok.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "alt" | "option" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" | "super" | "meta" | "cmd" => mods |= MOD_WIN,
            _ => return None,
        }
    }
    if mods == 0 {
        return None;
    }
    let vk = if key.len() == 1 {
        let b = key.as_bytes()[0].to_ascii_uppercase();
        if b.is_ascii_alphanumeric() {
            u32::from(b)
        } else {
            return None;
        }
    } else if let Some(rest) = key.strip_prefix('F').or_else(|| key.strip_prefix('f')) {
        let n: u32 = rest.parse().ok()?;
        if (1..=12).contains(&n) {
            0x70 + (n - 1)
        } else {
            return None;
        }
    } else {
        match key.to_ascii_lowercase().as_str() {
            "space" => 0x20,
            "enter" | "return" => 0x0D,
            "escape" | "esc" => 0x1B,
            "tab" => 0x09,
            _ => return None,
        }
    };
    Some((mods, vk))
}

/// 解析 `ImmGetCompositionStringW` 返回的字节长度。
///
/// `bytes < 0` 表示无数据或错误(`None`);`bytes == 0` 返回 `Some(0)` 以表示空预编辑串,
/// 让退格删光预编辑字符时能够及时清空组合态。
#[must_use]
pub const fn classify_imm_buffer_bytes(bytes: i32) -> Option<usize> {
    if bytes < 0 {
        None
    } else {
        Some((bytes as usize) / 2)
    }
}

/// `WM_IME_ENDCOMPOSITION` 结束组合时决定是否发出取消事件。
///
/// 返回 `true` 表示本次结束未经过 `GCS_RESULTSTR` 提交,应发出 `Cancel`;
/// 无论返回值如何都会将 `ime_committed` 复位为 `false`。
#[must_use]
pub const fn take_ime_end_should_cancel(ime_committed: &mut bool) -> bool {
    let committed = *ime_committed;
    *ime_committed = false;
    !committed
}

/// Validate owner `hwnd != 0` before parsing a Win32 global hotkey shortcut.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `hwnd == 0` or `shortcut` is unsupported.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub fn validate_win32_hotkey_hwnd(hwnd: isize, shortcut: &str) -> Result<(u32, u32), FormaError> {
    if hwnd == 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "RegisterHotKey requires a valid owner window (hwnd == 0) for `{shortcut}`"
            ),
        });
    }
    parse_win32_hotkey(shortcut).ok_or_else(|| FormaError::InvalidOperation {
        reason: format!("unsupported Win32 hotkey shortcut `{shortcut}`"),
    })
}

/// Validate optional custom tray icon bytes without panicking on empty, corrupt, or oversized input.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
#[must_use]
pub fn validate_tray_icon_bytes(bytes: &[u8]) -> Option<TrayIconFormat> {
    const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < PNG_MAGIC.len() || bytes.len() > MAX_TRAY_ICON_BYTES {
        return None;
    }
    bytes.starts_with(PNG_MAGIC).then_some(TrayIconFormat::Png)
}

/// Parse an ASCII shortcut into a Win32 `ACCEL` entry (`MOD_WIN` is rejected as unsupported by `ACCEL`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
#[must_use]
pub fn parse_win32_accel(shortcut: &str, cmd: u16) -> Option<Win32AccelEntry> {
    const MOD_ALT: u32 = 0x0001;
    const MOD_CONTROL: u32 = 0x0002;
    const MOD_SHIFT: u32 = 0x0004;
    const MOD_WIN: u32 = 0x0008;
    if cmd == 0 {
        return None;
    }
    let (mods, vk) = parse_win32_hotkey(shortcut)?;
    if (mods & MOD_WIN) != 0 {
        return None;
    }
    let mut f_virt = WIN32_FVIRTKEY;
    if (mods & MOD_SHIFT) != 0 {
        f_virt |= WIN32_FSHIFT;
    }
    if (mods & MOD_CONTROL) != 0 {
        f_virt |= WIN32_FCONTROL;
    }
    if (mods & MOD_ALT) != 0 {
        f_virt |= WIN32_FALT;
    }
    Some(Win32AccelEntry {
        f_virt,
        key: u16::try_from(vk).ok()?,
        cmd,
    })
}

/// Inclusive lower bound for Win32 window menu bar `u16` command IDs (`1..=0x7FFF`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub const WIN32_MENU_BAR_CMD_MIN: u16 = 1;
/// Inclusive upper bound for Win32 window menu bar `u16` command IDs (`1..=0x7FFF`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub const WIN32_MENU_BAR_CMD_MAX: u16 = 0x7FFF;
/// Inclusive lower bound for Win32 system tray menu/accelerator `u16` command IDs (`0x8000..=0xFFFF`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub const WIN32_TRAY_CMD_MIN: u16 = 0x8000;
/// Inclusive upper bound for Win32 system tray menu/accelerator `u16` command IDs (`0x8000..=0xFFFF`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub const WIN32_TRAY_CMD_MAX: u16 = 0xFFFF;

/// Decide whether a temporarily removed `HACCEL` handle may be re-inserted after
/// `TranslateAcceleratorW` returns (prevents resurrecting replaced/removed tray menus).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
#[must_use]
pub const fn should_reinsert_tray_accel(
    has_menu: bool,
    saved_gen: u64,
    current_gen: Option<u64>,
) -> bool {
    match current_gen {
        Some(curr_gen) => has_menu && curr_gen == saved_gen,
        None => false,
    }
}

/// Reusable allocator for Win32 system-tray command IDs within
/// [`WIN32_TRAY_CMD_MIN`]..=[`WIN32_TRAY_CMD_MAX`].
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
#[derive(Clone, Debug)]
pub struct Win32TrayCmdIdAllocator {
    next: u32,
    free: BTreeSet<u16>,
}

impl Default for Win32TrayCmdIdAllocator {
    fn default() -> Self {
        Self {
            next: u32::from(WIN32_TRAY_CMD_MIN),
            free: BTreeSet::new(),
        }
    }
}

impl Win32TrayCmdIdAllocator {
    /// Create an empty allocator starting at [`WIN32_TRAY_CMD_MIN`].
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Allocate the lowest available tray command ID inside `WIN32_TRAY_CMD_MIN..=WIN32_TRAY_CMD_MAX`.
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub fn alloc(&mut self) -> Option<u16> {
        if let Some(id) = self.free.pop_first() {
            return Some(id);
        }
        if self.next > u32::from(WIN32_TRAY_CMD_MAX) {
            return None;
        }
        let id = self.next as u16;
        self.next = self.next.saturating_add(1);
        Some(id)
    }

    /// Reclaim a previously allocated tray command ID (ignores out-of-band or unallocated IDs).
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub fn free(&mut self, id: u16) {
        if id < WIN32_TRAY_CMD_MIN || u32::from(id) >= self.next {
            return;
        }
        self.free.insert(id);
        self.compact();
    }

    /// Reclaim multiple previously allocated tray command IDs.
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub fn free_all(&mut self, ids: impl IntoIterator<Item = u16>) {
        for id in ids {
            if id >= WIN32_TRAY_CMD_MIN && u32::from(id) < self.next {
                self.free.insert(id);
            }
        }
        self.compact();
    }

    fn compact(&mut self) {
        while self.next > u32::from(WIN32_TRAY_CMD_MIN)
            && self.free.remove(&((self.next - 1) as u16))
        {
            self.next -= 1;
        }
    }
}

fn build_win32_tray_menu_items_inner(
    items: &[crate::shell::TrayMenuItem],
    mut next_cmd: impl FnMut() -> Option<u16>,
) -> (Vec<Win32TrayMenuItem>, Vec<Win32AccelEntry>) {
    let mut out_items = Vec::with_capacity(items.len());
    let mut accels = Vec::new();
    for item in items {
        if item.separator {
            out_items.push(Win32TrayMenuItem {
                id: item.id,
                command_id: 0,
                label: String::new(),
                enabled: false,
                separator: true,
                accel: None,
            });
            continue;
        }
        let Some(cmd) = next_cmd() else {
            break;
        };
        let label = format_menu_label(&item.label, item.shortcut.as_deref());
        let accel = if item.enabled {
            item.shortcut
                .as_deref()
                .and_then(|s| parse_win32_accel(s, cmd))
        } else {
            None
        };
        if let Some(entry) = accel {
            accels.push(entry);
        }
        out_items.push(Win32TrayMenuItem {
            id: item.id,
            command_id: u32::from(cmd),
            label,
            enabled: item.enabled,
            separator: false,
            accel,
        });
    }
    (out_items, accels)
}

/// Build escaped `\t<Accel>` tray menu entries and matching `ACCEL` descriptors using a reusable
/// [`Win32TrayCmdIdAllocator`] inside the disjoint tray band
/// [`WIN32_TRAY_CMD_MIN`]..=[`WIN32_TRAY_CMD_MAX`].
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
#[must_use]
pub fn build_win32_tray_menu_items_with_alloc(
    items: &[crate::shell::TrayMenuItem],
    alloc: &mut Win32TrayCmdIdAllocator,
) -> (Vec<Win32TrayMenuItem>, Vec<Win32AccelEntry>) {
    build_win32_tray_menu_items_inner(items, || alloc.alloc())
}

/// Build escaped `\t<Accel>` tray menu entries and matching `ACCEL` descriptors using a caller
/// cursor inside the disjoint tray band [`WIN32_TRAY_CMD_MIN`]..=[`WIN32_TRAY_CMD_MAX`].
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
#[must_use]
pub fn build_win32_tray_menu_items_from(
    items: &[crate::shell::TrayMenuItem],
    next_cmd: &mut u32,
) -> (Vec<Win32TrayMenuItem>, Vec<Win32AccelEntry>) {
    if *next_cmd < u32::from(WIN32_TRAY_CMD_MIN) {
        *next_cmd = u32::from(WIN32_TRAY_CMD_MIN);
    }
    build_win32_tray_menu_items_inner(items, || {
        if *next_cmd > u32::from(WIN32_TRAY_CMD_MAX) {
            return None;
        }
        let cmd = *next_cmd as u16;
        *next_cmd = next_cmd.saturating_add(1);
        Some(cmd)
    })
}

/// Build escaped `\t<Accel>` tray menu entries and matching `ACCEL` descriptors starting at
/// [`WIN32_TRAY_CMD_MIN`].
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
#[must_use]
pub fn build_win32_tray_menu_items(
    items: &[crate::shell::TrayMenuItem],
) -> (Vec<Win32TrayMenuItem>, Vec<Win32AccelEntry>) {
    let mut next_cmd = u32::from(WIN32_TRAY_CMD_MIN);
    build_win32_tray_menu_items_from(items, &mut next_cmd)
}

/// Compute `DwmExtendFrameIntoClientArea` margins matching `backdrop`.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
#[must_use]
pub const fn dwm_backdrop_margins(backdrop: NativeBackdrop) -> (i32, i32, i32, i32) {
    match backdrop {
        NativeBackdrop::None => (0, 0, 0, 0),
        NativeBackdrop::Mica | NativeBackdrop::Acrylic => (-1, -1, -1, -1),
    }
}

/// Convert a DWM `HRESULT` into `Result<(), FormaError>` without swallowing failures.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `hr < 0`.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub fn check_dwm_hresult(op: &str, hr: i32) -> Result<(), FormaError> {
    if hr < 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("{op} failed: 0x{hr:08X}"),
        });
    }
    Ok(())
}

/// 将 [`NativeBackdrop`] 映射为 Windows 11 `DWM_SYSTEMBACKDROP_TYPE` 枚举值。
#[must_use]
pub const fn dwm_backdrop_value(backdrop: NativeBackdrop) -> i32 {
    match backdrop {
        NativeBackdrop::None => 1,
        NativeBackdrop::Mica => 2,
        NativeBackdrop::Acrylic => 3,
    }
}

/// 从 4 个修饰键状态构造跨端 [`KeyModifiers`]。
#[must_use]
pub const fn decode_win32_modifiers(
    shift: bool,
    ctrl: bool,
    alt: bool,
    meta: bool,
) -> KeyModifiers {
    let mut bits = KeyModifiers::NONE;
    if shift {
        bits |= KeyModifiers::SHIFT;
    }
    if ctrl {
        bits |= KeyModifiers::CTRL;
    }
    if alt {
        bits |= KeyModifiers::ALT;
    }
    if meta {
        bits |= KeyModifiers::META;
    }
    KeyModifiers::from_bits(bits)
}

/// 将 Win32 鼠标消息码映射为跨端 [`PointerButton`]。
#[must_use]
pub const fn decode_win32_pointer_button(msg: u32) -> Option<PointerButton> {
    match msg {
        0x0201 | 0x0202 => Some(PointerButton::Primary),
        0x0204 | 0x0205 => Some(PointerButton::Secondary),
        0x0207 | 0x0208 => Some(PointerButton::Middle),
        _ => None,
    }
}

/// 将 Win32 触点切片装入有界 [`TouchBatch`]（最多 10 点，超出安全截断）。
#[must_use]
pub fn decode_win32_touch_points(points: &[TouchPoint]) -> TouchBatch {
    TouchBatch::from_slice(points)
}

/// 将 Win32 UI Automation `IInvokeProvider::Invoke` 反向调用映射为语义动作（忽略过期 ID）。
#[must_use]
pub fn map_uia_invoke_to_semantic_action(
    runtime_id: u64,
    live_nodes: &[u64],
) -> Option<(NodeId, AxAction)> {
    crate::resolve_a11y_reverse_action(runtime_id, live_nodes, AxAction::Press)
}

/// 从 Win32 `LPARAM` 提取有符号低 16 位(X 坐标,支持多屏/拖动负值)。
#[must_use]
pub const fn signed_loword(value: isize) -> i32 {
    (value as u16) as i16 as i32
}

/// 从 Win32 `LPARAM` 提取有符号高 16 位(Y 坐标,支持多屏/拖动负值)。
#[must_use]
pub const fn signed_hiword(value: isize) -> i32 {
    ((value >> 16) as u16) as i16 as i32
}

/// `WM_CHAR` UTF-16 代理对增量解码器。
///
/// 支持 BMP 字符、Emoji 及 CJK 扩展 B(如 `𠀀`)等非 BMP 字符。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Utf16CharDecoder {
    pending_high: Option<u16>,
}

impl Utf16CharDecoder {
    /// 构造空解码器。
    #[must_use]
    pub const fn new() -> Self {
        Self { pending_high: None }
    }

    /// 推入一个 UTF-16 代码单元;组成完整 Unicode 标量值时返回 `Some(ch)`。
    pub fn push(&mut self, unit: u16) -> Option<char> {
        match unit {
            0xD800..=0xDBFF => {
                // 缓存高代理项(覆盖旧的孤立高代理项)。
                self.pending_high = Some(unit);
                None
            }
            0xDC00..=0xDFFF => {
                let high = self.pending_high.take()?;
                let hi = u32::from(high - 0xD800);
                let lo = u32::from(unit - 0xDC00);
                let scalar = 0x1_0000 + ((hi << 10) | lo);
                char::from_u32(scalar)
            }
            _ => {
                // 普通 BMP 单元:若之前有孤立高代理项则丢弃。
                self.pending_high = None;
                char::from_u32(u32::from(unit))
            }
        }
    }
}

/// 按窗口句柄解析 IME 光标矩形:优先返回窗口专属值,缺失时回退默认值。
#[cfg(any(windows, test))]
#[must_use]
pub(crate) fn resolve_ime_cursor_rect(
    rects: &BTreeMap<isize, ImeCursorRect>,
    default_rect: Option<ImeCursorRect>,
    hwnd: isize,
) -> Option<ImeCursorRect> {
    rects.get(&hwnd).copied().or(default_rect)
}

/// Compute logical `(left, top, right, bottom)` bounds for TSF `GetTextExt` from the active
/// layout/caret rectangle and UTF-16 buffer length instead of returning a hardcoded 1px box.
#[cfg(any(windows, test))]
#[must_use]
pub(crate) fn compute_tsf_text_ext_logical(
    rect: ImeCursorRect,
    acp_start: i32,
    acp_end: i32,
    text_len_units: usize,
) -> Option<(f32, f32, f32, f32)> {
    if !rect.x.is_finite()
        || !rect.y.is_finite()
        || !rect.width.is_finite()
        || !rect.height.is_finite()
        || rect.width < 0.0
        || rect.height <= 0.0
    {
        return None;
    }
    let width = rect.width.max(1.0);
    let top = rect.y;
    let bottom = rect.y + rect.height;
    if !bottom.is_finite() || !(rect.x + width).is_finite() {
        return None;
    }
    if text_len_units == 0 {
        return Some((rect.x, top, rect.x + width, bottom));
    }
    let len_i32 = text_len_units.min(i32::MAX as usize) as i32;
    let start = acp_start.clamp(0, len_i32);
    let end = acp_end.clamp(start, len_i32);
    let len_f = len_i32 as f32;
    let unit_w = (width / len_f).max(1.0);
    if end > start {
        let left = rect.x + width * (start as f32 / len_f);
        let right = (rect.x + width * (end as f32 / len_f)).max(left + 1.0);
        Some((left, top, right, bottom))
    } else {
        let left = rect.x + width * (start as f32 / len_f);
        let right = (left + unit_w).min(rect.x + width).max(left + 1.0);
        Some((left, top, right, bottom))
    }
}

/// Map a logical client-area point `(logical_x, logical_y)` to a UTF-16 character index for TSF
/// `GetACPFromPoint` using the active layout/caret rectangle and text length.
#[cfg(any(windows, test))]
#[must_use]
pub(crate) fn compute_tsf_acp_from_point_logical(
    rect: ImeCursorRect,
    logical_x: f32,
    logical_y: f32,
    text_len_units: usize,
) -> Option<i32> {
    if !rect.x.is_finite()
        || !rect.y.is_finite()
        || !rect.width.is_finite()
        || !rect.height.is_finite()
        || !logical_x.is_finite()
        || !logical_y.is_finite()
        || rect.width <= 0.0
        || rect.height <= 0.0
    {
        return None;
    }
    if text_len_units == 0 {
        return Some(0);
    }
    let len_i32 = text_len_units.min(i32::MAX as usize) as i32;
    if logical_y < rect.y {
        return Some(0);
    }
    if logical_y > rect.y + rect.height {
        return Some(len_i32);
    }
    let progress = ((logical_x - rect.x) / rect.width).clamp(0.0, 1.0);
    let acp = (progress * len_i32 as f32)
        .round()
        .clamp(0.0, len_i32 as f32) as i32;
    Some(acp)
}

/// 将 IME 光标矩形解析为候选窗左上角锚点 `(x, y + height)`;任一分量非有限时返回 `None`。
#[cfg(any(windows, test))]
#[must_use]
pub(crate) fn ime_caret_point(rect: ImeCursorRect) -> Option<(i32, i32)> {
    if !rect.x.is_finite()
        || !rect.y.is_finite()
        || !rect.height.is_finite()
        || !(rect.y + rect.height).is_finite()
    {
        return None;
    }
    // Use f64 so i32::MAX stays exact (i32::MAX as f32 rounds up to 2^31).
    let clamp_i32 = |v: f64| v.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
    let x = clamp_i32(f64::from(rect.x));
    let y = clamp_i32(f64::from(rect.y) + f64::from(rect.height));
    Some((x, y))
}

/// Decodes NUL-terminated UTF-16 clipboard code units while enforcing
/// [`forma_kernel::MAX_CLIPBOARD_BYTES`] on both code-unit count and final UTF-8 byte length.
#[cfg(any(windows, test))]
#[must_use]
pub(crate) fn decode_clipboard_utf16_units(units: &[u16]) -> Option<String> {
    let bounded = &units[..units.len().min(forma_kernel::MAX_CLIPBOARD_BYTES + 1)];
    let end = bounded
        .iter()
        .position(|&u| u == 0)
        .unwrap_or(bounded.len());
    if end > forma_kernel::MAX_CLIPBOARD_BYTES {
        return None;
    }
    let decoded = String::from_utf16_lossy(&bounded[..end]);
    (decoded.len() <= forma_kernel::MAX_CLIPBOARD_BYTES).then_some(decoded)
}

/// 判断消息泵产出的事件是否应保留(`Close` 在窗口句柄移出表后仍须投递)。
#[cfg(any(windows, test))]
#[must_use]
pub(crate) const fn should_keep_pumped_event(is_close: bool, window_live: bool) -> bool {
    is_close || window_live
}

/// 可注入的 Win32 DWM VSync 后端函数表（零裸指针，`SPEC-V4-01-R4`）。
#[derive(Clone, Copy, Debug)]
pub struct Win32VsyncFfi {
    /// 查询显示刷新率（Hz，如 `DwmGetCompositionTimingInfo`）；不可用时返回 `None`。
    pub query_refresh_hz: fn() -> Option<f32>,
    /// 执行一次同步阻塞 `DwmFlush` 并返回完成单调时间戳（ns）；失败时返回 `None`。
    pub flush_and_timestamp_ns: fn() -> Option<u64>,
    /// 读取回退节拍用的单调时钟（ns）。
    pub now_ns: fn() -> u64,
}

/// Win32 VSync 驱动：基于 `DwmFlush` / `DwmGetCompositionTimingInfo`，并在显示句柄不可用
/// 或运行期失败时回退到单调 [`crate::VsyncScheduler`]（`SPEC-V4-01-R4`）。
///
/// 注意：`DwmFlush` 会同步阻塞至下一 DWM 合成周期；`Win32Surface::new()` 不会调用它。
#[derive(Debug)]
pub struct Win32VsyncDriver {
    ffi: Option<Win32VsyncFfi>,
    pacer: crate::VsyncPacer,
    pending_tick_ns: Option<u64>,
}

impl Default for Win32VsyncDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl Win32VsyncDriver {
    /// 构造默认 Win32 VSync 驱动：Windows 上绑定 DWM，非 Windows 宿主返回诊断回退驱动。
    #[must_use]
    pub fn new() -> Self {
        #[cfg(windows)]
        {
            Self::with_ffi(crate::win32::ffi::dwm_vsync_ffi())
        }
        #[cfg(not(windows))]
        {
            Self::monotonic_fallback(
                crate::DEFAULT_VSYNC_REFRESH_HZ,
                crate::VsyncFallbackReason::DisplayHandleUnavailable,
            )
        }
    }

    /// 使用可注入后端函数表构造驱动；刷新率不可用或非法时保留 `ffi` 以供回退读取 `now_ns`。
    #[must_use]
    pub fn with_ffi(ffi: Win32VsyncFfi) -> Self {
        let period = (ffi.query_refresh_hz)()
            .and_then(crate::VsyncPacer::sanitize_refresh_hz)
            .and_then(|hz| crate::VsyncPacer::period_ns_from_hz(hz).map(|ns| (ns, hz)));
        let pacer = match period {
            Some((period_ns, hz)) => crate::VsyncPacer::new_native(period_ns, hz),
            None => crate::VsyncPacer::new_fallback(
                crate::DEFAULT_VSYNC_REFRESH_HZ,
                crate::VsyncFallbackReason::NativePeriodUnavailable,
            ),
        };
        Self {
            ffi: Some(ffi),
            pacer,
            pending_tick_ns: None,
        }
    }

    /// 构造显式单调回退驱动并记录诊断原因（`SPEC-V4-01-R4`）。
    #[must_use]
    pub fn monotonic_fallback(refresh_hz: f32, reason: crate::VsyncFallbackReason) -> Self {
        Self {
            ffi: None,
            pacer: crate::VsyncPacer::new_fallback(refresh_hz, reason),
            pending_tick_ns: None,
        }
    }

    /// 返回当前活动节拍源。
    #[must_use]
    pub const fn source(&self) -> crate::VsyncSource {
        self.pacer.source()
    }

    /// 返回进入回退态的诊断原因；原生模式下为 `None`。
    #[must_use]
    pub const fn fallback_reason(&self) -> Option<crate::VsyncFallbackReason> {
        self.pacer.fallback_reason()
    }

    /// 返回目标帧周期（纳秒）。
    #[must_use]
    pub const fn period_ns(&self) -> u64 {
        self.pacer.period_ns()
    }

    fn now_ns(&self) -> u64 {
        match self.ffi {
            Some(ffi) => (ffi.now_ns)(),
            None => crate::monotonic_now_ns(),
        }
    }
}

impl crate::VsyncDriver for Win32VsyncDriver {
    fn poll_tick_ns(&mut self) -> Option<u64> {
        if let Some(ts) = self.pending_tick_ns.take() {
            self.pacer.mark_native_tick(ts);
            return Some(ts);
        }
        if self.pacer.source() == crate::VsyncSource::MonotonicFallback {
            return self.pacer.advance_fallback(self.now_ns());
        }
        None
    }

    fn target_refresh_hz(&self) -> f32 {
        self.pacer.refresh_hz()
    }

    fn request_next_tick(&mut self) {
        if self.pacer.source() == crate::VsyncSource::Native
            && let Some(ffi) = self.ffi
        {
            if let Some(ts) = (ffi.flush_and_timestamp_ns)() {
                self.pending_tick_ns = Some(ts);
                return;
            }
            self.pending_tick_ns = None;
            self.pacer
                .enter_fallback(crate::VsyncFallbackReason::NativeRequestFailed);
        }
        self.pacer.request_fallback_tick();
    }
}

/// Map Win32 `FE_FONTSMOOTHINGORIENTATION*` (`0` = BGR, `1` = RGB) to [`forma_render::subpixel::SubpixelOrder`].
#[cfg(all(feature = "cpu", not(target_arch = "wasm32")))]
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) const fn decode_cleartype_orientation(
    orientation: u32,
) -> Option<forma_render::subpixel::SubpixelOrder> {
    match orientation {
        0 => Some(forma_render::subpixel::SubpixelOrder::Bgr),
        1 => Some(forma_render::subpixel::SubpixelOrder::Rgb),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn win32_signed_coords_and_utf16_surrogate_pair_decode() {
        // 负坐标 (-120, -45) 打包进 LPARAM 必须有符号扩展还原。
        let lparam = (u32::from((-120i16) as u16) | (u32::from((-45i16) as u16) << 16)) as isize;
        assert_eq!(signed_loword(lparam), -120);
        assert_eq!(signed_hiword(lparam), -45);

        // Emoji 😀 (U+1F600) -> 0xD83D 0xDE00。
        let mut decoder = Utf16CharDecoder::new();
        assert_eq!(decoder.push(0xD83D), None);
        assert_eq!(decoder.push(0xDE00), Some('😀'));

        // CJK Extension B 𠀀 (U+20000) -> 0xD840 0xDC00。
        assert_eq!(decoder.push(0xD840), None);
        assert_eq!(decoder.push(0xDC00), Some('𠀀'));

        // 孤立低代理项返回 None。
        assert_eq!(decoder.push(0xDC00), None);

        // 孤立高代理项后跟 BMP 字符 -> 丢弃高代理并正常产出 BMP。
        assert_eq!(decoder.push(0xD83D), None);
        assert_eq!(decoder.push(u16::from(b'A')), Some('A'));
    }

    #[test]
    fn pumped_close_event_survives_window_removal() {
        assert!(should_keep_pumped_event(true, false));
        assert!(should_keep_pumped_event(true, true));
        assert!(should_keep_pumped_event(false, true));
        assert!(!should_keep_pumped_event(false, false));
    }

    #[test]
    fn win32_modifiers_right_click_touch_and_uia_invoke_map_cleanly() {
        let mods = decode_win32_modifiers(true, true, false, true);
        assert_eq!(
            mods.bits(),
            KeyModifiers::SHIFT | KeyModifiers::CTRL | KeyModifiers::META
        );
        assert_eq!(
            decode_win32_pointer_button(0x0201),
            Some(PointerButton::Primary)
        );
        assert_eq!(
            decode_win32_pointer_button(0x0204),
            Some(PointerButton::Secondary)
        );
        assert_eq!(
            decode_win32_pointer_button(0x0205),
            Some(PointerButton::Secondary)
        );
        assert_eq!(
            decode_win32_pointer_button(0x0207),
            Some(PointerButton::Middle)
        );
        assert_eq!(decode_win32_pointer_button(0x0001), None);

        let pts: Vec<TouchPoint> = (0..12)
            .map(|id| TouchPoint {
                id,
                x: id as f32,
                y: 0.0,
                pressure: 1.0,
            })
            .collect();
        assert_eq!(decode_win32_touch_points(&pts).len(), 10);

        let live = [(3u64 << 32) | 9];
        assert!(map_uia_invoke_to_semantic_action(live[0], &live).is_some());
        assert!(map_uia_invoke_to_semantic_action((7u64 << 32) | 1, &live).is_none());
    }

    #[test]
    fn hidpi_helpers_convert_logical_and_physical_consistently() {
        assert!((scale_from_dpi(0) - 1.0).abs() < f32::EPSILON);
        assert!((scale_from_dpi(96) - 1.0).abs() < f32::EPSILON);
        assert!((scale_from_dpi(120) - 1.25).abs() < f32::EPSILON);
        assert!((scale_from_dpi(144) - 1.5).abs() < f32::EPSILON);
        assert!((scale_from_dpi(192) - 2.0).abs() < f32::EPSILON);

        assert_eq!(logical_to_physical(0, 192), 0);
        assert_eq!(logical_to_physical(100, 0), 100);
        assert_eq!(logical_to_physical(100, 96), 100);
        assert_eq!(logical_to_physical(100, 120), 125);
        assert_eq!(logical_to_physical(100, 144), 150);
        assert_eq!(logical_to_physical(800, 168), 1400);
        assert_eq!(logical_to_physical(100, 192), 200);
        assert_eq!(logical_to_physical(u32::MAX, 192), u32::MAX);

        assert!((physical_to_logical(300, 0) - 300.0).abs() < f32::EPSILON);
        assert!((physical_to_logical(300, 192) - 150.0).abs() < f32::EPSILON);
        assert!((physical_to_logical(-150, 144) - (-100.0)).abs() < f32::EPSILON);
    }

    #[test]
    fn ime_empty_preedit_and_end_composition_commit_vs_cancel() {
        // Error codes (< 0) return None, while 0 explicitly yields empty preedit length.
        assert_eq!(classify_imm_buffer_bytes(-2), None);
        assert_eq!(classify_imm_buffer_bytes(-1), None);
        assert_eq!(classify_imm_buffer_bytes(0), Some(0));
        assert_eq!(classify_imm_buffer_bytes(6), Some(3));

        // Normal commit suppresses spurious Cancel and resets flag for next session.
        let mut ime_committed = true;
        assert!(!take_ime_end_should_cancel(&mut ime_committed));
        assert!(!ime_committed);

        // Uncommitted end emits Cancel.
        assert!(take_ime_end_should_cancel(&mut ime_committed));
        assert!(!ime_committed);
    }

    #[test]
    fn dwm_backdrop_values_match_win11_constants() {
        assert_eq!(dwm_backdrop_value(NativeBackdrop::None), 1);
        assert_eq!(dwm_backdrop_value(NativeBackdrop::Mica), 2);
        assert_eq!(dwm_backdrop_value(NativeBackdrop::Acrylic), 3);
    }

    #[test]
    fn setting_change_classification_and_event_generation_cover_all_axes() {
        assert!(decode_apps_use_light_theme(0));
        assert!(!decode_apps_use_light_theme(1));

        let theme = classify_setting_change(0, Some("immersivecolorset"));
        assert_eq!(
            theme,
            SettingChangeFlags {
                theme: true,
                high_contrast: false,
                reduced_motion: false,
            }
        );
        assert_eq!(
            setting_change_events(theme, true, false, false),
            vec![EnvironmentEvent::ColorSchemeChanged(ColorScheme::Dark)]
        );

        let hc = classify_setting_change(SPI_SETHIGHCONTRAST_CODE, None);
        assert!(hc.high_contrast && !hc.theme && !hc.reduced_motion);
        assert_eq!(
            setting_change_events(hc, false, true, false),
            vec![EnvironmentEvent::Signal(
                EnvironmentSignal::ContrastModeChanged(ContrastMode::ForcedColors)
            )]
        );

        let hc_name = classify_setting_change(0, Some("HighContrast"));
        assert!(hc_name.high_contrast);

        let rm = classify_setting_change(SPI_SETCLIENTAREAANIMATION_CODE, None);
        assert!(rm.reduced_motion && !rm.theme && !rm.high_contrast);
        assert_eq!(
            setting_change_events(rm, false, false, true),
            vec![EnvironmentEvent::Signal(
                EnvironmentSignal::ReducedMotionChanged(true)
            )]
        );

        let rm_legacy = classify_setting_change(SPI_SETANIMATION_CODE, None);
        assert!(rm_legacy.reduced_motion);

        let unrelated = classify_setting_change(0, Some("Environment"));
        assert!(!unrelated.any());
        assert!(setting_change_events(unrelated, true, true, true).is_empty());
        assert!(!classify_setting_change(0, None).any());
    }

    #[test]
    fn bounded_env_queue_drops_oldest_in_fifo_order() {
        let mut queue = VecDeque::new();
        for idx in 0..(MAX_ENV_EVENT_QUEUE + 5) {
            push_bounded_fifo(&mut queue, idx, MAX_ENV_EVENT_QUEUE);
        }
        assert_eq!(queue.len(), MAX_ENV_EVENT_QUEUE);
        assert_eq!(queue.front().copied(), Some(5));
        assert_eq!(queue.back().copied(), Some(MAX_ENV_EVENT_QUEUE + 4));

        let mut zero_cap = VecDeque::new();
        push_bounded_fifo(&mut zero_cap, 1, 0);
        assert!(zero_cap.is_empty());
    }

    #[test]
    fn wm_command_menu_id_and_label_formatting_behave_safely() {
        assert_eq!(decode_wm_command_menu_id(0x0000_002A, 0), Some(42));
        // Accelerator (HIWORD == 1), control lparam != 0, and id == 0 must be ignored.
        assert_eq!(decode_wm_command_menu_id(0x0001_002A, 0), None);
        assert_eq!(decode_wm_command_menu_id(0x0000_002A, 0x1234), None);
        assert_eq!(decode_wm_command_menu_id(0x0000_0000, 0), None);

        assert_eq!(format_menu_label("Save", None), "Save");
        assert_eq!(format_menu_label("Save & Exit", Some("")), "Save && Exit");
        assert_eq!(
            format_menu_label("Save & Exit", Some("Ctrl+S")),
            "Save && Exit\tCtrl+S"
        );
    }

    #[test]
    fn uia_control_type_id_maps_all_roles_and_falls_back_to_group() {
        let cases = [
            (Role::Button as u8, 50000),
            (Role::TextInput as u8, 50004),
            (Role::Switch as u8, 50000),
            (Role::Checkbox as u8, 50002),
            (Role::Radio as u8, 50013),
            (Role::Link as u8, 50005),
            (Role::Slider as u8, 50015),
            (Role::Tab as u8, 50019),
            (Role::TabPanel as u8, 50033),
            (Role::Dialog as u8, 50032),
            (Role::Image as u8, 50006),
            (Role::Text as u8, 50020),
            (Role::Heading as u8, 50020),
            (Role::List as u8, 50008),
            (Role::ListItem as u8, 50007),
            (Role::Navigation as u8, 50026),
            (Role::Generic as u8, 50026),
            (Role::ProgressBar as u8, 50012),
            (Role::Alert as u8, 50026),
            (Role::Menu as u8, 50009),
            (Role::MenuItem as u8, 50011),
            (Role::Tree as u8, 50023),
            (Role::Grid as u8, 50028),
            (Role::ComboBox as u8, 50003),
            (Role::Tooltip as u8, 50022),
            (Role::TabList as u8, 50018),
            (Role::Status as u8, 50017),
            (255u8, 50026),
        ];
        for (role, expected) in cases {
            assert_eq!(uia_control_type_id(role), expected, "role={role}");
        }
    }

    #[test]
    fn win32_host_ax_state_merges_v3_updates_rejects_corrupt_and_bounds_actions() {
        use forma_kernel::{AccessibilityTree, Rect};

        let mut tree = AccessibilityTree::default();
        let n1 = NodeId {
            index: 1,
            generation: 2,
        };
        let n2 = NodeId {
            index: 2,
            generation: 3,
        };
        let packed1 = (u64::from(n1.index) << 32) | u64::from(n1.generation);
        let packed2 = (u64::from(n2.index) << 32) | u64::from(n2.generation);

        tree.register(n1, Role::Button, "Save").unwrap();
        tree.update_rect(
            n1,
            Rect {
                x: 4.0,
                y: 8.0,
                width: 80.0,
                height: 32.0,
            },
        )
        .unwrap();
        tree.register(n2, Role::TextInput, "Search").unwrap();
        tree.set_live_region(n1, Some(LiveRegion::Assertive));
        tree.set_relation(n1, AxRelation::LabelledBy, Some(n2))
            .unwrap();
        tree.set_agent_actions(
            n1,
            vec![forma_kernel::AxAgentAction {
                name: String::from("save"),
                description: String::from("Save doc"),
                risk: RiskTier::ReversibleMutation,
            }],
        );
        tree.set_focus(Some(n2)).unwrap();
        let initial = forma_runtime::encode_tree_update(&tree.take_tree_update().unwrap(), &tree);

        let mut state = Win32HostAxState::new();
        let delta = state.apply_accesskit(&initial).expect("valid v4");
        assert!(delta.layout_changed);
        assert!(delta.focus_changed);
        assert_eq!(state.focus(), Some(packed2));
        let focused = state.focused_element().expect("focused element");
        assert_eq!(focused.id, packed2);
        assert_eq!(focused.control_type_id, 50004);
        assert_eq!(focused.name, "Search");
        assert!(focused.enabled);
        let btn = state
            .elements()
            .into_iter()
            .find(|e| e.id == packed1)
            .unwrap();
        assert_eq!(btn.control_type_id, 50000);
        assert_eq!(btn.rect, Some([4.0, 8.0, 80.0, 32.0]));
        assert_eq!(btn.live_region, LiveRegion::Assertive);
        assert_eq!(uia_live_setting(btn.live_region), 2);
        assert_eq!(uia_live_setting(LiveRegion::Polite), 1);
        assert_eq!(uia_live_setting(LiveRegion::Off), 0);
        assert_eq!(btn.relations, vec![(AxRelation::LabelledBy, packed2)]);
        assert_eq!(
            btn.agent_actions,
            vec![(
                String::from("save"),
                String::from("Save doc"),
                RiskTier::ReversibleMutation
            )]
        );
        assert_eq!(
            format_uia_full_description(&btn.agent_actions),
            "save: Save doc (reversible)"
        );

        // Corrupt payload must return Err without mutating existing state.
        assert!(matches!(
            state.apply_accesskit(&[0xFF, 0x00]),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(state.elements().len(), 2);
        assert_eq!(state.focus(), Some(packed2));

        // Removing the focused node clears focus and emits both delta flags.
        tree.unregister(n2).unwrap();
        let remove = forma_runtime::encode_tree_update(&tree.take_tree_update().unwrap(), &tree);
        let delta2 = state.apply_accesskit(&remove).expect("remove v3");
        assert!(delta2.layout_changed);
        assert!(delta2.focus_changed);
        assert_eq!(state.focus(), None);
        assert_eq!(state.elements().len(), 1);

        // Bounded FIFO of 256 semantic actions drops oldest and filters stale IDs.
        for i in 0..(MAX_AX_ACTION_QUEUE + 4) {
            let target = if i == MAX_AX_ACTION_QUEUE + 3 {
                packed2 // stale removed node
            } else {
                packed1
            };
            state.push_semantic_action(target, AxAction::Press);
        }
        let actions = state.take_semantic_actions(&[packed1]);
        assert_eq!(actions.len(), MAX_AX_ACTION_QUEUE - 1);
        assert!(
            actions
                .iter()
                .all(|(id, a)| *id == n1 && *a == AxAction::Press)
        );
        assert!(state.take_semantic_actions(&[packed1]).is_empty());

        state.clear();
        assert!(state.elements().is_empty());
        assert_eq!(state.focus(), None);
    }

    #[test]
    fn resolve_ime_cursor_rect_prefers_window_entry_and_falls_back_to_default() {
        let default_rect = ImeCursorRect {
            x: 10.0,
            y: 20.0,
            width: 2.0,
            height: 16.0,
        };
        let win_a_rect = ImeCursorRect {
            x: 120.0,
            y: 240.0,
            width: 3.0,
            height: 18.0,
        };
        let mut rects = BTreeMap::new();
        assert_eq!(resolve_ime_cursor_rect(&rects, None, 0x1001), None);
        assert_eq!(
            resolve_ime_cursor_rect(&rects, Some(default_rect), 0x1001),
            Some(default_rect)
        );
        rects.insert(0x1001, win_a_rect);
        assert_eq!(
            resolve_ime_cursor_rect(&rects, Some(default_rect), 0x1001),
            Some(win_a_rect)
        );
        assert_eq!(
            resolve_ime_cursor_rect(&rects, Some(default_rect), 0x1002),
            Some(default_rect)
        );
        assert_eq!(resolve_ime_cursor_rect(&rects, None, 0x1002), None);
    }

    #[test]
    fn ime_caret_point_rejects_non_finite_and_rounds_clamped_coordinates() {
        assert_eq!(
            ime_caret_point(ImeCursorRect {
                x: 12.6,
                y: 20.2,
                width: 2.0,
                height: 18.4,
            }),
            Some((13, 39))
        );
        assert_eq!(
            ime_caret_point(ImeCursorRect {
                x: -1e20,
                y: 1e20,
                width: 1.0,
                height: 0.0,
            }),
            Some((i32::MIN, i32::MAX))
        );
        for bad in [
            ImeCursorRect {
                x: f32::NAN,
                y: 0.0,
                width: 1.0,
                height: 10.0,
            },
            ImeCursorRect {
                x: 0.0,
                y: f32::INFINITY,
                width: 1.0,
                height: 10.0,
            },
            ImeCursorRect {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: f32::NEG_INFINITY,
            },
            ImeCursorRect {
                x: 0.0,
                y: f32::MAX,
                width: 1.0,
                height: f32::MAX,
            },
        ] {
            assert_eq!(ime_caret_point(bad), None);
        }
    }

    #[test]
    fn clipboard_utf16_codec_handles_cjk_emoji_nul_and_4mib_limits() {
        assert_eq!(decode_clipboard_utf16_units(&[]), Some(String::new()));
        let with_nul: Vec<u16> = "ok\0ignored".encode_utf16().collect();
        assert_eq!(
            decode_clipboard_utf16_units(&with_nul),
            Some(String::from("ok"))
        );
        let emoji: Vec<u16> = "😀中文".encode_utf16().collect();
        assert_eq!(
            decode_clipboard_utf16_units(&emoji),
            Some(String::from("😀中文"))
        );
        // Unpaired surrogate decodes lossily to U+FFFD.
        assert_eq!(
            decode_clipboard_utf16_units(&[0xD83D]),
            Some(String::from("\u{FFFD}"))
        );
        let exact_ascii = vec![u16::from(b'a'); forma_kernel::MAX_CLIPBOARD_BYTES];
        assert_eq!(
            decode_clipboard_utf16_units(&exact_ascii).map(|s| s.len()),
            Some(forma_kernel::MAX_CLIPBOARD_BYTES)
        );
        let over_ascii = vec![u16::from(b'a'); forma_kernel::MAX_CLIPBOARD_BYTES + 1];
        assert_eq!(decode_clipboard_utf16_units(&over_ascii), None);
        // 1,500,000 BMP CJK units are below MAX_CLIPBOARD_BYTES units but 4,500,000 UTF-8 bytes (> 4 MiB).
        let over_utf8 = vec!['中' as u16; 1_500_000];
        assert_eq!(decode_clipboard_utf16_units(&over_utf8), None);
    }

    #[test]
    fn vsync_driver_120hz_period_within_5_percent() {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

        use crate::{VsyncDriver, VsyncFallbackReason, VsyncPacer, VsyncSource};

        const TARGET_PERIOD_NS: u64 = 8_333_333;
        const MIN_PERIOD_NS: u64 = 7_916_666;
        const MAX_PERIOD_NS: u64 = 8_750_000;

        static REFRESH_BITS: AtomicU64 = AtomicU64::new(0);
        static FLUSH_OK: AtomicBool = AtomicBool::new(true);
        static NEXT_TICK_NS: AtomicU64 = AtomicU64::new(0);
        static MOCK_NOW_NS: AtomicU64 = AtomicU64::new(0);

        fn set_refresh(hz: Option<f32>) {
            let bits = hz.map_or(u64::MAX, |v| u64::from(v.to_bits()));
            REFRESH_BITS.store(bits, Ordering::SeqCst);
        }

        fn mock_ffi() -> Win32VsyncFfi {
            Win32VsyncFfi {
                query_refresh_hz: || {
                    let bits = REFRESH_BITS.load(Ordering::SeqCst);
                    (bits != u64::MAX).then(|| f32::from_bits(bits as u32))
                },
                flush_and_timestamp_ns: || {
                    if !FLUSH_OK.load(Ordering::SeqCst) {
                        return None;
                    }
                    Some(NEXT_TICK_NS.fetch_add(TARGET_PERIOD_NS, Ordering::SeqCst))
                },
                now_ns: || MOCK_NOW_NS.load(Ordering::SeqCst),
            }
        }

        set_refresh(Some(120.0));
        FLUSH_OK.store(true, Ordering::SeqCst);
        NEXT_TICK_NS.store(10_000_000_000_000, Ordering::SeqCst);
        MOCK_NOW_NS.store(0, Ordering::SeqCst);

        let mut driver = Win32VsyncDriver::with_ffi(mock_ffi());
        assert_eq!(driver.source(), VsyncSource::Native);
        assert_eq!(driver.fallback_reason(), None);
        assert!((driver.target_refresh_hz() - 120.0).abs() <= 0.1);
        assert!((MIN_PERIOD_NS..=MAX_PERIOD_NS).contains(&driver.period_ns()));

        let mut ticks = Vec::new();
        for _ in 0..4 {
            driver.request_next_tick();
            ticks.push(driver.poll_tick_ns().expect("native 120Hz tick"));
        }
        for pair in ticks.windows(2) {
            let delta = pair[1] - pair[0];
            assert!(
                (MIN_PERIOD_NS..=MAX_PERIOD_NS).contains(&delta),
                "win32 delta {delta} outside ±5%"
            );
        }

        // DwmFlush failure latches MonotonicFallback(NativeRequestFailed) and resets clock domain.
        FLUSH_OK.store(false, Ordering::SeqCst);
        MOCK_NOW_NS.store(1_000, Ordering::SeqCst);
        driver.request_next_tick();
        assert_eq!(driver.source(), VsyncSource::MonotonicFallback);
        assert_eq!(
            driver.fallback_reason(),
            Some(VsyncFallbackReason::NativeRequestFailed)
        );
        assert_eq!(driver.poll_tick_ns(), Some(1_000));

        // Unavailable refresh rate enters MonotonicFallback while retaining ffi.now_ns.
        for bad_hz in [
            None,
            Some(0.0),
            Some(-60.0),
            Some(f32::NAN),
            Some(f32::INFINITY),
        ] {
            set_refresh(bad_hz);
            MOCK_NOW_NS.store(0, Ordering::SeqCst);
            let mut fb = Win32VsyncDriver::with_ffi(mock_ffi());
            assert_eq!(fb.source(), VsyncSource::MonotonicFallback);
            assert_eq!(
                fb.fallback_reason(),
                Some(VsyncFallbackReason::NativePeriodUnavailable)
            );
            assert!((fb.target_refresh_hz() - 60.0).abs() <= 0.01);
            fb.request_next_tick();
            assert_eq!(fb.poll_tick_ns(), Some(0));
            fb.request_next_tick();
            MOCK_NOW_NS.store(8_000_000, Ordering::SeqCst);
            assert_eq!(fb.poll_tick_ns(), None);
            MOCK_NOW_NS.store(16_666_667, Ordering::SeqCst);
            assert_eq!(fb.poll_tick_ns(), Some(16_666_667));
        }

        let mut pacer =
            VsyncPacer::new_fallback(120.0, VsyncFallbackReason::DisplayHandleUnavailable);
        pacer.request_fallback_tick();
        assert_eq!(pacer.advance_fallback(0), Some(0));
        pacer.request_fallback_tick();
        assert_eq!(pacer.advance_fallback(4_000_000), None);
        assert_eq!(pacer.advance_fallback(8_333_333), Some(8_333_333));
    }

    #[test]
    fn win32_file_dialog_distinguishes_cancel_from_commdlg_error() {
        assert_eq!(
            map_open_file_dialog_result(1, 0, vec![r"C:\a.txt".to_owned()]).unwrap(),
            vec![r"C:\a.txt".to_owned()]
        );
        assert_eq!(
            map_open_file_dialog_result(0, 0, Vec::new()).unwrap(),
            Vec::<String>::new()
        );
        let err = map_open_file_dialog_result(0, FNERR_BUFFERTOOSMALL_CODE, Vec::new())
            .expect_err("0x3003 must return Platform error");
        assert!(matches!(
            err,
            FormaError::Platform {
                code: 0x3003,
                ref message,
            } if message.contains("FNERR_BUFFERTOOSMALL")
        ));
        let unknown = map_open_file_dialog_result(0, 0x9999, Vec::new())
            .expect_err("unknown non-zero code must return Platform error");
        assert!(matches!(
            unknown,
            FormaError::Platform {
                code: 0x9999,
                ref message,
            } if message == "GetOpenFileNameW failed"
        ));
    }

    #[test]
    fn uia_pattern_classification_and_state_mapping() {
        assert_eq!(
            classify_uia_pattern_id(UIA_INVOKE_PATTERN_ID),
            Some(UiaPatternKind::Invoke)
        );
        assert_eq!(
            classify_uia_pattern_id(UIA_VALUE_PATTERN_ID),
            Some(UiaPatternKind::Value)
        );
        assert_eq!(
            classify_uia_pattern_id(UIA_TOGGLE_PATTERN_ID),
            Some(UiaPatternKind::Toggle)
        );
        assert_eq!(
            classify_uia_pattern_id(UIA_SELECTION_ITEM_PATTERN_ID),
            Some(UiaPatternKind::SelectionItem)
        );
        assert_eq!(classify_uia_pattern_id(99_999), None);

        assert_eq!(uia_toggle_state_from_ax_states(0), TOGGLE_STATE_OFF);
        assert_eq!(
            uia_toggle_state_from_ax_states(AxStates::CHECKED.bits()),
            TOGGLE_STATE_ON
        );
        assert_eq!(
            uia_toggle_state_from_ax_states(
                AxStates::CHECKED.bits() | AxStates::INDETERMINATE.bits()
            ),
            TOGGLE_STATE_INDETERMINATE
        );
        assert!(uia_is_selected_from_ax_states(AxStates::SELECTED.bits()));
        assert!(!uia_is_selected_from_ax_states(0));
        assert!(uia_is_read_only_from_ax_states(AxStates::READONLY.bits()));
        assert!(!uia_is_read_only_from_ax_states(0));

        let with_nul: Vec<u16> = "hi\0ignored".encode_utf16().collect();
        assert_eq!(decode_bounded_utf16_z(&with_nul, 16), "hi");
        let long: Vec<u16> = "abcdef".encode_utf16().collect();
        assert_eq!(decode_bounded_utf16_z(&long, 3), "abc");
    }

    #[test]
    fn win32_chrome_nchittest_dpi_scaling_helper() {
        use forma_kernel::{
            BackdropKind, ChromeHitZone, Rect, ResizeEdge, WindowChromeSpec,
            resolve_chrome_hit_zone,
        };

        let spec = WindowChromeSpec {
            title: "DPI".to_owned(),
            decorations: false,
            transparent_titlebar: true,
            drag_regions: vec![Rect {
                x: 0.0,
                y: 0.0,
                width: 800.0,
                height: 40.0,
            }],
            resize_border_px: 6.0,
            backdrop: BackdropKind::None,
        };
        let interactive = [Rect {
            x: 20.0,
            y: 6.0,
            width: 80.0,
            height: 28.0,
        }];
        for (dpi, expected_scale) in [(96u32, 1.0f32), (120, 1.25), (144, 1.5), (192, 2.0)] {
            assert!((scale_from_dpi(dpi) - expected_scale).abs() < 1e-6);
            let phys_w = (800.0 * expected_scale) as i32;
            let phys_h = (600.0 * expected_scale) as i32;
            let size = logical_size_from_physical(phys_w, phys_h, dpi);
            // Physical point inside logical interactive button (50, 20) -> Client.
            let btn_pt = logical_point_from_physical(
                (50.0 * expected_scale) as i32,
                (20.0 * expected_scale) as i32,
                dpi,
            );
            assert_eq!(
                resolve_chrome_hit_zone(&spec, size, btn_pt, &interactive),
                ChromeHitZone::Client
            );
            // Physical point inside logical drag region (300, 20) -> Drag.
            let drag_pt = logical_point_from_physical(
                (300.0 * expected_scale) as i32,
                (20.0 * expected_scale) as i32,
                dpi,
            );
            assert_eq!(
                resolve_chrome_hit_zone(&spec, size, drag_pt, &interactive),
                ChromeHitZone::Drag
            );
            // Physical point in corner resize border (2, 2) -> Resize(TopLeft).
            let edge_pt = logical_point_from_physical(
                (2.0 * expected_scale) as i32,
                (2.0 * expected_scale) as i32,
                dpi,
            );
            assert_eq!(
                resolve_chrome_hit_zone(&spec, size, edge_pt, &interactive),
                ChromeHitZone::Resize(ResizeEdge::TopLeft)
            );
        }
        assert_eq!(
            parse_win32_hotkey("Ctrl+Alt+K"),
            Some((0x0002 | 0x0001, b'K' as u32))
        );
        assert_eq!(parse_win32_hotkey("Invalid"), None);
    }

    #[test]
    fn win32_nchittest_preserves_native_frame_when_decorated_transparent() {
        use forma_kernel::{BackdropKind, Rect, ResizeEdge, WindowChromeSpec};
        use forma_runtime::PlatformCapabilities;

        let decorated_transparent = WindowChromeSpec {
            title: "DecoTrans".to_owned(),
            decorations: true,
            transparent_titlebar: true,
            drag_regions: vec![Rect {
                x: 0.0,
                y: 0.0,
                width: 800.0,
                height: 40.0,
            }],
            resize_border_px: 6.0,
            backdrop: BackdropKind::None,
        };
        let interactive = [Rect {
            x: 20.0,
            y: 6.0,
            width: 80.0,
            height: 28.0,
        }];
        let size = forma_kernel::Size {
            width: 800.0,
            height: 600.0,
        };

        // Native caption bar above client area (y < 0) and outer resize frame (x >= width / x < 0)
        // MUST fall through to DefWindowProcW so native min/max/close & frame resize keep working.
        assert_eq!(
            classify_win32_nchittest(&decorated_transparent, size, (760.0, -18.0), &interactive),
            Win32NcHitResult::DefWindowProc
        );
        assert_eq!(
            classify_win32_nchittest(&decorated_transparent, size, (-3.0, 200.0), &interactive),
            Win32NcHitResult::DefWindowProc
        );
        assert_eq!(
            classify_win32_nchittest(&decorated_transparent, size, (802.0, 300.0), &interactive),
            Win32NcHitResult::DefWindowProc
        );
        // Inside client drag strip -> Caption; interactive button overlapping drag -> Client;
        // ordinary client content outside drag_regions -> DefWindowProc.
        assert_eq!(
            classify_win32_nchittest(&decorated_transparent, size, (300.0, 20.0), &interactive),
            Win32NcHitResult::Caption
        );
        assert_eq!(
            classify_win32_nchittest(&decorated_transparent, size, (50.0, 20.0), &interactive),
            Win32NcHitResult::Client
        );
        assert_eq!(
            classify_win32_nchittest(&decorated_transparent, size, (300.0, 200.0), &interactive),
            Win32NcHitResult::DefWindowProc
        );
        // Frameless keeps client-side resize handles.
        let frameless = WindowChromeSpec {
            decorations: false,
            ..decorated_transparent
        };
        assert_eq!(
            classify_win32_nchittest(&frameless, size, (2.0, 2.0), &interactive),
            Win32NcHitResult::Resize(ResizeEdge::TopLeft)
        );
        // Honest NOTIFICATIONS capability bit matches active tray state and Toast availability.
        assert!(
            !win32_shell_capabilities(false, false, false)
                .contains(PlatformCapabilities::NOTIFICATIONS)
        );
        assert!(
            win32_shell_capabilities(true, false, false)
                .contains(PlatformCapabilities::NOTIFICATIONS)
        );
        assert!(
            win32_shell_capabilities(false, true, false)
                .contains(PlatformCapabilities::NOTIFICATIONS)
        );
        assert_eq!(format_win32_balloon_body(Some("Sub"), "Body"), "Sub\nBody");
        assert_eq!(format_win32_balloon_body(None, "Body"), "Body");
        assert_eq!(
            scale_win32_popup_geometry(100.0, 40.0, 200, 120, 144),
            (150, 60, 300, 180)
        );
    }

    #[test]
    fn save_dialog_show_hresult_distinguishes_cancel_from_com_error() {
        assert!(map_save_dialog_show_hresult(0).unwrap());
        assert!(!map_save_dialog_show_hresult(HRESULT_ERROR_CANCELLED).unwrap());
        assert!(matches!(
            map_save_dialog_show_hresult(0x8000_4005u32 as i32),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            map_save_dialog_show_hresult(0x8004_01F0u32 as i32),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn win32_tray_callback_and_toast_xml_escape_special_chars() {
        // v4 emits only on WM_CONTEXTMENU / NIN_SELECT / NIN_KEYSELECT and suppresses mouse-up dupes.
        let ctx_lparam = ((0x0042usize << 16) | 0x007Busize) as isize;
        assert_eq!(
            decode_tray_v4_lparam(ctx_lparam),
            (0x0042, Some(Win32TrayCallbackKind::ContextMenu))
        );
        let sel_lparam = ((0x0007usize << 16) | 0x0400usize) as isize;
        assert_eq!(
            decode_tray_v4_lparam(sel_lparam),
            (0x0007, Some(Win32TrayCallbackKind::Activate))
        );
        let keysel_lparam = ((0x0007usize << 16) | 0x0401usize) as isize;
        assert_eq!(
            decode_tray_v4_lparam(keysel_lparam),
            (0x0007, Some(Win32TrayCallbackKind::Activate))
        );
        assert_eq!(
            decode_tray_v4_lparam(((0x0042usize << 16) | 0x0205usize) as isize),
            (0x0042, None)
        );
        assert_eq!(
            decode_tray_v4_lparam(((0x0007usize << 16) | 0x0202usize) as isize),
            (0x0007, None)
        );

        // Legacy (< v4) emits only on WM_RBUTTONUP / WM_LBUTTONUP and uses wparam for uID.
        assert_eq!(
            resolve_tray_callback(0x0009, 0x0205, |uid| (uid == 0x0009).then_some(false)),
            Some((0x0009, Win32TrayCallbackKind::ContextMenu))
        );
        assert_eq!(
            resolve_tray_callback(0x0009, 0x0202, |uid| (uid == 0x0009).then_some(false)),
            Some((0x0009, Win32TrayCallbackKind::Activate))
        );
        assert_eq!(
            resolve_tray_callback(0x0009, 0x007B, |uid| (uid == 0x0009).then_some(false)),
            None
        );
        // v4 icon routed through resolve_tray_callback ignores WM_RBUTTONUP/WM_LBUTTONUP.
        assert_eq!(
            resolve_tray_callback(0, ((0x0042usize << 16) | 0x0205usize) as isize, |uid| {
                (uid == 0x0042).then_some(true)
            }),
            None
        );
        assert_eq!(
            resolve_tray_callback(0, ctx_lparam, |uid| (uid == 0x0042).then_some(true)),
            Some((0x0042, Win32TrayCallbackKind::ContextMenu))
        );

        let spec = crate::shell::NotificationSpec {
            id: "toast-1".to_owned(),
            title: "A & <B> \"C\"".to_owned(),
            subtitle: Some("Sub '1'".to_owned()),
            body: "Body & <tag>".to_owned(),
            silent: true,
        };
        let xml = build_win32_toast_xml(&spec);
        assert!(xml.contains("A &amp; &lt;B&gt; &quot;C&quot;"));
        assert!(xml.contains("Sub &apos;1&apos;"));
        assert!(xml.contains("Body &amp; &lt;tag&gt;"));
        assert!(xml.contains("<audio silent=\"true\"/>"));
    }

    #[test]
    fn tsf_composition_tracker_transitions_preedit_commit_and_cancel() {
        let mut tracker = TsfCompositionTracker::new();
        assert_eq!(tracker.start_composition(), Some(TsfImeTransition::Start));
        assert_eq!(
            tracker.replace_range(0, 0, "ni"),
            Ok(Some(TsfImeTransition::Preedit("ni".to_owned())))
        );
        assert_eq!(
            tracker.replace_range(0, 2, "你"),
            Ok(Some(TsfImeTransition::Preedit("你".to_owned())))
        );
        assert_eq!(
            tracker.end_composition(true),
            Some(TsfImeTransition::Commit("你".to_owned()))
        );
        assert_eq!(tracker.start_composition(), Some(TsfImeTransition::Start));
        assert_eq!(
            tracker.replace_range(0, 0, "hao"),
            Ok(Some(TsfImeTransition::Preedit("hao".to_owned())))
        );
        assert_eq!(
            tracker.end_composition(false),
            Some(TsfImeTransition::Cancel)
        );
        let huge = "a".repeat(MAX_TSF_BUFFER_UNITS + 1);
        assert!(tracker.replace_range(0, 0, &huge).is_err());
    }

    #[test]
    fn uia_relation_targets_filter_dangling_and_map_kinds() {
        let make_el = |id: u64, name: &str| Win32AxElement {
            id,
            role: Role::Text as u8,
            control_type_id: 50020,
            name: name.to_owned(),
            states: 0,
            focused: false,
            enabled: true,
            checked: false,
            intent: 0,
            rect: None,
            live_region: LiveRegion::Off,
            relations: Vec::new(),
            agent_actions: Vec::new(),
        };
        let mut live = BTreeMap::new();
        live.insert(10, make_el(10, "Lbl"));
        live.insert(20, make_el(20, "Desc"));
        live.insert(30, make_el(30, "Err"));
        live.insert(40, make_el(40, "Panel"));
        let rels = vec![
            (AxRelation::LabelledBy, 999),
            (AxRelation::LabelledBy, 10),
            (AxRelation::LabelledBy, 10),
            (AxRelation::DescribedBy, 20),
            (AxRelation::ErrorMessage, 30),
            (AxRelation::DescribedBy, 20),
            (AxRelation::Controls, 40),
            (AxRelation::Controls, 888),
        ];
        assert_eq!(
            uia_relation_targets(&rels, &live, Win32UiaRelationKind::LabeledBy),
            vec![10]
        );
        assert_eq!(
            uia_relation_targets(&rels, &live, Win32UiaRelationKind::DescribedBy),
            vec![20, 30]
        );
        assert_eq!(
            uia_relation_targets(&rels, &live, Win32UiaRelationKind::ControllerFor),
            vec![40]
        );
    }

    #[test]
    fn win32_ro_init_guard_balances_only_s_ok_and_s_false() {
        assert!(should_ro_uninitialize(WIN32_S_OK));
        assert!(should_ro_uninitialize(WIN32_S_FALSE));
        assert!(!should_ro_uninitialize(WIN32_RPC_E_CHANGED_MODE));
        assert!(!should_ro_uninitialize(WIN32_E_FAIL));
        assert!(!should_ro_uninitialize(WIN32_E_INVALIDARG));
        assert!(!should_ro_uninitialize(2));
    }

    #[test]
    fn win32_advise_sink_validates_vtable_and_borrow_before_release() {
        use std::cell::{Cell, RefCell};
        use std::panic::{AssertUnwindSafe, catch_unwind};

        // Missing AddRef (null vtable or null AddRef slot) keeps old sink untouched.
        let slot = RefCell::new(Some(10u32));
        let releases = Cell::new(0usize);
        let res = replace_retained_sink_slot(&slot, 20u32, None::<fn(u32)>, |_| {
            releases.set(releases.get() + 1);
        });
        assert_eq!(res, Err(WIN32_E_INVALIDARG));
        assert_eq!(*slot.borrow(), Some(10));
        assert_eq!(releases.get(), 0);

        // Active borrow conflict fails before AddRef or Release.
        let active_borrow = slot.borrow();
        let add_refs = Cell::new(0usize);
        let res = replace_retained_sink_slot(
            &slot,
            20u32,
            Some(|_| add_refs.set(add_refs.get() + 1)),
            |_| releases.set(releases.get() + 1),
        );
        assert_eq!(res, Err(WIN32_E_FAIL));
        assert_eq!(add_refs.get(), 0);
        assert_eq!(releases.get(), 0);
        drop(active_borrow);
        assert_eq!(*slot.borrow(), Some(10));

        // AddRef panic preserves old sink and never calls Release.
        let panicked = catch_unwind(AssertUnwindSafe(|| {
            let _ = replace_retained_sink_slot(
                &slot,
                20u32,
                Some(|_| panic!("simulated AddRef unwind")),
                |_| releases.set(releases.get() + 1),
            );
        }));
        assert!(panicked.is_err());
        assert_eq!(*slot.borrow(), Some(10));
        assert_eq!(releases.get(), 0);

        // Successful replacement calls AddRef before dropping borrow and calling Release.
        let events = RefCell::new(Vec::new());
        let res = replace_retained_sink_slot(
            &slot,
            20u32,
            Some(|raw| events.borrow_mut().push(format!("add_ref:{raw}"))),
            |prev| {
                let unlocked = slot.try_borrow_mut().is_ok();
                assert!(unlocked, "RefCell borrow must be dropped before Release");
                events.borrow_mut().push(format!("release_unlocked:{prev}"));
            },
        );
        assert_eq!(res, Ok(()));
        assert_eq!(
            *events.borrow(),
            vec!["add_ref:20".to_owned(), "release_unlocked:10".to_owned()]
        );
        assert_eq!(*slot.borrow(), Some(20));

        // Self-replacement calls AddRef(20) before Release(20) and retains Some(20).
        events.borrow_mut().clear();
        let res = replace_retained_sink_slot(
            &slot,
            20u32,
            Some(|raw| events.borrow_mut().push(format!("add_ref:{raw}"))),
            |prev| {
                assert!(slot.try_borrow_mut().is_ok());
                events.borrow_mut().push(format!("release_unlocked:{prev}"));
            },
        );
        assert_eq!(res, Ok(()));
        assert_eq!(
            *events.borrow(),
            vec!["add_ref:20".to_owned(), "release_unlocked:20".to_owned()]
        );
        assert_eq!(*slot.borrow(), Some(20));
    }

    #[test]
    fn win32_dialog_ifileopendialog() {
        assert_eq!(
            build_open_dialog_filter_specs(&[".rs".to_owned(), "toml".to_owned(), String::new()]),
            Some(("Allowed Files".to_owned(), "*.rs;*.toml".to_owned()))
        );
        assert_eq!(
            build_open_dialog_filter_specs(&["*.rs".to_owned(), "*.".to_owned(), ".".to_owned()]),
            Some(("Allowed Files".to_owned(), "*.rs".to_owned()))
        );
        assert_eq!(build_open_dialog_filter_specs(&[]), None);
        assert_eq!(
            build_open_dialog_filter_specs(&["rs\0bad".to_owned()]),
            Some(("Allowed Files".to_owned(), "*.rsbad".to_owned()))
        );
        assert!(map_file_dialog_show_hresult("IFileOpenDialog", WIN32_S_OK).unwrap());
        assert!(!map_file_dialog_show_hresult("IFileOpenDialog", HRESULT_ERROR_CANCELLED).unwrap());
        let err = map_file_dialog_show_hresult("IFileOpenDialog", WIN32_E_FAIL)
            .expect_err("non-cancel negative HRESULT must error");
        assert!(matches!(
            err,
            FormaError::InvalidOperation { ref reason } if reason.contains("IFileOpenDialog::Show")
        ));
        assert!(should_balance_com_init(WIN32_S_OK));
        assert!(should_balance_com_init(WIN32_S_FALSE));
        assert!(!should_balance_com_init(WIN32_RPC_E_CHANGED_MODE));
        assert!(!should_balance_com_init(WIN32_E_FAIL));
    }

    #[test]
    fn win32_dwm_backdrop_error() {
        assert_eq!(dwm_backdrop_margins(NativeBackdrop::None), (0, 0, 0, 0));
        assert_eq!(dwm_backdrop_margins(NativeBackdrop::Mica), (-1, -1, -1, -1));
        assert_eq!(
            dwm_backdrop_margins(NativeBackdrop::Acrylic),
            (-1, -1, -1, -1)
        );
        assert!(check_dwm_hresult("DwmExtendFrameIntoClientArea", WIN32_S_OK).is_ok());
        let err = check_dwm_hresult("DwmExtendFrameIntoClientArea", WIN32_E_FAIL)
            .expect_err("DWM failure must propagate Err");
        assert!(matches!(
            err,
            FormaError::InvalidOperation { ref reason }
                if reason.contains("DwmExtendFrameIntoClientArea")
        ));
    }

    #[test]
    fn win32_tray_hotkey_guard() {
        assert!(matches!(
            validate_win32_hotkey_hwnd(0, "Ctrl+K"),
            Err(FormaError::InvalidOperation { ref reason }) if reason.contains("hwnd == 0")
        ));
        assert!(validate_win32_hotkey_hwnd(0x1001, "Ctrl+Shift+P").is_ok());
        assert!(validate_win32_hotkey_hwnd(0x1001, "NotAKey").is_err());

        // PNG magic + minimal length passes; corrupt, empty, and oversized reject cleanly.
        let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        assert_eq!(validate_tray_icon_bytes(&png), Some(TrayIconFormat::Png));
        assert_eq!(validate_tray_icon_bytes(&[]), None);
        assert_eq!(validate_tray_icon_bytes(&[0xDE, 0xAD, 0xBE, 0xEF]), None);
        let oversized = vec![0u8; MAX_TRAY_ICON_BYTES + 1];
        assert_eq!(validate_tray_icon_bytes(&oversized), None);

        let items = vec![
            crate::shell::TrayMenuItem {
                id: 10,
                label: "Save & Exit".to_owned(),
                enabled: true,
                separator: false,
                shortcut: Some("Ctrl+Shift+Q".to_owned()),
            },
            crate::shell::TrayMenuItem {
                id: 20,
                label: "Ignored".to_owned(),
                enabled: true,
                separator: true,
                shortcut: Some("Ctrl+X".to_owned()),
            },
            crate::shell::TrayMenuItem {
                id: 30,
                label: "Disabled".to_owned(),
                enabled: false,
                separator: false,
                shortcut: Some("Ctrl+D".to_owned()),
            },
            crate::shell::TrayMenuItem {
                id: 40,
                label: "WinKey".to_owned(),
                enabled: true,
                separator: false,
                shortcut: Some("Win+K".to_owned()),
            },
        ];
        let (menu_items, accels) = build_win32_tray_menu_items(&items);
        assert_eq!(menu_items.len(), 4);
        assert_eq!(menu_items[0].label, "Save && Exit\tCtrl+Shift+Q");
        assert_eq!(menu_items[0].command_id, u32::from(WIN32_TRAY_CMD_MIN));
        assert!(menu_items[1].separator);
        assert_eq!(menu_items[1].command_id, 0);
        assert!(!menu_items[2].enabled);
        assert_eq!(menu_items[3].accel, None);
        assert_eq!(accels.len(), 1);
        assert_eq!(
            accels[0],
            Win32AccelEntry {
                f_virt: WIN32_FVIRTKEY | WIN32_FCONTROL | WIN32_FSHIFT,
                key: b'Q' as u16,
                cmd: WIN32_TRAY_CMD_MIN,
            }
        );

        // `WM_COMMAND` decoder accepts menu (`HIWORD==0`) and accelerator (`HIWORD==1`), rejects controls.
        assert_eq!(
            decode_wm_command(0x0000_002A, 0),
            Some((WmCommandSource::Menu, 42))
        );
        assert_eq!(
            decode_wm_command(0x0001_8000, 0),
            Some((WmCommandSource::Accelerator, WIN32_TRAY_CMD_MIN))
        );
        assert_eq!(decode_wm_command(0x0002_8000, 0), None);
        assert_eq!(decode_wm_command(0x0001_8000, 0x1234), None);
        assert_eq!(decode_wm_command(0x0001_0000, 0), None);

        // Two tray icons on the same surface receive strictly disjoint IDs above menu bar range.
        const { assert!(WIN32_MENU_BAR_CMD_MAX < WIN32_TRAY_CMD_MIN) };
        let mut cursor = u32::from(WIN32_TRAY_CMD_MIN);
        let (tray_a, _) = build_win32_tray_menu_items_from(&items, &mut cursor);
        let (tray_b, _) = build_win32_tray_menu_items_from(&items, &mut cursor);
        let ids_a: Vec<u32> = tray_a
            .iter()
            .filter(|i| !i.separator)
            .map(|i| i.command_id)
            .collect();
        let ids_b: Vec<u32> = tray_b
            .iter()
            .filter(|i| !i.separator)
            .map(|i| i.command_id)
            .collect();
        assert!(ids_a.iter().all(|&id| id >= u32::from(WIN32_TRAY_CMD_MIN)));
        assert!(ids_b.iter().all(|&id| id >= u32::from(WIN32_TRAY_CMD_MIN)));
        assert!(ids_a.iter().all(|id| !ids_b.contains(id)));

        // Re-entrancy guard refuses to resurrect deleted or replaced tray HACCEL tables.
        assert!(should_reinsert_tray_accel(true, 5, Some(5)));
        assert!(!should_reinsert_tray_accel(false, 5, Some(5)));
        assert!(!should_reinsert_tray_accel(true, 5, Some(6)));
        assert!(!should_reinsert_tray_accel(true, 5, None));

        // Exhaustion at WIN32_TRAY_CMD_MAX stops without wrapping into menu bar range.
        let mut top_cursor = u32::from(WIN32_TRAY_CMD_MAX);
        let (top_items, _) = build_win32_tray_menu_items_from(&items, &mut top_cursor);
        let top_cmds: Vec<u32> = top_items
            .iter()
            .filter(|i| !i.separator)
            .map(|i| i.command_id)
            .collect();
        assert_eq!(top_cmds, vec![u32::from(WIN32_TRAY_CMD_MAX)]);
    }

    #[test]
    fn win32_tray_cmd_id_allocator_reclaims_and_never_exhausts() {
        let mut alloc = Win32TrayCmdIdAllocator::new();
        // Repeated create/remove cycles beyond the 32,768 band always reuse freed IDs.
        for _ in 0..40_000 {
            let a = alloc.alloc().expect("alloc a");
            let b = alloc.alloc().expect("alloc b");
            assert_eq!(a, WIN32_TRAY_CMD_MIN);
            assert_eq!(b, WIN32_TRAY_CMD_MIN + 1);
            alloc.free_all([a, b]);
        }
        // Middle free is reused before advancing cursor; double-free and out-of-band frees ignored.
        let a = alloc.alloc().expect("a");
        let b = alloc.alloc().expect("b");
        let c = alloc.alloc().expect("c");
        alloc.free(WIN32_MENU_BAR_CMD_MAX);
        alloc.free(c + 5);
        alloc.free(b);
        alloc.free(b);
        assert_eq!(alloc.alloc(), Some(b));
        assert_eq!(alloc.alloc(), Some(c + 1));
        alloc.free_all([a, b, c, c + 1]);

        // Full band exhaustion stops cleanly and frees make the ID immediately reusable.
        let band_len = usize::from(WIN32_TRAY_CMD_MAX - WIN32_TRAY_CMD_MIN) + 1;
        let mut held = Vec::with_capacity(band_len);
        for _ in 0..band_len {
            held.push(alloc.alloc().expect("alloc within band"));
        }
        assert_eq!(alloc.alloc(), None);
        let reclaimed = held.swap_remove(100);
        alloc.free(reclaimed);
        assert_eq!(alloc.alloc(), Some(reclaimed));
    }

    #[test]
    fn win32_tsf_geometry() {
        let rect = ImeCursorRect {
            x: 10.0,
            y: 20.0,
            width: 120.0,
            height: 24.0,
        };
        let (left, top, right, bottom) =
            compute_tsf_text_ext_logical(rect, 0, 4, 4).expect("full span ext");
        assert!((left - 10.0).abs() < 0.01);
        assert!((top - 20.0).abs() < 0.01);
        assert!((right - 130.0).abs() < 0.01, "must not collapse to 1px");
        assert!((bottom - 44.0).abs() < 0.01);

        let (sub_l, _, sub_r, _) =
            compute_tsf_text_ext_logical(rect, 1, 3, 4).expect("sub-span ext");
        assert!((sub_l - 40.0).abs() < 0.01);
        assert!((sub_r - 100.0).abs() < 0.01);

        let (caret_l, _, caret_r, _) =
            compute_tsf_text_ext_logical(rect, 2, 2, 4).expect("caret ext");
        assert!((caret_l - 70.0).abs() < 0.01);
        assert!((caret_r - 100.0).abs() < 0.01);

        assert_eq!(
            compute_tsf_text_ext_logical(
                ImeCursorRect {
                    x: f32::NAN,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                },
                0,
                1,
                1
            ),
            None
        );
        assert_eq!(
            compute_tsf_text_ext_logical(
                ImeCursorRect {
                    x: 10.0,
                    y: 20.0,
                    width: -1.0,
                    height: 24.0,
                },
                0,
                1,
                4
            ),
            None
        );
        assert_eq!(
            compute_tsf_text_ext_logical(
                ImeCursorRect {
                    x: 10.0,
                    y: 20.0,
                    width: 0.0,
                    height: 24.0,
                },
                0,
                0,
                4
            ),
            Some((10.0, 20.0, 11.0, 44.0))
        );

        assert_eq!(
            compute_tsf_acp_from_point_logical(rect, 5.0, 30.0, 4),
            Some(0)
        );
        assert_eq!(
            compute_tsf_acp_from_point_logical(rect, 70.0, 30.0, 4),
            Some(2)
        );
        assert_eq!(
            compute_tsf_acp_from_point_logical(rect, 200.0, 30.0, 4),
            Some(4)
        );
        assert_eq!(
            compute_tsf_acp_from_point_logical(rect, 70.0, 5.0, 4),
            Some(0)
        );
        assert_eq!(
            compute_tsf_acp_from_point_logical(rect, 70.0, 80.0, 4),
            Some(4)
        );
    }

    #[cfg(all(feature = "cpu", not(target_arch = "wasm32")))]
    #[test]
    fn decode_cleartype_orientation_maps_bgr_rgb_and_rejects_unknown() {
        use forma_render::subpixel::SubpixelOrder;

        assert_eq!(
            super::decode_cleartype_orientation(0),
            Some(SubpixelOrder::Bgr)
        );
        assert_eq!(
            super::decode_cleartype_orientation(1),
            Some(SubpixelOrder::Rgb)
        );
        assert_eq!(super::decode_cleartype_orientation(2), None);
    }
}
