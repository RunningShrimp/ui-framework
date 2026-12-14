#![allow(dead_code)] // 仅 ohos 目标调用;宿主侧由单元测试覆盖

//! OHOS KeyCode → [`NativeKey`] 映射。
//!
//! 常量值来自 OpenHarmony 官方 KeyCode 表(KEYCODE_* 命名;来源与核对记录见
//! PHASE-5-SHELL-M7.7-E3-THREE-SHELLS §3)。与 ffi.rs 解耦:纯映射可在任意宿主测试。
//!
//! 未覆盖键码统一落到 [`NativeKey::Escape`](与 android crate 同策略,保持确定性)。

use forma_shell_native::NativeKey;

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

/// 把 OHOS KeyCode 翻译为平台无关 [`NativeKey`]。
#[must_use]
pub fn map_harmonyos_key(key_code: i32) -> NativeKey {
    match key_code {
        KEYCODE_DPAD_UP => NativeKey::ArrowUp,
        KEYCODE_DPAD_DOWN => NativeKey::ArrowDown,
        KEYCODE_DPAD_LEFT => NativeKey::ArrowLeft,
        KEYCODE_DPAD_RIGHT => NativeKey::ArrowRight,
        KEYCODE_TAB => NativeKey::Tab,
        KEYCODE_ENTER => NativeKey::Enter,
        KEYCODE_SPACE => NativeKey::Space,
        KEYCODE_ESCAPE => NativeKey::Escape,
        _ => NativeKey::Escape,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn dpad_codes_map_to_arrow_variants() {
        assert!(matches!(
            map_harmonyos_key(KEYCODE_DPAD_UP),
            NativeKey::ArrowUp
        ));
        assert!(matches!(
            map_harmonyos_key(KEYCODE_DPAD_DOWN),
            NativeKey::ArrowDown
        ));
        assert!(matches!(
            map_harmonyos_key(KEYCODE_DPAD_LEFT),
            NativeKey::ArrowLeft
        ));
        assert!(matches!(
            map_harmonyos_key(KEYCODE_DPAD_RIGHT),
            NativeKey::ArrowRight
        ));
    }

    #[test]
    fn editing_codes_map_to_tab_enter_space_escape() {
        assert!(matches!(map_harmonyos_key(KEYCODE_TAB), NativeKey::Tab));
        assert!(matches!(map_harmonyos_key(KEYCODE_ENTER), NativeKey::Enter));
        assert!(matches!(map_harmonyos_key(KEYCODE_SPACE), NativeKey::Space));
        assert!(matches!(
            map_harmonyos_key(KEYCODE_ESCAPE),
            NativeKey::Escape
        ));
    }

    #[test]
    fn unknown_code_falls_back_to_escape_deterministically() {
        assert!(matches!(map_harmonyos_key(0), NativeKey::Escape));
        assert!(matches!(map_harmonyos_key(9999), NativeKey::Escape));
    }
}
