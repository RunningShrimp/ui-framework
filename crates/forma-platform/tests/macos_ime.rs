#![allow(clippy::unwrap_used, clippy::expect_used)]
//! macOS `NSTextInputClient` main-thread CJK IME integration test (`harness = false`:
//! AppKit requires main-thread execution; all Objective-C selector `unsafe` stays inside
//! `crates/forma-platform/src/macos/ffi.rs`).

#[cfg(target_os = "macos")]
mod imp {
    use forma_platform::macos::{
        MacSurface, ime_probe_attributed_substring, ime_probe_character_index_for_point,
        ime_probe_conforms_to_client, ime_probe_do_command_by_selector, ime_probe_first_rect,
        ime_probe_has_marked_text, ime_probe_insert_text, ime_probe_insert_text_with_range,
        ime_probe_marked_range, ime_probe_selected_range, ime_probe_set_marked_text,
        ime_probe_set_marked_text_with_range, ime_probe_unmark_text, ime_probe_valid_attributes,
    };
    use forma_runtime::native::NativeKey;
    use forma_runtime::{
        ImeCursorRect, ImeEvent, ImeHitTestSnapshot, PlatformCapabilities, ShellEvent, Surface,
        WindowSpec,
    };
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSResponder, NSView};
    use objc2_foundation::NSNotFound;

    fn open_window(surface: &mut MacSurface, title: &str) -> forma_runtime::WindowId {
        surface
            .open(&WindowSpec {
                title: String::from(title),
                width: 320,
                height: 240,
                scale_factor: 1.0,
            })
            .expect("open window")
    }

    fn ime_nstextinputclient_roundtrip() {
        let mtm = MainThreadMarker::new().expect("must run on main thread");
        let mut surface = MacSurface::new(mtm);
        assert!(surface.capabilities().contains(PlatformCapabilities::IME));

        let id = open_window(&mut surface, "mac-ime");
        let _ = surface.poll();
        let _ = surface.take_ime_events();

        // Check first responder, class name, protocol conformance, and NSImageView behavior.
        let (container, window, image_view) = {
            let w = surface.window_state(id).expect("window state");
            (w.container.clone(), w.window.clone(), w.view.clone())
        };
        let cls_name = container.class().name().to_str().expect("utf8 class name");
        assert_eq!(cls_name, "FormaContentView");
        assert!(
            ime_probe_conforms_to_client(&container),
            "FormaContentView must conform to NSTextInputClient"
        );

        let responder: Retained<NSResponder> =
            window.firstResponder().expect("window first responder");
        assert!(
            core::ptr::eq(
                Retained::as_ptr(&responder).cast::<NSView>(),
                Retained::as_ptr(&container)
            ),
            "FormaContentView must be the initial firstResponder"
        );
        assert!(
            !image_view.acceptsFirstResponder(),
            "NSImageView subview should not intercept firstResponder"
        );
        assert!(
            !ime_probe_conforms_to_client(&image_view),
            "NSImageView subview must not conform to NSTextInputClient"
        );

        // 1. CJK composition "你好" via NSString.
        ime_probe_set_marked_text(&container, "你好", 1, false);
        assert!(ime_probe_has_marked_text(&container));
        assert_eq!(ime_probe_marked_range(&container), (0, 2));
        assert_eq!(ime_probe_selected_range(&container), (1, 0));

        let shell_events = surface.poll();
        assert!(shell_events.contains(&ShellEvent::CompositionBegan { id }));
        assert!(shell_events.contains(&ShellEvent::CompositionUpdated {
            id,
            text: String::from("你好"),
        }));
        let ime_events = surface.take_ime_events();
        assert!(ime_events.contains(&ImeEvent::Begin));
        assert!(ime_events.contains(&ImeEvent::Preedit(String::from("你好"))));

        // 2. Emoji surrogate pair "😀" reports UTF-16 length 2.
        ime_probe_set_marked_text(&container, "😀", 2, false);
        assert!(ime_probe_has_marked_text(&container));
        assert_eq!(ime_probe_marked_range(&container), (0, 2));
        assert_eq!(ime_probe_selected_range(&container).0, 2);

        // 3. Caret rect Y-flip relative to window screen bounds.
        surface.update_ime_caret_rect(ImeCursorRect {
            x: 40.0,
            y: 60.0,
            width: 2.0,
            height: 20.0,
        });
        let content_screen = window.convertRectToScreen(container.bounds());
        let ([cx, cy, cw, ch], actual) = ime_probe_first_rect(&container, 0, 2);
        assert!(cx.is_finite());
        assert!(cy.is_finite());
        assert!(cw.is_finite());
        assert!(ch.is_finite());
        let expected_x = content_screen.origin.x + 40.0;
        let expected_y = content_screen.origin.y + (content_screen.size.height - 60.0 - 20.0);
        assert!((cx - expected_x).abs() < 0.5);
        assert!((cy - expected_y).abs() < 0.5);
        assert!((cw - 2.0).abs() < 0.5);
        assert!((ch - 20.0).abs() < 0.5);
        assert_eq!(actual, (0, 2));

        // 4. Commit composition via NSAttributedString.
        ime_probe_insert_text(&container, "你好世界", true);
        assert!(!ime_probe_has_marked_text(&container));
        assert_eq!(ime_probe_marked_range(&container).0, NSNotFound as usize);

        let shell_events = surface.poll();
        assert!(shell_events.contains(&ShellEvent::CompositionEnded {
            id,
            text: String::from("你好世界"),
        }));
        let ime_events = surface.take_ime_events();
        assert!(ime_events.contains(&ImeEvent::Commit(String::from("你好世界"))));

        // 5. Second composition cancelled via unmarkText.
        ime_probe_set_marked_text(&container, "拼", 1, false);
        assert!(ime_probe_has_marked_text(&container));
        ime_probe_unmark_text(&container);
        assert!(!ime_probe_has_marked_text(&container));

        let shell_events = surface.poll();
        assert!(shell_events.contains(&ShellEvent::CompositionCancelled { id }));
        let ime_events = surface.take_ime_events();
        assert!(ime_events.contains(&ImeEvent::Cancel));

        // 6. Plain non-composing insertText emits TextInput.
        ime_probe_insert_text(&container, "a", false);
        let shell_events = surface.poll();
        assert!(shell_events.contains(&ShellEvent::TextInput {
            id,
            text: String::from("a"),
        }));
        let ime_events = surface.take_ime_events();
        assert!(
            !ime_events
                .iter()
                .any(|ev| matches!(ev, ImeEvent::Commit(_)))
        );

        // 7. Clean close.
        surface.close(id).expect("close window");
    }

    fn multi_window_ids_and_caret_rect_are_isolated() {
        let mtm = MainThreadMarker::new().expect("must run on main thread");
        let mut surface_a = MacSurface::new(mtm);
        let mut surface_b = MacSurface::new(mtm);

        let id_a = open_window(&mut surface_a, "mac-ime-a");
        let id_b = open_window(&mut surface_b, "mac-ime-b");
        assert_ne!(
            id_a, id_b,
            "two MacSurface instances must allocate distinct WindowIds"
        );

        let (container_a, window_a) = {
            let w = surface_a.window_state(id_a).expect("window a state");
            (w.container.clone(), w.window.clone())
        };
        let (container_b, window_b) = {
            let w = surface_b.window_state(id_b).expect("window b state");
            (w.container.clone(), w.window.clone())
        };

        surface_a.update_ime_caret_rect(ImeCursorRect {
            x: 48.0,
            y: 72.0,
            width: 3.0,
            height: 22.0,
        });

        let screen_a = window_a.convertRectToScreen(container_a.bounds());
        let ([ax, ay, aw, ah], _) = ime_probe_first_rect(&container_a, 0, 0);
        let expected_ax = screen_a.origin.x + 48.0;
        let expected_ay = screen_a.origin.y + (screen_a.size.height - 72.0 - 22.0);
        assert!((ax - expected_ax).abs() < 0.5);
        assert!((ay - expected_ay).abs() < 0.5);
        assert!((aw - 3.0).abs() < 0.5);
        assert!((ah - 22.0).abs() < 0.5);

        // Window A's caret rect must not bleed into Window B via MAC_IME_DEFAULT_RECT.
        let screen_b = window_b.convertRectToScreen(container_b.bounds());
        let ([bx, by, bw, bh], _) = ime_probe_first_rect(&container_b, 0, 0);
        assert!((bx - screen_b.origin.x).abs() < 0.5);
        assert!((by - (screen_b.origin.y + screen_b.size.height)).abs() < 0.5);
        assert!((bw - 0.0).abs() < 0.5);
        assert!((bh - 0.0).abs() < 0.5);

        surface_a.close(id_a).expect("close window a");
        surface_b.close(id_b).expect("close window b");

        // After all windows close, no stale caret rect remains.
        let ([_, _, closed_w, closed_h], _) = ime_probe_first_rect(&container_a, 0, 0);
        assert!((closed_w - 0.0).abs() < 0.5);
        assert!((closed_h - 0.0).abs() < 0.5);
    }

    fn pre_open_fallback_caret_rect_survives_first_window_close() {
        let mtm = MainThreadMarker::new().expect("must run on main thread");
        let mut surface = MacSurface::new(mtm);

        let fallback = ImeCursorRect {
            x: 16.0,
            y: 28.0,
            width: 4.0,
            height: 18.0,
        };
        // Set before opening any window so `surface.active` is `None` and MAC_IME_DEFAULT_RECT is used.
        surface.update_ime_caret_rect(fallback);

        let id_a = open_window(&mut surface, "mac-ime-fallback-a");
        let id_b = open_window(&mut surface, "mac-ime-fallback-b");
        let (container_a, window_a) = {
            let w = surface.window_state(id_a).expect("window a state");
            (w.container.clone(), w.window.clone())
        };
        let (container_b, window_b) = {
            let w = surface.window_state(id_b).expect("window b state");
            (w.container.clone(), w.window.clone())
        };

        let assert_rect =
            |container: &NSView, window: &objc2_app_kit::NSWindow, expected: ImeCursorRect| {
                let screen = window.convertRectToScreen(container.bounds());
                let ([cx, cy, cw, ch], _) = ime_probe_first_rect(container, 0, 0);
                let expected_x = screen.origin.x + f64::from(expected.x);
                let expected_y = screen.origin.y
                    + (screen.size.height - f64::from(expected.y) - f64::from(expected.height));
                assert!((cx - expected_x).abs() < 0.5);
                assert!((cy - expected_y).abs() < 0.5);
                assert!((cw - f64::from(expected.width)).abs() < 0.5);
                assert!((ch - f64::from(expected.height)).abs() < 0.5);
            };

        // Both windows inherit the pre-open fallback rect without any per-window IME state.
        assert_rect(&container_a, &window_a, fallback);
        assert_rect(&container_b, &window_b, fallback);

        // Closing Window A while Window B stays open must preserve the fallback rect.
        surface.close(id_a).expect("close window a");
        assert_rect(&container_b, &window_b, fallback);

        // Closing Window B (the last open window) clears the fallback rect.
        surface.close(id_b).expect("close window b");
        let ([_, _, closed_w, closed_h], _) = ime_probe_first_rect(&container_b, 0, 0);
        assert!((closed_w - 0.0).abs() < 0.5);
        assert!((closed_h - 0.0).abs() < 0.5);
    }

    fn macos_character_index_for_point_tracks_x() {
        let mtm = MainThreadMarker::new().expect("must run on main thread");
        let mut surface = MacSurface::new(mtm);
        let id = open_window(&mut surface, "mac-ime-hittest");
        let _ = surface.poll();
        let (container, window) = {
            let w = surface.window_state(id).expect("window state");
            (w.container.clone(), w.window.clone())
        };
        let content_screen = window.convertRectToScreen(container.bounds());
        let to_screen = |view_x: f64, view_y: f64| -> (f64, f64) {
            (
                content_screen.origin.x + view_x,
                content_screen.origin.y + (content_screen.size.height - view_y),
            )
        };

        // 1. Detached fallback (no ImeHitTestSnapshot pushed): surrogate pair "😀" steps UTF-16 by 2.
        surface.update_ime_caret_rect(ImeCursorRect {
            x: 10.0,
            y: 20.0,
            width: 2.0,
            height: 20.0,
        });
        ime_probe_set_marked_text(&container, "a😀你好", 1, false);
        let (sx0, sy0) = to_screen(10.0, 28.0);
        let (sx1, sy1) = to_screen(22.0, 28.0);
        let (sx2, sy2) = to_screen(42.0, 28.0);
        let (sx3, sy3) = to_screen(62.0, 28.0);
        let i0 = ime_probe_character_index_for_point(&container, sx0, sy0);
        let i1 = ime_probe_character_index_for_point(&container, sx1, sy1);
        let i2 = ime_probe_character_index_for_point(&container, sx2, sy2);
        let i3 = ime_probe_character_index_for_point(&container, sx3, sy3);
        assert_eq!(i0, 0);
        assert_eq!(i1, 1);
        assert_eq!(i2, 3, "surrogate pair emoji must step UTF-16 offset by 2");
        assert_eq!(i3, 4);

        // Non-finite screen point returns NSNotFound.
        assert_eq!(
            ime_probe_character_index_for_point(&container, f64::NAN, sy0),
            NSNotFound as usize
        );

        // 2. Pushed ImeHitTestSnapshot with non-zero origin_x/origin_y.
        surface.update_ime_hit_test(Some(ImeHitTestSnapshot {
            origin_x: 50.0,
            origin_y: 40.0,
            lines: vec![(0.0, 20.0, vec![(0.0, 0), (10.0, 1), (26.0, 3), (46.0, 4)])],
        }));
        let (ps0, psy) = to_screen(50.0, 48.0);
        let (ps1, _) = to_screen(61.0, 48.0);
        let (ps2, _) = to_screen(75.0, 48.0);
        let (ps3, _) = to_screen(98.0, 48.0);
        let p0 = ime_probe_character_index_for_point(&container, ps0, psy);
        let p1 = ime_probe_character_index_for_point(&container, ps1, psy);
        let p2 = ime_probe_character_index_for_point(&container, ps2, psy);
        let p3 = ime_probe_character_index_for_point(&container, ps3, psy);
        assert_eq!((p0, p1, p2, p3), (0, 1, 3, 4));
        assert!(p0 < p1 && p1 < p2 && p2 < p3);

        // 3. Selector command routing (including word selectors and silent unknown selector).
        let _ = surface.take_native();
        let _ = surface.take_key_modifier_events();
        for sel in [
            "deleteBackward:",
            "deleteWordBackward:",
            "moveWordRightAndModifySelection:",
            "moveLeftAndModifySelection:",
            "insertNewline:",
            "unknownSelector:",
        ] {
            ime_probe_do_command_by_selector(&container, sel);
        }
        let _ = surface.poll();
        let native = surface.take_native();
        let key_mods = surface.take_key_modifier_events();
        assert!(native.iter().any(|ev| matches!(
            ev,
            forma_runtime::native::NativeEvent::KeyPressed {
                key: NativeKey::Backspace,
                shift: false,
                ..
            }
        )));
        assert!(native.iter().any(|ev| matches!(
            ev,
            forma_runtime::native::NativeEvent::KeyPressed {
                key: NativeKey::ArrowRight,
                shift: true,
                ..
            }
        )));
        assert!(native.iter().any(|ev| matches!(
            ev,
            forma_runtime::native::NativeEvent::KeyPressed {
                key: NativeKey::Enter,
                ..
            }
        )));
        assert!(key_mods.iter().any(|(_, k, m, pressed)| {
            *pressed
                && *k == Some(NativeKey::Backspace)
                && m.contains(forma_kernel::KeyModifiers::ALT)
        }));
        assert!(key_mods.iter().any(|(_, k, m, pressed)| {
            *pressed
                && *k == Some(NativeKey::ArrowRight)
                && m.contains(forma_kernel::KeyModifiers::ALT)
                && m.contains(forma_kernel::KeyModifiers::SHIFT)
        }));
        assert_eq!(
            key_mods.len(),
            5,
            "unknownSelector: must be silently ignored"
        );

        surface.close(id).expect("close window");
    }

    fn macos_ime_substring_and_replacement() {
        let mtm = MainThreadMarker::new().expect("must run on main thread");
        let mut surface = MacSurface::new(mtm);
        let id = open_window(&mut surface, "mac-ime-sub");
        let _ = surface.poll();
        let container = surface
            .window_state(id)
            .expect("window state")
            .container
            .clone();

        // validAttributesForMarkedText returns standard marked-text styling keys.
        let attrs = ime_probe_valid_attributes(&container);
        assert!(
            !attrs.is_empty(),
            "validAttributesForMarkedText must be non-empty"
        );
        assert!(attrs.iter().any(|k| k.contains("Underline")));
        assert!(attrs.iter().any(|k| k.contains("MarkedClauseSegment")));

        // attributedSubstringForProposedRange returns exact UTF-16 slice + actualRange.
        ime_probe_set_marked_text(&container, "你好世界", 2, false);
        let (sub, actual) = ime_probe_attributed_substring(&container, 1, 2)
            .expect("attributedSubstring must return slice of marked text");
        assert_eq!(sub, "好世");
        assert_eq!(actual, (1, 2));

        // Out-of-bounds range returns None.
        assert!(ime_probe_attributed_substring(&container, 20, 4).is_none());

        // Interior zero-length insertion at UTF-16 offset 1 inserts "X" between '你' and '好'.
        let _ = surface.poll();
        ime_probe_set_marked_text_with_range(&container, "X", 1, 1, 0);
        let insert_events = surface.poll();
        assert!(
            insert_events.contains(&ShellEvent::CompositionUpdated {
                id,
                text: String::from("你X好世界"),
            }),
            "expected interior insert 你X好世界, got {insert_events:?}"
        );

        // Out-of-bounds replacementRange must NOT append or corrupt marked text.
        ime_probe_set_marked_text_with_range(&container, "Z", 1, 99, 2);
        let oob_events = surface.poll();
        assert!(
            !oob_events
                .iter()
                .any(|e| matches!(e, ShellEvent::CompositionUpdated { .. })),
            "out-of-bounds replacementRange must be ignored, got {oob_events:?}"
        );

        // Out-of-bounds insertText:replacementRange: must NOT commit or clear active preedit.
        ime_probe_insert_text_with_range(&container, "Z", 99, 2);
        assert!(
            ime_probe_has_marked_text(&container),
            "out-of-bounds insertText:replacementRange: must keep active preedit"
        );
        let oob_insert_events = surface.poll();
        assert!(
            !oob_insert_events
                .iter()
                .any(|e| matches!(e, ShellEvent::CompositionEnded { .. })),
            "out-of-bounds insertText:replacementRange: must emit no CompositionEnded, got {oob_insert_events:?}"
        );

        // setMarkedText with replacementRange replaces [1, 3) ("X好") -> "你啊世界".
        let _ = surface.poll();
        ime_probe_set_marked_text_with_range(&container, "啊", 1, 1, 2);
        let events = surface.poll();
        assert!(
            events.contains(&ShellEvent::CompositionUpdated {
                id,
                text: String::from("你啊世界"),
            }),
            "expected replaced marked text 你啊世界, got {events:?}"
        );

        // insertText with replacementRange replaces [1, 2) ("啊") -> "你呀世界" and commits.
        ime_probe_insert_text_with_range(&container, "呀", 1, 1);
        let commit_events = surface.poll();
        assert!(
            commit_events.contains(&ShellEvent::CompositionEnded {
                id,
                text: String::from("你呀世界"),
            }),
            "expected replaced commit 你呀世界, got {commit_events:?}"
        );

        // insertText with NSNotFound replacementRange replaces the whole active preedit and commits.
        ime_probe_set_marked_text(&container, "旧组合", 1, false);
        let _ = surface.poll();
        ime_probe_insert_text_with_range(&container, "全量替换", NSNotFound as usize, 0);
        assert!(
            !ime_probe_has_marked_text(&container),
            "NSNotFound insertText:replacementRange: must finish composition"
        );
        let ns_not_found_events = surface.poll();
        assert!(
            ns_not_found_events.contains(&ShellEvent::CompositionEnded {
                id,
                text: String::from("全量替换"),
            }),
            "expected NSNotFound full replacement commit, got {ns_not_found_events:?}"
        );

        // Surrogate-pair interior zero-length range must not split emoji.
        ime_probe_set_marked_text(&container, "a😀b", 3, false);
        let (sub_e, actual_e) = ime_probe_attributed_substring(&container, 2, 0)
            .expect("interior surrogate-pair range snaps to whole emoji");
        assert_eq!(sub_e, "😀");
        assert_eq!(actual_e, (1, 2));
        ime_probe_unmark_text(&container);

        surface.close(id).expect("close window");
    }

    pub fn run() {
        ime_nstextinputclient_roundtrip();
        multi_window_ids_and_caret_rect_are_isolated();
        pre_open_fallback_caret_rect_survives_first_window_close();
        macos_character_index_for_point_tracks_x();
        macos_ime_substring_and_replacement();
        println!("macos_ime tests: 5/5 passed");
    }
}

fn main() {
    #[cfg(target_os = "macos")]
    imp::run();
}
