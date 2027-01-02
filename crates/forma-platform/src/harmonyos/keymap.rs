#![allow(dead_code)] // 仅 ohos 目标调用;宿主侧由单元测试覆盖

//! OHOS KeyCode → `Option<NativeKey>` 与全量 [`HarmonyKeyMapping`] 映射(`SPEC-04-AC2`, `SPEC-V6-03-R2`)。
//!
//! 键值常量严格对齐 OpenHarmony `oh_key_code.h` / `@ohos.multimodalInput.keyCode`。
//! 未知键码返回 `None`,严禁误映射为 `Escape`。

use forma_runtime::native::NativeKey;

/// OHOS `KEYCODE_MEDIA_PLAY_PAUSE`。
pub const KEYCODE_MEDIA_PLAY_PAUSE: i32 = 10;
/// OHOS `KEYCODE_MEDIA_STOP`。
pub const KEYCODE_MEDIA_STOP: i32 = 11;
/// OHOS `KEYCODE_MEDIA_NEXT`。
pub const KEYCODE_MEDIA_NEXT: i32 = 12;
/// OHOS `KEYCODE_MEDIA_PREVIOUS`。
pub const KEYCODE_MEDIA_PREVIOUS: i32 = 13;
/// OHOS `KEYCODE_VOLUME_UP`。
pub const KEYCODE_VOLUME_UP: i32 = 16;
/// OHOS `KEYCODE_VOLUME_DOWN`。
pub const KEYCODE_VOLUME_DOWN: i32 = 17;
/// OHOS `KEYCODE_VOLUME_MUTE`。
pub const KEYCODE_VOLUME_MUTE: i32 = 22;
/// OHOS `KEYCODE_0`（`0..=9` 为连续区间 `2000..=2009`）。
pub const KEYCODE_0: i32 = 2000;
/// OHOS `KEYCODE_DPAD_UP`。
pub const KEYCODE_DPAD_UP: i32 = 2012;
/// OHOS `KEYCODE_DPAD_DOWN`。
pub const KEYCODE_DPAD_DOWN: i32 = 2013;
/// OHOS `KEYCODE_DPAD_LEFT`。
pub const KEYCODE_DPAD_LEFT: i32 = 2014;
/// OHOS `KEYCODE_DPAD_RIGHT`。
pub const KEYCODE_DPAD_RIGHT: i32 = 2015;
/// OHOS `KEYCODE_A`（`A..=Z` 为连续区间 `2017..=2042`）。
pub const KEYCODE_A: i32 = 2017;
/// OHOS `KEYCODE_COMMA`（`,`）。
pub const KEYCODE_COMMA: i32 = 2043;
/// OHOS `KEYCODE_PERIOD`（`.`）。
pub const KEYCODE_PERIOD: i32 = 2044;
/// OHOS `KEYCODE_ALT_LEFT`。
pub const KEYCODE_ALT_LEFT: i32 = 2045;
/// OHOS `KEYCODE_ALT_RIGHT`。
pub const KEYCODE_ALT_RIGHT: i32 = 2046;
/// OHOS `KEYCODE_SHIFT_LEFT`。
pub const KEYCODE_SHIFT_LEFT: i32 = 2047;
/// OHOS `KEYCODE_SHIFT_RIGHT`。
pub const KEYCODE_SHIFT_RIGHT: i32 = 2048;
/// OHOS `KEYCODE_TAB`。
pub const KEYCODE_TAB: i32 = 2049;
/// OHOS `KEYCODE_SPACE`。
pub const KEYCODE_SPACE: i32 = 2050;
/// OHOS `KEYCODE_ENTER`。
pub const KEYCODE_ENTER: i32 = 2054;
/// OHOS `KEYCODE_DEL`(Backspace)。
pub const KEYCODE_DEL: i32 = 2055;
/// OHOS `KEYCODE_GRAVE`（`` ` ``）。
pub const KEYCODE_GRAVE: i32 = 2056;
/// OHOS `KEYCODE_MINUS`（`-`）。
pub const KEYCODE_MINUS: i32 = 2057;
/// OHOS `KEYCODE_EQUALS`（`=`）。
pub const KEYCODE_EQUALS: i32 = 2058;
/// OHOS `KEYCODE_LEFT_BRACKET`（`[`）。
pub const KEYCODE_LEFT_BRACKET: i32 = 2059;
/// OHOS `KEYCODE_RIGHT_BRACKET`（`]`）。
pub const KEYCODE_RIGHT_BRACKET: i32 = 2060;
/// OHOS `KEYCODE_BACKSLASH`（`\`）。
pub const KEYCODE_BACKSLASH: i32 = 2061;
/// OHOS `KEYCODE_SEMICOLON`（`;`）。
pub const KEYCODE_SEMICOLON: i32 = 2062;
/// OHOS `KEYCODE_APOSTROPHE`（`'`）。
pub const KEYCODE_APOSTROPHE: i32 = 2063;
/// OHOS `KEYCODE_SLASH`（`/`）。
pub const KEYCODE_SLASH: i32 = 2064;
/// OHOS `KEYCODE_PAGE_UP`。
pub const KEYCODE_PAGE_UP: i32 = 2068;
/// OHOS `KEYCODE_PAGE_DOWN`。
pub const KEYCODE_PAGE_DOWN: i32 = 2069;
/// OHOS `KEYCODE_ESCAPE`。
pub const KEYCODE_ESCAPE: i32 = 2070;
/// OHOS `KEYCODE_FORWARD_DEL`(Delete)。
pub const KEYCODE_FORWARD_DEL: i32 = 2071;
/// OHOS `KEYCODE_CTRL_LEFT`（对齐 `oh_key_code.h`，非 `INSERT`）。
pub const KEYCODE_CTRL_LEFT: i32 = 2072;
/// OHOS `KEYCODE_CTRL_RIGHT`。
pub const KEYCODE_CTRL_RIGHT: i32 = 2073;
/// OHOS `KEYCODE_META_LEFT`。
pub const KEYCODE_META_LEFT: i32 = 2076;
/// OHOS `KEYCODE_META_RIGHT`。
pub const KEYCODE_META_RIGHT: i32 = 2077;
/// OHOS `KEYCODE_MOVE_HOME`(Home)。
pub const KEYCODE_MOVE_HOME: i32 = 2081;
/// OHOS `KEYCODE_MOVE_END`(End)。
pub const KEYCODE_MOVE_END: i32 = 2082;
/// OHOS `KEYCODE_INSERT`（对齐 `oh_key_code.h`）。
pub const KEYCODE_INSERT: i32 = 2083;
/// OHOS `KEYCODE_F1`（`F1..=F12` 为连续区间 `2090..=2101`）。
pub const KEYCODE_F1: i32 = 2090;
/// OHOS `KEYCODE_NUMPAD_ENTER`。
pub const KEYCODE_NUMPAD_ENTER: i32 = 2119;

/// OHOS KeyCode 完整映射结果（持有自有 `String`，无借用生命周期）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HarmonyKeyMapping {
    /// 导航/编辑语义键位；字母/数字/功能/标点/修饰/媒体键为 `None`。
    pub key: Option<NativeKey>,
    /// 非空归一化键名（如 `"a"`、`"0"`、`"F1"`、`"Enter"`、`"VolumeUp"`）。
    pub key_name: String,
}

/// 把 OHOS KeyCode 翻译为平台无关 `Option<NativeKey>`;未知键或纯字符/媒体键返回 `None`。
#[must_use]
pub fn map_harmonyos_key(key_code: i32) -> Option<NativeKey> {
    match key_code {
        KEYCODE_DPAD_UP => Some(NativeKey::ArrowUp),
        KEYCODE_DPAD_DOWN => Some(NativeKey::ArrowDown),
        KEYCODE_DPAD_LEFT => Some(NativeKey::ArrowLeft),
        KEYCODE_DPAD_RIGHT => Some(NativeKey::ArrowRight),
        KEYCODE_TAB => Some(NativeKey::Tab),
        KEYCODE_ENTER | KEYCODE_NUMPAD_ENTER => Some(NativeKey::Enter),
        KEYCODE_SPACE => Some(NativeKey::Space),
        KEYCODE_ESCAPE => Some(NativeKey::Escape),
        KEYCODE_DEL => Some(NativeKey::Backspace),
        KEYCODE_FORWARD_DEL => Some(NativeKey::Delete),
        KEYCODE_MOVE_HOME => Some(NativeKey::Home),
        KEYCODE_MOVE_END => Some(NativeKey::End),
        _ => None,
    }
}

/// 把 OHOS KeyCode 翻译为覆盖 ASCII/功能/导航/编辑/修饰/标点/媒体的 [`HarmonyKeyMapping`]。
/// 未知键码返回 `None`，严禁误映射为 `Escape`。
#[must_use]
pub fn map_harmonyos_key_full(key_code: i32) -> Option<HarmonyKeyMapping> {
    if let Ok(offset) = u8::try_from(key_code.saturating_sub(KEYCODE_A))
        && key_code >= KEYCODE_A
        && offset < 26
    {
        return Some(HarmonyKeyMapping {
            key: None,
            key_name: char::from(b'a' + offset).to_string(),
        });
    }
    if let Ok(offset) = u8::try_from(key_code.saturating_sub(KEYCODE_0))
        && key_code >= KEYCODE_0
        && offset < 10
    {
        return Some(HarmonyKeyMapping {
            key: None,
            key_name: char::from(b'0' + offset).to_string(),
        });
    }
    if let Ok(offset) = u8::try_from(key_code.saturating_sub(KEYCODE_F1))
        && key_code >= KEYCODE_F1
        && offset < 12
    {
        return Some(HarmonyKeyMapping {
            key: None,
            key_name: format!("F{}", offset + 1),
        });
    }
    let key_name = match key_code {
        KEYCODE_DPAD_UP => "ArrowUp",
        KEYCODE_DPAD_DOWN => "ArrowDown",
        KEYCODE_DPAD_LEFT => "ArrowLeft",
        KEYCODE_DPAD_RIGHT => "ArrowRight",
        KEYCODE_MOVE_HOME => "Home",
        KEYCODE_MOVE_END => "End",
        KEYCODE_PAGE_UP => "PageUp",
        KEYCODE_PAGE_DOWN => "PageDown",
        KEYCODE_TAB => "Tab",
        KEYCODE_SPACE => "Space",
        KEYCODE_ENTER | KEYCODE_NUMPAD_ENTER => "Enter",
        KEYCODE_ESCAPE => "Escape",
        KEYCODE_DEL => "Backspace",
        KEYCODE_FORWARD_DEL => "Delete",
        KEYCODE_INSERT => "Insert",
        KEYCODE_SHIFT_LEFT => "ShiftLeft",
        KEYCODE_SHIFT_RIGHT => "ShiftRight",
        KEYCODE_CTRL_LEFT => "ControlLeft",
        KEYCODE_CTRL_RIGHT => "ControlRight",
        KEYCODE_ALT_LEFT => "AltLeft",
        KEYCODE_ALT_RIGHT => "AltRight",
        KEYCODE_META_LEFT => "MetaLeft",
        KEYCODE_META_RIGHT => "MetaRight",
        KEYCODE_COMMA => ",",
        KEYCODE_PERIOD => ".",
        KEYCODE_GRAVE => "`",
        KEYCODE_MINUS => "-",
        KEYCODE_EQUALS => "=",
        KEYCODE_LEFT_BRACKET => "[",
        KEYCODE_RIGHT_BRACKET => "]",
        KEYCODE_BACKSLASH => "\\",
        KEYCODE_SEMICOLON => ";",
        KEYCODE_APOSTROPHE => "'",
        KEYCODE_SLASH => "/",
        KEYCODE_VOLUME_UP => "VolumeUp",
        KEYCODE_VOLUME_DOWN => "VolumeDown",
        KEYCODE_VOLUME_MUTE => "VolumeMute",
        KEYCODE_MEDIA_PLAY_PAUSE => "MediaPlayPause",
        KEYCODE_MEDIA_STOP => "MediaStop",
        KEYCODE_MEDIA_NEXT => "MediaTrackNext",
        KEYCODE_MEDIA_PREVIOUS => "MediaTrackPrevious",
        _ => return None,
    };
    Some(HarmonyKeyMapping {
        key: map_harmonyos_key(key_code),
        key_name: key_name.to_owned(),
    })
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
        assert_eq!(map_harmonyos_key_full(0), None);
        assert_eq!(map_harmonyos_key_full(9999), None);
        assert_eq!(map_harmonyos_key_full(-1), None);
    }

    #[test]
    fn ohos_keymap_covers_ascii_and_function_keys_with_names() {
        // A..Z (2017..=2042)
        for (offset, code) in (2017..=2042).enumerate() {
            let expected = char::from(b'a' + u8::try_from(offset).unwrap()).to_string();
            let mapped = map_harmonyos_key_full(code).expect("letter key must map");
            assert_eq!(mapped.key, None);
            assert_eq!(mapped.key_name, expected);
        }
        // 0..9 (2000..=2009)
        for (offset, code) in (2000..=2009).enumerate() {
            let expected = offset.to_string();
            let mapped = map_harmonyos_key_full(code).expect("digit key must map");
            assert_eq!(mapped.key, None);
            assert_eq!(mapped.key_name, expected);
        }
        // F1..F12 (2090..=2101)
        for (offset, code) in (2090..=2101).enumerate() {
            let expected = format!("F{}", offset + 1);
            let mapped = map_harmonyos_key_full(code).expect("function key must map");
            assert_eq!(mapped.key, None);
            assert_eq!(mapped.key_name, expected);
        }
        // Navigation, editing, modifiers, punctuation, and media keys.
        let required_codes = [
            KEYCODE_DPAD_UP,
            KEYCODE_DPAD_DOWN,
            KEYCODE_DPAD_LEFT,
            KEYCODE_DPAD_RIGHT,
            KEYCODE_MOVE_HOME,
            KEYCODE_MOVE_END,
            KEYCODE_PAGE_UP,
            KEYCODE_PAGE_DOWN,
            KEYCODE_DEL,
            KEYCODE_FORWARD_DEL,
            KEYCODE_INSERT,
            KEYCODE_TAB,
            KEYCODE_SPACE,
            KEYCODE_ENTER,
            KEYCODE_NUMPAD_ENTER,
            KEYCODE_ESCAPE,
            KEYCODE_SHIFT_LEFT,
            KEYCODE_SHIFT_RIGHT,
            KEYCODE_CTRL_LEFT,
            KEYCODE_CTRL_RIGHT,
            KEYCODE_ALT_LEFT,
            KEYCODE_ALT_RIGHT,
            KEYCODE_META_LEFT,
            KEYCODE_META_RIGHT,
            KEYCODE_COMMA,
            KEYCODE_PERIOD,
            KEYCODE_GRAVE,
            KEYCODE_MINUS,
            KEYCODE_EQUALS,
            KEYCODE_LEFT_BRACKET,
            KEYCODE_RIGHT_BRACKET,
            KEYCODE_BACKSLASH,
            KEYCODE_SEMICOLON,
            KEYCODE_APOSTROPHE,
            KEYCODE_SLASH,
            KEYCODE_VOLUME_UP,
            KEYCODE_VOLUME_DOWN,
            KEYCODE_VOLUME_MUTE,
            KEYCODE_MEDIA_PLAY_PAUSE,
            KEYCODE_MEDIA_STOP,
            KEYCODE_MEDIA_NEXT,
            KEYCODE_MEDIA_PREVIOUS,
        ];
        for code in required_codes {
            let mapped =
                map_harmonyos_key_full(code).unwrap_or_else(|| panic!("missing keycode {code}"));
            assert!(
                !mapped.key_name.is_empty(),
                "empty key_name for keycode {code}"
            );
        }
        assert_eq!(
            map_harmonyos_key_full(KEYCODE_NUMPAD_ENTER),
            Some(HarmonyKeyMapping {
                key: Some(NativeKey::Enter),
                key_name: "Enter".to_owned(),
            })
        );
        assert_eq!(
            map_harmonyos_key_full(KEYCODE_INSERT).unwrap().key_name,
            "Insert"
        );
        assert_eq!(
            map_harmonyos_key_full(KEYCODE_CTRL_LEFT).unwrap().key_name,
            "ControlLeft"
        );
    }
}
