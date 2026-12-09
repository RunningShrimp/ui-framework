//! FormaUI L1 内嵌 MCP 工具面(ADR-006 / Phase 3 详设):静态工具目录 + 确定性分发。
//!
//! 把内核三基元(`@eN` 紧凑树、accesskit 语义树、HITL 台账)包装为 Agent 可调用的
//! [`AxServer`]。M1 只做工具面内核;JSON-RPC 传输层属 AX-M2。
//!
//! 依赖收口:kernel + layout + engine;禁依赖 harness/test/shell/前端。

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod server;
pub mod transport;

pub use server::AxServer;
pub use transport::{AxTransport, StdioTransport};

use forma_engine::FrameEngine;
use forma_kernel::{FormaError, HitlLedger, NodeId, PayloadValue, ReactiveGraph, RiskTier};

/// `inspect_tree` 工具名(治理规范 §2.3 工具族 1)。
pub const TOOL_INSPECT_TREE: &str = "forma/inspect_tree";
/// `inspect_node` 工具名。
pub const TOOL_INSPECT_NODE: &str = "forma/inspect_node";
/// `dispatch_input` 工具名(§2.3 工具族 2)。
pub const TOOL_DISPATCH_INPUT: &str = "forma/dispatch_input";
/// `invoke_agent_action` 工具名。
pub const TOOL_INVOKE_AGENT_ACTION: &str = "forma/invoke_agent_action";
/// `escalate_to_human` 工具名(§2.3 工具族 2)。
pub const TOOL_ESCALATE_TO_HUMAN: &str = "forma/escalate_to_human";
/// `advance_clock` 工具名(工具族 2:时间轴推进)。
pub const TOOL_ADVANCE_CLOCK: &str = "forma/advance_clock";
/// `query_telemetry` 工具名(工具族 1:遥测观测)。
pub const TOOL_QUERY_TELEMETRY: &str = "forma/query_telemetry";

/// 一次工具调用的宿主上下文:借用收口,工具面不持有运行态。
pub struct AxContext<'a> {
    /// 应用反应式图(P1 由引擎内部 flush;本字段供 P0 输入与宿主读取)。
    pub graph: &'a ReactiveGraph,
    /// 帧循环引擎(树/样式/布局缓存/语义树)。
    pub engine: &'a mut FrameEngine,
    /// 应用根节点(P0 未命中回退)。
    pub root: NodeId,
    /// HITL 审批台账(`Destructive` 动作挂起于此)。
    pub hitl: &'a mut HitlLedger,
    /// 业务动作注册面(UI-as-API 的 Rust 侧投影)。
    pub actions: &'a mut dyn AgentActionDispatcher,
}

/// 业务动作注册面:`invoke_agent_action` 经此分发。
pub trait AgentActionDispatcher {
    /// 返回 `None` 表示动作未注册(调用方收到 `CapabilityDenied`)。
    fn describe(&self, action: &str) -> Option<AgentActionSpec>;
    /// 执行动作;`RiskTier::Destructive` 的动作不会走到这里(工具面先挂起 HITL)。
    fn invoke(&mut self, action: &str, payload: &PayloadValue) -> Result<PayloadValue, FormaError>;
}

/// 动作声明(名 + 风险分级)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentActionSpec {
    /// 动作名。
    pub action: String,
    /// 风险分级(决定是否挂起 HITL)。
    pub risk: RiskTier,
}
