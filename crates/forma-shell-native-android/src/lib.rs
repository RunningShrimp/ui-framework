//! FormaUI Android 平台后端骨架(ADR-008;可行性见 PHASE-5-SHELL-M7.6-ANDROID-FEASIBILITY)。
//!
//! 分层:
//! - [`ffi`]:Android NDK 绑定的全部 `unsafe`(workspace 内第三个受控破例,与 native-macos /
//!   native-win32 同级);不引入 `jni`/`ndk` crate,直接声明所需 `extern "C"` 符号,链接
//!   `libandroid` / `liblog`(由 NDK 工具链在目标平台提供)。
//! - [`surface`]:安全逻辑——`Surface` 事件泵(ALooper/AInputQueue)、`PresentTarget` 帧提交
//!   (ANativeWindow lock/unlockAndPost;`WINDOW_FORMAT_RGBA_8888` 帧缓冲内存序即 RGBA,
//!   逐行直写不做通道互换)。
//!
//! 非 Android 目标编译为空壳(保证 workspace 跨平台构建)。
//!
//! 验证级别:E4 已含运行级腿(NDK 构建链 + AVD 真实输入,`scripts/check-android-run.sh`,
//! 见 PHASE-5-SHELL-M7.8-E4-RUN-E2E);本仓库 CI 不含该环境,运行级证据由脚本化取证归档、
//! 不进 CI 必过路径——CI 缺位不得表述为未验证,类型级门禁(`cargo check` + 宿主空壳测试)照常在 CI。

#![allow(unsafe_code)] // ADR-008:平台后端 ffi 是 workspace 内受控破例
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod damage;
mod keymap;

#[cfg(target_os = "android")]
mod ffi;
#[cfg(target_os = "android")]
mod host;
#[cfg(target_os = "android")]
mod surface;

#[cfg(target_os = "android")]
pub use surface::{AndroidSurface, POLL_INTERVAL};

#[cfg(not(target_os = "android"))]
pub use stub::{AndroidSurface, POLL_INTERVAL};

/// 本平台后端是否在当前目标可用(非 Android 目标编译为空壳)。
pub const PLATFORM_SUPPORTED: bool = cfg!(target_os = "android");

#[cfg(not(target_os = "android"))]
mod stub {
    use std::ffi::c_void;
    use std::time::Duration;

    use forma_kernel::{FormaError, PixelBuffer};
    use forma_layout::Size;
    use forma_shell::{PresentTarget, ShellEvent, Surface, WindowId, WindowSpec};

    /// 非 Android 目标的空壳表面(仅保证类型可达,调用一律失败)。
    #[derive(Debug, Default)]
    pub struct AndroidSurface;

    impl AndroidSurface {
        /// 空壳构造(非 Android 目标无 NDK 窗口系统)。
        #[must_use]
        pub fn new() -> Self {
            Self
        }

        /// 空壳挂接窗口:非 Android 目标无 `ANativeWindow`,返回错误。
        pub fn attach_window(&mut self, _window: *mut c_void) -> Result<(), FormaError> {
            Err(FormaError::InvalidOperation {
                reason: "Android 后端仅支持 target_os=android(+NDK)".to_owned(),
            })
        }
    }

    impl Surface for AndroidSurface {
        fn open(&mut self, _spec: &WindowSpec) -> Result<WindowId, FormaError> {
            Err(FormaError::InvalidOperation {
                reason: "Android 后端仅支持 target_os=android(+NDK)".to_owned(),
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

    impl PresentTarget for AndroidSurface {
        fn size(&self) -> (u16, u16) {
            (0, 0)
        }

        fn present(&mut self, _frame: &PixelBuffer) -> Result<(), FormaError> {
            Err(FormaError::InvalidOperation {
                reason: "Android 后端仅支持 target_os=android(+NDK)".to_owned(),
            })
        }
    }

    /// 轮询间隔(空壳保留常量以便调用方编译)。
    pub const POLL_INTERVAL: Duration = Duration::from_millis(8);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use crate::AndroidSurface;
    use forma_kernel::FormaError;
    use forma_shell::Surface;
    use forma_shell::WindowSpec;

    #[test]
    fn stub_attach_window_reports_invalid_operation() {
        let mut surface = AndroidSurface::new();
        let error = surface.attach_window(std::ptr::null_mut()).unwrap_err();
        assert!(matches!(error, FormaError::InvalidOperation { .. }));
    }

    #[test]
    fn stub_open_reports_invalid_operation() {
        let mut surface = AndroidSurface::new();
        let spec = WindowSpec::new("android-stub", 320, 240);
        let error = surface.open(&spec).unwrap_err();
        assert!(matches!(error, FormaError::InvalidOperation { .. }));
    }
}
