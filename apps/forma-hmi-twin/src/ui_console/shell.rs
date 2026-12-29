//! 4-zone companion console shell (macOS / Linux / Windows / HarmonyOS PC `2in1`, `HT-FD4`).

use std::sync::Arc;

use forma_design::{ColorScheme, ContrastMode, Platform, Theme};
use forma_kernel::{ColorRole, FormaError, ReactiveGraph, Role};
use forma_runtime::Size;
use forma_rust_dsl::prelude::{
    Badge, BadgeTone, Direction, Element, FrameEngine, Mounted, StatusBar, Text, ToolBar,
    ToolBarItem, View, mount, sync_mounted,
};
use forma_rust_dsl::{Align, Justify};

use crate::domain::{CalibrationCoordinator, DEFAULT_ROUTE, DeviceMode, TwinState};
use crate::recipes::ai_chat_stream::HitlApprovalCard;

use super::charts::build_charts_panel;
use super::hitl_remote::build_hitl_remote_panel;
use super::topology::build_topology_panel;

/// Companion console target viewport width (dp).
pub const CONSOLE_WIDTH_DP: f32 = 1280.0;
/// Companion console target viewport height (dp).
pub const CONSOLE_HEIGHT_DP: f32 = 800.0;

/// Companion console UI state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsoleShellState {
    /// Active whitelisted `FHMC` route.
    pub route: String,
    /// Whether live sync is disconnected (shows non-blocking `Local Autonomous`).
    pub offline: bool,
    /// Simulated drift measurement in milliseconds.
    pub drift_ms: u32,
    /// Latest rejection notice from the 5-step safety pipeline.
    pub last_rejection: Option<String>,
}

impl Default for ConsoleShellState {
    fn default() -> Self {
        Self {
            route: DEFAULT_ROUTE.to_owned(),
            offline: false,
            drift_ms: 12,
            last_rejection: None,
        }
    }
}

/// Builds the default dark high-contrast console [`Theme`] targeting HarmonyOS PC `2in1`.
#[must_use]
pub fn console_theme() -> Theme {
    Theme::for_platform(
        Platform::HarmonyPc,
        ColorScheme::Dark,
        ContrastMode::Standard,
    )
}

/// Builds the 4-zone companion console view and returns all mounted HITL cards for shield arming.
#[must_use]
pub fn build_console_view(
    twin: &TwinState,
    coordinator: &CalibrationCoordinator,
    state: &ConsoleShellState,
) -> (View, Vec<HitlApprovalCard>) {
    let mode = twin.mode();
    let mode_tone = match mode {
        DeviceMode::Normal => BadgeTone::Success,
        DeviceMode::Degraded => BadgeTone::Warning,
        DeviceMode::InterlockLocked | DeviceMode::EmergencyStop => BadgeTone::Danger,
    };

    let toolbar = ToolBar::new("HMI Twin Console Toolbar")
        .group(vec![
            ToolBarItem::new("node", format!("Node: {}", twin.node_id)),
            ToolBarItem::new(
                "sync",
                if state.offline {
                    "Sync: Local Autonomous"
                } else {
                    "Sync: Live"
                },
            ),
        ])
        .group(vec![
            ToolBarItem::new("route", format!("Route: {}", state.route)).action("console:continue"),
            ToolBarItem::new("mcp", "MCP").action("console:mcp_status"),
        ]);

    let header = Element::new(Role::Generic, "Console Top Bar")
        .direction(Direction::Row)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .with_gap(10.0)
        .padding_xy(12.0, 8.0)
        .fill_role(ColorRole::Surface)
        .border_role(1.0, ColorRole::Border)
        .push(toolbar)
        .push(
            Element::row(8.0)
                .align(Align::Center)
                .push(Badge::new(format!("Interlock: {}", mode.label())).tone(mode_tone))
                .push(Badge::new("onContinue FHMC").tone(BadgeTone::Info)),
        );

    let (hitl_view, hitl_cards) =
        build_hitl_remote_panel(coordinator, mode, state.last_rejection.as_deref());

    let main_zones = Element::new(Role::Generic, "Console Four-Zone Workspace")
        .direction(Direction::Row)
        .with_gap(12.0)
        .padding(12.0)
        .flex_grow(1.0)
        .push(build_topology_panel(twin))
        .push(build_charts_panel(twin))
        .push(hitl_view);

    let tail_short = coordinator.tail_hash().get(..10).unwrap_or("0000000000");
    let status = StatusBar::new("Console Status Bar")
        .leading(Text::caption(format!("Mode: {}", mode.label())).color_role(ColorRole::Text))
        .leading(
            Text::caption(format!("Drift {}ms", state.drift_ms)).color_role(ColorRole::TextMuted),
        )
        .trailing(
            Text::caption(format!("Audit SHA-256:{tail_short}")).color_role(ColorRole::TextMuted),
        )
        .trailing(Text::caption("MIT OR Apache-2.0").color_role(ColorRole::TextMuted));

    let root = View::Element(
        Element::new(Role::Generic, "Forma-HMI-Twin Console")
            .width(CONSOLE_WIDTH_DP)
            .height(CONSOLE_HEIGHT_DP)
            .direction(Direction::Column)
            .justify(Justify::SpaceBetween)
            .fill_role(ColorRole::Background)
            .push(header)
            .push(main_zones)
            .push(
                Element::row(8.0)
                    .padding_xy(12.0, 4.0)
                    .fill_role(ColorRole::Surface)
                    .border_role(1.0, ColorRole::Border)
                    .push(Text::caption("Forma-HMI-Twin").color_role(ColorRole::TextMuted))
                    .push(status),
            ),
    );
    (root, hitl_cards)
}

/// Mounts the console view into a `FrameEngine`, ticks once, and arms kernel approval shields
/// for every active [`HitlApprovalCard`] so synthetic `InputSource::Agent` clicks are blocked.
///
/// # Errors
/// Returns [`FormaError`] if mounting, semantic sync, or the initial frame tick fails.
pub fn mount_console_with_shield(
    twin: &TwinState,
    coordinator: &CalibrationCoordinator,
    state: &ConsoleShellState,
) -> Result<(FrameEngine, Mounted, usize), FormaError> {
    let (view, hitl_cards) = build_console_view(twin, coordinator, state);
    let mut engine = FrameEngine::new(Size {
        width: CONSOLE_WIDTH_DP,
        height: CONSOLE_HEIGHT_DP,
    });
    engine.set_theme(Arc::new(console_theme()));
    let mounted = mount(&mut engine, None, &view)?;
    sync_mounted(&mut engine, &mounted)?;
    let mut armed = 0usize;
    for card in &hitl_cards {
        if card.arm_shield(&mut engine, &mounted) {
            armed += 1;
        }
    }
    let graph = ReactiveGraph::new();
    let _ = engine.tick(&graph, mounted.root)?;
    Ok((engine, mounted, armed))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_design::{allows_default_submit, apca_lc};
    use forma_kernel::{ActionIntent, AxStates, EventType, InputSource};
    use forma_runtime::{EngineInput, Point};

    use crate::domain::CalibrationProposal;

    use super::*;

    #[test]
    fn console_four_zone_mounts_shields_agent_clicks_and_disables_approve_on_fault() {
        let theme = console_theme();
        let resolved = theme.resolved_tokens();
        let lc_surface = apca_lc(
            resolved.get(ColorRole::Text),
            resolved.get(ColorRole::Surface),
        )
        .abs();
        assert!(
            lc_surface >= 75.0,
            "expected console Text/Surface |Lc| >= 75, got {lc_surface}"
        );

        let mut twin = TwinState::seeded("edge-01", "Zone-A");
        let mut coord = CalibrationCoordinator::default();

        // Seed one pending proposal requiring shielded HITL approval.
        let prop = CalibrationProposal {
            proposal_id: "prop-ui-1".to_owned(),
            target_zone: "Zone-A".to_owned(),
            kp: 1.9,
            ki: 0.42,
            kd: 0.16,
            temp_limit_c: 84.0,
            rationale: "Reduce thermal overshoot".to_owned(),
            hitl_token_id: None,
        };
        let _ = coord.submit_proposal(prop).unwrap();

        let state = ConsoleShellState::default();
        let (mut engine, mounted, armed) =
            mount_console_with_shield(&twin, &coord, &state).unwrap();
        assert_eq!(
            armed, 1,
            "HITL Approve button MUST have kernel shield armed"
        );
        let names: Vec<_> = engine.ax().entries().map(|(_, e)| e.name).collect();
        assert!(names.iter().any(|n| n.contains("Pipeline Topology")));
        assert!(names.iter().any(|n| n.contains("Zone-A Temp")));
        assert!(names.iter().any(|n| n.contains("Load Waveform")));
        assert!(names.iter().any(|n| n.contains("HITL Approval")));

        // Verify Approve action node is registered, destructive forbids default_submit,
        // and kernel shield blocks InputSource::Agent synthetic click.
        let approve_ref = mounted
            .actions
            .iter()
            .find(|a| a.name.starts_with("hitl:approve:"))
            .unwrap();
        assert!(engine.ax().entries().any(|(n, _)| n == approve_ref.node));
        assert!(!allows_default_submit(ActionIntent::Destructive));
        let rect = engine.world_rect(approve_ref.node).unwrap();
        let graph = ReactiveGraph::new();
        let agent_click = engine.tick_with_inputs(
            &graph,
            mounted.root,
            &[EngineInput {
                event_type: EventType::Click,
                source: InputSource::Agent,
                at: Point {
                    x: rect.x + rect.width * 0.5,
                    y: rect.y + rect.height * 0.5,
                },
                delta: 0.0,
                key: None,
                shift: false,
            }],
        );
        assert!(
            agent_click.is_err(),
            "console HITL shield must reject InputSource::Agent synthetic click"
        );

        // Inject over-temp fault, remount, and confirm alarm banner renders & Approve is disabled.
        let _ = twin.ingest_sample(crate::domain::TelemetrySample {
            ts_ms: 10_000,
            temp_c: 89.2,
            motor_rpm: 1500.0,
            current_a: 7.4,
            load_pct: 88.0,
        });
        let (fault_engine, fault_mounted, fault_armed) =
            mount_console_with_shield(&twin, &coord, &state).unwrap();
        assert_eq!(fault_armed, 0);
        assert!(
            !fault_mounted
                .actions
                .iter()
                .any(|a| a.name.starts_with("hitl:approve:"))
        );
        let fault_entries: Vec<_> = fault_engine.ax().entries().collect();
        assert!(
            fault_entries
                .iter()
                .any(|(_, e)| e.role == Role::Alert && e.name.contains("ALM-OVERTEMP")),
            "expected mounted AlarmBanner for ALM-OVERTEMP"
        );
        assert!(fault_entries.iter().any(|(_, e)| {
            e.name.contains("disabled: INTERLOCK_LOCKED") && e.states.intersects(AxStates::DISABLED)
        }));
    }
}
