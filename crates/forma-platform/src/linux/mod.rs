//! FormaUI Linux 桌面(GNOME/GTK4)窗口后端(ADR-008 / `SPEC-04-R2`)。
//!
//! 分层:
//! - [`ffi`]:GTK4 与嵌入式 Linux fbdev/evdev 绑定的全部 `unsafe`(ADR-008 受控破例),
//!   仅 `target_os = "linux"` 且启用 `gtk` / `gtk-ffi` / `fbdev` feature 时编译;
//! - [`wayland`]:基于 `wayland-client` + `wayland-protocols` (`xdg_shell`) 的 Wayland 后端(`unsafe` 严格隔离于 `wayland/ffi.rs`,ADR-018);
//! - [`surface`]:安全逻辑——`Surface` 事件/生命周期、`GdkMemoryTexture` + `GtkPicture` 呈现;
//! - [`fbdev`]:零 `unsafe` 嵌入式 Linux `/dev/fb0` 像素转换与 `evdev` 输入解码(全平台可测);
//! - [`keymap`]:GDK 键值 → `Option<NativeKey>` 纯映射(未知键返回 `None`)。
//!
//! 非 Linux 或未启用 feature 时编译为空壳,签名与目标 OS 保持一致,未实现能力返回
//! [`forma_kernel::FormaError::CapabilityDenied`]。

pub mod atspi_dbus;
pub(crate) mod dbus_wire;
pub mod fbdev;
pub mod hotplug;
pub mod keymap;
#[cfg(any(
    all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ),
    test
))]
pub mod portal;
pub mod wayland;
pub mod x11;

pub use atspi_dbus::{AtSpiBridgeConfig, AtSpiDbusBridge};
pub use wayland::{WaylandProtocolState, WaylandShmBuffer, WaylandWindowSurface};
pub use x11::{X11DisplayConfig, X11DropEvent, X11PresentMode, X11Surface, X11WmState};

#[cfg(all(
    target_os = "linux",
    any(feature = "gtk", feature = "gtk-ffi", feature = "fbdev")
))]
mod ffi;
#[cfg(all(target_os = "linux", any(feature = "gtk", feature = "gtk-ffi")))]
mod surface;

#[cfg(all(target_os = "linux", feature = "fbdev"))]
pub use ffi::{DrmCardHandle, DumbBuffer};
#[cfg(all(target_os = "linux", any(feature = "gtk", feature = "gtk-ffi")))]
pub use ffi::{GtkWidget, window_handle_from_raw};
#[cfg(all(target_os = "linux", any(feature = "gtk", feature = "gtk-ffi")))]
pub use surface::{LinuxSurface, POLL_INTERVAL};

#[cfg(not(all(target_os = "linux", any(feature = "gtk", feature = "gtk-ffi"))))]
pub use stub::{LinuxSurface, POLL_INTERVAL};

/// 本平台后端是否在当前目标可用。
pub const PLATFORM_SUPPORTED: bool = cfg!(all(
    target_os = "linux",
    any(feature = "gtk", feature = "gtk-ffi")
));

/// Returns `FILE_DIALOG | NOTIFICATIONS` only when compiled with `linux-portal` on non-OHOS Linux
/// **and** `DBUS_SESSION_BUS_ADDRESS` resolves to an existing Unix socket.
#[cfg_attr(
    not(any(feature = "linux-wayland", feature = "linux-x11")),
    allow(dead_code)
)]
pub(crate) fn portal_shell_caps() -> forma_runtime::PlatformCapabilities {
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    {
        if portal::is_session_bus_reachable() {
            return forma_runtime::PlatformCapabilities::FILE_DIALOG
                | forma_runtime::PlatformCapabilities::NOTIFICATIONS;
        }
    }
    forma_runtime::PlatformCapabilities::NONE
}

/// 查询 Linux 系统区域（POSIX `LC_ALL` → `LC_MESSAGES` → `LANG` → `"en-US"`）。
#[must_use]
pub fn query_system_locale() -> String {
    #[cfg(not(target_arch = "wasm32"))]
    {
        crate::common::locale::query_posix_env_locale()
            .unwrap_or_else(|| crate::common::locale::FALLBACK_LOCALE.to_owned())
    }
    #[cfg(target_arch = "wasm32")]
    {
        crate::common::locale::FALLBACK_LOCALE.to_owned()
    }
}

#[cfg(not(all(target_os = "linux", any(feature = "gtk", feature = "gtk-ffi"))))]
mod stub {
    use forma_kernel::FormaError;
    use forma_runtime::capability_denied;

    use crate::OpaqueWindowHandle;

    const EXT: &str = "shell.linux";
    const REASON: &str = "Linux 后端需 target_os=linux 且启用 gtk feature";

    crate::common::stub::unsupported_surface! {
        /// 默认空壳表面(与目标 OS 签名一致,调用返回 `CapabilityDenied`)。
        pub struct LinuxSurface;
        ext: EXT,
        reason: REASON,
        impl_body: {
            /// 空壳构造。
            #[must_use]
            pub fn new() -> Self {
                Self
            }

            /// 空壳挂接窗口:返回 `CapabilityDenied`。
            ///
            /// # Errors
            /// 恒返回 [`FormaError::CapabilityDenied`]。
            pub fn attach_window(&mut self, _widget: OpaqueWindowHandle) -> Result<(), FormaError> {
                Err(capability_denied(EXT, REASON))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    #[cfg(not(all(target_os = "linux", any(feature = "gtk", feature = "gtk-ffi"))))]
    #[test]
    fn platform_capabilities_never_fake_ok() {
        use forma_kernel::{FormaError, PixelBuffer};
        use forma_runtime::{PresentFrame, PresentTarget, Surface, WindowId, WindowSpec};

        use crate::OpaqueWindowHandle;

        let mut s = crate::linux::LinuxSurface::new();
        assert!(s.capabilities().is_empty());
        let handle = OpaqueWindowHandle::from_raw_addr(0x1000).unwrap();
        assert!(matches!(
            s.attach_window(handle),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            s.open(&WindowSpec::new("t", 10, 10)),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            s.close(WindowId(1)),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            s.set_title(WindowId(1), "x"),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            s.request_redraw(WindowId(1)),
            Err(FormaError::CapabilityDenied { .. })
        ));
        let buf = PixelBuffer {
            width: 1,
            height: 1,
            rgba: vec![0; 4],
        };
        assert!(matches!(
            s.present_frame(
                WindowId(1),
                PresentFrame::CpuPixels {
                    pixels: std::sync::Arc::new(buf),
                    damage: Vec::new(),
                },
            ),
            Err(FormaError::CapabilityDenied { .. })
        ));
        crate::shell::assert_all_os_shell_denied(&mut s);
    }
}
