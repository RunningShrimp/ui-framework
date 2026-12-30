//! Responsive desktop shell assembling `ToolBar`, `SplitPane`, `DockTabs`, `StatusBar`, and overlays.

use forma_kernel::{ColorRole, FormaError, Role};
use forma_runtime::FrameEngine;
use forma_rust_dsl::{
    AlertBanner, Align, Badge, BadgeTone, Direction, DockTab, DockTabs, Drawer, DrawerSide,
    Element, Justify, Mounted, SegmentedControl, SplitPane, StatusBar, StatusDot, Text, ToolBar,
    ToolBarItem, View, mount, sync_mounted,
};

use crate::domain::SessionPhase;
use crate::ui::hitl_pane::{
    apply_default_safe_focus, arm_hitl_shields, build_audit_pane, build_inspector_and_hitl_pane,
};
use crate::ui::log_pane::{build_a2ui_pane, build_calls_pane, build_logs_pane};
use crate::ui::overlay_pane::build_overlay_pane;
use crate::ui::palette::build_palette;
use crate::ui::tree_pane::build_tree_pane;
use crate::ui::{CenterTab, InspectAppState, ResponsiveMode};

/// Assemble the complete responsive `Forma-Inspect` view tree.
///
/// In `Expanded` mode (`>= 1280 dp`), all 5 core panels (`TreeView`, `Visual Overlay`,
/// `DataTable` Calls, `LogViewer` Logs, and `HitlApprovalCard` Governance) are mounted
/// simultaneously within the compact anchor budget so a single self-`inspect_tree`
/// captures every core panel.
#[must_use]
pub fn build_inspect_view(state: &InspectAppState) -> View {
    let (status_tone, status_label) = match state.session.phase {
        SessionPhase::Disconnected => (BadgeTone::Neutral, String::from("Disconnected")),
        SessionPhase::Connecting => (BadgeTone::Info, String::from("Connecting")),
        SessionPhase::Live => (BadgeTone::Success, String::from("Live")),
        SessionPhase::Reconnecting {
            attempt,
            next_retry_ms,
        } => (
            BadgeTone::Warning,
            format!("Reconnecting #{attempt} ({next_retry_ms}ms)"),
        ),
    };

    let toolbar = ToolBar::new("Forma-Inspect Toolbar")
        .group(vec![
            ToolBarItem::new("target", state.session.active_target.display_label())
                .action("session:target"),
            ToolBarItem::new("self", "Self").action("inspect:self"),
        ])
        .group(vec![
            ToolBarItem::new("palette", "Cmd+K").action("palette:open"),
            ToolBarItem::new("export", "Export Bundle").action("bundle:export"),
            ToolBarItem::new("verify", "Verify Chain").action("audit:verify"),
        ]);

    let top_row = Element::row(8.0)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .flex_wrap(true)
        .push(toolbar.to_element())
        .push(
            Element::row(8.0)
                .align(Align::Center)
                .push(StatusDot::new(status_tone).label(status_label))
                .push(
                    Badge::new(format!("SSE {:.0}Hz", state.session.sse_hz)).tone(BadgeTone::Info),
                ),
        );

    let mut root = Element::new(Role::Generic, "Forma-Inspect Root")
        .direction(Direction::Column)
        .with_gap(6.0)
        .padding(8.0)
        .fill_role(ColorRole::Background)
        .push(top_row);

    // Pinned severe alert when SHA-256 audit chain integrity fails (`FI-FD5` §2.4).
    if !state.journal_summary.intact {
        root = root.push(AlertBanner::new(
            BadgeTone::Danger,
            "Audit Chain Broken",
            format!(
                "Integrity break at line {} — inspect Audit tab immediately",
                state.journal_summary.broken_at_line.unwrap_or(0)
            ),
        ));
    } else if matches!(state.session.phase, SessionPhase::Reconnecting { .. }) {
        root = root.push(AlertBanner::new(
            BadgeTone::Warning,
            "Target Unresponsive",
            "Last semantic snapshot and logs preserved; retrying with backoff",
        ));
    }

    let tabs = DockTabs::new(
        "Center Workspace Tabs",
        CenterTab::ALL
            .iter()
            .map(|t| DockTab::new(t.id(), t.label()).closeable(false))
            .collect(),
        state.active_tab.id(),
    )
    .action_prefix("tab:select");

    let tree_pane = build_tree_pane(state);
    let center_pane = build_center_pane(state, tabs);
    let inspector_pane = build_inspector_and_hitl_pane(state);

    let body: View = match state.responsive_mode() {
        ResponsiveMode::Expanded => {
            let right_split =
                SplitPane::new("Center Inspector Split", 660.0, center_pane, inspector_pane)
                    .ratio(0.66)
                    .handle_action("split:right");
            SplitPane::new("Tree Center Split", 260.0, tree_pane, right_split)
                .ratio(0.22)
                .handle_action("split:left")
                .into()
        }
        ResponsiveMode::Medium => {
            let split: View = SplitPane::new("Tree Center Split", 250.0, tree_pane, center_pane)
                .ratio(0.28)
                .handle_action("split:left")
                .into();
            if state.inspector_drawer_open {
                Element::column(6.0)
                    .push(split)
                    .push(
                        Drawer::new("Inspector Drawer", "Inspector & HITL")
                            .side(DrawerSide::Right)
                            .width(320.0)
                            .close_action("drawer:close")
                            .push(inspector_pane),
                    )
                    .into()
            } else {
                split
            }
        }
        ResponsiveMode::Compact => {
            let switcher = SegmentedControl::new(
                "Compact View Switcher",
                ["Tree", "Workspace", "HITL"],
                state.compact_pane.min(2),
            )
            .action_prefix("compact:pane");
            let active = match state.compact_pane {
                0 => tree_pane,
                2 => inspector_pane,
                _ => center_pane,
            };
            Element::column(6.0).push(switcher).push(active).into()
        }
    };

    let chain_text = if state.journal_summary.intact {
        "Chain OK"
    } else {
        "Chain BROKEN"
    };
    let status_bar = StatusBar::new("Forma-Inspect StatusBar")
        .leading(Text::caption(format!(
            "Frame {:.1}ms",
            state.session.frame_ms
        )))
        .leading(Text::caption(format!("RSS {:.1}MB", state.session.rss_mb)))
        .leading(Text::caption(format!(
            "Nodes {}/{}",
            state.session.node_count, state.session.node_budget
        )))
        .trailing(Text::caption(format!(
            "Tokens {}/{}",
            state.session.tokens_used, state.session.token_budget
        )))
        .trailing(Text::caption(format!(
            "{} GPU {}B",
            state.session.backend, state.session.gpu_bytes
        )))
        .trailing(Text::caption(chain_text));

    root = root.push(body).push(status_bar);

    if state.palette_open {
        root = root.push(build_palette(state));
    }

    View::Element(root)
}

fn build_center_pane(state: &InspectAppState, tabs: DockTabs) -> View {
    let mut col = Element::new(Role::Generic, "Center Workspace")
        .direction(Direction::Column)
        .with_gap(6.0)
        .push(tabs);

    if state.responsive_mode() == ResponsiveMode::Expanded {
        match state.active_tab {
            CenterTab::Overlay => {
                // Keep Overlay, Calls (`DataTable`), and Logs (`LogViewer`) mounted in Expanded
                // overview so self-inspection exposes every core panel at once within <=150 anchors.
                col = col
                    .push(build_overlay_pane(state))
                    .push(build_calls_pane(state))
                    .push(build_logs_pane(state));
            }
            CenterTab::Calls => col = col.push(build_calls_pane(state)),
            CenterTab::Logs => col = col.push(build_logs_pane(state)),
            CenterTab::A2ui => col = col.push(build_a2ui_pane(state)),
            CenterTab::Audit => col = col.push(build_audit_pane(state)),
        }
    } else {
        col = match state.active_tab {
            CenterTab::Overlay => col.push(build_overlay_pane(state)),
            CenterTab::Calls => col.push(build_calls_pane(state)),
            CenterTab::Logs => col.push(build_logs_pane(state)),
            CenterTab::A2ui => col.push(build_a2ui_pane(state)),
            CenterTab::Audit => col.push(build_audit_pane(state)),
        };
    }

    col.into()
}

/// Mount `Forma-Inspect`, synchronize accessibility semantics, and arm `EI-07` HITL shields.
///
/// # Errors
/// Returns [`FormaError`] if mounting or semantic synchronization fails.
pub fn mount_inspect_app(
    engine: &mut FrameEngine,
    state: &InspectAppState,
) -> Result<Mounted, FormaError> {
    let view = build_inspect_view(state);
    let mounted = mount(engine, None, &view)?;
    sync_mounted(engine, &mounted)?;
    let hitl_mounted = match state.responsive_mode() {
        ResponsiveMode::Expanded => true,
        ResponsiveMode::Medium => state.inspector_drawer_open,
        ResponsiveMode::Compact => state.compact_pane == 2,
    };
    if hitl_mounted {
        arm_hitl_shields(engine, &mounted, state)?;
        let _ = apply_default_safe_focus(engine, &mounted, state);
    }
    Ok(mounted)
}
