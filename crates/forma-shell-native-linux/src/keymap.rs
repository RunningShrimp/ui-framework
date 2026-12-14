#![allow(dead_code)] // 仅 linux(gtk-ffi)目标调用;宿主侧由单元测试覆盖

//! GDK 键值 → [`NativeKey`] 映射。
//!
//! 常量取 X11 keysym 标准值(GDK_KEY_* 与之同值,gdkkeysyms.h):
//! Tab=0xff09/Return=0xff0d/Space=0x20/Escape=0xff1b/Left=0xff51/Up=0xff52/
//! Right=0xff53/Down=0xff54。与 ffi 解耦:纯映射可在任意宿主测试。
//!
//! 未覆盖键值统一落到 [`NativeKey::Escape`](与 android/ios/harmonyos 同策略)。

use forma_shell_native::NativeKey;

/// `GDK_KEY_Tab`(XK_Tab)。
pub const GDK_KEY_TAB: u32 = 0xff09;
/// `GDK_KEY_Return`(XK_Return)。
pub const GDK_KEY_RETURN: u32 = 0xff0d;
/// `GDK_KEY_space`(XK_space)。
pub const GDK_KEY_SPACE: u32 = 0x20;
/// `GDK_KEY_Escape`(XK_Escape)。
pub const GDK_KEY_ESCAPE: u32 = 0xff1b;
/// `GDK_KEY_Left`(XK_Left)。
pub const GDK_KEY_LEFT: u32 = 0xff51;
/// `GDK_KEY_Up`(XK_Up)。
pub const GDK_KEY_UP: u32 = 0xff52;
/// `GDK_KEY_Right`(XK_Right)。
pub const GDK_KEY_RIGHT: u32 = 0xff53;
/// `GDK_KEY_Down`(XK_Down)。
pub const GDK_KEY_DOWN: u32 = 0xff54;

/// 把 GDK 键值翻译为平台无关 [`NativeKey`]。
#[must_use]
pub fn map_linux_key(keyval: u32) -> NativeKey {
    match keyval {
        GDK_KEY_LEFT => NativeKey::ArrowLeft,
        GDK_KEY_UP => NativeKey::ArrowUp,
        GDK_KEY_RIGHT => NativeKey::ArrowRight,
        GDK_KEY_DOWN => NativeKey::ArrowDown,
        GDK_KEY_TAB => NativeKey::Tab,
        GDK_KEY_RETURN => NativeKey::Enter,
        GDK_KEY_SPACE => NativeKey::Space,
        GDK_KEY_ESCAPE => NativeKey::Escape,
        _ => NativeKey::Escape,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn arrow_keysyms_map_to_arrow_variants() {
        assert!(matches!(map_linux_key(GDK_KEY_UP), NativeKey::ArrowUp));
        assert!(matches!(map_linux_key(GDK_KEY_DOWN), NativeKey::ArrowDown));
        assert!(matches!(map_linux_key(GDK_KEY_LEFT), NativeKey::ArrowLeft));
        assert!(matches!(
            map_linux_key(GDK_KEY_RIGHT),
            NativeKey::ArrowRight
        ));
    }

    #[test]
    fn editing_keysyms_map_to_tab_enter_space_escape() {
        assert!(matches!(map_linux_key(GDK_KEY_TAB), NativeKey::Tab));
        assert!(matches!(map_linux_key(GDK_KEY_RETURN), NativeKey::Enter));
        assert!(matches!(map_linux_key(GDK_KEY_SPACE), NativeKey::Space));
        assert!(matches!(map_linux_key(GDK_KEY_ESCAPE), NativeKey::Escape));
    }

    #[test]
    fn unknown_keysym_falls_back_to_escape_deterministically() {
        assert!(matches!(map_linux_key(0), NativeKey::Escape));
        assert!(matches!(map_linux_key(0x_ffff_ffff), NativeKey::Escape));
    }
}
