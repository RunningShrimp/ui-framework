//! 统一前端 `UiCommand` 中间表示与执行器(`SPEC-02-R4`).
//!
//! `Forma-Rust`(`forma-rust-dsl`)与 `Forma-TS`(`forma-runtime-ts`)共同经本模块
//! 提交命令批次;执行器在创建/变更前完成校验(避免失败时遗留孤儿节点),所有子树卸载
//! 统一经 [`FrameEngine::unmount_subtree`] 原子清理全部内部表、AX、监听器与焦点。

use core::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use forma_kernel::{
    ActionIntent, AxStates, BoxShadowSpec, ColorRole, EventPhase, EventType, FormaError, InsertPos,
    ListenerId, NodeId, ResolvedMaterial, Role, SceneItem, Stroke, SurfaceRole,
};
use forma_layout::{
    AlignItems, Dimension, Display, FlexDirection, FlexWrap, JustifyContent, LengthPercentage,
    Overflow, Point, Rect, Size,
};

use crate::FrameEngine;

/// 二进制命令批次魔数(`FUIC`)与协议版本。
const BATCH_MAGIC: &[u8; 4] = b"FUIC";
const BATCH_VERSION: u8 = 1;

/// 二进制编码命令标签。
const TAG_CREATE_NODE: u8 = 1;
const TAG_UPDATE_PROPS: u8 = 2;
const TAG_SET_TEXT: u8 = 3;
const TAG_INSERT_CHILD: u8 = 4;
const TAG_REMOVE_SUBTREE: u8 = 5;
const TAG_BIND_ACTION: u8 = 6;
const TAG_COMMIT: u8 = 7;

/// 客户端节点句柄(`UiCommand` IR 内部 ID,执行器映射为活 [`NodeId`])。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct CommandNodeId(pub u32);

/// 前端动作回调 ID(Rust 闭包表或 JS 回调表的稳定键,取代文本轮询)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ActionId(pub u32);

/// 统一节点种类(双前端对称)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum NodeKind {
    /// 通用容器。
    View = 0,
    /// 文本叶子。
    Text = 1,
    /// 按钮容器。
    Button = 2,
    /// 文本输入框。
    Input = 3,
    /// 复选框。
    Checkbox = 4,
    /// 单选框。
    Radio = 5,
}

impl NodeKind {
    /// 从字符串解析节点种类。
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "view" => Some(Self::View),
            "text" => Some(Self::Text),
            "button" => Some(Self::Button),
            "input" => Some(Self::Input),
            "checkbox" => Some(Self::Checkbox),
            "radio" => Some(Self::Radio),
            _ => None,
        }
    }

    /// 转为规范字符串名。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::View => "view",
            Self::Text => "text",
            Self::Button => "button",
            Self::Input => "input",
            Self::Checkbox => "checkbox",
            Self::Radio => "radio",
        }
    }

    fn from_byte(b: u8) -> Option<Self> {
        match b {
            0 => Some(Self::View),
            1 => Some(Self::Text),
            2 => Some(Self::Button),
            3 => Some(Self::Input),
            4 => Some(Self::Checkbox),
            5 => Some(Self::Radio),
            _ => None,
        }
    }
}

/// Flex 主轴方向。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum LayoutDirection {
    /// 横排。
    Row = 0,
    /// 纵排。
    Column = 1,
}

impl LayoutDirection {
    fn from_byte(b: u8) -> Option<Self> {
        match b {
            0 => Some(Self::Row),
            1 => Some(Self::Column),
            _ => None,
        }
    }
}

/// Flex 交叉轴对齐。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum LayoutAlign {
    /// 拉伸(默认)。
    Stretch = 0,
    /// 起点。
    Start = 1,
    /// 居中。
    Center = 2,
    /// 终点。
    End = 3,
}

impl LayoutAlign {
    fn from_byte(b: u8) -> Option<Self> {
        match b {
            0 => Some(Self::Stretch),
            1 => Some(Self::Start),
            2 => Some(Self::Center),
            3 => Some(Self::End),
            _ => None,
        }
    }
}

/// Flex 主轴对齐。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum LayoutJustify {
    /// 起点(默认)。
    Start = 0,
    /// 居中。
    Center = 1,
    /// 终点。
    End = 2,
    /// 两端对齐。
    SpaceBetween = 3,
    /// 环绕均分对齐。
    SpaceAround = 4,
}

impl LayoutJustify {
    fn from_byte(b: u8) -> Option<Self> {
        match b {
            0 => Some(Self::Start),
            1 => Some(Self::Center),
            2 => Some(Self::End),
            3 => Some(Self::SpaceBetween),
            4 => Some(Self::SpaceAround),
            _ => None,
        }
    }
}

/// 颜色规格:字面 RGBA8 或绑定语义颜色角色(附带可选回退色)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ColorSpec {
    /// 字面颜色(非预乘 RGBA8,解除角色绑定)。
    Literal([u8; 4]),
    /// 语义颜色角色(DLP/主题切换时自动重解析)。
    Role {
        /// 颜色角色。
        role: ColorRole,
        /// 未绑令牌集或解绑后的回退 RGBA8。
        fallback: Option<[u8; 4]>,
    },
}

/// 节点属性补丁(全部可选;`Option<Option<T>>` 区分「不改 / 清除 / 设置」)。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodePropPatch {
    /// 固定宽(px; `Some(None)` 回 `auto`)。
    pub width: Option<Option<f32>>,
    /// 固定高(px; `Some(None)` 回 `auto`)。
    pub height: Option<Option<f32>>,
    /// 最小高(px; `Some(None)` 回 `auto`)。
    pub min_height: Option<Option<f32>>,
    /// 最小宽(px; `Some(None)` 回 `auto`)。
    pub min_width: Option<Option<f32>>,
    /// 最大宽(px; `Some(None)` 回 `auto`)。
    pub max_width: Option<Option<f32>>,
    /// 最大高(px; `Some(None)` 回 `auto`)。
    pub max_height: Option<Option<f32>>,
    /// 四边等值内边距(px)。
    pub padding: Option<f32>,
    /// 四边独立内边距 `[top, right, bottom, left]`(px; 优先于等值 `padding`)。
    pub padding_insets: Option<[f32; 4]>,
    /// 子项间距(px)。
    pub gap: Option<f32>,
    /// 主轴方向。
    pub direction: Option<LayoutDirection>,
    /// 交叉轴对齐。
    pub align: Option<LayoutAlign>,
    /// 主轴对齐。
    pub justify: Option<LayoutJustify>,
    /// 是否双向裁剪溢出内容。
    pub overflow_hidden: Option<bool>,
    /// Flex 拉伸系数。
    pub flex_grow: Option<f32>,
    /// Flex 收缩系数(`0.0` 防压缩,滚动/虚拟列表必需)。
    pub flex_shrink: Option<f32>,
    /// Flex 换行开关(`true` = `Wrap`, `false` = `NoWrap`)。
    pub flex_wrap: Option<bool>,
    /// 垂直滚动偏移(px;单次应用于 `GeometryIndex`,绝不双重偏移)。
    pub scroll_offset: Option<f32>,
    /// 背景色/角色。
    pub background: Option<Option<ColorSpec>>,
    /// 前景/文本色/角色。
    pub color: Option<Option<ColorSpec>>,
    /// 表面角色。
    pub surface: Option<Option<SurfaceRole>>,
    /// 已解析表面材质(由调用方依据设计层解析后传入,`forma-engine` 不依设计层)。
    pub surface_material: Option<Option<ResolvedMaterial>>,
    /// 圆角半径(顺时针:左上/右上/右下/左下)。
    pub corner_radii: Option<Option<[f32; 4]>>,
    /// 节点描边。
    pub border: Option<Option<Stroke>>,
    /// 节点描边语义颜色角色(优先于字面描边色)。
    pub border_role: Option<Option<ColorRole>>,
    /// 节点盒阴影。
    pub shadow: Option<Option<BoxShadowSpec>>,
    /// 控件外观代理产生的节点局部绘制指令(`SPEC-03-R3.5`)。
    pub custom_paint: Option<Option<Vec<SceneItem>>>,
    /// 字体字号(px)。
    pub font_size: Option<f32>,
    /// 字重(100..900)。
    pub font_weight: Option<u16>,
    /// 行高(px)。
    pub line_height: Option<Option<f32>>,
    /// 无障碍角色。
    pub ax_role: Option<Role>,
    /// 无障碍名称。
    pub ax_name: Option<String>,
    /// 全量无障碍状态位掩码(若设置,覆盖现有状态后再叠加单项布尔位)。
    pub ax_states: Option<AxStates>,
    /// 勾选态(`AxStates::CHECKED`)。
    pub checked: Option<bool>,
    /// 选中态(`engine.set_selection` 或 `AxStates::SELECTED`)。
    pub selected: Option<bool>,
    /// 列表多选开关(`Role::List` 专用)。
    pub multiselectable: Option<bool>,
    /// 禁用态(`AxStates::DISABLED`)。
    pub disabled: Option<bool>,
    /// 表单值/语义值元数据(用于校验与前端同构)。
    pub value: Option<String>,
    /// 动作意图(`EI-07`;`Some(None)` 或 `Primary` 清除拦截)。
    pub intent: Option<Option<ActionIntent>>,
    /// 是否为通用 flex 默认样式(若 `true` 先确保 `Display::Flex`)。
    pub ensure_flex: Option<bool>,
}

/// 统一 `UiCommand` IR 变体(`SPEC-02-R4.1`)。
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum UiCommand {
    /// 创建节点并绑定临时客户端 ID 与可选 keyed 身份。
    CreateNode {
        /// 客户端节点 ID。
        id: CommandNodeId,
        /// 节点种类。
        kind: NodeKind,
        /// 可选稳定键(用于 diff 诊断与列表身份核验)。
        key: Option<String>,
    },
    /// 更新节点属性(布局、视觉、文本度量、AX、动作意图)。
    UpdateProps {
        /// 客户端节点 ID。
        id: CommandNodeId,
        /// 属性补丁。
        patch: NodePropPatch,
    },
    /// 设置文本载荷(保持既有或显式指定 `multiline`)。
    SetText {
        /// 客户端节点 ID。
        id: CommandNodeId,
        /// 文本内容。
        text: String,
        /// 是否多行。
        multiline: bool,
    },
    /// 插入或移动子节点(`index == None` 为追加)。
    InsertChild {
        /// 父节点 ID。
        parent: CommandNodeId,
        /// 子节点 ID。
        child: CommandNodeId,
        /// 目标索引(`None` = 追加到末尾)。
        index: Option<usize>,
    },
    /// 原子卸载整棵子树(调用 [`FrameEngine::unmount_subtree`])。
    RemoveSubtree {
        /// 待卸载子树根 ID。
        id: CommandNodeId,
    },
    /// 绑定动作回调 ID 到节点点击(冒泡相位,覆盖点击子文本与键盘激活)。
    BindAction {
        /// 交互节点 ID。
        id: CommandNodeId,
        /// 动作 ID。
        action: ActionId,
    },
    /// 提交当前根节点并执行声明面选择联动收口。
    Commit {
        /// 根客户端节点 ID。
        root: CommandNodeId,
    },
}

/// Rust 侧动作处理闭包类型。
type RustActionHandler = Rc<dyn Fn()>;

/// `UiCommand` 执行器:校验前置条件、维护 `CommandNodeId ↔ NodeId` 映射、
/// 经 [`FrameEngine`] 封装命令落地并统一路由卸载与动作派发。
pub struct UiCommandExecutor {
    nodes: BTreeMap<CommandNodeId, NodeId>,
    reverse_nodes: BTreeMap<NodeId, CommandNodeId>,
    kinds: BTreeMap<CommandNodeId, NodeKind>,
    keys: BTreeMap<CommandNodeId, String>,
    text_metrics: BTreeMap<CommandNodeId, (f32, u16, Option<f32>)>,
    actions: BTreeMap<CommandNodeId, ActionId>,
    listeners: BTreeMap<NodeId, ListenerId>,
    handlers: Rc<RefCell<BTreeMap<ActionId, RustActionHandler>>>,
    fired: Rc<RefCell<Vec<ActionId>>>,
    root: Option<CommandNodeId>,
    max_nodes: Option<usize>,
    next_id: u32,
}

impl Default for UiCommandExecutor {
    fn default() -> Self {
        Self::new()
    }
}

impl UiCommandExecutor {
    /// 创建无节点上限限制的执行器。
    #[must_use]
    pub fn new() -> Self {
        Self {
            nodes: BTreeMap::new(),
            reverse_nodes: BTreeMap::new(),
            kinds: BTreeMap::new(),
            keys: BTreeMap::new(),
            text_metrics: BTreeMap::new(),
            actions: BTreeMap::new(),
            listeners: BTreeMap::new(),
            handlers: Rc::new(RefCell::new(BTreeMap::new())),
            fired: Rc::new(RefCell::new(Vec::new())),
            root: None,
            max_nodes: None,
            next_id: 1,
        }
    }

    /// 创建带存活节点上限的执行器(如 JS 宿主 `MAX_JS_NODES`)。
    #[must_use]
    pub fn with_max_nodes(max_nodes: usize) -> Self {
        let mut exec = Self::new();
        exec.max_nodes = Some(max_nodes);
        exec
    }

    /// 分配新的唯一 [`CommandNodeId`]。
    pub fn alloc_id(&mut self) -> CommandNodeId {
        let mut candidate = self.next_id;
        while self.nodes.contains_key(&CommandNodeId(candidate)) {
            candidate = candidate.wrapping_add(1).max(1);
        }
        self.next_id = candidate.wrapping_add(1).max(1);
        CommandNodeId(candidate)
    }

    /// 查询客户端 ID 对应的活 [`NodeId`]。
    #[must_use]
    pub fn resolve(&self, id: CommandNodeId) -> Option<NodeId> {
        self.nodes.get(&id).copied()
    }

    /// 查询活 [`NodeId`] 对应的客户端 ID。
    #[must_use]
    pub fn command_id_of(&self, node: NodeId) -> Option<CommandNodeId> {
        self.reverse_nodes.get(&node).copied()
    }

    /// 查询节点种类。
    #[must_use]
    pub fn kind_of(&self, id: CommandNodeId) -> Option<NodeKind> {
        self.kinds.get(&id).copied()
    }

    /// 查询节点关联的稳定键。
    #[must_use]
    pub fn key_of(&self, id: CommandNodeId) -> Option<&str> {
        self.keys.get(&id).map(String::as_str)
    }

    /// 查询最近一次 `Commit` 的根 [`NodeId`]。
    #[must_use]
    pub fn root(&self) -> Option<NodeId> {
        self.root.and_then(|id| self.resolve(id))
    }

    /// 查询最近一次 `Commit` 的根客户端 ID。
    #[must_use]
    pub fn root_command_id(&self) -> Option<CommandNodeId> {
        self.root
    }

    /// 当前追踪的存活节点数。
    #[must_use]
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// 当前追踪的动作绑定监听器数。
    #[must_use]
    pub fn listener_count(&self) -> usize {
        self.listeners.len()
    }

    /// 查询节点当前绑定的 [`ActionId`]。
    #[must_use]
    pub fn action_of(&self, id: CommandNodeId) -> Option<ActionId> {
        self.actions.get(&id).copied()
    }

    /// 注册 Rust 动作回调(点击发生时同步调用,并仍记入待排干队列)。
    pub fn register_handler<F>(&mut self, action: ActionId, callback: F)
    where
        F: Fn() + 'static,
    {
        self.handlers.borrow_mut().insert(action, Rc::new(callback));
    }

    /// 注销单个 Rust 动作回调。
    pub fn unregister_handler(&mut self, action: ActionId) -> bool {
        self.handlers.borrow_mut().remove(&action).is_some()
    }

    /// 清除全部 Rust 动作回调。
    pub fn clear_handlers(&mut self) {
        self.handlers.borrow_mut().clear();
    }

    /// 排干本帧已触发的动作 ID(保序去重,供 JS 回调表同步分发)。
    #[must_use]
    pub fn drain_fired_actions(&self) -> Vec<ActionId> {
        let mut raw = self.fired.borrow_mut();
        let mut seen = BTreeSet::new();
        let mut out = Vec::with_capacity(raw.len());
        for action in raw.drain(..) {
            if seen.insert(action) {
                out.push(action);
            }
        }
        out
    }

    /// 批量执行命令(遇错立即返回;调用方可在外层捕获并上报)。
    pub fn execute_batch(
        &mut self,
        engine: &mut FrameEngine,
        commands: impl IntoIterator<Item = UiCommand>,
    ) -> Result<(), FormaError> {
        for command in commands {
            self.execute(engine, command)?;
        }
        Ok(())
    }

    /// 执行单条 [`UiCommand`]。
    pub fn execute(
        &mut self,
        engine: &mut FrameEngine,
        command: UiCommand,
    ) -> Result<(), FormaError> {
        match command {
            UiCommand::CreateNode { id, kind, key } => {
                if self.nodes.contains_key(&id) {
                    return Err(invalid_op(format!("CommandNodeId {} already exists", id.0)));
                }
                if let Some(limit) = self.max_nodes
                    && self.nodes.len() >= limit
                {
                    return Err(invalid_op(format!("MAX_JS_NODES reached ({limit})")));
                }
                let node = engine.create_node();
                self.nodes.insert(id, node);
                self.reverse_nodes.insert(node, id);
                self.kinds.insert(id, kind);
                if let Some(key) = key {
                    self.keys.insert(id, key);
                }
                Ok(())
            }
            UiCommand::UpdateProps { id, patch } => {
                let node = self.require_node(id)?;
                validate_patch(engine, node, &patch)?;
                self.apply_patch(engine, id, node, patch)
            }
            UiCommand::SetText {
                id,
                text,
                multiline,
            } => {
                let node = self.require_node(id)?;
                let (font_size, weight, line_height) = self
                    .text_metrics
                    .get(&id)
                    .copied()
                    .unwrap_or((14.0, 400, Some(20.0)));
                engine.set_leaf_text(node, text.clone(), font_size, weight, line_height);
                engine.set_leaf_multiline(node, multiline);
                if self.kinds.get(&id) == Some(&NodeKind::Text) {
                    engine.register_ax(node, Role::Text, text)?;
                }
                Ok(())
            }
            UiCommand::InsertChild {
                parent,
                child,
                index,
            } => {
                engine.check_tree_mutation()?;
                let parent_node = self.require_node(parent)?;
                let child_node = self.require_node(child)?;
                let pos = match index {
                    None => InsertPos::Append,
                    Some(at) => {
                        let at_u32 = u32::try_from(at)
                            .map_err(|_| invalid_op(format!("invalid insert index {at}")))?;
                        InsertPos::At(at_u32)
                    }
                };
                engine.insert_child(parent_node, child_node, pos)
            }
            UiCommand::RemoveSubtree { id } => {
                engine.check_tree_mutation()?;
                let node = self.require_node(id)?;
                let collected = collect_live_subtree(engine, node);
                engine.unmount_subtree(node)?;
                for dead in collected {
                    self.listeners.remove(&dead);
                    if let Some(cmd_id) = self.reverse_nodes.remove(&dead) {
                        self.nodes.remove(&cmd_id);
                        self.kinds.remove(&cmd_id);
                        self.keys.remove(&cmd_id);
                        self.text_metrics.remove(&cmd_id);
                        self.actions.remove(&cmd_id);
                        if self.root == Some(cmd_id) {
                            self.root = None;
                        }
                    }
                }
                Ok(())
            }
            UiCommand::BindAction { id, action } => {
                let node = self.require_node(id)?;
                if let Some(old_listener) = self.listeners.remove(&node) {
                    engine.remove_listener(old_listener);
                }
                let fired = Rc::clone(&self.fired);
                let handlers = Rc::clone(&self.handlers);
                let listener = engine.add_listener(
                    node,
                    EventType::Click,
                    EventPhase::Bubble,
                    move |_event| {
                        fired.borrow_mut().push(action);
                        let handler = handlers.borrow().get(&action).cloned();
                        if let Some(callback) = handler {
                            callback();
                        }
                    },
                )?;
                self.listeners.insert(node, listener);
                self.actions.insert(id, action);
                Ok(())
            }
            UiCommand::Commit { root } => {
                let _ = self.require_node(root)?;
                self.root = Some(root);
                engine.normalize_selections()?;
                Ok(())
            }
        }
    }

    fn require_node(&self, id: CommandNodeId) -> Result<NodeId, FormaError> {
        self.nodes
            .get(&id)
            .copied()
            .ok_or_else(|| invalid_op(format!("invalid CommandNodeId {}", id.0)))
    }

    fn apply_patch(
        &mut self,
        engine: &mut FrameEngine,
        cmd_id: CommandNodeId,
        node: NodeId,
        patch: NodePropPatch,
    ) -> Result<(), FormaError> {
        let has_style = patch.width.is_some()
            || patch.height.is_some()
            || patch.min_width.is_some()
            || patch.min_height.is_some()
            || patch.max_width.is_some()
            || patch.max_height.is_some()
            || patch.padding.is_some()
            || patch.padding_insets.is_some()
            || patch.gap.is_some()
            || patch.direction.is_some()
            || patch.align.is_some()
            || patch.justify.is_some()
            || patch.overflow_hidden.is_some()
            || patch.flex_grow.is_some()
            || patch.flex_shrink.is_some()
            || patch.flex_wrap.is_some()
            || patch.ensure_flex.is_some();

        if has_style {
            let mut style = engine.styles().get(&node).cloned().unwrap_or_default();
            if patch.ensure_flex == Some(true) {
                style.display = Display::Flex;
            }
            if let Some(direction) = patch.direction {
                style.flex_direction = match direction {
                    LayoutDirection::Row => FlexDirection::Row,
                    LayoutDirection::Column => FlexDirection::Column,
                };
            }
            if let Some(align) = patch.align {
                style.align_items = match align {
                    LayoutAlign::Stretch => None,
                    LayoutAlign::Start => Some(AlignItems::Start),
                    LayoutAlign::Center => Some(AlignItems::Center),
                    LayoutAlign::End => Some(AlignItems::End),
                };
            }
            if let Some(justify) = patch.justify {
                style.justify_content = match justify {
                    LayoutJustify::Start => None,
                    LayoutJustify::Center => Some(JustifyContent::Center),
                    LayoutJustify::End => Some(JustifyContent::End),
                    LayoutJustify::SpaceBetween => Some(JustifyContent::SpaceBetween),
                    LayoutJustify::SpaceAround => Some(JustifyContent::SpaceAround),
                };
            }
            if let Some(padding) = patch.padding {
                let p = LengthPercentage::length(padding);
                style.padding = Rect {
                    left: p,
                    right: p,
                    top: p,
                    bottom: p,
                };
            }
            if let Some([top, right, bottom, left]) = patch.padding_insets {
                style.padding = Rect {
                    top: LengthPercentage::length(top),
                    right: LengthPercentage::length(right),
                    bottom: LengthPercentage::length(bottom),
                    left: LengthPercentage::length(left),
                };
            }
            if let Some(gap) = patch.gap {
                let g = LengthPercentage::length(gap);
                style.gap = Size {
                    width: g,
                    height: g,
                };
            }
            if let Some(width) = patch.width {
                style.size.width = width.map_or_else(Dimension::auto, Dimension::length);
            }
            if let Some(height) = patch.height {
                style.size.height = height.map_or_else(Dimension::auto, Dimension::length);
            }
            if let Some(min_width) = patch.min_width {
                style.min_size.width = min_width.map_or_else(Dimension::auto, Dimension::length);
            }
            if let Some(min_height) = patch.min_height {
                style.min_size.height = min_height.map_or_else(Dimension::auto, Dimension::length);
            }
            if let Some(max_width) = patch.max_width {
                style.max_size.width = max_width.map_or_else(Dimension::auto, Dimension::length);
            }
            if let Some(max_height) = patch.max_height {
                style.max_size.height = max_height.map_or_else(Dimension::auto, Dimension::length);
            }
            if let Some(overflow_hidden) = patch.overflow_hidden {
                style.overflow = if overflow_hidden {
                    Point {
                        x: Overflow::Hidden,
                        y: Overflow::Hidden,
                    }
                } else {
                    Point::default()
                };
            }
            if let Some(flex_grow) = patch.flex_grow {
                style.flex_grow = flex_grow;
            }
            if let Some(flex_shrink) = patch.flex_shrink {
                style.flex_shrink = flex_shrink;
            }
            if let Some(flex_wrap) = patch.flex_wrap {
                style.flex_wrap = if flex_wrap {
                    FlexWrap::Wrap
                } else {
                    FlexWrap::NoWrap
                };
            }
            engine.set_style(node, style)?;
        }

        if let Some(scroll_offset) = patch.scroll_offset {
            engine.set_scroll_offset(node, scroll_offset)?;
        }

        if let Some(surface) = patch.surface {
            engine.bind_surface_role(node, surface);
            if surface.is_none() {
                engine.bind_surface_material(node, None);
            }
        }
        if let Some(material) = patch.surface_material {
            engine.bind_surface_material(node, material);
        }
        if let Some(radii) = patch.corner_radii {
            engine.set_corner_radii(node, radii);
        }
        if let Some(border) = patch.border {
            engine.set_border(node, border);
        }
        if let Some(border_role) = patch.border_role {
            engine.bind_border_role(node, border_role);
        }
        if let Some(shadow) = patch.shadow {
            engine.set_shadow(node, shadow);
        }
        let custom_paint = patch.custom_paint.clone();
        if let Some(custom_paint) = custom_paint {
            engine.set_custom_paint(node, custom_paint);
        }

        if let Some(bg) = patch.background {
            apply_color_spec(engine, node, bg);
        }
        if let Some(fg) = patch.color {
            apply_color_spec(engine, node, fg);
        }

        if patch.font_size.is_some() || patch.font_weight.is_some() || patch.line_height.is_some() {
            let entry = self
                .text_metrics
                .entry(cmd_id)
                .or_insert((14.0, 400, Some(20.0)));
            if let Some(font_size) = patch.font_size {
                entry.0 = font_size;
            }
            if let Some(font_weight) = patch.font_weight {
                entry.1 = font_weight;
            }
            if let Some(line_height) = patch.line_height {
                entry.2 = line_height;
            }
        }

        if let Some(intent) = patch.intent {
            match intent {
                None | Some(ActionIntent::Primary) => engine.set_action_intent(node, None)?,
                Some(other) => engine.set_action_intent(node, Some(other))?,
            }
        }

        // AX 更新:先决定是否注册/更新角色名,再同步状态位与选择联动。
        let prev_states = engine.ax().states(node).ok().unwrap_or_default();
        if let Some(role) = patch.ax_role {
            let name = match patch.ax_name.as_deref() {
                Some(name) => name.to_owned(),
                None => engine.ax().name(node).unwrap_or_default(),
            };
            engine.register_ax(node, role, name)?;
            let mut next_states = patch.ax_states.unwrap_or(prev_states);
            apply_state_flags(&mut next_states, &patch);
            if !next_states.is_empty() {
                engine.set_ax_states(node, next_states)?;
            }
        } else {
            if let Some(name) = patch.ax_name.as_deref()
                && engine.ax().is_registered(node)
            {
                engine.set_ax_name(node, name)?;
            }
            if patch.ax_states.is_some()
                || patch.checked.is_some()
                || patch.disabled.is_some()
                || (patch.selected.is_some() && !engine.ax().is_registered(node))
            {
                let mut next_states = patch.ax_states.unwrap_or(prev_states);
                apply_state_flags(&mut next_states, &patch);
                if engine.ax().is_registered(node) {
                    engine.set_ax_states(node, next_states)?;
                }
            }
        }

        if let Some(multiselectable) = patch.multiselectable {
            engine.set_multiselectable(node, multiselectable)?;
        }
        if let Some(selected) = patch.selected
            && engine.ax().is_registered(node)
        {
            if let Ok(Some(_)) = engine.selection_container(node) {
                engine.set_selection(node, selected)?;
            } else {
                let mut states = engine.ax().states(node).ok().unwrap_or_default();
                if selected {
                    states = states.union(AxStates::SELECTED);
                } else {
                    states = states.minus(AxStates::SELECTED);
                }
                engine.set_ax_states(node, states)?;
            }
        }

        Ok(())
    }
}

fn apply_state_flags(states: &mut AxStates, patch: &NodePropPatch) {
    if let Some(checked) = patch.checked {
        *states = if checked {
            states.union(AxStates::CHECKED)
        } else {
            states.minus(AxStates::CHECKED)
        };
    }
    if let Some(selected) = patch.selected {
        *states = if selected {
            states.union(AxStates::SELECTED)
        } else {
            states.minus(AxStates::SELECTED)
        };
    }
    if let Some(disabled) = patch.disabled {
        *states = if disabled {
            states.union(AxStates::DISABLED)
        } else {
            states.minus(AxStates::DISABLED)
        };
    }
    if let Some(multiselectable) = patch.multiselectable {
        *states = if multiselectable {
            states.union(AxStates::MULTISELECTABLE)
        } else {
            states.minus(AxStates::MULTISELECTABLE)
        };
    }
}

fn apply_color_spec(engine: &mut FrameEngine, node: NodeId, spec: Option<ColorSpec>) {
    match spec {
        None => {
            engine.clear_color(node);
            engine.bind_color_role(node, None);
        }
        Some(ColorSpec::Literal(rgba)) => {
            engine.set_color(node, rgba);
            engine.bind_color_role(node, None);
        }
        Some(ColorSpec::Role { role, fallback }) => {
            if let Some(rgba) = fallback {
                engine.set_color(node, rgba);
            }
            engine.bind_color_role(node, Some(role));
        }
    }
}

fn validate_patch(
    engine: &FrameEngine,
    node: NodeId,
    patch: &NodePropPatch,
) -> Result<(), FormaError> {
    let check_dim = |v: f32, name: &str| -> Result<(), FormaError> {
        if !v.is_finite() || v < 0.0 {
            return Err(invalid_op(format!("invalid {name} value: {v}")));
        }
        Ok(())
    };
    if let Some(Some(w)) = patch.width {
        check_dim(w, "width")?;
    }
    if let Some(Some(h)) = patch.height {
        check_dim(h, "height")?;
    }
    if let Some(Some(mh)) = patch.min_height {
        check_dim(mh, "min_height")?;
    }
    if let Some(Some(mw)) = patch.min_width {
        check_dim(mw, "min_width")?;
    }
    if let Some(Some(mw)) = patch.max_width {
        check_dim(mw, "max_width")?;
    }
    if let Some(Some(mh)) = patch.max_height {
        check_dim(mh, "max_height")?;
    }
    if let Some(p) = patch.padding {
        check_dim(p, "padding")?;
    }
    if let Some(insets) = patch.padding_insets {
        for (i, v) in insets.into_iter().enumerate() {
            check_dim(v, &format!("padding_insets[{i}]"))?;
        }
    }
    if let Some(g) = patch.gap {
        check_dim(g, "gap")?;
    }
    if let Some(fg) = patch.flex_grow {
        check_dim(fg, "flex_grow")?;
    }
    if let Some(fs) = patch.flex_shrink {
        check_dim(fs, "flex_shrink")?;
    }
    if let Some(so) = patch.scroll_offset
        && !so.is_finite()
    {
        return Err(invalid_op(format!("invalid scroll_offset value: {so}")));
    }
    if let Some(fs) = patch.font_size
        && (!fs.is_finite() || fs <= 0.0)
    {
        return Err(invalid_op(format!("invalid font_size value: {fs}")));
    }
    if patch.multiselectable == Some(true) {
        let role = patch
            .ax_role
            .or_else(|| engine.ax().role(node).ok())
            .unwrap_or(Role::Generic);
        if role != Role::List {
            return Err(invalid_op("`multiselectable` requires role \"list\""));
        }
    }
    if let Some(role) = patch.ax_role
        && role.is_interactive()
    {
        let name = patch
            .ax_name
            .as_deref()
            .map(str::to_owned)
            .or_else(|| engine.ax().name(node).ok())
            .unwrap_or_default();
        if name.is_empty() {
            return Err(FormaError::MissingAccessibleName { node });
        }
    }
    Ok(())
}

fn collect_live_subtree(engine: &FrameEngine, root: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(cur) = stack.pop() {
        out.push(cur);
        if let Ok(children) = engine.tree().children(cur) {
            stack.extend(children);
        }
    }
    out
}

fn invalid_op(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

// ---------------------------------------------------------------------------
// 二进制批量编码/解码(`ArrayBuffer` 单通道传输,消除每节点三次 JSON 往返)
// ---------------------------------------------------------------------------

/// 将命令批次编码为确定性小端二进制帧。
#[must_use]
pub fn encode_batch(commands: &[UiCommand]) -> Vec<u8> {
    let mut out = Vec::with_capacity(9 + commands.len() * 24);
    out.extend_from_slice(BATCH_MAGIC);
    out.push(BATCH_VERSION);
    let count = u32::try_from(commands.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&count.to_le_bytes());
    for cmd in commands {
        match cmd {
            UiCommand::CreateNode { id, kind, key } => {
                out.push(TAG_CREATE_NODE);
                out.extend_from_slice(&id.0.to_le_bytes());
                out.push(*kind as u8);
                write_opt_str(&mut out, key.as_deref());
            }
            UiCommand::UpdateProps { id, patch } => {
                out.push(TAG_UPDATE_PROPS);
                out.extend_from_slice(&id.0.to_le_bytes());
                write_patch(&mut out, patch);
            }
            UiCommand::SetText {
                id,
                text,
                multiline,
            } => {
                out.push(TAG_SET_TEXT);
                out.extend_from_slice(&id.0.to_le_bytes());
                write_str(&mut out, text);
                out.push(u8::from(*multiline));
            }
            UiCommand::InsertChild {
                parent,
                child,
                index,
            } => {
                out.push(TAG_INSERT_CHILD);
                out.extend_from_slice(&parent.0.to_le_bytes());
                out.extend_from_slice(&child.0.to_le_bytes());
                match index {
                    None => out.push(0),
                    Some(idx) => {
                        out.push(1);
                        let v = u32::try_from(*idx).unwrap_or(u32::MAX);
                        out.extend_from_slice(&v.to_le_bytes());
                    }
                }
            }
            UiCommand::RemoveSubtree { id } => {
                out.push(TAG_REMOVE_SUBTREE);
                out.extend_from_slice(&id.0.to_le_bytes());
            }
            UiCommand::BindAction { id, action } => {
                out.push(TAG_BIND_ACTION);
                out.extend_from_slice(&id.0.to_le_bytes());
                out.extend_from_slice(&action.0.to_le_bytes());
            }
            UiCommand::Commit { root } => {
                out.push(TAG_COMMIT);
                out.extend_from_slice(&root.0.to_le_bytes());
            }
        }
    }
    out
}

/// 从确定性小端二进制帧解码命令批次。
pub fn decode_batch(bytes: &[u8]) -> Result<Vec<UiCommand>, FormaError> {
    let mut rd = Reader { bytes, pos: 0 };
    let magic = rd.read_bytes(4)?;
    if magic != BATCH_MAGIC {
        return Err(invalid_op("invalid UiCommand batch magic"));
    }
    let version = rd.read_u8()?;
    if version != BATCH_VERSION {
        return Err(invalid_op(format!(
            "unsupported UiCommand batch version {version}"
        )));
    }
    let count = rd.read_u32()? as usize;
    let mut commands = Vec::with_capacity(count.min(4096));
    for _ in 0..count {
        let tag = rd.read_u8()?;
        let cmd = match tag {
            TAG_CREATE_NODE => {
                let id = CommandNodeId(rd.read_u32()?);
                let kind = NodeKind::from_byte(rd.read_u8()?)
                    .ok_or_else(|| invalid_op("invalid NodeKind byte"))?;
                let key = rd.read_opt_str()?;
                UiCommand::CreateNode { id, kind, key }
            }
            TAG_UPDATE_PROPS => {
                let id = CommandNodeId(rd.read_u32()?);
                let patch = read_patch(&mut rd)?;
                UiCommand::UpdateProps { id, patch }
            }
            TAG_SET_TEXT => {
                let id = CommandNodeId(rd.read_u32()?);
                let text = rd.read_str()?;
                let multiline = rd.read_bool()?;
                UiCommand::SetText {
                    id,
                    text,
                    multiline,
                }
            }
            TAG_INSERT_CHILD => {
                let parent = CommandNodeId(rd.read_u32()?);
                let child = CommandNodeId(rd.read_u32()?);
                let index = match rd.read_u8()? {
                    0 => None,
                    1 => Some(rd.read_u32()? as usize),
                    b => return Err(invalid_op(format!("invalid Option tag {b}"))),
                };
                UiCommand::InsertChild {
                    parent,
                    child,
                    index,
                }
            }
            TAG_REMOVE_SUBTREE => {
                let id = CommandNodeId(rd.read_u32()?);
                UiCommand::RemoveSubtree { id }
            }
            TAG_BIND_ACTION => {
                let id = CommandNodeId(rd.read_u32()?);
                let action = ActionId(rd.read_u32()?);
                UiCommand::BindAction { id, action }
            }
            TAG_COMMIT => {
                let root = CommandNodeId(rd.read_u32()?);
                UiCommand::Commit { root }
            }
            other => return Err(invalid_op(format!("unknown UiCommand tag {other}"))),
        };
        commands.push(cmd);
    }
    if rd.pos != bytes.len() {
        return Err(invalid_op(format!(
            "trailing bytes in UiCommand batch: {}",
            bytes.len() - rd.pos
        )));
    }
    Ok(commands)
}

// 补丁位掩码常量(JS 与 Rust 必须逐位一致)。
const BIT_WIDTH: u32 = 1 << 0;
const BIT_HEIGHT: u32 = 1 << 1;
const BIT_MIN_HEIGHT: u32 = 1 << 2;
const BIT_PADDING: u32 = 1 << 3;
const BIT_GAP: u32 = 1 << 4;
const BIT_DIRECTION: u32 = 1 << 5;
const BIT_ALIGN: u32 = 1 << 6;
const BIT_JUSTIFY: u32 = 1 << 7;
const BIT_OVERFLOW_HIDDEN: u32 = 1 << 8;
const BIT_FLEX_SHRINK: u32 = 1 << 9;
const BIT_SCROLL_OFFSET: u32 = 1 << 10;
const BIT_BACKGROUND: u32 = 1 << 11;
const BIT_COLOR: u32 = 1 << 12;
const BIT_SURFACE: u32 = 1 << 13;
const BIT_FONT_SIZE: u32 = 1 << 14;
const BIT_FONT_WEIGHT: u32 = 1 << 15;
const BIT_LINE_HEIGHT: u32 = 1 << 16;
const BIT_AX_ROLE: u32 = 1 << 17;
const BIT_AX_NAME: u32 = 1 << 18;
const BIT_AX_STATES: u32 = 1 << 19;
const BIT_CHECKED: u32 = 1 << 20;
const BIT_SELECTED: u32 = 1 << 21;
const BIT_MULTISELECTABLE: u32 = 1 << 22;
const BIT_DISABLED: u32 = 1 << 23;
const BIT_VALUE: u32 = 1 << 24;
const BIT_INTENT: u32 = 1 << 25;
const BIT_ENSURE_FLEX: u32 = 1 << 26;
/// 扩展补丁位掩码存在标志(保持与 v1 帧 100% 向后兼容)。
const BIT_EXT: u32 = 1 << 31;
const EXT_BIT_PADDING_INSETS: u32 = 1 << 0;
const EXT_BIT_FLEX_GROW: u32 = 1 << 1;
const EXT_BIT_FLEX_WRAP: u32 = 1 << 2;
const EXT_BIT_MIN_WIDTH: u32 = 1 << 3;
const EXT_BIT_MAX_WIDTH: u32 = 1 << 4;
const EXT_BIT_MAX_HEIGHT: u32 = 1 << 5;

fn write_patch(out: &mut Vec<u8>, p: &NodePropPatch) {
    let mut mask = 0u32;
    if p.width.is_some() {
        mask |= BIT_WIDTH;
    }
    if p.height.is_some() {
        mask |= BIT_HEIGHT;
    }
    if p.min_height.is_some() {
        mask |= BIT_MIN_HEIGHT;
    }
    if p.padding.is_some() {
        mask |= BIT_PADDING;
    }
    if p.gap.is_some() {
        mask |= BIT_GAP;
    }
    if p.direction.is_some() {
        mask |= BIT_DIRECTION;
    }
    if p.align.is_some() {
        mask |= BIT_ALIGN;
    }
    if p.justify.is_some() {
        mask |= BIT_JUSTIFY;
    }
    if p.overflow_hidden.is_some() {
        mask |= BIT_OVERFLOW_HIDDEN;
    }
    if p.flex_shrink.is_some() {
        mask |= BIT_FLEX_SHRINK;
    }
    if p.scroll_offset.is_some() {
        mask |= BIT_SCROLL_OFFSET;
    }
    if p.background.is_some() {
        mask |= BIT_BACKGROUND;
    }
    if p.color.is_some() {
        mask |= BIT_COLOR;
    }
    if p.surface.is_some() {
        mask |= BIT_SURFACE;
    }
    if p.font_size.is_some() {
        mask |= BIT_FONT_SIZE;
    }
    if p.font_weight.is_some() {
        mask |= BIT_FONT_WEIGHT;
    }
    if p.line_height.is_some() {
        mask |= BIT_LINE_HEIGHT;
    }
    if p.ax_role.is_some() {
        mask |= BIT_AX_ROLE;
    }
    if p.ax_name.is_some() {
        mask |= BIT_AX_NAME;
    }
    if p.ax_states.is_some() {
        mask |= BIT_AX_STATES;
    }
    if p.checked.is_some() {
        mask |= BIT_CHECKED;
    }
    if p.selected.is_some() {
        mask |= BIT_SELECTED;
    }
    if p.multiselectable.is_some() {
        mask |= BIT_MULTISELECTABLE;
    }
    if p.disabled.is_some() {
        mask |= BIT_DISABLED;
    }
    if p.value.is_some() {
        mask |= BIT_VALUE;
    }
    if p.intent.is_some() {
        mask |= BIT_INTENT;
    }
    if p.ensure_flex.is_some() {
        mask |= BIT_ENSURE_FLEX;
    }
    let mut ext_mask = 0u32;
    if p.padding_insets.is_some() {
        ext_mask |= EXT_BIT_PADDING_INSETS;
    }
    if p.flex_grow.is_some() {
        ext_mask |= EXT_BIT_FLEX_GROW;
    }
    if p.flex_wrap.is_some() {
        ext_mask |= EXT_BIT_FLEX_WRAP;
    }
    if p.min_width.is_some() {
        ext_mask |= EXT_BIT_MIN_WIDTH;
    }
    if p.max_width.is_some() {
        ext_mask |= EXT_BIT_MAX_WIDTH;
    }
    if p.max_height.is_some() {
        ext_mask |= EXT_BIT_MAX_HEIGHT;
    }
    if ext_mask != 0 {
        mask |= BIT_EXT;
    }
    out.extend_from_slice(&mask.to_le_bytes());

    if let Some(v) = p.width {
        write_opt_f32(out, v);
    }
    if let Some(v) = p.height {
        write_opt_f32(out, v);
    }
    if let Some(v) = p.min_height {
        write_opt_f32(out, v);
    }
    if let Some(v) = p.padding {
        out.extend_from_slice(&v.to_le_bytes());
    }
    if let Some(v) = p.gap {
        out.extend_from_slice(&v.to_le_bytes());
    }
    if let Some(v) = p.direction {
        out.push(v as u8);
    }
    if let Some(v) = p.align {
        out.push(v as u8);
    }
    if let Some(v) = p.justify {
        out.push(v as u8);
    }
    if let Some(v) = p.overflow_hidden {
        out.push(u8::from(v));
    }
    if let Some(v) = p.flex_shrink {
        out.extend_from_slice(&v.to_le_bytes());
    }
    if let Some(v) = p.scroll_offset {
        out.extend_from_slice(&v.to_le_bytes());
    }
    if let Some(v) = p.background {
        write_opt_color(out, v);
    }
    if let Some(v) = p.color {
        write_opt_color(out, v);
    }
    if let Some(v) = p.surface {
        match v {
            None => out.push(0),
            Some(r) => {
                out.push(1);
                out.push(encode_surface_role(r));
            }
        }
    }
    if let Some(v) = p.font_size {
        out.extend_from_slice(&v.to_le_bytes());
    }
    if let Some(v) = p.font_weight {
        out.extend_from_slice(&v.to_le_bytes());
    }
    if let Some(v) = p.line_height {
        write_opt_f32(out, v);
    }
    if let Some(v) = p.ax_role {
        out.push(encode_ax_role(v));
    }
    if let Some(ref v) = p.ax_name {
        write_str(out, v);
    }
    if let Some(v) = p.ax_states {
        out.extend_from_slice(&v.bits().to_le_bytes());
    }
    if let Some(v) = p.checked {
        out.push(u8::from(v));
    }
    if let Some(v) = p.selected {
        out.push(u8::from(v));
    }
    if let Some(v) = p.multiselectable {
        out.push(u8::from(v));
    }
    if let Some(v) = p.disabled {
        out.push(u8::from(v));
    }
    if let Some(ref v) = p.value {
        write_str(out, v);
    }
    if let Some(v) = p.intent {
        match v {
            None => out.push(0),
            Some(ActionIntent::Primary) => out.push(1),
            Some(ActionIntent::Secondary) => out.push(2),
            Some(ActionIntent::Destructive) => out.push(3),
        }
    }
    if let Some(v) = p.ensure_flex {
        out.push(u8::from(v));
    }
    if ext_mask != 0 {
        out.extend_from_slice(&ext_mask.to_le_bytes());
        if let Some(insets) = p.padding_insets {
            for v in insets {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        if let Some(v) = p.flex_grow {
            out.extend_from_slice(&v.to_le_bytes());
        }
        if let Some(v) = p.flex_wrap {
            out.push(u8::from(v));
        }
        if let Some(v) = p.min_width {
            write_opt_f32(out, v);
        }
        if let Some(v) = p.max_width {
            write_opt_f32(out, v);
        }
        if let Some(v) = p.max_height {
            write_opt_f32(out, v);
        }
    }
}

fn read_patch(rd: &mut Reader<'_>) -> Result<NodePropPatch, FormaError> {
    let mask = rd.read_u32()?;
    let mut p = NodePropPatch::default();
    if mask & BIT_WIDTH != 0 {
        p.width = Some(rd.read_opt_f32()?);
    }
    if mask & BIT_HEIGHT != 0 {
        p.height = Some(rd.read_opt_f32()?);
    }
    if mask & BIT_MIN_HEIGHT != 0 {
        p.min_height = Some(rd.read_opt_f32()?);
    }
    if mask & BIT_PADDING != 0 {
        p.padding = Some(rd.read_f32()?);
    }
    if mask & BIT_GAP != 0 {
        p.gap = Some(rd.read_f32()?);
    }
    if mask & BIT_DIRECTION != 0 {
        p.direction = Some(
            LayoutDirection::from_byte(rd.read_u8()?)
                .ok_or_else(|| invalid_op("invalid LayoutDirection byte"))?,
        );
    }
    if mask & BIT_ALIGN != 0 {
        p.align = Some(
            LayoutAlign::from_byte(rd.read_u8()?)
                .ok_or_else(|| invalid_op("invalid LayoutAlign byte"))?,
        );
    }
    if mask & BIT_JUSTIFY != 0 {
        p.justify = Some(
            LayoutJustify::from_byte(rd.read_u8()?)
                .ok_or_else(|| invalid_op("invalid LayoutJustify byte"))?,
        );
    }
    if mask & BIT_OVERFLOW_HIDDEN != 0 {
        p.overflow_hidden = Some(rd.read_bool()?);
    }
    if mask & BIT_FLEX_SHRINK != 0 {
        p.flex_shrink = Some(rd.read_f32()?);
    }
    if mask & BIT_SCROLL_OFFSET != 0 {
        p.scroll_offset = Some(rd.read_f32()?);
    }
    if mask & BIT_BACKGROUND != 0 {
        p.background = Some(rd.read_opt_color()?);
    }
    if mask & BIT_COLOR != 0 {
        p.color = Some(rd.read_opt_color()?);
    }
    if mask & BIT_SURFACE != 0 {
        p.surface = Some(match rd.read_u8()? {
            0 => None,
            1 => Some(decode_surface_role(rd.read_u8()?)?),
            b => return Err(invalid_op(format!("invalid surface tag {b}"))),
        });
    }
    if mask & BIT_FONT_SIZE != 0 {
        p.font_size = Some(rd.read_f32()?);
    }
    if mask & BIT_FONT_WEIGHT != 0 {
        p.font_weight = Some(rd.read_u16()?);
    }
    if mask & BIT_LINE_HEIGHT != 0 {
        p.line_height = Some(rd.read_opt_f32()?);
    }
    if mask & BIT_AX_ROLE != 0 {
        p.ax_role = Some(decode_ax_role(rd.read_u8()?)?);
    }
    if mask & BIT_AX_NAME != 0 {
        p.ax_name = Some(rd.read_str()?);
    }
    if mask & BIT_AX_STATES != 0 {
        p.ax_states = Some(ax_states_from_bits(rd.read_u16()?));
    }
    if mask & BIT_CHECKED != 0 {
        p.checked = Some(rd.read_bool()?);
    }
    if mask & BIT_SELECTED != 0 {
        p.selected = Some(rd.read_bool()?);
    }
    if mask & BIT_MULTISELECTABLE != 0 {
        p.multiselectable = Some(rd.read_bool()?);
    }
    if mask & BIT_DISABLED != 0 {
        p.disabled = Some(rd.read_bool()?);
    }
    if mask & BIT_VALUE != 0 {
        p.value = Some(rd.read_str()?);
    }
    if mask & BIT_INTENT != 0 {
        p.intent = Some(match rd.read_u8()? {
            0 => None,
            1 => Some(ActionIntent::Primary),
            2 => Some(ActionIntent::Secondary),
            3 => Some(ActionIntent::Destructive),
            b => return Err(invalid_op(format!("invalid intent byte {b}"))),
        });
    }
    if mask & BIT_ENSURE_FLEX != 0 {
        p.ensure_flex = Some(rd.read_bool()?);
    }
    if mask & BIT_EXT != 0 {
        let ext_mask = rd.read_u32()?;
        if ext_mask & EXT_BIT_PADDING_INSETS != 0 {
            p.padding_insets = Some([
                rd.read_f32()?,
                rd.read_f32()?,
                rd.read_f32()?,
                rd.read_f32()?,
            ]);
        }
        if ext_mask & EXT_BIT_FLEX_GROW != 0 {
            p.flex_grow = Some(rd.read_f32()?);
        }
        if ext_mask & EXT_BIT_FLEX_WRAP != 0 {
            p.flex_wrap = Some(rd.read_bool()?);
        }
        if ext_mask & EXT_BIT_MIN_WIDTH != 0 {
            p.min_width = Some(rd.read_opt_f32()?);
        }
        if ext_mask & EXT_BIT_MAX_WIDTH != 0 {
            p.max_width = Some(rd.read_opt_f32()?);
        }
        if ext_mask & EXT_BIT_MAX_HEIGHT != 0 {
            p.max_height = Some(rd.read_opt_f32()?);
        }
    }
    Ok(p)
}

fn write_str(out: &mut Vec<u8>, s: &str) {
    let len = u32::try_from(s.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn write_opt_str(out: &mut Vec<u8>, s: Option<&str>) {
    match s {
        None => out.push(0),
        Some(v) => {
            out.push(1);
            write_str(out, v);
        }
    }
}

fn write_opt_f32(out: &mut Vec<u8>, v: Option<f32>) {
    match v {
        None => out.push(0),
        Some(f) => {
            out.push(1);
            out.extend_from_slice(&f.to_le_bytes());
        }
    }
}

fn write_opt_color(out: &mut Vec<u8>, spec: Option<ColorSpec>) {
    match spec {
        None => out.push(0),
        Some(ColorSpec::Literal(rgba)) => {
            out.push(1);
            out.extend_from_slice(&rgba);
        }
        Some(ColorSpec::Role { role, fallback }) => {
            out.push(2);
            out.push(encode_color_role(role));
            match fallback {
                None => out.push(0),
                Some(rgba) => {
                    out.push(1);
                    out.extend_from_slice(&rgba);
                }
            }
        }
    }
}

fn ax_states_from_bits(bits: u16) -> AxStates {
    let mut out = AxStates::default();
    for flag in [
        AxStates::FOCUSED,
        AxStates::DISABLED,
        AxStates::CHECKED,
        AxStates::EXPANDED,
        AxStates::SELECTED,
        AxStates::REQUIRED,
        AxStates::READONLY,
        AxStates::MULTISELECTABLE,
    ] {
        if bits & flag.bits() != 0 {
            out = out.union(flag);
        }
    }
    out
}

const fn encode_color_role(role: ColorRole) -> u8 {
    match role {
        ColorRole::Background => 0,
        ColorRole::Surface => 1,
        ColorRole::Elevated => 2,
        ColorRole::Text => 3,
        ColorRole::TextMuted => 4,
        ColorRole::Accent => 5,
        ColorRole::OnAccent => 6,
        ColorRole::Danger => 7,
        ColorRole::Border => 8,
        ColorRole::FocusRing => 9,
        ColorRole::Success => 10,
        ColorRole::Warning => 11,
        ColorRole::Info => 12,
    }
}

fn decode_color_role(b: u8) -> Result<ColorRole, FormaError> {
    match b {
        0 => Ok(ColorRole::Background),
        1 => Ok(ColorRole::Surface),
        2 => Ok(ColorRole::Elevated),
        3 => Ok(ColorRole::Text),
        4 => Ok(ColorRole::TextMuted),
        5 => Ok(ColorRole::Accent),
        6 => Ok(ColorRole::OnAccent),
        7 => Ok(ColorRole::Danger),
        8 => Ok(ColorRole::Border),
        9 => Ok(ColorRole::FocusRing),
        10 => Ok(ColorRole::Success),
        11 => Ok(ColorRole::Warning),
        12 => Ok(ColorRole::Info),
        _ => Err(invalid_op(format!("invalid ColorRole byte {b}"))),
    }
}

const fn encode_surface_role(role: SurfaceRole) -> u8 {
    match role {
        SurfaceRole::Canvas => 0,
        SurfaceRole::Elevated => 1,
        SurfaceRole::Chrome => 2,
        SurfaceRole::Transient => 3,
        SurfaceRole::Scrim => 4,
    }
}

fn decode_surface_role(b: u8) -> Result<SurfaceRole, FormaError> {
    match b {
        0 => Ok(SurfaceRole::Canvas),
        1 => Ok(SurfaceRole::Elevated),
        2 => Ok(SurfaceRole::Chrome),
        3 => Ok(SurfaceRole::Transient),
        4 => Ok(SurfaceRole::Scrim),
        _ => Err(invalid_op(format!("invalid SurfaceRole byte {b}"))),
    }
}

const fn encode_ax_role(role: Role) -> u8 {
    match role {
        Role::Generic => 0,
        Role::Button => 1,
        Role::TextInput => 2,
        Role::Switch => 3,
        Role::Checkbox => 4,
        Role::Radio => 5,
        Role::Link => 6,
        Role::Slider => 7,
        Role::Tab => 8,
        Role::TabPanel => 9,
        Role::Dialog => 10,
        Role::Image => 11,
        Role::Text => 12,
        Role::Heading => 13,
        Role::List => 14,
        Role::ListItem => 15,
        Role::Navigation => 16,
        Role::ProgressBar => 17,
        Role::Alert => 18,
        Role::Menu => 19,
        Role::MenuItem => 20,
        Role::Tree => 21,
        Role::Grid => 22,
        Role::ComboBox => 23,
        Role::Tooltip => 24,
        Role::TabList => 25,
        Role::Status => 26,
    }
}

fn decode_ax_role(b: u8) -> Result<Role, FormaError> {
    match b {
        0 => Ok(Role::Generic),
        1 => Ok(Role::Button),
        2 => Ok(Role::TextInput),
        3 => Ok(Role::Switch),
        4 => Ok(Role::Checkbox),
        5 => Ok(Role::Radio),
        6 => Ok(Role::Link),
        7 => Ok(Role::Slider),
        8 => Ok(Role::Tab),
        9 => Ok(Role::TabPanel),
        10 => Ok(Role::Dialog),
        11 => Ok(Role::Image),
        12 => Ok(Role::Text),
        13 => Ok(Role::Heading),
        14 => Ok(Role::List),
        15 => Ok(Role::ListItem),
        16 => Ok(Role::Navigation),
        17 => Ok(Role::ProgressBar),
        18 => Ok(Role::Alert),
        19 => Ok(Role::Menu),
        20 => Ok(Role::MenuItem),
        21 => Ok(Role::Tree),
        22 => Ok(Role::Grid),
        23 => Ok(Role::ComboBox),
        24 => Ok(Role::Tooltip),
        25 => Ok(Role::TabList),
        26 => Ok(Role::Status),
        _ => Err(invalid_op(format!("invalid Role byte {b}"))),
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], FormaError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| invalid_op("UiCommand buffer overflow"))?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| invalid_op("unexpected EOF in UiCommand batch"))?;
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, FormaError> {
        Ok(self.read_bytes(1)?[0])
    }

    fn read_bool(&mut self) -> Result<bool, FormaError> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            b => Err(invalid_op(format!("invalid bool byte {b}"))),
        }
    }

    fn read_u16(&mut self) -> Result<u16, FormaError> {
        let b = self.read_bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, FormaError> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_f32(&mut self) -> Result<f32, FormaError> {
        let b = self.read_bytes(4)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_opt_f32(&mut self) -> Result<Option<f32>, FormaError> {
        match self.read_u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.read_f32()?)),
            b => Err(invalid_op(format!("invalid Option<f32> tag {b}"))),
        }
    }

    fn read_str(&mut self) -> Result<String, FormaError> {
        let len = self.read_u32()? as usize;
        let bytes = self.read_bytes(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|err| invalid_op(format!("invalid utf-8 in UiCommand: {err}")))
    }

    fn read_opt_str(&mut self) -> Result<Option<String>, FormaError> {
        match self.read_u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.read_str()?)),
            b => Err(invalid_op(format!("invalid Option<String> tag {b}"))),
        }
    }

    fn read_opt_color(&mut self) -> Result<Option<ColorSpec>, FormaError> {
        match self.read_u8()? {
            0 => Ok(None),
            1 => {
                let b = self.read_bytes(4)?;
                Ok(Some(ColorSpec::Literal([b[0], b[1], b[2], b[3]])))
            }
            2 => {
                let role = decode_color_role(self.read_u8()?)?;
                let fallback = match self.read_u8()? {
                    0 => None,
                    1 => {
                        let b = self.read_bytes(4)?;
                        Some([b[0], b[1], b[2], b[3]])
                    }
                    b => return Err(invalid_op(format!("invalid color fallback tag {b}"))),
                };
                Ok(Some(ColorSpec::Role { role, fallback }))
            }
            b => Err(invalid_op(format!("invalid ColorSpec tag {b}"))),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use forma_kernel::ReactiveGraph;

    fn engine() -> FrameEngine {
        FrameEngine::new(Size {
            width: 320.0,
            height: 240.0,
        })
    }

    #[test]
    fn binary_roundtrip_covers_all_variants() {
        let commands = vec![
            UiCommand::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKind::View,
                key: Some("root".into()),
            },
            UiCommand::UpdateProps {
                id: CommandNodeId(1),
                patch: NodePropPatch {
                    width: Some(Some(320.0)),
                    height: Some(Some(240.0)),
                    min_width: Some(Some(100.0)),
                    min_height: Some(Some(40.0)),
                    max_width: Some(Some(640.0)),
                    max_height: Some(Some(480.0)),
                    padding: Some(8.0),
                    padding_insets: Some([4.0, 8.0, 12.0, 16.0]),
                    gap: Some(4.0),
                    direction: Some(LayoutDirection::Column),
                    align: Some(LayoutAlign::Center),
                    justify: Some(LayoutJustify::SpaceAround),
                    overflow_hidden: Some(true),
                    flex_grow: Some(1.5),
                    flex_shrink: Some(0.0),
                    flex_wrap: Some(true),
                    scroll_offset: Some(20.0),
                    background: Some(Some(ColorSpec::Role {
                        role: ColorRole::Background,
                        fallback: Some([255, 255, 255, 255]),
                    })),
                    color: Some(Some(ColorSpec::Literal([1, 2, 3, 255]))),
                    surface: Some(Some(SurfaceRole::Chrome)),
                    surface_material: None,
                    font_size: Some(16.0),
                    font_weight: Some(600),
                    line_height: Some(Some(22.0)),
                    ax_role: Some(Role::Button),
                    ax_name: Some("提交".into()),
                    ax_states: Some(AxStates::CHECKED),
                    checked: Some(true),
                    selected: Some(false),
                    multiselectable: Some(false),
                    disabled: Some(false),
                    value: Some("v".into()),
                    intent: Some(Some(ActionIntent::Destructive)),
                    ensure_flex: Some(true),
                    ..NodePropPatch::default()
                },
            },
            UiCommand::SetText {
                id: CommandNodeId(1),
                text: "你好".into(),
                multiline: true,
            },
            UiCommand::InsertChild {
                parent: CommandNodeId(1),
                child: CommandNodeId(2),
                index: Some(0),
            },
            UiCommand::BindAction {
                id: CommandNodeId(1),
                action: ActionId(42),
            },
            UiCommand::RemoveSubtree {
                id: CommandNodeId(2),
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ];
        let encoded = encode_batch(&commands);
        let decoded = decode_batch(&encoded).unwrap();
        assert_eq!(decoded, commands);
    }

    #[test]
    fn executor_validates_before_mutation_and_unmounts_cleanly() {
        let mut engine = engine();
        let mut exec = UiCommandExecutor::new();
        let baseline = engine.table_counts();

        let root = CommandNodeId(1);
        let btn = CommandNodeId(2);
        let lbl = CommandNodeId(3);
        exec.execute_batch(
            &mut engine,
            vec![
                UiCommand::CreateNode {
                    id: root,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::CreateNode {
                    id: btn,
                    kind: NodeKind::Button,
                    key: Some("b".into()),
                },
                UiCommand::UpdateProps {
                    id: btn,
                    patch: NodePropPatch {
                        ensure_flex: Some(true),
                        width: Some(Some(100.0)),
                        height: Some(Some(40.0)),
                        ax_role: Some(Role::Button),
                        ax_name: Some("Run".into()),
                        background: Some(Some(ColorSpec::Role {
                            role: ColorRole::Accent,
                            fallback: Some([59, 130, 246, 255]),
                        })),
                        ..NodePropPatch::default()
                    },
                },
                UiCommand::CreateNode {
                    id: lbl,
                    kind: NodeKind::Text,
                    key: None,
                },
                UiCommand::SetText {
                    id: lbl,
                    text: "Run".into(),
                    multiline: false,
                },
                UiCommand::InsertChild {
                    parent: btn,
                    child: lbl,
                    index: None,
                },
                UiCommand::InsertChild {
                    parent: root,
                    child: btn,
                    index: None,
                },
                UiCommand::BindAction {
                    id: btn,
                    action: ActionId(7),
                },
                UiCommand::Commit { root },
            ],
        )
        .unwrap();

        // Invalid multiselectable on non-list button fails cleanly.
        let err = exec
            .execute(
                &mut engine,
                UiCommand::UpdateProps {
                    id: btn,
                    patch: NodePropPatch {
                        multiselectable: Some(true),
                        ..NodePropPatch::default()
                    },
                },
            )
            .unwrap_err();
        assert!(err.to_string().contains("multiselectable"));

        // Action fires on button click.
        let hits = Rc::new(RefCell::new(0usize));
        let hits_cb = Rc::clone(&hits);
        exec.register_handler(ActionId(7), move || *hits_cb.borrow_mut() += 1);
        let btn_node = exec.resolve(btn).unwrap();
        engine
            .dispatch_event(EventType::Click, forma_kernel::InputSource::Human, btn_node)
            .unwrap();
        assert_eq!(*hits.borrow(), 1);
        assert_eq!(exec.drain_fired_actions(), vec![ActionId(7)]);

        // Unmount returns all tables to baseline.
        let root_node = exec.resolve(root).unwrap();
        engine.tick(&ReactiveGraph::new(), root_node).unwrap();
        exec.execute(&mut engine, UiCommand::RemoveSubtree { id: root })
            .unwrap();
        assert_eq!(exec.node_count(), 0);
        assert_eq!(exec.listener_count(), 0);
        assert_eq!(engine.table_counts(), baseline);
    }

    #[test]
    fn executor_applies_extended_layout_patch_fields() {
        let mut engine = engine();
        let mut exec = UiCommandExecutor::new();
        let id = CommandNodeId(1);
        exec.execute_batch(
            &mut engine,
            vec![
                UiCommand::CreateNode {
                    id,
                    kind: NodeKind::View,
                    key: None,
                },
                UiCommand::UpdateProps {
                    id,
                    patch: NodePropPatch {
                        ensure_flex: Some(true),
                        padding: Some(2.0),
                        padding_insets: Some([4.0, 8.0, 12.0, 16.0]),
                        flex_grow: Some(2.0),
                        flex_wrap: Some(true),
                        justify: Some(LayoutJustify::SpaceAround),
                        min_width: Some(Some(100.0)),
                        max_width: Some(Some(400.0)),
                        max_height: Some(Some(300.0)),
                        ..NodePropPatch::default()
                    },
                },
                UiCommand::Commit { root: id },
            ],
        )
        .unwrap();
        let node = exec.resolve(id).unwrap();
        let style = engine.style(node).unwrap();
        // padding_insets takes precedence over uniform padding.
        assert_eq!(style.padding.top, LengthPercentage::length(4.0));
        assert_eq!(style.padding.right, LengthPercentage::length(8.0));
        assert_eq!(style.padding.bottom, LengthPercentage::length(12.0));
        assert_eq!(style.padding.left, LengthPercentage::length(16.0));
        assert_eq!(style.flex_grow, 2.0);
        assert_eq!(style.flex_wrap, FlexWrap::Wrap);
        assert_eq!(style.justify_content, Some(JustifyContent::SpaceAround));
        assert_eq!(style.min_size.width, Dimension::length(100.0));
        assert_eq!(style.max_size.width, Dimension::length(400.0));
        assert_eq!(style.max_size.height, Dimension::length(300.0));
    }
}
