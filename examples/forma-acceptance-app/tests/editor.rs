//! F2 详情编辑区(无头):IME 组合输入、撤销重做、光标定位。
//!
//! 从 `src/editor.rs` 迁出(SPEC-01-R4.3)。

#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_kernel::{EventType, InputSource, Key, NodeId, ReactiveGraph};
use forma_layout::{Point, Size};
use forma_render::CpuBackend;
use forma_runtime::{EngineInput, FrameEngine};
use forma_rust_dsl::prelude::*;

#[derive(Clone, Debug, Eq, PartialEq)]
struct EditorReport {
    committed: String,
    preedit_applied: bool,
    undo_restored: String,
    redo_reapplied: String,
    home_probe: String,
}

fn content_of(engine: &FrameEngine, leaf: NodeId) -> String {
    engine
        .leaf_text(leaf)
        .map(|leaf| leaf.content.clone())
        .unwrap_or_default()
}

fn key_down(key: Key) -> EngineInput {
    EngineInput {
        event_type: EventType::KeyDown,
        source: InputSource::Human,
        at: Point { x: 0.0, y: 0.0 },
        delta: 0.0,
        key: Some(key),
        shift: false,
    }
}

fn run_editor_scenario() -> Result<EditorReport, FormaError> {
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 800.0,
    });
    engine.set_backend(Box::new(CpuBackend::new(480, 800)));
    let root = engine.create_node();
    let view = Element::column(12.0)
        .push(RichEditor::new("变更详情", "初始说明"))
        .push(Button::new("保存"))
        .into();
    let mounted = mount(&mut engine, Some(root), &view)?;
    for sem in &mounted.semantics {
        engine.register_ax(sem.node, sem.role, &sem.name)?;
        engine.set_ax_states(sem.node, sem.states)?;
    }
    let container = mounted
        .semantics
        .iter()
        .find(|sem| sem.name == "变更详情")
        .map(|sem| sem.node)
        .ok_or(FormaError::InvalidOperation {
            reason: "编辑器未挂载".to_owned(),
        })?;
    let leaf = *engine
        .tree()
        .children(container)?
        .first()
        .ok_or(FormaError::InvalidOperation {
            reason: "编辑叶缺失".to_owned(),
        })?;
    engine.set_focus(Some(container))?;

    let preedit_applied = engine.begin_composition_to_focus()
        && engine.update_composition_to_focus("nihao")
        && engine.update_composition_to_focus("你好");
    let committed = if engine.commit_composition_to_focus("你好") {
        content_of(&engine, leaf)
    } else {
        String::new()
    };
    let undo_restored = if engine.undo_text(leaf) {
        content_of(&engine, leaf)
    } else {
        String::new()
    };
    let redo_reapplied = if engine.redo_text(leaf) {
        content_of(&engine, leaf)
    } else {
        String::new()
    };

    let graph = ReactiveGraph::new();
    engine.tick_with_inputs(&graph, root, &[key_down(Key::Home)])?;
    engine.insert_text_to_focus("※");
    let home_probe = content_of(&engine, leaf);

    Ok(EditorReport {
        committed,
        preedit_applied,
        undo_restored,
        redo_reapplied,
        home_probe,
    })
}

fn run_cancel_probe() -> Result<(String, bool), FormaError> {
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 800.0,
    });
    engine.set_backend(Box::new(CpuBackend::new(480, 800)));
    let root = engine.create_node();
    let view: View = RichEditor::new("变更详情", "初始说明").into();
    let mounted = mount(&mut engine, Some(root), &view)?;
    for sem in &mounted.semantics {
        engine.register_ax(sem.node, sem.role, &sem.name)?;
        engine.set_ax_states(sem.node, sem.states)?;
    }
    let container = mounted
        .semantics
        .iter()
        .find(|sem| sem.name == "变更详情")
        .map(|sem| sem.node)
        .ok_or(FormaError::InvalidOperation {
            reason: "编辑器未挂载".to_owned(),
        })?;
    let leaf = *engine
        .tree()
        .children(container)?
        .first()
        .ok_or(FormaError::InvalidOperation {
            reason: "编辑叶缺失".to_owned(),
        })?;
    engine.set_focus(Some(container))?;
    let _ = engine.begin_composition_to_focus();
    let _ = engine.update_composition_to_focus("你好");
    let cancelled = engine.cancel_composition_to_focus();
    Ok((
        content_of(&engine, leaf),
        cancelled && !engine.can_undo_text(leaf),
    ))
}

#[test]
fn ime_commit_undo_redo_is_deterministic() {
    let a = run_editor_scenario().unwrap();
    let b = run_editor_scenario().unwrap();
    assert_eq!(a, b);
    assert!(a.preedit_applied);
    assert_eq!(a.committed, "你好初始说明");
    assert_eq!(a.undo_restored, "初始说明");
    assert_eq!(a.redo_reapplied, "你好初始说明");
    assert_eq!(a.home_probe, "※你好初始说明");
}

#[test]
fn cancel_discards_preedit_without_history() {
    let (content, clean) = run_cancel_probe().unwrap();
    assert_eq!(content, "初始说明");
    assert!(clean);
}
