//! macOS `WKWebView` / `IOSurface` hybrid native view host (`SPEC-V4-06-R1`, `PENDING-HARDWARE-MACOS-WEBKIT`).
//!
//! Pure geometry conversion (top-left → AppKit bottom-left Y-flip and scroll-clip hiding) compiles
//! and unit-tests on every non-`wasm32` target. Live AppKit / WebKit / IOSurface calls live strictly
//! inside `macos/ffi.rs` (`#[cfg(target_os = "macos")]`, guarded by `MainThreadMarker`).

use forma_kernel::{
    FormaError, HybridSurfaceHost, NativeViewId, NativeViewSlot, Rect, validate_native_view_slot,
};
#[cfg(not(target_os = "macos"))]
use forma_runtime::capability_denied;

use crate::hybrid::{ResolvedNativeGeometry, resolve_native_geometry};

#[cfg(not(target_os = "macos"))]
const EXT: &str = "hybrid.macos";

/// Resolved macOS AppKit/CALayer geometry (bottom-left Y-flipped relative to `container_height`).
#[derive(Clone, Debug, PartialEq)]
pub struct MacHybridGeometry {
    /// Bottom-left AppKit frame for the clipped container layer.
    pub visible_frame: Rect,
    /// Bottom-left AppKit frame for the inner rounded native view content.
    pub content_frame: Rect,
    /// Clamped corner radius in points (`masksToBounds = true` when `> 0.0`).
    pub corner_radius: f32,
    /// `CALayer.zPosition`.
    pub z_position: f32,
    /// `layer.isHidden`.
    pub hidden: bool,
}

/// Flip a top-left rect into AppKit bottom-left coordinates relative to `container_height`.
#[must_use]
pub fn macos_flip_rect(rect: Rect, container_height: f32) -> Rect {
    Rect {
        x: rect.x,
        y: container_height - rect.y - rect.height,
        width: rect.width,
        height: rect.height,
    }
}

/// Resolve top-left [`NativeViewSlot`] into AppKit/CALayer bottom-left geometry.
#[must_use]
pub fn resolve_macos_hybrid_geometry(
    slot: &NativeViewSlot,
    container_height: f32,
) -> MacHybridGeometry {
    let resolved: ResolvedNativeGeometry = resolve_native_geometry(slot);
    if resolved.hidden || !container_height.is_finite() || container_height < 0.0 {
        return MacHybridGeometry {
            visible_frame: Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            },
            content_frame: Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            },
            corner_radius: resolved.clip_radius,
            z_position: resolved.z_order as f32,
            hidden: true,
        };
    }
    MacHybridGeometry {
        visible_frame: macos_flip_rect(resolved.visible_rect, container_height),
        content_frame: Rect {
            x: resolved.bounds.x - resolved.visible_rect.x,
            y: (resolved.visible_rect.y + resolved.visible_rect.height)
                - (resolved.bounds.y + resolved.bounds.height),
            width: resolved.bounds.width,
            height: resolved.bounds.height,
        },
        corner_radius: resolved.clip_radius,
        z_position: resolved.z_order as f32,
        hidden: false,
    }
}

/// macOS `HybridSurfaceHost` backed by lazy-loaded `WebKit.framework` & `IOSurface.framework`.
///
/// Off-main-thread calls, missing frameworks, or non-macOS targets honestly return
/// [`FormaError::CapabilityDenied`].
#[derive(Debug)]
pub struct MacHybridSurfaceHost {
    container_height: f32,
    #[cfg(target_os = "macos")]
    layers: std::collections::BTreeMap<NativeViewId, super::ffi::MacHybridLayer>,
}

impl MacHybridSurfaceHost {
    /// Construct a host with the parent AppKit view height (points, finite `>= 0.0`).
    #[must_use]
    pub fn new(container_height: f32) -> Self {
        Self {
            container_height,
            #[cfg(target_os = "macos")]
            layers: std::collections::BTreeMap::new(),
        }
    }

    /// Update the parent AppKit view height used for Y-flipping frames.
    pub fn set_container_height(&mut self, container_height: f32) {
        self.container_height = container_height;
    }

    /// Resolve `slot` using the current container height.
    #[must_use]
    pub fn resolve(&self, slot: &NativeViewSlot) -> MacHybridGeometry {
        resolve_macos_hybrid_geometry(slot, self.container_height)
    }

    /// Whether `WebKit.framework` and `IOSurface.framework` are loadable on this host.
    #[must_use]
    pub fn frameworks_available(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            super::ffi::mac_hybrid_frameworks_available()
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }
}

impl HybridSurfaceHost for MacHybridSurfaceHost {
    fn mount(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        #[cfg(target_os = "macos")]
        {
            let geom = self.resolve(slot);
            let layer = super::ffi::mac_hybrid_mount(&geom)?;
            self.layers.insert(slot.view_id, layer);
            Ok(())
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = self.container_height;
            Err(capability_denied(
                EXT,
                "macOS WebKit/IOSurface host unavailable on this target",
            ))
        }
    }

    fn sync_geometry(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        #[cfg(target_os = "macos")]
        {
            let geom = self.resolve(slot);
            let Some(layer) = self.layers.get_mut(&slot.view_id) else {
                return Err(FormaError::StaleNode);
            };
            super::ffi::mac_hybrid_sync(layer, &geom)
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(capability_denied(
                EXT,
                "macOS WebKit/IOSurface host unavailable on this target",
            ))
        }
    }

    fn unmount(&mut self, view_id: NativeViewId) -> Result<(), FormaError> {
        if view_id.generation == 0 {
            return Err(FormaError::StaleNode);
        }
        #[cfg(target_os = "macos")]
        {
            let Some(layer) = self.layers.remove(&view_id) else {
                return Err(FormaError::StaleNode);
            };
            super::ffi::mac_hybrid_unmount(layer);
            Ok(())
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(FormaError::StaleNode)
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn macos_hybrid_geometry_flips_y_and_hides_scrolled_off() {
        let slot = NativeViewSlot {
            view_id: NativeViewId {
                index: 0,
                generation: 1,
            },
            rect: Rect {
                x: 20.0,
                y: 40.0,
                width: 200.0,
                height: 100.0,
            },
            clip_radius: 14.0,
            clip_rect: Some(Rect {
                x: 20.0,
                y: 60.0,
                width: 200.0,
                height: 100.0,
            }),
            z_order: 7,
            occluding_rects: Vec::new(),
        };
        let geom = resolve_macos_hybrid_geometry(&slot, 600.0);
        assert!(!geom.hidden);
        assert_eq!(geom.visible_frame.x, 20.0);
        assert_eq!(geom.visible_frame.y, 600.0 - 60.0 - 80.0);
        assert_eq!(geom.visible_frame.height, 80.0);
        assert_eq!(geom.content_frame.width, 200.0);
        assert_eq!(geom.content_frame.height, 100.0);
        assert_eq!(geom.corner_radius, 14.0);
        assert_eq!(geom.z_position, 7.0);

        let scrolled_off = NativeViewSlot {
            clip_rect: Some(Rect {
                x: 0.0,
                y: 300.0,
                width: 200.0,
                height: 50.0,
            }),
            ..slot
        };
        let hidden = resolve_macos_hybrid_geometry(&scrolled_off, 600.0);
        assert!(hidden.hidden);
        assert_eq!(hidden.visible_frame.width, 0.0);
        assert_eq!(hidden.visible_frame.height, 0.0);

        // Off-main-thread / non-macOS host must fail closed with CapabilityDenied.
        let mut host = MacHybridSurfaceHost::new(600.0);
        #[cfg(target_os = "macos")]
        if objc2::MainThreadMarker::new().is_none() {
            assert!(matches!(
                host.mount(&scrolled_off),
                Err(FormaError::CapabilityDenied { .. })
            ));
        }
        #[cfg(not(target_os = "macos"))]
        assert!(matches!(
            host.mount(&scrolled_off),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }
}
