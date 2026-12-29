#![allow(clippy::unwrap_used, clippy::expect_used)]
//! macOS `NSTextInputClient` main-thread CJK IME integration test (`harness = false`:
//! AppKit requires main-thread execution; all Objective-C selector `unsafe` stays inside
//! `crates/forma-platform/src/macos/ffi.rs`).

#[cfg(target_os = "macos")]
mod imp {
    use forma_platform::macos::{
        MacSurface, ime_probe_conforms_to_client, ime_probe_first_rect, ime_probe_has_marked_text,
        ime_probe_insert_text, ime_probe_marked_range, ime_probe_selected_range,
        ime_probe_set_marked_text, ime_probe_unmark_text,
    };
    use forma_runtime::{
        ImeCursorRect, ImeEvent, PlatformCapabilities, ShellEvent, Surface, WindowSpec,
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

    pub fn run() {
        ime_nstextinputclient_roundtrip();
        println!("macos_ime tests: 1/1 passed");
    }
}

fn main() {
    #[cfg(target_os = "macos")]
    imp::run();
}
