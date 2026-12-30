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
}
