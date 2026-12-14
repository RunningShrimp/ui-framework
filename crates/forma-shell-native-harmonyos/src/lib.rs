//! FormaUI 鸿蒙(HarmonyOS)平台后端骨架(ADR-008;设计见 PHASE-5-SHELL-M7.7-E3-THREE-SHELLS)。
//!
//! 分层:
//! - [`ffi`]:OHOS NativeWindow capi 绑定的全部 `unsafe`(workspace 受控破例,与
//!   native-macos/native-win32/native-android/native-ios 同级);`OHNativeWindowBuffer`
//!   保持不透明类型(结构体展开未核实)。
//! - [`surface`]:安全逻辑——`Surface` 事件/生命周期、`PresentTarget` 的
//!   RequestBuffer→FlushBuffer 提交链。
//! - [`keymap`]:OHOS KeyCode → [`NativeKey`] 纯映射,任意宿主可测。
//!
//! 移动与 2in1(PC)共用本 crate(验收计划 §10 :288 假设;ohos 目标 =
//! `target_os = "linux" && target_env = "ohos"`,已 rustc --print cfg 实测)。
//! 非 ohos 目标编译为空壳(保证 workspace 跨平台构建)。
//!
//! 验证级别:类型级(ohos 目标 `cargo check` + 宿主空壳测试);运行级需要 DevEco
//! 工程 + XComponent 宿主与模拟器/真机(E4/E7)——不得把类型检查表述为运行证据。

#![allow(unsafe_code)] // ADR-008:平台后端 ffi 是 workspace 内受控破例
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod keymap;

#[cfg(all(target_os = "linux", target_env = "ohos"))]
mod ffi;
#[cfg(all(target_os = "linux", target_env = "ohos"))]
mod surface;

#[cfg(all(target_os = "linux", target_env = "ohos"))]
pub use surface::{HarmonyosSurface, POLL_INTERVAL};

#[cfg(not(all(target_os = "linux", target_env = "ohos")))]
pub use stub::{HarmonyosSurface, POLL_INTERVAL};

/// 本平台后端是否在当前目标可用(非 ohos 目标编译为空壳)。
pub const PLATFORM_SUPPORTED: bool = cfg!(all(target_os = "linux", target_env = "ohos"));

#[cfg(not(all(target_os = "linux", target_env = "ohos")))]
mod stub {
    use std::ffi::c_void;
    use std::time::Duration;

    use forma_kernel::{FormaError, PixelBuffer};
    use forma_layout::Size;
    use forma_shell::{PresentTarget, ShellEvent, Surface, WindowId, WindowSpec};

    /// 非 ohos 目标的空壳表面(仅保证类型可达,调用一律失败)。
    #[derive(Debug, Default)]
    pub struct HarmonyosSurface;

    impl HarmonyosSurface {
        /// 空壳构造(非 ohos 目标无 OHOS NativeWindow)。
        #[must_use]
        pub fn new() -> Self {
            Self
        }

        /// 空壳挂接窗口:非 ohos 目标无 `OHNativeWindow`,返回错误。
        pub fn attach_window(&mut self, _window: *mut c_void) -> Result<(), FormaError> {
            Err(FormaError::InvalidOperation {
                reason: "鸿蒙后端仅支持 ohos 目标(aarch64-unknown-linux-ohos)".to_owned(),
            })
        }
    }

    impl Surface for HarmonyosSurface {
        fn open(&mut self, _spec: &WindowSpec) -> Result<WindowId, FormaError> {
            Err(FormaError::InvalidOperation {
                reason: "鸿蒙后端仅支持 ohos 目标(aarch64-unknown-linux-ohos)".to_owned(),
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

    impl PresentTarget for HarmonyosSurface {
        fn size(&self) -> (u16, u16) {
            (0, 0)
        }

        fn present(&mut self, _frame: &PixelBuffer) -> Result<(), FormaError> {
            Err(FormaError::InvalidOperation {
                reason: "鸿蒙后端仅支持 ohos 目标(aarch64-unknown-linux-ohos)".to_owned(),
            })
        }
    }

    /// 轮询间隔(空壳保留常量以便调用方编译)。
    pub const POLL_INTERVAL: Duration = Duration::from_millis(8);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use crate::HarmonyosSurface;
    use forma_kernel::FormaError;
    use forma_shell::Surface;
    use forma_shell::WindowSpec;

    #[test]
    fn stub_attach_window_reports_invalid_operation() {
        let mut surface = HarmonyosSurface::new();
        let error = surface.attach_window(std::ptr::null_mut()).unwrap_err();
        assert!(matches!(error, FormaError::InvalidOperation { .. }));
    }

    #[test]
    fn stub_open_reports_invalid_operation() {
        let mut surface = HarmonyosSurface::new();
        let spec = WindowSpec::new("harmonyos-stub", 320, 240);
        let error = surface.open(&spec).unwrap_err();
        assert!(matches!(error, FormaError::InvalidOperation { .. }));
    }
}
