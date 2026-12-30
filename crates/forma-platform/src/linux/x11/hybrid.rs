//! Pure-Rust Linux X11 11.0 `XReparentWindow` / `ConfigureWindow` / `UnmapWindow` / `DestroyWindow`
//! wire encoders and `HybridSurfaceHost` (`SPEC-V4-06-R1`, `PENDING-HARDWARE-X11-XVFB`).
//!
//! Zero `unsafe`; all opcodes compile and unit-test on every non-`wasm32`, non-OHOS host.

use std::collections::BTreeMap;

use forma_kernel::{
    FormaError, HybridSurfaceHost, NativeViewId, NativeViewSlot, validate_native_view_slot,
};
use forma_runtime::capability_denied;

use crate::hybrid::resolve_native_geometry;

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

const CONFIG_X: u16 = 0x0001;
const CONFIG_Y: u16 = 0x0002;
const CONFIG_WIDTH: u16 = 0x0004;
const CONFIG_HEIGHT: u16 = 0x0008;
const CONFIG_STACK_MODE: u16 = 0x0040;
const STACK_ABOVE: u32 = 0;
const STACK_BELOW: u32 = 1;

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

/// Pure-Rust X11 `HybridSurfaceHost` speaking opcodes `4`, `7`, `8`, `10`, `12` over `UnixStream`.
#[derive(Debug)]
pub struct X11HybridSurfaceHost {
    parent_xid: u32,
    shape_ext_available: bool,
    child_xids: BTreeMap<NativeViewId, u32>,
    #[cfg(all(unix, not(target_env = "ohos"), feature = "linux-x11"))]
    stream: Option<std::os::unix::net::UnixStream>,
}

impl X11HybridSurfaceHost {
    /// Construct a disconnected X11 hybrid host.
    #[must_use]
    pub fn new(parent_xid: u32, shape_ext_available: bool) -> Self {
        Self {
            parent_xid,
            shape_ext_available,
            child_xids: BTreeMap::new(),
            #[cfg(all(unix, not(target_env = "ohos"), feature = "linux-x11"))]
            stream: None,
        }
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
        let resolved = resolve_native_geometry(slot);
        if resolved.clip_radius > 0.0 && !self.shape_ext_available {
            return Err(capability_denied(
                EXT_SHAPE,
                "X11 SHAPE extension required for rounded native view clip",
            ));
        }
        let Some(&child) = self.child_xids.get(&slot.view_id) else {
            return Err(capability_denied(
                EXT,
                "child XID not registered for NativeViewId",
            ));
        };
        let x = resolved
            .visible_rect
            .x
            .round()
            .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
        let y = resolved
            .visible_rect
            .y
            .round()
            .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
        let reparent = encode_reparent_window(child, self.parent_xid, x, y);
        self.write_packet(&reparent)?;
        if resolved.hidden {
            self.write_packet(&encode_unmap_window(child))
        } else {
            self.write_packet(&encode_map_window(child))
        }
    }

    fn sync_geometry(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        let resolved = resolve_native_geometry(slot);
        if resolved.clip_radius > 0.0 && !self.shape_ext_available {
            return Err(capability_denied(
                EXT_SHAPE,
                "X11 SHAPE extension required for rounded native view clip",
            ));
        }
        let Some(&child) = self.child_xids.get(&slot.view_id) else {
            return Err(FormaError::StaleNode);
        };
        if resolved.hidden {
            return self.write_packet(&encode_unmap_window(child));
        }
        let x = resolved
            .visible_rect
            .x
            .round()
            .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
        let y = resolved
            .visible_rect
            .y
            .round()
            .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
        let w = resolved
            .visible_rect
            .width
            .round()
            .clamp(1.0, f32::from(u16::MAX)) as u16;
        let h = resolved
            .visible_rect
            .height
            .round()
            .clamp(1.0, f32::from(u16::MAX)) as u16;
        let cfg = encode_configure_window(child, x, y, w, h, resolved.z_order >= 0);
        self.write_packet(&cfg)?;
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
}
