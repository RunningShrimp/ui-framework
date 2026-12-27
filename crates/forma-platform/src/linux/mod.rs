//! FormaUI Linux 桌面(GNOME/GTK4)窗口后端(ADR-008 / `SPEC-04-R2`)。
//!
//! 分层:
//! - [`ffi`]:GTK4 与嵌入式 Linux fbdev/evdev 绑定的全部 `unsafe`(ADR-008 受控破例),
//!   仅 `target_os = "linux"` 且启用 `gtk` / `gtk-ffi` / `fbdev` feature 时编译;
//! - [`surface`]:安全逻辑——`Surface` 事件/生命周期、`GdkMemoryTexture` + `GtkPicture` 呈现;
//! - [`fbdev`]:零 `unsafe` 嵌入式 Linux `/dev/fb0` 像素转换与 `evdev` 输入解码(全平台可测);
//! - [`keymap`]:GDK 键值 → `Option<NativeKey>` 纯映射(未知键返回 `None`)。
//!
//! 非 Linux 或未启用 feature 时编译为空壳,签名与目标 OS 保持一致,未实现能力返回
//! [`forma_kernel::FormaError::CapabilityDenied`]。

pub mod fbdev;
pub mod keymap;

#[cfg(all(
    target_os = "linux",
    any(feature = "gtk", feature = "gtk-ffi", feature = "fbdev")
))]
mod ffi;
#[cfg(all(target_os = "linux", any(feature = "gtk", feature = "gtk-ffi")))]
mod surface;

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

#[cfg(not(all(target_os = "linux", any(feature = "gtk", feature = "gtk-ffi"))))]
mod stub {
    use std::time::Duration;

    use forma_kernel::FormaError;
    use forma_layout::Size;
    use forma_runtime::{
        PlatformCapabilities, PresentFrame, PresentOutcome, PresentTarget, ShellEvent, Surface,
        WindowId, WindowSpec, capability_denied,
    };

    use crate::OpaqueWindowHandle;

    const EXT: &str = "shell.linux";
    const REASON: &str = "Linux 后端需 target_os=linux 且启用 gtk feature";

    /// 默认空壳表面(与目标 OS 签名一致,调用返回 `CapabilityDenied`)。
    #[derive(Debug, Default)]
    pub struct LinuxSurface;

    impl LinuxSurface {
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

    impl Surface for LinuxSurface {
        fn open(&mut self, _spec: &WindowSpec) -> Result<WindowId, FormaError> {
            Err(capability_denied(EXT, REASON))
        }

        fn poll(&mut self) -> Vec<ShellEvent> {
            Vec::new()
        }

        fn close(&mut self, _id: WindowId) -> Result<(), FormaError> {
            Err(capability_denied(EXT, REASON))
        }

        fn set_title(&mut self, _id: WindowId, _title: &str) -> Result<(), FormaError> {
            Err(capability_denied(EXT, REASON))
        }

        fn request_redraw(&mut self, _id: WindowId) -> Result<(), FormaError> {
            Err(capability_denied(EXT, REASON))
        }

        fn size(&self, _id: WindowId) -> Option<Size<f32>> {
            None
        }

        fn scale_factor(&self, _id: WindowId) -> Option<f32> {
            None
        }

        fn is_open(&self, _id: WindowId) -> bool {
            false
        }

        fn capabilities(&self) -> PlatformCapabilities {
            PlatformCapabilities::NONE
        }
    }

    impl PresentTarget for LinuxSurface {
        fn size(&self, _window: WindowId) -> Option<Size<f32>> {
            None
        }

        fn present_frame(
            &mut self,
            _window: WindowId,
            _frame: PresentFrame,
        ) -> Result<PresentOutcome, FormaError> {
            Err(capability_denied(EXT, REASON))
        }
    }

    /// 轮询间隔(空壳保留常量以便调用方编译)。
    pub const POLL_INTERVAL: Duration = Duration::from_millis(8);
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
    }
}
