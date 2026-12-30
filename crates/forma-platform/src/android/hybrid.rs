//! Android `SurfaceTexture` / `AHardwareBuffer` / `ASurfaceTransaction` hybrid native view host
//! (`SPEC-V4-06-R1`, `PENDING-HARDWARE-ANDROID-JNI`).
//!
//! Geometry resolution compiles and unit-tests on every non-`wasm32` target. Lazy `dlopen("libandroid.so")`
//! resolution of `AHardwareBuffer_*` and API 29+ `ASurfaceTransaction_*` symbols lives strictly
//! inside `android/ffi.rs` (`#[cfg(target_os = "android")]`). `SurfaceTexture` requires a live JNI/Java
//! bridge and honestly returns [`FormaError::CapabilityDenied`] until attached.

use forma_kernel::{
    FormaError, HybridSurfaceHost, NativeViewId, NativeViewSlot, Rect, validate_native_view_slot,
};
use forma_runtime::capability_denied;

use crate::hybrid::resolve_native_geometry;

const EXT: &str = "hybrid.android";

/// Resolved Android `ASurfaceTransaction` geometry descriptor.
#[derive(Clone, Debug, PartialEq)]
pub struct AndroidHybridGeometry {
    /// Clipped visible surface rect in pixels.
    pub visible_rect: Rect,
    /// Clamped corner radius (`ASurfaceTransaction_setCornerRadius`).
    pub corner_radius: f32,
    /// Z-order (`ASurfaceTransaction_setZOrder`).
    pub z_order: i32,
    /// Whether visibility is hidden (`ASurfaceTransaction_setVisibility(false)`).
    pub hidden: bool,
}

/// Resolve [`NativeViewSlot`] into Android surface transaction geometry.
#[must_use]
pub fn resolve_android_hybrid_geometry(slot: &NativeViewSlot) -> AndroidHybridGeometry {
    let resolved = resolve_native_geometry(slot);
    AndroidHybridGeometry {
        visible_rect: resolved.visible_rect,
        corner_radius: resolved.clip_radius,
        z_order: resolved.z_order,
        hidden: resolved.hidden,
    }
}

/// Android `HybridSurfaceHost` backed by `AHardwareBuffer` & `ASurfaceTransaction` (`libandroid.so`).
#[derive(Debug, Default)]
pub struct AndroidHybridSurfaceHost {
    jni_bridge_attached: bool,
    views: std::collections::BTreeMap<NativeViewId, AndroidHybridGeometry>,
}

impl AndroidHybridSurfaceHost {
    /// Construct an Android hybrid host (JNI `SurfaceTexture` bridge initially detached).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the host currently has a live JNI `SurfaceTexture` bridge attached.
    #[must_use]
    pub const fn jni_bridge_attached(&self) -> bool {
        self.jni_bridge_attached
    }

    /// Whether `libandroid.so` exposes `AHardwareBuffer` and `ASurfaceTransaction` API 29+ symbols.
    #[must_use]
    pub fn ndk_symbols_available(&self) -> bool {
        #[cfg(target_os = "android")]
        {
            super::ffi::android_hybrid_symbols_available()
        }
        #[cfg(not(target_os = "android"))]
        {
            false
        }
    }
}

impl HybridSurfaceHost for AndroidHybridSurfaceHost {
    fn mount(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        if !self.jni_bridge_attached || !self.ndk_symbols_available() {
            return Err(capability_denied(
                EXT,
                "PENDING-HARDWARE-ANDROID-JNI: SurfaceTexture requires attached JNI bridge and libandroid.so API 29+",
            ));
        }
        self.views
            .insert(slot.view_id, resolve_android_hybrid_geometry(slot));
        Ok(())
    }

    fn sync_geometry(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        if !self.views.contains_key(&slot.view_id) {
            return Err(FormaError::StaleNode);
        }
        if !self.jni_bridge_attached {
            return Err(capability_denied(EXT, "Android JNI bridge not attached"));
        }
        self.views
            .insert(slot.view_id, resolve_android_hybrid_geometry(slot));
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
    fn android_hybrid_ahb_and_jni_gate_never_fakes_ok() {
        let mut host = AndroidHybridSurfaceHost::new();
        let slot = NativeViewSlot {
            view_id: NativeViewId {
                index: 0,
                generation: 1,
            },
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 240.0,
                height: 160.0,
            },
            clip_radius: 12.0,
            clip_rect: Some(Rect {
                x: 0.0,
                y: 40.0,
                width: 240.0,
                height: 120.0,
            }),
            z_order: 2,
            occluding_rects: Vec::new(),
        };
        let geom = resolve_android_hybrid_geometry(&slot);
        assert!(!geom.hidden);
        assert_eq!(geom.visible_rect.y, 40.0);
        assert_eq!(geom.corner_radius, 12.0);
        assert!(!host.jni_bridge_attached());
        assert!(matches!(
            host.mount(&slot),
            Err(FormaError::CapabilityDenied { extension, .. }) if extension == "hybrid.android"
        ));
    }
}
