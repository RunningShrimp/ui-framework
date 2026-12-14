#![allow(dead_code)] // 仅 ios 目标调用;宿主侧由单元测试覆盖

//! iOS `UIKeyboardHIDUsage` → 内核 `NativeKey` 的纯映射(宿主可测;M7.7 §2)。
//!
//! 与 `ffi.rs` 解耦:输入 `u32` HID usage code(Apple `UIKeyboardHIDUsage` 的 raw
//! value),输出 `NativeKey`,便于在无 iOS 目标的宿主上做行为测试。取值来源:Apple
//! 开发者文档 `UIKeyboardHIDUsage` 各 case 的「raw usage code」(Enter=40/Escape=41/
//! Tab=43/Space=44/Up=82/Down=81/Left=80/Right=79)。

use forma_shell_native::NativeKey;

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

/// 把 iOS HID usage code 映射为 [`NativeKey`]。
///
/// 未覆盖的键统一映射为 [`NativeKey::Escape`],保持确定性(不静默丢弃事件)。
#[must_use]
pub fn map_ios_key(usage: u32) -> NativeKey {
    match usage {
        HID_USAGE_TAB => NativeKey::Tab,
        HID_USAGE_RETURN_OR_ENTER => NativeKey::Enter,
        HID_USAGE_SPACEBAR => NativeKey::Space,
        HID_USAGE_ESCAPE => NativeKey::Escape,
        HID_USAGE_UP_ARROW => NativeKey::ArrowUp,
        HID_USAGE_DOWN_ARROW => NativeKey::ArrowDown,
        HID_USAGE_LEFT_ARROW => NativeKey::ArrowLeft,
        HID_USAGE_RIGHT_ARROW => NativeKey::ArrowRight,
        _ => NativeKey::Escape,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_shell_native::NativeKey;

    use super::*;

    #[test]
    fn navigation_keys_map_to_arrow_variants() {
        assert_eq!(map_ios_key(HID_USAGE_UP_ARROW), NativeKey::ArrowUp);
        assert_eq!(map_ios_key(HID_USAGE_DOWN_ARROW), NativeKey::ArrowDown);
        assert_eq!(map_ios_key(HID_USAGE_LEFT_ARROW), NativeKey::ArrowLeft);
        assert_eq!(map_ios_key(HID_USAGE_RIGHT_ARROW), NativeKey::ArrowRight);
    }

    #[test]
    fn activation_keys_map_to_enter_space_and_tab() {
        assert_eq!(map_ios_key(HID_USAGE_RETURN_OR_ENTER), NativeKey::Enter);
        assert_eq!(map_ios_key(HID_USAGE_SPACEBAR), NativeKey::Space);
        assert_eq!(map_ios_key(HID_USAGE_TAB), NativeKey::Tab);
    }

    #[test]
    fn unknown_usage_falls_back_to_escape_without_panicking() {
        assert_eq!(map_ios_key(0), NativeKey::Escape);
        assert_eq!(map_ios_key(9_999), NativeKey::Escape);
    }
}
