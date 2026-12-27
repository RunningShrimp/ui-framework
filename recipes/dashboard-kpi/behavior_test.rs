//! Behavior tests for the {{SLICE}} KPI & SCADA telemetry dashboard recipe.

#![allow(clippy::unwrap_used, clippy::expect_used)]

// When ejected to `tests/{{SLICE}}_behavior.rs`, replace `super::` with
// `use <your_crate>::features::{{SLICE}}::{state, view};`.
use super::state::DashboardKpiState;
use super::view::{AlarmBanner, PipelineGraph, StatCard, TopologyNode};
use forma_rust_dsl::prelude::{BadgeTone, View};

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
fn dashboard_kpi_and_topology_build_views() {
    let _card = View::from(
        StatCard::new("MRR", "$128.4K", "+12.4%", BadgeTone::Success)
            .footer("vs. last 30 days")
            .min_width(180.0),
    );
    let _banner = View::from(
        AlarmBanner::new(BadgeTone::Danger, "ALM-402", "Valve overheating", "alm402")
            .acknowledged(false)
            .muted(false),
    );
    let _graph = View::from(PipelineGraph::new(
        "SCADA Topology",
        vec![
            TopologyNode::new("PLC-01", "1.2ms ok", BadgeTone::Success),
            TopologyNode::new("Valve-3", "ALM-402", BadgeTone::Danger),
        ],
    ));
}
