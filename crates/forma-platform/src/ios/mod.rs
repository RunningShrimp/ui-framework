//! FormaUI iOS 平台后端(ADR-008 / `SPEC-04-R2`)。
//!
//! 分层:
//! - [`ffi`]:CoreVideo/CoreFoundation 与 Metal `GpuWindowBackend` 挂接的全部 `unsafe`(ADR-008 受控破例);
//! - [`surface`]:安全逻辑——`Surface` 事件/生命周期、`IOSurface`-backed `CVPixelBuffer`
//!   呈现(成对 `CVPixelBufferRelease`,杜绝泄漏)与 Metal `SceneDirect` 直通;
//! - [`keymap`]:`UIKeyboardHIDUsage` → `Option<NativeKey>` 纯映射(未知键返回 `None`)。
//!
//! 非 iOS 目标编译为空壳,签名与目标 OS 保持一致,未实现能力返回
//! [`forma_kernel::FormaError::CapabilityDenied`]。

use std::collections::VecDeque;

use forma_kernel::{
    AxRelation, AxStates, ColorScheme, ContrastMode, FormaError, LiveRegion, NodeId, RiskTier, Role,
};
use forma_runtime::AxAction;

use crate::common::accesskit_decode::{decode_tree_update, merge_ax_update};

#[cfg(not(target_arch = "wasm32"))]
pub mod hybrid;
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

/// Host/Swift bridge for iOS `UIPasteboard` and `UIDragInteraction` (`SPEC-V5-05-R3`).
pub trait IosClipboardBridge: Send + Sync {
    /// Read current clipboard payload from `UIPasteboard.general`.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if unavailable or denied, or
    /// [`FormaError::InvalidOperation`] on malformed payloads.
    fn read_clipboard(&self) -> Result<forma_kernel::ClipboardPayload, FormaError>;

    /// Write validated clipboard payload to `UIPasteboard.general`.
    ///
    /// # Errors
    /// Returns [`FormaError`] if unsupported or failed.
    fn write_clipboard(&self, payload: &forma_kernel::ClipboardPayload) -> Result<(), FormaError>;

    /// Start an iOS drag session (`UIDragInteraction`).
    ///
    /// # Errors
    /// Returns [`FormaError`] if unsupported or failed.
    fn start_drag_drop(&self, payload: &forma_kernel::ClipboardPayload) -> Result<(), FormaError>;
}

/// 查询 iOS 首选系统区域（`CFLocaleCopyPreferredLanguages` → `"en-US"`）。
#[must_use]
pub fn query_system_locale() -> String {
    #[cfg(target_os = "ios")]
    {
        if let Some(raw) = ffi::query_system_locale()
            && let Some(tag) = crate::common::locale::normalize_bcp47_tag(&raw)
        {
            return tag;
        }
    }
    crate::common::locale::FALLBACK_LOCALE.to_owned()
}

/// iOS 辅助事件队列(环境偏好、VoiceOver 反向动作)FIFO 容量上限。
pub const MAX_IOS_SIDE_QUEUE: usize = 256;

/// iOS 安全区四边内边距(逻辑点 pt,非负有限值)。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct IosSafeInsets {
    /// 顶部安全区(状态栏/刘海/灵动岛)。
    pub top: f32,
    /// 右侧安全区。
    pub right: f32,
    /// 底部安全区(Home Indicator/软键盘)。
    pub bottom: f32,
    /// 左侧安全区。
    pub left: f32,
}

impl IosSafeInsets {
    /// 全零安全区。
    pub const ZERO: Self = Self {
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    };

    /// 校验四边内边距均为有限非负数。
    ///
    /// # Errors
    /// 存在 NaN/无穷/负值时返回 [`FormaError::InvalidOperation`]。
    pub fn validate(&self) -> Result<(), FormaError> {
        for (label, value) in [
            ("top", self.top),
            ("right", self.right),
            ("bottom", self.bottom),
            ("left", self.left),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(FormaError::InvalidOperation {
                    reason: format!("iOS safe area {label} inset is invalid ({value})"),
                });
            }
        }
        Ok(())
    }
}

/// iOS 系统环境偏好变更事件(复用 `forma_kernel` 枚举)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IosEnvironmentEvent {
    /// 配色方案变化(`UITraitCollection.userInterfaceStyle`)。
    ColorSchemeChanged(ColorScheme),
    /// 对比度模式变化(`UIAccessibilityDarkerSystemColorsEnabled`)。
    ContrastModeChanged(ContrastMode),
    /// 减少动效开关变化(`UIAccessibilityIsReduceMotionEnabled`)。
    ReducedMotionChanged(bool),
}

/// Coalesce a batch of iOS environment events into one idempotent [`forma_runtime::ThemeProvider::update`] call.
pub fn apply_ios_environment_events(
    provider: &mut forma_runtime::ThemeProvider,
    events: &[IosEnvironmentEvent],
) -> bool {
    let mut next = provider.appearance();
    for event in events {
        match *event {
            IosEnvironmentEvent::ColorSchemeChanged(scheme) => next.scheme = scheme,
            IosEnvironmentEvent::ContrastModeChanged(contrast) => next.contrast = contrast,
            IosEnvironmentEvent::ReducedMotionChanged(reduced) => next.reduced_motion = reduced,
        }
    }
    provider.update(next)
}

/// 映射后的 iOS VoiceOver / `UIAccessibility` 元素快照。
#[derive(Clone, Debug, PartialEq)]
pub struct IosAxElement {
    /// 打包节点 ID(`index << 32 | generation`)。
    pub id: u64,
    /// `forma_kernel::Role as u8` 原始角色字节。
    pub role: u8,
    /// `UIAccessibility` 特征名。
    pub trait_name: &'static str,
    /// 无障碍标签(UTF-8)。
    pub label: String,
    /// 原始 `AxStates` 位集。
    pub states: u16,
    /// 是否聚焦。
    pub focused: bool,
    /// 是否启用。
    pub enabled: bool,
    /// 是否勾选/选中。
    pub checked: bool,
    /// 行动意图(`ActionIntent as u8`)。
    pub intent: u8,
    /// 节点逻辑矩形 `[x, y, width, height]`(左上原点逻辑点)。
    pub rect: Option<[f32; 4]>,
    /// 实时播报策略(`SPEC-V4-06-R4`)。
    pub live_region: LiveRegion,
    /// 出向语义关系(`(AxRelation, target_packed_id)`)。
    pub relations: Vec<(AxRelation, u64)>,
    /// 节点 Agent 工具动作元数据(`(name, description, risk)`)。
    pub agent_actions: Vec<(String, String, RiskTier)>,
}

/// 将 `forma_kernel::Role as u8` 映射为 iOS VoiceOver 语义特征名。
#[must_use]
pub const fn ios_ax_trait_name(role: u8) -> &'static str {
    if role == Role::Button as u8 {
        "button"
    } else if role == Role::TextInput as u8 {
        "textField"
    } else if role == Role::Switch as u8 {
        "switch"
    } else if role == Role::Checkbox as u8 {
        "checkbox"
    } else if role == Role::Radio as u8 {
        "radio"
    } else if role == Role::Link as u8 {
        "link"
    } else if role == Role::Slider as u8 {
        "adjustable"
    } else if role == Role::Tab as u8 {
        "tab"
    } else if role == Role::TabPanel as u8 {
        "tabPanel"
    } else if role == Role::TabList as u8 {
        "tabBar"
    } else if role == Role::Dialog as u8 {
        "modal"
    } else if role == Role::Image as u8 {
        "image"
    } else if role == Role::Text as u8 {
        "staticText"
    } else if role == Role::Heading as u8 {
        "header"
    } else if role == Role::List as u8 {
        "list"
    } else if role == Role::ListItem as u8 {
        "listItem"
    } else if role == Role::Navigation as u8 {
        "navigation"
    } else if role == Role::ProgressBar as u8 {
        "updatesFrequently"
    } else if role == Role::Alert as u8 {
        "alert"
    } else if role == Role::Menu as u8 {
        "menu"
    } else if role == Role::MenuItem as u8 {
        "menuItem"
    } else if role == Role::Tree as u8 {
        "tree"
    } else if role == Role::Grid as u8 {
        "grid"
    } else if role == Role::ComboBox as u8 {
        "comboBox"
    } else if role == Role::Tooltip as u8 {
        "tooltip"
    } else if role == Role::Status as u8 {
        "status"
    } else {
        "none"
    }
}

fn push_bounded<T>(queue: &mut VecDeque<T>, item: T) {
    if queue.len() >= MAX_IOS_SIDE_QUEUE {
        let _ = queue.pop_front();
    }
    queue.push_back(item);
}

#[cfg_attr(not(any(target_os = "ios", test)), allow(dead_code))]
pub(crate) fn validate_scale_factor(scale: f32) -> Result<f32, FormaError> {
    if !scale.is_finite() || scale <= 0.0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("iOS scale_factor must be finite and positive, got {scale}"),
        });
    }
    Ok(scale)
}

#[cfg_attr(
    not(any(all(target_os = "ios", feature = "gpu"), test)),
    allow(dead_code)
)]
pub(crate) fn ios_physical_dims(width: f32, height: f32, scale: f32) -> Option<(u16, u16)> {
    if !width.is_finite()
        || !height.is_finite()
        || !scale.is_finite()
        || width <= 0.0
        || height <= 0.0
        || scale <= 0.0
    {
        return None;
    }
    let pw = (width * scale).round();
    let ph = (height * scale).round();
    if !pw.is_finite() || !ph.is_finite() || pw < 1.0 || ph < 1.0 {
        return None;
    }
    let w = (pw as u32).min(u32::from(u16::MAX)) as u16;
    let h = (ph as u32).min(u32::from(u16::MAX)) as u16;
    Some((w, h))
}

/// 纯安全 iOS 宿主桥接状态(安全区、环境偏好有界队列、VoiceOver/AccessKit 快照)。
#[derive(Clone, Debug, Default)]
pub(crate) struct IosHostState {
    safe_area: IosSafeInsets,
    env_events: VecDeque<IosEnvironmentEvent>,
    ax_elements: Vec<IosAxElement>,
    ax_focus: Option<u64>,
    semantic_actions: VecDeque<(u64, AxAction)>,
}

#[cfg_attr(not(any(target_os = "ios", test)), allow(dead_code))]
impl IosHostState {
    pub(crate) const fn new() -> Self {
        Self {
            safe_area: IosSafeInsets::ZERO,
            env_events: VecDeque::new(),
            ax_elements: Vec::new(),
            ax_focus: None,
            semantic_actions: VecDeque::new(),
        }
    }

    pub(crate) fn set_safe_area(&mut self, insets: IosSafeInsets) -> Result<(), FormaError> {
        insets.validate()?;
        self.safe_area = insets;
        Ok(())
    }

    pub(crate) const fn safe_area(&self) -> IosSafeInsets {
        self.safe_area
    }

    pub(crate) fn push_environment_event(&mut self, event: IosEnvironmentEvent) {
        push_bounded(&mut self.env_events, event);
    }

    pub(crate) fn take_environment_events(&mut self) -> Vec<IosEnvironmentEvent> {
        self.env_events.drain(..).collect()
    }

    pub(crate) fn apply_accesskit(&mut self, bytes: &[u8]) -> Result<(), FormaError> {
        let Some(decoded) = decode_tree_update(bytes) else {
            return Err(FormaError::InvalidOperation {
                reason: "AccessKit v4 语义更新载荷非法".to_owned(),
            });
        };
        merge_ax_update(
            &mut self.ax_elements,
            &mut self.ax_focus,
            &decoded,
            |node| IosAxElement {
                id: node.id,
                role: node.role,
                trait_name: ios_ax_trait_name(node.role),
                label: node.name.clone(),
                states: node.states,
                focused: (node.states & AxStates::FOCUSED.bits()) != 0,
                enabled: (node.states & AxStates::DISABLED.bits()) == 0,
                checked: (node.states & AxStates::CHECKED.bits()) != 0,
                intent: node.intent,
                rect: node.rect,
                live_region: node.live_region,
                relations: node.relations_tuples(),
                agent_actions: node.agent_action_tuples(),
            },
            |el| el.id,
        );
        Ok(())
    }

    pub(crate) fn accessibility_elements(&self) -> Vec<IosAxElement> {
        self.ax_elements.clone()
    }

    pub(crate) const fn accessibility_focus(&self) -> Option<u64> {
        self.ax_focus
    }

    pub(crate) fn push_semantic_action(&mut self, raw_node_id: u64, action: AxAction) {
        push_bounded(&mut self.semantic_actions, (raw_node_id, action));
    }

    pub(crate) fn take_semantic_actions(&mut self) -> Vec<(NodeId, AxAction)> {
        let live: Vec<u64> = self.ax_elements.iter().map(|el| el.id).collect();
        self.semantic_actions
            .drain(..)
            .filter_map(|(raw_id, action)| {
                crate::resolve_a11y_reverse_action(raw_id, &live, action)
            })
            .collect()
    }
}

#[cfg(not(target_os = "ios"))]
mod stub {
    use forma_kernel::FormaError;
    use forma_runtime::capability_denied;

    use crate::{OpaqueBufferHandle, OpaqueLayerHandle};

    const EXT: &str = "shell.ios";
    const REASON: &str = "iOS 后端仅支持 target_os=ios(+Xcode 工程)";

    crate::common::stub::unsupported_surface! {
        /// 非 iOS 目标的空壳表面(与目标 OS 签名一致,调用返回 `CapabilityDenied`)。
        pub struct IosSurface {
            clipboard_bridge: crate::common::stub::BridgeSlot<dyn crate::ios::IosClipboardBridge>,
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

            /// Install or clear an optional Swift host permission callback bridge (`SPEC-V6-04-R6`).
            pub fn set_permission_bridge(
                &mut self,
                bridge: Option<std::sync::Arc<dyn crate::shell::OsPermissionBridge>>,
            ) {
                self.permission_bridge.set(bridge);
            }

            /// Install or clear an optional Swift host `UIPasteboard` / `UIDragInteraction` bridge.
            pub fn set_clipboard_bridge(
                &mut self,
                bridge: Option<std::sync::Arc<dyn crate::ios::IosClipboardBridge>>,
            ) {
                self.clipboard_bridge.set(bridge);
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

            /// 读取 iOS 剪贴板富载荷（未挂接桥时诚实返回 `CapabilityDenied`）。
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

            /// 写入 iOS 剪贴板富载荷（未挂接桥时诚实返回 `CapabilityDenied`）。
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

            /// 发起 iOS 拖放（未挂接桥时诚实返回 `CapabilityDenied`）。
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

            /// 空壳接收拖放事件（非 iOS 目标恒返回 `CapabilityDenied`）。
            ///
            /// # Errors
            /// 恒返回 [`FormaError::CapabilityDenied`]。
            pub fn push_drag_drop_event(
                &mut self,
                _event: forma_kernel::DragDropEvent,
            ) -> Result<(), FormaError> {
                Err(capability_denied(EXT, REASON))
            }

            /// 排空拖放事件（非 iOS 目标恒空）。
            #[must_use]
            pub fn drain_drag_drop_events(&mut self) -> Vec<forma_kernel::DragDropEvent> {
                Vec::new()
            }
        }
    }

    impl crate::shell::OsShell for IosSurface {
        fn query_permission(
            &self,
            kind: crate::shell::PermissionKind,
        ) -> Result<crate::shell::PermissionStatus, FormaError> {
            crate::shell::query_permission_via_bridge(
                self.permission_bridge.as_deref(),
                "iOS",
                kind,
            )
        }

        fn request_permission(
            &mut self,
            kind: crate::shell::PermissionKind,
        ) -> Result<crate::shell::PermissionStatus, FormaError> {
            crate::shell::request_permission_via_bridge(
                self.permission_bridge.as_deref(),
                "iOS",
                kind,
            )
        }

        /// Forwarded from `UISceneDelegate::scene(_:openURLContexts:)`.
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
        assert!(s.drain_drag_drop_events().is_empty());
        crate::shell::assert_all_os_shell_denied(&mut s);
    }

    #[test]
    fn ios_safe_area_rejects_negative_and_non_finite_without_overwriting() {
        let mut host = super::IosHostState::new();
        let initial = super::IosSafeInsets {
            top: 47.0,
            right: 0.0,
            bottom: 34.0,
            left: 0.0,
        };
        host.set_safe_area(initial).unwrap();
        assert_eq!(host.safe_area(), initial);

        for bad in [
            super::IosSafeInsets {
                top: -1.0,
                ..initial
            },
            super::IosSafeInsets {
                right: f32::NAN,
                ..initial
            },
            super::IosSafeInsets {
                bottom: f32::INFINITY,
                ..initial
            },
            super::IosSafeInsets {
                left: f32::NEG_INFINITY,
                ..initial
            },
        ] {
            assert!(matches!(
                host.set_safe_area(bad),
                Err(forma_kernel::FormaError::InvalidOperation { .. })
            ));
            assert_eq!(host.safe_area(), initial);
        }
    }

    #[test]
    fn ios_scale_factor_and_physical_dims_validate_bounds() {
        for bad in [0.0, -2.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(matches!(
                super::validate_scale_factor(bad),
                Err(forma_kernel::FormaError::InvalidOperation { .. })
            ));
            assert_eq!(super::ios_physical_dims(100.0, 200.0, bad), None);
        }
        assert_eq!(super::validate_scale_factor(3.0).unwrap(), 3.0);
        assert_eq!(super::ios_physical_dims(0.0, 100.0, 2.0), None);
        assert_eq!(super::ios_physical_dims(100.0, 0.0, 2.0), None);
        assert_eq!(super::ios_physical_dims(f32::NAN, 100.0, 2.0), None);
        assert_eq!(
            super::ios_physical_dims(100.0, 200.0, 3.0),
            Some((300, 600))
        );
        assert_eq!(
            super::ios_physical_dims(100_000.0, 100_000.0, 2.0),
            Some((u16::MAX, u16::MAX))
        );
    }

    #[test]
    fn ios_environment_event_queue_is_bounded_fifo_256() {
        use forma_kernel::{ColorScheme, ContrastMode};

        let mut host = super::IosHostState::new();
        host.push_environment_event(super::IosEnvironmentEvent::ColorSchemeChanged(
            ColorScheme::Dark,
        ));
        host.push_environment_event(super::IosEnvironmentEvent::ContrastModeChanged(
            ContrastMode::High,
        ));
        for i in 0..super::MAX_IOS_SIDE_QUEUE {
            host.push_environment_event(super::IosEnvironmentEvent::ReducedMotionChanged(
                i % 2 == 0,
            ));
        }
        let drained = host.take_environment_events();
        assert_eq!(drained.len(), super::MAX_IOS_SIDE_QUEUE);
        // The two oldest events (ColorSchemeChanged + ContrastModeChanged) were evicted.
        assert_eq!(
            drained[0],
            super::IosEnvironmentEvent::ReducedMotionChanged(true)
        );
        assert_eq!(
            drained[super::MAX_IOS_SIDE_QUEUE - 1],
            super::IosEnvironmentEvent::ReducedMotionChanged(false)
        );
        assert!(host.take_environment_events().is_empty());
    }

    #[test]
    fn ios_accesskit_decodes_merges_removes_focus_and_bounds_semantic_actions() {
        use forma_kernel::{
            AccessibilityTree, AxRelation, AxStates, LiveRegion, NodeId, Rect, RiskTier, Role,
        };
        use forma_runtime::{AxAction, encode_tree_update};

        let n1 = NodeId {
            index: 1,
            generation: 3,
        };
        let n2 = NodeId {
            index: 2,
            generation: 5,
        };
        let packed1 = (u64::from(n1.index) << 32) | u64::from(n1.generation);
        let packed2 = (u64::from(n2.index) << 32) | u64::from(n2.generation);

        let mut tree = AccessibilityTree::default();
        tree.register(n1, Role::Button, "保存").unwrap();
        tree.update_states(n1, AxStates::FOCUSED).unwrap();
        tree.update_rect(
            n1,
            Rect {
                x: 8.0,
                y: 12.0,
                width: 96.0,
                height: 44.0,
            },
        )
        .unwrap();
        tree.register(n2, Role::Switch, "深色模式").unwrap();
        tree.update_states(n2, AxStates::CHECKED).unwrap();
        tree.set_live_region(n1, Some(LiveRegion::Polite));
        tree.set_relation(n1, AxRelation::Controls, Some(n2))
            .unwrap();
        tree.set_agent_actions(
            n1,
            vec![forma_kernel::AxAgentAction {
                name: String::from("save"),
                description: String::from("保存草稿"),
                risk: RiskTier::ReversibleMutation,
            }],
        );
        tree.set_focus(Some(n1)).unwrap();
        let initial_bytes = encode_tree_update(&tree.take_tree_update().unwrap(), &tree);

        let mut host = super::IosHostState::new();
        host.apply_accesskit(&initial_bytes).unwrap();
        assert_eq!(host.accessibility_focus(), Some(packed1));
        let els = host.accessibility_elements();
        assert_eq!(els.len(), 2);
        assert_eq!(els[0].trait_name, "button");
        assert_eq!(els[0].label, "保存");
        assert!(els[0].focused);
        assert!(els[0].enabled);
        assert_eq!(els[0].rect, Some([8.0, 12.0, 96.0, 44.0]));
        assert_eq!(els[0].live_region, LiveRegion::Polite);
        assert_eq!(els[0].relations, vec![(AxRelation::Controls, packed2)]);
        assert_eq!(els[0].agent_actions.len(), 1);
        assert_eq!(els[1].trait_name, "switch");
        assert!(els[1].checked);

        // Corrupt payload must fail without mutating the snapshot.
        assert!(matches!(
            host.apply_accesskit(&[0xFF, 0x00]),
            Err(forma_kernel::FormaError::InvalidOperation { .. })
        ));
        assert_eq!(host.accessibility_elements().len(), 2);
        assert_eq!(host.accessibility_focus(), Some(packed1));

        // Remove focused node n1 -> focus clears while n2 stays intact.
        tree.unregister(n1).unwrap();
        let remove_bytes = encode_tree_update(&tree.take_tree_update().unwrap(), &tree);
        host.apply_accesskit(&remove_bytes).unwrap();
        assert_eq!(host.accessibility_focus(), None);
        assert_eq!(host.accessibility_elements().len(), 1);
        assert_eq!(host.accessibility_elements()[0].id, packed2);

        // Semantic action queue: bounded FIFO 256, stale node IDs filtered on take.
        host.push_semantic_action(packed1, AxAction::Press);
        for i in 0..(super::MAX_IOS_SIDE_QUEUE + 5) {
            host.push_semantic_action(packed2, AxAction::SetValue(format!("v{i}")));
        }
        let actions = host.take_semantic_actions();
        assert_eq!(actions.len(), super::MAX_IOS_SIDE_QUEUE);
        assert_eq!(actions[0], (n2, AxAction::SetValue("v5".to_owned())));
        assert_eq!(
            actions[super::MAX_IOS_SIDE_QUEUE - 1],
            (n2, AxAction::SetValue("v260".to_owned()))
        );
        assert!(host.take_semantic_actions().is_empty());

        // Stale-only action is filtered cleanly.
        host.push_semantic_action(packed1, AxAction::Press);
        assert!(host.take_semantic_actions().is_empty());
    }

    #[test]
    fn ios_env_batch_dedup_updates_theme_provider_once() {
        use super::{IosEnvironmentEvent, apply_ios_environment_events};
        use forma_kernel::{ColorScheme, ContrastMode};

        let mut provider = forma_runtime::ThemeProvider::new(
            forma_runtime::Platform::Ios,
            ColorScheme::Light,
            ContrastMode::Standard,
        );
        assert!(apply_ios_environment_events(
            &mut provider,
            &[
                IosEnvironmentEvent::ColorSchemeChanged(ColorScheme::Dark),
                IosEnvironmentEvent::ColorSchemeChanged(ColorScheme::Dark),
                IosEnvironmentEvent::ContrastModeChanged(ContrastMode::High),
            ],
        ));
        assert_eq!(provider.recompute_count(), 2);
        assert!(!apply_ios_environment_events(
            &mut provider,
            &[
                IosEnvironmentEvent::ColorSchemeChanged(ColorScheme::Dark),
                IosEnvironmentEvent::ContrastModeChanged(ContrastMode::High),
            ],
        ));
        assert_eq!(provider.recompute_count(), 2);
    }

    #[test]
    fn ios_surface_clipboard_bridge_delegates_and_validates() {
        use std::sync::{Arc, Mutex};

        use forma_kernel::{ClipboardPayload, FormaError};

        struct Bridge(Mutex<ClipboardPayload>);
        impl crate::ios::IosClipboardBridge for Bridge {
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

        let mut s = crate::ios::IosSurface::new();
        let payload = ClipboardPayload {
            plain_text: Some("ios".to_owned()),
            html: Some("<em>ios</em>".to_owned()),
            image_rgba: None,
            file_uris: vec!["file:///tmp/a.txt".to_owned()],
        };
        assert!(matches!(
            s.read_clipboard_payload(),
            Err(FormaError::CapabilityDenied { .. })
        ));
        s.set_clipboard_bridge(Some(Arc::new(Bridge(Mutex::new(
            ClipboardPayload::default(),
        )))));
        let bad_nul = ClipboardPayload::from_plain_text("ios\0bad");
        assert!(matches!(
            s.write_clipboard_payload(&bad_nul),
            Err(FormaError::InvalidOperation { .. })
        ));
        s.write_clipboard_payload(&payload).unwrap();
        assert_eq!(s.read_clipboard_payload().unwrap(), payload);
        s.start_drag_drop(&payload).unwrap();
        s.set_clipboard_bridge(None);
        assert!(matches!(
            s.write_clipboard_payload(&payload),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }
}
