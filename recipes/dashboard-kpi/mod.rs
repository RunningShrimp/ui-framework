//! Enterprise KPI & SCADA Telemetry dashboard recipe (`ADR-021`).
//!
//! Feature slice: {{SLICE}}
//!
//! Combines `StatCard` (admin/BI) with `AlarmBanner`, `TopologyNode`, and
//! `PipelineGraph` (IoT/SCADA).

pub mod state;
pub mod view;

pub use state::DashboardKpiState;
pub use view::{AlarmBanner, PipelineGraph, StatCard, TopologyNode};
