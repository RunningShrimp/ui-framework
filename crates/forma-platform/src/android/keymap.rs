#![allow(dead_code)] // 仅 android 目标调用;宿主侧由单元测试覆盖

//! Android keycode → `Option<NativeKey>` 纯映射(`SPEC-04-AC2`)。
//!
//! 未知按键码返回 `None`,严禁误映射为 `Escape`。

use forma_runtime::native::NativeKey;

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
/// `AKEYCODE_DEL`(Backspace)。
pub const AKEYCODE_DEL: i32 = 67;
/// `AKEYCODE_FORWARD_DEL`(Delete)。
pub const AKEYCODE_FORWARD_DEL: i32 = 112;
/// `AKEYCODE_MOVE_HOME`(Home)。
pub const AKEYCODE_MOVE_HOME: i32 = 122;
/// `AKEYCODE_MOVE_END`(End)。
pub const AKEYCODE_MOVE_END: i32 = 123;

/// 把 Android keycode 映射为 `Option<NativeKey>`;未知按键返回 `None`。
#[must_use]
pub fn map_android_key(keycode: i32) -> Option<NativeKey> {
    match keycode {
        AKEYCODE_TAB => Some(NativeKey::Tab),
        AKEYCODE_ENTER => Some(NativeKey::Enter),
        AKEYCODE_SPACE => Some(NativeKey::Space),
        AKEYCODE_ESCAPE => Some(NativeKey::Escape),
        AKEYCODE_DPAD_UP => Some(NativeKey::ArrowUp),
        AKEYCODE_DPAD_DOWN => Some(NativeKey::ArrowDown),
        AKEYCODE_DPAD_LEFT => Some(NativeKey::ArrowLeft),
        AKEYCODE_DPAD_RIGHT => Some(NativeKey::ArrowRight),
        AKEYCODE_DEL => Some(NativeKey::Backspace),
        AKEYCODE_FORWARD_DEL => Some(NativeKey::Delete),
        AKEYCODE_MOVE_HOME => Some(NativeKey::Home),
        AKEYCODE_MOVE_END => Some(NativeKey::End),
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
        assert_eq!(map_android_key(AKEYCODE_DPAD_UP), Some(NativeKey::ArrowUp));
        assert_eq!(
            map_android_key(AKEYCODE_DPAD_DOWN),
            Some(NativeKey::ArrowDown)
        );
        assert_eq!(
            map_android_key(AKEYCODE_DPAD_LEFT),
            Some(NativeKey::ArrowLeft)
        );
        assert_eq!(
            map_android_key(AKEYCODE_DPAD_RIGHT),
            Some(NativeKey::ArrowRight)
        );
    }

    #[test]
    fn activation_keys_map_to_enter_space_and_tab() {
        assert_eq!(map_android_key(AKEYCODE_ENTER), Some(NativeKey::Enter));
        assert_eq!(map_android_key(AKEYCODE_SPACE), Some(NativeKey::Space));
        assert_eq!(map_android_key(AKEYCODE_TAB), Some(NativeKey::Tab));
        assert_eq!(map_android_key(AKEYCODE_DEL), Some(NativeKey::Backspace));
        assert_eq!(
            map_android_key(AKEYCODE_FORWARD_DEL),
            Some(NativeKey::Delete)
        );
        assert_eq!(map_android_key(AKEYCODE_MOVE_HOME), Some(NativeKey::Home));
        assert_eq!(map_android_key(AKEYCODE_MOVE_END), Some(NativeKey::End));
    }

    #[test]
    fn unknown_key_maps_to_none_not_escape() {
        assert_eq!(map_android_key(0), None);
        assert_eq!(map_android_key(7_999), None);
        assert_eq!(map_android_key(29), None);
    }
}
