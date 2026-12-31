//! Pure-Rust Linux X11 11.0 `XReparentWindow` / `ConfigureWindow` / `UnmapWindow` / `DestroyWindow`
//! / `QueryExtension("SHAPE")` / `ShapeRectangles` wire encoders and `HybridSurfaceHost`
//! (`SPEC-V4-06-R1`, `SPEC-V5-03-R4`, `PENDING-CI-REMOTE`).
//!
//! Zero `unsafe`; all opcodes compile and unit-test on every non-`wasm32`, non-OHOS host.

use std::collections::{BTreeMap, BTreeSet};

use forma_kernel::{
    FormaError, HybridSurfaceHost, NativeViewId, NativeViewSlot, Rect, validate_native_view_slot,
};
use forma_runtime::capability_denied;

use crate::hybrid::{ResolvedNativeGeometry, resolve_native_geometry};

const EXT: &str = "hybrid.x11";
const EXT_SHAPE: &str = "hybrid.x11.shape";

/// X11 11.0 `DestroyWindow` opcode (`4`).
pub const OP_DESTROY_WINDOW: u8 = 4;
/// X11 11.0 `ReparentWindow` opcode (`7`).
pub const OP_REPARENT_WINDOW: u8 = 7;
/// X11 11.0 `MapWindow` opcode (`8`).
pub const OP_MAP_WINDOW: u8 = 8;
/// X11 11.0 `UnmapWindow` opcode (`10`).
pub const OP_UNMAP_WINDOW: u8 = 10;
/// X11 11.0 `ConfigureWindow` opcode (`12`).
pub const OP_CONFIGURE_WINDOW: u8 = 12;
/// X11 core `QueryExtension` opcode (`98`).
pub const OP_QUERY_EXTENSION: u8 = 98;
/// Pre-encoded 16-byte `QueryExtension("SHAPE")` request (opcode `98`, length `4` dwords, LE).
pub const QUERY_EXTENSION_SHAPE_REQ: [u8; 16] = [
    OP_QUERY_EXTENSION,
    0,
    4,
    0,
    5,
    0,
    0,
    0,
    b'S',
    b'H',
    b'A',
    b'P',
    b'E',
    0,
    0,
    0,
];

/// X11 `SHAPE` extension `ShapeRectangles` minor opcode (`1`).
pub const SHAPE_OP_RECTANGLES: u8 = 1;
/// X11 `SHAPE` combine operation `Set` (`0`).
pub const SHAPE_SO_SET: u8 = 0;
/// X11 `SHAPE` combine operation `Union` (`1`).
pub const SHAPE_SO_UNION: u8 = 1;
/// X11 `SHAPE` combine operation `Subtract` (`3`).
pub const SHAPE_SO_SUBTRACT: u8 = 3;
/// X11 `SHAPE` destination kind `Bounding` (`0`, visual clip).
pub const SHAPE_SK_BOUNDING: u8 = 0;
/// X11 `SHAPE` destination kind `Clip` (`1`).
pub const SHAPE_SK_CLIP: u8 = 1;
/// X11 `SHAPE` destination kind `Input` (`2`, SHAPE 1.1 pointer hit-passthrough).
pub const SHAPE_SK_INPUT: u8 = 2;
/// Maximum `xRectangle` entries per `ShapeRectangles` packet
/// (`16 + 8 * 2046 = 16,384 B`, exact X11 core minimum `maximum-request-length`).
pub const MAX_SHAPE_RECTS_PER_PACKET: usize = 2046;

const CONFIG_X: u16 = 0x0001;
const CONFIG_Y: u16 = 0x0002;
const CONFIG_WIDTH: u16 = 0x0004;
const CONFIG_HEIGHT: u16 = 0x0008;
const CONFIG_STACK_MODE: u16 = 0x0040;
const STACK_ABOVE: u32 = 0;
const STACK_BELOW: u32 = 1;

/// X11 `xRectangle` wire record (8 bytes little-endian).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct X11ShapeRect {
    /// Child-local X origin.
    pub x: i16,
    /// Child-local Y origin.
    pub y: i16,
    /// Rectangle width in pixels.
    pub width: u16,
    /// Rectangle height in pixels.
    pub height: u16,
}

fn checked_f64_to_i16(value: f64) -> Option<i16> {
    if !value.is_finite() {
        return None;
    }
    let rounded = value.round();
    if rounded < f64::from(i16::MIN) || rounded > f64::from(i16::MAX) {
        return None;
    }
    i16::try_from(rounded as i64).ok()
}

fn checked_f64_to_u16(value: f64) -> Option<u16> {
    if !value.is_finite() {
        return None;
    }
    let rounded = value.round();
    if rounded < 0.0 || rounded > f64::from(u16::MAX) {
        return None;
    }
    u16::try_from(rounded as i64).ok()
}

fn checked_f64_to_nonzero_u16(value: f64) -> Option<u16> {
    checked_f64_to_u16(value).filter(|&v| v > 0)
}

fn rect_xywh_x11(rect: Rect) -> (i16, i16, u16, u16) {
    let x = rect
        .x
        .round()
        .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
    let y = rect
        .y
        .round()
        .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
    let w = rect.width.round().clamp(1.0, f32::from(u16::MAX)) as u16;
    let h = rect.height.round().clamp(1.0, f32::from(u16::MAX)) as u16;
    (x, y, w, h)
}

fn push_coalesced_band(bands: &mut Vec<X11ShapeRect>, x: i16, y: i16, width: u16, height: u16) {
    if height == 0 || width == 0 {
        return;
    }
    if let Some(last) = bands.last_mut()
        && last.x == x
        && last.width == width
        && i32::from(last.y) + i32::from(last.height) == i32::from(y)
        && let Some(merged_h) = last.height.checked_add(height)
    {
        last.height = merged_h;
        return;
    }
    bands.push(X11ShapeRect {
        x,
        y,
        width,
        height,
    });
}

/// Build rounded-rectangle scanline bands in child-local coords (`0..vis_w`, `0..vis_h`).
///
/// Anchors corner arcs to `bounds` (offset by `bounds - visible_rect`) and clips to `visible_rect`,
/// keeping partially clipped edges flat and unclipped corners rounded (exact parity with Web nested
/// `<div>` and `forma_kernel::hit_test_native_views`). Each integer scanline `y` is sampled at its
/// vertical center `y + 0.5`. Jumps directly across the flat middle band in O(1) and uses checked
/// `i16`/`u16` conversions so unrepresentable rows are dropped instead of clamped.
#[must_use]
pub fn build_x11_shape_rects(
    bounds: Rect,
    visible_rect: Rect,
    clip_radius: f32,
) -> Vec<X11ShapeRect> {
    if !bounds.x.is_finite()
        || !bounds.y.is_finite()
        || !bounds.width.is_finite()
        || !bounds.height.is_finite()
        || !visible_rect.x.is_finite()
        || !visible_rect.y.is_finite()
        || bounds.width <= 0.0
        || bounds.height <= 0.0
    {
        return Vec::new();
    }
    let (Some(vis_w), Some(vis_h)) = (
        checked_f64_to_nonzero_u16(f64::from(visible_rect.width)),
        checked_f64_to_nonzero_u16(f64::from(visible_rect.height)),
    ) else {
        return Vec::new();
    };
    let max_r = 0.5 * f64::from(bounds.width).min(f64::from(bounds.height));
    let rf = if clip_radius.is_finite() && clip_radius > 0.0 {
        f64::from(clip_radius).min(max_r)
    } else {
        0.0
    };
    if rf <= 0.0 {
        return vec![X11ShapeRect {
            x: 0,
            y: 0,
            width: vis_w,
            height: vis_h,
        }];
    }

    let bx0 = f64::from(bounds.x) - f64::from(visible_rect.x);
    let by0 = f64::from(bounds.y) - f64::from(visible_rect.y);
    let bw = f64::from(bounds.width);
    let bh = f64::from(bounds.height);
    let top_cy = by0 + rf;
    let bot_cy = by0 + bh - rf;
    let vis_w_f = f64::from(vis_w);
    let max_y = i32::from(vis_h) - 1;
    let i16_max_y = i32::from(i16::MAX);

    let mut bands = Vec::new();
    let mut y = 0i32;
    while y <= max_y && y <= i16_max_y {
        let sy = f64::from(y) + 0.5;
        if sy < by0 || sy > by0 + bh {
            y += 1;
            continue;
        }
        let (dx, band_end) = if sy < top_cy {
            let dy = top_cy - sy;
            (rf - (rf * rf - dy * dy).max(0.0).sqrt(), y)
        } else if sy > bot_cy {
            let dy = sy - bot_cy;
            (rf - (rf * rf - dy * dy).max(0.0).sqrt(), y)
        } else {
            let flat_end = ((bot_cy - 0.5).floor().min(f64::from(max_y)) as i32)
                .max(y)
                .min(i16_max_y);
            (0.0, flat_end)
        };

        let cx0 = (bx0 + dx).max(0.0).round();
        let cx1 = (bx0 + bw - dx).min(vis_w_f).round();
        if cx1 > cx0
            && let (Some(rx), Some(ry), Some(rw), Some(rh)) = (
                checked_f64_to_i16(cx0),
                i16::try_from(y).ok(),
                checked_f64_to_nonzero_u16(cx1 - cx0),
                u16::try_from(band_end - y + 1).ok(),
            )
        {
            push_coalesced_band(&mut bands, rx, ry, rw, rh);
        }
        y = band_end + 1;
    }
    bands
}

/// Convert validated `occluding_rects` (already clipped to `visible_rect`) into child-local rects,
/// dropping entries that round to zero width/height or fall outside X11 `i16`/`u16` wire bounds
/// rather than clamping positions to `32,767`.
#[must_use]
pub fn build_x11_occluder_rects(visible_rect: Rect, occluding_rects: &[Rect]) -> Vec<X11ShapeRect> {
    if !visible_rect.x.is_finite() || !visible_rect.y.is_finite() {
        return Vec::new();
    }
    let vx = f64::from(visible_rect.x);
    let vy = f64::from(visible_rect.y);
    let mut out = Vec::with_capacity(occluding_rects.len());
    for occ in occluding_rects {
        if !occ.x.is_finite()
            || !occ.y.is_finite()
            || !occ.width.is_finite()
            || !occ.height.is_finite()
            || occ.width <= 0.0
            || occ.height <= 0.0
        {
            continue;
        }
        if let (Some(x), Some(y), Some(width), Some(height)) = (
            checked_f64_to_i16(f64::from(occ.x) - vx),
            checked_f64_to_i16(f64::from(occ.y) - vy),
            checked_f64_to_nonzero_u16(f64::from(occ.width)),
            checked_f64_to_nonzero_u16(f64::from(occ.height)),
        ) {
            out.push(X11ShapeRect {
                x,
                y,
                width,
                height,
            });
        }
    }
    out
}

/// Encode X11 `SHAPE` `ShapeRectangles` (minor opcode `1`, `UnSorted = 0`, `16 + 8 * rects.len()` B LE).
///
/// Header layout (16 B = 4 dwords):
/// `[major, 1, len_lo, len_hi, op, dest_kind, 0 (UnSorted), 0, win_le(4), x_off_le(2), y_off_le(2)]`.
///
/// # Errors
/// Returns `FormaError::InvalidOperation` if `major_opcode < 128`, `op > 4`, `dest_kind > 2`,
/// or `rects.len() > MAX_SHAPE_RECTS_PER_PACKET`.
pub fn encode_shape_rectangles(
    major_opcode: u8,
    op: u8,
    dest_kind: u8,
    window: u32,
    x_offset: i16,
    y_offset: i16,
    rects: &[X11ShapeRect],
) -> Result<Vec<u8>, FormaError> {
    if major_opcode < 128 {
        return Err(FormaError::InvalidOperation {
            reason: format!("invalid X11 SHAPE major opcode {major_opcode} (must be >= 128)"),
        });
    }
    if op > 4 {
        return Err(FormaError::InvalidOperation {
            reason: format!("invalid X11 SHAPE combine op {op} (must be <= 4)"),
        });
    }
    if dest_kind > 2 {
        return Err(FormaError::InvalidOperation {
            reason: format!("invalid X11 SHAPE destination kind {dest_kind} (must be <= 2)"),
        });
    }
    if rects.len() > MAX_SHAPE_RECTS_PER_PACKET {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "X11 SHAPE packet exceeds MAX_SHAPE_RECTS_PER_PACKET ({} > {MAX_SHAPE_RECTS_PER_PACKET})",
                rects.len()
            ),
        });
    }
    let len_dwords =
        u16::try_from(4 + 2 * rects.len()).map_err(|_| FormaError::InvalidOperation {
            reason: String::from("X11 SHAPE packet length overflows u16"),
        })?;
    let mut pkt = Vec::with_capacity(16 + 8 * rects.len());
    pkt.push(major_opcode);
    pkt.push(SHAPE_OP_RECTANGLES);
    pkt.extend_from_slice(&len_dwords.to_le_bytes());
    pkt.push(op);
    pkt.push(dest_kind);
    pkt.push(0); // UnSorted
    pkt.push(0); // pad
    pkt.extend_from_slice(&window.to_le_bytes());
    pkt.extend_from_slice(&x_offset.to_le_bytes());
    pkt.extend_from_slice(&y_offset.to_le_bytes());
    for rect in rects {
        pkt.extend_from_slice(&rect.x.to_le_bytes());
        pkt.extend_from_slice(&rect.y.to_le_bytes());
        pkt.extend_from_slice(&rect.width.to_le_bytes());
        pkt.extend_from_slice(&rect.height.to_le_bytes());
    }
    Ok(pkt)
}

/// Encode X11 11.0 `ReparentWindow` (opcode `7`, length `4` dwords = 16 bytes, little-endian).
#[must_use]
pub fn encode_reparent_window(window: u32, parent: u32, x: i16, y: i16) -> [u8; 16] {
    let mut pkt = [0u8; 16];
    pkt[0] = OP_REPARENT_WINDOW;
    pkt[2..4].copy_from_slice(&4u16.to_le_bytes());
    pkt[4..8].copy_from_slice(&window.to_le_bytes());
    pkt[8..12].copy_from_slice(&parent.to_le_bytes());
    pkt[12..14].copy_from_slice(&x.to_le_bytes());
    pkt[14..16].copy_from_slice(&y.to_le_bytes());
    pkt
}

/// Encode X11 11.0 `MapWindow` (opcode `8`, length `2` dwords = 8 bytes).
#[must_use]
pub fn encode_map_window(window: u32) -> [u8; 8] {
    let mut pkt = [0u8; 8];
    pkt[0] = OP_MAP_WINDOW;
    pkt[2..4].copy_from_slice(&2u16.to_le_bytes());
    pkt[4..8].copy_from_slice(&window.to_le_bytes());
    pkt
}

/// Encode X11 11.0 `UnmapWindow` (opcode `10`, length `2` dwords = 8 bytes).
#[must_use]
pub fn encode_unmap_window(window: u32) -> [u8; 8] {
    let mut pkt = [0u8; 8];
    pkt[0] = OP_UNMAP_WINDOW;
    pkt[2..4].copy_from_slice(&2u16.to_le_bytes());
    pkt[4..8].copy_from_slice(&window.to_le_bytes());
    pkt
}

/// Encode X11 11.0 `DestroyWindow` (opcode `4`, length `2` dwords = 8 bytes).
#[must_use]
pub fn encode_destroy_window(window: u32) -> [u8; 8] {
    let mut pkt = [0u8; 8];
    pkt[0] = OP_DESTROY_WINDOW;
    pkt[2..4].copy_from_slice(&2u16.to_le_bytes());
    pkt[4..8].copy_from_slice(&window.to_le_bytes());
    pkt
}

/// Encode X11 11.0 `ConfigureWindow` (opcode `12`, `x/y/width/height/stack-mode`, length `8` dwords = 32 bytes).
#[must_use]
pub fn encode_configure_window(
    window: u32,
    x: i16,
    y: i16,
    width: u16,
    height: u16,
    stack_above: bool,
) -> [u8; 32] {
    let mask = CONFIG_X | CONFIG_Y | CONFIG_WIDTH | CONFIG_HEIGHT | CONFIG_STACK_MODE;
    let mut pkt = [0u8; 32];
    pkt[0] = OP_CONFIGURE_WINDOW;
    pkt[2..4].copy_from_slice(&8u16.to_le_bytes());
    pkt[4..8].copy_from_slice(&window.to_le_bytes());
    pkt[8..10].copy_from_slice(&mask.to_le_bytes());
    pkt[12..16].copy_from_slice(&(i32::from(x) as u32).to_le_bytes());
    pkt[16..20].copy_from_slice(&(i32::from(y) as u32).to_le_bytes());
    pkt[20..24].copy_from_slice(&u32::from(width).to_le_bytes());
    pkt[24..28].copy_from_slice(&u32::from(height).to_le_bytes());
    let stack = if stack_above {
        STACK_ABOVE
    } else {
        STACK_BELOW
    };
    pkt[28..32].copy_from_slice(&stack.to_le_bytes());
    pkt
}

/// Pure-Rust X11 `HybridSurfaceHost` speaking opcodes `4`, `7`, `8`, `10`, `12`, `98`, and
/// dynamically negotiated `SHAPE` `ShapeRectangles` over `UnixStream`.
#[derive(Debug)]
pub struct X11HybridSurfaceHost {
    parent_xid: u32,
    shape_ext_available: bool,
    shape_major_opcode: Option<u8>,
    shape_packets_sent: u64,
    child_xids: BTreeMap<NativeViewId, u32>,
    mounted_views: BTreeSet<NativeViewId>,
    shaped_views: BTreeSet<NativeViewId>,
    #[cfg(all(unix, not(target_env = "ohos"), feature = "linux-x11"))]
    stream: Option<std::os::unix::net::UnixStream>,
}

#[derive(Clone, Copy)]
struct ShapeWriteSpec {
    major_opcode: u8,
    child: u32,
    dest_kind: u8,
    initial_op: u8,
    follow_op: u8,
}

impl X11HybridSurfaceHost {
    /// Construct a disconnected X11 hybrid host.
    #[must_use]
    pub fn new(parent_xid: u32, shape_ext_available: bool) -> Self {
        Self {
            parent_xid,
            shape_ext_available,
            shape_major_opcode: None,
            shape_packets_sent: 0,
            child_xids: BTreeMap::new(),
            mounted_views: BTreeSet::new(),
            shaped_views: BTreeSet::new(),
            #[cfg(all(unix, not(target_env = "ohos"), feature = "linux-x11"))]
            stream: None,
        }
    }

    /// Record the server-assigned X11 `SHAPE` major opcode (`>= 128`), or clear availability if `< 128`.
    pub fn set_shape_major_opcode(&mut self, opcode: u8) {
        if opcode >= 128 {
            self.shape_ext_available = true;
            self.shape_major_opcode = Some(opcode);
        } else {
            self.shape_ext_available = false;
            self.shape_major_opcode = None;
        }
    }

    /// Whether the X11 `SHAPE` extension is currently marked available.
    #[must_use]
    pub const fn shape_ext_available(&self) -> bool {
        self.shape_ext_available
    }

    /// Dynamically resolved X11 `SHAPE` major opcode (`128..=255`), if known.
    #[must_use]
    pub const fn shape_major_opcode(&self) -> Option<u8> {
        self.shape_major_opcode
    }

    /// Number of `ShapeRectangles` packets successfully written to the X11 stream.
    #[must_use]
    pub const fn shape_packets_sent(&self) -> u64 {
        self.shape_packets_sent
    }

    /// Register a pre-created child XID for `view_id`.
    pub fn register_child_xid(&mut self, view_id: NativeViewId, child_xid: u32) {
        self.child_xids.insert(view_id, child_xid);
    }

    /// Attach a connected X11 `UnixStream` for live request transmission.
    #[cfg(all(unix, not(target_env = "ohos"), feature = "linux-x11"))]
    pub fn attach_stream(&mut self, stream: std::os::unix::net::UnixStream) {
        self.stream = Some(stream);
    }

    /// Query the connected X11 server for the `SHAPE` extension (`QueryExtension`, opcode `98`).
    ///
    /// Handles both blocking and `O_NONBLOCK` sockets (`WouldBlock` / `TimedOut` / `Interrupted`)
    /// against a 2 s deadline, restoring previous socket timeouts on exit and skipping up to 64
    /// asynchronous X11 events (`packet[0] >= 2`).
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if no stream is attached, or
    /// [`FormaError::Platform`] on transport failure, timeout, X11 error packet, non-empty reply
    /// tail, or invalid extension major opcode.
    #[cfg(all(unix, not(target_env = "ohos"), feature = "linux-x11"))]
    pub fn query_shape_extension(&mut self) -> Result<Option<u8>, FormaError> {
        use std::io::{ErrorKind, Read, Write};
        use std::time::{Duration, Instant};

        fn io_platform_err(context: &str, err: &std::io::Error) -> FormaError {
            FormaError::Platform {
                code: err
                    .raw_os_error()
                    .and_then(|c| u32::try_from(c).ok())
                    .unwrap_or(0),
                message: format!("{context}: {err}"),
            }
        }

        let Some(stream) = self.stream.as_mut() else {
            return Err(capability_denied(EXT, "X11 UnixStream not attached"));
        };
        let prev_read = stream.read_timeout().ok().flatten();
        let prev_write = stream.write_timeout().ok().flatten();
        let deadline = Instant::now() + Duration::from_secs(2);

        let result = (|| -> Result<Option<u8>, FormaError> {
            let mut written = 0usize;
            while written < QUERY_EXTENSION_SHAPE_REQ.len() {
                let now = Instant::now();
                if now >= deadline {
                    return Err(FormaError::Platform {
                        code: 0,
                        message: String::from("X11 QueryExtension(SHAPE) write timed out"),
                    });
                }
                let _ = stream.set_write_timeout(Some(deadline - now));
                match stream.write(&QUERY_EXTENSION_SHAPE_REQ[written..]) {
                    Ok(0) => {
                        return Err(FormaError::Platform {
                            code: 0,
                            message: String::from("X11 socket closed during QueryExtension write"),
                        });
                    }
                    Ok(n) => written += n,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e)
                        if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut =>
                    {
                        if Instant::now() >= deadline {
                            return Err(FormaError::Platform {
                                code: 0,
                                message: String::from("X11 QueryExtension(SHAPE) write timed out"),
                            });
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(e) => return Err(io_platform_err("X11 QueryExtension(SHAPE) write", &e)),
                }
            }

            let mut buf = [0u8; 32];
            for _ in 0..64 {
                let mut off = 0usize;
                while off < buf.len() {
                    let now = Instant::now();
                    if now >= deadline {
                        return Err(FormaError::Platform {
                            code: 0,
                            message: String::from("X11 QueryExtension(SHAPE) reply timed out"),
                        });
                    }
                    let _ = stream.set_read_timeout(Some(deadline - now));
                    match stream.read(&mut buf[off..]) {
                        Ok(0) => {
                            return Err(FormaError::Platform {
                                code: 0,
                                message: String::from(
                                    "X11 socket closed waiting for QueryExtension reply",
                                ),
                            });
                        }
                        Ok(n) => off += n,
                        Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(e)
                            if e.kind() == ErrorKind::WouldBlock
                                || e.kind() == ErrorKind::TimedOut =>
                        {
                            if Instant::now() >= deadline {
                                return Err(FormaError::Platform {
                                    code: 0,
                                    message: String::from(
                                        "X11 QueryExtension(SHAPE) reply timed out",
                                    ),
                                });
                            }
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        Err(e) => {
                            return Err(io_platform_err("X11 QueryExtension(SHAPE) read", &e));
                        }
                    }
                }
                match buf[0] {
                    0 => {
                        return Err(FormaError::Platform {
                            code: u32::from(buf[1]),
                            message: format!(
                                "X11 QueryExtension(SHAPE) error code={} major={} minor={}",
                                buf[1],
                                buf[10],
                                u16::from_le_bytes([buf[8], buf[9]])
                            ),
                        });
                    }
                    1 => {
                        let additional_data_len =
                            u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
                        if additional_data_len != 0 {
                            return Err(FormaError::Platform {
                                code: additional_data_len,
                                message: format!(
                                    "X11 QueryExtension(SHAPE) unexpected reply tail ({additional_data_len} dwords)"
                                ),
                            });
                        }
                        if buf[8] == 0 {
                            return Ok(None);
                        }
                        if buf[9] >= 128 {
                            return Ok(Some(buf[9]));
                        }
                        return Err(FormaError::Platform {
                            code: u32::from(buf[9]),
                            message: format!(
                                "X11 QueryExtension(SHAPE) returned invalid major opcode {}",
                                buf[9]
                            ),
                        });
                    }
                    _ => continue, // Async X11 event packet (code >= 2).
                }
            }
            Err(FormaError::Platform {
                code: 0,
                message: String::from(
                    "X11 QueryExtension(SHAPE) exceeded 64 async events without reply",
                ),
            })
        })();

        let _ = stream.set_read_timeout(prev_read);
        let _ = stream.set_write_timeout(prev_write);
        if let Ok(opt) = result {
            match opt {
                Some(opcode) => {
                    self.shape_ext_available = true;
                    self.shape_major_opcode = Some(opcode);
                }
                None => {
                    self.shape_ext_available = false;
                    self.shape_major_opcode = None;
                }
            }
        }
        result
    }

    fn prepare_shape_opcode(
        &self,
        resolved: &ResolvedNativeGeometry,
        was_shaped: bool,
    ) -> Result<Option<u8>, FormaError> {
        let needs_shape = resolved.clip_radius > 0.0 || !resolved.occluding_rects.is_empty();
        if needs_shape && !self.shape_ext_available {
            return Err(capability_denied(
                EXT_SHAPE,
                "X11 SHAPE extension required for rounded clip or occlusion holes",
            ));
        }
        if !needs_shape && !was_shaped {
            return Ok(None);
        }
        match self.shape_major_opcode {
            Some(op) if op >= 128 => Ok(Some(op)),
            _ => Err(capability_denied(
                EXT_SHAPE,
                "X11 SHAPE major opcode not resolved via QueryExtension",
            )),
        }
    }

    fn write_shape_chunks(
        &mut self,
        spec: ShapeWriteSpec,
        rects: &[X11ShapeRect],
        mark_shaped_view: Option<NativeViewId>,
    ) -> Result<(), FormaError> {
        if rects.is_empty() {
            let pkt = encode_shape_rectangles(
                spec.major_opcode,
                spec.initial_op,
                spec.dest_kind,
                spec.child,
                0,
                0,
                &[],
            )?;
            self.write_packet(&pkt)?;
            self.shape_packets_sent = self.shape_packets_sent.saturating_add(1);
            if let Some(view_id) = mark_shaped_view {
                self.shaped_views.insert(view_id);
            }
            return Ok(());
        }
        for (idx, chunk) in rects.chunks(MAX_SHAPE_RECTS_PER_PACKET).enumerate() {
            let op = if idx == 0 {
                spec.initial_op
            } else {
                spec.follow_op
            };
            let pkt = encode_shape_rectangles(
                spec.major_opcode,
                op,
                spec.dest_kind,
                spec.child,
                0,
                0,
                chunk,
            )?;
            self.write_packet(&pkt)?;
            self.shape_packets_sent = self.shape_packets_sent.saturating_add(1);
            if idx == 0
                && let Some(view_id) = mark_shaped_view
            {
                self.shaped_views.insert(view_id);
            }
        }
        Ok(())
    }

    fn emit_shape_for_resolved(
        &mut self,
        major_opcode: u8,
        view_id: NativeViewId,
        child: u32,
        resolved: &ResolvedNativeGeometry,
    ) -> Result<(), FormaError> {
        let base_rects =
            build_x11_shape_rects(resolved.bounds, resolved.visible_rect, resolved.clip_radius);
        let occ_rects = build_x11_occluder_rects(resolved.visible_rect, &resolved.occluding_rects);

        // Mark `shaped_views` strictly after the first `SK_BOUNDING` write succeeds (Ruling 4).
        self.write_shape_chunks(
            ShapeWriteSpec {
                major_opcode,
                child,
                dest_kind: SHAPE_SK_BOUNDING,
                initial_op: SHAPE_SO_SET,
                follow_op: SHAPE_SO_UNION,
            },
            &base_rects,
            Some(view_id),
        )?;
        if !base_rects.is_empty() && !occ_rects.is_empty() {
            self.write_shape_chunks(
                ShapeWriteSpec {
                    major_opcode,
                    child,
                    dest_kind: SHAPE_SK_BOUNDING,
                    initial_op: SHAPE_SO_SUBTRACT,
                    follow_op: SHAPE_SO_SUBTRACT,
                },
                &occ_rects,
                None,
            )?;
        }
        self.write_shape_chunks(
            ShapeWriteSpec {
                major_opcode,
                child,
                dest_kind: SHAPE_SK_INPUT,
                initial_op: SHAPE_SO_SET,
                follow_op: SHAPE_SO_UNION,
            },
            &base_rects,
            None,
        )?;
        if !base_rects.is_empty() && !occ_rects.is_empty() {
            self.write_shape_chunks(
                ShapeWriteSpec {
                    major_opcode,
                    child,
                    dest_kind: SHAPE_SK_INPUT,
                    initial_op: SHAPE_SO_SUBTRACT,
                    follow_op: SHAPE_SO_SUBTRACT,
                },
                &occ_rects,
                None,
            )?;
        }
        Ok(())
    }

    fn emit_shape_reset(
        &mut self,
        major_opcode: u8,
        child: u32,
        w: u16,
        h: u16,
    ) -> Result<(), FormaError> {
        let full = [X11ShapeRect {
            x: 0,
            y: 0,
            width: w,
            height: h,
        }];
        self.write_shape_chunks(
            ShapeWriteSpec {
                major_opcode,
                child,
                dest_kind: SHAPE_SK_BOUNDING,
                initial_op: SHAPE_SO_SET,
                follow_op: SHAPE_SO_SET,
            },
            &full,
            None,
        )?;
        self.write_shape_chunks(
            ShapeWriteSpec {
                major_opcode,
                child,
                dest_kind: SHAPE_SK_INPUT,
                initial_op: SHAPE_SO_SET,
                follow_op: SHAPE_SO_SET,
            },
            &full,
            None,
        )
    }

    fn write_packet(&mut self, bytes: &[u8]) -> Result<(), FormaError> {
        #[cfg(all(unix, not(target_env = "ohos"), feature = "linux-x11"))]
        {
            use std::io::Write;
            let Some(stream) = self.stream.as_mut() else {
                return Err(capability_denied(EXT, "X11 UnixStream not attached"));
            };
            stream.write_all(bytes).map_err(|e| FormaError::Platform {
                code: e
                    .raw_os_error()
                    .and_then(|c| u32::try_from(c).ok())
                    .unwrap_or(0),
                message: format!("X11 hybrid write failed: {e}"),
            })
        }
        #[cfg(not(all(unix, not(target_env = "ohos"), feature = "linux-x11")))]
        {
            let _ = bytes;
            Err(capability_denied(
                EXT,
                "X11 hybrid transport disabled on this target/feature",
            ))
        }
    }
}

impl HybridSurfaceHost for X11HybridSurfaceHost {
    fn mount(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        if self.mounted_views.contains(&slot.view_id) {
            return Err(FormaError::InvalidOperation {
                reason: String::from("native view already mounted on X11 host"),
            });
        }
        let resolved = resolve_native_geometry(slot);
        let was_shaped = self.shaped_views.contains(&slot.view_id);
        let shape_op = self.prepare_shape_opcode(&resolved, was_shaped)?;
        let Some(&child) = self.child_xids.get(&slot.view_id) else {
            return Err(capability_denied(
                EXT,
                "child XID not registered for NativeViewId",
            ));
        };
        if resolved.hidden {
            let reparent = encode_reparent_window(child, self.parent_xid, 0, 0);
            self.write_packet(&reparent)?;
            self.write_packet(&encode_unmap_window(child))?;
        } else {
            let (x, y, w, h) = rect_xywh_x11(resolved.visible_rect);
            let reparent = encode_reparent_window(child, self.parent_xid, x, y);
            self.write_packet(&reparent)?;
            let cfg = encode_configure_window(child, x, y, w, h, resolved.z_order >= 0);
            self.write_packet(&cfg)?;
            if let Some(op) = shape_op {
                if resolved.clip_radius > 0.0 || !resolved.occluding_rects.is_empty() {
                    self.emit_shape_for_resolved(op, slot.view_id, child, &resolved)?;
                } else {
                    self.emit_shape_reset(op, child, w, h)?;
                    self.shaped_views.remove(&slot.view_id);
                }
            }
            self.write_packet(&encode_map_window(child))?;
        }
        self.mounted_views.insert(slot.view_id);
        Ok(())
    }

    fn sync_geometry(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        if !self.mounted_views.contains(&slot.view_id) {
            return Err(FormaError::StaleNode);
        }
        let resolved = resolve_native_geometry(slot);
        let was_shaped = self.shaped_views.contains(&slot.view_id);
        let shape_op = self.prepare_shape_opcode(&resolved, was_shaped)?;
        let Some(&child) = self.child_xids.get(&slot.view_id) else {
            return Err(FormaError::StaleNode);
        };
        if resolved.hidden {
            // Retain `shaped_views` membership so unhiding as unshaped still resets the server mask.
            return self.write_packet(&encode_unmap_window(child));
        }
        let (x, y, w, h) = rect_xywh_x11(resolved.visible_rect);
        let cfg = encode_configure_window(child, x, y, w, h, resolved.z_order >= 0);
        self.write_packet(&cfg)?;
        if let Some(op) = shape_op {
            if resolved.clip_radius > 0.0 || !resolved.occluding_rects.is_empty() {
                self.emit_shape_for_resolved(op, slot.view_id, child, &resolved)?;
            } else {
                self.emit_shape_reset(op, child, w, h)?;
                self.shaped_views.remove(&slot.view_id);
            }
        }
        self.write_packet(&encode_map_window(child))
    }

    fn unmount(&mut self, view_id: NativeViewId) -> Result<(), FormaError> {
        if view_id.generation == 0 {
            return Err(FormaError::StaleNode);
        }
        let Some(&child) = self.child_xids.get(&view_id) else {
            return Err(FormaError::StaleNode);
        };
        self.write_packet(&encode_unmap_window(child))?;
        self.write_packet(&encode_destroy_window(child))?;
        self.child_xids.remove(&view_id);
        self.mounted_views.remove(&view_id);
        self.shaped_views.remove(&view_id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_kernel::Rect;

    use super::*;

    #[test]
    fn x11_reparent_configure_unmap_wire_bytes_exact() {
        let reparent = encode_reparent_window(0x0040_0002, 0x0020_0001, -12, 34);
        assert_eq!(reparent[0], 7);
        assert_eq!(u16::from_le_bytes([reparent[2], reparent[3]]), 4);
        assert_eq!(
            u32::from_le_bytes([reparent[4], reparent[5], reparent[6], reparent[7]]),
            0x0040_0002
        );
        assert_eq!(
            u32::from_le_bytes([reparent[8], reparent[9], reparent[10], reparent[11]]),
            0x0020_0001
        );
        assert_eq!(i16::from_le_bytes([reparent[12], reparent[13]]), -12);
        assert_eq!(i16::from_le_bytes([reparent[14], reparent[15]]), 34);

        let map = encode_map_window(0x0040_0002);
        assert_eq!(map[0], 8);
        assert_eq!(u16::from_le_bytes([map[2], map[3]]), 2);

        let unmap = encode_unmap_window(0x0040_0002);
        assert_eq!(unmap[0], 10);
        assert_eq!(u16::from_le_bytes([unmap[2], unmap[3]]), 2);

        let cfg = encode_configure_window(0x0040_0002, 10, 20, 320, 240, true);
        assert_eq!(cfg[0], 12);
        assert_eq!(u16::from_le_bytes([cfg[2], cfg[3]]), 8);
        assert_eq!(u16::from_le_bytes([cfg[8], cfg[9]]), 0x004F);
        assert_eq!(
            u32::from_le_bytes([cfg[20], cfg[21], cfg[22], cfg[23]]),
            320
        );
        assert_eq!(
            u32::from_le_bytes([cfg[24], cfg[25], cfg[26], cfg[27]]),
            240
        );
        assert_eq!(u32::from_le_bytes([cfg[28], cfg[29], cfg[30], cfg[31]]), 0);

        let destroy = encode_destroy_window(0x0040_0002);
        assert_eq!(destroy[0], 4);
        assert_eq!(u16::from_le_bytes([destroy[2], destroy[3]]), 2);

        // Rounded clip without X11 SHAPE extension returns honest CapabilityDenied.
        let mut host = X11HybridSurfaceHost::new(0x0020_0001, false);
        let slot = NativeViewSlot {
            view_id: NativeViewId {
                index: 0,
                generation: 1,
            },
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 100.0,
            },
            clip_radius: 8.0,
            clip_rect: None,
            z_order: 0,
            occluding_rects: Vec::new(),
        };
        assert!(matches!(
            host.mount(&slot),
            Err(FormaError::CapabilityDenied { extension, .. }) if extension == "hybrid.x11.shape"
        ));
    }

    #[test]
    fn x11_unmount_propagates_transport_error() {
        let mut host = X11HybridSurfaceHost::new(0x0020_0001, true);
        let id = NativeViewId {
            index: 0,
            generation: 1,
        };
        host.register_child_xid(id, 0x0040_0009);
        assert!(matches!(
            host.unmount(id),
            Err(FormaError::CapabilityDenied { extension, .. }) if extension == "hybrid.x11"
        ));
        // Child XID stays registered after failed transport so callers can retry teardown.
        assert!(matches!(
            host.unmount(id),
            Err(FormaError::CapabilityDenied { extension, .. }) if extension == "hybrid.x11"
        ));
    }

    #[test]
    fn x11_shape_rect_bands_keep_clipped_edge_flat_and_round_unclipped_corners() {
        let bounds = Rect {
            x: 20.0,
            y: 40.0,
            width: 100.0,
            height: 100.0,
        };
        let visible = Rect {
            x: 20.0,
            y: 80.0,
            width: 100.0,
            height: 60.0,
        };
        let bands = build_x11_shape_rects(bounds, visible, 12.0);
        assert!(!bands.is_empty());
        // Top clipped edge stays flat and full-width; flat middle band coalesced into one rect.
        assert_eq!(bands[0].x, 0);
        assert_eq!(bands[0].y, 0);
        assert_eq!(bands[0].width, 100);
        assert!(bands[0].height >= 40);
        // Bottom unclipped row is rounded (inset > 0 on both sides).
        let last = bands.last().copied().unwrap();
        assert_eq!(last.y + last.height as i16, 60);
        assert!(last.x > 0);
        assert!(last.width < 100);
        assert!(bands.len() <= MAX_SHAPE_RECTS_PER_PACKET);
        assert_eq!(MAX_SHAPE_RECTS_PER_PACKET, 2046);

        // Huge flat middle band skips directly in O(1) without blowing packet budget.
        let tall_bounds = Rect {
            x: 0.0,
            y: 0.0,
            width: 400.0,
            height: 10_000.0,
        };
        let tall_bands = build_x11_shape_rects(tall_bounds, tall_bounds, 12.0);
        assert!(tall_bands.len() < 40);

        // Checked encoding matches exact 16-byte LE header + 8-byte xRectangle payload.
        let rect = X11ShapeRect {
            x: -3,
            y: 5,
            width: 40,
            height: 20,
        };
        let pkt = encode_shape_rectangles(
            132,
            SHAPE_SO_SET,
            SHAPE_SK_BOUNDING,
            0x0040_0002,
            0,
            0,
            &[rect],
        )
        .unwrap();
        assert_eq!(pkt.len(), 24);
        assert_eq!(pkt[0], 132);
        assert_eq!(pkt[1], SHAPE_OP_RECTANGLES);
        assert_eq!(u16::from_le_bytes([pkt[2], pkt[3]]), 6);
        assert_eq!(pkt[4], SHAPE_SO_SET);
        assert_eq!(pkt[5], SHAPE_SK_BOUNDING);
        assert_eq!(pkt[6], 0); // UnSorted
        assert_eq!(
            u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]),
            0x0040_0002
        );
        assert_eq!(i16::from_le_bytes([pkt[16], pkt[17]]), -3);
        assert_eq!(i16::from_le_bytes([pkt[18], pkt[19]]), 5);
        assert_eq!(u16::from_le_bytes([pkt[20], pkt[21]]), 40);
        assert_eq!(u16::from_le_bytes([pkt[22], pkt[23]]), 20);

        assert!(
            encode_shape_rectangles(127, SHAPE_SO_SET, SHAPE_SK_BOUNDING, 1, 0, 0, &[]).is_err()
        );
        assert!(encode_shape_rectangles(132, 5, SHAPE_SK_BOUNDING, 1, 0, 0, &[]).is_err());
        assert!(encode_shape_rectangles(132, SHAPE_SO_SET, 3, 1, 0, 0, &[]).is_err());
        let too_many = vec![rect; MAX_SHAPE_RECTS_PER_PACKET + 1];
        assert!(
            encode_shape_rectangles(132, SHAPE_SO_SET, SHAPE_SK_BOUNDING, 1, 0, 0, &too_many)
                .is_err()
        );
        // Exact boundary 2046 * 8 + 16 = 16,384 B (X11 core minimum).
        let exact_max = vec![rect; MAX_SHAPE_RECTS_PER_PACKET];
        let max_pkt =
            encode_shape_rectangles(132, SHAPE_SO_UNION, SHAPE_SK_INPUT, 1, 0, 0, &exact_max)
                .unwrap();
        assert_eq!(max_pkt.len(), 16_384);
        assert_eq!(u16::from_le_bytes([max_pkt[2], max_pkt[3]]), 4096);
    }

    #[test]
    fn x11_shape_occluders_drop_zero_and_out_of_i16_range() {
        let visible = Rect {
            x: 10.0,
            y: 20.0,
            width: 200.0,
            height: 150.0,
        };
        let occluders = [
            // Valid interior occluder.
            Rect {
                x: 30.0,
                y: 50.0,
                width: 40.0,
                height: 25.0,
            },
            // Rounds to zero width.
            Rect {
                x: 30.0,
                y: 50.0,
                width: 0.4,
                height: 10.0,
            },
            // Out of i16 range: must be dropped rather than clamped to 32_767.
            Rect {
                x: 40_000.0,
                y: 50.0,
                width: 20.0,
                height: 20.0,
            },
            // Non-finite.
            Rect {
                x: f32::NAN,
                y: 50.0,
                width: 20.0,
                height: 20.0,
            },
        ];
        let built = build_x11_occluder_rects(visible, &occluders);
        assert_eq!(
            built,
            vec![X11ShapeRect {
                x: 20,
                y: 30,
                width: 40,
                height: 25,
            }]
        );
    }

    #[test]
    fn x11_shape_missing_opcode_and_occluder_without_ext_fail_closed() {
        let id = NativeViewId {
            index: 1,
            generation: 1,
        };
        let rounded_slot = NativeViewSlot {
            view_id: id,
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 80.0,
            },
            clip_radius: 10.0,
            clip_rect: None,
            z_order: 0,
            occluding_rects: Vec::new(),
        };
        // shape_ext_available == true without resolved opcode fails closed before any write.
        let mut no_opcode = X11HybridSurfaceHost::new(0x0020_0001, true);
        no_opcode.register_child_xid(id, 0x0040_0010);
        assert!(matches!(
            no_opcode.mount(&rounded_slot),
            Err(FormaError::CapabilityDenied { extension, .. }) if extension == "hybrid.x11.shape"
        ));
        assert_eq!(no_opcode.shape_packets_sent(), 0);

        // Occluders with clip_radius == 0.0 still require SHAPE.
        let occ_slot = NativeViewSlot {
            clip_radius: 0.0,
            occluding_rects: vec![Rect {
                x: 10.0,
                y: 10.0,
                width: 20.0,
                height: 20.0,
            }],
            ..rounded_slot
        };
        let mut no_ext = X11HybridSurfaceHost::new(0x0020_0001, false);
        no_ext.register_child_xid(id, 0x0040_0011);
        assert!(matches!(
            no_ext.mount(&occ_slot),
            Err(FormaError::CapabilityDenied { extension, .. }) if extension == "hybrid.x11.shape"
        ));
        assert_eq!(no_ext.shape_packets_sent(), 0);
    }

    #[cfg(all(unix, not(target_env = "ohos"), feature = "linux-x11"))]
    #[test]
    fn x11_shape_wire_query_mount_sync_reset_duplicate_and_unmount() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixStream;
        use std::thread;
        use std::time::Duration;

        fn parse_requests(stream: &mut UnixStream) -> Vec<(u8, Vec<u8>)> {
            stream
                .set_read_timeout(Some(Duration::from_millis(250)))
                .unwrap();
            let mut out = Vec::new();
            loop {
                let mut hdr = [0u8; 4];
                match stream.read_exact(&mut hdr) {
                    Ok(()) => {}
                    Err(_) => break,
                }
                let len_bytes = usize::from(u16::from_le_bytes([hdr[2], hdr[3]])) * 4;
                let mut pkt = vec![0u8; len_bytes];
                pkt[..4].copy_from_slice(&hdr);
                if len_bytes > 4 {
                    stream.read_exact(&mut pkt[4..]).unwrap();
                }
                out.push((pkt[0], pkt));
            }
            out
        }

        let (client, mut server) = UnixStream::pair().unwrap();
        // Exercise O_NONBLOCK socket handling inside `query_shape_extension` (Ruling 2).
        client.set_nonblocking(true).unwrap();

        let server_thread = thread::spawn(move || {
            server
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut q = [0u8; 16];
            server.read_exact(&mut q).unwrap();
            assert_eq!(q, QUERY_EXTENSION_SHAPE_REQ);
            // Send an async Expose event first to verify skipping non-reply packets.
            let mut async_ev = [0u8; 32];
            async_ev[0] = 12;
            server.write_all(&async_ev).unwrap();
            // Sleep briefly so client encounters WouldBlock on O_NONBLOCK socket.
            thread::sleep(Duration::from_millis(15));
            let mut reply = [0u8; 32];
            reply[0] = 1; // Reply
            reply[8] = 1; // present = true
            reply[9] = 132; // major_opcode = 132
            server.write_all(&reply).unwrap();
            parse_requests(&mut server)
        });

        let mut host = X11HybridSurfaceHost::new(0x0020_0001, false);
        host.attach_stream(client);
        assert_eq!(host.query_shape_extension().unwrap(), Some(132));
        assert!(host.shape_ext_available());
        assert_eq!(host.shape_major_opcode(), Some(132));

        let id = NativeViewId {
            index: 3,
            generation: 2,
        };
        host.register_child_xid(id, 0x0040_0033);

        // Hidden mount must NOT insert into `shaped_views` (Ruling 4).
        let hidden_id = NativeViewId {
            index: 4,
            generation: 1,
        };
        host.register_child_xid(hidden_id, 0x0040_0044);
        let hidden_slot = NativeViewSlot {
            view_id: hidden_id,
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 80.0,
                height: 60.0,
            },
            clip_radius: 10.0,
            clip_rect: Some(Rect {
                x: 500.0,
                y: 500.0,
                width: 20.0,
                height: 20.0,
            }),
            z_order: 0,
            occluding_rects: Vec::new(),
        };
        host.mount(&hidden_slot).unwrap();
        assert_eq!(host.shape_packets_sent(), 0);
        // Unhiding hidden_slot as unshaped must emit 0 SHAPE reset packets.
        host.sync_geometry(&NativeViewSlot {
            clip_radius: 0.0,
            clip_rect: None,
            ..hidden_slot
        })
        .unwrap();
        assert_eq!(host.shape_packets_sent(), 0);

        let rounded_occ = NativeViewSlot {
            view_id: id,
            rect: Rect {
                x: 20.0,
                y: 40.0,
                width: 120.0,
                height: 80.0,
            },
            clip_radius: 12.0,
            clip_rect: Some(Rect {
                x: 20.0,
                y: 60.0,
                width: 120.0,
                height: 60.0,
            }),
            z_order: 1,
            occluding_rects: vec![Rect {
                x: 40.0,
                y: 70.0,
                width: 30.0,
                height: 20.0,
            }],
        };
        host.mount(&rounded_occ).unwrap();
        assert_eq!(host.shape_packets_sent(), 4);

        // Duplicate mount rejected with InvalidOperation and zero extra packets.
        assert!(matches!(
            host.mount(&rounded_occ),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(host.shape_packets_sent(), 4);

        // Unmounted sync_geometry returns StaleNode.
        let unknown_id = NativeViewId {
            index: 99,
            generation: 1,
        };
        assert!(matches!(
            host.sync_geometry(&NativeViewSlot {
                view_id: unknown_id,
                ..rounded_occ.clone()
            }),
            Err(FormaError::StaleNode)
        ));

        // Transitioning shaped -> hidden keeps shaped_views membership; unhide unshaped resets mask.
        host.sync_geometry(&NativeViewSlot {
            clip_rect: Some(Rect {
                x: 900.0,
                y: 900.0,
                width: 10.0,
                height: 10.0,
            }),
            ..rounded_occ.clone()
        })
        .unwrap();
        assert_eq!(host.shape_packets_sent(), 4);

        let plain = NativeViewSlot {
            clip_radius: 0.0,
            occluding_rects: Vec::new(),
            ..rounded_occ
        };
        host.sync_geometry(&plain).unwrap();
        assert_eq!(host.shape_packets_sent(), 6);

        // Unknown and generation-0 unmount return StaleNode.
        assert!(matches!(
            host.unmount(unknown_id),
            Err(FormaError::StaleNode)
        ));
        assert!(matches!(
            host.unmount(NativeViewId {
                index: 3,
                generation: 0,
            }),
            Err(FormaError::StaleNode)
        ));
        host.unmount(id).unwrap();
        assert!(matches!(host.unmount(id), Err(FormaError::StaleNode)));

        drop(host);
        let pkts = server_thread.join().unwrap();
        let ops: Vec<u8> = pkts.iter().map(|(op, _)| *op).collect();
        // hidden mount: Reparent, Unmap
        // hidden unhide plain: Configure, Map (zero SHAPE reset!)
        // rounded_occ mount: Reparent, Configure, 4x SHAPE (SET/SUB BOUNDING, SET/SUB INPUT), Map
        // hide rounded_occ: Unmap
        // unhide plain reset: Configure, 2x SHAPE (SET BOUNDING, SET INPUT), Map
        // unmount: Unmap, Destroy
        assert_eq!(
            ops,
            vec![
                OP_REPARENT_WINDOW,
                OP_UNMAP_WINDOW,
                OP_CONFIGURE_WINDOW,
                OP_MAP_WINDOW,
                OP_REPARENT_WINDOW,
                OP_CONFIGURE_WINDOW,
                132,
                132,
                132,
                132,
                OP_MAP_WINDOW,
                OP_UNMAP_WINDOW,
                OP_CONFIGURE_WINDOW,
                132,
                132,
                OP_MAP_WINDOW,
                OP_UNMAP_WINDOW,
                OP_DESTROY_WINDOW,
            ]
        );
        let shape_meta: Vec<(u8, u8)> = pkts
            .iter()
            .filter(|(op, _)| *op == 132)
            .map(|(_, p)| (p[4], p[5]))
            .collect();
        assert_eq!(
            shape_meta,
            vec![
                (SHAPE_SO_SET, SHAPE_SK_BOUNDING),
                (SHAPE_SO_SUBTRACT, SHAPE_SK_BOUNDING),
                (SHAPE_SO_SET, SHAPE_SK_INPUT),
                (SHAPE_SO_SUBTRACT, SHAPE_SK_INPUT),
                (SHAPE_SO_SET, SHAPE_SK_BOUNDING),
                (SHAPE_SO_SET, SHAPE_SK_INPUT),
            ]
        );
    }
}
