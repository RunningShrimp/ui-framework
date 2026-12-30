//! 工具目录与确定性分发(`SPEC-02-R3.1`):核心 [`AxServer`] + 分离的 `use_cases`。
//!
//! 只读查询(`query`/`capture`)经不可变 `&FrameEngine` 分发;变更工具(`mutate`/`env`)
//! 经封装的 `FrameEngine` 命令提交。

use std::collections::BTreeSet;

use forma_kernel::{CheckpointId, FormaError, RiskTier};
use forma_runtime::{HitlApprovalProof, PayloadValue};

use crate::compact::CompactProjector;
use crate::governance::GovernanceGate;
use crate::use_cases::{capture, denied, env, mutate, query};
use crate::{
    AxContext, TOOL_ADVANCE_CLOCK, TOOL_AUDIT_ERGONOMICS, TOOL_CAPTURE_FRAME, TOOL_DISPATCH_INPUT,
    TOOL_ESCALATE_TO_HUMAN, TOOL_INSPECT_NODE, TOOL_INSPECT_TREE, TOOL_INVOKE_AGENT_ACTION,
    TOOL_PATCH_NODES, TOOL_QUERY_TELEMETRY, TOOL_SET_ADAPTIVE_ENV,
};

/// 工具规格(含风险分级;input_schema 为 JSON Schema 文本)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentToolSpec {
    /// 工具名。
    pub name: String,
    /// 描述(受 §6.3 约束:界面文本禁止覆盖此 Schema 描述)。
    pub description: String,
    /// 输入 JSON Schema。
    pub input_schema: String,
    /// 风险分级。
    pub risk_tier: RiskTier,
}

/// 一次工具调用。
#[derive(Clone, Debug, PartialEq)]
pub struct AgentToolCall {
    /// 目标工具名。
    pub tool: String,
    /// 入参载荷。
    pub payload: PayloadValue,
}

/// 工具执行结果。
#[derive(Clone, Debug, PartialEq)]
pub struct AgentToolResult {
    /// 出参载荷。
    pub output: PayloadValue,
}

/// AI 工具与安全生成式 UI 契约(规范 §5.2:WebMCP UI-as-API + A2UI/AG-UI 沙箱)。
pub trait AgentToolProvider: Send + Sync {
    /// 列出工具(含 name / description / input_schema / risk_tier)。
    fn list_tools(&self) -> Vec<AgentToolSpec>;
    /// 执行工具;`RiskTier::Destructive` 缺失有效证明必返回
    /// [`FormaError::HitlApprovalRequired`]。
    fn execute_tool(
        &self,
        call: &AgentToolCall,
        approval: Option<HitlApprovalProof>,
    ) -> Result<AgentToolResult, FormaError>;
}

/// HITL 强制闸:按规范 §6.3 语义校验审批证明。
///
/// `ReadOnly` / `ReversibleMutation` 直接放行;`Destructive` 要求证明存在
/// 且串绑同一工具。所有 `AgentToolProvider` 实现应在入口调用本函数。
pub fn require_hitl_approval(
    risk: RiskTier,
    tool: &str,
    approval: Option<&HitlApprovalProof>,
) -> Result<(), FormaError> {
    if !risk.requires_hitl() {
        return Ok(());
    }
    match approval {
        Some(proof) if proof.tool() == tool => Ok(()),
        _ => Err(FormaError::HitlApprovalRequired {
            tool: String::from(tool),
        }),
    }
}

/// Extract the target business action name for `forma/invoke_agent_action`.
///
/// Prefers `action` exclusively when present so callers cannot smuggle a different
/// `action_id`/`id` past risk resolution; falls back to `action_id` or `id` only
/// when `action` is absent.
fn action_name_from_payload(payload: &PayloadValue) -> Option<&str> {
    let PayloadValue::Map(map) = payload else {
        return None;
    };
    if let Some(value) = map.get("action") {
        return match value {
            PayloadValue::Str(name) => Some(name.as_str()),
            _ => None,
        };
    }
    for key in ["action_id", "id"] {
        if let Some(value) = map.get(key) {
            return match value {
                PayloadValue::Str(name) => Some(name.as_str()),
                _ => None,
            };
        }
    }
    None
}

/// Dynamically resolve `TOOL_INVOKE_AGENT_ACTION`'s effective [`RiskTier`] from the
/// registered dispatcher catalog, failing closed to [`RiskTier::Destructive`] for
/// missing or unknown action names.
pub(crate) fn action_risk_for(ctx: &AxContext<'_>, payload: &PayloadValue) -> RiskTier {
    action_name_from_payload(payload)
        .and_then(|name| ctx.actions.describe(name))
        .map_or(RiskTier::Destructive, |spec| spec.risk)
}

/// Maximum number of concurrent resource URI subscriptions per [`AxServer`].
pub const MAX_SUBSCRIPTIONS: usize = 64;

/// Built-in MCP resource URIs exposed by [`AxServer`].
pub(crate) const BUILTIN_RESOURCE_URIS: [&str; 5] = [
    "forma://tree/compact",
    "forma://tree/diff",
    "forma://commands",
    "forma://telemetry",
    "forma://audit/ergonomics",
];

/// Built-in MCP tool names that external providers may never shadow.
pub(crate) const BUILTIN_TOOL_NAMES: [&str; 11] = [
    TOOL_INSPECT_TREE,
    TOOL_INSPECT_NODE,
    TOOL_DISPATCH_INPUT,
    TOOL_INVOKE_AGENT_ACTION,
    TOOL_ESCALATE_TO_HUMAN,
    TOOL_ADVANCE_CLOCK,
    TOOL_QUERY_TELEMETRY,
    TOOL_CAPTURE_FRAME,
    TOOL_AUDIT_ERGONOMICS,
    TOOL_PATCH_NODES,
    TOOL_SET_ADAPTIVE_ENV,
];

/// MCP `resources/list` 与 `resources/read` 可暴露的宿主 UI 资源(如 `ui://...`)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiResourceSpec {
    /// 资源 URI(如 `ui://dashboard/main`)。
    pub uri: String,
    /// 可读名称。
    pub name: String,
    /// 简要说明。
    pub description: String,
    /// MIME 类型(如 `application/json`)。
    pub mime_type: String,
    /// 资源文本载荷。
    pub payload: String,
}

/// L1 内嵌 MCP 工具面:静态目录 + 确定性分发 + 外部 provider 扩展(M-13)。
pub struct AxServer {
    projector: CompactProjector,
    initialized: bool,
    /// 外部扩展 provider:目录追加进 [`AxServer::tools`],未知工具经此兜底分发。
    external: Vec<Box<dyn AgentToolProvider>>,
    /// 宿主注册的 MCP Resources(`ui://...`)。
    ui_resources: Vec<UiResourceSpec>,
    /// Client-subscribed MCP resource URIs.
    subscribed_resources: BTreeSet<String>,
    /// Latest coalesced `@eN` semantic diff exposed at `forma://tree/diff`.
    last_diff_text: String,
    /// Mirrored command specs exposed at `forma://commands`.
    command_specs: Vec<AgentToolSpec>,
}

/// 经治理门执行的结果:业务值 + 审计序号 + 事务检查点证据(AX-M6b)。
#[derive(Debug, Clone, PartialEq)]
pub struct GovernedCall {
    /// 工具返回的业务值。
    pub value: PayloadValue,
    /// 本次调用的审计序号(单调递增,可对外追账)。
    pub audit_seq: u64,
    /// 可逆工具提交后的检查点(`None` 表示只读直通)。
    pub checkpoint: Option<CheckpointId>,
}

impl AxServer {
    /// 新工具面(无运行态;投影器仅缓存上一次快照供 Diff)。
    #[must_use]
    pub fn new() -> Self {
        Self {
            projector: CompactProjector::default(),
            initialized: false,
            external: Vec::new(),
            ui_resources: Vec::new(),
            subscribed_resources: BTreeSet::new(),
            last_diff_text: String::new(),
            command_specs: Vec::new(),
        }
    }

    /// 以"已完成 initialize 握手"状态构造(嵌入宿主自行完成协商时使用)。
    #[must_use]
    pub fn with_initialized_session() -> Self {
        Self {
            projector: CompactProjector::default(),
            initialized: true,
            external: Vec::new(),
            ui_resources: Vec::new(),
            subscribed_resources: BTreeSet::new(),
            last_diff_text: String::new(),
            command_specs: Vec::new(),
        }
    }

    /// Return whether `uri` matches a built-in or registered UI resource.
    #[must_use]
    pub fn has_resource(&self, uri: &str) -> bool {
        BUILTIN_RESOURCE_URIS.contains(&uri) || self.ui_resources.iter().any(|spec| spec.uri == uri)
    }

    /// Subscribe a resource URI for change notifications.
    ///
    /// # Errors
    ///
    /// Returns [`FormaError::InvalidOperation`] if `uri` is unknown or
    /// [`MAX_SUBSCRIPTIONS`] would be exceeded.
    pub fn subscribe_resource(&mut self, uri: impl Into<String>) -> Result<(), FormaError> {
        let uri = uri.into();
        if !self.has_resource(&uri) {
            return Err(FormaError::InvalidOperation {
                reason: format!("resource not found: {uri}"),
            });
        }
        if !self.subscribed_resources.contains(&uri)
            && self.subscribed_resources.len() >= MAX_SUBSCRIPTIONS
        {
            return Err(FormaError::InvalidOperation {
                reason: format!("subscription limit reached (max {MAX_SUBSCRIPTIONS})"),
            });
        }
        self.subscribed_resources.insert(uri);
        Ok(())
    }

    /// Unsubscribe a resource URI; returns `true` if it was previously subscribed.
    pub fn unsubscribe_resource(&mut self, uri: &str) -> bool {
        self.subscribed_resources.remove(uri)
    }

    /// Return whether a resource URI is currently subscribed.
    #[must_use]
    pub fn is_subscribed(&self, uri: &str) -> bool {
        self.subscribed_resources.contains(uri)
    }

    /// Read the currently subscribed resource URIs.
    #[must_use]
    pub fn subscribed_resources(&self) -> &BTreeSet<String> {
        &self.subscribed_resources
    }

    /// Replace the mirrored command specifications exposed at `forma://commands`.
    pub fn set_command_specs(&mut self, specs: Vec<AgentToolSpec>) {
        self.command_specs = specs;
    }

    /// Read the mirrored command specifications exposed at `forma://commands`.
    #[must_use]
    pub fn command_specs(&self) -> &[AgentToolSpec] {
        &self.command_specs
    }

    /// Update the latest semantic tree diff text exposed at `forma://tree/diff`.
    pub fn set_last_diff(&mut self, diff: String) {
        self.last_diff_text = diff;
    }

    /// Read the latest semantic tree diff text exposed at `forma://tree/diff`.
    #[must_use]
    pub fn last_diff(&self) -> &str {
        &self.last_diff_text
    }

    /// 注册或覆盖一个 MCP UI 资源(`ui://...`)。
    pub fn register_ui_resource(&mut self, spec: UiResourceSpec) {
        if let Some(existing) = self.ui_resources.iter_mut().find(|r| r.uri == spec.uri) {
            *existing = spec;
        } else {
            self.ui_resources.push(spec);
        }
    }

    /// 只读访问已注册的 MCP UI 资源列表。
    #[must_use]
    pub fn ui_resources(&self) -> &[UiResourceSpec] {
        &self.ui_resources
    }

    /// 挂载一个外部 `AgentToolProvider`(M-13):其目录追加进工具清单、
    /// 调用作为未知工具的兜底分发落点。多次调用按顺序追加;同名工具先注册者生效。
    #[must_use]
    pub fn with_external_provider(mut self, provider: Box<dyn AgentToolProvider>) -> Self {
        self.external.push(provider);
        self
    }

    /// 会话是否已通过 `initialize` 握手(§2.2 MCP 生命周期)。
    #[must_use]
    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    /// 标记会话已初始化(`initialize` 响应后或 `notifications/initialized`)。
    pub fn mark_initialized(&mut self) {
        self.initialized = true;
    }

    /// 静态工具目录:每次从常量构造新 `Vec`,不读取任何运行态数据(§2.2)。
    #[must_use]
    pub fn tools(&self) -> Vec<AgentToolSpec> {
        let mut specs = vec![
            tool_spec(
                TOOL_INSPECT_TREE,
                "Inspect the @eN compact semantic tree (interactive anchors + semantic containers). Pass root=\"@eN\" to publish one subtree.",
                r#"{"type":"object","properties":{"diff":{"type":"boolean"},"interactive_only":{"type":"boolean"},"root":{"type":"string"},"since_gen":{"type":"integer","minimum":0}}}"#,
                RiskTier::ReadOnly,
            ),
            tool_spec(
                TOOL_INSPECT_NODE,
                "Inspect one @eN anchor: role, name, states, focusable and layout bounds.",
                r#"{"type":"object","properties":{"target":{"type":"string"}},"required":["target"]}"#,
                RiskTier::ReadOnly,
            ),
            tool_spec(
                TOOL_DISPATCH_INPUT,
                "Inject one synthetic input (click/key/type/hover) as an Agent source; key_down/key_up take `key` (+`shift`), input takes `text`.",
                r#"{"type":"object","properties":{"kind":{"type":"string"},"target":{"type":"string"},"at":{"type":"array"},"text":{"type":"string"},"key":{"type":"string"},"shift":{"type":"boolean"}},"required":["kind"]}"#,
                RiskTier::ReversibleMutation,
            ),
            tool_spec(
                TOOL_INVOKE_AGENT_ACTION,
                "Invoke a registered business action; Destructive actions suspend for HITL.",
                r#"{"type":"object","properties":{"action":{"type":"string"},"payload":{}},"required":["action"]}"#,
                RiskTier::Destructive,
            ),
            tool_spec(
                TOOL_ESCALATE_TO_HUMAN,
                "Ask a human to decide; returns a structured pending brief.",
                r#"{"type":"object","properties":{"question":{"type":"string"},"options":{"type":"array"}},"required":["question"]}"#,
                RiskTier::ReadOnly,
            ),
            tool_spec(
                TOOL_ADVANCE_CLOCK,
                "Advance the deterministic virtual clock and run frames: `ms` (or `ns`) for one step, or `until=\"springs_settled\"` to step 16 ms frames until motion rests (capped).",
                r#"{"type":"object","properties":{"ms":{"type":"number"},"ns":{"type":"number"},"until":{"type":"string","enum":["springs_settled"]}}}"#,
                RiskTier::ReversibleMutation,
            ),
            tool_spec(
                TOOL_QUERY_TELEMETRY,
                "Read frame telemetry: frame number, layout passes, compact sizes, clock, viewport, P0-P7 phase timing histogram, frame P99, text cache hit rates, memory watermark.",
                r#"{"type":"object","properties":{}}"#,
                RiskTier::ReadOnly,
            ),
            tool_spec(
                TOOL_CAPTURE_FRAME,
                "Capture the current frame as a PNG (base64) for visual verification; optional region=\"@eN\" crop and overlay=\"hit_rects,voronoi,apca,focus_order,ax_tags\" diagnostics; ReadOnly.",
                r#"{"type":"object","properties":{"region":{"type":"string"},"overlay":{"type":"string"},"format":{"type":"string"}}}"#,
                RiskTier::ReadOnly,
            ),
            tool_spec(
                TOOL_AUDIT_ERGONOMICS,
                "Audit ergonomic invariants EI-01/02/03/04/08; returns violations with @eN NodeIds.",
                r#"{"type":"object","properties":{"min_target_px":{"type":"number"}}}"#,
                RiskTier::ReadOnly,
            ),
            tool_spec(
                TOOL_PATCH_NODES,
                "Apply a batch of text/state/intent patches by @eN; validates all items before applying; destructive intent cannot be downgraded. In a list container `state: selected` moves (single-select) or accumulates (multiselectable) the selection, and a list's own `selected` takes \"@eN\", [\"@eN\"] or null; returns `applied` plus `selection` per touched list.",
                r#"{"type":"object","properties":{"patches":{"type":"array","items":{"type":"object","properties":{"target":{"type":"string"},"text":{"type":"string"},"state":{"type":"string"},"intent":{"type":"string"},"selected":{}},"required":["target"]}}},"required":["patches"]}"#,
                RiskTier::ReversibleMutation,
            ),
            tool_spec(
                TOOL_SET_ADAPTIVE_ENV,
                "Switch the adaptive environment (partial update): window_size{width,height}, pointer(fine|coarse|none), text_scale(0.8..3.0), contrast_mode(standard|high|forced_colors), color_scheme(light|dark), glass_opacity(0..1), reduced_motion, dlp, platform. Unknown DLP, platform, or color_scheme values return InvalidOperation without silent fallback. Returns `previous` for reversal; ReversibleMutation.",
                r#"{"type":"object","properties":{"window_size":{"type":"object","properties":{"width":{"type":"number"},"height":{"type":"number"}},"required":["width","height"]},"pointer":{"type":"string","enum":["fine","coarse","none"]},"text_scale":{"type":"number"},"contrast_mode":{"type":"string","enum":["standard","high","forced_colors"]},"color_scheme":{"type":"string","enum":["light","dark"]},"glass_opacity":{"type":"number"},"reduced_motion":{"type":"boolean"},"dlp":{"type":"string"},"platform":{"type":"string"}}}"#,
                RiskTier::ReversibleMutation,
            ),
        ];
        for provider in &self.external {
            for spec in provider.list_tools() {
                // External providers must never shadow built-in tools or their RiskTiers.
                if !BUILTIN_TOOL_NAMES.contains(&spec.name.as_str()) {
                    specs.push(spec);
                }
            }
        }
        specs
    }

    /// 分发一次工具调用。`payload` 必须是对象(`PayloadValue::Map`);无参调用传空 Map。
    ///
    /// 只读工具(`inspect_tree`/`inspect_node`/`query_telemetry`/`capture_frame`/
    /// `audit_ergonomics`/`escalate_to_human`)仅借用不可变 `&FrameEngine`。
    pub fn call(
        &mut self,
        ctx: &mut AxContext<'_>,
        tool: &str,
        payload: &PayloadValue,
    ) -> Result<PayloadValue, FormaError> {
        match tool {
            TOOL_INSPECT_TREE => query::inspect_tree(&mut self.projector, ctx.engine, payload),
            TOOL_INSPECT_NODE => query::inspect_node(ctx.engine, payload),
            TOOL_QUERY_TELEMETRY => query::query_telemetry(ctx.engine, ctx.root),
            TOOL_CAPTURE_FRAME => capture::capture_frame(ctx.engine, ctx.root, payload),
            TOOL_AUDIT_ERGONOMICS => query::audit_ergonomics(ctx.engine, payload),
            TOOL_ESCALATE_TO_HUMAN => query::escalate_to_human(payload),
            TOOL_DISPATCH_INPUT => mutate::dispatch_input(ctx, payload),
            TOOL_INVOKE_AGENT_ACTION => mutate::invoke_agent_action(ctx, payload),
            TOOL_ADVANCE_CLOCK => mutate::advance_clock(ctx, payload),
            TOOL_PATCH_NODES => mutate::patch_nodes(ctx, payload),
            TOOL_SET_ADAPTIVE_ENV => env::set_adaptive_env(ctx, payload),
            other => external_fallback(self, other, payload),
        }
    }

    /// 经治理门执行一次工具调用(AX-M6b):风险登记 → 审计 → 可逆事务 → 破坏性 HITL 证明。
    ///
    /// # Errors
    ///
    /// 同 [`AxServer::call`];治理层额外返回工具未登记(`InvalidOperation`)与
    /// HITL 证明失效(`HitlApprovalRequired`)。
    pub fn call_governed(
        &mut self,
        ctx: &mut AxContext<'_>,
        gate: &mut GovernanceGate,
        tool: &str,
        payload: &PayloadValue,
        proof: Option<&HitlApprovalProof>,
        tick_ns: u64,
    ) -> Result<GovernedCall, FormaError> {
        let params = crate::governance::payload_to_json(payload);
        let dynamic_risk = (tool == TOOL_INVOKE_AGENT_ACTION && gate.risk_of(tool).is_some())
            .then(|| action_risk_for(ctx, payload));
        let outcome = match dynamic_risk {
            Some(risk) => {
                gate.execute_with_risk(tool, risk, &params, proof, tick_ns, |params| {
                    let payload = crate::governance::json_to_payload(params);
                    let result = if risk.requires_hitl() {
                        // `gate.execute_with_risk` already redeemed `proof` from the single
                        // `GovernanceGate` ledger; execute directly instead of touching `ctx.hitl`.
                        mutate::invoke_agent_action_approved(ctx, &payload)
                    } else {
                        self.call(ctx, tool, &payload)
                    };
                    result.map(|value| crate::governance::payload_to_json(&value))
                })?
            }
            None => gate.execute(tool, &params, proof, tick_ns, |params| {
                let payload = crate::governance::json_to_payload(params);
                self.call(ctx, tool, &payload)
                    .map(|value| crate::governance::payload_to_json(&value))
            })?,
        };
        Ok(GovernedCall {
            value: crate::governance::json_to_payload(&outcome.value),
            audit_seq: outcome.audit_seq,
            checkpoint: outcome.checkpoint,
        })
    }
}

impl Default for AxServer {
    fn default() -> Self {
        Self::new()
    }
}

fn tool_spec(name: &str, description: &str, schema: &str, risk: RiskTier) -> AgentToolSpec {
    AgentToolSpec {
        name: name.into(),
        description: description.into(),
        input_schema: schema.into(),
        risk_tier: risk,
    }
}

fn external_fallback(
    server: &mut AxServer,
    tool: &str,
    payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    if BUILTIN_TOOL_NAMES.contains(&tool) {
        return Err(denied(format!(
            "external provider cannot shadow built-in tool `{tool}`"
        )));
    }
    let call = AgentToolCall {
        tool: tool.to_string(),
        payload: payload.clone(),
    };
    for provider in &server.external {
        if provider
            .list_tools()
            .iter()
            .any(|spec| spec.name == call.tool)
        {
            return provider
                .execute_tool(&call, None)
                .map(|result| result.output);
        }
    }
    Err(denied(format!("unknown tool `{tool}`")))
}
