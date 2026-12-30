#![allow(clippy::unwrap_used, clippy::expect_used)]
//! macOS main-thread AppKit/VoiceOver/GPU/NSPasteboard integration suite (`harness = false`:
//! AppKit requires main-thread execution; all Objective-C selector `unsafe` stays inside
//! `crates/forma-platform/src/macos/ffi.rs`; SPEC-V4-01-R1).

#[cfg(target_os = "macos")]
mod imp {
    use std::sync::Mutex;

    use forma_kernel::{
        AccessKitTreeUpdate, AccessibilityTree, AxStates, CommandItem, CommandTree, FormaError,
        NativeBackdrop, NodeId, OsShellBridge, Rect, Role, WindowChromeSpec,
    };
    use forma_platform::macos::{
        MacShellBridge, MacSurface, attach_layer, ax_probe_voiceover_and_parent_cycle,
        make_metal_layer,
    };
    use forma_runtime::{Surface, WindowId, WindowSpec};
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSAccessibility, NSAccessibilityElement, NSView};
    use objc2_foundation::NSString;

    static CLIPBOARD_LOCK: Mutex<()> = Mutex::new(());

    struct PasteboardRestoreGuard {
        previous: Option<String>,
    }

    impl Drop for PasteboardRestoreGuard {
        fn drop(&mut self) {
            if let Some(ref prev) = self.previous {
                let mut bridge = MacShellBridge::default();
                bridge.set_clipboard_authorized(true);
                let _ = bridge.write_clipboard(prev);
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
        bridge.sync_window_chrome(&WindowChromeSpec {
            title: "Wave25B2 Title".to_owned(),
        });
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
            previous: bridge.read_clipboard(),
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

        println!("macos_main_thread tests: {passed}/{passed} passed");
    }
}

fn main() {
    #[cfg(target_os = "macos")]
    imp::run();
}
