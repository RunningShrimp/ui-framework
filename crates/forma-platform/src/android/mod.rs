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
/// Android `SurfaceTexture` / `AHardwareBuffer` hybrid host (`SPEC-V4-06-R1`).
#[cfg(not(target_arch = "wasm32"))]
pub mod hybrid;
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
pub use lifecycle::{
    AndroidAxElement, AndroidClipboardBridge, AndroidEditorBuffer, AndroidEnvironmentEvent,
    AndroidSafeInsets, LifecycleAction, MAX_ANDROID_DPR, MAX_ANDROID_EDITOR_UTF16_UNITS,
    MAX_ANDROID_EVENT_QUEUE, MIN_ANDROID_DPR, WindowLifecycleState,
    apply_android_environment_events, sanitize_display_density,
};

#[cfg(target_os = "android")]
pub use surface::{AndroidSurface, POLL_INTERVAL};

#[cfg(not(target_os = "android"))]
pub use stub::{AndroidSurface, POLL_INTERVAL};

/// 本平台后端是否在当前目标可用(非 Android 目标编译为空壳)。
pub const PLATFORM_SUPPORTED: bool = cfg!(target_os = "android");

/// 查询 Android 系统区域（`__system_property_get` → POSIX env → `"en-US"`）。
#[must_use]
pub fn query_system_locale() -> String {
    #[cfg(target_os = "android")]
    {
        if let Some(raw) = ffi::query_system_locale()
            && let Some(tag) = crate::common::locale::normalize_bcp47_tag(&raw)
        {
            return tag;
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Some(env_tag) = crate::common::locale::query_posix_env_locale() {
            return env_tag;
        }
    }
    crate::common::locale::FALLBACK_LOCALE.to_owned()
}

#[cfg(not(target_os = "android"))]
mod stub {
    use forma_kernel::FormaError;
    use forma_runtime::capability_denied;

    use crate::{OpaqueInputQueueHandle, OpaqueWindowHandle};

    const EXT: &str = "shell.android";
    const REASON: &str = "Android 后端仅支持 target_os=android(+NDK)";

    crate::common::stub::unsupported_surface! {
        /// 非 Android 目标的空壳表面(与目标 OS 签名一致,调用返回 `CapabilityDenied`)。
        pub struct AndroidSurface {
            clipboard_bridge:
                crate::common::stub::BridgeSlot<dyn crate::android::AndroidClipboardBridge>,
            permission_bridge:
                crate::common::stub::BridgeSlot<dyn crate::shell::OsPermissionBridge>,
            pending_shell_events: std::collections::VecDeque<crate::shell::ShellEvent>,
        }
        ext: EXT,
        reason: REASON,
        skip_os_shell: true,
        impl_body: {
            /// 空壳构造。
            #[must_use]
            pub fn new() -> Self {
                Self::default()
            }

            /// Install or clear an optional JNI/host permission callback bridge (`SPEC-V6-04-R6`).
            pub fn set_permission_bridge(
                &mut self,
                bridge: Option<std::sync::Arc<dyn crate::shell::OsPermissionBridge>>,
            ) {
                self.permission_bridge.set(bridge);
            }

            /// Install or clear an optional JNI/host `ClipboardManager` + `startDragAndDrop` bridge.
            pub fn set_clipboard_bridge(
                &mut self,
                bridge: Option<std::sync::Arc<dyn crate::android::AndroidClipboardBridge>>,
            ) {
                self.clipboard_bridge.set(bridge);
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

            /// 读取 Android 剪贴板富载荷（未挂接桥时诚实返回 `CapabilityDenied`）。
            ///
            /// # Errors
            /// 未挂接桥返回 [`FormaError::CapabilityDenied`]。
            pub fn read_clipboard_payload(
                &self,
            ) -> Result<forma_kernel::ClipboardPayload, FormaError> {
                let Some(bridge) = self.clipboard_bridge.as_deref() else {
                    return Err(capability_denied("clipboard", REASON));
                };
                let payload = bridge.read_clipboard()?;
                crate::common::drag_drop::validate_platform_clipboard_payload(&payload)?;
                Ok(payload)
            }

            /// 写入 Android 剪贴板富载荷（未挂接桥时诚实返回 `CapabilityDenied`）。
            ///
            /// # Errors
            /// 载荷非法返回 [`FormaError::InvalidOperation`]；未挂接桥返回 [`FormaError::CapabilityDenied`]。
            pub fn write_clipboard_payload(
                &mut self,
                payload: &forma_kernel::ClipboardPayload,
            ) -> Result<(), FormaError> {
                crate::common::drag_drop::validate_platform_clipboard_payload(payload)?;
                let Some(bridge) = self.clipboard_bridge.as_deref() else {
                    return Err(capability_denied("clipboard", REASON));
                };
                bridge.write_clipboard(payload)
            }

            /// 发起 Android 拖放（未挂接桥时诚实返回 `CapabilityDenied`）。
            ///
            /// # Errors
            /// 载荷非法返回 [`FormaError::InvalidOperation`]；未挂接桥返回 [`FormaError::CapabilityDenied`]。
            pub fn start_drag_drop(
                &mut self,
                payload: &forma_kernel::ClipboardPayload,
            ) -> Result<(), FormaError> {
                crate::common::drag_drop::validate_platform_clipboard_payload(payload)?;
                let Some(bridge) = self.clipboard_bridge.as_deref() else {
                    return Err(capability_denied("drag_drop", REASON));
                };
                bridge.start_drag_drop(payload)
            }

            /// 空壳接收拖放事件（非 Android 目标恒返回 `CapabilityDenied`）。
            ///
            /// # Errors
            /// 恒返回 [`FormaError::CapabilityDenied`]。
            pub fn push_drag_drop_event(
                &mut self,
                _event: forma_kernel::DragDropEvent,
            ) -> Result<(), FormaError> {
                Err(capability_denied(EXT, REASON))
            }

            /// 排空拖放事件（非 Android 目标恒空）。
            #[must_use]
            pub fn drain_drag_drop_events(&mut self) -> Vec<forma_kernel::DragDropEvent> {
                Vec::new()
            }
        }
    }

    impl crate::shell::OsShell for AndroidSurface {
        fn query_permission(
            &self,
            kind: crate::shell::PermissionKind,
        ) -> Result<crate::shell::PermissionStatus, FormaError> {
            crate::shell::query_permission_via_bridge(
                self.permission_bridge.as_deref(),
                "Android",
                kind,
            )
        }

        fn request_permission(
            &mut self,
            kind: crate::shell::PermissionKind,
        ) -> Result<crate::shell::PermissionStatus, FormaError> {
            crate::shell::request_permission_via_bridge(
                self.permission_bridge.as_deref(),
                "Android",
                kind,
            )
        }

        /// Forwarded from `Activity.onNewIntent` / `getIntent().getDataString()`.
        fn dispatch_deep_link(&mut self, uri: &str) -> Result<(), FormaError> {
            crate::shell::enqueue_deep_link(&mut self.pending_shell_events, uri)
        }

        fn drain_shell_events(&mut self) -> Vec<crate::shell::ShellEvent> {
            self.pending_shell_events.drain(..).collect()
        }
    }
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
        let payload = forma_kernel::ClipboardPayload::from_plain_text("x");
        assert!(matches!(
            s.read_clipboard_payload(),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            s.write_clipboard_payload(&payload),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            s.start_drag_drop(&payload),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            s.push_drag_drop_event(forma_kernel::DragDropEvent::Leave),
            Err(FormaError::CapabilityDenied { .. })
        ));
        crate::shell::assert_all_os_shell_denied(&mut s);
        assert!(s.drain_drag_drop_events().is_empty());
    }

    #[test]
    fn android_surface_clipboard_bridge_delegates_and_stays_honest_when_detached() {
        use std::sync::{Arc, Mutex};

        use forma_kernel::{ClipboardPayload, FormaError};

        struct Bridge(Mutex<ClipboardPayload>);
        impl crate::android::AndroidClipboardBridge for Bridge {
            fn read_clipboard(&self) -> Result<ClipboardPayload, FormaError> {
                Ok(self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone())
            }
            fn write_clipboard(&self, payload: &ClipboardPayload) -> Result<(), FormaError> {
                *self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = payload.clone();
                Ok(())
            }
            fn start_drag_drop(&self, payload: &ClipboardPayload) -> Result<(), FormaError> {
                *self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = payload.clone();
                Ok(())
            }
        }

        let mut s = crate::android::AndroidSurface::new();
        let payload = ClipboardPayload::from_plain_text("android");
        assert!(matches!(
            s.read_clipboard_payload(),
            Err(FormaError::CapabilityDenied { .. })
        ));
        s.set_clipboard_bridge(Some(Arc::new(Bridge(Mutex::new(
            ClipboardPayload::default(),
        )))));
        s.write_clipboard_payload(&payload).unwrap();
        assert_eq!(s.read_clipboard_payload().unwrap(), payload);
        s.start_drag_drop(&payload).unwrap();
        s.set_clipboard_bridge(None);
        assert!(matches!(
            s.start_drag_drop(&payload),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }
}
