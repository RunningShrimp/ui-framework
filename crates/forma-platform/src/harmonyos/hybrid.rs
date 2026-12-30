//! HarmonyOS NEXT hybrid native view hosts (`OH_ArkUI_NodeContent`, `SPEC-V4-06-R1`).
//!
//! Explicitly splits:
//! - [`OhosPcHybridSurfaceHost`] (`HarmonyFormFactor::Pc2In1`, multi-window keyed by `window_id`, full `i32` Z-order).
//! - [`OhosMobileHybridSurfaceHost`] (`HarmonyFormFactor::Mobile`, single-window, applies `HarmonySafeInsets`
//!   clipping, and clamps `z_order` to [`OHOS_MOBILE_MAX_NATIVE_Z_ORDER`] so ArkUI system bars stay above).
//!
//! `FORMA_OHOS_ABI_VERSION` remains frozen at `2`; passing live ArkTS `ArkUI_NodeContentHandle*`
//! pointers across the C-ABI boundary is explicitly deferred (`NEEDS-ABI-V3`).

use std::collections::BTreeMap;

use forma_kernel::{
    FormaError, HybridSurfaceHost, NativeViewId, NativeViewSlot, Rect, validate_native_view_slot,
};
use forma_runtime::capability_denied;

use super::{HarmonyFormFactor, HarmonySafeInsets};
use crate::hybrid::resolve_native_geometry;

const EXT_PC: &str = "hybrid.harmonyos.pc";
const EXT_MOBILE: &str = "hybrid.harmonyos.mobile";

/// Maximum native overlay Z-order permitted on HarmonyOS Mobile (`>= 1000` reserved for system bars/dialogs).
pub const OHOS_MOBILE_MAX_NATIVE_Z_ORDER: i32 = 999;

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
#[derive(Debug, Default)]
pub struct OhosPcHybridSurfaceHost {
    active_window_id: u64,
    windows: BTreeMap<NativeViewId, OhosHybridGeometry>,
}

impl OhosPcHybridSurfaceHost {
    /// Construct a PC multi-window host targeting `window_id`.
    #[must_use]
    pub fn new(window_id: u64) -> Self {
        Self {
            active_window_id: window_id,
            windows: BTreeMap::new(),
        }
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
        let _geom = resolve_ohos_pc_geometry(slot, self.active_window_id);
        #[cfg(all(target_os = "linux", target_env = "ohos"))]
        {
            super::ffi::ohos_node_content_mount(EXT_PC)
        }
        #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
        {
            Err(capability_denied(
                EXT_PC,
                "OH_ArkUI_NodeContent unavailable on non-OHOS target",
            ))
        }
    }

    fn sync_geometry(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        let Some(existing) = self.windows.get(&slot.view_id) else {
            return Err(FormaError::StaleNode);
        };
        let _geom = resolve_ohos_pc_geometry(slot, existing.window_id);
        #[cfg(all(target_os = "linux", target_env = "ohos"))]
        {
            super::ffi::ohos_node_content_sync(EXT_PC)
        }
        #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
        {
            Err(capability_denied(
                EXT_PC,
                "OH_ArkUI_NodeContent unavailable on non-OHOS target",
            ))
        }
    }

    fn unmount(&mut self, view_id: NativeViewId) -> Result<(), FormaError> {
        if view_id.generation == 0 || self.windows.remove(&view_id).is_none() {
            return Err(FormaError::StaleNode);
        }
        Ok(())
    }
}

/// HarmonyOS-Mobile single-window `HybridSurfaceHost` (`PENDING-HARDWARE-OHOS-MOBILE`).
#[derive(Debug)]
pub struct OhosMobileHybridSurfaceHost {
    viewport_w: f32,
    viewport_h: f32,
    insets: HarmonySafeInsets,
    views: BTreeMap<NativeViewId, OhosHybridGeometry>,
}

impl OhosMobileHybridSurfaceHost {
    /// Construct a Mobile single-window host with viewport size and safe-area avoid insets.
    #[must_use]
    pub fn new(viewport_w: f32, viewport_h: f32, insets: HarmonySafeInsets) -> Self {
        Self {
            viewport_w,
            viewport_h,
            insets,
            views: BTreeMap::new(),
        }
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
        let _geom =
            resolve_ohos_mobile_geometry(slot, self.viewport_w, self.viewport_h, self.insets);
        #[cfg(all(target_os = "linux", target_env = "ohos"))]
        {
            super::ffi::ohos_node_content_mount(EXT_MOBILE)
        }
        #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
        {
            Err(capability_denied(
                EXT_MOBILE,
                "OH_ArkUI_NodeContent unavailable on non-OHOS target",
            ))
        }
    }

    fn sync_geometry(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        if !self.views.contains_key(&slot.view_id) {
            return Err(FormaError::StaleNode);
        }
        let _geom =
            resolve_ohos_mobile_geometry(slot, self.viewport_w, self.viewport_h, self.insets);
        #[cfg(all(target_os = "linux", target_env = "ohos"))]
        {
            super::ffi::ohos_node_content_sync(EXT_MOBILE)
        }
        #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
        {
            Err(capability_denied(
                EXT_MOBILE,
                "OH_ArkUI_NodeContent unavailable on non-OHOS target",
            ))
        }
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
}
