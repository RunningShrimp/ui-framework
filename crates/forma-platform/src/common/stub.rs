//! 非目标平台空壳表面生成宏。
//!
//! 统一取代 `win32`/`linux`/`android`/`ios`/`harmonyos` 五处重复的 `mod stub`,
//! 保持各后端公开类型名、构造方法与 `CapabilityDenied` 错误语义完全一致。

/// `Debug + Default` wrapper for optional `Arc<dyn Bridge>` fields so user bridge
/// traits do not need a `: Debug` bound inside `unsupported_surface!`.
pub(crate) struct BridgeSlot<T: ?Sized>(Option<std::sync::Arc<T>>);

impl<T: ?Sized> Default for BridgeSlot<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: ?Sized> std::fmt::Debug for BridgeSlot<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() {
            "BridgeSlot(Some)"
        } else {
            "BridgeSlot(None)"
        })
    }
}

impl<T: ?Sized> BridgeSlot<T> {
    pub(crate) fn set(&mut self, bridge: Option<std::sync::Arc<T>>) {
        self.0 = bridge;
    }

    pub(crate) fn as_deref(&self) -> Option<&T> {
        self.0.as_deref()
    }
}

macro_rules! unsupported_surface {
    (
        $(#[$meta:meta])*
        pub struct $name:ident;
        ext: $ext:expr,
        reason: $reason:expr,
        $(impl_body: { $($inherent:tt)* })?
    ) => {
        $(#[$meta])*
        #[derive(Debug, Default)]
        pub struct $name;

        $crate::common::stub::unsupported_surface!(@traits $name, $ext, $reason);
        $(impl $name { $($inherent)* })?
    };
    (
        $(#[$meta:meta])*
        pub struct $name:ident { $($field:tt)* }
        ext: $ext:expr,
        reason: $reason:expr,
        skip_os_shell: true,
        $(impl_body: { $($inherent:tt)* })?
    ) => {
        $(#[$meta])*
        #[derive(Debug, Default)]
        pub struct $name { $($field)* }

        $crate::common::stub::unsupported_surface!(@traits_no_os_shell $name, $ext, $reason);
        $(impl $name { $($inherent)* })?
    };
    (
        $(#[$meta:meta])*
        pub struct $name:ident { $($field:tt)* }
        ext: $ext:expr,
        reason: $reason:expr,
        $(impl_body: { $($inherent:tt)* })?
    ) => {
        $(#[$meta])*
        #[derive(Debug, Default)]
        pub struct $name { $($field)* }

        $crate::common::stub::unsupported_surface!(@traits $name, $ext, $reason);
        $(impl $name { $($inherent)* })?
    };
    (@traits $name:ident, $ext:expr, $reason:expr) => {
        $crate::common::stub::unsupported_surface!(@traits_no_os_shell $name, $ext, $reason);
        impl $crate::shell::OsShell for $name {}
    };
    (@traits_no_os_shell $name:ident, $ext:expr, $reason:expr) => {
        /// 轮询间隔(空壳保留常量以便调用方编译)。
        pub const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(8);

        impl forma_runtime::Surface for $name {
            fn open(
                &mut self,
                _spec: &forma_runtime::WindowSpec,
            ) -> Result<forma_runtime::WindowId, forma_kernel::FormaError> {
                Err(forma_runtime::capability_denied($ext, $reason))
            }

            fn poll(&mut self) -> Vec<forma_runtime::ShellEvent> {
                Vec::new()
            }

            fn close(
                &mut self,
                _id: forma_runtime::WindowId,
            ) -> Result<(), forma_kernel::FormaError> {
                Err(forma_runtime::capability_denied($ext, $reason))
            }

            fn set_title(
                &mut self,
                _id: forma_runtime::WindowId,
                _title: &str,
            ) -> Result<(), forma_kernel::FormaError> {
                Err(forma_runtime::capability_denied($ext, $reason))
            }

            fn request_redraw(
                &mut self,
                _id: forma_runtime::WindowId,
            ) -> Result<(), forma_kernel::FormaError> {
                Err(forma_runtime::capability_denied($ext, $reason))
            }

            fn size(&self, _id: forma_runtime::WindowId) -> Option<forma_runtime::Size<f32>> {
                None
            }

            fn scale_factor(&self, _id: forma_runtime::WindowId) -> Option<f32> {
                None
            }

            fn is_open(&self, _id: forma_runtime::WindowId) -> bool {
                false
            }

            fn capabilities(&self) -> forma_runtime::PlatformCapabilities {
                forma_runtime::PlatformCapabilities::NONE
            }
        }

        impl forma_runtime::PresentTarget for $name {
            fn size(&self, _window: forma_runtime::WindowId) -> Option<forma_runtime::Size<f32>> {
                None
            }

            fn present_frame(
                &mut self,
                _window: forma_runtime::WindowId,
                _frame: forma_runtime::PresentFrame,
            ) -> Result<forma_runtime::PresentOutcome, forma_kernel::FormaError> {
                Err(forma_runtime::capability_denied($ext, $reason))
            }
        }
    };
}

pub(crate) use unsupported_surface;
