//! `forma inspect`: `@eN` compact semantic snapshot and incremental diff via `forma/inspect_tree`.

use forma_ax::TOOL_INSPECT_TREE;
use forma_ax::compact::{CompactDiff, CompactProjector, MAX_COMPACT_NODES};
use forma_design::{ControlKind, TriggerIntent};
use forma_kernel::{ColorRole, FormaError, InsertPos, NodeId, ReactiveGraph, Role};
use forma_runtime::{FrameEngine, Size};
use forma_rust_dsl::{
    Button, Checkbox, Direction, Element, Input, Text, View, mount, sync_semantics,
};
use serde_json::{Value, json};

use crate::attach::{
    AttachTarget, UI_STATE_BOUNDARY, send_resource_read, send_tool_call, unwrap_tool_json,
};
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
    /// Query incremental diff via `forma/inspect_tree` (`{"diff": true}`) without mutating state.
    pub diff: bool,
    /// Filter semantic delta strictly to node generations > since_gen (0 = full snapshot / disabled).
    pub since_gen: u64,
    /// Emit live semantic watch update via `forma/inspect_tree` (`{"diff": true}`).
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
    let env = engine.adaptive_environment();
    let theme = engine.theme().clone();
    let precision = env.primary_pointer;

    let btn_size =
        theme.preferred_control_size(ControlKind::Button(TriggerIntent::Primary), precision);
    let cb_size = theme.preferred_control_size(
        ControlKind::Checkbox {
            checked: true,
            indeterminate: false,
        },
        precision,
    );
    let input_size = theme.preferred_control_size(
        ControlKind::TextInput {
            focused: false,
            has_value: true,
        },
        precision,
    );

    let mut list = Element::new(Role::List, "story-list")
        .direction(Direction::Column)
        .with_gap(4.0)
        .padding(4.0)
        .fill_role(ColorRole::Surface);
    for index in 0..3 {
        let label = format!("Item {}", index + 1);
        let item = Element::new(Role::ListItem, label.clone())
            .push(Text::new(label).color_role(ColorRole::Text));
        list = list.push(item);
    }

    let action = Button::new("story-action")
        .to_element()
        .width(btn_size.width)
        .height(btn_size.height);
    let option = Checkbox::new("story-option")
        .checked(true)
        .to_element()
        .width(input_size.width.max(cb_size.width))
        .height(cb_size.height);
    let field = Input::new("story-field", "Sample")
        .to_element()
        .fill_role(ColorRole::Surface)
        .width(input_size.width)
        .height(input_size.height);

    let root_view = Element::new(Role::Generic, "story-root")
        .direction(Direction::Column)
        .with_gap(12.0)
        .padding(12.0)
        .fill_role(ColorRole::Background)
        .push(Text::title("Story Controls").color_role(ColorRole::Text))
        .push(action)
        .push(option)
        .push(field)
        .push(list);

    let mounted = mount(engine, None, &View::Element(root_view))?;
    sync_semantics(engine, &mounted.semantics)?;

    // Focus the primary action so EI-04 validates focus ring contrast against its backdrop.
    let focus_target = engine
        .ax()
        .entries()
        .find(|(_, entry)| entry.role == Role::Button && entry.name == "story-action")
        .map(|(node, _)| node);
    if let Some(node) = focus_target {
        engine.set_focus(Some(node))?;
    }

    Ok(mounted.root)
}

/// Build and tick an explicit in-process story on a fresh `FrameEngine` with `backend` attached
/// before the initial tick so fonts and scenes are registered onto the real backend.
pub(crate) fn build_story_with_backend(
    id: &str,
    items: usize,
    backend: Box<dyn forma_kernel::RenderBackend>,
) -> Result<(FrameEngine, NodeId), FormaError> {
    let mut engine = FrameEngine::new(Size {
        width: VIEWPORT_W,
        height: VIEWPORT_H,
    });
    engine.set_backend(backend);
    let root = build_story_on(&mut engine, id, items)?;
    let graph = ReactiveGraph::new();
    engine.tick(&graph, root)?;
    Ok((engine, root))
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
    let mut projector = CompactProjector::default();
    let initial = projector.snapshot_from(engine.tree(), engine.ax(), None, |node| {
        engine.hit_rect(node)
    });
    let current_gen = projector.current_gen();
    let (mode, body, reset_required, removed_count, node_count) = if config.since_gen > 0 {
        let delta = projector.delta_since(config.since_gen);
        let node_count = delta.nodes.len();
        let removed_count = delta.removed.len();
        let text = if delta.reset_required {
            if config.json {
                String::new()
            } else {
                format!(
                    "reset_required (since_gen={}, current_gen={})",
                    config.since_gen, delta.current_gen
                )
            }
        } else if delta.nodes.is_empty() && delta.removed.is_empty() {
            if config.json {
                String::new()
            } else {
                "no changes".into()
            }
        } else {
            CompactDiff {
                added: delta.nodes,
                removed: delta.removed,
                changed: Vec::new(),
            }
            .render()
        };
        (
            if config.watch { "watch" } else { "diff" },
            text,
            delta.reset_required,
            removed_count,
            node_count,
        )
    } else if config.diff || config.watch {
        // Never fabricate state mutations during inspect --diff.
        let projection = projector.snapshot_from(engine.tree(), engine.ax(), None, |node| {
            engine.hit_rect(node)
        });
        let text = projection
            .diff
            .map(|d| d.render())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "no changes".into());
        (
            if config.watch { "watch" } else { "diff" },
            text,
            false,
            0,
            engine.ax().len(),
        )
    } else {
        (
            "snapshot",
            initial.snapshot.render(),
            false,
            0,
            engine.ax().len(),
        )
    };
    if config.json {
        Ok(json!({
            "story": story_id,
            "mode": mode,
            "node_count": node_count,
            "removed_count": removed_count,
            "since_gen": config.since_gen,
            "current_gen": current_gen,
            "reset_required": reset_required,
            "output": body,
            "boundary": UI_STATE_BOUNDARY,
        })
        .to_string())
    } else {
        Ok(body)
    }
}

fn run_attached_inspect(config: &InspectConfig, target: &AttachTarget) -> Result<String, CliError> {
    let (mode, result) = if config.diff || config.watch || config.since_gen > 0 {
        let args = if config.since_gen > 0 {
            json!({ "diff": config.diff || config.watch, "since_gen": config.since_gen })
        } else {
            json!({ "diff": true })
        };
        let res = send_tool_call(target, TOOL_INSPECT_TREE, args)?;
        (if config.watch { "watch" } else { "diff" }, res)
    } else {
        let res = send_resource_read(target, "forma://tree/compact")?;
        ("snapshot", res)
    };
    let unwrapped = unwrap_tool_json(&result);
    let reset_required = unwrapped
        .get("reset_required")
        .or_else(|| result.get("reset_required"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let current_gen = unwrapped
        .get("current_gen")
        .or_else(|| result.get("current_gen"))
        .cloned()
        .unwrap_or(Value::Null);
    let text = if !config.json && reset_required {
        format!(
            "reset_required (since_gen={}, current_gen={current_gen})",
            config.since_gen
        )
    } else {
        extract_text(&result, &unwrapped, mode)
    };
    if config.json {
        Ok(json!({
            "mode": mode,
            "output": text,
            "diff": unwrapped.get("diff").cloned().unwrap_or(Value::Null),
            "since_gen": unwrapped
                .get("since_gen")
                .or_else(|| result.get("since_gen"))
                .cloned()
                .unwrap_or_else(|| json!(config.since_gen)),
            "current_gen": current_gen,
            "reset_required": reset_required,
            "removed_count": unwrapped
                .get("removed_count")
                .or_else(|| result.get("removed_count"))
                .cloned()
                .unwrap_or(Value::Null),
            "semantics_gen": unwrapped
                .get("semantics_gen")
                .or_else(|| result.get("semantics_gen"))
                .cloned()
                .unwrap_or(Value::Null),
            "frame_seq": unwrapped
                .get("frame_seq")
                .or_else(|| result.get("frame_seq"))
                .cloned()
                .unwrap_or(Value::Null),
            "boundary": UI_STATE_BOUNDARY,
        })
        .to_string())
    } else {
        Ok(text)
    }
}

fn extract_text(result: &Value, unwrapped: &Value, mode: &str) -> String {
    if let Some(s) = result
        .get("contents")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
    {
        return s.to_owned();
    }
    if let Some(s) = unwrapped.get("untrusted_text").and_then(Value::as_str) {
        return s.to_owned();
    }
    if let Some(s) = result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
    {
        return s.to_owned();
    }
    if mode == "snapshot"
        && let Some(s) = result.get("snapshot").and_then(Value::as_str)
    {
        return s.to_owned();
    }
    if let Some(s) = unwrapped
        .get("diff")
        .or_else(|| result.get("diff"))
        .and_then(Value::as_str)
    {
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

    #[cfg(unix)]
    #[test]
    fn inspect_diff_calls_real_inspect_tree_tool_without_mutating_target() {
        use std::io::{Read, Write};
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;
        use std::path::PathBuf;

        let sock_path = PathBuf::from(format!("/tmp/fc-insp-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).unwrap();
        std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let server = std::thread::spawn(move || {
            for idx in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                let req = loop {
                    let n = stream.read(&mut chunk).unwrap();
                    assert!(n > 0, "unexpected EOF on HTTP request {idx}");
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some((parsed, _)) = forma_ax::http::parse_request(&buf).unwrap() {
                        break parsed;
                    }
                };
                assert_eq!(req.method, "POST");
                assert_eq!(req.path, "/mcp");
                let rpc: Value = serde_json::from_slice(&req.body).unwrap();
                assert_eq!(rpc["jsonrpc"], "2.0");
                let result = if idx == 0 {
                    assert_eq!(rpc["method"], "initialize");
                    json!({ "protocolVersion": "2025-03-26" })
                } else {
                    assert_eq!(rpc["method"], "tools/call");
                    assert_eq!(rpc["params"]["name"], TOOL_INSPECT_TREE);
                    assert_eq!(rpc["params"]["arguments"]["diff"], true);
                    assert_eq!(rpc["params"]["arguments"]["since_gen"], 3);
                    let envelope = json!({
                        "untrusted_text": "+ @e9: { role: button, name: \"Applied\" }\n",
                        "diff": true,
                        "node_count": 1,
                        "removed_count": 0,
                        "current_gen": 4,
                        "since_gen": 3,
                        "reset_required": false,
                        "truncated": false,
                        "token_estimate": 10,
                        "boundary": UI_STATE_BOUNDARY,
                    })
                    .to_string();
                    json!({
                        "content": [{ "type": "text", "text": envelope }],
                        "isError": false
                    })
                };
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": rpc["id"],
                    "result": result,
                });
                let resp = forma_ax::http::response("200 OK", reply.to_string().as_bytes());
                stream.write_all(&resp).unwrap();
                stream.flush().unwrap();
            }
        });

        let out = run_inspect(&InspectConfig {
            target: AttachTarget::UnixSocket {
                path: sock_path.clone(),
                token: None,
            },
            diff: true,
            since_gen: 3,
            json: true,
            max_nodes: 40,
            watch: false,
        })
        .unwrap();
        let _ = std::fs::remove_file(&sock_path);
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["mode"], "diff");
        assert_eq!(parsed["diff"], true);
        assert_eq!(parsed["since_gen"], 3);
        assert_eq!(parsed["current_gen"], 4);
        assert_eq!(parsed["reset_required"], false);
        assert_eq!(parsed["removed_count"], 0);
        assert!(parsed["output"].as_str().unwrap().contains("Applied"));
        assert!(!out.contains("checked"), "{out}");
        server.join().unwrap();
    }

    #[test]
    fn story_inspect_since_gen_future_sets_reset_required() {
        let out = run_inspect(&InspectConfig {
            target: AttachTarget::Story {
                id: "list".into(),
                driver: None,
            },
            since_gen: 99,
            json: true,
            max_nodes: 4,
            ..InspectConfig::default()
        })
        .unwrap();
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["since_gen"], 99);
        assert_eq!(parsed["current_gen"], 1);
        assert_eq!(parsed["reset_required"], true);
        assert_eq!(parsed["node_count"], 0);
        assert_eq!(parsed["output"], "");

        let text = run_inspect(&InspectConfig {
            target: AttachTarget::Story {
                id: "list".into(),
                driver: None,
            },
            since_gen: 99,
            json: false,
            max_nodes: 4,
            ..InspectConfig::default()
        })
        .unwrap();
        assert!(text.contains("reset_required"), "{text}");
    }
}
