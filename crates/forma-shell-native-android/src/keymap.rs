#![allow(dead_code)] // 仅 android 目标调用;宿主侧由单元测试覆盖

//! Android keycode → 内核 `NativeKey` 的纯映射(宿主可测;M7.6 §2)。
//!
//! 与 `ffi.rs` 解耦:输入 `i32` keycode(NDK `AKeyEvent_getKeyCode` 的取值),
//! 输出 `NativeKey`,便于在无 NDK 的宿主上做行为测试。

use forma_shell_native::NativeKey;

/// `AKEYCODE_DPAD_UP`。
pub const AKEYCODE_DPAD_UP: i32 = 19;
/// `AKEYCODE_DPAD_DOWN`。
pub const AKEYCODE_DPAD_DOWN: i32 = 20;
/// `AKEYCODE_DPAD_LEFT`。
pub const AKEYCODE_DPAD_LEFT: i32 = 21;
/// `AKEYCODE_DPAD_RIGHT`。
pub const AKEYCODE_DPAD_RIGHT: i32 = 22;
/// `AKEYCODE_TAB`。
pub const AKEYCODE_TAB: i32 = 61;
/// `AKEYCODE_ENTER`。
pub const AKEYCODE_ENTER: i32 = 66;
/// `AKEYCODE_SPACE`。
pub const AKEYCODE_SPACE: i32 = 62;
/// `AKEYCODE_ESCAPE`。
pub const AKEYCODE_ESCAPE: i32 = 111;

/// 把 Android keycode 映射为 [`NativeKey`]。
///
/// 未覆盖的键统一映射为 [`NativeKey::Escape`],保持确定性(不静默丢弃事件)。
#[must_use]
pub fn map_android_key(keycode: i32) -> NativeKey {
    match keycode {
        AKEYCODE_TAB => NativeKey::Tab,
        AKEYCODE_ENTER => NativeKey::Enter,
        AKEYCODE_SPACE => NativeKey::Space,
        AKEYCODE_ESCAPE => NativeKey::Escape,
        AKEYCODE_DPAD_UP => NativeKey::ArrowUp,
        AKEYCODE_DPAD_DOWN => NativeKey::ArrowDown,
        AKEYCODE_DPAD_LEFT => NativeKey::ArrowLeft,
        AKEYCODE_DPAD_RIGHT => NativeKey::ArrowRight,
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
        assert_eq!(map_android_key(AKEYCODE_DPAD_UP), NativeKey::ArrowUp);
        assert_eq!(map_android_key(AKEYCODE_DPAD_DOWN), NativeKey::ArrowDown);
        assert_eq!(map_android_key(AKEYCODE_DPAD_LEFT), NativeKey::ArrowLeft);
        assert_eq!(map_android_key(AKEYCODE_DPAD_RIGHT), NativeKey::ArrowRight);
    }

    #[test]
    fn activation_keys_map_to_enter_space_and_tab() {
        assert_eq!(map_android_key(AKEYCODE_ENTER), NativeKey::Enter);
        assert_eq!(map_android_key(AKEYCODE_SPACE), NativeKey::Space);
        assert_eq!(map_android_key(AKEYCODE_TAB), NativeKey::Tab);
    }

    #[test]
    fn unknown_keycode_falls_back_to_escape_without_panicking() {
        assert_eq!(map_android_key(0), NativeKey::Escape);
        assert_eq!(map_android_key(7_999), NativeKey::Escape);
    }
}
