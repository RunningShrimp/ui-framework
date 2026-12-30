//! X11 core keyboard/pointer decoding and lightweight `XIM` preedit bridge.
//!
//! Translates raw X11 wire modifier bits (`Mod4Mask = 1 << 6`) explicitly into
//! [`KeyModifiers`] rather than passing them to `keymap::decode_gdk_modifiers`
//! (whose `GDK_SUPER_MASK` is `1 << 26`).

use forma_kernel::{KeyModifiers, PointerButton};
use forma_runtime::ImeCursorRect;
use forma_runtime::native::NativeKey;

use crate::ImeBridgeState;
use crate::linux::keymap::{map_linux_key, map_linux_pointer_button};

pub(crate) const X11_SHIFT_MASK: u16 = 1 << 0;
pub(crate) const X11_CONTROL_MASK: u16 = 1 << 2;
pub(crate) const X11_MOD1_MASK: u16 = 1 << 3;
pub(crate) const X11_MOD4_MASK: u16 = 1 << 6;

const SCROLL_STEP_PX: f32 = 32.0;

/// Full-precision key decode (preserves modifiers and printable UTF-8 text).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DecodedX11Key {
    pub(crate) key: Option<NativeKey>,
    pub(crate) modifiers: KeyModifiers,
    pub(crate) text: Option<String>,
}

/// Full-precision pointer button/wheel decode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DecodedX11Button {
    pub(crate) button: Option<PointerButton>,
    pub(crate) scroll_delta_x: Option<f32>,
    pub(crate) scroll_delta_y: Option<f32>,
    pub(crate) ignore_release: bool,
}

/// Translates raw X11 core wire modifier mask into [`KeyModifiers`].
#[must_use]
pub(crate) const fn decode_x11_modifiers(state: u16) -> KeyModifiers {
    let mut bits = KeyModifiers::NONE;
    if (state & X11_SHIFT_MASK) != 0 {
        bits |= KeyModifiers::SHIFT;
    }
    if (state & X11_CONTROL_MASK) != 0 {
        bits |= KeyModifiers::CTRL;
    }
    if (state & X11_MOD1_MASK) != 0 {
        bits |= KeyModifiers::ALT;
    }
    if (state & X11_MOD4_MASK) != 0 {
        bits |= KeyModifiers::META;
    }
    KeyModifiers::from_bits(bits)
}

/// Decodes an X11 keysym + modifier mask into navigation key, modifiers, and optional UTF-8 text.
#[must_use]
pub(crate) fn decode_x11_key(keysym: u32, state: u16) -> DecodedX11Key {
    let modifiers = decode_x11_modifiers(state);
    let key = map_linux_key(keysym);
    let text = keysym_to_utf8(keysym, (state & X11_SHIFT_MASK) != 0);
    DecodedX11Key {
        key,
        modifiers,
        text,
    }
}

fn keysym_to_utf8(keysym: u32, shift: bool) -> Option<String> {
    if (0x20..=0x7E).contains(&keysym) {
        let mut ch = char::from_u32(keysym)?;
        if shift && ch.is_ascii_lowercase() {
            ch = ch.to_ascii_uppercase();
        }
        return Some(ch.to_string());
    }
    if (0x0100_0000..=0x0110_FFFF).contains(&keysym) {
        let scalar = keysym - 0x0100_0000;
        return char::from_u32(scalar).map(|c| c.to_string());
    }
    None
}

/// Decodes X11 button codes (`1..=3, 8, 9` pointer; `4..=7` wheel scroll).
#[must_use]
pub(crate) fn decode_x11_button(detail: u8) -> DecodedX11Button {
    match detail {
        4 => DecodedX11Button {
            button: None,
            scroll_delta_x: None,
            scroll_delta_y: Some(-SCROLL_STEP_PX),
            ignore_release: true,
        },
        5 => DecodedX11Button {
            button: None,
            scroll_delta_x: None,
            scroll_delta_y: Some(SCROLL_STEP_PX),
            ignore_release: true,
        },
        6 => DecodedX11Button {
            button: None,
            scroll_delta_x: Some(-SCROLL_STEP_PX),
            scroll_delta_y: None,
            ignore_release: true,
        },
        7 => DecodedX11Button {
            button: None,
            scroll_delta_x: Some(SCROLL_STEP_PX),
            scroll_delta_y: None,
            ignore_release: true,
        },
        1..=3 | 8 | 9 => DecodedX11Button {
            button: Some(map_linux_pointer_button(u32::from(detail))),
            scroll_delta_x: None,
            scroll_delta_y: None,
            ignore_release: false,
        },
        _ => DecodedX11Button {
            button: None,
            scroll_delta_x: None,
            scroll_delta_y: None,
            ignore_release: false,
        },
    }
}

/// Pure-Rust XIM state wrapper tracking caret rectangle over [`ImeBridgeState`].
#[derive(Clone, Debug, Default)]
pub(crate) struct XimState {
    bridge: ImeBridgeState,
}

impl XimState {
    pub(crate) const fn new() -> Self {
        Self {
            bridge: ImeBridgeState::new(),
        }
    }

    pub(crate) fn update_caret_rect(&mut self, rect: ImeCursorRect) {
        self.bridge.set_cursor_rect(rect);
    }
}
