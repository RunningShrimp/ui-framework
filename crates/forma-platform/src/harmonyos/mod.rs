//! FormaUI 鸿蒙(HarmonyOS NEXT Mobile & PC 2in1)平台后端(ADR-008 / `SPEC-V3-03`)。
//!
//! 分层:
//! - [`ffi`]:OHOS `OH_ArkUI_SurfaceHolder`、`VK_OHOS_SURFACE`、`OH_InputMethod`、
//!   `OH_ArkUI_AccessibilityProvider` 与 NativeWindow capi 绑定的全部 `unsafe`(ADR-008 受控破例);
//! - [`stage`]:纯安全生命周期状态机、避让区与 `VulkanDirect -> NativeWindowCpu` 自动回退;
//! - [`ime_a11y`]:`OH_InputMethod` 与 `OH_ArkUI_AccessibilityProvider` 纯安全映射层;
//! - [`desktop_2in1`]:PC `2in1` 严格 5 步沉浸式标题栏守卫与 UDMF 拖拽载荷桥;
//! - [`pc_ffi`]:PC `2in1` 原生窗口管理与 UDMF 纯安全外观层(经 `ffi` 懒加载 `dlopen`/`dlsym`);
//! - [`continuity`]:`onContinue` `FHMC` 有界序列化编解码(上限 `128 KiB` + 路由白名单);
//! - [`framebuffer`]:按 stride 拷贝 RGBA8 像素与 `HarmonyFormFactor::{Mobile, Pc2In1}` 能力配置;
//! - [`surface`]:安全逻辑——`Surface` 事件/生命周期、`present()` 回退提交与 `fence_fd` 管理;
//! - [`keymap`]:OHOS KeyCode → `Option<NativeKey>` 纯映射(未知键返回 `None`)。
//!
//! 非 ohos 目标的 `HarmonyosSurface` 编译为空壳,未实现能力返回
//! [`forma_kernel::FormaError::CapabilityDenied`];纯安全子模块在全部宿主平台编译并单测。

pub mod continuity;
pub mod desktop_2in1;
pub mod framebuffer;
#[cfg(not(target_arch = "wasm32"))]
pub mod hybrid;
pub mod ime_a11y;
pub mod keymap;
pub mod pc_ffi;
pub mod stage;

#[cfg(all(target_os = "linux", target_env = "ohos"))]
mod ffi;
#[cfg(all(target_os = "linux", target_env = "ohos"))]
mod surface;

pub use continuity::{
    CONTINUITY_MAGIC, CONTINUITY_VERSION, ContinuityEnvelope, MAX_CONTINUITY_BYTES,
};
pub use desktop_2in1::{
    HarmonyDragDropEvent, ImmersiveTitlebarChain, TitlebarStep, UdmfDropPayload,
};
pub use framebuffer::{
    HarmonyFormFactor, NativeRegionRect, OhosFlushStats, OhosVsyncDriver, OhosVsyncFfi,
    capabilities_for_form_factor, classify_device_type, copy_rgba_damage_regions_by_stride,
    copy_rgba_rows_by_stride, sanitize_damage_region,
};
pub use ime_a11y::{
    ImeCursorRect, MAX_LOCALE_TAG_LEN, OhosA11yElement, OhosA11yInput, OhosAccessibilityBridge,
    OhosImeAction, OhosImeBridge, OhosImeCommitV3, OhosImeEvent, OhosSemanticAction,
    a11y_action_code, element_id_to_i32, map_ohos_a11y_action, map_ohos_ime_event,
    ohos_semantic_to_ax_action, packed_element_id_to_i32, project_accesskit_to_ohos_elements,
    scale_a11y_rect_to_px, validate_bcp47_locale, validate_ime_commit_v3,
};
pub use stage::{
    HarmonyAvoidArea, HarmonyAvoidAreaType, HarmonyFoldPosture, HarmonySafeInsets,
    HarmonySurfaceAdapter, HarmonySurfaceHolder, HarmonySurfaceHolderState, OhosAxisEvent,
    OhosHoverEvent, OhosInputQueue, OhosPresentPath, OhosTouchPoint, TitlebarAvoidRect,
    parse_fold_creases_json,
};

#[cfg(all(target_os = "linux", target_env = "ohos"))]
pub use ffi::{
    ArkUIAccessibilityElementInfo, ArkUISurfaceHolder, InputMethodCursorInfo, InputMethodProxy,
    OHNativeWindow, notify_ime_cursor_update, surface_holder_native_window, window_handle_from_raw,
    write_ohos_a11y_element, write_ohos_a11y_element_scaled,
};
#[cfg(all(target_os = "linux", target_env = "ohos"))]
pub use surface::{HarmonyosSurface, POLL_INTERVAL};

#[cfg(not(all(target_os = "linux", target_env = "ohos")))]
pub use stub::{HarmonyosSurface, POLL_INTERVAL};

/// 本平台后端是否在当前目标可用(非 ohos 目标编译为空壳)。
pub const PLATFORM_SUPPORTED: bool = cfg!(all(target_os = "linux", target_env = "ohos"));

fn system_locale_slot() -> &'static std::sync::Mutex<Option<String>> {
    static SYSTEM_LOCALE_OVERRIDE: std::sync::OnceLock<std::sync::Mutex<Option<String>>> =
        std::sync::OnceLock::new();
    SYSTEM_LOCALE_OVERRIDE.get_or_init(|| std::sync::Mutex::new(None))
}

/// 供 ArkTS `@kit.LocalizationKit` (`i18n.System.getSystemLocale()`) 注入宿主区域。
///
/// - 传入空串或仅空白时清除覆盖（回退 POSIX env → `"en-US"`）；
/// - 传入合法标签时保存规范化 BCP 47 值；
/// - 传入非空非法标签时保持原有值不变。
pub fn set_system_locale_override(tag: &str) {
    let mut slot = system_locale_slot()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if tag.trim().is_empty() {
        *slot = None;
    } else if let Some(normalized) = crate::common::locale::normalize_bcp47_tag(tag) {
        *slot = Some(normalized);
    }
}

/// 查询 HarmonyOS（Mobile & PC 2in1 共用）系统区域（宿主注入覆盖 → POSIX env → `"en-US"`）。
#[must_use]
pub fn query_system_locale() -> String {
    {
        let slot = system_locale_slot()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(tag) = slot.as_ref() {
            return tag.clone();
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

#[cfg(not(all(target_os = "linux", target_env = "ohos")))]
mod stub {
    use forma_kernel::FormaError;
    use forma_runtime::capability_denied;

    use crate::OpaqueWindowHandle;

    use crate::harmonyos::framebuffer::HarmonyFormFactor;

    const EXT: &str = "shell.harmonyos";
    const REASON: &str = "鸿蒙后端仅支持 ohos 目标(aarch64-unknown-linux-ohos)";

    crate::common::stub::unsupported_surface! {
        /// 非 ohos 目标的空壳表面(与目标 OS 签名一致,调用返回 `CapabilityDenied`)。
        pub struct HarmonyosSurface {
            form_factor: HarmonyFormFactor,
            clipboard_bridge: crate::common::stub::BridgeSlot<
                dyn crate::harmonyos::pc_ffi::OhosClipboardBridge,
            >,
            permission_bridge:
                crate::common::stub::BridgeSlot<dyn crate::shell::OsPermissionBridge>,
            pending_shell_events: std::collections::VecDeque<crate::shell::ShellEvent>,
        }
        ext: EXT,
        reason: REASON,
        skip_os_shell: true,
        impl_body: {
            /// 空壳构造(默认 `Mobile` 形态)。
            #[must_use]
            pub fn new() -> Self {
                Self::with_form_factor(HarmonyFormFactor::Mobile)
            }

            /// 空壳按形态构造(`Mobile` 或 `Pc2In1`)。
            #[must_use]
            pub fn with_form_factor(form_factor: HarmonyFormFactor) -> Self {
                Self {
                    form_factor,
                    clipboard_bridge: crate::common::stub::BridgeSlot::default(),
                    permission_bridge: crate::common::stub::BridgeSlot::default(),
                    pending_shell_events: std::collections::VecDeque::new(),
                }
            }

            /// Install or clear an optional ArkTS/host permission callback bridge (`SPEC-V6-04-R6`).
            pub fn set_permission_bridge(
                &mut self,
                bridge: Option<std::sync::Arc<dyn crate::shell::OsPermissionBridge>>,
            ) {
                self.permission_bridge.set(bridge);
            }

            /// 当前形态。
            #[must_use]
            pub const fn form_factor(&self) -> HarmonyFormFactor {
                self.form_factor
            }

            /// Install or clear an optional host/test `OH_Pasteboard` bridge.
            pub fn set_clipboard_bridge(
                &mut self,
                bridge: Option<std::sync::Arc<dyn crate::harmonyos::pc_ffi::OhosClipboardBridge>>,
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

            /// 读取 HarmonyOS 剪贴板富载荷(未挂接桥时诚实返回 `CapabilityDenied`)。
            ///
            /// # Errors
            /// 未挂接桥或目标不可用返回 [`FormaError::CapabilityDenied`]。
            pub fn read_clipboard_payload(
                &self,
            ) -> Result<forma_kernel::ClipboardPayload, FormaError> {
                crate::harmonyos::pc_ffi::read_pasteboard_payload_with(
                    self.form_factor,
                    self.clipboard_bridge.as_deref(),
                )
            }

            /// 写入 HarmonyOS 剪贴板富载荷(未挂接桥时诚实返回 `CapabilityDenied`)。
            ///
            /// # Errors
            /// 载荷非法返回 [`FormaError::InvalidOperation`]；否则返回 [`FormaError::CapabilityDenied`]。
            pub fn write_clipboard_payload(
                &mut self,
                payload: &forma_kernel::ClipboardPayload,
            ) -> Result<(), FormaError> {
                crate::harmonyos::pc_ffi::write_pasteboard_payload_with(
                    self.form_factor,
                    payload,
                    self.clipboard_bridge.as_deref(),
                )
            }

            /// 排空跨窗口拖放事件(非 ohos 目标恒空)。
            #[must_use]
            pub fn drain_drag_drop_events(&mut self) -> Vec<forma_kernel::DragDropEvent> {
                Vec::new()
            }

            /// 空壳应用 AccessKit 更新:返回 `CapabilityDenied`。
            ///
            /// # Errors
            /// 恒返回 [`FormaError::CapabilityDenied`]。
            pub fn apply_accesskit(&mut self, _bytes: &[u8]) -> Result<(), FormaError> {
                Err(capability_denied(EXT, REASON))
            }

            /// 空壳无障碍元素快照(非 ohos 目标恒空)。
            #[must_use]
            pub fn accessibility_elements(
                &self,
            ) -> Vec<crate::harmonyos::ime_a11y::OhosA11yElement> {
                Vec::new()
            }

            /// 空壳无障碍焦点(非 ohos 目标恒 `None`)。
            #[must_use]
            pub const fn accessibility_focus(&self) -> Option<u64> {
                None
            }

            /// 空壳反向语义动作入队(非 ohos 目标忽略)。
            pub fn push_semantic_action(&mut self, _raw_id: u64, _action: forma_runtime::AxAction) {}

            /// 空壳排空反向语义动作(非 ohos 目标恒空)。
            #[must_use]
            pub fn take_semantic_actions(
                &mut self,
            ) -> Vec<(forma_kernel::NodeId, forma_runtime::AxAction)> {
                Vec::new()
            }
        }
    }

    impl crate::shell::OsShell for HarmonyosSurface {
        fn query_permission(
            &self,
            kind: crate::shell::PermissionKind,
        ) -> Result<crate::shell::PermissionStatus, FormaError> {
            let label = match self.form_factor {
                HarmonyFormFactor::Pc2In1 => "HarmonyOS PC",
                HarmonyFormFactor::Mobile => "HarmonyOS Mobile",
            };
            crate::shell::query_permission_via_bridge(
                self.permission_bridge.as_deref(),
                label,
                kind,
            )
        }

        fn request_permission(
            &mut self,
            kind: crate::shell::PermissionKind,
        ) -> Result<crate::shell::PermissionStatus, FormaError> {
            let label = match self.form_factor {
                HarmonyFormFactor::Pc2In1 => "HarmonyOS PC",
                HarmonyFormFactor::Mobile => "HarmonyOS Mobile",
            };
            crate::shell::request_permission_via_bridge(
                self.permission_bridge.as_deref(),
                label,
                kind,
            )
        }

        /// Forwarded from `UIAbility.onNewWant` / `want.uri`.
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
        let payload = forma_kernel::ClipboardPayload::from_plain_text("ohos");
        assert!(matches!(
            s.read_clipboard_payload(),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            s.write_clipboard_payload(&payload),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(s.drain_drag_drop_events().is_empty());
        crate::shell::assert_all_os_shell_denied(&mut s);
        assert!(matches!(
            crate::harmonyos::pc_ffi::validate_udmf_drag_allowed(
                crate::harmonyos::HarmonyFormFactor::Mobile
            ),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(
            crate::harmonyos::pc_ffi::validate_udmf_drag_allowed(
                crate::harmonyos::HarmonyFormFactor::Pc2In1
            )
            .is_ok()
        );
        let drop_ev = crate::harmonyos::UdmfDropPayload {
            mime_types: vec!["text/uri-list".to_owned()],
            text: Some("hi".to_owned()),
            uri_list: vec!["file:///tmp/ohos.txt".to_owned()],
            point: (10.0, 20.0),
        }
        .into_unified_drop()
        .unwrap();
        assert!(matches!(
            drop_ev,
            forma_kernel::DragDropEvent::Drop(p, 10.0, 20.0)
                if p.plain_text.as_deref() == Some("hi") && p.file_uris == vec!["file:///tmp/ohos.txt".to_owned()]
        ));
        let bad_drop = crate::harmonyos::UdmfDropPayload {
            mime_types: vec!["text/uri-list".to_owned()],
            text: None,
            uri_list: vec!["file:///tmp/bad\0.txt".to_owned()],
            point: (1.0, 2.0),
        };
        assert!(matches!(
            bad_drop.into_unified_drop(),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn harmonyos_locale_override_normalizes_ignores_invalid_and_clears() {
        static TEST_LOCALE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = TEST_LOCALE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        super::set_system_locale_override("ar_sa");
        assert_eq!(super::query_system_locale(), "ar-SA");

        super::set_system_locale_override("??");
        assert_eq!(super::query_system_locale(), "ar-SA");

        super::set_system_locale_override("");
        let cleared = super::query_system_locale();
        assert!(crate::is_valid_bcp47(&cleared));
    }

    #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
    #[test]
    fn harmonyos_stub_a11y_never_fakes_ok_for_mobile_or_pc() {
        use crate::harmonyos::HarmonyFormFactor;
        for ff in [HarmonyFormFactor::Mobile, HarmonyFormFactor::Pc2In1] {
            let mut s = super::HarmonyosSurface::with_form_factor(ff);
            assert!(matches!(
                s.apply_accesskit(&[]),
                Err(forma_kernel::FormaError::CapabilityDenied { .. })
            ));
            assert!(s.accessibility_elements().is_empty());
            assert_eq!(s.accessibility_focus(), None);
            s.push_semantic_action(1, forma_runtime::AxAction::Press);
            assert!(s.take_semantic_actions().is_empty());
        }
    }

    #[test]
    fn harmonyos_surface_clipboard_bridge_delegates_without_faking_default() {
        use std::sync::{Arc, Mutex};

        use forma_kernel::{ClipboardPayload, FormaError};

        use crate::harmonyos::pc_ffi::OhosClipboardBridge;

        struct Bridge(Mutex<ClipboardPayload>);
        impl OhosClipboardBridge for Bridge {
            fn read_payload(&self) -> Result<ClipboardPayload, FormaError> {
                Ok(self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone())
            }
            fn write_payload(&self, payload: &ClipboardPayload) -> Result<(), FormaError> {
                *self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = payload.clone();
                Ok(())
            }
        }

        let mut s = super::HarmonyosSurface::new();
        assert!(matches!(
            s.read_clipboard_payload(),
            Err(FormaError::CapabilityDenied { .. })
        ));
        s.set_clipboard_bridge(Some(Arc::new(Bridge(Mutex::new(
            ClipboardPayload::default(),
        )))));
        let rich = ClipboardPayload {
            plain_text: Some("hi".to_owned()),
            html: Some("<p>hi</p>".to_owned()),
            image_rgba: None,
            file_uris: vec!["file://media/x".to_owned()],
        };
        s.write_clipboard_payload(&rich).unwrap();
        assert_eq!(s.read_clipboard_payload().unwrap(), rich);
        s.set_clipboard_bridge(None);
        assert!(matches!(
            s.read_clipboard_payload(),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }

    #[test]
    fn ohos_multi_touch_axis_hover_and_image_clipboard_roundtrip() {
        use std::sync::{Arc, Mutex};

        use forma_kernel::{ClipboardPayload, FormaError, ImageBuffer};

        use crate::harmonyos::pc_ffi::OhosClipboardBridge;

        struct Bridge(Mutex<ClipboardPayload>);
        impl OhosClipboardBridge for Bridge {
            fn read_payload(&self) -> Result<ClipboardPayload, FormaError> {
                Ok(self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone())
            }
            fn write_payload(&self, payload: &ClipboardPayload) -> Result<(), FormaError> {
                *self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = payload.clone();
                Ok(())
            }
        }

        let mut queue = crate::harmonyos::OhosInputQueue::new();
        let points = [
            crate::harmonyos::OhosTouchPoint {
                pointer_id: 1,
                x: 10.0,
                y: 20.0,
                pressure: 1.5,
                kind: 0,
            },
            crate::harmonyos::OhosTouchPoint {
                pointer_id: 7,
                x: 100.0,
                y: 200.0,
                pressure: -0.25,
                kind: 1,
            },
        ];
        queue.push_touch_batch(1, &points).unwrap();
        let batches = queue.take_touch_batches();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].1.len(), 2);
        assert_eq!(batches[0].1[0].pointer_id, 1);
        assert_eq!(batches[0].1[0].pressure, 1.0);
        assert_eq!(batches[0].1[1].pointer_id, 7);
        assert_eq!(batches[0].1[1].pressure, 0.0);
        assert!(
            queue
                .push_touch_batch(
                    1,
                    &[crate::harmonyos::OhosTouchPoint {
                        pointer_id: 2,
                        x: f32::NAN,
                        y: 0.0,
                        pressure: 0.5,
                        kind: 0,
                    }]
                )
                .is_err()
        );

        queue.push_axis(1, 3.5, -12.0);
        queue.push_axis(1, f32::INFINITY, 1.0);
        let axes = queue.take_axis_events();
        assert_eq!(
            axes,
            vec![(
                1,
                crate::harmonyos::OhosAxisEvent {
                    delta_x: 3.5,
                    delta_y: -12.0,
                }
            )]
        );

        queue.push_hover(1, true, 40.0, 50.0);
        queue.push_hover(1, false, f32::NAN, 50.0);
        let hovers = queue.take_hover_events();
        assert_eq!(
            hovers,
            vec![(
                1,
                crate::harmonyos::OhosHoverEvent {
                    is_hover: true,
                    x: 40.0,
                    y: 50.0,
                }
            )]
        );

        let mut surface =
            super::HarmonyosSurface::with_form_factor(crate::harmonyos::HarmonyFormFactor::Pc2In1);
        surface.set_clipboard_bridge(Some(Arc::new(Bridge(Mutex::new(
            ClipboardPayload::default(),
        )))));
        let image = ImageBuffer::new(2, 1, vec![255, 0, 128, 255, 10, 20, 30, 200]);
        let img_payload = ClipboardPayload {
            image_rgba: Some(image.clone()),
            ..ClipboardPayload::default()
        };
        surface.write_clipboard_payload(&img_payload).unwrap();
        let read_back = surface.read_clipboard_payload().unwrap();
        assert_eq!(read_back.image_rgba, Some(image));

        // Bad dimensions and byte length mismatch must fail cleanly.
        let bad_dims = ClipboardPayload {
            image_rgba: Some(ImageBuffer::new(0, 1, Vec::new())),
            ..ClipboardPayload::default()
        };
        assert!(matches!(
            surface.write_clipboard_payload(&bad_dims),
            Err(FormaError::InvalidOperation { .. })
        ));
        let bad_len = ClipboardPayload {
            image_rgba: Some(ImageBuffer::new(2, 2, vec![1, 2, 3, 4])),
            ..ClipboardPayload::default()
        };
        assert!(matches!(
            surface.write_clipboard_payload(&bad_len),
            Err(FormaError::InvalidOperation { .. })
        ));
    }
}
