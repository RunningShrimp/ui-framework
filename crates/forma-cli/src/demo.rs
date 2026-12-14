//! E8 共享确定性演示场景(PHASE-10-VERIFY-E8-M1 §2)。
//!
//! `forma snapshot-a11y` 与 `forma capture` 共用同一场景,保证结构快照与
//! 像素基线描述同一 UI。场景零随机、零时钟、零环境读取:同一二进制输入
//! 恒同一输出;纯形状绘制(无文本字形),跨平台确定性面最小化。

use forma_engine::FrameEngine;
use forma_kernel::accesskit::AxStates;
use forma_kernel::{FormaError, InsertPos, NodeId, ReactiveGraph, Role};
use forma_layout::{Dimension, FlexDirection, LengthPercentage, Size, Style};

/// 演示场景标识(snapshot/capture 产物内一致)。
pub const DEMO_SCENE_NAME: &str = "forma-demo";

/// 场景视口宽(逻辑像素;capture 光栅同尺寸)。
pub const VIEWPORT_WIDTH: f32 = 320.0;

/// 场景视口高(逻辑像素)。
pub const VIEWPORT_HEIGHT: f32 = 240.0;

/// 场景关键节点句柄。
#[derive(Clone, Copy, Debug)]
pub struct DemoScene {
    /// 根节点(`Generic` "demo-root")。
    pub root: NodeId,
    /// 动作按钮(EI-01 合规 48×48)。
    pub action: NodeId,
    /// 复选框(states=CHECKED)。
    pub option: NodeId,
}

/// 构建演示场景(不 tick;调用方自行 `engine.tick(&graph, scene.root)`)。
pub fn build_demo_scene(engine: &mut FrameEngine) -> Result<DemoScene, FormaError> {
    let root = engine.tree.create_node();
    engine.ax.register(root, Role::Generic, "demo-root")?;
    engine.styles.insert(
        root,
        Style {
            flex_direction: FlexDirection::Column,
            gap: gap(8.0),
            ..Style::default()
        },
    );

    let header = push_child(
        engine,
        root,
        Role::Generic,
        "demo-header",
        [230, 230, 235, 255],
    )?;
    style_height(engine, header, 40.0)?;

    let action = push_child(
        engine,
        root,
        Role::Button,
        "demo-action",
        [59, 130, 246, 255],
    )?;
    style_size(engine, action, 48.0, 48.0)?;

    let option = push_child(
        engine,
        root,
        Role::Checkbox,
        "demo-option",
        [34, 197, 94, 255],
    )?;
    style_size(engine, option, 24.0, 24.0)?;
    engine.ax.update_states(option, AxStates::CHECKED)?;

    let field = push_child(
        engine,
        root,
        Role::TextInput,
        "demo-field",
        [255, 255, 255, 255],
    )?;
    style_size(engine, field, 120.0, 32.0)?;

    let list = push_child(engine, root, Role::List, "demo-list", [244, 244, 248, 255])?;
    engine.styles.insert(
        list,
        Style {
            flex_direction: FlexDirection::Column,
            gap: gap(4.0),
            ..Style::default()
        },
    );
    for index in 0..3 {
        let item = engine.tree.create_node();
        engine.tree.insert_child(list, item, InsertPos::Append)?;
        engine
            .ax
            .register(item, Role::ListItem, format!("第 {} 项", index + 1))?;
        let shade = 200 - index * 10;
        engine.colors.insert(item, [shade, shade, shade, 255]);
        style_height(engine, item, 16.0)?;
    }

    Ok(DemoScene {
        root,
        action,
        option,
    })
}

/// 追加子节点:插入 + 语义注册 + 字面色。
fn push_child(
    engine: &mut FrameEngine,
    parent: NodeId,
    role: Role,
    name: &str,
    rgba: [u8; 4],
) -> Result<NodeId, FormaError> {
    let node = engine.tree.create_node();
    engine.tree.insert_child(parent, node, InsertPos::Append)?;
    engine.ax.register(node, role, name)?;
    engine.colors.insert(node, rgba);
    Ok(node)
}

/// 列方向间距。
fn gap(value: f32) -> Size<LengthPercentage> {
    Size {
        width: LengthPercentage::length(value),
        height: LengthPercentage::length(value),
    }
}

/// 固定宽高。
fn style_size(
    engine: &mut FrameEngine,
    node: NodeId,
    width: f32,
    height: f32,
) -> Result<(), FormaError> {
    engine.styles.insert(
        node,
        Style {
            size: Size {
                width: Dimension::length(width),
                height: Dimension::length(height),
            },
            ..Style::default()
        },
    );
    Ok(())
}

/// 固定高度(宽度随主轴伸展)。
fn style_height(engine: &mut FrameEngine, node: NodeId, height: f32) -> Result<(), FormaError> {
    engine.styles.insert(
        node,
        Style {
            size: Size {
                width: Dimension::auto(),
                height: Dimension::length(height),
            },
            ..Style::default()
        },
    );
    Ok(())
}

/// 场景就绪后跑一帧的便捷封装(snapshot/capture 共用)。
pub fn tick_scene(engine: &mut FrameEngine, root: NodeId) -> Result<(), FormaError> {
    let graph = ReactiveGraph::new();
    engine.tick(&graph, root)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn demo_scene_registers_all_nodes_with_expected_roles() {
        let mut engine = FrameEngine::new(Size {
            width: VIEWPORT_WIDTH,
            height: VIEWPORT_HEIGHT,
        });
        let scene = build_demo_scene(&mut engine).unwrap();
        assert_eq!(engine.ax.role(scene.root).unwrap(), Role::Generic);
        assert_eq!(engine.ax.role(scene.action).unwrap(), Role::Button);
        assert_eq!(engine.ax.role(scene.option).unwrap(), Role::Checkbox);
        assert!(
            engine
                .ax
                .states(scene.option)
                .unwrap()
                .intersects(AxStates::CHECKED)
        );
        assert_eq!(engine.ax.name(scene.action).unwrap(), "demo-action");
        // root + header + action + option + field + list + 3 items = 9。
        assert_eq!(engine.ax.len(), 9);
    }
}
