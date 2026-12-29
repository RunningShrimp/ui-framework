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
    use forma_kernel::{FormaError, NativeBackdrop};
    use forma_runtime::{WindowId, capability_denied};

    const EXT: &str = "shell.win32";
    const REASON: &str = "Win32 后端仅支持 Windows 目标";

    crate::common::stub::unsupported_surface! {
        /// 非 Windows 目标的空壳表面(与目标 OS 签名完全一致,调用返回 `CapabilityDenied`)。
        pub struct Win32Surface;
        ext: EXT,
        reason: REASON,
        impl_body: {
            /// 空壳构造(与 Windows 签名一致: `Result<Self, FormaError>`)。
            ///
            /// # Errors
            /// 非 Windows 目标恒返回 [`FormaError::CapabilityDenied`]。
            pub fn new() -> Result<Self, FormaError> {
                Err(capability_denied(EXT, REASON))
            }

            /// 空壳 DWM 背景材质设置。
            ///
            /// # Errors
            /// 非 Windows 目标恒返回 [`FormaError::CapabilityDenied`]。
            pub fn set_backdrop(
                &self,
                _window: WindowId,
                _backdrop: NativeBackdrop,
            ) -> Result<(), FormaError> {
                Err(capability_denied(EXT, REASON))
            }

            /// 空壳 DWM 深色标题栏设置。
            ///
            /// # Errors
            /// 非 Windows 目标恒返回 [`FormaError::CapabilityDenied`]。
            pub fn set_dark_titlebar(&self, _window: WindowId, _dark: bool) -> Result<(), FormaError> {
                Err(capability_denied(EXT, REASON))
            }
        }
    }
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
        assert!(matches!(
            s.set_backdrop(WindowId(1), forma_kernel::NativeBackdrop::Mica),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            s.set_dark_titlebar(WindowId(1), true),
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
