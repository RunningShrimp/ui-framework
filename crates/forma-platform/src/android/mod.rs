//! FormaUI Android 平台后端(ADR-008 / `SPEC-04-R2`)。
//!
//! 分层:
//! - [`ffi`]:Android NDK 绑定的全部 `unsafe`(ADR-008 受控破例);
//! - [`lifecycle`]:`APP_CMD_TERM_WINDOW → INIT_WINDOW` 窗口绑定状态机(防 UAF,全平台可测);
//! - [`surface`]:安全逻辑——`Surface` 事件泵(`AInputQueue_getEvent`/`finishEvent`)、
//!   `PresentTarget` 帧提交(`in_out_dirty` + `stride` 容量校验);
//! - [`keymap`]:Android keycode → `Option<NativeKey>` 纯映射(未知键返回 `None`)。
//!
//! 非 Android 目标编译为空壳,签名与目标 OS 保持一致,未实现能力返回
//! [`forma_kernel::FormaError::CapabilityDenied`]。

mod damage;
/// Android 按键码映射(供 `examples/android-e2e` 与测试复用)。
pub mod keymap;
/// Android 窗口生命周期绑定状态机(防 `TERM_WINDOW → INIT_WINDOW` UAF)。
pub mod lifecycle;

#[cfg(any(target_os = "android", test))]
/// Android NDK 绑定(仅 `target_os = "android"` 与单元测试编译)。
mod ffi;
#[cfg(target_os = "android")]
mod surface;

#[cfg(target_os = "android")]
pub use ffi::{AInputQueue, ANativeWindow, input_queue_handle_from_raw, window_handle_from_raw};
pub use lifecycle::{LifecycleAction, WindowLifecycleState};

#[cfg(target_os = "android")]
pub use surface::{AndroidSurface, POLL_INTERVAL};

#[cfg(not(target_os = "android"))]
pub use stub::{AndroidSurface, POLL_INTERVAL};

/// 本平台后端是否在当前目标可用(非 Android 目标编译为空壳)。
pub const PLATFORM_SUPPORTED: bool = cfg!(target_os = "android");

#[cfg(not(target_os = "android"))]
mod stub {
    use std::time::Duration;

    use forma_kernel::FormaError;
    use forma_layout::Size;
    use forma_runtime::{
        PlatformCapabilities, PresentFrame, PresentOutcome, PresentTarget, ShellEvent, Surface,
        WindowId, WindowSpec, capability_denied,
    };

    use crate::{OpaqueInputQueueHandle, OpaqueWindowHandle};

    const EXT: &str = "shell.android";
    const REASON: &str = "Android 后端仅支持 target_os=android(+NDK)";

    /// 非 Android 目标的空壳表面(与目标 OS 签名一致,调用返回 `CapabilityDenied`)。
    #[derive(Debug, Default)]
    pub struct AndroidSurface;

    impl AndroidSurface {
        /// 空壳构造。
        #[must_use]
        pub fn new() -> Self {
            Self
        }

        /// 空壳挂接窗口:返回 `CapabilityDenied`。
        ///
        /// # Errors
        /// 恒返回 [`FormaError::CapabilityDenied`]。
        pub fn attach_window(&mut self, _window: OpaqueWindowHandle) -> Result<(), FormaError> {
            Err(capability_denied(EXT, REASON))
        }

        /// 空壳挂接输入队列:返回 `CapabilityDenied`。
        ///
        /// # Errors
        /// 恒返回 [`FormaError::CapabilityDenied`]。
        pub fn attach_input_queue(
            &mut self,
            _queue: OpaqueInputQueueHandle,
        ) -> Result<(), FormaError> {
            Err(capability_denied(EXT, REASON))
        }
    }

    impl Surface for AndroidSurface {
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

    impl PresentTarget for AndroidSurface {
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

    #[cfg(not(target_os = "android"))]
    #[test]
    fn platform_capabilities_never_fake_ok() {
        use forma_kernel::{FormaError, PixelBuffer};
        use forma_runtime::{PresentFrame, PresentTarget, Surface, WindowId, WindowSpec};

        use crate::{OpaqueInputQueueHandle, OpaqueWindowHandle};

        let mut s = crate::android::AndroidSurface::new();
        assert!(s.capabilities().is_empty());
        let win = OpaqueWindowHandle::from_raw_addr(0x1000).unwrap();
        let queue = OpaqueInputQueueHandle::from_raw_addr(0x2000).unwrap();
        assert!(matches!(
            s.attach_window(win),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            s.attach_input_queue(queue),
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
