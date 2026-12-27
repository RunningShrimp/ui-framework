//! Win32 坐标解包与 UTF-16 代理对解码(纯逻辑,全平台可测)。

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
}
