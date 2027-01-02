//! HarmonyOS NEXT hybrid native view hosts (`OH_ArkUI_NodeContent`, `SPEC-V4-06-R1`).
//!
//! Explicitly splits:
//! - [`OhosPcHybridSurfaceHost`] (`HarmonyFormFactor::Pc2In1`, multi-window keyed by `window_id`, full `i32` Z-order).
//! - [`OhosMobileHybridSurfaceHost`] (`HarmonyFormFactor::Mobile`, single-window, applies `HarmonySafeInsets`
//!   clipping, and clamps `z_order` to [`OHOS_MOBILE_MAX_NATIVE_Z_ORDER`] so ArkUI system bars stay above).
//!
//! C-ABI v3 exports `forma_ohos_node_content_{register,mount,sync,unmount}`; live ArkTS
//! `ArkUI_NodeContentHandle*` registration remains `PENDING-HARDWARE-OHOS`.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use forma_kernel::{
    FormaError, HybridSurfaceHost, NativeViewId, NativeViewSlot, Rect, validate_native_view_slot,
};

use super::{HarmonyFormFactor, HarmonySafeInsets};
pub use crate::hybrid::pack_native_view_id;
use crate::hybrid::resolve_native_geometry;

const EXT_PC: &str = "hybrid.harmonyos.pc";
const EXT_MOBILE: &str = "hybrid.harmonyos.mobile";

/// Maximum native overlay Z-order permitted on HarmonyOS Mobile (`>= 1000` reserved for system bars/dialogs).
pub const OHOS_MOBILE_MAX_NATIVE_Z_ORDER: i32 = 999;

/// Safe callback mirror of Wave 43 C-ABI v3 `forma_ohos_node_content_{mount,sync,unmount}`.
pub trait OhosNodeContentBridge: Send + Sync {
    /// Mount `view_id` into `content_handle` using resolved `geom`.
    ///
    /// # Errors
    /// Returns [`FormaError`] if the native mount hook fails or rejects arguments.
    fn mount(
        &self,
        content_handle: u64,
        view_id: NativeViewId,
        geom: &OhosHybridGeometry,
    ) -> Result<(), FormaError>;

    /// Sync updated `geom` for an already-mounted `view_id`.
    ///
    /// # Errors
    /// Returns [`FormaError`] if the native sync hook fails or rejects arguments.
    fn sync(
        &self,
        content_handle: u64,
        view_id: NativeViewId,
        geom: &OhosHybridGeometry,
    ) -> Result<(), FormaError>;

    /// Unmount `view_id` owned by `window_id` from `content_handle`.
    ///
    /// # Errors
    /// Returns [`FormaError`] if the native unmount hook fails.
    fn unmount(
        &self,
        content_handle: u64,
        window_id: u64,
        view_id: NativeViewId,
    ) -> Result<(), FormaError>;
}

fn dispatch_mount(
    ext: &'static str,
    content_handle: u64,
    bridge: Option<&dyn OhosNodeContentBridge>,
    view_id: NativeViewId,
    geom: &OhosHybridGeometry,
) -> Result<(), FormaError> {
    if content_handle == 0 {
        return Err(forma_runtime::capability_denied(
            ext,
            "ArkUI_NodeContentHandle not attached",
        ));
    }
    if let Some(bridge) = bridge {
        return bridge.mount(content_handle, view_id, geom);
    }
    #[cfg(all(target_os = "linux", target_env = "ohos"))]
    {
        super::ffi::ohos_node_content_mount(ext, content_handle, view_id, geom)
    }
    #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
    {
        let _ = (view_id, geom);
        Err(forma_runtime::capability_denied(
            ext,
            "OH_ArkUI_NodeContent unavailable on non-OHOS target",
        ))
    }
}

fn dispatch_sync(
    ext: &'static str,
    content_handle: u64,
    bridge: Option<&dyn OhosNodeContentBridge>,
    view_id: NativeViewId,
    geom: &OhosHybridGeometry,
) -> Result<(), FormaError> {
    if content_handle == 0 {
        return Err(forma_runtime::capability_denied(
            ext,
            "ArkUI_NodeContentHandle not attached",
        ));
    }
    if let Some(bridge) = bridge {
        return bridge.sync(content_handle, view_id, geom);
    }
    #[cfg(all(target_os = "linux", target_env = "ohos"))]
    {
        super::ffi::ohos_node_content_sync(ext, content_handle, view_id, geom)
    }
    #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
    {
        let _ = (view_id, geom);
        Err(forma_runtime::capability_denied(
            ext,
            "OH_ArkUI_NodeContent unavailable on non-OHOS target",
        ))
    }
}

fn dispatch_unmount(
    ext: &'static str,
    content_handle: u64,
    bridge: Option<&dyn OhosNodeContentBridge>,
    window_id: u64,
    view_id: NativeViewId,
) -> Result<(), FormaError> {
    if content_handle == 0 {
        return Err(forma_runtime::capability_denied(
            ext,
            "ArkUI_NodeContentHandle not attached",
        ));
    }
    if let Some(bridge) = bridge {
        return bridge.unmount(content_handle, window_id, view_id);
    }
    #[cfg(all(target_os = "linux", target_env = "ohos"))]
    {
        super::ffi::ohos_node_content_unmount(ext, content_handle, window_id, view_id)
    }
    #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
    {
        let _ = (window_id, view_id);
        Err(forma_runtime::capability_denied(
            ext,
            "OH_ArkUI_NodeContent unavailable on non-OHOS target",
        ))
    }
}

/// Resolved `OH_ArkUI_NodeContent` geometry and policy output.
#[derive(Clone, Debug, PartialEq)]
pub struct OhosHybridGeometry {
    /// Target form factor policy.
    pub form_factor: HarmonyFormFactor,
    /// Multi-window owner ID (always `0` on Mobile single-window).
    pub window_id: u64,
    /// Clipped visible container rect after optional Mobile safe-inset intersection.
    pub visible_rect: Rect,
    /// Effective corner radius.
    pub clip_radius: f32,
    /// Effective Z-order (clamped to [`OHOS_MOBILE_MAX_NATIVE_Z_ORDER`] on Mobile).
    pub z_order: i32,
    /// Whether the embedded node should be hidden.
    pub hidden: bool,
}

/// Resolve a [`NativeViewSlot`] under HarmonyOS-PC multi-window policy (full `i32` Z-order).
#[must_use]
pub fn resolve_ohos_pc_geometry(slot: &NativeViewSlot, window_id: u64) -> OhosHybridGeometry {
    let resolved = resolve_native_geometry(slot);
    OhosHybridGeometry {
        form_factor: HarmonyFormFactor::Pc2In1,
        window_id,
        visible_rect: resolved.visible_rect,
        clip_radius: resolved.clip_radius,
        z_order: resolved.z_order,
        hidden: resolved.hidden,
    }
}

/// Resolve a [`NativeViewSlot`] under HarmonyOS-Mobile single-window policy (safe insets + Z clamp).
#[must_use]
pub fn resolve_ohos_mobile_geometry(
    slot: &NativeViewSlot,
    viewport_w: f32,
    viewport_h: f32,
    insets: HarmonySafeInsets,
) -> OhosHybridGeometry {
    let clamped_z = slot.z_order.min(OHOS_MOBILE_MAX_NATIVE_Z_ORDER);
    let safe_w = (viewport_w - insets.left.max(0.0) - insets.right.max(0.0)).max(0.0);
    let safe_h = (viewport_h - insets.top.max(0.0) - insets.bottom.max(0.0)).max(0.0);
    let safe_rect = Rect {
        x: insets.left.max(0.0),
        y: insets.top.max(0.0),
        width: safe_w,
        height: safe_h,
    };
    let effective_clip = match slot.clip_rect {
        Some(existing) => Some(existing.intersect(safe_rect).unwrap_or(Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        })),
        None => Some(safe_rect),
    };
    let clipped_slot = NativeViewSlot {
        clip_rect: effective_clip,
        z_order: clamped_z,
        ..slot.clone()
    };
    let resolved = resolve_native_geometry(&clipped_slot);
    OhosHybridGeometry {
        form_factor: HarmonyFormFactor::Mobile,
        window_id: 0,
        visible_rect: resolved.visible_rect,
        clip_radius: resolved.clip_radius,
        z_order: clamped_z,
        hidden: resolved.hidden,
    }
}

/// HarmonyOS-PC (`2in1`) multi-window `HybridSurfaceHost` (`PENDING-HARDWARE-OHOS-PC`).
#[derive(Default)]
pub struct OhosPcHybridSurfaceHost {
    active_window_id: u64,
    content_handle: u64,
    node_content_bridge: Option<Arc<dyn OhosNodeContentBridge>>,
    windows: BTreeMap<NativeViewId, OhosHybridGeometry>,
}

impl fmt::Debug for OhosPcHybridSurfaceHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OhosPcHybridSurfaceHost")
            .field("active_window_id", &self.active_window_id)
            .field("node_content_attached", &self.node_content_attached())
            .field("windows", &self.windows)
            .finish()
    }
}

impl OhosPcHybridSurfaceHost {
    /// Construct a PC multi-window host targeting `window_id`.
    #[must_use]
    pub fn new(window_id: u64) -> Self {
        Self {
            active_window_id: window_id,
            content_handle: 0,
            node_content_bridge: None,
            windows: BTreeMap::new(),
        }
    }

    /// Attach a non-zero `ArkUI_NodeContentHandle` and Rust callback bridge override.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `content_handle == 0` without mutating state.
    pub fn attach_node_content(
        &mut self,
        content_handle: u64,
        bridge: Arc<dyn OhosNodeContentBridge>,
    ) -> Result<(), FormaError> {
        if content_handle == 0 {
            return Err(FormaError::InvalidOperation {
                reason: String::from("ArkUI_NodeContentHandle must be non-zero"),
            });
        }
        self.content_handle = content_handle;
        self.node_content_bridge = Some(bridge);
        Ok(())
    }

    /// Set the raw `ArkUI_NodeContentHandle` for OHOS dynamic C-ABI v3 hook dispatch.
    pub fn set_content_handle(&mut self, content_handle: u64) {
        self.content_handle = content_handle;
    }

    /// Clear the attached `ArkUI_NodeContentHandle` and callback bridge.
    pub fn detach_node_content(&mut self) {
        self.content_handle = 0;
        self.node_content_bridge = None;
    }

    /// Whether a non-zero `ArkUI_NodeContentHandle` is attached.
    ///
    /// On OHOS without a Rust [`OhosNodeContentBridge`] override, this reports handle
    /// attachment only — live C-ABI v3 hook registration (`forma_ohos_node_content_register`)
    /// is checked dynamically during `mount`/`sync_geometry`/`unmount` (returning
    /// `CapabilityDenied` if unregistered).
    #[must_use]
    pub fn node_content_attached(&self) -> bool {
        self.content_handle != 0
            && (self.node_content_bridge.is_some()
                || cfg!(all(target_os = "linux", target_env = "ohos")))
    }

    /// Switch the target window ID for subsequent mounts.
    pub fn set_window_id(&mut self, window_id: u64) {
        self.active_window_id = window_id;
    }

    /// Read the resolved geometry recorded for `view_id`.
    #[must_use]
    pub fn geometry_for(&self, view_id: NativeViewId) -> Option<OhosHybridGeometry> {
        self.windows.get(&view_id).cloned()
    }
}

impl HybridSurfaceHost for OhosPcHybridSurfaceHost {
    fn mount(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        if self.windows.contains_key(&slot.view_id) {
            return Err(FormaError::InvalidOperation {
                reason: String::from("OHOS PC native view already mounted"),
            });
        }
        let geom = resolve_ohos_pc_geometry(slot, self.active_window_id);
        dispatch_mount(
            EXT_PC,
            self.content_handle,
            self.node_content_bridge.as_deref(),
            slot.view_id,
            &geom,
        )?;
        self.windows.insert(slot.view_id, geom);
        Ok(())
    }

    fn sync_geometry(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        let Some(existing) = self.windows.get(&slot.view_id) else {
            return Err(FormaError::StaleNode);
        };
        let geom = resolve_ohos_pc_geometry(slot, existing.window_id);
        dispatch_sync(
            EXT_PC,
            self.content_handle,
            self.node_content_bridge.as_deref(),
            slot.view_id,
            &geom,
        )?;
        self.windows.insert(slot.view_id, geom);
        Ok(())
    }

    fn unmount(&mut self, view_id: NativeViewId) -> Result<(), FormaError> {
        if view_id.generation == 0 {
            return Err(FormaError::StaleNode);
        }
        let Some(existing) = self.windows.get(&view_id) else {
            return Err(FormaError::StaleNode);
        };
        dispatch_unmount(
            EXT_PC,
            self.content_handle,
            self.node_content_bridge.as_deref(),
            existing.window_id,
            view_id,
        )?;
        let _ = self.windows.remove(&view_id);
        Ok(())
    }
}

/// HarmonyOS-Mobile single-window `HybridSurfaceHost` (`PENDING-HARDWARE-OHOS-MOBILE`).
pub struct OhosMobileHybridSurfaceHost {
    viewport_w: f32,
    viewport_h: f32,
    insets: HarmonySafeInsets,
    content_handle: u64,
    node_content_bridge: Option<Arc<dyn OhosNodeContentBridge>>,
    views: BTreeMap<NativeViewId, OhosHybridGeometry>,
}

impl fmt::Debug for OhosMobileHybridSurfaceHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OhosMobileHybridSurfaceHost")
            .field("viewport_w", &self.viewport_w)
            .field("viewport_h", &self.viewport_h)
            .field("insets", &self.insets)
            .field("node_content_attached", &self.node_content_attached())
            .field("views", &self.views)
            .finish()
    }
}

impl OhosMobileHybridSurfaceHost {
    /// Construct a Mobile single-window host with viewport size and safe-area avoid insets.
    #[must_use]
    pub fn new(viewport_w: f32, viewport_h: f32, insets: HarmonySafeInsets) -> Self {
        Self {
            viewport_w,
            viewport_h,
            insets,
            content_handle: 0,
            node_content_bridge: None,
            views: BTreeMap::new(),
        }
    }

    /// Attach a non-zero `ArkUI_NodeContentHandle` and Rust callback bridge override.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `content_handle == 0` without mutating state.
    pub fn attach_node_content(
        &mut self,
        content_handle: u64,
        bridge: Arc<dyn OhosNodeContentBridge>,
    ) -> Result<(), FormaError> {
        if content_handle == 0 {
            return Err(FormaError::InvalidOperation {
                reason: String::from("ArkUI_NodeContentHandle must be non-zero"),
            });
        }
        self.content_handle = content_handle;
        self.node_content_bridge = Some(bridge);
        Ok(())
    }

    /// Set the raw `ArkUI_NodeContentHandle` for OHOS dynamic C-ABI v3 hook dispatch.
    pub fn set_content_handle(&mut self, content_handle: u64) {
        self.content_handle = content_handle;
    }

    /// Clear the attached `ArkUI_NodeContentHandle` and callback bridge.
    pub fn detach_node_content(&mut self) {
        self.content_handle = 0;
        self.node_content_bridge = None;
    }

    /// Whether a non-zero `ArkUI_NodeContentHandle` is attached.
    ///
    /// On OHOS without a Rust [`OhosNodeContentBridge`] override, this reports handle
    /// attachment only — live C-ABI v3 hook registration (`forma_ohos_node_content_register`)
    /// is checked dynamically during `mount`/`sync_geometry`/`unmount` (returning
    /// `CapabilityDenied` if unregistered).
    #[must_use]
    pub fn node_content_attached(&self) -> bool {
        self.content_handle != 0
            && (self.node_content_bridge.is_some()
                || cfg!(all(target_os = "linux", target_env = "ohos")))
    }

    /// Update viewport dimensions and safe-area insets.
    pub fn set_safe_area(&mut self, viewport_w: f32, viewport_h: f32, insets: HarmonySafeInsets) {
        self.viewport_w = viewport_w;
        self.viewport_h = viewport_h;
        self.insets = insets;
    }

    /// Read the resolved geometry recorded for `view_id`.
    #[must_use]
    pub fn geometry_for(&self, view_id: NativeViewId) -> Option<OhosHybridGeometry> {
        self.views.get(&view_id).cloned()
    }
}

impl HybridSurfaceHost for OhosMobileHybridSurfaceHost {
    fn mount(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        if self.views.contains_key(&slot.view_id) {
            return Err(FormaError::InvalidOperation {
                reason: String::from("OHOS Mobile native view already mounted"),
            });
        }
        let geom =
            resolve_ohos_mobile_geometry(slot, self.viewport_w, self.viewport_h, self.insets);
        dispatch_mount(
            EXT_MOBILE,
            self.content_handle,
            self.node_content_bridge.as_deref(),
            slot.view_id,
            &geom,
        )?;
        self.views.insert(slot.view_id, geom);
        Ok(())
    }

    fn sync_geometry(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        let Some(existing) = self.views.get(&slot.view_id) else {
            return Err(FormaError::StaleNode);
        };
        let geom =
            resolve_ohos_mobile_geometry(slot, self.viewport_w, self.viewport_h, self.insets);
        debug_assert_eq!(existing.window_id, 0);
        dispatch_sync(
            EXT_MOBILE,
            self.content_handle,
            self.node_content_bridge.as_deref(),
            slot.view_id,
            &geom,
        )?;
        self.views.insert(slot.view_id, geom);
        Ok(())
    }

    fn unmount(&mut self, view_id: NativeViewId) -> Result<(), FormaError> {
        if view_id.generation == 0 {
            return Err(FormaError::StaleNode);
        }
        let Some(existing) = self.views.get(&view_id) else {
            return Err(FormaError::StaleNode);
        };
        dispatch_unmount(
            EXT_MOBILE,
            self.content_handle,
            self.node_content_bridge.as_deref(),
            existing.window_id,
            view_id,
        )?;
        let _ = self.views.remove(&view_id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn sample_slot(id: u32, z_order: i32) -> NativeViewSlot {
        NativeViewSlot {
            view_id: NativeViewId {
                index: id,
                generation: 1,
            },
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 400.0,
                height: 800.0,
            },
            clip_radius: 10.0,
            clip_rect: None,
            z_order,
            occluding_rects: Vec::new(),
        }
    }

    #[test]
    fn ohos_pc_hybrid_multi_window_node_content_policy() {
        let mut pc = OhosPcHybridSurfaceHost::new(42);
        let slot_a = sample_slot(0, 2000);
        let geom_a = resolve_ohos_pc_geometry(&slot_a, 42);
        assert_eq!(geom_a.form_factor, HarmonyFormFactor::Pc2In1);
        assert_eq!(geom_a.window_id, 42);
        assert_eq!(geom_a.z_order, 2000);

        let slot_b = sample_slot(1, -5);
        let geom_b = resolve_ohos_pc_geometry(&slot_b, 99);
        assert_eq!(geom_b.window_id, 99);
        assert_eq!(geom_b.z_order, -5);

        // Failed mount must return CapabilityDenied and leave host state unmodified.
        assert!(matches!(
            pc.mount(&slot_a),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert_eq!(pc.geometry_for(slot_a.view_id), None);
        assert!(matches!(
            pc.unmount(slot_a.view_id),
            Err(FormaError::StaleNode)
        ));
    }

    #[test]
    fn ohos_mobile_hybrid_applies_safe_insets_and_clamps_z_order() {
        let insets = HarmonySafeInsets {
            top: 48.0,
            right: 0.0,
            bottom: 34.0,
            left: 0.0,
        };
        let mut mobile = OhosMobileHybridSurfaceHost::new(400.0, 800.0, insets);
        let slot = sample_slot(0, 2000);
        let geom = resolve_ohos_mobile_geometry(&slot, 400.0, 800.0, insets);
        assert_eq!(geom.form_factor, HarmonyFormFactor::Mobile);
        assert_eq!(geom.window_id, 0);
        assert_eq!(geom.z_order, OHOS_MOBILE_MAX_NATIVE_Z_ORDER);
        assert_eq!(geom.visible_rect.y, 48.0);
        assert_eq!(geom.visible_rect.height, 800.0 - 48.0 - 34.0);
        assert!(!geom.hidden);

        // Failed mount must return CapabilityDenied and leave host state unmodified.
        assert!(matches!(
            mobile.mount(&slot),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert_eq!(mobile.geometry_for(slot.view_id), None);
    }

    type OhosCall = (String, u64, NativeViewId, Option<OhosHybridGeometry>);

    #[derive(Default)]
    struct RecordingOhosBridge {
        calls: std::sync::Mutex<Vec<OhosCall>>,
        fail_next: std::sync::Mutex<Option<FormaError>>,
    }

    impl OhosNodeContentBridge for RecordingOhosBridge {
        fn mount(
            &self,
            content_handle: u64,
            view_id: NativeViewId,
            geom: &OhosHybridGeometry,
        ) -> Result<(), FormaError> {
            if let Some(err) = self.fail_next.lock().unwrap().take() {
                return Err(err);
            }
            self.calls.lock().unwrap().push((
                String::from("mount"),
                content_handle,
                view_id,
                Some(geom.clone()),
            ));
            Ok(())
        }

        fn sync(
            &self,
            content_handle: u64,
            view_id: NativeViewId,
            geom: &OhosHybridGeometry,
        ) -> Result<(), FormaError> {
            if let Some(err) = self.fail_next.lock().unwrap().take() {
                return Err(err);
            }
            self.calls.lock().unwrap().push((
                String::from("sync"),
                content_handle,
                view_id,
                Some(geom.clone()),
            ));
            Ok(())
        }

        fn unmount(
            &self,
            content_handle: u64,
            window_id: u64,
            view_id: NativeViewId,
        ) -> Result<(), FormaError> {
            if let Some(err) = self.fail_next.lock().unwrap().take() {
                return Err(err);
            }
            self.calls.lock().unwrap().push((
                format!("unmount:{window_id}"),
                content_handle,
                view_id,
                None,
            ));
            Ok(())
        }
    }

    #[test]
    fn ohos_pc_hybrid_dispatches_node_content_callbacks_preserving_full_z_and_window_id() {
        let mut pc = OhosPcHybridSurfaceHost::new(42);
        let bridge = std::sync::Arc::new(RecordingOhosBridge::default());
        assert!(matches!(
            pc.attach_node_content(0, bridge.clone()),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(!pc.node_content_attached());

        pc.attach_node_content(0xCAFE, bridge.clone()).unwrap();
        assert!(pc.node_content_attached());

        let slot = sample_slot(3, 2000);
        pc.mount(&slot).unwrap();
        assert_eq!(pack_native_view_id(slot.view_id), (3u64 << 32) | 1);
        assert!(matches!(
            pc.mount(&slot),
            Err(FormaError::InvalidOperation { .. })
        ));

        // Changing active window_id must not re-parent already mounted view on sync.
        pc.set_window_id(99);
        let moved = sample_slot(3, -5);
        pc.sync_geometry(&moved).unwrap();
        let synced = pc.geometry_for(slot.view_id).unwrap();
        assert_eq!(synced.window_id, 42);
        assert_eq!(synced.z_order, -5);

        // Callback failures must leave recorded state unchanged.
        *bridge.fail_next.lock().unwrap() = Some(FormaError::InvalidOperation {
            reason: String::from("sync boom"),
        });
        assert!(pc.sync_geometry(&sample_slot(3, 77)).is_err());
        assert_eq!(pc.geometry_for(slot.view_id).unwrap().z_order, -5);

        *bridge.fail_next.lock().unwrap() = Some(FormaError::InvalidOperation {
            reason: String::from("unmount boom"),
        });
        assert!(pc.unmount(slot.view_id).is_err());
        assert!(pc.geometry_for(slot.view_id).is_some());

        // Detached host must reject unmount without dropping state.
        pc.detach_node_content();
        assert!(!pc.node_content_attached());
        assert!(matches!(
            pc.unmount(slot.view_id),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(pc.geometry_for(slot.view_id).is_some());

        pc.attach_node_content(0xCAFE, bridge.clone()).unwrap();
        pc.unmount(slot.view_id).unwrap();
        assert_eq!(pc.geometry_for(slot.view_id), None);

        let calls = bridge.calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].0, "mount");
        assert_eq!(calls[0].1, 0xCAFE);
        assert_eq!(calls[0].3.as_ref().unwrap().window_id, 42);
        assert_eq!(calls[0].3.as_ref().unwrap().z_order, 2000);
        assert_eq!(calls[1].0, "sync");
        assert_eq!(calls[1].3.as_ref().unwrap().window_id, 42);
        assert_eq!(calls[1].3.as_ref().unwrap().z_order, -5);
        assert_eq!(calls[2].0, "unmount:42");
    }

    #[test]
    fn ohos_mobile_hybrid_dispatches_clamped_z_and_safe_insets_and_rejects_detached() {
        let insets = HarmonySafeInsets {
            top: 48.0,
            right: 0.0,
            bottom: 34.0,
            left: 12.0,
        };
        let mut mobile = OhosMobileHybridSurfaceHost::new(400.0, 800.0, insets);
        let slot = sample_slot(1, 2000);
        assert!(matches!(
            mobile.mount(&slot),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert_eq!(mobile.geometry_for(slot.view_id), None);

        let bridge = std::sync::Arc::new(RecordingOhosBridge::default());
        assert!(matches!(
            mobile.attach_node_content(0, bridge.clone()),
            Err(FormaError::InvalidOperation { .. })
        ));
        mobile.attach_node_content(0xBEEF, bridge.clone()).unwrap();
        assert!(mobile.node_content_attached());

        mobile.mount(&slot).unwrap();
        let geom = mobile.geometry_for(slot.view_id).unwrap();
        assert_eq!(geom.window_id, 0);
        assert_eq!(geom.z_order, OHOS_MOBILE_MAX_NATIVE_Z_ORDER);
        assert_eq!(geom.visible_rect.x, 12.0);
        assert_eq!(geom.visible_rect.y, 48.0);
        assert_eq!(geom.visible_rect.width, 400.0 - 12.0);
        assert_eq!(geom.visible_rect.height, 800.0 - 48.0 - 34.0);

        // Failed mount must leave map untouched.
        let slot_b = sample_slot(2, 1200);
        *bridge.fail_next.lock().unwrap() = Some(FormaError::InvalidOperation {
            reason: String::from("mount boom"),
        });
        assert!(mobile.mount(&slot_b).is_err());
        assert_eq!(mobile.geometry_for(slot_b.view_id), None);

        mobile.sync_geometry(&sample_slot(1, 5000)).unwrap();
        assert_eq!(
            mobile.geometry_for(slot.view_id).unwrap().z_order,
            OHOS_MOBILE_MAX_NATIVE_Z_ORDER
        );
        mobile.unmount(slot.view_id).unwrap();
        assert_eq!(mobile.geometry_for(slot.view_id), None);

        let calls = bridge.calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].0, "mount");
        assert_eq!(calls[0].3.as_ref().unwrap().window_id, 0);
        assert_eq!(
            calls[0].3.as_ref().unwrap().z_order,
            OHOS_MOBILE_MAX_NATIVE_Z_ORDER
        );
        assert_eq!(calls[1].0, "sync");
        assert_eq!(
            calls[1].3.as_ref().unwrap().z_order,
            OHOS_MOBILE_MAX_NATIVE_Z_ORDER
        );
        assert_eq!(calls[2].0, "unmount:0");
    }

    #[test]
    fn node_content_hooks_reject_null_handle_cleanly() {
        let bridge = std::sync::Arc::new(RecordingOhosBridge::default());
        let slot = sample_slot(9, 10);
        let pc_geom = resolve_ohos_pc_geometry(&slot, 7);
        let mobile_geom =
            resolve_ohos_mobile_geometry(&slot, 400.0, 800.0, HarmonySafeInsets::default());

        let mut pc = OhosPcHybridSurfaceHost::new(7);
        assert!(matches!(
            pc.attach_node_content(0, bridge.clone()),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(!pc.node_content_attached());
        pc.set_content_handle(0);
        assert!(matches!(
            pc.mount(&slot),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert_eq!(pc.geometry_for(slot.view_id), None);

        let mut mobile =
            OhosMobileHybridSurfaceHost::new(400.0, 800.0, HarmonySafeInsets::default());
        assert!(matches!(
            mobile.attach_node_content(0, bridge.clone()),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(!mobile.node_content_attached());
        assert!(matches!(
            mobile.mount(&slot),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert_eq!(mobile.geometry_for(slot.view_id), None);

        // Even with a bridge passed directly, null content_handle=0 must fail before invoking hooks.
        assert!(matches!(
            dispatch_mount(EXT_PC, 0, Some(bridge.as_ref()), slot.view_id, &pc_geom),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            dispatch_sync(
                EXT_MOBILE,
                0,
                Some(bridge.as_ref()),
                slot.view_id,
                &mobile_geom
            ),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            dispatch_unmount(EXT_PC, 0, Some(bridge.as_ref()), 7, slot.view_id),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(bridge.calls.lock().unwrap().is_empty());
    }
}
