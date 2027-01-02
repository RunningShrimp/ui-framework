//! 一次性挂载与增量更新:经统一 `FUIC` v2 命令 IR 与 [`UiCommandExecutor`] 落到 `FrameEngine`。
//!
//! 语义登记表、行动表与手势回调表交给宿主(`sync_semantics` 做 AX 校验与选择联动收口),
//! 所有节点创建/修饰流/文本/插入/重排/卸载统一通过 [`UiCommand`] 批次执行(`SPEC-V2-02` §4.3)。

use forma_design::BoxShadowSpec;
use forma_design::FillBinding;
use forma_design::dlp::ShadowLevel;
use forma_design::primitives::MaterialTier;
use forma_kernel::{
    ActionIntent, AxRelation, AxStates, ColorRole, CommandId, EventPhase, EventType, FormaError,
    InsertPos, ListenerId, NodeId, ResolvedMaterial, ResolvedTokenSet, RiskTier, Role, SurfaceRole,
};
use forma_runtime::ir_schema::NodeKind;
use forma_runtime::modifier::CustomPaintSpec;
use forma_runtime::{
    BorderSpec, CallbackId, ColorSpec, CommandNodeId, CustomPaint, FrameEngine, Gesture,
    GestureBinding, GestureOutcome, Insets, LayoutAlign, LayoutDirection, LayoutJustify, LeafSpan,
    ModifierMode, ModifierOp, OverlayEntry, Point, RadiusSpec, SizeSpec, UiCommand,
    UiCommandExecutor, UiEvent,
};

use crate::view::{
    Align, Direction, Element, Justify, LocalStateSpec, OverlaySpec, Text, TextKind, View,
};

/// 语义登记项(节点 + 角色 + 名字;宿主据此落 AX 树)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Semantic {
    /// 节点。
    pub node: NodeId,
    /// 无障碍角色。
    pub role: Role,
    /// 无障碍名(交互节点的空名由 [`sync_semantics`] / `UiCommandExecutor` 拒绝)。
    pub name: String,
    /// 无障碍状态位掩码(选中/禁用等;M8 表单元数据)。
    pub states: AxStates,
}

/// 把 `mount`/`update` 收集的语义登记进无障碍树并收口选择联动(`AX-M19`)。
pub fn sync_semantics(engine: &mut FrameEngine, semantics: &[Semantic]) -> Result<(), FormaError> {
    for semantic in semantics {
        engine.register_ax(semantic.node, semantic.role, &semantic.name)?;
        if !semantic.states.is_empty() {
            engine.set_ax_states(semantic.node, semantic.states)?;
        }
    }
    engine.normalize_selections()?;
    Ok(())
}

#[inline]
const fn pack_node_ord(id: NodeId) -> u64 {
    ((id.index as u64) << 32) | (id.generation as u64)
}

#[inline(never)]
fn find_u64_key(keys: &[u64], key: u64) -> Result<usize, usize> {
    keys.binary_search(&key)
}

#[inline(never)]
fn find_str_key(keys: &[String], key: &str) -> Result<usize, usize> {
    keys.binary_search_by(|k| k.as_str().cmp(key))
}

#[derive(Default)]
struct U64Set(Vec<u64>);

impl U64Set {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn contains(&self, key: u64) -> bool {
        find_u64_key(&self.0, key).is_ok()
    }

    fn insert(&mut self, key: u64) -> bool {
        match find_u64_key(&self.0, key) {
            Ok(_) => false,
            Err(idx) => {
                self.0.insert(idx, key);
                true
            }
        }
    }
}

struct U64Map<V> {
    keys: Vec<u64>,
    vals: Vec<V>,
}

impl<V> U64Map<V> {
    fn new() -> Self {
        Self {
            keys: Vec::new(),
            vals: Vec::new(),
        }
    }

    fn get(&self, key: u64) -> Option<&V> {
        let idx = find_u64_key(&self.keys, key).ok()?;
        self.vals.get(idx)
    }

    fn insert(&mut self, key: u64, val: V) {
        match find_u64_key(&self.keys, key) {
            Ok(idx) => {
                self.vals[idx] = val;
            }
            Err(idx) => {
                self.keys.insert(idx, key);
                self.vals.insert(idx, val);
            }
        }
    }
}

#[derive(Default)]
struct StrSet(Vec<String>);

impl StrSet {
    fn contains(&self, key: &str) -> bool {
        find_str_key(&self.0, key).is_ok()
    }

    fn insert(&mut self, key: String) -> bool {
        match find_str_key(&self.0, &key) {
            Ok(_) => false,
            Err(idx) => {
                self.0.insert(idx, key);
                true
            }
        }
    }
}

struct StrMap<V> {
    keys: Vec<String>,
    vals: Vec<V>,
}

impl<V> Default for StrMap<V> {
    fn default() -> Self {
        Self {
            keys: Vec::new(),
            vals: Vec::new(),
        }
    }
}

impl<V> StrMap<V> {
    fn contains_key(&self, key: &str) -> bool {
        find_str_key(&self.keys, key).is_ok()
    }

    fn get(&self, key: &str) -> Option<&V> {
        let idx = find_str_key(&self.keys, key).ok()?;
        self.vals.get(idx)
    }

    fn insert(&mut self, key: String, val: V) -> Option<V> {
        match find_str_key(&self.keys, &key) {
            Ok(idx) => Some(core::mem::replace(&mut self.vals[idx], val)),
            Err(idx) => {
                self.keys.insert(idx, key);
                self.vals.insert(idx, val);
                None
            }
        }
    }

    fn remove(&mut self, key: &str) -> Option<V> {
        let idx = find_str_key(&self.keys, key).ok()?;
        self.keys.remove(idx);
        Some(self.vals.remove(idx))
    }

    fn values(&self) -> &[V] {
        &self.vals
    }
}

/// 把 `mounted.overlays` 同步进 [`FrameEngine`] 的顶层 Portal 浮层栈。
///
/// 仅移除属于当前 `mounted` 子树但已不在 `mounted.overlays` 中的旧浮层,
/// 不会误关闭其他独立挂载的弹窗。
pub fn sync_overlays(engine: &mut FrameEngine, mounted: &Mounted) -> Result<(), FormaError> {
    let mut desired = U64Set::default();
    for &(node, _) in &mounted.overlays {
        desired.insert(pack_node_ord(node));
    }
    let stale: Vec<NodeId> = engine
        .overlays()
        .iter()
        .map(|entry| entry.node)
        .filter(|node| {
            mounted.executor.command_id_of(*node).is_some()
                && !desired.contains(pack_node_ord(*node))
        })
        .collect();
    if !stale.is_empty() {
        let kept: Vec<(OverlayEntry, bool)> = engine
            .overlays()
            .iter()
            .copied()
            .filter(|entry| !stale.contains(&entry.node))
            .map(|entry| (entry, engine.is_overlay_trapped(entry.node)))
            .collect();
        while engine.pop_overlay().is_some() {}
        for (entry, trapped) in kept {
            let _ = engine.push_overlay_with_trap(entry, trapped);
        }
    }
    let mut existing = U64Set::default();
    for entry in engine.overlays() {
        existing.insert(pack_node_ord(entry.node));
    }
    for &(node, spec) in &mounted.overlays {
        if !existing.contains(pack_node_ord(node)) {
            engine.push_overlay_with_trap(
                OverlayEntry {
                    node,
                    kind: spec.kind,
                    anchor: None,
                    dismiss_on_outside: spec.dismiss_on_outside,
                    modal_scrim: spec.modal_scrim,
                },
                spec.trap_focus,
            )?;
        }
    }
    Ok(())
}

/// 同时同步无障碍语义与 Portal 浮层栈。
pub fn sync_mounted(engine: &mut FrameEngine, mounted: &Mounted) -> Result<(), FormaError> {
    sync_semantics(engine, &mounted.semantics)?;
    sync_overlays(engine, mounted)?;
    Ok(())
}

/// 查询指定行动名对应的节点当前是否处于激活拖拽态,并返回累计拖拽位移。
#[must_use]
pub fn active_drag_for_action(
    engine: &FrameEngine,
    mounted: &Mounted,
    action: &str,
) -> Option<Point<f32>> {
    let (drag_node, delta) = engine.active_drag_delta()?;
    mounted
        .actions
        .iter()
        .find(|a| a.name == action && a.node == drag_node)
        .map(|_| delta)
}

/// 行动绑定(名字 → 节点;宿主用 [`bind`] 挂点击闭包)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActionRef {
    /// 行动名(与 `Button::action` 对应)。
    pub name: String,
    /// 触发节点(按钮容器;点击经冒泡到达)。
    pub node: NodeId,
}

/// UI-as-API 行动声明(`ai-native` §2.3 族 2 `invoke_agent_action` 的注册项)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentActionRef {
    /// 行动名(全局唯一;宿主映射为 MCP 工具名)。
    pub name: String,
    /// 一句可读描述(AI 选工具依据)。
    pub description: String,
    /// 风险分级(`Destructive` 必挂 HITL 审批盾)。
    pub risk: RiskTier,
    /// 触发节点。
    pub node: NodeId,
}

/// 已挂载的手势回调绑定记录(供 [`crate::app::MountedApp`] 分发 `drain_gesture_outcomes`)。
#[derive(Clone, Debug, PartialEq)]
pub struct GestureCallbackRef {
    /// 目标节点。
    pub node: NodeId,
    /// 注册的手势定义。
    pub gesture: Gesture,
    /// 可选类型化命令 ID。
    pub command: Option<CommandId>,
    /// 可选宿主回调 ID。
    pub callback: Option<CallbackId>,
}

fn gesture_matches(gesture: &Gesture, outcome: &GestureOutcome) -> bool {
    match gesture {
        Gesture::Combine(_, children) => {
            children.iter().any(|child| gesture_matches(child, outcome))
        }
        Gesture::Tap => matches!(outcome, GestureOutcome::Tap { .. }),
        Gesture::DoubleTap { .. } => matches!(outcome, GestureOutcome::DoubleTap { .. }),
        Gesture::LongPress { .. } => matches!(outcome, GestureOutcome::LongPress { .. }),
        Gesture::Drag { .. } => matches!(outcome, GestureOutcome::Drag { .. }),
        Gesture::Pinch => matches!(outcome, GestureOutcome::Pinch { .. }),
        Gesture::Pan => matches!(outcome, GestureOutcome::Pan { .. }),
        Gesture::EdgeSwipe { edge: expected, .. } => {
            matches!(outcome, GestureOutcome::EdgeSwipe { edge, .. } if edge == expected)
        }
    }
}

impl GestureCallbackRef {
    /// 判断该记录是否匹配给定手势识别结果(支持递归匹配 `Gesture::Combine` 子手势)。
    #[must_use]
    pub fn matches(&self, outcome: &GestureOutcome) -> bool {
        let node = match outcome {
            GestureOutcome::Tap { node, .. }
            | GestureOutcome::DoubleTap { node, .. }
            | GestureOutcome::LongPress { node, .. }
            | GestureOutcome::Drag { node, .. }
            | GestureOutcome::Pinch { node, .. }
            | GestureOutcome::Pan { node, .. }
            | GestureOutcome::EdgeSwipe { node, .. } => *node,
        };
        self.node == node && gesture_matches(&self.gesture, outcome)
    }
}

/// 非受控复合控件的交互节点绑定(供 `MountedApp` 写入 `NodeStateStore`)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum LocalStateBinding {
    TabItem {
        node: NodeId,
        owner: NodeId,
        count: usize,
        index: usize,
    },
    AccordionHeader {
        node: NodeId,
        owner: NodeId,
    },
    VirtualJumpLatest {
        node: NodeId,
        owner: NodeId,
    },
}

/// 挂载结果(保留视图快照与 [`UiCommandExecutor`] 供增量更新/原子卸载/事件排空)。
pub struct Mounted {
    /// 挂载出的子树根。
    pub root: NodeId,
    /// 语义登记表(先父后子,深度优先)。
    pub semantics: Vec<Semantic>,
    /// 行动表(先父后子)。
    pub actions: Vec<ActionRef>,
    /// UI-as-API 行动表(仅带 `agent_action` 声明的节点;先父后子)。
    pub agent_actions: Vec<AgentActionRef>,
    /// 声明式浮层表(先父后子;交由 [`sync_overlays`] 同步到引擎 Portal 栈)。
    pub overlays: Vec<(NodeId, OverlaySpec)>,
    /// 直接注册的手势回调表(完整保留无障碍退路语义)。
    pub gesture_callbacks: Vec<GestureCallbackRef>,
    pub(crate) local_state_bindings: Vec<LocalStateBinding>,
    view: View,
    executor: UiCommandExecutor,
    cmd_root: CommandNodeId,
    next_cmd_id: u32,
    node_keys: U64Map<String>,
    ax_relations: Vec<(CommandNodeId, AxRelation)>,
    tracked_count: usize,
}

impl std::fmt::Debug for Mounted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mounted")
            .field("root", &self.root)
            .field("cmd_root", &self.cmd_root)
            .field("semantics", &self.semantics)
            .field("actions", &self.actions)
            .field("agent_actions", &self.agent_actions)
            .field("overlays", &self.overlays)
            .field("gesture_callbacks", &self.gesture_callbacks)
            .field("view", &self.view)
            .finish()
    }
}

impl Mounted {
    /// 查询节点挂载时记录的稳定 key(若有;供虚拟列表与诊断断言)。
    #[must_use]
    pub fn key_of_node(&self, node: NodeId) -> Option<&str> {
        self.node_keys.get(pack_node_ord(node)).map(String::as_str)
    }

    /// 返回当前由执行器追踪的存活节点数。
    #[must_use]
    pub const fn tracked_node_count(&self) -> usize {
        self.tracked_count
    }

    /// 返回挂载根的 [`CommandNodeId`]。
    #[must_use]
    pub const fn root_command_id(&self) -> CommandNodeId {
        self.cmd_root
    }

    /// 排空 [`UiCommandExecutor`] 中累积的待发 [`UiEvent`]。
    pub fn drain_events(&mut self) -> Vec<UiEvent> {
        self.executor.drain_events()
    }

    /// 将引擎手势识别结果路由至 [`UiCommandExecutor`] 的待发事件队列。
    pub fn dispatch_gesture_outcomes(&mut self, outcomes: &[GestureOutcome]) {
        self.executor.dispatch_gesture_outcomes(outcomes);
    }
}

/// 把视图树挂到 `parent` 之下(`None` 表示独立根);经 [`UiCommandExecutor`] 批量落地。
pub fn mount(
    engine: &mut FrameEngine,
    parent: Option<NodeId>,
    view: &View,
) -> Result<Mounted, FormaError> {
    if engine.resolved_tokens().is_none() {
        let tokens = engine.theme().resolved_tokens();
        engine.set_resolved_tokens(tokens);
    }
    let mut executor = UiCommandExecutor::new();
    let mut next_cmd_id = 1u32;
    let mut draft = MountDraft::new(engine, &mut next_cmd_id);
    let mut ctx = EmitCtx::default();
    let cmd_root = draft.emit_mount_view(None, view, FillBinding::None, &mut ctx)?;
    validate_ax_relations(&ctx)?;
    draft.commands.push(UiCommand::Commit { root: cmd_root });
    executor.apply_batch(engine, &draft.commands)?;
    let finalized = apply_post_batch(engine, &executor, ctx, &[])?;
    let root = executor
        .node_id(cmd_root)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: "mounted root CommandNodeId unresolved".into(),
        })?;
    if let Some(parent_node) = parent {
        engine.insert_child(parent_node, root, InsertPos::Append)?;
    }
    Ok(Mounted {
        root,
        semantics: finalized.semantics,
        actions: finalized.actions,
        agent_actions: finalized.agent_actions,
        overlays: finalized.overlays,
        gesture_callbacks: finalized.gesture_callbacks,
        local_state_bindings: finalized.local_state_bindings,
        view: view.clone(),
        executor,
        cmd_root,
        next_cmd_id,
        node_keys: finalized.node_keys,
        ax_relations: finalized.ax_relations,
        tracked_count: finalized.tracked_count,
    })
}

/// 增量更新:经 [`UiCommand`] IR 将已挂载子树就地差量更新为新视图。
pub fn update(
    engine: &mut FrameEngine,
    mounted: &mut Mounted,
    view: &View,
) -> Result<(), FormaError> {
    if engine.resolved_tokens().is_none() {
        let tokens = engine.theme().resolved_tokens();
        engine.set_resolved_tokens(tokens);
    }
    let resolved_view = resolve_view_states(
        engine,
        &mounted.executor,
        &mounted.view,
        view,
        mounted.cmd_root,
    );
    let mut ctx = EmitCtx::default();
    let mut draft = MountDraft::new(engine, &mut mounted.next_cmd_id);
    draft.emit_diff_view(
        engine,
        &mounted.executor,
        &mounted.view,
        &resolved_view,
        mounted.cmd_root,
        FillBinding::None,
        &mut ctx,
    )?;
    validate_ax_relations(&ctx)?;
    draft.commands.push(UiCommand::Commit {
        root: mounted.cmd_root,
    });
    mounted.executor.apply_batch(engine, &draft.commands)?;
    let finalized = apply_post_batch(engine, &mounted.executor, ctx, &mounted.ax_relations)?;
    mounted.semantics = finalized.semantics;
    mounted.actions = finalized.actions;
    mounted.agent_actions = finalized.agent_actions;
    mounted.overlays = finalized.overlays;
    mounted.gesture_callbacks = finalized.gesture_callbacks;
    mounted.local_state_bindings = finalized.local_state_bindings;
    mounted.node_keys = finalized.node_keys;
    mounted.ax_relations = finalized.ax_relations;
    mounted.tracked_count = finalized.tracked_count;
    mounted.view = resolved_view;
    Ok(())
}

/// 原子卸载整棵已挂载子树(`UiCommand::RemoveSubtree` → `FrameEngine::unmount_subtree`)。
pub fn unmount(engine: &mut FrameEngine, mut mounted: Mounted) -> Result<(), FormaError> {
    mounted.executor.apply_batch(
        engine,
        &[UiCommand::RemoveSubtree {
            id: mounted.cmd_root,
        }],
    )?;
    Ok(())
}

/// 把行动名绑到点击(在容器冒泡相位执行;点击先命中子文本再冒泡)。
pub fn bind<F>(
    engine: &mut FrameEngine,
    action: &ActionRef,
    callback: F,
) -> Result<ListenerId, FormaError>
where
    F: Fn() + 'static,
{
    engine.add_listener(
        action.node,
        EventType::Click,
        EventPhase::Bubble,
        move |_event| callback(),
    )
}

struct FinalizedCtx {
    semantics: Vec<Semantic>,
    actions: Vec<ActionRef>,
    agent_actions: Vec<AgentActionRef>,
    overlays: Vec<(NodeId, OverlaySpec)>,
    gesture_callbacks: Vec<GestureCallbackRef>,
    local_state_bindings: Vec<LocalStateBinding>,
    node_keys: U64Map<String>,
    ax_relations: Vec<(CommandNodeId, AxRelation)>,
    tracked_count: usize,
}

struct PendingTextPayload {
    id: CommandNodeId,
    content: String,
    font_size: f32,
    weight: u16,
    line_height: f32,
    spans: Vec<LeafSpan>,
    color: Option<ColorSpec>,
    direction: forma_runtime::LeafTextDirection,
    locale: Option<String>,
}

struct PendingElementExtras {
    id: CommandNodeId,
    surface_material: Option<ResolvedMaterial>,
    dynamic_paint: Option<CustomPaint>,
    scroll_offset: Option<f32>,
    gestures: Vec<(GestureBinding, Option<CommandId>, Option<CallbackId>)>,
}

#[derive(Default)]
struct EmitCtx {
    semantics: Vec<(CommandNodeId, Role, String, AxStates)>,
    actions: Vec<(String, CommandNodeId)>,
    overlays: Vec<(CommandNodeId, OverlaySpec)>,
    text_payloads: Vec<PendingTextPayload>,
    element_extras: Vec<PendingElementExtras>,
    element_keys: StrMap<CommandNodeId>,
    duplicate_element_keys: StrSet,
    ax_relations: Vec<(CommandNodeId, AxRelation, String)>,
    node_keys: Vec<(CommandNodeId, Option<String>)>,
    local_states: Vec<(CommandNodeId, LocalStateSpec)>,
    local_state_triggers: Vec<LocalStateTrigger>,
}

enum LocalStateTrigger {
    TabItem {
        id: CommandNodeId,
        owner: CommandNodeId,
        count: usize,
        index: usize,
    },
    AccordionHeader {
        id: CommandNodeId,
        owner: CommandNodeId,
    },
}

fn resolve_view_states(
    engine: &FrameEngine,
    executor: &UiCommandExecutor,
    old_view: &View,
    new_view: &View,
    cmd_id: CommandNodeId,
) -> View {
    match (old_view, new_view) {
        (View::Element(old_el), View::Element(new_el)) => {
            let mut el = new_el.clone();
            if let (Some(node), Some(spec)) = (executor.node_id(cmd_id), &new_el.local_state) {
                match spec {
                    LocalStateSpec::Tabs {
                        count,
                        custom_paint,
                        custom_renderer,
                        ..
                    } => {
                        if let Some(st) = engine
                            .state_store()
                            .get(node, &crate::widgets::TABS_STATE_KEY)
                        {
                            let sel = st.selected().min(count.saturating_sub(1));
                            apply_tabs_selected(&mut el, sel, *custom_paint, *custom_renderer);
                        }
                    }
                    LocalStateSpec::Accordion { body, .. } => {
                        if let Some(st) = engine
                            .state_store()
                            .get(node, &crate::widgets::ACCORDION_STATE_KEY)
                        {
                            apply_accordion_open(&mut el, st.is_open(), body);
                        }
                    }
                    LocalStateSpec::VirtualList {
                        item_count,
                        row_height,
                        viewport_height,
                        anchor,
                        overscan,
                        initial_scroll_offset,
                        row_heights,
                        ..
                    } => {
                        if let Some(st) = engine
                            .state_store()
                            .get(node, &crate::widgets::VIRTUAL_WINDOW_STATE_KEY)
                        {
                            let meta_same = engine
                                .state_store()
                                .get(node, &crate::widgets::VIRTUAL_LIST_META_KEY)
                                .copied()
                                == Some((*row_height, *anchor, *overscan));
                            let prev_heights = engine
                                .state_store()
                                .get(node, &crate::widgets::VIRTUAL_LIST_HEIGHTS_KEY);
                            let heights_same = prev_heights
                                .is_some_and(|prev| virtual_heights_equal(prev, row_heights));
                            let snap = sync_virtual_window_state(
                                Some(st),
                                meta_same,
                                heights_same,
                                *item_count,
                                *row_height,
                                *viewport_height,
                                *anchor,
                                *overscan,
                                *initial_scroll_offset,
                                row_heights,
                            );
                            let win = snap.window();
                            apply_virtual_spacers(&mut el, win.top_spacer, win.bottom_spacer);
                        }
                    }
                    LocalStateSpec::Menu { .. } => {}
                }
            }
            if let Some(node) = executor.node_id(cmd_id)
                && let Ok(child_nodes) = engine.tree().children(node)
            {
                let child_ids: Vec<CommandNodeId> = child_nodes
                    .iter()
                    .filter_map(|&n| executor.command_id_of(n))
                    .collect();
                let limit = old_el
                    .children
                    .len()
                    .min(el.children.len())
                    .min(child_ids.len());
                for (i, &child_cmd_id) in child_ids.iter().enumerate().take(limit) {
                    if same_kind(&old_el.children[i], &el.children[i]) {
                        el.children[i] = resolve_view_states(
                            engine,
                            executor,
                            &old_el.children[i],
                            &el.children[i],
                            child_cmd_id,
                        );
                    }
                }
            }
            View::Element(el)
        }
        _ => new_view.clone(),
    }
}

fn apply_tabs_selected(
    bar: &mut Element,
    selected: usize,
    custom_paint: bool,
    custom_renderer: bool,
) {
    for child in &mut bar.children {
        if let View::Element(tab) = child
            && tab.role == Role::Tab
            && let Some(idx) = tab
                .key
                .as_deref()
                .and_then(|k| k.strip_prefix("tab-"))
                .and_then(|s| s.parse::<usize>().ok())
        {
            let active = idx == selected;
            tab.states = if active {
                tab.states.union(AxStates::SELECTED)
            } else {
                tab.states.minus(AxStates::SELECTED)
            };
            if !custom_paint {
                let kind = forma_design::ControlKind::Tab { selected: active };
                tab.control_kind = Some(kind);
                let state = tab.control_state;
                tab.custom_paint = Some(CustomPaint::Dynamic(std::sync::Arc::new(
                    move |rect, theme, resolved| {
                        theme.paint_control_with_tokens(kind, state, rect, resolved)
                    },
                )));
            }
            if !custom_renderer {
                for inner in &mut tab.children {
                    if let View::Text(text) = inner {
                        text.color_role = Some(if active {
                            ColorRole::Accent
                        } else {
                            ColorRole::Text
                        });
                    }
                }
            }
        }
    }
}

fn virtual_heights_equal(a: &std::sync::Arc<[f32]>, b: &std::sync::Arc<[f32]>) -> bool {
    std::sync::Arc::ptr_eq(a, b)
        || (a.len() == b.len()
            && a.iter()
                .zip(b.iter())
                .all(|(lhs, rhs)| lhs.to_bits() == rhs.to_bits()))
}

#[allow(clippy::too_many_arguments)]
fn sync_virtual_window_state(
    prev_state: Option<&forma_design::VirtualWindowState>,
    meta_same: bool,
    heights_same: bool,
    item_count: usize,
    row_height: f32,
    viewport_height: f32,
    anchor: forma_design::VirtualAnchor,
    overscan: usize,
    initial_scroll_offset: f32,
    row_heights: &[f32],
) -> forma_design::VirtualWindowState {
    let reset_to_uniform = meta_same && !heights_same && row_heights.is_empty();
    let Some(prev) = prev_state else {
        let mut next =
            forma_design::VirtualWindowState::new(item_count, row_height, viewport_height)
                .with_anchor(anchor)
                .with_overscan(overscan);
        crate::widgets::data::VirtualList::sync_heights(&mut next, row_heights);
        if anchor != forma_design::VirtualAnchor::BottomSticky {
            crate::widgets::data::VirtualList::apply_initial_scroll(
                &mut next,
                initial_scroll_offset,
            );
        }
        return next;
    };
    if !meta_same || reset_to_uniform {
        let mut next =
            forma_design::VirtualWindowState::new(item_count, row_height, viewport_height)
                .with_anchor(anchor)
                .with_overscan(overscan);
        crate::widgets::data::VirtualList::sync_heights(&mut next, row_heights);
        if prev.anchor() == anchor && !prev.is_stuck_to_bottom() {
            next.set_scroll_offset(prev.scroll_offset());
        } else if anchor != forma_design::VirtualAnchor::BottomSticky {
            crate::widgets::data::VirtualList::apply_initial_scroll(
                &mut next,
                initial_scroll_offset,
            );
        }
        return next;
    }
    let mut next = prev.clone();
    next.set_viewport_height(viewport_height);
    next.set_item_count(item_count);
    if !heights_same {
        crate::widgets::data::VirtualList::sync_heights(&mut next, row_heights);
    }
    next
}

fn apply_virtual_spacers(el: &mut Element, top_spacer: f32, bottom_spacer: f32) {
    let top_h = top_spacer.max(0.0);
    let bot_h = bottom_spacer.max(0.0);
    for child in &mut el.children {
        if let View::Element(c) = child {
            match c.key.as_deref() {
                Some("top-spacer") => c.height = Some(top_h),
                Some("bottom-spacer") => c.height = Some(bot_h),
                _ => {}
            }
        }
    }
}

fn find_jump_latest_in_subtree(
    engine: &FrameEngine,
    root: NodeId,
    candidates: &U64Set,
    out: &mut Vec<NodeId>,
) {
    if candidates.contains(pack_node_ord(root)) {
        out.push(root);
        return;
    }
    if let Ok(children) = engine.tree().children(root) {
        for child in children {
            find_jump_latest_in_subtree(engine, child, candidates, out);
        }
    }
}

fn apply_accordion_open(root: &mut Element, open: bool, body: &[View]) {
    if let Some(View::Element(header)) = root.children.first_mut() {
        header.states = if open {
            header.states.union(AxStates::EXPANDED)
        } else {
            header.states.minus(AxStates::EXPANDED)
        };
        if let Some(View::Element(icon)) = header
            .children
            .iter_mut()
            .find(|c| matches!(c, View::Element(el) if el.key.as_deref() == Some("acc-chevron")))
        {
            let icon_id = if open {
                forma_design::IconId::ChevronDown
            } else {
                forma_design::IconId::ChevronRight
            };
            icon.custom_paint = Some(crate::widgets::icon_paint(icon_id, ColorRole::TextMuted));
        }
    }
    root.children.truncate(1);
    if open {
        root.children
            .push(crate::widgets::Divider::horizontal().into());
        root.children
            .push(crate::widgets::layout::accordion_body_column(body).into());
    }
}

fn record_local_state_trigger(
    parent: &Element,
    owner: CommandNodeId,
    child_pos: usize,
    child: &View,
    child_id: CommandNodeId,
    ctx: &mut EmitCtx,
) {
    let Some(spec) = &parent.local_state else {
        return;
    };
    match spec {
        LocalStateSpec::Tabs { count, .. } => {
            if let View::Element(tab) = child
                && tab.role == Role::Tab
                && let Some(index) = tab
                    .key
                    .as_deref()
                    .and_then(|k| k.strip_prefix("tab-"))
                    .and_then(|s| s.parse::<usize>().ok())
            {
                ctx.local_state_triggers.push(LocalStateTrigger::TabItem {
                    id: child_id,
                    owner,
                    count: *count,
                    index,
                });
            }
        }
        LocalStateSpec::Accordion { .. } if child_pos == 0 => {
            ctx.local_state_triggers
                .push(LocalStateTrigger::AccordionHeader {
                    id: child_id,
                    owner,
                });
        }
        _ => {}
    }
}

fn validate_ax_relations(ctx: &EmitCtx) -> Result<(), FormaError> {
    if ctx.ax_relations.is_empty() {
        return Ok(());
    }
    for (_, _, target_key) in &ctx.ax_relations {
        if ctx.duplicate_element_keys.contains(target_key) {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "duplicate Element key `{target_key}` while resolving ax_relations"
                ),
            });
        }
        if !ctx.element_keys.contains_key(target_key) {
            return Err(FormaError::InvalidOperation {
                reason: format!("missing ax_relation target Element key `{target_key}`"),
            });
        }
    }
    Ok(())
}

fn apply_post_batch(
    engine: &mut FrameEngine,
    executor: &UiCommandExecutor,
    ctx: EmitCtx,
    prev_ax_relations: &[(CommandNodeId, AxRelation)],
) -> Result<FinalizedCtx, FormaError> {
    // 文本叶子精确排版(字号/字重/行高/富文本 span)与前景色绑定。
    for entry in &ctx.text_payloads {
        let Some(node) = executor.node_id(entry.id) else {
            continue;
        };
        if entry.spans.is_empty() {
            engine.set_leaf_text(
                node,
                &entry.content,
                entry.font_size,
                entry.weight,
                Some(entry.line_height),
            );
        } else {
            engine.set_leaf_rich_text(
                node,
                entry.content.clone(),
                entry.font_size,
                entry.weight,
                Some(entry.line_height),
                entry.spans.clone(),
            );
        }
        engine.set_leaf_text_bidi(node, entry.direction, entry.locale.clone());
        match entry.color {
            Some(ColorSpec::Role { role, fallback }) => {
                if let Some(rgba) = fallback {
                    engine.set_color(node, rgba);
                }
                engine.bind_color_role(node, Some(role));
            }
            Some(ColorSpec::Literal(rgba)) => {
                engine.bind_color_role(node, None);
                engine.set_color(node, rgba);
            }
            None => {
                engine.bind_color_role(node, None);
                engine.clear_color(node);
            }
        }
    }

    // 元素附加状态:材质、语义阴影阶梯、动态绘制闭包、滚动偏移与手势(保留无障碍退路)。
    let mut gesture_callbacks = Vec::new();
    for extra in ctx.element_extras {
        let Some(node) = executor.node_id(extra.id) else {
            continue;
        };
        if let Some(material) = extra.surface_material {
            engine.bind_surface_material(node, Some(material));
        } else {
            engine.bind_surface_material(node, None);
        }
        if let Some(paint) = extra.dynamic_paint {
            engine.set_custom_paint(node, Some(paint));
        }
        if let Some(offset) = extra.scroll_offset {
            let _ = engine.set_scroll_offset(node, offset);
        }
        if !extra.gestures.is_empty() {
            // UiCommandExecutor 已在 ModifierMode::Replace 时清空旧手势并注册了
            // Modifier::{drag, gesture},此处仅追加 Element.gestures 以免抹掉它们。
            for (binding, command, callback) in extra.gestures {
                let gesture = binding.gesture.clone();
                engine.register_gesture(node, binding);
                gesture_callbacks.push(GestureCallbackRef {
                    node,
                    gesture,
                    command,
                    callback,
                });
            }
        }
    }

    // 无障碍语义关系按唯一 Element.key 后置解析(已预检重键/缺键),并清除不再声明的旧关系。
    let mut new_ax_relations = Vec::with_capacity(ctx.ax_relations.len());
    let mut active_ax_pairs: Vec<(CommandNodeId, AxRelation)> = Vec::new();
    for (src_id, rel, target_key) in ctx.ax_relations {
        let src_node = executor
            .node_id(src_id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("unresolved ax_relation source CommandNodeId {}", src_id.0),
            })?;
        let target_id = ctx.element_keys.get(&target_key).copied().ok_or_else(|| {
            FormaError::InvalidOperation {
                reason: format!("missing ax_relation target Element key `{target_key}`"),
            }
        })?;
        let target_node =
            executor
                .node_id(target_id)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!(
                        "unresolved ax_relation target CommandNodeId {}",
                        target_id.0
                    ),
                })?;
        engine.set_ax_relation(src_node, rel, Some(target_node))?;
        new_ax_relations.push((src_id, rel));
        if !active_ax_pairs.contains(&(src_id, rel)) {
            active_ax_pairs.push((src_id, rel));
        }
    }
    for &(old_src_id, old_rel) in prev_ax_relations {
        if !active_ax_pairs.contains(&(old_src_id, old_rel))
            && let Some(old_src_node) = executor.node_id(old_src_id)
        {
            engine.set_ax_relation(old_src_node, old_rel, None)?;
        }
    }

    let mut semantics = Vec::with_capacity(ctx.semantics.len());
    for (id, role, name, states) in ctx.semantics {
        let node = executor
            .node_id(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("unresolved semantic CommandNodeId {}", id.0),
            })?;
        semantics.push(Semantic {
            node,
            role,
            name,
            states,
        });
    }
    let mut actions = Vec::with_capacity(ctx.actions.len());
    for (name, id) in ctx.actions {
        let node = executor
            .node_id(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("unresolved action CommandNodeId {}", id.0),
            })?;
        actions.push(ActionRef { name, node });
    }
    let mut agent_actions = Vec::new();
    for &(id, _) in &ctx.node_keys {
        if let Some(node) = executor.node_id(id) {
            for (name, description, risk) in engine.agent_actions(node) {
                agent_actions.push(AgentActionRef {
                    name,
                    description,
                    risk,
                    node,
                });
            }
        }
    }
    let mut overlays = Vec::with_capacity(ctx.overlays.len());
    for (id, spec) in ctx.overlays {
        let node = executor
            .node_id(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("unresolved overlay CommandNodeId {}", id.0),
            })?;
        overlays.push((node, spec));
    }
    let mut node_keys = U64Map::new();
    let tracked_count = ctx.node_keys.len();
    for (id, key) in ctx.node_keys {
        if let (Some(node), Some(k)) = (executor.node_id(id), key) {
            node_keys.insert(pack_node_ord(node), k);
        }
    }

    let mut jump_latest_candidates = U64Set::default();
    for s in &semantics {
        if s.role == Role::Button && s.name == "Jump to latest" {
            jump_latest_candidates.insert(pack_node_ord(s.node));
        }
    }
    let mut virtual_jump_triggers: Vec<(NodeId, NodeId)> = Vec::new();
    // 初始化非受控复合控件的 `NodeStateStore` 状态机,并解析交互触发节点。
    for (cmd_id, spec) in ctx.local_states {
        let Some(node) = executor.node_id(cmd_id) else {
            continue;
        };
        match spec {
            LocalStateSpec::Tabs {
                count,
                default_index,
                ..
            } => {
                let prev_count = engine
                    .state_store()
                    .get(node, &crate::widgets::TABS_COUNT_KEY)
                    .copied();
                let prev_sel = engine
                    .state_store()
                    .get(node, &crate::widgets::TABS_STATE_KEY)
                    .map(forma_design::TabsState::selected);
                if prev_count != Some(count) || prev_sel.is_none() {
                    let target = prev_sel
                        .unwrap_or(default_index)
                        .min(count.saturating_sub(1));
                    let mut next = forma_design::TabsState::new(count);
                    let _ = next.select(target);
                    if let Ok(slot) = engine.state_store_mut().get_or_insert_with(
                        node,
                        &crate::widgets::TABS_STATE_KEY,
                        || next.clone(),
                    ) {
                        *slot = next;
                    }
                    if let Ok(cnt_slot) = engine.state_store_mut().get_or_insert_with(
                        node,
                        &crate::widgets::TABS_COUNT_KEY,
                        || count,
                    ) {
                        *cnt_slot = count;
                    }
                }
            }
            LocalStateSpec::Accordion { default_open, .. } => {
                let _ = engine.state_store_mut().get_or_insert_with(
                    node,
                    &crate::widgets::ACCORDION_STATE_KEY,
                    || {
                        let mut st = forma_design::OverlayState::new();
                        if default_open {
                            st.open();
                        }
                        st
                    },
                );
            }
            LocalStateSpec::Menu {
                count,
                default_open,
            } => {
                let _ = engine.state_store_mut().get_or_insert_with(
                    node,
                    &crate::widgets::MENU_STATE_KEY,
                    || {
                        let mut st = forma_design::MenuState::new(count);
                        if default_open {
                            st.open();
                        }
                        st
                    },
                );
            }
            LocalStateSpec::VirtualList {
                item_count,
                row_height,
                viewport_height,
                anchor,
                overscan,
                initial_scroll_offset,
                row_heights,
                sticky_header_height,
            } => {
                let target_meta = (row_height, anchor, overscan);
                let meta_same = engine
                    .state_store()
                    .get(node, &crate::widgets::VIRTUAL_LIST_META_KEY)
                    .copied()
                    == Some(target_meta);
                let heights_same = engine
                    .state_store()
                    .get(node, &crate::widgets::VIRTUAL_LIST_HEIGHTS_KEY)
                    .is_some_and(|prev| virtual_heights_equal(prev, &row_heights));
                let reset_to_uniform = meta_same && !heights_same && row_heights.is_empty();
                let (win, clamped_sticky) = if !meta_same || reset_to_uniform {
                    let prev_state = engine
                        .state_store()
                        .get(node, &crate::widgets::VIRTUAL_WINDOW_STATE_KEY);
                    let next = sync_virtual_window_state(
                        prev_state,
                        meta_same,
                        heights_same,
                        item_count,
                        row_height,
                        viewport_height,
                        anchor,
                        overscan,
                        initial_scroll_offset,
                        &row_heights,
                    );
                    let win = next.window();
                    let sticky = sticky_header_height
                        .map(|h| next.sticky_header_y(0, None, h).unwrap_or(0.0));
                    if let Ok(slot) = engine.state_store_mut().get_or_insert_with(
                        node,
                        &crate::widgets::VIRTUAL_WINDOW_STATE_KEY,
                        || next.clone(),
                    ) {
                        *slot = next;
                    }
                    if let Ok(meta_slot) = engine.state_store_mut().get_or_insert_with(
                        node,
                        &crate::widgets::VIRTUAL_LIST_META_KEY,
                        || target_meta,
                    ) {
                        *meta_slot = target_meta;
                    }
                    if let Ok(h_slot) = engine.state_store_mut().get_or_insert_with(
                        node,
                        &crate::widgets::VIRTUAL_LIST_HEIGHTS_KEY,
                        || std::sync::Arc::clone(&row_heights),
                    ) {
                        *h_slot = std::sync::Arc::clone(&row_heights);
                    }
                    (win, sticky)
                } else {
                    let (win, sticky) = if let Ok(st) = engine.state_store_mut().get_or_insert_with(
                        node,
                        &crate::widgets::VIRTUAL_WINDOW_STATE_KEY,
                        || {
                            sync_virtual_window_state(
                                None,
                                false,
                                false,
                                item_count,
                                row_height,
                                viewport_height,
                                anchor,
                                overscan,
                                initial_scroll_offset,
                                &row_heights,
                            )
                        },
                    ) {
                        st.set_viewport_height(viewport_height);
                        st.set_item_count(item_count);
                        if !heights_same {
                            crate::widgets::data::VirtualList::sync_heights(st, &row_heights);
                        }
                        (
                            st.window(),
                            sticky_header_height
                                .map(|h| st.sticky_header_y(0, None, h).unwrap_or(0.0)),
                        )
                    } else {
                        (
                            forma_design::VirtualWindow {
                                start: 0,
                                end: 0,
                                top_spacer: 0.0,
                                bottom_spacer: 0.0,
                                total_height: 0.0,
                            },
                            None,
                        )
                    };
                    if !heights_same
                        && let Ok(h_slot) = engine.state_store_mut().get_or_insert_with(
                            node,
                            &crate::widgets::VIRTUAL_LIST_HEIGHTS_KEY,
                            || std::sync::Arc::clone(&row_heights),
                        )
                    {
                        *h_slot = std::sync::Arc::clone(&row_heights);
                    }
                    (win, sticky)
                };
                // Scoped lookup strictly within direct children of `node` filtered by `node_keys`.
                let mut child_row_nodes: Vec<(usize, NodeId)> = Vec::new();
                let mut header_node: Option<NodeId> = None;
                let mut divider_node: Option<NodeId> = None;
                if let Ok(children) = engine.tree().children(node) {
                    for child in children {
                        if let Some(key) = node_keys.get(pack_node_ord(child)) {
                            if key == "header" {
                                header_node = Some(child);
                            } else if key == "header-divider" {
                                divider_node = Some(child);
                            } else if let Some(idx) = key
                                .strip_prefix("row-")
                                .or_else(|| key.strip_prefix("log-"))
                                .and_then(|s| s.parse::<usize>().ok())
                            {
                                if let Some(entry) =
                                    child_row_nodes.iter_mut().find(|(k, _)| *k == idx)
                                {
                                    entry.1 = child;
                                } else {
                                    child_row_nodes.push((idx, child));
                                }
                            }
                        }
                    }
                }
                crate::widgets::data::VirtualList::set_sticky_header(
                    engine,
                    node,
                    sticky_header_height,
                    header_node,
                    divider_node,
                    clamped_sticky,
                );
                let mut live_child_set = U64Set::default();
                for &(_, child) in &child_row_nodes {
                    live_child_set.insert(pack_node_ord(child));
                }
                let dead_or_stale: Vec<NodeId> = engine
                    .state_store()
                    .get(node, &crate::widgets::VIRTUAL_WINDOW_STATE_KEY)
                    .map(|st| {
                        st.slot_handles()
                            .into_iter()
                            .filter(|&h| {
                                engine.tree().parent(h).is_err()
                                    || !live_child_set.contains(pack_node_ord(h))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let can_reconcile = win.start >= win.end
                    || (win.start..win.end)
                        .all(|idx| child_row_nodes.iter().any(|&(k, _)| k == idx));
                if let Some(st) = engine
                    .state_store_mut()
                    .get_mut(node, &crate::widgets::VIRTUAL_WINDOW_STATE_KEY)
                {
                    if !dead_or_stale.is_empty() {
                        st.prune_slots(|h| !dead_or_stale.contains(&h));
                    }
                    if can_reconcile {
                        let mut missing_row = false;
                        let _ = st.reconcile_slots_with(|idx| {
                            child_row_nodes
                                .iter()
                                .find(|&&(k, _)| k == idx)
                                .map(|&(_, n)| n)
                                .unwrap_or_else(|| {
                                    missing_row = true;
                                    NodeId {
                                        index: u32::MAX,
                                        generation: 0,
                                    }
                                })
                        });
                        if missing_row {
                            st.prune_slots(|h| h.index != u32::MAX);
                        }
                    }
                }
                if anchor == forma_design::VirtualAnchor::BottomSticky
                    && !jump_latest_candidates.is_empty()
                    && let Ok(Some(parent)) = engine.tree().parent(node)
                    && let Ok(siblings) = engine.tree().children(parent)
                {
                    let mut btns = Vec::new();
                    for sib in siblings {
                        if sib != node {
                            find_jump_latest_in_subtree(
                                engine,
                                sib,
                                &jump_latest_candidates,
                                &mut btns,
                            );
                        }
                    }
                    for btn in btns {
                        virtual_jump_triggers.push((btn, node));
                    }
                }
            }
        }
    }
    let mut local_state_bindings =
        Vec::with_capacity(ctx.local_state_triggers.len() + virtual_jump_triggers.len());
    for (btn, owner) in virtual_jump_triggers {
        local_state_bindings.push(LocalStateBinding::VirtualJumpLatest { node: btn, owner });
    }
    for trigger in ctx.local_state_triggers {
        match trigger {
            LocalStateTrigger::TabItem {
                id,
                owner,
                count,
                index,
            } => {
                if let (Some(node), Some(owner_node)) =
                    (executor.node_id(id), executor.node_id(owner))
                {
                    local_state_bindings.push(LocalStateBinding::TabItem {
                        node,
                        owner: owner_node,
                        count,
                        index,
                    });
                }
            }
            LocalStateTrigger::AccordionHeader { id, owner } => {
                if let (Some(node), Some(owner_node)) =
                    (executor.node_id(id), executor.node_id(owner))
                {
                    local_state_bindings.push(LocalStateBinding::AccordionHeader {
                        node,
                        owner: owner_node,
                    });
                }
            }
        }
    }

    Ok(FinalizedCtx {
        semantics,
        actions,
        agent_actions,
        overlays,
        gesture_callbacks,
        local_state_bindings,
        node_keys,
        ax_relations: new_ax_relations,
        tracked_count,
    })
}

impl EmitCtx {
    fn push_element(&mut self, id: CommandNodeId, element: &Element) {
        if let Some(key) = &element.key
            && self.element_keys.insert(key.clone(), id).is_some()
        {
            self.duplicate_element_keys.insert(key.clone());
        }
        for (rel, target_key) in &element.ax_relations {
            self.ax_relations.push((id, *rel, target_key.clone()));
        }
        let mut eff_role = element.role;
        let mut eff_name = element.name.clone();
        let mut eff_states = element.states;
        let mut states_set = AxStates::default();
        let mut states_clear = AxStates::default();
        for op in &element.modifier.ops {
            match op {
                ModifierOp::AxRole(role) => eff_role = *role,
                ModifierOp::AxName(name) => eff_name = name.clone(),
                ModifierOp::AxStates { set, clear } => {
                    // 与 fold_modifiers 一致:重叠位上 `clear` 确定性胜出。
                    let effective_set = set.minus(*clear);
                    states_set = states_set.union(effective_set).minus(*clear);
                    states_clear = states_clear.union(*clear).minus(effective_set);
                }
                _ => {}
            }
        }
        eff_states = eff_states.union(states_set).minus(states_clear);
        if eff_role.is_interactive() || !eff_name.is_empty() {
            self.semantics.push((id, eff_role, eff_name, eff_states));
        }
        if let Some(spec) = element.overlay {
            self.overlays.push((id, spec));
        }
    }
}

fn node_kind_of(element: &Element) -> NodeKind {
    if element.overlay.is_some() {
        NodeKind::Overlay
    } else {
        match element.role {
            Role::Button => NodeKind::Button,
            Role::TextInput => NodeKind::Input,
            Role::Checkbox => NodeKind::Checkbox,
            Role::Radio => NodeKind::Radio,
            _ => NodeKind::View,
        }
    }
}

struct MountDraft<'a> {
    commands: Vec<UiCommand>,
    material_tier: MaterialTier,
    resolved_tokens: ResolvedTokenSet,
    type_scale: forma_design::TypeScale,
    next_cmd_id: &'a mut u32,
}

impl<'a> MountDraft<'a> {
    fn new(engine: &FrameEngine, next_cmd_id: &'a mut u32) -> Self {
        let env = engine.adaptive_environment();
        let theme = engine.theme();
        let resolved_tokens = engine
            .resolved_tokens()
            .unwrap_or_else(|| theme.resolved_tokens());
        Self {
            commands: Vec::new(),
            material_tier: forma_design::material_tier(&env),
            resolved_tokens,
            type_scale: theme.tokens.type_scale,
            next_cmd_id,
        }
    }

    fn alloc_fresh(&mut self) -> CommandNodeId {
        let id = *self.next_cmd_id;
        *self.next_cmd_id = self.next_cmd_id.saturating_add(1);
        CommandNodeId(id)
    }

    fn emit_mount_view(
        &mut self,
        parent: Option<CommandNodeId>,
        view: &View,
        backdrop: FillBinding,
        ctx: &mut EmitCtx,
    ) -> Result<CommandNodeId, FormaError> {
        self.emit_mount_view_with_shrink(parent, view, backdrop, None, ctx)
    }

    fn emit_mount_view_with_shrink(
        &mut self,
        parent: Option<CommandNodeId>,
        view: &View,
        backdrop: FillBinding,
        override_shrink: Option<f32>,
        ctx: &mut EmitCtx,
    ) -> Result<CommandNodeId, FormaError> {
        match view {
            View::Text(text) => {
                let id = self.alloc_fresh();
                self.commands.push(UiCommand::CreateNode {
                    id,
                    kind: NodeKind::Text,
                    key: text.key.clone(),
                });
                if let Some(parent_id) = parent {
                    self.commands.push(UiCommand::InsertChild {
                        parent: parent_id,
                        child: id,
                        index: None,
                    });
                }
                ctx.node_keys.push((id, text.key.clone()));
                self.emit_text_update(id, text, backdrop, override_shrink, ctx);
                Ok(id)
            }
            View::Element(element) => self.emit_mount_element(
                parent,
                node_kind_of(element),
                element,
                backdrop,
                element.pin_children,
                override_shrink,
                ctx,
            ),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_mount_element(
        &mut self,
        parent: Option<CommandNodeId>,
        kind: NodeKind,
        element: &Element,
        backdrop: FillBinding,
        pin_children: bool,
        override_shrink: Option<f32>,
        ctx: &mut EmitCtx,
    ) -> Result<CommandNodeId, FormaError> {
        let id = self.alloc_fresh();
        self.commands.push(UiCommand::CreateNode {
            id,
            kind,
            key: element.key.clone(),
        });
        if let Some(parent_id) = parent {
            self.commands.push(UiCommand::InsertChild {
                parent: parent_id,
                child: id,
                index: None,
            });
        }
        ctx.node_keys.push((id, element.key.clone()));
        let next_backdrop = self.emit_element_patch(id, element, backdrop, override_shrink, ctx);
        ctx.push_element(id, element);
        if let Some(ref spec) = element.local_state {
            ctx.local_states.push((id, spec.clone()));
        }
        if let Some(name) = &element.action {
            ctx.actions.push((name.clone(), id));
        }
        let child_shrink = pin_children.then_some(0.0);
        for (idx, child) in element.children.iter().enumerate() {
            let child_id = self.emit_mount_view_with_shrink(
                Some(id),
                child,
                next_backdrop,
                child_shrink,
                ctx,
            )?;
            record_local_state_trigger(element, id, idx, child, child_id, ctx);
        }
        Ok(id)
    }

    fn emit_text_update(
        &mut self,
        id: CommandNodeId,
        text: &Text,
        backdrop: FillBinding,
        override_shrink: Option<f32>,
        ctx: &mut EmitCtx,
    ) {
        let (size, weight, line_height) = text.kind.style_with_scale(self.type_scale);
        let color = if let Some(role) = text.color_role {
            Some(ColorSpec::Role {
                role,
                fallback: text.color,
            })
        } else {
            text.color.map(|rgba| {
                match ink_role_from_resolved(&self.resolved_tokens, rgba, backdrop) {
                    Some(role) => ColorSpec::Role {
                        role,
                        fallback: Some(rgba),
                    },
                    None => ColorSpec::Literal(rgba),
                }
            })
        };
        let mut ops = Vec::with_capacity(2);
        if let Some(shrink) = override_shrink {
            ops.push(ModifierOp::Flex {
                grow: None,
                shrink: Some(shrink),
                basis: None,
                wrap: None,
            });
        }
        if let Some(fg) = color {
            ops.push(ModifierOp::Foreground(fg));
        }
        self.commands.push(UiCommand::SetModifiers {
            id,
            mode: ModifierMode::Replace,
            ops,
        });
        let role_discriminant = match text.kind {
            TextKind::Title => 2,
            TextKind::Body => 3,
            TextKind::Caption => 5,
        };
        self.commands.push(UiCommand::SetText {
            id,
            text: text.content.clone(),
            role_discriminant,
            multiline: text.multiline,
        });
        let spans = text
            .spans
            .iter()
            .map(|s| {
                LeafSpan::styled(
                    s.start,
                    s.end,
                    s.weight,
                    s.size,
                    s.color,
                    s.italic,
                    s.underline,
                    s.background,
                )
            })
            .collect();
        ctx.text_payloads.push(PendingTextPayload {
            id,
            content: text.content.clone(),
            font_size: size,
            weight,
            line_height,
            spans,
            color,
            direction: text.direction,
            locale: text.locale.clone(),
        });
        ctx.semantics
            .push((id, Role::Text, text.content.clone(), AxStates::default()));
    }

    fn emit_element_patch(
        &mut self,
        id: CommandNodeId,
        element: &Element,
        parent_backdrop: FillBinding,
        override_shrink: Option<f32>,
        ctx: &mut EmitCtx,
    ) -> FillBinding {
        let mut ops = Vec::new();
        ops.push(ModifierOp::Direction(match element.direction {
            Direction::Row => LayoutDirection::Row,
            Direction::Column => LayoutDirection::Column,
        }));
        if let Some(ref grid) = element.grid {
            ops.push(ModifierOp::Grid(grid.clone()));
        }
        ops.push(ModifierOp::Align {
            items: Some(match element.align {
                Align::Stretch => LayoutAlign::Stretch,
                Align::Start => LayoutAlign::Start,
                Align::Center => LayoutAlign::Center,
                Align::End => LayoutAlign::End,
            }),
            justify: Some(match element.justify {
                Justify::Start => LayoutJustify::Start,
                Justify::Center => LayoutJustify::Center,
                Justify::End => LayoutJustify::End,
                Justify::SpaceBetween => LayoutJustify::SpaceBetween,
                Justify::SpaceAround => LayoutJustify::SpaceAround,
            }),
            align_self: None,
        });
        if element.gap != 0.0 {
            ops.push(ModifierOp::Gap(element.gap));
        }
        let padding = element.padding_insets.map_or_else(
            || Insets::all(element.padding),
            |insets| Insets {
                top: insets.top,
                right: insets.right,
                bottom: insets.bottom,
                left: insets.left,
            },
        );
        if padding != Insets::zero() {
            ops.push(ModifierOp::Padding(padding));
        }
        if let Some(w) = element.width {
            ops.push(ModifierOp::Width(SizeSpec::Fixed(w)));
        }
        if let Some(h) = element.height {
            ops.push(ModifierOp::Height(SizeSpec::Fixed(h)));
        }
        if let Some(mw) = element.min_width {
            ops.push(ModifierOp::MinSize {
                width: SizeSpec::Fixed(mw),
                height: SizeSpec::Auto,
            });
        }
        if element.max_width.is_some() || element.max_height.is_some() {
            ops.push(ModifierOp::MaxSize {
                width: element.max_width.map_or(SizeSpec::Auto, SizeSpec::Fixed),
                height: element.max_height.map_or(SizeSpec::Auto, SizeSpec::Fixed),
            });
        }
        ops.push(ModifierOp::Flex {
            grow: Some(element.flex_grow.unwrap_or(0.0)),
            shrink: override_shrink.or(element.flex_shrink),
            basis: None,
            wrap: Some(element.flex_wrap.unwrap_or(false)),
        });

        let surface_material = element.surface.map(|role| {
            ops.push(ModifierOp::Surface(role));
            surface_material_from_resolved(&self.resolved_tokens, role, self.material_tier)
        });

        let next_backdrop = if let Some(role) = element.fill_role {
            ops.push(ModifierOp::Background(ColorSpec::Role {
                role,
                fallback: element.fill,
            }));
            FillBinding::Role(role)
        } else if let Some(fill) = element.fill {
            match fill_role_from_resolved(&self.resolved_tokens, fill) {
                Some(role) => {
                    ops.push(ModifierOp::Background(ColorSpec::Role {
                        role,
                        fallback: Some(fill),
                    }));
                    FillBinding::Role(role)
                }
                None => {
                    ops.push(ModifierOp::Background(ColorSpec::Literal(fill)));
                    FillBinding::Custom
                }
            }
        } else {
            parent_backdrop
        };

        if let Some(radii) = element.corner_radii {
            ops.push(ModifierOp::CornerRadius(RadiusSpec::Explicit(radii)));
        }
        if let Some(role) = element.border_role {
            let width = element.border.map_or(1.0, |b| b.width);
            ops.push(ModifierOp::Border(BorderSpec {
                width,
                color: ColorSpec::Role {
                    role,
                    fallback: None,
                },
            }));
        } else if let Some(stroke) = element.border {
            let color = if stroke.color == self.resolved_tokens.get(ColorRole::Border) {
                ColorSpec::Role {
                    role: ColorRole::Border,
                    fallback: Some(stroke.color),
                }
            } else {
                ColorSpec::Literal(stroke.color)
            };
            ops.push(ModifierOp::Border(BorderSpec {
                width: stroke.width,
                color,
            }));
        }

        let resolved_shadow_level = element.shadow_level.and_then(shadow_level_to_box_shadow);
        if let Some(shadow) = element.shadow.or(resolved_shadow_level) {
            ops.push(ModifierOp::Shadow(shadow));
        }
        if element.overflow_hidden {
            ops.push(ModifierOp::Clip(forma_runtime::modifier::ClipShape::Rect));
        }

        let mut dynamic_paint = None;
        if let Some(ref paint) = element.custom_paint {
            match paint {
                CustomPaint::Static(items) => {
                    ops.push(ModifierOp::CustomPaint(CustomPaintSpec::Static(
                        items.clone(),
                    )));
                }
                CustomPaint::Dynamic(_) => {
                    dynamic_paint = Some(paint.clone());
                }
            }
        }

        if element.intent != ActionIntent::Primary {
            ops.push(ModifierOp::ActionIntent(element.intent));
        }
        if element.role.is_interactive() || !element.name.is_empty() {
            ops.push(ModifierOp::AxRole(element.role));
            ops.push(ModifierOp::AxName(element.name.clone()));
        }
        if !element.states.is_empty() {
            ops.push(ModifierOp::AxStates {
                set: element.states,
                clear: AxStates::default(),
            });
        }

        if let Some(tool) = &element.agent {
            ops.push(ModifierOp::AgentAction {
                name: tool.name.clone(),
                description: tool.description.clone(),
                risk: tool.risk,
            });
        }

        // 追加调用方正交 Modifier(左到右折算,允许覆盖或叠加以上字段)。
        ops.extend(element.modifier.ops.iter().cloned());

        self.commands.push(UiCommand::SetModifiers {
            id,
            mode: ModifierMode::Replace,
            ops,
        });

        ctx.element_extras.push(PendingElementExtras {
            id,
            surface_material,
            dynamic_paint,
            scroll_offset: element.scroll_offset,
            gestures: element.gestures.clone(),
        });

        next_backdrop
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_diff_view(
        &mut self,
        engine: &FrameEngine,
        executor: &UiCommandExecutor,
        old: &View,
        new: &View,
        id: CommandNodeId,
        backdrop: FillBinding,
        ctx: &mut EmitCtx,
    ) -> Result<(), FormaError> {
        self.emit_diff_view_with_shrink(engine, executor, old, new, id, backdrop, None, ctx)
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_diff_view_with_shrink(
        &mut self,
        engine: &FrameEngine,
        executor: &UiCommandExecutor,
        old: &View,
        new: &View,
        id: CommandNodeId,
        backdrop: FillBinding,
        override_shrink: Option<f32>,
        ctx: &mut EmitCtx,
    ) -> Result<(), FormaError> {
        match (old, new) {
            (View::Text(_), View::Text(new_text)) => {
                ctx.node_keys.push((id, new_text.key.clone()));
                self.emit_text_update(id, new_text, backdrop, override_shrink, ctx);
                Ok(())
            }
            (View::Element(old_el), View::Element(new_el)) => self.emit_diff_element(
                engine,
                executor,
                old_el,
                new_el,
                id,
                backdrop,
                new_el.pin_children,
                override_shrink,
                ctx,
            ),
            _ => Err(FormaError::InvalidOperation {
                reason: "diff_view 收到不同形状的视图,应先替换子树".into(),
            }),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_diff_element(
        &mut self,
        engine: &FrameEngine,
        executor: &UiCommandExecutor,
        old_element: &Element,
        new_element: &Element,
        id: CommandNodeId,
        backdrop: FillBinding,
        pin_children: bool,
        override_shrink: Option<f32>,
        ctx: &mut EmitCtx,
    ) -> Result<(), FormaError> {
        ctx.node_keys.push((id, new_element.key.clone()));
        let next_backdrop =
            self.emit_element_patch(id, new_element, backdrop, override_shrink, ctx);
        ctx.push_element(id, new_element);
        if let Some(ref spec) = new_element.local_state {
            ctx.local_states.push((id, spec.clone()));
        }
        if let Some(name) = &new_element.action {
            ctx.actions.push((name.clone(), id));
        }
        let child_shrink = pin_children.then_some(0.0);

        let node = executor
            .node_id(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("invalid CommandNodeId {}", id.0),
            })?;
        let old_child_nodes = engine.tree().children(node)?;
        let old_child_ids: Vec<CommandNodeId> = old_child_nodes
            .iter()
            .filter_map(|&n| executor.command_id_of(n))
            .collect();
        if can_key(old_child_ids.len(), old_element, new_element) {
            return self.emit_diff_element_keyed(
                engine,
                executor,
                old_element,
                new_element,
                id,
                &old_child_ids,
                next_backdrop,
                child_shrink,
                ctx,
            );
        }

        let common = old_child_ids.len().min(new_element.children.len());
        let mut mismatch_at = None;
        for index in 0..common {
            if !same_kind(&old_element.children[index], &new_element.children[index]) {
                mismatch_at = Some(index);
                break;
            }
        }
        let prefix = mismatch_at.unwrap_or(common);
        for (index, &child_id) in old_child_ids.iter().take(prefix).enumerate() {
            self.emit_diff_view_with_shrink(
                engine,
                executor,
                &old_element.children[index],
                &new_element.children[index],
                child_id,
                next_backdrop,
                child_shrink,
                ctx,
            )?;
            record_local_state_trigger(
                new_element,
                id,
                index,
                &new_element.children[index],
                child_id,
                ctx,
            );
        }
        for &stale_id in &old_child_ids[prefix..] {
            self.commands
                .push(UiCommand::RemoveSubtree { id: stale_id });
        }
        for (offset, child) in new_element.children[prefix..].iter().enumerate() {
            let child_id = self.emit_mount_view_with_shrink(
                Some(id),
                child,
                next_backdrop,
                child_shrink,
                ctx,
            )?;
            record_local_state_trigger(new_element, id, prefix + offset, child, child_id, ctx);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_diff_element_keyed(
        &mut self,
        engine: &FrameEngine,
        executor: &UiCommandExecutor,
        old: &Element,
        new: &Element,
        parent_id: CommandNodeId,
        old_child_ids: &[CommandNodeId],
        next_backdrop: FillBinding,
        child_shrink: Option<f32>,
        ctx: &mut EmitCtx,
    ) -> Result<(), FormaError> {
        let mut by_key: StrMap<(CommandNodeId, usize)> = StrMap::default();
        for (index, (view, &child_id)) in old.children.iter().zip(old_child_ids.iter()).enumerate()
        {
            if let Some(key) = view.key_ref() {
                by_key.insert(key.to_owned(), (child_id, index));
            }
        }
        let mut desired: Vec<CommandNodeId> = Vec::with_capacity(new.children.len());
        let mut order: Vec<CommandNodeId> = old_child_ids.to_vec();
        for (new_idx, view) in new.children.iter().enumerate() {
            let key = view.key_ref().unwrap_or_default();
            let resolved_child = match by_key.remove(key) {
                Some((child_id, old_index)) => {
                    let old_view = &old.children[old_index];
                    if same_kind(old_view, view) {
                        self.emit_diff_view_with_shrink(
                            engine,
                            executor,
                            old_view,
                            view,
                            child_id,
                            next_backdrop,
                            child_shrink,
                            ctx,
                        )?;
                        desired.push(child_id);
                        child_id
                    } else {
                        self.commands
                            .push(UiCommand::RemoveSubtree { id: child_id });
                        order.retain(|&x| x != child_id);
                        let new_child = self.emit_mount_view_with_shrink(
                            Some(parent_id),
                            view,
                            next_backdrop,
                            child_shrink,
                            ctx,
                        )?;
                        order.push(new_child);
                        desired.push(new_child);
                        new_child
                    }
                }
                None => {
                    let child_id = self.emit_mount_view_with_shrink(
                        Some(parent_id),
                        view,
                        next_backdrop,
                        child_shrink,
                        ctx,
                    )?;
                    order.push(child_id);
                    desired.push(child_id);
                    child_id
                }
            };
            record_local_state_trigger(new, parent_id, new_idx, view, resolved_child, ctx);
        }
        for (stale_id, _) in by_key.values() {
            self.commands
                .push(UiCommand::RemoveSubtree { id: *stale_id });
            order.retain(|x| x != stale_id);
        }
        for (index, &want) in desired.iter().enumerate() {
            if order.get(index) == Some(&want) {
                continue;
            }
            let wire_index = u32::try_from(index).map_err(|_| FormaError::InvalidOperation {
                reason: format!("child index {index} exceeds u32::MAX"),
            })?;
            self.commands.push(UiCommand::InsertChild {
                parent: parent_id,
                child: want,
                index: Some(wire_index),
            });
            if let Some(pos) = order.iter().position(|&c| c == want) {
                order.remove(pos);
            }
            order.insert(index, want);
        }
        Ok(())
    }
}

fn shadow_level_to_box_shadow(level: ShadowLevel) -> Option<BoxShadowSpec> {
    if level == ShadowLevel::NONE {
        return None;
    }
    Some(BoxShadowSpec {
        color: level.color,
        blur: level.blur,
        spread: level.spread,
        offset: (level.offset_x, level.offset_y),
    })
}

fn fill_role_from_resolved(tokens: &ResolvedTokenSet, rgba: [u8; 4]) -> Option<ColorRole> {
    const CANDIDATES: [ColorRole; 8] = [
        ColorRole::Accent,
        ColorRole::Danger,
        ColorRole::Surface,
        ColorRole::Background,
        ColorRole::Elevated,
        ColorRole::Border,
        ColorRole::OnAccent,
        ColorRole::Text,
    ];
    CANDIDATES
        .into_iter()
        .find(|&role| tokens.get(role) == rgba)
}

fn ink_role_from_resolved(
    tokens: &ResolvedTokenSet,
    rgba: [u8; 4],
    backdrop: FillBinding,
) -> Option<ColorRole> {
    if backdrop == FillBinding::Role(ColorRole::Accent) && tokens.get(ColorRole::OnAccent) == rgba {
        return Some(ColorRole::OnAccent);
    }
    if tokens.get(ColorRole::Text) == rgba {
        return Some(ColorRole::Text);
    }
    if tokens.get(ColorRole::TextMuted) == rgba {
        return Some(ColorRole::TextMuted);
    }
    if tokens.get(ColorRole::Accent) == rgba {
        return Some(ColorRole::Accent);
    }
    if tokens.get(ColorRole::Danger) == rgba {
        return Some(ColorRole::Danger);
    }
    None
}

fn surface_material_from_resolved(
    tokens: &ResolvedTokenSet,
    role: SurfaceRole,
    tier: MaterialTier,
) -> ResolvedMaterial {
    let mut color = match role {
        SurfaceRole::Canvas => tokens.get(ColorRole::Background),
        SurfaceRole::Elevated => tokens.get(ColorRole::Elevated),
        SurfaceRole::Chrome | SurfaceRole::Transient | SurfaceRole::Scrim => {
            tokens.get(ColorRole::Surface)
        }
    };
    let border = match (tier, role) {
        (MaterialTier::HighContrast, SurfaceRole::Elevated | SurfaceRole::Transient) => {
            let mut b = tokens.get(ColorRole::Border);
            b[3] = 255;
            color[3] = 255;
            Some(b)
        }
        (MaterialTier::HighContrast, _) => {
            color[3] = 255;
            None
        }
        _ => None,
    };
    ResolvedMaterial { color, border }
}

/// 键控路径判定:两侧子项全部带 key 且各自列表内 key 唯一。
fn can_key(old_len: usize, old: &Element, new: &Element) -> bool {
    if old.children.is_empty() || new.children.is_empty() || old_len != old.children.len() {
        return false;
    }
    if !old.children.iter().all(|view| view.key_ref().is_some())
        || !new.children.iter().all(|view| view.key_ref().is_some())
    {
        return false;
    }
    let unique = |views: &[View]| {
        let mut keys = StrSet::default();
        views.iter().all(|view| {
            view.key_ref()
                .map(|k| keys.insert(k.to_owned()))
                .unwrap_or(false)
        })
    };
    unique(&old.children) && unique(&new.children)
}

/// 同形判定:文本对文本、容器对容器才可复用节点。
fn same_kind(old: &View, new: &View) -> bool {
    matches!(
        (old, new),
        (View::Text(_), View::Text(_)) | (View::Element(_), View::Element(_))
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::view::{AgentActionTool, Button, Input, ModifierExt, ScrollView, Text};
    use forma_design::Theme;
    use forma_kernel::{COLOR_ROLE_COUNT, ColorRole, InputSource, Key, ReactiveGraph};
    use forma_layout::{
        AlignItems, Dimension, FlexDirection, JustifyContent, LengthPercentage, Overflow, Point,
        Size,
    };
    use forma_runtime::{EngineInput, Modifier, fold_modifiers};

    fn engine() -> FrameEngine {
        FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        })
    }

    #[test]
    fn mount_column_appends_children_in_order() {
        let mut engine = engine();
        let root = engine.create_node();
        let view = View::Element(
            Element::column(8.0)
                .push(Text::title("标题"))
                .push(Text::new("正文")),
        );
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        assert_eq!(engine.tree().child_count(root).unwrap(), 1);
        let children = engine.tree().children(mounted.root).unwrap();
        assert_eq!(children.len(), 2);
        assert!(engine.leaf_texts().get(children[0]).is_some());
        assert!(engine.leaf_texts().get(children[1]).is_some());
    }

    #[test]
    fn surface_declaration_binds_role_and_material() {
        use forma_design::SurfaceRole;
        let mut engine = engine();
        let root = engine.create_node();
        let view = View::Element(Element::row(0.0).surface(SurfaceRole::Scrim));
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        assert_eq!(
            engine.surface_role(mounted.root),
            Some(forma_kernel::SurfaceRole::Scrim)
        );
        assert!((engine.surface_fill_alpha(mounted.root) - forma_kernel::SCRIM_ALPHA).abs() < 1e-4);

        let plain = mount(&mut engine, None, &View::Element(Element::row(0.0))).unwrap();
        assert_eq!(engine.surface_role(plain.root), None);
    }

    #[test]
    fn mount_sets_flex_gap_padding_and_fill() {
        let mut engine = engine();
        let root = engine.create_node();
        let view = View::Element(
            Element::row(6.0)
                .padding(10.0)
                .fill([1, 2, 3, 255])
                .width(200.0),
        );
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        let style = engine.styles().get(mounted.root).unwrap();
        assert_eq!(style.flex_direction, FlexDirection::Row);
        assert_eq!(style.padding.left, LengthPercentage::length(10.0));
        assert_eq!(style.gap.width, LengthPercentage::length(6.0));
        assert_eq!(style.size.width, Dimension::length(200.0));
        assert_eq!(engine.color(mounted.root), Some([1, 2, 3, 255]));
    }

    #[test]
    fn mount_injects_default_tokens_and_binds_button_palette() {
        let mut engine = engine();
        let root = engine.create_node();
        let mounted = mount(&mut engine, Some(root), &Button::new("运行").into()).unwrap();
        assert!(engine.resolved_tokens().is_some(), "挂载应注入基线令牌集");
        assert_eq!(engine.color_role(mounted.root), Some(ColorRole::Accent));
        let label = engine.tree().children(mounted.root).unwrap()[0];
        assert_eq!(engine.color_role(label), Some(ColorRole::OnAccent));
    }

    #[test]
    fn token_change_recolors_dsl_button_without_restyle() {
        let mut engine = engine();
        let root = engine.create_node();
        let mounted = mount(&mut engine, Some(root), &Button::new("运行").into()).unwrap();
        let before = engine.node_color(mounted.root).unwrap();
        engine.set_resolved_tokens(Theme::default().tokens_for_tier(MaterialTier::HighContrast));
        assert_ne!(engine.node_color(mounted.root), Some(before));
        assert_eq!(
            engine.color(mounted.root),
            Some(Button::ACCENT),
            "字面色不变"
        );
    }

    #[test]
    fn update_rebinds_fill_between_token_and_custom() {
        let mut engine = engine();
        let root = engine.create_node();
        let accent = engine.theme().tokens.colors.accent;
        let view = View::Element(Element::row(4.0).fill(accent));
        let mut mounted = mount(&mut engine, Some(root), &view).unwrap();
        assert_eq!(engine.color_role(mounted.root), Some(ColorRole::Accent));
        update(
            &mut engine,
            &mut mounted,
            &View::Element(Element::row(4.0).fill([9, 9, 9, 255])),
        )
        .unwrap();
        assert_eq!(engine.color_role(mounted.root), None, "自定义底色不绑定");
        update(&mut engine, &mut mounted, &view).unwrap();
        assert_eq!(engine.color_role(mounted.root), Some(ColorRole::Accent));
    }

    #[test]
    fn same_white_binds_differently_by_parent_fill() {
        let mut engine = engine();
        let root = engine.create_node();
        let accent = engine.theme().tokens.colors.accent;
        let view = View::Element(
            Element::column(4.0)
                .fill(accent)
                .push(Element::row(4.0).push(Text::new("甲").color(Button::ON_ACCENT))),
        );
        let mut mounted = mount(&mut engine, Some(root), &view).unwrap();
        let inner = engine.tree().children(mounted.root).unwrap()[0];
        let on_accent = engine.tree().children(inner).unwrap()[0];
        assert_eq!(engine.color_role(on_accent), Some(ColorRole::OnAccent));
        update(
            &mut engine,
            &mut mounted,
            &View::Element(
                Element::column(4.0)
                    .fill([9, 9, 9, 255])
                    .push(Element::row(4.0).push(Text::new("甲").color(Button::ON_ACCENT))),
            ),
        )
        .unwrap();
        assert_eq!(engine.color_role(mounted.root), None);
        assert_eq!(
            engine.color_role(on_accent),
            None,
            "自定义底色上的白字不再视为 OnAccent"
        );
    }

    #[test]
    fn mount_text_writes_leaf_payload() {
        let mut engine = engine();
        let root = engine.create_node();
        let view = View::Text(Text::caption("说明"));
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        let leaf = engine.leaf_text(mounted.root).unwrap();
        let expected = crate::TextKind::Caption.style_with_scale(engine.theme().tokens.type_scale);
        assert_eq!(leaf.content, "说明");
        assert_eq!(leaf.font_size, expected.0);
        assert_eq!(leaf.weight, expected.1);
        assert_eq!(leaf.line_height_px, Some(expected.2));
    }

    #[test]
    fn mount_button_maps_to_button_role_with_label() {
        let mut engine = engine();
        let root = engine.create_node();
        let view: View = Button::new("运行").into();
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        assert_eq!(mounted.semantics[0].role, Role::Button);
        assert_eq!(mounted.semantics[0].name, "运行");
        assert_eq!(mounted.semantics[0].node, mounted.root);
        assert_eq!(mounted.semantics.len(), 2);
        assert_eq!(mounted.semantics[1].role, Role::Text);
    }

    #[test]
    fn semantic_validation_rejects_an_unnamed_button_on_mount() {
        let mut engine = engine();
        assert!(matches!(
            mount(&mut engine, None, &Button::new("").into()),
            Err(FormaError::MissingAccessibleName { .. })
        ));
    }

    #[test]
    fn semantic_validation_rejects_a_tab_name_cleared_by_update() {
        let mut engine = engine();
        let tab = |name| View::Element(Element::new(Role::Tab, name));
        let mut mounted = mount(&mut engine, None, &tab("预览")).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        assert!(matches!(
            update(&mut engine, &mut mounted, &tab("")),
            Err(FormaError::MissingAccessibleName { .. })
        ));
    }

    #[test]
    fn semantic_sync_omits_anonymous_layout_containers() {
        let mut engine = engine();
        let mounted = mount(&mut engine, None, &Element::row(0.0).into()).unwrap();
        assert!(mounted.semantics.is_empty());
    }

    #[test]
    fn destructive_button_registers_intent_on_mount() {
        let mut engine = engine();
        let root = engine.create_node();
        let view: View = Button::new("删除").destructive().into();
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        assert_eq!(
            engine.action_intent(mounted.root),
            Some(ActionIntent::Destructive)
        );
        assert_eq!(engine.action_intent_entries().len(), 1);
    }

    #[test]
    fn update_syncs_intent_when_button_flips() {
        let mut engine = engine();
        let root = engine.create_node();
        let mut mounted = mount(&mut engine, Some(root), &Button::new("运行").into()).unwrap();
        let node = mounted.root;
        assert!(engine.action_intent(node).is_none());

        update(
            &mut engine,
            &mut mounted,
            &Button::new("运行").destructive().into(),
        )
        .unwrap();
        assert_eq!(engine.action_intent(node), Some(ActionIntent::Destructive));

        update(&mut engine, &mut mounted, &Button::new("运行").into()).unwrap();
        assert!(engine.action_intent(node).is_none());
    }

    #[test]
    fn update_rewrites_text_in_place() {
        let mut engine = engine();
        let root = engine.create_node();
        let mut mounted = mount(&mut engine, Some(root), &View::Text(Text::new("旧"))).unwrap();
        let node = mounted.root;
        update(
            &mut engine,
            &mut mounted,
            &View::Text(Text::title("新标题")),
        )
        .unwrap();
        assert_eq!(mounted.root, node, "文本更新复用同一节点");
        let leaf = engine.leaf_text(node).unwrap();
        assert_eq!(leaf.content, "新标题");
        assert_eq!(leaf.font_size, 20.0);
        assert_eq!(mounted.semantics[0].name, "新标题");
    }

    #[test]
    fn update_rewrites_element_style_and_fill() {
        let mut engine = engine();
        let root = engine.create_node();
        let mut mounted = mount(
            &mut engine,
            Some(root),
            &View::Element(Element::column(8.0).fill([1, 2, 3, 255])),
        )
        .unwrap();
        update(
            &mut engine,
            &mut mounted,
            &View::Element(Element::row(16.0)),
        )
        .unwrap();
        let style = engine.styles().get(mounted.root).unwrap();
        assert_eq!(style.flex_direction, FlexDirection::Row);
        assert_eq!(style.gap.width, LengthPercentage::length(16.0));
        assert_eq!(engine.color(mounted.root), None, "未设底色应清除旧色");
    }

    #[test]
    fn update_appends_and_removes_children() {
        let mut engine = engine();
        let root = engine.create_node();
        let one = View::Element(Element::column(8.0).push(Text::new("A")));
        let mut mounted = mount(&mut engine, Some(root), &one).unwrap();
        let three = View::Element(
            Element::column(8.0)
                .push(Text::new("A"))
                .push(Text::new("B"))
                .push(Text::new("C")),
        );
        update(&mut engine, &mut mounted, &three).unwrap();
        assert_eq!(engine.tree().child_count(mounted.root).unwrap(), 3);
        assert_eq!(mounted.semantics.len(), 3);
        update(&mut engine, &mut mounted, &one).unwrap();
        assert_eq!(engine.tree().child_count(mounted.root).unwrap(), 1);
        assert_eq!(mounted.semantics.len(), 1);
    }

    #[test]
    fn update_replaces_child_when_shape_changes() {
        let mut engine = engine();
        let root = engine.create_node();
        let text_child = View::Element(Element::column(8.0).push(Text::new("A")));
        let mut mounted = mount(&mut engine, Some(root), &text_child).unwrap();
        let old_child = engine.tree().children(mounted.root).unwrap()[0];
        let element_child =
            View::Element(Element::column(8.0).push(Element::row(4.0).push(Text::new("A"))));
        update(&mut engine, &mut mounted, &element_child).unwrap();
        let new_child = engine.tree().children(mounted.root).unwrap()[0];
        assert_ne!(old_child, new_child, "形状变化应替换子树");
        assert_eq!(engine.tree().child_count(new_child).unwrap(), 1);
    }

    #[test]
    fn bind_click_reaches_callback_through_bubble() {
        let mut engine = engine();
        let root = engine.create_node();
        let view = View::Element(
            Element::column(8.0)
                .padding(12.0)
                .push(Text::new("标题"))
                .push(Button::new("加一").action("inc")),
        );
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        let action = mounted.actions[0].clone();
        let hits = std::rc::Rc::new(std::cell::Cell::new(0u32));
        let hits_in = hits.clone();
        bind(&mut engine, &action, move || hits_in.set(hits_in.get() + 1)).unwrap();
        let graph = ReactiveGraph::new();
        engine.tick(&graph, root).unwrap();
        let layout = engine.cache().final_layout(action.node).unwrap();
        let point = Point {
            x: layout.location.x + layout.size.width / 2.0,
            y: layout.location.y + layout.size.height / 2.0,
        };
        let click = EngineInput {
            event_type: EventType::Click,
            source: InputSource::Human,
            at: point,
            delta: 0.0,
            key: None,
            shift: false,
        };
        engine.tick_with_inputs(&graph, root, &[click]).unwrap();
        assert_eq!(hits.get(), 1, "点击经冒泡命中按钮回调");
    }

    #[test]
    fn scroll_view_mounts_clipped_container_with_pinned_children() {
        let mut engine = engine();
        let root = engine.create_node();
        let props = forma_design::ScrollViewProps::new(forma_design::ScrollOrientation::Vertical)
            .with_name("列表");
        let view: View = ScrollView::new(props, 100.0)
            .push(Text::new("一"))
            .push(Text::new("二"))
            .into();
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        let style = engine.styles().get(mounted.root).unwrap();
        assert_eq!(style.overflow.y, Overflow::Hidden, "容器裁剪溢出");
        assert_eq!(style.size.height, Dimension::length(100.0));
        let children = engine.tree().children(mounted.root).unwrap();
        assert_eq!(children.len(), 2);
        for child in children {
            let child_style = engine.styles().get(child).unwrap();
            assert_eq!(child_style.flex_shrink, 0.0, "内容子项不压缩");
        }
        assert_eq!(mounted.semantics[0].role, Role::Generic);
        assert_eq!(mounted.semantics[0].name, "列表");
    }

    #[test]
    fn wheel_scrolls_mounted_scroll_view() {
        let mut engine = engine();
        let root = engine.create_node();
        let props = forma_design::ScrollViewProps::new(forma_design::ScrollOrientation::Vertical)
            .with_name("列表");
        let view: View = ScrollView::new(props, 100.0)
            .push(Element::column(0.0).height(80.0))
            .push(Element::column(0.0).height(80.0))
            .into();
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        let graph = ReactiveGraph::new();
        engine.tick(&graph, root).unwrap();
        let point = Point { x: 20.0, y: 20.0 };
        assert!(
            engine.scroll_wheel(root, point, 40.0).unwrap(),
            "内容溢出时可滚动"
        );
        assert_eq!(engine.scroll_offset(mounted.root), 40.0);
    }

    #[test]
    fn update_rewrites_scroll_view_name() {
        let mut engine = engine();
        let root = engine.create_node();
        let props = forma_design::ScrollViewProps::new(forma_design::ScrollOrientation::Vertical);
        let mut mounted = mount(
            &mut engine,
            Some(root),
            &ScrollView::new(props.clone(), 100.0)
                .push(Text::new("一"))
                .into(),
        )
        .unwrap();
        update(
            &mut engine,
            &mut mounted,
            &ScrollView::new(props.with_name("更新后列表"), 100.0)
                .push(Text::new("一"))
                .into(),
        )
        .unwrap();
        assert_eq!(mounted.semantics[0].name, "更新后列表");
    }

    #[test]
    fn mount_registers_agent_action_metadata() {
        let mut engine = engine();
        let root = engine.create_node();
        let tool =
            AgentActionTool::new("increment", RiskTier::ReversibleMutation).description("计数加一");
        let view: View = Button::new("加一").agent_action(tool).into();
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        assert_eq!(mounted.agent_actions.len(), 1);
        let action = &mounted.agent_actions[0];
        assert_eq!(action.name, "increment");
        assert_eq!(action.description, "计数加一");
        assert_eq!(action.risk, RiskTier::ReversibleMutation);
        assert_eq!(action.node, mounted.root);
    }

    #[test]
    fn update_replaces_agent_action_name() {
        let mut engine = engine();
        let root = engine.create_node();
        let mut mounted = mount(
            &mut engine,
            Some(root),
            &Button::new("旧")
                .agent_action(AgentActionTool::new("old", RiskTier::ReadOnly))
                .into(),
        )
        .unwrap();
        update(
            &mut engine,
            &mut mounted,
            &Button::new("新")
                .agent_action(AgentActionTool::new("new", RiskTier::Destructive))
                .into(),
        )
        .unwrap();
        assert_eq!(mounted.agent_actions.len(), 1);
        assert_eq!(mounted.agent_actions[0].name, "new");
        assert_eq!(mounted.agent_actions[0].risk, RiskTier::Destructive);
    }

    #[test]
    fn keyed_update_reuses_nodes_and_moves_by_key() {
        let mut engine = engine();
        let root = engine.create_node();
        let view = View::Element(
            Element::column(4.0)
                .push(Text::new("甲").key("a"))
                .push(Text::new("乙").key("b")),
        );
        let mut mounted = mount(&mut engine, Some(root), &view).unwrap();
        let before = engine.tree().children(mounted.root).unwrap();
        let next = View::Element(
            Element::column(4.0)
                .push(Text::new("乙改").key("b"))
                .push(Text::new("甲改").key("a")),
        );
        update(&mut engine, &mut mounted, &next).unwrap();
        let after = engine.tree().children(mounted.root).unwrap();
        assert_eq!(after, vec![before[1], before[0]], "键控重排复用节点");
        assert_eq!(engine.leaf_text(before[1]).unwrap().content, "乙改");
        assert_eq!(engine.leaf_text(before[0]).unwrap().content, "甲改");
    }

    #[test]
    fn keyed_insert_and_remove_children() {
        let mut engine = engine();
        let root = engine.create_node();
        let view = View::Element(
            Element::column(0.0)
                .push(Text::new("a").key("a"))
                .push(Text::new("b").key("b")),
        );
        let mut mounted = mount(&mut engine, Some(root), &view).unwrap();
        let before = engine.tree().children(mounted.root).unwrap();
        let next = View::Element(
            Element::column(0.0)
                .push(Text::new("a2").key("a"))
                .push(Text::new("c").key("c")),
        );
        update(&mut engine, &mut mounted, &next).unwrap();
        let after = engine.tree().children(mounted.root).unwrap();
        assert_eq!(after.len(), 2);
        assert_eq!(after[0], before[0], "键 a 复用原节点");
        assert!(!after.contains(&before[1]), "键 b 的对子树已回收");
        assert_eq!(engine.leaf_text(before[0]).unwrap().content, "a2");
    }

    #[test]
    fn duplicate_keys_fall_back_to_index_semantics() {
        let mut engine = engine();
        let root = engine.create_node();
        let view = View::Element(
            Element::column(0.0)
                .push(Text::new("x").key("dup"))
                .push(Text::new("y").key("dup")),
        );
        let mut mounted = mount(&mut engine, Some(root), &view).unwrap();
        let before = engine.tree().children(mounted.root).unwrap();
        let next = View::Element(
            Element::column(0.0)
                .push(Text::new("x2").key("dup"))
                .push(Text::new("y2").key("dup")),
        );
        update(&mut engine, &mut mounted, &next).unwrap();
        let after = engine.tree().children(mounted.root).unwrap();
        assert_eq!(after, before, "重复 key 走索引语义,节点不移动");
        assert_eq!(engine.leaf_text(before[0]).unwrap().content, "x2");
        assert_eq!(engine.leaf_text(before[1]).unwrap().content, "y2");
    }

    #[test]
    fn mixed_keys_fall_back_to_index_semantics() {
        let mut engine = engine();
        let root = engine.create_node();
        let view = View::Element(
            Element::column(0.0)
                .push(Text::new("a").key("a"))
                .push(Text::new("b")),
        );
        let mut mounted = mount(&mut engine, Some(root), &view).unwrap();
        let before = engine.tree().children(mounted.root).unwrap();
        let next = View::Element(
            Element::column(0.0)
                .push(Text::new("a2").key("a"))
                .push(Text::new("b2")),
        );
        update(&mut engine, &mut mounted, &next).unwrap();
        let after = engine.tree().children(mounted.root).unwrap();
        assert_eq!(after, before, "混入无 key 子项时整体退索引语义");
        assert_eq!(engine.leaf_text(before[0]).unwrap().content, "a2");
        assert_eq!(engine.leaf_text(before[1]).unwrap().content, "b2");
    }

    #[test]
    fn mounted_controls_carry_alignment_into_layout_styles() {
        let mut engine = engine();
        let root = engine.create_node();
        let view = View::Element(
            Element::column(8.0)
                .push(Input::new("姓名", "张三"))
                .push(Button::new("保存")),
        );
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        let nodes = engine.tree().children(mounted.root).unwrap();
        let input = engine.styles().get(nodes[0]).unwrap();
        assert_eq!(input.align_items, Some(AlignItems::Center));
        assert_eq!(input.justify_content, None);
        let button = engine.styles().get(nodes[1]).unwrap();
        assert_eq!(button.align_items, Some(AlignItems::Center));
        assert_eq!(button.justify_content, Some(JustifyContent::Center));
    }

    #[test]
    fn sync_semantics_keeps_one_selected_item_in_single_select_lists() {
        let mut engine = engine();
        let list = Element::new(Role::List, "项目列表")
            .direction(Direction::Column)
            .width(120.0)
            .height(80.0)
            .push(
                Element::new(Role::ListItem, "甲")
                    .width(104.0)
                    .height(24.0)
                    .states(AxStates::SELECTED),
            )
            .push(
                Element::new(Role::ListItem, "乙")
                    .width(104.0)
                    .height(24.0)
                    .states(AxStates::SELECTED),
            );
        let view = Element::column(0.0).width(160.0).height(120.0).push(list);
        let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();

        let node = |name: &str| {
            mounted
                .semantics
                .iter()
                .find(|semantic| semantic.name == name)
                .map(|semantic| semantic.node)
                .unwrap()
        };
        assert_eq!(
            engine.selection(node("项目列表")).unwrap(),
            vec![node("甲")]
        );
        assert!(
            !engine
                .ax()
                .states(node("乙"))
                .unwrap()
                .intersects(AxStates::SELECTED)
        );
    }

    #[test]
    fn sync_semantics_accumulates_in_multiselectable_lists() {
        let mut engine = engine();
        let list = Element::new(Role::List, "项目列表")
            .direction(Direction::Column)
            .width(120.0)
            .height(80.0)
            .states(AxStates::MULTISELECTABLE)
            .push(
                Element::new(Role::ListItem, "甲")
                    .width(104.0)
                    .height(24.0)
                    .states(AxStates::SELECTED),
            )
            .push(
                Element::new(Role::ListItem, "乙")
                    .width(104.0)
                    .height(24.0)
                    .states(AxStates::SELECTED),
            );
        let view = Element::column(0.0).width(160.0).height(120.0).push(list);
        let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();

        let node = |name: &str| {
            mounted
                .semantics
                .iter()
                .find(|semantic| semantic.name == name)
                .map(|semantic| semantic.node)
                .unwrap()
        };
        assert!(engine.is_multiselectable(node("项目列表")).unwrap());
        assert_eq!(
            engine.selection(node("项目列表")).unwrap(),
            vec![node("甲"), node("乙")]
        );
    }

    #[test]
    fn unmount_1000_cycles_returns_all_tables_to_baseline() {
        let mut engine = engine();
        let baseline = engine.table_counts();
        let graph = ReactiveGraph::new();
        for i in 0..1000 {
            let v1: View = Button::new(format!("Run {i}")).action("run").into();
            let mut mounted = mount(&mut engine, None, &v1).unwrap();
            sync_semantics(&mut engine, &mounted.semantics).unwrap();
            engine.tick(&graph, mounted.root).unwrap();
            let v2: View = Button::new(format!("Stop {i}")).action("run").into();
            update(&mut engine, &mut mounted, &v2).unwrap();
            sync_semantics(&mut engine, &mounted.semantics).unwrap();
            engine.tick(&graph, mounted.root).unwrap();
            unmount(&mut engine, mounted).unwrap();
        }
        assert_eq!(engine.table_counts(), baseline);
    }

    #[test]
    fn button_matches_layout_rect_for_all_label_lengths() {
        let mut engine = engine();
        let graph = ReactiveGraph::new();
        let view: View = Element::row(16.0)
            .padding(12.0)
            .push(Button::new("Save").action("save"))
            .push(Button::new("Delete").destructive().action("delete"))
            .push(Button::new("Very Long Action Label").action("long"))
            .into();
        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        engine.tick(&graph, mounted.root).unwrap();
        let scene = engine.record_scene(mounted.root).unwrap();

        for label in ["Save", "Delete", "Very Long Action Label"] {
            let btn_node = mounted
                .semantics
                .iter()
                .find(|s| s.role == Role::Button && s.name == label)
                .unwrap()
                .node;
            let btn_rect = engine.world_rect(btn_node).unwrap();
            let matches_exact = scene.items.iter().any(|item| match item {
                forma_kernel::SceneItem::RoundedRect { rect, .. } => {
                    (rect.x - btn_rect.x).abs() < 0.01
                        && (rect.y - btn_rect.y).abs() < 0.01
                        && (rect.width - btn_rect.width).abs() < 0.01
                        && (rect.height - btn_rect.height).abs() < 0.01
                }
                _ => false,
            });
            assert!(
                matches_exact,
                "button `{label}` RoundedRect must match laid-out rect {btn_rect:?}"
            );
        }
    }

    #[test]
    fn fold_modifiers_preserves_padding_background_order_and_single_node() {
        let mut engine = engine();
        let probe = engine.create_node();

        let m_pad_then_bg = Modifier::new()
            .padding_all(16.0)
            .background_role(ColorRole::Accent);
        let folded_pad_bg = fold_modifiers(probe, &m_pad_then_bg, [0.0; 4], 24.0, false).unwrap();
        assert_eq!(folded_pad_bg.paint_layers[0].inset, Insets::all(16.0));

        let m_bg_then_pad = Modifier::new()
            .background_role(ColorRole::Accent)
            .padding_all(16.0);
        let folded_bg_pad = fold_modifiers(probe, &m_bg_then_pad, [0.0; 4], 24.0, false).unwrap();
        assert_eq!(folded_bg_pad.paint_layers[0].inset, Insets::zero());

        let view = View::Element(Element::new(Role::Generic, "card").modifier(m_pad_then_bg));
        let mounted = mount(&mut engine, None, &view).unwrap();
        assert_eq!(mounted.tracked_node_count(), 1);
    }

    #[test]
    fn ax_relations_resolve_by_unique_key_and_error_on_missing() {
        let mut engine = engine();
        let valid = View::Element(
            Element::column(4.0)
                .push(
                    Element::new(Role::TextInput, "Email")
                        .key("email")
                        .ax_relation(AxRelation::ErrorMessage, "email-err"),
                )
                .push(Element::new(Role::Alert, "Invalid email").key("email-err")),
        );
        let mounted = mount(&mut engine, None, &valid).unwrap();
        let input_node = mounted
            .semantics
            .iter()
            .find(|s| s.name == "Email")
            .unwrap()
            .node;
        let err_node = mounted
            .semantics
            .iter()
            .find(|s| s.name == "Invalid email")
            .unwrap()
            .node;
        assert_eq!(
            engine.ax_relation(input_node, AxRelation::ErrorMessage),
            Some(err_node)
        );

        let missing = View::Element(
            Element::column(4.0).push(
                Element::new(Role::TextInput, "Email")
                    .key("email")
                    .ax_relation(AxRelation::ErrorMessage, "nonexistent"),
            ),
        );
        assert!(matches!(
            mount(&mut engine, None, &missing),
            Err(FormaError::InvalidOperation { .. })
        ));

        let duplicate = View::Element(
            Element::column(4.0)
                .push(
                    Element::new(Role::TextInput, "Email")
                        .key("email")
                        .ax_relation(AxRelation::ErrorMessage, "dup"),
                )
                .push(Element::new(Role::Alert, "Err 1").key("dup"))
                .push(Element::new(Role::Alert, "Err 2").key("dup")),
        );
        assert!(matches!(
            mount(&mut engine, None, &duplicate),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn destructive_shortcut_blocked_and_border_role_live() {
        let mut engine = engine();
        let view = View::Element(
            Element::column(0.0).push(
                Element::new(Role::Button, "Delete")
                    .destructive()
                    .border_role(2.0, ColorRole::Border),
            ),
        );
        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        let btn = mounted
            .semantics
            .iter()
            .find(|s| s.role == Role::Button)
            .unwrap()
            .node;
        engine.set_focus(Some(btn)).unwrap();
        let graph = ReactiveGraph::new();
        let report = engine
            .tick_with_inputs(
                &graph,
                mounted.root,
                &[EngineInput {
                    event_type: EventType::KeyDown,
                    source: InputSource::Human,
                    at: Point { x: 0.0, y: 0.0 },
                    delta: 0.0,
                    key: Some(Key::Enter),
                    shift: false,
                }],
            )
            .unwrap();
        assert_eq!(report.blocked_actions, 1);

        let before_tokens = engine.resolved_tokens().unwrap();
        let before = engine.border(btn).unwrap().color;
        let mut colors = [[0u8; 4]; COLOR_ROLE_COUNT];
        for role in ColorRole::ALL {
            colors[role.index()] = before_tokens.get(role);
        }
        colors[ColorRole::Border.index()] = [255, 0, 128, 255];
        engine.set_resolved_tokens(ResolvedTokenSet::from_colors(colors));
        let after = engine.border(btn).unwrap().color;
        assert_ne!(before, after);
        assert_eq!(after, [255, 0, 128, 255]);
    }

    #[test]
    fn ax_relations_preflight_is_atomic_and_update_clears_stale_relation() {
        let mut engine = engine();
        let baseline = engine.table_counts();

        let bad_missing = View::Element(
            Element::column(4.0).push(
                Element::new(Role::TextInput, "Email")
                    .key("email")
                    .ax_relation(AxRelation::ErrorMessage, "missing"),
            ),
        );
        assert!(matches!(
            mount(&mut engine, None, &bad_missing),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(
            engine.table_counts(),
            baseline,
            "failed mount with missing ax_relation must not leak nodes into engine"
        );

        let bad_dup = View::Element(
            Element::column(4.0)
                .push(
                    Element::new(Role::TextInput, "Email")
                        .key("email")
                        .ax_relation(AxRelation::ErrorMessage, "dup"),
                )
                .push(Element::new(Role::Alert, "Err 1").key("dup"))
                .push(Element::new(Role::Alert, "Err 2").key("dup")),
        );
        assert!(matches!(
            mount(&mut engine, None, &bad_dup),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(
            engine.table_counts(),
            baseline,
            "failed mount with duplicate key must not leak nodes into engine"
        );

        let with_rel = View::Element(
            Element::column(4.0)
                .push(
                    Element::new(Role::TextInput, "Email")
                        .key("email")
                        .ax_relation(AxRelation::ErrorMessage, "email-err"),
                )
                .push(Element::new(Role::Alert, "Invalid email").key("email-err")),
        );
        let mut mounted = mount(&mut engine, None, &with_rel).unwrap();
        let input_node = mounted
            .semantics
            .iter()
            .find(|s| s.name == "Email")
            .unwrap()
            .node;
        let err_node = mounted
            .semantics
            .iter()
            .find(|s| s.name == "Invalid email")
            .unwrap()
            .node;
        assert_eq!(
            engine.ax_relation(input_node, AxRelation::ErrorMessage),
            Some(err_node)
        );

        let counts_before_bad_update = engine.table_counts();
        assert!(matches!(
            update(&mut engine, &mut mounted, &bad_missing),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(
            engine.table_counts(),
            counts_before_bad_update,
            "failed update must leave engine tables untouched"
        );
        assert_eq!(
            engine.ax_relation(input_node, AxRelation::ErrorMessage),
            Some(err_node)
        );

        let without_rel = View::Element(
            Element::column(4.0)
                .push(Element::new(Role::TextInput, "Email").key("email"))
                .push(Element::new(Role::Alert, "Invalid email").key("email-err")),
        );
        update(&mut engine, &mut mounted, &without_rel).unwrap();
        assert_eq!(
            engine.ax_relation(input_node, AxRelation::ErrorMessage),
            None,
            "dropping ax_relation on update must clear stale relation"
        );
    }

    #[test]
    fn push_element_respects_modifier_ax_overrides_and_clear_precedence() {
        use crate::view::button;

        let mut engine = engine();
        let view = button(
            "",
            Modifier::new().ax_name("Save").ax_states(
                AxStates::SELECTED.union(AxStates::DISABLED),
                AxStates::DISABLED,
            ),
        );
        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        assert_eq!(mounted.semantics[0].role, Role::Button);
        assert_eq!(mounted.semantics[0].name, "Save");
        assert!(mounted.semantics[0].states.intersects(AxStates::SELECTED));
        assert!(!mounted.semantics[0].states.intersects(AxStates::DISABLED));
        assert_eq!(engine.ax().name(mounted.root).unwrap(), "Save");
        let states = engine.ax().states(mounted.root).unwrap();
        assert!(states.intersects(AxStates::SELECTED));
        assert!(!states.intersects(AxStates::DISABLED));

        // 确认 crate root 与 prelude 同时导出 ColorSpec。
        let _root_color: crate::ColorSpec = ColorSpec::Role {
            role: ColorRole::Accent,
            fallback: None,
        };
        let _prelude_color: crate::prelude::ColorSpec = _root_color;
    }

    #[test]
    fn element_gestures_coexist_with_modifier_drag_without_duplication() {
        use forma_runtime::{GestureA11yFallback, GestureAxis};

        let mut engine = engine();
        let graph = ReactiveGraph::new();
        let build = || {
            let drag_cb = CallbackId(11);
            let tap_cb = CallbackId(22);
            let el = Element::new(Role::Button, "Draggable")
                .width(100.0)
                .height(60.0)
                .modifier(Modifier::new().drag(GestureAxis::Horizontal, 4.0, None, Some(drag_cb)))
                .gesture(
                    GestureBinding {
                        gesture: Gesture::Tap,
                        fallback: Some(GestureA11yFallback {
                            action_name: "Activate".to_owned(),
                            shortcut_hint: None,
                        }),
                    },
                    None,
                    Some(tap_cb),
                );
            View::Element(el)
        };
        let mut mounted = mount(&mut engine, None, &build()).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        engine.tick(&graph, mounted.root).unwrap();

        // 重复 update 不应重复累计手势。
        update(&mut engine, &mut mounted, &build()).unwrap();
        update(&mut engine, &mut mounted, &build()).unwrap();
        engine.tick(&graph, mounted.root).unwrap();

        // 触发 Tap:证明 Element.gestures 在重复 update 后仍仅触发一次。
        let at = Point { x: 20.0, y: 20.0 };
        engine
            .tick_with_inputs(
                &graph,
                mounted.root,
                &[
                    EngineInput {
                        event_type: EventType::PointerDown,
                        source: InputSource::Human,
                        at,
                        delta: 0.0,
                        key: None,
                        shift: false,
                    },
                    EngineInput {
                        event_type: EventType::PointerUp,
                        source: InputSource::Human,
                        at,
                        delta: 0.0,
                        key: None,
                        shift: false,
                    },
                ],
            )
            .unwrap();
        let tap_outcomes = engine.drain_gesture_outcomes();
        let tap_count = tap_outcomes
            .iter()
            .filter(|o| matches!(o, GestureOutcome::Tap { node, .. } if *node == mounted.root))
            .count();
        assert_eq!(tap_count, 1, "Tap gesture must fire exactly once");

        // 触发水平拖拽:证明 Modifier::drag 未被 Element.gestures 清空且无重复。
        engine
            .tick_with_inputs(
                &graph,
                mounted.root,
                &[
                    EngineInput {
                        event_type: EventType::PointerDown,
                        source: InputSource::Human,
                        at,
                        delta: 0.0,
                        key: None,
                        shift: false,
                    },
                    EngineInput {
                        event_type: EventType::PointerMove,
                        source: InputSource::Human,
                        at: Point { x: 40.0, y: 20.0 },
                        delta: 0.0,
                        key: None,
                        shift: false,
                    },
                    EngineInput {
                        event_type: EventType::PointerUp,
                        source: InputSource::Human,
                        at: Point { x: 40.0, y: 20.0 },
                        delta: 0.0,
                        key: None,
                        shift: false,
                    },
                ],
            )
            .unwrap();
        let drag_outcomes = engine.drain_gesture_outcomes();
        let drag_began_count = drag_outcomes
            .iter()
            .filter(|o| {
                matches!(
                    o,
                    GestureOutcome::Drag {
                        node,
                        phase: forma_runtime::GesturePhase::Began,
                        ..
                    } if *node == mounted.root
                )
            })
            .count();
        assert_eq!(
            drag_began_count, 1,
            "Modifier::drag must survive Element.gestures and fire Began once"
        );
    }

    #[test]
    fn grid_dsl_mounts_real_display_grid_and_positions_cells() {
        use crate::view::grid;
        use forma_layout::Display;
        use forma_runtime::GridTrack;

        let mut engine = FrameEngine::new(Size {
            width: 310.0,
            height: 200.0,
        });
        let graph = ReactiveGraph::new();
        let make_view = |h: f32| {
            grid(
                [GridTrack::Px(100.0), GridTrack::Fr(1.0)],
                10.0,
                (
                    Element::new(Role::Generic, "a").key("a").height(h),
                    Element::new(Role::Generic, "b").key("b").height(h),
                    Element::new(Role::Generic, "c").key("c").height(h),
                ),
            )
            .width(310.0)
            .height(200.0)
        };
        let mut mounted = mount(&mut engine, None, &make_view(40.0)).unwrap();
        engine.tick(&graph, mounted.root).unwrap();
        assert_eq!(engine.style(mounted.root).unwrap().display, Display::Grid);
        let children = engine.tree().children(mounted.root).unwrap();
        let la = engine.world_rect(children[0]).unwrap();
        let lb = engine.world_rect(children[1]).unwrap();
        let lc = engine.world_rect(children[2]).unwrap();
        assert!((la.x - 0.0).abs() < 0.5 && (la.width - 100.0).abs() < 0.5);
        assert!((lb.x - 110.0).abs() < 0.5 && (lb.width - 200.0).abs() < 0.5);
        assert!((lc.x - 0.0).abs() < 0.5 && lc.y > 40.0);

        update(&mut engine, &mut mounted, &make_view(50.0)).unwrap();
        engine.tick(&graph, mounted.root).unwrap();
        assert_eq!(engine.style(mounted.root).unwrap().display, Display::Grid);
    }

    #[test]
    fn virtual_list_prunes_dead_active_and_free_slots_and_scopes_keys_per_table() {
        use crate::widgets::{DataTable, VIRTUAL_WINDOW_STATE_KEY};

        let make_rows = |prefix: &str, count: usize| -> Vec<Vec<String>> {
            (0..count).map(|i| vec![format!("{prefix}-{i}")]).collect()
        };
        let build = |off_a: f32, off_b: f32| {
            View::Element(
                Element::column(8.0)
                    .push(
                        View::from(
                            DataTable::new("TableA", ["Val"], make_rows("A", 30))
                                .compact(true)
                                .sticky_header(true)
                                .viewport_height(84.0)
                                .scroll_offset(off_a),
                        )
                        .key("table-a"),
                    )
                    .push(
                        View::from(
                            DataTable::new("TableB", ["Val"], make_rows("B", 30))
                                .compact(true)
                                .sticky_header(false)
                                .viewport_height(84.0)
                                .scroll_offset(off_b),
                        )
                        .key("table-b"),
                    ),
            )
        };

        let mut engine = FrameEngine::new(Size {
            width: 640.0,
            height: 480.0,
        });
        let mut mounted = mount(&mut engine, None, &build(0.0, 0.0)).unwrap();
        let grids: Vec<NodeId> = engine.tree().children(mounted.root).unwrap();
        assert_eq!(grids.len(), 2);
        let grid_a = grids[0];
        let grid_b = grids[1];

        let st_a = engine
            .state_store()
            .get(grid_a, &VIRTUAL_WINDOW_STATE_KEY)
            .unwrap();
        let st_b = engine
            .state_store()
            .get(grid_b, &VIRTUAL_WINDOW_STATE_KEY)
            .unwrap();
        let a_row0 = st_a.slot_of(0).expect("table A slot 0");
        let b_row0 = st_b.slot_of(0).expect("table B slot 0");
        assert_ne!(a_row0, b_row0, "scoped keys must not collide across tables");
        assert_eq!(engine.tree().parent(a_row0).unwrap(), Some(grid_a));
        assert_eq!(engine.tree().parent(b_row0).unwrap(), Some(grid_b));

        // Directly scroll state first so window shifts past row 0 on next update.
        DataTable::scroll_by(&mut engine, grid_a, 280.0);
        update(&mut engine, &mut mounted, &build(280.0, 0.0)).unwrap();

        let st_a_after = engine
            .state_store()
            .get(grid_a, &VIRTUAL_WINDOW_STATE_KEY)
            .unwrap();
        for h in st_a_after.slot_handles() {
            assert!(
                engine.tree().parent(h).is_ok(),
                "dead handle {h:?} survived in VirtualWindowState"
            );
        }
        // Verify all active slots of A belong to A, and B's belong to B.
        for idx in 0..30 {
            if let Some(n) = st_a_after.slot_of(idx) {
                assert_eq!(engine.tree().parent(n).unwrap(), Some(grid_a));
            }
        }
        let st_b_after = engine
            .state_store()
            .get(grid_b, &VIRTUAL_WINDOW_STATE_KEY)
            .unwrap();
        for idx in 0..30 {
            if let Some(n) = st_b_after.slot_of(idx) {
                assert_eq!(engine.tree().parent(n).unwrap(), Some(grid_b));
            }
        }
    }
}
