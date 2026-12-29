//! Win32 坐标解包、修饰键/按键/触控/UIA 映射与 UTF-16 代理对解码(纯逻辑,全平台可测)。

use forma_kernel::{KeyModifiers, NodeId, PointerButton, TouchBatch, TouchPoint};
use forma_runtime::AxAction;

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
}
