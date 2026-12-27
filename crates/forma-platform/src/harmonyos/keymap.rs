#![allow(dead_code)] // 仅 ohos 目标调用;宿主侧由单元测试覆盖

//! OHOS KeyCode → `Option<NativeKey>` 映射(`SPEC-04-AC2`)。
//!
//! 未知键码返回 `None`,严禁误映射为 `Escape`。

use forma_runtime::native::NativeKey;

/// OHOS `KEYCODE_DPAD_UP`。
pub const KEYCODE_DPAD_UP: i32 = 2012;
/// OHOS `KEYCODE_DPAD_DOWN`。
pub const KEYCODE_DPAD_DOWN: i32 = 2013;
/// OHOS `KEYCODE_DPAD_LEFT`。
pub const KEYCODE_DPAD_LEFT: i32 = 2014;
/// OHOS `KEYCODE_DPAD_RIGHT`。
pub const KEYCODE_DPAD_RIGHT: i32 = 2015;
/// OHOS `KEYCODE_TAB`。
pub const KEYCODE_TAB: i32 = 2049;
/// OHOS `KEYCODE_SPACE`。
pub const KEYCODE_SPACE: i32 = 2050;
/// OHOS `KEYCODE_ENTER`。
pub const KEYCODE_ENTER: i32 = 2054;
/// OHOS `KEYCODE_ESCAPE`。
pub const KEYCODE_ESCAPE: i32 = 2070;
/// OHOS `KEYCODE_DEL`(Backspace)。
pub const KEYCODE_DEL: i32 = 2055;
/// OHOS `KEYCODE_FORWARD_DEL`(Delete)。
pub const KEYCODE_FORWARD_DEL: i32 = 2071;
/// OHOS `KEYCODE_MOVE_HOME`(Home)。
pub const KEYCODE_MOVE_HOME: i32 = 2081;
/// OHOS `KEYCODE_MOVE_END`(End)。
pub const KEYCODE_MOVE_END: i32 = 2082;

/// 把 OHOS KeyCode 翻译为平台无关 `Option<NativeKey>`;未知按键返回 `None`。
#[must_use]
pub fn map_harmonyos_key(key_code: i32) -> Option<NativeKey> {
    match key_code {
        KEYCODE_DPAD_UP => Some(NativeKey::ArrowUp),
        KEYCODE_DPAD_DOWN => Some(NativeKey::ArrowDown),
        KEYCODE_DPAD_LEFT => Some(NativeKey::ArrowLeft),
        KEYCODE_DPAD_RIGHT => Some(NativeKey::ArrowRight),
        KEYCODE_TAB => Some(NativeKey::Tab),
        KEYCODE_ENTER => Some(NativeKey::Enter),
        KEYCODE_SPACE => Some(NativeKey::Space),
        KEYCODE_ESCAPE => Some(NativeKey::Escape),
        KEYCODE_DEL => Some(NativeKey::Backspace),
        KEYCODE_FORWARD_DEL => Some(NativeKey::Delete),
        KEYCODE_MOVE_HOME => Some(NativeKey::Home),
        KEYCODE_MOVE_END => Some(NativeKey::End),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn dpad_codes_map_to_arrow_variants() {
        assert_eq!(map_harmonyos_key(KEYCODE_DPAD_UP), Some(NativeKey::ArrowUp));
        assert_eq!(
            map_harmonyos_key(KEYCODE_DPAD_DOWN),
            Some(NativeKey::ArrowDown)
        );
        assert_eq!(
            map_harmonyos_key(KEYCODE_DPAD_LEFT),
            Some(NativeKey::ArrowLeft)
        );
        assert_eq!(
            map_harmonyos_key(KEYCODE_DPAD_RIGHT),
            Some(NativeKey::ArrowRight)
        );
    }

    #[test]
    fn editing_codes_map_to_tab_enter_space_escape() {
        assert_eq!(map_harmonyos_key(KEYCODE_TAB), Some(NativeKey::Tab));
        assert_eq!(map_harmonyos_key(KEYCODE_ENTER), Some(NativeKey::Enter));
        assert_eq!(map_harmonyos_key(KEYCODE_SPACE), Some(NativeKey::Space));
        assert_eq!(map_harmonyos_key(KEYCODE_ESCAPE), Some(NativeKey::Escape));
        assert_eq!(map_harmonyos_key(KEYCODE_DEL), Some(NativeKey::Backspace));
        assert_eq!(
            map_harmonyos_key(KEYCODE_FORWARD_DEL),
            Some(NativeKey::Delete)
        );
        assert_eq!(map_harmonyos_key(KEYCODE_MOVE_HOME), Some(NativeKey::Home));
        assert_eq!(map_harmonyos_key(KEYCODE_MOVE_END), Some(NativeKey::End));
    }

    #[test]
    fn unknown_key_maps_to_none_not_escape() {
        assert_eq!(map_harmonyos_key(0), None);
        assert_eq!(map_harmonyos_key(9999), None);
        assert_eq!(map_harmonyos_key(2017), None);
    }
}
