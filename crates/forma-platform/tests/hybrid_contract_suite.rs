//! Unified 9-backend `HybridSurfaceHost` contract suite (`SPEC-V5-03-R4`, `SPEC-V5-03-AC7`).
//!
//! Covers clip geometry, radius clamping, Z-order sorting (including the HarmonyOS PC vs Mobile
//! split), hit-test passthrough parity, duplicate `mount`, unknown / generation-0 `unmount`,
//! attached bridge callback lifecycles (Android/iOS/OHOS-PC/OHOS-Mobile), detached honest
//! `CapabilityDenied` checks (Win32/macOS/Wayland/Android/iOS/OHOS), and live X11 `SHAPE` wire
//! emission over `UnixStream::pair()`.
//!
//! Honest caveats:
//! - `HybridSurfaceHost` exposes no `ExternalTextureCounters` handle yet; pure geometry and wire
//!   calls exercised here perform no GPU/CPU pixel readbacks.
//! - `web::hybrid::WebHybridSurfaceHost::mount` (`crates/forma-platform/src/web/hybrid.rs:198-199`)
//!   is `wasm32`-only and silently replaces an existing DOM entry on duplicate `mount` rather than
//!   returning `FormaError::InvalidOperation` (noted in `docs/acceptance/wave-44-hybrid-embed-log.md`).
//! - Zero `unsafe`; zero external dependencies.

#![cfg(all(not(target_arch = "wasm32"), not(target_env = "ohos")))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};

use forma_kernel::{
    FormaError, HybridSurfaceHost, NativeViewHitResult, NativeViewId, NativeViewSlot, Rect,
    hit_test_native_views,
};
use forma_platform::android::hybrid::{
    AndroidHybridGeometry, AndroidHybridJniBridge, AndroidHybridSurfaceHost, AndroidNativeViewKind,
    resolve_android_hybrid_geometry,
};
use forma_platform::harmonyos::HarmonySafeInsets;
use forma_platform::harmonyos::hybrid::{
    OHOS_MOBILE_MAX_NATIVE_Z_ORDER, OhosHybridGeometry, OhosMobileHybridSurfaceHost,
    OhosNodeContentBridge, OhosPcHybridSurfaceHost, resolve_ohos_mobile_geometry,
    resolve_ohos_pc_geometry,
};
use forma_platform::hybrid::resolve_native_geometry;
use forma_platform::ios::hybrid::{
    IosHybridGeometry, IosHybridHostBridge, IosHybridSurfaceHost, IosNativeViewKind,
    resolve_ios_hybrid_geometry,
};
use forma_platform::linux::wayland::hybrid::{WaylandHybridSurfaceHost, plan_wayland_subsurfaces};
use forma_platform::linux::x11::hybrid::{
    MAX_SHAPE_RECTS_PER_PACKET, X11HybridSurfaceHost, build_x11_shape_rects,
};
use forma_platform::macos::hybrid::{MacHybridSurfaceHost, resolve_macos_hybrid_geometry};
use forma_platform::web::hybrid::format_overlay_layout;
use forma_platform::win32::hybrid::{Win32HybridSurfaceHost, resolve_win32_hybrid_geometry};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackendKind {
    Win32,
    MacOs,
    Wayland,
    X11,
    OhosPc,
    OhosMobile,
    Android,
    Ios,
    Web,
}

const ALL_BACKENDS: [BackendKind; 9] = [
    BackendKind::Win32,
    BackendKind::MacOs,
    BackendKind::Wayland,
    BackendKind::X11,
    BackendKind::OhosPc,
    BackendKind::OhosMobile,
    BackendKind::Android,
    BackendKind::Ios,
    BackendKind::Web,
];

fn sample_clipped_slot(view_id: NativeViewId, z_order: i32) -> NativeViewSlot {
    NativeViewSlot {
        view_id,
        rect: Rect {
            x: 20.0,
            y: 40.0,
            width: 120.0,
            height: 80.0,
        },
        clip_radius: 100.0, // Must clamp to 0.5 * min(120, 80) == 40.0.
        clip_rect: Some(Rect {
            x: 20.0,
            y: 60.0,
            width: 120.0,
            height: 60.0,
        }),
        z_order,
        occluding_rects: vec![Rect {
            x: 40.0,
            y: 70.0,
            width: 30.0,
            height: 20.0,
        }],
    }
}

#[test]
fn all_nine_backends_clip_geometry_and_radius_clamp_contract() {
    let id = NativeViewId {
        index: 1,
        generation: 1,
    };
    let slot = sample_clipped_slot(id, 3);
    let hidden_slot = NativeViewSlot {
        clip_rect: Some(Rect {
            x: 900.0,
            y: 900.0,
            width: 10.0,
            height: 10.0,
        }),
        ..slot.clone()
    };
    let zero_insets = HarmonySafeInsets::default();

    for backend in ALL_BACKENDS {
        match backend {
            BackendKind::Win32 => {
                let g = resolve_win32_hybrid_geometry(&slot);
                assert!(!g.hidden);
                assert_eq!(g.visible_rect.y, 60.0);
                assert_eq!(g.content_offset, (0.0, -20.0));
                assert_eq!(g.clip_radius, 40.0);
                assert_eq!(g.occluding_rects.len(), 1);
                assert!(resolve_win32_hybrid_geometry(&hidden_slot).hidden);
            }
            BackendKind::MacOs => {
                let g = resolve_macos_hybrid_geometry(&slot, 400.0);
                assert!(!g.hidden);
                assert_eq!(g.visible_frame.y, 400.0 - 60.0 - 60.0);
                assert_eq!(g.corner_radius, 40.0);
                assert!(resolve_macos_hybrid_geometry(&hidden_slot, 400.0).hidden);
            }
            BackendKind::Wayland => {
                let plans = plan_wayland_subsurfaces(std::slice::from_ref(&slot));
                assert_eq!(plans.len(), 1);
                assert!(plans[0].visible);
                assert_eq!(plans[0].y, 60);
                assert_eq!(plans[0].height, 60);
                assert_eq!(plans[0].clip_radius, 40.0);
                let hp = plan_wayland_subsurfaces(std::slice::from_ref(&hidden_slot));
                assert!(!hp[0].visible);
            }
            BackendKind::X11 => {
                let r = resolve_native_geometry(&slot);
                assert!(!r.hidden);
                assert_eq!(r.clip_radius, 40.0);
                let bands = build_x11_shape_rects(r.bounds, r.visible_rect, r.clip_radius);
                assert!(!bands.is_empty());
                assert!(bands.len() <= MAX_SHAPE_RECTS_PER_PACKET);
                // Pill (`r = 40`) clipped 20px from top sits at `dy = 19.5` inside the original
                // arc (`dx ≈ 5.08`, NOT `40`), matching `hit_test_native_views` anchored to `bounds`.
                assert_eq!(bands[0].x, 5);
                assert_eq!(bands[0].y, 0);
                assert_eq!(bands[0].width, 110);
                assert!(bands.last().unwrap().x > bands[0].x);
                assert_eq!(
                    hit_test_native_views(std::slice::from_ref(&slot), 24.0, 60.5),
                    NativeViewHitResult::Miss
                );
                assert_eq!(
                    hit_test_native_views(std::slice::from_ref(&slot), 26.0, 60.5),
                    NativeViewHitResult::NativeView(id)
                );
                assert!(resolve_native_geometry(&hidden_slot).hidden);
            }
            BackendKind::OhosPc => {
                let g = resolve_ohos_pc_geometry(&slot, 7);
                assert!(!g.hidden);
                assert_eq!(g.window_id, 7);
                assert_eq!(g.visible_rect.y, 60.0);
                assert_eq!(g.clip_radius, 40.0);
                assert!(resolve_ohos_pc_geometry(&hidden_slot, 7).hidden);
            }
            BackendKind::OhosMobile => {
                let insets = HarmonySafeInsets {
                    left: 0.0,
                    top: 64.0,
                    right: 0.0,
                    bottom: 0.0,
                };
                let g = resolve_ohos_mobile_geometry(&slot, 400.0, 800.0, insets);
                assert!(!g.hidden);
                assert_eq!(g.window_id, 0);
                assert_eq!(g.visible_rect.y, 64.0);
                assert_eq!(g.visible_rect.height, 56.0);
                assert_eq!(g.clip_radius, 40.0);
                assert!(
                    resolve_ohos_mobile_geometry(&hidden_slot, 400.0, 800.0, zero_insets).hidden
                );
            }
            BackendKind::Android => {
                let g = resolve_android_hybrid_geometry(&slot);
                assert!(!g.hidden);
                assert_eq!(g.visible_rect.y, 60.0);
                assert_eq!(g.corner_radius, 40.0);
                assert!(resolve_android_hybrid_geometry(&hidden_slot).hidden);
            }
            BackendKind::Ios => {
                let g = resolve_ios_hybrid_geometry(&slot);
                assert!(!g.hidden);
                assert_eq!(g.visible_frame.y, 60.0);
                assert_eq!(g.content_offset, (0.0, -20.0));
                assert_eq!(g.corner_radius, 40.0);
                assert!(resolve_ios_hybrid_geometry(&hidden_slot).hidden);
            }
            BackendKind::Web => {
                let layout = format_overlay_layout(&slot);
                assert!(!layout.hidden);
                assert!(layout.outer_style.contains("top: 60px"));
                assert!(layout.outer_style.contains("overflow: hidden"));
                assert!(!layout.outer_style.contains("clip-path"));
                assert!(layout.inner_style.contains("top: -20px"));
                assert!(layout.inner_style.contains("border-radius: 40px"));
                assert_eq!(layout.shields.len(), 1);
                assert!(layout.shields[0].style.contains("pointer-events: auto"));
                assert!(format_overlay_layout(&hidden_slot).hidden);
            }
        }
    }
}

#[test]
fn all_nine_backends_z_order_sorting_and_ohos_split_contract() {
    let low_a = sample_clipped_slot(
        NativeViewId {
            index: 1,
            generation: 1,
        },
        -5,
    );
    let tie_b = sample_clipped_slot(
        NativeViewId {
            index: 2,
            generation: 1,
        },
        10,
    );
    let tie_c = sample_clipped_slot(
        NativeViewId {
            index: 3,
            generation: 1,
        },
        10,
    );
    let high_d = sample_clipped_slot(
        NativeViewId {
            index: 4,
            generation: 1,
        },
        2000,
    );
    let slots = [high_d.clone(), tie_b.clone(), low_a.clone(), tie_c.clone()];

    // Wayland subsurface planner preserves (z_order, insertion_idx) order.
    let plans = plan_wayland_subsurfaces(&slots);
    let ids: Vec<NativeViewId> = plans.iter().map(|p| p.view_id).collect();
    assert_eq!(
        ids,
        vec![low_a.view_id, tie_b.view_id, tie_c.view_id, high_d.view_id]
    );

    let zero_insets = HarmonySafeInsets::default();
    for backend in ALL_BACKENDS {
        match backend {
            BackendKind::OhosMobile => {
                let g_high = resolve_ohos_mobile_geometry(&high_d, 400.0, 800.0, zero_insets);
                assert_eq!(g_high.z_order, OHOS_MOBILE_MAX_NATIVE_Z_ORDER);
                assert_eq!(
                    resolve_ohos_mobile_geometry(&low_a, 400.0, 800.0, zero_insets).z_order,
                    -5
                );
            }
            BackendKind::OhosPc => {
                assert_eq!(resolve_ohos_pc_geometry(&high_d, 2).z_order, 2000);
                assert_eq!(resolve_ohos_pc_geometry(&low_a, 2).z_order, -5);
            }
            BackendKind::Win32 => {
                assert_eq!(resolve_win32_hybrid_geometry(&high_d).z_order, 2000);
                assert_eq!(resolve_win32_hybrid_geometry(&low_a).z_order, -5);
            }
            BackendKind::MacOs => {
                assert_eq!(
                    resolve_macos_hybrid_geometry(&high_d, 400.0).z_position,
                    2000.0
                );
                assert_eq!(
                    resolve_macos_hybrid_geometry(&low_a, 400.0).z_position,
                    -5.0
                );
            }
            BackendKind::Wayland => {
                assert_eq!(plans[0].z_order, -5);
                assert_eq!(plans[3].z_order, 2000);
            }
            BackendKind::X11 => {
                assert_eq!(resolve_native_geometry(&high_d).z_order, 2000);
                assert_eq!(resolve_native_geometry(&low_a).z_order, -5);
            }
            BackendKind::Android => {
                assert_eq!(resolve_android_hybrid_geometry(&high_d).z_order, 2000);
                assert_eq!(resolve_android_hybrid_geometry(&low_a).z_order, -5);
            }
            BackendKind::Ios => {
                assert_eq!(resolve_ios_hybrid_geometry(&high_d).z_position, 2000.0);
                assert_eq!(resolve_ios_hybrid_geometry(&low_a).z_position, -5.0);
            }
            BackendKind::Web => {
                assert!(
                    format_overlay_layout(&high_d)
                        .outer_style
                        .contains("z-index: 2000;")
                );
                assert!(
                    format_overlay_layout(&low_a)
                        .outer_style
                        .contains("z-index: -5;")
                );
            }
        }
    }
}

#[test]
fn all_nine_backends_hit_test_passthrough_contract() {
    // Note: `HybridSurfaceHost` exposes no `ExternalTextureCounters` handle yet; pure geometry
    // and wire calls verified below perform no pixel readbacks.
    let lower_id = NativeViewId {
        index: 10,
        generation: 1,
    };
    let upper_id = NativeViewId {
        index: 11,
        generation: 1,
    };
    let stale_id = NativeViewId {
        index: 12,
        generation: 0,
    };

    let lower = NativeViewSlot {
        view_id: lower_id,
        rect: Rect {
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 200.0,
        },
        clip_radius: 0.0,
        clip_rect: None,
        z_order: 1,
        occluding_rects: Vec::new(),
    };
    let upper = NativeViewSlot {
        view_id: upper_id,
        rect: Rect {
            x: 20.0,
            y: 40.0,
            width: 100.0,
            height: 100.0,
        },
        clip_radius: 12.0,
        clip_rect: Some(Rect {
            x: 20.0,
            y: 80.0,
            width: 100.0,
            height: 60.0,
        }),
        z_order: 5,
        occluding_rects: vec![Rect {
            x: 50.0,
            y: 95.0,
            width: 30.0,
            height: 25.0,
        }],
    };
    let stale = NativeViewSlot {
        view_id: stale_id,
        z_order: 99,
        ..lower.clone()
    };
    let scene = [lower, upper.clone(), stale];

    // Center of upper view hits upper.
    assert_eq!(
        hit_test_native_views(&scene, 35.0, 100.0),
        NativeViewHitResult::NativeView(upper_id)
    );
    // Point inside upper's occlusion rect reports OccludedByUi (does NOT fall through to lower).
    assert_eq!(
        hit_test_native_views(&scene, 60.0, 105.0),
        NativeViewHitResult::OccludedByUi
    );
    // Top-clipped region misses upper and passes through to lower.
    assert_eq!(
        hit_test_native_views(&scene, 35.0, 50.0),
        NativeViewHitResult::NativeView(lower_id)
    );
    // Top-left corner of visible clip (y=80) is flat-clipped (not rounded), so it hits upper.
    assert_eq!(
        hit_test_native_views(&scene, 21.0, 81.0),
        NativeViewHitResult::NativeView(upper_id)
    );
    // Bottom-left unclipped rounded corner misses upper and passes through to lower.
    assert_eq!(
        hit_test_native_views(&scene, 21.0, 139.0),
        NativeViewHitResult::NativeView(lower_id)
    );
    // Non-finite coords always miss.
    assert_eq!(
        hit_test_native_views(&scene, f32::NAN, 100.0),
        NativeViewHitResult::Miss
    );
    assert_eq!(
        hit_test_native_views(&scene, 100.0, f32::INFINITY),
        NativeViewHitResult::Miss
    );

    // Web overlay CSS mirrors passthrough semantics (`pointer-events: none` outer, `auto` inner/shield).
    let web = format_overlay_layout(&upper);
    assert!(web.outer_style.contains("pointer-events: none;"));
    assert!(web.inner_style.contains("pointer-events: auto;"));
    assert!(web.shields[0].style.contains("pointer-events: auto;"));

    // X11 scanline bands mirror the same top-flat / bottom-rounded hit region.
    let r = resolve_native_geometry(&upper);
    let bands = build_x11_shape_rects(r.bounds, r.visible_rect, r.clip_radius);
    assert_eq!(bands[0].x, 0);
    assert_eq!(bands[0].y, 0);
    assert!(bands.last().unwrap().x > 0);
}

#[derive(Default)]
struct RecordingCalls {
    events: Mutex<Vec<(&'static str, NativeViewId)>>,
}

impl AndroidHybridJniBridge for RecordingCalls {
    fn create_view(
        &self,
        view_id: NativeViewId,
        _kind: AndroidNativeViewKind,
        _geom: &AndroidHybridGeometry,
    ) -> Result<(), FormaError> {
        self.events.lock().unwrap().push(("create", view_id));
        Ok(())
    }

    fn update_view(
        &self,
        view_id: NativeViewId,
        _geom: &AndroidHybridGeometry,
    ) -> Result<(), FormaError> {
        self.events.lock().unwrap().push(("update", view_id));
        Ok(())
    }

    fn destroy_view(&self, view_id: NativeViewId) -> Result<(), FormaError> {
        self.events.lock().unwrap().push(("destroy", view_id));
        Ok(())
    }
}

impl IosHybridHostBridge for RecordingCalls {
    fn create_view(
        &self,
        view_id: NativeViewId,
        _kind: IosNativeViewKind,
        _geom: &IosHybridGeometry,
    ) -> Result<(), FormaError> {
        self.events.lock().unwrap().push(("create", view_id));
        Ok(())
    }

    fn update_view(
        &self,
        view_id: NativeViewId,
        _geom: &IosHybridGeometry,
    ) -> Result<(), FormaError> {
        self.events.lock().unwrap().push(("update", view_id));
        Ok(())
    }

    fn destroy_view(&self, view_id: NativeViewId) -> Result<(), FormaError> {
        self.events.lock().unwrap().push(("destroy", view_id));
        Ok(())
    }
}

impl OhosNodeContentBridge for RecordingCalls {
    fn mount(
        &self,
        _content_handle: u64,
        view_id: NativeViewId,
        _geom: &OhosHybridGeometry,
    ) -> Result<(), FormaError> {
        self.events.lock().unwrap().push(("create", view_id));
        Ok(())
    }

    fn sync(
        &self,
        _content_handle: u64,
        view_id: NativeViewId,
        _geom: &OhosHybridGeometry,
    ) -> Result<(), FormaError> {
        self.events.lock().unwrap().push(("update", view_id));
        Ok(())
    }

    fn unmount(
        &self,
        _content_handle: u64,
        _window_id: u64,
        view_id: NativeViewId,
    ) -> Result<(), FormaError> {
        self.events.lock().unwrap().push(("destroy", view_id));
        Ok(())
    }
}

fn assert_attached_lifecycle(host: &mut dyn HybridSurfaceHost, calls: &RecordingCalls) {
    let id = NativeViewId {
        index: 5,
        generation: 1,
    };
    let unknown = NativeViewId {
        index: 77,
        generation: 1,
    };
    let stale_gen = NativeViewId {
        index: 5,
        generation: 0,
    };
    let slot = sample_clipped_slot(id, 2000);
    host.mount(&slot).unwrap();
    assert!(matches!(
        host.mount(&slot),
        Err(FormaError::InvalidOperation { .. })
    ));
    assert!(matches!(
        host.sync_geometry(&NativeViewSlot {
            view_id: unknown,
            ..slot.clone()
        }),
        Err(FormaError::StaleNode)
    ));
    host.sync_geometry(&NativeViewSlot { z_order: 2, ..slot })
        .unwrap();
    assert!(matches!(host.unmount(unknown), Err(FormaError::StaleNode)));
    assert!(matches!(
        host.unmount(stale_gen),
        Err(FormaError::StaleNode)
    ));
    host.unmount(id).unwrap();
    assert!(matches!(host.unmount(id), Err(FormaError::StaleNode)));
    assert_eq!(
        *calls.events.lock().unwrap(),
        vec![("create", id), ("update", id), ("destroy", id)]
    );
}

#[test]
fn all_nine_backends_duplicate_mount_unknown_unmount_and_lifecycle_contract() {
    let id = NativeViewId {
        index: 1,
        generation: 1,
    };
    let unknown = NativeViewId {
        index: 88,
        generation: 1,
    };
    let stale_gen = NativeViewId {
        index: 1,
        generation: 0,
    };
    let slot = sample_clipped_slot(id, 0);

    // Detached desktop/mobile hosts must honestly return CapabilityDenied on mount and StaleNode on unknown unmount.
    let mut win32 = Win32HybridSurfaceHost::new();
    let mut macos = MacHybridSurfaceHost::new(600.0);
    let mut wayland = WaylandHybridSurfaceHost::new();
    let mut x11 = X11HybridSurfaceHost::new(0x0020_0001, false);
    let mut ohos_pc = OhosPcHybridSurfaceHost::new(1);
    let mut ohos_mobile =
        OhosMobileHybridSurfaceHost::new(400.0, 800.0, HarmonySafeInsets::default());
    let mut android = AndroidHybridSurfaceHost::new();
    let mut ios = IosHybridSurfaceHost::new();

    let detached: [&mut dyn HybridSurfaceHost; 8] = [
        &mut win32,
        &mut macos,
        &mut wayland,
        &mut x11,
        &mut ohos_pc,
        &mut ohos_mobile,
        &mut android,
        &mut ios,
    ];
    for host in detached {
        assert!(matches!(
            host.mount(&slot),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(host.unmount(unknown), Err(FormaError::StaleNode)));
        assert!(matches!(
            host.unmount(stale_gen),
            Err(FormaError::StaleNode)
        ));
    }

    // Bridge-attachable hosts verify real create/update/destroy callback lifecycles and duplicate guards.
    let android_calls = Arc::new(RecordingCalls::default());
    android.attach_jni_bridge(android_calls.clone());
    assert_attached_lifecycle(&mut android, &android_calls);

    let ios_calls = Arc::new(RecordingCalls::default());
    ios.attach_host_bridge(ios_calls.clone());
    assert_attached_lifecycle(&mut ios, &ios_calls);

    let pc_calls = Arc::new(RecordingCalls::default());
    ohos_pc
        .attach_node_content(0x101, pc_calls.clone())
        .unwrap();
    assert_attached_lifecycle(&mut ohos_pc, &pc_calls);

    let mob_calls = Arc::new(RecordingCalls::default());
    ohos_mobile
        .attach_node_content(0x202, mob_calls.clone())
        .unwrap();
    assert_attached_lifecycle(&mut ohos_mobile, &mob_calls);
}

#[cfg(all(unix, not(target_env = "ohos"), feature = "linux-x11"))]
#[test]
fn x11_shape_packets_emitted_over_unix_stream_and_match_hit_test() {
    use std::io::Read;
    use std::os::unix::net::UnixStream;
    use std::thread;
    use std::time::Duration;

    let (client, mut server) = UnixStream::pair().unwrap();
    let reader = thread::spawn(move || {
        server
            .set_read_timeout(Some(Duration::from_millis(250)))
            .unwrap();
        let mut ops = Vec::new();
        loop {
            let mut hdr = [0u8; 4];
            if server.read_exact(&mut hdr).is_err() {
                break;
            }
            let len_bytes = usize::from(u16::from_le_bytes([hdr[2], hdr[3]])) * 4;
            let mut rest = vec![0u8; len_bytes.saturating_sub(4)];
            if !rest.is_empty() {
                server.read_exact(&mut rest).unwrap();
            }
            ops.push((
                hdr[0],
                if hdr[0] == 133 {
                    (rest[0], rest[1])
                } else {
                    (0, 0)
                },
            ));
        }
        ops
    });

    let id = NativeViewId {
        index: 2,
        generation: 1,
    };
    let slot = sample_clipped_slot(id, 2);
    let mut host = X11HybridSurfaceHost::new(0x0020_0001, true);
    host.set_shape_major_opcode(133);
    host.register_child_xid(id, 0x0040_0022);
    host.attach_stream(client);
    host.mount(&slot).unwrap();
    assert_eq!(host.shape_packets_sent(), 4);
    assert!(matches!(
        host.mount(&slot),
        Err(FormaError::InvalidOperation { .. })
    ));
    host.unmount(id).unwrap();
    drop(host);

    let ops = reader.join().unwrap();
    let shape_ops: Vec<(u8, u8)> = ops
        .iter()
        .filter(|(op, _)| *op == 133)
        .map(|(_, meta)| *meta)
        .collect();
    assert_eq!(shape_ops, vec![(0, 0), (3, 0), (0, 2), (3, 2)]);
}
