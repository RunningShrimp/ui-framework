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

/// Injectable X11 VSync backend function table (zero raw pointers; mirrors `MacVsyncFfi`).
#[derive(Clone, Copy, Debug)]
pub struct X11VsyncFfi {
    /// Creates and starts the VSync source; returns non-zero opaque handle or `0` on failure.
    pub create: fn() -> u64,
    /// Releases the handle returned by `create` (called at most once).
    pub destroy: fn(handle: u64),
    /// Queries nominal refresh period in nanoseconds.
    pub get_period_ns: fn(handle: u64) -> Option<u64>,
    /// Requests the next VBlank tick; returns `0` on success.
    pub request_frame: fn(handle: u64) -> i32,
    /// Non-blockingly consumes the latest VBlank timestamp in nanoseconds.
    pub take_frame_ns: fn(handle: u64) -> Option<u64>,
    /// Reads monotonic clock in nanoseconds for fallback pacing.
    pub now_ns: fn() -> u64,
}

fn x11_vsync_noop_create() -> u64 {
    0
}

fn x11_vsync_noop_destroy(_handle: u64) {}

fn x11_vsync_noop_period(_handle: u64) -> Option<u64> {
    None
}

fn x11_vsync_noop_request(_handle: u64) -> i32 {
    -1
}

fn x11_vsync_noop_take(_handle: u64) -> Option<u64> {
    None
}

const X11_VSYNC_FALLBACK_FFI: X11VsyncFfi = X11VsyncFfi {
    create: x11_vsync_noop_create,
    destroy: x11_vsync_noop_destroy,
    get_period_ns: x11_vsync_noop_period,
    request_frame: x11_vsync_noop_request,
    take_frame_ns: x11_vsync_noop_take,
    now_ns: crate::monotonic_now_ns,
};

/// X11 VSync driver paced by RandR CRTC refresh rate or an injected [`X11VsyncFfi`] source.
///
/// Without an injected hardware VBlank hook, honestly reports [`crate::VsyncSource::MonotonicFallback`]
/// with [`crate::VsyncFallbackReason::DisplayHandleUnavailable`].
#[derive(Debug)]
pub struct X11VsyncDriver {
    ffi: X11VsyncFfi,
    handle: u64,
    pacer: crate::VsyncPacer,
}

impl Default for X11VsyncDriver {
    fn default() -> Self {
        Self::from_refresh_hz(None)
    }
}

impl X11VsyncDriver {
    /// Builds a fallback-paced X11 VSync driver seeded from an optional RandR refresh rate.
    #[must_use]
    pub fn from_refresh_hz(refresh_hz: Option<f32>) -> Self {
        Self::monotonic_fallback(
            refresh_hz.unwrap_or(crate::DEFAULT_VSYNC_REFRESH_HZ),
            crate::VsyncFallbackReason::DisplayHandleUnavailable,
        )
    }

    /// Builds a driver backed by an injectable [`X11VsyncFfi`] source, falling back on error.
    #[must_use]
    pub fn with_ffi(ffi: X11VsyncFfi) -> Self {
        let handle = (ffi.create)();
        if handle == 0 {
            return Self {
                ffi,
                handle: 0,
                pacer: crate::VsyncPacer::new_fallback(
                    crate::DEFAULT_VSYNC_REFRESH_HZ,
                    crate::VsyncFallbackReason::NativeInitFailed,
                ),
            };
        }
        let Some(period_ns) = (ffi.get_period_ns)(handle) else {
            (ffi.destroy)(handle);
            return Self {
                ffi,
                handle: 0,
                pacer: crate::VsyncPacer::new_fallback(
                    crate::DEFAULT_VSYNC_REFRESH_HZ,
                    crate::VsyncFallbackReason::NativePeriodUnavailable,
                ),
            };
        };
        let Some(hz) = crate::VsyncPacer::hz_from_period_ns(period_ns) else {
            (ffi.destroy)(handle);
            return Self {
                ffi,
                handle: 0,
                pacer: crate::VsyncPacer::new_fallback(
                    crate::DEFAULT_VSYNC_REFRESH_HZ,
                    crate::VsyncFallbackReason::NativePeriodUnavailable,
                ),
            };
        };
        Self {
            ffi,
            handle,
            pacer: crate::VsyncPacer::new_native(period_ns, hz),
        }
    }

    /// Builds an explicit monotonic-fallback X11 VSync driver recording the diagnostic reason.
    #[must_use]
    pub fn monotonic_fallback(refresh_hz: f32, reason: crate::VsyncFallbackReason) -> Self {
        Self {
            ffi: X11_VSYNC_FALLBACK_FFI,
            handle: 0,
            pacer: crate::VsyncPacer::new_fallback(refresh_hz, reason),
        }
    }

    /// Updates the target refresh rate dynamically (e.g. after RandR mode/output changes).
    pub fn set_refresh_hz(&mut self, refresh_hz: f32) {
        let Some(hz) = crate::VsyncPacer::sanitize_refresh_hz(refresh_hz) else {
            return;
        };
        if self.pacer.source() == crate::VsyncSource::MonotonicFallback {
            let reason = self
                .pacer
                .fallback_reason()
                .unwrap_or(crate::VsyncFallbackReason::DisplayHandleUnavailable);
            self.pacer = crate::VsyncPacer::new_fallback(hz, reason);
        } else if let Some(period_ns) = crate::VsyncPacer::period_ns_from_hz(hz) {
            self.pacer = crate::VsyncPacer::new_native(period_ns, hz);
        }
    }

    /// Returns the active pacing source.
    #[must_use]
    pub const fn source(&self) -> crate::VsyncSource {
        self.pacer.source()
    }

    /// Returns the fallback diagnostic reason, or `None` when native.
    #[must_use]
    pub const fn fallback_reason(&self) -> Option<crate::VsyncFallbackReason> {
        self.pacer.fallback_reason()
    }

    /// Returns the target frame period in nanoseconds.
    #[must_use]
    pub const fn period_ns(&self) -> u64 {
        self.pacer.period_ns()
    }

    fn release_handle(&mut self) {
        if self.handle != 0 {
            let handle = self.handle;
            self.handle = 0;
            (self.ffi.destroy)(handle);
        }
    }
}

impl Drop for X11VsyncDriver {
    fn drop(&mut self) {
        self.release_handle();
    }
}

impl crate::VsyncDriver for X11VsyncDriver {
    fn poll_tick_ns(&mut self) -> Option<u64> {
        if self.pacer.source() == crate::VsyncSource::Native && self.handle != 0 {
            if let Some(ts) = (self.ffi.take_frame_ns)(self.handle) {
                self.pacer.mark_native_tick(ts);
                return Some(ts);
            }
            return None;
        }
        self.pacer.advance_fallback((self.ffi.now_ns)())
    }

    fn target_refresh_hz(&self) -> f32 {
        self.pacer.refresh_hz()
    }

    fn request_next_tick(&mut self) {
        if self.pacer.source() == crate::VsyncSource::Native && self.handle != 0 {
            if (self.ffi.request_frame)(self.handle) == 0 {
                return;
            }
            self.release_handle();
            self.pacer
                .enter_fallback(crate::VsyncFallbackReason::NativeRequestFailed);
        }
        self.pacer.request_fallback_tick();
    }
}

#[cfg(not(all(unix, feature = "linux-x11")))]
mod stub {
    use forma_kernel::{ClipboardPayload, ColorScheme, ContrastMode, DragDropEvent, FormaError};
    use forma_runtime::native::NativeEvent;
    use forma_runtime::{ImeCursorRect, WindowId, capability_denied};

    use super::{X11DisplayConfig, X11DropEvent, X11PresentMode, X11VsyncDriver, X11WmState};

    const EXT: &str = "shell.linux.x11";
    const REASON: &str = "X11 backend requires unix target and linux-x11 feature";

    crate::common::stub::unsupported_surface! {
        /// Stub X11 surface for non-Unix targets or builds without `linux-x11`.
        pub struct X11Surface {
            vsync: X11VsyncDriver,
        }
        ext: EXT,
        reason: REASON,
        impl_body: {
            /// Returns the shared X11 VSync driver.
            #[must_use]
            pub const fn vsync_driver(&self) -> &X11VsyncDriver {
                &self.vsync
            }

            /// Returns a mutable reference to the shared X11 VSync driver.
            pub fn vsync_driver_mut(&mut self) -> &mut X11VsyncDriver {
                &mut self.vsync
            }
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

            /// Triggers EWMH `_NET_WM_MOVERESIZE` interactive resize on `edge`.
            ///
            /// # Errors
            /// Always returns [`FormaError::CapabilityDenied`] on disabled builds.
            pub fn begin_interactive_resize(
                &mut self,
                _id: WindowId,
                _edge: forma_kernel::ResizeEdge,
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

            /// Reads `org.freedesktop.appearance` from XDG Desktop Portal and caches any updates.
            pub fn sync_appearance_settings(
                &mut self,
            ) -> (Option<ColorScheme>, Option<ContrastMode>) {
                (None, None)
            }

            /// Returns the latest cached `(color_scheme, contrast)` from `org.freedesktop.appearance`.
            #[must_use]
            pub fn current_appearance(&self) -> (Option<ColorScheme>, Option<ContrastMode>) {
                (None, None)
            }

            /// Drains deduplicated Linux appearance preference events queued since the last call.
            #[must_use]
            pub fn take_appearance_events(&mut self) -> Vec<crate::linux::LinuxAppearanceEvent> {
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

        let mut s = super::X11Surface::default();
        assert!(s.capabilities().is_empty());
        crate::shell::assert_all_os_shell_denied(&mut s);
    }
}
