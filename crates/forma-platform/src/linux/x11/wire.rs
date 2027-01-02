//! Pure-Rust X11 11.0 binary wire client over a Unix domain socket (zero `unsafe`).
//!
//! Covers `DISPLAY` parsing, big-endian `.Xauthority` (`MIT-MAGIC-COOKIE-1`) lookup,
//! connection setup, shifted-mask XID allocation, deadline-bounded socket I/O,
//! request encoding, event/reply/error demultiplexing, `RANDR` DPI discovery,
//! `MIT-SHM` wire commands, and row/column-tiled `PutImage` uploads.

use std::collections::{BTreeMap, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use forma_kernel::FormaError;
use forma_runtime::capability_denied;

use crate::common::blit::convert_rgba_to_bgra_opaque;

pub(crate) const EXT: &str = "shell.linux.x11";

/// RAII guard for a `dlopen` handle during `OnceLock` symbol resolution (`SPEC-V6-01-R6`).
///
/// Invokes `close` on drop if initialization returns early. Call [`Self::into_raw`] once all
/// symbols resolve to keep the shared library mapped for the process lifetime.
#[cfg_attr(
    not(any(
        all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"),
        test
    )),
    allow(dead_code)
)]
#[must_use = "guard closes handle immediately if dropped"]
pub(super) struct DlCloseGuard<H, F: FnOnce(H)> {
    inner: Option<(H, F)>,
}

#[cfg_attr(
    not(any(
        all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"),
        test
    )),
    allow(dead_code)
)]
impl<H, F: FnOnce(H)> DlCloseGuard<H, F> {
    pub(super) fn new(handle: H, close: F) -> Self {
        Self {
            inner: Some((handle, close)),
        }
    }

    pub(super) fn into_raw(mut self) -> Option<H> {
        self.inner.take().map(|(h, _)| h)
    }
}

impl<H, F: FnOnce(H)> Drop for DlCloseGuard<H, F> {
    fn drop(&mut self) {
        if let Some((handle, close)) = self.inner.take() {
            close(handle);
        }
    }
}
pub(crate) const IO_TIMEOUT: Duration = Duration::from_secs(2);
pub(crate) const MAX_REPLY_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const MAX_PENDING_EVENTS: usize = 1024;
const MAX_PENDING_ERRORS: usize = 64;
const MAX_XAUTH_BYTES: usize = 64 * 1024;
const MAX_XAUTH_ENTRIES: usize = 256;
const MAX_PUT_IMAGE_REQUEST_BYTES: usize = 262_140;
const PUT_IMAGE_HEADER_BYTES: usize = 24;

// Predefined X11 atoms.
pub(crate) const ATOM_NONE: u32 = 0;
pub(crate) const ATOM_ATOM: u32 = 4;
pub(crate) const ATOM_CARDINAL: u32 = 6;
pub(crate) const ATOM_STRING: u32 = 31;
pub(crate) const ATOM_WINDOW: u32 = 33;
pub(crate) const ATOM_WM_TRANSIENT_FOR: u32 = 68;

// X11 core event codes.
pub(crate) const EV_KEY_PRESS: u8 = 2;
pub(crate) const EV_KEY_RELEASE: u8 = 3;
pub(crate) const EV_BUTTON_PRESS: u8 = 4;
pub(crate) const EV_BUTTON_RELEASE: u8 = 5;
pub(crate) const EV_MOTION_NOTIFY: u8 = 6;
pub(crate) const EV_FOCUS_IN: u8 = 9;
pub(crate) const EV_FOCUS_OUT: u8 = 10;
pub(crate) const EV_EXPOSE: u8 = 12;
pub(crate) const EV_CONFIGURE_NOTIFY: u8 = 22;
pub(crate) const EV_PROPERTY_NOTIFY: u8 = 28;
pub(crate) const PROPERTY_NEW_VALUE: u8 = 0;
pub(crate) const PROPERTY_DELETE: u8 = 1;
pub(crate) const EV_SELECTION_CLEAR: u8 = 29;
pub(crate) const EV_SELECTION_REQUEST: u8 = 30;
pub(crate) const EV_SELECTION_NOTIFY: u8 = 31;
pub(crate) const EV_CLIENT_MESSAGE: u8 = 33;
pub(crate) const EV_GENERIC_EVENT: u8 = 35;

const MAX_GENERIC_EVENT_BYTES: usize = 64 * 1024;
pub(crate) const RR_SCREEN_CHANGE_NOTIFY_MASK: u16 = 1 << 0;
pub(crate) const RR_OUTPUT_CHANGE_NOTIFY_MASK: u16 = 1 << 2;
pub(crate) const RR_NOTIFY_SUB_OUTPUT_CHANGE: u8 = 1;
const RR_INTERLACE_FLAG: u32 = 0x0010;
const RR_DOUBLE_SCAN_FLAG: u32 = 0x0020;

// X11 CreateWindow value mask & event mask bits.
const CW_BACK_PIXEL: u32 = 0x0002;
const CW_BORDER_PIXEL: u32 = 0x0008;
const CW_OVERRIDE_REDIRECT: u32 = 1 << 9;
const CW_EVENT_MASK: u32 = 0x0800;
const CW_CURSOR: u32 = 1 << 14;

pub(crate) const OP_DELETE_PROPERTY: u8 = 19;
pub(crate) const OP_GRAB_POINTER: u8 = 26;
pub(crate) const OP_UNGRAB_POINTER: u8 = 27;
pub(crate) const OP_GRAB_KEY: u8 = 33;
pub(crate) const OP_UNGRAB_KEY: u8 = 34;
pub(crate) const OP_SET_INPUT_FOCUS: u8 = 42;
pub(crate) const X11_LOCK_MASK: u16 = 1 << 1;
pub(crate) const X11_MOD2_MASK: u16 = 1 << 4;
pub(crate) const X11_LOCK_PERMUTATIONS: [u16; 4] = [
    0,
    X11_LOCK_MASK,
    X11_MOD2_MASK,
    X11_LOCK_MASK | X11_MOD2_MASK,
];

const OP_CHANGE_WINDOW_ATTRIBUTES: u8 = 2;
const OP_OPEN_FONT: u8 = 45;
const OP_CLOSE_FONT: u8 = 46;
const OP_CREATE_GLYPH_CURSOR: u8 = 94;
const OP_FREE_CURSOR: u8 = 95;

const EM_KEY_PRESS: u32 = 1 << 0;
const EM_KEY_RELEASE: u32 = 1 << 1;
const EM_BUTTON_PRESS: u32 = 1 << 2;
const EM_BUTTON_RELEASE: u32 = 1 << 3;
const EM_POINTER_MOTION: u32 = 1 << 6;
const EM_EXPOSURE: u32 = 1 << 15;
const EM_STRUCTURE_NOTIFY: u32 = 1 << 17;
const EM_FOCUS_CHANGE: u32 = 1 << 21;
pub(crate) const EM_PROPERTY_CHANGE: u32 = 1 << 22;
pub(crate) const WINDOW_EVENT_MASK: u32 = EM_KEY_PRESS
    | EM_KEY_RELEASE
    | EM_BUTTON_PRESS
    | EM_BUTTON_RELEASE
    | EM_POINTER_MOTION
    | EM_EXPOSURE
    | EM_STRUCTURE_NOTIFY
    | EM_FOCUS_CHANGE
    | EM_PROPERTY_CHANGE;

const GC_GRAPHICS_EXPOSURES: u32 = 0x0001_0000;
const CONFIG_WIDTH: u16 = 0x0004;
const CONFIG_HEIGHT: u16 = 0x0008;

const XAUTH_FAMILY_LOCAL: u16 = 256;
const XAUTH_FAMILY_WILD: u16 = 65535;
const XAUTH_COOKIE_NAME: &[u8] = b"MIT-MAGIC-COOKIE-1";

pub(crate) fn invalid_op(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

pub(crate) fn pad4(len: usize) -> usize {
    (4 - (len % 4)) % 4
}

/// Pushes an unrelated event into a synchronous-wait deferred queue, evicting the oldest when full.
pub(crate) fn push_bounded_deferred(deferred: &mut VecDeque<[u8; 32]>, pkt: [u8; 32]) {
    if deferred.len() >= MAX_PENDING_EVENTS {
        let _ = deferred.pop_front();
    }
    deferred.push_back(pkt);
}

/// Sends each `ShmPutImage` rectangle and increments `in_flight_events` immediately after each
/// successful wire send so mid-loop errors preserve exact completion accounting.
#[cfg(any(all(target_os = "linux", not(target_env = "ohos")), test))]
pub(crate) fn send_shm_rects_counted(
    rects: &[(usize, usize, usize, usize)],
    in_flight_events: &mut usize,
    mut send_one: impl FnMut((usize, usize, usize, usize)) -> Result<(), FormaError>,
) -> Result<(), FormaError> {
    for &rect in rects {
        send_one(rect)?;
        *in_flight_events = in_flight_events.saturating_add(1);
    }
    Ok(())
}

/// Parsed Unix-socket X11 display destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DisplayTarget {
    pub(crate) socket_path: String,
    pub(crate) display_num: String,
    pub(crate) screen_num: usize,
}

/// Parses `DISPLAY` (`:N[.S]`, `unix:N[.S]`, or explicit Unix socket path).
///
/// Rejects empty values and TCP-only `host:N` displays with [`FormaError::CapabilityDenied`].
pub(crate) fn parse_display_target(display: &str) -> Result<DisplayTarget, FormaError> {
    let trimmed = display.trim();
    if trimmed.is_empty() {
        return Err(capability_denied(EXT, "DISPLAY is empty or unset"));
    }
    if trimmed.starts_with('/') {
        let base = trimmed
            .rsplit('/')
            .next()
            .ok_or_else(|| invalid_op("invalid X11 socket path"))?;
        let display_part = base.strip_prefix('X').unwrap_or(base);
        let (num, screen_num) = parse_display_and_screen(display_part)?;
        return Ok(DisplayTarget {
            socket_path: trimmed.to_owned(),
            display_num: num,
            screen_num,
        });
    }
    let after_prefix = if let Some(rest) = trimmed.strip_prefix("unix:") {
        rest
    } else if trimmed.starts_with(':') {
        trimmed
    } else {
        return Err(capability_denied(
            EXT,
            format!("TCP X11 DISPLAY is not supported: {trimmed}"),
        ));
    };
    let rest = after_prefix
        .strip_prefix(':')
        .ok_or_else(|| invalid_op(format!("malformed X11 DISPLAY: {trimmed}")))?;
    let (display_num, screen_num) = parse_display_and_screen(rest)?;
    Ok(DisplayTarget {
        socket_path: format!("/tmp/.X11-unix/X{display_num}"),
        display_num,
        screen_num,
    })
}

fn parse_display_and_screen(spec: &str) -> Result<(String, usize), FormaError> {
    let (num_str, screen_str) = match spec.split_once('.') {
        Some((d, s)) => (d, Some(s)),
        None => (spec, None),
    };
    if num_str.is_empty() || !num_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid_op(format!("invalid X11 display number: {spec}")));
    }
    let screen_num = match screen_str {
        Some(s) => s
            .parse::<usize>()
            .map_err(|_| invalid_op(format!("invalid X11 screen number: {s}")))?,
        None => 0,
    };
    Ok((num_str.to_owned(), screen_num))
}

/// Decoded `.Xauthority` entry (big-endian `u16` length-prefixed fields).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct XauthEntry {
    pub(crate) family: u16,
    pub(crate) address: Vec<u8>,
    pub(crate) display: Vec<u8>,
    pub(crate) name: Vec<u8>,
    pub(crate) data: Vec<u8>,
}

/// Parses bounded big-endian `.Xauthority` entries; truncated tails stop cleanly.
pub(crate) fn parse_xauthority_entries(bytes: &[u8]) -> Vec<XauthEntry> {
    let mut entries = Vec::new();
    let mut off = 0usize;
    let limit = bytes.len().min(MAX_XAUTH_BYTES);
    while entries.len() < MAX_XAUTH_ENTRIES && off + 2 <= limit {
        let family = u16::from_be_bytes([bytes[off], bytes[off + 1]]);
        off += 2;
        let Some(address) = read_be_field(bytes, limit, &mut off) else {
            break;
        };
        let Some(display) = read_be_field(bytes, limit, &mut off) else {
            break;
        };
        let Some(name) = read_be_field(bytes, limit, &mut off) else {
            break;
        };
        let Some(data) = read_be_field(bytes, limit, &mut off) else {
            break;
        };
        entries.push(XauthEntry {
            family,
            address,
            display,
            name,
            data,
        });
    }
    entries
}

fn read_be_field(bytes: &[u8], limit: usize, off: &mut usize) -> Option<Vec<u8>> {
    if *off + 2 > limit {
        return None;
    }
    let len = u16::from_be_bytes([bytes[*off], bytes[*off + 1]]) as usize;
    *off += 2;
    let end = off.checked_add(len)?;
    if end > limit {
        return None;
    }
    let out = bytes[*off..end].to_vec();
    *off = end;
    Some(out)
}

/// Selects the best `MIT-MAGIC-COOKIE-1` entry matching `display_num` and optional `hostname`.
pub(crate) fn select_xauth_cookie(
    entries: &[XauthEntry],
    display_num: &str,
    hostname: Option<&str>,
) -> Option<(Vec<u8>, Vec<u8>)> {
    let disp_bytes = display_num.as_bytes();
    let mut wild_match: Option<&XauthEntry> = None;
    let mut local_matches: Vec<&XauthEntry> = Vec::new();
    for entry in entries {
        if entry.name.as_slice() != XAUTH_COOKIE_NAME {
            continue;
        }
        if entry.display.as_slice() != disp_bytes {
            continue;
        }
        if entry.family == XAUTH_FAMILY_LOCAL {
            if let Some(host) = hostname
                && entry.address.as_slice() == host.as_bytes()
            {
                return Some((entry.name.clone(), entry.data.clone()));
            }
            local_matches.push(entry);
        } else if entry.family == XAUTH_FAMILY_WILD && wild_match.is_none() {
            wild_match = Some(entry);
        }
    }
    if let Some(entry) = wild_match {
        return Some((entry.name.clone(), entry.data.clone()));
    }
    if hostname.is_none() && local_matches.len() == 1 {
        let entry = local_matches[0];
        return Some((entry.name.clone(), entry.data.clone()));
    }
    None
}

fn read_xauth_cookie(explicit_path: Option<&str>, display_num: &str) -> Option<(Vec<u8>, Vec<u8>)> {
    let path = if let Some(p) = explicit_path {
        p.to_owned()
    } else if let Ok(p) = std::env::var("XAUTHORITY") {
        p
    } else if let Ok(home) = std::env::var("HOME") {
        format!("{home}/.Xauthority")
    } else {
        return None;
    };
    let bytes = std::fs::read(&path).ok()?;
    let capped = if bytes.len() > MAX_XAUTH_BYTES {
        &bytes[..MAX_XAUTH_BYTES]
    } else {
        &bytes
    };
    let entries = parse_xauthority_entries(capped);
    let hostname = detect_hostname();
    select_xauth_cookie(&entries, display_num, hostname.as_deref())
}

fn detect_hostname() -> Option<String> {
    if let Ok(h) = std::env::var("HOSTNAME") {
        let t = h.trim();
        if !t.is_empty() {
            return Some(t.to_owned());
        }
    }
    for path in ["/proc/sys/kernel/hostname", "/etc/hostname"] {
        if let Ok(contents) = std::fs::read_to_string(path) {
            let t = contents.trim();
            if !t.is_empty() {
                return Some(t.to_owned());
            }
        }
    }
    None
}

/// Allocates the next XID respecting arbitrary shifted `resource_id_mask` values.
pub(crate) fn allocate_xid(
    resource_id_base: u32,
    resource_id_mask: u32,
    next_idx: &mut u32,
) -> Result<u32, FormaError> {
    if resource_id_mask == 0 {
        return Err(invalid_op("X11 resource_id_mask is zero"));
    }
    let shift = resource_id_mask.trailing_zeros();
    let max_idx = resource_id_mask >> shift;
    if *next_idx > max_idx {
        return Err(invalid_op("X11 XID space exhausted"));
    }
    let shifted = u64::from(*next_idx) << shift;
    let raw = u32::try_from(shifted).map_err(|_| invalid_op("X11 XID overflow"))?;
    if (raw & !resource_id_mask) != 0 {
        return Err(invalid_op("X11 XID mask is non-contiguous or exhausted"));
    }
    *next_idx = next_idx
        .checked_add(1)
        .ok_or_else(|| invalid_op("X11 XID counter overflow"))?;
    Ok(resource_id_base | raw)
}

/// Visual pixel format discovered during X11 setup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VisualFormat {
    pub(crate) image_byte_order: u8,
    pub(crate) root_depth: u8,
    pub(crate) bpp: u8,
    pub(crate) root_visual: u32,
    pub(crate) red_mask: u32,
    pub(crate) green_mask: u32,
    pub(crate) blue_mask: u32,
}

/// Negotiated X11 server setup parameters for the selected screen.
#[derive(Clone, Debug)]
pub(crate) struct SetupInfo {
    pub(crate) resource_id_base: u32,
    pub(crate) resource_id_mask: u32,
    pub(crate) max_request_bytes: usize,
    pub(crate) min_keycode: u8,
    pub(crate) max_keycode: u8,
    pub(crate) root_window: u32,
    pub(crate) black_pixel: u32,
    pub(crate) screen_width_px: u16,
    pub(crate) screen_width_mm: u16,
    pub(crate) visual: VisualFormat,
}

/// Queried X11 extension metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ExtensionInfo {
    pub(crate) major_opcode: u8,
    pub(crate) first_event: u8,
    pub(crate) first_error: u8,
}

/// Decoded X11 wire error packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct X11ErrorPacket {
    pub(crate) error_code: u8,
    pub(crate) sequence: u16,
    pub(crate) bad_value: u32,
    pub(crate) minor_opcode: u16,
    pub(crate) major_opcode: u8,
}

/// Decoded `GetProperty` reply payload.
#[derive(Clone, Debug)]
pub(crate) struct PropertyReply {
    pub(crate) prop_type: u32,
    pub(crate) bytes_after: u32,
    pub(crate) value: Vec<u8>,
}

/// Geometry, DPI scale factor, and refresh rate for an active RandR output.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RandrMonitor {
    pub(crate) output_id: u32,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) scale_factor: f32,
    pub(crate) refresh_hz: Option<f32>,
    pub(crate) is_primary: bool,
}

/// Discovered RandR output metadata (primary summary + all active monitors).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RandrOutputState {
    pub(crate) scale_factor: Option<f32>,
    pub(crate) refresh_hz: Option<f32>,
    pub(crate) monitors: Vec<RandrMonitor>,
}

/// Selects the active RandR monitor whose half-open rectangle contains `(center_x, center_y)`,
/// falling back to the primary monitor (or first active monitor).
#[must_use]
pub(crate) fn select_randr_monitor_for_center(
    monitors: &[RandrMonitor],
    center_x: i32,
    center_y: i32,
) -> Option<&RandrMonitor> {
    let cx = i64::from(center_x);
    let cy = i64::from(center_y);
    monitors
        .iter()
        .find(|m| {
            let x0 = i64::from(m.x);
            let y0 = i64::from(m.y);
            let x1 = x0 + i64::from(m.width);
            let y1 = y0 + i64::from(m.height);
            cx >= x0 && cx < x1 && cy >= y0 && cy < y1
        })
        .or_else(|| monitors.iter().find(|m| m.is_primary))
        .or_else(|| monitors.first())
}

/// Discovered XInput2 smooth-scroll axis keyed by `(sourceid, valuator_num)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct XiScrollAxis {
    pub(crate) horizontal: bool,
    pub(crate) increment: f64,
}

/// Negotiated XInput2 extension capabilities and scroll axes.
#[derive(Clone, Debug, Default)]
pub(crate) struct XiDeviceCaps {
    pub(crate) scroll_axes: BTreeMap<(u16, u16), XiScrollAxis>,
    pub(crate) has_touch: bool,
    pub(crate) version: (u16, u16),
}

pub(crate) enum QueuedX11Event {
    Core([u8; 32]),
    Generic(Vec<u8>),
}

enum DrainPacket {
    WaitMore,
    Consumed,
}

/// Decodes an X11 `FP3232` fixed-point value (`i32` integral + `u32` fractional).
pub(crate) fn decode_fp3232(bytes: &[u8]) -> Option<f64> {
    if bytes.len() < 8 {
        return None;
    }
    let integral = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let frac = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let val = f64::from(integral) + f64::from(frac) / 4_294_967_296.0;
    val.is_finite().then_some(val)
}

/// Decodes an X11 `FP1616` fixed-point value (`i32` / 65536).
pub(crate) fn decode_fp1616(bytes: &[u8]) -> Option<f32> {
    if bytes.len() < 4 {
        return None;
    }
    let raw = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let val = (f64::from(raw) / 65_536.0) as f32;
    val.is_finite().then_some(val)
}

/// Buffered X11 11.0 client connection over a non-blocking Unix domain socket.
pub(crate) struct X11Connection {
    stream: UnixStream,
    pub(crate) setup: SetupInfo,
    next_xid_idx: u32,
    next_seq: u16,
    read_buf: Vec<u8>,
    pending_events: VecDeque<QueuedX11Event>,
    stream_desynced: bool,
    pending_errors: VecDeque<X11ErrorPacket>,
    atom_cache: BTreeMap<String, u32>,
    pub(crate) shm_ext: Option<ExtensionInfo>,
    pub(crate) randr_ext: Option<ExtensionInfo>,
    pub(crate) xi2_ext: Option<ExtensionInfo>,
    pack_row_scratch: Vec<u8>,
    pack_buf: Vec<u8>,
}

impl X11Connection {
    /// Connects to the X11 server Unix socket, authenticates via `.Xauthority` if available,
    /// and parses setup metadata for the selected screen.
    pub(crate) fn connect(
        target: &DisplayTarget,
        xauthority_path: Option<&str>,
    ) -> Result<Self, FormaError> {
        let mut stream = UnixStream::connect(&target.socket_path).map_err(|e| {
            capability_denied(
                EXT,
                format!(
                    "failed to connect to X11 socket {}: {e}",
                    target.socket_path
                ),
            )
        })?;
        stream
            .set_nonblocking(true)
            .map_err(|e| invalid_op(format!("failed to set X11 socket non-blocking: {e}")))?;

        let (auth_name, auth_data) = read_xauth_cookie(xauthority_path, &target.display_num)
            .unwrap_or_else(|| (Vec::new(), Vec::new()));

        let mut req = Vec::with_capacity(12 + auth_name.len() + 4 + auth_data.len() + 4);
        req.push(b'l'); // LSB first
        req.push(0);
        req.extend_from_slice(&11u16.to_le_bytes());
        req.extend_from_slice(&0u16.to_le_bytes());
        req.extend_from_slice(
            &u16::try_from(auth_name.len())
                .map_err(|_| invalid_op("X11 auth name length exceeds u16"))?
                .to_le_bytes(),
        );
        req.extend_from_slice(
            &u16::try_from(auth_data.len())
                .map_err(|_| invalid_op("X11 auth data length exceeds u16"))?
                .to_le_bytes(),
        );
        req.extend_from_slice(&0u16.to_le_bytes());
        req.extend_from_slice(&auth_name);
        req.resize(req.len() + pad4(auth_name.len()), 0);
        req.extend_from_slice(&auth_data);
        req.resize(req.len() + pad4(auth_data.len()), 0);

        let deadline = Instant::now() + IO_TIMEOUT;
        write_all_deadline(&mut stream, &req, deadline)?;

        let mut hdr = [0u8; 8];
        read_exact_deadline(&mut stream, &mut hdr, deadline)?;
        let status = hdr[0];
        let additional_words = u16::from_le_bytes([hdr[6], hdr[7]]) as usize;
        let body_len = additional_words
            .checked_mul(4)
            .ok_or_else(|| invalid_op("X11 setup reply length overflow"))?;
        if body_len > MAX_REPLY_BYTES {
            return Err(invalid_op("X11 setup reply exceeds safety cap"));
        }
        let mut body = vec![0u8; body_len];
        read_exact_deadline(&mut stream, &mut body, deadline)?;

        if status != 1 {
            let reason_len = usize::from(hdr[1]).min(body.len());
            let reason = String::from_utf8_lossy(&body[..reason_len]).into_owned();
            return Err(capability_denied(
                EXT,
                format!("X11 connection rejected (status={status}): {reason}"),
            ));
        }
        let setup = parse_setup_body(&body, target.screen_num)?;

        let mut conn = Self {
            stream,
            setup,
            next_xid_idx: 0,
            next_seq: 0,
            read_buf: Vec::new(),
            pending_events: VecDeque::new(),
            stream_desynced: false,
            pending_errors: VecDeque::new(),
            atom_cache: BTreeMap::from([
                ("ATOM".to_owned(), ATOM_ATOM),
                ("CARDINAL".to_owned(), ATOM_CARDINAL),
                ("STRING".to_owned(), ATOM_STRING),
            ]),
            shm_ext: None,
            randr_ext: None,
            xi2_ext: None,
            pack_row_scratch: Vec::new(),
            pack_buf: Vec::new(),
        };
        conn.shm_ext = conn.query_extension("MIT-SHM").ok().flatten();
        conn.randr_ext = conn.query_extension("RANDR").ok().flatten();
        Ok(conn)
    }

    pub(crate) fn alloc_xid(&mut self) -> Result<u32, FormaError> {
        allocate_xid(
            self.setup.resource_id_base,
            self.setup.resource_id_mask,
            &mut self.next_xid_idx,
        )
    }

    fn send_request(&mut self, bytes: &[u8]) -> Result<u16, FormaError> {
        if self.stream_desynced {
            return Err(invalid_op(
                "X11 wire stream desynced after malformed GenericEvent",
            ));
        }
        let deadline = Instant::now() + IO_TIMEOUT;
        write_all_deadline(&mut self.stream, bytes, deadline)?;
        self.next_seq = self.next_seq.wrapping_add(1);
        Ok(self.next_seq)
    }

    pub(crate) fn drain_available_nonblocking(&mut self) -> Result<(), FormaError> {
        if self.stream_desynced {
            return Err(invalid_op(
                "X11 wire stream desynced after malformed GenericEvent",
            ));
        }
        let mut tmp = [0u8; 4096];
        loop {
            match self.stream.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => self.read_buf.extend_from_slice(&tmp[..n]),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
            if self.read_buf.len() >= MAX_REPLY_BYTES {
                break;
            }
        }
        self.consume_buffered_nonreply_packets()
    }

    fn drain_one_nonreply_packet(&mut self) -> Result<DrainPacket, FormaError> {
        if self.read_buf.len() < 32 {
            return Ok(DrainPacket::WaitMore);
        }
        let code = self.read_buf[0];
        if (code & 0x7F) == EV_GENERIC_EVENT {
            let extra_words = u32::from_le_bytes([
                self.read_buf[4],
                self.read_buf[5],
                self.read_buf[6],
                self.read_buf[7],
            ]) as usize;
            let total = extra_words
                .checked_mul(4)
                .and_then(|b| 32usize.checked_add(b));
            let Some(total) = total else {
                self.read_buf.clear();
                self.stream_desynced = true;
                return Err(invalid_op("X11 GenericEvent length overflow"));
            };
            if total > MAX_GENERIC_EVENT_BYTES {
                self.read_buf.clear();
                self.stream_desynced = true;
                return Err(invalid_op(format!(
                    "X11 GenericEvent exceeds {MAX_GENERIC_EVENT_BYTES} byte cap ({total})"
                )));
            }
            if self.read_buf.len() < total {
                return Ok(DrainPacket::WaitMore);
            }
            let pkt: Vec<u8> = self.read_buf.drain(..total).collect();
            if self.pending_events.len() >= MAX_PENDING_EVENTS {
                let _ = self.pending_events.pop_front();
            }
            self.pending_events.push_back(QueuedX11Event::Generic(pkt));
            return Ok(DrainPacket::Consumed);
        }
        let mut pkt = [0u8; 32];
        pkt.copy_from_slice(&self.read_buf[..32]);
        self.read_buf.drain(..32);
        if code == 0 {
            let err = X11ErrorPacket {
                error_code: pkt[1],
                sequence: u16::from_le_bytes([pkt[2], pkt[3]]),
                bad_value: u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]),
                minor_opcode: u16::from_le_bytes([pkt[8], pkt[9]]),
                major_opcode: pkt[10],
            };
            if self.pending_errors.len() >= MAX_PENDING_ERRORS {
                let _ = self.pending_errors.pop_front();
            }
            self.pending_errors.push_back(err);
        } else {
            if self.pending_events.len() >= MAX_PENDING_EVENTS {
                let _ = self.pending_events.pop_front();
            }
            self.pending_events.push_back(QueuedX11Event::Core(pkt));
        }
        Ok(DrainPacket::Consumed)
    }

    fn consume_buffered_nonreply_packets(&mut self) -> Result<(), FormaError> {
        while self.read_buf.len() >= 32 {
            if self.read_buf[0] == 1 {
                // Leave unexpected reply packet for reply waiter.
                break;
            }
            if matches!(self.drain_one_nonreply_packet()?, DrainPacket::WaitMore) {
                break;
            }
        }
        Ok(())
    }

    /// Pops the next event in exact wire arrival order (core or variable-length XGE).
    pub(crate) fn pop_queued_event(&mut self) -> Option<QueuedX11Event> {
        self.pending_events.pop_front()
    }

    /// Pops the next core 32-byte event while preserving any interleaved `GenericEvent`s in place.
    pub(crate) fn pop_event(&mut self) -> Option<[u8; 32]> {
        let pos = self
            .pending_events
            .iter()
            .position(|ev| matches!(ev, QueuedX11Event::Core(_)))?;
        match self.pending_events.remove(pos)? {
            QueuedX11Event::Core(pkt) => Some(pkt),
            QueuedX11Event::Generic(_) => None,
        }
    }

    pub(crate) fn requeue_event_front(&mut self, pkt: [u8; 32]) {
        if self.pending_events.len() >= MAX_PENDING_EVENTS {
            let _ = self.pending_events.pop_back();
        }
        self.pending_events.push_front(QueuedX11Event::Core(pkt));
    }

    pub(crate) fn read_reply_deadline(
        &mut self,
        expected_seq: u16,
        deadline: Instant,
    ) -> Result<Vec<u8>, FormaError> {
        if self.stream_desynced {
            return Err(invalid_op(
                "X11 wire stream desynced after malformed GenericEvent",
            ));
        }
        let mut tmp = [0u8; 4096];
        loop {
            while self.read_buf.len() >= 32 {
                let code = self.read_buf[0];
                if code == 0 {
                    let mut pkt = [0u8; 32];
                    pkt.copy_from_slice(&self.read_buf[..32]);
                    self.read_buf.drain(..32);
                    let err = X11ErrorPacket {
                        error_code: pkt[1],
                        sequence: u16::from_le_bytes([pkt[2], pkt[3]]),
                        bad_value: u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]),
                        minor_opcode: u16::from_le_bytes([pkt[8], pkt[9]]),
                        major_opcode: pkt[10],
                    };
                    if err.sequence == expected_seq {
                        return Err(invalid_op(format!(
                            "X11 error code={} major={} minor={} bad_value={:#x}",
                            err.error_code, err.major_opcode, err.minor_opcode, err.bad_value
                        )));
                    }
                    if self.pending_errors.len() >= MAX_PENDING_ERRORS {
                        let _ = self.pending_errors.pop_front();
                    }
                    self.pending_errors.push_back(err);
                } else if code == 1 {
                    let extra_words = u32::from_le_bytes([
                        self.read_buf[4],
                        self.read_buf[5],
                        self.read_buf[6],
                        self.read_buf[7],
                    ]) as usize;
                    let extra_bytes = extra_words
                        .checked_mul(4)
                        .ok_or_else(|| invalid_op("X11 reply size overflow"))?;
                    let total = 32usize
                        .checked_add(extra_bytes)
                        .ok_or_else(|| invalid_op("X11 reply total overflow"))?;
                    if total > MAX_REPLY_BYTES {
                        return Err(invalid_op(format!(
                            "X11 reply exceeds {MAX_REPLY_BYTES} byte cap ({total})"
                        )));
                    }
                    if self.read_buf.len() < total {
                        break;
                    }
                    let reply: Vec<u8> = self.read_buf.drain(..total).collect();
                    let seq = u16::from_le_bytes([reply[2], reply[3]]);
                    if seq == expected_seq {
                        return Ok(reply);
                    }
                    // Stale reply out of sync: continue waiting for expected_seq.
                } else if matches!(self.drain_one_nonreply_packet()?, DrainPacket::WaitMore) {
                    break;
                }
            }

            if Instant::now() >= deadline {
                return Err(invalid_op(format!(
                    "timed out waiting for X11 reply seq={expected_seq}"
                )));
            }
            match self.stream.read(&mut tmp) {
                Ok(0) => {
                    return Err(capability_denied(EXT, "X11 server closed socket"));
                }
                Ok(n) => self.read_buf.extend_from_slice(&tmp[..n]),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => return Err(invalid_op(format!("X11 socket read error: {e}"))),
            }
        }
    }

    pub(crate) fn intern_atom(&mut self, name: &str) -> Result<u32, FormaError> {
        if let Some(&atom) = self.atom_cache.get(name) {
            return Ok(atom);
        }
        let name_bytes = name.as_bytes();
        let pad = pad4(name_bytes.len());
        let len_bytes = 8 + name_bytes.len() + pad;
        let len_words =
            u16::try_from(len_bytes / 4).map_err(|_| invalid_op("atom name too long"))?;
        let mut req = Vec::with_capacity(len_bytes);
        req.extend_from_slice(&[16, 0]);
        req.extend_from_slice(&len_words.to_le_bytes());
        req.extend_from_slice(
            &u16::try_from(name_bytes.len())
                .map_err(|_| invalid_op("atom name exceeds u16"))?
                .to_le_bytes(),
        );
        req.extend_from_slice(&0u16.to_le_bytes());
        req.extend_from_slice(name_bytes);
        req.resize(len_bytes, 0);
        let seq = self.send_request(&req)?;
        let reply = self.read_reply_deadline(seq, Instant::now() + IO_TIMEOUT)?;
        let atom = u32::from_le_bytes([reply[8], reply[9], reply[10], reply[11]]);
        self.atom_cache.insert(name.to_owned(), atom);
        Ok(atom)
    }

    pub(crate) fn query_extension(
        &mut self,
        name: &str,
    ) -> Result<Option<ExtensionInfo>, FormaError> {
        let name_bytes = name.as_bytes();
        let pad = pad4(name_bytes.len());
        let len_bytes = 8 + name_bytes.len() + pad;
        let len_words =
            u16::try_from(len_bytes / 4).map_err(|_| invalid_op("extension name too long"))?;
        let mut req = Vec::with_capacity(len_bytes);
        req.extend_from_slice(&[98, 0]);
        req.extend_from_slice(&len_words.to_le_bytes());
        req.extend_from_slice(
            &u16::try_from(name_bytes.len())
                .map_err(|_| invalid_op("extension name exceeds u16"))?
                .to_le_bytes(),
        );
        req.extend_from_slice(&0u16.to_le_bytes());
        req.extend_from_slice(name_bytes);
        req.resize(len_bytes, 0);
        let seq = self.send_request(&req)?;
        let reply = self.read_reply_deadline(seq, Instant::now() + IO_TIMEOUT)?;
        if reply[8] == 0 {
            return Ok(None);
        }
        Ok(Some(ExtensionInfo {
            major_opcode: reply[9],
            first_event: reply[10],
            first_error: reply[11],
        }))
    }

    pub(crate) fn sync_input_focus(&mut self) -> Result<(), FormaError> {
        let req = [43u8, 0, 1, 0];
        let seq = self.send_request(&req)?;
        let _ = self.read_reply_deadline(seq, Instant::now() + IO_TIMEOUT)?;
        Ok(())
    }

    /// Queries and drains any error matching `seq` after a `sync_input_focus()` barrier.
    pub(crate) fn take_error_for_seq(&mut self, seq: u16) -> Option<X11ErrorPacket> {
        if let Some(pos) = self.pending_errors.iter().position(|e| e.sequence == seq) {
            return self.pending_errors.remove(pos);
        }
        None
    }

    /// Grabs `(keycode, modifiers)` across all 4 CapsLock/NumLock permutations on `window`,
    /// syncing each grab and rolling back earlier masks if a later permutation returns an error
    /// (e.g. `BadAccess`).
    #[cfg_attr(not(any(feature = "linux-x11", test)), allow(dead_code))]
    pub(crate) fn grab_key(
        &mut self,
        window: u32,
        keycode: u8,
        modifiers: u16,
    ) -> Result<(), FormaError> {
        let mut grabbed: Vec<u16> = Vec::with_capacity(X11_LOCK_PERMUTATIONS.len());
        for lock_mask in X11_LOCK_PERMUTATIONS {
            let effective_mods = modifiers | lock_mask;
            let mut req = [0u8; 16];
            req[0] = OP_GRAB_KEY;
            req[1] = 0; // owner-events = False
            req[2..4].copy_from_slice(&4u16.to_le_bytes());
            req[4..8].copy_from_slice(&window.to_le_bytes());
            req[8..10].copy_from_slice(&effective_mods.to_le_bytes());
            req[10] = keycode;
            req[11] = 1; // pointer-mode = Async
            req[12] = 1; // keyboard-mode = Async
            let seq = match self.send_request(&req) {
                Ok(seq) => seq,
                Err(err) => {
                    self.rollback_grabbed_keys(window, keycode, &grabbed);
                    return Err(err);
                }
            };
            if let Err(err) = self.sync_input_focus() {
                grabbed.push(effective_mods);
                self.rollback_grabbed_keys(window, keycode, &grabbed);
                return Err(err);
            }
            if let Some(xerr) = self.take_error_for_seq(seq) {
                self.rollback_grabbed_keys(window, keycode, &grabbed);
                return Err(invalid_op(format!(
                    "X11 GrabKey failed (error_code={}, keycode={keycode}, mods={effective_mods:#x})",
                    xerr.error_code
                )));
            }
            grabbed.push(effective_mods);
        }
        Ok(())
    }

    fn rollback_grabbed_keys(&mut self, window: u32, keycode: u8, masks: &[u16]) {
        for &mods in masks {
            let _ = self.ungrab_single_key(window, keycode, mods);
        }
    }

    fn ungrab_single_key(
        &mut self,
        window: u32,
        keycode: u8,
        modifiers: u16,
    ) -> Result<(), FormaError> {
        let mut req = [0u8; 12];
        req[0] = OP_UNGRAB_KEY;
        req[1] = keycode;
        req[2..4].copy_from_slice(&3u16.to_le_bytes());
        req[4..8].copy_from_slice(&window.to_le_bytes());
        req[8..10].copy_from_slice(&modifiers.to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    /// Releases all 4 CapsLock/NumLock permutations grabbed by [`Self::grab_key`].
    #[cfg_attr(not(any(feature = "linux-x11", test)), allow(dead_code))]
    pub(crate) fn ungrab_key(
        &mut self,
        window: u32,
        keycode: u8,
        modifiers: u16,
    ) -> Result<(), FormaError> {
        let mut first_err = None;
        for lock_mask in X11_LOCK_PERMUTATIONS {
            if let Err(err) = self.ungrab_single_key(window, keycode, modifiers | lock_mask)
                && first_err.is_none()
            {
                first_err = Some(err);
            }
        }
        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    #[cfg(test)]
    pub(crate) fn try_clone_stream(&self) -> Result<UnixStream, FormaError> {
        self.stream
            .try_clone()
            .map_err(|e| invalid_op(format!("failed to clone X11 stream for test: {e}")))
    }

    #[cfg(test)]
    pub(crate) fn advance_seq(&mut self, count: u16) {
        self.next_seq = self.next_seq.wrapping_add(count);
    }

    #[cfg(test)]
    pub(crate) fn drain_pending_errors(&mut self) -> Vec<X11ErrorPacket> {
        self.pending_errors.drain(..).collect()
    }

    pub(crate) fn create_window(
        &mut self,
        wid: u32,
        width: u32,
        height: u32,
    ) -> Result<(), FormaError> {
        self.create_window_inner(wid, 0, 0, width, height, false)
    }

    pub(crate) fn create_popup_window(
        &mut self,
        wid: u32,
        x: i16,
        y: i16,
        width: u32,
        height: u32,
    ) -> Result<(), FormaError> {
        self.create_window_inner(wid, x, y, width, height, true)
    }

    fn create_window_inner(
        &mut self,
        wid: u32,
        x: i16,
        y: i16,
        width: u32,
        height: u32,
        override_redirect: bool,
    ) -> Result<(), FormaError> {
        let w = u16::try_from(width.max(1)).map_err(|_| invalid_op("window width exceeds u16"))?;
        let h =
            u16::try_from(height.max(1)).map_err(|_| invalid_op("window height exceeds u16"))?;
        let mut value_mask = CW_BACK_PIXEL | CW_BORDER_PIXEL | CW_EVENT_MASK;
        if override_redirect {
            value_mask |= CW_OVERRIDE_REDIRECT;
        }
        let value_count: u16 = if override_redirect { 4 } else { 3 };
        let event_mask = WINDOW_EVENT_MASK;
        let mut req = Vec::with_capacity(32 + usize::from(value_count) * 4);
        req.push(1); // CreateWindow
        req.push(self.setup.visual.root_depth);
        req.extend_from_slice(&(8u16 + value_count).to_le_bytes());
        req.extend_from_slice(&wid.to_le_bytes());
        req.extend_from_slice(&self.setup.root_window.to_le_bytes());
        req.extend_from_slice(&x.to_le_bytes());
        req.extend_from_slice(&y.to_le_bytes());
        req.extend_from_slice(&w.to_le_bytes());
        req.extend_from_slice(&h.to_le_bytes());
        req.extend_from_slice(&0u16.to_le_bytes()); // border_width
        req.extend_from_slice(&1u16.to_le_bytes()); // InputOutput
        req.extend_from_slice(&0u32.to_le_bytes()); // CopyFromParent
        req.extend_from_slice(&value_mask.to_le_bytes());
        // Values strictly follow ascending bit order of `value_mask`.
        req.extend_from_slice(&self.setup.black_pixel.to_le_bytes());
        req.extend_from_slice(&self.setup.black_pixel.to_le_bytes());
        if override_redirect {
            req.extend_from_slice(&1u32.to_le_bytes());
        }
        req.extend_from_slice(&event_mask.to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    pub(crate) fn delete_property(&mut self, window: u32, property: u32) -> Result<(), FormaError> {
        let mut req = [0u8; 12];
        req[0] = OP_DELETE_PROPERTY;
        req[2..4].copy_from_slice(&3u16.to_le_bytes());
        req[4..8].copy_from_slice(&window.to_le_bytes());
        req[8..12].copy_from_slice(&property.to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    pub(crate) fn grab_pointer(
        &mut self,
        grab_window: u32,
        event_mask: u16,
        time: u32,
    ) -> Result<(), FormaError> {
        let mut req = [0u8; 24];
        req[0] = OP_GRAB_POINTER;
        req[1] = 1; // owner_events = true
        req[2..4].copy_from_slice(&6u16.to_le_bytes());
        req[4..8].copy_from_slice(&grab_window.to_le_bytes());
        req[8..10].copy_from_slice(&event_mask.to_le_bytes());
        req[10] = 1; // pointer_mode = Async
        req[11] = 1; // keyboard_mode = Async
        req[20..24].copy_from_slice(&time.to_le_bytes());
        let seq = self.send_request(&req)?;
        let reply = self.read_reply_deadline(seq, Instant::now() + IO_TIMEOUT)?;
        if reply.get(1).copied() != Some(0) {
            return Err(invalid_op(format!(
                "X11 GrabPointer failed with status={}",
                reply.get(1).copied().unwrap_or(u8::MAX)
            )));
        }
        Ok(())
    }

    pub(crate) fn ungrab_pointer(&mut self, time: u32) -> Result<(), FormaError> {
        let mut req = [0u8; 8];
        req[0] = OP_UNGRAB_POINTER;
        req[2..4].copy_from_slice(&2u16.to_le_bytes());
        req[4..8].copy_from_slice(&time.to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    pub(crate) fn set_input_focus(&mut self, window: u32, time: u32) -> Result<(), FormaError> {
        let mut req = [0u8; 12];
        req[0] = OP_SET_INPUT_FOCUS;
        req[1] = 2; // RevertToParent
        req[2..4].copy_from_slice(&3u16.to_le_bytes());
        req[4..8].copy_from_slice(&window.to_le_bytes());
        req[8..12].copy_from_slice(&time.to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    pub(crate) fn create_gc(&mut self, gc_id: u32, drawable: u32) -> Result<(), FormaError> {
        let mut req = Vec::with_capacity(20);
        req.extend_from_slice(&[55, 0]);
        req.extend_from_slice(&5u16.to_le_bytes());
        req.extend_from_slice(&gc_id.to_le_bytes());
        req.extend_from_slice(&drawable.to_le_bytes());
        req.extend_from_slice(&GC_GRAPHICS_EXPOSURES.to_le_bytes());
        req.extend_from_slice(&0u32.to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    pub(crate) fn free_gc(&mut self, gc_id: u32) -> Result<(), FormaError> {
        let mut req = [0u8; 8];
        req[0] = 60;
        req[2..4].copy_from_slice(&2u16.to_le_bytes());
        req[4..8].copy_from_slice(&gc_id.to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    pub(crate) fn map_window(&mut self, wid: u32) -> Result<(), FormaError> {
        let mut req = [0u8; 8];
        req[0] = 8;
        req[2..4].copy_from_slice(&2u16.to_le_bytes());
        req[4..8].copy_from_slice(&wid.to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    pub(crate) fn destroy_window(&mut self, wid: u32) -> Result<(), FormaError> {
        let mut req = [0u8; 8];
        req[0] = 4;
        req[2..4].copy_from_slice(&2u16.to_le_bytes());
        req[4..8].copy_from_slice(&wid.to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    pub(crate) fn open_font(&mut self, fid: u32, name: &str) -> Result<u16, FormaError> {
        let bytes = name.as_bytes();
        let pad = pad4(bytes.len());
        let total = 12 + bytes.len() + pad;
        let words = u16::try_from(total / 4)
            .map_err(|_| invalid_op("X11 OpenFont request exceeds u16 length"))?;
        let name_len = u16::try_from(bytes.len())
            .map_err(|_| invalid_op("X11 OpenFont name exceeds u16 length"))?;
        let mut req = Vec::with_capacity(total);
        req.push(OP_OPEN_FONT);
        req.push(0);
        req.extend_from_slice(&words.to_le_bytes());
        req.extend_from_slice(&fid.to_le_bytes());
        req.extend_from_slice(&name_len.to_le_bytes());
        req.extend_from_slice(&0u16.to_le_bytes());
        req.extend_from_slice(bytes);
        req.resize(total, 0);
        self.send_request(&req)
    }

    pub(crate) fn close_font(&mut self, fid: u32) -> Result<(), FormaError> {
        let mut req = [0u8; 8];
        req[0] = OP_CLOSE_FONT;
        req[2..4].copy_from_slice(&2u16.to_le_bytes());
        req[4..8].copy_from_slice(&fid.to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    pub(crate) fn create_glyph_cursor(
        &mut self,
        cid: u32,
        font_id: u32,
        glyph: u16,
    ) -> Result<(), FormaError> {
        let mut req = [0u8; 32];
        req[0] = OP_CREATE_GLYPH_CURSOR;
        req[2..4].copy_from_slice(&8u16.to_le_bytes());
        req[4..8].copy_from_slice(&cid.to_le_bytes());
        req[8..12].copy_from_slice(&font_id.to_le_bytes());
        req[12..16].copy_from_slice(&font_id.to_le_bytes());
        req[16..18].copy_from_slice(&glyph.to_le_bytes());
        req[18..20].copy_from_slice(&glyph.saturating_add(1).to_le_bytes());
        // Foreground black (0,0,0), background white (0xFFFF,0xFFFF,0xFFFF).
        req[26..28].copy_from_slice(&0xFFFFu16.to_le_bytes());
        req[28..30].copy_from_slice(&0xFFFFu16.to_le_bytes());
        req[30..32].copy_from_slice(&0xFFFFu16.to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    pub(crate) fn free_cursor(&mut self, cid: u32) -> Result<(), FormaError> {
        let mut req = [0u8; 8];
        req[0] = OP_FREE_CURSOR;
        req[2..4].copy_from_slice(&2u16.to_le_bytes());
        req[4..8].copy_from_slice(&cid.to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    pub(crate) fn set_window_cursor_xid(&mut self, wid: u32, cid: u32) -> Result<(), FormaError> {
        let mut req = [0u8; 16];
        req[0] = OP_CHANGE_WINDOW_ATTRIBUTES;
        req[2..4].copy_from_slice(&4u16.to_le_bytes());
        req[4..8].copy_from_slice(&wid.to_le_bytes());
        req[8..12].copy_from_slice(&CW_CURSOR.to_le_bytes());
        req[12..16].copy_from_slice(&cid.to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    pub(crate) fn change_window_event_mask(
        &mut self,
        wid: u32,
        event_mask: u32,
    ) -> Result<(), FormaError> {
        let mut req = [0u8; 16];
        req[0] = OP_CHANGE_WINDOW_ATTRIBUTES;
        req[2..4].copy_from_slice(&4u16.to_le_bytes());
        req[4..8].copy_from_slice(&wid.to_le_bytes());
        req[8..12].copy_from_slice(&CW_EVENT_MASK.to_le_bytes());
        req[12..16].copy_from_slice(&event_mask.to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    pub(crate) fn configure_window_size(
        &mut self,
        wid: u32,
        width: u32,
        height: u32,
    ) -> Result<(), FormaError> {
        if width == 0 || height == 0 {
            return Err(invalid_op("resize dimensions must be non-zero"));
        }
        let w = u16::try_from(width).map_err(|_| invalid_op("resize width exceeds u16"))?;
        let h = u16::try_from(height).map_err(|_| invalid_op("resize height exceeds u16"))?;
        let mask = CONFIG_WIDTH | CONFIG_HEIGHT;
        let mut req = Vec::with_capacity(20);
        req.extend_from_slice(&[12, 0]);
        req.extend_from_slice(&5u16.to_le_bytes());
        req.extend_from_slice(&wid.to_le_bytes());
        req.extend_from_slice(&mask.to_le_bytes());
        req.extend_from_slice(&0u16.to_le_bytes());
        req.extend_from_slice(&u32::from(w).to_le_bytes());
        req.extend_from_slice(&u32::from(h).to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    pub(crate) fn change_property(
        &mut self,
        window: u32,
        property: u32,
        prop_type: u32,
        format: u8,
        data: &[u8],
    ) -> Result<(), FormaError> {
        let unit_bytes = match format {
            8 => 1usize,
            16 => 2usize,
            32 => 4usize,
            _ => return Err(invalid_op(format!("unsupported property format {format}"))),
        };
        if !data.len().is_multiple_of(unit_bytes) {
            return Err(invalid_op("property data length not aligned to format"));
        }
        let units = u32::try_from(data.len() / unit_bytes)
            .map_err(|_| invalid_op("property length exceeds u32"))?;
        let pad = pad4(data.len());
        let total = 24 + data.len() + pad;
        let len_words =
            u16::try_from(total / 4).map_err(|_| invalid_op("property request exceeds u16"))?;
        let mut req = Vec::with_capacity(total);
        req.extend_from_slice(&[18, 0]); // Replace
        req.extend_from_slice(&len_words.to_le_bytes());
        req.extend_from_slice(&window.to_le_bytes());
        req.extend_from_slice(&property.to_le_bytes());
        req.extend_from_slice(&prop_type.to_le_bytes());
        req.push(format);
        req.extend_from_slice(&[0u8; 3]);
        req.extend_from_slice(&units.to_le_bytes());
        req.extend_from_slice(data);
        req.resize(total, 0);
        let _ = self.send_request(&req)?;
        Ok(())
    }

    /// Sends `ChangeProperty` using `Replace` (mode 0) followed by `Append` (mode 2) chunks
    /// bounded by `self.setup.max_request_bytes` and aligned to `format` units.
    /// Always emits at least one `Replace` request even when `data` is empty.
    pub(crate) fn change_property_chunked(
        &mut self,
        window: u32,
        property: u32,
        prop_type: u32,
        format: u8,
        data: &[u8],
        max_wire_bytes: usize,
    ) -> Result<(), FormaError> {
        let unit_bytes = match format {
            8 => 1usize,
            16 => 2usize,
            32 => 4usize,
            _ => return Err(invalid_op(format!("unsupported property format {format}"))),
        };
        if data.len() > max_wire_bytes {
            return Err(invalid_op(format!(
                "property payload exceeds limit ({} > {max_wire_bytes})",
                data.len()
            )));
        }
        if !data.len().is_multiple_of(unit_bytes) {
            return Err(invalid_op("property data length not aligned to format"));
        }
        if self.setup.max_request_bytes < 28 {
            return Err(invalid_op(format!(
                "X11 max_request_bytes < 28 ({})",
                self.setup.max_request_bytes
            )));
        }
        let usable = self.setup.max_request_bytes.min(65_535 * 4) - 24;
        let max_chunk = (usable / unit_bytes) * unit_bytes;
        if max_chunk == 0 {
            return Err(invalid_op("X11 max_request_bytes too small for unit size"));
        }
        let send_chunk = |conn: &mut Self, mode: u8, chunk: &[u8]| -> Result<(), FormaError> {
            let units = u32::try_from(chunk.len() / unit_bytes)
                .map_err(|_| invalid_op("property length exceeds u32"))?;
            let pad = pad4(chunk.len());
            let total = 24 + chunk.len() + pad;
            let len_words =
                u16::try_from(total / 4).map_err(|_| invalid_op("property request exceeds u16"))?;
            let mut req = Vec::with_capacity(total);
            req.extend_from_slice(&[18, mode]);
            req.extend_from_slice(&len_words.to_le_bytes());
            req.extend_from_slice(&window.to_le_bytes());
            req.extend_from_slice(&property.to_le_bytes());
            req.extend_from_slice(&prop_type.to_le_bytes());
            req.push(format);
            req.extend_from_slice(&[0u8; 3]);
            req.extend_from_slice(&units.to_le_bytes());
            req.extend_from_slice(chunk);
            req.resize(total, 0);
            let _ = conn.send_request(&req)?;
            Ok(())
        };
        if data.is_empty() {
            return send_chunk(self, 0, &[]);
        }
        let mut offset = 0usize;
        while offset < data.len() {
            let end = (offset + max_chunk).min(data.len());
            let mode = if offset == 0 { 0 } else { 2 }; // Replace then Append
            send_chunk(self, mode, &data[offset..end])?;
            offset = end;
        }
        Ok(())
    }

    pub(crate) fn get_property(
        &mut self,
        delete: bool,
        window: u32,
        property: u32,
        prop_type: u32,
        long_offset: u32,
        long_length: u32,
    ) -> Result<PropertyReply, FormaError> {
        let mut req = Vec::with_capacity(24);
        req.push(20);
        req.push(u8::from(delete));
        req.extend_from_slice(&6u16.to_le_bytes());
        req.extend_from_slice(&window.to_le_bytes());
        req.extend_from_slice(&property.to_le_bytes());
        req.extend_from_slice(&prop_type.to_le_bytes());
        req.extend_from_slice(&long_offset.to_le_bytes());
        req.extend_from_slice(&long_length.to_le_bytes());
        let seq = self.send_request(&req)?;
        let reply = self.read_reply_deadline(seq, Instant::now() + IO_TIMEOUT)?;
        let format = reply[1];
        let actual_type = u32::from_le_bytes([reply[8], reply[9], reply[10], reply[11]]);
        let bytes_after = u32::from_le_bytes([reply[12], reply[13], reply[14], reply[15]]);
        let units = u32::from_le_bytes([reply[16], reply[17], reply[18], reply[19]]) as usize;
        let unit_size = match format {
            8 => 1usize,
            16 => 2usize,
            32 => 4usize,
            _ => 0usize,
        };
        let byte_len = units
            .checked_mul(unit_size)
            .ok_or_else(|| invalid_op("GetProperty byte length overflow"))?;
        if 32 + byte_len > reply.len() {
            return Err(invalid_op("GetProperty reply truncated"));
        }
        Ok(PropertyReply {
            prop_type: actual_type,
            bytes_after,
            value: reply[32..32 + byte_len].to_vec(),
        })
    }

    pub(crate) fn set_selection_owner(
        &mut self,
        owner: u32,
        selection: u32,
        time: u32,
    ) -> Result<(), FormaError> {
        let mut req = Vec::with_capacity(16);
        req.extend_from_slice(&[22, 0]);
        req.extend_from_slice(&4u16.to_le_bytes());
        req.extend_from_slice(&owner.to_le_bytes());
        req.extend_from_slice(&selection.to_le_bytes());
        req.extend_from_slice(&time.to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    pub(crate) fn convert_selection(
        &mut self,
        requestor: u32,
        selection: u32,
        target: u32,
        property: u32,
        time: u32,
    ) -> Result<(), FormaError> {
        let mut req = Vec::with_capacity(24);
        req.extend_from_slice(&[24, 0]);
        req.extend_from_slice(&6u16.to_le_bytes());
        req.extend_from_slice(&requestor.to_le_bytes());
        req.extend_from_slice(&selection.to_le_bytes());
        req.extend_from_slice(&target.to_le_bytes());
        req.extend_from_slice(&property.to_le_bytes());
        req.extend_from_slice(&time.to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    pub(crate) fn send_event(
        &mut self,
        destination: u32,
        event_mask: u32,
        event: &[u8; 32],
    ) -> Result<(), FormaError> {
        let mut req = Vec::with_capacity(44);
        req.extend_from_slice(&[25, 0]);
        req.extend_from_slice(&11u16.to_le_bytes());
        req.extend_from_slice(&destination.to_le_bytes());
        req.extend_from_slice(&event_mask.to_le_bytes());
        req.extend_from_slice(event);
        let _ = self.send_request(&req)?;
        Ok(())
    }

    /// X11 `TranslateCoordinates` (opcode 40): returns `(child, dst_x, dst_y)`.
    pub(crate) fn translate_coordinates(
        &mut self,
        src_window: u32,
        dst_window: u32,
        src_x: i16,
        src_y: i16,
    ) -> Result<(u32, i16, i16), FormaError> {
        let mut req = Vec::with_capacity(16);
        req.extend_from_slice(&[40, 0]);
        req.extend_from_slice(&4u16.to_le_bytes());
        req.extend_from_slice(&src_window.to_le_bytes());
        req.extend_from_slice(&dst_window.to_le_bytes());
        req.extend_from_slice(&src_x.to_le_bytes());
        req.extend_from_slice(&src_y.to_le_bytes());
        let seq = self.send_request(&req)?;
        let reply = self.read_reply_deadline(seq, Instant::now() + IO_TIMEOUT)?;
        if reply.len() < 20 {
            return Err(invalid_op("short X11 TranslateCoordinates reply"));
        }
        let child = u32::from_le_bytes([reply[12], reply[13], reply[14], reply[15]]);
        let dst_x = i16::from_le_bytes([reply[16], reply[17]]);
        let dst_y = i16::from_le_bytes([reply[18], reply[19]]);
        Ok((child, dst_x, dst_y))
    }

    pub(crate) fn get_keyboard_mapping(&mut self) -> Result<BTreeMap<u8, u32>, FormaError> {
        let first = self.setup.min_keycode;
        let last = self.setup.max_keycode;
        if last < first {
            return Ok(BTreeMap::new());
        }
        let count = last.saturating_sub(first).min(254) + 1;
        let mut req = [0u8; 8];
        req[0] = 101;
        req[2..4].copy_from_slice(&2u16.to_le_bytes());
        req[4] = first;
        req[5] = count;
        let seq = self.send_request(&req)?;
        let reply = self.read_reply_deadline(seq, Instant::now() + IO_TIMEOUT)?;
        let per_kc = usize::from(reply[1]);
        if per_kc == 0 {
            return Ok(BTreeMap::new());
        }
        let mut map = BTreeMap::new();
        let data = &reply[32..];
        for i in 0..usize::from(count) {
            let off = i.saturating_mul(per_kc).saturating_mul(4);
            if off + 4 > data.len() {
                break;
            }
            let sym = u32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]]);
            if sym != 0 {
                map.insert(first.saturating_add(i as u8), sym);
            }
        }
        Ok(map)
    }

    /// Subscribes `window` to RandR notifications (`RRSelectInput`, minor opcode `4`).
    pub(crate) fn randr_select_input(
        &mut self,
        window: u32,
        enable_mask: u16,
    ) -> Result<(), FormaError> {
        let Some(randr) = self.randr_ext else {
            return Ok(());
        };
        let mut req = [0u8; 12];
        req[0] = randr.major_opcode;
        req[1] = 4; // RRSelectInput
        req[2..4].copy_from_slice(&3u16.to_le_bytes());
        req[4..8].copy_from_slice(&window.to_le_bytes());
        req[8..10].copy_from_slice(&enable_mask.to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    /// Queries primary/active RandR output scale factor and CRTC mode refresh rate (Hz).
    pub(crate) fn query_randr_state(&mut self) -> RandrOutputState {
        let Some(randr) = self.randr_ext else {
            return RandrOutputState::default();
        };
        self.query_randr_output_state(randr.major_opcode)
            .unwrap_or_default()
    }

    pub(crate) fn fallback_screen_scale_factor(&self) -> f32 {
        let px = f32::from(self.setup.screen_width_px);
        let mm = f32::from(self.setup.screen_width_mm);
        if px > 0.0 && mm > 0.0 {
            ((px * 25.4 / mm) / 96.0).clamp(0.5, 4.0)
        } else {
            1.0
        }
    }

    fn query_randr_output_state(&mut self, major: u8) -> Result<RandrOutputState, FormaError> {
        let mut ver_req = [0u8; 12];
        ver_req[0] = major;
        ver_req[1] = 0; // QueryVersion
        ver_req[2..4].copy_from_slice(&3u16.to_le_bytes());
        ver_req[4..8].copy_from_slice(&1u32.to_le_bytes());
        ver_req[8..12].copy_from_slice(&5u32.to_le_bytes());
        let seq = self.send_request(&ver_req)?;
        let ver_rep = self.read_reply_deadline(seq, Instant::now() + IO_TIMEOUT)?;
        if ver_rep.len() < 16 {
            return Ok(RandrOutputState::default());
        }
        let srv_major = u32::from_le_bytes([ver_rep[8], ver_rep[9], ver_rep[10], ver_rep[11]]);
        let srv_minor = u32::from_le_bytes([ver_rep[12], ver_rep[13], ver_rep[14], ver_rep[15]]);
        if srv_major < 1 || (srv_major == 1 && srv_minor < 2) {
            return Ok(RandrOutputState::default());
        }

        let has_randr_13 = srv_major > 1 || srv_minor >= 3;
        let res_rep = if has_randr_13 {
            match self.randr_get_screen_resources(major, 25) {
                Ok(rep) => rep,
                Err(_) => self.randr_get_screen_resources(major, 8)?,
            }
        } else {
            self.randr_get_screen_resources(major, 8)?
        };
        if res_rep.len() < 32 {
            return Ok(RandrOutputState::default());
        }

        let num_crtcs = usize::from(u16::from_le_bytes([res_rep[16], res_rep[17]]));
        let num_outputs = usize::from(u16::from_le_bytes([res_rep[18], res_rep[19]]));
        let num_modes = usize::from(u16::from_le_bytes([res_rep[20], res_rep[21]]));
        let Some(crtcs_bytes) = num_crtcs.checked_mul(4) else {
            return Ok(RandrOutputState::default());
        };
        let Some(outputs_off) = 32usize.checked_add(crtcs_bytes) else {
            return Ok(RandrOutputState::default());
        };
        let Some(outputs_bytes) = num_outputs.checked_mul(4) else {
            return Ok(RandrOutputState::default());
        };
        let Some(modes_off) = outputs_off.checked_add(outputs_bytes) else {
            return Ok(RandrOutputState::default());
        };

        let mut mode_refresh: BTreeMap<u32, f32> = BTreeMap::new();
        for i in 0..num_modes {
            let Some(rel) = i.checked_mul(32) else {
                break;
            };
            let Some(off) = modes_off.checked_add(rel) else {
                break;
            };
            let Some(end) = off.checked_add(32) else {
                break;
            };
            if end > res_rep.len() {
                break;
            }
            let mode_id = u32::from_le_bytes([
                res_rep[off],
                res_rep[off + 1],
                res_rep[off + 2],
                res_rep[off + 3],
            ]);
            let dot_clock = u32::from_le_bytes([
                res_rep[off + 8],
                res_rep[off + 9],
                res_rep[off + 10],
                res_rep[off + 11],
            ]);
            let h_total = u16::from_le_bytes([res_rep[off + 16], res_rep[off + 17]]);
            let v_total = u16::from_le_bytes([res_rep[off + 24], res_rep[off + 25]]);
            let mode_flags = u32::from_le_bytes([
                res_rep[off + 28],
                res_rep[off + 29],
                res_rep[off + 30],
                res_rep[off + 31],
            ]);
            if let Some(hz) = compute_mode_refresh_hz(dot_clock, h_total, v_total, mode_flags) {
                mode_refresh.insert(mode_id, hz);
            }
        }

        let primary_output = if has_randr_13 {
            self.randr_get_output_primary(major)
        } else {
            None
        };
        let mut candidates: Vec<u32> = Vec::with_capacity(num_outputs.saturating_add(1));
        if let Some(primary) = primary_output {
            candidates.push(primary);
        }
        for i in 0..num_outputs {
            let Some(rel) = i.checked_mul(4) else {
                break;
            };
            let Some(off) = outputs_off.checked_add(rel) else {
                break;
            };
            let Some(end) = off.checked_add(4) else {
                break;
            };
            if end > res_rep.len() {
                break;
            }
            let output = u32::from_le_bytes([
                res_rep[off],
                res_rep[off + 1],
                res_rep[off + 2],
                res_rep[off + 3],
            ]);
            if !candidates.contains(&output) {
                candidates.push(output);
            }
        }

        let mut monitors = Vec::new();
        for output in candidates {
            let mut out_req = [0u8; 12];
            out_req[0] = major;
            out_req[1] = 9; // GetOutputInfo
            out_req[2..4].copy_from_slice(&3u16.to_le_bytes());
            out_req[4..8].copy_from_slice(&output.to_le_bytes());
            out_req[8..12].copy_from_slice(&0u32.to_le_bytes());
            let oseq = self.send_request(&out_req)?;
            let Ok(orep) = self.read_reply_deadline(oseq, Instant::now() + IO_TIMEOUT) else {
                continue;
            };
            if orep.len() < 25 || orep[1] != 0 || orep[24] != 0 {
                continue;
            }
            let crtc = u32::from_le_bytes([orep[12], orep[13], orep[14], orep[15]]);
            let mm_w = u32::from_le_bytes([orep[16], orep[17], orep[18], orep[19]]);
            if crtc == 0 || mm_w == 0 {
                continue;
            }
            let mut crtc_req = [0u8; 12];
            crtc_req[0] = major;
            crtc_req[1] = 20; // GetCrtcInfo
            crtc_req[2..4].copy_from_slice(&3u16.to_le_bytes());
            crtc_req[4..8].copy_from_slice(&crtc.to_le_bytes());
            crtc_req[8..12].copy_from_slice(&0u32.to_le_bytes());
            let cseq = self.send_request(&crtc_req)?;
            let Ok(crep) = self.read_reply_deadline(cseq, Instant::now() + IO_TIMEOUT) else {
                continue;
            };
            if crep.len() < 24 || crep[1] != 0 {
                continue;
            }
            let crtc_x = i16::from_le_bytes([crep[12], crep[13]]);
            let crtc_y = i16::from_le_bytes([crep[14], crep[15]]);
            let crtc_w = u16::from_le_bytes([crep[16], crep[17]]);
            let crtc_h = u16::from_le_bytes([crep[18], crep[19]]);
            let mode_id = u32::from_le_bytes([crep[20], crep[21], crep[22], crep[23]]);
            if crtc_w > 0 && crtc_h > 0 {
                let dpi = f32::from(crtc_w) * 25.4 / (mm_w as f32);
                monitors.push(RandrMonitor {
                    output_id: output,
                    x: i32::from(crtc_x),
                    y: i32::from(crtc_y),
                    width: u32::from(crtc_w),
                    height: u32::from(crtc_h),
                    scale_factor: (dpi / 96.0).clamp(0.5, 4.0),
                    refresh_hz: mode_refresh.get(&mode_id).copied(),
                    is_primary: primary_output == Some(output),
                });
            }
        }
        let default_mon = monitors
            .iter()
            .find(|m| m.is_primary)
            .or_else(|| monitors.first())
            .copied();
        Ok(RandrOutputState {
            scale_factor: default_mon.map(|m| m.scale_factor),
            refresh_hz: default_mon.and_then(|m| m.refresh_hz),
            monitors,
        })
    }

    fn randr_get_output_primary(&mut self, major: u8) -> Option<u32> {
        let mut req = [0u8; 8];
        req[0] = major;
        req[1] = 31; // RRGetOutputPrimary
        req[2..4].copy_from_slice(&2u16.to_le_bytes());
        req[4..8].copy_from_slice(&self.setup.root_window.to_le_bytes());
        let seq = self.send_request(&req).ok()?;
        let rep = self
            .read_reply_deadline(seq, Instant::now() + IO_TIMEOUT)
            .ok()?;
        if rep.len() < 12 {
            return None;
        }
        let output = u32::from_le_bytes([rep[8], rep[9], rep[10], rep[11]]);
        (output != 0).then_some(output)
    }

    fn randr_get_screen_resources(&mut self, major: u8, minor: u8) -> Result<Vec<u8>, FormaError> {
        let mut req = [0u8; 8];
        req[0] = major;
        req[1] = minor;
        req[2..4].copy_from_slice(&2u16.to_le_bytes());
        req[4..8].copy_from_slice(&self.setup.root_window.to_le_bytes());
        let seq = self.send_request(&req)?;
        self.read_reply_deadline(seq, Instant::now() + IO_TIMEOUT)
    }

    /// Probes `XInputExtension` (>= 2.1 for smooth scroll; >= 2.2 for direct touch).
    pub(crate) fn init_xinput2(&mut self) -> Option<(ExtensionInfo, XiDeviceCaps)> {
        let ext = self.query_extension("XInputExtension").ok().flatten()?;
        let mut ver_req = [0u8; 8];
        ver_req[0] = ext.major_opcode;
        ver_req[1] = 47; // XIQueryVersion
        ver_req[2..4].copy_from_slice(&2u16.to_le_bytes());
        ver_req[4..6].copy_from_slice(&2u16.to_le_bytes()); // client major 2
        ver_req[6..8].copy_from_slice(&2u16.to_le_bytes()); // client minor 2
        let vseq = self.send_request(&ver_req).ok()?;
        let vrep = self
            .read_reply_deadline(vseq, Instant::now() + IO_TIMEOUT)
            .ok()?;
        if vrep.len() < 12 {
            return None;
        }
        let srv_major = u16::from_le_bytes([vrep[8], vrep[9]]);
        let srv_minor = u16::from_le_bytes([vrep[10], vrep[11]]);
        if (srv_major, srv_minor) < (2, 1) {
            return None;
        }
        let touch_supported = (srv_major, srv_minor) >= (2, 2);

        let mut dev_req = [0u8; 8];
        dev_req[0] = ext.major_opcode;
        dev_req[1] = 48; // XIQueryDevice
        dev_req[2..4].copy_from_slice(&2u16.to_le_bytes());
        dev_req[4..6].copy_from_slice(&0u16.to_le_bytes()); // XIAllDevices
        let dseq = self.send_request(&dev_req).ok()?;
        let drep = self
            .read_reply_deadline(dseq, Instant::now() + IO_TIMEOUT)
            .ok()?;
        let caps = parse_xi2_device_caps(&drep, (srv_major, srv_minor), touch_supported);
        self.xi2_ext = Some(ext);
        Some((ext, caps))
    }

    /// Sends `XISelectEvents` (minor `46`) for `XIAllMasterDevices` (`1`) on `window`.
    pub(crate) fn xi_select_events(
        &mut self,
        xi_major: u8,
        window: u32,
        mask_bits: u32,
    ) -> Result<(), FormaError> {
        let mut req = [0u8; 20];
        req[0] = xi_major;
        req[1] = 46; // XISelectEvents
        req[2..4].copy_from_slice(&5u16.to_le_bytes());
        req[4..8].copy_from_slice(&window.to_le_bytes());
        req[8..10].copy_from_slice(&1u16.to_le_bytes()); // num_masks = 1
        req[10..12].copy_from_slice(&0u16.to_le_bytes()); // pad = 0
        req[12..14].copy_from_slice(&1u16.to_le_bytes()); // deviceid = XIAllMasterDevices
        req[14..16].copy_from_slice(&1u16.to_le_bytes()); // mask_len = 1 word
        req[16..20].copy_from_slice(&mask_bits.to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    pub(crate) fn send_shm_attach(&mut self, shmseg: u32, shmid: u32) -> Result<u16, FormaError> {
        let shm = self
            .shm_ext
            .ok_or_else(|| capability_denied(EXT, "MIT-SHM extension unavailable"))?;
        let mut req = [0u8; 16];
        req[0] = shm.major_opcode;
        req[1] = 1; // Attach
        req[2..4].copy_from_slice(&4u16.to_le_bytes());
        req[4..8].copy_from_slice(&shmseg.to_le_bytes());
        req[8..12].copy_from_slice(&shmid.to_le_bytes());
        req[12] = 0; // read_only = false
        self.send_request(&req)
    }

    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    pub(crate) fn send_shm_detach(&mut self, shmseg: u32) -> Result<(), FormaError> {
        let Some(shm) = self.shm_ext else {
            return Ok(());
        };
        let mut req = [0u8; 8];
        req[0] = shm.major_opcode;
        req[1] = 2; // Detach
        req[2..4].copy_from_slice(&2u16.to_le_bytes());
        req[4..8].copy_from_slice(&shmseg.to_le_bytes());
        let _ = self.send_request(&req)?;
        Ok(())
    }

    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn send_shm_put_image(
        &mut self,
        drawable: u32,
        gc: u32,
        total_w: u16,
        total_h: u16,
        src_x: u16,
        src_y: u16,
        src_w: u16,
        src_h: u16,
        dst_x: i16,
        dst_y: i16,
        shmseg: u32,
    ) -> Result<(), FormaError> {
        let shm = self
            .shm_ext
            .ok_or_else(|| capability_denied(EXT, "MIT-SHM extension unavailable"))?;
        let mut req = [0u8; 40];
        req[0] = shm.major_opcode;
        req[1] = 3; // PutImage
        req[2..4].copy_from_slice(&10u16.to_le_bytes());
        req[4..8].copy_from_slice(&drawable.to_le_bytes());
        req[8..12].copy_from_slice(&gc.to_le_bytes());
        req[12..14].copy_from_slice(&total_w.to_le_bytes());
        req[14..16].copy_from_slice(&total_h.to_le_bytes());
        req[16..18].copy_from_slice(&src_x.to_le_bytes());
        req[18..20].copy_from_slice(&src_y.to_le_bytes());
        req[20..22].copy_from_slice(&src_w.to_le_bytes());
        req[22..24].copy_from_slice(&src_h.to_le_bytes());
        req[24..26].copy_from_slice(&dst_x.to_le_bytes());
        req[26..28].copy_from_slice(&dst_y.to_le_bytes());
        req[28] = self.setup.visual.root_depth;
        req[29] = 2; // ZPixmap
        req[30] = 1; // send_event
        req[32..36].copy_from_slice(&shmseg.to_le_bytes());
        req[36..40].copy_from_slice(&0u32.to_le_bytes()); // offset
        let _ = self.send_request(&req)?;
        Ok(())
    }

    /// Packs a clamped RGBA sub-rectangle into the server's visual 32bpp format and uploads it
    /// via row-banded or horizontally-tiled `PutImage` requests bounded by `max_request_bytes`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn put_image_rect(
        &mut self,
        drawable: u32,
        gc: u32,
        src_rgba: &[u8],
        frame_w: usize,
        x0: usize,
        y0: usize,
        x1: usize,
        y1: usize,
    ) -> Result<(), FormaError> {
        let rw = x1.saturating_sub(x0);
        let rh = y1.saturating_sub(y0);
        if rw == 0 || rh == 0 {
            return Ok(());
        }
        let max_bytes = self
            .setup
            .max_request_bytes
            .min(MAX_PUT_IMAGE_REQUEST_BYTES);
        if max_bytes < PUT_IMAGE_HEADER_BYTES + 4 {
            return Err(invalid_op(
                "X11 maximum_request_length too small for PutImage",
            ));
        }
        let max_payload = max_bytes - PUT_IMAGE_HEADER_BYTES;
        let row_bytes = rw
            .checked_mul(4)
            .ok_or_else(|| invalid_op("PutImage row_bytes overflow"))?;
        let visual = self.setup.visual;

        if row_bytes <= max_payload {
            let band_rows = (max_payload / row_bytes).max(1).min(rh);
            let mut y = y0;
            while y < y1 {
                let rows = band_rows.min(y1 - y);
                pack_rgba_subrect_to_visual(
                    src_rgba,
                    frame_w,
                    x0,
                    y,
                    rw,
                    rows,
                    visual,
                    &mut self.pack_row_scratch,
                    &mut self.pack_buf,
                )?;
                let req = encode_put_image(
                    drawable,
                    gc,
                    visual.root_depth,
                    rw,
                    rows,
                    x0,
                    y,
                    &self.pack_buf,
                )?;
                let _ = self.send_request(&req)?;
                y += rows;
            }
        } else {
            // Single row exceeds max request size: tile horizontally with height = 1.
            let tile_w = (max_payload / 4).max(1).min(rw);
            for y in y0..y1 {
                let mut x = x0;
                while x < x1 {
                    let w = tile_w.min(x1 - x);
                    pack_rgba_subrect_to_visual(
                        src_rgba,
                        frame_w,
                        x,
                        y,
                        w,
                        1,
                        visual,
                        &mut self.pack_row_scratch,
                        &mut self.pack_buf,
                    )?;
                    let req = encode_put_image(
                        drawable,
                        gc,
                        visual.root_depth,
                        w,
                        1,
                        x,
                        y,
                        &self.pack_buf,
                    )?;
                    let _ = self.send_request(&req)?;
                    x += w;
                }
            }
        }
        Ok(())
    }

    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    pub(crate) fn pack_row_into_slice(
        &mut self,
        src_rgba: &[u8],
        frame_w: usize,
        x0: usize,
        y: usize,
        width: usize,
        dst: &mut [u8],
    ) -> Result<(), FormaError> {
        pack_rgba_subrect_to_visual(
            src_rgba,
            frame_w,
            x0,
            y,
            width,
            1,
            self.setup.visual,
            &mut self.pack_row_scratch,
            &mut self.pack_buf,
        )?;
        let need = width
            .checked_mul(4)
            .ok_or_else(|| invalid_op("SHM row byte count overflow"))?;
        if dst.len() < need || self.pack_buf.len() < need {
            return Err(invalid_op("SHM destination row buffer too small"));
        }
        dst[..need].copy_from_slice(&self.pack_buf[..need]);
        Ok(())
    }

    /// Waits up to `deadline` for `expected_count` `ShmCompletion` events matching `shmseg`.
    /// Returns the number of completions still outstanding (`0` when all arrived).
    #[cfg(any(all(target_os = "linux", not(target_env = "ohos")), test))]
    pub(crate) fn wait_shm_completion(
        &mut self,
        shmseg: u32,
        expected_count: usize,
        deadline: Instant,
    ) -> usize {
        if expected_count == 0 {
            return 0;
        }
        let Some(shm) = self.shm_ext else {
            return 0;
        };
        let mut remaining = expected_count;
        let mut deferred: VecDeque<QueuedX11Event> = VecDeque::new();
        while remaining > 0 && Instant::now() < deadline {
            if self.drain_available_nonblocking().is_err() {
                return remaining;
            }
            while remaining > 0
                && let Some(ev) = self.pending_events.pop_front()
            {
                if let QueuedX11Event::Core(pkt) = ev
                    && is_shm_completion(&pkt, shm.first_event, shmseg)
                {
                    remaining = remaining.saturating_sub(1);
                    continue;
                }
                if deferred.len() >= MAX_PENDING_EVENTS {
                    let _ = deferred.pop_front();
                }
                deferred.push_back(ev);
            }
            if remaining > 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        for ev in deferred.into_iter().rev() {
            if self.pending_events.len() >= MAX_PENDING_EVENTS {
                let _ = self.pending_events.pop_back();
            }
            self.pending_events.push_front(ev);
        }
        remaining
    }

    /// Drains any queued `ShmCompletion` events matching `shmseg` without blocking,
    /// preserving all unrelated events in original order.
    #[cfg(any(all(target_os = "linux", not(target_env = "ohos")), test))]
    pub(crate) fn drain_shm_completions(&mut self, shmseg: u32) {
        let Some(shm) = self.shm_ext else {
            return;
        };
        if self.drain_available_nonblocking().is_err() {
            return;
        }
        self.pending_events.retain(|ev| {
            !matches!(ev, QueuedX11Event::Core(pkt) if is_shm_completion(pkt, shm.first_event, shmseg))
        });
    }
}

#[cfg(any(all(target_os = "linux", not(target_env = "ohos")), test))]
fn is_shm_completion(pkt: &[u8; 32], first_event: u8, shmseg: u32) -> bool {
    (pkt[0] & 0x7F) == first_event
        && u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]) == shmseg
}

fn compute_mode_refresh_hz(
    dot_clock: u32,
    h_total: u16,
    v_total: u16,
    mode_flags: u32,
) -> Option<f32> {
    let denom = u64::from(h_total).checked_mul(u64::from(v_total))?;
    if dot_clock == 0 || denom == 0 {
        return None;
    }
    let mut hz = f64::from(dot_clock) / (denom as f64);
    if (mode_flags & RR_INTERLACE_FLAG) != 0 {
        hz *= 2.0;
    }
    if (mode_flags & RR_DOUBLE_SCAN_FLAG) != 0 {
        hz *= 0.5;
    }
    crate::VsyncPacer::sanitize_refresh_hz(hz as f32)
}

fn parse_xi2_device_caps(reply: &[u8], version: (u16, u16), touch_supported: bool) -> XiDeviceCaps {
    let mut caps = XiDeviceCaps {
        scroll_axes: BTreeMap::new(),
        has_touch: false,
        version,
    };
    if reply.len() < 32 {
        return caps;
    }
    let num_devices = usize::from(u16::from_le_bytes([reply[8], reply[9]]));
    let mut off = 32usize;
    for _ in 0..num_devices {
        let Some(hdr_end) = off.checked_add(12) else {
            break;
        };
        if hdr_end > reply.len() {
            break;
        }
        let num_classes = usize::from(u16::from_le_bytes([reply[off + 6], reply[off + 7]]));
        let name_len = usize::from(u16::from_le_bytes([reply[off + 8], reply[off + 9]]));
        let Some(name_padded) = name_len.checked_add(pad4(name_len)) else {
            break;
        };
        let Some(classes_off) = hdr_end.checked_add(name_padded) else {
            break;
        };
        if classes_off > reply.len() {
            break;
        }
        off = classes_off;
        for _ in 0..num_classes {
            let Some(chdr_end) = off.checked_add(8) else {
                return caps;
            };
            if chdr_end > reply.len() {
                return caps;
            }
            let class_type = u16::from_le_bytes([reply[off], reply[off + 1]]);
            let class_words = usize::from(u16::from_le_bytes([reply[off + 2], reply[off + 3]]));
            let Some(class_bytes) = class_words.checked_mul(4) else {
                return caps;
            };
            if class_bytes < 8 {
                return caps;
            }
            let Some(class_end) = off.checked_add(class_bytes) else {
                return caps;
            };
            if class_end > reply.len() {
                return caps;
            }
            let source_id = u16::from_le_bytes([reply[off + 4], reply[off + 5]]);
            if class_type == 3 && class_bytes >= 24 {
                // XIScrollClass
                let number = u16::from_le_bytes([reply[off + 6], reply[off + 7]]);
                let scroll_type = u16::from_le_bytes([reply[off + 8], reply[off + 9]]);
                if let Some(increment) = decode_fp3232(&reply[off + 16..off + 24])
                    && increment != 0.0
                    && increment.is_finite()
                {
                    let horizontal = scroll_type == 2;
                    caps.scroll_axes.insert(
                        (source_id, number),
                        XiScrollAxis {
                            horizontal,
                            increment,
                        },
                    );
                }
            } else if class_type == 8 && touch_supported {
                // XITouchClass (strictly gated on XI >= 2.2)
                caps.has_touch = true;
            }
            off = class_end;
        }
    }
    caps
}

#[allow(clippy::too_many_arguments)]
fn encode_put_image(
    drawable: u32,
    gc: u32,
    depth: u8,
    width: usize,
    height: usize,
    dst_x: usize,
    dst_y: usize,
    data: &[u8],
) -> Result<Vec<u8>, FormaError> {
    let w = u16::try_from(width).map_err(|_| invalid_op("PutImage width exceeds u16"))?;
    let h = u16::try_from(height).map_err(|_| invalid_op("PutImage height exceeds u16"))?;
    let dx = i16::try_from(dst_x).map_err(|_| invalid_op("PutImage dst_x exceeds i16"))?;
    let dy = i16::try_from(dst_y).map_err(|_| invalid_op("PutImage dst_y exceeds i16"))?;
    let pad = pad4(data.len());
    let total = PUT_IMAGE_HEADER_BYTES + data.len() + pad;
    let len_words =
        u16::try_from(total / 4).map_err(|_| invalid_op("PutImage request exceeds u16"))?;
    let mut req = Vec::with_capacity(total);
    req.extend_from_slice(&[72, 2]); // PutImage, ZPixmap
    req.extend_from_slice(&len_words.to_le_bytes());
    req.extend_from_slice(&drawable.to_le_bytes());
    req.extend_from_slice(&gc.to_le_bytes());
    req.extend_from_slice(&w.to_le_bytes());
    req.extend_from_slice(&h.to_le_bytes());
    req.extend_from_slice(&dx.to_le_bytes());
    req.extend_from_slice(&dy.to_le_bytes());
    req.push(0); // left_pad
    req.push(depth);
    req.extend_from_slice(&0u16.to_le_bytes());
    req.extend_from_slice(data);
    req.resize(total, 0);
    Ok(req)
}

#[allow(clippy::too_many_arguments)]
fn pack_rgba_subrect_to_visual(
    src_rgba: &[u8],
    frame_w: usize,
    x0: usize,
    y0: usize,
    width: usize,
    height: usize,
    visual: VisualFormat,
    row_scratch: &mut Vec<u8>,
    out: &mut Vec<u8>,
) -> Result<(), FormaError> {
    if visual.bpp != 32 {
        return Err(capability_denied(
            EXT,
            format!(
                "unsupported X11 visual bpp={} (only 32bpp supported)",
                visual.bpp
            ),
        ));
    }
    if visual.red_mask == 0 || visual.green_mask == 0 || visual.blue_mask == 0 {
        return Err(capability_denied(
            EXT,
            "unsupported X11 visual with zero RGB masks",
        ));
    }
    let total_bytes = width
        .checked_mul(height)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| invalid_op("pixel pack buffer overflow"))?;
    out.clear();
    out.reserve(total_bytes);

    let fast_bgrx = visual.image_byte_order == 0
        && visual.red_mask == 0x00FF_0000
        && visual.green_mask == 0x0000_FF00
        && visual.blue_mask == 0x0000_00FF;

    for row in 0..height {
        let start_px = (y0 + row)
            .checked_mul(frame_w)
            .and_then(|r| r.checked_add(x0))
            .ok_or_else(|| invalid_op("pixel row index overflow"))?;
        let start = start_px
            .checked_mul(4)
            .ok_or_else(|| invalid_op("pixel byte offset overflow"))?;
        let row_bytes = width
            .checked_mul(4)
            .ok_or_else(|| invalid_op("pixel row length overflow"))?;
        let end = start
            .checked_add(row_bytes)
            .ok_or_else(|| invalid_op("pixel slice end overflow"))?;
        if end > src_rgba.len() {
            return Err(invalid_op("pixel source buffer out of bounds"));
        }
        let src_row = &src_rgba[start..end];
        if fast_bgrx {
            convert_rgba_to_bgra_opaque(src_row, row_scratch);
            out.extend_from_slice(row_scratch);
        } else {
            for px in src_row.as_chunks::<4>().0 {
                let packed = pack_channel(px[0], visual.red_mask)
                    | pack_channel(px[1], visual.green_mask)
                    | pack_channel(px[2], visual.blue_mask);
                if visual.image_byte_order == 0 {
                    out.extend_from_slice(&packed.to_le_bytes());
                } else {
                    out.extend_from_slice(&packed.to_be_bytes());
                }
            }
        }
    }
    Ok(())
}

fn pack_channel(val: u8, mask: u32) -> u32 {
    let shift = mask.trailing_zeros();
    let max_val = mask >> shift;
    if max_val == 0 {
        return 0;
    }
    let scaled = (u32::from(val) * max_val + 127) / 255;
    (scaled << shift) & mask
}

fn write_all_deadline(
    stream: &mut UnixStream,
    bytes: &[u8],
    deadline: Instant,
) -> Result<(), FormaError> {
    let mut off = 0usize;
    let mut sleep_ms = 1u64;
    while off < bytes.len() {
        match stream.write(&bytes[off..]) {
            Ok(0) => return Err(capability_denied(EXT, "X11 socket write closed")),
            Ok(n) => {
                off += n;
                sleep_ms = 1;
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(invalid_op("timed out writing to X11 socket"));
                }
                std::thread::sleep(Duration::from_millis(sleep_ms));
                sleep_ms = (sleep_ms + 1).min(5);
            }
            Err(e) => return Err(invalid_op(format!("X11 socket write error: {e}"))),
        }
    }
    Ok(())
}

fn read_exact_deadline(
    stream: &mut UnixStream,
    buf: &mut [u8],
    deadline: Instant,
) -> Result<(), FormaError> {
    let mut off = 0usize;
    while off < buf.len() {
        match stream.read(&mut buf[off..]) {
            Ok(0) => {
                return Err(capability_denied(
                    EXT,
                    "X11 server closed socket during setup",
                ));
            }
            Ok(n) => off += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(invalid_op("timed out reading X11 setup reply"));
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(e) => return Err(invalid_op(format!("X11 socket read error: {e}"))),
        }
    }
    Ok(())
}

fn parse_setup_body(body: &[u8], screen_num: usize) -> Result<SetupInfo, FormaError> {
    if body.len() < 32 {
        return Err(invalid_op("X11 setup body truncated"));
    }
    let resource_id_base = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
    let resource_id_mask = u32::from_le_bytes([body[8], body[9], body[10], body[11]]);
    let vendor_len = usize::from(u16::from_le_bytes([body[16], body[17]]));
    let max_req_words = usize::from(u16::from_le_bytes([body[18], body[19]]));
    let num_screens = usize::from(body[20]);
    let num_formats = usize::from(body[21]);
    let image_byte_order = body[22];
    let min_keycode = body[26];
    let max_keycode = body[27];

    if screen_num >= num_screens {
        return Err(capability_denied(
            EXT,
            format!("requested X11 screen {screen_num} out of range ({num_screens})"),
        ));
    }

    let mut off = 32 + vendor_len + pad4(vendor_len);
    let mut format_bpp: BTreeMap<u8, u8> = BTreeMap::new();
    for _ in 0..num_formats {
        if off + 8 > body.len() {
            return Err(invalid_op("X11 setup FORMAT truncated"));
        }
        format_bpp.insert(body[off], body[off + 1]);
        off += 8;
    }

    let mut selected: Option<SetupInfo> = None;
    for s_idx in 0..num_screens {
        if off + 40 > body.len() {
            return Err(invalid_op("X11 setup SCREEN truncated"));
        }
        let root_window =
            u32::from_le_bytes([body[off], body[off + 1], body[off + 2], body[off + 3]]);
        let black_pixel = u32::from_le_bytes([
            body[off + 12],
            body[off + 13],
            body[off + 14],
            body[off + 15],
        ]);
        let width_px = u16::from_le_bytes([body[off + 20], body[off + 21]]);
        let width_mm = u16::from_le_bytes([body[off + 24], body[off + 25]]);
        let root_visual = u32::from_le_bytes([
            body[off + 32],
            body[off + 33],
            body[off + 34],
            body[off + 35],
        ]);
        let root_depth = body[off + 38];
        let allowed_depths = usize::from(body[off + 39]);
        off += 40;

        let mut masks = (0u32, 0u32, 0u32);
        for _ in 0..allowed_depths {
            if off + 8 > body.len() {
                return Err(invalid_op("X11 setup DEPTH truncated"));
            }
            let num_visuals = usize::from(u16::from_le_bytes([body[off + 2], body[off + 3]]));
            off += 8;
            for _ in 0..num_visuals {
                if off + 24 > body.len() {
                    return Err(invalid_op("X11 setup VISUALTYPE truncated"));
                }
                let vid =
                    u32::from_le_bytes([body[off], body[off + 1], body[off + 2], body[off + 3]]);
                let class = body[off + 4];
                if vid == root_visual && (class == 4 || class == 5) {
                    let r = u32::from_le_bytes([
                        body[off + 8],
                        body[off + 9],
                        body[off + 10],
                        body[off + 11],
                    ]);
                    let g = u32::from_le_bytes([
                        body[off + 12],
                        body[off + 13],
                        body[off + 14],
                        body[off + 15],
                    ]);
                    let b = u32::from_le_bytes([
                        body[off + 16],
                        body[off + 17],
                        body[off + 18],
                        body[off + 19],
                    ]);
                    masks = (r, g, b);
                }
                off += 24;
            }
        }

        if s_idx == screen_num {
            let bpp = format_bpp.get(&root_depth).copied().unwrap_or(32);
            selected = Some(SetupInfo {
                resource_id_base,
                resource_id_mask,
                max_request_bytes: max_req_words.saturating_mul(4),
                min_keycode,
                max_keycode,
                root_window,
                black_pixel,
                screen_width_px: width_px,
                screen_width_mm: width_mm,
                visual: VisualFormat {
                    image_byte_order,
                    root_depth,
                    bpp,
                    root_visual,
                    red_mask: masks.0,
                    green_mask: masks.1,
                    blue_mask: masks.2,
                },
            });
        }
    }

    selected.ok_or_else(|| invalid_op("X11 setup missing selected screen"))
}
