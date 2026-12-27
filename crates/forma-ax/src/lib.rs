//! FormaUI L1 内嵌 MCP 工具面(ADR-006 / Phase 3 详设):静态工具目录 + 确定性分发。
//!
//! 把内核三基元(`@eN` 紧凑树、accesskit 语义树、HITL 台账)包装为 Agent 可调用的
//! [`AxServer`]。M1 只做工具面内核;JSON-RPC 传输层属 AX-M2。
//!
//! 依赖收口:kernel + layout + engine + design + text(排版适配);禁依赖 harness/test/shell/前端。

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod actions;
pub mod audit;
pub mod compact;
pub mod genui;
pub mod governance;
pub mod http;
pub mod journal;
pub mod live;
pub mod overlay;
pub mod project;
pub mod server;
pub mod transaction;
pub mod transport;
pub mod typography;
mod use_cases;

pub use actions::{ActionHandler, UiActionRegistry};
pub use audit::{
    ErgonomicsReport, ErgonomicsViolation, TextContrast, apca_lc, audit, audit_with, text_contrast,
};
pub use compact::{
    CompactDiff, CompactEntry, CompactProjector, CompactSnapshot, MAX_COMPACT_NODES,
    MAX_COMPACT_TOKENS, MAX_SELECTED_REFS, Projection, is_anchor, render_compact,
    render_compact_from, render_compact_with, render_diff,
};
pub use genui::{
    A2uiCompileOutput, A2uiCompiler, A2uiDiagnostic, A2uiHitlRule, DIAG_EI07_HITL_GATED,
    GenUiActionDecision, GenUiBoundAction, GenUiComponentKind, GenUiNode, GenUiProtocol,
    GenUiRenderOutcome, GenUiSurface, MAX_GENUI_DATA_MODEL_ENTRIES, MAX_GENUI_DEPTH,
    MAX_GENUI_JSONL_LINE_BYTES, MAX_GENUI_NODES, MAX_GENUI_SURFACES, TrustCatalog,
    TrustedComponentRule, compile_surface_to_ir, invoke_genui_action, parse_genui_json,
    render_genui_surface,
};
pub use governance::{
    AuditLog, AuditRecord, AuditVerdict, GovernanceGate, MAX_AUDIT_RECORDS, ToolOutcome,
    params_digest,
};
pub use journal::{
    AuditJournal, GENESIS_HASH, JournalLine, JournalRecord, JournalReport, RETENTION_SEGMENTS,
    SEGMENT_MAX_BYTES, sha256, sha256_hex, verify_dir,
};
#[cfg(unix)]
pub use live::validate_unix_socket_mode;
pub use live::{LiveAxBridge, LiveAxConfig, SSE_MIN_INTERVAL_NS, SemanticsEvent};
pub use project::{
    project_android_app_functions, project_apple_app_intents, project_harmony_hmaf_intents,
    project_mcp_tools, project_webmcp_script,
};
pub use server::{AxServer, UiResourceSpec};
pub use transaction::{
    MAX_TRANSACTION_RECORDS, TransactionHandle, TransactionLog, TransactionRecord, TxState,
};
pub use transport::{AxTransport, GovernedSession, SessionProfile, StdioTransport};
pub use typography::text_style;

use forma_kernel::{
    FormaError, HitlLedger, NodeId, PayloadValue, PixelBuffer, ReactiveGraph, RiskTier,
};
use forma_runtime::FrameEngine;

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
/// `capture_frame` 工具名(工具族 4:产物导出,视觉验证)。
pub const TOOL_CAPTURE_FRAME: &str = "forma/capture_frame";
/// `audit_ergonomics` 工具名(工具族 1:EI-01/02/03/04/08 体检)。
pub const TOOL_AUDIT_ERGONOMICS: &str = "forma/audit_ergonomics";
/// `patch_nodes` 工具名(工具族 3:批量文本/状态补丁)。
pub const TOOL_PATCH_NODES: &str = "forma/patch_nodes";
/// `set_adaptive_env` 工具名(§2.3 工具族 3:运行时环境切换,AX-M17)。
pub const TOOL_SET_ADAPTIVE_ENV: &str = "forma/set_adaptive_env";
/// 单次批补丁条数上限(护栏,不随配置变化)。
pub const MAX_BATCH_PATCHES: usize = 64;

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

/// PNG 编码(props 只取 RGBA8 行主序;编码失败映射为 `CapabilityDenied`)。
pub(crate) fn encode_png(buffer: &PixelBuffer) -> Result<Vec<u8>, FormaError> {
    // PNG 编码收敛到渲染层单一出口(R-M2 后无重复实现)。
    forma_render::encode_png(buffer).map_err(|_| png_error())
}

fn png_error() -> FormaError {
    FormaError::CapabilityDenied {
        extension: "ax".into(),
        reason: "png encoding failed".into(),
    }
}

/// 标准 base64 编码(RFC 4648,带 `=` 填充)。
pub(crate) fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(char::from(TABLE[((n >> 18) & 63) as usize]));
        out.push(char::from(TABLE[((n >> 12) & 63) as usize]));
        out.push(if chunk.len() > 1 {
            char::from(TABLE[((n >> 6) & 63) as usize])
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            char::from(TABLE[(n & 63) as usize])
        } else {
            '='
        });
    }
    out
}
