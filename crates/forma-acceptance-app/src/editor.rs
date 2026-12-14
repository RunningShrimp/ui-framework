//! F2 详情编辑区(无头):IME 组合输入、撤销重做、光标定位。
//!
//! 出处:验收计划 §3 F2;core-engine 文本栈 M8.2–M8.4。真机输入法
//! (中日韩各一)属运行级验证,归 E10/阶段四;本模块不冒充运行证据。

use forma_engine::{EngineInput, FrameEngine};
use forma_kernel::{EventType, InputSource, Key, NodeId, ReactiveGraph};
use forma_layout::{Point, Size};
use forma_render::CpuBackend;
use forma_rust_dsl::prelude::*;

/// 一次编辑场景的确定性产物。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EditorReport {
    /// IME 提交后的全文(预编辑区间替换为最终文本)。
    pub committed: String,
    /// 组合链(begin→update→update)是否全程被引擎接受。
    pub preedit_applied: bool,
    /// 撤销后的全文(回到组合前内容)。
    pub undo_restored: String,
    /// 重做后的全文(提交结果重放)。
    pub redo_reapplied: String,
    /// Home 置光标到行首后插入的探测结果(前缀插入证明)。
    pub home_probe: String,
}

fn content_of(engine: &FrameEngine, leaf: NodeId) -> String {
    engine
        .leaf_texts
        .get(&leaf)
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

/// 挂载「变更详情」多行编辑器,聚焦后跑 IME 提交 → 撤销 → 重做 →
/// Home 光标探测。零随机、零真实时钟,两次运行结果逐字段相等。
///
/// # Errors
/// 挂载或帧驱动失败时返回错误。
pub fn run_editor_scenario() -> Result<EditorReport, FormaError> {
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 800.0,
    });
    engine.backend = Box::new(CpuBackend::new(480, 800));
    let root = engine.tree.create_node();
    let view = Element::column(12.0)
        .push(RichEditor::new("变更详情", "初始说明"))
        .push(Button::new("保存"))
        .into();
    let mounted = mount(&mut engine, Some(root), &view)?;
    for sem in &mounted.semantics {
        engine.ax.register(sem.node, sem.role, &sem.name)?;
        engine.ax.update_states(sem.node, sem.states)?;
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
        .tree
        .children(container)?
        .first()
        .ok_or(FormaError::InvalidOperation {
            reason: "编辑叶缺失".to_owned(),
        })?;
    engine.ax.set_focus(Some(container))?;

    // IME 组合(M8.4):预编辑替换光标区,提交为单个撤销步。
    let preedit_applied = engine.begin_composition_to_focus()
        && engine.update_composition_to_focus("nihao")
        && engine.update_composition_to_focus("你好");
    let committed = if engine.commit_composition_to_focus("你好") {
        content_of(&engine, leaf)
    } else {
        String::new()
    };
    // 撤销/重做按叶句柄直调:undo/redo *_to_focus 不经 text_edit_target
    // 解析,容器焦点下会落空(engine M8.3 口径);宿主持有叶句柄场景如实直调。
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

    // 光标探针:Home 置光标行首,插入探测字符应落在前缀。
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

/// 取消组合:预编辑不留内容、不产生撤销步(M8.4)。
///
/// # Errors
/// 挂载失败时返回错误。
pub fn run_cancel_probe() -> Result<(String, bool), FormaError> {
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 800.0,
    });
    engine.backend = Box::new(CpuBackend::new(480, 800));
    let root = engine.tree.create_node();
    let view: View = RichEditor::new("变更详情", "初始说明").into();
    let mounted = mount(&mut engine, Some(root), &view)?;
    for sem in &mounted.semantics {
        engine.ax.register(sem.node, sem.role, &sem.name)?;
        engine.ax.update_states(sem.node, sem.states)?;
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
        .tree
        .children(container)?
        .first()
        .ok_or(FormaError::InvalidOperation {
            reason: "编辑叶缺失".to_owned(),
        })?;
    engine.ax.set_focus(Some(container))?;
    let _ = engine.begin_composition_to_focus();
    let _ = engine.update_composition_to_focus("你好");
    let cancelled = engine.cancel_composition_to_focus();
    Ok((
        content_of(&engine, leaf),
        cancelled && !engine.can_undo_text(leaf),
    ))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn ime_commit_undo_redo_is_deterministic() {
        let a = run_editor_scenario().unwrap();
        let b = run_editor_scenario().unwrap();
        assert_eq!(a, b, "编辑场景必须逐字段可复现");
        assert!(a.preedit_applied);
        assert_eq!(a.committed, "你好初始说明");
        assert_eq!(a.undo_restored, "初始说明");
        assert_eq!(a.redo_reapplied, "你好初始说明");
        assert_eq!(a.home_probe, "※你好初始说明");
    }

    #[test]
    fn cancel_discards_preedit_without_history() {
        let (content, clean) = run_cancel_probe().unwrap();
        assert_eq!(content, "初始说明", "取消组合必须还原组合前内容");
        assert!(clean, "取消组合不应产生撤销步");
    }
}
