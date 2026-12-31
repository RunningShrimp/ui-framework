//! iOS `UIView` / `WKWebView` / `CVMetalTextureCache` hybrid native view host
//! (`SPEC-V4-06-R1`, `PENDING-HARDWARE-IOS-SIM`).
//!
//! Deliberately zero `objc2` dependency (matches `ios/ffi.rs`): live CoreVideo and exact typed
//! `objc_msgSend` runtime bindings live inside `ios/ffi.rs` (`#[cfg(target_os = "ios")]`).
//! Until a live [`IosHybridHostBridge`] is attached, operations honestly return
//! [`FormaError::CapabilityDenied`].

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use forma_kernel::{
    FormaError, HybridSurfaceHost, NativeViewId, NativeViewSlot, Rect, validate_native_view_slot,
};
use forma_runtime::capability_denied;

use crate::hybrid::resolve_native_geometry;

const EXT: &str = "hybrid.ios";

/// Native UIKit view backing class mounted into `FormaMetalView`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IosNativeViewKind {
    /// UIKit `UIView` container/overlay.
    #[default]
    UiView = 0,
    /// `WebKit.WKWebView` container.
    WkWebView = 1,
}

/// Callback bridge implemented by Swift (`FormaHybridSurfaceHost` / `FormaUIKitHybridBackend`).
pub trait IosHybridHostBridge: Send + Sync {
    /// Create and mount a native UIKit view for `view_id`.
    ///
    /// # Errors
    /// Returns [`FormaError`] if the Swift host bridge rejects or fails to insert the view.
    fn create_view(
        &self,
        view_id: NativeViewId,
        kind: IosNativeViewKind,
        geom: &IosHybridGeometry,
    ) -> Result<(), FormaError>;

    /// Update container/content frames, corner clipping, Z-position, and visibility for `view_id`.
    ///
    /// # Errors
    /// Returns [`FormaError`] if the Swift host bridge rejects or fails to update the view.
    fn update_view(
        &self,
        view_id: NativeViewId,
        geom: &IosHybridGeometry,
    ) -> Result<(), FormaError>;

    /// Remove and release the native UIKit view backing `view_id`.
    ///
    /// # Errors
    /// Returns [`FormaError`] if the Swift host bridge rejects or fails to remove the view.
    fn destroy_view(&self, view_id: NativeViewId) -> Result<(), FormaError>;
}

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

/// iOS `HybridSurfaceHost` dispatching real UIKit/`WKWebView` host bridge callbacks.
#[derive(Default)]
pub struct IosHybridSurfaceHost {
    view_kind: IosNativeViewKind,
    host_bridge: Option<Arc<dyn IosHybridHostBridge>>,
    views: BTreeMap<NativeViewId, IosHybridGeometry>,
}

impl fmt::Debug for IosHybridSurfaceHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IosHybridSurfaceHost")
            .field("view_kind", &self.view_kind)
            .field("host_bridge_attached", &self.host_bridge.is_some())
            .field("views", &self.views)
            .finish()
    }
}

impl IosHybridSurfaceHost {
    /// Construct an iOS hybrid host (UIKit host bridge initially detached, default `UiView`).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Select the native UIKit backing class for subsequent mounts.
    #[must_use]
    pub const fn with_view_kind(mut self, kind: IosNativeViewKind) -> Self {
        self.view_kind = kind;
        self
    }

    /// Attach a live Swift/UIKit host bridge for create/update/destroy dispatch.
    pub fn attach_host_bridge(&mut self, bridge: Arc<dyn IosHybridHostBridge>) {
        self.host_bridge = Some(bridge);
    }

    /// Detach the Swift/UIKit host bridge (subsequent mutations return `CapabilityDenied`).
    pub fn detach_host_bridge(&mut self) {
        self.host_bridge = None;
    }

    /// Whether a Swift/UIKit host bridge is currently attached.
    #[must_use]
    pub fn host_bridge_attached(&self) -> bool {
        self.host_bridge.is_some()
    }

    /// Read the resolved geometry recorded for `view_id`.
    #[must_use]
    pub fn geometry_for(&self, view_id: NativeViewId) -> Option<IosHybridGeometry> {
        self.views.get(&view_id).cloned()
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
}

impl HybridSurfaceHost for IosHybridSurfaceHost {
    fn mount(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        if self.views.contains_key(&slot.view_id) {
            return Err(FormaError::InvalidOperation {
                reason: String::from("iOS native view already mounted"),
            });
        }
        let Some(bridge) = self.host_bridge.as_ref() else {
            return Err(capability_denied(EXT, "iOS host bridge not attached"));
        };
        let geom = resolve_ios_hybrid_geometry(slot);
        bridge.create_view(slot.view_id, self.view_kind, &geom)?;
        self.views.insert(slot.view_id, geom);
        Ok(())
    }

    fn sync_geometry(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        if !self.views.contains_key(&slot.view_id) {
            return Err(FormaError::StaleNode);
        }
        let Some(bridge) = self.host_bridge.as_ref() else {
            return Err(capability_denied(EXT, "iOS host bridge not attached"));
        };
        let geom = resolve_ios_hybrid_geometry(slot);
        bridge.update_view(slot.view_id, &geom)?;
        self.views.insert(slot.view_id, geom);
        Ok(())
    }

    fn unmount(&mut self, view_id: NativeViewId) -> Result<(), FormaError> {
        if view_id.generation == 0 || !self.views.contains_key(&view_id) {
            return Err(FormaError::StaleNode);
        }
        let Some(bridge) = self.host_bridge.as_ref() else {
            return Err(capability_denied(EXT, "iOS host bridge not attached"));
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
        assert!(!host.host_bridge_attached());
        assert!(matches!(
            host.mount(&slot),
            Err(FormaError::CapabilityDenied { extension, .. }) if extension == "hybrid.ios"
        ));
    }

    type IosCall = (String, NativeViewId, Option<IosNativeViewKind>, f32);

    #[derive(Default)]
    struct RecordingIosBridge {
        calls: std::sync::Mutex<Vec<IosCall>>,
        fail_next: std::sync::Mutex<Option<FormaError>>,
    }

    impl IosHybridHostBridge for RecordingIosBridge {
        fn create_view(
            &self,
            view_id: NativeViewId,
            kind: IosNativeViewKind,
            geom: &IosHybridGeometry,
        ) -> Result<(), FormaError> {
            if let Some(err) = self.fail_next.lock().unwrap().take() {
                return Err(err);
            }
            self.calls.lock().unwrap().push((
                String::from("create"),
                view_id,
                Some(kind),
                geom.z_position,
            ));
            Ok(())
        }

        fn update_view(
            &self,
            view_id: NativeViewId,
            geom: &IosHybridGeometry,
        ) -> Result<(), FormaError> {
            if let Some(err) = self.fail_next.lock().unwrap().take() {
                return Err(err);
            }
            self.calls.lock().unwrap().push((
                String::from("update"),
                view_id,
                None,
                geom.z_position,
            ));
            Ok(())
        }

        fn destroy_view(&self, view_id: NativeViewId) -> Result<(), FormaError> {
            if let Some(err) = self.fail_next.lock().unwrap().take() {
                return Err(err);
            }
            self.calls
                .lock()
                .unwrap()
                .push((String::from("destroy"), view_id, None, 0.0));
            Ok(())
        }
    }

    #[test]
    fn ios_hybrid_invokes_swift_create_update_destroy_callbacks_and_rejects_detached() {
        let mut host = IosHybridSurfaceHost::new().with_view_kind(IosNativeViewKind::WkWebView);
        let slot = NativeViewSlot {
            view_id: NativeViewId {
                index: 1,
                generation: 2,
            },
            rect: Rect {
                x: 8.0,
                y: 12.0,
                width: 180.0,
                height: 120.0,
            },
            clip_radius: 16.0,
            clip_rect: None,
            z_order: 4,
            occluding_rects: Vec::new(),
        };

        assert!(matches!(
            host.mount(&slot),
            Err(FormaError::CapabilityDenied { extension, .. }) if extension == "hybrid.ios"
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

        let bridge = std::sync::Arc::new(RecordingIosBridge::default());
        host.attach_host_bridge(bridge.clone());
        assert!(host.host_bridge_attached());

        host.mount(&slot).unwrap();
        assert_eq!(host.geometry_for(slot.view_id).unwrap().z_position, 4.0);
        assert!(matches!(
            host.mount(&slot),
            Err(FormaError::InvalidOperation { .. })
        ));

        // Update failure preserves prior geometry.
        *bridge.fail_next.lock().unwrap() = Some(FormaError::InvalidOperation {
            reason: String::from("update failed"),
        });
        assert!(
            host.sync_geometry(&NativeViewSlot {
                z_order: 10,
                ..slot.clone()
            })
            .is_err()
        );
        assert_eq!(host.geometry_for(slot.view_id).unwrap().z_position, 4.0);

        host.sync_geometry(&NativeViewSlot {
            z_order: 10,
            ..slot.clone()
        })
        .unwrap();
        assert_eq!(host.geometry_for(slot.view_id).unwrap().z_position, 10.0);

        // Destroy failure retains view.
        *bridge.fail_next.lock().unwrap() = Some(FormaError::InvalidOperation {
            reason: String::from("destroy failed"),
        });
        assert!(host.unmount(slot.view_id).is_err());
        assert!(host.geometry_for(slot.view_id).is_some());

        // Detach rejects unmount of live view.
        host.detach_host_bridge();
        assert!(!host.host_bridge_attached());
        assert!(matches!(
            host.unmount(slot.view_id),
            Err(FormaError::CapabilityDenied { extension, .. }) if extension == "hybrid.ios"
        ));
        assert!(host.geometry_for(slot.view_id).is_some());

        host.attach_host_bridge(bridge.clone());
        host.unmount(slot.view_id).unwrap();
        assert_eq!(host.geometry_for(slot.view_id), None);

        // Default UiView path works too.
        let mut ui_host = IosHybridSurfaceHost::new();
        ui_host.attach_host_bridge(bridge.clone());
        let ui_slot = NativeViewSlot {
            view_id: NativeViewId {
                index: 2,
                generation: 1,
            },
            ..slot
        };
        ui_host.mount(&ui_slot).unwrap();

        let calls = bridge.calls.lock().unwrap();
        assert_eq!(calls.len(), 4);
        assert_eq!(calls[0].0, "create");
        assert_eq!(calls[0].2, Some(IosNativeViewKind::WkWebView));
        assert_eq!(calls[1].0, "update");
        assert_eq!(calls[1].3, 10.0);
        assert_eq!(calls[2].0, "destroy");
        assert_eq!(calls[3].0, "create");
        assert_eq!(calls[3].2, Some(IosNativeViewKind::UiView));
    }
}
