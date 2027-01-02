//! Linux Wayland `wl_subcompositor` / `wl_subsurface` hybrid native view host
//! (`SPEC-V4-06-R1`, `SPEC-V5-03-R2`).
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
struct SubsurfaceNoopData;

#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-wayland"
))]
impl wayland_client::backend::ObjectData for SubsurfaceNoopData {
    fn event(
        self: std::sync::Arc<Self>,
        _backend: &wayland_client::backend::Backend,
        _msg: wayland_client::backend::protocol::Message<
            wayland_client::backend::ObjectId,
            std::os::fd::OwnedFd,
        >,
    ) -> Option<std::sync::Arc<dyn wayland_client::backend::ObjectData>> {
        // `wl_surface` events carry no `new_id` arguments; `wl_subcompositor`, `wl_subsurface`,
        // and `wl_region` define zero events.
        None
    }

    fn destroyed(&self, _object_id: wayland_client::backend::ObjectId) {}

    fn data_as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-wayland"
))]
struct LiveWaylandSubsurface {
    viewport: Option<wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport>,
    viewport_configured: bool,
    subsurface: wayland_client::protocol::wl_subsurface::WlSubsurface,
    surface: wayland_client::protocol::wl_surface::WlSurface,
    z_order: i32,
    mount_seq: u64,
    visible: bool,
    destroyed: bool,
}

#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-wayland"
))]
pub(super) fn destroy_subsurface_proxies(
    viewport: &mut Option<wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport>,
    subsurface: &wayland_client::protocol::wl_subsurface::WlSubsurface,
    surface: &wayland_client::protocol::wl_surface::WlSurface,
) {
    // Destroy wp_viewport before wl_subsurface, and wl_subsurface strictly before wl_surface.
    if let Some(vp) = viewport.take() {
        vp.destroy();
    }
    subsurface.destroy();
    surface.destroy();
}

#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-wayland"
))]
impl Drop for LiveWaylandSubsurface {
    fn drop(&mut self) {
        if !self.destroyed {
            self.surface.attach(None, 0, 0);
            self.surface.commit();
            destroy_subsurface_proxies(&mut self.viewport, &self.subsurface, &self.surface);
            self.destroyed = true;
        }
    }
}

#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-wayland"
))]
fn reject_unsupported_rounded_clip(clip_radius: f32) -> Result<(), FormaError> {
    if clip_radius > 0.0 {
        return Err(capability_denied(
            EXT,
            "Wayland wl_subsurface visual rounded clip (clip_radius > 0) is unsupported",
        ));
    }
    Ok(())
}

#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-wayland"
))]
pub(super) fn checked_viewport_source(crop: Rect) -> Result<(f64, f64, f64, f64), FormaError> {
    const WL_FIXED_MAX: f64 = i32::MAX as f64 / 256.0;
    let raw_x = f64::from(crop.x);
    let raw_y = f64::from(crop.y);
    let w = f64::from(crop.width);
    let h = f64::from(crop.height);
    if !raw_x.is_finite() || !raw_y.is_finite() || !w.is_finite() || !h.is_finite() {
        return Err(FormaError::InvalidOperation {
            reason: "Wayland wp_viewport crop_rect must be finite".to_owned(),
        });
    }
    if raw_x < 0.0 || raw_y < 0.0 {
        return Err(FormaError::InvalidOperation {
            reason: "Wayland wp_viewport crop_rect origin must be non-negative".to_owned(),
        });
    }
    // Canonicalize -0.0 to +0.0 without masking negative origins.
    let x = if raw_x == 0.0 { 0.0 } else { raw_x };
    let y = if raw_y == 0.0 { 0.0 } else { raw_y };
    if w * 256.0 < 1.0 || h * 256.0 < 1.0 {
        return Err(FormaError::InvalidOperation {
            reason: "Wayland wp_viewport crop_rect size must be >= 1/256".to_owned(),
        });
    }
    if x > WL_FIXED_MAX || y > WL_FIXED_MAX || w > WL_FIXED_MAX || h > WL_FIXED_MAX {
        return Err(FormaError::InvalidOperation {
            reason: "Wayland wp_viewport crop_rect exceeds wl_fixed_t 24.8 range".to_owned(),
        });
    }
    if x + w > WL_FIXED_MAX || y + h > WL_FIXED_MAX {
        return Err(FormaError::InvalidOperation {
            reason: "Wayland wp_viewport crop_rect bounds exceed wl_fixed_t 24.8 range".to_owned(),
        });
    }
    Ok((x, y, w, h))
}

#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-wayland"
))]
fn apply_viewport(
    viewporter: Option<&wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter>,
    surface: &wayland_client::protocol::wl_surface::WlSurface,
    viewport: &mut Option<wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport>,
    viewport_configured: &mut bool,
    plan: &WaylandSubsurfacePlan,
) -> Result<(), FormaError> {
    use wayland_client::Proxy;
    use wayland_protocols::wp::viewporter::client::{wp_viewport::WpViewport, wp_viewporter};

    if plan.visible
        && plan.width > 0
        && plan.height > 0
        && let Some(crop) = plan.crop_rect
    {
        let (sx, sy, sw, sh) = checked_viewport_source(crop)?;
        let Some(vp_mgr) = viewporter else {
            return Err(capability_denied(
                EXT,
                "compositor did not advertise wp_viewporter for crop_rect",
            ));
        };
        if viewport.is_none() {
            let vp: WpViewport = vp_mgr
                .send_constructor(
                    wp_viewporter::Request::GetViewport {
                        surface: surface.clone(),
                    },
                    std::sync::Arc::new(SubsurfaceNoopData),
                )
                .map_err(|_| capability_denied(EXT, "failed to create wp_viewport"))?;
            *viewport = Some(vp);
        }
        if let Some(vp) = viewport.as_ref() {
            vp.set_source(sx, sy, sw, sh);
            vp.set_destination(plan.width, plan.height);
            *viewport_configured = true;
        }
    } else if *viewport_configured && let Some(vp) = viewport.as_ref() {
        // Per viewporter.xml, all -1 unsets source/destination crop.
        vp.set_source(-1.0, -1.0, -1.0, -1.0);
        vp.set_destination(-1, -1);
        *viewport_configured = false;
    }
    Ok(())
}

#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-wayland"
))]
fn apply_input_region(
    compositor: &wayland_client::protocol::wl_compositor::WlCompositor,
    surface: &wayland_client::protocol::wl_surface::WlSurface,
    resolved: &crate::hybrid::ResolvedNativeGeometry,
    plan: &WaylandSubsurfacePlan,
) -> Result<(), FormaError> {
    use wayland_client::Proxy;
    use wayland_client::protocol::{wl_compositor, wl_region::WlRegion};

    let region: WlRegion = compositor
        .send_constructor(
            wl_compositor::Request::CreateRegion {},
            std::sync::Arc::new(SubsurfaceNoopData),
        )
        .map_err(|_| capability_denied(EXT, "failed to allocate wl_region"))?;
    if plan.visible && plan.width > 0 && plan.height > 0 {
        region.add(0, 0, plan.width, plan.height);
        for occ in &resolved.occluding_rects {
            let x0 = (occ.x - resolved.visible_rect.x).round() as i32;
            let y0 = (occ.y - resolved.visible_rect.y).round() as i32;
            let x1 = (occ.x + occ.width - resolved.visible_rect.x).round() as i32;
            let y1 = (occ.y + occ.height - resolved.visible_rect.y).round() as i32;
            let w = x1 - x0;
            let h = y1 - y0;
            if w > 0 && h > 0 {
                region.subtract(x0, y0, w, h);
            }
        }
    }
    surface.set_input_region(Some(&region));
    region.destroy();
    Ok(())
}

#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-wayland"
))]
fn restack_subsurfaces(
    parent: &wayland_client::protocol::wl_surface::WlSurface,
    subsurfaces: &std::collections::BTreeMap<NativeViewId, LiveWaylandSubsurface>,
) {
    let mut visible: Vec<&LiveWaylandSubsurface> =
        subsurfaces.values().filter(|live| live.visible).collect();
    visible.sort_by_key(|live| (live.z_order, live.mount_seq));
    let mut prev_surface: Option<&wayland_client::protocol::wl_surface::WlSurface> = None;
    for live in visible {
        match prev_surface {
            None => live.subsurface.place_above(parent),
            Some(prev) => live.subsurface.place_above(prev),
        }
        prev_surface = Some(&live.surface);
    }
}

#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-wayland"
))]
fn flush_backend(
    compositor: &wayland_client::protocol::wl_compositor::WlCompositor,
) -> Result<(), FormaError> {
    use wayland_client::Proxy;
    use wayland_client::backend::WaylandError;

    let backend = compositor
        .backend()
        .upgrade()
        .ok_or_else(|| capability_denied(EXT, "Wayland backend disconnected"))?;
    match backend.flush() {
        Ok(()) => Ok(()),
        Err(WaylandError::Io(err)) if err.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
        Err(err) => Err(FormaError::Platform {
            code: 0,
            message: format!("Wayland flush failed: {err}"),
        }),
    }
}

/// Wayland `HybridSurfaceHost` backed by `wl_subcompositor` (`wayland-client 0.31`).
pub struct WaylandHybridSurfaceHost {
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-wayland"
    ))]
    compositor: Option<wayland_client::protocol::wl_compositor::WlCompositor>,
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
    viewporter: Option<wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter>,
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
    next_mount_seq: u64,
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
            compositor: None,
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
            viewporter: None,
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
            next_mount_seq: 0,
            #[cfg(all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-wayland"
            ))]
            subsurfaces: std::collections::BTreeMap::new(),
            plans: std::collections::BTreeMap::new(),
        }
    }

    /// Attach live `wl_compositor`, optional `wl_subcompositor`, and parent `wl_surface` proxies.
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-wayland"
    ))]
    pub fn attach_compositor(
        &mut self,
        compositor: wayland_client::protocol::wl_compositor::WlCompositor,
        subcompositor: Option<wayland_client::protocol::wl_subcompositor::WlSubcompositor>,
        parent_surface: wayland_client::protocol::wl_surface::WlSurface,
    ) {
        self.compositor = Some(compositor);
        self.subcompositor = subcompositor;
        self.parent_surface = Some(parent_surface);
    }

    /// Attach an optional live `wp_viewporter` global proxy used to enforce `crop_rect`.
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-wayland"
    ))]
    pub fn attach_viewporter(
        &mut self,
        viewporter: Option<wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter>,
    ) {
        self.viewporter = viewporter;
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
            use wayland_client::Proxy;
            use wayland_client::protocol::{
                wl_compositor, wl_subcompositor, wl_subsurface::WlSubsurface, wl_surface::WlSurface,
            };

            if self.subsurfaces.contains_key(&slot.view_id) {
                return Err(FormaError::InvalidOperation {
                    reason: format!("native view {:?} already mounted", slot.view_id),
                });
            }
            let (Some(compositor), Some(parent)) = (&self.compositor, &self.parent_surface) else {
                return Err(capability_denied(
                    EXT,
                    "wl_compositor or parent wl_surface absent",
                ));
            };
            let Some(subcomp) = &self.subcompositor else {
                return Err(capability_denied(
                    EXT,
                    "compositor did not advertise wl_subcompositor",
                ));
            };
            let resolved = resolve_native_geometry(slot);
            let plan = plan_wayland_subsurfaces(core::slice::from_ref(slot))
                .into_iter()
                .next()
                .ok_or_else(|| capability_denied(EXT, "empty subsurface plan"))?;
            reject_unsupported_rounded_clip(resolved.clip_radius)?;
            if plan.visible && plan.crop_rect.is_some() && self.viewporter.is_none() {
                return Err(capability_denied(
                    EXT,
                    "compositor did not advertise wp_viewporter for crop_rect",
                ));
            }
            if let Some(crop) = plan.crop_rect
                && plan.visible
                && plan.width > 0
                && plan.height > 0
            {
                let _ = checked_viewport_source(crop)?;
            }
            let child_surface: WlSurface = compositor
                .send_constructor(
                    wl_compositor::Request::CreateSurface {},
                    std::sync::Arc::new(SubsurfaceNoopData),
                )
                .map_err(|_| capability_denied(EXT, "failed to create child wl_surface"))?;
            let subsurface: WlSubsurface = match subcomp.send_constructor(
                wl_subcompositor::Request::GetSubsurface {
                    surface: child_surface.clone(),
                    parent: parent.clone(),
                },
                std::sync::Arc::new(SubsurfaceNoopData),
            ) {
                Ok(sub) => sub,
                Err(_) => {
                    child_surface.destroy();
                    return Err(capability_denied(EXT, "failed to create wl_subsurface"));
                }
            };
            let mut viewport = None;
            let mut viewport_configured = false;
            if let Err(err) = apply_viewport(
                self.viewporter.as_ref(),
                &child_surface,
                &mut viewport,
                &mut viewport_configured,
                &plan,
            ) {
                destroy_subsurface_proxies(&mut viewport, &subsurface, &child_surface);
                return Err(err);
            }
            subsurface.set_desync();
            if plan.visible {
                subsurface.set_position(plan.x, plan.y);
            } else {
                child_surface.attach(None, 0, 0);
            }
            if let Err(err) = apply_input_region(compositor, &child_surface, &resolved, &plan) {
                destroy_subsurface_proxies(&mut viewport, &subsurface, &child_surface);
                return Err(err);
            }
            child_surface.commit();
            let seq = self.next_mount_seq;
            self.next_mount_seq = self.next_mount_seq.saturating_add(1);
            let z_order = plan.z_order;
            let visible = plan.visible;
            self.subsurfaces.insert(
                slot.view_id,
                LiveWaylandSubsurface {
                    viewport,
                    viewport_configured,
                    subsurface,
                    surface: child_surface,
                    z_order,
                    mount_seq: seq,
                    visible,
                    destroyed: false,
                },
            );
            self.plans.insert(slot.view_id, plan);
            restack_subsurfaces(parent, &self.subsurfaces);
            parent.commit();
            flush_backend(compositor)?;
            Ok(())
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
            if !self.subsurfaces.contains_key(&slot.view_id) {
                return Err(FormaError::StaleNode);
            }
            let (Some(compositor), Some(parent)) = (&self.compositor, &self.parent_surface) else {
                return Err(capability_denied(
                    EXT,
                    "wl_compositor or parent wl_surface absent",
                ));
            };
            let resolved = resolve_native_geometry(slot);
            let Some(plan) = plan_wayland_subsurfaces(core::slice::from_ref(slot))
                .into_iter()
                .next()
            else {
                return Err(FormaError::StaleNode);
            };
            reject_unsupported_rounded_clip(resolved.clip_radius)?;
            if plan.visible && plan.crop_rect.is_some() && self.viewporter.is_none() {
                return Err(capability_denied(
                    EXT,
                    "compositor did not advertise wp_viewporter for crop_rect",
                ));
            }
            let viewporter = self.viewporter.as_ref();
            let Some(live) = self.subsurfaces.get_mut(&slot.view_id) else {
                return Err(FormaError::StaleNode);
            };
            apply_viewport(
                viewporter,
                &live.surface,
                &mut live.viewport,
                &mut live.viewport_configured,
                &plan,
            )?;
            let old_z = live.z_order;
            let old_visible = live.visible;
            if plan.visible {
                live.subsurface.set_position(plan.x, plan.y);
            } else {
                live.surface.attach(None, 0, 0);
            }
            apply_input_region(compositor, &live.surface, &resolved, &plan)?;
            live.surface.commit();
            let new_z = plan.z_order;
            let new_visible = plan.visible;
            live.z_order = new_z;
            live.visible = new_visible;
            self.plans.insert(slot.view_id, plan);
            if old_z != new_z || old_visible != new_visible {
                restack_subsurfaces(parent, &self.subsurfaces);
            }
            parent.commit();
            flush_backend(compositor)?;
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
            let Some(mut live) = self.subsurfaces.remove(&view_id) else {
                return Err(FormaError::StaleNode);
            };
            live.surface.attach(None, 0, 0);
            live.surface.commit();
            destroy_subsurface_proxies(&mut live.viewport, &live.subsurface, &live.surface);
            live.destroyed = true;
            self.plans.remove(&view_id);
            if let (Some(compositor), Some(parent)) = (&self.compositor, &self.parent_surface) {
                parent.commit();
                let _ = flush_backend(compositor);
            }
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

    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-wayland"
    ))]
    mod live_tests {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixStream;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};
        use std::time::Duration;

        use wayland_client::protocol::wl_compositor::WlCompositor;
        use wayland_client::protocol::wl_registry::WlRegistry;
        use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
        use wayland_client::protocol::wl_surface::WlSurface;
        use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop, globals};

        use super::*;

        #[derive(Clone, Debug, PartialEq, Eq)]
        struct WirePacket {
            object_id: u32,
            opcode: u16,
            args: Vec<u32>,
        }

        fn push_wl_string(buf: &mut Vec<u8>, s: &str) {
            let bytes = s.as_bytes();
            let len_with_nul = (bytes.len() + 1) as u32;
            buf.extend_from_slice(&len_with_nul.to_ne_bytes());
            buf.extend_from_slice(bytes);
            buf.push(0);
            while !buf.len().is_multiple_of(4) {
                buf.push(0);
            }
        }

        fn send_packet(sock: &mut UnixStream, object_id: u32, opcode: u16, payload: &[u8]) {
            let size = (8 + payload.len()) as u32;
            let header = (size << 16) | u32::from(opcode);
            let mut msg = Vec::with_capacity(8 + payload.len());
            msg.extend_from_slice(&object_id.to_ne_bytes());
            msg.extend_from_slice(&header.to_ne_bytes());
            msg.extend_from_slice(payload);
            let _ = sock.write_all(&msg);
        }

        fn send_global(
            sock: &mut UnixStream,
            registry_id: u32,
            name: u32,
            interface: &str,
            version: u32,
        ) {
            let mut payload = Vec::new();
            payload.extend_from_slice(&name.to_ne_bytes());
            push_wl_string(&mut payload, interface);
            payload.extend_from_slice(&version.to_ne_bytes());
            send_packet(sock, registry_id, 0, &payload);
        }

        fn decode_bind_name_and_id(args: &[u32]) -> Option<(u32, u32)> {
            if args.len() < 4 {
                return None;
            }
            let name = args[0];
            let new_id = *args.last()?;
            Some((name, new_id))
        }

        fn spawn_mock_wayland_server(
            mut server_sock: UnixStream,
            advertise_subcompositor: bool,
        ) -> (
            Arc<Mutex<Vec<WirePacket>>>,
            Arc<AtomicBool>,
            std::thread::JoinHandle<()>,
        ) {
            let packets = Arc::new(Mutex::new(Vec::new()));
            let stop = Arc::new(AtomicBool::new(false));
            let packets_bg = Arc::clone(&packets);
            let stop_bg = Arc::clone(&stop);
            let _ = server_sock.set_read_timeout(Some(Duration::from_millis(50)));

            let handle = std::thread::spawn(move || {
                let mut registry_id: Option<u32> = None;
                let mut header_buf = [0u8; 8];
                while !stop_bg.load(Ordering::Relaxed) {
                    let mut filled = 0usize;
                    let mut disconnected = false;
                    while filled < 8 {
                        match server_sock.read(&mut header_buf[filled..]) {
                            Ok(0) => {
                                disconnected = true;
                                break;
                            }
                            Ok(n) => filled += n,
                            Err(err)
                                if matches!(
                                    err.kind(),
                                    std::io::ErrorKind::WouldBlock
                                        | std::io::ErrorKind::TimedOut
                                        | std::io::ErrorKind::Interrupted
                                ) =>
                            {
                                if stop_bg.load(Ordering::Relaxed) {
                                    disconnected = true;
                                    break;
                                }
                            }
                            Err(_) => {
                                disconnected = true;
                                break;
                            }
                        }
                    }
                    if disconnected {
                        break;
                    }
                    let object_id = u32::from_ne_bytes([
                        header_buf[0],
                        header_buf[1],
                        header_buf[2],
                        header_buf[3],
                    ]);
                    let size_op = u32::from_ne_bytes([
                        header_buf[4],
                        header_buf[5],
                        header_buf[6],
                        header_buf[7],
                    ]);
                    let size = (size_op >> 16) as usize;
                    let opcode = (size_op & 0xFFFF) as u16;
                    let payload_len = size.saturating_sub(8);
                    let mut payload = vec![0u8; payload_len];
                    if payload_len > 0 && server_sock.read_exact(&mut payload).is_err() {
                        break;
                    }
                    let args: Vec<u32> = payload
                        .chunks_exact(4)
                        .map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]))
                        .collect();

                    if object_id == 1 && opcode == 1 && !args.is_empty() {
                        // wl_display::get_registry
                        let reg_id = args[0];
                        registry_id = Some(reg_id);
                        send_global(&mut server_sock, reg_id, 1, "wl_compositor", 4);
                        if advertise_subcompositor {
                            send_global(&mut server_sock, reg_id, 2, "wl_subcompositor", 1);
                            send_global(&mut server_sock, reg_id, 3, "wp_viewporter", 1);
                        }
                    } else if object_id == 1 && opcode == 0 && !args.is_empty() {
                        // wl_display::sync -> wl_callback::done + wl_display::delete_id
                        let cb_id = args[0];
                        let mut done_payload = Vec::with_capacity(4);
                        done_payload.extend_from_slice(&0u32.to_ne_bytes());
                        send_packet(&mut server_sock, cb_id, 0, &done_payload);
                        let mut del_payload = Vec::with_capacity(4);
                        del_payload.extend_from_slice(&cb_id.to_ne_bytes());
                        send_packet(&mut server_sock, 1, 1, &del_payload);
                    } else if registry_id == Some(object_id) && opcode == 0 {
                        let _ = decode_bind_name_and_id(&args);
                    }

                    packets_bg.lock().unwrap().push(WirePacket {
                        object_id,
                        opcode,
                        args,
                    });
                }
            });

            (packets, stop, handle)
        }

        struct ClientState;

        impl Dispatch<WlRegistry, globals::GlobalListContents> for ClientState {
            fn event(
                _state: &mut Self,
                _proxy: &WlRegistry,
                _event: wayland_client::protocol::wl_registry::Event,
                _data: &globals::GlobalListContents,
                _conn: &Connection,
                _qh: &QueueHandle<Self>,
            ) {
            }
        }

        delegate_noop!(ClientState: ignore WlCompositor);
        delegate_noop!(ClientState: ignore WlSubcompositor);
        delegate_noop!(ClientState: ignore WlSurface);
        delegate_noop!(ClientState: ignore wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter);

        #[test]
        fn wayland_hybrid_wire_subsurface_lifecycle_and_missing_global() {
            let (client_sock, server_sock) = UnixStream::pair().unwrap();
            let (packets, stop, server_thread) = spawn_mock_wayland_server(server_sock, true);
            let conn = Connection::from_socket(client_sock).unwrap();
            let (globals, mut queue) = globals::registry_queue_init::<ClientState>(&conn).unwrap();
            let qh = queue.handle();
            let comp: WlCompositor = globals.bind(&qh, 1..=4, ()).unwrap();
            let subcomp: WlSubcompositor = globals.bind(&qh, 1..=1, ()).unwrap();
            let viewporter: wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter =
                globals.bind(&qh, 1..=1, ()).unwrap();
            let parent: WlSurface = comp.create_surface(&qh, ());
            let mut state = ClientState;
            queue.roundtrip(&mut state).unwrap();

            use wayland_client::Proxy;
            let comp_id = comp.id().protocol_id();
            let subcomp_id = subcomp.id().protocol_id();
            let parent_id = parent.id().protocol_id();

            let mut slot_a = NativeViewSlot {
                view_id: NativeViewId {
                    index: 1,
                    generation: 1,
                },
                rect: Rect {
                    x: 20.0,
                    y: 40.0,
                    width: 120.0,
                    height: 80.0,
                },
                clip_radius: 0.0,
                clip_rect: Some(Rect {
                    x: 20.0,
                    y: 60.0,
                    width: 120.0,
                    height: 80.0,
                }),
                z_order: 1,
                occluding_rects: vec![Rect {
                    x: 30.0,
                    y: 70.0,
                    width: 40.0,
                    height: 20.0,
                }],
            };
            let slot_b = NativeViewSlot {
                view_id: NativeViewId {
                    index: 2,
                    generation: 1,
                },
                rect: Rect {
                    x: 10.0,
                    y: 10.0,
                    width: 100.0,
                    height: 100.0,
                },
                clip_radius: 0.0,
                clip_rect: None,
                z_order: 5,
                occluding_rects: Vec::new(),
            };

            // Missing wl_subcompositor global must return CapabilityDenied and emit zero get_subsurface calls.
            packets.lock().unwrap().clear();
            let mut missing_host = WaylandHybridSurfaceHost::new();
            missing_host.attach_compositor(comp.clone(), None, parent.clone());
            assert!(matches!(
                missing_host.mount(&slot_a),
                Err(FormaError::CapabilityDenied { ref extension, .. }) if extension == EXT
            ));
            queue.roundtrip(&mut state).unwrap();
            assert!(
                !packets
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|p| p.object_id == subcomp_id && p.opcode == 1)
            );

            // Full lifecycle with wl_subcompositor and wp_viewporter attached.
            packets.lock().unwrap().clear();
            let mut host = WaylandHybridSurfaceHost::new();
            host.attach_compositor(comp.clone(), Some(subcomp.clone()), parent.clone());
            host.attach_viewporter(Some(viewporter.clone()));
            host.mount(&slot_a).unwrap();
            queue.roundtrip(&mut state).unwrap();

            let p_mount_a = packets.lock().unwrap().clone();
            let surf_a = p_mount_a
                .iter()
                .find(|p| p.object_id == comp_id && p.opcode == 0)
                .expect("create_surface for slot_a")
                .args[0];
            let sub_a = p_mount_a
                .iter()
                .find(|p| p.object_id == subcomp_id && p.opcode == 1)
                .expect("get_subsurface for slot_a")
                .args[0];
            let reg_a = p_mount_a
                .iter()
                .find(|p| p.object_id == comp_id && p.opcode == 1)
                .expect("create_region for slot_a")
                .args[0];
            assert!(
                p_mount_a
                    .iter()
                    .any(|p| p.object_id == sub_a && p.opcode == 5),
                "expected wl_subsurface::set_desync"
            );
            assert!(
                p_mount_a
                    .iter()
                    .any(|p| { p.object_id == sub_a && p.opcode == 1 && p.args == vec![20, 60] }),
                "expected wl_subsurface::set_position(20, 60)"
            );
            assert!(
                p_mount_a.iter().any(|p| {
                    p.object_id == reg_a && p.opcode == 1 && p.args == vec![0, 0, 120, 60]
                }),
                "expected wl_region::add(0, 0, 120, 60)"
            );
            assert!(
                p_mount_a.iter().any(|p| {
                    p.object_id == reg_a && p.opcode == 2 && p.args == vec![10, 10, 40, 20]
                }),
                "expected wl_region::subtract(10, 10, 40, 20)"
            );
            assert!(
                p_mount_a
                    .iter()
                    .any(|p| p.object_id == surf_a && p.opcode == 5 && p.args == vec![reg_a]),
                "expected wl_surface::set_input_region"
            );
            assert!(
                p_mount_a
                    .iter()
                    .any(|p| p.object_id == reg_a && p.opcode == 0),
                "expected wl_region::destroy"
            );
            assert!(
                p_mount_a
                    .iter()
                    .any(|p| p.object_id == surf_a && p.opcode == 6),
                "expected child wl_surface::commit"
            );
            assert!(
                p_mount_a
                    .iter()
                    .any(|p| p.object_id == parent_id && p.opcode == 6),
                "expected parent wl_surface::commit"
            );

            // Duplicate mount fails closed without emitting another create_surface.
            packets.lock().unwrap().clear();
            assert!(matches!(
                host.mount(&slot_a),
                Err(FormaError::InvalidOperation { .. })
            ));
            queue.roundtrip(&mut state).unwrap();
            assert!(
                !packets
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|p| p.object_id == comp_id && p.opcode == 0)
            );

            // Mount slot_b (z_order=5), then swap slot_a above slot_b (z_order=20).
            packets.lock().unwrap().clear();
            host.mount(&slot_b).unwrap();
            queue.roundtrip(&mut state).unwrap();
            let p_mount_b = packets.lock().unwrap().clone();
            let surf_b = p_mount_b
                .iter()
                .find(|p| p.object_id == comp_id && p.opcode == 0)
                .expect("create_surface for slot_b")
                .args[0];
            let sub_b = p_mount_b
                .iter()
                .find(|p| p.object_id == subcomp_id && p.opcode == 1)
                .expect("get_subsurface for slot_b")
                .args[0];

            packets.lock().unwrap().clear();
            slot_a.z_order = 20;
            host.sync_geometry(&slot_a).unwrap();
            queue.roundtrip(&mut state).unwrap();
            assert!(
                packets
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|p| p.object_id == sub_a && p.opcode == 2 && p.args == vec![surf_b]),
                "expected place_above(surf_b) for sub_a after Z-order swap"
            );

            // Scroll slot_a off-screen: attach(null, 0, 0), empty wl_region, commit.
            packets.lock().unwrap().clear();
            slot_a.clip_rect = Some(Rect {
                x: 500.0,
                y: 500.0,
                width: 10.0,
                height: 10.0,
            });
            host.sync_geometry(&slot_a).unwrap();
            queue.roundtrip(&mut state).unwrap();
            let p_hide = packets.lock().unwrap().clone();
            assert!(
                p_hide
                    .iter()
                    .any(|p| p.object_id == surf_a && p.opcode == 1 && p.args == vec![0, 0, 0]),
                "expected wl_surface::attach(None, 0, 0) when scrolled off"
            );
            let hide_reg = p_hide
                .iter()
                .find(|p| p.object_id == comp_id && p.opcode == 1)
                .expect("empty region created when hiding")
                .args[0];
            assert!(
                !p_hide
                    .iter()
                    .any(|p| p.object_id == hide_reg && p.opcode == 1),
                "hidden slot input region must stay empty"
            );
            assert!(
                p_hide
                    .iter()
                    .any(|p| p.object_id == surf_a && p.opcode == 6),
                "expected commit when hiding"
            );

            // Unmount both: wl_subsurface::destroy MUST strictly precede wl_surface::destroy.
            packets.lock().unwrap().clear();
            host.unmount(slot_a.view_id).unwrap();
            host.unmount(slot_b.view_id).unwrap();
            assert!(matches!(
                host.unmount(slot_a.view_id),
                Err(FormaError::StaleNode)
            ));
            assert!(matches!(
                host.unmount(NativeViewId {
                    index: 0,
                    generation: 0,
                }),
                Err(FormaError::StaleNode)
            ));
            queue.roundtrip(&mut state).unwrap();
            let p_unmount = packets.lock().unwrap().clone();
            let sub_a_del = p_unmount
                .iter()
                .position(|p| p.object_id == sub_a && p.opcode == 0)
                .expect("sub_a destroy");
            let surf_a_del = p_unmount
                .iter()
                .position(|p| p.object_id == surf_a && p.opcode == 0)
                .expect("surf_a destroy");
            assert!(sub_a_del < surf_a_del);
            let sub_b_del = p_unmount
                .iter()
                .position(|p| p.object_id == sub_b && p.opcode == 0)
                .expect("sub_b destroy");
            let surf_b_del = p_unmount
                .iter()
                .position(|p| p.object_id == surf_b && p.opcode == 0)
                .expect("surf_b destroy");
            assert!(sub_b_del < surf_b_del);

            drop(host);
            drop(parent);
            drop(viewporter);
            drop(subcomp);
            drop(comp);
            drop(queue);
            drop(conn);
            stop.store(true, Ordering::Relaxed);
            server_thread.join().unwrap();
        }

        #[test]
        #[ignore = "requires live WAYLAND_DISPLAY (run under headless weston)"]
        fn wayland_weston_subsurface_mount_position_z_order_destroy() {
            let conn = Connection::connect_to_env().expect("connect WAYLAND_DISPLAY");
            let (globals, mut queue) = globals::registry_queue_init::<ClientState>(&conn).unwrap();
            let qh = queue.handle();
            let comp: WlCompositor = globals.bind(&qh, 1..=4, ()).unwrap();
            let subcomp: WlSubcompositor = globals.bind(&qh, 1..=1, ()).unwrap();
            let viewporter: wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter =
                globals.bind(&qh, 1..=1, ()).unwrap();
            let parent: WlSurface = comp.create_surface(&qh, ());
            let mut state = ClientState;
            queue.roundtrip(&mut state).unwrap();

            let mut slot_a = NativeViewSlot {
                view_id: NativeViewId {
                    index: 1,
                    generation: 1,
                },
                rect: Rect {
                    x: 16.0,
                    y: 24.0,
                    width: 120.0,
                    height: 80.0,
                },
                clip_radius: 0.0,
                clip_rect: Some(Rect {
                    x: 16.0,
                    y: 34.0,
                    width: 120.0,
                    height: 60.0,
                }),
                z_order: 1,
                occluding_rects: vec![Rect {
                    x: 24.0,
                    y: 44.0,
                    width: 32.0,
                    height: 20.0,
                }],
            };
            let slot_b = NativeViewSlot {
                view_id: NativeViewId {
                    index: 2,
                    generation: 1,
                },
                z_order: 5,
                clip_rect: None,
                occluding_rects: Vec::new(),
                ..slot_a.clone()
            };

            let mut host = WaylandHybridSurfaceHost::new();
            host.attach_compositor(comp.clone(), None, parent.clone());
            assert!(matches!(
                host.mount(&slot_a),
                Err(FormaError::CapabilityDenied { .. })
            ));

            host.attach_compositor(comp, Some(subcomp), parent);
            host.attach_viewporter(Some(viewporter));
            // Rounded visual clip_radius > 0 must be refused honestly on Weston too.
            let mut rounded = slot_a.clone();
            rounded.clip_radius = 6.0;
            assert!(matches!(
                host.mount(&rounded),
                Err(FormaError::CapabilityDenied { .. })
            ));
            host.mount(&slot_a).unwrap();
            host.mount(&slot_b).unwrap();
            slot_a.z_order = 20;
            slot_a.rect.x = 40.0;
            host.sync_geometry(&slot_a).unwrap();
            slot_a.clip_rect = Some(Rect {
                x: 500.0,
                y: 500.0,
                width: 10.0,
                height: 10.0,
            });
            host.sync_geometry(&slot_a).unwrap();
            slot_a.clip_rect = None;
            host.sync_geometry(&slot_a).unwrap();
            host.unmount(slot_a.view_id).unwrap();
            host.unmount(slot_b.view_id).unwrap();
            queue.roundtrip(&mut state).expect("weston protocol ok");

            // Verify Drop destroys subsurface before surface with zero protocol errors.
            let slot_c = NativeViewSlot {
                view_id: NativeViewId {
                    index: 3,
                    generation: 1,
                },
                ..slot_b
            };
            host.mount(&slot_c).unwrap();
            drop(host);
            queue.roundtrip(&mut state).expect("weston drop cleanup ok");
        }
    }
}
