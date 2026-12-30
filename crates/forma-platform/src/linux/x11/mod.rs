//! Pure-Rust Linux X11 11.0 binary wire backend (`SPEC-V4-03-R2`, `PC-01`, `PC-10`).
//!
//! Zero new external crate dependencies: speaks X11 11.0 directly over a Unix domain socket
//! (`UnixStream`) and resolves `libxcb.so.1` / `libvulkan.so.1` lazily via `dlopen` inside the
//! private Linux-only `ffi.rs` module.
//!
//! # Boundaries
//! - `unsafe` is strictly isolated inside `x11/ffi.rs` (`target_os = "linux"`, non-OHOS only).
//! - All protocol encoding, `.Xauthority` parsing, input/modifier decoding, clipboard state, and
//!   `Xdnd` v5 handling compile and test across Unix hosts (macOS and Linux).
//! - Non-Unix or disabled-feature targets compile an identical-signature stub returning
//!   [`forma_kernel::FormaError::CapabilityDenied`].

use forma_runtime::WindowId;

#[cfg(all(unix, feature = "linux-x11"))]
mod clipboard;
#[cfg(all(unix, feature = "linux-x11"))]
mod dnd;
#[cfg(all(target_os = "linux", not(target_env = "ohos"), feature = "linux-x11"))]
mod ffi;
#[cfg(all(not(target_arch = "wasm32"), not(target_env = "ohos")))]
pub mod hybrid;
#[cfg(all(unix, feature = "linux-x11"))]
mod input;
#[cfg(all(unix, feature = "linux-x11"))]
mod surface;
#[cfg(all(test, unix, feature = "linux-x11"))]
mod tests;
#[cfg(all(unix, feature = "linux-x11"))]
mod wire;

#[cfg(not(all(unix, feature = "linux-x11")))]
pub use stub::{POLL_INTERVAL, X11Surface};
#[cfg(all(unix, feature = "linux-x11"))]
pub use surface::{POLL_INTERVAL, X11Surface};

/// Configuration for connecting to an X11 11.0 server over a Unix domain socket.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct X11DisplayConfig {
    /// Optional explicit display string (e.g. `":99"`, `":0.0"`) or Unix socket path.
    /// When `None`, reads `DISPLAY`.
    pub display: Option<String>,
    /// Optional explicit `.Xauthority` file path. When `None`, checks `XAUTHORITY`
    /// then `$HOME/.Xauthority`; missing auth proceeds unauthenticated (e.g. `Xvfb -ac`).
    pub xauthority_path: Option<String>,
    /// Request client-side decorations (`_MOTIF_WM_HINTS` decorations = `0`).
    pub client_side_decorations: bool,
}

/// Logical window-manager state flags mapped to `_NET_WM_STATE_*` atoms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum X11WmState {
    /// `_NET_WM_STATE_MAXIMIZED_VERT` + `_NET_WM_STATE_MAXIMIZED_HORZ`.
    Maximized,
    /// `_NET_WM_STATE_FULLSCREEN`.
    Fullscreen,
}

/// Active frame-upload transport reported by [`X11Surface::present_mode`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum X11PresentMode {
    /// Native Vulkan XCB `SceneDirect` swapchain (Linux + `feature = "gpu"` + Vulkan WSI).
    VulkanXcb,
    /// SysV MIT-SHM `ShmPutImage` zero-socket-copy upload.
    MitShm,
    /// Pure-Rust X11 11.0 `PutImage` (ZPixmap) upload over `UnixStream`.
    PutImage,
}

/// Owned file-drop payload decoded from `XdndDrop` (`text/uri-list`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct X11DropEvent {
    /// Target FormaUI window.
    pub window: WindowId,
    /// Decoded file paths or raw URI strings.
    pub paths: Vec<String>,
}

/// Whether the X11 backend is compiled on the current target and feature set.
pub const X11_SUPPORTED: bool = cfg!(all(unix, feature = "linux-x11"));

#[cfg(not(all(unix, feature = "linux-x11")))]
mod stub {
    use forma_kernel::{ClipboardPayload, DragDropEvent, FormaError};
    use forma_runtime::native::NativeEvent;
    use forma_runtime::{ImeCursorRect, WindowId, capability_denied};

    use super::{X11DisplayConfig, X11DropEvent, X11PresentMode, X11WmState};

    const EXT: &str = "shell.linux.x11";
    const REASON: &str = "X11 backend requires unix target and linux-x11 feature";

    crate::common::stub::unsupported_surface! {
        /// Stub X11 surface for non-Unix targets or builds without `linux-x11`.
        pub struct X11Surface;
        ext: EXT,
        reason: REASON,
        impl_body: {
            /// Connects to the X11 server specified by `DISPLAY` (or `config.display`).
            ///
            /// # Errors
            /// Always returns [`FormaError::CapabilityDenied`] on disabled builds.
            pub fn connect(_config: X11DisplayConfig) -> Result<Self, FormaError> {
                Err(capability_denied(EXT, REASON))
            }

            /// Convenience connector using an explicit display string or socket path.
            ///
            /// # Errors
            /// Always returns [`FormaError::CapabilityDenied`] on disabled builds.
            pub fn connect_display(_display: &str) -> Result<Self, FormaError> {
                Err(capability_denied(EXT, REASON))
            }

            /// Returns the active frame-presentation transport.
            #[must_use]
            pub fn present_mode(&self) -> X11PresentMode {
                X11PresentMode::PutImage
            }

            /// Returns the current negotiated DPI scale factor (`>= 0.5`).
            #[must_use]
            pub fn display_scale_factor(&self) -> f32 {
                1.0
            }

            /// Updates `_MOTIF_WM_HINTS` server-side/client-side decoration mode.
            ///
            /// # Errors
            /// Always returns [`FormaError::CapabilityDenied`] on disabled builds.
            pub fn set_decorations(
                &mut self,
                _id: WindowId,
                _decorated: bool,
            ) -> Result<(), FormaError> {
                Err(capability_denied(EXT, REASON))
            }

            /// Sends `_NET_WM_STATE` toggle request for `state` on `id`.
            ///
            /// # Errors
            /// Always returns [`FormaError::CapabilityDenied`] on disabled builds.
            pub fn set_wm_state(
                &mut self,
                _id: WindowId,
                _state: X11WmState,
                _enabled: bool,
            ) -> Result<(), FormaError> {
                Err(capability_denied(EXT, REASON))
            }

            /// Requests programmatic window resize (`ConfigureWindow`) in logical px.
            ///
            /// # Errors
            /// Always returns [`FormaError::CapabilityDenied`] on disabled builds.
            pub fn resize_window(
                &mut self,
                _id: WindowId,
                _width: u32,
                _height: u32,
            ) -> Result<(), FormaError> {
                Err(capability_denied(EXT, REASON))
            }

            /// Claims `CLIPBOARD` selection ownership via `SetSelectionOwner`.
            ///
            /// # Errors
            /// Always returns [`FormaError::CapabilityDenied`] on disabled builds.
            pub fn set_clipboard_text(
                &mut self,
                _authorized: bool,
                _text: &str,
            ) -> Result<(), FormaError> {
                Err(capability_denied(EXT, REASON))
            }

            /// Requests current `CLIPBOARD` contents via `ConvertSelection`.
            ///
            /// # Errors
            /// Always returns [`FormaError::CapabilityDenied`] on disabled builds.
            pub fn request_clipboard_text(&mut self) -> Result<Option<String>, FormaError> {
                Err(capability_denied(EXT, REASON))
            }

            /// Claims `CLIPBOARD` ownership for a rich [`ClipboardPayload`].
            ///
            /// # Errors
            /// Always returns [`FormaError::CapabilityDenied`] on disabled builds.
            pub fn set_clipboard_payload(
                &mut self,
                _authorized: bool,
                _payload: &ClipboardPayload,
            ) -> Result<(), FormaError> {
                Err(capability_denied(EXT, REASON))
            }

            /// Requests current rich `CLIPBOARD` contents.
            ///
            /// # Errors
            /// Always returns [`FormaError::CapabilityDenied`] on disabled builds.
            pub fn request_clipboard_payload(
                &mut self,
            ) -> Result<Option<ClipboardPayload>, FormaError> {
                Err(capability_denied(EXT, REASON))
            }

            /// Drains unified [`DragDropEvent`]s for the specified window.
            #[must_use]
            pub fn drain_drag_drop_events(&mut self, _id: WindowId) -> Vec<DragDropEvent> {
                Vec::new()
            }

            /// Updates IME preedit cursor rectangle for XIM candidate positioning.
            pub fn update_ime_caret_rect(&mut self, _rect: ImeCursorRect) {}

            /// Drains decoded [`NativeEvent`]s produced since the last call.
            #[must_use]
            pub fn drain_native_events(&mut self) -> Vec<NativeEvent> {
                Vec::new()
            }

            /// Drains decoded `XdndDrop` file-drop events since the last call.
            #[must_use]
            pub fn drain_drop_events(&mut self) -> Vec<X11DropEvent> {
                Vec::new()
            }
        }
    }
}

#[cfg(all(test, not(all(unix, feature = "linux-x11"))))]
mod stub_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    #[test]
    fn platform_capabilities_never_fake_ok() {
        use forma_runtime::Surface;

        let mut s = super::X11Surface;
        assert!(s.capabilities().is_empty());
        crate::shell::assert_all_os_shell_denied(&mut s);
    }
}
