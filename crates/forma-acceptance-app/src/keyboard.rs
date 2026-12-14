//! F5 全键盘可达(无头):Tab/Shift+Tab 焦点遍历、焦点环、EI-07 拦截。
//!
//! 出处:验收计划 §3 F5;core-engine M6 键盘语义与 EI-07。真机键盘 E2E
//! 属运行级验证,归 E10/阶段四。

use forma_engine::{EngineInput, FrameEngine};
use forma_kernel::{EventType, InputSource, Key, NodeId, ReactiveGraph};
use forma_layout::{Point, Size};
use forma_render::CpuBackend;
use forma_rust_dsl::prelude::*;

/// 一次键盘场景的确定性产物。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FocusReport {
    /// Tab 依次访问的焦点名(首个循环闭合前的序列)。
    pub visited: Vec<String>,
    /// 焦点环长度(可聚焦节点数)。
    pub cycle_len: usize,
    /// 从环首 Shift+Tab 一步回退到的焦点名(应为环尾)。
    pub backward_first: String,
    /// Enter 落破坏性按钮被 EI-07 拦截的次数。
    pub destructive_blocked: u32,
    /// 破坏性按钮的焦点环色(令牌解析)。
    pub ring_rgba: [u8; 4],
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
        .ax
        .focus()
        .and_then(|node| engine.ax.name(node).ok())
        .unwrap_or_default()
}

/// 挂载详情编辑区(多行编辑 + 保存 + 破坏性回滚),跑 Tab 循环、
/// Shift+Tab 反向、EI-07 Enter 拦截与焦点环取色。
///
/// # Errors
/// 挂载或帧驱动失败时返回错误。
pub fn run_keyboard_scenario() -> Result<FocusReport, FormaError> {
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 800.0,
    });
    engine.backend = Box::new(CpuBackend::new(480, 800));
    let root = engine.tree.create_node();
    let view = Element::column(12.0)
        .push(RichEditor::new("变更详情", "初始说明"))
        .push(Button::new("保存"))
        .push(Button::new("回滚删除").destructive())
        .into();
    let mounted = mount(&mut engine, Some(root), &view)?;
    for sem in &mounted.semantics {
        engine.ax.register(sem.node, sem.role, &sem.name)?;
        engine.ax.update_states(sem.node, sem.states)?;
    }
    let graph = ReactiveGraph::new();

    // Tab 遍历:文档序聚焦环,闭合即停(M6)。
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

    // Shift+Tab:从环首反向一步到环尾。
    engine.tick_with_inputs(&graph, root, &[key_down(Key::Tab, true)])?;
    let backward_first = focus_name(&engine);

    // EI-07:Enter 落破坏性按钮必须被拦截并计数。
    let rollback = find_by_name(&engine, root, "回滚删除").ok_or(FormaError::InvalidOperation {
        reason: "回滚按钮未挂载".to_owned(),
    })?;
    engine.ax.set_focus(Some(rollback))?;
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
    if engine.ax.name(from).is_ok_and(|got| got == name) {
        return Some(from);
    }
    for child in engine.tree.children(from).unwrap_or_default() {
        if let Some(found) = find_by_name(engine, child, name) {
            return Some(found);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn tab_traversal_cycles_and_reverses_in_document_order() {
        let a = run_keyboard_scenario().unwrap();
        let b = run_keyboard_scenario().unwrap();
        assert_eq!(a, b, "键盘场景必须逐字段可复现");
        assert_eq!(
            a.visited,
            vec!["变更详情", "保存", "回滚删除"],
            "Tab 必须按文档序走完三个可聚焦节点"
        );
        assert_eq!(a.cycle_len, 3);
        assert_eq!(a.backward_first, "回滚删除", "Shift+Tab 从环首回环尾");
        assert_eq!(a.destructive_blocked, 1, "EI-07:破坏性 Enter 必须被拦截");
        assert_eq!(
            a.ring_rgba,
            [255, 255, 255, 255],
            "焦点环经解析令牌按按钮底色取白环(EI-04,确定性)"
        );
    }
}
