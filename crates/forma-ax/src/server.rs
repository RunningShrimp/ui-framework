//! 工具目录与确定性分发(`SPEC-02-R3.1`):核心 [`AxServer`] + 分离的 `use_cases`。
//!
//! 只读查询(`query`/`capture`)经不可变 `&FrameEngine` 分发;变更工具(`mutate`/`env`)
//! 经封装的 `FrameEngine` 命令提交。

use forma_kernel::{
    AgentToolCall, AgentToolProvider, AgentToolSpec, CheckpointId, FormaError, HitlApprovalProof,
    PayloadValue, RiskTier,
};

use crate::compact::CompactProjector;
use crate::governance::GovernanceGate;
use crate::use_cases::{capture, denied, env, mutate, query};
use crate::{
    AxContext, TOOL_ADVANCE_CLOCK, TOOL_AUDIT_ERGONOMICS, TOOL_CAPTURE_FRAME, TOOL_DISPATCH_INPUT,
    TOOL_ESCALATE_TO_HUMAN, TOOL_INSPECT_NODE, TOOL_INSPECT_TREE, TOOL_INVOKE_AGENT_ACTION,
    TOOL_PATCH_NODES, TOOL_QUERY_TELEMETRY, TOOL_SET_ADAPTIVE_ENV,
};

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
        }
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
                r#"{"type":"object","properties":{"diff":{"type":"boolean"},"interactive_only":{"type":"boolean"},"root":{"type":"string"}}}"#,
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
                "Capture the current frame as a PNG (base64) for visual verification; optional region=\"@eN\" crop and overlay=\"hit_rects,apca\" diagnostics; ReadOnly.",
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
                "Switch the adaptive environment (partial update): window_size{width,height}, pointer(fine|coarse|none), text_scale(0.8..3.0), contrast_mode(standard|high|forced_colors), glass_opacity(0..1), reduced_motion, dlp, platform. Unknown DLP or platform IDs return InvalidOperation without silent fallback. Returns `previous` for reversal; ReversibleMutation.",
                r#"{"type":"object","properties":{"window_size":{"type":"object","properties":{"width":{"type":"number"},"height":{"type":"number"}},"required":["width","height"]},"pointer":{"type":"string","enum":["fine","coarse","none"]},"text_scale":{"type":"number"},"contrast_mode":{"type":"string","enum":["standard","high","forced_colors"]},"glass_opacity":{"type":"number"},"reduced_motion":{"type":"boolean"},"dlp":{"type":"string"},"platform":{"type":"string"}}}"#,
                RiskTier::ReversibleMutation,
            ),
        ];
        for provider in &self.external {
            specs.extend(provider.list_tools());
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
        let outcome = gate.execute(tool, &params, proof, tick_ns, |params| {
            let payload = crate::governance::json_to_payload(params);
            self.call(ctx, tool, &payload)
                .map(|value| crate::governance::payload_to_json(&value))
        })?;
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::governance::{AuditVerdict, GovernanceGate};
    use crate::use_cases::UI_STATE_BOUNDARY;
    use crate::use_cases::capture::{
        CAPTURE_SUMMARY_MAX_ITEMS, CaptureRequest, CapturedPixels, capture_pixels,
    };
    use crate::use_cases::node_for_eid;
    use crate::use_cases::query::escalate_to_human;
    #[cfg(target_os = "linux")]
    use crate::use_cases::query::parse_rss_bytes;
    use crate::use_cases::snapshot_of;
    use crate::{AgentActionDispatcher, AgentActionSpec, AxContext};
    use forma_design::dlp::DefaultPack;
    use forma_design::resolve_tokens;
    use forma_design::tokens_to_resolved;
    use forma_kernel::{
        ActionIntent, AgentToolResult, ColorRole, EventPhase, HitlLedger, InsertPos, NodeId,
        ReactiveGraph, Role,
    };
    use forma_kernel::{AxStates, EventType, FramePhase, InputSource, PixelBuffer};
    use forma_render::CpuBackend;
    use forma_runtime::FrameEngine;
    use std::cell::Cell;
    use std::collections::BTreeMap;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn viewport() -> forma_layout::Size<f32> {
        forma_layout::Size {
            width: 200.0,
            height: 200.0,
        }
    }

    fn sample_tree(engine: &mut FrameEngine) -> (NodeId, NodeId) {
        let root = engine.create_node();
        let a = engine.create_node();
        let b = engine.create_node();
        engine.insert_child(root, a, InsertPos::Append).unwrap();
        engine.insert_child(root, b, InsertPos::Append).unwrap();
        for (id, w, h) in [(root, 100.0, 100.0), (a, 50.0, 50.0), (b, 50.0, 50.0)] {
            let _ = engine.set_style(
                id,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(w),
                        height: forma_layout::Dimension::length(h),
                    },
                    ..forma_layout::Style::default()
                },
            );
        }
        (root, b)
    }

    fn map(pairs: &[(&str, PayloadValue)]) -> PayloadValue {
        PayloadValue::Map(
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), v.clone()))
                .collect(),
        )
    }

    struct FakeExternal {
        calls: Arc<AtomicU32>,
    }

    impl AgentToolProvider for FakeExternal {
        fn list_tools(&self) -> Vec<AgentToolSpec> {
            vec![AgentToolSpec {
                name: String::from("forma/fake_external"),
                description: String::from("fake external provider tool"),
                input_schema: String::from("{}"),
                risk_tier: RiskTier::ReadOnly,
            }]
        }

        fn execute_tool(
            &self,
            call: &AgentToolCall,
            _approval: Option<HitlApprovalProof>,
        ) -> Result<AgentToolResult, FormaError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(AgentToolResult {
                output: PayloadValue::Str(format!("ran:{}", call.tool)),
            })
        }
    }

    #[test]
    fn external_provider_tools_appended_to_catalog() {
        let server = AxServer::new();
        assert!(
            !server
                .tools()
                .iter()
                .any(|t| t.name == "forma/fake_external")
        );
        let server = server.with_external_provider(Box::new(FakeExternal {
            calls: Arc::new(AtomicU32::new(0)),
        }));
        assert!(
            server
                .tools()
                .iter()
                .any(|t| t.name == "forma/fake_external")
        );
        assert!(server.tools().iter().any(|t| t.name == TOOL_INSPECT_TREE));
    }

    #[test]
    fn external_provider_call_routes_and_unknown_still_denied() {
        let calls = Arc::new(AtomicU32::new(0));
        let mut server = AxServer::new().with_external_provider(Box::new(FakeExternal {
            calls: calls.clone(),
        }));
        let mut engine = FrameEngine::new(viewport());
        let (root, _) = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let payload = PayloadValue::Map(BTreeMap::new());
        let out = server
            .call(&mut ctx, "forma/fake_external", &payload)
            .unwrap();
        assert_eq!(out, PayloadValue::Str("ran:forma/fake_external".into()));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(
            server
                .call(&mut ctx, "forma/nope_external", &payload)
                .is_err()
        );
    }
    struct NullActions;

    impl AgentActionDispatcher for NullActions {
        fn describe(&self, _: &str) -> Option<AgentActionSpec> {
            None
        }

        fn invoke(&mut self, _: &str, _: &PayloadValue) -> Result<PayloadValue, FormaError> {
            Ok(PayloadValue::Null)
        }
    }

    struct Guarded {
        invoked: Rc<Cell<bool>>,
    }

    impl AgentActionDispatcher for Guarded {
        fn describe(&self, action: &str) -> Option<AgentActionSpec> {
            (action == "archive").then(|| AgentActionSpec {
                action: action.into(),
                risk: RiskTier::Destructive,
            })
        }

        fn invoke(&mut self, _: &str, _: &PayloadValue) -> Result<PayloadValue, FormaError> {
            self.invoked.set(true);
            Ok(PayloadValue::Null)
        }
    }

    #[test]
    fn tools_returns_static_catalog_with_ten_entries() {
        let server = AxServer::new();
        let tools = server.tools();
        assert_eq!(tools.len(), 11);
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        for want in [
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
        ] {
            assert!(names.contains(&want), "missing {want}");
        }
        // 静态目录:名称/描述/RiskTier 只来自常量。
        assert!(tools.iter().all(|t| !t.description.is_empty()));
    }

    #[test]
    fn patch_nodes_applies_text_and_state_in_one_call() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        engine.register_ax(b, Role::Checkbox, "接收通知").unwrap();
        let eid = snapshot_of(&engine)
            .nodes
            .iter()
            .find(|e| e.node == b)
            .map(|e| e.eid)
            .unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let item = |pairs: &[(&str, PayloadValue)]| map(pairs);
        let payload = map(&[(
            "patches",
            PayloadValue::List(vec![
                item(&[
                    ("target", PayloadValue::Str(format!("@e{eid}"))),
                    ("text", PayloadValue::Str("已勾选".into())),
                ]),
                item(&[
                    ("target", PayloadValue::Str(format!("@e{eid}"))),
                    ("state", PayloadValue::Str("checked".into())),
                ]),
            ]),
        )]);
        let out = server.call(&mut ctx, TOOL_PATCH_NODES, &payload).unwrap();
        assert!(matches!(out, PayloadValue::Map(_)));
        let leaf = ctx.engine.leaf_text(b).unwrap();
        assert_eq!(leaf.content, "已勾选");
        assert_eq!(ctx.engine.ax().states(b).unwrap(), AxStates::CHECKED);
    }

    #[test]
    fn patch_nodes_sets_and_clears_selection_and_expansion_bits() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        engine.register_ax(b, Role::Tab, "第一项").unwrap();
        let eid = snapshot_of(&engine)
            .nodes
            .iter()
            .find(|e| e.node == b)
            .map(|e| e.eid)
            .unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let state_patch = |state: &str| {
            map(&[(
                "patches",
                PayloadValue::List(vec![map(&[
                    ("target", PayloadValue::Str(format!("@e{eid}"))),
                    ("state", PayloadValue::Str(state.into())),
                ])]),
            )])
        };
        server
            .call(&mut ctx, TOOL_PATCH_NODES, &state_patch("selected"))
            .unwrap();
        server
            .call(&mut ctx, TOOL_PATCH_NODES, &state_patch("expanded"))
            .unwrap();
        let states = ctx.engine.ax().states(b).unwrap();
        assert!(states.intersects(AxStates::SELECTED));
        assert!(states.intersects(AxStates::EXPANDED));
        server
            .call(&mut ctx, TOOL_PATCH_NODES, &state_patch("unselected"))
            .unwrap();
        server
            .call(&mut ctx, TOOL_PATCH_NODES, &state_patch("collapsed"))
            .unwrap();
        assert!(ctx.engine.ax().states(b).unwrap().is_empty());
    }

    #[test]
    fn patch_nodes_rejects_whole_batch_when_any_item_invalid() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        engine.register_ax(b, Role::Checkbox, "接收通知").unwrap();
        let eid = snapshot_of(&engine)
            .nodes
            .iter()
            .find(|e| e.node == b)
            .map(|e| e.eid)
            .unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let item = |pairs: &[(&str, PayloadValue)]| map(pairs);
        let payload = map(&[(
            "patches",
            PayloadValue::List(vec![
                item(&[
                    ("target", PayloadValue::Str(format!("@e{eid}"))),
                    ("text", PayloadValue::Str("不应生效".into())),
                ]),
                item(&[
                    ("target", PayloadValue::Str("@e9999".into())),
                    ("state", PayloadValue::Str("checked".into())),
                ]),
            ]),
        )]);
        assert!(server.call(&mut ctx, TOOL_PATCH_NODES, &payload).is_err());
        assert!(
            !ctx.engine.leaf_texts().contains_key(&b),
            "整批拒绝,首条不得半生效"
        );
        assert!(ctx.engine.ax().states(b).unwrap().is_empty());
    }

    // AX-M11 §4:帧末布局后,MCP 树查询文本带交互锚点的命中矩形。
    #[test]
    fn inspect_tree_renders_hit_rect() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        engine.register_ax(b, Role::Button, "OK").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let out = server.call(&mut ctx, TOOL_INSPECT_TREE, &map(&[])).unwrap();
        let PayloadValue::Map(m) = out else {
            panic!("object expected");
        };
        match m.get("untrusted_text") {
            // 根 100×100,行内两个 50×50 盒:b 位于 (50, 0)。
            Some(PayloadValue::Str(s)) => assert!(
                s.contains("\"@e1\": { role: button, name: \"OK\", hit_rect: [50, 0, 50, 50], focusable: true }"),
                "{s}"
            ),
            other => panic!("untrusted_text missing: {other:?}"),
        }
    }

    // AX-M11 §4:@eN 反查与帧末发布共用同一投影(矩形改变截断点时编号空间一致)。
    #[test]
    fn eid_lookup_shares_frame_projection() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        engine.register_ax(b, Role::Button, "OK").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let report = engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let snapshot = snapshot_of(&engine);
        assert!(
            report.compact_rendered.is_empty(),
            "常规 tick 惰性跳过 YAML 序列化"
        );
        assert_eq!(
            snapshot.render(),
            snapshot_of(&engine).render(),
            "MCP 投影与按需渲染同源"
        );
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        assert_eq!(snapshot.nodes.len(), 1, "仅交互锚点入快照");
        for entry in &snapshot.nodes {
            assert_eq!(node_for_eid(ctx.engine, entry.eid), Ok(entry.node));
            assert_eq!(entry.hit_rect, Some([50, 0, 50, 50]));
        }
        assert!(node_for_eid(ctx.engine, snapshot.selected + 1).is_err());
        let _ = server.call(&mut ctx, TOOL_INSPECT_TREE, &map(&[]));
    }

    #[test]
    fn inspect_tree_wraps_compact_output_in_untrusted_text() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.register_ax(root, Role::Button, "OK").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let out = server.call(&mut ctx, TOOL_INSPECT_TREE, &map(&[])).unwrap();
        let PayloadValue::Map(m) = out else {
            panic!("object expected");
        };
        let text = match m.get("untrusted_text") {
            Some(PayloadValue::Str(s)) => s.clone(),
            other => panic!("untrusted_text missing: {other:?}"),
        };
        assert!(text.contains("@e1"), "compact anchors: {text}");
        assert!(text.contains("OK"), "accessible name: {text}");
        assert!(matches!(
            m.get("boundary"),
            Some(PayloadValue::Str(b)) if b == UI_STATE_BOUNDARY
        ));
    }

    #[test]
    fn inspect_tree_diff_reports_changed_nodes() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.register_ax(root, Role::Button, "OK").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let payload = map(&[("diff", PayloadValue::Bool(true))]);
        {
            let mut ctx = AxContext {
                graph: &graph,
                engine: &mut engine,
                root,
                hitl: &mut hitl,
                actions: &mut actions,
            };
            let first = server.call(&mut ctx, TOOL_INSPECT_TREE, &payload).unwrap();
            let PayloadValue::Map(m) = first else {
                panic!("object expected");
            };
            assert!(matches!(
                m.get("untrusted_text"),
                Some(PayloadValue::Str(s)) if s.contains("OK")
            ));
        }
        engine.register_ax(root, Role::Button, "Done").unwrap();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let second = server.call(&mut ctx, TOOL_INSPECT_TREE, &payload).unwrap();
        let PayloadValue::Map(m) = second else {
            panic!("object expected");
        };
        let text = match m.get("untrusted_text") {
            Some(PayloadValue::Str(s)) => s.clone(),
            other => panic!("untrusted_text missing: {other:?}"),
        };
        assert!(text.contains('~'), "changed diff row expected: {text}");
    }

    #[test]
    fn inspect_node_reports_token_role_and_resolved_rgba() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.register_ax(root, Role::Button, "OK").unwrap();
        engine.set_resolved_tokens(forma_kernel::ResolvedTokenSet::from_colors([
            [0, 0, 0, 255],
            [10, 10, 10, 255],
            [32, 32, 32, 255],
            [255, 255, 255, 255],
            [200, 200, 200, 255],
            [255, 212, 0, 255],
            [0, 0, 0, 255],
            [255, 0, 0, 255],
            [255, 255, 255, 255],
            [0, 255, 255, 255],
            [0, 255, 0, 255],
            [255, 165, 0, 255],
            [0, 180, 255, 255],
        ]));
        engine.bind_color_role(root, Some(forma_kernel::ColorRole::Text));
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let out = server
            .call(
                &mut ctx,
                TOOL_INSPECT_NODE,
                &map(&[("target", PayloadValue::Str("@e1".into()))]),
            )
            .unwrap();
        let PayloadValue::Map(m) = out else {
            panic!("object expected")
        };
        let PayloadValue::Map(color) = m.get("color").expect("color section") else {
            panic!("color must be an object");
        };
        assert!(matches!(
            color.get("role"), Some(PayloadValue::Str(r)) if r == "text"
        ));
        assert!(matches!(
            color.get("source"), Some(PayloadValue::Str(s)) if s == "token"
        ));
        let PayloadValue::Str(rgba) = color.get("rgba").expect("rgba") else {
            panic!("rgba string expected");
        };
        assert_eq!(
            rgba, "#FFFFFFFF",
            "Text 角色应解析为令牌表第 4 色前须与 node_color 一致: {rgba}"
        );
        let expected = ctx.engine.node_color(root);
        assert_eq!(expected, Some([255, 255, 255, 255]));
        let [r, g, b, a] = expected.unwrap();
        assert_eq!(&rgba[..], format!("#{r:02X}{g:02X}{b:02X}{a:02X}"));
    }

    #[test]
    fn inspect_node_marks_literal_color_without_role() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.register_ax(root, Role::Button, "OK").unwrap();
        engine.set_color(root, [12, 34, 56, 255]);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let out = server
            .call(
                &mut ctx,
                TOOL_INSPECT_NODE,
                &map(&[("target", PayloadValue::Str("@e1".into()))]),
            )
            .unwrap();
        let PayloadValue::Map(m) = out else {
            panic!("object expected")
        };
        let PayloadValue::Map(color) = m.get("color").expect("color section") else {
            panic!("color must be an object");
        };
        assert!(!color.contains_key("role"), "literal color has no role");
        assert!(matches!(
            color.get("source"), Some(PayloadValue::Str(s)) if s == "literal"
        ));
        assert!(matches!(
            color.get("rgba"), Some(PayloadValue::Str(s)) if s == "#0C2238FF"
        ));
    }

    #[test]
    fn inspect_node_omits_color_for_uncolored_node() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.register_ax(root, Role::Button, "OK").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let out = server
            .call(
                &mut ctx,
                TOOL_INSPECT_NODE,
                &map(&[("target", PayloadValue::Str("@e1".into()))]),
            )
            .unwrap();
        let PayloadValue::Map(m) = out else {
            panic!("object expected")
        };
        assert!(
            !m.contains_key("color"),
            "uncolored node omits color: {m:?}"
        );
    }

    #[test]
    fn inspect_node_reports_role_and_bounds_for_valid_target() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.register_ax(root, Role::Button, "OK").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let out = server
            .call(
                &mut ctx,
                TOOL_INSPECT_NODE,
                &map(&[("target", PayloadValue::Str("@e1".into()))]),
            )
            .unwrap();
        let PayloadValue::Map(m) = out else {
            panic!("object expected");
        };
        let role = match m.get("role") {
            Some(PayloadValue::Str(s)) => s.to_lowercase(),
            other => panic!("role missing: {other:?}"),
        };
        assert!(role.contains("button"), "role: {role}");
        let Some(PayloadValue::Map(bounds)) = m.get("bounds") else {
            panic!("bounds missing");
        };
        assert!(matches!(bounds.get("width"), Some(PayloadValue::Num(w)) if *w == 100.0));
        assert!(matches!(bounds.get("height"), Some(PayloadValue::Num(h)) if *h == 100.0));
    }

    // AX-M12:语义容器成为可寻址目标后,批量补丁可写其状态位;未注册节点仍整批拒绝且不产生半批生效。
    #[test]
    fn patch_nodes_accepts_semantic_containers_and_still_denies_anonymous() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        engine.register_ax(b, Role::ListItem, "卡片 B").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let item = |pairs: &[(&str, PayloadValue)]| map(pairs);
        let payload = map(&[(
            "patches",
            PayloadValue::List(vec![item(&[
                ("target", PayloadValue::Str("@e1".into())),
                ("state", PayloadValue::Str("selected".into())),
            ])]),
        )]);
        let out = server.call(&mut ctx, TOOL_PATCH_NODES, &payload).unwrap();
        assert!(
            matches!(out, PayloadValue::Map(ref m) if m.get("applied") == Some(&PayloadValue::Num(1.0))),
            "{out:?}"
        );
        assert!(
            ctx.engine
                .ax()
                .states(b)
                .unwrap()
                .intersects(AxStates::SELECTED)
        );
        // 匿名容器不是锚点:同批里混入未注册节点 → 整批拒绝,已写状态不被回滚也不前进。
        let payload = map(&[(
            "patches",
            PayloadValue::List(vec![
                item(&[
                    ("target", PayloadValue::Str("@e1".into())),
                    ("state", PayloadValue::Str("disabled".into())),
                ]),
                item(&[
                    ("target", PayloadValue::Str("@e2".into())),
                    ("state", PayloadValue::Str("selected".into())),
                ]),
            ]),
        )]);
        let err = server
            .call(&mut ctx, TOOL_PATCH_NODES, &payload)
            .unwrap_err();
        assert!(
            matches!(err, FormaError::CapabilityDenied { .. }),
            "{err:?}"
        );
        let states = ctx.engine.ax().states(b).unwrap();
        assert!(states.intersects(AxStates::SELECTED), "已写状态保留");
        assert!(
            !states.intersects(AxStates::DISABLED),
            "整批拒绝不产生半批生效"
        );
    }

    // AX-M12:语义容器进快照后 @eN 可解析到容器本身(供 `root="@eN"` 下钻),几何走 inspect_node 的 bounds。
    #[test]
    fn inspect_tree_includes_semantic_containers() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        engine.register_ax(root, Role::List, "卡片列表").unwrap();
        engine.register_ax(b, Role::ListItem, "卡片 B").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let out = server.call(&mut ctx, TOOL_INSPECT_TREE, &map(&[])).unwrap();
        let PayloadValue::Map(tree) = out else {
            panic!("object expected");
        };
        match tree.get("untrusted_text") {
            Some(PayloadValue::Str(text)) => {
                // AX-M13 起列表容器另带语义子项数;AX-M20a 角色串对齐 §7.3 样例(listbox/option)。
                assert!(
                    text.contains("\"@e1\": { role: listbox, name: \"卡片列表\", count: 1 }"),
                    "{text}"
                );
                assert!(
                    text.contains("\"@e2\": { role: option, name: \"卡片 B\" }"),
                    "{text}"
                );
                assert!(text.contains("共 2/2 节点"), "{text}");
            }
            other => panic!("untrusted_text missing: {other:?}"),
        }
        assert_eq!(node_for_eid(ctx.engine, 1), Ok(root));
        assert_eq!(node_for_eid(ctx.engine, 2), Ok(b));
        assert!(node_for_eid(ctx.engine, 3).is_err(), "未注册节点不是锚点");
        let out = server
            .call(
                &mut ctx,
                TOOL_INSPECT_NODE,
                &map(&[("target", PayloadValue::Str("@e1".into()))]),
            )
            .unwrap();
        let PayloadValue::Map(node) = out else {
            panic!("object expected");
        };
        let Some(PayloadValue::Map(bounds)) = node.get("bounds") else {
            panic!("bounds missing: {node:?}");
        };
        assert!(matches!(bounds.get("width"), Some(PayloadValue::Num(w)) if *w == 100.0));
        assert!(matches!(bounds.get("height"), Some(PayloadValue::Num(h)) if *h == 100.0));
    }

    // AX-M13:`root="@eN"` 只发布该子树,eid 保持全局序,且不改动增量基线。
    #[test]
    fn inspect_tree_root_drills_into_container() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        engine.register_ax(root, Role::List, "卡片列表").unwrap();
        engine.register_ax(b, Role::ListItem, "卡片 B").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let out = server
            .call(
                &mut ctx,
                TOOL_INSPECT_TREE,
                &map(&[("root", PayloadValue::Str("@e1".into()))]),
            )
            .unwrap();
        let PayloadValue::Map(tree) = out else {
            panic!("object expected");
        };
        assert_eq!(
            tree.get("root"),
            Some(&PayloadValue::Str("@e1".into())),
            "输出回显下钻根"
        );
        assert!(
            matches!(tree.get("diff"), Some(PayloadValue::Bool(false))),
            "下钻视图不产生增量: {tree:?}"
        );
        match tree.get("untrusted_text") {
            Some(PayloadValue::Str(text)) => {
                assert!(text.contains("root=\"@e1\""), "{text}");
                assert!(
                    text.contains("\"@e1\": { role: listbox, name: \"卡片列表\", count: 1 }"),
                    "{text}"
                );
                assert!(
                    text.contains("\"@e2\": { role: option, name: \"卡片 B\" }"),
                    "{text}"
                );
            }
            other => panic!("untrusted_text missing: {other:?}"),
        }
        // 下钻不改变增量基线:随后的全量查询没有 Diff,也不回显 root。
        let out = server
            .call(
                &mut ctx,
                TOOL_INSPECT_TREE,
                &map(&[("diff", PayloadValue::Bool(true))]),
            )
            .unwrap();
        let PayloadValue::Map(full) = out else {
            panic!("object expected");
        };
        assert!(!full.contains_key("root"), "{full:?}");
        assert!(
            matches!(full.get("diff"), Some(PayloadValue::Bool(false))),
            "{full:?}"
        );
    }

    // AX-M13:未知或格式非法的 root 被拒,不回退成全量视图。
    #[test]
    fn inspect_tree_rejects_unknown_root() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.register_ax(root, Role::List, "卡片列表").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        for bad in ["@e9", "e1", "1"] {
            let err = server
                .call(
                    &mut ctx,
                    TOOL_INSPECT_TREE,
                    &map(&[("root", PayloadValue::Str(bad.into()))]),
                )
                .unwrap_err();
            assert!(
                matches!(err, FormaError::CapabilityDenied { .. }),
                "{bad}: {err:?}"
            );
        }
        let err = server
            .call(
                &mut ctx,
                TOOL_INSPECT_TREE,
                &map(&[("root", PayloadValue::Num(1.0))]),
            )
            .unwrap_err();
        assert!(
            matches!(err, FormaError::CapabilityDenied { .. }),
            "{err:?}"
        );
    }

    // AX-M10:inspect_node 带出意图镜像,破坏性节点对 Agent 可见。
    #[test]
    fn inspect_node_reports_destructive_intent() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.register_ax(root, Role::Button, "OK").unwrap();
        engine
            .set_action_intent(root, Some(ActionIntent::Destructive))
            .unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let out = server
            .call(
                &mut ctx,
                TOOL_INSPECT_NODE,
                &map(&[("target", PayloadValue::Str("@e1".into()))]),
            )
            .unwrap();
        let PayloadValue::Map(m) = out else {
            panic!("object expected");
        };
        assert!(matches!(m.get("intent"), Some(PayloadValue::Str(s)) if s == "destructive"));
    }

    // AX-M10 边界:语义树意图是 P7 发布的镜像——声明之后、首帧之前读到的是上一帧的值。
    #[test]
    fn inspect_node_intent_waits_for_frame_publish() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.register_ax(root, Role::Button, "OK").unwrap();
        engine
            .set_action_intent(root, Some(ActionIntent::Destructive))
            .unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let intent_of = |engine: &mut FrameEngine| {
            let mut hitl = HitlLedger::new();
            let mut actions = NullActions;
            let mut server = AxServer::new();
            let mut ctx = AxContext {
                graph: &graph,
                engine,
                root,
                hitl: &mut hitl,
                actions: &mut actions,
            };
            let out = server
                .call(
                    &mut ctx,
                    TOOL_INSPECT_NODE,
                    &map(&[("target", PayloadValue::Str("@e1".into()))]),
                )
                .unwrap();
            let PayloadValue::Map(m) = out else {
                panic!("object expected");
            };
            m.get("intent").cloned()
        };
        assert_eq!(
            intent_of(&mut engine),
            Some(PayloadValue::Str("primary".into())),
            "声明后首帧之前仍是上一帧的镜像"
        );
        engine.tick(&graph, root).unwrap();
        assert_eq!(
            intent_of(&mut engine),
            Some(PayloadValue::Str("destructive".into())),
            "P7 发布后对 Agent 可见"
        );
    }

    #[test]
    fn inspect_node_unknown_target_fails_with_capability_denied() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let err = server
            .call(
                &mut ctx,
                TOOL_INSPECT_NODE,
                &map(&[("target", PayloadValue::Str("@e99".into()))]),
            )
            .unwrap_err();
        assert!(matches!(
            err,
            FormaError::CapabilityDenied { extension, .. } if extension == "forma-ax"
        ));
    }

    #[test]
    fn dispatch_input_click_reaches_target_listener() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        let hits = Rc::new(Cell::new(0u32));
        let sink = hits.clone();
        engine
            .add_listener(b, EventType::Click, EventPhase::Target, move |_ev| {
                sink.set(sink.get() + 1);
            })
            .unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let out = server
            .call(
                &mut ctx,
                TOOL_DISPATCH_INPUT,
                &map(&[
                    ("kind", PayloadValue::Str("click".into())),
                    (
                        "at",
                        PayloadValue::List(vec![PayloadValue::Num(75.0), PayloadValue::Num(25.0)]),
                    ),
                ]),
            )
            .unwrap();
        assert!(matches!(out, PayloadValue::Map(_)));
        assert_eq!(hits.get(), 1, "target listener fires exactly once");
    }

    #[test]
    fn destructive_action_suspends_for_hitl_without_invoking() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let invoked = Rc::new(Cell::new(false));
        let mut actions = Guarded {
            invoked: invoked.clone(),
        };
        let mut hitl = HitlLedger::new();
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let out = server
            .call(
                &mut ctx,
                TOOL_INVOKE_AGENT_ACTION,
                &map(&[("action", PayloadValue::Str("archive".into()))]),
            )
            .unwrap();
        let PayloadValue::Map(m) = out else {
            panic!("object expected");
        };
        assert!(matches!(
            m.get("approval_required"),
            Some(PayloadValue::Bool(true))
        ));
        assert!(matches!(m.get("request_id"), Some(PayloadValue::Num(n)) if *n >= 0.0));
        assert!(
            !invoked.get(),
            "destructive action must not run before HITL"
        );
    }

    #[test]
    fn escalate_to_human_returns_pending_brief() {
        let out = escalate_to_human(&map(&[
            ("question", PayloadValue::Str("继续吗?".into())),
            (
                "options",
                PayloadValue::List(vec![
                    PayloadValue::Str("继续".into()),
                    PayloadValue::Str("取消".into()),
                ]),
            ),
        ]))
        .unwrap();
        let PayloadValue::Map(m) = out else {
            panic!("object expected");
        };
        assert!(matches!(
            m.get("status"),
            Some(PayloadValue::Str(s)) if s == "pending_human"
        ));
        assert!(matches!(
            m.get("options"),
            Some(PayloadValue::List(items)) if items.len() == 2
        ));
    }

    #[test]
    fn advance_clock_advances_virtual_time() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let out = server
            .call(
                &mut ctx,
                TOOL_ADVANCE_CLOCK,
                &map(&[("ns", PayloadValue::Num(1_500.0))]),
            )
            .unwrap();
        let PayloadValue::Map(m) = out else {
            panic!("object expected");
        };
        assert_eq!(m.get("now_ns"), Some(&PayloadValue::Num(1500.0)));
        let out = server
            .call(
                &mut ctx,
                TOOL_ADVANCE_CLOCK,
                &map(&[("ns", PayloadValue::Num(500.0))]),
            )
            .unwrap();
        let PayloadValue::Map(m) = out else {
            panic!("object expected");
        };
        assert_eq!(m.get("now_ns"), Some(&PayloadValue::Num(2000.0)));
    }

    /// 读 `advance_clock` 返回里的一个数字键。
    fn clock_num(out: &PayloadValue, key: &str) -> f64 {
        let PayloadValue::Map(m) = out else {
            panic!("object expected, got {out:?}");
        };
        match m.get(key) {
            Some(PayloadValue::Num(n)) => *n,
            other => panic!("`{key}` is not a number: {other:?}"),
        }
    }

    /// 读 `advance_clock` 返回里的一个布尔键。
    fn clock_flag(out: &PayloadValue, key: &str) -> bool {
        let PayloadValue::Map(m) = out else {
            panic!("object expected, got {out:?}");
        };
        match m.get(key) {
            Some(PayloadValue::Bool(flag)) => *flag,
            other => panic!("`{key}` is not a boolean: {other:?}"),
        }
    }

    // AX-M16 §3.1:规范里的参数名是 `ms`;一步同时拨时钟、推动效、跑一帧。
    #[test]
    fn advance_clock_accepts_ms_and_runs_a_frame() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let before = engine.last_report().as_ref().unwrap().frame;
        let out = call_tool(
            &graph,
            &mut engine,
            root,
            TOOL_ADVANCE_CLOCK,
            &map(&[("ms", PayloadValue::Num(16.0))]),
        )
        .unwrap();
        assert_eq!(clock_num(&out, "now_ns"), 16_000_000.0);
        assert_eq!(clock_num(&out, "advanced_ms"), 16.0);
        assert_eq!(clock_num(&out, "frames"), 1.0);
        assert!(clock_flag(&out, "settled"));
        assert!(!clock_flag(&out, "truncated"));
        assert_eq!(
            engine.last_report().as_ref().unwrap().frame,
            before + 1,
            "一步必须跑一帧"
        );
    }

    // AX-M16 §3.2:`until` 步进到入场过渡与滚动惯性都静止为止,不会跑满上限。
    #[test]
    fn advance_clock_until_springs_settled_stops_when_motion_rests() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        engine.tick(&ReactiveGraph::new(), root).unwrap();
        engine.begin_enter_transition(root);
        engine.begin_scroll_fling(b, 600.0);
        assert!(engine.motion_active());
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let out = call_tool(
            &graph,
            &mut engine,
            root,
            TOOL_ADVANCE_CLOCK,
            &map(&[("until", PayloadValue::Str("springs_settled".into()))]),
        )
        .unwrap();
        assert!(clock_flag(&out, "settled"));
        assert!(!clock_flag(&out, "truncated"));
        let frames = clock_num(&out, "frames");
        assert!(frames > 1.0 && frames < 1024.0, "frames = {frames}");
        assert_eq!(clock_num(&out, "now_ns"), frames * 16_000_000.0);
        assert!(!engine.motion_active());
    }

    // AX-M16 §3.1:歧义与非法参数整条拒绝,时钟不动。
    #[test]
    fn advance_clock_rejects_conflicting_or_unknown_params() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let both = map(&[
            ("ms", PayloadValue::Num(1.0)),
            ("ns", PayloadValue::Num(1.0)),
        ]);
        let ms_and_until = map(&[
            ("ms", PayloadValue::Num(1.0)),
            ("until", PayloadValue::Str("springs_settled".into())),
        ]);
        let none = map(&[]);
        let negative = map(&[("ms", PayloadValue::Num(-1.0))]);
        let wrong_type = map(&[("ms", PayloadValue::Str("16".into()))]);
        let unknown = map(&[("until", PayloadValue::Str("idle".into()))]);
        for payload in [
            &both,
            &ms_and_until,
            &none,
            &negative,
            &wrong_type,
            &unknown,
        ] {
            let err =
                call_tool(&graph, &mut engine, root, TOOL_ADVANCE_CLOCK, payload).unwrap_err();
            assert!(
                matches!(err, FormaError::CapabilityDenied { .. }),
                "{payload:?} -> {err:?}"
            );
        }
        assert_eq!(engine.clock().now_ns(), 0);
    }

    // AX-M16 §3.4:规范把 advance_clock 列为 ReversibleMutation。
    #[test]
    fn advance_clock_is_reversible_mutation_per_spec() {
        let tool = AxServer::new()
            .tools()
            .into_iter()
            .find(|tool| tool.name == TOOL_ADVANCE_CLOCK)
            .unwrap();
        assert_eq!(tool.risk_tier, RiskTier::ReversibleMutation);
    }

    #[test]
    fn query_telemetry_reports_frame_tree_and_viewport() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.register_ax(root, Role::Button, "OK").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let out = server
            .call(
                &mut ctx,
                TOOL_QUERY_TELEMETRY,
                &PayloadValue::Map(BTreeMap::new()),
            )
            .unwrap();
        let PayloadValue::Map(m) = out else {
            panic!("object expected");
        };
        assert_eq!(m.get("frame"), Some(&PayloadValue::Num(0.0)));
        assert_eq!(m.get("node_count"), Some(&PayloadValue::Num(3.0)));
        assert_eq!(m.get("ax_entries"), Some(&PayloadValue::Num(1.0)));
        assert!(matches!(m.get("layout_passes"), Some(PayloadValue::Num(n)) if *n >= 1.0));
        assert!(matches!(m.get("viewport"), Some(PayloadValue::Map(v)) if v.contains_key("width")));
    }

    #[test]
    fn query_telemetry_reports_rss_when_supported() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.register_ax(root, Role::Button, "OK").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let out = server
            .call(
                &mut ctx,
                TOOL_QUERY_TELEMETRY,
                &PayloadValue::Map(BTreeMap::new()),
            )
            .unwrap();
        let PayloadValue::Map(m) = out else {
            panic!("object expected");
        };
        // 平台差异内聚在一个断言分支:Linux 真读 /proc,其他平台明确不支持。
        if cfg!(target_os = "linux") {
            assert_eq!(m.get("rss_supported"), Some(&PayloadValue::Bool(true)));
            assert!(
                matches!(m.get("rss_bytes"), Some(PayloadValue::Num(n)) if *n > 0.0),
                "linux must report resident bytes, got {:?}",
                m.get("rss_bytes")
            );
        } else {
            assert_eq!(m.get("rss_supported"), Some(&PayloadValue::Bool(false)));
            assert_eq!(m.get("rss_bytes"), Some(&PayloadValue::Null));
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn parse_rss_bytes_reads_rollup_format() {
        let text = "Rss:  18920 kB\nPss:  12000 kB\n";
        assert_eq!(parse_rss_bytes(text), Some(18920 * 1024));
        assert_eq!(parse_rss_bytes("no rss line"), None);
        assert_eq!(parse_rss_bytes("Rss: abc kB"), None);
        // 真实文件可读且能解析(Linux 冒烟;数值不再做跨读断言)。
        if let Ok(text) = std::fs::read_to_string("/proc/self/smaps_rollup") {
            assert!(parse_rss_bytes(&text).is_some());
        }
    }

    #[test]
    fn audit_ergonomics_returns_violation_json() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        // 审计需要语义树;sample_tree 只建布局节点,这里补登记。
        engine
            .register_ax(root, forma_kernel::Role::Generic, "Root")
            .unwrap();
        engine
            .register_ax(b, forma_kernel::Role::Button, "OK")
            .unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let out = server
            .call(&mut ctx, TOOL_AUDIT_ERGONOMICS, &map(&[]))
            .unwrap();
        let PayloadValue::Map(m) = out else {
            panic!("object expected");
        };
        let PayloadValue::Str(violations) = m.get("violations").expect("violations") else {
            panic!("string expected");
        };
        // 样本树 50×50 按钮全部达标 → 只校验结构;EI-01 违规由 audit.rs 单测覆盖。
        assert!(matches!(m.get("checked"), Some(PayloadValue::Num(n)) if *n == 2.0));
        assert!(violations.starts_with('['), "JSON 数组: {violations}");
    }

    #[test]
    fn capture_frame_emits_png_image_base64() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.set_color(root, [255, 0, 0, 255]);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let out = server
            .call(
                &mut ctx,
                TOOL_CAPTURE_FRAME,
                &PayloadValue::Map(BTreeMap::new()),
            )
            .unwrap();
        let PayloadValue::Map(m) = out else {
            panic!("object expected");
        };
        assert!(matches!(m.get("type"), Some(PayloadValue::Str(s)) if s == "image"));
        assert!(matches!(m.get("mimeType"), Some(PayloadValue::Str(s)) if s == "image/png"));
        // PNG 文件头 base64 恒以 "iVBORw0KGgo" 开头(89 50 4E 47 0D 0A 1A 0A)。
        assert!(
            matches!(m.get("data"), Some(PayloadValue::Str(s)) if s.starts_with("iVBORw0KGgo"))
        );
        assert_eq!(m.get("width"), Some(&PayloadValue::Num(200.0)));
    }

    #[test]
    fn capture_pixels_paint_recorded_color() {
        let mut engine = FrameEngine::new(viewport());
        // 引擎默认 NullBackend 无光栅面:像素断言需显式装入 CPU 后端。
        engine.set_backend(Box::new(CpuBackend::new(200, 200)));
        let (root, _b) = sample_tree(&mut engine);
        engine.set_color(root, [255, 0, 0, 255]);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let buffer = engine.capture_rgba().unwrap();
        assert_eq!((buffer.width, buffer.height), (200, 200));
        // 根节点 100x100 红块覆盖 (0..100,0..100):中心像素必须是纯红不透明。
        let idx = (50 * 200 + 50) as usize * 4;
        assert_eq!(&buffer.rgba[idx..idx + 4], &[255, 0, 0, 255]);
        // 视口右下角未被任何节点覆盖:Pixmap 初始为零(全透明)。
        let corner = (199 * 200 + 199) as usize * 4;
        assert_eq!(buffer.rgba[corner + 3], 0);
    }

    // ---- AX-M14:capture_frame 的 region 裁剪、overlay 诊断层与摘要 ----

    fn sized(id: NodeId, w: f32, h: f32) -> (NodeId, forma_layout::Style) {
        (
            id,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(w),
                    height: forma_layout::Dimension::length(h),
                },
                ..forma_layout::Style::default()
            },
        )
    }

    /// 带一个文本叶子的夹具:`(engine, root, leaf)`;根为白底并注册为按钮锚点,
    /// 叶子 `80×20` 位于 `(0,0)`、文字色 `text_color`。
    fn text_tree(text_color: [u8; 4], font_size: f32) -> (FrameEngine, NodeId, NodeId) {
        let mut engine = FrameEngine::new(viewport());
        let root = engine.create_node();
        let leaf = engine.create_node();
        engine.insert_child(root, leaf, InsertPos::Append).unwrap();
        for (id, style) in [sized(root, 100.0, 40.0), sized(leaf, 80.0, 20.0)] {
            let _ = engine.set_style(id, style);
        }
        engine.set_color(root, [255, 255, 255, 255]);
        engine.set_color(leaf, text_color);
        engine.register_ax(root, Role::Button, "面板").unwrap();
        engine.set_leaf_text(leaf, "警告标签", font_size, 400, Some(font_size * 1.5));
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        (engine, root, leaf)
    }

    fn call_capture(
        server: &mut AxServer,
        engine: &mut FrameEngine,
        graph: &ReactiveGraph,
        root: NodeId,
        pairs: &[(&str, PayloadValue)],
    ) -> Result<PayloadValue, FormaError> {
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut ctx = AxContext {
            graph,
            engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        server.call(&mut ctx, TOOL_CAPTURE_FRAME, &map(pairs))
    }

    /// 直接取叠加后的像素(不经 PNG 编码),供像素断言。
    fn capture_buffer(
        engine: &mut FrameEngine,
        graph: &ReactiveGraph,
        root: NodeId,
        pairs: &[(&str, PayloadValue)],
    ) -> CapturedPixels {
        let payload = map(pairs);
        let PayloadValue::Map(request) = &payload else {
            panic!("object expected");
        };
        let request = CaptureRequest::parse(request).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let ctx = AxContext {
            graph,
            engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        capture_pixels(ctx.engine, ctx.root, &request).unwrap()
    }

    fn px(buffer: &PixelBuffer, x: i32, y: i32) -> [u8; 4] {
        let index = (y as usize * buffer.width as usize + x as usize) * 4;
        buffer.rgba[index..index + 4].try_into().unwrap()
    }

    fn denied_reason(result: Result<PayloadValue, FormaError>) -> String {
        match result {
            Err(FormaError::CapabilityDenied { reason, .. }) => reason,
            other => panic!("CapabilityDenied expected, got {other:?}"),
        }
    }

    fn num(map: &BTreeMap<String, PayloadValue>, key: &str) -> f64 {
        match map.get(key) {
            Some(PayloadValue::Num(n)) => *n,
            other => panic!("`{key}` should be a number, got {other:?}"),
        }
    }

    fn str<'a>(map: &'a BTreeMap<String, PayloadValue>, key: &str) -> &'a str {
        match map.get(key) {
            Some(PayloadValue::Str(s)) => s,
            other => panic!("`{key}` should be a string, got {other:?}"),
        }
    }

    #[test]
    fn capture_frame_region_crops_with_padding() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        let a = engine.tree().children(root).unwrap()[0];
        engine.register_ax(root, Role::Button, "OK").unwrap();
        engine.register_ax(a, Role::Button, "A").unwrap();
        engine.register_ax(b, Role::Button, "B").unwrap();
        engine.set_color(b, [0, 0, 255, 255]);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        // b 位于 [50,0,50,50]:四周外扩 8 得 [42,-8,66,66],上边被视口夹住。
        let pixels = capture_buffer(
            &mut engine,
            &graph,
            root,
            &[("region", PayloadValue::Str("@e3".into()))],
        );
        assert_eq!((pixels.buffer.width, pixels.buffer.height), (66, 58));
        assert_eq!(pixels.buffer.rgba.len(), 66 * 58 * 4);
        // 裁剪区原点是视口 (42,0):a 与 b 的交界(b 左缘 x=50)落在裁剪坐标 x=8,
        // 左侧仍是未上色的 a;右下角 (107,57) 已出 b。
        assert_eq!(px(&pixels.buffer, 0, 0), [0, 0, 0, 0]);
        assert_eq!(px(&pixels.buffer, 8, 0), [0, 0, 255, 255]);
        assert_eq!(px(&pixels.buffer, 65, 57)[3], 0);
        let mut server = AxServer::new();
        let PayloadValue::Map(out) = call_capture(
            &mut server,
            &mut engine,
            &graph,
            root,
            &[("region", PayloadValue::Str("@e3".into()))],
        )
        .unwrap() else {
            panic!("object expected");
        };
        assert_eq!(str(&out, "region"), "@e3");
        assert_eq!(num(&out, "width"), 66.0);
        assert_eq!(num(&out, "height"), 58.0);
        // 根节点贴视口左上:外扩后被视口夹住,取 [0,0,108,108]。
        let pixels = capture_buffer(
            &mut engine,
            &graph,
            root,
            &[("region", PayloadValue::Str("@e1".into()))],
        );
        assert_eq!((pixels.buffer.width, pixels.buffer.height), (108, 108));
        // 四周都不贴边时外扩不被裁:根放大到 140 并加 20 内边距后 a 位于 [20,20,50,50]。
        let _ = engine.set_style(
            root,
            forma_layout::Style {
                padding: forma_layout::Rect {
                    left: forma_layout::LengthPercentage::length(20.0),
                    right: forma_layout::LengthPercentage::length(20.0),
                    top: forma_layout::LengthPercentage::length(20.0),
                    bottom: forma_layout::LengthPercentage::length(20.0),
                },
                ..sized(root, 140.0, 140.0).1
            },
        );
        engine.invalidate_layout();
        engine.tick(&graph, root).unwrap();
        let pixels = capture_buffer(
            &mut engine,
            &graph,
            root,
            &[("region", PayloadValue::Str("@e2".into()))],
        );
        // 50×50 四周各外扩 8:50 + 16 = 66,四个方向都没被视口夹住。
        assert_eq!((pixels.buffer.width, pixels.buffer.height), (66, 66));
        assert_eq!(
            num(
                &match call_capture(
                    &mut server,
                    &mut engine,
                    &graph,
                    root,
                    &[("region", PayloadValue::Str("@e2".into()))],
                )
                .unwrap()
                {
                    PayloadValue::Map(out) => out,
                    other => panic!("object expected, got {other:?}"),
                },
                "width"
            ),
            66.0
        );
    }

    #[test]
    fn capture_frame_region_rejects_bad_targets() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut server = AxServer::new();
        assert_eq!(
            denied_reason(call_capture(
                &mut server,
                &mut engine,
                &graph,
                root,
                &[("region", PayloadValue::Str("@e99".into()))]
            )),
            "compact anchor `@e99` not found"
        );
        assert_eq!(
            denied_reason(call_capture(
                &mut server,
                &mut engine,
                &graph,
                root,
                &[("region", PayloadValue::Str("e1".into()))]
            )),
            "invalid `region` `e1` (expected `@eN`)"
        );
        assert_eq!(
            denied_reason(call_capture(
                &mut server,
                &mut engine,
                &graph,
                root,
                &[("region", PayloadValue::Num(1.0))]
            )),
            "`region` must be \"@eN\""
        );
        // 视口外的节点:10×10 视口里 b 仍位于 [50,0,50,50],外扩后与视口没有交集。
        let mut tiny = FrameEngine::new(forma_layout::Size {
            width: 10.0,
            height: 10.0,
        });
        let (tiny_root, tiny_b) = sample_tree(&mut tiny);
        tiny.register_ax(tiny_b, Role::Button, "B").unwrap();
        tiny.tick(&graph, tiny_root).unwrap();
        assert_eq!(
            denied_reason(call_capture(
                &mut server,
                &mut tiny,
                &graph,
                tiny_root,
                &[("region", PayloadValue::Str("@e1".into()))]
            )),
            "`region` `@e1` is outside the viewport"
        );
        // payload 本身不是对象。
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        assert_eq!(
            denied_reason(server.call(&mut ctx, TOOL_CAPTURE_FRAME, &PayloadValue::Num(1.0))),
            "payload must be an object"
        );
    }

    #[test]
    fn capture_frame_overlay_hit_rects_paints_red_outline() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.register_ax(root, Role::Button, "OK").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let plain = capture_buffer(&mut engine, &graph, root, &[]);
        let marked = capture_buffer(
            &mut engine,
            &graph,
            root,
            &[("overlay", PayloadValue::Str("hit_rects".into()))],
        );
        // 命中盒 [0,0,100,100] 的四角与边为红色;盒内像素不变。
        for (x, y) in [(0, 0), (99, 0), (0, 99), (99, 99), (50, 0), (0, 50)] {
            assert_eq!(px(&marked.buffer, x, y), [255, 0, 0, 255], "edge ({x},{y})");
        }
        assert_eq!(px(&marked.buffer, 50, 50), px(&plain.buffer, 50, 50));
        assert_ne!(marked.buffer.rgba, plain.buffer.rgba);
        let mut server = AxServer::new();
        let PayloadValue::Map(out) = call_capture(
            &mut server,
            &mut engine,
            &graph,
            root,
            &[("overlay", PayloadValue::Str("hit_rects".into()))],
        )
        .unwrap() else {
            panic!("object expected");
        };
        assert_eq!(str(&out, "overlay"), "hit_rects");
        assert_eq!(num(&out, "hit_rects"), 1.0);
        assert!(!out.contains_key("apca") && !out.contains_key("apca_truncated"));
    }

    #[test]
    fn capture_frame_overlay_apca_marks_text_and_summarizes() {
        // #767676 于白底:WCAG 4.54 达标、Lc 约 71.6 不足 → 品红描边 + Lc 标签。
        let (mut engine, root, _leaf) = text_tree([118, 118, 118, 255], 14.0);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let plain = capture_buffer(&mut engine, &graph, root, &[]);
        let marked = capture_buffer(
            &mut engine,
            &graph,
            root,
            &[("overlay", PayloadValue::Str("apca".into()))],
        );
        // 叶子 [0,0,80,20]:失败档品红描边;左上角内侧的标签画出黑色数字笔画。
        assert_eq!(px(&marked.buffer, 0, 0), [255, 0, 255, 255]);
        assert_eq!(px(&marked.buffer, 79, 19), [255, 0, 255, 255]);
        assert_eq!(px(&marked.buffer, 2, 2), [0, 0, 0, 255]);
        assert_ne!(px(&plain.buffer, 2, 2), [0, 0, 0, 255]);
        let mut server = AxServer::new();
        let PayloadValue::Map(out) = call_capture(
            &mut server,
            &mut engine,
            &graph,
            root,
            &[("overlay", PayloadValue::Str("apca".into()))],
        )
        .unwrap() else {
            panic!("object expected");
        };
        let items: serde_json::Value =
            serde_json::from_str(str(&out, "apca")).expect("apca 摘要应为 JSON 数组");
        assert_eq!(
            items,
            serde_json::json!([{ "anchor": "@e1", "text": "警告标签", "lc": 71.6, "min": 75.0, "pass": false }])
        );
        assert!(!out.contains_key("apca_truncated"));
        assert_eq!(num(&out, "width"), 200.0);
    }

    #[test]
    fn capture_frame_summary_caps_apca_entries() {
        let mut engine = FrameEngine::new(viewport());
        let root = engine.create_node();
        let _ = engine.set_style(root, sized(root, 100.0, 100.0).1);
        engine.set_color(root, [255, 255, 255, 255]);
        engine.register_ax(root, Role::Button, "列表").unwrap();
        for n in 0..9 {
            let leaf = engine.create_node();
            engine.insert_child(root, leaf, InsertPos::Append).unwrap();
            let style = sized(leaf, 10.0, 10.0).1;
            let _ = engine.set_style(leaf, style);
            engine.set_color(leaf, [118, 118, 118, 255]);
            engine.set_leaf_text(leaf, format!("项{n}"), 14.0, 400, Some(20.0));
        }
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut server = AxServer::new();
        let PayloadValue::Map(out) = call_capture(
            &mut server,
            &mut engine,
            &graph,
            root,
            &[("overlay", PayloadValue::Str("apca".into()))],
        )
        .unwrap() else {
            panic!("object expected");
        };
        let items: serde_json::Value =
            serde_json::from_str(str(&out, "apca")).expect("apca 摘要应为 JSON 数组");
        assert_eq!(items.as_array().unwrap().len(), CAPTURE_SUMMARY_MAX_ITEMS);
        assert_eq!(num(&out, "apca_truncated"), 1.0);
    }

    /// 文字叶子压在同尺寸色块上(负左边距让两者重叠);根不上色。
    fn text_over_sibling_block(text_color: [u8; 4]) -> (FrameEngine, NodeId, NodeId) {
        let mut engine = FrameEngine::new(viewport());
        let root = engine.create_node();
        let block = engine.create_node();
        let leaf = engine.create_node();
        for child in [block, leaf] {
            engine.insert_child(root, child, InsertPos::Append).unwrap();
        }
        let _ = engine.set_style(root, sized(root, 100.0, 20.0).1);
        let _ = engine.set_style(block, sized(block, 50.0, 20.0).1);
        let leaf_style = forma_layout::Style {
            margin: forma_layout::Rect {
                left: forma_layout::LengthPercentage::length(-50.0).into(),
                top: forma_layout::LengthPercentage::length(0.0).into(),
                right: forma_layout::LengthPercentage::length(0.0).into(),
                bottom: forma_layout::LengthPercentage::length(0.0).into(),
            },
            ..sized(leaf, 50.0, 20.0).1
        };
        let _ = engine.set_style(leaf, leaf_style);
        engine.set_color(block, [255, 0, 0, 255]);
        engine.set_color(leaf, text_color);
        engine.register_ax(root, Role::Button, "面板").unwrap();
        engine.set_leaf_text(leaf, "压字", 14.0, 400, Some(21.0));
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        assert_eq!(engine.hit_rect(block), Some([0, 0, 50, 20]));
        assert_eq!(engine.hit_rect(leaf), Some([0, 0, 50, 20]));
        (engine, root, leaf)
    }

    #[test]
    fn capture_frame_apca_samples_pixels_under_text() {
        // 白字压在兄弟色块上、祖先无底色:带色祖先法取不到底色,采样真实像素得到红底。
        let (mut engine, root, leaf) = text_over_sibling_block([255, 255, 255, 255]);
        assert!(crate::audit::text_contrast(&engine, leaf).is_none());
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut server = AxServer::new();
        let PayloadValue::Map(out) = call_capture(
            &mut server,
            &mut engine,
            &graph,
            root,
            &[("overlay", PayloadValue::Str("apca".into()))],
        )
        .unwrap() else {
            panic!("object expected");
        };
        let items: serde_json::Value =
            serde_json::from_str(str(&out, "apca")).expect("apca 摘要应为 JSON 数组");
        assert_eq!(
            items,
            serde_json::json!([{ "anchor": "@e1", "text": "压字", "lc": -69.7, "min": 75.0, "pass": false }])
        );
    }

    #[test]
    fn capture_frame_apca_skips_text_without_background() {
        // 祖先与像素都给不出底色(文字悬空):不出标注,而不是报 1:1。
        let mut engine = FrameEngine::new(viewport());
        let root = engine.create_node();
        let leaf = engine.create_node();
        engine.insert_child(root, leaf, InsertPos::Append).unwrap();
        for (id, style) in [sized(root, 100.0, 40.0), sized(leaf, 80.0, 20.0)] {
            let _ = engine.set_style(id, style);
        }
        engine.set_color(leaf, [118, 118, 118, 255]);
        engine.register_ax(root, Role::Button, "面板").unwrap();
        engine.set_leaf_text(leaf, "悬空文字", 14.0, 400, Some(21.0));
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        assert_eq!(engine.hit_rect(leaf), Some([0, 0, 80, 20]));
        let mut server = AxServer::new();
        let PayloadValue::Map(out) = call_capture(
            &mut server,
            &mut engine,
            &graph,
            root,
            &[("overlay", PayloadValue::Str("apca".into()))],
        )
        .unwrap() else {
            panic!("object expected");
        };
        assert_eq!(str(&out, "apca"), "[]");
    }

    #[test]
    fn capture_frame_apca_flags_text_invisible_on_ancestor() {
        // 文字色等于底色:采样像素全是文字色而不足信,回退到带色祖先,得比值 1.0。
        let (mut engine, root, _leaf) = text_tree([255, 255, 255, 255], 14.0);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut server = AxServer::new();
        let PayloadValue::Map(out) = call_capture(
            &mut server,
            &mut engine,
            &graph,
            root,
            &[("overlay", PayloadValue::Str("apca".into()))],
        )
        .unwrap() else {
            panic!("object expected");
        };
        let items: serde_json::Value =
            serde_json::from_str(str(&out, "apca")).expect("apca 摘要应为 JSON 数组");
        assert_eq!(
            items,
            serde_json::json!([{ "anchor": "@e1", "text": "警告标签", "lc": 0.0, "min": 75.0, "pass": false }])
        );
    }

    #[test]
    fn capture_frame_rejects_unknown_overlay_and_format() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut server = AxServer::new();
        let mut call = |server: &mut AxServer, pairs: &[(&str, PayloadValue)]| {
            call_capture(server, &mut engine, &graph, root, pairs)
        };
        assert_eq!(
            denied_reason(call(
                &mut server,
                &[("overlay", PayloadValue::Str("hit_rects,foo".into()))]
            )),
            "unknown overlay `foo` (expected hit_rects, apca)"
        );
        assert_eq!(
            denied_reason(call(&mut server, &[("overlay", PayloadValue::Num(1.0))])),
            "`overlay` must be a string"
        );
        assert_eq!(
            denied_reason(call(
                &mut server,
                &[("format", PayloadValue::Str("jpeg".into()))]
            )),
            "`format` supports png only"
        );
        // 重复项去重;空串等价于不传;png 显式传入可用。
        for overlay in ["hit_rects,hit_rects", ""] {
            let PayloadValue::Map(out) = call(
                &mut server,
                &[("overlay", PayloadValue::Str(overlay.into()))],
            )
            .unwrap() else {
                panic!("object expected");
            };
            match out.get("overlay") {
                Some(PayloadValue::Str(names)) => assert_eq!(names, "hit_rects"),
                None => assert_eq!(overlay, ""),
                other => panic!("unexpected overlay field: {other:?}"),
            }
        }
        assert!(call(&mut server, &[("format", PayloadValue::Str("png".into()))]).is_ok());
    }

    // AX-M14:inspect_node 对文本节点带出对比度实测(规范 L217),非文本节点没有该键。
    #[test]
    fn inspect_node_reports_contrast_for_text() {
        let (mut engine, root, leaf) = text_tree([118, 118, 118, 255], 14.0);
        engine.register_ax(leaf, Role::Heading, "标题").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let mut inspect = |server: &mut AxServer, target: &str| {
            server
                .call(
                    &mut ctx,
                    TOOL_INSPECT_NODE,
                    &map(&[("target", PayloadValue::Str(target.into()))]),
                )
                .unwrap()
        };
        let PayloadValue::Map(text_out) = inspect(&mut server, "@e2") else {
            panic!("object expected");
        };
        let Some(PayloadValue::Map(contrast)) = text_out.get("contrast") else {
            panic!("文本节点应带 contrast 键: {text_out:?}");
        };
        assert_eq!(num(contrast, "lc"), 71.6);
        assert_eq!(num(contrast, "min_lc"), 75.0);
        assert_eq!(num(contrast, "ratio"), 4.54);
        assert_eq!(num(contrast, "min_ratio"), 4.5);
        assert_eq!(contrast.get("pass"), Some(&PayloadValue::Bool(false)));
        let PayloadValue::Map(button_out) = inspect(&mut server, "@e1") else {
            panic!("object expected");
        };
        assert!(!button_out.contains_key("contrast"));
    }

    #[test]
    fn governed_call_read_only_passes_and_audits() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.register_ax(root, Role::Button, "OK").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut gate = GovernanceGate::new(0);
        gate.register_specs(&server.tools());
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let out = server
            .call_governed(
                &mut ctx,
                &mut gate,
                TOOL_QUERY_TELEMETRY,
                &map(&[]),
                None,
                7,
            )
            .unwrap();
        assert_eq!(out.audit_seq, 0);
        assert!(out.checkpoint.is_none(), "只读不应产生检查点");
        assert_eq!(gate.audit().count(AuditVerdict::Allowed), 1);
        assert_eq!(gate.audit().records()[0].verdict, AuditVerdict::Allowed);
        assert!(matches!(out.value, PayloadValue::Map(_)));
    }

    #[test]
    fn governed_call_reversible_tool_commits_checkpoint() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        let hits = Rc::new(Cell::new(0u32));
        let sink = hits.clone();
        engine
            .add_listener(b, EventType::Click, EventPhase::Target, move |_ev| {
                sink.set(sink.get() + 1);
            })
            .unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut gate = GovernanceGate::new(0);
        gate.register_specs(&server.tools());
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let out = server
            .call_governed(
                &mut ctx,
                &mut gate,
                TOOL_DISPATCH_INPUT,
                &map(&[
                    ("kind", PayloadValue::Str("click".into())),
                    (
                        "at",
                        PayloadValue::List(vec![PayloadValue::Num(75.0), PayloadValue::Num(25.0)]),
                    ),
                ]),
                None,
                9,
            )
            .unwrap();
        assert_eq!(hits.get(), 1, "可逆工具的执行体应被调用");
        assert_eq!(out.checkpoint, Some(forma_kernel::CheckpointId(0)));
        assert_eq!(gate.transactions().records().len(), 1);
        assert_eq!(hits.get(), 1);
    }

    #[test]
    fn governed_call_blocks_destructive_without_human_proof() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut gate = GovernanceGate::new(0);
        gate.register_specs(&server.tools());
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let payload = map(&[("action", PayloadValue::Str("archive".into()))]);
        let err = server
            .call_governed(
                &mut ctx,
                &mut gate,
                TOOL_INVOKE_AGENT_ACTION,
                &payload,
                None,
                11,
            )
            .unwrap_err();
        assert!(matches!(err, FormaError::HitlApprovalRequired { .. }));
        assert_eq!(gate.audit().count(AuditVerdict::Blocked), 1);
        assert_eq!(gate.audit().records()[0].verdict, AuditVerdict::Blocked);
    }

    #[test]
    fn governed_call_destructive_proof_is_redeemed_once() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut gate = GovernanceGate::new(0);
        gate.register_specs(&server.tools());
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let payload = map(&[("action", PayloadValue::Str("archive".into()))]);
        let id = gate
            .ledger_mut()
            .request_approval(TOOL_INVOKE_AGENT_ACTION)
            .unwrap();
        let proof = gate.ledger_mut().confirm(id, InputSource::Human).unwrap();
        // 业务侧 `archive` 未登记 → 执行体失败,但人类证明已被一次性核销。
        let first = server.call_governed(
            &mut ctx,
            &mut gate,
            TOOL_INVOKE_AGENT_ACTION,
            &payload,
            Some(&proof),
            12,
        );
        assert!(first.is_err(), "未登记动作应失败");
        let replay = server
            .call_governed(
                &mut ctx,
                &mut gate,
                TOOL_INVOKE_AGENT_ACTION,
                &payload,
                Some(&proof),
                13,
            )
            .unwrap_err();
        assert!(matches!(replay, FormaError::HitlApprovalRequired { .. }));
    }

    #[test]
    fn governed_call_unknown_tool_is_blocked_and_audited() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut gate = GovernanceGate::new(0);
        gate.register_specs(&server.tools());
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let err = server
            .call_governed(&mut ctx, &mut gate, "no_such_tool", &map(&[]), None, 14)
            .unwrap_err();
        assert!(matches!(err, FormaError::InvalidOperation { .. }));
        assert_eq!(gate.audit().count(AuditVerdict::Blocked), 1);
        assert_eq!(gate.audit().records()[0].verdict, AuditVerdict::Blocked);
    }

    // ---- AX-M15:补丁面接 ActionTrigger 意图、dispatch_input 键位与文本 ----

    /// 单次工具调用:每次自建上下文,测试可在两次调用之间直接读写引擎。
    fn call_tool(
        graph: &ReactiveGraph,
        engine: &mut FrameEngine,
        root: NodeId,
        tool: &str,
        payload: &PayloadValue,
    ) -> Result<PayloadValue, FormaError> {
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph,
            engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        server.call(&mut ctx, tool, payload)
    }

    /// 两个已注册为按钮的兄弟节点:`(root, 第一个, 第二个)`。
    fn two_buttons(engine: &mut FrameEngine) -> (NodeId, NodeId, NodeId) {
        let (root, b) = sample_tree(engine);
        let first = engine.tree().children(root).unwrap()[0];
        engine.register_ax(first, Role::Button, "保存").unwrap();
        engine.register_ax(b, Role::Button, "删除").unwrap();
        (root, first, b)
    }

    /// 节点在当前紧凑快照里的 `@eN`(不假定编号顺序)。
    fn eid_of(engine: &FrameEngine, node: NodeId) -> String {
        let eid = snapshot_of(engine)
            .nodes
            .iter()
            .find(|entry| entry.node == node)
            .unwrap()
            .eid;
        format!("@e{eid}")
    }

    fn str_field<'a>(out: &'a PayloadValue, key: &str) -> &'a str {
        match out {
            PayloadValue::Map(values) => match values.get(key) {
                Some(PayloadValue::Str(text)) => text,
                other => panic!("`{key}` is not a string: {other:?}"),
            },
            other => panic!("object expected, got {other:?}"),
        }
    }

    fn num_of(out: &PayloadValue, key: &str) -> f64 {
        match out {
            PayloadValue::Map(values) => match values.get(key) {
                Some(PayloadValue::Num(n)) => *n,
                other => panic!("`{key}` is not a number: {other:?}"),
            },
            other => panic!("object expected, got {other:?}"),
        }
    }

    fn intent_patch(target: &str, intent: &str) -> PayloadValue {
        let item = map(&[
            ("target", PayloadValue::Str(target.into())),
            ("intent", PayloadValue::Str(intent.into())),
        ]);
        map(&[("patches", PayloadValue::List(vec![item]))])
    }

    fn key_event(kind: &str, key: &str, shift: bool) -> PayloadValue {
        map(&[
            ("kind", PayloadValue::Str(kind.into())),
            ("key", PayloadValue::Str(key.into())),
            ("shift", PayloadValue::Bool(shift)),
        ])
    }

    fn inspect_intent(
        graph: &ReactiveGraph,
        engine: &mut FrameEngine,
        root: NodeId,
        target: &str,
    ) -> String {
        let payload = map(&[("target", PayloadValue::Str(target.into()))]);
        let out = call_tool(graph, engine, root, TOOL_INSPECT_NODE, &payload).unwrap();
        str_field(&out, "intent").to_string()
    }

    // AX-M15:意图补丁写入意图表,随后的 Enter 激活被 EI-07 拦截并如实回报。
    #[test]
    fn patch_nodes_sets_destructive_intent_and_enter_is_blocked() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _first, b) = two_buttons(&mut engine);
        let hits = Rc::new(Cell::new(0u32));
        let sink = hits.clone();
        engine
            .add_listener(b, EventType::Click, EventPhase::Target, move |_ev| {
                sink.set(sink.get() + 1);
            })
            .unwrap();
        engine.set_focus(Some(b)).unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let target = eid_of(&engine, b);
        call_tool(
            &graph,
            &mut engine,
            root,
            TOOL_PATCH_NODES,
            &intent_patch(&target, "destructive"),
        )
        .unwrap();
        assert_eq!(engine.action_intent(b), Some(ActionIntent::Destructive));
        let out = call_tool(
            &graph,
            &mut engine,
            root,
            TOOL_DISPATCH_INPUT,
            &key_event("key_down", "Enter", false),
        )
        .unwrap();
        assert_eq!(hits.get(), 0);
        assert_eq!(num_of(&out, "blocked_actions"), 1.0);
    }

    // AX-M15 §3.1:Primary 等价于「表中无条目」,与两个前端的写法一致。
    #[test]
    fn patch_nodes_secondary_then_primary_removes_the_entry() {
        let mut engine = FrameEngine::new(viewport());
        let (root, first, _b) = two_buttons(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let target = eid_of(&engine, first);
        call_tool(
            &graph,
            &mut engine,
            root,
            TOOL_PATCH_NODES,
            &intent_patch(&target, "secondary"),
        )
        .unwrap();
        assert_eq!(engine.action_intent(first), Some(ActionIntent::Secondary));
        call_tool(
            &graph,
            &mut engine,
            root,
            TOOL_PATCH_NODES,
            &intent_patch(&target, "primary"),
        )
        .unwrap();
        assert!(engine.action_intent(first).is_none());
    }

    // AX-M15 §3.3:破坏性意图不能经补丁面降级;同批里的合法写入也不生效。
    #[test]
    fn patch_nodes_refuses_to_downgrade_destructive_intent() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _first, b) = two_buttons(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let target = eid_of(&engine, b);
        call_tool(
            &graph,
            &mut engine,
            root,
            TOOL_PATCH_NODES,
            &intent_patch(&target, "destructive"),
        )
        .unwrap();
        let item = map(&[
            ("target", PayloadValue::Str(target.clone())),
            ("text", PayloadValue::Str("无害".into())),
            ("intent", PayloadValue::Str("primary".into())),
        ]);
        let payload = map(&[("patches", PayloadValue::List(vec![item]))]);
        let err = call_tool(&graph, &mut engine, root, TOOL_PATCH_NODES, &payload).unwrap_err();
        assert!(
            matches!(err, FormaError::CapabilityDenied { .. }),
            "{err:?}"
        );
        assert_eq!(engine.action_intent(b), Some(ActionIntent::Destructive));
        assert!(!engine.leaf_texts().contains_key(&b));
    }

    // AX-M15 §3.5:未知意图整批拒绝,排在前面的合法补丁也不落盘。
    #[test]
    fn patch_nodes_rejects_unknown_intent_for_whole_batch() {
        let mut engine = FrameEngine::new(viewport());
        let (root, first, b) = two_buttons(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let items = vec![
            map(&[
                ("target", PayloadValue::Str(eid_of(&engine, first))),
                ("intent", PayloadValue::Str("secondary".into())),
            ]),
            map(&[
                ("target", PayloadValue::Str(eid_of(&engine, b))),
                ("intent", PayloadValue::Str("subtle".into())),
            ]),
        ];
        let payload = map(&[("patches", PayloadValue::List(items))]);
        let err = call_tool(&graph, &mut engine, root, TOOL_PATCH_NODES, &payload).unwrap_err();
        assert!(
            matches!(err, FormaError::CapabilityDenied { .. }),
            "{err:?}"
        );
        assert!(engine.action_intent_entries().is_empty());
    }

    // AX-M15 §3.2:文本输入的 Enter/Space 是编辑行为,不接受动作意图。
    #[test]
    fn patch_nodes_rejects_intent_on_text_input() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        engine.register_ax(b, Role::TextInput, "搜索").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let target = eid_of(&engine, b);
        let err = call_tool(
            &graph,
            &mut engine,
            root,
            TOOL_PATCH_NODES,
            &intent_patch(&target, "destructive"),
        )
        .unwrap_err();
        assert!(
            matches!(err, FormaError::CapabilityDenied { .. }),
            "{err:?}"
        );
        assert!(engine.action_intent_entries().is_empty());
    }

    // AX-M15 §3.4:意图镜像是 P7 发布的——补丁之后、下一帧之前读到的是上一帧的值。
    #[test]
    fn patch_nodes_intent_publishes_on_next_frame() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _first, b) = two_buttons(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let target = eid_of(&engine, b);
        call_tool(
            &graph,
            &mut engine,
            root,
            TOOL_PATCH_NODES,
            &intent_patch(&target, "destructive"),
        )
        .unwrap();
        assert_eq!(
            inspect_intent(&graph, &mut engine, root, &target),
            "primary"
        );
        engine.tick(&graph, root).unwrap();
        assert_eq!(
            inspect_intent(&graph, &mut engine, root, &target),
            "destructive"
        );
    }

    // AX-M15 §2.1:同一条补丁可以同时写文本、状态与意图,各计一步。
    #[test]
    fn patch_nodes_mixes_text_state_and_intent() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _first, b) = two_buttons(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let item = map(&[
            ("target", PayloadValue::Str(eid_of(&engine, b))),
            ("text", PayloadValue::Str("存为草稿".into())),
            ("state", PayloadValue::Str("disabled".into())),
            ("intent", PayloadValue::Str("secondary".into())),
        ]);
        let payload = map(&[("patches", PayloadValue::List(vec![item]))]);
        let out = call_tool(&graph, &mut engine, root, TOOL_PATCH_NODES, &payload).unwrap();
        assert_eq!(num_of(&out, "applied"), 3.0);
        assert_eq!(engine.leaf_text(b).unwrap().content, "存为草稿");
        assert!(
            engine
                .ax()
                .states(b)
                .unwrap()
                .intersects(AxStates::DISABLED)
        );
        assert_eq!(engine.action_intent(b), Some(ActionIntent::Secondary));
    }

    // AX-M15 §3.6:`key` 透传后,Tab 在已注册的按钮之间推进焦点。
    #[test]
    fn dispatch_input_tab_moves_focus() {
        let mut engine = FrameEngine::new(viewport());
        let (root, first, b) = two_buttons(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let tab = key_event("key_down", "Tab", false);
        call_tool(&graph, &mut engine, root, TOOL_DISPATCH_INPUT, &tab).unwrap();
        assert_eq!(engine.focus(), Some(first));
        call_tool(&graph, &mut engine, root, TOOL_DISPATCH_INPUT, &tab).unwrap();
        assert_eq!(engine.focus(), Some(b));
    }

    // AX-M15 §3.6:Shift+Tab 反向遍历。
    #[test]
    fn dispatch_input_shift_tab_moves_focus_backwards() {
        let mut engine = FrameEngine::new(viewport());
        let (root, first, b) = two_buttons(&mut engine);
        engine.set_focus(Some(b)).unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let back = key_event("key_down", "Tab", true);
        call_tool(&graph, &mut engine, root, TOOL_DISPATCH_INPUT, &back).unwrap();
        assert_eq!(engine.focus(), Some(first));
    }

    // AX-M15 §3.6:非破坏性按钮上的 Enter 正常激活,`blocked_actions` 如实为 0。
    #[test]
    fn dispatch_input_enter_activates_focused_button() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _first, b) = two_buttons(&mut engine);
        let hits = Rc::new(Cell::new(0u32));
        let sink = hits.clone();
        engine
            .add_listener(b, EventType::Click, EventPhase::Target, move |_ev| {
                sink.set(sink.get() + 1);
            })
            .unwrap();
        engine.set_focus(Some(b)).unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let enter = key_event("key_down", "Enter", false);
        let out = call_tool(&graph, &mut engine, root, TOOL_DISPATCH_INPUT, &enter).unwrap();
        assert_eq!(hits.get(), 1);
        assert_eq!(num_of(&out, "blocked_actions"), 0.0);
    }

    // AX-M15 §2.2:`key_down` 缺 `key` 或键名未知都是参数错误,不再是静默空操作。
    #[test]
    fn dispatch_input_rejects_missing_or_unknown_key() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _first, _b) = two_buttons(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let missing = map(&[("kind", PayloadValue::Str("key_down".into()))]);
        let err = call_tool(&graph, &mut engine, root, TOOL_DISPATCH_INPUT, &missing).unwrap_err();
        assert!(
            matches!(err, FormaError::CapabilityDenied { .. }),
            "{err:?}"
        );
        let unknown = key_event("key_down", "Return", false);
        let err = call_tool(&graph, &mut engine, root, TOOL_DISPATCH_INPUT, &unknown).unwrap_err();
        assert!(
            matches!(err, FormaError::CapabilityDenied { .. }),
            "{err:?}"
        );
    }

    // AX-M15 §3.7:`kind: "input"` 把文本送进焦点文本节点。
    #[test]
    fn dispatch_input_text_inserts_into_focused_text_input() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        engine.register_ax(b, Role::TextInput, "搜索").unwrap();
        engine.set_leaf_text(b, "", 14.0, 400, Some(20.0));
        engine.set_focus(Some(b)).unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let payload = map(&[
            ("kind", PayloadValue::Str("input".into())),
            ("text", PayloadValue::Str(" Forma".into())),
        ]);
        let out = call_tool(&graph, &mut engine, root, TOOL_DISPATCH_INPUT, &payload).unwrap();
        match &out {
            PayloadValue::Map(values) => {
                assert_eq!(values.get("applied"), Some(&PayloadValue::Bool(true)));
            }
            other => panic!("object expected, got {other:?}"),
        }
        assert_eq!(engine.leaf_text(b).unwrap().content, " Forma");
    }

    // AX-M15 §3.7:没有焦点文本节点时是「无目标」而非错误;缺 `text` 才是参数错误。
    #[test]
    fn dispatch_input_text_without_text_target_reports_unapplied() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let payload = map(&[
            ("kind", PayloadValue::Str("input".into())),
            ("text", PayloadValue::Str("x".into())),
        ]);
        let out = call_tool(&graph, &mut engine, root, TOOL_DISPATCH_INPUT, &payload).unwrap();
        match &out {
            PayloadValue::Map(values) => {
                assert_eq!(values.get("applied"), Some(&PayloadValue::Bool(false)));
            }
            other => panic!("object expected, got {other:?}"),
        }
        let no_text = map(&[("kind", PayloadValue::Str("input".into()))]);
        let err = call_tool(&graph, &mut engine, root, TOOL_DISPATCH_INPUT, &no_text).unwrap_err();
        assert!(
            matches!(err, FormaError::CapabilityDenied { .. }),
            "{err:?}"
        );
    }

    // ---- AX-M17:set_adaptive_env ----

    fn style_of(width: f32, height: f32) -> forma_layout::Style {
        forma_layout::Style {
            size: forma_layout::Size {
                width: forma_layout::Dimension::length(width),
                height: forma_layout::Dimension::length(height),
            },
            ..forma_layout::Style::default()
        }
    }

    fn size_payload(width: f64, height: f64) -> PayloadValue {
        PayloadValue::Map(BTreeMap::from([
            ("width".to_string(), PayloadValue::Num(width)),
            ("height".to_string(), PayloadValue::Num(height)),
        ]))
    }

    fn field<'a>(out: &'a PayloadValue, key: &str) -> &'a PayloadValue {
        match out {
            PayloadValue::Map(values) => {
                values.get(key).unwrap_or_else(|| panic!("missing `{key}`"))
            }
            other => panic!("object expected, got {other:?}"),
        }
    }

    fn nested<'a>(out: &'a PayloadValue, object: &str, key: &str) -> &'a PayloadValue {
        match field(out, object) {
            PayloadValue::Map(values) => values
                .get(key)
                .unwrap_or_else(|| panic!("missing `{object}.{key}`")),
            other => panic!("object expected for `{object}`, got {other:?}"),
        }
    }

    fn scaled_text_tree(engine: &mut FrameEngine) -> (NodeId, NodeId) {
        let root = engine.create_node();
        // 列方向:叶子高度由文本内容决定(行方向下 stretch 会把它拉到容器高)。
        let _ = engine.set_style(
            root,
            forma_layout::Style {
                flex_direction: forma_layout::FlexDirection::Column,
                ..style_of(100.0, 100.0)
            },
        );
        let leaf = engine.create_node();
        engine.insert_child(root, leaf, InsertPos::Append).unwrap();
        let _ = engine.set_style(
            leaf,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(60.0),
                    height: forma_layout::Dimension::auto(),
                },
                ..forma_layout::Style::default()
            },
        );
        engine.set_leaf_text(
            leaf,
            "这是一段用于验证倍率重排的中文说明文字",
            14.0,
            400,
            Some(20.0),
        );
        engine.tick(&ReactiveGraph::new(), root).unwrap();
        (root, leaf)
    }

    fn leaf_height(engine: &FrameEngine, leaf: NodeId) -> f32 {
        engine
            .cache()
            .final_layout(leaf)
            .map(|layout| layout.size.height)
            .unwrap()
    }

    #[test]
    fn set_adaptive_env_resizes_window_and_relayouts() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let payload = map(&[("window_size", size_payload(120.0, 90.0))]);
        let out = call_tool(&graph, &mut engine, root, TOOL_SET_ADAPTIVE_ENV, &payload).unwrap();
        assert_eq!(
            (engine.viewport().width, engine.viewport().height),
            (120.0, 90.0)
        );
        assert_eq!(field(&out, "relayout"), &PayloadValue::Bool(true));
        assert_eq!(nested(&out, "viewport", "width"), &PayloadValue::Num(120.0));
        assert_eq!(nested(&out, "viewport", "height"), &PayloadValue::Num(90.0));
    }

    #[test]
    fn set_adaptive_env_text_scale_relayouts_text() {
        let mut engine = FrameEngine::new(viewport());
        let (root, leaf) = scaled_text_tree(&mut engine);
        let before = leaf_height(&engine, leaf);
        let graph = ReactiveGraph::new();
        let payload = map(&[("text_scale", PayloadValue::Num(2.0))]);
        let out = call_tool(&graph, &mut engine, root, TOOL_SET_ADAPTIVE_ENV, &payload).unwrap();
        assert_eq!(field(&out, "relayout"), &PayloadValue::Bool(true));
        assert!(
            leaf_height(&engine, leaf) > before * 1.5,
            "倍率 2.0 应放大字号并重新折行:{before} → {}",
            leaf_height(&engine, leaf)
        );
        assert_eq!(
            nested(&out, "environment", "text_scale"),
            &PayloadValue::Num(2.0)
        );
        assert_eq!(
            nested(&out, "previous", "text_scale"),
            &PayloadValue::Num(1.0)
        );
    }

    #[test]
    fn set_adaptive_env_reduced_motion_retires_transitions() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        engine.begin_enter_transition(root);
        engine.begin_scroll_fling(b, 600.0);
        assert!(engine.motion_active());
        let graph = ReactiveGraph::new();
        let payload = map(&[("reduced_motion", PayloadValue::Bool(true))]);
        let out = call_tool(&graph, &mut engine, root, TOOL_SET_ADAPTIVE_ENV, &payload).unwrap();
        assert!(!engine.motion_active(), "开启减少动效应清空在途过渡与惯性");
        engine.begin_enter_transition(root);
        engine.begin_scroll_fling(b, 600.0);
        assert!(!engine.motion_active(), "减少动效下新的过渡与惯性不应登记");
        assert_eq!(
            nested(&out, "resolution", "motion_ms"),
            &PayloadValue::Num(0.0)
        );
    }

    #[test]
    fn set_adaptive_env_pointer_sets_audit_hit_target_floor() {
        let mut engine = FrameEngine::new(viewport());
        let root = engine.create_node();
        let _ = engine.set_style(root, style_of(100.0, 100.0));
        let small = engine.create_node();
        engine.insert_child(root, small, InsertPos::Append).unwrap();
        let _ = engine.set_style(small, style_of(30.0, 30.0));
        engine.register_ax(small, Role::Button, "小按钮").unwrap();
        let graph = ReactiveGraph::new();
        call_tool(&graph, &mut engine, root, TOOL_AUDIT_ERGONOMICS, &map(&[])).unwrap();
        let coarse = map(&[("pointer", PayloadValue::Str("coarse".into()))]);
        call_tool(&graph, &mut engine, root, TOOL_SET_ADAPTIVE_ENV, &coarse).unwrap();
        let out = call_tool(&graph, &mut engine, root, TOOL_AUDIT_ERGONOMICS, &map(&[])).unwrap();
        assert!(
            matches!(field(&out, "violations"), PayloadValue::Str(text) if text.contains("EI-01")),
            "粗指针下 30px 热区应违例:{out:?}"
        );
        let explicit = map(&[("min_target_px", PayloadValue::Num(24.0))]);
        let out = call_tool(&graph, &mut engine, root, TOOL_AUDIT_ERGONOMICS, &explicit).unwrap();
        assert!(
            matches!(field(&out, "violations"), PayloadValue::Str(text) if !text.contains("EI-01")),
            "显式 min_target_px 应优先于环境:{out:?}"
        );
    }

    #[test]
    fn set_adaptive_env_rejects_bad_request_without_applying() {
        let cases: Vec<PayloadValue> = vec![
            map(&[("colours", PayloadValue::Str("dark".into()))]),
            map(&[]),
            map(&[("text_scale", PayloadValue::Num(5.0))]),
            map(&[("text_scale", PayloadValue::Str("big".into()))]),
            map(&[("pointer", PayloadValue::Str("huge".into()))]),
            map(&[("contrast_mode", PayloadValue::Str("dark".into()))]),
            map(&[("glass_opacity", PayloadValue::Num(1.5))]),
            map(&[("reduced_motion", PayloadValue::Str("yes".into()))]),
            map(&[("dlp", PayloadValue::Str("  ".into()))]),
            map(&[("window_size", size_payload(0.0, 100.0))]),
            PayloadValue::Map(BTreeMap::from([(
                "window_size".to_string(),
                PayloadValue::Map(BTreeMap::from([(
                    "width".to_string(),
                    PayloadValue::Num(120.0),
                )])),
            )])),
        ];
        for payload in &cases {
            let mut engine = FrameEngine::new(viewport());
            let (root, _b) = sample_tree(&mut engine);
            let graph = ReactiveGraph::new();
            let before = engine.adaptive_environment();
            let err = call_tool(&graph, &mut engine, root, TOOL_SET_ADAPTIVE_ENV, payload)
                .expect_err("非法入参应被拒绝");
            assert!(
                matches!(err, FormaError::CapabilityDenied { .. }),
                "{payload:?} → {err:?}"
            );
            assert_eq!(
                engine.adaptive_environment(),
                before,
                "{payload:?} 被拒绝后环境不应改变"
            );
            assert_eq!(
                (engine.viewport().width, engine.viewport().height),
                (200.0, 200.0)
            );
        }
    }

    #[test]
    fn set_adaptive_env_reports_previous_and_resolution() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let first = map(&[
            ("pointer", PayloadValue::Str("coarse".into())),
            ("window_size", size_payload(360.0, 640.0)),
        ]);
        let out = call_tool(&graph, &mut engine, root, TOOL_SET_ADAPTIVE_ENV, &first).unwrap();
        assert_eq!(
            nested(&out, "previous", "pointer"),
            &PayloadValue::Str("fine".into())
        );
        assert_eq!(
            nested(&out, "environment", "pointer"),
            &PayloadValue::Str("coarse".into())
        );
        assert_eq!(
            nested(&out, "resolution", "min_hit_target_dp"),
            &PayloadValue::Num(48.0)
        );
        assert_eq!(
            nested(&out, "resolution", "motion_ms"),
            &PayloadValue::Num(160.0)
        );
        assert_eq!(
            nested(&out, "resolution", "size_class"),
            &PayloadValue::Str("Compact".into())
        );
        let second = map(&[("reduced_motion", PayloadValue::Bool(true))]);
        let out = call_tool(&graph, &mut engine, root, TOOL_SET_ADAPTIVE_ENV, &second).unwrap();
        assert_eq!(
            nested(&out, "previous", "pointer"),
            &PayloadValue::Str("coarse".into()),
            "previous 应是上一次调用之后的值"
        );
        assert_eq!(
            nested(&out, "environment", "pointer"),
            &PayloadValue::Str("coarse".into()),
            "未传的字段应保持"
        );
        assert_eq!(
            nested(&out, "resolution", "motion_ms"),
            &PayloadValue::Num(0.0)
        );
        assert_eq!(
            nested(&out, "viewport", "width"),
            &PayloadValue::Num(360.0),
            "未传 window_size 时视口应保持"
        );
    }

    #[test]
    fn set_adaptive_env_contrast_re_resolves_tokens() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        let tokens = tokens_to_resolved(&DefaultPack.tokens());
        let literal = tokens.get(ColorRole::Text);
        engine.set_color(root, literal);
        engine.bind_color_role(root, Some(ColorRole::Text));
        engine.set_resolved_tokens(tokens);
        let graph = ReactiveGraph::new();
        let payload = map(&[("contrast_mode", PayloadValue::Str("high".into()))]);
        let out = call_tool(&graph, &mut engine, root, TOOL_SET_ADAPTIVE_ENV, &payload).unwrap();
        assert_eq!(
            nested(&out, "tokens", "material_tier"),
            &PayloadValue::Str("HighContrast".into())
        );
        assert_eq!(
            nested(&out, "tokens", "surface_border_width"),
            &PayloadValue::Num(2.0)
        );
        assert_eq!(
            nested(&out, "tokens", "changed"),
            &PayloadValue::Bool(true),
            "高对比令牌集与默认不同"
        );
        let high = resolve_tokens(
            &DefaultPack,
            forma_design::primitives::MaterialTier::HighContrast,
        );
        assert_eq!(
            engine.node_color(root),
            Some(high.get(ColorRole::Text)),
            "绑了角色的节点取到高对比文字色"
        );
        assert_eq!(engine.color(root), Some(literal), "字面色表不被改写");
        let payload = map(&[("reduced_motion", PayloadValue::Bool(true))]);
        let out = call_tool(&graph, &mut engine, root, TOOL_SET_ADAPTIVE_ENV, &payload).unwrap();
        assert_eq!(
            nested(&out, "tokens", "changed"),
            &PayloadValue::Bool(false),
            "材质档不变则令牌集不变"
        );
    }

    #[test]
    fn set_adaptive_env_rebinds_surface_materials_to_new_tier() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.bind_surface_role(root, Some(forma_kernel::SurfaceRole::Elevated));
        let graph = ReactiveGraph::new();
        // High/ForcedColors 档:Elevated 出高对比描边,底色切 hc.elevated。
        let payload = map(&[("contrast_mode", PayloadValue::Str("high".into()))]);
        let _ = call_tool(&graph, &mut engine, root, TOOL_SET_ADAPTIVE_ENV, &payload).unwrap();
        let high = resolve_tokens(
            &DefaultPack,
            forma_design::primitives::MaterialTier::HighContrast,
        );
        let material = engine.surface_material(root);
        assert_eq!(
            material.map(|m| m.border),
            Some(Some(high.get(ColorRole::Border)))
        );
        assert_eq!(
            material.map(|m| m.color),
            Some(high.get(ColorRole::Elevated)),
            "Elevated 材质底色随高对比档重解析"
        );
        // 回到标准档:描边消失,底色回 Full 档材质色。
        let payload = map(&[("contrast_mode", PayloadValue::Str("standard".into()))]);
        let _ = call_tool(&graph, &mut engine, root, TOOL_SET_ADAPTIVE_ENV, &payload).unwrap();
        let material = engine.surface_material(root);
        assert_eq!(
            material.map(|m| m.border),
            Some(None),
            "标准档无描边(材质仍在,只是 border=None)"
        );
    }

    #[test]
    fn set_adaptive_env_unknown_dlp_returns_invalid_operation() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let payload = map(&[("dlp", PayloadValue::Str("dlp-no-such-pack".into()))]);
        let err =
            call_tool(&graph, &mut engine, root, TOOL_SET_ADAPTIVE_ENV, &payload).unwrap_err();
        assert!(
            matches!(err, FormaError::InvalidOperation { .. }),
            "未知 dlp 必须显式报错, got {err:?}"
        );
        assert_eq!(engine.resolved_tokens(), None);
        let payload = map(&[("dlp", PayloadValue::Str("dlp-cjk".into()))]);
        call_tool(&graph, &mut engine, root, TOOL_SET_ADAPTIVE_ENV, &payload).unwrap();
        assert_eq!(
            engine.resolved_tokens(),
            Some(tokens_to_resolved(&forma_design::dlp::CjkPack.tokens())),
            "已知 dlp 按该包解析"
        );
    }

    #[test]
    fn set_adaptive_env_is_reversible_mutation_per_spec() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let tools = server.tools();
        let spec = tools
            .iter()
            .find(|spec| spec.name == TOOL_SET_ADAPTIVE_ENV)
            .expect("目录应含 set_adaptive_env");
        assert_eq!(spec.risk_tier, RiskTier::ReversibleMutation);
        let mut gate = GovernanceGate::new(0);
        gate.register_specs(&tools);
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let payload = map(&[("reduced_motion", PayloadValue::Bool(true))]);
        let out = server
            .call_governed(
                &mut ctx,
                &mut gate,
                TOOL_SET_ADAPTIVE_ENV,
                &payload,
                None,
                9,
            )
            .unwrap();
        assert!(out.checkpoint.is_some(), "可逆变更应落检查点");
    }

    // ---- AX-M18:query_telemetry 相位直方图、文本缓存命中率与内存水位 ----

    static TELEMETRY_STEP_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    /// 观测时钟:每次读取前进 1ms(九次读取 = 一帧 8ms)。
    fn stepped_clock() -> u64 {
        std::sync::atomic::AtomicU64::fetch_add(
            &TELEMETRY_STEP_NS,
            1_000_000,
            std::sync::atomic::Ordering::Relaxed,
        ) + 1_000_000
    }

    /// 一个带文本叶子的根:`(root, leaf)`。
    fn telemetry_text_tree(engine: &mut FrameEngine) -> (NodeId, NodeId) {
        let root = engine.create_node();
        let leaf = engine.create_node();
        engine.insert_child(root, leaf, InsertPos::Append).unwrap();
        engine.set_leaf_text(leaf, "遥测文本", 14.0, 400, Some(20.0));
        (root, leaf)
    }

    fn index(out: &PayloadValue, index: usize) -> &PayloadValue {
        let PayloadValue::List(items) = out else {
            panic!("array expected");
        };
        &items[index]
    }

    #[test]
    fn query_telemetry_reports_phase_histogram_and_cache_rates() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _leaf) = telemetry_text_tree(&mut engine);
        engine.set_telemetry_clock(stepped_clock);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        engine.tick(&graph, root).unwrap();
        let out = call_tool(&graph, &mut engine, root, TOOL_QUERY_TELEMETRY, &map(&[])).unwrap();

        assert_eq!(field(&out, "frames"), &PayloadValue::Num(2.0));
        let p0 = field(field(&out, "phase_ns"), "P0");
        assert_eq!(field(p0, "last"), &PayloadValue::Num(1_000_000.0));
        assert_eq!(field(p0, "mean"), &PayloadValue::Num(1_000_000.0));
        assert!(
            matches!(p0, PayloadValue::Map(values) if !values.contains_key("p99")),
            "相位摘要不输出 p99"
        );
        let frame = field(&out, "frame_ns");
        assert_eq!(field(frame, "last"), &PayloadValue::Num(8_000_000.0));
        // 8ms 落在 (4ms, 8ms] 桶,P99 取该桶上界。
        assert_eq!(field(frame, "p99"), &PayloadValue::Num(8_000_000.0));
        assert_eq!(
            index(field(&out, "frame_histogram"), 1),
            &PayloadValue::Num(2.0)
        );
        let layout = field(field(&out, "phase_histogram"), "P3");
        let total: f64 = (0..8).map(|bucket| num_bucket(index(layout, bucket))).sum();
        assert_eq!(total, 2.0, "每帧各相位直方图各计一次");
        let names = field(&out, "phase_names");
        assert!(matches!(names, PayloadValue::List(items) if items.len() == 8));
        assert_eq!(
            index(names, 0),
            &PayloadValue::Str(FramePhase::InputEnvIngestion.name().to_owned())
        );

        let cache = field(&out, "text_cache");
        let shape = field(cache, "shape");
        assert_eq!(
            field(shape, "misses"),
            &PayloadValue::Num(1.0),
            "首帧键未中一次"
        );
        assert!(matches!(field(shape, "hit_rate"), PayloadValue::Num(rate) if *rate > 0.0));
        let line_break = field(cache, "line_break");
        // L2 按(键,宽度)精确匹配:首帧依次在最小内容宽、上限宽(量宽 ceil + 0.5)、
        // 最终取整宽各折行一次,所以行级未中多于键级未中。
        assert!(
            matches!(field(line_break, "misses"), PayloadValue::Num(misses) if *misses >= 2.0),
            "首帧按多个测量宽度各未中一次"
        );
    }

    fn num_bucket(bucket: &PayloadValue) -> f64 {
        let PayloadValue::Num(count) = bucket else {
            panic!("number expected");
        };
        *count
    }

    #[test]
    fn query_telemetry_stays_within_token_budget() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.register_ax(root, Role::Button, "OK").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let out = call_tool(&graph, &mut engine, root, TOOL_QUERY_TELEMETRY, &map(&[])).unwrap();

        let encoded = serde_json::to_string(&crate::governance::payload_to_json(&out)).unwrap();
        let tokens = encoded.chars().count().div_ceil(4);
        assert!(tokens <= 600, "遥测输出超出规范 600 token 预算:{tokens}");
    }

    #[test]
    fn query_telemetry_reports_structural_memory_watermark() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let out = call_tool(&graph, &mut engine, root, TOOL_QUERY_TELEMETRY, &map(&[])).unwrap();

        let memory = field(&out, "memory");
        // 200×200 RGBA8。
        assert_eq!(
            field(memory, "pixel_buffer_bytes"),
            &PayloadValue::Num(160_000.0)
        );
        assert_eq!(
            field(memory, "backend"),
            &PayloadValue::Str("custom".to_owned()),
            "默认占位后端如实上报 custom"
        );
        assert!(matches!(
            field(memory, "retained_scene_bytes"),
            PayloadValue::Num(_)
        ));
        assert_eq!(field(memory, "gpu_bytes"), &PayloadValue::Null);
    }

    // E-M8:默认令牌集下强调色按钮的焦点环按 EI-04 回退取色,审计保持合格。
    #[test]
    fn ei04_passes_on_accent_button_under_default_tokens() {
        let mut engine = FrameEngine::new(viewport());
        let tokens = tokens_to_resolved(&DefaultPack.tokens());
        engine.set_resolved_tokens(tokens);
        let (root, button) = sample_tree(&mut engine);
        engine.set_color(button, tokens.get(ColorRole::Accent));
        engine.bind_color_role(button, Some(ColorRole::Accent));
        engine.register_ax(button, Role::Button, "运行").unwrap();
        engine.set_focus(Some(button)).unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        // 环令牌与按钮底色同为强调色:引擎回退到 on_accent。
        assert_eq!(engine.focus_ring_color(), tokens.get(ColorRole::FocusRing));
        assert_eq!(
            engine.focus_ring_color_for(button),
            tokens.get(ColorRole::OnAccent)
        );
        let report = crate::audit::audit_with(&engine, crate::audit::DEFAULT_MIN_TARGET_PX);
        let ei04: Vec<_> = report
            .violations
            .iter()
            .filter(|v| v.invariant == "EI-04")
            .collect();
        assert!(ei04.is_empty(), "{ei04:?}");
    }

    // AX-M19:根为列表容器 @e1,三个列表项 @e2/@e3/@e4;根下第一个匿名盒子不占引用。
    fn list_tree(engine: &mut FrameEngine, multiselectable: bool) -> NodeId {
        let (root, b) = sample_tree(engine);
        let mut items = vec![b];
        for _ in 0..2 {
            let item = engine.create_node();
            engine.insert_child(root, item, InsertPos::Append).unwrap();
            let _ = engine.set_style(
                item,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(50.0),
                        height: forma_layout::Dimension::length(50.0),
                    },
                    ..forma_layout::Style::default()
                },
            );
            items.push(item);
        }
        engine.register_ax(root, Role::List, "选项").unwrap();
        for (item, name) in items.iter().zip(["甲", "乙", "丙"]) {
            engine.register_ax(*item, Role::ListItem, name).unwrap();
        }
        if multiselectable {
            engine
                .set_ax_states(root, AxStates::MULTISELECTABLE)
                .unwrap();
        }
        root
    }

    fn item(pairs: &[(&str, PayloadValue)]) -> PayloadValue {
        map(pairs)
    }

    fn state_patch(target: &str, state: &str) -> PayloadValue {
        item(&[
            ("target", PayloadValue::Str(target.into())),
            ("state", PayloadValue::Str(state.into())),
        ])
    }

    fn refs_patch(target: &str, selected: PayloadValue) -> PayloadValue {
        item(&[
            ("target", PayloadValue::Str(target.into())),
            ("selected", selected),
        ])
    }

    fn call_list_patch(
        graph: &ReactiveGraph,
        engine: &mut FrameEngine,
        root: NodeId,
        patches: Vec<PayloadValue>,
    ) -> Result<PayloadValue, FormaError> {
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph,
            engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        server.call(
            &mut ctx,
            TOOL_PATCH_NODES,
            &map(&[("patches", PayloadValue::List(patches))]),
        )
    }

    /// `patch_nodes` 回传里某个容器的选择集合(`selection["@eN"]`)。
    fn selection_of(out: &PayloadValue, container: &str) -> Vec<String> {
        let PayloadValue::Map(values) = out else {
            panic!("object expected, got {out:?}");
        };
        let Some(PayloadValue::Map(selection)) = values.get("selection") else {
            panic!("`selection` object expected, got {out:?}");
        };
        match selection.get(container) {
            Some(PayloadValue::List(refs)) => refs
                .iter()
                .map(|r| match r {
                    PayloadValue::Str(text) => text.clone(),
                    other => panic!("string reference expected, got {other:?}"),
                })
                .collect(),
            other => panic!("`selection[{container}]` expected, got {other:?}"),
        }
    }

    fn list_line(engine: &mut FrameEngine, graph: &ReactiveGraph, root: NodeId) -> String {
        engine.tick(graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph,
            engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let out = server.call(&mut ctx, TOOL_INSPECT_TREE, &map(&[])).unwrap();
        let PayloadValue::Map(values) = out else {
            panic!("object expected");
        };
        let Some(PayloadValue::Str(text)) = values.get("untrusted_text") else {
            panic!("untrusted_text expected");
        };
        text.lines()
            .find(|line| line.contains("role: list"))
            .unwrap_or_else(|| panic!("list line missing in {text}"))
            .to_owned()
    }

    #[test]
    fn patch_nodes_item_selection_moves_inside_a_single_select_list() {
        let mut engine = FrameEngine::new(viewport());
        let root = list_tree(&mut engine, false);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let first = call_list_patch(
            &graph,
            &mut engine,
            root,
            vec![state_patch("@e2", "selected")],
        )
        .unwrap();
        assert_eq!(selection_of(&first, "@e1"), vec!["@e2"]);
        let second = call_list_patch(
            &graph,
            &mut engine,
            root,
            vec![state_patch("@e3", "selected")],
        )
        .unwrap();
        assert_eq!(selection_of(&second, "@e1"), vec!["@e3"]);
        let line = list_line(&mut engine, &graph, root);
        assert!(line.contains("count: 3, selected: \"@e3\""), "{line}");
    }

    #[test]
    fn patch_nodes_container_references_replace_the_selection_set() {
        let mut engine = FrameEngine::new(viewport());
        let root = list_tree(&mut engine, true);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let picked = call_list_patch(
            &graph,
            &mut engine,
            root,
            vec![
                state_patch("@e2", "selected"),
                state_patch("@e4", "selected"),
            ],
        )
        .unwrap();
        assert_eq!(selection_of(&picked, "@e1"), vec!["@e2", "@e4"]);
        let line = list_line(&mut engine, &graph, root);
        assert!(
            line.contains("selected: [\"@e2\", \"@e4\"], multiselectable: true"),
            "{line}"
        );
        let replaced = call_list_patch(
            &graph,
            &mut engine,
            root,
            vec![refs_patch("@e1", PayloadValue::Str("@e3".into()))],
        )
        .unwrap();
        assert_eq!(selection_of(&replaced, "@e1"), vec!["@e3"]);
        let cleared = call_list_patch(
            &graph,
            &mut engine,
            root,
            vec![refs_patch("@e1", PayloadValue::Null)],
        )
        .unwrap();
        assert!(selection_of(&cleared, "@e1").is_empty());
        let line = list_line(&mut engine, &graph, root);
        assert!(!line.contains("selected:"), "{line}");
    }

    #[test]
    fn patch_nodes_multiselectable_state_switches_the_list_mode() {
        let mut engine = FrameEngine::new(viewport());
        let root = list_tree(&mut engine, false);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        call_list_patch(
            &graph,
            &mut engine,
            root,
            vec![state_patch("@e2", "selected")],
        )
        .unwrap();
        let switched = call_list_patch(
            &graph,
            &mut engine,
            root,
            vec![state_patch("@e1", "multiselectable")],
        )
        .unwrap();
        assert_eq!(selection_of(&switched, "@e1"), vec!["@e2"]);
        call_list_patch(
            &graph,
            &mut engine,
            root,
            vec![state_patch("@e3", "selected")],
        )
        .unwrap();
        let line = list_line(&mut engine, &graph, root);
        assert!(
            line.contains("selected: [\"@e2\", \"@e3\"], multiselectable: true"),
            "{line}"
        );
        // 已有两项选中时切回单选:整批拒绝,选择集合不变。
        let err = call_list_patch(
            &graph,
            &mut engine,
            root,
            vec![
                state_patch("@e1", "single-select"),
                state_patch("@e2", "unselected"),
            ],
        )
        .unwrap_err();
        assert_eq!(
            denied_reason(Err(err)),
            "`@e1` has 2 selected items; clear them before `single-select`"
        );
        call_list_patch(
            &graph,
            &mut engine,
            root,
            vec![state_patch("@e2", "unselected")],
        )
        .unwrap();
        let back = call_list_patch(
            &graph,
            &mut engine,
            root,
            vec![state_patch("@e1", "single-select")],
        )
        .unwrap();
        assert_eq!(selection_of(&back, "@e1"), vec!["@e3"]);
        let line = list_line(&mut engine, &graph, root);
        assert!(line.contains("selected: \"@e3\""), "{line}");
        assert!(!line.contains("multiselectable"), "{line}");
    }

    #[test]
    fn patch_nodes_rejects_invalid_selection_patches_for_the_whole_batch() {
        let mut engine = FrameEngine::new(viewport());
        let root = list_tree(&mut engine, true);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        call_list_patch(
            &graph,
            &mut engine,
            root,
            vec![
                state_patch("@e2", "selected"),
                state_patch("@e3", "selected"),
            ],
        )
        .unwrap();
        let cases: Vec<(Vec<PayloadValue>, &str)> = vec![
            (
                vec![refs_patch("@e2", PayloadValue::Str("@e3".into()))],
                "`@e2` is not a list container; `selected` references patch the container",
            ),
            (
                vec![refs_patch("@e1", PayloadValue::Str("@e1".into()))],
                "`@e1` is not an item of `@e1`",
            ),
            (
                vec![refs_patch("@e1", PayloadValue::Num(1.0))],
                "`selected` takes \"@eN\", an array of \"@eN\", or null",
            ),
            (
                vec![
                    state_patch("@e1", "selected"),
                    state_patch("@e4", "selected"),
                ],
                "`@e1` is a list container; patch it with `selected`, not a state bit",
            ),
        ];
        for (patches, want) in cases {
            let err = call_list_patch(&graph, &mut engine, root, patches).unwrap_err();
            assert_eq!(denied_reason(Err(err)), want);
            // 整批拒绝:已选集合不变,同批里合法的子项补丁也不生效。
            assert_eq!(engine.selection(root).unwrap().len(), 2);
            assert!(
                !engine
                    .ax()
                    .states(engine.selection_items(root).unwrap()[2])
                    .unwrap()
                    .intersects(AxStates::SELECTED)
            );
        }
        // 单选容器:一次选多项、同批两次打点都拒绝。
        call_list_patch(
            &graph,
            &mut engine,
            root,
            vec![state_patch("@e3", "unselected")],
        )
        .unwrap();
        engine.set_multiselectable(root, false).unwrap();

        let many = PayloadValue::List(vec![
            PayloadValue::Str("@e2".into()),
            PayloadValue::Str("@e3".into()),
        ]);
        let err =
            call_list_patch(&graph, &mut engine, root, vec![refs_patch("@e1", many)]).unwrap_err();
        assert_eq!(
            denied_reason(Err(err)),
            "`@e1` is single-select; patch `state: \"multiselectable\"` first or select one item"
        );
        let err = call_list_patch(
            &graph,
            &mut engine,
            root,
            vec![
                state_patch("@e2", "selected"),
                state_patch("@e3", "selected"),
            ],
        )
        .unwrap_err();
        assert_eq!(
            denied_reason(Err(err)),
            "`@e1` is single-select; select one item per batch"
        );
    }
}
