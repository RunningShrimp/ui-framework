//! 窗口生命周期与事件模型(壳层 M1)。

use crate::FrameEngine;
use forma_kernel::FormaError;
use forma_layout::Size;

use crate::platform::PlatformCapabilities;

/// 窗口句柄(壳层内唯一;跨窗口会话由宿主维护映射)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WindowId(pub u64);

/// 打开窗口所需的规格。
#[derive(Clone, Debug, PartialEq)]
pub struct WindowSpec {
    /// 窗口标题。
    pub title: String,
    /// 逻辑宽(px)。
    pub width: u32,
    /// 逻辑高(px)。
    pub height: u32,
    /// 缩放因子(DLP/高 DPI 输入)。
    pub scale_factor: f32,
}

impl WindowSpec {
    /// 以标题与逻辑尺寸构造(缩放因子 1.0)。
    #[must_use]
    pub fn new(title: impl Into<String>, width: u32, height: u32) -> Self {
        Self {
            title: title.into(),
            width,
            height,
            scale_factor: 1.0,
        }
    }

    /// 指定缩放因子。
    #[must_use]
    pub fn with_scale(mut self, scale_factor: f32) -> Self {
        self.scale_factor = scale_factor;
        self
    }

    /// 逻辑尺寸。
    #[must_use]
    pub fn size(&self) -> Size<f32> {
        Size {
            width: self.width as f32,
            height: self.height as f32,
        }
    }
}

/// 壳层事件(P0 输入源之一;P6 驱动信号).
#[derive(Clone, Debug, PartialEq)]
pub enum ShellEvent {
    /// 窗口已创建(壳层确认后首个事件)。
    Opened {
        /// 窗口句柄。
        id: WindowId,
    },
    /// 窗口尺寸或缩放变化。
    Resized {
        /// 窗口句柄。
        id: WindowId,
        /// 新逻辑宽(px)。
        width: u32,
        /// 新逻辑高(px)。
        height: u32,
        /// 新缩放因子。
        scale_factor: f32,
    },
    /// 只发生缩放变化(尺寸未变)。
    ScaleChanged {
        /// 窗口句柄。
        id: WindowId,
        /// 新缩放因子。
        scale_factor: f32,
    },
    /// 焦点获得/失去(输入法候选窗与键盘路由依赖)。
    FocusChanged {
        /// 窗口句柄。
        id: WindowId,
        /// 是否获得焦点。
        focused: bool,
    },
    /// 壳层请求重绘(P6 提交时机)。
    RedrawRequested {
        /// 窗口句柄。
        id: WindowId,
    },
    /// 用户请求关闭窗口(宿主应在下一帧末退出)。
    CloseRequested {
        /// 窗口句柄。
        id: WindowId,
    },
    /// 输入法组合开始(焦点文本节点进入预编辑态;文本 M8.4)。
    CompositionBegan {
        /// 窗口句柄。
        id: WindowId,
    },
    /// 输入法预编辑文本更新(替换当前预编辑区间;文本 M8.4)。
    CompositionUpdated {
        /// 窗口句柄。
        id: WindowId,
        /// 当前预编辑文本。
        text: String,
    },
    /// 输入法组合提交(最终文本整体作为单个撤销步入史;文本 M8.4)。
    CompositionEnded {
        /// 窗口句柄。
        id: WindowId,
        /// 提交的最终文本。
        text: String,
    },
    /// 输入法组合取消(还原组合前内容且不产生历史;文本 M8.4)。
    CompositionCancelled {
        /// 窗口句柄。
        id: WindowId,
    },
    /// 可打印字符输入(无输入法组合的普通键入;文本 M8.6)。
    ///
    /// 平台后端把「单字符按键」翻译成该事件,宿主经 [`apply_event`]
    /// 落入当前聚焦文本叶;与组合输入共用同一条编辑路径。
    TextInput {
        /// 窗口句柄。
        id: WindowId,
        /// 输入的字符(通常长度 1,UTF-8)。
        text: String,
    },
}

/// 平台表面实现(窗口后端)。
pub trait Surface {
    /// 打开窗口;失败 → [`FormaError::InvalidOperation`]。
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError>;

    /// 排空自上次轮询以来的事件(顺序即发生顺序)。
    fn poll(&mut self) -> Vec<ShellEvent>;

    /// 关闭窗口(幂等:已关闭仍返回 Ok)。
    fn close(&mut self, id: WindowId) -> Result<(), FormaError>;

    /// 更新标题。
    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError>;

    /// 请求壳层下一轮重绘。
    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError>;

    /// 当前逻辑尺寸。
    fn size(&self, id: WindowId) -> Option<Size<f32>>;

    /// 当前缩放因子。
    fn scale_factor(&self, id: WindowId) -> Option<f32>;

    /// 当前窗口是否仍打开。
    fn is_open(&self, id: WindowId) -> bool;

    /// 显式报告本表面真实支持的能力位(`SPEC-04-R1.2`)。
    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities::NONE
    }

    /// Update native OS cursor shape for `id` (`SPEC-V4-04-R1`).
    /// Unsupported platforms MUST return [`FormaError::CapabilityDenied`].
    fn set_cursor(
        &mut self,
        _id: WindowId,
        _cursor: forma_kernel::CursorIcon,
    ) -> Result<(), FormaError> {
        Err(crate::platform::capability_denied(
            "cursor",
            "cursor shape not supported on this platform",
        ))
    }

    /// Push the focused text layout hit-test snapshot for native IME `characterIndexForPoint:`.
    fn update_ime_hit_test(&mut self, _id: WindowId, _snapshot: Option<crate::ImeHitTestSnapshot>) {
    }
}

/// 把壳层事件应用到引擎;返回 `true` 表示宿主应退出事件泵(关闭请求)。
///
/// 尺寸/缩放事件更新 [`FrameEngine::viewport`],由下一次 `tick` 走 P3 重排。
pub fn apply_event(engine: &mut FrameEngine, event: &ShellEvent) -> bool {
    match event {
        ShellEvent::Resized { width, height, .. } => {
            let _ = engine.set_viewport(Size {
                width: *width as f32,
                height: *height as f32,
            });
            false
        }
        ShellEvent::CloseRequested { .. } => true,
        ShellEvent::CompositionBegan { .. } => {
            engine.begin_composition_to_focus();
            false
        }
        ShellEvent::CompositionUpdated { text, .. } => {
            engine.update_composition_to_focus(text);
            false
        }
        ShellEvent::CompositionEnded { text, .. } => {
            engine.commit_composition_to_focus(text);
            false
        }
        ShellEvent::CompositionCancelled { .. } => {
            engine.cancel_composition_to_focus();
            false
        }
        ShellEvent::TextInput { text, .. } => {
            engine.insert_text_to_focus(text);
            false
        }
        ShellEvent::Opened { .. }
        | ShellEvent::ScaleChanged { .. }
        | ShellEvent::FocusChanged { .. }
        | ShellEvent::RedrawRequested { .. } => false,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn engine() -> FrameEngine {
        FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        })
    }

    #[test]
    fn window_spec_size_and_scale_roundtrip() {
        let spec = WindowSpec::new("w", 640, 480).with_scale(2.0);
        assert_eq!(spec.size().width, 640.0);
        assert_eq!(spec.size().height, 480.0);
        assert_eq!(spec.scale_factor, 2.0);
    }

    #[test]
    fn text_input_event_inserts_character_at_focused_text_leaf() {
        use forma_kernel::Role;

        let mut engine = engine();
        let node = engine.create_node();
        engine.set_leaf_text(node, "ab", 14.0, 400, None);
        engine.register_ax(node, Role::TextInput, "昵称").unwrap();
        engine.set_focus(Some(node)).unwrap();
        // 光标缺省在 0(文本 M8.3 语义),字符插在句首。
        let exit = apply_event(
            &mut engine,
            &ShellEvent::TextInput {
                id: WindowId(1),
                text: "a".into(),
            },
        );
        assert!(!exit);
        let content = engine.leaf_text(node).map(|leaf| leaf.content.as_str());
        assert_eq!(content, Some("aab"));
        assert_eq!(engine.caret(node), Some(1));
    }

    #[test]
    fn resize_event_updates_engine_viewport() {
        let mut engine = engine();
        let exit = apply_event(
            &mut engine,
            &ShellEvent::Resized {
                id: WindowId(1),
                width: 800,
                height: 600,
                scale_factor: 1.0,
            },
        );
        assert!(!exit);
        assert_eq!(engine.viewport().width, 800.0);
        assert_eq!(engine.viewport().height, 600.0);
    }

    #[test]
    fn close_request_asks_host_to_exit() {
        let mut engine = engine();
        assert!(apply_event(
            &mut engine,
            &ShellEvent::CloseRequested { id: WindowId(1) }
        ));
    }

    #[test]
    fn redraw_and_focus_events_keep_running() {
        let mut engine = engine();
        assert!(!apply_event(
            &mut engine,
            &ShellEvent::RedrawRequested { id: WindowId(9) }
        ));
        assert!(!apply_event(
            &mut engine,
            &ShellEvent::FocusChanged {
                id: WindowId(9),
                focused: false
            }
        ));
    }
}
