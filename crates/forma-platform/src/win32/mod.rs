//! FormaUI Win32 平台后端(ADR-008;能力矩阵见 `SPEC-04-R2`)。
//!
//! 分层:
//! - [`ffi`]:Win32 绑定的全部 `unsafe`(ADR-008 受控破例);
//! - [`decode`]:有符号坐标解包与 UTF-16 代理对增量解码(全平台可测);
//! - [`surface`]:安全逻辑——`Surface` 事件泵、`PresentTarget` 帧提交、WM_* 翻译。
//!
//! 非 Windows 目标编译为空壳,签名与目标 OS 保持完全一致,未实现能力一律返回
//! [`forma_kernel::FormaError::CapabilityDenied`]。

pub mod decode;

#[cfg(windows)]
mod ffi;
#[cfg(windows)]
mod surface;

pub use decode::{Utf16CharDecoder, signed_hiword, signed_loword};

#[cfg(windows)]
pub use surface::{POLL_INTERVAL, Win32Surface};

#[cfg(not(windows))]
pub use stub::{POLL_INTERVAL, Win32Surface};

/// 本平台后端是否在当前目标可用(非 Windows 目标编译为空壳)。
pub const PLATFORM_SUPPORTED: bool = cfg!(windows);

#[cfg(not(windows))]
mod stub {
    use forma_kernel::FormaError;
    use forma_layout::Size;
    use forma_runtime::{
        PlatformCapabilities, PresentFrame, PresentOutcome, PresentTarget, ShellEvent, Surface,
        WindowId, WindowSpec, capability_denied,
    };

    const EXT: &str = "shell.win32";
    const REASON: &str = "Win32 后端仅支持 Windows 目标";

    /// 非 Windows 目标的空壳表面(与目标 OS 签名完全一致,调用返回 `CapabilityDenied`)。
    #[derive(Debug, Default)]
    pub struct Win32Surface;

    impl Win32Surface {
        /// 空壳构造(与 Windows 签名一致: `Result<Self, FormaError>`)。
        ///
        /// # Errors
        /// 非 Windows 目标恒返回 [`FormaError::CapabilityDenied`]。
        pub fn new() -> Result<Self, FormaError> {
            Err(capability_denied(EXT, REASON))
        }
    }

    impl Surface for Win32Surface {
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

    impl PresentTarget for Win32Surface {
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
    pub const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(8);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    #[cfg(not(windows))]
    #[test]
    fn platform_capabilities_never_fake_ok() {
        use forma_kernel::{FormaError, PixelBuffer};
        use forma_runtime::{PresentFrame, PresentTarget, Surface, WindowId, WindowSpec};

        assert!(matches!(
            crate::win32::Win32Surface::new(),
            Err(FormaError::CapabilityDenied { .. })
        ));
        let mut s = crate::win32::Win32Surface;
        assert!(s.capabilities().is_empty());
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
