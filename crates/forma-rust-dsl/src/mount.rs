//! 一次性挂载:视图树 → `NodeArena` + 样式表 + 叶子文本 + 底色表。
//!
//! 语义登记表交给宿主(HOST 层做 `AccessibilityTree::register`),
//! 前端不直接依赖 L6(与 `forma-runtime-ts` 同一分层)。

use forma_engine::FrameEngine;
use forma_kernel::{FormaError, InsertPos, NodeId, Role};
use forma_layout::{Dimension, Display, FlexDirection, LengthPercentage, Rect, Size, Style};

use crate::view::{Direction, Element, Text, View};

/// 语义登记项(节点 + 角色 + 名字;宿主据此落 AX 树)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Semantic {
    /// 节点。
    pub node: NodeId,
    /// 无障碍角色。
    pub role: Role,
    /// 无障碍名(空串表示无名字,交互节点由宿主补 P2 校验)。
    pub name: String,
}

/// 挂载结果。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Mounted {
    /// 挂载出的子树根。
    pub root: NodeId,
    /// 语义登记表(先父后子,深度优先)。
    pub semantics: Vec<Semantic>,
}

/// 把视图树挂到 `parent` 之下(`None` 表示独立根);返回子树根与语义表。
pub fn mount(
    engine: &mut FrameEngine,
    parent: Option<NodeId>,
    view: &View,
) -> Result<Mounted, FormaError> {
    let mut semantics = Vec::new();
    let root = mount_view(engine, parent, view, &mut semantics)?;
    Ok(Mounted { root, semantics })
}

fn mount_view(
    engine: &mut FrameEngine,
    parent: Option<NodeId>,
    view: &View,
    semantics: &mut Vec<Semantic>,
) -> Result<NodeId, FormaError> {
    match view {
        View::Text(text) => mount_text(engine, parent, text, semantics),
        View::Element(element) => mount_element(engine, parent, element, semantics),
        View::Button(button) => mount_element(engine, parent, &button.to_element(), semantics),
    }
}

fn link(engine: &mut FrameEngine, parent: Option<NodeId>, node: NodeId) -> Result<(), FormaError> {
    if let Some(parent) = parent {
        engine.tree.insert_child(parent, node, InsertPos::Append)?;
    }
    Ok(())
}

fn mount_text(
    engine: &mut FrameEngine,
    parent: Option<NodeId>,
    text: &Text,
    semantics: &mut Vec<Semantic>,
) -> Result<NodeId, FormaError> {
    let node = engine.tree.create_node();
    link(engine, parent, node)?;
    let (size, weight, line_height) = text.kind.style();
    engine.set_leaf_text(node, text.content.clone(), size, weight, Some(line_height));
    if let Some(color) = text.color {
        engine.colors.insert(node, color);
    }
    semantics.push(Semantic {
        node,
        role: Role::Text,
        name: text.content.clone(),
    });
    Ok(node)
}

fn mount_element(
    engine: &mut FrameEngine,
    parent: Option<NodeId>,
    element: &Element,
    semantics: &mut Vec<Semantic>,
) -> Result<NodeId, FormaError> {
    let node = engine.tree.create_node();
    link(engine, parent, node)?;
    engine.styles.insert(node, element_style(element));
    if let Some(fill) = element.fill {
        engine.colors.insert(node, fill);
    }
    if !element.name.is_empty() {
        semantics.push(Semantic {
            node,
            role: element.role,
            name: element.name.clone(),
        });
    }
    for child in &element.children {
        mount_view(engine, Some(node), child, semantics)?;
    }
    Ok(node)
}

fn element_style(element: &Element) -> Style {
    let edge = LengthPercentage::length(element.padding);
    Style {
        display: Display::Flex,
        flex_direction: match element.direction {
            Direction::Row => FlexDirection::Row,
            Direction::Column => FlexDirection::Column,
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
        ..Style::default()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::view::{Button, Text};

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
    fn mount_text_writes_leaf_payload() {
        let mut engine = engine();
        let root = engine.tree.create_node();
        let view = View::Text(Text::caption("说明"));
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        let leaf = engine.leaf_texts.get(&mounted.root).unwrap();
        assert_eq!(leaf.content, "说明");
        assert_eq!(leaf.font_size, 12.0);
        assert_eq!(leaf.weight, 400);
        assert_eq!(leaf.line_height_px, Some(18.0));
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
}
