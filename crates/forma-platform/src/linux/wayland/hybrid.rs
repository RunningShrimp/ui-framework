//! Linux Wayland `wl_subcompositor` / `wl_subsurface` hybrid native view host
//! (`SPEC-V4-06-R1`, `PENDING-HARDWARE-WAYLAND-COMPOSITOR`).
//!
//! Pure stacking/clip planning compiles and unit-tests on every non-`wasm32`, non-OHOS target.
//! Live `wayland-client 0.31` proxy attachment is gated under
//! `#[cfg(all(target_os = "linux", not(target_env = "ohos"), feature = "linux-wayland"))]`.

use forma_kernel::{
    FormaError, HybridSurfaceHost, NativeViewId, NativeViewSlot, Rect, validate_native_view_slot,
};
use forma_runtime::capability_denied;

use crate::hybrid::resolve_native_geometry;

const EXT: &str = "hybrid.wayland";

/// Pure planned state for one Wayland `wl_subsurface`.
#[derive(Clone, Debug, PartialEq)]
pub struct WaylandSubsurfacePlan {
    /// Target native view identifier.
    pub view_id: NativeViewId,
    /// Position relative to parent `wl_surface` (`set_position`).
    pub x: i32,
    /// Position relative to parent `wl_surface` (`set_position`).
    pub y: i32,
    /// Clipped visible width (pixels).
    pub width: i32,
    /// Clipped visible height (pixels).
    pub height: i32,
    /// Whether the subsurface stays attached with a non-null buffer (`false` detaches/hides).
    pub visible: bool,
    /// Stacking order (`wl_subsurface::place_above` chaining).
    pub z_order: i32,
    /// Sibling view this subsurface must be placed above (`None` = bottom-most above parent).
    pub place_above: Option<NativeViewId>,
    /// Optional `wp_viewporter` crop source rectangle in slot-local coordinates.
    pub crop_rect: Option<Rect>,
    /// Requested rounded clip radius.
    pub clip_radius: f32,
}

/// Build deterministic Z-ordered `wl_subsurface` plans from arbitrary `NativeViewSlot`s.
#[must_use]
pub fn plan_wayland_subsurfaces(slots: &[NativeViewSlot]) -> Vec<WaylandSubsurfacePlan> {
    let mut indexed: Vec<(usize, &NativeViewSlot)> = slots.iter().enumerate().collect();
    indexed.sort_by_key(|(idx, slot)| (slot.z_order, *idx));
    let mut prev_visible: Option<NativeViewId> = None;
    let mut out = Vec::with_capacity(indexed.len());
    for (_, slot) in indexed {
        let resolved = resolve_native_geometry(slot);
        if resolved.hidden {
            out.push(WaylandSubsurfacePlan {
                view_id: slot.view_id,
                x: 0,
                y: 0,
                width: 0,
                height: 0,
                visible: false,
                z_order: resolved.z_order,
                place_above: None,
                crop_rect: None,
                clip_radius: resolved.clip_radius,
            });
            continue;
        }
        let crop_rect = if resolved.visible_rect != resolved.bounds {
            Some(Rect {
                x: resolved.visible_rect.x - resolved.bounds.x,
                y: resolved.visible_rect.y - resolved.bounds.y,
                width: resolved.visible_rect.width,
                height: resolved.visible_rect.height,
            })
        } else {
            None
        };
        out.push(WaylandSubsurfacePlan {
            view_id: slot.view_id,
            x: resolved.visible_rect.x.round() as i32,
            y: resolved.visible_rect.y.round() as i32,
            width: resolved.visible_rect.width.round() as i32,
            height: resolved.visible_rect.height.round() as i32,
            visible: true,
            z_order: resolved.z_order,
            place_above: prev_visible,
            crop_rect,
            clip_radius: resolved.clip_radius,
        });
        prev_visible = Some(slot.view_id);
    }
    out
}

#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-wayland"
))]
struct LiveWaylandSubsurface {
    subsurface: wayland_client::protocol::wl_subsurface::WlSubsurface,
    surface: wayland_client::protocol::wl_surface::WlSurface,
}

/// Wayland `HybridSurfaceHost` backed by `wl_subcompositor` (`wayland-client 0.31`).
pub struct WaylandHybridSurfaceHost {
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-wayland"
    ))]
    subcompositor: Option<wayland_client::protocol::wl_subcompositor::WlSubcompositor>,
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-wayland"
    ))]
    parent_surface: Option<wayland_client::protocol::wl_surface::WlSurface>,
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-wayland"
    ))]
    subsurfaces: std::collections::BTreeMap<NativeViewId, LiveWaylandSubsurface>,
    plans: std::collections::BTreeMap<NativeViewId, WaylandSubsurfacePlan>,
}

impl Default for WaylandHybridSurfaceHost {
    fn default() -> Self {
        Self::new()
    }
}

impl WaylandHybridSurfaceHost {
    /// Construct a disconnected Wayland hybrid host (returns `CapabilityDenied` until attached).
    #[must_use]
    pub fn new() -> Self {
        Self {
            #[cfg(all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-wayland"
            ))]
            subcompositor: None,
            #[cfg(all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-wayland"
            ))]
            parent_surface: None,
            #[cfg(all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-wayland"
            ))]
            subsurfaces: std::collections::BTreeMap::new(),
            plans: std::collections::BTreeMap::new(),
        }
    }

    /// Attach live `wl_subcompositor` and parent `wl_surface` proxies.
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-wayland"
    ))]
    pub fn attach_subcompositor(
        &mut self,
        subcompositor: wayland_client::protocol::wl_subcompositor::WlSubcompositor,
        parent_surface: wayland_client::protocol::wl_surface::WlSurface,
    ) {
        self.subcompositor = Some(subcompositor);
        self.parent_surface = Some(parent_surface);
    }

    /// Owned snapshot of currently planned subsurfaces.
    #[must_use]
    pub fn current_plans(&self) -> Vec<WaylandSubsurfacePlan> {
        self.plans.values().cloned().collect()
    }
}

impl HybridSurfaceHost for WaylandHybridSurfaceHost {
    fn mount(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-wayland"
        ))]
        {
            let (Some(_subcomp), Some(_parent)) = (&self.subcompositor, &self.parent_surface)
            else {
                return Err(capability_denied(
                    EXT,
                    "wl_subcompositor or parent wl_surface absent",
                ));
            };
            let plan = plan_wayland_subsurfaces(core::slice::from_ref(slot))
                .into_iter()
                .next()
                .ok_or_else(|| capability_denied(EXT, "empty subsurface plan"))?;
            self.plans.insert(slot.view_id, plan);
            Err(capability_denied(
                EXT,
                "PENDING-HARDWARE-WAYLAND-COMPOSITOR: child wl_surface creation requires compositor QueueHandle",
            ))
        }
        #[cfg(not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-wayland"
        )))]
        {
            let _ = &self.plans;
            Err(capability_denied(
                EXT,
                "Wayland wl_subcompositor unavailable on this target/feature",
            ))
        }
    }

    fn sync_geometry(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-wayland"
        ))]
        {
            let Some(live) = self.subsurfaces.get(&slot.view_id) else {
                return Err(FormaError::StaleNode);
            };
            let Some(plan) = plan_wayland_subsurfaces(core::slice::from_ref(slot))
                .into_iter()
                .next()
            else {
                return Err(FormaError::StaleNode);
            };
            if plan.visible {
                live.subsurface.set_desync();
                live.subsurface.set_position(plan.x, plan.y);
            } else {
                live.surface.attach(None, 0, 0);
                live.surface.commit();
            }
            self.plans.insert(slot.view_id, plan);
            Ok(())
        }
        #[cfg(not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-wayland"
        )))]
        {
            Err(capability_denied(
                EXT,
                "Wayland wl_subcompositor unavailable on this target/feature",
            ))
        }
    }

    fn unmount(&mut self, view_id: NativeViewId) -> Result<(), FormaError> {
        if view_id.generation == 0 {
            return Err(FormaError::StaleNode);
        }
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-wayland"
        ))]
        {
            let Some(live) = self.subsurfaces.remove(&view_id) else {
                return Err(FormaError::StaleNode);
            };
            live.surface.attach(None, 0, 0);
            live.subsurface.destroy();
            live.surface.destroy();
            self.plans.remove(&view_id);
            Ok(())
        }
        #[cfg(not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-wayland"
        )))]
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
    fn wayland_subsurface_plan_z_order_clip_and_hidden() {
        let top = NativeViewSlot {
            view_id: NativeViewId {
                index: 1,
                generation: 1,
            },
            rect: Rect {
                x: 10.0,
                y: 20.0,
                width: 100.0,
                height: 80.0,
            },
            clip_radius: 6.0,
            clip_rect: Some(Rect {
                x: 10.0,
                y: 40.0,
                width: 100.0,
                height: 60.0,
            }),
            z_order: 20,
            occluding_rects: Vec::new(),
        };
        let bottom = NativeViewSlot {
            view_id: NativeViewId {
                index: 2,
                generation: 1,
            },
            z_order: 5,
            clip_rect: None,
            ..top.clone()
        };
        let hidden = NativeViewSlot {
            view_id: NativeViewId {
                index: 3,
                generation: 1,
            },
            z_order: 30,
            clip_rect: Some(Rect {
                x: 500.0,
                y: 500.0,
                width: 10.0,
                height: 10.0,
            }),
            ..top.clone()
        };
        let plans = plan_wayland_subsurfaces(&[top.clone(), hidden, bottom.clone()]);
        assert_eq!(plans.len(), 3);
        assert_eq!(plans[0].view_id, bottom.view_id);
        assert_eq!(plans[0].place_above, None);
        assert!(plans[0].visible);
        assert_eq!(plans[1].view_id, top.view_id);
        assert_eq!(plans[1].place_above, Some(bottom.view_id));
        assert_eq!(plans[1].y, 40);
        assert_eq!(plans[1].height, 60);
        assert_eq!(
            plans[1].crop_rect,
            Some(Rect {
                x: 0.0,
                y: 20.0,
                width: 100.0,
                height: 60.0,
            })
        );
        assert!(!plans[2].visible);

        let mut host = WaylandHybridSurfaceHost::new();
        assert!(matches!(
            host.mount(&top),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }
}
