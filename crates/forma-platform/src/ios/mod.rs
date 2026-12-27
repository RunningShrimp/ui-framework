//! FormaUI iOS 平台后端(ADR-008 / `SPEC-04-R2`)。
//!
//! 分层:
//! - [`ffi`]:CoreVideo/CoreFoundation 绑定的全部 `unsafe`(ADR-008 受控破例);
//! - [`surface`]:安全逻辑——`Surface` 事件/生命周期、`IOSurface`-backed `CVPixelBuffer`
//!   呈现(成对 `CVPixelBufferRelease`,杜绝泄漏);
//! - [`keymap`]:`UIKeyboardHIDUsage` → `Option<NativeKey>` 纯映射(未知键返回 `None`)。
//!
//! 非 iOS 目标编译为空壳,签名与目标 OS 保持一致,未实现能力返回
//! [`forma_kernel::FormaError::CapabilityDenied`]。

pub mod keymap;

#[cfg(target_os = "ios")]
mod ffi;
#[cfg(target_os = "ios")]
mod surface;

#[cfg(target_os = "ios")]
pub use ffi::layer_handle_from_raw;
#[cfg(target_os = "ios")]
pub use surface::{IosSurface, POLL_INTERVAL};

#[cfg(not(target_os = "ios"))]
pub use stub::{IosSurface, POLL_INTERVAL};

/// 本平台后端是否在当前目标可用(非 iOS 目标编译为空壳)。
pub const PLATFORM_SUPPORTED: bool = cfg!(target_os = "ios");

#[cfg(not(target_os = "ios"))]
mod stub {
    use forma_kernel::FormaError;
    use forma_runtime::capability_denied;

    use crate::{OpaqueBufferHandle, OpaqueLayerHandle};

    const EXT: &str = "shell.ios";
    const REASON: &str = "iOS 后端仅支持 target_os=ios(+Xcode 工程)";

    crate::common::stub::unsupported_surface! {
        /// 非 iOS 目标的空壳表面(与目标 OS 签名一致,调用返回 `CapabilityDenied`)。
        pub struct IosSurface;
        ext: EXT,
        reason: REASON,
        impl_body: {
            /// 空壳构造。
            #[must_use]
            pub fn new() -> Self {
                Self
            }

            /// 空壳挂接层:返回 `CapabilityDenied`。
            ///
            /// # Errors
            /// 恒返回 [`FormaError::CapabilityDenied`]。
            pub fn attach_layer(&mut self, _layer: OpaqueLayerHandle) -> Result<(), FormaError> {
                Err(capability_denied(EXT, REASON))
            }

            /// 空壳像素缓冲句柄(恒 `None`)。
            #[must_use]
            pub fn pixel_buffer(&self) -> Option<OpaqueBufferHandle> {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn platform_capabilities_never_fake_ok() {
        use forma_kernel::{FormaError, PixelBuffer};
        use forma_runtime::{PresentFrame, PresentTarget, Surface, WindowId, WindowSpec};

        use crate::OpaqueLayerHandle;

        let mut s = crate::ios::IosSurface::new();
        assert!(s.capabilities().is_empty());
        let layer = OpaqueLayerHandle::from_raw_addr(0x1000).unwrap();
        assert!(matches!(
            s.attach_layer(layer),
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
