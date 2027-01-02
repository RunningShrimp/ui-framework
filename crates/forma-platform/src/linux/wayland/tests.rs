#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(unix)]
use std::path::PathBuf;
use std::sync::Arc;

use forma_kernel::PixelBuffer;
use forma_runtime::native::NativeKey;

use super::state::*;
use super::*;

#[test]
fn wayland_shm_buffer_lifecycle_and_resize_zero_panic() {
    let mut shm = WaylandShmBuffer::new(100, 50).unwrap();
    assert_eq!(shm.size(), (100, 50));

    shm.resize(240, 120).unwrap();
    assert_eq!(shm.size(), (240, 120));

    let damage_rect = Rect {
        x: 10.0,
        y: 20.0,
        width: 30.0,
        height: 15.0,
    };
    let rgba = vec![0xAA; 240 * 120 * 4];
    shm.commit_rgba(&rgba, 240, 120, &[damage_rect]).unwrap();
    assert_eq!(shm.commit_count(), 1);
    assert_eq!(shm.take_damage(), vec![damage_rect]);
    assert!(shm.take_damage().is_empty());
}

#[test]
fn double_buffer_tracker_alternates_slots_and_ignores_stale_releases() {
    let mut tracker = DoubleBufferTracker::new(1);
    assert_eq!(tracker.acquire_free_slot(), Some(0));
    assert_eq!(tracker.acquire_free_slot(), Some(1));
    assert_eq!(tracker.acquire_free_slot(), None);
    assert!(tracker.is_in_use(0) && tracker.is_in_use(1));

    // Stale generation release must be ignored.
    assert!(!tracker.release_slot(0, 0));
    assert!(tracker.is_in_use(0));
    assert!(!tracker.release_slot(2, 1));

    assert!(tracker.release_slot(0, 1));
    assert_eq!(tracker.acquire_free_slot(), Some(0));

    tracker.rotate_generation();
    assert_eq!(tracker.generation(), 2);
    assert!(!tracker.release_slot(1, 1));
    assert!(!tracker.is_in_use(0) && !tracker.is_in_use(1));
}

#[test]
fn xdg_configure_ping_pong_and_close_state_machine() {
    let mut cfg = WaylandConfigureState::default();
    assert!(!cfg.is_configured());
    assert_eq!(cfg.on_ping(42), 42);
    assert_eq!(cfg.last_pong_serial(), Some(42));

    // Zero dimensions mean client-chosen size.
    cfg.on_toplevel_configure(0, 0);
    let (ack1, sz1) = cfg.on_surface_configure(100);
    assert_eq!((ack1, sz1), (100, None));
    assert!(cfg.is_configured());
    assert_eq!(cfg.last_ack_serial(), Some(100));

    cfg.on_toplevel_configure(800, 600);
    let (ack2, sz2) = cfg.on_surface_configure(101);
    assert_eq!((ack2, sz2), (101, Some((800, 600))));

    cfg.on_close();
    assert!(cfg.is_close_requested());
}

#[test]
fn wl_seat_state_maps_pointer_keyboard_modifiers_and_repeat_info() {
    let mut seat = WaylandSeatState::new();
    let win = WindowId(7);

    // Pointer enter / motion / button / axis / leave.
    assert_eq!(
        seat.on_pointer_enter(win, 10.5, 20.0),
        NativeEvent::PointerMoved {
            id: win,
            x: 10.5,
            y: 20.0,
        }
    );
    assert_eq!(
        seat.on_pointer_motion(30.0, 40.0),
        Some(NativeEvent::PointerMoved {
            id: win,
            x: 30.0,
            y: 40.0,
        })
    );
    assert_eq!(
        seat.on_pointer_button(BTN_RIGHT, true),
        Some(NativeEvent::PointerPressed {
            id: win,
            x: 30.0,
            y: 40.0,
        })
    );
    assert_eq!(seat.last_pointer_button(), Some(PointerButton::Secondary));
    assert_eq!(
        seat.on_pointer_button(BTN_RIGHT, false),
        Some(NativeEvent::PointerReleased {
            id: win,
            x: 30.0,
            y: 40.0,
        })
    );
    assert_eq!(
        seat.on_pointer_axis(true, -15.0),
        Some(NativeEvent::Wheel {
            id: win,
            x: 30.0,
            y: 40.0,
            delta_y: -15.0,
        })
    );
    assert_eq!(seat.on_pointer_axis(false, 12.0), None);
    seat.on_pointer_leave(win);
    assert_eq!(seat.on_pointer_motion(1.0, 2.0), None);

    // Keyboard enter / repeat / modifiers / key / text / leave.
    assert_eq!(
        seat.on_keyboard_enter(win),
        ShellEvent::FocusChanged {
            id: win,
            focused: true,
        }
    );
    seat.on_keyboard_repeat_info(30, 400);
    assert_eq!(seat.repeat_info(), (30, 400));
    seat.on_keyboard_repeat_info(-5, -10);
    assert_eq!(seat.repeat_info(), (0, 0));

    // Plain 'a' emits TextInput, no NativeEvent.
    assert_eq!(
        seat.on_keyboard_key(30, true),
        (
            None,
            Some(ShellEvent::TextInput {
                id: win,
                text: "a".to_owned(),
            })
        )
    );
    // Shift + 'a' emits uppercase 'A'.
    seat.on_keyboard_modifiers(XKB_MOD_SHIFT, 0, 0);
    assert!(seat.modifiers().contains(KeyModifiers::SHIFT));
    assert_eq!(
        seat.on_keyboard_key(30, true),
        (
            None,
            Some(ShellEvent::TextInput {
                id: win,
                text: "A".to_owned(),
            })
        )
    );
    // Shift + Tab emits NativeEvent::KeyPressed with shift=true, no TextInput.
    assert_eq!(
        seat.on_keyboard_key(EVDEV_KEY_TAB, true),
        (
            Some(NativeEvent::KeyPressed {
                id: win,
                key: NativeKey::Tab,
                shift: true,
            }),
            None
        )
    );
    // Ctrl shortcut suppresses TextInput.
    seat.on_keyboard_modifiers(XKB_MOD_CTRL, 0, 0);
    assert_eq!(seat.on_keyboard_key(30, true), (None, None));
    assert_eq!(seat.on_keyboard_key(30, false), (None, None));

    // Modifier key tracking via evdev keycodes.
    seat.on_keyboard_modifiers(0, 0, 0);
    assert_eq!(seat.on_keyboard_key(EVDEV_KEY_LEFTMETA, true), (None, None));
    assert!(seat.modifiers().contains(KeyModifiers::META));
    assert_eq!(
        seat.on_keyboard_key(EVDEV_KEY_LEFTMETA, false),
        (None, None)
    );
    assert!(!seat.modifiers().contains(KeyModifiers::META));

    // Unknown evdev keycode never maps to Escape.
    assert_eq!(evdev_key_to_native(999), None);
    assert_eq!(
        seat.on_keyboard_leave(win),
        Some(ShellEvent::FocusChanged {
            id: win,
            focused: false,
        })
    );
}

#[test]
#[cfg(unix)]
fn xdg_runtime_dir_validation_rejects_missing_relative_and_traversal() {
    for bad in [
        None,
        Some(""),
        Some("   "),
        Some("rel/dir"),
        Some("/run/../tmp"),
    ] {
        assert!(matches!(
            validate_xdg_runtime_dir(bad),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }
    assert_eq!(
        validate_xdg_runtime_dir(Some("/run/user/1000")).unwrap(),
        PathBuf::from("/run/user/1000")
    );
}

#[test]
fn rgba_to_argb8888_swaps_red_and_blue_channels() {
    let mut out = Vec::new();
    rgba_to_argb8888_into(&[0x11, 0x22, 0x33, 0xFF, 0xAA, 0xBB, 0xCC, 0x80], &mut out);
    assert_eq!(out, vec![0x33, 0x22, 0x11, 0xFF, 0xCC, 0xBB, 0xAA, 0x80]);
}

#[test]
fn clip_damage_rect_clamps_and_discards_empty_or_nonfinite() {
    assert_eq!(
        clip_damage_rect(
            Rect {
                x: -2.0,
                y: 1.2,
                width: 10.5,
                height: 20.3,
            },
            100,
            50
        ),
        Some((0, 1, 9, 21))
    );
    assert_eq!(
        clip_damage_rect(
            Rect {
                x: f32::NAN,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            100,
            50
        ),
        None
    );
}

#[test]
fn wayland_disconnected_surface_reports_empty_caps_and_denies_open_present() {
    let mut surface = WaylandWindowSurface::new();
    assert!(!surface.is_compositor_connected());
    assert_eq!(surface.capabilities(), PlatformCapabilities::NONE);
    assert!(surface.capabilities().is_empty());
    assert!(matches!(
        surface.open(&WindowSpec::new("wayland-test", 100, 50)),
        Err(FormaError::CapabilityDenied { .. })
    ));
    assert!(matches!(
        surface.present_frame(
            WindowId(1),
            PresentFrame::CpuPixels {
                pixels: Arc::new(PixelBuffer {
                    width: 2,
                    height: 2,
                    rgba: vec![0; 16],
                }),
                damage: Vec::new(),
            },
        ),
        Err(FormaError::CapabilityDenied { .. })
    ));
    assert!(matches!(
        surface.close(WindowId(99)),
        Err(FormaError::InvalidOperation { .. })
    ));
    assert!(matches!(
        surface.set_title(WindowId(99), "x"),
        Err(FormaError::InvalidOperation { .. })
    ));
    assert!(matches!(
        surface.request_redraw(WindowId(99)),
        Err(FormaError::InvalidOperation { .. })
    ));
}

#[test]
fn wayland_clipboard_ime_and_atspi_reverse_actions_behave_safely() {
    let mut surface = WaylandWindowSurface::new();
    surface.write_clipboard("你好 Wayland").unwrap();
    assert_eq!(surface.read_clipboard().as_deref(), Some("你好 Wayland"));

    let oversized = "z".repeat(forma_kernel::MAX_CLIPBOARD_BYTES + 1);
    assert!(matches!(
        surface.write_clipboard(&oversized),
        Err(FormaError::InvalidOperation { .. })
    ));
    assert_eq!(surface.read_clipboard().as_deref(), Some("你好 Wayland"));

    surface.push_ime_preedit("zhong", 5);
    surface.push_ime_commit("中");
    surface.push_ime_preedit("ni", 2);
    surface.push_ime_preedit("", 0);
    let events = surface.take_ime_events();
    assert_eq!(events.last(), Some(&ImeEvent::Cancel));

    let live = [(2u64 << 32) | 5];
    assert!(surface.handle_atspi_action(live[0], 0, &live));
    assert!(!surface.handle_atspi_action((9u64 << 32) | 1, 0, &live));
    assert_eq!(surface.take_semantic_actions().len(), 1);
}

#[test]
fn wayland_connect_display_never_fakes_ok_without_socket() {
    for (display, runtime_dir) in [
        (None, None),
        (Some("   "), Some("/tmp")),
        (Some("wayland-0"), Some("   ")),
        (Some("wayland-0"), Some("relative/dir")),
        (Some("../wayland-0"), Some("/tmp")),
        (Some("../../tmp/x.sock"), Some("/tmp")),
        (Some("/tmp/../wayland-0"), Some("/tmp")),
        (Some("sub/wayland-0"), Some("/tmp")),
    ] {
        assert!(
            matches!(
                resolve_wayland_socket_path(display, runtime_dir),
                Err(FormaError::CapabilityDenied { .. })
            ),
            "expected resolve_wayland_socket_path to reject display={display:?} runtime_dir={runtime_dir:?}"
        );
        assert!(matches!(
            WaylandWindowSurface::connect_display_with(display, runtime_dir),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }
    assert!(matches!(
        WaylandWindowSurface::connect_display_with(Some("nonexistent-forma-wl.sock"), Some("/tmp")),
        Err(FormaError::CapabilityDenied { .. })
    ));
}

#[test]
fn wire_present_drains_damage_and_skips_state_mutation_on_failure() {
    let mut shm = WaylandShmBuffer::new(4, 4).unwrap();
    let rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 2.0,
        height: 2.0,
    };
    let frame_ok = vec![0x33; 4 * 4 * 4];
    for _ in 0..500 {
        record_shm_commit_after_wire(&mut shm, &frame_ok, 4, 4, &[rect], Ok(())).unwrap();
        assert_eq!(shm.pending_damage_len(), 0);
    }
    assert_eq!(shm.commit_count(), 500);
    assert_eq!(shm.size(), (4, 4));
    assert_eq!(shm.byte_len(), 4 * 4 * 4);

    let frame_fail = vec![0xEE; 8 * 8 * 4];
    let err = record_shm_commit_after_wire(
        &mut shm,
        &frame_fail,
        8,
        8,
        &[rect],
        Err(FormaError::InvalidOperation {
            reason: "simulated wire failure".to_owned(),
        }),
    );
    assert!(matches!(err, Err(FormaError::InvalidOperation { .. })));
    assert_eq!(shm.commit_count(), 500);
    assert_eq!(shm.pending_damage_len(), 0);
    assert_eq!(shm.size(), (4, 4));
    assert_eq!(shm.byte_len(), 4 * 4 * 4);
}

#[test]
fn retired_pool_queue_defers_destroy_until_release_and_enforces_bound() {
    #[derive(Debug, PartialEq, Eq)]
    struct FakeBuf(u64, usize);
    #[derive(Debug, PartialEq, Eq)]
    struct FakePool(u64);

    let mut destroyed_bufs = Vec::new();
    let mut destroyed_pools = Vec::new();
    let mut queue = RetiredPoolQueue::<FakeBuf, FakePool>::new(MAX_RETIRED_SHM_POOLS);

    // Retire a pool with both slots busy: nothing may be destroyed yet.
    let mut t1 = DoubleBufferTracker::new(1);
    assert_eq!(t1.acquire_free_slot(), Some(0));
    assert_eq!(t1.acquire_free_slot(), Some(1));
    assert!(
        queue
            .try_retire(
                t1,
                [Some(FakeBuf(1, 0)), Some(FakeBuf(1, 1))],
                FakePool(1),
                |b| destroyed_bufs.push(b),
                |p| destroyed_pools.push(p),
            )
            .is_ok()
    );
    assert_eq!(queue.len(), 1);
    assert!(destroyed_bufs.is_empty());
    assert!(destroyed_pools.is_empty());

    // Stale release for another generation or mismatched ObjectId must be ignored.
    assert!(!queue.release(
        0,
        99,
        |_| true,
        |b| destroyed_bufs.push(b),
        |p| destroyed_pools.push(p),
    ));
    assert!(!queue.release(
        0,
        1,
        |b| b.0 == 42,
        |b| destroyed_bufs.push(b),
        |p| destroyed_pools.push(p),
    ));
    assert!(destroyed_bufs.is_empty());
    assert!(destroyed_pools.is_empty());

    // Release slot 0: destroys only slot 0 buffer; pool remains alive for slot 1.
    assert!(queue.release(
        0,
        1,
        |b| b.0 == 1 && b.1 == 0,
        |b| destroyed_bufs.push(b),
        |p| destroyed_pools.push(p),
    ));
    assert_eq!(destroyed_bufs, vec![FakeBuf(1, 0)]);
    assert!(destroyed_pools.is_empty());
    assert_eq!(queue.len(), 1);

    // Release slot 1: destroys slot 1 buffer and backing pool, removing entry.
    assert!(queue.release(
        1,
        1,
        |b| b.0 == 1 && b.1 == 1,
        |b| destroyed_bufs.push(b),
        |p| destroyed_pools.push(p),
    ));
    assert_eq!(destroyed_bufs, vec![FakeBuf(1, 0), FakeBuf(1, 1)]);
    assert_eq!(destroyed_pools, vec![FakePool(1)]);
    assert_eq!(queue.len(), 0);

    // Pool with only slot 0 busy destroys free slot 1 immediately.
    destroyed_bufs.clear();
    destroyed_pools.clear();
    let mut t2 = DoubleBufferTracker::new(2);
    assert_eq!(t2.acquire_free_slot(), Some(0));
    assert!(
        queue
            .try_retire(
                t2,
                [Some(FakeBuf(2, 0)), Some(FakeBuf(2, 1))],
                FakePool(2),
                |b| destroyed_bufs.push(b),
                |p| destroyed_pools.push(p),
            )
            .is_ok()
    );
    assert_eq!(destroyed_bufs, vec![FakeBuf(2, 1)]);
    assert!(destroyed_pools.is_empty());
    assert_eq!(queue.len(), 1);

    // Fill queue to MAX_RETIRED_SHM_POOLS and verify backpressure without destruction.
    for g in 3..(2 + MAX_RETIRED_SHM_POOLS as u64) {
        let mut tg = DoubleBufferTracker::new(g);
        assert_eq!(tg.acquire_free_slot(), Some(0));
        assert!(
            queue
                .try_retire(
                    tg,
                    [Some(FakeBuf(g, 0)), None],
                    FakePool(g),
                    |b| destroyed_bufs.push(b),
                    |p| destroyed_pools.push(p),
                )
                .is_ok()
        );
    }
    assert!(!queue.can_retire());
    let mut t_over = DoubleBufferTracker::new(100);
    assert_eq!(t_over.acquire_free_slot(), Some(0));
    assert!(
        queue
            .try_retire(
                t_over,
                [Some(FakeBuf(100, 0)), None],
                FakePool(100),
                |b| destroyed_bufs.push(b),
                |p| destroyed_pools.push(p),
            )
            .is_err()
    );

    // Idle pool with zero busy buffers still destroys immediately even when queue is full.
    let t_idle = DoubleBufferTracker::new(101);
    assert!(
        queue
            .try_retire(
                t_idle,
                [Some(FakeBuf(101, 0)), Some(FakeBuf(101, 1))],
                FakePool(101),
                |b| destroyed_bufs.push(b),
                |p| destroyed_pools.push(p),
            )
            .is_ok()
    );
    assert!(destroyed_pools.contains(&FakePool(101)));

    // Teardown cleans all remaining retired buffers and pools.
    queue.destroy_all(|b| destroyed_bufs.push(b), |p| destroyed_pools.push(p));
    assert_eq!(queue.len(), 0);
    assert!(destroyed_pools.contains(&FakePool(2)));
}

#[test]
fn wayland_io_error_classification_distinguishes_wouldblock_from_fatal() {
    use std::io::ErrorKind;

    assert!(!is_fatal_wayland_io_kind(ErrorKind::WouldBlock));
    for fatal in [
        ErrorKind::BrokenPipe,
        ErrorKind::ConnectionReset,
        ErrorKind::ConnectionAborted,
        ErrorKind::NotConnected,
        ErrorKind::UnexpectedEof,
        ErrorKind::Interrupted,
        ErrorKind::Other,
    ] {
        assert!(
            is_fatal_wayland_io_kind(fatal),
            "expected {fatal:?} to be classified as fatal"
        );
    }
}

#[test]
fn resize_window_rejects_closed_and_unknown_windows() {
    let mut surface = WaylandWindowSurface::new();
    assert!(matches!(
        surface.resize_window(WindowId(999), 100, 100, 1),
        Err(FormaError::InvalidOperation { .. })
    ));

    let spec = WindowSpec::new("resize-guard", 64, 48);
    let id = surface
        .core
        .insert_window(WaylandShmBuffer::new(64, 48).unwrap(), &spec, true);
    surface.resize_window(id, 128, 96, 1).unwrap();
    assert_eq!(
        Surface::size(&surface, id),
        Some(Size {
            width: 128.0,
            height: 96.0,
        })
    );

    surface.close(id).unwrap();
    assert!(!surface.is_open(id));
    assert!(matches!(
        surface.resize_window(id, 200, 150, 1),
        Err(FormaError::InvalidOperation { .. })
    ));
}

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
#[test]
fn wayland_dispatch_error_classification_and_eof_disconnect() {
    use std::io::ErrorKind;
    use std::os::unix::net::UnixStream;
    use wayland_client::backend::WaylandError;
    use wayland_client::backend::protocol::ProtocolError;
    use wayland_client::{Connection, DispatchError, Proxy};

    assert!(!wire::is_fatal_wayland_error(&WaylandError::Io(
        ErrorKind::WouldBlock.into()
    )));
    for kind in [
        ErrorKind::BrokenPipe,
        ErrorKind::ConnectionReset,
        ErrorKind::UnexpectedEof,
    ] {
        assert!(wire::is_fatal_wayland_error(&WaylandError::Io(kind.into())));
    }
    assert!(wire::is_fatal_wayland_error(&WaylandError::Protocol(
        ProtocolError {
            code: 1,
            object_id: 1,
            object_interface: "wl_display".to_owned(),
            message: "test".to_owned(),
        }
    )));
    assert!(!wire::is_fatal_dispatch_error(&DispatchError::Backend(
        WaylandError::Io(ErrorKind::WouldBlock.into())
    )));
    assert!(wire::is_fatal_dispatch_error(&DispatchError::Backend(
        WaylandError::Io(ErrorKind::BrokenPipe.into())
    )));

    let (client_sock, server_sock) = UnixStream::pair().unwrap();
    drop(server_sock);
    // With `wayland-client` `["system", "dlopen"]`, `Connection::from_socket` loads
    // `libwayland-client.so.0` (`libwayland-client0`) at runtime; present in
    // `localhost/forma-wayland-vm:trixie` and CI runners, absent in bare `rust:1.99-trixie`.
    let conn = Connection::from_socket(client_sock).unwrap();
    let display_id = conn.display().id();
    assert!(wire::is_fatal_dispatch_error(&DispatchError::BadMessage {
        sender_id: display_id,
        interface: "wl_display",
        opcode: 0,
    }));
    let guard = conn.prepare_read().unwrap();
    let err = guard.read().unwrap_err();
    assert!(wire::is_fatal_wayland_error(&err));
}

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
#[test]
fn wayland_live_compositor_shm_roundtrip_when_display_available() {
    if std::env::var("WAYLAND_DISPLAY")
        .unwrap_or_default()
        .is_empty()
    {
        return;
    }
    let mut surface = WaylandWindowSurface::connect_display().unwrap();
    assert!(surface.is_compositor_connected());
    assert!(surface.protocol_state().is_ready());
    let mut expected_caps = PlatformCapabilities::PRESENT_PIXELS
        | PlatformCapabilities::MULTI_WINDOW
        | PlatformCapabilities::WINDOW_CHROME
        | PlatformCapabilities::NATIVE_POPUP
        | crate::linux::portal_shell_caps();
    if surface.protocol_state().text_input_v3 && surface.protocol_state().seat {
        expected_caps |= PlatformCapabilities::IME;
    }
    if surface.protocol_state().data_device_manager && surface.protocol_state().seat {
        expected_caps |= PlatformCapabilities::CLIPBOARD;
    }
    if surface.protocol_state().cursor_shape {
        expected_caps |= PlatformCapabilities::CURSOR;
    }
    assert_eq!(surface.capabilities(), expected_caps);

    let mut spec = WindowSpec::new("forma-live-wl", 320, 240);
    spec.scale_factor = 1.0;
    let id = surface.open(&spec).unwrap();

    let frame1 = PixelBuffer {
        width: 320,
        height: 240,
        rgba: vec![0x44; 320 * 240 * 4],
    };
    assert_eq!(
        surface
            .present_frame(
                id,
                PresentFrame::CpuPixels {
                    pixels: Arc::new(frame1),
                    damage: Vec::new(),
                },
            )
            .unwrap(),
        PresentOutcome::PresentedFull
    );

    let frame2 = PixelBuffer {
        width: 320,
        height: 240,
        rgba: vec![0x88; 320 * 240 * 4],
    };
    let dmg = Rect {
        x: 16.0,
        y: 16.0,
        width: 64.0,
        height: 48.0,
    };
    assert_eq!(
        surface
            .present_frame(
                id,
                PresentFrame::CpuPixels {
                    pixels: Arc::new(frame2),
                    damage: vec![dmg],
                },
            )
            .unwrap(),
        PresentOutcome::PresentedPartial { rects: 1 }
    );
    assert_eq!(surface.wire_frames_committed(), 2);

    surface.resize_window(id, 400, 300, 1).unwrap();
    let frame3 = PixelBuffer {
        width: 400,
        height: 300,
        rgba: vec![0xCC; 400 * 300 * 4],
    };
    assert_eq!(
        surface
            .present_frame(
                id,
                PresentFrame::CpuPixels {
                    pixels: Arc::new(frame3),
                    damage: Vec::new(),
                },
            )
            .unwrap(),
        PresentOutcome::PresentedFull
    );
    assert_eq!(surface.wire_frames_committed(), 3);

    surface.set_title(id, "forma-live-wl-renamed").unwrap();
    if surface.protocol_state().data_device_manager && surface.protocol_state().seat {
        surface.set_clipboard_authorized(true);
        surface.write_clipboard("forma-wl-clip").unwrap();
        assert_eq!(surface.sync_clipboard().as_deref(), Some("forma-wl-clip"));
    }
    let _ = surface.poll();
    let _ = surface.take_native_events();
    surface.close(id).unwrap();
    assert!(!surface.is_open(id));
}

#[test]
fn ssd_decoration_negotiation_and_absent_compositor_fallback() {
    // Default disconnected state reports unknown decoration and absent manager.
    let defaults = WaylandProtocolState::default();
    assert!(!defaults.decoration_manager);
    assert_eq!(defaults.decoration_mode, WaylandDecorationMode::Unknown);

    let desktop = WaylandProtocolState::desktop_defaults(800, 600, 1);
    assert!(desktop.decoration_manager);
    assert_eq!(desktop.decoration_mode, WaylandDecorationMode::ServerSide);

    // Absent compositor manager falls back gracefully to ClientSide even if SSD is requested.
    let mut absent = WaylandDecorationState::new(false);
    assert_eq!(absent.effective_mode(), WaylandDecorationMode::ClientSide);
    absent.on_request_server_side();
    assert_eq!(absent.requested_mode(), WaylandDecorationMode::Unknown);
    assert_eq!(
        absent.on_configure(WaylandDecorationMode::Unknown),
        WaylandDecorationMode::ClientSide
    );
    assert_eq!(
        absent.on_configure(WaylandDecorationMode::ServerSide),
        WaylandDecorationMode::ClientSide
    );

    // Present manager requests ServerSide and obeys compositor configure decisions.
    let mut present = WaylandDecorationState::new(true);
    assert_eq!(present.effective_mode(), WaylandDecorationMode::Unknown);
    present.on_request_server_side();
    assert_eq!(present.requested_mode(), WaylandDecorationMode::ServerSide);
    assert_eq!(
        present.on_configure(WaylandDecorationMode::ServerSide),
        WaylandDecorationMode::ServerSide
    );
    // Compositor may override back to CSD at any time.
    assert_eq!(
        present.on_configure(WaylandDecorationMode::ClientSide),
        WaylandDecorationMode::ClientSide
    );
    // Unknown enum values do not overwrite a previously negotiated mode.
    assert_eq!(
        present.on_configure(WaylandDecorationMode::Unknown),
        WaylandDecorationMode::ClientSide
    );
}

#[test]
fn hidpi_wl_output_scale_updates_emit_scale_changed_and_size_shm_physically() {
    let win = WindowId(42);
    let mut tracker = WaylandOutputTracker::new();
    tracker.register_output(10, 1);
    tracker.register_output(20, 2);
    tracker.register_window(win, 1);
    assert_eq!(tracker.effective_scale(win), 1);

    // Entering 1x output produces no change.
    assert_eq!(tracker.on_surface_enter(win, 10), None);
    // Entering 2x output upgrades effective scale to max(1, 2) = 2.
    assert_eq!(tracker.on_surface_enter(win, 20), Some(2));
    assert_eq!(tracker.effective_scale(win), 2);
    // Duplicate enter is idempotent.
    assert_eq!(tracker.on_surface_enter(win, 20), None);

    // Dynamic wl_output.scale update propagates to windows residing on that output.
    assert_eq!(tracker.set_output_scale(20, 3), vec![(win, 3)]);
    assert_eq!(tracker.effective_scale(win), 3);
    // Invalid non-positive factors clamp to 1.
    assert_eq!(tracker.set_output_scale(20, 0), vec![(win, 1)]);
    assert_eq!(tracker.set_output_scale(20, -2), Vec::new());
    assert_eq!(tracker.set_output_scale(20, 2), vec![(win, 2)]);

    // Leaving the 2x output drops back to the remaining 1x output.
    assert_eq!(tracker.on_surface_leave(win, 20), Some(1));
    assert_eq!(tracker.effective_scale(win), 1);
    // Leaving the last output retains the previous scale to avoid thrashing.
    assert_eq!(tracker.on_surface_leave(win, 10), None);
    assert_eq!(tracker.effective_scale(win), 1);
    // Unregistering a closed window stops further wl_output.scale notifications.
    assert_eq!(tracker.on_surface_enter(win, 20), Some(2));
    tracker.unregister_window(win);
    assert_eq!(tracker.set_output_scale(20, 4), Vec::new());
    assert_eq!(tracker.effective_scale(win), 1);

    // Physical buffer scale reconciliation prevents invalid_size protocol errors.
    assert_eq!(resolve_commit_buffer_scale(320, 240, 640, 480, 2), 2);
    assert_eq!(resolve_commit_buffer_scale(320, 240, 320, 240, 2), 1);
    assert_eq!(resolve_commit_buffer_scale(320, 240, 321, 241, 2), 1);
    assert_eq!(resolve_commit_buffer_scale(320, 240, 320, 240, 1), 1);
    // Slight 1x grow stays at scale 1; near-physical 2x stays at scale 2; odd dims fall back to 1.
    assert_eq!(resolve_commit_buffer_scale(800, 600, 802, 602, 2), 1);
    assert_eq!(resolve_commit_buffer_scale(800, 600, 1600, 1200, 2), 2);
    assert_eq!(resolve_commit_buffer_scale(800, 600, 1604, 1204, 2), 2);
    assert_eq!(resolve_commit_buffer_scale(800, 600, 1601, 1200, 2), 1);

    // Physical SHM buffer allocation uses logical * scale dimensions.
    assert_eq!(apply_scale_to_buffer_dims(320, 240, 2), (640, 480));
    assert_eq!(apply_scale_to_buffer_dims(0, 0, 0), (1, 1));
    let mut surface = WaylandWindowSurface::new();
    let spec = WindowSpec::new("hidpi-wl", 320, 240);
    let id = surface
        .core
        .insert_window(WaylandShmBuffer::new(320, 240).unwrap(), &spec, true);
    let _ = surface.poll();
    surface.resize_window(id, 320, 240, 2).unwrap();
    let entry = surface.core.get_mut(id).unwrap();
    assert_eq!(entry.handle.size(), (640, 480));
    assert_eq!(entry.handle.byte_len(), 640 * 480 * 4);
    assert_eq!(surface.protocol_state().physical_size(), (640, 480));
    assert_eq!(
        surface.poll(),
        vec![ShellEvent::Resized {
            id,
            width: 320,
            height: 240,
            scale_factor: 2.0,
        }]
    );
}

#[test]
fn frame_callback_pacing_transitions_and_occluded_timeout_fallback() {
    let mut pacer = WaylandFramePacer::new(DEFAULT_FRAME_CALLBACK_TIMEOUT_NS);
    assert!(!pacer.is_pending());
    assert!(pacer.is_ready(0));

    pacer.on_frame_requested(1_000);
    assert!(pacer.is_pending());
    assert!(!pacer.is_ready(1_000));
    assert!(!pacer.is_ready(1_000 + DEFAULT_FRAME_CALLBACK_TIMEOUT_NS - 1));

    // Normal wl_callback.done clears pending state and records callback timestamp.
    pacer.on_frame_done(16_667);
    assert!(!pacer.is_pending());
    assert!(pacer.is_ready(1_500));
    assert_eq!(pacer.last_callback_time_ms(), Some(16_667));

    // Occluded/minimized window timeout fallback prevents deadlocking frame submission.
    pacer.on_frame_requested(10_000);
    assert!(!pacer.is_ready(10_000 + DEFAULT_FRAME_CALLBACK_TIMEOUT_NS - 1));
    assert!(pacer.is_ready(10_000 + DEFAULT_FRAME_CALLBACK_TIMEOUT_NS));

    // Zero timeout clamps to the default bounded fallback.
    let mut zero_cfg = WaylandFramePacer::new(0);
    zero_cfg.on_frame_requested(0);
    assert!(!zero_cfg.is_ready(DEFAULT_FRAME_CALLBACK_TIMEOUT_NS - 1));
    assert!(zero_cfg.is_ready(DEFAULT_FRAME_CALLBACK_TIMEOUT_NS));

    // Surface-level readiness tracks open windows and clears on close.
    let mut surface = WaylandWindowSurface::new();
    assert!(surface.is_frame_pacing_ready());
    let spec = WindowSpec::new("pacing-wl", 64, 64);
    let id = surface
        .core
        .insert_window(WaylandShmBuffer::new(64, 64).unwrap(), &spec, true);
    let now_ns = surface.now_ns();
    surface
        .frame_pacers
        .entry(id.0)
        .or_default()
        .on_frame_requested(now_ns);
    assert!(!surface.is_frame_pacing_ready());
    surface
        .frame_pacers
        .entry(id.0)
        .or_default()
        .on_frame_done(33);
    assert!(surface.is_frame_pacing_ready());

    let now_ns = surface.now_ns();
    surface
        .frame_pacers
        .entry(id.0)
        .or_default()
        .on_frame_requested(now_ns);
    assert!(!surface.is_frame_pacing_ready());
    surface.close(id).unwrap();
    assert!(surface.is_frame_pacing_ready());
    assert!(!surface.frame_pacers.contains_key(&id.0));
    // Late wl_callback.done for a closed window must not re-insert a pacer entry.
    WaylandWindowSurface::record_frame_done(&mut surface.frame_pacers, id, 49);
    assert!(!surface.frame_pacers.contains_key(&id.0));
    assert!(surface.is_frame_pacing_ready());
}

#[test]
fn wl_output_hotplug_and_unplug_recompute_window_scales_safely() {
    let win = WindowId(77);
    let mut tracker = WaylandOutputTracker::new();
    tracker.register_output(1, 1);
    tracker.register_window(win, 1);
    assert_eq!(tracker.on_surface_enter(win, 1), None);
    assert_eq!(tracker.effective_scale(win), 1);

    // Hot-plugging a 2x monitor bumps effective scale once the surface enters it.
    tracker.register_output(2, 2);
    assert_eq!(tracker.on_surface_enter(win, 2), Some(2));
    assert_eq!(tracker.effective_scale(win), 2);

    // Unplugging a non-entered output is a no-op.
    tracker.register_output(3, 4);
    assert_eq!(tracker.unregister_output(3), Vec::new());
    assert_eq!(tracker.unregister_output(999), Vec::new());
    assert_eq!(tracker.effective_scale(win), 2);

    // Unplugging the 1x monitor keeps the remaining 2x monitor's scale.
    assert_eq!(tracker.unregister_output(1), Vec::new());
    assert_eq!(tracker.effective_scale(win), 2);

    // Unplugging the sole remaining 2x monitor falls back to 1x.
    assert_eq!(tracker.unregister_output(2), vec![(win, 1)]);
    assert_eq!(tracker.effective_scale(win), 1);

    // With two monitors (1x and 3x), unplugging the 3x monitor drops back to 1x.
    tracker.register_output(10, 1);
    tracker.register_output(20, 3);
    assert_eq!(tracker.on_surface_enter(win, 10), None);
    assert_eq!(tracker.on_surface_enter(win, 20), Some(3));
    assert_eq!(tracker.unregister_output(20), vec![(win, 1)]);
    assert_eq!(tracker.effective_scale(win), 1);

    // Late wl_output.scale arriving after GlobalRemove must not re-insert a phantom entry.
    let after_unplug = tracker.clone();
    assert_eq!(tracker.set_output_scale(20, 4), Vec::new());
    assert_eq!(tracker, after_unplug);
    assert_eq!(tracker.set_output_scale(999, 2), Vec::new());
    assert_eq!(tracker, after_unplug);
}

#[test]
fn zwp_text_input_v3_preedit_commit_and_double_buffered_done_ordering() {
    let win = WindowId(11);
    let mut ime = WaylandTextInputState::new();

    // Events without a focused window are dropped safely while still tracking serial.
    ime.on_preedit(Some("ni".to_owned()), 2, 2);
    ime.on_commit(Some("x".to_owned()));
    assert_eq!(ime.on_done(1), (Vec::new(), Vec::new()));
    assert_eq!(ime.last_serial(), 1);
    assert!(!ime.is_composing());

    ime.on_enter(win);

    // Preedit enter -> update -> commit+done closes cleanly with no spurious cancel.
    ime.on_preedit(Some("ni".to_owned()), 2, 2);
    assert_eq!(ime.pending_preedit_cursor(), Some(2));
    assert_eq!(
        ime.on_done(2),
        (
            vec![
                ShellEvent::CompositionBegan { id: win },
                ShellEvent::CompositionUpdated {
                    id: win,
                    text: "ni".to_owned(),
                },
            ],
            vec![ImeEvent::Begin, ImeEvent::Preedit("ni".to_owned())],
        )
    );
    assert!(ime.is_composing());

    ime.on_preedit(Some("nihao".to_owned()), 5, 5);
    assert_eq!(
        ime.on_done(3),
        (
            vec![ShellEvent::CompositionUpdated {
                id: win,
                text: "nihao".to_owned(),
            }],
            vec![ImeEvent::Preedit("nihao".to_owned())],
        )
    );

    ime.on_commit(Some("你好".to_owned()));
    assert_eq!(
        ime.on_done(4),
        (
            vec![ShellEvent::CompositionEnded {
                id: win,
                text: "你好".to_owned(),
            }],
            vec![ImeEvent::Commit("你好".to_owned())],
        )
    );
    assert!(!ime.is_composing());

    // Commit + empty preedit in the same done batch also closes cleanly without cancel.
    ime.on_preedit(Some("ma".to_owned()), 2, 2);
    let _ = ime.on_done(5);
    ime.on_commit(Some("吗".to_owned()));
    ime.on_preedit(Some(String::new()), 0, 0);
    assert_eq!(
        ime.on_done(6),
        (
            vec![ShellEvent::CompositionEnded {
                id: win,
                text: "吗".to_owned(),
            }],
            vec![ImeEvent::Commit("吗".to_owned())],
        )
    );
    assert!(!ime.is_composing());

    // Plain commit without active composition emits TextInput and filters control chars.
    ime.on_commit(Some("a\x07\nb".to_owned()));
    assert_eq!(
        ime.on_done(7),
        (
            vec![ShellEvent::TextInput {
                id: win,
                text: "ab".to_owned(),
            }],
            Vec::new(),
        )
    );
    ime.on_commit(Some("\r\n\t".to_owned()));
    assert_eq!(ime.on_done(8), (Vec::new(), Vec::new()));

    // Double-buffered done batch: commit closes first, then new preedit begins.
    ime.on_preedit(Some("ni".to_owned()), 2, 2);
    let _ = ime.on_done(9);
    ime.on_commit(Some("你".to_owned()));
    ime.on_preedit(Some("hao".to_owned()), 3, 3);
    assert_eq!(
        ime.on_done(10),
        (
            vec![
                ShellEvent::CompositionEnded {
                    id: win,
                    text: "你".to_owned(),
                },
                ShellEvent::CompositionBegan { id: win },
                ShellEvent::CompositionUpdated {
                    id: win,
                    text: "hao".to_owned(),
                },
            ],
            vec![
                ImeEvent::Commit("你".to_owned()),
                ImeEvent::Begin,
                ImeEvent::Preedit("hao".to_owned()),
            ],
        )
    );
    assert!(ime.is_composing());

    // Empty/null preedit cancels an active composition.
    ime.on_preedit(Some(String::new()), 0, 0);
    assert_eq!(
        ime.on_done(11),
        (
            vec![ShellEvent::CompositionCancelled { id: win }],
            vec![ImeEvent::Cancel],
        )
    );
    assert!(!ime.is_composing());

    ime.on_preedit(Some("z".to_owned()), 1, 1);
    let _ = ime.on_done(12);
    ime.on_preedit(None, -1, -1);
    assert_eq!(
        ime.on_done(13),
        (
            vec![ShellEvent::CompositionCancelled { id: win }],
            vec![ImeEvent::Cancel],
        )
    );
    assert!(!ime.is_composing());
}

#[test]
fn zwp_text_input_v3_leave_cancels_composition_and_clamps_cursors_and_rect() {
    let win_a = WindowId(1);
    let win_b = WindowId(2);
    let mut ime = WaylandTextInputState::new();

    ime.on_enter(win_a);
    ime.on_preedit(Some("你😀好".to_owned()), -1, -1);
    assert_eq!(ime.pending_preedit_cursor(), None);

    // Mid-CJK byte offset walks back to boundary ('你' is 3 bytes).
    ime.on_preedit(Some("你好".to_owned()), 4, 4);
    assert_eq!(ime.pending_preedit_cursor(), Some(1));

    // Emoji surrogate pair counts as 2 UTF-16 code units; mid-emoji walks back safely.
    ime.on_preedit(Some("a😀b".to_owned()), 5, 5);
    assert_eq!(ime.pending_preedit_cursor(), Some(3));
    ime.on_preedit(Some("a😀b".to_owned()), 3, 3);
    assert_eq!(ime.pending_preedit_cursor(), Some(1));
    ime.on_preedit(Some("a😀b".to_owned()), 999, 999);
    assert_eq!(ime.pending_preedit_cursor(), Some(4));

    let _ = ime.on_done(1);
    assert!(ime.is_composing());

    // Leaving a different window is a no-op.
    assert_eq!(ime.on_leave(win_b), (Vec::new(), Vec::new()));
    assert_eq!(ime.focused_window(), Some(win_a));
    assert!(ime.is_composing());

    // Leaving the focused window while composing cancels and clears pending state.
    ime.on_commit(Some("stale".to_owned()));
    assert_eq!(
        ime.on_leave(win_a),
        (
            vec![ShellEvent::CompositionCancelled { id: win_a }],
            vec![ImeEvent::Cancel],
        )
    );
    assert!(!ime.is_composing());
    assert_eq!(ime.focused_window(), None);
    assert_eq!(ime.on_done(2), (Vec::new(), Vec::new()));

    // Cursor rect clamps negative coordinates and zero/negative dimensions, rejecting non-finite.
    assert_eq!(ime.cursor_rect_i32(), None);
    ime.set_cursor_rect(ImeCursorRect {
        x: -10.5,
        y: -0.2,
        width: 0.0,
        height: -4.0,
    });
    assert_eq!(ime.cursor_rect_i32(), Some((0, 0, 1, 1)));
    ime.set_cursor_rect(ImeCursorRect {
        x: 12.9,
        y: 34.1,
        width: 2.2,
        height: 18.7,
    });
    assert_eq!(ime.cursor_rect_i32(), Some((12, 34, 3, 19)));
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        ime.set_cursor_rect(ImeCursorRect {
            x: bad,
            y: 10.0,
            width: 2.0,
            height: 16.0,
        });
        assert_eq!(ime.cursor_rect_i32(), None);
    }
}

#[test]
fn clipboard_mime_selection_prefers_utf8_and_rejects_binary_or_empty() {
    assert_eq!(select_preferred_text_mime(&[]), None);
    assert_eq!(
        select_preferred_text_mime(&["image/png".to_owned(), "application/pdf".to_owned()]),
        None
    );
    assert_eq!(
        select_preferred_text_mime(&["text/plain".to_owned()]),
        Some("text/plain")
    );
    assert_eq!(
        select_preferred_text_mime(&["text/plain".to_owned(), "UTF8_STRING".to_owned()]),
        Some("UTF8_STRING")
    );
    assert_eq!(
        select_preferred_text_mime(&[
            "image/png".to_owned(),
            "text/plain".to_owned(),
            "UTF8_STRING".to_owned(),
            "text/plain;charset=utf-8".to_owned(),
        ]),
        Some("text/plain;charset=utf-8")
    );
}

#[test]
fn decode_clipboard_bytes_validates_utf8_and_max_size() {
    assert_eq!(decode_clipboard_bytes(b""), Some(String::new()));
    assert_eq!(
        decode_clipboard_bytes("你好 Wayland".as_bytes()),
        Some("你好 Wayland".to_owned())
    );
    assert_eq!(decode_clipboard_bytes(&[0xFF, 0xFE, 0xFD]), None);

    let exact = vec![b'a'; forma_kernel::MAX_CLIPBOARD_BYTES];
    assert_eq!(
        decode_clipboard_bytes(&exact).map(|s| s.len()),
        Some(forma_kernel::MAX_CLIPBOARD_BYTES)
    );
    let oversized = vec![b'a'; forma_kernel::MAX_CLIPBOARD_BYTES + 1];
    assert_eq!(decode_clipboard_bytes(&oversized), None);
}

#[test]
fn wayland_clipboard_state_enforces_bounds_and_tracks_serial() {
    let mut state = WaylandClipboardState::new();
    assert_eq!(state.last_input_serial(), 0);
    assert_eq!(state.outgoing_text(), None);
    assert_eq!(state.cached_selection(), None);

    state.set_last_input_serial(42);
    assert_eq!(state.last_input_serial(), 42);

    assert!(state.set_outgoing_text(Some("copy".to_owned())));
    assert_eq!(state.outgoing_text(), Some("copy"));
    let oversized = "x".repeat(forma_kernel::MAX_CLIPBOARD_BYTES + 1);
    assert!(!state.set_outgoing_text(Some(oversized.clone())));
    assert_eq!(state.outgoing_text(), Some("copy"));
    assert!(state.set_outgoing_text(None));
    assert_eq!(state.outgoing_text(), None);

    assert!(state.set_cached_selection(Some("paste".to_owned())));
    assert_eq!(state.cached_selection(), Some("paste"));
    assert!(!state.set_cached_selection(Some(oversized)));
    assert_eq!(state.cached_selection(), Some("paste"));
    assert!(state.set_cached_selection(None));
    assert_eq!(state.cached_selection(), None);

    let mut surface = WaylandWindowSurface::new();
    surface.write_clipboard("cached").unwrap();
    surface.set_clipboard_authorized(false);
    assert_eq!(surface.sync_clipboard(), None);
    surface.set_clipboard_authorized(true);
    assert_eq!(surface.sync_clipboard().as_deref(), Some("cached"));
}

#[test]
fn key_repeat_disabled_when_rate_is_zero_and_disarms_active_key() {
    let win = WindowId(1);
    let mut seat = WaylandSeatState::new();
    let _ = seat.on_keyboard_enter(win);

    // Rate 0 never arms repeat.
    seat.on_keyboard_repeat_info(0, 400);
    let _ = seat.on_keyboard_key_at(30, true, 100);
    assert_eq!(seat.tick_key_repeat(5_000), (Vec::new(), Vec::new()));

    // Switching rate to 0 disarms an already armed key immediately.
    seat.on_keyboard_repeat_info(20, 400);
    let _ = seat.on_keyboard_key_at(30, true, 100);
    seat.on_keyboard_repeat_info(0, 400);
    assert_eq!(seat.tick_key_repeat(600), (Vec::new(), Vec::new()));
    // Re-enabling rate does not resurrect the previously disarmed key.
    seat.on_keyboard_repeat_info(20, 400);
    assert_eq!(seat.tick_key_repeat(2_000), (Vec::new(), Vec::new()));
}

#[test]
fn key_repeat_respects_initial_delay_boundary() {
    let win = WindowId(2);
    let mut seat = WaylandSeatState::new();
    let _ = seat.on_keyboard_enter(win);
    seat.on_keyboard_repeat_info(10, 400);

    let _ = seat.on_keyboard_key_at(30, true, 1_000);
    assert_eq!(seat.tick_key_repeat(1_000), (Vec::new(), Vec::new()));
    assert_eq!(seat.tick_key_repeat(1_399), (Vec::new(), Vec::new()));
    assert_eq!(
        seat.tick_key_repeat(1_400),
        (
            Vec::new(),
            vec![ShellEvent::TextInput {
                id: win,
                text: "a".to_owned(),
            }],
        )
    );
    assert_eq!(seat.tick_key_repeat(1_499), (Vec::new(), Vec::new()));
}

#[test]
fn key_repeat_steady_interval_and_ctrl_shortcut_suppresses_text_input() {
    let win = WindowId(3);
    let mut seat = WaylandSeatState::new();
    let _ = seat.on_keyboard_enter(win);
    seat.on_keyboard_repeat_info(10, 400);

    // Steady interval emits 3 repeats across 3 intervals (400, 500, 600 ms).
    let _ = seat.on_keyboard_key_at(30, true, 0);
    assert_eq!(seat.tick_key_repeat(399), (Vec::new(), Vec::new()));
    let (native, shell) = seat.tick_key_repeat(600);
    assert!(native.is_empty());
    assert_eq!(shell.len(), 3);
    assert!(shell.iter().all(|ev| {
        ev == &ShellEvent::TextInput {
            id: win,
            text: "a".to_owned(),
        }
    }));

    // Ctrl + Backspace repeats NativeEvent::KeyPressed while suppressing TextInput.
    seat.on_keyboard_modifiers(XKB_MOD_CTRL, 0, 0);
    let _ = seat.on_keyboard_key_at(EVDEV_KEY_BACKSPACE, true, 1_000);
    assert_eq!(
        seat.tick_key_repeat(1_500),
        (
            vec![
                NativeEvent::KeyPressed {
                    id: win,
                    key: NativeKey::Backspace,
                    shift: false,
                },
                NativeEvent::KeyPressed {
                    id: win,
                    key: NativeKey::Backspace,
                    shift: false,
                },
            ],
            Vec::new(),
        )
    );

    // Ctrl + 'a' suppresses TextInput on repeat as well.
    let _ = seat.on_keyboard_key_at(30, true, 2_000);
    assert_eq!(seat.tick_key_repeat(2_600), (Vec::new(), Vec::new()));
}

#[test]
fn key_repeat_caps_stall_burst_and_fast_forwards_without_backlog() {
    let win = WindowId(4);
    let mut seat = WaylandSeatState::new();
    let _ = seat.on_keyboard_enter(win);
    seat.on_keyboard_repeat_info(10, 400);

    let _ = seat.on_keyboard_key_at(30, true, 0);
    // Long stall: 20+ intervals elapsed, must cap at MAX_KEY_REPEATS_PER_TICK (8).
    let (native, shell) = seat.tick_key_repeat(5_000);
    assert!(native.is_empty());
    assert_eq!(MAX_KEY_REPEATS_PER_TICK, 8);
    assert_eq!(shell.len(), MAX_KEY_REPEATS_PER_TICK);

    // Fast-forward means no backlog fires before now_ms + interval_ms (5_100).
    assert_eq!(seat.tick_key_repeat(5_001), (Vec::new(), Vec::new()));
    assert_eq!(seat.tick_key_repeat(5_099), (Vec::new(), Vec::new()));
    let (_, next_shell) = seat.tick_key_repeat(5_100);
    assert_eq!(next_shell.len(), 1);
}

#[test]
fn wayland_axis_2d_enter_serial_and_touch_cancel_preserve_multimodal_state() {
    use forma_kernel::{PointerKind, ScrollDelta, ScrollPhase};

    let win = WindowId(9);
    let mut seat = WaylandSeatState::new();
    assert_eq!(seat.pointer_enter_serial(), None);

    seat.set_pointer_enter_serial(42);
    let _ = seat.on_pointer_enter(win, 10.0, 20.0);
    assert_eq!(seat.pointer_enter_serial(), Some(42));

    let scroll = seat
        .on_pointer_axis_2d(-12.5, 4.0, ScrollPhase::Momentum)
        .expect("horizontal scroll event");
    assert_eq!(
        scroll,
        NativeEvent::Scroll {
            id: win,
            x: 10.0,
            y: 20.0,
            delta: ScrollDelta {
                dx: -12.5,
                dy: 4.0,
                phase: ScrollPhase::Momentum,
            },
            modifiers: forma_kernel::Modifiers::NONE,
        }
    );

    let down1 = seat.on_touch_down(win, 1, 12.0, 24.0);
    let down2 = seat.on_touch_down(win, 2, 30.0, 40.0);
    assert!(matches!(
        down1,
        NativeEvent::Pointer { sample, .. } if sample.pointer_id == 1 && sample.kind == PointerKind::Touch
    ));
    assert!(matches!(
        down2,
        NativeEvent::Pointer { sample, .. } if sample.pointer_id == 2 && sample.kind == PointerKind::Touch
    ));
    let cancelled = seat.on_touch_cancel();
    assert_eq!(
        cancelled,
        vec![
            NativeEvent::PointerCancel {
                id: win,
                pointer_id: 1,
            },
            NativeEvent::PointerCancel {
                id: win,
                pointer_id: 2,
            },
        ]
    );

    seat.on_pointer_leave(win);
    assert_eq!(seat.pointer_enter_serial(), None);
}

#[test]
fn key_repeat_modifier_keys_never_arm_or_disturb_active_repeat() {
    let win = WindowId(5);
    let mut seat = WaylandSeatState::new();
    let _ = seat.on_keyboard_enter(win);
    seat.on_keyboard_repeat_info(10, 400);

    let all_modifiers = [
        EVDEV_KEY_LEFTSHIFT,
        EVDEV_KEY_RIGHTSHIFT,
        EVDEV_KEY_LEFTCTRL,
        EVDEV_KEY_RIGHTCTRL,
        EVDEV_KEY_LEFTALT,
        EVDEV_KEY_RIGHTALT,
        EVDEV_KEY_LEFTMETA,
        EVDEV_KEY_RIGHTMETA,
    ];
    for modifier in all_modifiers {
        let _ = seat.on_keyboard_key_at(modifier, true, 0);
        assert_eq!(seat.tick_key_repeat(2_000), (Vec::new(), Vec::new()));
        let _ = seat.on_keyboard_key_at(modifier, false, 2_001);
    }

    // Holding Shift while 'a' is armed keeps 'a' repeating (with Shift applied).
    let _ = seat.on_keyboard_key_at(30, true, 3_000);
    let _ = seat.on_keyboard_key_at(EVDEV_KEY_LEFTSHIFT, true, 3_100);
    let (native, shell) = seat.tick_key_repeat(3_400);
    assert!(native.is_empty());
    assert_eq!(
        shell,
        vec![ShellEvent::TextInput {
            id: win,
            text: "A".to_owned(),
        }]
    );
    // Releasing Shift does not stop 'a'.
    let _ = seat.on_keyboard_key_at(EVDEV_KEY_LEFTSHIFT, false, 3_450);
    let (_, next_shell) = seat.tick_key_repeat(3_500);
    assert_eq!(
        next_shell,
        vec![ShellEvent::TextInput {
            id: win,
            text: "a".to_owned(),
        }]
    );
}

#[test]
fn key_repeat_release_leave_and_replacement_key_update_accurately() {
    let win = WindowId(6);
    let mut seat = WaylandSeatState::new();
    let _ = seat.on_keyboard_enter(win);
    seat.on_keyboard_repeat_info(10, 400);

    // Pressing 'b' (48) replaces armed 'a' (30); releasing 'a' must not stop 'b'.
    let _ = seat.on_keyboard_key_at(30, true, 0);
    let _ = seat.on_keyboard_key_at(48, true, 100);
    let _ = seat.on_keyboard_key_at(30, false, 150);
    assert_eq!(seat.tick_key_repeat(499), (Vec::new(), Vec::new()));
    assert_eq!(
        seat.tick_key_repeat(500),
        (
            Vec::new(),
            vec![ShellEvent::TextInput {
                id: win,
                text: "b".to_owned(),
            }],
        )
    );

    // Releasing active key 'b' stops repeats.
    let _ = seat.on_keyboard_key_at(48, false, 520);
    assert_eq!(seat.tick_key_repeat(1_000), (Vec::new(), Vec::new()));

    // Leaving a different window keeps repeat armed; leaving focused window stops it.
    let _ = seat.on_keyboard_key_at(30, true, 1_000);
    assert_eq!(seat.on_keyboard_leave(WindowId(999)), None);
    assert_eq!(
        seat.on_keyboard_leave(win),
        Some(ShellEvent::FocusChanged {
            id: win,
            focused: false,
        })
    );
    assert_eq!(seat.tick_key_repeat(2_000), (Vec::new(), Vec::new()));

    // Re-entering focus does not resume the cleared repeat.
    let _ = seat.on_keyboard_enter(win);
    assert_eq!(seat.tick_key_repeat(3_000), (Vec::new(), Vec::new()));
}

#[cfg(all(target_os = "linux", feature = "linux-wayland", feature = "gpu"))]
#[test]
#[ignore = "requires live WAYLAND_DISPLAY + Vulkan ICD (run in headless weston CI step)"]
fn wayland_scene_direct_accepts_surface_with_zero_shm_writes() {
    use forma_kernel::RecordedSceneFrame;

    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
    assert!(
        !display.is_empty(),
        "WAYLAND_DISPLAY must be set when running ignored live SceneDirect test"
    );

    let mut surface = WaylandWindowSurface::connect_display().unwrap();
    assert!(surface.is_compositor_connected());
    assert!(
        surface.supports_scene_direct(),
        "expected Vulkan/Lavapipe adapter and live Wayland surface for SceneDirect"
    );

    let mut spec = WindowSpec::new("forma-scene-direct", 320, 240);
    spec.scale_factor = 1.0;
    let id = surface.open(&spec).unwrap();

    let scene1 = Arc::new(RecordedSceneFrame {
        frame_index: 1,
        items: Vec::new(),
    });
    assert_eq!(
        surface
            .present_frame(
                id,
                PresentFrame::SceneDirect {
                    scene: scene1,
                    damage: Vec::new(),
                    viewport: Size {
                        width: 320.0,
                        height: 240.0,
                    },
                    scale_factor: 1.0,
                },
            )
            .unwrap(),
        PresentOutcome::PresentedFull
    );
    assert_eq!(surface.shm_bytes_written(), 0);
    assert_eq!(surface.wire_frames_committed(), 0);

    surface.resize_window(id, 400, 300, 1).unwrap();
    let scene2 = Arc::new(RecordedSceneFrame {
        frame_index: 2,
        items: Vec::new(),
    });
    assert_eq!(
        surface
            .present_frame(
                id,
                PresentFrame::SceneDirect {
                    scene: scene2,
                    damage: Vec::new(),
                    viewport: Size {
                        width: 400.0,
                        height: 300.0,
                    },
                    scale_factor: 1.0,
                },
            )
            .unwrap(),
        PresentOutcome::PresentedFull
    );
    assert_eq!(surface.shm_bytes_written(), 0);
    assert_eq!(surface.wire_frames_committed(), 0);

    surface.close(id).unwrap();
    assert!(!surface.is_open(id));
}

#[test]
fn wayland_scene_direct_denied_without_connection_or_gpu_with_zero_shm_writes() {
    use forma_kernel::RecordedSceneFrame;

    let mut surface = WaylandWindowSurface::new();
    assert!(!surface.supports_scene_direct());
    assert_eq!(surface.shm_bytes_written(), 0);

    let scene = Arc::new(RecordedSceneFrame {
        frame_index: 1,
        items: Vec::new(),
    });
    assert!(matches!(
        surface.present_frame(
            WindowId(1),
            PresentFrame::SceneDirect {
                scene,
                damage: Vec::new(),
                viewport: Size {
                    width: 64.0,
                    height: 64.0,
                },
                scale_factor: 1.0,
            },
        ),
        Err(FormaError::CapabilityDenied { .. })
    ));
    assert_eq!(surface.shm_bytes_written(), 0);
}

#[test]
fn wayland_missing_fractional_scale_falls_back_to_integer() {
    for (has_frac, has_vp) in [(false, false), (true, false), (false, true)] {
        let mut s = WaylandScaleState::new(has_frac, has_vp);
        assert!(!s.is_fractional_active());
        assert_eq!(s.set_preferred_scale(180), ScaleUpdate::Unchanged);
        assert!(!s.is_fractional_active());
        assert_eq!(s.physical_size(100, 50, 2), (200, 100));
        assert_eq!(s.commit_buffer_scale(100, 50, 200, 100, 2), 2);
    }

    let mut both = WaylandScaleState::new(true, true);
    assert!(!both.is_fractional_active());
    assert_eq!(both.physical_size(100, 50, 2), (200, 100));
    assert_eq!(both.set_preferred_scale(0), ScaleUpdate::Unchanged);
    assert!(!both.is_fractional_active());

    assert_eq!(both.set_preferred_scale(180), ScaleUpdate::Fractional(1.5));
    assert!(both.is_fractional_active());
    assert_eq!(both.set_preferred_scale(180), ScaleUpdate::Unchanged);
    assert_eq!(both.physical_size(100, 50, 1), (150, 75));
    assert_eq!(both.commit_buffer_scale(100, 50, 150, 75, 2), 1);

    // Clearing fractional scale after active negotiation resets back to integer fallback.
    assert_eq!(
        both.set_preferred_scale(0),
        ScaleUpdate::ResetToIntegerFallback
    );
    assert!(!both.is_fractional_active());
    assert_eq!(both.physical_size(100, 50, 2), (200, 100));
    assert_eq!(both.commit_buffer_scale(100, 50, 200, 100, 2), 2);

    // Non-integer physical_dims_from_scale never rounds scale to integer before multiplying.
    assert_eq!(physical_dims_from_scale(100, 50, 1.5), (150, 75));
    assert_eq!(physical_dims_from_scale(100, 50, 1.25), (125, 63));
    assert_eq!(physical_dims_from_scale(100, 50, f32::NAN), (100, 50));
    assert_eq!(physical_dims_from_scale(100, 50, 0.0), (100, 50));
    assert_eq!(physical_dims_from_scale(100, 50, -1.5), (100, 50));

    // Production sizing path uses exact `fractional-scale-v1.xml` integer math:
    // `105 * 140 / 120 = 122.5` must round half-away-from-zero to `123` (f32 round-trip yields `122`).
    let mut frac_140 = WaylandScaleState::new(true, true);
    let scale_f32 = match frac_140.set_preferred_scale(140) {
        ScaleUpdate::Fractional(f) => f,
        other => panic!("expected Fractional update, got {other:?}"),
    };
    assert_eq!(
        resolve_window_physical_size(frac_140, 105, 105, scale_f32),
        (123, 123)
    );
    assert_eq!(
        resolve_window_physical_size(WaylandScaleState::default(), 105, 105, 1.5),
        (158, 158)
    );
}

#[test]
fn wayland_replay_registered_fonts_evicts_poisoned_entry_and_recovers() {
    let mut fonts: BTreeMap<u64, Arc<[u8]>> = BTreeMap::new();
    fonts.insert(1, Arc::from([1u8, 2, 3, 4]));
    fonts.insert(2, Arc::from([0xDEu8, 0xAD]));

    let mut seen_first = Vec::new();
    let err = replay_registered_fonts(&mut fonts, |font_id, _bytes| {
        seen_first.push(font_id);
        if font_id == 2 {
            return Err(FormaError::InvalidOperation {
                reason: "corrupt font".to_owned(),
            });
        }
        Ok(())
    });
    assert!(matches!(err, Err(FormaError::InvalidOperation { .. })));
    assert_eq!(seen_first, vec![1, 2]);
    assert!(fonts.contains_key(&1));
    assert!(!fonts.contains_key(&2));

    // Subsequent replay succeeds cleanly without looping on the evicted font.
    let mut seen_second = Vec::new();
    replay_registered_fonts(&mut fonts, |font_id, _bytes| {
        seen_second.push(font_id);
        if font_id == 2 {
            return Err(FormaError::InvalidOperation {
                reason: "corrupt font".to_owned(),
            });
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(seen_second, vec![1]);
}

#[test]
fn wayland_popup_spec_validation_and_lifo_teardown_order() {
    let valid_anchor = Rect {
        x: 10.0,
        y: 20.0,
        width: 40.0,
        height: 24.0,
    };
    let ok_spec = WaylandPopupSpec {
        anchor_rect: valid_anchor,
        width: 120,
        height: 80,
        anchor: WaylandPopupAnchor::BottomLeft,
        gravity: WaylandPopupGravity::BottomRight,
        offset_x: 0,
        offset_y: 4,
        constraint_adjustment: 0,
        grab: true,
    };
    let params = ok_spec.validated_positioner_params().unwrap();
    assert_eq!(params.width, 120);
    assert_eq!(params.height, 80);
    assert_eq!(params.anchor_x, 10);
    assert_eq!(params.anchor_y, 20);
    assert_eq!(params.anchor_w, 40);
    assert_eq!(params.anchor_h, 24);

    let mut zero_w = ok_spec;
    zero_w.width = 0;
    assert!(matches!(
        zero_w.validated_positioner_params(),
        Err(FormaError::InvalidOperation { .. })
    ));

    let mut zero_h = ok_spec;
    zero_h.height = 0;
    assert!(matches!(
        zero_h.validated_positioner_params(),
        Err(FormaError::InvalidOperation { .. })
    ));

    let mut nan_anchor = ok_spec;
    nan_anchor.anchor_rect.x = f32::NAN;
    assert!(matches!(
        nan_anchor.validated_positioner_params(),
        Err(FormaError::InvalidOperation { .. })
    ));

    let mut small_anchor = ok_spec;
    small_anchor.anchor_rect.width = 0.5;
    assert!(matches!(
        small_anchor.validated_positioner_params(),
        Err(FormaError::InvalidOperation { .. })
    ));

    let mut stack = WaylandPopupStack::new();
    let parent = WindowId(1);
    let child = WindowId(2);
    let grandchild = WindowId(3);
    let sibling = WindowId(4);
    stack.push(child, parent);
    stack.push(grandchild, child);
    stack.push(sibling, parent);
    assert_eq!(
        stack.teardown_order_for(parent),
        vec![sibling, grandchild, child, parent]
    );
    assert_eq!(stack.teardown_order_for(child), vec![grandchild, child]);
    stack.remove(grandchild);
    assert_eq!(stack.teardown_order_for(child), vec![child]);
}

#[test]
fn wayland_csd_move_and_resize_reject_invalid_state() {
    assert_eq!(WaylandResizeEdge::None as u32, 0);
    assert_eq!(WaylandResizeEdge::Top as u32, 1);
    assert_eq!(WaylandResizeEdge::Bottom as u32, 2);
    assert_eq!(WaylandResizeEdge::Left as u32, 4);
    assert_eq!(WaylandResizeEdge::TopLeft as u32, 5);
    assert_eq!(WaylandResizeEdge::BottomLeft as u32, 6);
    assert_eq!(WaylandResizeEdge::Right as u32, 8);
    assert_eq!(WaylandResizeEdge::TopRight as u32, 9);
    assert_eq!(WaylandResizeEdge::BottomRight as u32, 10);

    let mut surface = WaylandWindowSurface::new();
    assert!(matches!(
        surface.begin_interactive_move(WindowId(1)),
        Err(FormaError::CapabilityDenied { .. })
    ));
    assert!(matches!(
        surface.begin_interactive_resize(WindowId(1), WaylandResizeEdge::BottomRight),
        Err(FormaError::CapabilityDenied { .. })
    ));
    assert!(matches!(
        surface.begin_interactive_resize(WindowId(1), WaylandResizeEdge::None),
        Err(FormaError::InvalidOperation { .. })
    ));
}

#[test]
fn wayland_clipboard_payload_mimes_and_disconnected_honesty() {
    use forma_kernel::{ClipboardPayload, ImageBuffer, MAX_CLIPBOARD_IMAGE_WIRE_BYTES};

    let mimes = vec![
        "text/plain".to_owned(),
        "text/plain;charset=utf-8".to_owned(),
        "text/html".to_owned(),
        "image/bmp".to_owned(),
        "image/png".to_owned(),
        "text/uri-list".to_owned(),
        "application/x-custom".to_owned(),
    ];
    let selected = super::state::collect_supported_mimes(&mimes);
    assert_eq!(selected.len(), 4);
    assert_eq!(selected[0], "text/plain;charset=utf-8");
    assert_eq!(selected[1], "text/html");
    assert_eq!(
        selected[2],
        if cfg!(feature = "clipboard-png") {
            "image/png"
        } else {
            "image/bmp"
        }
    );
    assert_eq!(selected[3], "text/uri-list");
    assert_eq!(
        super::state::max_wire_for_mime("image/bmp"),
        MAX_CLIPBOARD_IMAGE_WIRE_BYTES
    );

    let img = ImageBuffer::new(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 128]);
    let payload = ClipboardPayload {
        plain_text: Some("wl text".to_owned()),
        html: Some("<i>wl</i>".to_owned()),
        image_rgba: Some(img.clone()),
        file_uris: vec!["file:///tmp/wl.txt".to_owned()],
    };
    let encoded = super::state::EncodedClipboard::encode(&payload).unwrap();
    let mut decoded = ClipboardPayload::default();
    for mime in encoded.offered_mimes() {
        if mime == "text/plain" || (mime == "image/bmp" && decoded.image_rgba.is_some()) {
            continue;
        }
        let bytes = encoded.bytes_for_mime(mime).unwrap();
        assert!(super::state::apply_mime_bytes_to_payload(
            &mut decoded,
            mime,
            &bytes
        ));
    }
    // Also verify BMP decoding independently.
    let mut bmp_only = ClipboardPayload::default();
    let bmp_bytes = encoded.bmp_bytes.as_ref().unwrap();
    assert!(super::state::apply_mime_bytes_to_payload(
        &mut bmp_only,
        "image/bmp",
        bmp_bytes
    ));
    assert_eq!(
        bmp_only.image_rgba.as_ref().map(|i| &i.rgba),
        Some(&img.rgba)
    );
    assert_eq!(decoded.plain_text, payload.plain_text);
    assert_eq!(decoded.html, payload.html);
    assert_eq!(
        decoded.image_rgba.as_ref().map(|i| &i.rgba),
        Some(&img.rgba)
    );
    assert_eq!(decoded.file_uris, payload.file_uris);

    // Disconnected WaylandWindowSurface MUST return honest CapabilityDenied (never fake Ok(())).
    let mut surface = WaylandWindowSurface::new();
    surface.set_clipboard_authorized(true);
    assert!(matches!(
        surface.write_clipboard_payload(&payload),
        Err(FormaError::CapabilityDenied { .. })
    ));
    assert!(matches!(
        surface.read_clipboard_payload(),
        Err(FormaError::CapabilityDenied { .. })
    ));
}

#[test]
fn wayland_drag_drop_event_sequence_delivers_uris() {
    use forma_kernel::{ClipboardPayload, DragDropEvent};

    let mut dnd = super::state::WaylandDndState::new();
    let w1 = WindowId(1);
    let w2 = WindowId(2);
    dnd.on_enter(w1, vec!["text/uri-list".to_owned()], 12.0, 24.0);
    dnd.on_motion(36.0, 48.0);
    let (drop_w, x, y) = dnd.on_drop_begin().unwrap();
    assert_eq!((drop_w, x, y), (w1, 36.0, 48.0));
    let uris = vec!["file:///tmp/wl-drop.txt".to_owned()];
    dnd.finish_drop(
        drop_w,
        Some(ClipboardPayload {
            file_uris: uris.clone(),
            ..ClipboardPayload::default()
        }),
        x,
        y,
    );
    let events = dnd.drain_for_window(w1);
    assert_eq!(events.len(), 3);
    assert!(
        matches!(&events[0], DragDropEvent::Enter(m, 12.0, 24.0) if m == &vec!["text/uri-list".to_owned()])
    );
    assert!(matches!(&events[1], DragDropEvent::Over(36.0, 48.0)));
    assert!(matches!(&events[2], DragDropEvent::Drop(p, 36.0, 48.0) if p.file_uris == uris));
    assert!(dnd.drain_for_window(w2).is_empty());

    // Leave transition + window close cleanup.
    dnd.on_enter(w2, vec!["text/plain".to_owned()], 1.0, 2.0);
    dnd.on_leave();
    let leave = dnd.drain_for_window(w2);
    assert_eq!(leave.len(), 2);
    assert!(matches!(leave[1], DragDropEvent::Leave));
    dnd.on_enter(w2, vec!["text/plain".to_owned()], 1.0, 2.0);
    dnd.remove_window(w2);
    assert!(dnd.drain_for_window(w2).is_empty());
}

#[test]
fn wayland_png_only_offer_respects_clipboard_png_feature() {
    let png_only = vec!["image/png".to_owned()];
    let bmp_only = vec!["image/bmp".to_owned()];
    if cfg!(feature = "clipboard-png") {
        assert_eq!(
            super::state::select_preferred_image_mime(&png_only),
            Some("image/png")
        );
        assert_eq!(
            super::state::collect_supported_mimes(&png_only),
            vec!["image/png".to_owned()]
        );
    } else {
        assert_eq!(super::state::select_preferred_image_mime(&png_only), None);
        assert!(super::state::collect_supported_mimes(&png_only).is_empty());
    }
    assert_eq!(
        super::state::select_preferred_image_mime(&bmp_only),
        Some("image/bmp")
    );
}

#[test]
fn platform_capabilities_never_fake_ok() {
    use forma_runtime::{PlatformCapabilities, Surface};

    let mut s = WaylandWindowSurface::new();
    let caps = s.capabilities();
    assert!(caps.is_empty());
    assert!(!caps.contains(PlatformCapabilities::FILE_DIALOG));
    assert!(!caps.contains(PlatformCapabilities::NOTIFICATIONS));
    crate::shell::assert_all_os_shell_denied(&mut s);
}

#[test]
fn wayland_interactive_move_uses_logical_size_at_2x_scale_and_guards_stale_grab() {
    use forma_kernel::{BackdropKind, Rect, WindowChromeSpec};

    let win_id = WindowId(1);
    let chrome = (
        WindowChromeSpec {
            title: "HiDPI".to_owned(),
            decorations: false,
            transparent_titlebar: true,
            drag_regions: vec![Rect {
                x: 0.0,
                y: 0.0,
                width: 800.0,
                height: 40.0,
            }],
            resize_border_px: 6.0,
            backdrop: BackdropKind::None,
        },
        vec![Rect {
            x: 20.0,
            y: 6.0,
            width: 80.0,
            height: 28.0,
        }],
    );

    // At scale_factor = 2.0, logical window is still 800x600: x=650 MUST remain valid Drag.
    let grab_right = super::state::WaylandGrabInfo {
        serial: 77,
        window_id: win_id,
        press_x: 650.0,
        press_y: 20.0,
    };
    assert_eq!(
        super::state::validate_wayland_interactive_move(
            win_id,
            (800, 600),
            Some(grab_right),
            true,
            Some(&chrome),
        )
        .unwrap(),
        77
    );
    // Interactive button inside drag region rejects move.
    let grab_btn = super::state::WaylandGrabInfo {
        press_x: 50.0,
        ..grab_right
    };
    assert!(
        super::state::validate_wayland_interactive_move(
            win_id,
            (800, 600),
            Some(grab_btn),
            true,
            Some(&chrome),
        )
        .is_err()
    );
    // Mismatched window ID rejects stale grab.
    assert!(
        super::state::validate_wayland_interactive_move(
            WindowId(2),
            (800, 600),
            Some(grab_right),
            true,
            Some(&chrome),
        )
        .is_err()
    );
    // Frameless move without WindowChromeSpec rejects.
    assert!(
        super::state::validate_wayland_interactive_move(
            win_id,
            (800, 600),
            Some(grab_right),
            true,
            None,
        )
        .is_err()
    );
}

#[test]
fn set_frameless_preserves_core_title_when_chrome_specs_empty() {
    let from_core = super::resolve_frameless_chrome_spec(None, Some("Forma Docs"), true);
    assert_eq!(from_core.title, "Forma Docs");
    assert!(!from_core.decorations);

    let existing = forma_kernel::WindowChromeSpec {
        title: "Chrome Title".to_owned(),
        decorations: true,
        ..forma_kernel::WindowChromeSpec::default()
    };
    let preserved = super::resolve_frameless_chrome_spec(Some(&existing), Some("Other"), true);
    assert_eq!(preserved.title, "Chrome Title");
    assert!(!preserved.decorations);

    let mut surf = WaylandWindowSurface::new();
    assert_eq!(surf.decoration_mode(), WaylandDecorationMode::Unknown);
    assert!(matches!(
        surf.set_frameless(WindowId(1), true),
        Err(FormaError::CapabilityDenied { .. })
    ));
    assert_eq!(surf.decoration_mode(), WaylandDecorationMode::Unknown);
}

#[test]
fn wayland_appearance_listener_syncs_signals_and_falls_back_when_absent() {
    let mut surf = WaylandWindowSurface::new();
    assert_eq!(surf.current_appearance(), (None, None));
    assert!(surf.take_appearance_events().is_empty());

    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    {
        use std::io::Write;

        use forma_kernel::{ColorScheme, ContrastMode};

        use crate::linux::LinuxAppearanceEvent;
        use crate::linux::portal::mock_bus::{MockBusMode, MockPortalBus, setting_changed_msg};

        let srv = MockPortalBus::start(MockBusMode::Listener);
        surf.connect_appearance_listener_with(&srv.addr).unwrap();
        let mut peer = srv.take_peer();

        peer.write_all(
            &setting_changed_msg(10, "org.freedesktop.appearance", "color-scheme", 1)
                .encode()
                .unwrap(),
        )
        .unwrap();
        peer.write_all(
            &setting_changed_msg(11, "org.freedesktop.appearance", "color-scheme", 1)
                .encode()
                .unwrap(),
        )
        .unwrap();
        peer.write_all(
            &setting_changed_msg(12, "org.freedesktop.appearance", "contrast", 1)
                .encode()
                .unwrap(),
        )
        .unwrap();
        let _ = surf.poll();
        assert_eq!(
            surf.current_appearance(),
            (Some(ColorScheme::Dark), Some(ContrastMode::High))
        );
        assert_eq!(
            surf.take_appearance_events(),
            vec![
                LinuxAppearanceEvent::ColorSchemeChanged(ColorScheme::Dark),
                LinuxAppearanceEvent::ContrastModeChanged(ContrastMode::High),
            ]
        );
        assert!(matches!(
            surf.connect_appearance_listener_with("unix:path=/nonexistent/x.sock"),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert_eq!(
            surf.current_appearance(),
            (Some(ColorScheme::Dark), Some(ContrastMode::High))
        );
        drop(peer);
        let _ = surf.poll();
    }
}

#[test]
fn wayland_outbound_drag_state_isolates_clipboard_and_tracks_serial() {
    use crate::shell::OsShell;

    let mut clip = WaylandClipboardState::new();
    assert!(clip.set_outgoing_text(Some("keep-clipboard".to_owned())));
    let drag_payload = forma_kernel::ClipboardPayload::from_plain_text("drag-only");
    let encoded_drag = EncodedClipboard::encode(&drag_payload).unwrap();
    clip.set_outgoing_drag_encoded(Some(encoded_drag));
    assert_eq!(clip.outgoing_text(), Some("keep-clipboard"));
    assert_eq!(
        clip.outgoing_drag_encoded()
            .and_then(|e| e.payload.plain_text.as_deref()),
        Some("drag-only")
    );
    clip.set_outgoing_drag_encoded(None);
    assert_eq!(clip.outgoing_text(), Some("keep-clipboard"));

    clip.set_last_drag_serial(Some(99));
    assert_eq!(clip.last_drag_serial(), Some(99));
    clip.set_last_drag_serial(None);
    assert_eq!(clip.last_drag_serial(), None);

    let mut surf = WaylandWindowSurface::new();
    assert!(matches!(
        surf.start_drag(WindowId(1), &forma_kernel::ClipboardPayload::default()),
        Err(FormaError::InvalidOperation { .. })
    ));
    assert!(matches!(
        surf.start_drag(WindowId(1), &drag_payload),
        Err(FormaError::CapabilityDenied { .. })
    ));
}

#[test]
fn wayland_subsurface_viewporter_crop() {
    use crate::linux::wayland::hybrid::{WaylandHybridSurfaceHost, plan_wayland_subsurfaces};
    use forma_kernel::{HybridSurfaceHost, NativeViewId, NativeViewSlot};

    let cropped_no_radius = NativeViewSlot {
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
            height: 60.0,
        }),
        z_order: 1,
        occluding_rects: Vec::new(),
    };
    let plans = plan_wayland_subsurfaces(std::slice::from_ref(&cropped_no_radius));
    assert_eq!(
        plans[0].crop_rect,
        Some(Rect {
            x: 0.0,
            y: 20.0,
            width: 120.0,
            height: 60.0,
        })
    );
    let mut detached = WaylandHybridSurfaceHost::new();
    let mut detached_rounded = cropped_no_radius.clone();
    detached_rounded.clip_radius = 8.0;
    assert!(matches!(
        detached.mount(&detached_rounded),
        Err(FormaError::CapabilityDenied { .. })
    ));

    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixStream;
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;
        use wayland_client::protocol::wl_compositor::WlCompositor;
        use wayland_client::protocol::wl_registry::WlRegistry;
        use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
        use wayland_client::protocol::wl_subsurface::WlSubsurface;
        use wayland_client::protocol::wl_surface::WlSurface;
        use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop, globals};
        use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
        use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

        #[derive(Clone, Debug, PartialEq, Eq)]
        struct Pkt {
            object_id: u32,
            opcode: u16,
            args: Vec<u32>,
        }

        struct VpState;
        impl Dispatch<WlRegistry, globals::GlobalListContents> for VpState {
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
        delegate_noop!(VpState: ignore WlCompositor);
        delegate_noop!(VpState: ignore WlSubcompositor);
        delegate_noop!(VpState: ignore WlSubsurface);
        delegate_noop!(VpState: ignore WlSurface);
        delegate_noop!(VpState: ignore WpViewporter);
        delegate_noop!(VpState: ignore WpViewport);

        fn push_str(buf: &mut Vec<u8>, s: &str) {
            let b = s.as_bytes();
            buf.extend_from_slice(&((b.len() + 1) as u32).to_ne_bytes());
            buf.extend_from_slice(b);
            buf.push(0);
            while !buf.len().is_multiple_of(4) {
                buf.push(0);
            }
        }
        fn send(sock: &mut UnixStream, oid: u32, op: u16, payload: &[u8]) {
            let size = (8 + payload.len()) as u32;
            let mut m = Vec::with_capacity(8 + payload.len());
            m.extend_from_slice(&oid.to_ne_bytes());
            m.extend_from_slice(&((size << 16) | u32::from(op)).to_ne_bytes());
            m.extend_from_slice(payload);
            let _ = sock.write_all(&m);
        }

        let (client_sock, mut server_sock) = UnixStream::pair().unwrap();
        let packets = Arc::new(Mutex::new(Vec::<Pkt>::new()));
        let packets_bg = Arc::clone(&packets);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let _ = server_sock.set_read_timeout(Some(Duration::from_millis(50)));
        let server = std::thread::spawn(move || {
            let mut hdr = [0u8; 8];
            while !stop_bg.load(Ordering::Relaxed) {
                let mut n = 0;
                let mut dead = false;
                while n < 8 {
                    match server_sock.read(&mut hdr[n..]) {
                        Ok(0) => {
                            dead = true;
                            break;
                        }
                        Ok(k) => n += k,
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::WouldBlock
                                    | std::io::ErrorKind::TimedOut
                                    | std::io::ErrorKind::Interrupted
                            ) =>
                        {
                            if stop_bg.load(Ordering::Relaxed) {
                                dead = true;
                                break;
                            }
                        }
                        Err(_) => {
                            dead = true;
                            break;
                        }
                    }
                }
                if dead {
                    break;
                }
                let oid = u32::from_ne_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
                let sop = u32::from_ne_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
                let plen = (sop >> 16) as usize - 8;
                let op = (sop & 0xFFFF) as u16;
                let mut payload = vec![0u8; plen];
                if plen > 0 && server_sock.read_exact(&mut payload).is_err() {
                    break;
                }
                let args: Vec<u32> = payload
                    .chunks_exact(4)
                    .map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]))
                    .collect();
                if oid == 1 && op == 1 {
                    let reg = args[0];
                    for (name, iface, ver) in [
                        (1u32, "wl_compositor", 4u32),
                        (2, "wl_subcompositor", 1),
                        (3, "wp_viewporter", 1),
                    ] {
                        let mut p = Vec::new();
                        p.extend_from_slice(&name.to_ne_bytes());
                        push_str(&mut p, iface);
                        p.extend_from_slice(&ver.to_ne_bytes());
                        send(&mut server_sock, reg, 0, &p);
                    }
                } else if oid == 1 && op == 0 {
                    let cb = args[0];
                    send(&mut server_sock, cb, 0, &0u32.to_ne_bytes());
                    send(&mut server_sock, 1, 1, &cb.to_ne_bytes());
                }
                packets_bg.lock().unwrap().push(Pkt {
                    object_id: oid,
                    opcode: op,
                    args,
                });
            }
        });

        let conn = Connection::from_socket(client_sock).unwrap();
        let (globals, mut queue) = globals::registry_queue_init::<VpState>(&conn).unwrap();
        let qh = queue.handle();
        let comp: WlCompositor = globals.bind(&qh, 1..=4, ()).unwrap();
        let subcomp: WlSubcompositor = globals.bind(&qh, 1..=1, ()).unwrap();
        let viewporter: WpViewporter = globals.bind(&qh, 1..=1, ()).unwrap();
        let parent: WlSurface = comp.create_surface(&qh, ());
        let mut st = VpState;
        queue.roundtrip(&mut st).unwrap();

        let comp_id = comp.id().protocol_id();
        let subcomp_id = subcomp.id().protocol_id();
        let vp_mgr_id = viewporter.id().protocol_id();

        let mut host = WaylandHybridSurfaceHost::new();
        host.attach_compositor(comp.clone(), Some(subcomp.clone()), parent.clone());

        // Without wp_viewporter, mounting a cropped slot MUST return CapabilityDenied.
        packets.lock().unwrap().clear();
        assert!(matches!(
            host.mount(&cropped_no_radius),
            Err(FormaError::CapabilityDenied { .. })
        ));
        queue.roundtrip(&mut st).unwrap();
        assert!(
            !packets
                .lock()
                .unwrap()
                .iter()
                .any(|p| p.object_id == subcomp_id && p.opcode == 1)
        );

        // Attach wp_viewporter; rounded clip_radius > 0 MUST still be refused honestly.
        host.attach_viewporter(Some(viewporter.clone()));
        let mut rounded = cropped_no_radius.clone();
        rounded.clip_radius = 8.0;
        packets.lock().unwrap().clear();
        assert!(matches!(
            host.mount(&rounded),
            Err(FormaError::CapabilityDenied { .. })
        ));
        queue.roundtrip(&mut st).unwrap();
        assert!(
            !packets
                .lock()
                .unwrap()
                .iter()
                .any(|p| p.object_id == comp_id && p.opcode == 0)
        );

        // Happy path: mount cropped slot binds wp_viewport and sends set_source + set_destination.
        packets.lock().unwrap().clear();
        host.mount(&cropped_no_radius).unwrap();
        queue.roundtrip(&mut st).unwrap();
        let p_mount = packets.lock().unwrap().clone();
        let surf_id = p_mount
            .iter()
            .find(|p| p.object_id == comp_id && p.opcode == 0)
            .expect("create_surface")
            .args[0];
        let sub_id = p_mount
            .iter()
            .find(|p| p.object_id == subcomp_id && p.opcode == 1)
            .expect("get_subsurface")
            .args[0];
        let vp_id = p_mount
            .iter()
            .find(|p| p.object_id == vp_mgr_id && p.opcode == 1)
            .expect("wp_viewporter::get_viewport")
            .args[0];
        assert!(p_mount.iter().any(|p| {
            p.object_id == vp_id
                && p.opcode == 1
                && p.args == vec![0, (20 * 256) as u32, (120 * 256) as u32, (60 * 256) as u32]
        }));
        assert!(
            p_mount
                .iter()
                .any(|p| { p.object_id == vp_id && p.opcode == 2 && p.args == vec![120, 60] })
        );

        // sync_geometry with clip_radius > 0 MUST refuse without mutating.
        packets.lock().unwrap().clear();
        assert!(matches!(
            host.sync_geometry(&rounded),
            Err(FormaError::CapabilityDenied { .. })
        ));
        queue.roundtrip(&mut st).unwrap();
        assert!(!packets.lock().unwrap().iter().any(|p| p.object_id == vp_id));

        // sync_geometry hiding (disjoint clip_rect => visible = false) unsets viewport to -1.
        let mut cropped_again = cropped_no_radius.clone();
        host.sync_geometry(&cropped_again).unwrap();
        packets.lock().unwrap().clear();
        cropped_again.clip_rect = Some(Rect {
            x: 500.0,
            y: 500.0,
            width: 10.0,
            height: 10.0,
        });
        host.sync_geometry(&cropped_again).unwrap();
        queue.roundtrip(&mut st).unwrap();
        let p_hide = packets.lock().unwrap().clone();
        let neg_fixed = (-256i32) as u32;
        assert!(p_hide.iter().any(|p| {
            p.object_id == vp_id
                && p.opcode == 1
                && p.args == vec![neg_fixed, neg_fixed, neg_fixed, neg_fixed]
        }));
        assert!(p_hide.iter().any(|p| {
            p.object_id == vp_id && p.opcode == 2 && p.args == vec![(-1i32) as u32, (-1i32) as u32]
        }));

        // Invalid crop_rect bounds MUST fail closed before mutating Wayland proxies.
        use crate::linux::wayland::hybrid::{checked_viewport_source, destroy_subsurface_proxies};
        assert_eq!(
            checked_viewport_source(Rect {
                x: -0.0,
                y: -0.0,
                width: 10.0,
                height: 10.0,
            })
            .unwrap(),
            (0.0, 0.0, 10.0, 10.0)
        );
        for bad_crop in [
            Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 10.0,
            },
            Rect {
                x: 0.0,
                y: 0.0,
                width: 1.0 / 512.0,
                height: 10.0,
            },
            Rect {
                x: f32::NAN,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            Rect {
                x: f32::NEG_INFINITY,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            Rect {
                x: -1.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            Rect {
                x: 0.0,
                y: -0.25,
                width: 10.0,
                height: 10.0,
            },
            Rect {
                x: 8_388_608.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            Rect {
                x: 5_000_000.0,
                y: 0.0,
                width: 5_000_000.0,
                height: 10.0,
            },
        ] {
            assert!(
                matches!(
                    checked_viewport_source(bad_crop),
                    Err(FormaError::InvalidOperation { .. })
                ),
                "expected InvalidOperation for bad crop_rect {bad_crop:?}"
            );
        }

        // sync_geometry removing crop_rect after re-cropping unsets source and destination to -1.
        host.sync_geometry(&cropped_no_radius).unwrap();
        let mut uncropped = cropped_no_radius.clone();
        uncropped.clip_rect = None;
        packets.lock().unwrap().clear();
        host.sync_geometry(&uncropped).unwrap();
        queue.roundtrip(&mut st).unwrap();
        let p_uncrop = packets.lock().unwrap().clone();
        assert!(p_uncrop.iter().any(|p| {
            p.object_id == vp_id
                && p.opcode == 1
                && p.args == vec![neg_fixed, neg_fixed, neg_fixed, neg_fixed]
        }));
        assert!(p_uncrop.iter().any(|p| {
            p.object_id == vp_id && p.opcode == 2 && p.args == vec![(-1i32) as u32, (-1i32) as u32]
        }));

        // Shared rollback/unmount helper destroys wp_viewport < wl_subsurface < wl_surface.
        {
            let rb_surf: WlSurface = comp.create_surface(&qh, ());
            let rb_sub = subcomp.get_subsurface(&rb_surf, &parent, &qh, ());
            let rb_vp = viewporter.get_viewport(&rb_surf, &qh, ());
            let rb_surf_id = rb_surf.id().protocol_id();
            let rb_sub_id = rb_sub.id().protocol_id();
            let rb_vp_id = rb_vp.id().protocol_id();
            packets.lock().unwrap().clear();
            let mut rb_vp_opt = Some(rb_vp);
            destroy_subsurface_proxies(&mut rb_vp_opt, &rb_sub, &rb_surf);
            assert!(rb_vp_opt.is_none());
            queue.roundtrip(&mut st).unwrap();
            let p_rb = packets.lock().unwrap().clone();
            let rvp = p_rb
                .iter()
                .position(|p| p.object_id == rb_vp_id && p.opcode == 0)
                .expect("rollback wp_viewport::destroy");
            let rsub = p_rb
                .iter()
                .position(|p| p.object_id == rb_sub_id && p.opcode == 0)
                .expect("rollback wl_subsurface::destroy");
            let rsurf = p_rb
                .iter()
                .position(|p| p.object_id == rb_surf_id && p.opcode == 0)
                .expect("rollback wl_surface::destroy");
            assert!(rvp < rsub && rsub < rsurf);
        }

        // unmount destroys wp_viewport < wl_subsurface < wl_surface.
        packets.lock().unwrap().clear();
        host.unmount(cropped_no_radius.view_id).unwrap();
        queue.roundtrip(&mut st).unwrap();
        let p_del = packets.lock().unwrap().clone();
        let vp_del = p_del
            .iter()
            .position(|p| p.object_id == vp_id && p.opcode == 0)
            .expect("wp_viewport::destroy");
        let sub_del = p_del
            .iter()
            .position(|p| p.object_id == sub_id && p.opcode == 0)
            .expect("wl_subsurface::destroy");
        let surf_del = p_del
            .iter()
            .position(|p| p.object_id == surf_id && p.opcode == 0)
            .expect("wl_surface::destroy");
        assert!(vp_del < sub_del && sub_del < surf_del);

        drop(host);
        drop(parent);
        drop(viewporter);
        drop(subcomp);
        drop(comp);
        drop(queue);
        drop(conn);
        stop.store(true, Ordering::Relaxed);
        server.join().unwrap();
    }
}

#[test]
fn wayland_output_hz_vsync() {
    let win = WindowId(9);
    let mut tracker = WaylandOutputTracker::new();
    tracker.register_output(1, 1);
    tracker.register_output(2, 1);
    tracker.register_window(win, 1);
    // Fallback before any mode event arrives.
    assert_eq!(tracker.effective_refresh_hz(), None);

    // Ignore non-current mode and non-positive refresh.
    assert_eq!(tracker.set_output_mode_refresh_mhz(1, false, 144_000), None);
    assert_eq!(tracker.set_output_mode_refresh_mhz(1, true, 0), None);
    assert_eq!(tracker.set_output_mode_refresh_mhz(1, true, -60_000), None);
    assert_eq!(tracker.effective_refresh_hz(), None);

    // 59.94 Hz rounds to 60 Hz; 120 Hz wins on multi-output.
    assert_eq!(
        tracker.set_output_mode_refresh_mhz(1, true, 59_940),
        Some(60)
    );
    assert_eq!(
        tracker.set_output_mode_refresh_mhz(2, true, 120_000),
        Some(120)
    );
    assert_eq!(tracker.on_surface_enter(win, 1), None);
    assert_eq!(tracker.effective_refresh_hz(), Some(60));
    assert_eq!(tracker.on_surface_enter(win, 2), None);
    assert_eq!(tracker.effective_refresh_hz(), Some(120));
    // Leaving 120 Hz monitor drops back to 60 Hz.
    assert_eq!(tracker.on_surface_leave(win, 2), None);
    assert_eq!(tracker.effective_refresh_hz(), Some(60));
    // Late event after unplug is ignored.
    let _ = tracker.unregister_output(2);
    assert_eq!(tracker.set_output_mode_refresh_mhz(2, true, 240_000), None);
    assert_eq!(tracker.effective_refresh_hz(), Some(60));

    let mut surface = WaylandWindowSurface::new();
    assert_eq!(surface.vsync.interval_ns(), 1_000_000_000 / 60);
    assert_eq!(surface.mark_presented(10_000), 10_000 + 1_000_000_000 / 60);
    surface.vsync.set_refresh_hz(120);
    assert_eq!(surface.vsync.interval_ns(), 1_000_000_000 / 120);
    // Changing Hz preserves last_present_ns instead of firing immediately.
    assert!(!surface.should_present(10_000 + 1_000_000));
    assert!(surface.should_present(10_000 + 1_000_000_000 / 120));

    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    {
        use std::io::{Read, Write};
        use std::os::unix::net::{UnixListener, UnixStream};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;

        let sock_path =
            std::env::temp_dir().join(format!("forma-wl-hz-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let _ = sock.set_read_timeout(Some(Duration::from_millis(50)));
            fn push_str(buf: &mut Vec<u8>, s: &str) {
                let b = s.as_bytes();
                buf.extend_from_slice(&((b.len() + 1) as u32).to_ne_bytes());
                buf.extend_from_slice(b);
                buf.push(0);
                while !buf.len().is_multiple_of(4) {
                    buf.push(0);
                }
            }
            fn send(sock: &mut UnixStream, oid: u32, op: u16, payload: &[u8]) {
                let size = (8 + payload.len()) as u32;
                let mut m = Vec::with_capacity(8 + payload.len());
                m.extend_from_slice(&oid.to_ne_bytes());
                m.extend_from_slice(&((size << 16) | u32::from(op)).to_ne_bytes());
                m.extend_from_slice(payload);
                let _ = sock.write_all(&m);
            }
            let mut reg_id = 0u32;
            let mut hdr = [0u8; 8];
            while !stop_bg.load(Ordering::Relaxed) {
                let mut n = 0;
                let mut dead = false;
                while n < 8 {
                    match sock.read(&mut hdr[n..]) {
                        Ok(0) => {
                            dead = true;
                            break;
                        }
                        Ok(k) => n += k,
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::WouldBlock
                                    | std::io::ErrorKind::TimedOut
                                    | std::io::ErrorKind::Interrupted
                            ) =>
                        {
                            if stop_bg.load(Ordering::Relaxed) {
                                dead = true;
                                break;
                            }
                        }
                        Err(_) => {
                            dead = true;
                            break;
                        }
                    }
                }
                if dead {
                    break;
                }
                let oid = u32::from_ne_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
                let sop = u32::from_ne_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
                let plen = (sop >> 16) as usize - 8;
                let op = (sop & 0xFFFF) as u16;
                let mut payload = vec![0u8; plen];
                if plen > 0 && sock.read_exact(&mut payload).is_err() {
                    break;
                }
                let args: Vec<u32> = payload
                    .chunks_exact(4)
                    .map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]))
                    .collect();
                if oid == 1 && op == 1 {
                    reg_id = args[0];
                    for (name, iface, ver) in [
                        (1u32, "wl_compositor", 4u32),
                        (2, "wl_shm", 1),
                        (3, "xdg_wm_base", 5),
                        (4, "wl_output", 4),
                    ] {
                        let mut p = Vec::new();
                        p.extend_from_slice(&name.to_ne_bytes());
                        push_str(&mut p, iface);
                        p.extend_from_slice(&ver.to_ne_bytes());
                        send(&mut sock, reg_id, 0, &p);
                    }
                } else if oid == reg_id && op == 0 && args[0] == 4 {
                    let out_id = *args.last().unwrap();
                    let mut mode = Vec::with_capacity(16);
                    mode.extend_from_slice(&1u32.to_ne_bytes()); // WL_OUTPUT_MODE_CURRENT
                    mode.extend_from_slice(&1920i32.to_ne_bytes());
                    mode.extend_from_slice(&1080i32.to_ne_bytes());
                    mode.extend_from_slice(&120_000i32.to_ne_bytes()); // 120 Hz in mHz
                    send(&mut sock, out_id, 1, &mode);
                } else if oid == 1 && op == 0 {
                    let cb = args[0];
                    send(&mut sock, cb, 0, &0u32.to_ne_bytes());
                    send(&mut sock, 1, 1, &cb.to_ne_bytes());
                }
            }
        });

        let connected =
            WaylandWindowSurface::connect_display_with(Some(sock_path.to_str().unwrap()), None)
                .unwrap();
        assert_eq!(connected.vsync.interval_ns(), 1_000_000_000 / 120);
        drop(connected);
        stop.store(true, Ordering::Relaxed);
        server.join().unwrap();
        let _ = std::fs::remove_file(&sock_path);
    }
}

#[test]
fn wayland_text_input_delete_and_cursor() {
    let win = WindowId(5);
    let mut ime = WaylandTextInputState::new();
    ime.on_enter(win);

    // Zero-length delete is ignored; non-zero delete is double-buffered until done().
    ime.on_delete_surrounding(0, 0);
    ime.on_delete_surrounding(3, 6);
    assert!(ime.take_delete_surrounding_events().is_empty());

    // Reversed cursor range (9, 3) on "你好世界" normalizes to UTF-16 (1, 3).
    ime.on_preedit(Some("你好世界".to_owned()), 9, 3);
    assert_eq!(ime.preedit_cursor_range(), None);
    let (shell, ime_evs) = ime.on_done(1);
    assert_eq!(shell.len(), 2);
    assert_eq!(
        ime_evs,
        vec![ImeEvent::Begin, ImeEvent::Preedit("你好世界".to_owned())]
    );
    assert_eq!(
        ime.take_delete_surrounding_events(),
        vec![(
            win,
            WaylandDeleteSurrounding {
                before_bytes: 3,
                after_bytes: 6,
            }
        )]
    );
    assert_eq!(ime.preedit_cursor_range(), Some((1, 3)));
    assert_eq!(ime.take_preedit_cursor_updates(), vec![(win, Some((1, 3)))]);

    // UTF-8 boundary clamping never splits multi-byte code points or overflows.
    assert_eq!(clamp_delete_surrounding_utf8("你好", 3, 2, 2), (3, 3));
    assert_eq!(clamp_delete_surrounding_utf8("你好", 3, 3, 3), (0, 6));
    assert_eq!(
        clamp_delete_surrounding_utf8("a😀b", 5, u32::MAX, u32::MAX),
        (0, 6)
    );

    // Commit clears preedit cursor range and forwards None.
    ime.on_commit(Some("你好".to_owned()));
    let _ = ime.on_done(2);
    assert_eq!(ime.preedit_cursor_range(), None);
    assert_eq!(ime.take_preedit_cursor_updates(), vec![(win, None)]);

    // Hidden cursor (-1, -1), mid-codepoint offsets, and UTF-16 surrogate pairs ("😀").
    ime.on_preedit(Some("a😀b".to_owned()), -1, -1);
    let _ = ime.on_done(3);
    assert_eq!(ime.preedit_cursor_range(), None);
    ime.on_preedit(Some("a😀b".to_owned()), 1, 5);
    let _ = ime.on_done(4);
    assert_eq!(ime.preedit_cursor_range(), Some((1, 3)));
    // Mid-emoji byte 3 walks back to byte 1 (UTF-16 unit 1).
    ime.on_preedit(Some("a😀b".to_owned()), 3, 5);
    let _ = ime.on_done(5);
    assert_eq!(ime.preedit_cursor_range(), Some((1, 3)));
    // Mid-CJK offsets on "你好" (bytes 1, 5 -> boundaries 0, 3 -> UTF-16 0, 1).
    ime.on_preedit(Some("你好".to_owned()), 1, 5);
    let _ = ime.on_done(6);
    assert_eq!(ime.preedit_cursor_range(), Some((0, 1)));
    let _ = ime.take_preedit_cursor_updates();

    // Leave while composing clears preedit_cursor_range and emits (win, None).
    let _ = ime.on_leave(win);
    assert_eq!(ime.preedit_cursor_range(), None);
    assert_eq!(ime.take_preedit_cursor_updates(), vec![(win, None)]);

    // Bounded cap (MAX_PENDING_IME_EXT_EVENTS = 256) drops oldest on both state and surface queues.
    let mut del_q = std::collections::VecDeque::new();
    let mut cur_q = std::collections::VecDeque::new();
    let total = MAX_PENDING_IME_EXT_EVENTS as u32 + 20;
    for i in 1..=total {
        push_bounded_ime(
            &mut del_q,
            (
                win,
                WaylandDeleteSurrounding {
                    before_bytes: i,
                    after_bytes: 0,
                },
            ),
        );
        push_bounded_ime(&mut cur_q, (win, Some((i, i))));
    }
    assert_eq!(del_q.len(), MAX_PENDING_IME_EXT_EVENTS);
    assert_eq!(del_q.front().unwrap().1.before_bytes, 21);
    assert_eq!(del_q.back().unwrap().1.before_bytes, total);
    assert_eq!(cur_q.len(), MAX_PENDING_IME_EXT_EVENTS);
    assert_eq!(cur_q.front().unwrap().1, Some((21, 21)));
    assert_eq!(cur_q.back().unwrap().1, Some((total, total)));

    let mut bounded_surface = WaylandWindowSurface::new();
    extend_bounded_ime(&mut bounded_surface.pending_delete_surrounding, del_q);
    extend_bounded_ime(&mut bounded_surface.pending_preedit_cursor_updates, cur_q);
    extend_bounded_ime(
        &mut bounded_surface.pending_delete_surrounding,
        (1..=5u32).map(|i| {
            (
                win,
                WaylandDeleteSurrounding {
                    before_bytes: 1000 + i,
                    after_bytes: 0,
                },
            )
        }),
    );
    let drained_del = bounded_surface.take_delete_surrounding_events();
    assert_eq!(drained_del.len(), MAX_PENDING_IME_EXT_EVENTS);
    assert_eq!(drained_del.first().unwrap().1.before_bytes, 26);
    assert_eq!(drained_del.last().unwrap().1.before_bytes, 1005);
    assert_eq!(
        bounded_surface.take_preedit_cursor_updates().len(),
        MAX_PENDING_IME_EXT_EVENTS
    );

    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    {
        use std::io::{Read, Write};
        use std::os::unix::net::{UnixListener, UnixStream};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;

        let sock_path =
            std::env::temp_dir().join(format!("forma-wl-ime-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let _ = sock.set_read_timeout(Some(Duration::from_millis(50)));
            fn push_str(buf: &mut Vec<u8>, s: &str) {
                let b = s.as_bytes();
                buf.extend_from_slice(&((b.len() + 1) as u32).to_ne_bytes());
                buf.extend_from_slice(b);
                buf.push(0);
                while !buf.len().is_multiple_of(4) {
                    buf.push(0);
                }
            }
            fn send(sock: &mut UnixStream, oid: u32, op: u16, payload: &[u8]) {
                let size = (8 + payload.len()) as u32;
                let mut m = Vec::with_capacity(8 + payload.len());
                m.extend_from_slice(&oid.to_ne_bytes());
                m.extend_from_slice(&((size << 16) | u32::from(op)).to_ne_bytes());
                m.extend_from_slice(payload);
                let _ = sock.write_all(&m);
            }
            let mut reg_id = 0u32;
            let mut comp_id = 0u32;
            let mut wm_id = 0u32;
            let mut ti_mgr_id = 0u32;
            let mut ti_id = 0u32;
            let mut surf_id = 0u32;
            let mut xdg_surf_id = 0u32;
            let mut sent_ime = false;
            let mut hdr = [0u8; 8];
            while !stop_bg.load(Ordering::Relaxed) {
                let mut n = 0;
                let mut dead = false;
                while n < 8 {
                    match sock.read(&mut hdr[n..]) {
                        Ok(0) => {
                            dead = true;
                            break;
                        }
                        Ok(k) => n += k,
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::WouldBlock
                                    | std::io::ErrorKind::TimedOut
                                    | std::io::ErrorKind::Interrupted
                            ) =>
                        {
                            if stop_bg.load(Ordering::Relaxed) {
                                dead = true;
                                break;
                            }
                        }
                        Err(_) => {
                            dead = true;
                            break;
                        }
                    }
                }
                if dead {
                    break;
                }
                let oid = u32::from_ne_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
                let sop = u32::from_ne_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
                let plen = (sop >> 16) as usize - 8;
                let op = (sop & 0xFFFF) as u16;
                let mut payload = vec![0u8; plen];
                if plen > 0 && sock.read_exact(&mut payload).is_err() {
                    break;
                }
                let args: Vec<u32> = payload
                    .chunks_exact(4)
                    .map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]))
                    .collect();
                if oid == 1 && op == 1 {
                    reg_id = args[0];
                    for (name, iface, ver) in [
                        (1u32, "wl_compositor", 4u32),
                        (2, "wl_shm", 1),
                        (3, "xdg_wm_base", 5),
                        (4, "wl_seat", 7),
                        (5, "zwp_text_input_manager_v3", 1),
                    ] {
                        let mut p = Vec::new();
                        p.extend_from_slice(&name.to_ne_bytes());
                        push_str(&mut p, iface);
                        p.extend_from_slice(&ver.to_ne_bytes());
                        send(&mut sock, reg_id, 0, &p);
                    }
                } else if oid == reg_id && op == 0 {
                    let bound = *args.last().unwrap();
                    match args[0] {
                        1 => comp_id = bound,
                        3 => wm_id = bound,
                        5 => ti_mgr_id = bound,
                        _ => {}
                    }
                } else if oid == ti_mgr_id && op == 1 {
                    ti_id = args[0];
                } else if oid == comp_id && op == 0 {
                    surf_id = args[0];
                } else if oid == wm_id && op == 2 {
                    xdg_surf_id = args[0];
                } else if oid == surf_id && op == 6 && !sent_ime {
                    sent_ime = true;
                    send(&mut sock, xdg_surf_id, 0, &10u32.to_ne_bytes());
                    send(&mut sock, ti_id, 0, &surf_id.to_ne_bytes()); // enter
                    let mut del = Vec::with_capacity(8);
                    del.extend_from_slice(&3u32.to_ne_bytes());
                    del.extend_from_slice(&2u32.to_ne_bytes());
                    send(&mut sock, ti_id, 4, &del); // delete_surrounding_text
                    let mut pre = Vec::new();
                    push_str(&mut pre, "你好");
                    pre.extend_from_slice(&3i32.to_ne_bytes());
                    pre.extend_from_slice(&6i32.to_ne_bytes());
                    send(&mut sock, ti_id, 2, &pre); // preedit_string
                    send(&mut sock, ti_id, 5, &1u32.to_ne_bytes()); // done
                } else if oid == 1 && op == 0 {
                    let cb = args[0];
                    send(&mut sock, cb, 0, &0u32.to_ne_bytes());
                    send(&mut sock, 1, 1, &cb.to_ne_bytes());
                }
            }
        });

        let mut surface =
            WaylandWindowSurface::connect_display_with(Some(sock_path.to_str().unwrap()), None)
                .unwrap();
        let win_id = surface
            .open(&WindowSpec::new("ime-test", 320, 240))
            .unwrap();
        let _ = surface.take_ime_events();
        assert_eq!(
            surface.take_delete_surrounding_events(),
            vec![(
                win_id,
                WaylandDeleteSurrounding {
                    before_bytes: 3,
                    after_bytes: 2,
                }
            )]
        );
        assert_eq!(surface.preedit_cursor_range(), Some((1, 2)));
        assert_eq!(
            surface.take_preedit_cursor_updates(),
            vec![(win_id, Some((1, 2)))]
        );
        drop(surface);
        stop.store(true, Ordering::Relaxed);
        server.join().unwrap();
        let _ = std::fs::remove_file(&sock_path);
    }
}
