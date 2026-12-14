//! FormaUI iOS 平台后端骨架(ADR-008;设计见 PHASE-5-SHELL-M7.7-E3-THREE-SHELLS)。
//!
//! 分层:
//! - [`ffi`]:CoreVideo 绑定的全部 `unsafe`(workspace 受控破例,与 native-macos/
//!   native-win32/native-android 同级);不引入 `objc2` crate,UIKit/ObjC 入口留在宿主 Swift。
//! - [`surface`]:安全逻辑——`Surface` 事件/生命周期、`PresentTarget` 帧提交
//!   (CVPixelBuffer lock/逐行 RGBA→BGRA/unlock,宿主把缓冲交给 CALayer.contents)。
//!
//! 非 iOS 目标编译为空壳(保证 workspace 跨平台构建)。
//!
//! 验证级别:类型级(ios 目标 `cargo check` + 宿主空壳测试);运行级需要 Xcode +
//! 真机/模拟器,本仓库 CI 不含该环境——不得把类型检查表述为运行证据。

#![allow(unsafe_code)] // ADR-008:平台后端 ffi 是 workspace 内受控破例
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod keymap;

#[cfg(target_os = "ios")]
mod ffi;
#[cfg(target_os = "ios")]
mod surface;

#[cfg(target_os = "ios")]
pub use surface::{IosSurface, POLL_INTERVAL};

#[cfg(not(target_os = "ios"))]
pub use stub::{IosSurface, POLL_INTERVAL};

/// 本平台后端是否在当前目标可用(非 iOS 目标编译为空壳)。
pub const PLATFORM_SUPPORTED: bool = cfg!(target_os = "ios");

#[cfg(not(target_os = "ios"))]
mod stub {
    use std::ffi::c_void;
    use std::time::Duration;

    use forma_kernel::{FormaError, PixelBuffer};
    use forma_layout::Size;
    use forma_shell::{PresentTarget, ShellEvent, Surface, WindowId, WindowSpec};

    /// 非 iOS 目标的空壳表面(仅保证类型可达,调用一律失败)。
    #[derive(Debug, Default)]
    pub struct IosSurface;

    impl IosSurface {
        /// 空壳构造(非 iOS 目标无 UIKit/CoreVideo 窗口系统)。
        #[must_use]
        pub fn new() -> Self {
            Self
        }

        /// 空壳挂接层:非 iOS 目标无 `CALayer`,返回错误。
        pub fn attach_layer(&mut self, _layer: *mut c_void) -> Result<(), FormaError> {
            Err(FormaError::InvalidOperation {
                reason: "iOS 后端仅支持 target_os=ios(+Xcode 工程)".to_owned(),
            })
        }
    }

    impl Surface for IosSurface {
        fn open(&mut self, _spec: &WindowSpec) -> Result<WindowId, FormaError> {
            Err(FormaError::InvalidOperation {
                reason: "iOS 后端仅支持 target_os=ios(+Xcode 工程)".to_owned(),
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

    impl PresentTarget for IosSurface {
        fn size(&self) -> (u16, u16) {
            (0, 0)
        }

        fn present(&mut self, _frame: &PixelBuffer) -> Result<(), FormaError> {
            Err(FormaError::InvalidOperation {
                reason: "iOS 后端仅支持 target_os=ios(+Xcode 工程)".to_owned(),
            })
        }
    }

    /// 轮询间隔(空壳保留常量以便调用方编译)。
    pub const POLL_INTERVAL: Duration = Duration::from_millis(8);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use crate::IosSurface;
    use forma_kernel::FormaError;
    use forma_shell::Surface;
    use forma_shell::WindowSpec;

    #[test]
    fn stub_attach_layer_reports_invalid_operation() {
        let mut surface = IosSurface::new();
        let error = surface.attach_layer(std::ptr::null_mut()).unwrap_err();
        assert!(matches!(error, FormaError::InvalidOperation { .. }));
    }

    #[test]
    fn stub_open_reports_invalid_operation() {
        let mut surface = IosSurface::new();
        let spec = WindowSpec::new("ios-stub", 320, 240);
        let error = surface.open(&spec).unwrap_err();
        assert!(matches!(error, FormaError::InvalidOperation { .. }));
    }
}
