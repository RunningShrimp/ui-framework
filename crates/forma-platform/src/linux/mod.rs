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
#[cfg(any(
    all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ),
    test
))]
pub mod tray;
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

/// Bounded FIFO capacity for queued Linux appearance preference updates (matches Win32 `MAX_ENV_EVENT_QUEUE`).
pub const MAX_APPEARANCE_EVENT_QUEUE: usize = 256;

/// Appearance preference update surfaced by Wayland/X11 from `org.freedesktop.appearance` (`SPEC-V5-04-R2`, `SPEC-V6-04-R4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinuxAppearanceEvent {
    /// OS light/dark preference changed.
    ColorSchemeChanged(forma_kernel::ColorScheme),
    /// OS high-contrast preference changed.
    ContrastModeChanged(forma_kernel::ContrastMode),
    /// OS reduced-motion preference changed.
    ReducedMotionChanged(bool),
}

/// Shared deduplicating cache + bounded drop-oldest FIFO for Linux surfaces (`ADR-017`).
#[derive(Clone, Debug, Default)]
pub(crate) struct LinuxAppearanceState {
    color_scheme: Option<forma_kernel::ColorScheme>,
    contrast: Option<forma_kernel::ContrastMode>,
    reduced_motion: Option<bool>,
    pending: std::collections::VecDeque<LinuxAppearanceEvent>,
}

impl LinuxAppearanceState {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn current(
        &self,
    ) -> (
        Option<forma_kernel::ColorScheme>,
        Option<forma_kernel::ContrastMode>,
    ) {
        (self.color_scheme, self.contrast)
    }

    #[cfg_attr(not(feature = "linux-wayland"), allow(dead_code))]
    pub(crate) fn reduced_motion(&self) -> Option<bool> {
        self.reduced_motion
    }

    #[cfg(any(
        all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ),
        test
    ))]
    fn push_bounded(&mut self, event: LinuxAppearanceEvent) {
        if self.pending.len() >= MAX_APPEARANCE_EVENT_QUEUE {
            let _ = self.pending.pop_front();
        }
        self.pending.push_back(event);
    }

    #[cfg(any(
        all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ),
        test
    ))]
    pub(crate) fn record_color_scheme(&mut self, scheme: forma_kernel::ColorScheme) -> bool {
        if self.color_scheme == Some(scheme) {
            return false;
        }
        self.color_scheme = Some(scheme);
        self.push_bounded(LinuxAppearanceEvent::ColorSchemeChanged(scheme));
        true
    }

    #[cfg(any(
        all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ),
        test
    ))]
    pub(crate) fn record_contrast(&mut self, contrast: forma_kernel::ContrastMode) -> bool {
        if self.contrast == Some(contrast) {
            return false;
        }
        self.contrast = Some(contrast);
        self.push_bounded(LinuxAppearanceEvent::ContrastModeChanged(contrast));
        true
    }

    #[cfg(any(
        all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ),
        test
    ))]
    pub(crate) fn record_reduced_motion(&mut self, reduced: bool) -> bool {
        if self.reduced_motion == Some(reduced) {
            return false;
        }
        self.reduced_motion = Some(reduced);
        self.push_bounded(LinuxAppearanceEvent::ReducedMotionChanged(reduced));
        true
    }

    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    pub(crate) fn record_snapshot(
        &mut self,
        snapshot: (
            Option<forma_kernel::ColorScheme>,
            Option<forma_kernel::ContrastMode>,
        ),
    ) -> bool {
        let mut changed = false;
        if let Some(scheme) = snapshot.0 {
            changed |= self.record_color_scheme(scheme);
        }
        if let Some(contrast) = snapshot.1 {
            changed |= self.record_contrast(contrast);
        }
        changed
    }

    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    pub(crate) fn record_portal_event(&mut self, event: portal::PortalAppearanceEvent) -> bool {
        match event {
            portal::PortalAppearanceEvent::ColorScheme(scheme) => self.record_color_scheme(scheme),
            portal::PortalAppearanceEvent::Contrast(contrast) => self.record_contrast(contrast),
            portal::PortalAppearanceEvent::ReducedMotion(reduced) => {
                self.record_reduced_motion(reduced)
            }
        }
    }

    pub(crate) fn take_events(&mut self) -> Vec<LinuxAppearanceEvent> {
        self.pending.drain(..).collect()
    }
}

/// Shared honest Linux permission query delegating to XDG Desktop Portal when enabled.
pub(crate) fn query_linux_permission(
    backend_name: &str,
    kind: crate::shell::PermissionKind,
) -> Result<crate::shell::PermissionStatus, forma_kernel::FormaError> {
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    {
        let _ = backend_name;
        crate::linux::portal::query_permission_status(kind)
    }
    #[cfg(not(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    )))]
    {
        Err(forma_runtime::capability_denied(
            "permissions",
            format!(
                "{backend_name} permission query requires linux-portal feature and session bus for {kind:?}"
            ),
        ))
    }
}

/// Map a `StatusNotifierItem` / `dbusmenu` event into a unified [`crate::shell::ShellEvent`].
#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-portal"
))]
#[cfg_attr(
    not(any(feature = "linux-wayland", feature = "linux-x11")),
    allow(dead_code)
)]
pub(crate) fn tray_event_to_shell_event(
    tray_id: u64,
    ev: &tray::LinuxTrayEvent,
) -> Option<crate::shell::ShellEvent> {
    match ev {
        tray::LinuxTrayEvent::Activate { .. } => {
            Some(crate::shell::ShellEvent::TrayActivated { tray_id })
        }
        tray::LinuxTrayEvent::MenuActivated { id } => u64::try_from(*id)
            .ok()
            .filter(|v| *v > 0)
            .map(|item_id| crate::shell::ShellEvent::MenuItemTriggered { tray_id, item_id }),
        _ => None,
    }
}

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

/// Query Linux LCD subpixel configuration (`SPEC-V6-05-R3`, `IC-02`).
///
/// Checks explicit `FORMA_SUBPIXEL_ORDER` first, then `XFT_RGBA`; when unavailable (or vertical
/// stripes like `vrgb`/`vbgr`), honestly falls back to `Grayscale` with `fallback_diagnostic = true`.
#[cfg(all(feature = "cpu", not(target_arch = "wasm32")))]
#[must_use]
pub fn query_display_subpixel_info() -> crate::DisplaySubpixelInfo {
    let env_val = std::env::var("FORMA_SUBPIXEL_ORDER").ok();
    let xft_rgba = std::env::var("XFT_RGBA")
        .ok()
        .and_then(|v| crate::common::parse_subpixel_order_str(&v));
    crate::common::resolve_display_subpixel_info(xft_rgba, None, env_val.as_deref())
}

/// Apply Linux display subpixel configuration (or an explicit override) to a [`forma_render::CpuBackend`].
#[cfg(all(feature = "cpu", not(target_arch = "wasm32")))]
pub fn configure_cpu_subpixel_order(
    backend: &mut forma_render::CpuBackend,
    explicit: Option<forma_render::subpixel::SubpixelOrder>,
) -> crate::DisplaySubpixelInfo {
    let env_val = std::env::var("FORMA_SUBPIXEL_ORDER").ok();
    let xft_rgba = std::env::var("XFT_RGBA")
        .ok()
        .and_then(|v| crate::common::parse_subpixel_order_str(&v));
    let info = crate::common::resolve_display_subpixel_info(xft_rgba, explicit, env_val.as_deref());
    crate::common::apply_subpixel_order(backend, info)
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

    #[test]
    fn linux_appearance_state_deduplicates_and_bounds_fifo() {
        use forma_kernel::{ColorScheme, ContrastMode};

        use super::{LinuxAppearanceEvent, LinuxAppearanceState, MAX_APPEARANCE_EVENT_QUEUE};

        let mut st = LinuxAppearanceState::new();
        assert_eq!(st.current(), (None, None));
        assert_eq!(st.reduced_motion(), None);
        assert!(st.take_events().is_empty());

        assert!(st.record_color_scheme(ColorScheme::Dark));
        assert!(!st.record_color_scheme(ColorScheme::Dark));
        assert!(st.record_color_scheme(ColorScheme::Light));
        assert!(st.record_contrast(ContrastMode::Standard));
        assert!(!st.record_contrast(ContrastMode::Standard));
        assert!(st.record_contrast(ContrastMode::High));
        assert!(st.record_reduced_motion(true));
        assert!(!st.record_reduced_motion(true));
        assert_eq!(
            st.current(),
            (Some(ColorScheme::Light), Some(ContrastMode::High))
        );
        assert_eq!(st.reduced_motion(), Some(true));
        assert_eq!(
            st.take_events(),
            vec![
                LinuxAppearanceEvent::ColorSchemeChanged(ColorScheme::Dark),
                LinuxAppearanceEvent::ColorSchemeChanged(ColorScheme::Light),
                LinuxAppearanceEvent::ContrastModeChanged(ContrastMode::Standard),
                LinuxAppearanceEvent::ContrastModeChanged(ContrastMode::High),
                LinuxAppearanceEvent::ReducedMotionChanged(true),
            ]
        );
        assert!(st.take_events().is_empty());

        // Exceed FIFO cap and confirm oldest entries are dropped in order.
        for i in 0..(MAX_APPEARANCE_EVENT_QUEUE + 5) {
            let scheme = if i % 2 == 0 {
                ColorScheme::Dark
            } else {
                ColorScheme::Light
            };
            assert!(st.record_color_scheme(scheme));
        }
        let drained = st.take_events();
        assert_eq!(drained.len(), MAX_APPEARANCE_EVENT_QUEUE);
        // i=0..=260 (261 events): first 5 dropped (i=0..=4), so first retained is i=5 (Light), last is i=260 (Dark).
        assert_eq!(
            drained.first().copied(),
            Some(LinuxAppearanceEvent::ColorSchemeChanged(ColorScheme::Light))
        );
        assert_eq!(
            drained.last().copied(),
            Some(LinuxAppearanceEvent::ColorSchemeChanged(ColorScheme::Dark))
        );
    }
}
