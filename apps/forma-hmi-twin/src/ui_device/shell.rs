//! Embedded `800x480` 3-page device shell with rotary focus ring `1->2->3` (`HT-FD3`, `HT-NFD1..3`).

use std::sync::Arc;

use forma_design::{
    ColorScheme, ContrastMode, Platform, Theme, embedded_hmi_pack, enforce_hit_target,
};
use forma_kernel::{
    AxStates, ColorRole, FormaError, PointerPrecision, ReactiveGraph, Rect, Role, SceneItem, Size,
};
use forma_render_embedded::{
    BitmapTextStyle, FramebufferSink, PixelFormat, StripConfig, StripRenderer, push_bitmap_text,
};
use forma_rust_dsl::prelude::{
    Badge, BadgeTone, Direction, Element, FrameEngine, Mounted, Text, View, mount, sync_mounted,
};
use forma_rust_dsl::{Align, Justify};

use crate::domain::{CalibrationCoordinator, DeviceMode, TwinState};

use super::alarms::build_alarms_page;
use super::gauges::build_gauges_page;
use super::hitl_local::build_local_hitl_page;

/// Target device display width (dp).
pub const DEVICE_WIDTH_DP: f32 = 800.0;
/// Target device display height (dp).
pub const DEVICE_HEIGHT_DP: f32 = 480.0;
/// Minimum gloved touch hit target edge length (dp).
pub const MIN_TOUCH_TARGET_DP: f32 = 48.0;

/// Three-page rotary focus ring ordering (`1 -> 2 -> 3`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DevicePage {
    /// Page 1: Primary telemetry gauges & 60s sparkline.
    Overview = 1,
    /// Page 2: Triple-encoded alarms & E-Stop controls.
    Alarms = 2,
    /// Page 3: Local HITL calibration approval.
    Calibration = 3,
}

impl DevicePage {
    /// Deterministic clockwise rotary navigation order (`1 -> 2 -> 3`).
    pub const ORDER: [Self; 3] = [Self::Overview, Self::Alarms, Self::Calibration];

    /// Advances focus ring by `delta` steps (positive = clockwise, negative = counter-clockwise).
    #[must_use]
    pub const fn rotary_step(self, delta: i32) -> Self {
        let idx = match self {
            Self::Overview => 0_i32,
            Self::Alarms => 1_i32,
            Self::Calibration => 2_i32,
        };
        let next = (idx + delta).rem_euclid(3);
        match next {
            0 => Self::Overview,
            1 => Self::Alarms,
            _ => Self::Calibration,
        }
    }

    /// 1-based tab index matching the rotary focus ring spec (`1 -> 2 -> 3`).
    #[must_use]
    pub const fn index_1based(self) -> u8 {
        match self {
            Self::Overview => 1,
            Self::Alarms => 2,
            Self::Calibration => 3,
        }
    }

    /// Short page title displayed on the navigation tab.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Overview => "1:Overview",
            Self::Alarms => "2:Alarms",
            Self::Calibration => "3:HITL",
        }
    }
}

/// Device shell UI state (active page, offline autonomous indicator, rejection banner).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceShellState {
    /// Currently selected page in the `1 -> 2 -> 3` rotary ring.
    pub page: DevicePage,
    /// Whether the companion console link is offline (`Local Autonomous` badge).
    pub offline: bool,
    /// Latest calibration rejection reason, if any.
    pub last_rejection: Option<String>,
}

impl Default for DeviceShellState {
    fn default() -> Self {
        Self {
            page: DevicePage::Overview,
            offline: false,
            last_rejection: None,
        }
    }
}

impl DeviceShellState {
    /// Moves active page focus along the deterministic rotary ring (`1 -> 2 -> 3`).
    pub fn step_rotary(&mut self, delta: i32) {
        self.page = self.page.rotary_step(delta);
    }
}

/// Builds the default high-contrast `embedded_hmi_pack()` [`Theme`] (`|Lc| >= 75`).
#[must_use]
pub fn device_theme() -> Theme {
    Theme::from_pack_spec(
        &embedded_hmi_pack(),
        Platform::LinuxGnome,
        ColorScheme::Dark,
        ContrastMode::Standard,
    )
}

/// Builds the complete `800x480` 3-page device view tree.
#[must_use]
pub fn build_device_view(
    twin: &TwinState,
    coordinator: &CalibrationCoordinator,
    state: &DeviceShellState,
) -> View {
    let mode = twin.mode();
    let (status_glyph, status_label, status_tone) = match mode {
        DeviceMode::Normal => ("[OK]", "NORMAL", BadgeTone::Success),
        DeviceMode::Degraded => ("[!]", "DEGRADED", BadgeTone::Warning),
        DeviceMode::InterlockLocked => ("[X]", "LOCKED", BadgeTone::Danger),
        DeviceMode::EmergencyStop => ("[E]", "E-STOP", BadgeTone::Danger),
    };
    let unacked = twin.alarms.unacknowledged_count();
    let pending = coordinator.pending_proposals().len();

    let mut top_bar = Element::new(Role::Status, format!("Device status {status_label}"))
        .direction(Direction::Row)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .height(48.0)
        .padding_xy(12.0, 6.0)
        .radii([6.0; 4])
        .fill_role(ColorRole::Surface)
        .border_role(1.0, ColorRole::Border)
        .push(
            Element::row(8.0)
                .align(Align::Center)
                .push(Badge::new(format!("{status_glyph} {status_label}")).tone(status_tone))
                .push(
                    Text::new(format!("{} / {}", twin.node_id, twin.selected_zone))
                        .color_role(ColorRole::Text),
                )
                .push(
                    Badge::new(format!("Alarm({unacked})")).tone(if unacked > 0 {
                        BadgeTone::Danger
                    } else {
                        BadgeTone::Neutral
                    }),
                ),
        );

    if state.offline {
        // Non-blocking badge: never opens a modal obscuring gauges or E-Stop controls.
        top_bar = top_bar.push(Badge::new("[!] Local Autonomous").tone(BadgeTone::Warning));
    }

    let body = match state.page {
        DevicePage::Overview => build_gauges_page(&twin.telemetry, twin.params.temp_limit_c),
        DevicePage::Alarms => build_alarms_page(&twin.alarms),
        DevicePage::Calibration => {
            build_local_hitl_page(coordinator, mode, state.last_rejection.as_deref())
        }
    };

    let nav_hit = enforce_hit_target(
        Size {
            width: 220.0,
            height: MIN_TOUCH_TARGET_DP,
        },
        PointerPrecision::Coarse,
    );
    let mut nav = Element::new(Role::TabList, "Device Rotary Nav")
        .direction(Direction::Row)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .with_gap(10.0);
    for page in DevicePage::ORDER {
        let active = state.page == page;
        let suffix = match page {
            DevicePage::Overview => String::new(),
            DevicePage::Alarms => format!(" ({unacked})"),
            DevicePage::Calibration => format!(" ({pending})"),
        };
        let label = format!("{}{suffix}", page.label());
        let tab = Element::new(Role::Tab, label.clone())
            .min_width(nav_hit.width)
            .height(nav_hit.height)
            .flex_grow(1.0)
            .padding_xy(12.0, 8.0)
            .align(Align::Center)
            .justify(Justify::Center)
            .radii([6.0; 4])
            .fill_role(if active {
                ColorRole::Accent
            } else {
                ColorRole::Surface
            })
            .border_role(
                if active { 2.0 } else { 1.0 },
                if active {
                    ColorRole::FocusRing
                } else {
                    ColorRole::Border
                },
            )
            .states(if active {
                AxStates::SELECTED.union(AxStates::FOCUSED)
            } else {
                AxStates::default()
            })
            .action(format!("device:page:{}", page.index_1based()))
            .push(Text::new(label).color_role(if active {
                ColorRole::OnAccent
            } else {
                ColorRole::Text
            }));
        nav = nav.push(tab);
    }

    View::Element(
        Element::new(Role::Generic, "Forma-HMI-Twin Device")
            .width(DEVICE_WIDTH_DP)
            .height(DEVICE_HEIGHT_DP)
            .padding(12.0)
            .direction(Direction::Column)
            .justify(Justify::SpaceBetween)
            .with_gap(10.0)
            .fill_role(ColorRole::Background)
            .push(top_bar)
            .push(Element::column(0.0).flex_grow(1.0).push(body))
            .push(nav),
    )
}

/// Mounts the `800x480` device view, ticks once, and arms the kernel approval shield
/// on every mounted `hitl:approve:*` button so synthetic `InputSource::Agent` clicks are blocked.
///
/// # Errors
/// Returns [`FormaError`] if mounting, semantic sync, or the initial frame tick fails.
pub fn mount_device_with_shield(
    twin: &TwinState,
    coordinator: &CalibrationCoordinator,
    state: &DeviceShellState,
) -> Result<(FrameEngine, Mounted, usize), FormaError> {
    let view = build_device_view(twin, coordinator, state);
    let mut engine = FrameEngine::new(forma_runtime::Size {
        width: DEVICE_WIDTH_DP,
        height: DEVICE_HEIGHT_DP,
    });
    engine.set_theme(Arc::new(device_theme()));
    let mounted = mount(&mut engine, None, &view)?;
    sync_mounted(&mut engine, &mounted)?;
    let protected: Vec<_> = mounted
        .actions
        .iter()
        .filter(|a| a.name.starts_with("hitl:approve:"))
        .map(|a| a.node)
        .collect();
    let armed = protected.len();
    if !protected.is_empty() {
        engine.arm_approval_shield(protected);
    }
    let graph = ReactiveGraph::new();
    let _ = engine.tick(&graph, mounted.root)?;
    Ok((engine, mounted, armed))
}

/// Strip RAM budget metrics verifying `HT-NFD1` embedded renderer invariants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StripBudgetReport {
    /// Strip buffer bytes for `128x64` `Mono1Bpp` (8-row strip, budget `<= 128 B`).
    pub mono_128x64_strip_bytes: usize,
    /// Strip buffer bytes for `320x240` `Rgb565Le` (10-row strip, budget `<= 8 KiB`).
    pub rgb565_320x240_strip_bytes: usize,
}

/// Renders minimal telemetry frames through `forma_render_embedded::StripRenderer`
/// to confirm strip RAM stays within `HT-NFD1` hardware budgets.
///
/// # Errors
/// Returns [`FormaError`] if strip rendering fails.
pub fn render_strip_budget_report(
    temp_c: f32,
    mode: DeviceMode,
) -> Result<StripBudgetReport, FormaError> {
    let mut items = Vec::new();
    items.push(SceneItem::Rect {
        rect: Rect {
            x: 0.0,
            y: 0.0,
            width: 128.0,
            height: 12.0,
        },
        rgba: [255, 255, 255, 255],
        clip: None,
    });
    push_bitmap_text(
        &mut items,
        4.0,
        2.0,
        &format!("T:{temp_c:.1}C {}", mode.label()),
        BitmapTextStyle {
            scale: 1,
            color: [0, 0, 0, 255],
            letter_spacing: 1,
        },
    );

    let mut mono = StripRenderer::new(StripConfig {
        width: 128,
        height: 64,
        strip_height: 8,
        format: PixelFormat::Mono1Bpp,
    });
    let mut mono_sink = FramebufferSink::new(128, 64, PixelFormat::Mono1Bpp);
    let _ = mono.render_items(&items, [0, 0, 0, 255], None, &mut mono_sink)?;

    let mut rgb = StripRenderer::new(StripConfig {
        width: 320,
        height: 240,
        strip_height: 10,
        format: PixelFormat::Rgb565Le,
    });
    let mut rgb_sink = FramebufferSink::new(320, 240, PixelFormat::Rgb565Le);
    let _ = rgb.render_items(&items, [10, 12, 16, 255], None, &mut rgb_sink)?;

    Ok(StripBudgetReport {
        mono_128x64_strip_bytes: mono.strip_buffer_bytes(),
        rgb565_320x240_strip_bytes: rgb.strip_buffer_bytes(),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_design::apca_lc;
    use forma_kernel::{EventType, InputSource};
    use forma_runtime::{EngineInput, Point};

    use crate::domain::{AlarmSeverity, CalibrationProposal};

    use super::*;

    fn sample_proposal(id: &str) -> CalibrationProposal {
        CalibrationProposal {
            proposal_id: id.to_owned(),
            target_zone: "Zone-A".to_owned(),
            kp: 1.8,
            ki: 0.4,
            kd: 0.15,
            temp_limit_c: 83.0,
            rationale: "Reduce overshoot".to_owned(),
            hitl_token_id: None,
        }
    }

    #[test]
    fn device_theme_meets_apca_body_contrast_and_rotary_cycles_1_2_3() {
        let theme = device_theme();
        let resolved = theme.resolved_tokens();
        let lc_bg = apca_lc(
            resolved.get(ColorRole::Text),
            resolved.get(ColorRole::Background),
        )
        .abs();
        let lc_surface = apca_lc(
            resolved.get(ColorRole::Text),
            resolved.get(ColorRole::Surface),
        )
        .abs();
        assert!(
            lc_bg >= 75.0,
            "expected Text/Background |Lc| >= 75, got {lc_bg}"
        );
        assert!(
            lc_surface >= 75.0,
            "expected Text/Surface |Lc| >= 75, got {lc_surface}"
        );

        let mut state = DeviceShellState::default();
        assert_eq!(state.page, DevicePage::Overview);
        state.step_rotary(1);
        assert_eq!(state.page, DevicePage::Alarms);
        state.step_rotary(1);
        assert_eq!(state.page, DevicePage::Calibration);
        state.step_rotary(1);
        assert_eq!(state.page, DevicePage::Overview);
        state.step_rotary(-1);
        assert_eq!(state.page, DevicePage::Calibration);
    }

    #[test]
    fn device_all_three_pages_enforce_48dp_targets_and_shield_blocks_agent_click() {
        let mut twin = TwinState::seeded("edge-01", "Zone-A");
        let mut coord = CalibrationCoordinator::default();
        let _ = coord.submit_proposal(sample_proposal("dev-1")).unwrap();

        for page in DevicePage::ORDER {
            let state = DeviceShellState {
                page,
                offline: true,
                last_rejection: None,
            };
            let (engine, mounted, armed) = mount_device_with_shield(&twin, &coord, &state).unwrap();
            let entries: Vec<_> = engine.ax().entries().collect();
            assert!(
                entries
                    .iter()
                    .any(|(_, e)| e.name.contains("Local Autonomous"))
            );
            for (node, entry) in entries {
                if matches!(entry.role, Role::Tab | Role::Button) {
                    let rect = engine.world_rect(node).unwrap();
                    assert!(
                        rect.height >= MIN_TOUCH_TARGET_DP && rect.width >= MIN_TOUCH_TARGET_DP,
                        "page {page:?} control {:?} too small: {}x{}",
                        entry.name,
                        rect.width,
                        rect.height
                    );
                }
            }
            if page == DevicePage::Calibration {
                assert_eq!(armed, 1);
                let approve = mounted
                    .actions
                    .iter()
                    .find(|a| a.name.starts_with("hitl:approve:"))
                    .unwrap();
                let rect = engine.world_rect(approve.node).unwrap();
                let mut shielded_engine = engine;
                let graph = ReactiveGraph::new();
                let agent_click = shielded_engine.tick_with_inputs(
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
                    "device HITL shield must reject InputSource::Agent synthetic click"
                );
            }
        }

        // Under Critical interlock, device MUST omit Approve action and mark button DISABLED.
        let _ = twin
            .alarms
            .raise(AlarmSeverity::Critical, "ALM-OVERTEMP", "Temp 88.5C", 100);
        let locked_state = DeviceShellState {
            page: DevicePage::Calibration,
            offline: true,
            last_rejection: Some("interlock_locked".to_owned()),
        };
        let (locked_engine, locked_mounted, locked_armed) =
            mount_device_with_shield(&twin, &coord, &locked_state).unwrap();
        assert_eq!(locked_armed, 0);
        assert!(
            !locked_mounted
                .actions
                .iter()
                .any(|a| a.name.starts_with("hitl:approve:"))
        );
        assert!(locked_engine.ax().entries().any(|(_, e)| {
            e.name.contains("Approve calibration dev-1") && e.states.intersects(AxStates::DISABLED)
        }));
    }

    #[test]
    fn embedded_strip_renderer_stays_within_hardware_ram_budgets() {
        let report = render_strip_budget_report(74.2, DeviceMode::Normal).unwrap();
        assert!(
            report.mono_128x64_strip_bytes <= 128,
            "128x64 mono strip {} B > 128 B",
            report.mono_128x64_strip_bytes
        );
        assert!(
            report.rgb565_320x240_strip_bytes <= 8192,
            "320x240 rgb565 strip {} B > 8192 B",
            report.rgb565_320x240_strip_bytes
        );
    }
}
