//! 一次性挂载与增量更新:视图树 → `NodeArena` + 样式表 + 叶子文本 + 底色表。
//!
//! 语义登记表与行动表交给宿主(HOST 层做 `AccessibilityTree::register` /
//! 事件绑定),前端不直接依赖 L6(与 `forma-runtime-ts` 同一分层)。

use std::collections::BTreeMap;
use std::sync::OnceLock;

use forma_design::dlp::{DefaultPack, DesignLanguagePack, Tokens};
use forma_design::{FillBinding, fill_role_of_literal, ink_role_of_literal, tokens_to_resolved};
use forma_engine::FrameEngine;
use forma_kernel::{
    ActionIntent, AxStates, EventPhase, EventType, FormaError, InsertPos, ListenerId, NodeId,
    RiskTier, Role,
};
use forma_layout::{
    AlignItems, Dimension, Display, FlexDirection, JustifyContent, LengthPercentage, Overflow,
    Point, Rect, Size, Style,
};

use crate::view::{Align, Direction, Element, Justify, Text, View};

/// 语义登记项(节点 + 角色 + 名字;宿主据此落 AX 树)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Semantic {
    /// 节点。
    pub node: NodeId,
    /// 无障碍角色。
    pub role: Role,
    /// 无障碍名(空串表示无名字,交互节点由宿主补 P2 校验)。
    pub name: String,
    /// 无障碍状态位掩码(选中/禁用等;M8 表单元数据)。
    pub states: AxStates,
}

/// 把 `mount`/`update` 收集的语义登记进无障碍树并收口选择联动(宿主侧接线面,
/// core-engine §4.1 P7 之前;AX-M19 详设 §2.5)。
///
/// 列表容器声明了 `MULTISELECTABLE` 时子项选中位累加,否则每个列表只保留
/// 文档序第一个带选中位的子项——声明面与工具面(`patch_nodes`)共用引擎的
/// 同一条不变量,不在列表内的节点保持原始状态位语义。
pub fn sync_semantics(engine: &mut FrameEngine, semantics: &[Semantic]) -> Result<(), FormaError> {
    for semantic in semantics {
        engine
            .ax
            .register(semantic.node, semantic.role, &semantic.name)?;
        if !semantic.states.is_empty() {
            engine.ax.update_states(semantic.node, semantic.states)?;
        }
    }
    engine.normalize_selections()?;
    Ok(())
}

/// 行动绑定(名字 → 节点;宿主用 [`bind`] 挂点击闭包)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActionRef {
    /// 行动名(与 `Button::action` 对应)。
    pub name: String,
    /// 触发节点(按钮容器;点击经冒泡到达)。
    pub node: NodeId,
}

/// UI-as-API 行动声明(ai-native §2.3 族 2 `invoke_agent_action` 的注册项)。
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

/// 挂载结果(保留视图快照供增量更新比对)。
#[derive(Clone, Debug)]
pub struct Mounted {
    /// 挂载出的子树根。
    pub root: NodeId,
    /// 语义登记表(先父后子,深度优先)。
    pub semantics: Vec<Semantic>,
    /// 行动表(先父后子)。
    pub actions: Vec<ActionRef>,
    /// UI-as-API 行动表(仅带 `agent_action` 声明的按钮;先父后子)。
    pub agent_actions: Vec<AgentActionRef>,
    view: View,
}

/// 把视图树挂到 `parent` 之下(`None` 表示独立根);返回子树根与语义/行动表。
pub fn mount(
    engine: &mut FrameEngine,
    parent: Option<NodeId>,
    view: &View,
) -> Result<Mounted, FormaError> {
    // 样式表由本层直写:显式标记布局失效(R-M3)。
    engine.invalidate_layout();
    // 组合根注入基线(E-M8 §2.4):引擎尚无令牌集时按默认包注入,字面色才绑得到令牌角色。
    if engine.resolved_tokens().is_none() {
        engine.set_resolved_tokens(tokens_to_resolved(&tokens()));
    }
    let mut semantics = Vec::new();
    let mut actions = Vec::new();
    let mut agent_actions = Vec::new();
    let root = mount_view(
        engine,
        parent,
        view,
        &mut semantics,
        &mut actions,
        &mut agent_actions,
    )?;
    Ok(Mounted {
        root,
        semantics,
        actions,
        agent_actions,
        view: view.clone(),
    })
}

/// 增量更新:把已挂载子树就地改写为新视图(节点复用,`Mounted` 持有的快照
/// 被替换)。形状变化只需调用一次;语义/行动表随更新重建。
pub fn update(
    engine: &mut FrameEngine,
    mounted: &mut Mounted,
    view: &View,
) -> Result<(), FormaError> {
    // 样式表由本层直写:显式标记布局失效(R-M3)。
    engine.invalidate_layout();
    let mut semantics = Vec::new();
    let mut actions = Vec::new();
    let mut agent_actions = Vec::new();
    diff_view(
        engine,
        &mounted.view,
        view,
        mounted.root,
        &mut semantics,
        &mut actions,
        &mut agent_actions,
    )?;
    mounted.semantics = semantics;
    mounted.actions = actions;
    mounted.agent_actions = agent_actions;
    mounted.view = view.clone();
    Ok(())
}

/// 把行动名绑到点击(在容器冒泡相位执行;点击先命中子文本再冒泡)。
///
/// 宿主应在挂载/更新后为每个 [`ActionRef`] 调用一次;重复绑定同一行动以
/// 后调用为准(旧监听器需宿主自行 [`forma_engine::FrameEngine`] 的
/// `bus.remove_listener` 清理,或每次更新后重建绑定)。
pub fn bind<F>(
    engine: &mut FrameEngine,
    action: &ActionRef,
    callback: F,
) -> Result<ListenerId, FormaError>
where
    F: Fn() + 'static,
{
    engine.bus.add_listener(
        action.node,
        EventType::Click,
        EventPhase::Bubble,
        move |_event| callback(),
    )
}

fn mount_view(
    engine: &mut FrameEngine,
    parent: Option<NodeId>,
    view: &View,
    semantics: &mut Vec<Semantic>,
    actions: &mut Vec<ActionRef>,
    agent_actions: &mut Vec<AgentActionRef>,
) -> Result<NodeId, FormaError> {
    match view {
        View::Text(text) => mount_text(engine, parent, text, semantics),
        View::Element(element) => {
            mount_element(engine, parent, element, semantics, actions, agent_actions)
        }
        View::Input(input) => mount_element(
            engine,
            parent,
            &input.to_element(),
            semantics,
            actions,
            agent_actions,
        ),
        View::Checkbox(checkbox) => mount_element(
            engine,
            parent,
            &checkbox.to_element(),
            semantics,
            actions,
            agent_actions,
        ),
        View::Radio(radio) => mount_element(
            engine,
            parent,
            &radio.to_element(),
            semantics,
            actions,
            agent_actions,
        ),
        View::ScrollView(scroll) => {
            let node = mount_element(
                engine,
                parent,
                &scroll.to_element(),
                semantics,
                actions,
                agent_actions,
            )?;
            pin_children_against_shrink(engine, node);
            Ok(node)
        }
        View::Button(button) => {
            let node = mount_element(
                engine,
                parent,
                &button.to_element(),
                semantics,
                actions,
                agent_actions,
            )?;
            if let Some(name) = &button.action {
                actions.push(ActionRef {
                    name: name.clone(),
                    node,
                });
            }
            if let Some(tool) = &button.agent {
                agent_actions.push(AgentActionRef {
                    name: tool.name.clone(),
                    description: tool.description.clone(),
                    risk: tool.risk,
                    node,
                });
            }
            Ok(node)
        }
    }
}

fn link(engine: &mut FrameEngine, parent: Option<NodeId>, node: NodeId) -> Result<(), FormaError> {
    if let Some(parent) = parent {
        engine.tree.insert_child(parent, node, InsertPos::Append)?;
    }
    Ok(())
}

fn update_text(engine: &mut FrameEngine, node: NodeId, text: &Text, semantics: &mut Vec<Semantic>) {
    let (size, weight, line_height) = text.kind.style();
    engine.set_leaf_text(node, text.content.clone(), size, weight, Some(line_height));
    if let Some(color) = text.color {
        engine.colors.insert(node, color);
        // 墨色绑定要结合父节点的底色:强调底上的白是 OnAccent,普通底上的白不算令牌色(E-M8 §2.2)。
        let on_fill = backdrop_binding(engine, node);
        engine.bind_color_role(node, ink_role_of_literal(&tokens(), color, on_fill));
    } else {
        engine.colors.remove(&node);
        engine.bind_color_role(node, None);
    }
    semantics.push(Semantic {
        node,
        role: Role::Text,
        name: text.content.clone(),
        states: AxStates::default(),
    });
}

fn mount_text(
    engine: &mut FrameEngine,
    parent: Option<NodeId>,
    text: &Text,
    semantics: &mut Vec<Semantic>,
) -> Result<NodeId, FormaError> {
    let node = engine.tree.create_node();
    link(engine, parent, node)?;
    update_text(engine, node, text, semantics);
    Ok(node)
}

fn mount_element(
    engine: &mut FrameEngine,
    parent: Option<NodeId>,
    element: &Element,
    semantics: &mut Vec<Semantic>,
    actions: &mut Vec<ActionRef>,
    agent_actions: &mut Vec<AgentActionRef>,
) -> Result<NodeId, FormaError> {
    let node = engine.tree.create_node();
    link(engine, parent, node)?;
    apply_element_style(engine, node, element);
    if !element.name.is_empty() {
        semantics.push(Semantic {
            node,
            role: element.role,
            name: element.name.clone(),
            states: element.states,
        });
    }
    for child in &element.children {
        mount_view(engine, Some(node), child, semantics, actions, agent_actions)?;
    }
    Ok(node)
}

/// 滚动内容反压缩:直属子项 `flex-shrink: 0`(契约 §3 宿主适配规则,ADR-007)。
fn pin_children_against_shrink(engine: &mut FrameEngine, node: NodeId) {
    let Ok(children) = engine.tree.children(node) else {
        return;
    };
    for child in children {
        let mut style = engine.styles.get(&child).cloned().unwrap_or_default();
        style.flex_shrink = 0.0;
        engine.styles.insert(child, style);
    }
}

/// 字面色推断所用的令牌表(默认包,与挂载时注入引擎的基线一致)。
fn tokens() -> Tokens {
    static TOKENS: OnceLock<Tokens> = OnceLock::new();
    *TOKENS.get_or_init(|| DefaultPack.tokens())
}

/// 文本的有效背景:沿祖先上溯到最近一个有底色的节点(E-M8 §2.4)。
///
/// 透明容器不改变背景,所以只看直接父节点会把「强调容器 → 透明行 → 白字」
/// 误判为无背景;上溯保证墨色随真正衬在它后面的底色解析。
fn backdrop_binding(engine: &FrameEngine, node: NodeId) -> FillBinding {
    let mut cursor = engine.tree.parent(node).ok().flatten();
    while let Some(current) = cursor {
        if let Some(role) = engine.color_role(current) {
            return FillBinding::Role(role);
        }
        if engine.colors.contains_key(&current) {
            return FillBinding::Custom;
        }
        cursor = engine.tree.parent(current).ok().flatten();
    }
    FillBinding::None
}

fn apply_element_style(engine: &mut FrameEngine, node: NodeId, element: &Element) {
    engine.styles.insert(node, element_style(element));
    // E-M9:表面角色 → 材质绑定(角色与材质都收内核/设计层解析结果;
    // 不进布局指纹,环境切换后由组合根重解析)。
    if let Some(role) = element.surface {
        let env = engine.adaptive_environment();
        let material = forma_design::resolve_material(
            &forma_design::dlp::DefaultPack,
            role,
            forma_design::material_tier(&env),
        );
        engine.bind_surface_role(node, Some(kernel_surface_role(role)));
        engine.bind_surface_material(node, Some(material));
    } else {
        engine.bind_surface_role(node, None);
        engine.bind_surface_material(node, None);
    }
    if let Some(fill) = element.fill {
        engine.colors.insert(node, fill);
        engine.bind_color_role(node, fill_role_of_literal(&tokens(), fill));
    } else {
        engine.colors.remove(&node);
        engine.bind_color_role(node, None);
    }
    // EI-07:意图表随样式同步(挂载与键控差量复用同一入口,增量更新不漂移)。
    if element.intent == ActionIntent::Primary {
        engine.action_intents.remove(&node);
    } else {
        engine.action_intents.insert(node, element.intent);
    }
}

fn element_style(element: &Element) -> Style {
    let edge = LengthPercentage::length(element.padding);
    Style {
        display: Display::Flex,
        flex_direction: match element.direction {
            Direction::Row => FlexDirection::Row,
            Direction::Column => FlexDirection::Column,
        },
        // 对拍 M11:拉伸与起点是布局默认值,显式写成 None,避免与 taffy 默认值并存。
        align_items: match element.align {
            Align::Stretch => None,
            Align::Start => Some(AlignItems::Start),
            Align::Center => Some(AlignItems::Center),
            Align::End => Some(AlignItems::End),
        },
        justify_content: match element.justify {
            Justify::Start => None,
            Justify::Center => Some(JustifyContent::Center),
            Justify::End => Some(JustifyContent::End),
        },
        gap: Size {
            width: LengthPercentage::length(element.gap),
            height: LengthPercentage::length(element.gap),
        },
        padding: Rect {
            left: edge,
            right: edge,
            top: edge,
            bottom: edge,
        },
        size: Size {
            width: element
                .width
                .map_or_else(Dimension::auto, Dimension::length),
            height: element
                .height
                .map_or_else(Dimension::auto, Dimension::length),
        },
        overflow: if element.overflow_hidden {
            Point {
                x: Overflow::Hidden,
                y: Overflow::Hidden,
            }
        } else {
            Point::default()
        },
        ..Style::default()
    }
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

fn diff_view(
    engine: &mut FrameEngine,
    old: &View,
    new: &View,
    node: NodeId,
    semantics: &mut Vec<Semantic>,
    actions: &mut Vec<ActionRef>,
    agent_actions: &mut Vec<AgentActionRef>,
) -> Result<(), FormaError> {
    match (old, new) {
        (View::Text(_), View::Text(new_text)) => {
            update_text(engine, node, new_text, semantics);
        }
        (View::Element(old_element), View::Element(new_element)) => {
            diff_element(
                engine,
                old_element,
                new_element,
                node,
                semantics,
                actions,
                agent_actions,
            )?;
        }
        (View::ScrollView(old_scroll), View::ScrollView(new_scroll)) => {
            diff_element(
                engine,
                &old_scroll.to_element(),
                &new_scroll.to_element(),
                node,
                semantics,
                actions,
                agent_actions,
            )?;
            pin_children_against_shrink(engine, node);
        }
        (View::Button(old_button), View::Button(new_button)) => {
            // 按钮的节点形状是「容器 + 标签文本」;按展开后的元素做差量。
            let old_element = old_button.to_element();
            let new_element = new_button.to_element();
            diff_element(
                engine,
                &old_element,
                &new_element,
                node,
                semantics,
                actions,
                agent_actions,
            )?;
            if let Some(name) = &new_button.action {
                actions.push(ActionRef {
                    name: name.clone(),
                    node,
                });
            }
            if let Some(tool) = &new_button.agent {
                agent_actions.push(AgentActionRef {
                    name: tool.name.clone(),
                    description: tool.description.clone(),
                    risk: tool.risk,
                    node,
                });
            }
        }
        (View::Input(old_input), View::Input(new_input)) => {
            let old_element = old_input.to_element();
            let new_element = new_input.to_element();
            diff_element(
                engine,
                &old_element,
                &new_element,
                node,
                semantics,
                actions,
                agent_actions,
            )?;
        }
        (View::Checkbox(old_checkbox), View::Checkbox(new_checkbox)) => {
            let old_element = old_checkbox.to_element();
            let new_element = new_checkbox.to_element();
            diff_element(
                engine,
                &old_element,
                &new_element,
                node,
                semantics,
                actions,
                agent_actions,
            )?;
        }
        (View::Radio(old_radio), View::Radio(new_radio)) => {
            let old_element = old_radio.to_element();
            let new_element = new_radio.to_element();
            diff_element(
                engine,
                &old_element,
                &new_element,
                node,
                semantics,
                actions,
                agent_actions,
            )?;
        }
        // 调用方已用 `same_kind` 过滤,此分支不可达;防御性报错避免静默错配。
        _ => {
            return Err(FormaError::InvalidOperation {
                reason: "diff_view 收到不同形状的视图,应先替换子树".into(),
            });
        }
    }
    Ok(())
}

fn diff_element(
    engine: &mut FrameEngine,
    old_element: &Element,
    new_element: &Element,
    node: NodeId,
    semantics: &mut Vec<Semantic>,
    actions: &mut Vec<ActionRef>,
    agent_actions: &mut Vec<AgentActionRef>,
) -> Result<(), FormaError> {
    apply_element_style(engine, node, new_element);
    if !new_element.name.is_empty() {
        semantics.push(Semantic {
            node,
            role: new_element.role,
            name: new_element.name.clone(),
            states: new_element.states,
        });
    }
    if can_key(engine, node, old_element, new_element)? {
        return diff_element_keyed(
            engine,
            old_element,
            new_element,
            node,
            semantics,
            actions,
            agent_actions,
        );
    }
    let old_children = engine.tree.children(node)?;
    let common = old_children.len().min(new_element.children.len());
    let mut mismatch_at = None;
    for index in 0..common {
        if !same_kind(&old_element.children[index], &new_element.children[index]) {
            mismatch_at = Some(index);
            break;
        }
    }
    let prefix = mismatch_at.unwrap_or(common);
    for (index, &child_node) in old_children.iter().take(prefix).enumerate() {
        diff_view(
            engine,
            &old_element.children[index],
            &new_element.children[index],
            child_node,
            semantics,
            actions,
            agent_actions,
        )?;
    }
    // 形状变化:从分歧点起整体替换(保证后续子节点序号稳定)。
    for &stale in &old_children[prefix..] {
        engine.tree.remove_subtree(stale)?;
    }
    for child in &new_element.children[prefix..] {
        mount_view(engine, Some(node), child, semantics, actions, agent_actions)?;
    }
    Ok(())
}

/// 键控路径判定:两侧子项全部带 key 且各自列表内 key 唯一。
fn can_key(
    engine: &FrameEngine,
    node: NodeId,
    old: &Element,
    new: &Element,
) -> Result<bool, FormaError> {
    if old.children.is_empty() || new.children.is_empty() {
        return Ok(false);
    }
    if !old.children.iter().all(|view| view.key().is_some())
        || !new.children.iter().all(|view| view.key().is_some())
    {
        return Ok(false);
    }
    let unique = |views: &[View]| {
        let mut keys = std::collections::BTreeSet::new();
        views.iter().all(|view| {
            view.key()
                .map(|k| keys.insert(k.to_string()))
                .unwrap_or(false)
        })
    };
    if !unique(&old.children) || !unique(&new.children) {
        return Ok(false);
    }
    // 节点数须与视图数一致(挂载/更新后成立;防御性校验避免错位)。
    Ok(engine.tree.children(node)?.len() == old.children.len())
}

/// 键控差量:按 key 复用/新建/回收,再按新顺序重排(M5)。
fn diff_element_keyed(
    engine: &mut FrameEngine,
    old: &Element,
    new: &Element,
    node: NodeId,
    semantics: &mut Vec<Semantic>,
    actions: &mut Vec<ActionRef>,
    agent_actions: &mut Vec<AgentActionRef>,
) -> Result<(), FormaError> {
    let old_children = engine.tree.children(node)?;
    // key → (节点, 旧视图下标);先建表后遍历,避免借用冲突。
    let mut by_key: BTreeMap<String, (NodeId, usize)> = BTreeMap::new();
    for (index, (view, child)) in old.children.iter().zip(old_children.iter()).enumerate() {
        if let Some(key) = view.key() {
            by_key.insert(key.to_string(), (*child, index));
        }
    }
    let mut desired: Vec<NodeId> = Vec::with_capacity(new.children.len());
    for view in &new.children {
        let key = view.key().unwrap_or_default();
        match by_key.remove(key) {
            Some((child, old_index)) => {
                let old_view = &old.children[old_index];
                if same_kind(old_view, view) {
                    diff_view(
                        engine,
                        old_view,
                        view,
                        child,
                        semantics,
                        actions,
                        agent_actions,
                    )?;
                    desired.push(child);
                } else {
                    // 键相同但形状变化:回收旧节点、新建节点(键仍保留)。
                    engine.tree.remove_subtree(child)?;
                    let new_child =
                        mount_view(engine, Some(node), view, semantics, actions, agent_actions)?;
                    desired.push(new_child);
                }
            }
            None => {
                let child =
                    mount_view(engine, Some(node), view, semantics, actions, agent_actions)?;
                desired.push(child);
            }
        }
    }
    for (stale, _) in by_key.values() {
        engine.tree.remove_subtree(*stale)?;
    }
    // 重排:insert_child 先 detach 再按目标索引插入。
    let mut order = engine.tree.children(node)?;
    for (index, want) in desired.iter().enumerate() {
        if order.get(index) == Some(want) {
            continue;
        }
        engine
            .tree
            .insert_child(node, *want, InsertPos::At(index as u32))?;
        if let Some(pos) = order.iter().position(|child| child == want) {
            order.remove(pos);
        }
        order.insert(index, *want);
    }
    Ok(())
}

// 设计层与内核层表面角色同形异构;引擎表只收内核形态。
fn kernel_surface_role(role: forma_design::SurfaceRole) -> forma_kernel::SurfaceRole {
    use forma_design::SurfaceRole as R;
    match role {
        R::Canvas => forma_kernel::SurfaceRole::Canvas,
        R::Elevated => forma_kernel::SurfaceRole::Elevated,
        R::Chrome => forma_kernel::SurfaceRole::Chrome,
        R::Transient => forma_kernel::SurfaceRole::Transient,
        R::Scrim => forma_kernel::SurfaceRole::Scrim,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::view::{AgentActionTool, Button, Input, ScrollView, Text};
    use forma_design::primitives::MaterialTier;
    use forma_engine::EngineInput;
    use forma_kernel::{ColorRole, InputSource, ReactiveGraph};
    use forma_layout::Point;

    fn engine() -> FrameEngine {
        FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        })
    }

    #[test]
    fn mount_column_appends_children_in_order() {
        let mut engine = engine();
        let root = engine.tree.create_node();
        let view = View::Element(
            Element::column(8.0)
                .push(Text::title("标题"))
                .push(Text::new("正文")),
        );
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        assert_eq!(engine.tree.child_count(root).unwrap(), 1);
        let children = engine.tree.children(mounted.root).unwrap();
        assert_eq!(children.len(), 2);
        assert!(engine.leaf_texts.contains_key(&children[0]));
        assert!(engine.leaf_texts.contains_key(&children[1]));
    }

    #[test]
    fn surface_declaration_binds_role_and_material() {
        use forma_design::SurfaceRole;
        let mut engine = engine();
        let root = engine.tree.create_node();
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
        let root = engine.tree.create_node();
        let view = View::Element(
            Element::row(6.0)
                .padding(10.0)
                .fill([1, 2, 3, 255])
                .width(200.0),
        );
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        let style = engine.styles.get(&mounted.root).unwrap();
        assert_eq!(style.flex_direction, FlexDirection::Row);
        assert_eq!(style.padding.left, LengthPercentage::length(10.0));
        assert_eq!(style.gap.width, LengthPercentage::length(6.0));
        assert_eq!(style.size.width, Dimension::length(200.0));
        assert_eq!(engine.colors.get(&mounted.root), Some(&[1, 2, 3, 255]));
    }

    #[test]
    fn mount_injects_default_tokens_and_binds_button_palette() {
        let mut engine = engine();
        let root = engine.tree.create_node();
        let mounted = mount(&mut engine, Some(root), &View::Button(Button::new("运行"))).unwrap();
        assert!(engine.resolved_tokens().is_some(), "挂载应注入基线令牌集");
        assert_eq!(engine.color_role(mounted.root), Some(ColorRole::Accent));
        let label = engine.tree.children(mounted.root).unwrap()[0];
        assert_eq!(engine.color_role(label), Some(ColorRole::OnAccent));
    }

    #[test]
    fn token_change_recolors_dsl_button_without_restyle() {
        let mut engine = engine();
        let root = engine.tree.create_node();
        let mounted = mount(&mut engine, Some(root), &View::Button(Button::new("运行"))).unwrap();
        let before = engine.node_color(mounted.root).unwrap();
        engine.set_resolved_tokens(forma_design::resolve_tokens(
            &DefaultPack,
            MaterialTier::HighContrast,
        ));
        assert_ne!(engine.node_color(mounted.root), Some(before));
        assert_eq!(
            engine.colors.get(&mounted.root),
            Some(&Button::ACCENT),
            "字面色不变"
        );
    }

    #[test]
    fn update_rebinds_fill_between_token_and_custom() {
        let mut engine = engine();
        let root = engine.tree.create_node();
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
        let root = engine.tree.create_node();
        let view = View::Element(
            Element::column(4.0)
                .fill(Button::ACCENT)
                .push(Element::row(4.0).push(Text::new("甲").color(Button::ON_ACCENT))),
        );
        let mut mounted = mount(&mut engine, Some(root), &view).unwrap();
        let inner = engine.tree.children(mounted.root).unwrap()[0];
        let on_accent = engine.tree.children(inner).unwrap()[0];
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
        let root = engine.tree.create_node();
        let view = View::Text(Text::caption("说明"));
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        let leaf = engine.leaf_texts.get(&mounted.root).unwrap();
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
        let root = engine.tree.create_node();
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
    fn destructive_button_registers_intent_on_mount() {
        let mut engine = engine();
        let root = engine.tree.create_node();
        let view = View::Button(Button::new("删除").destructive());
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        assert_eq!(
            engine.action_intents.get(&mounted.root),
            Some(&ActionIntent::Destructive)
        );
        // 子文本是独立叶子:意图不沿子树扩散。
        assert_eq!(engine.action_intents.len(), 1);
    }

    #[test]
    fn update_syncs_intent_when_button_flips() {
        let mut engine = engine();
        let root = engine.tree.create_node();
        let mut mounted =
            mount(&mut engine, Some(root), &View::Button(Button::new("运行"))).unwrap();
        let node = mounted.root;
        assert!(!engine.action_intents.contains_key(&node));

        update(
            &mut engine,
            &mut mounted,
            &View::Button(Button::new("运行").destructive()),
        )
        .unwrap();
        assert_eq!(
            engine.action_intents.get(&node),
            Some(&ActionIntent::Destructive)
        );

        // 复位为普通按钮:意图表必须同步移除,否则残留的拦截会误伤。
        update(
            &mut engine,
            &mut mounted,
            &View::Button(Button::new("运行")),
        )
        .unwrap();
        assert!(!engine.action_intents.contains_key(&node));
    }

    #[test]
    fn update_rewrites_text_in_place() {
        let mut engine = engine();
        let root = engine.tree.create_node();
        let mut mounted = mount(&mut engine, Some(root), &View::Text(Text::new("旧"))).unwrap();
        let node = mounted.root;
        update(
            &mut engine,
            &mut mounted,
            &View::Text(Text::title("新标题")),
        )
        .unwrap();
        assert_eq!(mounted.root, node, "文本更新复用同一节点");
        let leaf = engine.leaf_texts.get(&node).unwrap();
        assert_eq!(leaf.content, "新标题");
        assert_eq!(leaf.font_size, 20.0);
        assert_eq!(mounted.semantics[0].name, "新标题");
    }

    #[test]
    fn update_rewrites_element_style_and_fill() {
        let mut engine = engine();
        let root = engine.tree.create_node();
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
        let style = engine.styles.get(&mounted.root).unwrap();
        assert_eq!(style.flex_direction, FlexDirection::Row);
        assert_eq!(style.gap.width, LengthPercentage::length(16.0));
        assert_eq!(engine.colors.get(&mounted.root), None, "未设底色应清除旧色");
    }

    #[test]
    fn update_appends_and_removes_children() {
        let mut engine = engine();
        let root = engine.tree.create_node();
        let one = View::Element(Element::column(8.0).push(Text::new("A")));
        let mut mounted = mount(&mut engine, Some(root), &one).unwrap();
        let three = View::Element(
            Element::column(8.0)
                .push(Text::new("A"))
                .push(Text::new("B"))
                .push(Text::new("C")),
        );
        update(&mut engine, &mut mounted, &three).unwrap();
        assert_eq!(engine.tree.child_count(mounted.root).unwrap(), 3);
        assert_eq!(mounted.semantics.len(), 3);
        update(&mut engine, &mut mounted, &one).unwrap();
        assert_eq!(engine.tree.child_count(mounted.root).unwrap(), 1);
        assert_eq!(mounted.semantics.len(), 1);
    }

    #[test]
    fn update_replaces_child_when_shape_changes() {
        let mut engine = engine();
        let root = engine.tree.create_node();
        let text_child = View::Element(Element::column(8.0).push(Text::new("A")));
        let mut mounted = mount(&mut engine, Some(root), &text_child).unwrap();
        let old_child = engine.tree.children(mounted.root).unwrap()[0];
        let element_child =
            View::Element(Element::column(8.0).push(Element::row(4.0).push(Text::new("A"))));
        update(&mut engine, &mut mounted, &element_child).unwrap();
        let new_child = engine.tree.children(mounted.root).unwrap()[0];
        assert_ne!(old_child, new_child, "形状变化应替换子树");
        assert_eq!(engine.tree.child_count(new_child).unwrap(), 1);
    }

    #[test]
    fn bind_click_reaches_callback_through_bubble() {
        let mut engine = engine();
        let root = engine.tree.create_node();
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
        let layout = engine.cache.final_layout(action.node).unwrap();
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
        let root = engine.tree.create_node();
        let props = forma_design::ScrollViewProps::new(forma_design::ScrollOrientation::Vertical)
            .with_name("列表");
        let view = View::ScrollView(
            ScrollView::new(props, 100.0)
                .push(Text::new("一"))
                .push(Text::new("二")),
        );
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        let style = engine.styles.get(&mounted.root).unwrap();
        assert_eq!(style.overflow.y, Overflow::Hidden, "容器裁剪溢出");
        assert_eq!(style.size.height, Dimension::length(100.0));
        let children = engine.tree.children(mounted.root).unwrap();
        assert_eq!(children.len(), 2);
        for child in children {
            let child_style = engine.styles.get(&child).unwrap();
            assert_eq!(child_style.flex_shrink, 0.0, "内容子项不压缩");
        }
        assert_eq!(mounted.semantics[0].role, Role::Generic);
        assert_eq!(mounted.semantics[0].name, "列表");
    }

    #[test]
    fn wheel_scrolls_mounted_scroll_view() {
        let mut engine = engine();
        let root = engine.tree.create_node();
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
        assert_eq!(engine.scroll.get(&mounted.root), Some(&40.0));
    }

    #[test]
    fn update_rewrites_scroll_view_name() {
        let mut engine = engine();
        let root = engine.tree.create_node();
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
        let root = engine.tree.create_node();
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
        let root = engine.tree.create_node();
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
        let root = engine.tree.create_node();
        let view = View::Element(
            Element::column(4.0)
                .push(Text::new("甲").key("a"))
                .push(Text::new("乙").key("b")),
        );
        let mut mounted = mount(&mut engine, Some(root), &view).unwrap();
        let before = engine.tree.children(mounted.root).unwrap();
        let next = View::Element(
            Element::column(4.0)
                .push(Text::new("乙改").key("b"))
                .push(Text::new("甲改").key("a")),
        );
        update(&mut engine, &mut mounted, &next).unwrap();
        let after = engine.tree.children(mounted.root).unwrap();
        assert_eq!(after, vec![before[1], before[0]], "键控重排复用节点");
        assert_eq!(engine.leaf_texts.get(&before[1]).unwrap().content, "乙改");
        assert_eq!(engine.leaf_texts.get(&before[0]).unwrap().content, "甲改");
    }

    #[test]
    fn keyed_insert_and_remove_children() {
        let mut engine = engine();
        let root = engine.tree.create_node();
        let view = View::Element(
            Element::column(0.0)
                .push(Text::new("a").key("a"))
                .push(Text::new("b").key("b")),
        );
        let mut mounted = mount(&mut engine, Some(root), &view).unwrap();
        let before = engine.tree.children(mounted.root).unwrap();
        let next = View::Element(
            Element::column(0.0)
                .push(Text::new("a2").key("a"))
                .push(Text::new("c").key("c")),
        );
        update(&mut engine, &mut mounted, &next).unwrap();
        let after = engine.tree.children(mounted.root).unwrap();
        assert_eq!(after.len(), 2);
        assert_eq!(after[0], before[0], "键 a 复用原节点");
        assert!(!after.contains(&before[1]), "键 b 的对子树已回收");
        assert_eq!(engine.leaf_texts.get(&before[0]).unwrap().content, "a2");
    }

    #[test]
    fn duplicate_keys_fall_back_to_index_semantics() {
        let mut engine = engine();
        let root = engine.tree.create_node();
        let view = View::Element(
            Element::column(0.0)
                .push(Text::new("x").key("dup"))
                .push(Text::new("y").key("dup")),
        );
        let mut mounted = mount(&mut engine, Some(root), &view).unwrap();
        let before = engine.tree.children(mounted.root).unwrap();
        let next = View::Element(
            Element::column(0.0)
                .push(Text::new("x2").key("dup"))
                .push(Text::new("y2").key("dup")),
        );
        update(&mut engine, &mut mounted, &next).unwrap();
        let after = engine.tree.children(mounted.root).unwrap();
        assert_eq!(after, before, "重复 key 走索引语义,节点不移动");
        assert_eq!(engine.leaf_texts.get(&before[0]).unwrap().content, "x2");
        assert_eq!(engine.leaf_texts.get(&before[1]).unwrap().content, "y2");
    }

    #[test]
    fn mixed_keys_fall_back_to_index_semantics() {
        let mut engine = engine();
        let root = engine.tree.create_node();
        let view = View::Element(
            Element::column(0.0)
                .push(Text::new("a").key("a"))
                .push(Text::new("b")),
        );
        let mut mounted = mount(&mut engine, Some(root), &view).unwrap();
        let before = engine.tree.children(mounted.root).unwrap();
        let next = View::Element(
            Element::column(0.0)
                .push(Text::new("a2").key("a"))
                .push(Text::new("b2")),
        );
        update(&mut engine, &mut mounted, &next).unwrap();
        let after = engine.tree.children(mounted.root).unwrap();
        assert_eq!(after, before, "混入无 key 子项时整体退索引语义");
        assert_eq!(engine.leaf_texts.get(&before[0]).unwrap().content, "a2");
        assert_eq!(engine.leaf_texts.get(&before[1]).unwrap().content, "b2");
    }

    /// 对拍 M11(§2.4):挂载后对齐落到布局样式——输入框与按钮交叉轴居中,
    /// 只有按钮主轴居中;值文本不再被拉伸填满输入框。
    #[test]
    fn mounted_controls_carry_alignment_into_layout_styles() {
        let mut engine = engine();
        let root = engine.tree.create_node();
        let view = View::Element(
            Element::column(8.0)
                .push(Input::new("姓名", "张三"))
                .push(Button::new("保存")),
        );
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        let nodes = engine.tree.children(mounted.root).unwrap();
        let input = engine.styles.get(&nodes[0]).unwrap();
        assert_eq!(input.align_items, Some(AlignItems::Center));
        assert_eq!(input.justify_content, None);
        let button = engine.styles.get(&nodes[1]).unwrap();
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
                .ax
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
}
