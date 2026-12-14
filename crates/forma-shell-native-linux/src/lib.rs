//! FormaUI Linux 桌面(GNOME/GTK4)窗口后端骨架(ADR-008;设计见
//! PHASE-5-SHELL-M7.7-E3-THREE-SHELLS)。
//!
//! 分层:
//! - [`ffi`]:GTK4 绑定的全部 `unsafe`(workspace 受控破例),仅 `gtk-ffi` feature
//!   下编译;签名经 GTK4 文档核对,不引入 gtk-rs 系 crate。
//! - [`surface`]:安全逻辑——`Surface` 事件/生命周期;`PresentTarget::present`
//!   显式返回错误(GdkMemoryTexture 管线未核实,接入留 E4/E7)。
//! - [`keymap`]:GDK 键值 → [`NativeKey`] 纯映射,任意宿主可测。
//!
//! 默认(feature 关闭)与非 Linux 目标编译为空壳:podman/CI `cargo test` 不链接
//! GTK(链接 GTK 需目标机 GTK dev 库,属运行级环境)。
//!
//! 验证级别:类型级(`cargo check --features gtk-ffi` 不链接 + 宿主空壳/keymap 测试);
//! 运行级需要 GNOME 桌面 + GTK4 dev(E4/E7)——不得把类型检查表述为运行证据。

#![allow(unsafe_code)] // ADR-008:平台后端 ffi 是 workspace 内受控破例
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod keymap;

#[cfg(all(target_os = "linux", feature = "gtk-ffi"))]
mod ffi;
#[cfg(all(target_os = "linux", feature = "gtk-ffi"))]
mod surface;

#[cfg(all(target_os = "linux", feature = "gtk-ffi"))]
pub use surface::{LinuxSurface, POLL_INTERVAL};

#[cfg(not(all(target_os = "linux", feature = "gtk-ffi")))]
pub use stub::{LinuxSurface, POLL_INTERVAL};

/// 本平台后端是否在当前目标可用(非 Linux 或未启用 `gtk-ffi` 时为空壳)。
pub const PLATFORM_SUPPORTED: bool = cfg!(all(target_os = "linux", feature = "gtk-ffi"));

#[cfg(not(all(target_os = "linux", feature = "gtk-ffi")))]
mod stub {
    use std::ffi::c_void;
    use std::time::Duration;

    use forma_kernel::{FormaError, PixelBuffer};
    use forma_layout::Size;
    use forma_shell::{PresentTarget, ShellEvent, Surface, WindowId, WindowSpec};

    /// 默认空壳表面(仅保证类型可达,调用一律失败)。
    #[derive(Debug, Default)]
    pub struct LinuxSurface;

    impl LinuxSurface {
        /// 空壳构造(空壳下无 GTK 窗口系统)。
        #[must_use]
        pub fn new() -> Self {
            Self
        }

        /// 空壳挂接窗口:返回错误。
        pub fn attach_window(&mut self, _widget: *mut c_void) -> Result<(), FormaError> {
            Err(FormaError::InvalidOperation {
                reason: "Linux 后端需 target_os=linux 且启用 gtk-ffi feature".to_owned(),
            })
        }
    }

    impl Surface for LinuxSurface {
        fn open(&mut self, _spec: &WindowSpec) -> Result<WindowId, FormaError> {
            Err(FormaError::InvalidOperation {
                reason: "Linux 后端需 target_os=linux 且启用 gtk-ffi feature".to_owned(),
            })
        }

        fn poll(&mut self) -> Vec<ShellEvent> {
            Vec::new()
        }

        fn close(&mut self, _id: WindowId) -> Result<(), FormaError> {
            Ok(())
        }

        fn set_title(&mut self, _id: WindowId, _title: &str) -> Result<(), FormaError> {
            Ok(())
        }

        fn request_redraw(&mut self, _id: WindowId) -> Result<(), FormaError> {
            Ok(())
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
    }

    impl PresentTarget for LinuxSurface {
        fn size(&self) -> (u16, u16) {
            (0, 0)
        }

        fn present(&mut self, _frame: &PixelBuffer) -> Result<(), FormaError> {
            Err(FormaError::InvalidOperation {
                reason: "Linux 后端需 target_os=linux 且启用 gtk-ffi feature".to_owned(),
            })
        }
    }

    /// 轮询间隔(空壳保留常量以便调用方编译)。
    pub const POLL_INTERVAL: Duration = Duration::from_millis(8);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use crate::LinuxSurface;
    use forma_kernel::FormaError;
    use forma_shell::Surface;
    use forma_shell::WindowSpec;

    #[test]
    fn stub_attach_window_reports_invalid_operation() {
        let mut surface = LinuxSurface::new();
        let error = surface.attach_window(std::ptr::null_mut()).unwrap_err();
        assert!(matches!(error, FormaError::InvalidOperation { .. }));
    }

    #[test]
    fn stub_open_reports_invalid_operation() {
        let mut surface = LinuxSurface::new();
        let spec = WindowSpec::new("linux-stub", 320, 240);
        let error = surface.open(&spec).unwrap_err();
        assert!(matches!(error, FormaError::InvalidOperation { .. }));
    }
}
