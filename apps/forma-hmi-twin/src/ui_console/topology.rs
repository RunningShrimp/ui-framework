//! Console left zone: `PipelineGraph` topology and `AlarmBanner` stack (`HT-FD1`, `HT-FD2`).

use forma_kernel::{ColorRole, Role};
use forma_rust_dsl::prelude::{BadgeTone, Card, Direction, Element, Text, View};

use crate::domain::{AlarmSeverity, DeviceMode, TwinState};
use crate::recipes::dashboard_kpi::{AlarmBanner, PipelineGraph, TopologyNode};

/// Builds the topology & active alarms panel reusing `recipes/dashboard-kpi`.
#[must_use]
pub fn build_topology_panel(twin: &TwinState) -> View {
    let mode = twin.mode();
    let drive_tone = match mode {
        DeviceMode::Normal => BadgeTone::Success,
        DeviceMode::Degraded => BadgeTone::Warning,
        DeviceMode::InterlockLocked | DeviceMode::EmergencyStop => BadgeTone::Danger,
    };
    let latest_temp = twin.telemetry.latest().map_or(0.0, |s| s.temp_c);
    let latest_rpm = twin.telemetry.latest().map_or(0.0, |s| s.motor_rpm);
    let zone_tone = if latest_temp > twin.params.temp_limit_c {
        BadgeTone::Danger
    } else if latest_temp > twin.params.temp_limit_c * 0.9 {
        BadgeTone::Warning
    } else {
        BadgeTone::Success
    };

    let graph = PipelineGraph::new(
        "Edge Plant Topology",
        vec![
            TopologyNode::new("PSU-24V", "24.1V ok", BadgeTone::Success),
            TopologyNode::new("Drive-01", mode.label(), drive_tone),
            TopologyNode::new(&twin.selected_zone, format!("{latest_temp:.1}C"), zone_tone),
            TopologyNode::new("Motor-1", format!("{latest_rpm:.0} rpm"), drive_tone),
        ],
    );

    let mut col = Element::new(Role::Generic, "Topology & Alarms Zone")
        .direction(Direction::Column)
        .with_gap(10.0)
        .width(280.0)
        .push(
            Card::new("Pipeline Topology")
                .push(
                    Text::caption("PSU -> Drive -> Zone-A -> Motor-1")
                        .color_role(ColorRole::TextMuted),
                )
                .push(graph),
        );

    let alarms = twin.alarms.active();
    if alarms.is_empty() {
        col = col.push(
            Card::new("Active Alarms")
                .push(Text::caption("[OK] No active SCADA alarms").color_role(ColorRole::Success)),
        );
    } else {
        for alarm in alarms.iter().take(4) {
            let tone = match alarm.severity {
                AlarmSeverity::Info => BadgeTone::Info,
                AlarmSeverity::Warn => BadgeTone::Warning,
                AlarmSeverity::Critical | AlarmSeverity::EStop => BadgeTone::Danger,
            };
            let banner = AlarmBanner::new(
                tone,
                format!("{} {}", alarm.severity.icon_glyph(), alarm.code),
                &alarm.message,
                format!("alarm:{}", alarm.id),
            )
            .acknowledged(alarm.acknowledged)
            .muted(alarm.silenced);
            col = col.push(banner);
        }
    }

    View::Element(col)
}
