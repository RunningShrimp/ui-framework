//! `forma inspect`: `@eN` compact semantic snapshot and shared deterministic scenes.

use forma_ax::compact::{CompactProjector, MAX_COMPACT_NODES, render_compact_from};
use forma_kernel::accesskit::AxStates;
use forma_kernel::{FormaError, InsertPos, NodeId, ReactiveGraph, Role};
use forma_layout::{Dimension, FlexDirection, LengthPercentage, Size, Style};
use forma_runtime::FrameEngine;
use serde_json::json;

/// Default demo viewport width (logical px).
pub const VIEWPORT_W: f32 = 320.0;
/// Default demo viewport height (logical px).
pub const VIEWPORT_H: f32 = 240.0;

/// Built-in deterministic scene selector.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SceneKind {
    /// Clean multi-control demo scene (`forma-demo`, 9 nodes).
    #[default]
    Demo,
    /// Parameterized list scene (`max_nodes` items).
    List,
}

impl SceneKind {
    /// Parse `--scene demo|list`.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "demo" => Ok(Self::Demo),
            "list" => Ok(Self::List),
            other => Err(format!("unknown scene `{other}` (expected demo|list)")),
        }
    }

    /// Stable scene identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Demo => "forma-demo",
            Self::List => "forma-list",
        }
    }
}

/// Key handles returned by built-in scene builders.
pub(crate) struct SceneNodes {
    pub(crate) root: NodeId,
    pub(crate) first_item: Option<NodeId>,
}

/// `forma inspect` configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InspectConfig {
    /// Scene to inspect (`demo` or `list`).
    pub scene: SceneKind,
    /// Emit incremental diff after toggling first item state.
    pub diff: bool,
    /// Emit structured JSON instead of compact text.
    pub json: bool,
    /// Item count for `list` scene (`1..=MAX_COMPACT_NODES`).
    pub max_nodes: usize,
}

impl Default for InspectConfig {
    fn default() -> Self {
        Self {
            scene: SceneKind::List,
            diff: false,
            json: false,
            max_nodes: 80,
        }
    }
}

/// Validate `inspect` parameters.
pub fn validate(config: &InspectConfig) -> Result<(), String> {
    let max = usize::try_from(MAX_COMPACT_NODES).unwrap_or(usize::MAX);
    if config.max_nodes == 0 || config.max_nodes > max {
        return Err(format!(
            "--max-nodes must be between 1 and {MAX_COMPACT_NODES}"
        ));
    }
    Ok(())
}

/// Build the clean list scene (`root -> list -> items`).
pub(crate) fn build_list_scene(
    engine: &mut FrameEngine,
    items: usize,
) -> Result<SceneNodes, FormaError> {
    let root = engine.create_node();
    let list = engine.create_node();
    engine.insert_child(root, list, InsertPos::Append)?;
    engine.register_ax(list, Role::List, "Sample list")?;
    let mut first_item = None;
    for index in 0..items {
        let item = engine.create_node();
        engine.insert_child(list, item, InsertPos::Append)?;
        engine.register_ax(item, Role::ListItem, format!("Item {}", index + 1))?;
        first_item.get_or_insert(item);
    }
    Ok(SceneNodes { root, first_item })
}

/// Build the deterministic `forma-demo` scene (pure shapes, zero randomness).
pub(crate) fn build_demo_scene(engine: &mut FrameEngine) -> Result<SceneNodes, FormaError> {
    let root = engine.create_node();
    engine.register_ax(root, Role::Generic, "demo-root")?;
    let _ = engine.set_style(
        root,
        Style {
            flex_direction: FlexDirection::Column,
            gap: Size {
                width: LengthPercentage::length(8.0),
                height: LengthPercentage::length(8.0),
            },
            ..Style::default()
        },
    );
    let header = push_box(
        engine,
        root,
        Role::Generic,
        "demo-header",
        [230, 230, 235, 255],
        Dimension::auto(),
        Dimension::length(40.0),
    )?;
    let _ = header;
    let _action = push_box(
        engine,
        root,
        Role::Button,
        "demo-action",
        [59, 130, 246, 255],
        Dimension::length(48.0),
        Dimension::length(48.0),
    )?;
    let option = push_box(
        engine,
        root,
        Role::Checkbox,
        "demo-option",
        [34, 197, 94, 255],
        Dimension::length(24.0),
        Dimension::length(24.0),
    )?;
    engine.set_ax_states(option, AxStates::CHECKED)?;
    let _field = push_box(
        engine,
        root,
        Role::TextInput,
        "demo-field",
        [255, 255, 255, 255],
        Dimension::length(120.0),
        Dimension::length(32.0),
    )?;
    let list = push_box(
        engine,
        root,
        Role::List,
        "demo-list",
        [244, 244, 248, 255],
        Dimension::auto(),
        Dimension::auto(),
    )?;
    let _ = engine.set_style(
        list,
        Style {
            flex_direction: FlexDirection::Column,
            gap: Size {
                width: LengthPercentage::length(4.0),
                height: LengthPercentage::length(4.0),
            },
            ..Style::default()
        },
    );
    let mut first_item = None;
    for index in 0..3u8 {
        let shade = 200 - index * 10;
        let item = push_box(
            engine,
            list,
            Role::ListItem,
            &format!("Item {}", index + 1),
            [shade, shade, shade, 255],
            Dimension::auto(),
            Dimension::length(16.0),
        )?;
        first_item.get_or_insert(item);
    }
    Ok(SceneNodes { root, first_item })
}

fn push_box(
    engine: &mut FrameEngine,
    parent: NodeId,
    role: Role,
    name: &str,
    rgba: [u8; 4],
    width: Dimension,
    height: Dimension,
) -> Result<NodeId, FormaError> {
    let node = engine.create_node();
    engine.insert_child(parent, node, InsertPos::Append)?;
    engine.register_ax(node, role, name)?;
    engine.set_color(node, rgba);
    let _ = engine.set_style(
        node,
        Style {
            size: Size { width, height },
            ..Style::default()
        },
    );
    Ok(node)
}

/// Build and tick the requested scene on a fresh `FrameEngine`.
pub(crate) fn build_and_tick(
    scene: SceneKind,
    items: usize,
) -> Result<(FrameEngine, SceneNodes), FormaError> {
    let mut engine = FrameEngine::new(Size {
        width: VIEWPORT_W,
        height: VIEWPORT_H,
    });
    let nodes = match scene {
        SceneKind::Demo => build_demo_scene(&mut engine)?,
        SceneKind::List => build_list_scene(&mut engine, items)?,
    };
    let graph = ReactiveGraph::new();
    engine.tick(&graph, nodes.root)?;
    Ok((engine, nodes))
}

/// Run `inspect` and return rendered text or JSON.
pub fn run_inspect(config: &InspectConfig) -> Result<String, FormaError> {
    let (mut engine, nodes) = build_and_tick(config.scene, config.max_nodes)?;
    let (mode, body) = if config.diff {
        let mut projector = CompactProjector::default();
        let _ = projector.snapshot_from(engine.tree(), engine.ax(), None, |node| {
            engine.hit_rect(node)
        });
        if let Some(item) = nodes.first_item {
            engine.set_ax_states(item, AxStates::CHECKED)?;
        }
        let projection = projector.snapshot_from(engine.tree(), engine.ax(), None, |node| {
            engine.hit_rect(node)
        });
        (
            "diff",
            projection
                .diff
                .map(|d| d.render())
                .unwrap_or_else(|| "no changes".into()),
        )
    } else {
        let snapshot = render_compact_from(engine.tree(), engine.ax(), None, |node| {
            engine.hit_rect(node)
        });
        ("snapshot", snapshot.render())
    };
    if config.json {
        Ok(json!({
            "scene": config.scene.as_str(),
            "mode": mode,
            "node_count": engine.ax().len(),
            "output": body,
        })
        .to_string())
    } else {
        Ok(body)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn compact_snapshot_and_diff_work() {
        let text = run_inspect(&InspectConfig {
            scene: SceneKind::List,
            diff: false,
            json: false,
            max_nodes: 4,
        })
        .unwrap();
        assert!(text.contains("role: listbox"), "{text}");
        assert!(text.contains("count: 4"), "{text}");

        let diff = run_inspect(&InspectConfig {
            scene: SceneKind::List,
            diff: true,
            json: true,
            max_nodes: 4,
        })
        .unwrap();
        assert!(diff.contains("\"mode\":\"diff\""), "{diff}");
        assert!(diff.contains("checked"), "{diff}");
    }

    #[test]
    fn max_nodes_validation_enforces_bounds() {
        assert!(
            validate(&InspectConfig {
                max_nodes: 0,
                ..InspectConfig::default()
            })
            .is_err()
        );
        assert!(
            validate(&InspectConfig {
                max_nodes: 200,
                ..InspectConfig::default()
            })
            .is_err()
        );
        assert!(validate(&InspectConfig::default()).is_ok());
    }
}
