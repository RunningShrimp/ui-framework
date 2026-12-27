#![allow(dead_code)] // 仅 ios 目标调用;宿主侧由单元测试覆盖

//! iOS `UIKeyboardHIDUsage` → `Option<NativeKey>` 纯映射(`SPEC-04-AC2`)。
//!
//! 未知 HID usage code 返回 `None`,严禁误映射为 `Escape`。

use forma_runtime::native::NativeKey;

/// `UIKeyboardHIDUsage.keyboardReturnOrEnter`。
pub const HID_USAGE_RETURN_OR_ENTER: u32 = 40;
/// `UIKeyboardHIDUsage.keyboardEscape`。
pub const HID_USAGE_ESCAPE: u32 = 41;
/// `UIKeyboardHIDUsage.keyboardTab`。
pub const HID_USAGE_TAB: u32 = 43;
/// `UIKeyboardHIDUsage.keyboardSpacebar`。
pub const HID_USAGE_SPACEBAR: u32 = 44;
/// `UIKeyboardHIDUsage.keyboardUpArrow`。
pub const HID_USAGE_UP_ARROW: u32 = 82;
/// `UIKeyboardHIDUsage.keyboardDownArrow`。
pub const HID_USAGE_DOWN_ARROW: u32 = 81;
/// `UIKeyboardHIDUsage.keyboardLeftArrow`。
pub const HID_USAGE_LEFT_ARROW: u32 = 80;
/// `UIKeyboardHIDUsage.keyboardRightArrow`。
pub const HID_USAGE_RIGHT_ARROW: u32 = 79;
/// `UIKeyboardHIDUsage.keyboardDeleteOrBackspace`。
pub const HID_USAGE_DELETE_OR_BACKSPACE: u32 = 42;
/// `UIKeyboardHIDUsage.keyboardDeleteForward`。
pub const HID_USAGE_DELETE_FORWARD: u32 = 76;
/// `UIKeyboardHIDUsage.keyboardHome`。
pub const HID_USAGE_HOME: u32 = 74;
/// `UIKeyboardHIDUsage.keyboardEnd`。
pub const HID_USAGE_END: u32 = 77;

/// 把 iOS HID usage code 映射为 `Option<NativeKey>`;未知按键返回 `None`。
#[must_use]
pub fn map_ios_key(usage: u32) -> Option<NativeKey> {
    match usage {
        HID_USAGE_TAB => Some(NativeKey::Tab),
        HID_USAGE_RETURN_OR_ENTER => Some(NativeKey::Enter),
        HID_USAGE_SPACEBAR => Some(NativeKey::Space),
        HID_USAGE_ESCAPE => Some(NativeKey::Escape),
        HID_USAGE_UP_ARROW => Some(NativeKey::ArrowUp),
        HID_USAGE_DOWN_ARROW => Some(NativeKey::ArrowDown),
        HID_USAGE_LEFT_ARROW => Some(NativeKey::ArrowLeft),
        HID_USAGE_RIGHT_ARROW => Some(NativeKey::ArrowRight),
        HID_USAGE_DELETE_OR_BACKSPACE => Some(NativeKey::Backspace),
        HID_USAGE_DELETE_FORWARD => Some(NativeKey::Delete),
        HID_USAGE_HOME => Some(NativeKey::Home),
        HID_USAGE_END => Some(NativeKey::End),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_runtime::native::NativeKey;

    use super::*;

    #[test]
    fn navigation_keys_map_to_arrow_variants() {
        assert_eq!(map_ios_key(HID_USAGE_UP_ARROW), Some(NativeKey::ArrowUp));
        assert_eq!(
            map_ios_key(HID_USAGE_DOWN_ARROW),
            Some(NativeKey::ArrowDown)
        );
        assert_eq!(
            map_ios_key(HID_USAGE_LEFT_ARROW),
            Some(NativeKey::ArrowLeft)
        );
        assert_eq!(
            map_ios_key(HID_USAGE_RIGHT_ARROW),
            Some(NativeKey::ArrowRight)
        );
    }

    #[test]
    fn activation_keys_map_to_enter_space_and_tab() {
        assert_eq!(
            map_ios_key(HID_USAGE_RETURN_OR_ENTER),
            Some(NativeKey::Enter)
        );
        assert_eq!(map_ios_key(HID_USAGE_SPACEBAR), Some(NativeKey::Space));
        assert_eq!(map_ios_key(HID_USAGE_TAB), Some(NativeKey::Tab));
        assert_eq!(
            map_ios_key(HID_USAGE_DELETE_OR_BACKSPACE),
            Some(NativeKey::Backspace)
        );
        assert_eq!(
            map_ios_key(HID_USAGE_DELETE_FORWARD),
            Some(NativeKey::Delete)
        );
        assert_eq!(map_ios_key(HID_USAGE_HOME), Some(NativeKey::Home));
        assert_eq!(map_ios_key(HID_USAGE_END), Some(NativeKey::End));
    }

    #[test]
    fn unknown_key_maps_to_none_not_escape() {
        assert_eq!(map_ios_key(0), None);
        assert_eq!(map_ios_key(9_999), None);
        assert_eq!(map_ios_key(4), None);
    }
}
