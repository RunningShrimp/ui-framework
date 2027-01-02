//! X11 core keyboard/pointer decoding and lightweight `XIM` preedit bridge.
//!
//! Translates raw X11 wire modifier bits (`Mod4Mask = 1 << 6`) explicitly into
//! [`KeyModifiers`] rather than passing them to `keymap::decode_gdk_modifiers`
//! (whose `GDK_SUPER_MASK` is `1 << 26`).

use std::collections::{BTreeMap, BTreeSet};

use forma_kernel::{EventType, KeyModifiers, PointerButton};
use forma_runtime::ImeCursorRect;
use forma_runtime::native::NativeKey;

use super::wire::{EV_GENERIC_EVENT, XiDeviceCaps, decode_fp1616, decode_fp3232};
use crate::ImeBridgeState;
use crate::linux::keymap::{map_linux_key, map_linux_pointer_button};

pub(crate) const X11_SHIFT_MASK: u16 = 1 << 0;
pub(crate) const X11_CONTROL_MASK: u16 = 1 << 2;
pub(crate) const X11_MOD1_MASK: u16 = 1 << 3;
pub(crate) const X11_MOD4_MASK: u16 = 1 << 6;

const SCROLL_STEP_PX: f32 = 32.0;
const MAX_SMOOTH_SCROLL_DELTA_PX: f64 = 1024.0;
const MAX_ACTIVE_TOUCHES: usize = 32;

pub(crate) const XI_EV_DEVICE_CHANGED: u16 = 1;
pub(crate) const XI_EV_MOTION: u16 = 6;
pub(crate) const XI_EV_TOUCH_BEGIN: u16 = 18;
pub(crate) const XI_EV_TOUCH_UPDATE: u16 = 19;
pub(crate) const XI_EV_TOUCH_END: u16 = 20;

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

/// Decoded keysym + UTF-8 text tuple returned by `Xutf8LookupString`.
pub(crate) type XimLookupResult = Option<(Option<u32>, Option<String>)>;

const MAX_PREEDIT_BYTES: usize = 4096;

/// Raw preedit callback event queued by `XIMPreeditCallbacks`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(any(all(target_os = "linux", not(target_env = "ohos")), test)),
    allow(dead_code)
)]
pub(crate) enum XimPreeditEvent {
    Started,
    Draw {
        chg_first: i32,
        chg_length: i32,
        text: Option<String>,
        caret: i32,
    },
    Caret {
        position: i32,
    },
    Done,
}

/// Normalized preedit lifecycle event emitted to `X11Surface`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum XimPreeditUpdate {
    Started,
    Updated(String),
    Done,
}

/// Pure-Rust bounded XIM preedit text/caret state accumulator.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct XimPreeditBuffer {
    text: String,
    caret: usize,
    active: bool,
}

impl XimPreeditBuffer {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) const fn caret(&self) -> usize {
        self.caret
    }

    pub(crate) fn apply(&mut self, event: XimPreeditEvent) -> Option<String> {
        match event {
            XimPreeditEvent::Started => {
                self.active = true;
                self.text.clear();
                self.caret = 0;
                Some(String::new())
            }
            XimPreeditEvent::Draw {
                chg_first,
                chg_length,
                text,
                caret,
            } => {
                let char_count = self.text.chars().count();
                let start_ch = usize::try_from(chg_first).unwrap_or(0).min(char_count);
                let len_ch = usize::try_from(chg_length)
                    .unwrap_or(0)
                    .min(char_count.saturating_sub(start_ch));
                let start_byte = char_to_byte_idx(&self.text, start_ch);
                let end_byte = char_to_byte_idx(&self.text, start_ch + len_ch);
                let replacement = text.as_deref().unwrap_or("");
                let removed = end_byte.saturating_sub(start_byte);
                let projected = self
                    .text
                    .len()
                    .saturating_sub(removed)
                    .saturating_add(replacement.len());
                if projected <= MAX_PREEDIT_BYTES {
                    self.text.replace_range(start_byte..end_byte, replacement);
                }
                let new_char_count = self.text.chars().count();
                self.caret = usize::try_from(caret).unwrap_or(0).min(new_char_count);
                self.active = true;
                Some(self.text.clone())
            }
            XimPreeditEvent::Caret { position } => {
                let new_char_count = self.text.chars().count();
                self.caret = usize::try_from(position).unwrap_or(0).min(new_char_count);
                Some(self.text.clone())
            }
            XimPreeditEvent::Done => {
                self.active = false;
                self.text.clear();
                self.caret = 0;
                None
            }
        }
    }
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    if char_idx == 0 {
        return 0;
    }
    s.char_indices()
        .nth(char_idx)
        .map_or(s.len(), |(byte_idx, _)| byte_idx)
}

/// Injectable Xlib XIM backend table (opaque `u64` registry tokens; zero raw pointers).
/// Maps to `setlocale(LC_CTYPE, "")` / `XOpenDisplay` / `XOpenIM` / `XCreateIC` / `XDestroyIC` /
/// `XSetICFocus` / `XUnsetICFocus` / `XSetICValues` / `XFilterEvent` / `Xutf8LookupString` /
/// `XIMPreeditCallbacks` / `XCloseIM` / `XCloseDisplay` inside `x11/ffi.rs`.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(
    not(any(all(target_os = "linux", not(target_env = "ohos")), test)),
    allow(dead_code)
)]
pub(crate) struct XimFfi {
    pub(crate) open_im: fn(display: Option<&str>) -> u64,
    pub(crate) close_im: fn(handle: u64),
    pub(crate) create_ic: fn(handle: u64, window_xid: u32) -> bool,
    pub(crate) destroy_ic: fn(handle: u64, window_xid: u32),
    pub(crate) set_ic_focus: fn(handle: u64, window_xid: u32),
    pub(crate) unset_ic_focus: fn(handle: u64, window_xid: u32),
    pub(crate) set_ic_spot: fn(handle: u64, window_xid: u32, x: i16, y: i16) -> bool,
    pub(crate) filter_event:
        fn(handle: u64, window_xid: u32, root_xid: u32, pkt: &[u8; 32]) -> bool,
    pub(crate) lookup_utf8:
        fn(handle: u64, window_xid: u32, root_xid: u32, pkt: &[u8; 32]) -> XimLookupResult,
    pub(crate) drain_preedit: fn(handle: u64, window_xid: u32) -> Vec<XimPreeditEvent>,
}

/// Returns whether `display` should attempt native `XOpenIM` (skips mock Unix socket paths).
#[must_use]
pub(crate) fn should_try_native_xim(display: Option<&str>) -> bool {
    match display {
        None => true,
        Some(raw) => {
            let trimmed = raw.trim_start();
            trimmed.starts_with(':') || trimmed.starts_with("unix:")
        }
    }
}

/// XIM state wrapper combining optional native `XOpenIM`/`XCreateIC` with [`ImeBridgeState`].
#[derive(Debug, Default)]
pub(crate) struct XimState {
    bridge: ImeBridgeState,
    ffi: Option<XimFfi>,
    handle: u64,
    active_ics: BTreeSet<u32>,
    preedit_buffers: BTreeMap<u32, XimPreeditBuffer>,
    focused_xid: Option<u32>,
}

impl XimState {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) const fn new() -> Self {
        Self {
            bridge: ImeBridgeState::new(),
            ffi: None,
            handle: 0,
            active_ics: BTreeSet::new(),
            preedit_buffers: BTreeMap::new(),
            focused_xid: None,
        }
    }

    pub(crate) fn open(display: Option<&str>) -> Self {
        if !should_try_native_xim(display) {
            return Self::new();
        }
        #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
        {
            Self::with_ffi(super::ffi::xim_ffi(), display)
        }
        #[cfg(not(all(target_os = "linux", not(target_env = "ohos"))))]
        {
            Self::new()
        }
    }

    #[cfg_attr(
        not(any(all(target_os = "linux", not(target_env = "ohos")), test)),
        allow(dead_code)
    )]
    pub(crate) fn with_ffi(ffi: XimFfi, display: Option<&str>) -> Self {
        let handle = (ffi.open_im)(display);
        Self {
            bridge: ImeBridgeState::new(),
            ffi: (handle != 0).then_some(ffi),
            handle,
            active_ics: BTreeSet::new(),
            preedit_buffers: BTreeMap::new(),
            focused_xid: None,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) const fn is_native_active(&self) -> bool {
        self.handle != 0 && self.ffi.is_some()
    }

    pub(crate) fn has_ic(&self, wid: u32) -> bool {
        self.handle != 0 && self.active_ics.contains(&wid)
    }

    pub(crate) fn create_ic(&mut self, wid: u32) -> bool {
        let Some(ffi) = self.ffi else {
            return false;
        };
        if self.handle == 0 {
            return false;
        }
        if (ffi.create_ic)(self.handle, wid) {
            self.active_ics.insert(wid);
            true
        } else {
            false
        }
    }

    pub(crate) fn destroy_ic(&mut self, wid: u32) {
        if self.focused_xid == Some(wid) {
            self.set_focus(wid, false);
        }
        self.preedit_buffers.remove(&wid);
        if self.active_ics.remove(&wid)
            && self.handle != 0
            && let Some(ffi) = self.ffi
        {
            (ffi.destroy_ic)(self.handle, wid);
        }
    }

    pub(crate) fn set_focus(&mut self, wid: u32, focused: bool) {
        if !self.has_ic(wid) {
            return;
        }
        let Some(ffi) = self.ffi else {
            return;
        };
        if focused {
            self.focused_xid = Some(wid);
            (ffi.set_ic_focus)(self.handle, wid);
        } else {
            if self.focused_xid == Some(wid) {
                self.focused_xid = None;
            }
            (ffi.unset_ic_focus)(self.handle, wid);
        }
    }

    pub(crate) fn update_caret_rect(&mut self, rect: ImeCursorRect) {
        self.bridge.set_cursor_rect(rect);
        let Some(wid) = self.focused_xid else {
            return;
        };
        if !self.has_ic(wid) {
            return;
        }
        let Some(ffi) = self.ffi else {
            return;
        };
        let x = if rect.x.is_finite() {
            rect.x
                .round()
                .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
        } else {
            0
        };
        let baseline_y = rect.y + rect.height;
        let y = if baseline_y.is_finite() {
            baseline_y
                .round()
                .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
        } else {
            0
        };
        let _ = (ffi.set_ic_spot)(self.handle, wid, x, y);
    }

    pub(crate) fn filter_key_event(&self, wid: u32, root_xid: u32, pkt: &[u8; 32]) -> bool {
        if !self.has_ic(wid) {
            return false;
        }
        let Some(ffi) = self.ffi else {
            return false;
        };
        (ffi.filter_event)(self.handle, wid, root_xid, pkt)
    }

    pub(crate) fn lookup_utf8(
        &self,
        wid: u32,
        root_xid: u32,
        pkt: &[u8; 32],
    ) -> Option<(Option<u32>, Option<String>)> {
        if !self.has_ic(wid) {
            return None;
        }
        let ffi = self.ffi?;
        (ffi.lookup_utf8)(self.handle, wid, root_xid, pkt)
    }

    pub(crate) fn drain_preedit_events(&mut self, wid: u32) -> Vec<(u32, XimPreeditUpdate)> {
        if !self.has_ic(wid) {
            return Vec::new();
        }
        let Some(ffi) = self.ffi else {
            return Vec::new();
        };
        let raw = (ffi.drain_preedit)(self.handle, wid);
        if raw.is_empty() {
            return Vec::new();
        }
        let buf = self.preedit_buffers.entry(wid).or_default();
        let mut out = Vec::with_capacity(raw.len());
        for ev in raw {
            match ev {
                XimPreeditEvent::Started => {
                    let _ = buf.apply(XimPreeditEvent::Started);
                    out.push((wid, XimPreeditUpdate::Started));
                }
                XimPreeditEvent::Done => {
                    let _ = buf.apply(XimPreeditEvent::Done);
                    out.push((wid, XimPreeditUpdate::Done));
                }
                other => {
                    if let Some(text) = buf.apply(other) {
                        out.push((wid, XimPreeditUpdate::Updated(text)));
                    }
                }
            }
        }
        out
    }

    pub(crate) fn drain_all_preedit_events(&mut self) -> Vec<(u32, XimPreeditUpdate)> {
        if self.handle == 0 || self.ffi.is_none() || self.active_ics.is_empty() {
            return Vec::new();
        }
        let wids: Vec<u32> = self.active_ics.iter().copied().collect();
        let mut out = Vec::new();
        for wid in wids {
            out.extend(self.drain_preedit_events(wid));
        }
        out
    }
}

impl Drop for XimState {
    fn drop(&mut self) {
        let ics: Vec<u32> = std::mem::take(&mut self.active_ics).into_iter().collect();
        self.preedit_buffers.clear();
        self.focused_xid = None;
        if let Some(ffi) = self.ffi.take() {
            let handle = self.handle;
            self.handle = 0;
            if handle != 0 {
                for wid in ics {
                    (ffi.destroy_ic)(handle, wid);
                }
                (ffi.close_im)(handle);
            }
        }
    }
}

/// Decoded XInput2 generic event payload.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DecodedXi2Event {
    PointerMotion {
        window_xid: u32,
        x_phys: f32,
        y_phys: f32,
        root_x_phys: f32,
        root_y_phys: f32,
    },
    SmoothScroll {
        window_xid: u32,
        x_phys: f32,
        y_phys: f32,
        root_x_phys: f32,
        root_y_phys: f32,
        dx: f32,
        dy: f32,
        modifiers: KeyModifiers,
    },
    Touch {
        window_xid: u32,
        pointer_id: u32,
        event_type: EventType,
        x_phys: f32,
        y_phys: f32,
        modifiers: KeyModifiers,
    },
    DeviceChanged,
}

/// Pure-Rust XInput2 valuator-delta and active-touch state tracker.
#[derive(Clone, Debug, Default)]
pub(crate) struct Xi2Tracker {
    caps: XiDeviceCaps,
    prev_valuators: BTreeMap<(u16, u16), f64>,
    active_touches: BTreeMap<u32, u32>, // pointer_id -> window_xid
    last_scroll_time: Option<u32>,
}

impl Xi2Tracker {
    pub(crate) fn new(caps: XiDeviceCaps) -> Self {
        Self {
            caps,
            prev_valuators: BTreeMap::new(),
            active_touches: BTreeMap::new(),
            last_scroll_time: None,
        }
    }

    pub(crate) fn caps(&self) -> &XiDeviceCaps {
        &self.caps
    }

    pub(crate) fn decode_packet(
        &mut self,
        pkt: &[u8],
        expected_ext: u8,
    ) -> Option<DecodedXi2Event> {
        if pkt.len() < 10 || (pkt[0] & 0x7F) != EV_GENERIC_EVENT || pkt[1] != expected_ext {
            return None;
        }
        let evtype = u16::from_le_bytes([pkt[8], pkt[9]]);
        if evtype == XI_EV_DEVICE_CHANGED {
            if pkt.len() < 40 {
                return None;
            }
            self.prev_valuators.clear();
            return Some(DecodedXi2Event::DeviceChanged);
        }
        if !matches!(
            evtype,
            XI_EV_MOTION | XI_EV_TOUCH_BEGIN | XI_EV_TOUCH_UPDATE | XI_EV_TOUCH_END
        ) || pkt.len() < 80
        {
            return None;
        }
        let time = u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
        let detail = u32::from_le_bytes([pkt[16], pkt[17], pkt[18], pkt[19]]);
        let window_xid = u32::from_le_bytes([pkt[24], pkt[25], pkt[26], pkt[27]]);
        let root_x_phys = decode_fp1616(&pkt[32..36])?;
        let root_y_phys = decode_fp1616(&pkt[36..40])?;
        let x_phys = decode_fp1616(&pkt[40..44])?;
        let y_phys = decode_fp1616(&pkt[44..48])?;
        let buttons_len = usize::from(u16::from_le_bytes([pkt[48], pkt[49]]));
        let valuators_len = usize::from(u16::from_le_bytes([pkt[50], pkt[51]]));
        let source_id = u16::from_le_bytes([pkt[52], pkt[53]]);
        let effective_mods = u16::from_le_bytes([pkt[72], pkt[73]]);
        let modifiers = decode_x11_modifiers(effective_mods);

        if evtype == XI_EV_MOTION {
            let mask_off = 80usize.checked_add(buttons_len.checked_mul(4)?)?;
            let mask_bytes = valuators_len.checked_mul(4)?;
            let mut val_off = mask_off.checked_add(mask_bytes)?;
            if val_off > pkt.len() {
                return None;
            }
            let mut dx = 0.0f32;
            let mut dy = 0.0f32;
            for word_idx in 0..valuators_len {
                let w_off = mask_off.checked_add(word_idx.checked_mul(4)?)?;
                let word = u32::from_le_bytes([
                    pkt[w_off],
                    pkt[w_off + 1],
                    pkt[w_off + 2],
                    pkt[w_off + 3],
                ]);
                for bit in 0..32u32 {
                    if (word & (1u32 << bit)) == 0 {
                        continue;
                    }
                    let next_off = val_off.checked_add(8)?;
                    if next_off > pkt.len() {
                        return None;
                    }
                    let val_num = u16::try_from(word_idx.saturating_mul(32) + bit as usize).ok()?;
                    let value = decode_fp3232(&pkt[val_off..next_off]);
                    val_off = next_off;
                    let Some(value) = value else {
                        continue;
                    };
                    if let Some(&axis) = self.caps.scroll_axes.get(&(source_id, val_num)) {
                        if axis.increment == 0.0 || !axis.increment.is_finite() {
                            continue;
                        }
                        if let Some(prev) = self.prev_valuators.insert((source_id, val_num), value)
                        {
                            let raw_delta =
                                ((value - prev) / axis.increment) * f64::from(SCROLL_STEP_PX);
                            if raw_delta.is_finite() && raw_delta != 0.0 {
                                let clamped = raw_delta
                                    .clamp(-MAX_SMOOTH_SCROLL_DELTA_PX, MAX_SMOOTH_SCROLL_DELTA_PX)
                                    as f32;
                                if axis.horizontal {
                                    dx += clamped;
                                } else {
                                    dy += clamped;
                                }
                            }
                        }
                    }
                }
            }
            if dx != 0.0 || dy != 0.0 {
                self.last_scroll_time = Some(time);
                return Some(DecodedXi2Event::SmoothScroll {
                    window_xid,
                    x_phys,
                    y_phys,
                    root_x_phys,
                    root_y_phys,
                    dx,
                    dy,
                    modifiers,
                });
            }
            // Selecting `XI_Motion` suppresses core `MotionNotify`, so emit pointer motion even
            // when no smooth-scroll valuator changed.
            return Some(DecodedXi2Event::PointerMotion {
                window_xid,
                x_phys,
                y_phys,
                root_x_phys,
                root_y_phys,
            });
        }

        if !self.caps.has_touch || self.caps.version < (2, 2) {
            return None;
        }
        let event_type = match evtype {
            XI_EV_TOUCH_BEGIN => {
                if !self.active_touches.contains_key(&detail)
                    && self.active_touches.len() >= MAX_ACTIVE_TOUCHES
                {
                    return None;
                }
                self.active_touches.insert(detail, window_xid);
                EventType::PointerDown
            }
            XI_EV_TOUCH_UPDATE => {
                if !self.active_touches.contains_key(&detail) {
                    return None;
                }
                EventType::PointerMove
            }
            XI_EV_TOUCH_END => {
                self.active_touches.remove(&detail)?;
                EventType::PointerUp
            }
            _ => return None,
        };
        Some(DecodedXi2Event::Touch {
            window_xid,
            pointer_id: detail,
            event_type,
            x_phys,
            y_phys,
            modifiers,
        })
    }

    pub(crate) fn cancel_window_touches(&mut self, window_xid: u32) -> Vec<u32> {
        let ids: Vec<u32> = self
            .active_touches
            .iter()
            .filter_map(|(&pid, &wid)| (wid == window_xid).then_some(pid))
            .collect();
        for &pid in &ids {
            self.active_touches.remove(&pid);
        }
        ids
    }

    pub(crate) fn should_suppress_legacy_wheel(&self, event_time: u32) -> bool {
        self.last_scroll_time == Some(event_time)
    }
}

/// Parses a shortcut string (e.g. `"Ctrl+Alt+K"`) into `(x11_mod_mask, keysym)`.
#[must_use]
pub(crate) fn parse_x11_hotkey(shortcut: &str) -> Option<(u16, u32)> {
    let parts: Vec<&str> = shortcut
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() < 2 {
        return None;
    }
    let mut mods = 0u16;
    for m in &parts[..parts.len() - 1] {
        match m.to_ascii_lowercase().as_str() {
            "shift" => mods |= X11_SHIFT_MASK,
            "ctrl" | "control" => mods |= X11_CONTROL_MASK,
            "alt" | "option" | "opt" => mods |= X11_MOD1_MASK,
            "super" | "meta" | "cmd" | "command" | "win" => mods |= X11_MOD4_MASK,
            _ => return None,
        }
    }
    let raw_key = parts[parts.len() - 1];
    let keysym = if raw_key.len() == 1 && raw_key.as_bytes()[0].is_ascii_alphanumeric() {
        u32::from(raw_key.as_bytes()[0].to_ascii_lowercase())
    } else {
        match raw_key.to_ascii_lowercase().as_str() {
            "f1" => 0xFFBE,
            "f2" => 0xFFBF,
            "f3" => 0xFFC0,
            "f4" => 0xFFC1,
            "f5" => 0xFFC2,
            "f6" => 0xFFC3,
            "f7" => 0xFFC4,
            "f8" => 0xFFC5,
            "f9" => 0xFFC6,
            "f10" => 0xFFC7,
            "f11" => 0xFFC8,
            "f12" => 0xFFC9,
            "space" => 0x0020,
            "enter" | "return" => 0xFF0D,
            "escape" | "esc" => 0xFF1B,
            "tab" => 0xFF09,
            _ => return None,
        }
    };
    Some((mods, keysym))
}
