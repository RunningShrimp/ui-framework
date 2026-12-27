# {{SLICE}} (`dashboard-kpi`)

Ejectable Tier-3 KPI & SCADA telemetry recipe installed via `forma add dashboard-kpi`.

## Exports

- `DashboardKpiState`: acknowledge/mute flags for telemetry alarms.
- `StatCard`: KPI metric card with headline value, trend badge, and optional footer.
- `AlarmBanner`: `Role::Alert` high-contrast alarm banner with Ack/Mute actions.
- `TopologyNode`, `PipelineGraph`: directed stage graph joined by vector edges.

## Wiring

Compose `StatCard` entries in a responsive row above `AlarmBanner` and `PipelineGraph`.
Bind `{prefix}:ack` and `{prefix}:mute` actions to `DashboardKpiState::toggle_ack` / `toggle_mute`.
