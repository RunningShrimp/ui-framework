#![allow(dead_code)] // 仅 linux(gtk/gtk-ffi)目标调用;宿主侧由单元测试覆盖

//! GDK 键值 → `Option<NativeKey>` 映射(`SPEC-04-AC2`:未知键返回 `None`,严禁映射为 `Escape`)。
//!
//! 常量取 X11 keysym 标准值(`GDK_KEY_*` 与之同值,`gdkkeysyms.h`)。

use forma_kernel::{KeyModifiers, PointerButton};
use forma_runtime::AxAction;
use forma_runtime::WindowId;
use forma_runtime::native::{NativeEvent, NativeKey};

/// `GDK_SHIFT_MASK`。
pub const GDK_SHIFT_MASK: u32 = 1 << 0;
/// `GDK_CONTROL_MASK`。
pub const GDK_CONTROL_MASK: u32 = 1 << 2;
/// `GDK_MOD1_MASK`（Alt）。
pub const GDK_MOD1_MASK: u32 = 1 << 3;
/// `GDK_SUPER_MASK`（Meta / Super）。
pub const GDK_SUPER_MASK: u32 = 1 << 26;
/// `GDK_META_MASK`（Meta）。
pub const GDK_META_MASK: u32 = 1 << 28;

/// 将 GDK 修饰位掩码映射为跨端 [`KeyModifiers`]。
#[must_use]
pub const fn decode_gdk_modifiers(state: u32) -> KeyModifiers {
    let mut bits = KeyModifiers::NONE;
    if (state & GDK_SHIFT_MASK) != 0 {
        bits |= KeyModifiers::SHIFT;
    }
    if (state & GDK_CONTROL_MASK) != 0 {
        bits |= KeyModifiers::CTRL;
    }
    if (state & GDK_MOD1_MASK) != 0 {
        bits |= KeyModifiers::ALT;
    }
    if (state & (GDK_SUPER_MASK | GDK_META_MASK)) != 0 {
        bits |= KeyModifiers::META;
    }
    KeyModifiers::from_bits(bits)
}

/// 将 GDK 鼠标按钮编号映射为跨端 [`PointerButton`]。
#[must_use]
pub const fn map_linux_pointer_button(button: u32) -> PointerButton {
    match button {
        1 => PointerButton::Primary,
        2 => PointerButton::Middle,
        3 => PointerButton::Secondary,
        8 => PointerButton::Back,
        9 => PointerButton::Forward,
        _ => PointerButton::Primary,
    }
}

/// 将 AT-SPI2 `org.a11y.atspi.Action::DoAction` 索引映射为 [`AxAction`]。
#[must_use]
pub const fn map_atspi_action(action_index: i32) -> Option<AxAction> {
    match action_index {
        0 => Some(AxAction::Press),
        1 => Some(AxAction::Focus),
        _ => None,
    }
}

/// 将 GDK `keyval` 与修饰位掩码映射为 `(key_name, KeyModifiers)`（覆盖 `Ctrl+K` / `Meta+Shift+P` / `Alt+ArrowLeft`）。
#[must_use]
pub fn translate_linux_shortcut(keyval: u32, state: u32) -> Option<(String, KeyModifiers)> {
    let modifiers = decode_gdk_modifiers(state);
    let name = match keyval {
        GDK_KEY_TAB => "Tab".to_owned(),
        GDK_KEY_RETURN => "Enter".to_owned(),
        GDK_KEY_SPACE => "Space".to_owned(),
        GDK_KEY_ESCAPE => "Escape".to_owned(),
        GDK_KEY_LEFT => "ArrowLeft".to_owned(),
        GDK_KEY_UP => "ArrowUp".to_owned(),
        GDK_KEY_RIGHT => "ArrowRight".to_owned(),
        GDK_KEY_DOWN => "ArrowDown".to_owned(),
        GDK_KEY_BACKSPACE => "Backspace".to_owned(),
        GDK_KEY_DELETE => "Delete".to_owned(),
        GDK_KEY_HOME => "Home".to_owned(),
        GDK_KEY_END => "End".to_owned(),
        0x21..=0x7E => (keyval as u8 as char).to_ascii_lowercase().to_string(),
        _ => return None,
    };
    Some((name, modifiers))
}

/// GTK4 事件控制器采集的原始跨线程无依赖事件(纯数据,全平台可测)。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RawLinuxEvent {
    /// GDK 键盘按下事件(`keyval` + `shift`)。
    KeyPressed {
        /// GDK keysym 键值。
        keyval: u32,
        /// 是否按下 Shift。
        shift: bool,
    },
    /// 指针主键按下(逻辑坐标)。
    PointerPressed {
        /// X 坐标。
        x: f64,
        /// Y 坐标。
        y: f64,
    },
    /// 指针主键抬起(逻辑坐标)。
    PointerReleased {
        /// X 坐标。
        x: f64,
        /// Y 坐标。
        y: f64,
    },
    /// 指针移动/悬停(逻辑坐标)。
    PointerMoved {
        /// X 坐标。
        x: f64,
        /// Y 坐标。
        y: f64,
    },
    /// 滚轮/触控板滚动增量。
    Scroll {
        /// 水平增量。
        dx: f64,
        /// 垂直增量。
        dy: f64,
    },
}

/// 将 [`RawLinuxEvent`] 翻译为平台无关 [`NativeEvent`],同步更新最近指针坐标。
///
/// 未知按键返回 `None`,绝不误映射为 `Escape`。
#[must_use]
pub fn translate_raw_event(
    id: WindowId,
    raw: RawLinuxEvent,
    last_pointer: &mut (f32, f32),
) -> Option<NativeEvent> {
    match raw {
        RawLinuxEvent::KeyPressed { keyval, shift } => {
            map_linux_key(keyval).map(|key| NativeEvent::KeyPressed { id, key, shift })
        }
        RawLinuxEvent::PointerPressed { x, y } => {
            let (px, py) = (x as f32, y as f32);
            *last_pointer = (px, py);
            Some(NativeEvent::PointerPressed { id, x: px, y: py })
        }
        RawLinuxEvent::PointerReleased { x, y } => {
            let (px, py) = (x as f32, y as f32);
            *last_pointer = (px, py);
            Some(NativeEvent::PointerReleased { id, x: px, y: py })
        }
        RawLinuxEvent::PointerMoved { x, y } => {
            let (px, py) = (x as f32, y as f32);
            *last_pointer = (px, py);
            Some(NativeEvent::PointerMoved { id, x: px, y: py })
        }
        RawLinuxEvent::Scroll { dx, dy } => {
            if dx != 0.0 {
                Some(NativeEvent::Scroll {
                    id,
                    x: last_pointer.0,
                    y: last_pointer.1,
                    delta: forma_kernel::ScrollDelta {
                        dx: dx as f32,
                        dy: dy as f32,
                        phase: forma_kernel::ScrollPhase::Update,
                    },
                    modifiers: forma_kernel::Modifiers::NONE,
                })
            } else {
                Some(NativeEvent::Wheel {
                    id,
                    x: last_pointer.0,
                    y: last_pointer.1,
                    delta_y: dy as f32,
                })
            }
        }
    }
}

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
/// `GDK_KEY_BackSpace`(XK_BackSpace)。
pub const GDK_KEY_BACKSPACE: u32 = 0xff08;
/// `GDK_KEY_Delete`(XK_Delete)。
pub const GDK_KEY_DELETE: u32 = 0xffff;
/// `GDK_KEY_Home`(XK_Home)。
pub const GDK_KEY_HOME: u32 = 0xff50;
/// `GDK_KEY_End`(XK_End)。
pub const GDK_KEY_END: u32 = 0xff57;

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
        GDK_KEY_BACKSPACE => Some(NativeKey::Backspace),
        GDK_KEY_DELETE => Some(NativeKey::Delete),
        GDK_KEY_HOME => Some(NativeKey::Home),
        GDK_KEY_END => Some(NativeKey::End),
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
        assert_eq!(map_linux_key(GDK_KEY_BACKSPACE), Some(NativeKey::Backspace));
        assert_eq!(map_linux_key(GDK_KEY_DELETE), Some(NativeKey::Delete));
        assert_eq!(map_linux_key(GDK_KEY_HOME), Some(NativeKey::Home));
        assert_eq!(map_linux_key(GDK_KEY_END), Some(NativeKey::End));
    }

    #[test]
    fn unknown_key_maps_to_none_not_escape() {
        assert_eq!(map_linux_key(0), None);
        assert_eq!(map_linux_key(0x_ffff_ffff), None);
        assert_eq!(map_linux_key(0x0041), None);
    }

    #[test]
    fn translate_raw_event_handles_keys_pointer_and_scroll_with_last_pointer() {
        let id = WindowId(7);
        let mut last = (0.0, 0.0);
        assert_eq!(
            translate_raw_event(
                id,
                RawLinuxEvent::KeyPressed {
                    keyval: 0x0041,
                    shift: false,
                },
                &mut last,
            ),
            None
        );
        assert_eq!(
            translate_raw_event(
                id,
                RawLinuxEvent::KeyPressed {
                    keyval: GDK_KEY_TAB,
                    shift: true,
                },
                &mut last,
            ),
            Some(NativeEvent::KeyPressed {
                id,
                key: NativeKey::Tab,
                shift: true,
            })
        );
        assert_eq!(
            translate_raw_event(
                id,
                RawLinuxEvent::PointerMoved { x: 120.5, y: 48.0 },
                &mut last,
            ),
            Some(NativeEvent::PointerMoved {
                id,
                x: 120.5,
                y: 48.0,
            })
        );
        assert_eq!(
            translate_raw_event(
                id,
                RawLinuxEvent::PointerPressed { x: 122.0, y: 50.0 },
                &mut last,
            ),
            Some(NativeEvent::PointerPressed {
                id,
                x: 122.0,
                y: 50.0,
            })
        );
        assert_eq!(
            translate_raw_event(id, RawLinuxEvent::Scroll { dx: 0.0, dy: -3.0 }, &mut last),
            Some(NativeEvent::Wheel {
                id,
                x: 122.0,
                y: 50.0,
                delta_y: -3.0,
            })
        );
        assert_eq!(
            translate_raw_event(id, RawLinuxEvent::Scroll { dx: -12.5, dy: 4.0 }, &mut last),
            Some(NativeEvent::Scroll {
                id,
                x: 122.0,
                y: 50.0,
                delta: forma_kernel::ScrollDelta {
                    dx: -12.5,
                    dy: 4.0,
                    phase: forma_kernel::ScrollPhase::Update,
                },
                modifiers: forma_kernel::Modifiers::NONE,
            })
        );
        assert_eq!(
            translate_raw_event(
                id,
                RawLinuxEvent::PointerReleased { x: 125.0, y: 52.0 },
                &mut last,
            ),
            Some(NativeEvent::PointerReleased {
                id,
                x: 125.0,
                y: 52.0,
            })
        );
    }

    #[test]
    fn keymap_roundtrips_ctrl_meta_alt_and_right_click() {
        assert_eq!(
            translate_linux_shortcut(u32::from(b'k'), GDK_CONTROL_MASK),
            Some(("k".to_owned(), KeyModifiers::from_bits(KeyModifiers::CTRL)))
        );
        assert_eq!(
            translate_linux_shortcut(u32::from(b'P'), GDK_SUPER_MASK | GDK_SHIFT_MASK),
            Some((
                "p".to_owned(),
                KeyModifiers::from_bits(KeyModifiers::META | KeyModifiers::SHIFT)
            ))
        );
        assert_eq!(
            translate_linux_shortcut(GDK_KEY_LEFT, GDK_MOD1_MASK),
            Some((
                "ArrowLeft".to_owned(),
                KeyModifiers::from_bits(KeyModifiers::ALT)
            ))
        );
        assert_eq!(map_linux_pointer_button(3), PointerButton::Secondary);
        assert_eq!(map_linux_pointer_button(1), PointerButton::Primary);
        assert_eq!(map_atspi_action(0), Some(AxAction::Press));
        assert_eq!(map_atspi_action(1), Some(AxAction::Focus));
        assert_eq!(map_atspi_action(99), None);
    }
}
