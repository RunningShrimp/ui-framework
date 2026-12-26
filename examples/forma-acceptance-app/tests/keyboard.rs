//! F5 全键盘可达(无头):Tab/Shift+Tab 焦点遍历、焦点环、EI-07 拦截。
//!
//! 从 `src/keyboard.rs` 迁出(SPEC-01-R4.3)。

#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_kernel::{EventType, InputSource, Key, NodeId, ReactiveGraph};
use forma_layout::{Point, Size};
use forma_render::CpuBackend;
use forma_runtime::{EngineInput, FrameEngine};
use forma_rust_dsl::prelude::*;

#[derive(Clone, Debug, Eq, PartialEq)]
struct FocusReport {
    visited: Vec<String>,
    cycle_len: usize,
    backward_first: String,
    destructive_blocked: u32,
    ring_rgba: [u8; 4],
}

fn key_down(key: Key, shift: bool) -> EngineInput {
    EngineInput {
        event_type: EventType::KeyDown,
        source: InputSource::Human,
        at: Point { x: 0.0, y: 0.0 },
        delta: 0.0,
        key: Some(key),
        shift,
    }
}

fn focus_name(engine: &FrameEngine) -> String {
    engine
        .focus()
        .and_then(|node| engine.ax().name(node).ok())
        .unwrap_or_default()
}

fn run_keyboard_scenario() -> Result<FocusReport, FormaError> {
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 800.0,
    });
    engine.set_backend(Box::new(CpuBackend::new(480, 800)));
    let root = engine.create_node();
    let view = Element::column(12.0)
        .push(RichEditor::new("变更详情", "初始说明"))
        .push(Button::new("保存"))
        .push(Button::new("回滚删除").destructive())
        .into();
    let mounted = mount(&mut engine, Some(root), &view)?;
    for sem in &mounted.semantics {
        engine.register_ax(sem.node, sem.role, &sem.name)?;
        engine.set_ax_states(sem.node, sem.states)?;
    }
    let graph = ReactiveGraph::new();

    let mut visited: Vec<String> = Vec::new();
    let mut cycle_len = 0usize;
    for _ in 0..16 {
        engine.tick_with_inputs(&graph, root, &[key_down(Key::Tab, false)])?;
        let name = focus_name(&engine);
        if visited.first().is_some_and(|first| *first == name) {
            cycle_len = visited.len();
            break;
        }
        visited.push(name);
    }

    engine.tick_with_inputs(&graph, root, &[key_down(Key::Tab, true)])?;
    let backward_first = focus_name(&engine);

    let rollback = find_by_name(&engine, root, "回滚删除").ok_or(FormaError::InvalidOperation {
        reason: "回滚按钮未挂载".to_owned(),
    })?;
    engine.set_focus(Some(rollback))?;
    let tick = engine.tick_with_inputs(&graph, root, &[key_down(Key::Enter, false)])?;
    let destructive_blocked = tick.blocked_actions;
    let ring_rgba = engine.focus_ring_color_for(rollback);

    Ok(FocusReport {
        visited,
        cycle_len,
        backward_first,
        destructive_blocked,
        ring_rgba,
    })
}

fn find_by_name(engine: &FrameEngine, from: NodeId, name: &str) -> Option<NodeId> {
    if engine.ax().name(from).is_ok_and(|got| got == name) {
        return Some(from);
    }
    for child in engine.tree().children(from).unwrap_or_default() {
        if let Some(found) = find_by_name(engine, child, name) {
            return Some(found);
        }
    }
    None
}

#[test]
fn tab_traversal_cycles_and_reverses_in_document_order() {
    let a = run_keyboard_scenario().unwrap();
    let b = run_keyboard_scenario().unwrap();
    assert_eq!(a, b);
    assert_eq!(a.visited, vec!["变更详情", "保存", "回滚删除"]);
    assert_eq!(a.cycle_len, 3);
    assert_eq!(a.backward_first, "回滚删除");
    assert_eq!(a.destructive_blocked, 1);
    assert_eq!(a.ring_rgba, [255, 255, 255, 255]);
}
