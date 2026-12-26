//! 无头确定性场景(E9-M1 F13):VirtualClock + CPU 渲染 + 固定脚本。
//!
//! 从 `src/headless.rs` 迁出(SPEC-01-R4.3)。

#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_acceptance_app::actions::{RiskPolicy, Workbench};
use forma_acceptance_app::workbench::{LIST_TOTAL, WorkbenchViewModel, build_workbench};
use forma_ax::journal::sha256_hex;
use forma_kernel::{InputSource, ReactiveGraph, VirtualClock};
use forma_layout::Size;
use forma_render::CpuBackend;
use forma_runtime::FrameEngine;
use forma_rust_dsl::prelude::*;

#[derive(Clone, Debug, Eq, PartialEq)]
struct ScenarioReport {
    rgba_sha256: String,
    node_count: usize,
    audit_count: usize,
    final_tick_ns: u64,
    change_count: usize,
}

fn run_scenario(scroll_offset_px: f32) -> Result<ScenarioReport, FormaError> {
    let mut workbench = Workbench::new(LIST_TOTAL, None)?;
    let clock = VirtualClock::new(0);

    let step = 1_000_000u64;
    workbench.run(
        RiskPolicy::TOOL_APPROVE,
        &serde_json::json!({ "id": 0 }),
        None,
        clock.advance_ns(step),
    )?;
    workbench.run(
        RiskPolicy::TOOL_REJECT,
        &serde_json::json!({ "id": 1 }),
        None,
        clock.advance_ns(step),
    )?;
    let request = workbench.request_destructive()?;
    clock.advance_ns(step);
    let proof = workbench.confirm_destructive(request, InputSource::Human, clock.now_ns())?;
    // 合法状态机:仅 Approved/Rejected 可进入 RolledBack(先批准的 #0 经 HITL 清除)。
    workbench.run(
        RiskPolicy::TOOL_ROLLBACK_PURGE,
        &serde_json::json!({ "id": 0 }),
        Some(&proof),
        clock.advance_ns(step),
    )?;

    let mut view_model = WorkbenchViewModel::new(
        "变更审批与故障处置工作台",
        format!(
            "待审批 {} · 迁移 {}",
            workbench.pending_len(),
            workbench.store().changes().len()
        ),
    );
    view_model.toggle_select(3);
    view_model.audit_rows = workbench.audit_rows();
    view_model.list_scroll_px = scroll_offset_px;

    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 800.0,
    });
    engine.set_backend(Box::new(CpuBackend::new(480, 800)));
    let root = engine.create_node();
    let view = build_workbench(&view_model);
    let mounted = mount(&mut engine, Some(root), &view)?;
    for sem in &mounted.semantics {
        engine.register_ax(sem.node, sem.role, &sem.name)?;
        engine.set_ax_states(sem.node, sem.states)?;
    }
    let graph = ReactiveGraph::new();
    engine.tick(&graph, mounted.root)?;
    let buffer = engine.capture_rgba()?;
    Ok(ScenarioReport {
        rgba_sha256: sha256_hex(&buffer.rgba),
        node_count: engine.ax().len(),
        audit_count: workbench.audit_records().len(),
        final_tick_ns: clock.now_ns(),
        change_count: workbench.store().changes().len(),
    })
}

#[test]
fn two_runs_produce_identical_hashes_and_ticks() {
    let a = run_scenario(0.0).unwrap();
    let b = run_scenario(0.0).unwrap();
    assert_eq!(a, b);
    assert_eq!(a.audit_count, 3);
    assert_eq!(a.change_count, 3);
    assert_eq!(a.final_tick_ns, 4_000_000);
}

#[test]
fn scrolled_scenario_node_count_stays_bounded() {
    let report = run_scenario(4_000.0).unwrap();
    assert!(
        report.node_count < 200,
        "10k 行场景节点数 {} 超界",
        report.node_count,
    );
}
