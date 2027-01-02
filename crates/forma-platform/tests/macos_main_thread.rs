#![allow(clippy::unwrap_used, clippy::expect_used)]
//! macOS main-thread AppKit/VoiceOver/GPU/NSPasteboard integration suite (`harness = false`:
//! AppKit requires main-thread execution; all Objective-C selector `unsafe` stays inside
//! `crates/forma-platform/src/macos/ffi.rs`; SPEC-V4-01-R1).

#[cfg(target_os = "macos")]
mod imp {
    use std::sync::Mutex;

    use forma_kernel::{
        AccessKitTreeUpdate, AccessibilityTree, AxStates, ClipboardPayload, CommandItem,
        CommandTree, DragDropEvent, FormaError, HybridSurfaceHost, ImageBuffer, NativeBackdrop,
        NativeViewId, NativeViewSlot, NodeId, OsShellBridge, Rect, Role, WindowChromeSpec,
    };
    use forma_platform::macos::hybrid::{MacHybridSurfaceHost, hybrid_layer_has_background_color};
    use forma_platform::macos::{
        MacShellBridge, MacSurface, attach_layer, ax_probe_voiceover_and_parent_cycle,
        dnd_probe_feed_sequence, dnd_probe_start_drag, make_metal_layer,
        pasteboard_probe_decode_bitmap_rep, pasteboard_probe_roundtrip_unique,
    };
    use forma_runtime::{Surface, WindowId, WindowSpec};
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSAccessibility, NSAccessibilityElement, NSView};
    use objc2_foundation::{NSSize, NSString};

    static CLIPBOARD_LOCK: Mutex<()> = Mutex::new(());

    /// Saves/restores standard `ClipboardPayload` representations (`plain_text`, `html`,
    /// `image_rgba`, `file_uris`). Note: arbitrary third-party custom UTI pasteboard types
    /// or file promises outside `ClipboardPayload` are not captured by this guard.
    struct PasteboardRestoreGuard {
        previous: Option<ClipboardPayload>,
    }

    impl Drop for PasteboardRestoreGuard {
        fn drop(&mut self) {
            if let Some(ref prev) = self.previous {
                let mut bridge = MacShellBridge::default();
                bridge.set_clipboard_authorized(true);
                let _ = bridge.write_clipboard_payload(prev);
            }
        }
    }

    fn node(index: u32) -> NodeId {
        NodeId {
            index,
            generation: 7,
        }
    }

    fn attach_layer_becomes_view_layer(mtm: MainThreadMarker) {
        let layer = make_metal_layer(64.0, 48.0);
        let view = NSView::new(mtm);
        attach_layer(&view, &layer);
        assert!(view.wantsLayer());
        assert!(view.layer().is_some());
    }

    #[cfg(feature = "gpu")]
    fn blit_gpu_dispatch_presents_once_and_stays_cached(mtm: MainThreadMarker) {
        use std::sync::Arc;

        use forma_kernel::PixelBuffer;
        use forma_runtime::{PresentFrame, PresentOutcome, PresentTarget};

        let mut surface = MacSurface::new(mtm);
        let spec = WindowSpec {
            title: String::from("m5d"),
            width: 64,
            height: 64,
            scale_factor: 2.0,
        };
        let id = surface.open(&spec).expect("open gpu window");
        assert!(
            surface.attach_gpu_layer_for_test(id),
            "attach_gpu_layer_for_test must succeed for live window"
        );
        let scale = surface.scale_factor(id).expect("window scale factor");
        let phys_w = ((64.0 * scale).round().max(1.0) as u32).min(u32::from(u16::MAX));
        let phys_h = ((64.0 * scale).round().max(1.0) as u32).min(u32::from(u16::MAX));
        let frame = Arc::new(PixelBuffer {
            width: phys_w,
            height: phys_h,
            rgba: vec![64_u8; (phys_w * phys_h * 4) as usize],
        });

        let first = surface
            .present_frame(
                id,
                PresentFrame::CpuPixels {
                    pixels: Arc::clone(&frame),
                    damage: Vec::new(),
                },
            )
            .expect("first present_frame");
        assert_eq!(first, PresentOutcome::PresentedFull);
        assert!(
            surface
                .window_state(id)
                .expect("window")
                .gpu_backend
                .is_some(),
            "first present_frame must attach GPU backend rather than falling back to CPU"
        );

        let second = surface
            .present_frame(
                id,
                PresentFrame::CpuPixels {
                    pixels: frame,
                    damage: Vec::new(),
                },
            )
            .expect("second present_frame");
        assert_eq!(second, PresentOutcome::PresentedFull);
        assert!(
            surface
                .window_state(id)
                .expect("window")
                .gpu_backend
                .is_some(),
            "GPU backend must remain cached across subsequent present_frame calls"
        );

        surface.close(id).expect("close gpu window");
    }

    fn tab_ax_element_omits_accessibility_value_on_voiceover(mtm: MainThreadMarker) {
        let mut surface = MacSurface::new(mtm);
        let id = surface
            .open(&WindowSpec {
                title: String::from("ax-tab-test"),
                width: 320,
                height: 240,
                scale_factor: 1.0,
            })
            .expect("open window");

        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::Tab, "Overview").unwrap();
        tree.update_states(node(1), AxStates::SELECTED).unwrap();
        let update = tree.take_tree_update().unwrap();
        surface.apply_accesskit(&AccessKitTreeUpdate {
            serialized: forma_runtime::encode_tree_update(&update, &tree),
        });
        assert_eq!(
            surface.ax_role_for_node((1u64 << 32) | 7),
            Some(Role::Tab as u8)
        );

        let container = &surface.window_state(id).unwrap().container;
        let children = container
            .accessibilityChildren()
            .expect("children attached");
        assert_eq!(children.len(), 1);
        let tab_el = children
            .objectAtIndex(0)
            .downcast::<NSAccessibilityElement>()
            .expect("NSAccessibilityElement");
        assert!(tab_el.isAccessibilitySelected());
        assert!(tab_el.accessibilityValue().is_none());
        drop((tab_el, children));
        surface.close(id).unwrap();
    }

    fn apply_accesskit_sets_voiceover_hierarchy_notifications_and_clears_on_close(
        mtm: MainThreadMarker,
    ) {
        let mut surface = MacSurface::new(mtm);
        let id = surface
            .open(&WindowSpec {
                title: String::from("ax-test"),
                width: 320,
                height: 240,
                scale_factor: 1.0,
            })
            .expect("open window");

        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::Button, "Submit").unwrap();
        tree.update_states(node(1), AxStates::DISABLED.union(AxStates::SELECTED))
            .unwrap();
        tree.register(node(2), Role::Checkbox, "Agree").unwrap();
        tree.update_states(node(2), AxStates::CHECKED).unwrap();
        tree.set_focus(Some(node(1))).unwrap();
        let update = tree.take_tree_update().unwrap();
        let bytes = forma_runtime::encode_tree_update(&update, &tree);
        surface.apply_accesskit(&AccessKitTreeUpdate { serialized: bytes });

        assert_eq!(surface.accessibility_elements().len(), 2);
        let n1 = (u64::from(node(1).index) << 32) | u64::from(node(1).generation);
        let n2 = (u64::from(node(2).index) << 32) | u64::from(node(2).generation);
        assert_eq!(surface.accessibility_focus(), Some(n1));

        let container = &surface.window_state(id).unwrap().container;
        let children = container
            .accessibilityChildren()
            .expect("children attached");
        assert_eq!(children.len(), 2);
        let el0 = children
            .objectAtIndex(0)
            .downcast::<NSAccessibilityElement>()
            .expect("NSAccessibilityElement");
        let el1 = children
            .objectAtIndex(1)
            .downcast::<NSAccessibilityElement>()
            .expect("NSAccessibilityElement");
        assert_eq!(
            el0.accessibilityIdentifier().unwrap().to_string(),
            format!("forma-ax-{n1}")
        );
        assert!(!el0.isAccessibilityEnabled());
        assert!(el0.isAccessibilityFocused());
        assert!(el0.isAccessibilitySelected());
        assert!(el0.accessibilityValue().is_none());
        let p0 = el0.accessibilityParent().expect("parent set");
        assert!(core::ptr::eq(
            Retained::as_ptr(&p0).cast::<NSView>(),
            Retained::as_ptr(container)
        ));
        assert_eq!(
            el1.accessibilityIdentifier().unwrap().to_string(),
            format!("forma-ax-{n2}")
        );
        assert!(el1.isAccessibilityEnabled());
        assert!(!el1.isAccessibilityFocused());
        assert!(!el1.isAccessibilitySelected());
        assert_eq!(
            el1.accessibilityValue()
                .expect("checkbox value")
                .downcast::<NSString>()
                .expect("NSString")
                .to_string(),
            "1"
        );
        drop((p0, el0, el1, children));

        // Move focus to node(2) without changing element list.
        tree.set_focus(Some(node(2))).unwrap();
        let focus_update = tree.take_tree_update().unwrap();
        surface.apply_accesskit(&AccessKitTreeUpdate {
            serialized: forma_runtime::encode_tree_update(&focus_update, &tree),
        });
        assert_eq!(surface.accessibility_focus(), Some(n2));

        // Removing focused node clears focus and updates VoiceOver tree cleanly.
        tree.unregister(node(2)).unwrap();
        let remove_update = tree.take_tree_update().unwrap();
        surface.apply_accesskit(&AccessKitTreeUpdate {
            serialized: forma_runtime::encode_tree_update(&remove_update, &tree),
        });
        assert_eq!(surface.accessibility_focus(), None);
        assert_eq!(surface.accessibility_elements().len(), 1);

        // Closing the window clears accessibilityChildren from the container.
        surface.close(id).unwrap();
        assert!(
            surface
                .window_state(id)
                .unwrap()
                .container
                .accessibilityChildren()
                .is_none_or(|c| c.is_empty())
        );
    }

    fn gpu_skipped_present_count_returns_zero_for_unknown_and_cpu_windows(mtm: MainThreadMarker) {
        let mut surface = MacSurface::new(mtm);
        assert_eq!(surface.gpu_skipped_present_count(WindowId(999_999)), 0);

        let id = surface
            .open(&WindowSpec {
                title: String::from("gpu-skip-cpu"),
                width: 64,
                height: 64,
                scale_factor: 1.0,
            })
            .expect("open window");
        assert!(surface.clear_gpu_for_test(id));
        assert_eq!(surface.gpu_skipped_present_count(id), 0);
        surface.close(id).unwrap();
    }

    fn drain_into_applies_chrome_backdrop_menu_signals_and_accesskit(mtm: MainThreadMarker) {
        let mut surface = MacSurface::new(mtm);
        let bridge = MacShellBridge::default();

        // Chrome queued before a window opens stays pending until drain_into finds an open window.
        bridge.sync_window_chrome(&WindowChromeSpec::with_title("Wave25B2 Title"));
        bridge.drain_into(&mut surface);
        assert_eq!(
            bridge.take_environment_signals().len(),
            3,
            "first snapshot emits all three axes"
        );
        assert_eq!(bridge.is_dark_mode(), surface.is_dark_mode());

        let id = surface
            .open(&WindowSpec {
                title: "Initial".to_owned(),
                width: 320,
                height: 240,
                scale_factor: 1.0,
            })
            .expect("open window");
        assert!(bridge.attach_compositor_backdrop(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 120.0,
                height: 80.0,
            },
            8.0,
            NativeBackdrop::Mica,
        ));
        bridge.sync_global_menu_bar(&CommandTree {
            root_label: "App".to_owned(),
            items: vec![CommandItem::leaf("quit", "Quit", true)],
        });
        let mut tree = AccessibilityTree::default();
        tree.register(
            NodeId {
                index: 1,
                generation: 1,
            },
            Role::Button,
            "OK",
        )
        .unwrap();
        let update = tree.take_tree_update().unwrap();
        bridge.push_accesskit_update(&AccessKitTreeUpdate {
            serialized: forma_runtime::encode_tree_update(&update, &tree),
        });

        bridge.drain_into(&mut surface);

        let win = surface.window_state(id).unwrap();
        assert_eq!(win.window.title().to_string(), "Wave25B2 Title");
        assert!(win.effect.is_some());
        assert!(surface.accesskit_live());
        assert_eq!(surface.accessibility_elements().len(), 1);
        assert!(bridge.take_window_chrome().is_none());
        assert!(bridge.take_last_menu().is_none());
        assert!(bridge.take_accesskit_updates().is_empty());
        assert!(
            bridge.take_environment_signals().is_empty(),
            "unchanged snapshot emits no duplicate signals"
        );

        surface.close(id).unwrap();
    }

    fn nspasteboard_roundtrips_utf8_empty_and_preserves_on_oversized() {
        let _lock = CLIPBOARD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut bridge = MacShellBridge::default();
        bridge.set_clipboard_authorized(true);
        let _restore = PasteboardRestoreGuard {
            previous: bridge.read_clipboard_payload(),
        };

        let sample = "中文剪贴板 UTF-8 ✓";
        bridge.write_clipboard(sample).expect("write UTF-8 sample");
        assert_eq!(bridge.read_clipboard().as_deref(), Some(sample));

        let oversized = "x".repeat(forma_kernel::MAX_CLIPBOARD_BYTES + 1);
        assert!(matches!(
            bridge.write_clipboard(&oversized),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(
            bridge.read_clipboard().as_deref(),
            Some(sample),
            "oversized write must leave NSPasteboard unchanged"
        );

        bridge.set_clipboard_authorized(false);
        assert_eq!(bridge.read_clipboard(), None);
        assert!(matches!(
            bridge.write_clipboard("blocked"),
            Err(FormaError::CapabilityDenied { .. })
        ));

        bridge.set_clipboard_authorized(true);
        assert_eq!(bridge.read_clipboard().as_deref(), Some(sample));

        bridge.write_clipboard("").expect("write empty string");
        assert_eq!(bridge.read_clipboard().as_deref(), Some(""));
    }

    fn nsevent_mouse_move_and_down_translate_without_tablet_exception(mtm: MainThreadMarker) {
        use forma_kernel::EventType;
        use forma_runtime::native::NativeEvent;

        let mut surface = MacSurface::new(mtm);
        let id = surface
            .open(&WindowSpec::new("nsevent-test", 200, 120))
            .expect("open window");

        assert!(surface.translate_mouse_event_for_test(false, 24.0, 30.0, 0.0));
        assert!(surface.translate_mouse_event_for_test(true, 24.0, 30.0, 0.5));

        let events = surface.take_native();
        assert_eq!(events.len(), 2);
        assert!(matches!(
            &events[0],
            NativeEvent::Pointer {
                id: ev_id,
                event_type: EventType::PointerMove,
                sample,
                ..
            } if *ev_id == id && sample.pressure == 0.0 && sample.tilt_x == 0.0 && sample.tilt_y == 0.0 && sample.twist == 0.0
        ));
        assert!(matches!(
            &events[1],
            NativeEvent::Pointer {
                id: ev_id,
                event_type: EventType::PointerDown,
                sample,
                ..
            } if *ev_id == id && (sample.pressure - 0.5).abs() < 1e-5 && sample.tilt_x == 0.0 && sample.tilt_y == 0.0 && sample.twist == 0.0
        ));
        surface.close(id).expect("close window");
    }

    fn nspasteboard_payload_text_html_image_uris_roundtrip(mtm: MainThreadMarker) {
        let _lock = CLIPBOARD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let payload = ClipboardPayload {
            plain_text: Some(String::from("macOS rich ✓")),
            html: Some(String::from("<b>macOS</b>")),
            image_rgba: Some(ImageBuffer::new(
                2,
                2,
                vec![
                    255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 10, 20, 30, 255,
                ],
            )),
            file_uris: vec![String::from("file:///tmp/forma%20test.txt")],
        };
        let got = pasteboard_probe_roundtrip_unique(mtm, &payload, Some("https://example.com/x"))
            .expect("unique pasteboard roundtrip")
            .expect("payload present");
        assert_eq!(got.plain_text, payload.plain_text);
        assert_eq!(got.html, payload.html);
        assert_eq!(
            got.image_rgba
                .as_ref()
                .map(|i| (i.width, i.height, &*i.rgba)),
            payload
                .image_rgba
                .as_ref()
                .map(|i| (i.width, i.height, &*i.rgba))
        );
        assert_eq!(got.file_uris, payload.file_uris);

        // Planar NSBitmapImageRep rejected; premultiplied RGBA un-premultiplied cleanly.
        assert!(pasteboard_probe_decode_bitmap_rep(mtm, true).is_none());
        let unpremul = pasteboard_probe_decode_bitmap_rep(mtm, false).expect("non-planar rep");
        assert_eq!(unpremul.rgba[0], 255);
        assert_eq!(unpremul.rgba[3], 128);

        // General pasteboard smoke + auth/off-main-thread/oversized preservation.
        let mut bridge = MacShellBridge::default();
        bridge.set_clipboard_authorized(true);
        let _restore = PasteboardRestoreGuard {
            previous: bridge.read_clipboard_payload(),
        };
        bridge
            .write_clipboard_payload(&payload)
            .expect("write generalPasteboard payload");
        let general_got = bridge
            .read_clipboard_payload()
            .expect("read generalPasteboard payload");
        assert_eq!(general_got.plain_text, payload.plain_text);

        let oversized =
            ClipboardPayload::from_plain_text("x".repeat(forma_kernel::MAX_CLIPBOARD_BYTES + 1));
        assert!(matches!(
            bridge.write_clipboard_payload(&oversized),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(
            bridge.read_clipboard_payload().and_then(|p| p.plain_text),
            payload.plain_text
        );

        let bad_uri = ClipboardPayload {
            file_uris: vec![String::from("https://example.com/not-a-file")],
            ..ClipboardPayload::default()
        };
        assert!(matches!(
            bridge.write_clipboard_payload(&bad_uri),
            Err(FormaError::InvalidOperation { .. })
        ));

        bridge.set_clipboard_authorized(false);
        assert!(bridge.read_clipboard_payload().is_none());
        assert!(matches!(
            bridge.write_clipboard_payload(&payload),
            Err(FormaError::CapabilityDenied { .. })
        ));

        let off_main = std::thread::spawn(move || {
            let mut b = MacShellBridge::default();
            b.set_clipboard_authorized(true);
            b.write_clipboard_payload(&ClipboardPayload::from_plain_text("off-main"))
        })
        .join()
        .expect("join off-main thread");
        assert!(matches!(off_main, Err(FormaError::CapabilityDenied { .. })));
    }

    fn macos_outbound_start_drag_validates_and_initiates_session(mtm: MainThreadMarker) {
        use forma_platform::shell::OsShell;

        let mut surface = MacSurface::new(mtm);
        let id = surface
            .open(&WindowSpec::new("outbound-dnd", 200, 120))
            .expect("open window");
        // Empty payload rejected with InvalidOperation.
        assert!(matches!(
            surface.start_drag(id, &ClipboardPayload::default()),
            Err(forma_kernel::FormaError::InvalidOperation { .. })
        ));
        // Missing active LeftMouseDown NSEvent fails closed with CapabilityDenied.
        let payload = ClipboardPayload::from_plain_text("hello-drag");
        assert!(matches!(
            surface.start_drag(id, &payload),
            Err(forma_kernel::FormaError::CapabilityDenied { .. })
        ));
        // Main-thread AppKit probe verifies real NSDraggingItem/NSDraggingSource session creation.
        let win_state = surface.window_state(id).expect("window state");
        let started = dnd_probe_start_drag(mtm, &win_state.container, &win_state.window, &payload)
            .expect("probe start drag");
        assert!(started);
    }

    fn macos_dragging_destination_event_sequence(mtm: MainThreadMarker) {
        let mut surface = MacSurface::new(mtm);
        let id1 = surface
            .open(&WindowSpec::new("dnd-w1", 200, 120))
            .expect("open window 1");
        let id2 = surface
            .open(&WindowSpec::new("dnd-w2", 200, 120))
            .expect("open window 2");
        let view1 = surface
            .window_state(id1)
            .expect("window 1")
            .container
            .clone();
        let payload = ClipboardPayload {
            plain_text: Some(String::from("dropped")),
            file_uris: vec![String::from("file:///tmp/drop%20me.txt")],
            ..ClipboardPayload::default()
        };
        let dropped = dnd_probe_feed_sequence(mtm, &view1, &payload, 30.0, 20.0, true)
            .expect("feed NSDraggingDestination sequence");
        assert!(dropped);
        let events1 = surface.drain_drag_drop_events(id1);
        assert_eq!(events1.len(), 3);
        assert!(matches!(
            &events1[0],
            DragDropEvent::Enter(items, x, y)
                if items == &payload.file_uris && (*x - 30.0).abs() < 1e-3 && (*y - 100.0).abs() < 1e-3
        ));
        assert!(matches!(&events1[1], DragDropEvent::Over(_, _)));
        assert!(matches!(
            &events1[2],
            DragDropEvent::Drop(p, _, _) if p.file_uris == payload.file_uris && p.plain_text == payload.plain_text
        ));
        assert!(
            surface.drain_drag_drop_events(id2).is_empty(),
            "drag-drop events must be isolated per window"
        );
        // Feed then close without draining: close must clean up pending per-window state.
        let _ = dnd_probe_feed_sequence(mtm, &view1, &payload, 10.0, 10.0, false).unwrap();
        surface.close(id1).expect("close window 1");
        assert!(surface.drain_drag_drop_events(id1).is_empty());
        surface.close(id2).expect("close window 2");
    }

    fn macos_chrome_toggle_drag_suppression_and_capability_honesty(mtm: MainThreadMarker) {
        use forma_platform::shell::{NotificationSpec, OsShell, PermissionKind};
        use forma_runtime::PlatformCapabilities;
        use objc2_app_kit::NSWindowStyleMask;

        let mut surface = MacSurface::new(mtm);
        let caps = surface.capabilities();
        assert!(caps.contains(PlatformCapabilities::WINDOW_CHROME));
        assert!(caps.contains(PlatformCapabilities::NATIVE_POPUP));
        assert!(caps.contains(PlatformCapabilities::FILE_DIALOG));
        assert!(caps.contains(PlatformCapabilities::SYSTEM_TRAY));
        assert!(caps.contains(PlatformCapabilities::GLOBAL_HOTKEY));
        assert!(!caps.contains(PlatformCapabilities::NOTIFICATIONS));
        assert!(!caps.contains(PlatformCapabilities::PERMISSIONS));
        assert!(matches!(
            surface.send_notification(&NotificationSpec {
                title: "Hi".to_owned(),
                body: "Body".to_owned(),
                ..Default::default()
            }),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            surface.query_permission(PermissionKind::Notifications),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            surface.dispatch_deep_link("forma://bad\0nul"),
            Err(FormaError::InvalidOperation { .. })
        ));
        surface
            .dispatch_deep_link("FORMA://main/tab?id=1")
            .expect("valid deep-link URI must enqueue");
        assert_eq!(
            surface.drain_shell_events(),
            vec![forma_platform::shell::ShellEvent::DeepLinkOpened {
                uri: "forma://main/tab?id=1".to_owned(),
            }]
        );

        let id = surface
            .open(&WindowSpec::new("ChromeToggle", 400, 300))
            .expect("open window");
        let frameless = WindowChromeSpec {
            title: "Frameless".to_owned(),
            decorations: false,
            transparent_titlebar: true,
            drag_regions: vec![Rect {
                x: 0.0,
                y: 0.0,
                width: 400.0,
                height: 40.0,
            }],
            resize_border_px: 6.0,
            backdrop: NativeBackdrop::None,
        };
        OsShell::apply_window_chrome(&mut surface, id, &frameless).unwrap();
        {
            let win = surface.window_state(id).unwrap();
            assert!(
                win.window
                    .styleMask()
                    .contains(NSWindowStyleMask::FullSizeContentView)
            );
            assert!(win.window.titlebarAppearsTransparent());
            assert!(!win.window.isMovableByWindowBackground());
        }
        // Toggle back to native decorations: FullSizeContentView and transparent titlebar clear.
        OsShell::apply_window_chrome(&mut surface, id, &WindowChromeSpec::with_title("Restored"))
            .unwrap();
        {
            let win = surface.window_state(id).unwrap();
            assert!(
                !win.window
                    .styleMask()
                    .contains(NSWindowStyleMask::FullSizeContentView)
            );
            assert!(!win.window.titlebarAppearsTransparent());
            assert!(!win.window.isMovableByWindowBackground());
            assert_eq!(win.window.title().to_string(), "Restored");
        }
        // Re-apply frameless + interactive button rect; click on button MUST emit PointerDown,
        // click on bare drag strip MUST be suppressed (no PointerDown).
        OsShell::apply_window_chrome(&mut surface, id, &frameless).unwrap();
        surface
            .set_chrome_interactive_rects(
                id,
                &[Rect {
                    x: 20.0,
                    y: 6.0,
                    width: 80.0,
                    height: 28.0,
                }],
            )
            .unwrap();
        let _ = surface.take_native();
        // Window height is 300, AppKit y_up=280 maps to logical y=20 (inside drag & button).
        assert!(surface.translate_mouse_event_for_test(true, 50.0, 280.0, 1.0));
        let btn_evs = surface.take_native();
        assert_eq!(btn_evs.len(), 1, "button click must not be suppressed");
        assert!(surface.translate_mouse_event_for_test(true, 250.0, 280.0, 1.0));
        let drag_evs = surface.take_native();
        assert!(
            drag_evs.is_empty(),
            "drag-region LeftMouseDown must suppress PointerDown: {drag_evs:?}"
        );
        // Backdrop wired through OsShell::apply_window_chrome (Mica -> Some, None -> None).
        let with_backdrop = WindowChromeSpec {
            backdrop: NativeBackdrop::Mica,
            ..frameless
        };
        OsShell::apply_window_chrome(&mut surface, id, &with_backdrop).unwrap();
        assert!(surface.window_state(id).unwrap().effect.is_some());
        OsShell::apply_window_chrome(
            &mut surface,
            id,
            &WindowChromeSpec::with_title("NoBackdrop"),
        )
        .unwrap();
        assert!(surface.window_state(id).unwrap().effect.is_none());

        // Child NSPanel popup closes automatically when parent window closes.
        let popup = surface
            .open_popup(
                id,
                &forma_platform::shell::NativePopupSpec {
                    kind: forma_platform::shell::NativePopupKind::Popover,
                    anchor: Rect {
                        x: 20.0,
                        y: 30.0,
                        width: 40.0,
                        height: 24.0,
                    },
                    width: 120,
                    height: 80,
                    grab: false,
                },
            )
            .unwrap();
        assert!(surface.is_open(popup.window));
        surface.close(id).unwrap();
        assert!(!surface.is_open(popup.window));
    }

    fn macos_hybrid_mount_y_flip_z_order_clip_and_unmount(mtm: MainThreadMarker) {
        let mut surface = MacSurface::new(mtm);
        let id = surface
            .open(&WindowSpec {
                title: String::from("hybrid-macos-test"),
                width: 400,
                height: 300,
                scale_factor: 1.0,
            })
            .expect("open window");
        let container = surface
            .window_state(id)
            .expect("window state")
            .container
            .clone();
        let base_count = container.subviews().len();

        let mut host = MacHybridSurfaceHost::new(300.0);
        host.attach_parent_view(&container);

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
            clip_radius: 12.0,
            clip_rect: Some(Rect {
                x: 20.0,
                y: 60.0,
                width: 120.0,
                height: 80.0,
            }),
            z_order: 1,
            occluding_rects: Vec::new(),
        };
        host.mount(&slot_a).expect("mount slot_a");

        let subs = container.subviews();
        assert_eq!(subs.len(), base_count + 1);
        let view_a = subs.objectAtIndex(base_count);
        let frame_a = view_a.frame();
        assert_eq!(frame_a.origin.x, 20.0);
        assert_eq!(frame_a.origin.y, 180.0);
        assert_eq!(frame_a.size.width, 120.0);
        assert_eq!(frame_a.size.height, 60.0);

        let layer_a = view_a.layer().expect("slot_a container layer");
        assert!(layer_a.masksToBounds());
        let mask_a = layer_a.mask().expect("slot_a rounded mask layer");
        assert_eq!(mask_a.cornerRadius(), 12.0);
        assert_eq!(mask_a.frame().size.height, 80.0);
        assert!(hybrid_layer_has_background_color(&mask_a));
        drop((mask_a, layer_a, subs));

        // Duplicate mount must fail closed without creating another subview.
        assert!(matches!(
            host.mount(&slot_a),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(container.subviews().len(), base_count + 1);

        let slot_b = NativeViewSlot {
            view_id: NativeViewId {
                index: 2,
                generation: 1,
            },
            rect: Rect {
                x: 50.0,
                y: 50.0,
                width: 100.0,
                height: 100.0,
            },
            clip_radius: 0.0,
            clip_rect: None,
            z_order: 5,
            occluding_rects: Vec::new(),
        };
        host.mount(&slot_b).expect("mount slot_b");

        let subs = container.subviews();
        assert_eq!(subs.len(), base_count + 2);
        let view_a_pos = subs.objectAtIndex(base_count);
        let view_b = subs.objectAtIndex(base_count + 1);
        assert!(core::ptr::eq(
            Retained::as_ptr(&view_a_pos),
            Retained::as_ptr(&view_a)
        ));
        assert_eq!(view_a_pos.layer().unwrap().zPosition(), 1.0);
        assert_eq!(view_b.layer().unwrap().zPosition(), 5.0);
        assert!(view_b.layer().unwrap().mask().is_none());
        drop((view_a_pos, subs));

        // Swap Z-order in place without duplicating subviews.
        slot_a.z_order = 20;
        host.sync_geometry(&slot_a).expect("sync slot_a z_order");
        let subs = container.subviews();
        assert_eq!(subs.len(), base_count + 2);
        let bottom = subs.objectAtIndex(base_count);
        let top = subs.objectAtIndex(base_count + 1);
        assert!(core::ptr::eq(
            Retained::as_ptr(&bottom),
            Retained::as_ptr(&view_b)
        ));
        assert!(core::ptr::eq(
            Retained::as_ptr(&top),
            Retained::as_ptr(&view_a)
        ));
        assert_eq!(bottom.layer().unwrap().zPosition(), 5.0);
        assert_eq!(top.layer().unwrap().zPosition(), 20.0);
        drop((bottom, top, subs));

        // Resize window without calling set_container_height: sync tracks live parent bounds.
        surface
            .window_state(id)
            .expect("window state")
            .window
            .setContentSize(NSSize::new(400.0, 400.0));
        host.sync_geometry(&slot_b).expect("sync slot_b resized");
        assert_eq!(view_b.frame().origin.y, 250.0);

        // Unmount both and reject stale/unknown IDs.
        host.unmount(slot_a.view_id).expect("unmount slot_a");
        host.unmount(slot_b.view_id).expect("unmount slot_b");
        assert_eq!(container.subviews().len(), base_count);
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
        drop((view_a, view_b, container));
        surface.close(id).expect("close window");

        // Released parent NSView must fail closed on both mount and sync_geometry.
        let mut detached_host = MacHybridSurfaceHost::new(300.0);
        let mut sync_detached_host = MacHybridSurfaceHost::new(300.0);
        {
            let temp_parent = NSView::new(mtm);
            detached_host.attach_parent_view(&temp_parent);
            sync_detached_host.attach_parent_view(&temp_parent);
            sync_detached_host
                .mount(&slot_b)
                .expect("mount on temp parent");
        }
        assert!(matches!(
            detached_host.mount(&slot_b),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            sync_detached_host.sync_geometry(&slot_b),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }

    fn surface_poll_drives_vsync_driver_mut_and_gpu_config(mtm: MainThreadMarker) {
        let mut surface = MacSurface::new(mtm);
        let id = surface
            .open(&WindowSpec::new("vsync-gpu-config", 120, 80))
            .expect("open hidden window");
        let _ = surface.poll();
        let first = surface.last_vsync_ns();
        let _ = surface.poll();
        let second = surface.last_vsync_ns();
        if let (Some(a), Some(b)) = (first, second) {
            assert!(b >= a, "vsync timestamps must be monotonic: {a} -> {b}");
        }
        #[cfg(feature = "gpu")]
        {
            // Exercises guarded `window.screen()` + `objc2` 0.6 selector encodings live.
            let cfg = surface.window_gpu_config_for_test(id);
            assert!(cfg.is_some());
        }
        surface.close(id).expect("close window");
    }

    fn mac_surface_send_notification_returns_capability_denied_when_unbundled(
        mtm: MainThreadMarker,
    ) {
        use forma_platform::{NotificationSpec, OsShell, PermissionKind};
        use forma_runtime::PlatformCapabilities;

        let mut surface = MacSurface::new(mtm);
        assert!(
            !surface
                .capabilities()
                .contains(PlatformCapabilities::NOTIFICATIONS),
            "unbundled test binary must not advertise NOTIFICATIONS"
        );
        let spec = NotificationSpec {
            id: "test-1".to_owned(),
            title: "Hello".to_owned(),
            body: "Body".to_owned(),
            subtitle: None,
            silent: false,
        };
        let err = surface
            .send_notification(&spec)
            .expect_err("unbundled send_notification must return CapabilityDenied, not abort");
        assert!(matches!(err, FormaError::CapabilityDenied { .. }));
        for kind in [
            PermissionKind::Notifications,
            PermissionKind::Microphone,
            PermissionKind::Camera,
            PermissionKind::Location,
            PermissionKind::FileAccess,
        ] {
            let query_err = surface
                .query_permission(kind)
                .expect_err("query_permission must return CapabilityDenied");
            assert!(
                matches!(query_err, FormaError::CapabilityDenied { .. }),
                "query_permission({kind:?}) returned {query_err:?}"
            );
            let req_err = surface
                .request_permission(kind)
                .expect_err("request_permission must return CapabilityDenied");
            assert!(
                matches!(req_err, FormaError::CapabilityDenied { .. }),
                "request_permission({kind:?}) returned {req_err:?}"
            );
        }
    }

    fn mac_surface_registers_and_unregisters_global_hotkey_or_surfaces_osstatus(
        mtm: MainThreadMarker,
    ) {
        use forma_platform::{GlobalHotkeySpec, OsShell};
        use forma_runtime::PlatformCapabilities;

        let mut surface = MacSurface::new(mtm);
        assert!(
            surface
                .capabilities()
                .contains(PlatformCapabilities::GLOBAL_HOTKEY),
            "macOS must advertise GLOBAL_HOTKEY"
        );
        let spec = GlobalHotkeySpec {
            shortcut: "Ctrl+Alt+F12".to_owned(),
        };
        match surface.register_global_hotkey(&spec) {
            Ok(handle) => {
                assert!(surface.take_hotkey_triggers().is_empty());
                surface
                    .unregister_global_hotkey(handle)
                    .expect("unregister hotkey cleanly");
            }
            Err(FormaError::InvalidOperation { reason }) => {
                assert!(
                    reason.contains("OSStatus"),
                    "unexpected hotkey error: {reason}"
                );
            }
            Err(other) => panic!("unexpected hotkey error variant: {other:?}"),
        }
    }

    fn macos_status_item_icon_menu_click(mtm: MainThreadMarker) {
        use forma_platform::shell::{OsShell, ShellEvent as OsShellEvent, TrayMenuItem, TraySpec};
        use objc2_app_kit::NSEventModifierFlags;

        // Valid 1x1 RGBA PNG.
        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];

        // Pure helper truth table for right-click / control-click menu popup routing.
        assert!(!MacSurface::should_popup_tray_menu_for_test(false, false));
        assert!(MacSurface::should_popup_tray_menu_for_test(true, false));
        assert!(MacSurface::should_popup_tray_menu_for_test(false, true));
        assert!(MacSurface::should_popup_tray_menu_for_test(true, true));

        let mut surface = MacSurface::new(mtm);
        let spec = TraySpec {
            tooltip: "Forma Tray".to_owned(),
            title: Some("F".to_owned()),
            icon: Some(PNG_1X1.to_vec()),
            menu: vec![
                TrayMenuItem {
                    id: 10,
                    label: "Open".to_owned(),
                    enabled: true,
                    separator: false,
                    shortcut: Some("Cmd+O".to_owned()),
                },
                TrayMenuItem {
                    id: 0,
                    label: String::new(),
                    enabled: false,
                    separator: true,
                    shortcut: None,
                },
                TrayMenuItem {
                    id: 20,
                    label: "Quit".to_owned(),
                    enabled: true,
                    separator: false,
                    shortcut: Some("Cmd+Q".to_owned()),
                },
                TrayMenuItem {
                    id: 30,
                    label: "Disabled".to_owned(),
                    enabled: false,
                    separator: false,
                    shortcut: None,
                },
            ],
        };
        let handle = surface.create_tray(&spec).expect("create tray");
        let tray_id = handle.id();
        let state = surface
            .tray_item_state_for_test(tray_id)
            .expect("tray snapshot");
        assert!(
            state.has_valid_image,
            "valid PNG icon must populate NSImage"
        );
        assert!(
            state.item_menu_is_none,
            "NSStatusItem.menu must remain None so real left-clicks invoke button action"
        );
        assert_eq!(state.menu_item_count, spec.menu.len());
        assert_eq!(state.menu_entries[0].label, "Open");
        assert!(state.menu_entries[0].enabled);
        assert!(!state.menu_entries[0].is_separator);
        assert_eq!(state.menu_entries[0].key_equivalent, "o");
        assert_eq!(
            state.menu_entries[0].key_equivalent_modifier_mask,
            NSEventModifierFlags::Command.bits()
        );
        assert!(state.menu_entries[1].is_separator);
        assert_eq!(state.menu_entries[2].label, "Quit");
        assert_eq!(state.menu_entries[2].key_equivalent, "q");
        assert_eq!(
            state.menu_entries[2].key_equivalent_modifier_mask,
            NSEventModifierFlags::Command.bits()
        );
        assert_eq!(state.menu_entries[3].label, "Disabled");
        assert!(!state.menu_entries[3].enabled);
        assert!(state.has_button_action, "status button target/action wired");

        assert!(surface.trigger_tray_action_for_test(tray_id));
        assert!(surface.trigger_tray_menu_item_for_test(tray_id, 0));
        // Separator click (index 1) and disabled item click (index 3) must emit no event.
        assert!(surface.trigger_tray_menu_item_for_test(tray_id, 1));
        assert!(surface.trigger_tray_menu_item_for_test(tray_id, 2));
        assert!(surface.trigger_tray_menu_item_for_test(tray_id, 3));
        let events = surface.drain_shell_events();
        assert_eq!(
            events,
            vec![
                OsShellEvent::TrayActivated { tray_id },
                OsShellEvent::MenuItemTriggered {
                    tray_id,
                    item_id: 10,
                },
                OsShellEvent::MenuItemTriggered {
                    tray_id,
                    item_id: 20,
                },
            ]
        );
        surface.remove_tray(handle).expect("remove tray");

        // Per-surface event and menu-table isolation when two MacSurface instances share tray_id.
        let mut surface_a = MacSurface::new(mtm);
        let mut surface_b = MacSurface::new(mtm);
        let title_only = TraySpec {
            tooltip: "Title Only".to_owned(),
            title: Some("T".to_owned()),
            icon: None,
            menu: Vec::new(),
        };
        let menu_spec_a = TraySpec {
            tooltip: "Surface A".to_owned(),
            title: Some("A".to_owned()),
            icon: None,
            menu: vec![TrayMenuItem {
                id: 11,
                label: "Action A".to_owned(),
                enabled: true,
                separator: false,
                shortcut: None,
            }],
        };
        let menu_spec_b = TraySpec {
            tooltip: "Surface B".to_owned(),
            title: Some("B".to_owned()),
            icon: None,
            menu: vec![TrayMenuItem {
                id: 22,
                label: "Action B".to_owned(),
                enabled: true,
                separator: false,
                shortcut: None,
            }],
        };
        let handle_a = surface_a.create_tray(&menu_spec_a).expect("create tray a");
        let handle_b = surface_b.create_tray(&menu_spec_b).expect("create tray b");
        assert_eq!(handle_a.id(), handle_b.id());
        let title_handle = surface.create_tray(&title_only).expect("create title tray");
        let title_state = surface
            .tray_item_state_for_test(title_handle.id())
            .expect("title-only snapshot");
        assert!(!title_state.has_valid_image);
        assert_eq!(title_state.title, "T");
        surface
            .remove_tray(title_handle)
            .expect("remove title tray");
        assert!(surface_a.trigger_tray_action_for_test(handle_a.id()));
        assert!(surface_b.trigger_tray_action_for_test(handle_b.id()));
        assert_eq!(
            surface_a.drain_shell_events(),
            vec![OsShellEvent::TrayActivated {
                tray_id: handle_a.id()
            }]
        );
        assert_eq!(
            surface_b.drain_shell_events(),
            vec![OsShellEvent::TrayActivated {
                tray_id: handle_b.id()
            }]
        );
        // Removing surface_b's tray (same tray_id) must NOT wipe surface_a's menu entry,
        // and queued events for a dropped surface must never leak to another surface.
        assert!(surface_b.trigger_tray_action_for_test(handle_b.id()));
        surface_b.remove_tray(handle_b).expect("remove tray b");
        drop(surface_b);
        assert!(surface_a.trigger_tray_menu_item_for_test(handle_a.id(), 0));
        assert_eq!(
            surface_a.drain_shell_events(),
            vec![OsShellEvent::MenuItemTriggered {
                tray_id: handle_a.id(),
                item_id: 11,
            }]
        );
        assert!(surface.drain_shell_events().is_empty());
        surface_a.remove_tray(handle_a).expect("remove tray a");
        drop(surface_a);

        // Corrupt bytes must never panic and must safely fall back to title/no image.
        let corrupt = TraySpec {
            tooltip: "Corrupt Tray".to_owned(),
            title: Some("Fallback".to_owned()),
            icon: Some(b"not-a-valid-image".to_vec()),
            menu: Vec::new(),
        };
        let bad_handle = surface
            .create_tray(&corrupt)
            .expect("corrupt icon must not error or panic");
        let bad_state = surface
            .tray_item_state_for_test(bad_handle.id())
            .expect("corrupt tray snapshot");
        assert!(!bad_state.has_valid_image);
        assert_eq!(bad_state.title, "Fallback");
        assert_eq!(bad_state.menu_item_count, 0);
        surface
            .remove_tray(bad_handle)
            .expect("remove corrupt tray");
    }

    fn macos_frameless_hides_traffic_lights(mtm: MainThreadMarker) {
        use forma_platform::shell::OsShell;
        use objc2_app_kit::NSWindowButton;

        let mut surface = MacSurface::new(mtm);
        let id = surface
            .open(&WindowSpec::new("TrafficLights", 320, 240))
            .expect("open window");
        let buttons = [
            NSWindowButton::CloseButton,
            NSWindowButton::MiniaturizeButton,
            NSWindowButton::ZoomButton,
        ];

        let frameless = WindowChromeSpec {
            title: "Frameless".to_owned(),
            decorations: false,
            transparent_titlebar: true,
            drag_regions: Vec::new(),
            resize_border_px: 4.0,
            backdrop: NativeBackdrop::None,
        };
        OsShell::apply_window_chrome(&mut surface, id, &frameless).unwrap();
        {
            let win = surface.window_state(id).unwrap();
            for kind in buttons {
                let btn = win
                    .window
                    .standardWindowButton(kind)
                    .expect("standard button exists");
                assert!(
                    btn.isHidden(),
                    "standardWindowButton {kind:?} must be hidden when !decorations"
                );
            }
        }

        let decorated = WindowChromeSpec::with_title("Decorated");
        OsShell::apply_window_chrome(&mut surface, id, &decorated).unwrap();
        {
            let win = surface.window_state(id).unwrap();
            for kind in buttons {
                let btn = win
                    .window
                    .standardWindowButton(kind)
                    .expect("standard button exists");
                assert!(
                    !btn.isHidden(),
                    "standardWindowButton {kind:?} must be visible when decorations restored"
                );
            }
        }

        surface.close(id).unwrap();
    }

    fn macos_ax_relations(mtm: MainThreadMarker) {
        use forma_kernel::{AxAgentAction, AxRelation, RiskTier};

        let mut surface = MacSurface::new(mtm);
        let id = surface
            .open(&WindowSpec::new("ax-relations", 320, 240))
            .expect("open window");

        let pack = |n: NodeId| (u64::from(n.index) << 32) | u64::from(n.generation);
        let input = node(1);
        let lbl = node(2);
        let desc = node(3);
        let err = node(4);
        let panel = node(5);
        let mut tree = AccessibilityTree::default();
        tree.register(input, Role::TextInput, "Email").unwrap();
        tree.register(lbl, Role::Text, "Email Label").unwrap();
        tree.register(desc, Role::Text, "Hint").unwrap();
        tree.register(err, Role::Text, "Invalid email").unwrap();
        tree.register(panel, Role::TabPanel, "Preview").unwrap();
        tree.set_relation(input, AxRelation::LabelledBy, Some(lbl))
            .unwrap();
        tree.set_relation(input, AxRelation::DescribedBy, Some(desc))
            .unwrap();
        tree.set_relation(input, AxRelation::ErrorMessage, Some(err))
            .unwrap();
        tree.set_relation(input, AxRelation::Controls, Some(panel))
            .unwrap();
        tree.set_agent_actions(
            input,
            vec![
                AxAgentAction {
                    name: String::from("validate"),
                    description: String::from("Validate email format"),
                    risk: RiskTier::ReadOnly,
                },
                AxAgentAction {
                    name: String::from("clear"),
                    description: String::from("Clear field"),
                    risk: RiskTier::ReversibleMutation,
                },
            ],
        );
        let update = tree.take_tree_update().unwrap();
        surface.apply_accesskit(&AccessKitTreeUpdate {
            serialized: forma_runtime::encode_tree_update(&update, &tree),
        });

        let snap = surface.query_ns_accessibility_tree(id).unwrap();
        let input_id = format!("forma-ax-{}", pack(input));
        let input_snap = snap
            .iter()
            .find(|n| n.identifier == input_id)
            .expect("input AX element present");
        assert_eq!(
            input_snap.title_ui_element.as_deref(),
            Some(format!("forma-ax-{}", pack(lbl)).as_str())
        );
        assert!(
            input_snap
                .linked_ui_elements
                .contains(&format!("forma-ax-{}", pack(desc)))
        );
        assert!(
            input_snap
                .linked_ui_elements
                .contains(&format!("forma-ax-{}", pack(err)))
        );
        assert!(
            input_snap
                .linked_ui_elements
                .contains(&format!("forma-ax-{}", pack(panel)))
        );
        assert_eq!(
            input_snap.custom_actions,
            vec!["clear".to_owned(), "validate".to_owned()]
        );

        // Execute live NSAccessibilityCustomAction target/selector dispatch.
        surface
            .perform_ns_accessibility_custom_action(id, &input_id, "validate")
            .expect("perform custom action");
        assert_eq!(
            surface.take_custom_ax_actions(),
            vec![(input, String::from("validate"))]
        );
        assert!(surface.take_custom_ax_actions().is_empty());

        surface.close(id).unwrap();
    }

    pub fn run() {
        let mtm = MainThreadMarker::new().expect("must run on main thread");
        let mut passed = 0usize;

        attach_layer_becomes_view_layer(mtm);
        passed += 1;

        #[cfg(feature = "gpu")]
        {
            blit_gpu_dispatch_presents_once_and_stays_cached(mtm);
            passed += 1;
        }

        tab_ax_element_omits_accessibility_value_on_voiceover(mtm);
        passed += 1;

        apply_accesskit_sets_voiceover_hierarchy_notifications_and_clears_on_close(mtm);
        passed += 1;

        gpu_skipped_present_count_returns_zero_for_unknown_and_cpu_windows(mtm);
        passed += 1;

        ax_probe_voiceover_and_parent_cycle(mtm).expect("ax_probe_voiceover_and_parent_cycle");
        passed += 1;

        drain_into_applies_chrome_backdrop_menu_signals_and_accesskit(mtm);
        passed += 1;

        nspasteboard_roundtrips_utf8_empty_and_preserves_on_oversized();
        passed += 1;

        nsevent_mouse_move_and_down_translate_without_tablet_exception(mtm);
        passed += 1;

        nspasteboard_payload_text_html_image_uris_roundtrip(mtm);
        passed += 1;

        macos_dragging_destination_event_sequence(mtm);
        passed += 1;

        macos_chrome_toggle_drag_suppression_and_capability_honesty(mtm);
        passed += 1;

        macos_hybrid_mount_y_flip_z_order_clip_and_unmount(mtm);
        passed += 1;

        surface_poll_drives_vsync_driver_mut_and_gpu_config(mtm);
        passed += 1;

        mac_surface_send_notification_returns_capability_denied_when_unbundled(mtm);
        passed += 1;

        mac_surface_registers_and_unregisters_global_hotkey_or_surfaces_osstatus(mtm);
        passed += 1;

        macos_outbound_start_drag_validates_and_initiates_session(mtm);
        passed += 1;

        macos_status_item_icon_menu_click(mtm);
        passed += 1;

        macos_frameless_hides_traffic_lights(mtm);
        passed += 1;

        macos_ax_relations(mtm);
        passed += 1;

        println!("macos_main_thread tests: {passed}/{passed} passed");
    }
}

fn main() {
    #[cfg(target_os = "macos")]
    imp::run();
}
