//! FormaUI Win32 平台后端(ADR-008;能力矩阵见 PHASE-5-SHELL-M7.4-PORTABILITY)。
//!
//! 分层:
//! - [`ffi`]:Win32 绑定的全部 `unsafe`(workspace 内第二个破例处,与 native-macos 同级);
//! - [`surface`]:安全逻辑——`Surface` 事件泵、`PresentTarget` 帧提交、WM_* 翻译。
//!
//! 非 Windows 目标编译为空壳(保证 workspace 跨平台构建)。

#![allow(unsafe_code)] // ADR-008:平台后端 ffi 是 workspace 内受控破例
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

#[cfg(windows)]
mod ffi;
#[cfg(windows)]
mod surface;

#[cfg(windows)]
pub use surface::{POLL_INTERVAL, Win32Surface};

#[cfg(not(windows))]
pub use stub::{POLL_INTERVAL, Win32Surface};

/// 本平台后端是否在当前目标可用(非 Windows 目标编译为空壳)。
pub const PLATFORM_SUPPORTED: bool = cfg!(windows);

#[cfg(not(windows))]
mod stub {
    use forma_kernel::FormaError;
    use forma_shell::{PresentTarget, ShellEvent, Surface, WindowId, WindowSpec};

    /// 非 Windows 目标的空壳表面(仅保证类型可达,调用一律失败)。
    #[derive(Debug, Default)]
    pub struct Win32Surface;

    impl Win32Surface {
        /// 空壳构造(非 Windows 目标无窗口系统)。
        #[must_use]
        pub fn new() -> Self {
            Self
        }
    }

    impl Surface for Win32Surface {
        fn open(&mut self, _spec: &WindowSpec) -> Result<WindowId, FormaError> {
            Err(FormaError::InvalidOperation {
                reason: "Win32 后端仅支持 Windows 目标".to_owned(),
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

        fn size(&self, _id: WindowId) -> Option<forma_layout::Size<f32>> {
            None
        }

        fn scale_factor(&self, _id: WindowId) -> Option<f32> {
            None
        }

        fn is_open(&self, _id: WindowId) -> bool {
            false
        }
    }

    impl PresentTarget for Win32Surface {
        fn size(&self) -> (u16, u16) {
            (0, 0)
        }

        fn present(&mut self, _frame: &forma_kernel::PixelBuffer) -> Result<(), FormaError> {
            Err(FormaError::InvalidOperation {
                reason: "Win32 后端仅支持 Windows 目标".to_owned(),
            })
        }
    }

    /// 轮询间隔(空壳保留常量以便调用方编译)。
    pub const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(8);
}
