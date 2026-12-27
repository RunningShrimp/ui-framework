//! 零 iframe 原生生成式 UI 渲染器:A2UI 1.0 / AG-UI JSONL / MCP Apps(`ui://`)。
//!
//! 严格按宿主 [`TrustCatalog`] 白名单解析声明式组件树(拒绝任何 `<script` / `<iframe` /
//! `javascript:` / `data:text/html` / 内联 `on*=` 事件处理器 / 未注册组件或属性),
//! 编译为 [`UiCommandV2`] 命令批次并经 [`UiCommandExecutorV2`] 物化为 `FrameEngine`
//! 原生节点,自动运行 EI-01..08 人机工学审计,破坏性动作经 [`HitlLedger`] 挂起/核销审批证明。

use std::collections::{BTreeMap, BTreeSet};

use forma_kernel::command::CommandRegistry;
use forma_kernel::{
    ActionIntent, ApprovalRequestId, AxStates, CommandId, FormaError, HitlApprovalProof,
    HitlLedger, Key, KeyChord, NodeId, ReactiveGraph, RiskTier, Role,
};
use forma_runtime::FrameEngine;
use forma_runtime::ir_schema::{
    CommandNodeId, LayoutAlign, LayoutDirection, NodeKindV2, TEXT_ROLE_DISCRIMINANTS,
};
use forma_runtime::ir_v2::{ModifierMode, UiCommandExecutorV2, UiCommandV2};
use forma_runtime::modifier::{ColorSpecV2, Insets, ModifierOp, SizeSpec};
use serde_json::Value;

use crate::audit::{ErgonomicsReport, audit};

/// 最大生成式组件树深度(防栈溢出/递归炸弹)。
pub const MAX_GENUI_DEPTH: usize = 16;
/// 单张生成式界面最大节点数(对齐 `MAX_COMPACT_NODES`,防渲染 DoS)。
pub const MAX_GENUI_NODES: usize = 150;
/// 单条 JSONL 行最大字节数(64 KiB,防载荷放大/内存 DoS)。
pub const MAX_GENUI_JSONL_LINE_BYTES: usize = 64 * 1024;
/// 单个编译器追踪的最大活跃界面数量(防内存 DoS)。
pub const MAX_GENUI_SURFACES: usize = 16;
/// 单张界面 `data_model` 最大条目数(防内存 DoS)。
pub const MAX_GENUI_DATA_MODEL_ENTRIES: usize = 256;

/// 诊断码:`EI-07` HITL 门控升级或剥离 `default_submit`。
pub const DIAG_EI07_HITL_GATED: &str = "EI07_HITL_GATED";

const BODY_TEXT_ROLE_DISCRIMINANT: u16 = 3;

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

/// 单个受信任组件规则:声明组件类型与允许的 JSON 属性白名单。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedComponentRule {
    /// 允许的组件类型。
    pub kind: GenUiComponentKind,
    /// 允许的属性名白名单。
    pub allowed_props: BTreeSet<String>,
}

impl TrustedComponentRule {
    /// 以组件类型与属性名集合构造规则。
    #[must_use]
    pub fn new(
        kind: GenUiComponentKind,
        props: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            kind,
            allowed_props: props.into_iter().map(Into::into).collect(),
        }
    }
}

/// A2UI 动作 HITL 风险升级与默认提交禁止规则(`EI-07`)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct A2uiHitlRule {
    /// 匹配的命令/动作名模式(精确匹配或以 `*` 结尾的前缀通配)。
    pub command_pattern: String,
    /// 强制最低风险分级(绝不降级节点声明的更高风险)。
    pub min_risk: RiskTier,
    /// 是否禁止 `default_submit`(命中时剥离并记录 `EI07_HITL_GATED` 诊断)。
    pub forbid_default_submit: bool,
}

impl A2uiHitlRule {
    /// 判断指定命令名是否命中本规则(大小写不敏感且忽略首尾空白)。
    #[must_use]
    pub fn matches(&self, command: &str) -> bool {
        let pat = self.command_pattern.trim().to_ascii_lowercase();
        let cmd = command.trim().to_ascii_lowercase();
        if let Some(prefix) = pat.strip_suffix('*') {
            cmd.starts_with(prefix)
        } else {
            cmd == pat
        }
    }
}

/// A2UI 编译期诊断条目(例如 `EI07_HITL_GATED`)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct A2uiDiagnostic {
    /// 稳定诊断码。
    pub code: String,
    /// 可读说明。
    pub message: String,
    /// 关联的源节点 ID(可选)。
    pub node_id: Option<String>,
}

/// A2UI → `UiCommandV2` 编译输出。
#[derive(Clone, Debug, PartialEq)]
pub struct A2uiCompileOutput {
    /// 编译生成的 `FUIC` v2 命令批次(非空树以 `Commit` 结尾)。
    pub commands: Vec<UiCommandV2>,
    /// 根节点对应的 [`CommandNodeId`]。
    pub root: CommandNodeId,
    /// 编译的节点总数。
    pub node_count: usize,
    /// 已绑定的动作元数据 `(CommandNodeId, action, effective_risk)`。
    pub actions: Vec<(CommandNodeId, String, RiskTier)>,
    /// 命中 HITL 强制审批的命令名列表(去重保序)。
    pub hitl_required_commands: Vec<String>,
    /// 编译期诊断列表。
    pub diagnostics: Vec<A2uiDiagnostic>,
}

impl A2uiCompileOutput {
    fn empty() -> Self {
        Self {
            commands: Vec::new(),
            root: CommandNodeId(0),
            node_count: 0,
            actions: Vec::new(),
            hitl_required_commands: Vec::new(),
            diagnostics: Vec::new(),
        }
    }
}

/// 宿主信任目录:控制允许的组件集合、属性白名单、命令白名单、HITL 规则与资源预算。
#[derive(Clone, Debug)]
pub struct TrustCatalog {
    allowed: BTreeSet<GenUiComponentKind>,
    allowed_props: BTreeMap<GenUiComponentKind, BTreeSet<String>>,
    allowed_commands: Option<BTreeSet<String>>,
    hitl_rules: Vec<A2uiHitlRule>,
    max_depth: usize,
    max_nodes: usize,
    max_jsonl_line_bytes: usize,
}

impl Default for TrustCatalog {
    fn default() -> Self {
        Self::default_a2ui()
    }
}

impl TrustCatalog {
    /// 构造默认 A2UI 1.0 信任目录(开放 10 个基础安全组件及其标准属性白名单)。
    #[must_use]
    pub fn default_a2ui() -> Self {
        use GenUiComponentKind as K;
        let all_kinds = [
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
        ];
        Self::with_allowed(all_kinds)
    }

    /// 以指定组件白名单构造信任目录(保留默认属性白名单、深度、节点数与行字节上限)。
    #[must_use]
    pub fn with_allowed(allowed: impl IntoIterator<Item = GenUiComponentKind>) -> Self {
        let allowed_set: BTreeSet<GenUiComponentKind> = allowed.into_iter().collect();
        let mut allowed_props = BTreeMap::new();
        for &kind in &allowed_set {
            allowed_props.insert(kind, default_props_for(kind));
        }
        Self {
            allowed: allowed_set,
            allowed_props,
            allowed_commands: None,
            hitl_rules: Vec::new(),
            max_depth: MAX_GENUI_DEPTH,
            max_nodes: MAX_GENUI_NODES,
            max_jsonl_line_bytes: MAX_GENUI_JSONL_LINE_BYTES,
        }
    }

    /// 覆盖指定组件的允许属性白名单。
    #[must_use]
    pub fn with_allowed_props(
        mut self,
        rules: impl IntoIterator<Item = TrustedComponentRule>,
    ) -> Self {
        for rule in rules {
            self.allowed.insert(rule.kind);
            self.allowed_props.insert(rule.kind, rule.allowed_props);
        }
        self
    }

    /// 启用命令/动作白名单;未在集合中的 `action`/`command` 将被拒绝(大小写不敏感)。
    #[must_use]
    pub fn with_allowed_commands(
        mut self,
        commands: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.allowed_commands = Some(
            commands
                .into_iter()
                .map(|c| c.into().trim().to_ascii_lowercase())
                .collect(),
        );
        self
    }

    /// 从 [`CommandRegistry`] 同步允许的命令白名单并为破坏性命令附加 `EI-07` HITL 规则。
    #[must_use]
    pub fn with_command_registry(mut self, registry: &CommandRegistry) -> Self {
        let tools = registry.project_agent_tools();
        let mut names = BTreeSet::new();
        for tool in tools {
            if tool.risk_tier.requires_hitl() {
                self.hitl_rules.push(A2uiHitlRule {
                    command_pattern: tool.name.clone(),
                    min_risk: RiskTier::Destructive,
                    forbid_default_submit: true,
                });
            }
            names.insert(tool.name.trim().to_ascii_lowercase());
        }
        self.allowed_commands = Some(names);
        self
    }

    /// 追加 A2UI `EI-07` HITL 风险升级与默认提交禁止规则(保留既有规则)。
    #[must_use]
    pub fn with_hitl_rules(mut self, rules: impl IntoIterator<Item = A2uiHitlRule>) -> Self {
        self.hitl_rules.extend(rules);
        self
    }

    /// 设置最大树深度预算。
    #[must_use]
    pub fn with_max_depth(mut self, max_depth: usize) -> Self {
        self.max_depth = max_depth;
        self
    }

    /// 设置单张界面最大节点数预算。
    #[must_use]
    pub fn with_max_nodes(mut self, max_nodes: usize) -> Self {
        self.max_nodes = max_nodes;
        self
    }

    /// 设置单条 JSONL 行最大字节数预算。
    #[must_use]
    pub fn with_max_jsonl_line_bytes(mut self, max_bytes: usize) -> Self {
        self.max_jsonl_line_bytes = max_bytes;
        self
    }

    /// 计算命令经 [`A2uiHitlRule`] 升格后的有效风险级别与是否禁止 `default_submit`。
    ///
    /// 绝不降级调用方声明的更高 `RiskTier`。
    #[must_use]
    pub fn effective_risk(&self, command: &str, declared: RiskTier) -> (RiskTier, bool) {
        let mut risk = declared;
        let mut forbid_default_submit = false;
        for rule in &self.hitl_rules {
            if rule.matches(command) {
                if risk_rank(rule.min_risk) > risk_rank(risk) {
                    risk = rule.min_risk;
                }
                forbid_default_submit |= rule.forbid_default_submit;
            }
        }
        (risk, forbid_default_submit)
    }

    /// 校验整棵生成式组件树并返回节点总数。
    ///
    /// # Errors
    /// 命中未授权组件、未知属性、未授权命令、缺失无障碍名(`EI-08`)、超深、
    /// 超节点预算或包含脚本/HTML 载荷时返回 [`FormaError::CapabilityDenied`]。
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
        if let Some(allowed_props) = self.allowed_props.get(&node.kind) {
            for prop in &node.raw_props {
                if !allowed_props.contains(prop) {
                    return Err(denied(format!(
                        "GenUI property `{prop}` disallowed for component `{:?}`",
                        node.kind
                    )));
                }
            }
        }
        reject_script_payload(&node.id, "id")?;
        reject_script_payload(&node.label, "label")?;
        if let Some(ref text) = node.text {
            reject_script_payload(text, "text")?;
        }
        if let Some(ref action) = node.action {
            reject_script_payload(action, "action")?;
            let normalized_action = action.trim().to_ascii_lowercase();
            if let Some(ref allowed_cmds) = self.allowed_commands
                && !allowed_cmds.contains(&normalized_action)
            {
                return Err(denied(format!(
                    "GenUI command `{action}` is not in TrustCatalog allowed_commands"
                )));
            }
        }
        let _ = resolve_ax_name(node)?;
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
    /// 可选绑定动作/命令名。
    pub action: Option<String>,
    /// 动作风险级别(`Destructive` 必须走 HITL 审批)。
    pub risk: RiskTier,
    /// 复选框选中态。
    pub checked: bool,
    /// 是否禁用。
    pub disabled: bool,
    /// 是否声明为默认回车提交(`EI-07` 下对破坏性/受控命令自动剥离)。
    pub default_submit: bool,
    /// 解析时记录的原始 JSON 属性键集合(供 `TrustCatalog::allowed_props` 校验)。
    pub raw_props: BTreeSet<String>,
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

#[derive(Clone, Debug)]
struct SurfaceState {
    uri: String,
    root_id: Option<String>,
    components: BTreeMap<String, Value>,
    data_model: BTreeMap<String, Value>,
}

/// 增量 A2UI 1.0 JSONL 流式编译器。
///
/// 支持 `createSurface`、`updateComponents`、`updateDataModel`、`deleteSurface`
/// 四类信封(兼顾单键对象与 `type` 字段形态),强制执行 `max_jsonl_line_bytes`、
/// 每界面节点上限与 [`TrustCatalog`] 白名单/EI-07/EI-08 约束。
#[derive(Clone, Debug)]
pub struct A2uiCompiler {
    catalog: TrustCatalog,
    surfaces: BTreeMap<String, SurfaceState>,
    next_id: u32,
}

impl Default for A2uiCompiler {
    fn default() -> Self {
        Self::new(TrustCatalog::default_a2ui())
    }
}

impl A2uiCompiler {
    /// 以指定 [`TrustCatalog`] 构造增量编译器。
    #[must_use]
    pub fn new(catalog: TrustCatalog) -> Self {
        Self {
            catalog,
            surfaces: BTreeMap::new(),
            next_id: 1,
        }
    }

    /// 丢弃指定界面状态并返回该界面此前是否存在。
    pub fn drop_surface(&mut self, surface_id: &str) -> bool {
        self.surfaces.remove(surface_id).is_some()
    }

    /// 当前追踪的活跃界面数量。
    #[must_use]
    pub fn surface_count(&self) -> usize {
        self.surfaces.len()
    }

    /// 编译单行 A2UI 1.0 JSONL 指令并返回 [`A2uiCompileOutput`]。
    ///
    /// # Errors
    /// 行超长、JSON 非法、消息未知、界面不存在或命中信任目录/EI-07/EI-08 违例时返回
    /// [`FormaError::CapabilityDenied`]。
    pub fn compile_line(
        &mut self,
        line_no: usize,
        jsonl_line: &str,
    ) -> Result<A2uiCompileOutput, FormaError> {
        if jsonl_line.len() > self.catalog.max_jsonl_line_bytes {
            return Err(denied(format!(
                "line {line_no}: JSONL line length {} exceeds max {} bytes",
                jsonl_line.len(),
                self.catalog.max_jsonl_line_bytes
            )));
        }
        let trimmed = jsonl_line.trim();
        if trimmed.is_empty() {
            return Err(denied(format!("line {line_no}: empty A2UI JSONL line")));
        }
        let value: Value = serde_json::from_str(trimmed)
            .map_err(|e| denied(format!("line {line_no}: invalid A2UI JSONL: {e}")))?;
        let obj = value.as_object().ok_or_else(|| {
            denied(format!(
                "line {line_no}: A2UI message must be a JSON object"
            ))
        })?;

        if let Some(payload) = obj.get("createSurface") {
            return self.handle_create_surface(line_no, payload);
        }
        if let Some(payload) = obj.get("updateComponents") {
            return self.handle_update_components(line_no, payload);
        }
        if let Some(payload) = obj.get("updateDataModel") {
            return self.handle_update_data_model(line_no, payload);
        }
        if let Some(payload) = obj.get("deleteSurface") {
            return self.handle_delete_surface(line_no, payload);
        }

        match obj.get("type").and_then(Value::as_str) {
            Some("createSurface") => self.handle_create_surface(line_no, &value),
            Some("updateComponents") => self.handle_update_components(line_no, &value),
            Some("updateDataModel") => self.handle_update_data_model(line_no, &value),
            Some("deleteSurface") => self.handle_delete_surface(line_no, &value),
            _ => Err(denied(format!(
                "line {line_no}: unsupported A2UI message type"
            ))),
        }
    }

    fn handle_create_surface(
        &mut self,
        line_no: usize,
        payload: &Value,
    ) -> Result<A2uiCompileOutput, FormaError> {
        let obj = payload.as_object().ok_or_else(|| {
            denied(format!(
                "line {line_no}: createSurface payload must be an object"
            ))
        })?;
        let surface_id = required_surface_id(line_no, obj)?;
        let uri = obj
            .get("uri")
            .and_then(Value::as_str)
            .map_or_else(|| format!("a2ui://{surface_id}"), str::to_owned);
        reject_script_payload(&uri, "uri")?;

        let existed = self.surfaces.contains_key(&surface_id);
        if !existed && self.surfaces.len() >= MAX_GENUI_SURFACES {
            return Err(denied(format!(
                "line {line_no}: active GenUI surface count reached max {MAX_GENUI_SURFACES}"
            )));
        }
        let state = SurfaceState {
            uri,
            root_id: obj.get("rootId").and_then(Value::as_str).map(str::to_owned),
            components: BTreeMap::new(),
            data_model: BTreeMap::new(),
        };
        let previous = self.surfaces.insert(surface_id.clone(), state);

        if let Some(components) = obj.get("components").and_then(Value::as_array) {
            match self.apply_components_and_compile(line_no, &surface_id, None, components) {
                Ok(out) => return Ok(out),
                Err(err) => {
                    // Roll back newly inserted or replaced surface so failed inline creation leaves no orphan.
                    match previous {
                        Some(prev) => {
                            self.surfaces.insert(surface_id, prev);
                        }
                        None => {
                            self.surfaces.remove(&surface_id);
                        }
                    }
                    return Err(err);
                }
            }
        }
        Ok(A2uiCompileOutput::empty())
    }

    fn handle_update_components(
        &mut self,
        line_no: usize,
        payload: &Value,
    ) -> Result<A2uiCompileOutput, FormaError> {
        let obj = payload.as_object().ok_or_else(|| {
            denied(format!(
                "line {line_no}: updateComponents payload must be an object"
            ))
        })?;
        let surface_id = required_surface_id(line_no, obj)?;
        let root_id_override = obj.get("rootId").and_then(Value::as_str);
        let components = obj
            .get("components")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                denied(format!(
                    "line {line_no}: updateComponents missing `components` array"
                ))
            })?;
        self.apply_components_and_compile(line_no, &surface_id, root_id_override, components)
    }

    fn apply_components_and_compile(
        &mut self,
        line_no: usize,
        surface_id: &str,
        root_id_override: Option<&str>,
        components: &[Value],
    ) -> Result<A2uiCompileOutput, FormaError> {
        if !self.surfaces.contains_key(surface_id) {
            return Err(denied(format!(
                "line {line_no}: unknown surface `{surface_id}`"
            )));
        }
        if components.len() > self.catalog.max_nodes {
            return Err(denied(format!(
                "line {line_no}: GenUI node count {} exceeds max {}",
                components.len(),
                self.catalog.max_nodes
            )));
        }

        // 先对本批全部组件做结构与预算预检,避免失败后污染表面状态。
        let mut staged: Vec<(String, Value)> = Vec::with_capacity(components.len());
        for item in components {
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| denied(format!("line {line_no}: A2UI component missing `id`")))?;
            reject_script_payload(id, "id")?;
            let parsed = parse_node_fields(item)?;
            if !self.catalog.allowed.contains(&parsed.kind) {
                return Err(denied(format!(
                    "line {line_no}: GenUI component `{:?}` disallowed by TrustCatalog",
                    parsed.kind
                )));
            }
            if let Some(allowed_props) = self.catalog.allowed_props.get(&parsed.kind) {
                for prop in &parsed.raw_props {
                    if !allowed_props.contains(prop) {
                        return Err(denied(format!(
                            "line {line_no}: GenUI property `{prop}` disallowed for component `{:?}`",
                            parsed.kind
                        )));
                    }
                }
            }
            staged.push((id.to_owned(), item.clone()));
        }

        let Some(state) = self.surfaces.get(surface_id) else {
            return Err(denied(format!(
                "line {line_no}: unknown surface `{surface_id}`"
            )));
        };
        let mut next_components = state.components.clone();
        for (id, val) in staged {
            next_components.insert(id, val);
            if next_components.len() > self.catalog.max_nodes {
                return Err(denied(format!(
                    "line {line_no}: surface `{surface_id}` node count {} exceeds max {}",
                    next_components.len(),
                    self.catalog.max_nodes
                )));
            }
        }
        let effective_root_id = root_id_override
            .map(str::to_owned)
            .or_else(|| state.root_id.clone())
            .or_else(|| {
                components
                    .first()
                    .and_then(|c| c.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .ok_or_else(|| {
                denied(format!(
                    "line {line_no}: surface `{surface_id}` missing root component id"
                ))
            })?;
        let uri = state.uri.clone();

        let root = build_flat_tree_bounded(
            &effective_root_id,
            &next_components,
            self.catalog.max_depth,
            self.catalog.max_nodes,
        )?;
        let surface = GenUiSurface {
            surface_id: surface_id.to_owned(),
            uri,
            protocol: GenUiProtocol::A2UiV1,
            root,
        };
        let out = compile_surface_to_ir(&surface, &self.catalog, self.next_id)?;
        let span = u32::try_from(out.node_count)
            .map_err(|_| denied("GenUI node count overflowed CommandNodeId space"))?;
        self.next_id = self
            .next_id
            .checked_add(span)
            .ok_or_else(|| denied("CommandNodeId space exhausted"))?;

        if let Some(state_mut) = self.surfaces.get_mut(surface_id) {
            state_mut.root_id = Some(effective_root_id);
            state_mut.components = next_components;
        }
        Ok(out)
    }

    fn handle_update_data_model(
        &mut self,
        line_no: usize,
        payload: &Value,
    ) -> Result<A2uiCompileOutput, FormaError> {
        let obj = payload.as_object().ok_or_else(|| {
            denied(format!(
                "line {line_no}: updateDataModel payload must be an object"
            ))
        })?;
        let surface_id = required_surface_id(line_no, obj)?;
        let Some(state) = self.surfaces.get_mut(&surface_id) else {
            return Err(denied(format!(
                "line {line_no}: unknown surface `{surface_id}`"
            )));
        };
        if let Some(model) = obj
            .get("dataModel")
            .or_else(|| obj.get("data"))
            .and_then(Value::as_object)
        {
            let mut new_entries = 0_usize;
            for (k, v) in model {
                reject_script_payload(k, "dataModel.key")?;
                reject_script_in_value(v, k)?;
                if !state.data_model.contains_key(k) {
                    new_entries += 1;
                }
            }
            if state.data_model.len().saturating_add(new_entries) > MAX_GENUI_DATA_MODEL_ENTRIES {
                return Err(denied(format!(
                    "line {line_no}: surface `{surface_id}` data_model entries exceed max {MAX_GENUI_DATA_MODEL_ENTRIES}"
                )));
            }
            for (k, v) in model {
                state.data_model.insert(k.clone(), v.clone());
            }
        } else if let Some(path) = obj.get("path").and_then(Value::as_str)
            && let Some(val) = obj.get("value")
        {
            reject_script_payload(path, "dataModel.path")?;
            reject_script_in_value(val, path)?;
            if !state.data_model.contains_key(path)
                && state.data_model.len() >= MAX_GENUI_DATA_MODEL_ENTRIES
            {
                return Err(denied(format!(
                    "line {line_no}: surface `{surface_id}` data_model entries exceed max {MAX_GENUI_DATA_MODEL_ENTRIES}"
                )));
            }
            state.data_model.insert(path.to_owned(), val.clone());
        }
        Ok(A2uiCompileOutput::empty())
    }

    fn handle_delete_surface(
        &mut self,
        line_no: usize,
        payload: &Value,
    ) -> Result<A2uiCompileOutput, FormaError> {
        let obj = payload.as_object().ok_or_else(|| {
            denied(format!(
                "line {line_no}: deleteSurface payload must be an object"
            ))
        })?;
        let surface_id = required_surface_id(line_no, obj)?;
        let _ = self.drop_surface(&surface_id);
        Ok(A2uiCompileOutput::empty())
    }
}

/// 将已解析的 [`GenUiSurface`] 编译为经过校验的 `UiCommandV2` 命令批次。
///
/// 10 → 7 [`NodeKindV2`] 映射:
/// - `Column` / `Row` / `Card` / `Divider` → [`NodeKindV2::View`] (`Role::Generic`)
/// - `Text` / `Badge` → [`NodeKindV2::Text`] (`Role::Text`)
/// - `Status` → [`NodeKindV2::Text`] (`Role::Status`)
/// - `Button` → [`NodeKindV2::Button`] (`Role::Button`)
/// - `Input` → [`NodeKindV2::Input`] (`Role::TextInput`)
/// - `Checkbox` → [`NodeKindV2::Checkbox`] (`Role::Checkbox`)
///
/// `NodeKindV2::Radio` 与 `NodeKindV2::Overlay` 在基线 A2UI 组件集中保留不用。
///
/// # Errors
/// 命中未授权组件、未知属性、未授权命令、缺失交互无障碍名(`EI-08`)、超预算或
/// 脚本载荷时返回 [`FormaError::CapabilityDenied`]。
pub fn compile_surface_to_ir(
    surface: &GenUiSurface,
    catalog: &TrustCatalog,
    start_id: u32,
) -> Result<A2uiCompileOutput, FormaError> {
    reject_script_payload(&surface.surface_id, "surfaceId")?;
    reject_script_payload(&surface.uri, "uri")?;
    let node_count = catalog.validate(&surface.root)?;
    let mut commands = Vec::with_capacity(node_count.saturating_mul(3).saturating_add(1));
    let mut actions = Vec::new();
    let mut hitl_required_commands: Vec<String> = Vec::new();
    let mut diagnostics = Vec::new();
    let mut next_id = start_id;

    let root = compile_node_to_ir(
        &surface.root,
        true,
        catalog,
        &mut next_id,
        &mut commands,
        &mut actions,
        &mut hitl_required_commands,
        &mut diagnostics,
    )?;
    commands.push(UiCommandV2::Commit { root });
    Ok(A2uiCompileOutput {
        commands,
        root,
        node_count,
        actions,
        hitl_required_commands,
        diagnostics,
    })
}

/// 解析 A2UI 1.0 JSON、AG-UI JSONL 事件流或 MCP Apps(`ui://`)描述符。
///
/// # Errors
/// 载荷非法、协议未知、单行超长或包含非白名单组件时返回 [`FormaError`]。
pub fn parse_genui_json(raw: &str) -> Result<GenUiSurface, FormaError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(denied("empty GenUI payload"));
    }
    if !trimmed.contains('\n') && trimmed.len() > MAX_GENUI_JSONL_LINE_BYTES {
        return Err(denied(format!(
            "GenUI payload length {} exceeds max {} bytes",
            trimmed.len(),
            MAX_GENUI_JSONL_LINE_BYTES
        )));
    }
    if trimmed.len() <= MAX_GENUI_JSONL_LINE_BYTES
        && let Ok(value) = serde_json::from_str::<Value>(trimmed)
    {
        return parse_single_doc(&value);
    }
    // AG-UI JSONL event stream: last UI snapshot wins.
    let mut last_ui: Option<Value> = None;
    for line in trimmed.lines() {
        if line.len() > MAX_GENUI_JSONL_LINE_BYTES {
            return Err(denied(format!(
                "AG-UI JSONL line length {} exceeds max {} bytes",
                line.len(),
                MAX_GENUI_JSONL_LINE_BYTES
            )));
        }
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

/// 将已解析的 [`GenUiSurface`] 编译为 [`UiCommandV2`],经 [`UiCommandExecutorV2`]
/// 渲染到 `FrameEngine` 并自动运行 EI-01..08 审计。
///
/// # Errors
/// 校验失败、命令执行失败或帧循环出错时返回 [`FormaError`]。
pub fn render_genui_surface(
    engine: &mut FrameEngine,
    graph: &ReactiveGraph,
    surface: &GenUiSurface,
    catalog: &TrustCatalog,
) -> Result<GenUiRenderOutcome, FormaError> {
    let out = compile_surface_to_ir(surface, catalog, 1)?;
    let mut exec = UiCommandExecutorV2::new();
    let root_cmd = exec.apply_batch(engine, &out.commands)?;
    let root = exec
        .node_id(root_cmd)
        .ok_or_else(|| denied("compiled root CommandNodeId missing from executor"))?;
    let mut actions = Vec::with_capacity(out.actions.len());
    for (cmd_id, action, risk) in out.actions {
        let node = exec
            .node_id(cmd_id)
            .ok_or_else(|| denied("compiled action CommandNodeId missing from executor"))?;
        actions.push(GenUiBoundAction { node, action, risk });
    }
    engine.tick(graph, root)?;
    let report = audit(engine);
    Ok(GenUiRenderOutcome {
        root,
        node_count: out.node_count,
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

fn default_props_for(kind: GenUiComponentKind) -> BTreeSet<String> {
    use GenUiComponentKind as K;
    let mut props: BTreeSet<String> = [
        "id",
        "component",
        "kind",
        "type",
        "label",
        "accessibleName",
        "children",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    match kind {
        K::Column | K::Row | K::Card | K::Divider => {}
        K::Text | K::Badge | K::Status => {
            props.insert("text".to_owned());
        }
        K::Button | K::Input => {
            for p in [
                "text",
                "action",
                "command",
                "risk",
                "disabled",
                "default_submit",
                "defaultSubmit",
            ] {
                props.insert(p.to_owned());
            }
        }
        K::Checkbox => {
            for p in ["text", "action", "command", "risk", "checked", "disabled"] {
                props.insert(p.to_owned());
            }
        }
    }
    props
}

fn risk_rank(tier: RiskTier) -> u8 {
    match tier {
        RiskTier::ReadOnly => 0,
        RiskTier::ReversibleMutation => 1,
        RiskTier::Destructive => 2,
    }
}

fn component_kind_mapping(kind: GenUiComponentKind) -> (NodeKindV2, Role, bool) {
    use GenUiComponentKind as K;
    match kind {
        K::Column | K::Row | K::Card | K::Divider => (NodeKindV2::View, Role::Generic, false),
        K::Text | K::Badge => (NodeKindV2::Text, Role::Text, false),
        K::Status => (NodeKindV2::Text, Role::Status, false),
        K::Button => (NodeKindV2::Button, Role::Button, true),
        K::Input => (NodeKindV2::Input, Role::TextInput, true),
        K::Checkbox => (NodeKindV2::Checkbox, Role::Checkbox, true),
    }
}

fn body_text_role_discriminant() -> u16 {
    TEXT_ROLE_DISCRIMINANTS
        .iter()
        .find_map(|(id, name)| (*name == "Body").then_some(*id))
        .unwrap_or(BODY_TEXT_ROLE_DISCRIMINANT)
}

fn resolve_ax_name(spec: &GenUiNode) -> Result<&str, FormaError> {
    let trimmed_label = spec.label.trim();
    if !trimmed_label.is_empty() {
        return Ok(trimmed_label);
    }
    if let Some(ref t) = spec.text {
        let trimmed_text = t.trim();
        if !trimmed_text.is_empty() {
            return Ok(trimmed_text);
        }
    }
    let (_, _, is_interactive) = component_kind_mapping(spec.kind);
    if is_interactive {
        return Err(denied(format!(
            "EI-08: interactive component `{}` ({:?}) requires non-empty label or text",
            spec.id, spec.kind
        )));
    }
    Ok("")
}

#[allow(clippy::too_many_arguments)]
fn compile_node_to_ir(
    spec: &GenUiNode,
    is_root: bool,
    catalog: &TrustCatalog,
    next_id: &mut u32,
    commands: &mut Vec<UiCommandV2>,
    actions: &mut Vec<(CommandNodeId, String, RiskTier)>,
    hitl_required_commands: &mut Vec<String>,
    diagnostics: &mut Vec<A2uiDiagnostic>,
) -> Result<CommandNodeId, FormaError> {
    use GenUiComponentKind as K;
    let id = CommandNodeId(*next_id);
    *next_id = next_id
        .checked_add(1)
        .ok_or_else(|| denied("CommandNodeId space exhausted"))?;

    let (node_kind, role, is_interactive) = component_kind_mapping(spec.kind);
    let ax_name = resolve_ax_name(spec)?;

    commands.push(UiCommandV2::CreateNode {
        id,
        kind: node_kind,
        key: Some(spec.id.clone()),
    });

    let mut ops = Vec::with_capacity(10);
    ops.push(ModifierOp::Direction(match spec.kind {
        K::Row => LayoutDirection::Row,
        _ => LayoutDirection::Column,
    }));
    ops.push(ModifierOp::Align {
        items: Some(LayoutAlign::Stretch),
        justify: None,
        align_self: None,
    });
    ops.push(ModifierOp::Gap(8.0));

    if is_root {
        ops.push(ModifierOp::Padding(Insets::all(12.0)));
        ops.push(ModifierOp::Background(ColorSpecV2::Literal([
            255, 255, 255, 255,
        ])));
    } else if spec.kind == K::Card {
        ops.push(ModifierOp::Padding(Insets::all(12.0)));
        ops.push(ModifierOp::Background(ColorSpecV2::Literal([
            244, 246, 248, 255,
        ])));
    } else if spec.kind == K::Divider {
        ops.push(ModifierOp::Height(SizeSpec::Fixed(1.0)));
        ops.push(ModifierOp::Background(ColorSpecV2::Literal([
            209, 213, 219, 255,
        ])));
    } else if is_interactive {
        ops.push(ModifierOp::MinSize {
            width: SizeSpec::Fixed(64.0),
            height: SizeSpec::Fixed(36.0),
        });
        ops.push(ModifierOp::Background(ColorSpecV2::Literal([
            17, 24, 39, 255,
        ])));
    }

    ops.push(ModifierOp::AxRole(role));
    if !ax_name.is_empty() {
        ops.push(ModifierOp::AxName(ax_name.to_owned()));
    }

    let mut states = AxStates::default();
    if spec.checked {
        states = states.union(AxStates::CHECKED);
    }
    if spec.disabled {
        states = states.union(AxStates::DISABLED);
    }
    if states != AxStates::default() {
        ops.push(ModifierOp::AxStates {
            set: states,
            clear: AxStates::default(),
        });
    }

    if let Some(ref action_name) = spec.action {
        let normalized_action = action_name.trim().to_ascii_lowercase();
        let (effective_risk, forbid_default_submit) =
            catalog.effective_risk(action_name, spec.risk);
        let requires_hitl = effective_risk.requires_hitl();
        let stripped_default_submit =
            spec.default_submit && (forbid_default_submit || requires_hitl);

        if requires_hitl {
            if !hitl_required_commands
                .iter()
                .any(|c| c.trim().to_ascii_lowercase() == normalized_action)
            {
                hitl_required_commands.push(normalized_action);
            }
            ops.push(ModifierOp::ActionIntent(ActionIntent::Destructive));
            let msg = if stripped_default_submit {
                format!(
                    "command `{action_name}` escalated/gated for HITL and default_submit stripped"
                )
            } else {
                format!("command `{action_name}` requires human HITL approval before execution")
            };
            diagnostics.push(A2uiDiagnostic {
                code: DIAG_EI07_HITL_GATED.to_owned(),
                message: msg,
                node_id: Some(spec.id.clone()),
            });
        } else if stripped_default_submit {
            diagnostics.push(A2uiDiagnostic {
                code: DIAG_EI07_HITL_GATED.to_owned(),
                message: format!("default_submit stripped for gated command `{action_name}`"),
                node_id: Some(spec.id.clone()),
            });
        } else if spec.default_submit {
            ops.push(ModifierOp::Shortcut {
                chord: KeyChord {
                    primary: false,
                    shift: false,
                    alt: false,
                    key: Key::Enter,
                },
                command: CommandId::from_name(action_name),
            });
        }

        ops.push(ModifierOp::AgentAction {
            name: action_name.clone(),
            description: ax_name.to_owned(),
            risk: effective_risk,
        });
        actions.push((id, action_name.clone(), effective_risk));
    }

    commands.push(UiCommandV2::SetModifiers {
        id,
        mode: ModifierMode::Replace,
        ops,
    });

    let text_content = spec
        .text
        .as_deref()
        .filter(|t| !t.is_empty())
        .or((!spec.label.is_empty()).then_some(spec.label.as_str()));
    if matches!(
        spec.kind,
        K::Text | K::Badge | K::Status | K::Button | K::Input | K::Checkbox
    ) && let Some(content) = text_content
    {
        commands.push(UiCommandV2::SetText {
            id,
            text: content.to_owned(),
            role_discriminant: body_text_role_discriminant(),
            multiline: false,
        });
    }

    for child in &spec.children {
        let child_id = compile_node_to_ir(
            child,
            false,
            catalog,
            next_id,
            commands,
            actions,
            hitl_required_commands,
            diagnostics,
        )?;
        commands.push(UiCommandV2::InsertChild {
            parent: id,
            child: child_id,
            index: None,
        });
    }

    Ok(id)
}

fn required_surface_id(
    line_no: usize,
    obj: &serde_json::Map<String, Value>,
) -> Result<String, FormaError> {
    let surface_id = obj
        .get("surfaceId")
        .or_else(|| obj.get("surface_id"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| denied(format!("line {line_no}: missing `surfaceId`")))?;
    reject_script_payload(surface_id, "surfaceId")?;
    Ok(surface_id.to_owned())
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
    reject_script_payload(&surface_id, "surfaceId")?;
    reject_script_payload(&uri, "uri")?;
    let root = if let Some(root_val) = obj.get("root") {
        let mut count = 0_usize;
        parse_node_bounded(root_val, 1, MAX_GENUI_DEPTH, MAX_GENUI_NODES, &mut count)?
    } else if let (Some(root_id), Some(components)) = (
        obj.get("rootId").and_then(Value::as_str),
        obj.get("components").and_then(Value::as_array),
    ) {
        let mut map = BTreeMap::new();
        for item in components {
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| denied("A2UI flat component missing `id`"))?;
            map.insert(id.to_owned(), item.clone());
        }
        build_flat_tree_bounded(root_id, &map, MAX_GENUI_DEPTH, MAX_GENUI_NODES)?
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

fn build_flat_tree_bounded(
    root_id: &str,
    map: &BTreeMap<String, Value>,
    max_depth: usize,
    max_nodes: usize,
) -> Result<GenUiNode, FormaError> {
    let mut visiting = BTreeSet::new();
    let mut count = 0_usize;
    resolve_flat_node(
        root_id,
        map,
        &mut visiting,
        1,
        max_depth,
        max_nodes,
        &mut count,
    )
}

fn resolve_flat_node(
    id: &str,
    map: &BTreeMap<String, Value>,
    visiting: &mut BTreeSet<String>,
    depth: usize,
    max_depth: usize,
    max_nodes: usize,
    count: &mut usize,
) -> Result<GenUiNode, FormaError> {
    if depth > max_depth {
        return Err(denied(format!(
            "A2UI flat component graph depth {depth} exceeds max {max_depth}"
        )));
    }
    *count += 1;
    if *count > max_nodes {
        return Err(denied(format!(
            "A2UI flat component graph node count {} exceeds max {max_nodes}",
            *count
        )));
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
                node.children.push(resolve_flat_node(
                    cid,
                    map,
                    visiting,
                    depth + 1,
                    max_depth,
                    max_nodes,
                    count,
                )?);
            } else {
                node.children.push(parse_node_bounded(
                    c,
                    depth + 1,
                    max_depth,
                    max_nodes,
                    count,
                )?);
            }
        }
    }
    visiting.remove(id);
    Ok(node)
}

fn parse_node_bounded(
    value: &Value,
    depth: usize,
    max_depth: usize,
    max_nodes: usize,
    count: &mut usize,
) -> Result<GenUiNode, FormaError> {
    if depth > max_depth {
        return Err(denied(format!(
            "GenUI tree depth {depth} exceeds max {max_depth}"
        )));
    }
    *count += 1;
    if *count > max_nodes {
        return Err(denied(format!(
            "GenUI node count {} exceeds max {max_nodes}",
            *count
        )));
    }
    let mut node = parse_node_fields(value)?;
    if let Some(children) = value.get("children").and_then(Value::as_array) {
        for child in children {
            node.children.push(parse_node_bounded(
                child,
                depth + 1,
                max_depth,
                max_nodes,
                count,
            )?);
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
    let action = obj
        .get("action")
        .or_else(|| obj.get("command"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let risk = match obj.get("risk") {
        None | Some(Value::Null) => RiskTier::ReadOnly,
        Some(Value::String(raw_risk)) => match raw_risk.trim().to_ascii_lowercase().as_str() {
            "readonly" | "read_only" => RiskTier::ReadOnly,
            "reversible" | "reversible_mutation" | "state_mutating" => RiskTier::ReversibleMutation,
            "destructive" => RiskTier::Destructive,
            other => {
                return Err(denied(format!(
                    "GenUI node `{id}` has unknown risk tier `{other}`"
                )));
            }
        },
        Some(other) => {
            return Err(denied(format!(
                "GenUI node `{id}` risk tier must be a string, got `{other}`"
            )));
        }
    };
    let checked = obj.get("checked").and_then(Value::as_bool).unwrap_or(false);
    let disabled = obj
        .get("disabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let default_submit = obj
        .get("default_submit")
        .or_else(|| obj.get("defaultSubmit"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let raw_props = obj.keys().cloned().collect();
    Ok(GenUiNode {
        id,
        kind,
        label,
        text,
        action,
        risk,
        checked,
        disabled,
        default_submit,
        raw_props,
        children: Vec::new(),
    })
}

fn reject_script_in_value(value: &Value, field: &str) -> Result<(), FormaError> {
    match value {
        Value::String(s) => reject_script_payload(s, field),
        Value::Array(items) => {
            for item in items {
                reject_script_in_value(item, field)?;
            }
            Ok(())
        }
        Value::Object(map) => {
            for (k, v) in map {
                reject_script_payload(k, field)?;
                reject_script_in_value(v, k)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

const DANGEROUS_TAGS: &[&str] = &[
    "<script", "<iframe", "<svg", "<object", "<embed", "<link", "<style",
];

const DANGEROUS_SCHEMES: &[&str] = &[
    "javascript:",
    "vbscript:",
    "data:text/html",
    "data:image/svg+xml",
    "data:text/javascript",
    "data:application/xhtml+xml",
];

const DANGEROUS_EVENT_ATTRS: &[&str] = &[
    "onabort",
    "onanimationend",
    "onanimationstart",
    "onauxclick",
    "onbeforeinput",
    "onblur",
    "oncancel",
    "oncanplay",
    "onchange",
    "onclick",
    "oncontextmenu",
    "oncopy",
    "oncut",
    "ondblclick",
    "ondrag",
    "ondrop",
    "onerror",
    "onfocus",
    "onfocusin",
    "onfocusout",
    "oninput",
    "oninvalid",
    "onkeydown",
    "onkeypress",
    "onkeyup",
    "onload",
    "onloadeddata",
    "onloadedmetadata",
    "onmousedown",
    "onmouseenter",
    "onmouseleave",
    "onmousemove",
    "onmouseout",
    "onmouseover",
    "onmouseup",
    "onpaste",
    "onpointerdown",
    "onpointerenter",
    "onpointerleave",
    "onpointermove",
    "onpointerover",
    "onpointerup",
    "onreset",
    "onresize",
    "onscroll",
    "onselect",
    "onselectionchange",
    "onsubmit",
    "ontoggle",
    "ontouchend",
    "ontouchmove",
    "ontouchstart",
    "ontransitionend",
    "onwheel",
];

fn is_zero_width_or_bidi(c: char) -> bool {
    matches!(
        c,
        '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{feff}'
    )
}

/// 单遍解码常见命名与数字 HTML 实体(防 `&#x6a;avascript:` / `&lt;script&gt;` 绕过)。
fn decode_html_entities_once(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let mut consumed = 0_usize;
        let decoded = if let Some(hex_body) = after
            .strip_prefix("#x")
            .or_else(|| after.strip_prefix("#X"))
        {
            let digits_len = hex_body
                .bytes()
                .take(8)
                .take_while(u8::is_ascii_hexdigit)
                .count();
            if digits_len > 0 {
                let has_semi = hex_body.as_bytes().get(digits_len) == Some(&b';');
                let ch = u32::from_str_radix(&hex_body[..digits_len], 16)
                    .ok()
                    .and_then(char::from_u32);
                ch.inspect(|_| {
                    consumed = 2 + digits_len + usize::from(has_semi);
                })
            } else {
                None
            }
        } else if let Some(dec_body) = after.strip_prefix('#') {
            let digits_len = dec_body
                .bytes()
                .take(8)
                .take_while(u8::is_ascii_digit)
                .count();
            if digits_len > 0 {
                let has_semi = dec_body.as_bytes().get(digits_len) == Some(&b';');
                let ch = dec_body[..digits_len]
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32);
                ch.inspect(|_| {
                    consumed = 1 + digits_len + usize::from(has_semi);
                })
            } else {
                None
            }
        } else {
            let bytes = after.as_bytes();
            let named: &[(&[u8], char)] = &[
                (b"lt;", '<'),
                (b"gt;", '>'),
                (b"amp;", '&'),
                (b"quot;", '"'),
                (b"apos;", '\''),
                (b"colon;", ':'),
                (b"tab;", '\t'),
                (b"newline;", '\n'),
            ];
            named.iter().find_map(|(pat, ch)| {
                bytes
                    .get(..pat.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(pat))
                    .then(|| {
                        consumed = pat.len();
                        *ch
                    })
            })
        };

        if let Some(ch) = decoded {
            out.push(ch);
            rest = &after[consumed..];
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn decode_html_entities(input: &str) -> String {
    let mut cur = decode_html_entities_once(input);
    for _ in 0..2 {
        let next = decode_html_entities_once(&cur);
        if next == cur {
            break;
        }
        cur = next;
    }
    cur
}

fn normalize_for_security_scan(raw: &str) -> (String, String) {
    let decoded = decode_html_entities(raw);
    let mut cleaned = String::with_capacity(decoded.len());
    let mut compact = String::with_capacity(decoded.len());
    for c in decoded.chars() {
        if is_zero_width_or_bidi(c) {
            continue;
        }
        let lc = c.to_ascii_lowercase();
        cleaned.push(lc);
        if !(lc.is_ascii_control() || lc.is_ascii_whitespace()) {
            compact.push(lc);
        }
    }
    (cleaned, compact)
}

fn reject_script_payload(raw: &str, field: &str) -> Result<(), FormaError> {
    let (cleaned, compact) = normalize_for_security_scan(raw);
    if DANGEROUS_TAGS.iter().any(|tag| compact.contains(tag))
        || DANGEROUS_SCHEMES
            .iter()
            .any(|scheme| compact.contains(scheme))
        || contains_inline_event_handler(&cleaned)
    {
        return Err(denied(format!(
            "GenUI field `{field}` contains forbidden HTML/script payload"
        )));
    }
    Ok(())
}

/// 检测内联 HTML 事件处理器:在 `<...>` 标签上下文内拦截任意 `on[a-z]+=`,
/// 标签外仅拦截已知 DOM 事件属性(避免误杀 `online=yes` / `only=true` / `one=1`)。
fn contains_inline_event_handler(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    let mut in_tag = false;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            in_tag = true;
            i += 1;
            continue;
        }
        if bytes[i] == b'>' {
            in_tag = false;
            i += 1;
            continue;
        }
        let prev_is_ident = i > 0 && bytes[i - 1].is_ascii_alphanumeric();
        if !prev_is_ident && i + 3 < bytes.len() && bytes[i] == b'o' && bytes[i + 1] == b'n' {
            let mut j = i + 2;
            while j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                j += 1;
            }
            if j > i + 2 {
                let mut k = j;
                while k < bytes.len()
                    && (bytes[k].is_ascii_whitespace() || bytes[k].is_ascii_control())
                {
                    k += 1;
                }
                if k < bytes.len() && bytes[k] == b'=' {
                    let attr = &lower[i..j];
                    if in_tag || DANGEROUS_EVENT_ATTRS.contains(&attr) {
                        return true;
                    }
                }
            }
        }
        i += 1;
    }
    false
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
    use forma_layout::Size;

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

    #[test]
    fn a2ui_compiles_surface_to_ui_command_v2_and_executes() {
        let mut compiler = A2uiCompiler::new(TrustCatalog::default_a2ui());
        let create = r#"{"createSurface":{"surfaceId":"s1"}}"#;
        let _ = compiler.compile_line(1, create).unwrap();
        let update = r#"{"updateComponents":{"surfaceId":"s1","rootId":"root","components":[
            {"id":"root","component":"Column","children":["t1","b1"]},
            {"id":"t1","component":"Text","text":"System healthy"},
            {"id":"b1","component":"Button","label":"Refresh","action":"system.refresh","risk":"read_only"}
        ]}}"#;
        let out = compiler.compile_line(2, update).unwrap();
        assert!(!out.commands.is_empty());
        assert_eq!(out.node_count, 3);
        assert!(out.hitl_required_commands.is_empty());

        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 360.0,
            height: 240.0,
        });
        let mut exec = UiCommandExecutorV2::new();
        let root_cmd = exec.apply_batch(&mut engine, &out.commands).unwrap();
        let root = exec.node_id(root_cmd).unwrap();
        engine.tick(&graph, root).unwrap();
        let report = audit(&engine);
        assert!(
            report.violations.is_empty(),
            "unexpected violations: {:?}",
            report.violations
        );
    }

    #[test]
    fn a2ui_rejects_oversized_line_unknown_prop_html_and_budget_breach() {
        let mut compiler =
            A2uiCompiler::new(TrustCatalog::default_a2ui().with_allowed_commands(["allowed.cmd"]));
        // (a) Line > 64 KiB
        let big = "a".repeat(MAX_GENUI_JSONL_LINE_BYTES + 1);
        assert!(matches!(
            compiler.compile_line(1, &big),
            Err(FormaError::CapabilityDenied { .. })
        ));

        // (b) Unknown prop "onclick"
        let _ = compiler
            .compile_line(2, r#"{"createSurface":{"surfaceId":"s_prop"}}"#)
            .unwrap();
        let onclick = r#"{"updateComponents":{"surfaceId":"s_prop","rootId":"b","components":[
            {"id":"b","component":"Button","label":"Click","onclick":"alert(1)"}
        ]}}"#;
        assert!(matches!(
            compiler.compile_line(3, onclick),
            Err(FormaError::CapabilityDenied { .. })
        ));

        // (c) Expanded HTML/script filter
        for payload in [
            "<iframe src='https://evil.example'></iframe>",
            "data:text/html,<svg onload=alert(1)>",
            "javascript:alert(1)",
            "<script>alert(1)</script>",
            "hello onerror=alert(1)",
        ] {
            let mut c = A2uiCompiler::new(TrustCatalog::default_a2ui());
            let _ = c
                .compile_line(1, r#"{"createSurface":{"surfaceId":"s_xss"}}"#)
                .unwrap();
            let msg = format!(
                r#"{{"updateComponents":{{"surfaceId":"s_xss","rootId":"t","components":[{{"id":"t","component":"Text","text":"{payload}"}}]}}}}"#
            );
            assert!(
                matches!(
                    c.compile_line(2, &msg),
                    Err(FormaError::CapabilityDenied { .. })
                ),
                "expected payload to be rejected: {payload}"
            );
        }

        // (d) 151 nodes (> MAX_GENUI_NODES = 150)
        assert_eq!(MAX_GENUI_NODES, 150);
        let mut children = Vec::with_capacity(MAX_GENUI_NODES);
        let mut comps = Vec::with_capacity(MAX_GENUI_NODES + 1);
        for i in 0..MAX_GENUI_NODES {
            let id = format!("t{i}");
            children.push(format!(r#""{id}""#));
            comps.push(format!(
                r#"{{"id":"{id}","component":"Text","text":"item {i}"}}"#
            ));
        }
        comps.push(format!(
            r#"{{"id":"r","component":"Column","children":[{}]}}"#,
            children.join(",")
        ));
        let too_many = format!(
            r#"{{"updateComponents":{{"surfaceId":"s_many","rootId":"r","components":[{}]}}}}"#,
            comps.join(",")
        );
        let mut c_many = A2uiCompiler::new(TrustCatalog::default_a2ui());
        let _ = c_many
            .compile_line(1, r#"{"createSurface":{"surfaceId":"s_many"}}"#)
            .unwrap();
        assert!(matches!(
            c_many.compile_line(2, &too_many),
            Err(FormaError::CapabilityDenied { .. })
        ));

        // (e) Depth 17 (> MAX_GENUI_DEPTH = 16)
        let mut depth_comps = Vec::with_capacity(17);
        for d in 0..17 {
            if d < 16 {
                depth_comps.push(format!(
                    r#"{{"id":"d{d}","component":"Column","children":["d{}"]}}"#,
                    d + 1
                ));
            } else {
                depth_comps.push(format!(
                    r#"{{"id":"d{d}","component":"Text","text":"deep"}}"#
                ));
            }
        }
        let too_deep = format!(
            r#"{{"updateComponents":{{"surfaceId":"s_deep","rootId":"d0","components":[{}]}}}}"#,
            depth_comps.join(",")
        );
        let mut c_deep = A2uiCompiler::new(TrustCatalog::default_a2ui());
        let _ = c_deep
            .compile_line(1, r#"{"createSurface":{"surfaceId":"s_deep"}}"#)
            .unwrap();
        assert!(matches!(
            c_deep.compile_line(2, &too_deep),
            Err(FormaError::CapabilityDenied { .. })
        ));

        // (f) Unregistered command when allowed_commands is enforced
        let _ = compiler
            .compile_line(4, r#"{"createSurface":{"surfaceId":"s_cmd"}}"#)
            .unwrap();
        let bad_cmd = r#"{"updateComponents":{"surfaceId":"s_cmd","rootId":"b","components":[
            {"id":"b","component":"Button","label":"Run","action":"evil.exec"}
        ]}}"#;
        assert!(matches!(
            compiler.compile_line(5, bad_cmd),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }

    #[test]
    fn a2ui_rejects_nameless_interactive_button_ei08() {
        let mut compiler = A2uiCompiler::new(TrustCatalog::default_a2ui());
        let _ = compiler
            .compile_line(1, r#"{"createSurface":{"surfaceId":"s_ei08"}}"#)
            .unwrap();
        let nameless = r#"{"updateComponents":{"surfaceId":"s_ei08","rootId":"btn_1","components":[
            {"id":"btn_1","component":"Button","label":"","text":"","action":"noop"}
        ]}}"#;
        let err = compiler.compile_line(2, nameless).unwrap_err();
        match err {
            FormaError::CapabilityDenied { reason, .. } => {
                assert!(
                    reason.contains("EI-08"),
                    "expected EI-08 in error: {reason}"
                );
            }
            other => panic!("expected CapabilityDenied, got {other:?}"),
        }
    }

    #[test]
    fn a2ui_destructive_command_strips_default_submit_and_requires_hitl_ei07() {
        let catalog = TrustCatalog::default_a2ui().with_hitl_rules([A2uiHitlRule {
            command_pattern: "node.restart".to_owned(),
            min_risk: RiskTier::Destructive,
            forbid_default_submit: true,
        }]);
        let mut compiler = A2uiCompiler::new(catalog.clone());
        let _ = compiler
            .compile_line(1, r#"{"createSurface":{"surfaceId":"s_ei07"}}"#)
            .unwrap();
        let update = r#"{"updateComponents":{"surfaceId":"s_ei07","rootId":"r","components":[
            {"id":"r","component":"Column","children":["b"]},
            {"id":"b","component":"Button","label":"Restart Node","action":"node.restart","risk":"read_only","default_submit":true}
        ]}}"#;
        let out = compiler.compile_line(2, update).unwrap();
        assert_eq!(out.hitl_required_commands, vec!["node.restart".to_owned()]);
        assert!(
            out.diagnostics.iter().any(|d| d.code == "EI07_HITL_GATED"),
            "expected EI07_HITL_GATED diagnostic, got {:?}",
            out.diagnostics
        );
        let has_destructive_intent = out.commands.iter().any(|cmd| match cmd {
            UiCommandV2::SetModifiers { ops, .. } => ops
                .iter()
                .any(|op| matches!(op, ModifierOp::ActionIntent(ActionIntent::Destructive))),
            _ => false,
        });
        assert!(has_destructive_intent, "expected ActionIntent::Destructive");
        let has_confirm_shortcut = out.commands.iter().any(|cmd| match cmd {
            UiCommandV2::SetModifiers { ops, .. } => ops.iter().any(|op| {
                matches!(
                    op,
                    ModifierOp::Shortcut { chord, .. }
                        if matches!(chord.key, forma_kernel::Key::Enter | forma_kernel::Key::Space)
                )
            }),
            _ => false,
        });
        assert!(
            !has_confirm_shortcut,
            "default_submit Enter/Space shortcut must be stripped"
        );

        let surface = parse_genui_json(
            r#"{"surfaceId":"s_ei07","rootId":"r","components":[
                {"id":"r","component":"Column","children":["b"]},
                {"id":"b","component":"Button","label":"Restart Node","action":"node.restart","risk":"read_only","default_submit":true}
            ]}"#,
        )
        .unwrap();
        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 360.0,
            height: 240.0,
        });
        let outcome = render_genui_surface(&mut engine, &graph, &surface, &catalog).unwrap();
        assert_eq!(outcome.actions.len(), 1);
        assert_eq!(outcome.actions[0].risk, RiskTier::Destructive);

        let mut hitl = HitlLedger::new();
        let decision = invoke_genui_action(&outcome.actions[0], &mut hitl, None).unwrap();
        let GenUiActionDecision::PendingApproval { request_id, .. } = decision else {
            panic!("expected PendingApproval without HITL proof");
        };
        let proof = hitl.confirm(request_id, InputSource::Human).unwrap();
        let executed = invoke_genui_action(&outcome.actions[0], &mut hitl, Some(proof)).unwrap();
        assert_eq!(
            executed,
            GenUiActionDecision::Executed {
                action: "node.restart".to_owned()
            }
        );
    }

    #[test]
    fn a2ui_hitl_rule_matches_case_and_whitespace_variants() {
        let catalog = TrustCatalog::default_a2ui()
            .with_allowed_commands(["node.restart", "admin.delete"])
            .with_hitl_rules([
                A2uiHitlRule {
                    command_pattern: "node.restart".to_owned(),
                    min_risk: RiskTier::Destructive,
                    forbid_default_submit: true,
                },
                A2uiHitlRule {
                    command_pattern: "admin.*".to_owned(),
                    min_risk: RiskTier::Destructive,
                    forbid_default_submit: true,
                },
            ]);
        for variant in [
            "NODE.RESTART",
            "Node.Restart",
            " node.restart ",
            "ADMIN.delete",
        ] {
            let mut compiler = A2uiCompiler::new(catalog.clone());
            let _ = compiler
                .compile_line(1, r#"{"createSurface":{"surfaceId":"s_case"}}"#)
                .unwrap();
            let update = format!(
                r#"{{"updateComponents":{{"surfaceId":"s_case","rootId":"b","components":[
                    {{"id":"b","component":"Button","label":"Execute","action":"{variant}","risk":"read_only","default_submit":true}}
                ]}}}}"#
            );
            let out = compiler.compile_line(2, &update).unwrap();
            assert_eq!(
                out.hitl_required_commands,
                vec![variant.trim().to_ascii_lowercase()],
                "expected HITL escalation for {variant:?}"
            );
            assert!(
                out.diagnostics
                    .iter()
                    .any(|d| d.code == DIAG_EI07_HITL_GATED),
                "expected EI07_HITL_GATED for {variant:?}"
            );
            let has_destructive = out.commands.iter().any(|cmd| match cmd {
                UiCommandV2::SetModifiers { ops, .. } => ops
                    .iter()
                    .any(|op| matches!(op, ModifierOp::ActionIntent(ActionIntent::Destructive))),
                _ => false,
            });
            assert!(
                has_destructive,
                "expected Destructive intent for {variant:?}"
            );
            let has_confirm_shortcut = out.commands.iter().any(|cmd| match cmd {
                UiCommandV2::SetModifiers { ops, .. } => ops.iter().any(|op| {
                    matches!(
                        op,
                        ModifierOp::Shortcut { chord, .. }
                            if matches!(chord.key, Key::Enter | Key::Space)
                    )
                }),
                _ => false,
            });
            assert!(
                !has_confirm_shortcut,
                "expected default_submit stripped for {variant:?}"
            );
        }
    }

    #[test]
    fn a2ui_risk_tier_normalizes_and_fails_closed_on_unknown() {
        for raw_risk in ["DESTRUCTIVE", " destructive "] {
            let doc = format!(
                r#"{{"surfaceId":"s_r","root":{{"id":"b","kind":"Button","label":"Go","action":"op","risk":"{raw_risk}"}}}}"#
            );
            let surface = parse_genui_json(&doc).unwrap();
            assert_eq!(surface.root.risk, RiskTier::Destructive);
        }
        let rev_doc = r#"{"surfaceId":"s_rev","root":{"id":"b","kind":"Button","label":"Go","action":"op","risk":"state_mutating"}}"#;
        assert_eq!(
            parse_genui_json(rev_doc).unwrap().root.risk,
            RiskTier::ReversibleMutation
        );
        let unknown_doc = r#"{"surfaceId":"s_u","root":{"id":"b","kind":"Button","label":"Go","action":"op","risk":"unknown_tier"}}"#;
        assert!(matches!(
            parse_genui_json(unknown_doc),
            Err(FormaError::CapabilityDenied { .. })
        ));
        let non_string_doc = r#"{"surfaceId":"s_n","root":{"id":"b","kind":"Button","label":"Go","action":"op","risk":42}}"#;
        assert!(matches!(
            parse_genui_json(non_string_doc),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }

    #[test]
    fn a2ui_script_filter_blocks_obfuscated_payloads_and_allows_benign_text() {
        let payloads = [
            "<svg>",
            "<object data='evil'></object>",
            "<embed src='evil'>",
            "<link rel='stylesheet' href='x'>",
            "<style>body{}</style>",
            "vbscript:msgbox(1)",
            "data:image/svg+xml,<svg/>",
            "data:text/javascript,alert(1)",
            "data:application/xhtml+xml,x",
            "java\tscript:alert(1)",
            "< script>alert(1)</script>",
            "&#x6a;avascript:alert(1)",
            "&lt;script&gt;alert(1)&lt;/script&gt;",
            "java\u{200b}script:alert(1)",
            "&amp;lt;script&amp;gt;",
            "<div oncustom=alert(1)>",
            "click onclick=alert(1)",
        ];
        for payload in payloads {
            assert!(
                matches!(
                    reject_script_payload(payload, "text"),
                    Err(FormaError::CapabilityDenied { .. })
                ),
                "expected payload to be rejected: {payload:?}"
            );
        }
        // Benign text containing `on*=` words outside tags must NOT be rejected.
        let benign = "online=yes, only=true, one=1";
        assert!(reject_script_payload(benign, "text").is_ok());
        let mut compiler = A2uiCompiler::new(TrustCatalog::default_a2ui());
        let _ = compiler
            .compile_line(1, r#"{"createSurface":{"surfaceId":"s_ok"}}"#)
            .unwrap();
        let update = format!(
            r#"{{"updateComponents":{{"surfaceId":"s_ok","rootId":"t","components":[{{"id":"t","component":"Text","text":"{benign}"}}]}}}}"#
        );
        assert!(compiler.compile_line(2, &update).is_ok());
    }

    #[test]
    fn a2ui_rejects_oversized_single_doc_and_nested_inline_child_bomb() {
        // Single-doc JSON > 64 KiB rejected BEFORE serde_json parse.
        let big_text = "x".repeat(MAX_GENUI_JSONL_LINE_BYTES);
        let big_doc =
            format!(r#"{{"surfaceId":"s","root":{{"id":"t","kind":"Text","text":"{big_text}"}}}}"#);
        assert!(matches!(
            parse_genui_json(&big_doc),
            Err(FormaError::CapabilityDenied { .. })
        ));

        // Deeply nested inline child bomb inside flat `components`.
        let mut inline_bomb = r#"{"id":"leaf","kind":"Text","text":"boom"}"#.to_owned();
        for i in 0..17 {
            inline_bomb =
                format!(r#"{{"id":"in_{i}","kind":"Column","children":[{inline_bomb}]}}"#);
        }
        let flat_bomb = format!(
            r#"{{"surfaceId":"s_bomb","rootId":"r","components":[{{"id":"r","kind":"Column","children":[{inline_bomb}]}}]}}"#
        );
        assert!(matches!(
            parse_genui_json(&flat_bomb),
            Err(FormaError::CapabilityDenied { .. })
        ));

        // > MAX_GENUI_NODES inline children inside flat `components`.
        let inline_many: Vec<String> = (0..MAX_GENUI_NODES)
            .map(|i| format!(r#"{{"id":"m{i}","kind":"Text","text":"x"}}"#))
            .collect();
        let flat_many = format!(
            r#"{{"surfaceId":"s_many_inline","rootId":"r","components":[{{"id":"r","kind":"Column","children":[{}]}}]}}"#,
            inline_many.join(",")
        );
        assert!(matches!(
            parse_genui_json(&flat_many),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }

    #[test]
    fn a2ui_rejects_script_payloads_in_surface_id_uri_and_data_model_keys() {
        // surfaceId in parse_genui_json
        let bad_sid =
            r#"{"surfaceId":"<script>x</script>","root":{"id":"t","kind":"Text","text":"ok"}}"#;
        assert!(matches!(
            parse_genui_json(bad_sid),
            Err(FormaError::CapabilityDenied { .. })
        ));
        // uri in parse_genui_json
        let bad_uri = r#"{"surfaceId":"ok","uri":"javascript:alert(1)","root":{"id":"t","kind":"Text","text":"ok"}}"#;
        assert!(matches!(
            parse_genui_json(bad_uri),
            Err(FormaError::CapabilityDenied { .. })
        ));
        // Direct struct passed to compile_surface_to_ir
        let forged = GenUiSurface {
            surface_id: "ok".to_owned(),
            uri: "data:text/html,<svg>".to_owned(),
            protocol: GenUiProtocol::McpAppResource,
            root: GenUiNode {
                id: "t".to_owned(),
                kind: GenUiComponentKind::Text,
                label: "hi".to_owned(),
                text: Some("hi".to_owned()),
                action: None,
                risk: RiskTier::ReadOnly,
                checked: false,
                disabled: false,
                default_submit: false,
                raw_props: BTreeSet::new(),
                children: Vec::new(),
            },
        };
        assert!(matches!(
            compile_surface_to_ir(&forged, &TrustCatalog::default_a2ui(), 1),
            Err(FormaError::CapabilityDenied { .. })
        ));
        // dataModel key and path in handle_update_data_model
        let mut compiler = A2uiCompiler::new(TrustCatalog::default_a2ui());
        let _ = compiler
            .compile_line(1, r#"{"createSurface":{"surfaceId":"s_dm"}}"#)
            .unwrap();
        let bad_dm_key = r#"{"updateDataModel":{"surfaceId":"s_dm","dataModel":{"<svg>":"safe"}}}"#;
        assert!(matches!(
            compiler.compile_line(2, bad_dm_key),
            Err(FormaError::CapabilityDenied { .. })
        ));
        let bad_dm_path = r#"{"updateDataModel":{"surfaceId":"s_dm","path":"javascript:alert(1)","value":"safe"}}"#;
        assert!(matches!(
            compiler.compile_line(3, bad_dm_path),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }

    #[test]
    fn a2ui_entity_decoder_handles_utf8_ampersand_flood_in_linear_time() {
        // Each "&aaaaaaaa中" is 12 bytes with byte index 10 inside 3-byte UTF-8 '中'.
        // 4,500 repetitions = 54,000 bytes (< 64 KiB cap); must finish linearly with zero panic/error.
        let flood = "&aaaaaaaa中".repeat(4_500);
        assert!(flood.len() < MAX_GENUI_JSONL_LINE_BYTES);
        assert!(reject_script_payload(&flood, "text").is_ok());
    }

    #[test]
    fn a2ui_enforces_surface_and_data_model_caps_and_allows_updates_at_cap() {
        let mut compiler = A2uiCompiler::new(TrustCatalog::default_a2ui());
        for i in 0..MAX_GENUI_SURFACES {
            let line = format!(r#"{{"createSurface":{{"surfaceId":"s_{i}"}}}}"#);
            assert!(compiler.compile_line(i + 1, &line).is_ok());
        }
        assert_eq!(compiler.surface_count(), MAX_GENUI_SURFACES);

        // New surface past cap must fail closed.
        let overflow = r#"{"createSurface":{"surfaceId":"s_overflow"}}"#;
        assert!(matches!(
            compiler.compile_line(MAX_GENUI_SURFACES + 1, overflow),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert_eq!(compiler.surface_count(), MAX_GENUI_SURFACES);

        // Updating an existing surface id at cap must remain allowed.
        let replace_existing = r#"{"createSurface":{"surfaceId":"s_0"}}"#;
        assert!(
            compiler
                .compile_line(MAX_GENUI_SURFACES + 2, replace_existing)
                .is_ok()
        );

        // Fill data_model to cap on s_0.
        for i in 0..MAX_GENUI_DATA_MODEL_ENTRIES {
            let line = format!(
                r#"{{"updateDataModel":{{"surfaceId":"s_0","path":"k_{i}","value":"v_{i}"}}}}"#
            );
            assert!(compiler.compile_line(i + 100, &line).is_ok());
        }

        // Updating an existing key at cap must succeed.
        let update_existing =
            r#"{"updateDataModel":{"surfaceId":"s_0","path":"k_0","value":"updated"}}"#;
        assert!(compiler.compile_line(900, update_existing).is_ok());
        let update_existing_map =
            r#"{"updateDataModel":{"surfaceId":"s_0","dataModel":{"k_1":"updated_map"}}}"#;
        assert!(compiler.compile_line(901, update_existing_map).is_ok());

        // Inserting a new key past cap must fail closed for both path and object forms.
        let overflow_path = r#"{"updateDataModel":{"surfaceId":"s_0","path":"k_new","value":"x"}}"#;
        assert!(matches!(
            compiler.compile_line(902, overflow_path),
            Err(FormaError::CapabilityDenied { .. })
        ));
        let overflow_map =
            r#"{"updateDataModel":{"surfaceId":"s_0","dataModel":{"k_0":"ok","k_extra":"nope"}}}"#;
        assert!(matches!(
            compiler.compile_line(903, overflow_map),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }

    #[test]
    fn a2ui_create_surface_leaves_no_orphan_on_invalid_inline_components() {
        let mut compiler = A2uiCompiler::new(TrustCatalog::default_a2ui());
        let bad = r#"{"createSurface":{"surfaceId":"s_bad","components":[{"id":"x","component":"ScriptTag","label":"bad"}]}}"#;
        assert!(matches!(
            compiler.compile_line(1, bad),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert_eq!(compiler.surface_count(), 0);
    }

    #[test]
    fn trust_catalog_with_hitl_rules_preserves_command_registry_rules() {
        use forma_kernel::command::{CommandContext, CommandHandler, CommandOutcome, CommandSpec};

        struct NoopHandler;
        impl CommandHandler for NoopHandler {
            fn execute(&mut self, _ctx: &CommandContext) -> Result<CommandOutcome, FormaError> {
                Ok(CommandOutcome::Done(forma_kernel::PayloadValue::Str(
                    "ok".into(),
                )))
            }
        }

        let mut reg = CommandRegistry::new();
        reg.register(
            CommandSpec {
                id: CommandId::from_name("db.drop"),
                name: "db.drop".to_owned(),
                title: "Drop DB".to_owned(),
                description: "Drops database".to_owned(),
                input_schema: None,
                category: None,
                shortcut: None,
                risk_tier: RiskTier::Destructive,
                enabled: None,
                disabled_reason: None,
                supports_undo: false,
            },
            NoopHandler,
        )
        .unwrap();

        let catalog = TrustCatalog::default_a2ui()
            .with_command_registry(&reg)
            .with_hitl_rules([A2uiHitlRule {
                command_pattern: "deploy.prod".to_owned(),
                min_risk: RiskTier::Destructive,
                forbid_default_submit: true,
            }]);

        assert_eq!(
            catalog.effective_risk("db.drop", RiskTier::ReadOnly),
            (RiskTier::Destructive, true)
        );
        assert_eq!(
            catalog.effective_risk("deploy.prod", RiskTier::ReadOnly),
            (RiskTier::Destructive, true)
        );
    }
}
