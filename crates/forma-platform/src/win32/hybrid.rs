//! Windows child `HWND` + optional DirectComposition hybrid native view host (`SPEC-V5-03-R1`, `SPEC-V4-06-R1`).
//!
//! Geometry resolution and coordinate clamping compile and test on every non-`wasm32` target.
//! Nested child `HWND` management, GDI region clipping, lazy `LoadLibraryW` probing of
//! `WebView2Loader.dll` / `dcomp.dll`, and verified `dcomp.h` COM vtables live strictly inside
//! `win32/ffi.rs` (`#[cfg(windows)]`).

use forma_kernel::{
    FormaError, HybridSurfaceHost, NativeViewId, NativeViewSlot, Rect, validate_native_view_slot,
};
#[cfg(not(windows))]
use forma_runtime::capability_denied;

use crate::hybrid::resolve_native_geometry;

#[cfg(not(windows))]
const EXT: &str = "hybrid.win32";

/// Resolved Win32 HWND / DirectComposition visual geometry.
#[derive(Clone, Debug, PartialEq)]
pub struct Win32HybridGeometry {
    /// Clipped host container rect (hidden via `SWP_HIDEWINDOW` when `hidden == true`).
    pub visible_rect: Rect,
    /// Unclipped child content offset inside the clipped container (`bounds - visible_rect`).
    pub content_offset: (f32, f32),
    /// Content width/height.
    pub content_size: (f32, f32),
    /// Clamped rounded-corner clip radius.
    pub clip_radius: f32,
    /// Z-order for sibling HWND / DirectComposition stacking.
    pub z_order: i32,
    /// Whether the native window/visual should be hidden (`SW_HIDE` / `SWP_HIDEWINDOW`).
    pub hidden: bool,
    /// Validated occluding UI rects clipped to `visible_rect`, in parent coordinates.
    pub occluding_rects: Vec<Rect>,
}

/// Clamp and round a logical/device coordinate into GDI's safe signed range (`[-2^24, 2^24]`).
#[cfg(any(windows, test))]
#[must_use]
pub(crate) fn clamp_win32_coord(value: f32) -> i32 {
    // Exact in f32 (24-bit mantissa) and safely within GDI 27-bit region bounds even with +1.
    const LIMIT: f64 = 16_777_216.0;
    if !value.is_finite() {
        return 0;
    }
    f64::from(value).round().clamp(-LIMIT, LIMIT) as i32
}

/// Clamp and round `origin + extent` in `f64` to avoid `f32` cancellation on region right/bottom edges.
#[cfg(any(windows, test))]
#[must_use]
pub(crate) fn clamp_win32_edge(origin: f32, extent: f32) -> i32 {
    const LIMIT: f64 = 16_777_216.0;
    if !origin.is_finite() || !extent.is_finite() {
        return 0;
    }
    (f64::from(origin) + f64::from(extent))
        .round()
        .clamp(-LIMIT, LIMIT) as i32
}

/// Resolve [`NativeViewSlot`] into Win32 container + content geometry.
#[must_use]
pub fn resolve_win32_hybrid_geometry(slot: &NativeViewSlot) -> Win32HybridGeometry {
    let resolved = resolve_native_geometry(slot);
    if resolved.hidden {
        return Win32HybridGeometry {
            visible_rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            },
            content_offset: (0.0, 0.0),
            content_size: (0.0, 0.0),
            clip_radius: resolved.clip_radius,
            z_order: resolved.z_order,
            hidden: true,
            occluding_rects: Vec::new(),
        };
    }
    Win32HybridGeometry {
        visible_rect: resolved.visible_rect,
        content_offset: (
            resolved.bounds.x - resolved.visible_rect.x,
            resolved.bounds.y - resolved.visible_rect.y,
        ),
        content_size: (resolved.bounds.width, resolved.bounds.height),
        clip_radius: resolved.clip_radius,
        z_order: resolved.z_order,
        hidden: false,
        occluding_rects: resolved.occluding_rects,
    }
}

#[cfg(windows)]
fn find_insert_after_hwnd(
    views: &std::collections::BTreeMap<NativeViewId, super::ffi::Win32HybridView>,
    skip_id: Option<NativeViewId>,
    z_order: i32,
    mount_seq: u64,
) -> Option<isize> {
    views
        .iter()
        .filter(|&(&id, _)| Some(id) != skip_id)
        .filter(|(_, v)| (v.z_order(), v.mount_seq()) > (z_order, mount_seq))
        .min_by_key(|(_, v)| (v.z_order(), v.mount_seq()))
        .map(|(_, v)| v.container_hwnd_raw())
}

/// Windows `HybridSurfaceHost` backed by nested child `HWND`s and optional `dcomp.dll` (`SPEC-V5-03-R1`).
#[derive(Debug, Default)]
pub struct Win32HybridSurfaceHost {
    // Field order is strict reverse teardown order; `Drop` also commits DComp target clears first.
    #[cfg(windows)]
    views: std::collections::BTreeMap<NativeViewId, super::ffi::Win32HybridView>,
    #[cfg(windows)]
    dcomp_device: Option<super::ffi::DCompDeviceHandle>,
    #[cfg(windows)]
    owned_root: Option<super::ffi::OwnedHwnd>,
    #[cfg(windows)]
    parent_hwnd: Option<isize>,
    #[cfg(windows)]
    next_seq: u64,
    #[cfg(windows)]
    dcomp_init_attempted: bool,
}

#[cfg(windows)]
impl Drop for Win32HybridSurfaceHost {
    fn drop(&mut self) {
        // Detach and commit DComp targets before releasing `dcomp_device` or destroying `owned_root`.
        while let Some((_, view)) = self.views.pop_first() {
            super::ffi::win32_hybrid_unmount(view, self.dcomp_device.as_ref());
        }
    }
}

impl Win32HybridSurfaceHost {
    /// Construct a Win32 hybrid host with a lazy hidden root window created on first mount.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Construct a Win32 hybrid host attached to an existing parent `HWND` (`SPEC-V5-03-R1`).
    ///
    /// Live-window validation is deferred to `mount` / `set_parent` so construction stays infallible.
    #[must_use]
    pub fn with_parent(parent_hwnd: isize) -> Self {
        #[cfg(windows)]
        {
            Self {
                views: std::collections::BTreeMap::new(),
                dcomp_device: None,
                owned_root: None,
                parent_hwnd: Some(parent_hwnd),
                next_seq: 0,
                dcomp_init_attempted: false,
            }
        }
        #[cfg(not(windows))]
        {
            let _ = parent_hwnd;
            Self::default()
        }
    }

    /// Attach or reparent all mounted hybrid views onto `parent_hwnd` (`SPEC-V5-03-R1`).
    ///
    /// Preserves `(z_order, mount_seq)` stacking order across siblings and destroys the lazy hidden
    /// root only after every mounted child has moved successfully.
    ///
    /// # Errors
    /// Returns [`FormaError::StaleNode`] if `parent_hwnd` is zero or no longer a live window,
    /// [`FormaError::Platform`] if `SetParent`/`SetWindowPos` fails, or
    /// [`FormaError::CapabilityDenied`] on non-Windows targets.
    pub fn set_parent(&mut self, parent_hwnd: isize) -> Result<(), FormaError> {
        #[cfg(windows)]
        {
            if !super::ffi::is_live_window(parent_hwnd) {
                return Err(FormaError::StaleNode);
            }
            let current_parent = self
                .parent_hwnd
                .or_else(|| self.owned_root.as_ref().map(super::ffi::OwnedHwnd::as_raw));
            if current_parent == Some(parent_hwnd) {
                return Ok(());
            }
            let mut ordered_ids: Vec<(NativeViewId, i32, u64)> = self
                .views
                .iter()
                .map(|(&id, v)| (id, v.z_order(), v.mount_seq()))
                .collect();
            ordered_ids.sort_by(|a, b| (b.1, b.2).cmp(&(a.1, a.2)));

            let mut reparented: Vec<NativeViewId> = Vec::with_capacity(ordered_ids.len());
            let mut insert_after: Option<isize> = None;
            for (id, _, _) in ordered_ids {
                let Some(view) = self.views.get_mut(&id) else {
                    continue;
                };
                match super::ffi::win32_hybrid_reparent(view, parent_hwnd, insert_after) {
                    Ok(()) => {
                        insert_after = Some(view.container_hwnd_raw());
                        reparented.push(id);
                    }
                    Err(err) => {
                        // Best-effort rollback keeps all views under `current_parent` if still live.
                        if let Some(old_parent) = current_parent
                            && super::ffi::is_live_window(old_parent)
                        {
                            let mut rollback_after: Option<isize> = None;
                            for rb_id in reparented {
                                if let Some(rb_view) = self.views.get_mut(&rb_id) {
                                    let _ = super::ffi::win32_hybrid_reparent(
                                        rb_view,
                                        old_parent,
                                        rollback_after,
                                    );
                                    rollback_after = Some(rb_view.container_hwnd_raw());
                                }
                            }
                        }
                        return Err(err);
                    }
                }
            }
            self.parent_hwnd = Some(parent_hwnd);
            // Safe to destroy the lazy root only after every mounted child has moved.
            let _ = self.owned_root.take();
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = parent_hwnd;
            Err(capability_denied(
                EXT,
                "Win32 child HWND/DirectComposition host unavailable on this target",
            ))
        }
    }

    /// Whether both `WebView2Loader.dll` and `dcomp.dll` are loadable at runtime.
    #[must_use]
    pub fn runtime_available(&self) -> bool {
        #[cfg(windows)]
        {
            super::ffi::win32_hybrid_runtime_available()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    #[cfg(all(windows, test))]
    pub(crate) fn probe_view_for_test(
        &self,
        view_id: NativeViewId,
    ) -> Option<super::ffi::Win32HybridViewProbe> {
        self.views.get(&view_id).map(super::ffi::probe_hybrid_view)
    }

    #[cfg(all(windows, test))]
    pub(crate) fn owned_root_hwnd_for_test(&self) -> Option<isize> {
        self.owned_root.as_ref().map(super::ffi::OwnedHwnd::as_raw)
    }
}

impl HybridSurfaceHost for Win32HybridSurfaceHost {
    fn mount(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        #[cfg(windows)]
        {
            if self.views.contains_key(&slot.view_id) {
                return Err(FormaError::InvalidOperation {
                    reason: format!(
                        "native view {}:{} already mounted",
                        slot.view_id.index, slot.view_id.generation
                    ),
                });
            }
            let parent = match self.parent_hwnd {
                Some(hwnd) => {
                    if !super::ffi::is_live_window(hwnd) {
                        return Err(FormaError::StaleNode);
                    }
                    hwnd
                }
                None => {
                    if self.owned_root.is_none() {
                        self.owned_root = Some(super::ffi::create_hidden_hybrid_root()?);
                    }
                    match self.owned_root.as_ref() {
                        Some(root) => root.as_raw(),
                        None => return Err(FormaError::StaleNode),
                    }
                }
            };
            if !self.dcomp_init_attempted {
                self.dcomp_init_attempted = true;
                self.dcomp_device = super::ffi::try_create_dcomp_device();
            }
            let geom = resolve_win32_hybrid_geometry(slot);
            let mount_seq = self.next_seq;
            let insert_after = find_insert_after_hwnd(&self.views, None, geom.z_order, mount_seq);
            let view = super::ffi::win32_hybrid_mount(
                parent,
                &geom,
                insert_after,
                mount_seq,
                self.dcomp_device.as_ref(),
            )?;
            self.next_seq = self.next_seq.saturating_add(1);
            self.views.insert(slot.view_id, view);
            Ok(())
        }
        #[cfg(not(windows))]
        {
            Err(capability_denied(
                EXT,
                "Win32 child HWND/DirectComposition host unavailable on this target",
            ))
        }
    }

    fn sync_geometry(&mut self, slot: &NativeViewSlot) -> Result<(), FormaError> {
        validate_native_view_slot(slot)?;
        #[cfg(windows)]
        {
            let geom = resolve_win32_hybrid_geometry(slot);
            let Some(mount_seq) = self
                .views
                .get(&slot.view_id)
                .map(super::ffi::Win32HybridView::mount_seq)
            else {
                return Err(FormaError::StaleNode);
            };
            let insert_after =
                find_insert_after_hwnd(&self.views, Some(slot.view_id), geom.z_order, mount_seq);
            let Some(view) = self.views.get_mut(&slot.view_id) else {
                return Err(FormaError::StaleNode);
            };
            super::ffi::win32_hybrid_sync(view, &geom, insert_after)
        }
        #[cfg(not(windows))]
        {
            Err(capability_denied(
                EXT,
                "Win32 child HWND/DirectComposition host unavailable on this target",
            ))
        }
    }

    fn unmount(&mut self, view_id: NativeViewId) -> Result<(), FormaError> {
        if view_id.generation == 0 {
            return Err(FormaError::StaleNode);
        }
        #[cfg(windows)]
        {
            let Some(view) = self.views.remove(&view_id) else {
                return Err(FormaError::StaleNode);
            };
            super::ffi::win32_hybrid_unmount(view, self.dcomp_device.as_ref());
            Ok(())
        }
        #[cfg(not(windows))]
        {
            Err(FormaError::StaleNode)
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn sample_slot(view_id: NativeViewId) -> NativeViewSlot {
        NativeViewSlot {
            view_id,
            rect: Rect {
                x: 10.0,
                y: 10.0,
                width: 300.0,
                height: 200.0,
            },
            clip_radius: 12.0,
            clip_rect: Some(Rect {
                x: 10.0,
                y: 50.0,
                width: 300.0,
                height: 160.0,
            }),
            z_order: 3,
            occluding_rects: vec![Rect {
                x: 50.0,
                y: 30.0,
                width: 40.0,
                height: 60.0,
            }],
        }
    }

    #[test]
    fn win32_hybrid_geometry_occlusion_and_coord_clamp() {
        let slot = sample_slot(NativeViewId {
            index: 1,
            generation: 1,
        });
        let geom = resolve_win32_hybrid_geometry(&slot);
        assert!(!geom.hidden);
        assert_eq!(geom.visible_rect.y, 50.0);
        assert_eq!(geom.content_offset, (0.0, -40.0));
        assert_eq!(geom.content_size, (300.0, 200.0));
        assert_eq!(
            geom.occluding_rects,
            vec![Rect {
                x: 50.0,
                y: 50.0,
                width: 40.0,
                height: 40.0,
            }]
        );

        let hidden_slot = NativeViewSlot {
            clip_rect: Some(Rect {
                x: 900.0,
                y: 900.0,
                width: 20.0,
                height: 20.0,
            }),
            ..slot
        };
        let hidden_geom = resolve_win32_hybrid_geometry(&hidden_slot);
        assert!(hidden_geom.hidden);
        assert!(hidden_geom.occluding_rects.is_empty());

        assert_eq!(clamp_win32_coord(f32::NAN), 0);
        assert_eq!(clamp_win32_coord(f32::INFINITY), 0);
        assert_eq!(clamp_win32_coord(f32::NEG_INFINITY), 0);
        assert_eq!(clamp_win32_coord(1.0e12), 16_777_216);
        assert_eq!(clamp_win32_coord(-1.0e12), -16_777_216);
        assert_eq!(clamp_win32_coord(12.6), 13);
        assert_eq!(clamp_win32_coord(-12.6), -13);

        assert_eq!(clamp_win32_edge(f32::NAN, 10.0), 0);
        assert_eq!(clamp_win32_edge(10.0, f32::NAN), 0);
        assert_eq!(clamp_win32_edge(f32::INFINITY, 1.0), 0);
        assert_eq!(clamp_win32_edge(1.0, f32::NEG_INFINITY), 0);
        assert_eq!(clamp_win32_edge(55.4, 40.0), 95);
        assert_eq!(clamp_win32_edge(65.6, 40.0), 106);
        assert_eq!(clamp_win32_edge(16_000_000.0, 2.0), 16_000_002);
        assert_eq!(clamp_win32_edge(1.0e12, 10.0), 16_777_216);
        assert_eq!(clamp_win32_edge(-1.0e12, -10.0), -16_777_216);
    }

    #[cfg(not(windows))]
    #[test]
    fn win32_hybrid_off_target_returns_capability_denied() {
        let slot = sample_slot(NativeViewId {
            index: 1,
            generation: 1,
        });
        let mut host = Win32HybridSurfaceHost::new();
        assert!(!host.runtime_available());
        assert!(matches!(
            host.mount(&slot),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            host.sync_geometry(&slot),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            host.set_parent(1),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            host.unmount(slot.view_id),
            Err(FormaError::StaleNode)
        ));
    }

    #[cfg(windows)]
    mod win32_tests {
        use std::sync::{Mutex, MutexGuard};

        use forma_runtime::{Surface, WindowSpec};

        use super::*;
        use crate::win32::{Win32Surface, ffi};

        const RGN_KIND_ERROR: i32 = 0;
        const RGN_KIND_NULL: i32 = 1;
        const RGN_KIND_COMPLEX: i32 = 3;

        static TEST_LOCK: Mutex<()> = Mutex::new(());

        fn lock_tests() -> MutexGuard<'static, ()> {
            TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
        }

        fn make_slot(index: u32, generation: u32, z_order: i32) -> NativeViewSlot {
            NativeViewSlot {
                view_id: NativeViewId { index, generation },
                rect: Rect {
                    x: 10.0,
                    y: 20.0,
                    width: 240.0,
                    height: 160.0,
                },
                clip_radius: 0.0,
                clip_rect: None,
                z_order,
                occluding_rects: Vec::new(),
            }
        }

        #[test]
        fn win32_hybrid_mount_duplicate_id_and_lifecycle() {
            let _guard = lock_tests();
            let mut host = Win32HybridSurfaceHost::new();
            let id = NativeViewId {
                index: 1,
                generation: 1,
            };
            let slot = make_slot(id.index, id.generation, 2);

            host.mount(&slot).expect("initial mount succeeds");
            let initial = host.probe_view_for_test(id).expect("view probe present");
            assert!(initial.container_alive);
            assert!(initial.content_alive);
            assert!(initial.container_visible_style);
            assert_eq!(initial.container_rect_in_parent, (10, 20, 250, 180));
            assert_eq!(initial.content_rect_in_container, (0, 0, 240, 160));
            assert_eq!(initial.container_rgn_kind, RGN_KIND_ERROR);
            assert_eq!(initial.content_rgn_kind, RGN_KIND_ERROR);

            // Duplicate live ID must fail without replacing or destroying existing HWNDs.
            assert!(matches!(
                host.mount(&slot),
                Err(FormaError::InvalidOperation { .. })
            ));
            let after_dup = host.probe_view_for_test(id).expect("existing view alive");
            assert_eq!(after_dup.container_hwnd, initial.container_hwnd);
            assert_eq!(after_dup.content_hwnd, initial.content_hwnd);

            assert!(matches!(
                host.mount(&make_slot(2, 0, 1)),
                Err(FormaError::StaleNode)
            ));
            assert!(matches!(
                host.sync_geometry(&make_slot(99, 1, 1)),
                Err(FormaError::StaleNode)
            ));

            // Resize, rounded clip, and interior cutout (guarantees COMPLEXREGION).
            let clipped = NativeViewSlot {
                rect: Rect {
                    x: 15.4,
                    y: 25.6,
                    width: 200.0,
                    height: 150.0,
                },
                clip_radius: 12.0,
                clip_rect: None,
                occluding_rects: vec![Rect {
                    x: 55.4,
                    y: 65.6,
                    width: 40.0,
                    height: 40.0,
                }],
                ..slot.clone()
            };
            host.sync_geometry(&clipped).expect("sync clipped");
            let p_clip = host.probe_view_for_test(id).expect("probe clipped");
            assert_eq!(p_clip.container_rect_in_parent, (15, 26, 215, 176));
            assert_ne!(p_clip.content_rgn_kind, RGN_KIND_ERROR);
            assert_eq!(p_clip.content_rgn_box, (0, 0, 200, 150));
            assert_eq!(p_clip.container_rgn_kind, RGN_KIND_COMPLEX);

            // Resize with unchanged clip_radius must recompute the rounded region box.
            let resized_same_radius = NativeViewSlot {
                rect: Rect {
                    x: 15.4,
                    y: 25.6,
                    width: 140.0,
                    height: 100.0,
                },
                clip_radius: 12.0,
                occluding_rects: Vec::new(),
                ..clipped.clone()
            };
            host.sync_geometry(&resized_same_radius)
                .expect("sync resized same radius");
            let p_resized = host.probe_view_for_test(id).expect("probe resized");
            assert_ne!(p_resized.content_rgn_kind, RGN_KIND_ERROR);
            assert_eq!(p_resized.content_rgn_box, (0, 0, 140, 100));
            assert_eq!(p_resized.container_rgn_kind, RGN_KIND_ERROR);

            // Hide without overwriting previous geometry to 1x1.
            let hidden = NativeViewSlot {
                clip_rect: Some(Rect {
                    x: 900.0,
                    y: 900.0,
                    width: 20.0,
                    height: 20.0,
                }),
                ..resized_same_radius.clone()
            };
            host.sync_geometry(&hidden).expect("sync hidden");
            let p_hidden = host.probe_view_for_test(id).expect("probe hidden");
            assert!(!p_hidden.container_visible_style);
            assert_eq!(p_hidden.container_rect_in_parent, (15, 26, 155, 126));

            // Restore visible and clear clip_radius + occluding_rects.
            let restored = NativeViewSlot {
                clip_radius: 0.0,
                clip_rect: None,
                occluding_rects: Vec::new(),
                ..resized_same_radius
            };
            host.sync_geometry(&restored).expect("sync restored");
            let p_restored = host.probe_view_for_test(id).expect("probe restored");
            assert!(p_restored.container_visible_style);
            assert_eq!(p_restored.container_rgn_kind, RGN_KIND_ERROR);
            assert_eq!(p_restored.content_rgn_kind, RGN_KIND_ERROR);

            host.unmount(id).expect("unmount succeeds");
            assert!(!ffi::is_raw_hwnd_alive(initial.container_hwnd));
            assert!(!ffi::is_raw_hwnd_alive(initial.content_hwnd));
            assert!(matches!(host.unmount(id), Err(FormaError::StaleNode)));

            // Remount with bumped generation and drop host for RAII teardown.
            let id_v2 = NativeViewId {
                index: id.index,
                generation: 2,
            };
            host.mount(&make_slot(id_v2.index, id_v2.generation, 1))
                .expect("remount next generation");
            let v2 = host.probe_view_for_test(id_v2).expect("v2 probe");
            drop(host);
            assert!(!ffi::is_raw_hwnd_alive(v2.container_hwnd));
            assert!(!ffi::is_raw_hwnd_alive(v2.content_hwnd));
        }

        #[test]
        fn win32_hybrid_parent_attachment_z_order_and_zero_handle_leak() {
            let _guard = lock_tests();
            let mut surface = Win32Surface::new().expect("Win32Surface::new");
            let win_id = surface
                .open(&WindowSpec::new("Hybrid Host Test", 400, 300))
                .expect("open window");
            let hwnd = surface.handle(win_id).expect("window hwnd");

            let mut host = Win32HybridSurfaceHost::with_parent(hwnd);
            let a = make_slot(1, 1, 1);
            let b = make_slot(2, 1, 3);
            let c = make_slot(3, 1, 2);

            host.mount(&a).expect("mount A");
            host.mount(&b).expect("mount B");
            host.mount(&c).expect("mount C");

            let pa = host.probe_view_for_test(a.view_id).expect("probe A");
            let pb = host.probe_view_for_test(b.view_id).expect("probe B");
            let pc = host.probe_view_for_test(c.view_id).expect("probe C");
            assert_eq!(pa.parent_hwnd, hwnd);
            assert!(pa.container_window_visible);
            assert_eq!(pa.container_rect_in_parent, (10, 20, 250, 180));
            assert_eq!(
                ffi::hybrid_child_z_order(hwnd),
                vec![pb.container_hwnd, pc.container_hwnd, pa.container_hwnd]
            );

            // Promote A above B, then tie A with C (A mounted earlier so C stays above A).
            let a_top = NativeViewSlot {
                z_order: 5,
                ..a.clone()
            };
            host.sync_geometry(&a_top).expect("sync A to top");
            assert_eq!(
                ffi::hybrid_child_z_order(hwnd),
                vec![pa.container_hwnd, pb.container_hwnd, pc.container_hwnd]
            );

            let a_tie = NativeViewSlot {
                z_order: 2,
                ..a.clone()
            };
            host.sync_geometry(&a_tie).expect("sync A tie with C");
            assert_eq!(
                ffi::hybrid_child_z_order(hwnd),
                vec![pb.container_hwnd, pc.container_hwnd, pa.container_hwnd]
            );

            // Full occlusion produces NULLREGION (valid empty hit-test region).
            let a_occluded = NativeViewSlot {
                occluding_rects: vec![a.rect],
                ..a_tie
            };
            host.sync_geometry(&a_occluded)
                .expect("sync fully occluded");
            let pa_occ = host.probe_view_for_test(a.view_id).expect("probe A occ");
            assert_eq!(pa_occ.container_rgn_kind, RGN_KIND_NULL);

            host.unmount(a.view_id).expect("unmount A");
            host.unmount(b.view_id).expect("unmount B");
            host.unmount(c.view_id).expect("unmount C");
            assert!(ffi::hybrid_child_z_order(hwnd).is_empty());
            assert!(!ffi::is_raw_hwnd_alive(pa.container_hwnd));
            assert!(!ffi::is_raw_hwnd_alive(pb.container_hwnd));
            assert!(!ffi::is_raw_hwnd_alive(pc.container_hwnd));

            // Warm up one full cycle before capturing USER/GDI baselines.
            let cycle_slot = NativeViewSlot {
                clip_radius: 10.0,
                occluding_rects: vec![Rect {
                    x: 50.0,
                    y: 60.0,
                    width: 40.0,
                    height: 40.0,
                }],
                ..make_slot(10, 1, 1)
            };
            let cycle_hidden = NativeViewSlot {
                clip_rect: Some(Rect {
                    x: 900.0,
                    y: 900.0,
                    width: 10.0,
                    height: 10.0,
                }),
                ..cycle_slot.clone()
            };
            host.mount(&cycle_slot).expect("warmup mount");
            host.sync_geometry(&cycle_hidden).expect("warmup hide");
            host.sync_geometry(&cycle_slot).expect("warmup show");
            host.unmount(cycle_slot.view_id).expect("warmup unmount");

            let baseline = ffi::gui_resource_counts();
            for generation in 2..22u32 {
                let s = NativeViewSlot {
                    view_id: NativeViewId {
                        index: 10,
                        generation,
                    },
                    ..cycle_slot.clone()
                };
                let h = NativeViewSlot {
                    view_id: s.view_id,
                    ..cycle_hidden.clone()
                };
                host.mount(&s).expect("cycle mount");
                host.sync_geometry(&h).expect("cycle hide");
                host.sync_geometry(&s).expect("cycle show");
                host.unmount(s.view_id).expect("cycle unmount");
            }
            assert_eq!(ffi::gui_resource_counts(), baseline);

            surface.close(win_id).expect("close parent window");
            assert!(matches!(
                host.mount(&make_slot(11, 1, 1)),
                Err(FormaError::StaleNode)
            ));
        }

        #[test]
        fn win32_hybrid_set_parent_reparents_live_views() {
            let _guard = lock_tests();
            let mut host = Win32HybridSurfaceHost::new();
            let a = make_slot(1, 1, 1);
            let b = make_slot(2, 1, 3);
            let c = make_slot(3, 1, 2);
            host.mount(&a).expect("mount A");
            host.mount(&b).expect("mount B");
            host.mount(&c).expect("mount C");

            let owned_root = host.owned_root_hwnd_for_test().expect("lazy owned root");
            assert!(ffi::is_raw_hwnd_alive(owned_root));
            let pa_before = host.probe_view_for_test(a.view_id).expect("probe A");
            let pb_before = host.probe_view_for_test(b.view_id).expect("probe B");
            let pc_before = host.probe_view_for_test(c.view_id).expect("probe C");
            let expected_order = vec![
                pb_before.container_hwnd,
                pc_before.container_hwnd,
                pa_before.container_hwnd,
            ];
            assert_eq!(ffi::hybrid_child_z_order(owned_root), expected_order);

            let mut surface = Win32Surface::new().expect("Win32Surface::new");
            let win_id = surface
                .open(&WindowSpec::new("Reparent Target", 400, 300))
                .expect("open window");
            let hwnd = surface.handle(win_id).expect("window hwnd");

            host.set_parent(hwnd).expect("set_parent reparents views");
            assert!(!ffi::is_raw_hwnd_alive(owned_root));
            assert_eq!(
                host.probe_view_for_test(a.view_id)
                    .expect("probe A")
                    .parent_hwnd,
                hwnd
            );
            assert_eq!(
                host.probe_view_for_test(b.view_id)
                    .expect("probe B")
                    .parent_hwnd,
                hwnd
            );
            assert_eq!(
                host.probe_view_for_test(c.view_id)
                    .expect("probe C")
                    .parent_hwnd,
                hwnd
            );
            assert_eq!(ffi::hybrid_child_z_order(hwnd), expected_order);

            // No-op when re-attaching the same parent preserves order and state.
            host.set_parent(hwnd).expect("no-op set_parent");
            assert_eq!(ffi::hybrid_child_z_order(hwnd), expected_order);

            assert!(matches!(host.set_parent(0), Err(FormaError::StaleNode)));

            drop(host);
            assert!(ffi::hybrid_child_z_order(hwnd).is_empty());
            surface.close(win_id).expect("close window");
        }
    }
}
