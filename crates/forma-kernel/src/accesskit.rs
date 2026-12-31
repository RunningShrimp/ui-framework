//! 内核无障碍语义树:渲染树、AccessKit 与 MCP `@eN` 的同源镜像(P7 语义同步域)。
//!
//! 出处:core-engine §4.1 P2 行 L267(新建交互节点必须通过 `Role` + 非空
//! `AccessibleName` 校验)、§4.1 P7 行 L272(`DIRTY_SEMANTICS` 时生成增量
//! `AccessKit::TreeUpdate` 与 MCP `@eN` Diff)、§4.3 L292(`NodeId` 为三方
//! 唯一真相源)。本模块只维护内核侧数据模型、校验与变更暂存;真正桥接
//! UIA/NSAccessibility/AT-SPI2 的 `accesskit` crate 适配器属于 L1
//! `forma-shell`(单向扩展子系统,见 ADR-001),内核保持零外部依赖。
//!
//! 设计要点:
//! - 键即 [`NodeId`](crate::id::NodeId)(含代际),槽位复用时旧句柄天然失效,
//!   与 [`tree`](crate::tree) 的生命周期约束一致;
//! - 增量暂存(`changed`/`removed`)按 `NodeId` 去重,天然以注册量上界,
//!   无需额外护栏常量,亦不存在静默淘汰;
//! - [`TreeUpdate`] 为纯 owned 结构(Flat Rust for Agents:公共 API 不返回
//!   借用、不暴露 `<'a>` 迭代器)。

use crate::error::FormaError;
use crate::events::ActionIntent;
use crate::extension::Rect;
use crate::id::NodeId;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// 语义角色(core-engine §4.1 P2;ADR-002 语义原语层强制绑定项之一)。
///
/// 闭集枚举:内核只认机器可校验的最小角色集;平台专属角色映射由 L1
/// `forma-shell` 完成。交互角色决定 P2 非空名校验是否强制。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Role {
    /// 可激活控件(点击/回车触发动作)。
    Button,
    /// 单行文本录入。
    TextInput,
    /// 二态开关。
    Switch,
    /// 复选框。
    Checkbox,
    /// 单选项。
    Radio,
    /// 超链接。
    Link,
    /// 数值滑杆。
    Slider,
    /// 页签。
    Tab,
    /// 页签面板。
    TabPanel,
    /// 模态对话框(焦点容器,非叶子交互)。
    Dialog,
    /// 图片。
    Image,
    /// 静态文本。
    Text,
    /// 标题。
    Heading,
    /// 列表容器。
    List,
    /// 列表项。
    ListItem,
    /// 导航容器。
    Navigation,
    /// 无语义纯容器。
    Generic,
    /// 进度指示器(ADR-021)。
    ProgressBar,
    /// 实时告警或重要提示(ADR-021)。
    Alert,
    /// 弹出或下拉菜单容器(ADR-021)。
    Menu,
    /// 菜单命令项(ADR-021)。
    MenuItem,
    /// 层级树容器(ADR-021)。
    Tree,
    /// 二维数据网格/表格容器(ADR-021)。
    Grid,
    /// 可输入检索下拉组合框(ADR-021)。
    ComboBox,
    /// 悬停或聚焦说明气泡(ADR-021)。
    Tooltip,
    /// 页签列表容器(ADR-021)。
    TabList,
    /// 非打断式状态条/状态播报区(ADR-021)。
    Status,
}

impl Role {
    /// 是否为交互角色:P2 相位校验(`Role` + 非空 `AccessibleName`)仅对
    /// 交互角色强制(core-engine §4.1 P2 L267)。
    pub fn is_interactive(self) -> bool {
        matches!(
            self,
            Role::Button
                | Role::TextInput
                | Role::Switch
                | Role::Checkbox
                | Role::Radio
                | Role::Link
                | Role::Slider
                | Role::Tab
                | Role::MenuItem
                | Role::ComboBox
        )
    }

    /// 是否为语义容器角色(`listbox` / `option` / `navigation` / `tab_panel` / `dialog` / ADR-021 扩展)。
    pub fn is_semantic_container(self) -> bool {
        matches!(
            self,
            Role::List
                | Role::ListItem
                | Role::Navigation
                | Role::TabPanel
                | Role::Dialog
                | Role::Menu
                | Role::Tree
                | Role::Grid
                | Role::TabList
                | Role::Alert
                | Role::Status
                | Role::Tooltip
                | Role::ProgressBar
        )
    }
}

/// 语义锚点过滤(core-engine §6.3.1 / AX-M19):交互角色、语义标题或语义容器。
#[must_use]
pub fn is_anchor(role: Role) -> bool {
    role.is_interactive() || role == Role::Heading || role.is_semantic_container()
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Role::Button => "button",
            Role::TextInput => "text_input",
            Role::Switch => "switch",
            Role::Checkbox => "checkbox",
            Role::Radio => "radio",
            Role::Link => "link",
            Role::Slider => "slider",
            Role::Tab => "tab",
            Role::TabPanel => "tab_panel",
            Role::Dialog => "dialog",
            Role::Image => "image",
            Role::Text => "text",
            Role::Heading => "heading",
            Role::List => "listbox",
            Role::ListItem => "option",
            Role::Navigation => "navigation",
            Role::Generic => "generic",
            Role::ProgressBar => "progress_bar",
            Role::Alert => "alert",
            Role::Menu => "menu",
            Role::MenuItem => "menu_item",
            Role::Tree => "tree",
            Role::Grid => "grid",
            Role::ComboBox => "combobox",
            Role::Tooltip => "tooltip",
            Role::TabList => "tab_list",
            Role::Status => "status",
        };
        f.write_str(text)
    }
}

/// 节点级无障碍状态位掩码(手工位定义,内核零依赖约定与 [`DirtyFlags`](crate::DirtyFlags) 同法)。
///
/// 仅收录跨平台共识状态;平台专属状态由 L1 适配器自行翻译。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub struct AxStates(u16);

impl AxStates {
    /// 焦点位于该节点。
    pub const FOCUSED: AxStates = AxStates(1 << 0);
    /// 节点被禁用,不可交互。
    pub const DISABLED: AxStates = AxStates(1 << 1);
    /// 选中态为"是"(Checkbox/Switch/Radio)。
    pub const CHECKED: AxStates = AxStates(1 << 2);
    /// 可折叠容器处于展开态。
    pub const EXPANDED: AxStates = AxStates(1 << 3);
    /// 节点在集合中被选中(Tab/ListItem)。
    pub const SELECTED: AxStates = AxStates(1 << 4);
    /// 表单校验必填。
    pub const REQUIRED: AxStates = AxStates(1 << 5);
    /// 只读(可见但不可改写)。
    pub const READONLY: AxStates = AxStates(1 << 6);
    /// 容器允许多选。
    pub const MULTISELECTABLE: AxStates = AxStates(1 << 7);
    /// 表单校验未通过(ADR-021)。
    pub const INVALID: AxStates = AxStates(1 << 8);
    /// 节点正处于异步处理/加载忙态(ADR-021)。
    pub const BUSY: AxStates = AxStates(1 << 9);
    /// 切换按钮处于按下态(ADR-021)。
    pub const PRESSED: AxStates = AxStates(1 << 10);
    /// 三态选择控件处于不确定态(ADR-021)。
    pub const INDETERMINATE: AxStates = AxStates(1 << 11);
    /// 触发器关联弹层菜单/对话框(ADR-021)。
    pub const HAS_POPUP: AxStates = AxStates(1 << 12);
    /// 模态隔离容器(ADR-021)。
    pub const MODAL: AxStates = AxStates(1 << 13);

    /// 组合多个状态位。
    pub const fn union(self, other: AxStates) -> AxStates {
        AxStates(self.0 | other.0)
    }

    /// 移除状态位。
    pub const fn minus(self, other: AxStates) -> AxStates {
        AxStates(self.0 & !other.0)
    }

    /// 是否包含任一给定状态位。
    pub const fn intersects(self, other: AxStates) -> bool {
        self.0 & other.0 != 0
    }

    /// 是否为空(无任何状态置位)。
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 原始位值(供增量 Diff 比较与遥测)。
    pub const fn bits(self) -> u16 {
        self.0
    }
}

impl fmt::Display for AxStates {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        let named = [
            (Self::FOCUSED, "focused"),
            (Self::DISABLED, "disabled"),
            (Self::CHECKED, "checked"),
            (Self::EXPANDED, "expanded"),
            (Self::SELECTED, "selected"),
            (Self::REQUIRED, "required"),
            (Self::READONLY, "readonly"),
            (Self::MULTISELECTABLE, "multiselectable"),
            (Self::INVALID, "invalid"),
            (Self::BUSY, "busy"),
            (Self::PRESSED, "pressed"),
            (Self::INDETERMINATE, "indeterminate"),
            (Self::HAS_POPUP, "has_popup"),
            (Self::MODAL, "modal"),
        ];
        for (bit, label) in named {
            if self.intersects(bit) {
                if !first {
                    f.write_str("|")?;
                }
                f.write_str(label)?;
                first = false;
            }
        }
        if first {
            f.write_str("-")?;
        }
        Ok(())
    }
}

/// 单节点语义条目(内核侧镜像,不含绘制信息;rect 为 f32 故只实现
/// `PartialEq`,ADR-010)。
#[derive(Clone, Debug, PartialEq)]
pub struct AxEntry {
    /// 语义角色。
    pub role: Role,
    /// 可访问名(P2 交互角色强制非空)。
    pub name: String,
    /// 状态位掩码。
    pub states: AxStates,
    /// 动作意图镜像(core-engine §7.3 L773 `intent:` 键)。
    ///
    /// 只读镜像:行为真相源是帧循环的意图表,帧末由
    /// [`AccessibilityTree::sync_action_intents`] 单向发布。
    pub intent: ActionIntent,
    /// 布局矩形镜像(ADR-010;左上原点逻辑像素,`None` = 未上报几何)。
    ///
    /// 只读镜像:真相源是布局树,v3 编码前由消费侧 `update_rect` 发布。
    pub rect: Option<Rect>,
}

/// P7 增量语义更新包(core-engine §4.1 P7 L272)。
///
/// owned 快照:`changed` 为需重推 AccessKit/`@eN` 的存活节点,
/// `removed` 为已注销节点,`focus` 仅在焦点于本窗口内发生变更时为
/// 最新焦点(焦点是持久状态,未变更则保持 `None`,避免重复投递)。
/// 二进制线格式编码器位于 `forma-runtime::accesskit_wire`。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TreeUpdate {
    /// 窗口内语义发生变更的存活节点(增序)。
    pub changed: Vec<NodeId>,
    /// 窗口内注销的节点(增序)。
    pub removed: Vec<NodeId>,
    /// 窗口内变更后的焦点;未变更为 `None`。
    pub focus: Option<NodeId>,
}

/// Accessibility live-region announcement policy (`SPEC-V4-06-R4`, `no_std + alloc`).
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
#[repr(u8)]
pub enum LiveRegion {
    /// Suppress live announcements.
    #[default]
    Off = 0,
    /// Announce politely when the screen reader is idle (`aria-live="polite"`).
    Polite = 1,
    /// Interrupt current speech immediately (`aria-live="assertive"`).
    Assertive = 2,
}

impl LiveRegion {
    /// Stable wire discriminant (`Off=0`, `Polite=1`, `Assertive=2`).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decode a wire discriminant; returns `None` outside `0..=2`.
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::Off),
            1 => Some(Self::Polite),
            2 => Some(Self::Assertive),
            _ => None,
        }
    }
}

/// 节点间无障碍语义关系(WAI-ARIA / AccessKit,`SPEC-V4-06-R4`)。
/// 既有判别值 0/1 保持稳定;`LabelledBy` 与 `Controls` 追加在 2/3。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
#[repr(u8)]
pub enum AxRelation {
    /// 补充说明节点(`aria-describedby`)。
    DescribedBy = 0,
    /// 校验错误消息节点(`aria-errormessage`)。
    ErrorMessage = 1,
    /// 标签引用节点(`aria-labelledby`)。
    LabelledBy = 2,
    /// 受控目标节点(`aria-controls`)。
    Controls = 3,
}

impl AxRelation {
    /// Total number of defined relation discriminants.
    pub const COUNT: usize = 4;

    /// Stable wire discriminant (`0..=3`).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decode a wire discriminant; returns `None` outside `0..=3`.
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::DescribedBy),
            1 => Some(Self::ErrorMessage),
            2 => Some(Self::LabelledBy),
            3 => Some(Self::Controls),
            _ => None,
        }
    }
}

/// Owned agent-action metadata stored alongside a semantic node (`SPEC-V4-06-R4`).
/// Named `AxAgentAction` to avoid colliding with `forma_ax::AgentActionSpec`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AxAgentAction {
    /// Action identifier.
    pub name: String,
    /// Human-readable description.
    pub description: String,
    /// Risk tier governing HITL enforcement.
    pub risk: crate::extension::RiskTier,
}

/// 无障碍语义树镜像:按 `NodeId`(含代际)登记,维护 P7 增量暂存与焦点。
///
/// 焦点不变量:焦点必须指向已注册节点;注销焦点节点时焦点自动清空。
#[derive(Clone, Debug, Default)]
pub struct AccessibilityTree {
    entries: alloc::collections::BTreeMap<NodeId, AxEntry>,
    relations: alloc::collections::BTreeMap<(NodeId, AxRelation), NodeId>,
    live_regions: alloc::collections::BTreeMap<NodeId, LiveRegion>,
    agent_actions: alloc::collections::BTreeMap<NodeId, Vec<AxAgentAction>>,
    changed: alloc::collections::BTreeSet<NodeId>,
    removed: alloc::collections::BTreeSet<NodeId>,
    focus: Option<NodeId>,
    /// 焦点自上次 `take_tree_update` 后是否发生过变更。
    focus_dirty: bool,
}

impl AccessibilityTree {
    /// 登记一个节点的语义条目(P2 入口)。
    ///
    /// 交互角色(`Role::is_interactive`)要求非空 `name`(仅空白同样拒绝),
    /// 违反即 [`FormaError::MissingAccessibleName`];重复登记按整条覆盖
    /// (以最后一次调用为准,确定性语义)。
    pub fn register(
        &mut self,
        node: NodeId,
        role: Role,
        name: impl Into<String>,
    ) -> Result<(), FormaError> {
        let name = name.into();
        if role.is_interactive() && name.trim().is_empty() {
            return Err(FormaError::MissingAccessibleName { node });
        }
        let existed = self
            .entries
            .insert(
                node,
                AxEntry {
                    rect: None,
                    role,
                    name,
                    states: AxStates::default(),
                    intent: ActionIntent::default(),
                },
            )
            .is_some();
        if !existed {
            // 首次登记:若此前有待投递的移除项,登记抵消移除。
            self.removed.remove(&node);
        }
        self.changed.insert(node);
        Ok(())
    }

    /// 注销节点(P7 移除语义)。未注册的句柄返回 [`FormaError::StaleNode`]。
    pub fn unregister(&mut self, node: NodeId) -> Result<(), FormaError> {
        if self.entries.remove(&node).is_none() {
            return Err(FormaError::StaleNode);
        }
        self.changed.remove(&node);
        self.removed.insert(node);
        // 清理出向与入向关系,避免悬空目标引用。
        let changed = &mut self.changed;
        self.relations.retain(|&(src, _), &mut dst| {
            if src == node {
                return false;
            }
            if dst == node {
                changed.insert(src);
                return false;
            }
            true
        });
        self.live_regions.remove(&node);
        self.agent_actions.remove(&node);
        if self.focus == Some(node) {
            self.focus = None;
            self.focus_dirty = true;
        }
        Ok(())
    }

    /// 设置或清除节点间的语义关系(`target == None` 表示解除关系)。
    ///
    /// `node` 或非空 `target` 未注册时返回 [`FormaError::StaleNode`]。
    pub fn set_relation(
        &mut self,
        node: NodeId,
        rel: AxRelation,
        target: Option<NodeId>,
    ) -> Result<(), FormaError> {
        if !self.entries.contains_key(&node) {
            return Err(FormaError::StaleNode);
        }
        if let Some(target_id) = target {
            if !self.entries.contains_key(&target_id) {
                return Err(FormaError::StaleNode);
            }
            if self.relations.insert((node, rel), target_id) != Some(target_id) {
                self.changed.insert(node);
            }
        } else if self.relations.remove(&(node, rel)).is_some() {
            self.changed.insert(node);
        }
        Ok(())
    }

    /// 读取指定节点的语义关系目标。
    #[must_use]
    pub fn relation(&self, node: NodeId, rel: AxRelation) -> Option<NodeId> {
        self.relations.get(&(node, rel)).copied()
    }

    /// 读取指定节点的全部出向语义关系(按 [`AxRelation`] 判别值严格升序)。
    #[must_use]
    pub fn relations_of(&self, node: NodeId) -> Vec<(AxRelation, NodeId)> {
        self.relations
            .range((node, AxRelation::DescribedBy)..=(node, AxRelation::Controls))
            .map(|(&(_, rel), &target)| (rel, target))
            .collect()
    }

    /// 设置或清除节点实时播报策略(`Some(Off)` 与 `None` 等价,保持稀疏映射紧凑)。
    /// 允许在 `register` 之前调用以兼容 IR 预登记路径。
    pub fn set_live_region(&mut self, node: NodeId, live: Option<LiveRegion>) -> bool {
        let changed = match live {
            Some(region) if region != LiveRegion::Off => {
                self.live_regions.insert(node, region) != Some(region)
            }
            _ => self.live_regions.remove(&node).is_some(),
        };
        if changed && self.entries.contains_key(&node) {
            self.changed.insert(node);
        }
        changed
    }

    /// 查询节点实时播报策略(未配置返回 [`LiveRegion::Off`])。
    #[must_use]
    pub fn live_region(&self, node: NodeId) -> LiveRegion {
        self.live_regions
            .get(&node)
            .copied()
            .unwrap_or(LiveRegion::Off)
    }

    /// 查询节点显式配置的实时播报策略(保持 `FrameEngine::ax_live` 可选语义)。
    #[must_use]
    pub fn live_region_opt(&self, node: NodeId) -> Option<LiveRegion> {
        self.live_regions.get(&node).copied()
    }

    /// 返回全部已配置实时播报策略的 `(NodeId, LiveRegion)` 排序快照。
    #[must_use]
    pub fn live_region_entries(&self) -> Vec<(NodeId, LiveRegion)> {
        self.live_regions.iter().map(|(&n, &r)| (n, r)).collect()
    }

    /// 已配置非 `Off` 实时播报策略的节点数。
    #[must_use]
    pub fn live_region_count(&self) -> usize {
        self.live_regions.len()
    }

    /// 设置或清除节点的 Agent 工具动作元数据(空列表移除条目)。
    /// 允许在 `register` 之前调用以兼容 IR 预登记路径。
    pub fn set_agent_actions(&mut self, node: NodeId, actions: Vec<AxAgentAction>) -> bool {
        let changed = if actions.is_empty() {
            self.agent_actions.remove(&node).is_some()
        } else {
            self.agent_actions.insert(node, actions).as_ref() != self.agent_actions.get(&node)
        };
        if changed && self.entries.contains_key(&node) {
            self.changed.insert(node);
        }
        changed
    }

    /// 读取节点的 Agent 工具动作元数据(owned 副本)。
    #[must_use]
    pub fn agent_actions(&self, node: NodeId) -> Vec<AxAgentAction> {
        self.agent_actions.get(&node).cloned().unwrap_or_default()
    }

    /// 返回全部已配置 Agent 工具动作的扁平排序快照。
    #[must_use]
    pub fn agent_action_entries(&self) -> Vec<(NodeId, AxAgentAction)> {
        let mut out = Vec::new();
        for (&node, list) in &self.agent_actions {
            for act in list {
                out.push((node, act.clone()));
            }
        }
        out
    }

    /// 至少配置了一条 Agent 工具动作的节点数。
    #[must_use]
    pub fn agent_action_count(&self) -> usize {
        self.agent_actions.len()
    }

    /// 清理节点关联的侧表元数据(`live_regions`/`agent_actions`/`relations`)而不写入 `removed`。
    pub fn clear_node_metadata(&mut self, node: NodeId) {
        self.live_regions.remove(&node);
        self.agent_actions.remove(&node);
        let changed = &mut self.changed;
        self.relations.retain(|&(src, _), &mut dst| {
            if src == node {
                return false;
            }
            if dst == node {
                if self.entries.contains_key(&src) {
                    changed.insert(src);
                }
                return false;
            }
            true
        });
    }

    /// 发布节点布局矩形镜像(ADR-010):未注册节点报
    /// [`FormaError::StaleNode`](FormaError::StaleNode);发布即标记
    /// changed,下一帧 P7 会携带几何重推。
    pub fn update_rect(&mut self, node: NodeId, rect: Rect) -> Result<(), FormaError> {
        let entry = self.entries.get_mut(&node).ok_or(FormaError::StaleNode)?;
        entry.rect = Some(rect);
        self.changed.insert(node);
        Ok(())
    }

    /// 更新可访问名(非交互角色允许置空;交互角色仍受 P2 非空校验)。
    pub fn update_name(&mut self, node: NodeId, name: impl Into<String>) -> Result<(), FormaError> {
        let name = name.into();
        let entry = self.entries.get_mut(&node).ok_or(FormaError::StaleNode)?;
        if entry.role.is_interactive() && name.trim().is_empty() {
            return Err(FormaError::MissingAccessibleName { node });
        }
        entry.name = name;
        self.changed.insert(node);
        Ok(())
    }

    /// 覆盖状态位掩码(与旧值相等时不产生变更条目)。
    pub fn update_states(&mut self, node: NodeId, states: AxStates) -> Result<(), FormaError> {
        let entry = self.entries.get_mut(&node).ok_or(FormaError::StaleNode)?;
        if entry.states != states {
            entry.states = states;
            self.changed.insert(node);
        }
        Ok(())
    }

    /// 读取动作意图镜像。
    pub fn action_intent(&self, node: NodeId) -> Result<ActionIntent, FormaError> {
        self.entries
            .get(&node)
            .map(|entry| entry.intent)
            .ok_or(FormaError::StaleNode)
    }

    /// 帧末把意图表发布为语义树镜像(P7,单写者)。
    ///
    /// 期望值 = 表中值,不在表中的节点复位为默认;只写入差异并登记变更,
    /// 返回变更条数。表中尚未登记的节点静默跳过(登记后下一帧补齐)。
    pub fn sync_action_intents(
        &mut self,
        intents: &alloc::collections::BTreeMap<NodeId, ActionIntent>,
    ) -> usize {
        let mut changed = 0;
        for (node, entry) in self.entries.iter_mut() {
            let expected = intents.get(node).copied().unwrap_or_default();
            if entry.intent != expected {
                entry.intent = expected;
                self.changed.insert(*node);
                changed += 1;
            }
        }
        changed
    }

    /// 设置焦点节点;未注册句柄拒绝(`StaleNode`)。`None` 表示清除焦点。
    pub fn set_focus(&mut self, node: Option<NodeId>) -> Result<(), FormaError> {
        if let Some(id) = node
            && !self.entries.contains_key(&id)
        {
            return Err(FormaError::StaleNode);
        }
        if self.focus != node {
            self.focus = node;
            self.focus_dirty = true;
            // 焦点变更本身即语义变化:焦点节点进入增量集。
            if let Some(id) = node {
                self.changed.insert(id);
            }
        }
        Ok(())
    }

    /// 当前焦点(若已注册)。
    pub fn focus(&self) -> Option<NodeId> {
        self.focus
    }

    /// 节点是否已登记。
    pub fn is_registered(&self, node: NodeId) -> bool {
        self.entries.contains_key(&node)
    }

    /// 读取角色。
    pub fn role(&self, node: NodeId) -> Result<Role, FormaError> {
        self.entries
            .get(&node)
            .map(|entry| entry.role)
            .ok_or(FormaError::StaleNode)
    }

    /// 读取可访问名(owned 克隆,Flat Rust:不返回借用)。
    pub fn name(&self, node: NodeId) -> Result<String, FormaError> {
        self.entries
            .get(&node)
            .map(|entry| entry.name.clone())
            .ok_or(FormaError::StaleNode)
    }

    /// 读取单节点语义条目(owned 副本,Flat Rust:不返回借用;未注册返回 `None`)。
    #[must_use]
    pub fn entry(&self, node: NodeId) -> Option<AxEntry> {
        self.entries.get(&node).cloned()
    }

    /// 读取状态位掩码。
    pub fn states(&self, node: NodeId) -> Result<AxStates, FormaError> {
        self.entries
            .get(&node)
            .map(|entry| entry.states)
            .ok_or(FormaError::StaleNode)
    }

    /// 已登记节点总数(遥测/MCP 快照预算用)。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 是否无任何登记。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 按注册序(`NodeId` 全序)枚举全部条目。
    ///
    /// 返回 owned 副本:公共 API 禁借用迭代器(Flat Rust for Agents,
    /// AGENTS.md 架构红线 4)。
    pub fn entries(&self) -> impl Iterator<Item = (NodeId, AxEntry)> {
        self.entries
            .iter()
            .map(|(node, entry)| (*node, entry.clone()))
    }

    /// P7 布局矩形自动发布(E-M12u;ADR-010 §2 决策 1:几何 = 布局真相源单向镜像)。
    /// 对每个已注册节点调用 `rect_of` 取布局矩形;返回 `None` 或与现有值逐字段相等
    /// 则跳过,否则原地写入并标 changed。返回实际变更数(保持 `Result` 签名兼容调用方)。
    pub fn sync_layout_rects(
        &mut self,
        mut rect_of: impl FnMut(NodeId) -> Option<crate::extension::Rect>,
    ) -> Result<usize, FormaError> {
        let mut changed = 0;
        // Iterate entries directly: `rect_of` cannot borrow or mutate `self`.
        for (&node, entry) in &mut self.entries {
            let Some(rect) = rect_of(node) else {
                continue;
            };
            // Compare bit patterns so identical NaN payloads do not re-dirty every frame.
            let same = entry.rect.is_some_and(|current| {
                current.x.to_bits() == rect.x.to_bits()
                    && current.y.to_bits() == rect.y.to_bits()
                    && current.width.to_bits() == rect.width.to_bits()
                    && current.height.to_bits() == rect.height.to_bits()
            });
            if same {
                continue;
            }
            entry.rect = Some(rect);
            self.changed.insert(node);
            changed += 1;
        }
        Ok(changed)
    }

    /// 按注册序(`NodeId` 全序)回调全部条目的引用形态,回调返回 `false` 时提前终止遍历。
    ///
    /// 引用不得外逃到回调之外——公共面仍只提供 owned 的 [`Self::entries`](Flat Rust for Agents)。
    pub fn each_entry(&self, mut visit: impl FnMut(NodeId, &AxEntry) -> bool) {
        for (node, entry) in &self.entries {
            if !visit(*node, entry) {
                break;
            }
        }
    }

    /// 取走并清空 P7 增量更新包(`changed` 剔除已注销节点;无变更返回 `None`)。
    ///
    /// 焦点仅在窗口内变更过才随包投递,取走后焦点位复位(持久状态不重报)。
    pub fn take_tree_update(&mut self) -> Option<TreeUpdate> {
        if self.changed.is_empty() && self.removed.is_empty() && !self.focus_dirty {
            return None;
        }
        let changed: Vec<NodeId> = self
            .changed
            .iter()
            .copied()
            .filter(|id| !self.removed.contains(id))
            .collect();
        let removed: Vec<NodeId> = self.removed.iter().copied().collect();
        let focus = if self.focus_dirty { self.focus } else { None };
        self.changed.clear();
        self.removed.clear();
        self.focus_dirty = false;
        Some(TreeUpdate {
            changed,
            removed,
            focus,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::RiskTier;
    use alloc::format;
    use alloc::string::ToString;
    use alloc::vec;

    fn nid(index: u64, generation: u32) -> NodeId {
        NodeId {
            index: index as u32,
            generation,
        }
    }

    #[test]
    fn interactive_role_with_empty_name_is_rejected() {
        let mut tree = AccessibilityTree::default();
        let err = tree.register(nid(1, 0), Role::Button, "   ").unwrap_err();
        assert_eq!(err, FormaError::MissingAccessibleName { node: nid(1, 0) });
        assert!(!tree.is_registered(nid(1, 0)));
    }

    #[test]
    fn non_interactive_role_allows_empty_name() {
        let mut tree = AccessibilityTree::default();
        tree.register(nid(1, 0), Role::Text, "").unwrap();
        assert!(tree.is_registered(nid(1, 0)));
        assert_eq!(tree.name(nid(1, 0)).unwrap(), "");
    }

    #[test]
    fn updating_interactive_name_to_blank_is_rejected_and_keeps_old_name() {
        let mut tree = AccessibilityTree::default();
        tree.register(nid(2, 0), Role::Button, "提交").unwrap();
        let err = tree.update_name(nid(2, 0), "  ").unwrap_err();
        assert_eq!(err, FormaError::MissingAccessibleName { node: nid(2, 0) });
        assert_eq!(tree.name(nid(2, 0)).unwrap(), "提交");
    }

    #[test]
    fn register_replaces_existing_entry_whole() {
        let mut tree = AccessibilityTree::default();
        tree.register(nid(3, 0), Role::Button, "旧名").unwrap();
        tree.update_states(nid(3, 0), AxStates::DISABLED).unwrap();
        tree.register(nid(3, 0), Role::Text, "新条目").unwrap();
        assert_eq!(tree.role(nid(3, 0)).unwrap(), Role::Text);
        assert_eq!(tree.name(nid(3, 0)).unwrap(), "新条目");
        assert!(tree.states(nid(3, 0)).unwrap().is_empty());
    }

    #[test]
    fn slot_reuse_never_touches_previous_registration() {
        let mut tree = AccessibilityTree::default();
        let old = nid(4, 1);
        let reused = nid(4, 2);
        tree.register(old, Role::Button, "旧代").unwrap();
        tree.register(reused, Role::Button, "新代").unwrap();
        tree.unregister(old).unwrap();
        assert!(!tree.is_registered(old));
        assert!(tree.is_registered(reused));
        assert_eq!(tree.name(reused).unwrap(), "新代");
    }

    #[test]
    fn stale_handle_propagates_stale_node() {
        let mut tree = AccessibilityTree::default();
        assert!(!tree.is_registered(nid(9, 0)));
        assert_eq!(tree.role(nid(9, 0)), Err(FormaError::StaleNode));
        assert_eq!(tree.name(nid(9, 0)), Err(FormaError::StaleNode));
        assert_eq!(tree.states(nid(9, 0)), Err(FormaError::StaleNode));
        assert_eq!(tree.unregister(nid(9, 0)), Err(FormaError::StaleNode));
        assert_eq!(
            tree.update_states(nid(9, 0), AxStates::FOCUSED),
            Err(FormaError::StaleNode)
        );
        assert_eq!(tree.set_focus(Some(nid(9, 0))), Err(FormaError::StaleNode));
    }

    #[test]
    fn tree_update_carries_changes_and_surviving_focus() {
        let mut tree = AccessibilityTree::default();
        let btn = nid(5, 0);
        let label = nid(6, 0);
        tree.register(btn, Role::Button, "批准").unwrap();
        tree.register(label, Role::Text, "说明").unwrap();
        tree.set_focus(Some(btn)).unwrap();
        tree.update_states(
            label,
            AxStates::union(AxStates::READONLY, AxStates::REQUIRED),
        )
        .unwrap();

        let update = tree.take_tree_update().unwrap();
        assert_eq!(update.changed, vec![btn, label]);
        assert!(update.removed.is_empty());
        assert_eq!(update.focus, Some(btn));

        // 取走后暂存清空;等值状态覆写不产生新变更。
        assert!(tree.take_tree_update().is_none());
        tree.update_states(
            label,
            AxStates::union(AxStates::READONLY, AxStates::REQUIRED),
        )
        .unwrap();
        assert!(tree.take_tree_update().is_none());
    }

    #[test]
    fn removal_supersedes_pending_change_and_clears_focus() {
        let mut tree = AccessibilityTree::default();
        let a = nid(7, 0);
        let b = nid(8, 0);
        tree.register(a, Role::Button, "甲").unwrap();
        tree.register(b, Role::Switch, "乙").unwrap();
        tree.set_focus(Some(a)).unwrap();
        tree.update_states(a, AxStates::CHECKED).unwrap();
        tree.unregister(a).unwrap();

        let update = tree.take_tree_update().unwrap();
        assert_eq!(update.changed, vec![b]);
        assert_eq!(update.removed, vec![a]);
        assert_eq!(update.focus, None);
        assert_eq!(tree.focus(), None);
    }

    #[test]
    fn focus_to_unregistered_node_is_rejected() {
        let mut tree = AccessibilityTree::default();
        tree.register(nid(10, 0), Role::Button, "目标").unwrap();
        assert_eq!(tree.set_focus(Some(nid(11, 0))), Err(FormaError::StaleNode));
        assert_eq!(tree.focus(), None);
        tree.set_focus(Some(nid(10, 0))).unwrap();
        assert_eq!(tree.focus(), Some(nid(10, 0)));
        tree.set_focus(None).unwrap();
        assert_eq!(tree.focus(), None);
    }

    #[test]
    fn role_display_uses_snake_case_names() {
        assert_eq!(format!("{}", Role::TextInput), "text_input");
        assert_eq!(format!("{}", Role::ListItem), "option");
        assert_eq!(format!("{}", Role::Button), "button");
    }

    #[test]
    fn states_display_lists_active_bits_and_dash_when_empty() {
        assert_eq!(format!("{}", AxStates::default()), "-");
        let combo = AxStates::union(
            AxStates::union(AxStates::FOCUSED, AxStates::DISABLED),
            AxStates::CHECKED,
        );
        assert_eq!(format!("{}", combo), "focused|disabled|checked");
    }

    #[test]
    fn interactivity_matrix_matches_p2_contract() {
        // 交互角色必须过 P2 非空名校验;容器/静态角色不强制。
        let interactive = [
            Role::Button,
            Role::TextInput,
            Role::Switch,
            Role::Checkbox,
            Role::Radio,
            Role::Link,
            Role::Slider,
            Role::Tab,
        ];
        let passive = [
            Role::TabPanel,
            Role::Dialog,
            Role::Image,
            Role::Text,
            Role::Heading,
            Role::List,
            Role::ListItem,
            Role::Navigation,
            Role::Generic,
        ];
        for role in interactive {
            assert!(role.is_interactive());
        }
        for role in passive {
            assert!(!role.is_interactive());
        }
    }

    #[test]
    fn reregister_after_removal_yields_change_not_removal() {
        let mut tree = AccessibilityTree::default();
        let node = nid(12, 0);
        tree.register(node, Role::Button, "首次").unwrap();
        tree.unregister(node).unwrap();
        tree.register(node, Role::Button, "复生").unwrap();
        let update = tree.take_tree_update().unwrap();
        assert_eq!(update.changed, vec![node]);
        assert!(update.removed.is_empty());
    }

    #[test]
    fn action_intent_rejects_unregistered_node() {
        let tree = AccessibilityTree::default();
        assert_eq!(tree.action_intent(nid(7, 0)), Err(FormaError::StaleNode));
    }

    #[test]
    fn sync_action_intents_writes_only_differences() {
        let mut tree = AccessibilityTree::default();
        let delete = nid(1, 0);
        let save = nid(2, 0);
        tree.register(delete, Role::Button, "删除".to_string())
            .unwrap();
        tree.register(save, Role::Button, "保存".to_string())
            .unwrap();
        let mut intents = alloc::collections::BTreeMap::new();
        intents.insert(save, ActionIntent::Secondary);
        assert_eq!(tree.sync_action_intents(&intents), 1);
        tree.take_tree_update();
        intents.insert(delete, ActionIntent::Destructive);
        intents.insert(save, ActionIntent::Secondary);
        // 未登记节点静默跳过。
        intents.insert(nid(9, 0), ActionIntent::Destructive);
        assert_eq!(tree.sync_action_intents(&intents), 1);
        assert_eq!(tree.action_intent(delete), Ok(ActionIntent::Destructive));
        assert_eq!(tree.action_intent(save), Ok(ActionIntent::Secondary));
        let update = tree.take_tree_update().unwrap();
        assert_eq!(update.changed, vec![delete]);
        // 不在表中的节点复位为默认,并登记变更进入 P7 增量包。
        let mut empty = alloc::collections::BTreeMap::new();
        empty.insert(delete, ActionIntent::Destructive);
        assert_eq!(tree.sync_action_intents(&empty), 1);
        assert_eq!(tree.action_intent(save), Ok(ActionIntent::Primary));
    }

    #[test]
    fn sync_layout_rects_publishes_and_skips_unchanged() {
        let mut tree = AccessibilityTree::default();
        tree.register(nid(1, 0), Role::Button, "按钮").unwrap();
        let node = nid(1, 0);
        let rect = crate::extension::Rect {
            x: 10.0,
            y: 20.0,
            width: 50.0,
            height: 30.0,
        };
        assert_eq!(tree.sync_layout_rects(|_| Some(rect)).unwrap(), 1);
        assert_eq!(tree.entries().next().unwrap().1.rect, Some(rect));
        assert_eq!(
            tree.take_tree_update().unwrap().changed.as_slice(),
            &[node][..]
        );
        // 同值重发:逐字段相等跳过,不标 changed。
        assert_eq!(tree.sync_layout_rects(|_| Some(rect)).unwrap(), 0);
        assert!(tree.take_tree_update().is_none());
        // 变值:重新发布并标 changed。
        let moved = crate::extension::Rect { x: 40.0, ..rect };
        assert_eq!(tree.sync_layout_rects(|_| Some(moved)).unwrap(), 1);
        let update = tree.take_tree_update().unwrap();
        assert_eq!(update.changed.as_slice(), &[node][..]);
    }

    #[test]
    fn sync_layout_rects_without_layout_keeps_none() {
        let mut tree = AccessibilityTree::default();
        tree.register(nid(1, 0), Role::Button, "按钮").unwrap();
        assert_eq!(tree.sync_layout_rects(|_| None).unwrap(), 0);
        assert_eq!(tree.entries().next().unwrap().1.rect, None);
    }

    #[test]
    fn sync_layout_rects_treats_identical_nan_bits_as_unchanged() {
        let mut tree = AccessibilityTree::default();
        tree.register(nid(1, 0), Role::Button, "按钮").unwrap();
        let _ = tree.take_tree_update();
        let nan_rect = Rect {
            x: f32::NAN,
            y: 1.0,
            width: 10.0,
            height: 20.0,
        };
        assert_eq!(tree.sync_layout_rects(|_| Some(nan_rect)).unwrap(), 1);
        let _ = tree.take_tree_update();
        assert_eq!(tree.sync_layout_rects(|_| Some(nan_rect)).unwrap(), 0);
        assert!(tree.take_tree_update().is_none());
    }

    #[test]
    fn update_rect_marks_node_changed_and_rejects_stale() {
        let mut tree = AccessibilityTree::default();
        let a = nid(6, 1);
        tree.register(a, Role::Button, "保存").unwrap();
        let _ = tree.take_tree_update().unwrap();
        tree.update_rect(
            a,
            Rect {
                x: 10.0,
                y: 20.0,
                width: 30.0,
                height: 40.0,
            },
        )
        .unwrap();
        let update = tree.take_tree_update().unwrap();
        assert_eq!(update.changed, vec![a]);
        // 未注册节点报 StaleNode。
        assert!(
            tree.update_rect(
                nid(7, 1),
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 1.0,
                    height: 1.0
                }
            )
            .is_err()
        );
    }

    #[test]
    fn ax_relation_links_error_and_prunes_both_directions_on_unregister() {
        let mut tree = AccessibilityTree::default();
        let input = nid(1, 0);
        let err_node = nid(2, 0);
        let help_node = nid(3, 0);
        let stale = nid(9, 0);

        tree.register(input, Role::TextInput, "邮箱").unwrap();
        tree.register(err_node, Role::Text, "格式不正确").unwrap();
        tree.register(help_node, Role::Text, "请输入公司邮箱")
            .unwrap();

        assert_eq!(
            tree.set_relation(stale, AxRelation::ErrorMessage, Some(err_node)),
            Err(FormaError::StaleNode)
        );
        assert_eq!(
            tree.set_relation(input, AxRelation::ErrorMessage, Some(stale)),
            Err(FormaError::StaleNode)
        );

        tree.set_relation(input, AxRelation::ErrorMessage, Some(err_node))
            .unwrap();
        tree.set_relation(err_node, AxRelation::DescribedBy, Some(help_node))
            .unwrap();
        assert_eq!(
            tree.relation(input, AxRelation::ErrorMessage),
            Some(err_node)
        );
        assert_eq!(
            tree.relation(err_node, AxRelation::DescribedBy),
            Some(help_node)
        );

        tree.unregister(err_node).unwrap();
        assert_eq!(tree.relation(input, AxRelation::ErrorMessage), None);
        assert_eq!(tree.relation(err_node, AxRelation::DescribedBy), None);

        tree.set_relation(input, AxRelation::DescribedBy, Some(help_node))
            .unwrap();
        tree.set_relation(input, AxRelation::DescribedBy, None)
            .unwrap();
        assert_eq!(tree.relation(input, AxRelation::DescribedBy), None);
    }

    #[test]
    fn live_region_relations_and_agent_actions_roundtrip_and_cleanup() {
        assert_eq!(LiveRegion::default(), LiveRegion::Off);
        assert_eq!(
            LiveRegion::from_u8(LiveRegion::Off.as_u8()),
            Some(LiveRegion::Off)
        );
        assert_eq!(
            LiveRegion::from_u8(LiveRegion::Polite.as_u8()),
            Some(LiveRegion::Polite)
        );
        assert_eq!(
            LiveRegion::from_u8(LiveRegion::Assertive.as_u8()),
            Some(LiveRegion::Assertive)
        );
        assert_eq!(LiveRegion::from_u8(3), None);

        assert_eq!(AxRelation::COUNT, 4);
        assert_eq!(AxRelation::DescribedBy.as_u8(), 0);
        assert_eq!(AxRelation::ErrorMessage.as_u8(), 1);
        assert_eq!(AxRelation::LabelledBy.as_u8(), 2);
        assert_eq!(AxRelation::Controls.as_u8(), 3);
        assert_eq!(AxRelation::from_u8(4), None);

        let mut tree = AccessibilityTree::default();
        let btn = nid(10, 1);
        let lbl = nid(11, 1);
        let desc = nid(12, 1);
        let err = nid(13, 1);
        let panel = nid(14, 1);

        // Pre-registration metadata (matching ir.rs SetModifiers before register_ax) must persist.
        assert!(!tree.set_live_region(btn, Some(LiveRegion::Off)));
        assert!(tree.set_live_region(btn, Some(LiveRegion::Assertive)));
        let action = AxAgentAction {
            name: String::from("export"),
            description: String::from("导出报告"),
            risk: RiskTier::Destructive,
        };
        assert!(tree.set_agent_actions(btn, vec![action.clone()]));

        tree.register(btn, Role::Button, "保存").unwrap();
        tree.register(lbl, Role::Text, "标签").unwrap();
        tree.register(desc, Role::Text, "说明").unwrap();
        tree.register(err, Role::Text, "错误").unwrap();
        tree.register(panel, Role::TabPanel, "面板").unwrap();

        assert_eq!(tree.live_region(btn), LiveRegion::Assertive);
        assert_eq!(tree.live_region_opt(btn), Some(LiveRegion::Assertive));
        assert_eq!(tree.live_region_count(), 1);
        assert_eq!(tree.agent_actions(btn), vec![action]);
        assert_eq!(tree.agent_action_count(), 1);

        // Insert out of order; relations_of must return strictly ascending discriminant order.
        tree.set_relation(btn, AxRelation::Controls, Some(panel))
            .unwrap();
        tree.set_relation(btn, AxRelation::LabelledBy, Some(lbl))
            .unwrap();
        tree.set_relation(btn, AxRelation::ErrorMessage, Some(err))
            .unwrap();
        tree.set_relation(btn, AxRelation::DescribedBy, Some(desc))
            .unwrap();
        assert_eq!(
            tree.relations_of(btn),
            vec![
                (AxRelation::DescribedBy, desc),
                (AxRelation::ErrorMessage, err),
                (AxRelation::LabelledBy, lbl),
                (AxRelation::Controls, panel),
            ]
        );

        tree.unregister(btn).unwrap();
        assert_eq!(tree.live_region(btn), LiveRegion::Off);
        assert_eq!(tree.live_region_count(), 0);
        assert!(tree.agent_actions(btn).is_empty());
        assert_eq!(tree.agent_action_count(), 0);
        assert!(tree.relations_of(btn).is_empty());

        // Pre-registration metadata on a never-registered node is cleared cleanly.
        let orphan = nid(99, 3);
        assert!(tree.set_live_region(orphan, Some(LiveRegion::Polite)));
        assert!(tree.set_agent_actions(
            orphan,
            vec![AxAgentAction {
                name: String::from("ping"),
                description: String::from("ok"),
                risk: RiskTier::ReadOnly,
            }]
        ));
        tree.clear_node_metadata(orphan);
        assert_eq!(tree.live_region_count(), 0);
        assert_eq!(tree.agent_action_count(), 0);
    }
}
