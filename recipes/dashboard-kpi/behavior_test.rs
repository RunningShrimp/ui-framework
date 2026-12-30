//! Behavior tests for the {{SLICE}} KPI & SCADA telemetry dashboard recipe.

#![allow(clippy::unwrap_used, clippy::expect_used)]

// When ejected to `tests/{{SLICE}}_behavior.rs`, replace `#[path = "mod.rs"]`
// with `#[path = "../src/features/{{SLICE}}/mod.rs"]` (or replace `mod recipe;`
// with `use <your_crate>::features::{{SLICE}} as recipe;`).
#[allow(dead_code, unused_imports)]
#[path = "mod.rs"]
mod recipe;
use forma_kernel::{ReactiveGraph, Role};
use forma_layout::Size;
use forma_runtime::FrameEngine;
use forma_rust_dsl::prelude::{BadgeTone, Element, View, mount, sync_semantics};
use recipe::state::DashboardKpiState;
use recipe::view::{AlarmBanner, PipelineGraph, StatCard, TopologyNode};

#[test]
fn dashboard_alarm_state_toggles_ack_and_mute() {
    let mut state = DashboardKpiState::new();
    assert!(!state.alarm_acknowledged);
    assert!(!state.alarm_muted);
    state.toggle_ack();
    state.toggle_mute();
    assert!(state.alarm_acknowledged);
    assert!(state.alarm_muted);
}

#[test]
fn dashboard_kpi_and_topology_mount_semantic_views() {
    let view: View = Element::column(8.0)
        .push(
            StatCard::new("MRR", "$128.4K", "+12.4%", BadgeTone::Success)
                .footer("vs. last 30 days")
                .min_width(180.0),
        )
        .push(
            AlarmBanner::new(BadgeTone::Danger, "ALM-402", "Valve overheating", "alm402")
                .acknowledged(false)
                .muted(false),
        )
        .push(PipelineGraph::new(
            "SCADA Topology",
            vec![
                TopologyNode::new("PLC-01", "1.2ms ok", BadgeTone::Success),
                TopologyNode::new("Valve-3", "ALM-402", BadgeTone::Danger),
            ],
        ))
        .into();

    let mut engine = FrameEngine::new(Size {
        width: 800.0,
        height: 600.0,
    });
    let graph = ReactiveGraph::new();
    let mounted = mount(&mut engine, None, &view).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&graph, mounted.root).unwrap();

    let names: Vec<String> = mounted.semantics.iter().map(|s| s.name.clone()).collect();
    assert!(names.iter().any(|n| n.contains("MRR")));
    assert!(names.iter().any(|n| n.contains("ALM-402")));
    assert!(names.iter().any(|n| n.contains("SCADA Topology")));
    assert!(
        mounted.semantics.iter().any(|s| s.role == Role::Alert),
        "expected AlarmBanner to expose Role::Alert"
    );
}
