#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Real Win32 `OpenClipboard` / `CF_UNICODETEXT` integration test (`#[cfg(windows)]`;
//! SPEC-V4-01-R1). Zero `unsafe` in this file; all Win32 calls stay in `win32/ffi.rs`.

#[cfg(windows)]
mod imp {
    use std::sync::Mutex;

    use forma_kernel::{FormaError, OsShellBridge};
    use forma_platform::win32::{Win32ShellBridge, Win32Surface};
    use forma_runtime::{Surface, WindowSpec};

    static CLIPBOARD_LOCK: Mutex<()> = Mutex::new(());

    struct ClipboardRestoreGuard {
        previous: Option<String>,
        hwnd_bound_bridge: Win32ShellBridge,
    }

    impl Drop for ClipboardRestoreGuard {
        fn drop(&mut self) {
            if let Some(ref prev) = self.previous {
                self.hwnd_bound_bridge.set_clipboard_authorized(true);
                let _ = self.hwnd_bound_bridge.write_clipboard(prev);
            }
        }
    }

    #[test]
    fn openclipboard_roundtrips_utf8_empty_and_preserves_on_oversized() {
        let _lock = CLIPBOARD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut surface = Win32Surface::new().expect("init Win32Surface");
        let id = surface
            .open(&WindowSpec {
                title: String::from("win32-clipboard-test"),
                width: 64,
                height: 64,
                scale_factor: 1.0,
            })
            .expect("open Win32 owner window");

        let mut bridge = Win32ShellBridge::default();
        bridge.set_active_window(Some(id));
        bridge.drain_into(&mut surface);
        bridge.set_clipboard_authorized(true);

        let restore_bridge = Win32ShellBridge::default();
        restore_bridge.set_active_window(Some(id));
        restore_bridge.drain_into(&mut surface);
        let restore = ClipboardRestoreGuard {
            previous: bridge.read_clipboard(),
            hwnd_bound_bridge: restore_bridge,
        };

        let sample = "Win32 剪贴板 UTF-8 ✓";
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
            "oversized write must leave Win32 clipboard unchanged"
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

        drop(restore);
        surface.close(id).expect("close Win32 owner window");
    }

    #[test]
    fn win32_clipboard_payload_text_html_dib_hdrop_roundtrip() {
        use forma_kernel::{ClipboardPayload, ImageBuffer};

        let _lock = CLIPBOARD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut surface = Win32Surface::new().expect("init Win32Surface");
        surface.set_clipboard_authorized(true);
        let id = surface
            .open(&WindowSpec {
                title: String::from("win32-rich-clipboard-test"),
                width: 64,
                height: 64,
                scale_factor: 1.0,
            })
            .expect("open Win32 owner window");
        let prev = surface.read_clipboard_payload(id);
        let payload = ClipboardPayload {
            plain_text: Some(String::from("Win32 rich ✓")),
            html: Some(String::from("<b>Win32</b>")),
            image_rgba: Some(ImageBuffer::new(
                2,
                2,
                vec![255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 64, 1, 2, 3, 0],
            )),
            file_uris: vec![String::from("file:///C:/Temp/a%20b.txt")],
        };
        surface
            .write_clipboard_payload(id, &payload)
            .expect("write rich payload");
        let got = surface
            .read_clipboard_payload(id)
            .expect("read rich payload");
        assert_eq!(got.plain_text, payload.plain_text);
        assert_eq!(got.html, payload.html);
        assert_eq!(
            got.image_rgba.as_ref().map(|i| &i.rgba),
            payload.image_rgba.as_ref().map(|i| &i.rgba)
        );
        assert_eq!(got.file_uris, payload.file_uris);
        if let Some(p) = prev {
            let _ = surface.write_clipboard_payload(id, &p);
        }
        surface.close(id).expect("close Win32 owner window");
    }

    #[test]
    fn win32_drop_target_enter_over_drop_delivers_uris() {
        use forma_kernel::DragDropEvent;

        let mut surface = Win32Surface::new().expect("init Win32Surface");
        let id = surface
            .open(&WindowSpec {
                title: String::from("win32-dnd-test"),
                width: 128,
                height: 128,
                scale_factor: 1.0,
            })
            .expect("open Win32 owner window");
        let uris = vec![String::from("file:///C:/Temp/drop.txt")];
        surface
            .probe_drop_target_sequence(id, &uris, 16, 24)
            .expect("probe IDropTarget sequence");
        let events = surface.drain_drag_drop_events(id);
        assert_eq!(events.len(), 3);
        assert!(matches!(&events[0], DragDropEvent::Enter(u, _, _) if u == &uris));
        assert!(matches!(&events[1], DragDropEvent::Over(_, _)));
        assert!(matches!(&events[2], DragDropEvent::Drop(p, _, _) if p.file_uris == uris));
        surface.close(id).expect("close Win32 owner window");
    }

    #[test]
    fn win32_outbound_drag_object_clones_hglobals_and_handles_drop_source() {
        use forma_kernel::ClipboardPayload;

        let surface = Win32Surface::new().expect("init Win32Surface");
        assert!(matches!(
            surface.probe_outbound_drag_object(&ClipboardPayload::default()),
            Err(forma_kernel::FormaError::InvalidOperation { .. })
        ));
        let payload = ClipboardPayload {
            plain_text: Some(String::from("outbound-win32")),
            html: Some(String::from("<b>drag</b>")),
            file_uris: vec![String::from("file:///C:/Temp/out.txt")],
            ..ClipboardPayload::default()
        };
        assert!(
            surface
                .probe_outbound_drag_object(&payload)
                .expect("outbound COM DnD probe")
        );
    }
}
