//! Win32 坐标解包、修饰键/按键/触控/UIA 映射与 UTF-16 代理对解码(纯逻辑,全平台可测)。

use std::collections::VecDeque;

use forma_kernel::{
    ColorScheme, ContrastMode, EnvironmentSignal, KeyModifiers, NativeBackdrop, NodeId,
    PointerButton, TouchBatch, TouchPoint,
};
use forma_runtime::AxAction;

/// Win32 标准 100% 缩放 DPI 基准。
pub const DEFAULT_DPI: u32 = 96;

/// Win32 环境偏好变化事件队列容量上限(FIFO,队满丢弃最旧)。
pub const MAX_ENV_EVENT_QUEUE: usize = 256;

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

/// 解码 `WM_COMMAND` 菜单项 ID(`HIWORD(wparam) == 0 && lparam == 0 && LOWORD(wparam) != 0`)。
#[must_use]
pub const fn decode_wm_command_menu_id(wparam: usize, lparam: isize) -> Option<u16> {
    let notify_code = (wparam >> 16) as u16;
    let id = (wparam & 0xFFFF) as u16;
    if notify_code == 0 && lparam == 0 && id != 0 {
        Some(id)
    } else {
        None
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

/// 判断消息泵产出的事件是否应保留(`Close` 在窗口句柄移出表后仍须投递)。
#[cfg(any(windows, test))]
#[must_use]
pub(crate) const fn should_keep_pumped_event(is_close: bool, window_live: bool) -> bool {
    is_close || window_live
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
}
