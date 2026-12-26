#![allow(dead_code)] // 仅 linux(gtk/gtk-ffi)目标调用;宿主侧由单元测试覆盖

//! GDK 键值 → `Option<NativeKey>` 映射(`SPEC-04-AC2`:未知键返回 `None`,严禁映射为 `Escape`)。
//!
//! 常量取 X11 keysym 标准值(`GDK_KEY_*` 与之同值,`gdkkeysyms.h`)。

use forma_runtime::native::NativeKey;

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

/// 把 GDK 键值翻译为平台无关 `Option<NativeKey>`;未知按键返回 `None`。
#[must_use]
pub fn map_linux_key(keyval: u32) -> Option<NativeKey> {
    match keyval {
        GDK_KEY_LEFT => Some(NativeKey::ArrowLeft),
        GDK_KEY_UP => Some(NativeKey::ArrowUp),
        GDK_KEY_RIGHT => Some(NativeKey::ArrowRight),
        GDK_KEY_DOWN => Some(NativeKey::ArrowDown),
        GDK_KEY_TAB => Some(NativeKey::Tab),
        GDK_KEY_RETURN => Some(NativeKey::Enter),
        GDK_KEY_SPACE => Some(NativeKey::Space),
        GDK_KEY_ESCAPE => Some(NativeKey::Escape),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn arrow_keysyms_map_to_arrow_variants() {
        assert_eq!(map_linux_key(GDK_KEY_UP), Some(NativeKey::ArrowUp));
        assert_eq!(map_linux_key(GDK_KEY_DOWN), Some(NativeKey::ArrowDown));
        assert_eq!(map_linux_key(GDK_KEY_LEFT), Some(NativeKey::ArrowLeft));
        assert_eq!(map_linux_key(GDK_KEY_RIGHT), Some(NativeKey::ArrowRight));
    }

    #[test]
    fn editing_keysyms_map_to_tab_enter_space_escape() {
        assert_eq!(map_linux_key(GDK_KEY_TAB), Some(NativeKey::Tab));
        assert_eq!(map_linux_key(GDK_KEY_RETURN), Some(NativeKey::Enter));
        assert_eq!(map_linux_key(GDK_KEY_SPACE), Some(NativeKey::Space));
        assert_eq!(map_linux_key(GDK_KEY_ESCAPE), Some(NativeKey::Escape));
    }

    #[test]
    fn unknown_key_maps_to_none_not_escape() {
        assert_eq!(map_linux_key(0), None);
        assert_eq!(map_linux_key(0x_ffff_ffff), None);
        assert_eq!(map_linux_key(0x0041), None);
    }
}
