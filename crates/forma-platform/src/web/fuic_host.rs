//! Web 端直连 `FUIC` v2 / `FUEV` v2 协议宿主(`wasm32` 零 `rquickjs`,`SPEC-V2-02`)。
//!
//! 本模块提供纯宿主可测的 [`FuicWebHost`],直接复用 [`FrameEngine`] 与
//! [`UiCommandExecutorV2`] 完成 `FUIC` v2 命令提交、P0–P7 帧推进、手势结果转发及
//! `FUEV` v2 事件回传,不依赖 `forma-runtime-ts` 或 `rquickjs`。
//! 仅 `thread_local!` 与 `#[wasm_bindgen]` 导出函数门控在 `target_arch = "wasm32"`。

use forma_kernel::{FormaError, NodeId, ReactiveGraph};
use forma_layout::Size;
use forma_runtime::{EngineInput, FrameEngine, UiCommandExecutorV2};

/// 直连 `FUIC` v2 / `FUEV` v2 的平台无关 Web 宿主(`SPEC-V2-02` §4.3)。
pub struct FuicWebHost {
    engine: FrameEngine,
    executor: UiCommandExecutorV2,
    graph: ReactiveGraph,
}

impl FuicWebHost {
    /// 构造指定逻辑视口尺寸(px)的 [`FuicWebHost`]。
    #[must_use]
    pub fn new(width: u16, height: u16) -> Self {
        let viewport = Size {
            width: f32::from(width.max(1)),
            height: f32::from(height.max(1)),
        };
        Self {
            engine: FrameEngine::new(viewport),
            executor: UiCommandExecutorV2::new(),
            graph: ReactiveGraph::new(),
        }
    }

    /// 解码并原子预检执行一帧 `FUIC` v2 二进制批次,返回本次提交的根节点命令 ID。
    ///
    /// # Errors
    /// 线协议魔数/版本(如 v1)/截断/校验失败或 P3 守卫违规时返回 [`FormaError`],
    /// 引擎与既有根节点状态保持不变。
    pub fn submit_fuic_v2(&mut self, bytes: &[u8]) -> Result<u32, FormaError> {
        let root_cmd = self.executor.apply_bytes(&mut self.engine, bytes)?;
        Ok(root_cmd.0)
    }

    /// 排空自上次调用以来累积的事件并编码为 `FUEV` v2 二进制帧。
    ///
    /// # Errors
    /// 事件批次超过线协议容量上限或编码校验失败时返回 [`FormaError`]。
    pub fn drain_events_v2(&mut self) -> Result<Vec<u8>, FormaError> {
        self.executor.drain_events_bytes()
    }

    /// 推进一帧 P0–P7 循环并将引擎手势结果转发至 [`UiCommandExecutorV2`]。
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
        let outcomes = self.engine.drain_gesture_outcomes();
        if !outcomes.is_empty() {
            self.executor.dispatch_gesture_outcomes(&outcomes);
        }
        Ok(())
    }

    /// 返回当前已提交且仍存活的根节点 [`NodeId`]。
    #[must_use]
    pub fn root(&self) -> Option<NodeId> {
        let cmd_id = self.executor.root_command_id()?;
        self.executor.node_id(cmd_id)
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm_exports {
    use core::cell::RefCell;

    use forma_kernel::FormaError;
    use wasm_bindgen::JsValue;
    use wasm_bindgen::prelude::wasm_bindgen;

    use super::FuicWebHost;

    thread_local! {
        static HOST: RefCell<Option<FuicWebHost>> = const { RefCell::new(None) };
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
    pub fn submit_fuic_v2(bytes: &[u8]) -> Result<u32, JsValue> {
        with_host(|host| host.submit_fuic_v2(bytes))
    }

    /// 推进一帧 P0–P7 循环并将手势结果排入 `FUEV` v2 事件队列。
    ///
    /// 未搭配 `WebSurface` 时,浏览器 `requestAnimationFrame` 应在
    /// `submit_fuic_v2` 与 `drain_events_v2` 之间调用本函数。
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
    pub fn drain_events_v2() -> Result<Vec<u8>, JsValue> {
        with_host(FuicWebHost::drain_events_v2)
    }
}

#[cfg(target_arch = "wasm32")]
pub use wasm_exports::{drain_events_v2, init_fuic_web_host, submit_fuic_v2, tick_fuic_web_host};

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::FuicWebHost;
    use forma_kernel::{CommandId, EventType, FormaError, Key, Role};
    use forma_runtime::ir_schema::{CommandNodeId, NodeKindV2};
    use forma_runtime::{
        ModifierMode, ModifierOp, UiCommandV2, UiEventV2, decode_events_v2, encode_batch_v2,
    };

    use crate::web::mapping;

    #[test]
    fn fuic_web_host_roundtrips_batch_and_drains_fuev_v2() {
        let mut host = FuicWebHost::new(400, 300);
        assert!(host.root().is_none());

        let root = CommandNodeId(1);
        let btn = CommandNodeId(2);
        let bytes = encode_batch_v2(&[
            UiCommandV2::CreateNode {
                id: root,
                kind: NodeKindV2::View,
                key: None,
            },
            UiCommandV2::CreateNode {
                id: btn,
                kind: NodeKindV2::Button,
                key: None,
            },
            UiCommandV2::SetModifiers {
                id: btn,
                mode: ModifierMode::Replace,
                ops: vec![
                    ModifierOp::AxRole(Role::Button),
                    ModifierOp::AxName(String::from("Go")),
                    ModifierOp::Command(CommandId(7)),
                ],
            },
            UiCommandV2::InsertChild {
                parent: root,
                child: btn,
                index: None,
            },
            UiCommandV2::Commit { root },
        ])
        .unwrap();

        let committed = host.submit_fuic_v2(&bytes).unwrap();
        assert_eq!(committed, root.0);
        assert!(host.root().is_some());

        let inputs = [
            mapping::key(EventType::KeyDown, Some(Key::Tab), false),
            mapping::key(EventType::KeyDown, Some(Key::Enter), false),
        ];
        host.tick_with_inputs(&inputs).unwrap();

        let event_bytes = host.drain_events_v2().unwrap();
        let events = decode_events_v2(&event_bytes).unwrap();
        assert!(
            events.contains(&UiEventV2::Command(CommandId(7))),
            "expected Command(7) in {events:?}"
        );
    }

    #[test]
    fn fuic_web_host_rejects_v1_and_malformed_bytes() {
        let mut host = FuicWebHost::new(320, 240);

        let v1_err = host.submit_fuic_v2(b"FUIC\x01\0\0\0\0\0");
        assert!(matches!(v1_err, Err(FormaError::InvalidOperation { .. })));
        assert!(host.root().is_none());

        let trunc_err = host.submit_fuic_v2(b"FUIC\x02");
        assert!(matches!(
            trunc_err,
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(host.root().is_none());
    }
}
