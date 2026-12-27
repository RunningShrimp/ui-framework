//! 零 iframe 原生生成式 UI 渲染器:A2UI 1.0 / AG-UI JSONL / MCP Apps(`ui://`)。
//!
//! 严格按宿主 [`TrustCatalog`] 白名单解析声明式组件树(拒绝任何 `<script` / `javascript:` /
//! 未注册组件),直接物化为 `FrameEngine` 原生节点,自动运行 EI-01..08 人机工学审计,
//! 破坏性动作经 [`HitlLedger`] 挂起/核销审批证明。

use std::collections::{BTreeMap, BTreeSet};

use forma_kernel::{
    ActionIntent, ApprovalRequestId, AxStates, FormaError, HitlApprovalProof, HitlLedger,
    InsertPos, NodeId, ReactiveGraph, RiskTier, Role,
};
use forma_layout::{
    AlignItems, Dimension, Display, FlexDirection, LengthPercentage, Rect, Size, Style,
};
use forma_runtime::FrameEngine;
use serde_json::Value;

use crate::audit::{ErgonomicsReport, audit};

/// 最大生成式组件树深度(防栈溢出/递归炸弹)。
pub const MAX_GENUI_DEPTH: usize = 16;
/// 单张生成式界面最大节点数(防渲染 DoS)。
pub const MAX_GENUI_NODES: usize = 128;

/// 生成式 UI 协议来源。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GenUiProtocol {
    /// A2UI 1.0 声明式 JSON。
    A2UiV1,
    /// AG-UI JSONL 事件流。
    AgUiEvent,
    /// MCP Apps `ui://` 资源描述符。
    McpAppResource,
}

/// 宿主白名单允许的原生安全组件类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Ord, PartialOrd, Hash)]
pub enum GenUiComponentKind {
    /// 纵向容器。
    Column,
    /// 横向容器。
    Row,
    /// 卡片容器。
    Card,
    /// 静态文本。
    Text,
    /// 可点击按钮。
    Button,
    /// 状态徽章。
    Badge,
    /// 文本输入框。
    Input,
    /// 复选框。
    Checkbox,
    /// 分割线。
    Divider,
    /// 非打断式状态条。
    Status,
}

impl GenUiComponentKind {
    fn parse(raw: &str) -> Result<Self, FormaError> {
        match raw.to_ascii_lowercase().as_str() {
            "column" | "vstack" => Ok(Self::Column),
            "row" | "hstack" => Ok(Self::Row),
            "card" => Ok(Self::Card),
            "text" | "label" => Ok(Self::Text),
            "button" => Ok(Self::Button),
            "badge" => Ok(Self::Badge),
            "input" | "textfield" | "text_input" => Ok(Self::Input),
            "checkbox" => Ok(Self::Checkbox),
            "divider" => Ok(Self::Divider),
            "status" => Ok(Self::Status),
            other => Err(denied(format!(
                "GenUI component `{other}` is not in TrustCatalog"
            ))),
        }
    }
}

/// 宿主信任目录:控制允许的组件集合、最大深度与最大节点预算。
#[derive(Clone, Debug)]
pub struct TrustCatalog {
    allowed: BTreeSet<GenUiComponentKind>,
    max_depth: usize,
    max_nodes: usize,
}

impl Default for TrustCatalog {
    fn default() -> Self {
        use GenUiComponentKind as K;
        Self {
            allowed: [
                K::Column,
                K::Row,
                K::Card,
                K::Text,
                K::Button,
                K::Badge,
                K::Input,
                K::Checkbox,
                K::Divider,
                K::Status,
            ]
            .into_iter()
            .collect(),
            max_depth: MAX_GENUI_DEPTH,
            max_nodes: MAX_GENUI_NODES,
        }
    }
}

impl TrustCatalog {
    /// 以指定组件白名单构造信任目录(保留默认深度与节点上限)。
    #[must_use]
    pub fn with_allowed(allowed: impl IntoIterator<Item = GenUiComponentKind>) -> Self {
        Self {
            allowed: allowed.into_iter().collect(),
            max_depth: MAX_GENUI_DEPTH,
            max_nodes: MAX_GENUI_NODES,
        }
    }

    /// 校验整棵生成式组件树并返回节点总数。
    ///
    /// # Errors
    /// 命中未授权组件、超深、超节点预算或包含脚本载荷时返回 [`FormaError::CapabilityDenied`]。
    pub fn validate(&self, root: &GenUiNode) -> Result<usize, FormaError> {
        let mut count = 0_usize;
        self.validate_node(root, 1, &mut count)?;
        Ok(count)
    }

    fn validate_node(
        &self,
        node: &GenUiNode,
        depth: usize,
        count: &mut usize,
    ) -> Result<(), FormaError> {
        if depth > self.max_depth {
            return Err(denied(format!(
                "GenUI tree depth {depth} exceeds max {}",
                self.max_depth
            )));
        }
        *count += 1;
        if *count > self.max_nodes {
            return Err(denied(format!(
                "GenUI node count {} exceeds max {}",
                *count, self.max_nodes
            )));
        }
        if !self.allowed.contains(&node.kind) {
            return Err(denied(format!(
                "GenUI component `{:?}` disallowed by TrustCatalog",
                node.kind
            )));
        }
        reject_script_payload(&node.label, "label")?;
        if let Some(ref text) = node.text {
            reject_script_payload(text, "text")?;
        }
        if let Some(ref action) = node.action {
            reject_script_payload(action, "action")?;
        }
        for child in &node.children {
            self.validate_node(child, depth + 1, count)?;
        }
        Ok(())
    }
}

/// 单个声明式生成式 UI 节点。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenUiNode {
    /// 节点标识。
    pub id: String,
    /// 组件类型。
    pub kind: GenUiComponentKind,
    /// 可读标签/无障碍名。
    pub label: String,
    /// 可选正文文本。
    pub text: Option<String>,
    /// 可选绑定动作名。
    pub action: Option<String>,
    /// 动作风险级别(`Destructive` 必须走 HITL 审批)。
    pub risk: RiskTier,
    /// 复选框选中态。
    pub checked: bool,
    /// 是否禁用。
    pub disabled: bool,
    /// 子节点列表。
    pub children: Vec<GenUiNode>,
}

/// 解析后的生成式界面描述符。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenUiSurface {
    /// 界面唯一标识。
    pub surface_id: String,
    /// 资源 URI(如 `ui://...` 或 `a2ui://...`)。
    pub uri: String,
    /// 原始协议类型。
    pub protocol: GenUiProtocol,
    /// 根节点。
    pub root: GenUiNode,
}

/// 已物化的生成式动作绑定元数据。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenUiBoundAction {
    /// 绑定的内核节点句柄。
    pub node: NodeId,
    /// 动作名。
    pub action: String,
    /// 风险分级。
    pub risk: RiskTier,
}

/// 生成式 UI 物化与自动体检结果。
#[derive(Clone, Debug)]
pub struct GenUiRenderOutcome {
    /// 生成的根节点。
    pub root: NodeId,
    /// 物化节点总数。
    pub node_count: usize,
    /// 绑定的交互动作列表。
    pub actions: Vec<GenUiBoundAction>,
    /// 自动执行的 EI-01..08 与 APCA 审计报告。
    pub audit: ErgonomicsReport,
    /// 来源资源 URI。
    pub uri: String,
}

/// 生成式 UI 动作调用裁决结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GenUiActionDecision {
    /// 已获准执行(只读/可逆或已核销一次性 HITL 证明)。
    Executed {
        /// 动作名。
        action: String,
    },
    /// 破坏性动作已挂起等待人类批准。
    PendingApproval {
        /// HITL 审批请求 ID。
        request_id: ApprovalRequestId,
        /// 动作名。
        action: String,
    },
}

/// 解析 A2UI 1.0 JSON、AG-UI JSONL 事件流或 MCP Apps(`ui://`)描述符。
///
/// # Errors
/// 载荷非法、协议未知或包含非白名单组件时返回 [`FormaError`]。
pub fn parse_genui_json(raw: &str) -> Result<GenUiSurface, FormaError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(denied("empty GenUI payload"));
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return parse_single_doc(&value);
    }
    // AG-UI JSONL event stream: last UI snapshot wins.
    let mut last_ui: Option<Value> = None;
    for line in trimmed.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let event: Value = serde_json::from_str(line)
            .map_err(|e| denied(format!("invalid AG-UI JSONL line: {e}")))?;
        match event.get("type").and_then(Value::as_str) {
            Some("STATE_SNAPSHOT") => {
                if let Some(ui) = event.get("snapshot").and_then(|s| s.get("ui")) {
                    last_ui = Some(ui.clone());
                }
            }
            Some("CUSTOM") => {
                if event.get("name").and_then(Value::as_str) == Some("forma/ui")
                    && let Some(val) = event.get("value")
                {
                    last_ui = Some(val.clone());
                }
            }
            _ => {}
        }
    }
    let Some(ui) = last_ui else {
        return Err(denied("AG-UI stream contained no UI snapshot"));
    };
    let mut surface = parse_single_doc(&ui)?;
    surface.protocol = GenUiProtocol::AgUiEvent;
    Ok(surface)
}

/// 将已解析的 [`GenUiSurface`] 原生渲染到 `FrameEngine` 并自动运行 EI-01..08 审计。
///
/// # Errors
/// 校验失败、节点创建失败或帧循环出错时返回 [`FormaError`]。
pub fn render_genui_surface(
    engine: &mut FrameEngine,
    graph: &ReactiveGraph,
    surface: &GenUiSurface,
    catalog: &TrustCatalog,
) -> Result<GenUiRenderOutcome, FormaError> {
    let node_count = catalog.validate(&surface.root)?;
    let mut actions = Vec::new();
    let root = materialize_node(engine, &surface.root, true, &mut actions)?;
    engine.tick(graph, root)?;
    let report = audit(engine);
    Ok(GenUiRenderOutcome {
        root,
        node_count,
        actions,
        audit: report,
        uri: surface.uri.clone(),
    })
}

/// 调用已绑定的生成式动作:`Destructive` 动作必须经 [`HitlLedger`] 核销人类审批证明。
///
/// # Errors
/// 审批证明缺失不匹配、重放或台账满员时返回 [`FormaError`]。
pub fn invoke_genui_action(
    action: &GenUiBoundAction,
    hitl: &mut HitlLedger,
    proof: Option<HitlApprovalProof>,
) -> Result<GenUiActionDecision, FormaError> {
    if action.risk.requires_hitl() {
        if let Some(p) = proof {
            if p.tool() != action.action {
                return Err(FormaError::HitlApprovalRequired {
                    tool: action.action.clone(),
                });
            }
            hitl.redeem(&p)?;
            return Ok(GenUiActionDecision::Executed {
                action: action.action.clone(),
            });
        }
        let request_id = hitl.request_approval(&action.action)?;
        return Ok(GenUiActionDecision::PendingApproval {
            request_id,
            action: action.action.clone(),
        });
    }
    Ok(GenUiActionDecision::Executed {
        action: action.action.clone(),
    })
}

fn parse_single_doc(value: &Value) -> Result<GenUiSurface, FormaError> {
    let obj = value
        .as_object()
        .ok_or_else(|| denied("GenUI document must be a JSON object"))?;
    let uri_opt = obj.get("uri").and_then(Value::as_str);
    let surface_id = obj
        .get("surfaceId")
        .or_else(|| obj.get("surface_id"))
        .and_then(Value::as_str)
        .unwrap_or("genui-surface")
        .to_owned();
    let (protocol, uri) = if let Some(u) = uri_opt {
        (GenUiProtocol::McpAppResource, u.to_owned())
    } else {
        (GenUiProtocol::A2UiV1, format!("a2ui://{surface_id}"))
    };
    let root = if let Some(root_val) = obj.get("root") {
        parse_node(root_val)?
    } else if let (Some(root_id), Some(components)) = (
        obj.get("rootId").and_then(Value::as_str),
        obj.get("components").and_then(Value::as_array),
    ) {
        build_flat_tree(root_id, components)?
    } else {
        return Err(denied(
            "GenUI document missing `root` or `rootId`+`components`",
        ));
    };
    Ok(GenUiSurface {
        surface_id,
        uri,
        protocol,
        root,
    })
}

fn build_flat_tree(root_id: &str, components: &[Value]) -> Result<GenUiNode, FormaError> {
    let mut map: BTreeMap<String, Value> = BTreeMap::new();
    for item in components {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| denied("A2UI flat component missing `id`"))?;
        map.insert(id.to_owned(), item.clone());
    }
    let mut visiting = BTreeSet::new();
    resolve_flat_node(root_id, &map, &mut visiting, 1)
}

fn resolve_flat_node(
    id: &str,
    map: &BTreeMap<String, Value>,
    visiting: &mut BTreeSet<String>,
    depth: usize,
) -> Result<GenUiNode, FormaError> {
    if depth > MAX_GENUI_DEPTH {
        return Err(denied("A2UI flat component graph exceeds max depth"));
    }
    if !visiting.insert(id.to_owned()) {
        return Err(denied(format!("A2UI flat component cycle at `{id}`")));
    }
    let raw = map
        .get(id)
        .ok_or_else(|| denied(format!("A2UI missing component `{id}`")))?;
    let mut node = parse_node_fields(raw)?;
    if let Some(child_ids) = raw.get("children").and_then(Value::as_array) {
        for c in child_ids {
            if let Some(cid) = c.as_str() {
                node.children
                    .push(resolve_flat_node(cid, map, visiting, depth + 1)?);
            } else {
                node.children.push(parse_node(c)?);
            }
        }
    }
    visiting.remove(id);
    Ok(node)
}

fn parse_node(value: &Value) -> Result<GenUiNode, FormaError> {
    let mut node = parse_node_fields(value)?;
    if let Some(children) = value.get("children").and_then(Value::as_array) {
        for child in children {
            node.children.push(parse_node(child)?);
        }
    }
    Ok(node)
}

fn parse_node_fields(value: &Value) -> Result<GenUiNode, FormaError> {
    let obj = value
        .as_object()
        .ok_or_else(|| denied("GenUI node must be a JSON object"))?;
    let raw_kind = obj
        .get("component")
        .or_else(|| obj.get("kind"))
        .or_else(|| obj.get("type"))
        .and_then(Value::as_str)
        .ok_or_else(|| denied("GenUI node missing component kind"))?;
    let kind = GenUiComponentKind::parse(raw_kind)?;
    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("node")
        .to_owned();
    let label = obj
        .get("label")
        .or_else(|| obj.get("accessibleName"))
        .or_else(|| obj.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let text = obj.get("text").and_then(Value::as_str).map(str::to_owned);
    let action = obj.get("action").and_then(Value::as_str).map(str::to_owned);
    let risk = match obj.get("risk").and_then(Value::as_str) {
        Some("destructive") | Some("Destructive") => RiskTier::Destructive,
        Some("reversible") | Some("reversible_mutation") | Some("ReversibleMutation") => {
            RiskTier::ReversibleMutation
        }
        _ => RiskTier::ReadOnly,
    };
    let checked = obj.get("checked").and_then(Value::as_bool).unwrap_or(false);
    let disabled = obj
        .get("disabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(GenUiNode {
        id,
        kind,
        label,
        text,
        action,
        risk,
        checked,
        disabled,
        children: Vec::new(),
    })
}

fn materialize_node(
    engine: &mut FrameEngine,
    spec: &GenUiNode,
    is_root: bool,
    actions: &mut Vec<GenUiBoundAction>,
) -> Result<NodeId, FormaError> {
    use GenUiComponentKind as K;
    let node = engine.create_node();
    let (role, is_interactive) = match spec.kind {
        K::Column | K::Row | K::Card | K::Divider => (Role::Generic, false),
        K::Text | K::Badge => (Role::Text, false),
        K::Status => (Role::Status, false),
        K::Button => (Role::Button, true),
        K::Input => (Role::TextInput, true),
        K::Checkbox => (Role::Checkbox, true),
    };
    let mut style = Style {
        display: Display::Flex,
        flex_direction: match spec.kind {
            K::Row => FlexDirection::Row,
            _ => FlexDirection::Column,
        },
        align_items: Some(AlignItems::Stretch),
        gap: Size {
            width: LengthPercentage::length(8.0),
            height: LengthPercentage::length(8.0),
        },
        ..Style::default()
    };
    if is_root {
        let vp = engine.viewport();
        style.size = Size {
            width: Dimension::length(vp.width),
            height: Dimension::length(vp.height),
        };
        style.padding = Rect {
            top: LengthPercentage::length(12.0),
            right: LengthPercentage::length(12.0),
            bottom: LengthPercentage::length(12.0),
            left: LengthPercentage::length(12.0),
        };
        engine.set_color(node, [255, 255, 255, 255]);
    } else if spec.kind == K::Card {
        style.padding = Rect {
            top: LengthPercentage::length(12.0),
            right: LengthPercentage::length(12.0),
            bottom: LengthPercentage::length(12.0),
            left: LengthPercentage::length(12.0),
        };
        engine.set_color(node, [244, 246, 248, 255]);
    } else if spec.kind == K::Divider {
        style.size.height = Dimension::length(1.0);
        engine.set_color(node, [209, 213, 219, 255]);
    } else if is_interactive {
        style.min_size = Size {
            width: Dimension::length(64.0),
            height: Dimension::length(36.0),
        };
        engine.set_color(node, [17, 24, 39, 255]);
    }
    engine.set_style(node, style)?;

    let ax_name = if !spec.label.is_empty() {
        spec.label.as_str()
    } else if let Some(ref t) = spec.text
        && !t.is_empty()
    {
        t.as_str()
    } else {
        spec.id.as_str()
    };
    engine.register_ax(node, role, ax_name)?;
    let mut states = AxStates::default();
    if spec.checked {
        states = states.union(AxStates::CHECKED);
    }
    if spec.disabled {
        states = states.union(AxStates::DISABLED);
    }
    if states != AxStates::default() {
        engine.set_ax_states(node, states)?;
    }
    if spec.risk == RiskTier::Destructive {
        engine.set_action_intent(node, Some(ActionIntent::Destructive))?;
    }

    let text_content = spec
        .text
        .as_deref()
        .or((!spec.label.is_empty()).then_some(spec.label.as_str()));
    if matches!(
        spec.kind,
        K::Text | K::Badge | K::Status | K::Button | K::Input | K::Checkbox
    ) && let Some(content) = text_content
    {
        engine.set_leaf_text(node, content, 14.0, 400, None);
    }

    if let Some(ref action_name) = spec.action {
        actions.push(GenUiBoundAction {
            node,
            action: action_name.clone(),
            risk: spec.risk,
        });
    }

    for child in &spec.children {
        let child_id = materialize_node(engine, child, false, actions)?;
        engine.insert_child(node, child_id, InsertPos::Append)?;
    }
    Ok(node)
}

fn reject_script_payload(raw: &str, field: &str) -> Result<(), FormaError> {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("<script") || lower.contains("javascript:") {
        return Err(denied(format!(
            "GenUI field `{field}` contains forbidden script payload"
        )));
    }
    Ok(())
}

fn denied(reason: impl Into<String>) -> FormaError {
    FormaError::CapabilityDenied {
        extension: "genui".into(),
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_kernel::InputSource;

    use super::*;

    #[test]
    fn parses_a2ui_flat_components_and_renders_with_clean_audit() {
        let json = r#"{
            "version": "1.0",
            "surfaceId": "confirm-card",
            "rootId": "r",
            "components": [
                {"id": "r", "component": "Card", "children": ["t", "b"]},
                {"id": "t", "component": "Text", "text": "Ready to deploy"},
                {"id": "b", "component": "Button", "label": "Deploy", "action": "deploy", "risk": "reversible"}
            ]
        }"#;
        let surface = parse_genui_json(json).unwrap();
        assert_eq!(surface.protocol, GenUiProtocol::A2UiV1);
        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 360.0,
            height: 240.0,
        });
        let outcome =
            render_genui_surface(&mut engine, &graph, &surface, &TrustCatalog::default()).unwrap();
        assert_eq!(outcome.node_count, 3);
        assert_eq!(outcome.actions.len(), 1);
        assert!(
            outcome.audit.violations.is_empty(),
            "unexpected violations: {:?}",
            outcome.audit.violations
        );
    }

    #[test]
    fn parses_ag_ui_jsonl_and_mcp_app_uri() {
        let stream = concat!(
            r#"{"type":"TEXT_MESSAGE_START","messageId":"m1"}"#,
            "\n",
            r#"{"type":"STATE_SNAPSHOT","snapshot":{"ui":{"uri":"ui://demo/panel","root":{"id":"c","kind":"Column","children":[{"id":"s","kind":"Status","text":"Healthy"}]}}}}"#
        );
        let surface = parse_genui_json(stream).unwrap();
        assert_eq!(surface.protocol, GenUiProtocol::AgUiEvent);
        assert_eq!(surface.uri, "ui://demo/panel");
        assert_eq!(surface.root.children[0].kind, GenUiComponentKind::Status);
    }

    #[test]
    fn rejects_untrusted_components_and_script_payloads() {
        let iframe = r#"{"version":"1.0","root":{"id":"x","kind":"Iframe","label":"evil"}}"#;
        assert!(matches!(
            parse_genui_json(iframe),
            Err(FormaError::CapabilityDenied { .. })
        ));
        let script = r#"{"version":"1.0","root":{"id":"t","kind":"Text","text":"<script>alert(1)</script>"}}"#;
        let surface = parse_genui_json(script).unwrap();
        assert!(matches!(
            TrustCatalog::default().validate(&surface.root),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }

    #[test]
    fn destructive_genui_action_requires_human_hitl_approval() {
        let action = GenUiBoundAction {
            node: NodeId {
                index: 1,
                generation: 0,
            },
            action: "delete_all".to_owned(),
            risk: RiskTier::Destructive,
        };
        let mut hitl = HitlLedger::new();
        let decision = invoke_genui_action(&action, &mut hitl, None).unwrap();
        let GenUiActionDecision::PendingApproval { request_id, .. } = decision else {
            panic!("expected pending approval");
        };
        let proof = hitl.confirm(request_id, InputSource::Human).unwrap();
        let executed = invoke_genui_action(&action, &mut hitl, Some(proof)).unwrap();
        assert_eq!(
            executed,
            GenUiActionDecision::Executed {
                action: "delete_all".to_owned()
            }
        );
    }
}
