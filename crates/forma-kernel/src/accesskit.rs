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
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TreeUpdate {
    /// 窗口内语义发生变更的存活节点(增序)。
    pub changed: Vec<NodeId>,
    /// 窗口内注销的节点(增序)。
    pub removed: Vec<NodeId>,
    /// 窗口内变更后的焦点;未变更为 `None`。
    pub focus: Option<NodeId>,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum WireVersion {
    V1 = 1,
    V2 = 2,
    V3 = 3,
}

fn push_node(out: &mut Vec<u8>, node: NodeId) {
    out.extend_from_slice(&node.index.to_le_bytes());
    out.extend_from_slice(&node.generation.to_le_bytes());
}

impl TreeUpdate {
    /// 编码为确定性小端线格式(§5.2 桥接契约载荷;同输入恒同字节,
    /// 无平台差异):v1 布局 = 版本字节 1 + changed 计数 u32 + 节点对
    /// (index u32 + generation u32)* + removed 计数 u32 + 节点对* +
    /// focus 存在字节 u8 + (存在时)节点对。
    pub fn encode(&self) -> Vec<u8> {
        self.encode_version(WireVersion::V1, None)
    }

    /// 编码为 v2 线格式(ADR-009;v1 的超集):v2 = 版本字节 2 +
    /// 与 v1 同构的头部,但每个 changed 节点对后追加语义载荷——
    /// role u8 + name len u16 + utf8 字节 + states u16 + intent u8。
    /// 缺省载荷的节点会在写入计数字段前被过滤,保证头部与条目数恒一致。
    pub fn encode_v2(&self, tree: &AccessibilityTree) -> Vec<u8> {
        self.encode_version(WireVersion::V2, Some(tree))
    }

    /// 编码为 v3 线格式(ADR-010;v2 的超集):v3 = 版本字节 3 +
    /// 与 v2 同构的头部与语义载荷,但每个 changed 载荷尾部追加几何
    /// 尾块——存在字节 u8 + (存在时)x/y/width/height 4×f32(左上
    /// 原点逻辑像素,§5.2 坐标约定)。缺省载荷的节点会在写入计数字段
    /// 前被过滤,保证头部与条目数恒一致。
    pub fn encode_v3(&self, tree: &AccessibilityTree) -> Vec<u8> {
        self.encode_version(WireVersion::V3, Some(tree))
    }

    fn encode_version(&self, version: WireVersion, tree: Option<&AccessibilityTree>) -> Vec<u8> {
        let mut out = Vec::new();
        out.push(version as u8);
        match (version, tree) {
            (WireVersion::V1, _) | (_, None) => {
                out.extend_from_slice(&(self.changed.len() as u32).to_le_bytes());
                for &node in &self.changed {
                    push_node(&mut out, node);
                }
            }
            (WireVersion::V2 | WireVersion::V3, Some(ax)) => {
                // Filter before writing the length header so count always matches payload entries.
                let entries: Vec<(NodeId, &AxEntry)> = self
                    .changed
                    .iter()
                    .filter_map(|&node| ax.entries.get(&node).map(|entry| (node, entry)))
                    .collect();
                out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
                for (node, entry) in entries {
                    push_node(&mut out, node);
                    out.push(entry.role as u8);
                    let name = entry.name.as_bytes();
                    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
                    out.extend_from_slice(name);
                    out.extend_from_slice(&entry.states.bits().to_le_bytes());
                    out.push(entry.intent as u8);
                    if version == WireVersion::V3 {
                        match entry.rect {
                            None => out.push(0),
                            Some(rect) => {
                                out.push(1);
                                out.extend_from_slice(&rect.x.to_le_bytes());
                                out.extend_from_slice(&rect.y.to_le_bytes());
                                out.extend_from_slice(&rect.width.to_le_bytes());
                                out.extend_from_slice(&rect.height.to_le_bytes());
                            }
                        }
                    }
                }
            }
        }
        out.extend_from_slice(&(self.removed.len() as u32).to_le_bytes());
        for &node in &self.removed {
            push_node(&mut out, node);
        }
        match self.focus {
            None => out.push(0),
            Some(node) => {
                out.push(1);
                push_node(&mut out, node);
            }
        }
        out
    }
}

/// 节点间无障碍语义关系(WAI-ARIA / AccessKit 最小闭集)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum AxRelation {
    /// 补充说明节点(`aria-describedby`)。
    DescribedBy,
    /// 校验错误消息节点(`aria-errormessage`)。
    ErrorMessage,
}

/// 无障碍语义树镜像:按 `NodeId`(含代际)登记,维护 P7 增量暂存与焦点。
///
/// 焦点不变量:焦点必须指向已注册节点;注销焦点节点时焦点自动清空。
#[derive(Clone, Debug, Default)]
pub struct AccessibilityTree {
    entries: alloc::collections::BTreeMap<NodeId, AxEntry>,
    relations: alloc::collections::BTreeMap<(NodeId, AxRelation), NodeId>,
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

    /// 按注册序回调全部条目的引用形态(仅供 crate 内的只读投影使用)。
    ///
    /// 回调返回 `false` 提前终止遍历;引用不得外逃到回调之外——
    /// 公共面仍只提供 owned 的 [`Self::entries`](Flat Rust for Agents)。
    /// P7 布局矩形自动发布(E-M12u;ADR-010 §2 决策 1:几何 = 布局真相源单向镜像)。
    /// 对每个已注册节点调用 `rect_of` 取布局矩形;与现有值逐字段相等则跳过,
    /// 否则经 [`Self::update_rect`] 发布(即标 changed)。返回实际变更数。
    /// 未知节点(闭包期间注销)按 `StaleNode` 短路并停止同步。
    pub fn sync_layout_rects(
        &mut self,
        mut rect_of: impl FnMut(NodeId) -> Option<crate::extension::Rect>,
    ) -> Result<usize, FormaError> {
        let mut changed = 0;
        for node in self.entries.keys().copied().collect::<alloc::vec::Vec<_>>() {
            let Some(rect) = rect_of(node) else {
                continue;
            };
            let same = self
                .entries
                .get(&node)
                .and_then(|entry| entry.rect)
                .is_some_and(|current| {
                    current.x == rect.x
                        && current.y == rect.y
                        && current.width == rect.width
                        && current.height == rect.height
                });
            if same {
                continue;
            }
            self.update_rect(node, rect)?;
            changed += 1;
        }
        Ok(changed)
    }

    /// Visit every registered accessibility entry in `NodeId` order; stop when `visit` returns `false`.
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
    use alloc::format;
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
    fn encode_is_deterministic_and_roundtrips() {
        let mut tree = AccessibilityTree::default();
        let a = nid(3, 7);
        let b = nid(9, 2);
        tree.register(a, Role::Button, "按钮").unwrap();
        tree.register(b, Role::TextInput, "输入").unwrap();
        tree.set_focus(Some(b)).unwrap();
        let update = tree.take_tree_update().unwrap();
        // 同输入恒同字节(确定性线格式)。
        assert_eq!(update.encode(), update.encode());
        // 测试本地按 v1 布局解码,验证载荷对称。
        let bytes = update.encode();
        assert_eq!(bytes[0], 1);
        let mut i = 1usize;
        let node_at = |i: &mut usize| {
            let index = u32::from_le_bytes(bytes[*i..*i + 4].try_into().unwrap());
            let generation = u32::from_le_bytes(bytes[*i + 4..*i + 8].try_into().unwrap());
            *i += 8;
            nid(u64::from(index), generation)
        };
        let changed_n = u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        i += 4;
        assert_eq!(changed_n, 2);
        let mut seen = alloc::vec::Vec::new();
        for _ in 0..changed_n {
            seen.push(node_at(&mut i));
        }
        assert_eq!(seen, vec![a, b]);
        let removed_n = u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        assert_eq!(removed_n, 0);
        i += 4;
        assert_eq!(bytes[i], 1);
        i += 1;
        assert_eq!(node_at(&mut i), b);
        assert_eq!(i, bytes.len());
    }

    #[test]
    fn encode_v2_embeds_role_name_states_intent_payload() {
        let mut tree = AccessibilityTree::default();
        let a = nid(4, 1);
        tree.register(a, Role::Button, "保存").unwrap();
        let update = tree.take_tree_update().unwrap();
        let bytes = update.encode_v2(&tree);
        assert_eq!(bytes[0], 2);
        // changed 计数后紧跟节点对与载荷:role u8 + name len u16 + utf8
        // + states u16 + intent u8。
        let mut i = 1usize;
        let changed_n = u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        i += 4;
        assert_eq!(changed_n, 1);
        let index = u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let generation = u32::from_le_bytes(bytes[i + 4..i + 8].try_into().unwrap());
        assert_eq!(nid(u64::from(index), generation), a);
        i += 8;
        assert_eq!(bytes[i], Role::Button as u8);
        i += 1;
        let name_len = u16::from_le_bytes(bytes[i..i + 2].try_into().unwrap()) as usize;
        i += 2;
        assert_eq!(&bytes[i..i + name_len], "保存".as_bytes());
        i += name_len;
        let states = u16::from_le_bytes(bytes[i..i + 2].try_into().unwrap());
        assert_eq!(states, 0);
        i += 2;
        assert_eq!(bytes[i], ActionIntent::default() as u8);
        i += 1;
        // removed 0 + focus 字节 0。
        assert_eq!(u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()), 0);
        i += 4;
        assert_eq!(bytes[i], 0);
        assert_eq!(i + 1, bytes.len());
    }

    #[test]
    fn encode_v2_is_deterministic_for_same_input() {
        let mut tree = AccessibilityTree::default();
        tree.register(nid(5, 1), Role::Checkbox, "勾选").unwrap();
        let update = tree.take_tree_update().unwrap();
        assert_eq!(update.encode_v2(&tree), update.encode_v2(&tree));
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
    fn encode_v3_embeds_rect_payload_after_semantics() {
        let mut tree = AccessibilityTree::default();
        let a = nid(8, 1);
        tree.register(a, Role::Button, "保存").unwrap();
        tree.update_rect(
            a,
            Rect {
                x: 1.0,
                y: 2.0,
                width: 3.0,
                height: 4.0,
            },
        )
        .unwrap();
        let bytes = tree.take_tree_update().unwrap().encode_v3(&tree);
        assert_eq!(bytes[0], 3);
        // 载荷尾部:存在字节 1 + 4×f32(x,y,width,height);其后是
        // removed 计数 u32 + focus 字节(本用例均空,共 5 字节)。
        let tail = &bytes[bytes.len() - 22..bytes.len() - 5];
        assert_eq!(tail[0], 1);
        assert_eq!(f32::from_le_bytes(tail[1..5].try_into().unwrap()), 1.0);
        assert_eq!(f32::from_le_bytes(tail[5..9].try_into().unwrap()), 2.0);
        assert_eq!(f32::from_le_bytes(tail[9..13].try_into().unwrap()), 3.0);
        assert_eq!(f32::from_le_bytes(tail[13..17].try_into().unwrap()), 4.0);
    }

    #[test]
    fn encode_v2_and_v3_keep_header_in_sync_when_payload_missing() {
        let mut tree = AccessibilityTree::default();
        let present = nid(1, 0);
        let missing = nid(2, 0);
        tree.register(present, Role::Button, "ok").unwrap();
        let update = TreeUpdate {
            changed: vec![missing, present],
            removed: vec![],
            focus: None,
        };
        let v2 = update.encode_v2(&tree);
        assert_eq!(v2[0], 2);
        assert_eq!(u32::from_le_bytes(v2[1..5].try_into().unwrap()), 1);
        // 1(ver) + 4(count) + 8(node) + 1(role) + 2(len) + 2("ok") + 2(states) + 1(intent) + 4(rem) + 1(focus) = 26
        assert_eq!(v2.len(), 26);

        let v3 = update.encode_v3(&tree);
        assert_eq!(v3[0], 3);
        assert_eq!(u32::from_le_bytes(v3[1..5].try_into().unwrap()), 1);
        // v2 + 1(absent rect marker) = 27
        assert_eq!(v3.len(), 27);
    }

    #[test]
    fn encode_v3_writes_absent_rect_marker_without_geometry() {
        let mut tree = AccessibilityTree::default();
        tree.register(nid(9, 1), Role::Button, "保存").unwrap();
        let bytes = tree.take_tree_update().unwrap().encode_v3(&tree);
        // 无几何:存在字节 0,其后直接进 removed 计数。
        assert_eq!(bytes[bytes.len() - 6], 0);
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
}
