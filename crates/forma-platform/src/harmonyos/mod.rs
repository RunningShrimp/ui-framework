//! FormaUI 鸿蒙(HarmonyOS Mobile & PC 2in1)平台后端(ADR-008 / `SPEC-04-R2`)。
//!
//! 分层:
//! - [`ffi`]:OHOS NativeWindow capi 绑定的全部 `unsafe`(ADR-008 受控破例);
//! - [`framebuffer`]:按 stride 拷贝 RGBA8 像素与 `HarmonyFormFactor::{Mobile, Pc2In1}` 能力配置;
//! - [`surface`]:安全逻辑——`Surface` 事件/生命周期、`present()` 真实写缓冲与 `fence_fd` 管理;
//! - [`keymap`]:OHOS KeyCode → `Option<NativeKey>` 纯映射(未知键返回 `None`)。
//!
//! 非 ohos 目标编译为空壳,签名与目标 OS 保持一致,未实现能力返回
//! [`forma_kernel::FormaError::CapabilityDenied`]。

pub mod framebuffer;
pub mod keymap;
pub mod stage;

#[cfg(all(target_os = "linux", target_env = "ohos"))]
mod ffi;
#[cfg(all(target_os = "linux", target_env = "ohos"))]
mod surface;

pub use framebuffer::{HarmonyFormFactor, copy_rgba_rows_by_stride};
pub use stage::{
    HarmonyAccessibilityBridge, HarmonyAccessibilityNode, HarmonyAvoidArea,
    HarmonyContinuityPacket, HarmonyImeBridge, HarmonySafeInsets, HarmonySurfaceHolder,
    HarmonySurfaceHolderState, TitlebarAvoidRect,
};

#[cfg(all(target_os = "linux", target_env = "ohos"))]
pub use ffi::{OHNativeWindow, window_handle_from_raw};
#[cfg(all(target_os = "linux", target_env = "ohos"))]
pub use surface::{HarmonyosSurface, POLL_INTERVAL};

#[cfg(not(all(target_os = "linux", target_env = "ohos")))]
pub use stub::{HarmonyosSurface, POLL_INTERVAL};

/// 本平台后端是否在当前目标可用(非 ohos 目标编译为空壳)。
pub const PLATFORM_SUPPORTED: bool = cfg!(all(target_os = "linux", target_env = "ohos"));

#[cfg(not(all(target_os = "linux", target_env = "ohos")))]
mod stub {
    use std::time::Duration;

    use forma_kernel::FormaError;
    use forma_layout::Size;
    use forma_runtime::{
        PlatformCapabilities, PresentFrame, PresentOutcome, PresentTarget, ShellEvent, Surface,
        WindowId, WindowSpec, capability_denied,
    };

    use crate::OpaqueWindowHandle;

    use crate::harmonyos::framebuffer::HarmonyFormFactor;

    const EXT: &str = "shell.harmonyos";
    const REASON: &str = "鸿蒙后端仅支持 ohos 目标(aarch64-unknown-linux-ohos)";

    /// 非 ohos 目标的空壳表面(与目标 OS 签名一致,调用返回 `CapabilityDenied`)。
    #[derive(Debug, Default)]
    pub struct HarmonyosSurface {
        form_factor: HarmonyFormFactor,
    }

    impl HarmonyosSurface {
        /// 空壳构造(默认 `Mobile` 形态)。
        #[must_use]
        pub fn new() -> Self {
            Self::with_form_factor(HarmonyFormFactor::Mobile)
        }

        /// 空壳按形态构造(`Mobile` 或 `Pc2In1`)。
        #[must_use]
        pub fn with_form_factor(form_factor: HarmonyFormFactor) -> Self {
            Self { form_factor }
        }

        /// 当前形态。
        #[must_use]
        pub const fn form_factor(&self) -> HarmonyFormFactor {
            self.form_factor
        }

        /// 空壳挂接窗口:返回 `CapabilityDenied`。
        ///
        /// # Errors
        /// 恒返回 [`FormaError::CapabilityDenied`]。
        pub fn attach_window(&mut self, _window: OpaqueWindowHandle) -> Result<(), FormaError> {
            Err(capability_denied(EXT, REASON))
        }
    }

    impl Surface for HarmonyosSurface {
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

    impl PresentTarget for HarmonyosSurface {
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

    #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
    #[test]
    fn platform_capabilities_never_fake_ok() {
        use forma_kernel::{FormaError, PixelBuffer};
        use forma_runtime::{PresentFrame, PresentTarget, Surface, WindowId, WindowSpec};

        use crate::OpaqueWindowHandle;

        let mut s = crate::harmonyos::HarmonyosSurface::new();
        assert!(s.capabilities().is_empty());
        let win = OpaqueWindowHandle::from_raw_addr(0x1000).unwrap();
        assert!(matches!(
            s.attach_window(win),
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
