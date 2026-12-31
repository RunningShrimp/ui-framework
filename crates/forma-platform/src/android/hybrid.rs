//! Android `SurfaceView` / `TextureView` / `ASurfaceTransaction` hybrid native view host
//! (`SPEC-V4-06-R1`, `PENDING-HARDWARE-ANDROID-JNI`).
//!
//! Geometry resolution and callback dispatch compile and unit-test on every non-`wasm32` target.
//! Lazy `dlopen("libandroid.so")` resolution of `AHardwareBuffer_*` and API 29+
//! `ASurfaceTransaction_*` symbols lives strictly inside `android/ffi.rs`
//! (`#[cfg(target_os = "android")]`). Until a live [`AndroidHybridJniBridge`] is attached,
//! operations honestly return [`FormaError::CapabilityDenied`].

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use forma_kernel::{
    FormaError, HybridSurfaceHost, NativeViewId, NativeViewSlot, Rect, validate_native_view_slot,
};
use forma_runtime::capability_denied;

use crate::hybrid::resolve_native_geometry;

const EXT: &str = "hybrid.android";

/// Native Android View backing class hosted inside `FormaActivity`'s `FrameLayout`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AndroidNativeViewKind {
    /// `android.view.SurfaceView` (initial-only `setZOrderMediaOverlay` layer ordering).
    SurfaceView = 0,
    /// `android.view.TextureView` (rounded `ViewOutlineProvider` clipping and `translationZ`).
    #[default]
    TextureView = 1,
}

/// Callback bridge implemented by the Android JNI host (`examples/android-e2e`).
pub trait AndroidHybridJniBridge: Send + Sync {
    /// Create and attach a native Android View for `view_id`.
    ///
    /// # Errors
    /// Returns [`FormaError`] if the JNI host rejects or fails to enqueue view creation.
    fn create_view(
        &self,
        view_id: NativeViewId,
        kind: AndroidNativeViewKind,
        geom: &AndroidHybridGeometry,
    ) -> Result<(), FormaError>;

    /// Update layout geometry, corner clipping, Z-order, and visibility for `view_id`.
    ///
    /// # Errors
    /// Returns [`FormaError`] if the JNI host rejects or fails to enqueue the update.
    fn update_view(
        &self,
        view_id: NativeViewId,
        geom: &AndroidHybridGeometry,
    ) -> Result<(), FormaError>;

    /// Remove and destroy the native Android View backing `view_id`.
    ///
    /// # Errors
    /// Returns [`FormaError`] if the JNI host rejects or fails to enqueue view destruction.
    fn destroy_view(&self, view_id: NativeViewId) -> Result<(), FormaError>;
}

/// Resolved Android `ASurfaceTransaction` / `FrameLayout` geometry descriptor.
#[derive(Clone, Debug, PartialEq)]
pub struct AndroidHybridGeometry {
    /// Clipped visible surface rect in pixels.
    pub visible_rect: Rect,
    /// Clamped corner radius (`ASurfaceTransaction_setCornerRadius` / `ViewOutlineProvider`).
    pub corner_radius: f32,
    /// Z-order (`ASurfaceTransaction_setZOrder` / `TextureView.translationZ` / initial `SurfaceView`).
    pub z_order: i32,
    /// Whether visibility is hidden (`ASurfaceTransaction_setVisibility(false)` / `View.GONE`).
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

/// Android `HybridSurfaceHost` dispatching real JNI create/update/destroy callbacks.
#[derive(Default)]
pub struct AndroidHybridSurfaceHost {
    view_kind: AndroidNativeViewKind,
    jni_bridge: Option<Arc<dyn AndroidHybridJniBridge>>,
    views: BTreeMap<NativeViewId, AndroidHybridGeometry>,
}

impl fmt::Debug for AndroidHybridSurfaceHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AndroidHybridSurfaceHost")
            .field("view_kind", &self.view_kind)
            .field("jni_bridge_attached", &self.jni_bridge.is_some())
            .field("views", &self.views)
            .finish()
    }
}

impl AndroidHybridSurfaceHost {
    /// Construct an Android hybrid host (JNI bridge initially detached, default `TextureView`).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Select the native Android View backing class for subsequent mounts.
    #[must_use]
    pub const fn with_view_kind(mut self, kind: AndroidNativeViewKind) -> Self {
        self.view_kind = kind;
        self
    }

    /// Attach a live JNI callback bridge for create/update/destroy dispatch.
    pub fn attach_jni_bridge(&mut self, bridge: Arc<dyn AndroidHybridJniBridge>) {
        self.jni_bridge = Some(bridge);
    }

    /// Detach the JNI callback bridge (subsequent mutations return `CapabilityDenied`).
    pub fn detach_jni_bridge(&mut self) {
        self.jni_bridge = None;
    }

    /// Whether the host currently has a live JNI bridge attached.
    #[must_use]
    pub fn jni_bridge_attached(&self) -> bool {
        self.jni_bridge.is_some()
    }

    /// Read the resolved geometry recorded for `view_id`.
    #[must_use]
    pub fn geometry_for(&self, view_id: NativeViewId) -> Option<AndroidHybridGeometry> {
        self.views.get(&view_id).cloned()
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
        if self.views.contains_key(&slot.view_id) {
            return Err(FormaError::InvalidOperation {
                reason: String::from("Android native view already mounted"),
            });
        }
        let Some(bridge) = self.jni_bridge.as_ref() else {
            return Err(capability_denied(EXT, "Android JNI bridge not attached"));
        };
        let geom = resolve_android_hybrid_geometry(slot);
        bridge.create_view(slot.view_id, self.view_kind, &geom)?;
        self.views.insert(slot.view_id, geom);
        Ok(())
    }

    fn sync_geometry(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        if !self.views.contains_key(&slot.view_id) {
            return Err(FormaError::StaleNode);
        }
        let Some(bridge) = self.jni_bridge.as_ref() else {
            return Err(capability_denied(EXT, "Android JNI bridge not attached"));
        };
        let geom = resolve_android_hybrid_geometry(slot);
        bridge.update_view(slot.view_id, &geom)?;
        self.views.insert(slot.view_id, geom);
        Ok(())
    }

    fn unmount(&mut self, view_id: NativeViewId) -> Result<(), FormaError> {
        if view_id.generation == 0 || !self.views.contains_key(&view_id) {
            return Err(FormaError::StaleNode);
        }
        let Some(bridge) = self.jni_bridge.as_ref() else {
            return Err(capability_denied(EXT, "Android JNI bridge not attached"));
        };
        bridge.destroy_view(view_id)?;
        let _ = self.views.remove(&view_id);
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

    type AndroidCall = (String, NativeViewId, Option<AndroidNativeViewKind>, i32);

    #[derive(Default)]
    struct RecordingAndroidBridge {
        calls: std::sync::Mutex<Vec<AndroidCall>>,
        fail_next: std::sync::Mutex<Option<FormaError>>,
    }

    impl AndroidHybridJniBridge for RecordingAndroidBridge {
        fn create_view(
            &self,
            view_id: NativeViewId,
            kind: AndroidNativeViewKind,
            geom: &AndroidHybridGeometry,
        ) -> Result<(), FormaError> {
            if let Some(err) = self.fail_next.lock().unwrap().take() {
                return Err(err);
            }
            self.calls.lock().unwrap().push((
                String::from("create"),
                view_id,
                Some(kind),
                geom.z_order,
            ));
            Ok(())
        }

        fn update_view(
            &self,
            view_id: NativeViewId,
            geom: &AndroidHybridGeometry,
        ) -> Result<(), FormaError> {
            if let Some(err) = self.fail_next.lock().unwrap().take() {
                return Err(err);
            }
            self.calls
                .lock()
                .unwrap()
                .push((String::from("update"), view_id, None, geom.z_order));
            Ok(())
        }

        fn destroy_view(&self, view_id: NativeViewId) -> Result<(), FormaError> {
            if let Some(err) = self.fail_next.lock().unwrap().take() {
                return Err(err);
            }
            self.calls
                .lock()
                .unwrap()
                .push((String::from("destroy"), view_id, None, 0));
            Ok(())
        }
    }

    #[test]
    fn android_hybrid_invokes_jni_create_update_destroy_callbacks_and_rejects_detached() {
        let mut host =
            AndroidHybridSurfaceHost::new().with_view_kind(AndroidNativeViewKind::SurfaceView);
        let slot = NativeViewSlot {
            view_id: NativeViewId {
                index: 1,
                generation: 2,
            },
            rect: Rect {
                x: 4.0,
                y: 8.0,
                width: 200.0,
                height: 100.0,
            },
            clip_radius: 10.0,
            clip_rect: None,
            z_order: 3,
            occluding_rects: Vec::new(),
        };

        // Detached host must reject mount without mutating map.
        assert!(matches!(
            host.mount(&slot),
            Err(FormaError::CapabilityDenied { extension, .. }) if extension == "hybrid.android"
        ));
        assert_eq!(host.geometry_for(slot.view_id), None);
        assert!(matches!(
            host.unmount(NativeViewId {
                index: 1,
                generation: 0,
            }),
            Err(FormaError::StaleNode)
        ));
        assert!(matches!(
            host.sync_geometry(&slot),
            Err(FormaError::StaleNode)
        ));

        let bridge = std::sync::Arc::new(RecordingAndroidBridge::default());
        host.attach_jni_bridge(bridge.clone());
        assert!(host.jni_bridge_attached());

        host.mount(&slot).unwrap();
        assert_eq!(host.geometry_for(slot.view_id).unwrap().z_order, 3);
        // Duplicate mount rejected without invoking create callback again.
        assert!(matches!(
            host.mount(&slot),
            Err(FormaError::InvalidOperation { .. })
        ));

        // Update callback failure preserves prior geometry.
        *bridge.fail_next.lock().unwrap() = Some(FormaError::InvalidOperation {
            reason: String::from("update failed"),
        });
        assert!(
            host.sync_geometry(&NativeViewSlot {
                z_order: 9,
                ..slot.clone()
            })
            .is_err()
        );
        assert_eq!(host.geometry_for(slot.view_id).unwrap().z_order, 3);

        host.sync_geometry(&NativeViewSlot {
            z_order: 9,
            ..slot.clone()
        })
        .unwrap();
        assert_eq!(host.geometry_for(slot.view_id).unwrap().z_order, 9);

        // Destroy callback failure retains view.
        *bridge.fail_next.lock().unwrap() = Some(FormaError::InvalidOperation {
            reason: String::from("destroy failed"),
        });
        assert!(host.unmount(slot.view_id).is_err());
        assert!(host.geometry_for(slot.view_id).is_some());

        // Detaching rejects unmount of a live view.
        host.detach_jni_bridge();
        assert!(!host.jni_bridge_attached());
        assert!(matches!(
            host.unmount(slot.view_id),
            Err(FormaError::CapabilityDenied { extension, .. }) if extension == "hybrid.android"
        ));
        assert!(host.geometry_for(slot.view_id).is_some());

        host.attach_jni_bridge(bridge.clone());
        host.unmount(slot.view_id).unwrap();
        assert_eq!(host.geometry_for(slot.view_id), None);

        // TextureView path works too.
        let mut tex_host = AndroidHybridSurfaceHost::new();
        tex_host.attach_jni_bridge(bridge.clone());
        let tex_slot = NativeViewSlot {
            view_id: NativeViewId {
                index: 2,
                generation: 1,
            },
            ..slot
        };
        tex_host.mount(&tex_slot).unwrap();

        let calls = bridge.calls.lock().unwrap();
        assert_eq!(calls.len(), 4);
        assert_eq!(calls[0].0, "create");
        assert_eq!(calls[0].2, Some(AndroidNativeViewKind::SurfaceView));
        assert_eq!(calls[1].0, "update");
        assert_eq!(calls[1].3, 9);
        assert_eq!(calls[2].0, "destroy");
        assert_eq!(calls[3].0, "create");
        assert_eq!(calls[3].2, Some(AndroidNativeViewKind::TextureView));
    }
}
