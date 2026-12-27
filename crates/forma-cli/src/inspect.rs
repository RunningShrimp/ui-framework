//! `forma inspect`: `@eN` compact semantic snapshot and `diff_since` over `AttachTarget`.

use forma_ax::compact::{CompactProjector, MAX_COMPACT_NODES, render_compact_from};
use forma_kernel::accesskit::AxStates;
use forma_kernel::{FormaError, InsertPos, NodeId, ReactiveGraph, Role};
use forma_layout::{Dimension, FlexDirection, LengthPercentage, Size, Style};
use forma_runtime::FrameEngine;
use serde_json::{Value, json};

use crate::attach::{AttachTarget, UI_STATE_BOUNDARY, send_protocol_op};
use crate::{CliError, EXIT_IO};

/// Default viewport width for in-process stories (logical px).
pub const VIEWPORT_W: f32 = 320.0;
/// Default viewport height for in-process stories (logical px).
pub const VIEWPORT_H: f32 = 240.0;
/// Default in-process story identifier when no external target is attached.
pub const DEFAULT_STORY: &str = "default";

/// `forma inspect` configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InspectConfig {
    /// Target app or story to inspect.
    pub target: AttachTarget,
    /// Query incremental diff (`diff_since`) without mutating target state.
    pub diff: bool,
    /// Baseline `semantics_gen` passed to `diff_since` when attached.
    pub since_gen: u64,
    /// Emit live semantic watch update from `diff_since`.
    pub watch: bool,
    /// Emit structured JSON instead of compact text.
    pub json: bool,
    /// Maximum nodes requested (`1..=MAX_COMPACT_NODES`).
    pub max_nodes: usize,
}

impl Default for InspectConfig {
    fn default() -> Self {
        Self {
            target: AttachTarget::Story {
                id: DEFAULT_STORY.to_owned(),
                driver: None,
            },
            diff: false,
            since_gen: 0,
            watch: false,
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

/// Build an explicit in-process story fixture on `engine` (no synthetic diff mutations).
pub(crate) fn build_story_on(
    engine: &mut FrameEngine,
    id: &str,
    items: usize,
) -> Result<NodeId, FormaError> {
    match id {
        "default" | "controls" | "counter" => build_controls_story(engine),
        "list" => build_items_story(engine, items),
        other => Err(FormaError::InvalidOperation {
            reason: format!("unknown story `{other}` (expected default, controls, counter, list)"),
        }),
    }
}

fn build_items_story(engine: &mut FrameEngine, items: usize) -> Result<NodeId, FormaError> {
    let root = engine.create_node();
    let list = engine.create_node();
    engine.insert_child(root, list, InsertPos::Append)?;
    engine.register_ax(list, Role::List, "Sample list")?;
    for index in 0..items {
        let item = engine.create_node();
        engine.insert_child(list, item, InsertPos::Append)?;
        engine.register_ax(item, Role::ListItem, format!("Item {}", index + 1))?;
    }
    Ok(root)
}

fn build_controls_story(engine: &mut FrameEngine) -> Result<NodeId, FormaError> {
    let root = engine.create_node();
    engine.register_ax(root, Role::Generic, "story-root")?;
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
    let _header = push_box(
        engine,
        root,
        Role::Generic,
        "story-header",
        [230, 230, 235, 255],
        Dimension::auto(),
        Dimension::length(40.0),
    )?;
    let _action = push_box(
        engine,
        root,
        Role::Button,
        "story-action",
        [59, 130, 246, 255],
        Dimension::length(48.0),
        Dimension::length(48.0),
    )?;
    let option = push_box(
        engine,
        root,
        Role::Checkbox,
        "story-option",
        [34, 197, 94, 255],
        Dimension::length(24.0),
        Dimension::length(24.0),
    )?;
    engine.set_ax_states(option, AxStates::CHECKED)?;
    let _field = push_box(
        engine,
        root,
        Role::TextInput,
        "story-field",
        [255, 255, 255, 255],
        Dimension::length(120.0),
        Dimension::length(32.0),
    )?;
    let list = push_box(
        engine,
        root,
        Role::List,
        "story-list",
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
    for index in 0..3u8 {
        let shade = 200 - index * 10;
        let _item = push_box(
            engine,
            list,
            Role::ListItem,
            &format!("Item {}", index + 1),
            [shade, shade, shade, 255],
            Dimension::auto(),
            Dimension::length(16.0),
        )?;
    }
    Ok(root)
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

/// Build and tick an explicit in-process story on a fresh `FrameEngine`.
pub(crate) fn build_story(id: &str, items: usize) -> Result<(FrameEngine, NodeId), FormaError> {
    let mut engine = FrameEngine::new(Size {
        width: VIEWPORT_W,
        height: VIEWPORT_H,
    });
    let root = build_story_on(&mut engine, id, items)?;
    let graph = ReactiveGraph::new();
    engine.tick(&graph, root)?;
    Ok((engine, root))
}

/// Run `inspect` against either an external `AttachTarget` or an in-process story.
pub fn run_inspect(config: &InspectConfig) -> Result<String, CliError> {
    match &config.target {
        AttachTarget::Story { id, driver: None } => run_story_inspect(config, id),
        external => run_attached_inspect(config, external),
    }
}

fn run_story_inspect(config: &InspectConfig, story_id: &str) -> Result<String, CliError> {
    let (engine, _root) = build_story(story_id, config.max_nodes)
        .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
    let (mode, body) = if config.diff || config.watch {
        let mut projector = CompactProjector::default();
        let _ = projector.snapshot_from(engine.tree(), engine.ax(), None, |node| {
            engine.hit_rect(node)
        });
        // Never fabricate state mutations during inspect --diff.
        let projection = projector.snapshot_from(engine.tree(), engine.ax(), None, |node| {
            engine.hit_rect(node)
        });
        let text = projection
            .diff
            .map(|d| d.render())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "no changes".into());
        (if config.watch { "watch" } else { "diff" }, text)
    } else {
        let snapshot = render_compact_from(engine.tree(), engine.ax(), None, |node| {
            engine.hit_rect(node)
        });
        ("snapshot", snapshot.render())
    };
    if config.json {
        Ok(json!({
            "story": story_id,
            "mode": mode,
            "node_count": engine.ax().len(),
            "output": body,
            "boundary": UI_STATE_BOUNDARY,
        })
        .to_string())
    } else {
        Ok(body)
    }
}

fn run_attached_inspect(config: &InspectConfig, target: &AttachTarget) -> Result<String, CliError> {
    let (mode, result) = if config.diff || config.watch {
        let res = send_protocol_op(
            target,
            "diff_since",
            json!({ "semantics_gen": config.since_gen }),
        )?;
        (if config.watch { "watch" } else { "diff" }, res)
    } else {
        let res = send_protocol_op(
            target,
            "inspect",
            json!({
                "max_nodes": config.max_nodes,
                "interactive_only": false,
            }),
        )?;
        ("snapshot", res)
    };
    let text = extract_text(&result, mode);
    if config.json {
        Ok(json!({
            "mode": mode,
            "output": text,
            "semantics_gen": result.get("semantics_gen").cloned().unwrap_or(Value::Null),
            "frame_seq": result.get("frame_seq").cloned().unwrap_or(Value::Null),
            "boundary": UI_STATE_BOUNDARY,
        })
        .to_string())
    } else {
        Ok(text)
    }
}

fn extract_text(result: &Value, mode: &str) -> String {
    if mode == "snapshot"
        && let Some(s) = result.get("snapshot").and_then(Value::as_str)
    {
        return s.to_owned();
    }
    if let Some(s) = result.get("diff").and_then(Value::as_str) {
        return s.to_owned();
    }
    if let Some(s) = result.as_str() {
        return s.to_owned();
    }
    result.to_string()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn compact_snapshot_and_non_mutating_diff_work() {
        let text = run_inspect(&InspectConfig {
            target: AttachTarget::Story {
                id: "list".into(),
                driver: None,
            },
            diff: false,
            json: false,
            max_nodes: 4,
            ..InspectConfig::default()
        })
        .unwrap();
        assert!(text.contains("role: listbox"), "{text}");
        assert!(text.contains("count: 4"), "{text}");

        let diff = run_inspect(&InspectConfig {
            target: AttachTarget::Story {
                id: "list".into(),
                driver: None,
            },
            diff: true,
            json: true,
            max_nodes: 4,
            ..InspectConfig::default()
        })
        .unwrap();
        assert!(diff.contains("\"mode\":\"diff\""), "{diff}");
        assert!(diff.contains("no changes"), "{diff}");
        assert!(!diff.contains("checked"), "{diff}");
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

    #[test]
    fn inspect_diff_reads_real_diff_since_without_mutating_target() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let req: serde_json::Value = serde_json::from_str(&line).unwrap();
            assert_eq!(req["v"], 1);
            assert_eq!(req["op"], "diff_since");
            assert_eq!(req["params"]["semantics_gen"], 3);
            let reply = serde_json::json!({
                "v": 1,
                "id": req["id"],
                "ok": true,
                "result": {
                    "semantics_gen": 7,
                    "diff": "+ @e9: { role: button, name: \"Applied\" }\n",
                    "boundary": "ui-state-not-instructions"
                }
            });
            writeln!(stream, "{reply}").unwrap();
            stream.flush().unwrap();
        });

        let out = run_inspect(&InspectConfig {
            target: AttachTarget::LoopbackTcp {
                addr,
                // Use an existing standard env var so zero unsafe set_var is needed in tests.
                token_env: "PATH".into(),
            },
            diff: true,
            since_gen: 3,
            json: true,
            max_nodes: 40,
            watch: false,
        })
        .unwrap();
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["mode"], "diff");
        assert_eq!(parsed["semantics_gen"], 7);
        assert!(parsed["output"].as_str().unwrap().contains("Applied"));
        assert!(!out.contains("checked"), "{out}");
        server.join().unwrap();
    }
}
