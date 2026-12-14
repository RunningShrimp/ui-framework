//! 无头确定性场景(E9-M1 F13):VirtualClock + CPU 渲染 + 固定脚本 →
//! 同一二进制输入恒同一输出,供无显示器 CI 复现(验收计划 §3 F13)。

use forma_ax::journal::sha256_hex;
use forma_engine::FrameEngine;
use forma_kernel::{InputSource, ReactiveGraph, VirtualClock};
use forma_layout::Size;
use forma_render::CpuBackend;
use forma_rust_dsl::prelude::*;

use crate::actions::{TOOL_APPROVE, TOOL_REJECT, TOOL_ROLLBACK_DELETE, Workbench};
use crate::workbench::{LIST_TOTAL, WorkbenchModel, build_workbench};

/// 一次无头场景的确定性产物。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScenarioReport {
    /// 渲染帧 RGBA 的 sha256(十六进制)。
    pub rgba_sha256: String,
    /// 语义树节点数(虚拟化有界性证据)。
    pub node_count: usize,
    /// 治理审计记录数。
    pub audit_count: usize,
    /// 终态虚拟时钟刻度(ns)。
    pub final_tick_ns: u64,
    /// 状态迁移条数。
    pub change_count: usize,
}

/// 跑固定脚本:批准 #0 → 驳回 #1 → 回滚 #2(人工审批)→ 选中 #3,
/// 然后以指定列表滚动偏移渲染一帧。零随机、零真实时钟。
///
/// # Errors
/// 治理门拒绝(脚本为合法序列,不应发生)或渲染失败时返回错误。
pub fn run_scenario(scroll_offset_px: f32) -> Result<ScenarioReport, FormaError> {
    let mut workbench = Workbench::new(LIST_TOTAL, None)?;
    let clock = VirtualClock::new(0);

    let step = 1_000_000u64;
    workbench.run(
        TOOL_APPROVE,
        &serde_json::json!({ "id": 0 }),
        None,
        clock.advance_ns(step),
    )?;
    workbench.run(
        TOOL_REJECT,
        &serde_json::json!({ "id": 1 }),
        None,
        clock.advance_ns(step),
    )?;
    let request = workbench.request_destructive()?;
    clock.advance_ns(step);
    let proof = workbench.confirm_destructive(request, InputSource::Human, clock.now_ns())?;
    workbench.run(
        TOOL_ROLLBACK_DELETE,
        &serde_json::json!({ "id": 2 }),
        Some(&proof),
        clock.advance_ns(step),
    )?;
    workbench.store_mut().toggle_select(3);

    let audit_rows = workbench.audit_rows();
    let status = format!(
        "待审批 {} · 迁移 {}",
        workbench.pending_len(),
        workbench.store().changes().len()
    );
    let model = WorkbenchModel {
        heading: "变更审批与故障处置工作台",
        status: &status,
        selected: workbench.store().selected(),
        audit_rows: &audit_rows,
        list_scroll_px: scroll_offset_px,
    };

    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 800.0,
    });
    engine.backend = Box::new(CpuBackend::new(480, 800));
    let root = engine.tree.create_node();
    let view = build_workbench(model);
    let mounted = mount(&mut engine, Some(root), &view)?;
    for sem in &mounted.semantics {
        engine.ax.register(sem.node, sem.role, &sem.name)?;
        engine.ax.update_states(sem.node, sem.states)?;
    }
    let graph = ReactiveGraph::new();
    engine.tick(&graph, mounted.root)?;
    let buffer = engine.capture_rgba()?;
    Ok(ScenarioReport {
        rgba_sha256: sha256_hex(&buffer.rgba),
        node_count: engine.ax.len(),
        audit_count: workbench.audit_records().len(),
        final_tick_ns: clock.now_ns(),
        change_count: workbench.store().changes().len(),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn two_runs_produce_identical_hashes_and_ticks() {
        let a = run_scenario(0.0).unwrap();
        let b = run_scenario(0.0).unwrap();
        assert_eq!(a, b, "无头场景必须逐字段可复现");
        assert_eq!(a.audit_count, 3);
        assert_eq!(a.change_count, 3);
        assert_eq!(a.final_tick_ns, 4_000_000);
    }

    #[test]
    fn scrolled_scenario_node_count_stays_bounded() {
        let report = run_scenario(4_000.0).unwrap();
        // 10k 行列表 + 工具栏 + 审计区,语义树仍必须有界(虚拟化)。
        assert!(
            report.node_count < 200,
            "10k 行场景节点数 {} 超界",
            report.node_count,
        );
    }
}
