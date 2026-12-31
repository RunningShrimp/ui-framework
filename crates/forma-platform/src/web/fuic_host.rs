//! Web 端直连 `FUIC` v2 / `FUEV` v2 协议宿主(`wasm32` 零 `rquickjs`,`SPEC-V2-02`)。
//!
//! 本模块提供纯宿主可测的 [`FuicWebHost`],直接复用 [`FrameEngine`] 与
//! [`UiCommandExecutor`] 完成 `FUIC` v2 命令提交、P0–P7 帧推进、手势结果转发及
//! `FUEV` v2 事件回传,不依赖 `forma-runtime-ts` 或 `rquickjs`。
//! 仅 `thread_local!` 与 `#[wasm_bindgen]` 导出函数门控在 `target_arch = "wasm32"`。

#[cfg(feature = "cpu")]
use forma_kernel::PixelBuffer;
use forma_kernel::{EventType, FormaError, InputSource, Key, NodeId, PointerButton, ReactiveGraph};
use forma_runtime::{
    EngineInput, ExtendedEngineInput, FrameEngine, Point, Size, UiCommandExecutor,
};

use crate::web::mapping;

/// 直连 `FUIC` v2 / `FUEV` v2 的平台无关 Web 宿主(`SPEC-V2-02` §4.3)。
pub struct FuicWebHost {
    engine: FrameEngine,
    executor: UiCommandExecutor,
    graph: ReactiveGraph,
    #[cfg(all(target_arch = "wasm32", feature = "cpu", feature = "fuic-wasm-exports"))]
    width: u16,
    #[cfg(all(target_arch = "wasm32", feature = "cpu", feature = "fuic-wasm-exports"))]
    height: u16,
    #[cfg(feature = "cpu")]
    needs_tick: bool,
}

impl FuicWebHost {
    /// 构造指定逻辑视口尺寸(px)的 [`FuicWebHost`]。
    #[must_use]
    pub fn new(width: u16, height: u16) -> Self {
        crate::install_system_locale_provider();
        let w = width.max(1);
        let h = height.max(1);
        let viewport = Size {
            width: f32::from(w),
            height: f32::from(h),
        };
        let mut engine = FrameEngine::new(viewport);
        engine.set_locale(crate::query_system_locale());
        #[cfg(feature = "cpu")]
        engine.set_backend(Box::new(forma_render::CpuBackend::new(w, h)));
        Self {
            engine,
            executor: UiCommandExecutor::new(),
            graph: ReactiveGraph::new(),
            #[cfg(all(target_arch = "wasm32", feature = "cpu", feature = "fuic-wasm-exports"))]
            width: w,
            #[cfg(all(target_arch = "wasm32", feature = "cpu", feature = "fuic-wasm-exports"))]
            height: h,
            #[cfg(feature = "cpu")]
            needs_tick: true,
        }
    }

    /// 动态注册字体字节到内部 [`FrameEngine`],并失效相关缓存以便下一帧生效。
    pub fn register_font_data(&mut self, data: Vec<u8>) {
        self.engine.register_font_data(data);
        #[cfg(feature = "cpu")]
        {
            self.needs_tick = true;
        }
    }

    /// 解码并原子预检执行一帧 `FUIC` v2 二进制批次,返回本次提交的根节点命令 ID。
    ///
    /// # Errors
    /// 线协议魔数/版本(如 v1)/截断/校验失败或 P3 守卫违规时返回 [`FormaError`],
    /// 引擎与既有根节点状态保持不变。
    pub fn submit_fuic(&mut self, bytes: &[u8]) -> Result<u32, FormaError> {
        let root_cmd = self.executor.apply_bytes(&mut self.engine, bytes)?;
        #[cfg(feature = "cpu")]
        {
            self.needs_tick = true;
        }
        Ok(root_cmd.0)
    }

    /// 排空自上次调用以来累积的事件并编码为 `FUEV` v2 二进制帧。
    ///
    /// # Errors
    /// 事件批次超过线协议容量上限或编码校验失败时返回 [`FormaError`]。
    pub fn drain_events(&mut self) -> Result<Vec<u8>, FormaError> {
        self.executor.drain_events_bytes()
    }

    /// 推进一帧 P0–P7 循环并将引擎手势结果转发至 [`UiCommandExecutor`]。
    ///
    /// 尚未提交根节点时安全空操作并返回 `Ok(())`。
    ///
    /// # Errors
    /// 帧循环违反响应式深度/闭环/布局轮次等不变式时返回 [`FormaError`]。
    pub fn tick_with_inputs(&mut self, inputs: &[EngineInput]) -> Result<(), FormaError> {
        let Some(root) = self.root() else {
            return Ok(());
        };
        self.engine.tick_with_inputs(&self.graph, root, inputs)?;
        #[cfg(feature = "cpu")]
        {
            self.needs_tick = false;
        }
        let outcomes = self.engine.drain_gesture_outcomes();
        if !outcomes.is_empty() {
            self.executor.dispatch_gesture_outcomes(&outcomes);
        }
        Ok(())
    }

    /// 派发单次指针事件(`down`/`up`/`move`,坐标须有限,按键 `0`=Primary/`1`=Middle/`2`=Secondary)。
    ///
    /// # Errors
    /// 坐标非有限、事件类型或按键编号非法,或帧循环出错时返回 [`FormaError`]。
    pub fn dispatch_pointer(
        &mut self,
        kind: &str,
        x: f32,
        y: f32,
        button: u8,
    ) -> Result<(), FormaError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(FormaError::InvalidOperation {
                reason: String::from("pointer coordinates must be finite"),
            });
        }
        let event_type = match kind {
            "down" | "pointerdown" => EventType::PointerDown,
            "up" | "pointerup" => EventType::PointerUp,
            "move" | "pointermove" => EventType::PointerMove,
            other => {
                return Err(FormaError::InvalidOperation {
                    reason: format!("unsupported pointer event kind: {other}"),
                });
            }
        };
        let pointer_button = match button {
            0 => PointerButton::Primary,
            1 => PointerButton::Middle,
            2 => PointerButton::Secondary,
            other => {
                return Err(FormaError::InvalidOperation {
                    reason: format!("unsupported pointer button: {other}"),
                });
            }
        };
        let Some(root) = self.root() else {
            return Ok(());
        };
        let ext = [ExtendedEngineInput::Pointer {
            event_type,
            button: pointer_button,
            at: Point { x, y },
            source: InputSource::Human,
        }];
        self.engine
            .tick_with_extended_inputs(&self.graph, root, &[], &ext)?;
        #[cfg(feature = "cpu")]
        {
            self.needs_tick = false;
        }
        let outcomes = self.engine.drain_gesture_outcomes();
        if !outcomes.is_empty() {
            self.executor.dispatch_gesture_outcomes(&outcomes);
        }
        Ok(())
    }

    /// 派发单次键盘事件(`down=true` 为 `KeyDown`,否则 `KeyUp`;DOM 键名映射与 `WebSurface` 一致)。
    ///
    /// # Errors
    /// 帧循环出错时返回 [`FormaError`]。
    pub fn dispatch_key(&mut self, down: bool, key: &str) -> Result<(), FormaError> {
        let event_type = if down {
            EventType::KeyDown
        } else {
            EventType::KeyUp
        };
        let mapped = map_dom_key(key);
        self.tick_with_inputs(&[mapping::key(event_type, mapped, false)])
    }

    /// 使用 [`forma_render::CpuBackend`] 渲染并返回当前帧 RGBA8 像素缓冲。
    ///
    /// # Errors
    /// 帧推进或后端像素回读失败时返回 [`FormaError`]。
    #[cfg(feature = "cpu")]
    pub fn render_rgba(&mut self) -> Result<PixelBuffer, FormaError> {
        if self.needs_tick {
            self.tick_with_inputs(&[])?;
        }
        self.engine.capture_rgba()
    }

    /// 返回当前已提交且仍存活的根节点 [`NodeId`]。
    #[must_use]
    pub fn root(&self) -> Option<NodeId> {
        let cmd_id = self.executor.root_command_id()?;
        self.executor.node_id(cmd_id)
    }

    /// 检查当前帧相位是否允许写操作(委托 [`FrameEngine::check_write_guard`])。
    ///
    /// # Errors
    /// 当前处于 P3–P7 禁写相位时返回 [`FormaError::GuardViolation`]。
    pub fn check_write_guard(&self) -> Result<(), FormaError> {
        self.engine.check_write_guard()
    }
}

fn map_dom_key(key: &str) -> Option<Key> {
    match key {
        "Tab" => Some(Key::Tab),
        "Enter" => Some(Key::Enter),
        " " | "Space" => Some(Key::Space),
        "Escape" => Some(Key::Escape),
        "ArrowUp" => Some(Key::ArrowUp),
        "ArrowDown" => Some(Key::ArrowDown),
        "ArrowLeft" => Some(Key::ArrowLeft),
        "ArrowRight" => Some(Key::ArrowRight),
        "Backspace" => Some(Key::Backspace),
        "Delete" => Some(Key::Delete),
        "Home" => Some(Key::Home),
        "End" => Some(Key::End),
        _ => None,
    }
}

#[cfg(all(target_arch = "wasm32", feature = "fuic-wasm-exports"))]
mod wasm_exports {
    use core::cell::RefCell;

    use forma_kernel::FormaError;
    use wasm_bindgen::JsValue;
    use wasm_bindgen::prelude::wasm_bindgen;

    use super::FuicWebHost;

    thread_local! {
        static HOST: RefCell<Option<FuicWebHost>> = const { RefCell::new(None) };
        #[cfg(feature = "cpu")]
        static CANVAS: RefCell<Option<crate::web::CanvasTarget>> = const { RefCell::new(None) };
    }

    fn with_host<R>(
        f: impl FnOnce(&mut FuicWebHost) -> Result<R, FormaError>,
    ) -> Result<R, JsValue> {
        HOST.with(|cell| {
            let mut slot = cell
                .try_borrow_mut()
                .map_err(|_| JsValue::from_str("FuicWebHost is already mutably borrowed"))?;
            let host = slot.as_mut().ok_or_else(|| {
                JsValue::from_str("FuicWebHost not initialized; call init_fuic_web_host first")
            })?;
            f(host).map_err(|err| JsValue::from_str(&err.to_string()))
        })
    }

    /// 初始化当前线程的 `wasm32` [`FuicWebHost`] 单例(`SPEC-V2-02`)。
    #[wasm_bindgen]
    pub fn init_fuic_web_host(width: u16, height: u16) {
        HOST.with(|cell| {
            if let Ok(mut slot) = cell.try_borrow_mut() {
                *slot = Some(FuicWebHost::new(width, height));
            }
        });
    }

    /// 向已初始化的 [`FuicWebHost`] 提交 `FUIC` v2 二进制批次,返回根命令节点 ID。
    ///
    /// # Errors
    /// 宿主未初始化、重入借用或批次解码/预检失败时返回 `JsValue` 错误消息。
    #[wasm_bindgen]
    pub fn submit_fuic(bytes: &[u8]) -> Result<u32, JsValue> {
        with_host(|host| host.submit_fuic(bytes))
    }

    /// 推进一帧 P0–P7 循环并将手势结果排入 `FUEV` v2 事件队列。
    ///
    /// 未搭配 `WebSurface` 时,浏览器 `requestAnimationFrame` 应在
    /// `submit_fuic` 与 `drain_events` 之间调用本函数。
    ///
    /// # Errors
    /// 宿主未初始化、重入借用或帧循环失败时返回 `JsValue` 错误消息。
    #[wasm_bindgen]
    pub fn tick_fuic_web_host() -> Result<(), JsValue> {
        with_host(|host| host.tick_with_inputs(&[]))
    }

    /// 排空已初始化 [`FuicWebHost`] 的待发事件并返回 `FUEV` v2 二进制帧。
    ///
    /// # Errors
    /// 宿主未初始化、重入借用或事件编码失败时返回 `JsValue` 错误消息。
    #[wasm_bindgen]
    pub fn drain_events() -> Result<Vec<u8>, JsValue> {
        with_host(FuicWebHost::drain_events)
    }

    /// 检查当前帧相位是否允许写操作(`Ok(())` 成功,禁写相位返回 `JsValue` 错误)。
    ///
    /// # Errors
    /// 宿主未初始化、重入借用或处于 P3–P7 禁写相位时返回 `JsValue` 错误消息。
    #[wasm_bindgen]
    pub fn check_write_guard() -> Result<(), JsValue> {
        with_host(|host| host.check_write_guard())
    }

    /// 将 [`FuicWebHost`] 的 CPU 呈现目标绑定到指定 `<canvas>` 元素 ID。
    ///
    /// # Errors
    /// 找不到画布、无 2D 上下文或重入借用时返回 `JsValue` 错误消息。
    #[cfg(feature = "cpu")]
    #[wasm_bindgen]
    pub fn attach_fuic_canvas(canvas_id: &str) -> Result<(), JsValue> {
        let target = crate::web::CanvasTarget::attach(canvas_id)?;
        let initial_size = HOST.with(|cell| {
            cell.try_borrow()
                .ok()
                .and_then(|slot| slot.as_ref().map(|h| (h.width, h.height)))
        });
        if let Some((w, h)) = initial_size {
            target.set_backing_size(u32::from(w), u32::from(h));
        }
        CANVAS.with(|cell| {
            let mut slot = cell
                .try_borrow_mut()
                .map_err(|_| JsValue::from_str("FuicWebHost canvas is already mutably borrowed"))?;
            *slot = Some(target);
            Ok(())
        })
    }

    /// 渲染一帧 RGBA 像素并提交至已绑定的 `<canvas>`。
    ///
    /// # Errors
    /// 宿主或画布未初始化、重入借用、帧渲染或像素提交失败时返回 `JsValue` 错误消息。
    #[cfg(feature = "cpu")]
    #[wasm_bindgen]
    pub fn render_fuic_frame() -> Result<(), JsValue> {
        use forma_runtime::{PresentFrame, PresentTarget, WindowId};

        let frame = with_host(FuicWebHost::render_rgba)?;
        CANVAS.with(|cell| {
            let mut slot = cell
                .try_borrow_mut()
                .map_err(|_| JsValue::from_str("FuicWebHost canvas is already mutably borrowed"))?;
            let target = slot.as_mut().ok_or_else(|| {
                JsValue::from_str("FuicWebHost canvas not attached; call attach_fuic_canvas first")
            })?;
            if target.canvas().width() != frame.width || target.canvas().height() != frame.height {
                target.set_backing_size(frame.width, frame.height);
            }
            target
                .present_frame(
                    WindowId(1),
                    PresentFrame::CpuPixels {
                        pixels: std::sync::Arc::new(frame),
                        damage: Vec::new(),
                    },
                )
                .map(|_| ())
                .map_err(|err| JsValue::from_str(&err.to_string()))
        })
    }

    /// 向已初始化的 [`FuicWebHost`] 动态注册字体字节。
    ///
    /// # Errors
    /// 字节为空、宿主未初始化或重入借用时返回 `JsValue` 错误消息。
    #[cfg(feature = "cpu")]
    #[wasm_bindgen]
    pub fn register_fuic_font(bytes: &[u8]) -> Result<(), JsValue> {
        if bytes.is_empty() {
            return Err(JsValue::from_str("font bytes must not be empty"));
        }
        with_host(|host| {
            host.register_font_data(bytes.to_vec());
            Ok(())
        })
    }

    /// 向已初始化的 [`FuicWebHost`] 派发指针事件(`kind`: `down`/`up`/`move`,坐标须有限)。
    ///
    /// # Errors
    /// 宿主未初始化、重入借用、参数非法或帧循环失败时返回 `JsValue` 错误消息。
    #[cfg(feature = "cpu")]
    #[wasm_bindgen]
    pub fn dispatch_fuic_pointer(kind: &str, x: f32, y: f32, button: u8) -> Result<(), JsValue> {
        with_host(|host| host.dispatch_pointer(kind, x, y, button))
    }

    /// 向已初始化的 [`FuicWebHost`] 派发键盘事件。
    ///
    /// # Errors
    /// 宿主未初始化、重入借用或帧循环失败时返回 `JsValue` 错误消息。
    #[cfg(feature = "cpu")]
    #[wasm_bindgen]
    pub fn dispatch_fuic_key(down: bool, key: &str) -> Result<(), JsValue> {
        with_host(|host| host.dispatch_key(down, key))
    }
}

#[cfg(all(target_arch = "wasm32", feature = "cpu", feature = "fuic-wasm-exports"))]
pub use wasm_exports::{
    attach_fuic_canvas, dispatch_fuic_key, dispatch_fuic_pointer, register_fuic_font,
    render_fuic_frame,
};
#[cfg(all(target_arch = "wasm32", feature = "fuic-wasm-exports"))]
pub use wasm_exports::{
    check_write_guard, drain_events, init_fuic_web_host, submit_fuic, tick_fuic_web_host,
};

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::FuicWebHost;
    use forma_kernel::{CommandId, EventType, FormaError, Key, Role};
    use forma_runtime::ir_schema::{CommandNodeId, NodeKind};
    use forma_runtime::{
        ColorSpec, Insets, ModifierMode, ModifierOp, RadiusSpec, SizeSpec, UiCommand, UiEvent,
        decode_events, encode_batch,
    };

    use crate::web::mapping;

    #[test]
    fn fuic_web_host_roundtrips_batch_and_drains_fuev_v2() {
        let mut host = FuicWebHost::new(400, 300);
        assert!(host.root().is_none());

        let root = CommandNodeId(1);
        let btn = CommandNodeId(2);
        let bytes = encode_batch(&[
            UiCommand::CreateNode {
                id: root,
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::CreateNode {
                id: btn,
                kind: NodeKind::Button,
                key: None,
            },
            UiCommand::SetModifiers {
                id: btn,
                mode: ModifierMode::Replace,
                ops: vec![
                    ModifierOp::AxRole(Role::Button),
                    ModifierOp::AxName(String::from("Go")),
                    ModifierOp::Command(CommandId(7)),
                ],
            },
            UiCommand::InsertChild {
                parent: root,
                child: btn,
                index: None,
            },
            UiCommand::Commit { root },
        ])
        .unwrap();

        let committed = host.submit_fuic(&bytes).unwrap();
        assert_eq!(committed, root.0);
        assert!(host.root().is_some());
        assert!(host.check_write_guard().is_ok());

        let inputs = [
            mapping::key(EventType::KeyDown, Some(Key::Tab), false),
            mapping::key(EventType::KeyDown, Some(Key::Enter), false),
        ];
        host.tick_with_inputs(&inputs).unwrap();

        let event_bytes = host.drain_events().unwrap();
        let events = decode_events(&event_bytes).unwrap();
        assert!(
            events.contains(&UiEvent::Command(CommandId(7))),
            "expected Command(7) in {events:?}"
        );
    }

    #[test]
    fn fuic_web_host_rejects_v1_and_malformed_bytes() {
        let mut host = FuicWebHost::new(320, 240);

        let v1_err = host.submit_fuic(b"FUIC\x01\0\0\0\0\0");
        assert!(matches!(v1_err, Err(FormaError::InvalidOperation { .. })));
        assert!(host.root().is_none());

        let trunc_err = host.submit_fuic(b"FUIC\x02");
        assert!(matches!(
            trunc_err,
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(host.root().is_none());
    }

    #[test]
    fn fuic_web_host_rejects_non_finite_or_invalid_pointer_inputs() {
        let mut host = FuicWebHost::new(160, 120);
        assert!(matches!(
            host.dispatch_pointer("down", f32::NAN, 10.0, 0),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            host.dispatch_pointer("down", 10.0, f32::INFINITY, 0),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            host.dispatch_pointer("hover", 10.0, 10.0, 0),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            host.dispatch_pointer("down", 10.0, 10.0, 9),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(host.dispatch_key(true, "Tab").is_ok());
    }

    #[cfg(feature = "cpu")]
    #[test]
    fn fuic_web_host_renders_non_uniform_rgba_and_registers_font_data() {
        let mut host = FuicWebHost::new(160, 80);
        let root = CommandNodeId(1);
        let card = CommandNodeId(2);
        let label = CommandNodeId(3);
        let bytes = encode_batch(&[
            UiCommand::CreateNode {
                id: root,
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::SetModifiers {
                id: root,
                mode: ModifierMode::Replace,
                ops: vec![
                    ModifierOp::Width(SizeSpec::Fixed(160.0)),
                    ModifierOp::Height(SizeSpec::Fixed(80.0)),
                    ModifierOp::Padding(Insets {
                        top: 10.0,
                        right: 10.0,
                        bottom: 10.0,
                        left: 10.0,
                    }),
                    ModifierOp::Gap(6.0),
                    ModifierOp::Background(ColorSpec::Literal([240, 244, 248, 255])),
                ],
            },
            UiCommand::CreateNode {
                id: card,
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::SetModifiers {
                id: card,
                mode: ModifierMode::Replace,
                ops: vec![
                    ModifierOp::Width(SizeSpec::Fixed(96.0)),
                    ModifierOp::Height(SizeSpec::Fixed(24.0)),
                    ModifierOp::Background(ColorSpec::Literal([37, 99, 235, 255])),
                    ModifierOp::CornerRadius(RadiusSpec::Explicit([4.0, 4.0, 4.0, 4.0])),
                ],
            },
            UiCommand::CreateNode {
                id: label,
                kind: NodeKind::Text,
                key: None,
            },
            UiCommand::SetModifiers {
                id: label,
                mode: ModifierMode::Replace,
                ops: vec![
                    ModifierOp::Foreground(ColorSpec::Literal([15, 23, 42, 255])),
                    ModifierOp::AxRole(Role::Text),
                    ModifierOp::AxName(String::from("Forma")),
                ],
            },
            UiCommand::SetText {
                id: label,
                text: String::from("Forma"),
                role_discriminant: 4,
                multiline: false,
            },
            UiCommand::InsertChild {
                parent: root,
                child: card,
                index: None,
            },
            UiCommand::InsertChild {
                parent: root,
                child: label,
                index: None,
            },
            UiCommand::Commit { root },
        ])
        .unwrap();

        host.submit_fuic(&bytes).unwrap();
        let before = host.render_rgba().unwrap();
        assert_eq!(before.width, 160);
        assert_eq!(before.height, 80);
        assert_eq!(before.rgba.len(), 160 * 80 * 4);
        let first_px = [
            before.rgba[0],
            before.rgba[1],
            before.rgba[2],
            before.rgba[3],
        ];
        assert!(
            before
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|px| px != &first_px),
            "expected non-uniform RGBA pixels for styled FUIC v2 batch"
        );

        let font_bytes = include_bytes!("../../../forma-text/assets/NotoSans-Regular.ttf").to_vec();
        host.register_font_data(font_bytes);
        let after = host.render_rgba().unwrap();
        assert_eq!(after.width, 160);
        assert_eq!(after.height, 80);
        assert_eq!(after.rgba.len(), 160 * 80 * 4);
        let after_first = [after.rgba[0], after.rgba[1], after.rgba[2], after.rgba[3]];
        assert!(
            after
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|px| px != &after_first),
            "expected non-uniform RGBA pixels after register_font_data"
        );
    }
}
