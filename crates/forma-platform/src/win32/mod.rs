//! FormaUI Win32 平台后端(ADR-008;能力矩阵见 `SPEC-04-R2`)。
//!
//! 分层:
//! - [`bridge`]:内核 `OsShellBridge` 的 Win32 意图队列;
//! - [`ffi`]:Win32 绑定的全部 `unsafe`(ADR-008 受控破例);
//! - [`decode`]:有符号坐标解包、偏好/命令解码与 UTF-16 代理对增量解码(全平台可测);
//! - [`surface`]:安全逻辑——`Surface` 事件泵、`PresentTarget` 帧提交、WM_* 翻译。
//!
//! 非 Windows 目标编译为空壳,签名与目标 OS 保持完全一致,未实现能力一律返回
//! [`forma_kernel::FormaError::CapabilityDenied`]。

mod bridge;
pub mod decode;

#[cfg(windows)]
mod ffi;
#[cfg(not(target_arch = "wasm32"))]
pub mod hybrid;
#[cfg(windows)]
mod surface;

pub use bridge::Win32ShellBridge;
pub use decode::{
    EnvironmentEvent, MAX_ENV_EVENT_QUEUE, Utf16CharDecoder, Win32AxElement, Win32VsyncDriver,
    Win32VsyncFfi, signed_hiword, signed_loword, uia_control_type_id,
};

#[cfg(windows)]
pub use ffi::{
    NamedPipeListener, NamedPipeStream, connect_named_pipe, peak_resident_bytes, resident_bytes,
};
#[cfg(windows)]
pub use surface::{POLL_INTERVAL, Win32Surface};

#[cfg(not(windows))]
pub use stub::{POLL_INTERVAL, Win32Surface};

/// 本平台后端是否在当前目标可用(非 Windows 目标编译为空壳)。
pub const PLATFORM_SUPPORTED: bool = cfg!(windows);

/// 查询 Windows 系统区域（`GetUserDefaultLocaleName` → POSIX env → `"en-US"`）。
#[must_use]
pub fn query_system_locale() -> String {
    #[cfg(windows)]
    {
        if let Some(raw) = ffi::query_system_locale()
            && let Some(tag) = crate::common::locale::normalize_bcp47_tag(&raw)
        {
            return tag;
        }
        crate::common::locale::query_posix_env_locale()
            .unwrap_or_else(|| crate::common::locale::FALLBACK_LOCALE.to_owned())
    }
    #[cfg(not(windows))]
    {
        crate::common::locale::FALLBACK_LOCALE.to_owned()
    }
}

/// Query Windows ClearType LCD subpixel order via `SystemParametersInfoW` (`SPEC-V6-05-R3`, `IC-02`).
#[cfg(all(feature = "cpu", not(target_arch = "wasm32")))]
#[must_use]
pub fn query_display_subpixel_info() -> crate::DisplaySubpixelInfo {
    #[cfg(windows)]
    let os_reported = ffi::query_cleartype_subpixel_order();
    #[cfg(not(windows))]
    let os_reported = None;
    let env_val = std::env::var("FORMA_SUBPIXEL_ORDER").ok();
    crate::common::resolve_display_subpixel_info(os_reported, None, env_val.as_deref())
}

/// Apply Windows display subpixel configuration (or an explicit override) to a [`forma_render::CpuBackend`].
#[cfg(all(feature = "cpu", not(target_arch = "wasm32")))]
pub fn configure_cpu_subpixel_order(
    backend: &mut forma_render::CpuBackend,
    explicit: Option<forma_render::subpixel::SubpixelOrder>,
) -> crate::DisplaySubpixelInfo {
    #[cfg(windows)]
    let os_reported = ffi::query_cleartype_subpixel_order();
    #[cfg(not(windows))]
    let os_reported = None;
    let env_val = std::env::var("FORMA_SUBPIXEL_ORDER").ok();
    let info =
        crate::common::resolve_display_subpixel_info(os_reported, explicit, env_val.as_deref());
    crate::common::apply_subpixel_order(backend, info)
}

#[cfg(not(windows))]
mod stub {
    use forma_kernel::{
        ClipboardPayload, CommandTree, DragDropEvent, FormaError, NativeBackdrop, NodeId,
    };
    use forma_runtime::{AxAction, ImeCursorRect, WindowId, capability_denied};

    use super::decode::{EnvironmentEvent, Win32AxElement};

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

            /// 空壳深色模式查询(非 Windows 目标恒返回 `false`)。
            #[must_use]
            pub fn is_dark_mode(&self) -> bool {
                false
            }

            /// 空壳高对比度偏好查询(非 Windows 目标恒返回 `false`)。
            #[must_use]
            pub fn prefers_high_contrast(&self) -> bool {
                false
            }

            /// 空壳减少动效偏好查询(非 Windows 目标恒返回 `false`)。
            #[must_use]
            pub fn prefers_reduced_motion(&self) -> bool {
                false
            }

            /// 空壳环境变化事件队列排空。
            #[must_use]
            pub fn take_environment_events(&mut self) -> Vec<EnvironmentEvent> {
                Vec::new()
            }

            /// 空壳原生菜单栏应用。
            ///
            /// # Errors
            /// 非 Windows 目标恒返回 [`FormaError::CapabilityDenied`]。
            pub fn apply_menu(
                &mut self,
                _window: WindowId,
                _tree: &CommandTree,
            ) -> Result<(), FormaError> {
                Err(capability_denied(EXT, REASON))
            }

            /// 空壳原生菜单命令队列排空。
            #[must_use]
            pub fn take_menu_commands(&mut self) -> Vec<String> {
                Vec::new()
            }

            /// 空壳 IME 候选窗光标矩形更新。
            pub fn update_ime_caret_rect(&mut self, _rect: ImeCursorRect) {}

            /// 空壳按窗口 IME 候选窗光标矩形更新。
            ///
            /// # Errors
            /// 非 Windows 目标恒返回 [`FormaError::CapabilityDenied`]。
            pub fn update_window_ime_caret_rect(
                &mut self,
                _window: WindowId,
                _rect: ImeCursorRect,
            ) -> Result<(), FormaError> {
                Err(capability_denied(EXT, REASON))
            }

            /// 空壳 AccessKit v3 语义更新应用。
            ///
            /// # Errors
            /// 非 Windows 目标恒返回 [`FormaError::CapabilityDenied`]。
            pub fn apply_accesskit(&mut self, _bytes: &[u8]) -> Result<(), FormaError> {
                Err(capability_denied(EXT, REASON))
            }

            /// 空壳无障碍元素快照(非 Windows 目标恒返回空切片)。
            #[must_use]
            pub fn accessibility_elements(&self) -> Vec<Win32AxElement> {
                Vec::new()
            }

            /// 空壳无障碍焦点查询(非 Windows 目标恒返回 `None`)。
            #[must_use]
            pub fn accessibility_focus(&self) -> Option<u64> {
                None
            }

            /// 空壳 UIA 反向语义动作入队(非 Windows 目标为 no-op)。
            pub fn push_semantic_action(&mut self, _raw_node_id: u64, _action: AxAction) {}

            /// 空壳 UIA 反向语义动作排空(非 Windows 目标恒返回空列表)。
            #[must_use]
            pub fn take_semantic_actions(
                &mut self,
                _live_nodes: &[u64],
            ) -> Vec<(NodeId, AxAction)> {
                Vec::new()
            }

            /// 空壳窗口句柄查询。
            #[must_use]
            pub fn handle(&self, _id: WindowId) -> Option<isize> {
                None
            }

            /// 空壳首个打开窗口查询。
            #[must_use]
            pub fn first_open_window(&self) -> Option<WindowId> {
                None
            }

            /// 空壳设置剪贴板授权开关。
            pub fn set_clipboard_authorized(&mut self, _authorized: bool) {}

            /// 空壳富剪贴板读取(恒 `None`)。
            #[must_use]
            pub fn read_clipboard_payload(&self, _id: WindowId) -> Option<ClipboardPayload> {
                None
            }

            /// 空壳富剪贴板写入。
            ///
            /// # Errors
            /// 非 Windows 目标恒返回 [`FormaError::CapabilityDenied`]。
            pub fn write_clipboard_payload(
                &self,
                _id: WindowId,
                _payload: &ClipboardPayload,
            ) -> Result<(), FormaError> {
                Err(capability_denied(EXT, REASON))
            }

            /// 空壳拖放事件排空。
            #[must_use]
            pub fn drain_drag_drop_events(&mut self, _id: WindowId) -> Vec<DragDropEvent> {
                Vec::new()
            }

            /// 空壳 `IDropTarget` 探针。
            ///
            /// # Errors
            /// 非 Windows 目标恒返回 [`FormaError::CapabilityDenied`]。
            #[doc(hidden)]
            pub fn probe_drop_target_sequence(
                &self,
                _id: WindowId,
                _uris: &[String],
                _x: i32,
                _y: i32,
            ) -> Result<(), FormaError> {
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
        assert!(!s.is_dark_mode());
        assert!(!s.prefers_high_contrast());
        assert!(!s.prefers_reduced_motion());
        assert!(s.take_environment_events().is_empty());
        assert!(matches!(
            s.apply_menu(
                WindowId(1),
                &forma_kernel::CommandTree {
                    root_label: "App".to_owned(),
                    items: Vec::new(),
                },
            ),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(s.take_menu_commands().is_empty());
        assert!(matches!(
            s.update_window_ime_caret_rect(WindowId(1), forma_runtime::ImeCursorRect::default()),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            s.apply_accesskit(&[]),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(s.accessibility_elements().is_empty());
        assert_eq!(s.accessibility_focus(), None);
        s.push_semantic_action(1, forma_runtime::AxAction::Press);
        assert!(s.take_semantic_actions(&[1]).is_empty());
        assert_eq!(s.handle(WindowId(1)), None);
        assert_eq!(s.first_open_window(), None);
        assert_eq!(s.read_clipboard_payload(WindowId(1)), None);
        assert!(matches!(
            s.write_clipboard_payload(
                WindowId(1),
                &forma_kernel::ClipboardPayload::from_plain_text("x")
            ),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(s.drain_drag_drop_events(WindowId(1)).is_empty());
        assert!(matches!(
            s.probe_drop_target_sequence(WindowId(1), &[], 0, 0),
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
        crate::shell::assert_all_os_shell_denied(&mut s);
    }
}
