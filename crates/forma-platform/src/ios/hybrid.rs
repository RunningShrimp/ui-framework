//! iOS `CVMetalTextureCache` / `WKWebView` hybrid native view host
//! (`SPEC-V4-06-R1`, `PENDING-HARDWARE-IOS-SIM`).
//!
//! Deliberately zero `objc2` dependency (matches `ios/ffi.rs`): live CoreVideo and exact typed
//! `objc_msgSend` runtime bindings live inside `ios/ffi.rs` (`#[cfg(target_os = "ios")]`).

use forma_kernel::{
    FormaError, HybridSurfaceHost, NativeViewId, NativeViewSlot, Rect, validate_native_view_slot,
};
use forma_runtime::capability_denied;

use crate::hybrid::resolve_native_geometry;

const EXT: &str = "hybrid.ios";

/// Resolved iOS `CALayer` / `CVMetalTextureCache` geometry descriptor.
#[derive(Clone, Debug, PartialEq)]
pub struct IosHybridGeometry {
    /// Clipped container frame in points.
    pub visible_frame: Rect,
    /// Inner content offset relative to `visible_frame`.
    pub content_offset: (f32, f32),
    /// Content size in points.
    pub content_size: (f32, f32),
    /// Clamped corner radius (`CALayer.cornerRadius`).
    pub corner_radius: f32,
    /// Stacking order (`CALayer.zPosition`).
    pub z_position: f32,
    /// Whether the native layer is hidden.
    pub hidden: bool,
}

/// Resolve [`NativeViewSlot`] into iOS container + rounded content geometry.
#[must_use]
pub fn resolve_ios_hybrid_geometry(slot: &NativeViewSlot) -> IosHybridGeometry {
    let resolved = resolve_native_geometry(slot);
    if resolved.hidden {
        return IosHybridGeometry {
            visible_frame: Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            },
            content_offset: (0.0, 0.0),
            content_size: (0.0, 0.0),
            corner_radius: resolved.clip_radius,
            z_position: resolved.z_order as f32,
            hidden: true,
        };
    }
    IosHybridGeometry {
        visible_frame: resolved.visible_rect,
        content_offset: (
            resolved.bounds.x - resolved.visible_rect.x,
            resolved.bounds.y - resolved.visible_rect.y,
        ),
        content_size: (resolved.bounds.width, resolved.bounds.height),
        corner_radius: resolved.clip_radius,
        z_position: resolved.z_order as f32,
        hidden: false,
    }
}

/// iOS `HybridSurfaceHost` backed by `CVMetalTextureCache` and pure C ObjC runtime.
#[derive(Debug, Default)]
pub struct IosHybridSurfaceHost {
    metal_device_attached: bool,
    views: std::collections::BTreeMap<NativeViewId, IosHybridGeometry>,
}

impl IosHybridSurfaceHost {
    /// Construct an iOS hybrid host (Metal device / UIView container initially detached).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether `WebKit.framework` and CoreVideo Metal cache symbols are available.
    #[must_use]
    pub fn runtime_available(&self) -> bool {
        #[cfg(target_os = "ios")]
        {
            super::ffi::ios_hybrid_runtime_available()
        }
        #[cfg(not(target_os = "ios"))]
        {
            false
        }
    }

    /// Whether a Metal device is attached for zero-copy `CVMetalTextureCache` import.
    #[must_use]
    pub const fn metal_device_attached(&self) -> bool {
        self.metal_device_attached
    }
}

impl HybridSurfaceHost for IosHybridSurfaceHost {
    fn mount(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        if !self.metal_device_attached || !self.runtime_available() {
            return Err(capability_denied(
                EXT,
                "PENDING-HARDWARE-IOS-SIM: CVMetalTextureCache/WKWebView requires iOS target, WebKit.framework, and Metal device",
            ));
        }
        self.views
            .insert(slot.view_id, resolve_ios_hybrid_geometry(slot));
        Ok(())
    }

    fn sync_geometry(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        if !self.views.contains_key(&slot.view_id) {
            return Err(FormaError::StaleNode);
        }
        if !self.metal_device_attached {
            return Err(capability_denied(EXT, "iOS Metal device not attached"));
        }
        self.views
            .insert(slot.view_id, resolve_ios_hybrid_geometry(slot));
        Ok(())
    }

    fn unmount(&mut self, view_id: NativeViewId) -> Result<(), FormaError> {
        if view_id.generation == 0 || self.views.remove(&view_id).is_none() {
            return Err(FormaError::StaleNode);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn ios_hybrid_cv_metal_cache_and_layer_gate_never_fakes_ok() {
        let mut host = IosHybridSurfaceHost::new();
        let slot = NativeViewSlot {
            view_id: NativeViewId {
                index: 0,
                generation: 1,
            },
            rect: Rect {
                x: 8.0,
                y: 12.0,
                width: 180.0,
                height: 120.0,
            },
            clip_radius: 16.0,
            clip_rect: Some(Rect {
                x: 8.0,
                y: 50.0,
                width: 180.0,
                height: 82.0,
            }),
            z_order: 4,
            occluding_rects: Vec::new(),
        };
        let geom = resolve_ios_hybrid_geometry(&slot);
        assert!(!geom.hidden);
        assert_eq!(geom.visible_frame.y, 50.0);
        assert_eq!(geom.content_offset, (0.0, -38.0));
        assert_eq!(geom.corner_radius, 16.0);
        assert!(!host.metal_device_attached());
        assert!(matches!(
            host.mount(&slot),
            Err(FormaError::CapabilityDenied { extension, .. }) if extension == "hybrid.ios"
        ));
    }
}
