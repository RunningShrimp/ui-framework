//! 一次性挂载与增量更新:经统一 `UiCommand` IR 与 [`UiCommandExecutor`] 落到 `FrameEngine`。
//!
//! 语义登记表与行动表交给宿主(`sync_semantics` 做 AX 校验与选择联动收口),
//! 所有节点创建/样式/文本/插入/重排/卸载统一通过命令批次执行(`SPEC-02-R4.1`)。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use forma_design::dlp::{DefaultPack, Tokens};
use forma_design::{
    ControlKind, FillBinding, StylePackage, fill_role_of_literal, ink_role_of_literal,
    tokens_to_resolved,
};
use forma_kernel::{
    ActionIntent, AxStates, BoxShadowSpec, ColorRole, EventPhase, EventType, FocusRingSpec,
    FormaError, InsertPos, ListenerId, NodeId, Paint, Rect, ResolvedTokenSet, RiskTier, Role,
    SceneItem, Stroke,
};
use forma_layout::Point;
use forma_runtime::{
    ColorSpec, CommandNodeId, FrameEngine, LayoutAlign, LayoutDirection, LayoutJustify, NodeKind,
    NodePropPatch, OverlayEntry, UiCommand, UiCommandExecutor,
};

use crate::view::{Align, Direction, Element, Justify, OverlaySpec, Text, View};

/// 语义登记项(节点 + 角色 + 名字;宿主据此落 AX 树)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Semantic {
    /// 节点。
    pub node: NodeId,
    /// 无障碍角色。
    pub role: Role,
    /// 无障碍名(交互节点的空名由 [`sync_semantics`] 在 P2 拒绝)。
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

/// 把 `mounted.overlays` 同步进 [`FrameEngine`] 的顶层 Portal 浮层栈。
///
/// 仅移除属于当前 `mounted` 子树但已不在 `mounted.overlays` 中的旧浮层,
/// 不会误关闭其他独立挂载的弹窗。
pub fn sync_overlays(engine: &mut FrameEngine, mounted: &Mounted) -> Result<(), FormaError> {
    let desired: BTreeSet<NodeId> = mounted.overlays.iter().map(|(node, _)| *node).collect();
    let stale: Vec<NodeId> = engine
        .overlays()
        .iter()
        .map(|entry| entry.node)
        .filter(|node| mounted.executor.command_id_of(*node).is_some() && !desired.contains(node))
        .collect();
    if !stale.is_empty() {
        let kept: Vec<OverlayEntry> = engine
            .overlays()
            .iter()
            .copied()
            .filter(|entry| !stale.contains(&entry.node))
            .collect();
        while engine.pop_overlay().is_some() {}
        for entry in kept {
            let _ = engine.push_overlay(entry);
        }
    }
    let existing: BTreeSet<NodeId> = engine.overlays().iter().map(|e| e.node).collect();
    for &(node, spec) in &mounted.overlays {
        if !existing.contains(&node) {
            engine.push_overlay(OverlayEntry {
                node,
                kind: spec.kind,
                anchor: None,
                dismiss_on_outside: spec.dismiss_on_outside,
                modal_scrim: spec.modal_scrim,
            })?;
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

/// 挂载结果(保留视图快照与 [`UiCommandExecutor`] 供增量更新/原子卸载)。
pub struct Mounted {
    /// 挂载出的子树根。
    pub root: NodeId,
    /// 语义登记表(先父后子,深度优先)。
    pub semantics: Vec<Semantic>,
    /// 行动表(先父后子)。
    pub actions: Vec<ActionRef>,
    /// UI-as-API 行动表(仅带 `agent_action` 声明的按钮;先父后子)。
    pub agent_actions: Vec<AgentActionRef>,
    /// 声明式浮层表(先父后子;交由 [`sync_overlays`] 同步到引擎 Portal 栈)。
    pub overlays: Vec<(NodeId, OverlaySpec)>,
    view: View,
    executor: UiCommandExecutor,
    cmd_root: CommandNodeId,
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
            .field("view", &self.view)
            .finish()
    }
}

impl Mounted {
    /// 查询节点挂载时记录的稳定 key(若有;供虚拟列表与诊断断言)。
    #[must_use]
    pub fn key_of_node(&self, node: NodeId) -> Option<&str> {
        self.executor
            .command_id_of(node)
            .and_then(|id| self.executor.key_of(id))
    }

    /// 返回当前由执行器追踪的存活节点数。
    #[must_use]
    pub fn tracked_node_count(&self) -> usize {
        self.executor.node_count()
    }
}

/// 把视图树挂到 `parent` 之下(`None` 表示独立根);经 [`UiCommandExecutor`] 批量落地。
pub fn mount(
    engine: &mut FrameEngine,
    parent: Option<NodeId>,
    view: &View,
) -> Result<Mounted, FormaError> {
    mount_inner(engine, parent, view, None)
}

/// 使用显式 [`StylePackage`] 挂载视图树(完整接管控件外观代理、圆角、令牌与焦点环,`SPEC-03-R3.5`)。
pub fn mount_with_style(
    engine: &mut FrameEngine,
    parent: Option<NodeId>,
    view: &View,
    style: &dyn StylePackage,
) -> Result<Mounted, FormaError> {
    mount_inner(engine, parent, view, Some(style))
}

fn mount_inner(
    engine: &mut FrameEngine,
    parent: Option<NodeId>,
    view: &View,
    style: Option<&dyn StylePackage>,
) -> Result<Mounted, FormaError> {
    if let Some(pkg) = style {
        let env = engine.adaptive_environment();
        let resolved = pkg.resolve_tokens(&env);
        let focus = pkg.focus_style();
        engine.set_resolved_tokens(resolved);
        engine.set_focus_ring_spec(FocusRingSpec {
            kind: focus.kind,
            width: f32::from(focus.width),
            offset: f32::from(focus.offset),
            color: focus.color,
        });
    } else if engine.resolved_tokens().is_none() {
        engine.set_resolved_tokens(tokens_to_resolved(&tokens()));
    }
    let mut executor = UiCommandExecutor::new();
    let mut draft = MountDraft::new(engine, style);
    let mut ctx = EmitCtx::default();
    let cmd_root = draft.emit_mount_view(&mut executor, None, view, FillBinding::None, &mut ctx)?;
    draft.commands.push(UiCommand::Commit { root: cmd_root });
    executor.execute_batch(engine, draft.commands)?;
    apply_rich_texts(engine, &executor, &ctx.rich_texts);
    let root = executor
        .resolve(cmd_root)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: "mounted root CommandNodeId unresolved".into(),
        })?;
    if let Some(parent_node) = parent {
        engine.insert_child(parent_node, root, InsertPos::Append)?;
    }
    let finalized = ctx.finalize(&executor)?;
    Ok(Mounted {
        root,
        semantics: finalized.semantics,
        actions: finalized.actions,
        agent_actions: finalized.agent_actions,
        overlays: finalized.overlays,
        view: view.clone(),
        executor,
        cmd_root,
    })
}

/// 增量更新:经 [`UiCommand`] IR 将已挂载子树就地差量更新为新视图。
pub fn update(
    engine: &mut FrameEngine,
    mounted: &mut Mounted,
    view: &View,
) -> Result<(), FormaError> {
    update_inner(engine, mounted, view, None)
}

/// 使用显式 [`StylePackage`] 增量更新已挂载子树。
pub fn update_with_style(
    engine: &mut FrameEngine,
    mounted: &mut Mounted,
    view: &View,
    style: &dyn StylePackage,
) -> Result<(), FormaError> {
    update_inner(engine, mounted, view, Some(style))
}

fn update_inner(
    engine: &mut FrameEngine,
    mounted: &mut Mounted,
    view: &View,
    style: Option<&dyn StylePackage>,
) -> Result<(), FormaError> {
    if let Some(pkg) = style {
        let env = engine.adaptive_environment();
        let resolved = pkg.resolve_tokens(&env);
        let focus = pkg.focus_style();
        engine.set_resolved_tokens(resolved);
        engine.set_focus_ring_spec(FocusRingSpec {
            kind: focus.kind,
            width: f32::from(focus.width),
            offset: f32::from(focus.offset),
            color: focus.color,
        });
    }
    let mut ctx = EmitCtx::default();
    let mut draft = MountDraft::new(engine, style);
    draft.emit_diff_view(
        engine,
        &mut mounted.executor,
        &mounted.view,
        view,
        mounted.cmd_root,
        FillBinding::None,
        &mut ctx,
    )?;
    draft.commands.push(UiCommand::Commit {
        root: mounted.cmd_root,
    });
    mounted.executor.execute_batch(engine, draft.commands)?;
    apply_rich_texts(engine, &mounted.executor, &ctx.rich_texts);
    let finalized = ctx.finalize(&mounted.executor)?;
    mounted.semantics = finalized.semantics;
    mounted.actions = finalized.actions;
    mounted.agent_actions = finalized.agent_actions;
    mounted.overlays = finalized.overlays;
    mounted.view = view.clone();
    Ok(())
}

/// 原子卸载整棵已挂载子树(`UiCommand::RemoveSubtree` → `FrameEngine::unmount_subtree`)。
pub fn unmount(engine: &mut FrameEngine, mut mounted: Mounted) -> Result<(), FormaError> {
    mounted.executor.execute(
        engine,
        UiCommand::RemoveSubtree {
            id: mounted.cmd_root,
        },
    )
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
}

struct PendingRichText {
    id: CommandNodeId,
    content: String,
    font_size: f32,
    weight: u16,
    line_height: Option<f32>,
    spans: Vec<forma_layout::LeafSpan>,
}

#[derive(Default)]
struct EmitCtx {
    semantics: Vec<(CommandNodeId, Role, String, AxStates)>,
    actions: Vec<(String, CommandNodeId)>,
    agent_actions: Vec<(String, String, RiskTier, CommandNodeId)>,
    overlays: Vec<(CommandNodeId, OverlaySpec)>,
    rich_texts: Vec<PendingRichText>,
}

fn apply_rich_texts(
    engine: &mut FrameEngine,
    executor: &UiCommandExecutor,
    rich_texts: &[PendingRichText],
) {
    for entry in rich_texts {
        if let Some(node) = executor.resolve(entry.id) {
            engine.set_leaf_rich_text(
                node,
                entry.content.clone(),
                entry.font_size,
                entry.weight,
                entry.line_height,
                entry.spans.clone(),
            );
        }
    }
}

impl EmitCtx {
    fn push_element(&mut self, id: CommandNodeId, element: &Element) {
        if element.role.is_interactive() || !element.name.is_empty() {
            self.semantics
                .push((id, element.role, element.name.clone(), element.states));
        }
        if let Some(spec) = element.overlay {
            self.overlays.push((id, spec));
        }
    }

    fn finalize(self, executor: &UiCommandExecutor) -> Result<FinalizedCtx, FormaError> {
        let mut semantics = Vec::with_capacity(self.semantics.len());
        for (id, role, name, states) in self.semantics {
            let node = executor
                .resolve(id)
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
        let mut actions = Vec::with_capacity(self.actions.len());
        for (name, id) in self.actions {
            let node = executor
                .resolve(id)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("unresolved action CommandNodeId {}", id.0),
                })?;
            actions.push(ActionRef { name, node });
        }
        let mut agent_actions = Vec::with_capacity(self.agent_actions.len());
        for (name, description, risk, id) in self.agent_actions {
            let node = executor
                .resolve(id)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("unresolved agent action CommandNodeId {}", id.0),
                })?;
            agent_actions.push(AgentActionRef {
                name,
                description,
                risk,
                node,
            });
        }
        let mut overlays = Vec::with_capacity(self.overlays.len());
        for (id, spec) in self.overlays {
            let node = executor
                .resolve(id)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("unresolved overlay CommandNodeId {}", id.0),
                })?;
            overlays.push((node, spec));
        }
        Ok(FinalizedCtx {
            semantics,
            actions,
            agent_actions,
            overlays,
        })
    }
}

struct MountDraft<'a> {
    commands: Vec<UiCommand>,
    material_tier: forma_design::primitives::MaterialTier,
    style: Option<&'a dyn StylePackage>,
    resolved_tokens: ResolvedTokenSet,
    next_alloc_guard: BTreeSet<CommandNodeId>,
}

impl<'a> MountDraft<'a> {
    fn new(engine: &FrameEngine, style: Option<&'a dyn StylePackage>) -> Self {
        let env = engine.adaptive_environment();
        let resolved_tokens = style
            .map(|s| s.resolve_tokens(&env))
            .or_else(|| engine.resolved_tokens())
            .unwrap_or_else(|| tokens_to_resolved(&tokens()));
        Self {
            commands: Vec::new(),
            material_tier: forma_design::material_tier(&env),
            style,
            resolved_tokens,
            next_alloc_guard: BTreeSet::new(),
        }
    }

    fn alloc_fresh(&mut self, executor: &mut UiCommandExecutor) -> CommandNodeId {
        let mut id = executor.alloc_id();
        while !self.next_alloc_guard.insert(id) {
            id = executor.alloc_id();
        }
        id
    }

    fn emit_mount_view(
        &mut self,
        executor: &mut UiCommandExecutor,
        parent: Option<CommandNodeId>,
        view: &View,
        backdrop: FillBinding,
        ctx: &mut EmitCtx,
    ) -> Result<CommandNodeId, FormaError> {
        self.emit_mount_view_with_shrink(executor, parent, view, backdrop, None, ctx)
    }

    fn emit_mount_view_with_shrink(
        &mut self,
        executor: &mut UiCommandExecutor,
        parent: Option<CommandNodeId>,
        view: &View,
        backdrop: FillBinding,
        override_shrink: Option<f32>,
        ctx: &mut EmitCtx,
    ) -> Result<CommandNodeId, FormaError> {
        match view {
            View::Text(text) => {
                let id = self.alloc_fresh(executor);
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
                self.emit_text_update(id, text, backdrop, override_shrink, ctx);
                Ok(id)
            }
            View::Element(element) => self.emit_mount_element(
                executor,
                parent,
                NodeKind::View,
                element,
                backdrop,
                false,
                override_shrink,
                ctx,
            ),
            View::Input(input) => self.emit_mount_element(
                executor,
                parent,
                NodeKind::Input,
                &input.to_element(),
                backdrop,
                false,
                override_shrink,
                ctx,
            ),
            View::Checkbox(checkbox) => self.emit_mount_element(
                executor,
                parent,
                NodeKind::Checkbox,
                &checkbox.to_element(),
                backdrop,
                false,
                override_shrink,
                ctx,
            ),
            View::Radio(radio) => self.emit_mount_element(
                executor,
                parent,
                NodeKind::Radio,
                &radio.to_element(),
                backdrop,
                false,
                override_shrink,
                ctx,
            ),
            View::ScrollView(scroll) => self.emit_mount_element(
                executor,
                parent,
                NodeKind::View,
                &scroll.to_element(),
                backdrop,
                true,
                override_shrink,
                ctx,
            ),
            View::Button(button) => {
                let id = self.emit_mount_element(
                    executor,
                    parent,
                    NodeKind::Button,
                    &button.to_element(),
                    backdrop,
                    false,
                    override_shrink,
                    ctx,
                )?;
                if let Some(name) = &button.action {
                    ctx.actions.push((name.clone(), id));
                }
                if let Some(tool) = &button.agent {
                    ctx.agent_actions.push((
                        tool.name.clone(),
                        tool.description.clone(),
                        tool.risk,
                        id,
                    ));
                }
                Ok(id)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_mount_element(
        &mut self,
        executor: &mut UiCommandExecutor,
        parent: Option<CommandNodeId>,
        kind: NodeKind,
        element: &Element,
        backdrop: FillBinding,
        pin_children: bool,
        override_shrink: Option<f32>,
        ctx: &mut EmitCtx,
    ) -> Result<CommandNodeId, FormaError> {
        let id = self.alloc_fresh(executor);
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
        let next_backdrop = self.emit_element_patch(id, element, backdrop, override_shrink);
        ctx.push_element(id, element);
        if let Some(name) = &element.action {
            ctx.actions.push((name.clone(), id));
        }
        let child_shrink = pin_children.then_some(0.0);
        for child in &element.children {
            self.emit_mount_view_with_shrink(
                executor,
                Some(id),
                child,
                next_backdrop,
                child_shrink,
                ctx,
            )?;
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
        let (size, weight, line_height) = text.kind.style();
        let color = if let Some(role) = text.color_role {
            Some(ColorSpec::Role {
                role,
                fallback: text.color,
            })
        } else {
            text.color.map(
                |rgba| match ink_role_of_literal(&tokens(), rgba, backdrop) {
                    Some(role) => ColorSpec::Role {
                        role,
                        fallback: Some(rgba),
                    },
                    None => ColorSpec::Literal(rgba),
                },
            )
        };
        self.commands.push(UiCommand::UpdateProps {
            id,
            patch: NodePropPatch {
                font_size: Some(size),
                font_weight: Some(weight),
                line_height: Some(Some(line_height)),
                color: Some(color),
                flex_shrink: override_shrink,
                ..NodePropPatch::default()
            },
        });
        self.commands.push(UiCommand::SetText {
            id,
            text: text.content.clone(),
            multiline: false,
        });
        if !text.spans.is_empty() {
            let leaf_spans = text
                .spans
                .iter()
                .map(|s| {
                    forma_layout::LeafSpan::styled(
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
            ctx.rich_texts.push(PendingRichText {
                id,
                content: text.content.clone(),
                font_size: size,
                weight,
                line_height: Some(line_height),
                spans: leaf_spans,
            });
        }
        ctx.semantics
            .push((id, Role::Text, text.content.clone(), AxStates::default()));
    }

    fn emit_element_patch(
        &mut self,
        id: CommandNodeId,
        element: &Element,
        parent_backdrop: FillBinding,
        override_shrink: Option<f32>,
    ) -> FillBinding {
        let (surface, surface_material) = if let Some(role) = element.surface {
            let pack_ref: &dyn forma_kernel::DesignLanguagePack = match self.style {
                Some(s) => s,
                None => &DefaultPack,
            };
            let material = forma_design::resolve_material(pack_ref, role, self.material_tier);
            (Some(Some(role)), Some(Some(material)))
        } else {
            (Some(None), Some(None))
        };
        let (mut background, next_backdrop) = if let Some(role) = element.fill_role {
            (
                Some(Some(ColorSpec::Role {
                    role,
                    fallback: element.fill,
                })),
                FillBinding::Role(role),
            )
        } else {
            match element.fill {
                Some(fill) => match fill_role_of_literal(&tokens(), fill) {
                    Some(role) => (
                        Some(Some(ColorSpec::Role {
                            role,
                            fallback: Some(fill),
                        })),
                        FillBinding::Role(role),
                    ),
                    None => (Some(Some(ColorSpec::Literal(fill))), FillBinding::Custom),
                },
                None => (Some(None), parent_backdrop),
            }
        };
        let mut custom_paint = if let Some(ref custom) = element.custom_paint {
            Some(Some(custom.clone()))
        } else {
            Some(None)
        };
        let mut corner_radii = Some(element.corner_radii);
        let mut border = Some(element.border);
        let mut border_role = Some(if let Some(role) = element.border_role {
            Some(role)
        } else if let Some(stroke) = element.border
            && stroke.color == tokens().colors.border
        {
            Some(ColorRole::Border)
        } else {
            None
        });
        let mut shadow = Some(element.shadow);
        if let (Some(style), Some(kind)) = (self.style, element.control_kind) {
            let (dw, dh) = style.delegate().suggested_size(kind);
            let local = Rect {
                x: 0.0,
                y: 0.0,
                width: element.width.unwrap_or(dw),
                height: element.height.unwrap_or(dh),
            };
            let items = style.delegate().paint_control(
                kind,
                element.control_state,
                &self.resolved_tokens,
                local,
            );
            // Buttons size intrinsically from their label after layout, so baking
            // suggested_size into custom_paint causes the pill to mismatch node_rect.
            if matches!(kind, ControlKind::Button(_))
                && let Some(box_style) = extract_box_style(&items, local)
            {
                background = Some(Some(ColorSpec::Literal(box_style.fill)));
                corner_radii = Some(Some(box_style.radii));
                border = Some(box_style.border);
                border_role = Some(None);
                shadow = Some(box_style.shadow);
                custom_paint = Some(None);
            } else {
                custom_paint = Some(Some(items));
                corner_radii = Some(Some([style.delegate().corner_radius(kind); 4]));
            }
        }
        let intent = if element.intent == ActionIntent::Primary {
            Some(None)
        } else {
            Some(Some(element.intent))
        };
        let patch = NodePropPatch {
            ensure_flex: Some(true),
            direction: Some(match element.direction {
                Direction::Row => LayoutDirection::Row,
                Direction::Column => LayoutDirection::Column,
            }),
            align: Some(match element.align {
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
            gap: Some(element.gap),
            padding: Some(element.padding),
            padding_insets: element.padding_insets.map(|insets| insets.to_array()),
            width: Some(element.width),
            height: Some(element.height),
            min_width: Some(element.min_width),
            max_width: Some(element.max_width),
            max_height: Some(element.max_height),
            overflow_hidden: Some(element.overflow_hidden),
            flex_grow: Some(element.flex_grow.unwrap_or(0.0)),
            flex_shrink: override_shrink.or(element.flex_shrink),
            flex_wrap: Some(element.flex_wrap.unwrap_or(false)),
            scroll_offset: element.scroll_offset,
            background,
            surface,
            surface_material,
            corner_radii,
            border,
            border_role,
            shadow,
            custom_paint,
            intent,
            ..NodePropPatch::default()
        };
        self.commands.push(UiCommand::UpdateProps { id, patch });
        next_backdrop
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_diff_view(
        &mut self,
        engine: &FrameEngine,
        executor: &mut UiCommandExecutor,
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
        executor: &mut UiCommandExecutor,
        old: &View,
        new: &View,
        id: CommandNodeId,
        backdrop: FillBinding,
        override_shrink: Option<f32>,
        ctx: &mut EmitCtx,
    ) -> Result<(), FormaError> {
        match (old, new) {
            (View::Text(_), View::Text(new_text)) => {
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
                false,
                override_shrink,
                ctx,
            ),
            (View::ScrollView(old_sc), View::ScrollView(new_sc)) => self.emit_diff_element(
                engine,
                executor,
                &old_sc.to_element(),
                &new_sc.to_element(),
                id,
                backdrop,
                true,
                override_shrink,
                ctx,
            ),
            (View::Button(old_btn), View::Button(new_btn)) => {
                self.emit_diff_element(
                    engine,
                    executor,
                    &old_btn.to_element(),
                    &new_btn.to_element(),
                    id,
                    backdrop,
                    false,
                    override_shrink,
                    ctx,
                )?;
                if let Some(name) = &new_btn.action {
                    ctx.actions.push((name.clone(), id));
                }
                if let Some(tool) = &new_btn.agent {
                    ctx.agent_actions.push((
                        tool.name.clone(),
                        tool.description.clone(),
                        tool.risk,
                        id,
                    ));
                }
                Ok(())
            }
            (View::Input(old_in), View::Input(new_in)) => self.emit_diff_element(
                engine,
                executor,
                &old_in.to_element(),
                &new_in.to_element(),
                id,
                backdrop,
                false,
                override_shrink,
                ctx,
            ),
            (View::Checkbox(old_cb), View::Checkbox(new_cb)) => self.emit_diff_element(
                engine,
                executor,
                &old_cb.to_element(),
                &new_cb.to_element(),
                id,
                backdrop,
                false,
                override_shrink,
                ctx,
            ),
            (View::Radio(old_rd), View::Radio(new_rd)) => self.emit_diff_element(
                engine,
                executor,
                &old_rd.to_element(),
                &new_rd.to_element(),
                id,
                backdrop,
                false,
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
        executor: &mut UiCommandExecutor,
        old_element: &Element,
        new_element: &Element,
        id: CommandNodeId,
        backdrop: FillBinding,
        pin_children: bool,
        override_shrink: Option<f32>,
        ctx: &mut EmitCtx,
    ) -> Result<(), FormaError> {
        let next_backdrop = self.emit_element_patch(id, new_element, backdrop, override_shrink);
        ctx.push_element(id, new_element);
        if let Some(name) = &new_element.action {
            ctx.actions.push((name.clone(), id));
        }
        let child_shrink = pin_children.then_some(0.0);

        let node = executor
            .resolve(id)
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
        }
        for &stale_id in &old_child_ids[prefix..] {
            self.commands
                .push(UiCommand::RemoveSubtree { id: stale_id });
        }
        for child in &new_element.children[prefix..] {
            self.emit_mount_view_with_shrink(
                executor,
                Some(id),
                child,
                next_backdrop,
                child_shrink,
                ctx,
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_diff_element_keyed(
        &mut self,
        engine: &FrameEngine,
        executor: &mut UiCommandExecutor,
        old: &Element,
        new: &Element,
        parent_id: CommandNodeId,
        old_child_ids: &[CommandNodeId],
        next_backdrop: FillBinding,
        child_shrink: Option<f32>,
        ctx: &mut EmitCtx,
    ) -> Result<(), FormaError> {
        let mut by_key: BTreeMap<String, (CommandNodeId, usize)> = BTreeMap::new();
        for (index, (view, &child_id)) in old.children.iter().zip(old_child_ids.iter()).enumerate()
        {
            if let Some(key) = view.key() {
                by_key.insert(key.to_owned(), (child_id, index));
            }
        }
        let mut desired: Vec<CommandNodeId> = Vec::with_capacity(new.children.len());
        let mut order: Vec<CommandNodeId> = old_child_ids.to_vec();
        for view in &new.children {
            let key = view.key().unwrap_or_default();
            match by_key.remove(key) {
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
                    } else {
                        self.commands
                            .push(UiCommand::RemoveSubtree { id: child_id });
                        order.retain(|&x| x != child_id);
                        let new_child = self.emit_mount_view_with_shrink(
                            executor,
                            Some(parent_id),
                            view,
                            next_backdrop,
                            child_shrink,
                            ctx,
                        )?;
                        order.push(new_child);
                        desired.push(new_child);
                    }
                }
                None => {
                    let child_id = self.emit_mount_view_with_shrink(
                        executor,
                        Some(parent_id),
                        view,
                        next_backdrop,
                        child_shrink,
                        ctx,
                    )?;
                    order.push(child_id);
                    desired.push(child_id);
                }
            }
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
            self.commands.push(UiCommand::InsertChild {
                parent: parent_id,
                child: want,
                index: Some(index),
            });
            if let Some(pos) = order.iter().position(|&c| c == want) {
                order.remove(pos);
            }
            order.insert(index, want);
        }
        Ok(())
    }
}

struct BoxStyle {
    fill: [u8; 4],
    radii: [f32; 4],
    border: Option<Stroke>,
    shadow: Option<BoxShadowSpec>,
}

/// Extract box-level fill/radii/border/shadow when a delegate emits only rects matching `local`.
fn extract_box_style(items: &[SceneItem], local: Rect) -> Option<BoxStyle> {
    let mut fill = None;
    let mut radii = None;
    let mut border = None;
    let mut shadow = None;
    for item in items {
        match item {
            SceneItem::BoxShadow {
                rect,
                radii: sr,
                color,
                blur,
                spread,
                offset,
                clip: None,
            } if *rect == local => {
                shadow = Some(BoxShadowSpec {
                    color: *color,
                    blur: *blur,
                    spread: *spread,
                    offset: *offset,
                });
                if radii.is_none() {
                    radii = Some(*sr);
                }
            }
            SceneItem::RoundedRect {
                rect,
                radii: rr,
                fill: Paint::Solid(rgba),
                border: rb,
                clip: None,
            } if *rect == local && fill.is_none() => {
                fill = Some(*rgba);
                radii = Some(*rr);
                border = *rb;
            }
            _ => return None,
        }
    }
    Some(BoxStyle {
        fill: fill?,
        radii: radii.unwrap_or([0.0; 4]),
        border,
        shadow,
    })
}

/// 键控路径判定:两侧子项全部带 key 且各自列表内 key 唯一。
fn can_key(old_len: usize, old: &Element, new: &Element) -> bool {
    if old.children.is_empty() || new.children.is_empty() || old_len != old.children.len() {
        return false;
    }
    if !old.children.iter().all(|view| view.key().is_some())
        || !new.children.iter().all(|view| view.key().is_some())
    {
        return false;
    }
    let unique = |views: &[View]| {
        let mut keys = BTreeSet::new();
        views.iter().all(|view| {
            view.key()
                .map(|k| keys.insert(k.to_owned()))
                .unwrap_or(false)
        })
    };
    unique(&old.children) && unique(&new.children)
}

/// 同形判定:文本对文本、容器对容器、按钮对按钮才可复用节点。
fn same_kind(old: &View, new: &View) -> bool {
    matches!(
        (old, new),
        (View::Text(_), View::Text(_))
            | (View::Element(_), View::Element(_))
            | (View::Button(_), View::Button(_))
            | (View::Input(_), View::Input(_))
            | (View::Checkbox(_), View::Checkbox(_))
            | (View::Radio(_), View::Radio(_))
            | (View::ScrollView(_), View::ScrollView(_))
    )
}

/// 字面色推断所用的令牌表(默认包,与挂载时注入引擎的基线一致)。
fn tokens() -> Tokens {
    static TOKENS: OnceLock<Tokens> = OnceLock::new();
    *TOKENS.get_or_init(|| DefaultPack.tokens())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::view::{AgentActionTool, Button, Input, ScrollView, Text};
    use forma_design::primitives::MaterialTier;
    use forma_kernel::{ColorRole, InputSource, ReactiveGraph};
    use forma_layout::{
        AlignItems, Dimension, FlexDirection, JustifyContent, LengthPercentage, Overflow, Point,
        Size,
    };
    use forma_runtime::EngineInput;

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
        assert!(engine.leaf_texts().contains_key(&children[0]));
        assert!(engine.leaf_texts().contains_key(&children[1]));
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
        // Scrim 填充 alpha 是固定遮罩值,不随环境滑块。
        assert!((engine.surface_fill_alpha(mounted.root) - forma_kernel::SCRIM_ALPHA).abs() < 1e-4);

        // 无 surface 声明的容器保持无绑定(回归)。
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
        let style = engine.styles().get(&mounted.root).unwrap();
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
        let mounted = mount(&mut engine, Some(root), &View::Button(Button::new("运行"))).unwrap();
        assert!(engine.resolved_tokens().is_some(), "挂载应注入基线令牌集");
        assert_eq!(engine.color_role(mounted.root), Some(ColorRole::Accent));
        let label = engine.tree().children(mounted.root).unwrap()[0];
        assert_eq!(engine.color_role(label), Some(ColorRole::OnAccent));
    }

    #[test]
    fn token_change_recolors_dsl_button_without_restyle() {
        let mut engine = engine();
        let root = engine.create_node();
        let mounted = mount(&mut engine, Some(root), &View::Button(Button::new("运行"))).unwrap();
        let before = engine.node_color(mounted.root).unwrap();
        engine.set_resolved_tokens(forma_design::resolve_tokens(
            &DefaultPack,
            MaterialTier::HighContrast,
        ));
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
        let view = View::Element(Element::row(4.0).fill(Button::ACCENT));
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
        let view = View::Element(
            Element::column(4.0)
                .fill(Button::ACCENT)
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
        assert_eq!(leaf.content, "说明");
        assert_eq!(leaf.font_size, 12.0);
        assert_eq!(leaf.weight, 400);
        assert_eq!(
            leaf.line_height_px,
            Some(crate::TextKind::Caption.style().2)
        );
    }

    #[test]
    fn mount_button_maps_to_button_role_with_label() {
        let mut engine = engine();
        let root = engine.create_node();
        let view = View::Button(Button::new("运行"));
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        assert_eq!(mounted.semantics[0].role, Role::Button);
        assert_eq!(mounted.semantics[0].name, "运行");
        assert_eq!(mounted.semantics[0].node, mounted.root);
        // 按钮子文本也被登记(先父后子)。
        assert_eq!(mounted.semantics.len(), 2);
        assert_eq!(mounted.semantics[1].role, Role::Text);
    }

    #[test]
    fn semantic_sync_rejects_an_unnamed_button_after_mount() {
        let mut engine = engine();
        let mounted = mount(&mut engine, None, &Button::new("").into()).unwrap();
        assert_eq!(
            sync_semantics(&mut engine, &mounted.semantics),
            Err(FormaError::MissingAccessibleName { node: mounted.root })
        );
    }

    #[test]
    fn semantic_sync_rejects_a_tab_name_cleared_by_update() {
        let mut engine = engine();
        let tab = |name| View::Element(Element::new(Role::Tab, name));
        let mut mounted = mount(&mut engine, None, &tab("预览")).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        update(&mut engine, &mut mounted, &tab("")).unwrap();
        assert_eq!(
            sync_semantics(&mut engine, &mounted.semantics),
            Err(FormaError::MissingAccessibleName { node: mounted.root })
        );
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
        let view = View::Button(Button::new("删除").destructive());
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        assert_eq!(
            engine.action_intent(mounted.root),
            Some(ActionIntent::Destructive)
        );
        // 子文本是独立叶子:意图不沿子树扩散。
        assert_eq!(engine.action_intent_entries().len(), 1);
    }

    #[test]
    fn update_syncs_intent_when_button_flips() {
        let mut engine = engine();
        let root = engine.create_node();
        let mut mounted =
            mount(&mut engine, Some(root), &View::Button(Button::new("运行"))).unwrap();
        let node = mounted.root;
        assert!(engine.action_intent(node).is_none());

        update(
            &mut engine,
            &mut mounted,
            &View::Button(Button::new("运行").destructive()),
        )
        .unwrap();
        assert_eq!(engine.action_intent(node), Some(ActionIntent::Destructive));

        // 复位为普通按钮:意图表必须同步移除,否则残留的拦截会误伤。
        update(
            &mut engine,
            &mut mounted,
            &View::Button(Button::new("运行")),
        )
        .unwrap();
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
        let style = engine.styles().get(&mounted.root).unwrap();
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
        // 首帧布局(命中测试依赖上一帧布局)。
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
        let view = View::ScrollView(
            ScrollView::new(props, 100.0)
                .push(Text::new("一"))
                .push(Text::new("二")),
        );
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        let style = engine.styles().get(&mounted.root).unwrap();
        assert_eq!(style.overflow.y, Overflow::Hidden, "容器裁剪溢出");
        assert_eq!(style.size.height, Dimension::length(100.0));
        let children = engine.tree().children(mounted.root).unwrap();
        assert_eq!(children.len(), 2);
        for child in children {
            let child_style = engine.styles().get(&child).unwrap();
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
        let view = View::ScrollView(
            ScrollView::new(props, 100.0)
                .push(Element::column(0.0).height(80.0))
                .push(Element::column(0.0).height(80.0)),
        );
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
            &View::ScrollView(ScrollView::new(props.clone(), 100.0).push(Text::new("一"))),
        )
        .unwrap();
        update(
            &mut engine,
            &mut mounted,
            &View::ScrollView(
                ScrollView::new(props.with_name("更新后列表"), 100.0).push(Text::new("一")),
            ),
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
        let view = View::Button(Button::new("加一").agent_action(tool));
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
            &View::Button(
                Button::new("旧").agent_action(AgentActionTool::new("old", RiskTier::ReadOnly)),
            ),
        )
        .unwrap();
        update(
            &mut engine,
            &mut mounted,
            &View::Button(
                Button::new("新").agent_action(AgentActionTool::new("new", RiskTier::Destructive)),
            ),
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

    /// 对拍 M11(§2.4):挂载后对齐落到布局样式——输入框与按钮交叉轴居中,
    /// 只有按钮主轴居中;值文本不再被拉伸填满输入框。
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
        let input = engine.styles().get(&nodes[0]).unwrap();
        assert_eq!(input.align_items, Some(AlignItems::Center));
        assert_eq!(input.justify_content, None);
        let button = engine.styles().get(&nodes[1]).unwrap();
        assert_eq!(button.align_items, Some(AlignItems::Center));
        assert_eq!(button.justify_content, Some(JustifyContent::Center));
    }

    // AX-M19:语义接线面收口选择联动——单选列表只留文档序第一项。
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

    // AX-M19:多选容器声明后,子项选中位全部保留并按文档序回传。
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
            let v1 = View::Button(Button::new(format!("Run {i}")).action("run"));
            let mut mounted = mount(&mut engine, None, &v1).unwrap();
            sync_semantics(&mut engine, &mounted.semantics).unwrap();
            engine.tick(&graph, mounted.root).unwrap();
            let v2 = View::Button(Button::new(format!("Stop {i}")).action("run"));
            update(&mut engine, &mut mounted, &v2).unwrap();
            sync_semantics(&mut engine, &mounted.semantics).unwrap();
            engine.tick(&graph, mounted.root).unwrap();
            unmount(&mut engine, mounted).unwrap();
        }
        assert_eq!(engine.table_counts(), baseline);
    }

    #[test]
    fn button_with_style_matches_layout_rect_for_all_label_lengths() {
        let mut engine = engine();
        let graph = ReactiveGraph::new();
        let view: View = Element::row(16.0)
            .padding(12.0)
            .push(Button::new("Save").action("save"))
            .push(Button::new("Delete").destructive().action("delete"))
            .push(Button::new("Very Long Action Label").action("long"))
            .into();
        let mounted = mount_with_style(&mut engine, None, &view, &DefaultPack).unwrap();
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
}
