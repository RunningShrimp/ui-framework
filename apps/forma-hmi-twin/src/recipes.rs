//! Reused repository recipes (`recipes/charts`, `recipes/dashboard-kpi`, `recipes/ai-chat-stream`).

/// Pure-vector micro-charts (`Gauge`, `LevelMeter`, `RealtimeSparkline`, `WaveformView`, etc.).
#[allow(dead_code)]
#[path = "../../../recipes/charts/mod.rs"]
pub mod charts;

/// KPI & SCADA dashboard views (`StatCard`, `AlarmBanner`, `TopologyNode`, `PipelineGraph`).
#[allow(dead_code)]
#[path = "../../../recipes/dashboard-kpi/mod.rs"]
pub mod dashboard_kpi;

/// AI workspace & HITL views (`HitlApprovalCard`, `ToolCallCard`, etc.).
#[allow(dead_code)]
#[path = "../../../recipes/ai-chat-stream/mod.rs"]
pub mod ai_chat_stream;
