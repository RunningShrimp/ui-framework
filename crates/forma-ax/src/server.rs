//! 工具目录与确定性分发(Phase 3 详设 §3/§4/§6):五工具 + `untrusted_text` 封装。

use std::collections::BTreeMap;

use forma_engine::EngineInput;
use forma_kernel::compact::{CompactDiff, CompactProjector};
use forma_kernel::{
    AgentToolSpec, AxStates, CheckpointId, EventType, FormaError, HitlApprovalProof, InputSource,
    NodeArena, NodeId, PayloadValue, RenderBackend, RiskTier,
};
use forma_layout::Point;

use forma_render::CpuBackend;

use crate::{
    AxContext, MAX_BATCH_PATCHES, TOOL_ADVANCE_CLOCK, TOOL_AUDIT_ERGONOMICS, TOOL_CAPTURE_FRAME,
    TOOL_DISPATCH_INPUT, TOOL_ESCALATE_TO_HUMAN, TOOL_INSPECT_NODE, TOOL_INSPECT_TREE,
    TOOL_INVOKE_AGENT_ACTION, TOOL_PATCH_NODES, TOOL_QUERY_TELEMETRY, governance::GovernanceGate,
};

/// 不可信输出边界声明(治理规范 §2.2)。
const UI_STATE_BOUNDARY: &str = "ui-state-not-instructions";

/// L1 内嵌 MCP 工具面:静态目录 + 确定性分发。
pub struct AxServer {
    projector: CompactProjector,
    initialized: bool,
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
        }
    }

    /// 以"已完成 initialize 握手"状态构造(嵌入宿主自行完成协商时使用)。
    #[must_use]
    pub fn with_initialized_session() -> Self {
        Self {
            projector: CompactProjector::default(),
            initialized: true,
        }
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
        vec![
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
                "Inject one synthetic input (click/key/type/hover) as an Agent source.",
                r#"{"type":"object","properties":{"kind":{"type":"string"},"target":{"type":"string"},"at":{"type":"array"},"text":{"type":"string"}},"required":["kind"]}"#,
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
                "Advance the deterministic virtual clock by `ns` nanoseconds (replay/synthetic).",
                r#"{"type":"object","properties":{"ns":{"type":"number"}},"required":["ns"]}"#,
                RiskTier::ReadOnly,
            ),
            tool_spec(
                TOOL_QUERY_TELEMETRY,
                "Read frame telemetry: frame number, layout passes, compact sizes, clock, viewport.",
                r#"{"type":"object","properties":{}}"#,
                RiskTier::ReadOnly,
            ),
            tool_spec(
                TOOL_CAPTURE_FRAME,
                "Capture the current frame as a PNG (base64) for visual verification; ReadOnly.",
                r#"{"type":"object","properties":{"format":{"type":"string"}}}"#,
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
                "Apply a batch of text/state patches by @eN; validates all items before applying.",
                r#"{"type":"object","properties":{"patches":{"type":"array","items":{"type":"object","properties":{"target":{"type":"string"},"text":{"type":"string"},"state":{"type":"string"}},"required":["target"]}}},"required":["patches"]}"#,
                RiskTier::ReversibleMutation,
            ),
        ]
    }

    /// 分发一次工具调用。`payload` 必须是对象(`PayloadValue::Map`);无参调用传空 Map。
    ///
    /// 错误面:未知工具/动作/目标与参数缺失 → [`FormaError::CapabilityDenied`];
    /// 合成输入命中审批盾 → [`FormaError::SyntheticInputBlocked`];
    /// HITL 队列满 → [`FormaError::ApprovalQueueFull`]。
    pub fn call(
        &mut self,
        ctx: &mut AxContext<'_>,
        tool: &str,
        payload: &PayloadValue,
    ) -> Result<PayloadValue, FormaError> {
        match tool {
            TOOL_INSPECT_TREE => inspect_tree(self, ctx, payload),
            TOOL_INSPECT_NODE => inspect_node(ctx, payload),
            TOOL_DISPATCH_INPUT => dispatch_input(ctx, payload),
            TOOL_INVOKE_AGENT_ACTION => invoke_agent_action(ctx, payload),
            TOOL_ESCALATE_TO_HUMAN => escalate_to_human(payload),
            TOOL_ADVANCE_CLOCK => advance_clock(ctx, payload),
            TOOL_QUERY_TELEMETRY => query_telemetry(ctx),
            TOOL_CAPTURE_FRAME => capture_frame(ctx, payload),
            TOOL_AUDIT_ERGONOMICS => audit_ergonomics(ctx, payload),
            TOOL_PATCH_NODES => patch_nodes(ctx, payload),
            other => Err(denied(format!("unknown tool `{other}`"))),
        }
    }

    /// 经治理门执行一次工具调用(AX-M6b):与 [`AxServer::call`] 同一分发面,
    /// 但执行前过 [`GovernanceGate`]——未登记直接拒绝并落审计、可逆自动开具
    /// 事务检查点、破坏性强制人类一次性证明。
    ///
    /// # Errors
    ///
    /// 同 [`AxServer::call`];治理层额外返回工具未登记(> `InvalidOperation`)与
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

/// `patch_nodes` 实现(两阶段):先全量校验目标与参数,再统一应用;任何一条非法
/// 整批拒绝,不产生半批生效。文本补丁保留既有叶子的字号/字重/行高(无则 Body 档
/// 默认 14/400/20);状态补丁按 checked/unchecked/disabled/enabled 增删位。
fn patch_nodes(
    ctx: &mut AxContext<'_>,
    payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    let map = as_map(payload)?;
    let patches = match map.get("patches") {
        Some(PayloadValue::List(items)) => items,
        _ => return Err(denied("`patches` must be an array")),
    };
    if patches.len() > MAX_BATCH_PATCHES {
        return Err(denied(format!(
            "too many patches: {} > {MAX_BATCH_PATCHES}",
            patches.len()
        )));
    }

    enum Step {
        Text {
            node: NodeId,
            text: String,
        },
        State {
            node: NodeId,
            bit: AxStates,
            set: bool,
        },
    }

    let mut steps: Vec<Step> = Vec::with_capacity(patches.len() * 2);
    for item in patches {
        let item = as_map(item)?;
        let eid = parse_eid(require_str(item, "target")?)?;
        let node = node_for_eid(ctx, eid)?;
        let mut touched = false;
        if let Some(text) = param_str(item, "text") {
            steps.push(Step::Text {
                node,
                text: text.to_owned(),
            });
            touched = true;
        }
        if let Some(state) = param_str(item, "state") {
            let (bit, set) =
                state_bit(state).ok_or_else(|| denied(format!("unknown state `{state}`")))?;
            steps.push(Step::State { node, bit, set });
            touched = true;
        }
        if !touched {
            return Err(denied("patch item needs `text` or `state`"));
        }
    }

    let applied = u32::try_from(steps.len()).unwrap_or(u32::MAX);
    for step in steps {
        match step {
            Step::Text { node, text } => {
                let (font_size, weight, line_height) = ctx
                    .engine
                    .leaf_texts
                    .get(&node)
                    .map(|leaf| (leaf.font_size, leaf.weight, leaf.line_height_px))
                    .unwrap_or((14.0, 400, Some(20.0)));
                ctx.engine
                    .set_leaf_text(node, text, font_size, weight, line_height);
            }
            Step::State { node, bit, set } => {
                let current = ctx.engine.ax.states(node)?;
                let next = if set {
                    current.union(bit)
                } else {
                    current.minus(bit)
                };
                ctx.engine.ax.update_states(node, next)?;
            }
        }
    }
    ctx.engine.invalidate_layout();
    Ok(PayloadValue::Map(BTreeMap::from([(
        "applied".to_owned(),
        PayloadValue::Num(f64::from(applied)),
    )])))
}

/// 补丁可写的状态名 → (位, 置位/清位)。覆盖语义树里可安全批量切换的共识位;
/// 未知名字返回 `None`(整批拒绝,不猜)。
fn state_bit(name: &str) -> Option<(AxStates, bool)> {
    Some(match name {
        "checked" => (AxStates::CHECKED, true),
        "unchecked" => (AxStates::CHECKED, false),
        "disabled" => (AxStates::DISABLED, true),
        "enabled" => (AxStates::DISABLED, false),
        "selected" => (AxStates::SELECTED, true),
        "unselected" => (AxStates::SELECTED, false),
        "expanded" => (AxStates::EXPANDED, true),
        "collapsed" => (AxStates::EXPANDED, false),
        "required" => (AxStates::REQUIRED, true),
        "optional" => (AxStates::REQUIRED, false),
        "readonly" => (AxStates::READONLY, true),
        "writable" => (AxStates::READONLY, false),
        "multiselectable" => (AxStates::MULTISELECTABLE, true),
        "single-select" => (AxStates::MULTISELECTABLE, false),
        _ => return None,
    })
}

/// `@eN` 短引用 → NodeId(取当前紧凑投影的稳定锚点)。
///
/// 与帧末发布共用同一投影函数(AX-M11):矩形会改变 token 截断点,
/// 两处必须同源,否则同一个 `@eN` 可能指向不同节点。
fn node_for_eid(ctx: &AxContext<'_>, eid: u32) -> Result<NodeId, FormaError> {
    ctx.engine
        .compact_snapshot()
        .nodes
        .iter()
        .find(|entry| entry.eid == eid)
        .map(|entry| entry.node)
        .ok_or_else(|| denied(format!("compact anchor `@e{eid}` not found")))
}

fn denied(reason: impl Into<String>) -> FormaError {
    FormaError::CapabilityDenied {
        extension: "forma-ax".into(),
        reason: reason.into(),
    }
}

fn as_map(payload: &PayloadValue) -> Result<&BTreeMap<String, PayloadValue>, FormaError> {
    match payload {
        PayloadValue::Map(map) => Ok(map),
        _ => Err(denied("payload must be an object")),
    }
}

fn param_str<'a>(map: &'a BTreeMap<String, PayloadValue>, key: &str) -> Option<&'a str> {
    match map.get(key) {
        Some(PayloadValue::Str(s)) => Some(s),
        _ => None,
    }
}

fn require_str<'a>(
    map: &'a BTreeMap<String, PayloadValue>,
    key: &str,
) -> Result<&'a str, FormaError> {
    param_str(map, key).ok_or_else(|| denied(format!("missing or invalid `{key}`")))
}

fn param_bool(map: &BTreeMap<String, PayloadValue>, key: &str) -> bool {
    matches!(map.get(key), Some(PayloadValue::Bool(true)))
}

fn untrusted(text: String) -> BTreeMap<String, PayloadValue> {
    let mut out = BTreeMap::new();
    out.insert("untrusted_text".into(), PayloadValue::Str(text));
    out.insert(
        "boundary".into(),
        PayloadValue::Str(UI_STATE_BOUNDARY.into()),
    );
    out
}

fn parse_eid(target: &str) -> Result<u32, FormaError> {
    target
        .strip_prefix("@e")
        .and_then(|n| n.parse::<u32>().ok())
        .ok_or_else(|| denied(format!("invalid target `{target}` (expected `@eN`)")))
}

fn parse_point(value: &PayloadValue) -> Result<Point<f32>, FormaError> {
    let PayloadValue::List(items) = value else {
        return Err(denied("`at` must be [x, y]"));
    };
    let mut nums = items.iter().filter_map(|v| match v {
        PayloadValue::Num(n) => Some(*n as f32),
        _ => None,
    });
    match (nums.next(), nums.next()) {
        (Some(x), Some(y)) => Ok(Point { x, y }),
        _ => Err(denied("`at` must be [x, y]")),
    }
}

fn entry_for_eid(ctx: &AxContext<'_>, eid: u32) -> Result<PayloadValue, FormaError> {
    let snapshot = ctx.engine.compact_snapshot();
    let entry = snapshot
        .nodes
        .iter()
        .find(|e| e.eid == eid)
        .ok_or_else(|| {
            denied(format!(
                "compact anchor `@e{eid}` not found (`{}` of `{}` nodes)",
                snapshot.selected, snapshot.total_registered
            ))
        })?;
    let mut out = untrusted(format!("@e{} {} \"{}\"", entry.eid, entry.role, entry.name));
    out.insert("eid".into(), PayloadValue::Num(f64::from(entry.eid)));
    out.insert(
        "node_index".into(),
        PayloadValue::Num(f64::from(entry.node.index)),
    );
    out.insert("role".into(), PayloadValue::Str(entry.role.to_string()));
    out.insert("name".into(), PayloadValue::Str(entry.name.clone()));
    out.insert(
        "intent".into(),
        PayloadValue::Str(
            match entry.intent {
                forma_kernel::ActionIntent::Primary => "primary",
                forma_kernel::ActionIntent::Secondary => "secondary",
                forma_kernel::ActionIntent::Destructive => "destructive",
            }
            .to_string(),
        ),
    );
    out.insert(
        "states".into(),
        PayloadValue::Str(format!("{:?}", entry.states)),
    );
    out.insert("focusable".into(), PayloadValue::Bool(entry.focusable));
    if let Some(layout) = ctx.engine.cache.final_layout(entry.node) {
        let mut bounds = BTreeMap::new();
        bounds.insert(
            "left".into(),
            PayloadValue::Num(f64::from(layout.location.x)),
        );
        bounds.insert(
            "top".into(),
            PayloadValue::Num(f64::from(layout.location.y)),
        );
        bounds.insert(
            "width".into(),
            PayloadValue::Num(f64::from(layout.size.width)),
        );
        bounds.insert(
            "height".into(),
            PayloadValue::Num(f64::from(layout.size.height)),
        );
        out.insert("bounds".into(), PayloadValue::Map(bounds));
    }
    Ok(PayloadValue::Map(out))
}

fn inspect_tree(
    server: &mut AxServer,
    ctx: &mut AxContext<'_>,
    payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    let map = as_map(payload)?;
    let diff_wanted = param_bool(map, "diff");
    let interactive_only = param_bool(map, "interactive_only");
    // 下钻(AX-M13,core-engine §7.3):先按全量投影反查节点(与 `@eN` 反查同源),
    // 再只发布该子树;预算在视图内重算,eid 仍是全局序。下钻不触碰增量状态——
    // 投影器记录的上一帧必须是全量视图,否则下一帧全量 Diff 会拿子树来比。
    let scoped = match map.get("root") {
        Some(PayloadValue::Str(target)) => {
            let node = node_for_eid(ctx, parse_eid(target)?)?;
            if ctx.engine.tree.children(node).is_err() {
                return Err(denied(format!(
                    "compact anchor `{target}` is detached from the node tree"
                )));
            }
            Some((target.clone(), node))
        }
        Some(_) => return Err(denied("`root` must be \"@eN\"")),
        None => None,
    };
    // 增量 Diff 只对全量视图有意义:与 `root` 同现时忽略 `diff`。
    let diff = diff_wanted && scoped.is_none();
    let (mut snapshot, diff_text) = match scoped {
        Some((_, node)) => (
            forma_kernel::compact::render_compact_from(
                &ctx.engine.tree,
                &ctx.engine.ax,
                Some(node),
                |node| ctx.engine.hit_rect(node),
            ),
            None,
        ),
        None => {
            let projection =
                server
                    .projector
                    .snapshot_from(&ctx.engine.tree, &ctx.engine.ax, None, |node| {
                        ctx.engine.hit_rect(node)
                    });
            let diff_text = match projection.diff.as_ref() {
                Some(d) if diff && !is_empty(d) => Some(d.render()),
                _ => None,
            };
            (projection.snapshot, diff_text)
        }
    };
    if interactive_only {
        snapshot.nodes.retain(|e| e.role.is_interactive());
    }
    let text = diff_text.clone().unwrap_or_else(|| snapshot.render());
    let mut out = untrusted(text);
    out.insert(
        "node_count".into(),
        PayloadValue::Num(snapshot.nodes.len() as f64),
    );
    out.insert("truncated".into(), PayloadValue::Bool(snapshot.truncated));
    out.insert(
        "token_estimate".into(),
        PayloadValue::Num(f64::from(snapshot.token_estimate())),
    );
    out.insert("diff".into(), PayloadValue::Bool(diff_text.is_some()));
    if let Some((target, _)) = scoped {
        out.insert("root".into(), PayloadValue::Str(target));
    }
    Ok(PayloadValue::Map(out))
}

fn is_empty(diff: &CompactDiff) -> bool {
    diff.added.is_empty() && diff.removed.is_empty() && diff.changed.is_empty()
}

fn inspect_node(
    ctx: &mut AxContext<'_>,
    payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    let map = as_map(payload)?;
    let target = require_str(map, "target")?;
    entry_for_eid(ctx, parse_eid(target)?)
}

fn node_center(ctx: &AxContext<'_>, eid: u32) -> Result<Point<f32>, FormaError> {
    let snapshot = ctx.engine.compact_snapshot();
    let entry = snapshot
        .nodes
        .iter()
        .find(|e| e.eid == eid)
        .ok_or_else(|| denied(format!("compact anchor `@e{eid}` not found")))?;
    let layout = ctx.engine.cache.final_layout(entry.node).ok_or_else(|| {
        denied(format!(
            "no layout for `@e{eid}`; tick once before dispatching"
        ))
    })?;
    Ok(Point {
        x: layout.location.x + layout.size.width / 2.0,
        y: layout.location.y + layout.size.height / 2.0,
    })
}

fn dispatch_input(
    ctx: &mut AxContext<'_>,
    payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    let map = as_map(payload)?;
    let kind = require_str(map, "kind")?;
    let event_type = match kind {
        "click" => EventType::Click,
        "pointer_down" => EventType::PointerDown,
        "pointer_up" => EventType::PointerUp,
        "pointer_move" => EventType::PointerMove,
        "wheel" => EventType::Wheel,
        "key_down" => EventType::KeyDown,
        "key_up" => EventType::KeyUp,
        "input" => EventType::Input,
        other => return Err(denied(format!("unknown input kind `{other}`"))),
    };
    let is_pointer = matches!(
        event_type,
        EventType::Click
            | EventType::PointerDown
            | EventType::PointerUp
            | EventType::PointerMove
            | EventType::Wheel
    );
    let at = if let Some(value) = map.get("at") {
        parse_point(value)?
    } else if let Some(target) = param_str(map, "target") {
        node_center(ctx, parse_eid(target)?)?
    } else if is_pointer {
        return Err(denied("pointer input requires `at` or `target`"));
    } else {
        // 键盘/输入类由引擎落焦点,坐标不参与命中(详设 §4)。
        Point { x: 0.0, y: 0.0 }
    };
    let input = EngineInput {
        event_type,
        source: InputSource::Agent,
        at,
        delta: 0.0,
        key: None,
        shift: false,
    };
    let report = ctx.engine.tick_with_inputs(ctx.graph, ctx.root, &[input])?;
    let mut out = BTreeMap::new();
    out.insert("frame".into(), PayloadValue::Num(report.frame as f64));
    out.insert(
        "passes".into(),
        PayloadValue::Num(f64::from(report.layout_passes)),
    );
    out.insert("executed".into(), PayloadValue::Bool(true));
    Ok(PayloadValue::Map(out))
}

fn invoke_agent_action(
    ctx: &mut AxContext<'_>,
    payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    let map = as_map(payload)?;
    let action = require_str(map, "action")?;
    let call_payload = map.get("payload").cloned().unwrap_or(PayloadValue::Null);
    let spec = ctx
        .actions
        .describe(action)
        .ok_or_else(|| denied(format!("action `{action}` is not registered")))?;
    let mut out = BTreeMap::new();
    if spec.risk.requires_hitl() {
        let id = ctx.hitl.request_approval(action)?;
        out.insert("approval_required".into(), PayloadValue::Bool(true));
        out.insert("request_id".into(), PayloadValue::Num(id.0 as f64));
        out.insert("action".into(), PayloadValue::Str(action.into()));
        out.insert(
            "boundary".into(),
            PayloadValue::Str(UI_STATE_BOUNDARY.into()),
        );
    } else {
        let result = ctx.actions.invoke(action, &call_payload)?;
        out.insert("executed".into(), PayloadValue::Bool(true));
        out.insert("action".into(), PayloadValue::Str(action.into()));
        out.insert("result".into(), result);
    }
    Ok(PayloadValue::Map(out))
}

fn advance_clock(
    ctx: &mut AxContext<'_>,
    payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    let map = as_map(payload)?;
    let ns = match map.get("ns") {
        Some(PayloadValue::Num(n)) if *n >= 0.0 => *n as u64,
        _ => return Err(denied("missing or invalid `ns` (non-negative number)")),
    };
    let now = ctx.engine.clock.advance_ns(ns);
    let mut out = BTreeMap::new();
    out.insert("now_ns".into(), PayloadValue::Num(now as f64));
    out.insert("advanced_ns".into(), PayloadValue::Num(ns as f64));
    Ok(PayloadValue::Map(out))
}

fn query_telemetry(ctx: &mut AxContext<'_>) -> Result<PayloadValue, FormaError> {
    let mut out = BTreeMap::new();
    let report = ctx.engine.last_report.as_ref();
    out.insert(
        "frame".into(),
        PayloadValue::Num(report.map_or(0.0, |r| r.frame as f64)),
    );
    out.insert(
        "layout_passes".into(),
        PayloadValue::Num(report.map_or(0.0, |r| f64::from(r.layout_passes))),
    );
    out.insert(
        "compact_rendered_bytes".into(),
        PayloadValue::Num(report.map_or(0.0, |r| r.compact_rendered.len() as f64)),
    );
    out.insert(
        "compact_diff_present".into(),
        PayloadValue::Bool(report.is_some_and(|r| r.compact_diff.is_some())),
    );
    out.insert(
        "now_ns".into(),
        PayloadValue::Num(ctx.engine.clock.now_ns() as f64),
    );
    out.insert(
        "ax_entries".into(),
        PayloadValue::Num(ctx.engine.ax.entries().count() as f64),
    );
    out.insert(
        "node_count".into(),
        PayloadValue::Num(f64::from(count_nodes(&ctx.engine.tree, ctx.root))),
    );
    let mut viewport = BTreeMap::new();
    viewport.insert(
        "width".into(),
        PayloadValue::Num(f64::from(ctx.engine.viewport.width)),
    );
    viewport.insert(
        "height".into(),
        PayloadValue::Num(f64::from(ctx.engine.viewport.height)),
    );
    out.insert("viewport".into(), PayloadValue::Map(viewport));
    Ok(PayloadValue::Map(out))
}

/// `forma/audit_ergonomics`:人体工学体检(EI-01/02/03/04/08,只读)。
fn audit_ergonomics(
    ctx: &mut AxContext<'_>,
    payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    let min_target = match payload {
        PayloadValue::Map(map) => match map.get("min_target_px") {
            Some(PayloadValue::Num(v)) if v.is_finite() && *v > 0.0 => *v as f32,
            Some(_) => {
                return Err(FormaError::CapabilityDenied {
                    extension: "forma/audit_ergonomics".into(),
                    reason: "min_target_px 必须是正数".into(),
                });
            }
            None => crate::audit::DEFAULT_MIN_TARGET_PX,
        },
        _ => {
            return Err(FormaError::CapabilityDenied {
                extension: "forma/audit_ergonomics".into(),
                reason: "payload 必须是对象".into(),
            });
        }
    };
    let report = crate::audit::audit_with(ctx.engine, min_target);
    let mut out = BTreeMap::new();
    out.insert(
        "checked".into(),
        PayloadValue::Num(f64::from(report.checked)),
    );
    out.insert(
        "violations".into(),
        PayloadValue::Str(report.violations_json()),
    );
    Ok(PayloadValue::Map(out))
}

fn capture_frame(
    ctx: &mut AxContext<'_>,
    _payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    let width = ctx.engine.viewport.width.max(1.0) as u16;
    let height = ctx.engine.viewport.height.max(1.0) as u16;
    let mut backend = CpuBackend::new(width, height);
    let scene = ctx.engine.record_scene(ctx.root)?;
    backend.submit_frame(&scene)?;
    let buffer = backend.readback_rgba(None)?;
    let png = crate::encode_png(&buffer)?;
    let data = crate::base64_encode(&png);
    Ok(PayloadValue::Map(BTreeMap::from([
        ("type".to_string(), PayloadValue::Str("image".into())),
        (
            "mimeType".to_string(),
            PayloadValue::Str("image/png".into()),
        ),
        ("data".to_string(), PayloadValue::Str(data)),
        (
            "width".to_string(),
            PayloadValue::Num(f64::from(buffer.width)),
        ),
        (
            "height".to_string(),
            PayloadValue::Num(f64::from(buffer.height)),
        ),
    ])))
}

fn count_nodes(tree: &NodeArena, root: NodeId) -> u32 {
    let Ok(children) = tree.children(root) else {
        return 0;
    };
    let mut total = 1u32;
    for child in children {
        total = total.saturating_add(count_nodes(tree, child));
    }
    total
}

fn escalate_to_human(payload: &PayloadValue) -> Result<PayloadValue, FormaError> {
    let map = as_map(payload)?;
    let question = require_str(map, "question")?;
    let options = match map.get("options") {
        Some(PayloadValue::List(items)) => items
            .iter()
            .filter_map(|v| match v {
                PayloadValue::Str(s) => Some(PayloadValue::Str(s.clone())),
                _ => None,
            })
            .collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    let mut out = BTreeMap::new();
    out.insert("question".into(), PayloadValue::Str(question.into()));
    out.insert("options".into(), PayloadValue::List(options));
    out.insert("status".into(), PayloadValue::Str("pending_human".into()));
    out.insert(
        "boundary".into(),
        PayloadValue::Str(UI_STATE_BOUNDARY.into()),
    );
    Ok(PayloadValue::Map(out))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::governance::{AuditVerdict, GovernanceGate};
    use crate::{AgentActionDispatcher, AgentActionSpec, AxContext};
    use forma_engine::FrameEngine;
    use forma_kernel::{
        ActionIntent, EventPhase, HitlLedger, InsertPos, NodeId, ReactiveGraph, Role,
    };
    use std::cell::Cell;
    use std::rc::Rc;

    fn viewport() -> forma_layout::Size<f32> {
        forma_layout::Size {
            width: 200.0,
            height: 200.0,
        }
    }

    fn sample_tree(engine: &mut FrameEngine) -> (NodeId, NodeId) {
        let root = engine.tree.create_node();
        let a = engine.tree.create_node();
        let b = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, a, InsertPos::Append)
            .unwrap();
        engine
            .tree
            .insert_child(root, b, InsertPos::Append)
            .unwrap();
        for (id, w, h) in [(root, 100.0, 100.0), (a, 50.0, 50.0), (b, 50.0, 50.0)] {
            engine.styles.insert(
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
        assert_eq!(tools.len(), 10);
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
        engine.ax.register(b, Role::Checkbox, "接收通知").unwrap();
        let eid = engine
            .compact_snapshot()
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
        let leaf = ctx.engine.leaf_texts.get(&b).unwrap();
        assert_eq!(leaf.content, "已勾选");
        assert_eq!(ctx.engine.ax.states(b).unwrap(), AxStates::CHECKED);
    }

    #[test]
    fn patch_nodes_sets_and_clears_selection_and_expansion_bits() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        engine.ax.register(b, Role::Tab, "第一项").unwrap();
        let eid = engine
            .compact_snapshot()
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
        let states = ctx.engine.ax.states(b).unwrap();
        assert!(states.intersects(AxStates::SELECTED));
        assert!(states.intersects(AxStates::EXPANDED));
        server
            .call(&mut ctx, TOOL_PATCH_NODES, &state_patch("unselected"))
            .unwrap();
        server
            .call(&mut ctx, TOOL_PATCH_NODES, &state_patch("collapsed"))
            .unwrap();
        assert!(ctx.engine.ax.states(b).unwrap().is_empty());
    }

    #[test]
    fn patch_nodes_rejects_whole_batch_when_any_item_invalid() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        engine.ax.register(b, Role::Checkbox, "接收通知").unwrap();
        let eid = engine
            .compact_snapshot()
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
            !ctx.engine.leaf_texts.contains_key(&b),
            "整批拒绝,首条不得半生效"
        );
        assert!(ctx.engine.ax.states(b).unwrap().is_empty());
    }

    // AX-M11 §4:帧末布局后,MCP 树查询文本带交互锚点的命中矩形。
    #[test]
    fn inspect_tree_renders_hit_rect() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        engine.ax.register(b, Role::Button, "OK").unwrap();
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
        engine.ax.register(b, Role::Button, "OK").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let report = engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let snapshot = engine.compact_snapshot();
        assert_eq!(
            snapshot.render(),
            report.compact_rendered,
            "MCP 投影与帧末发布同源"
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
            assert_eq!(node_for_eid(&ctx, entry.eid), Ok(entry.node));
            assert_eq!(entry.hit_rect, Some([50, 0, 50, 50]));
        }
        assert!(node_for_eid(&ctx, snapshot.selected + 1).is_err());
        let _ = server.call(&mut ctx, TOOL_INSPECT_TREE, &map(&[]));
    }

    #[test]
    fn inspect_tree_wraps_compact_output_in_untrusted_text() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.ax.register(root, Role::Button, "OK").unwrap();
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
        engine.ax.register(root, Role::Button, "OK").unwrap();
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
        engine.ax.register(root, Role::Button, "Done").unwrap();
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
    fn inspect_node_reports_role_and_bounds_for_valid_target() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.ax.register(root, Role::Button, "OK").unwrap();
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
        engine.ax.register(b, Role::ListItem, "卡片 B").unwrap();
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
                .ax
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
        let states = ctx.engine.ax.states(b).unwrap();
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
        engine.ax.register(root, Role::List, "卡片列表").unwrap();
        engine.ax.register(b, Role::ListItem, "卡片 B").unwrap();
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
                // AX-M13 起列表容器另带语义子项数。
                assert!(
                    text.contains("\"@e1\": { role: list, name: \"卡片列表\", count: 1 }"),
                    "{text}"
                );
                assert!(
                    text.contains("\"@e2\": { role: list_item, name: \"卡片 B\" }"),
                    "{text}"
                );
                assert!(text.contains("共 2/2 节点"), "{text}");
            }
            other => panic!("untrusted_text missing: {other:?}"),
        }
        assert_eq!(node_for_eid(&ctx, 1), Ok(root));
        assert_eq!(node_for_eid(&ctx, 2), Ok(b));
        assert!(node_for_eid(&ctx, 3).is_err(), "未注册节点不是锚点");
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
        engine.ax.register(root, Role::List, "卡片列表").unwrap();
        engine.ax.register(b, Role::ListItem, "卡片 B").unwrap();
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
                    text.contains("\"@e1\": { role: list, name: \"卡片列表\", count: 1 }"),
                    "{text}"
                );
                assert!(
                    text.contains("\"@e2\": { role: list_item, name: \"卡片 B\" }"),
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
        engine.ax.register(root, Role::List, "卡片列表").unwrap();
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
        engine.ax.register(root, Role::Button, "OK").unwrap();
        engine
            .action_intents
            .insert(root, ActionIntent::Destructive);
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
        engine.ax.register(root, Role::Button, "OK").unwrap();
        engine
            .action_intents
            .insert(root, ActionIntent::Destructive);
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
            .bus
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

    #[test]
    fn query_telemetry_reports_frame_tree_and_viewport() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.ax.register(root, Role::Button, "OK").unwrap();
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
    fn audit_ergonomics_returns_violation_json() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = sample_tree(&mut engine);
        // 审计需要语义树;sample_tree 只建布局节点,这里补登记。
        engine
            .ax
            .register(root, forma_kernel::Role::Generic, "Root")
            .unwrap();
        engine
            .ax
            .register(b, forma_kernel::Role::Button, "OK")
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
        engine.colors.insert(root, [255, 0, 0, 255]);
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
        engine.backend = Box::new(CpuBackend::new(200, 200));
        let (root, _b) = sample_tree(&mut engine);
        engine.colors.insert(root, [255, 0, 0, 255]);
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

    #[test]
    fn governed_call_read_only_passes_and_audits() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _b) = sample_tree(&mut engine);
        engine.ax.register(root, Role::Button, "OK").unwrap();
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
            .bus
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
}
