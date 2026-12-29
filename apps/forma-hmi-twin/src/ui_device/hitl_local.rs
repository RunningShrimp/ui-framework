//! Device Page 3: local HITL calibration approval without `default_submit` (`EI-07`, `HT-FD5`).

use forma_design::{allows_default_submit, enforce_hit_target};
use forma_kernel::{ActionIntent, AxStates, ColorRole, PointerPrecision, Role, Size};
use forma_rust_dsl::prelude::{Badge, BadgeTone, Card, Direction, Element, Text, View};
use forma_rust_dsl::{Align, Justify};

use crate::domain::{CalibrationCoordinator, DeviceMode};

/// Builds the local HITL calibration approval page enforcing gloved `>= 48dp` targets,
/// disabled non-actionable approval when blocked, and zero `default_submit` (`ActionIntent::Destructive`).
#[must_use]
pub fn build_local_hitl_page(
    coordinator: &CalibrationCoordinator,
    mode: DeviceMode,
    last_rejection: Option<&str>,
) -> View {
    let active = coordinator.active_params();
    let pending = coordinator.pending_proposals();
    let mut col = Element::new(Role::Generic, "Device Calibration Page")
        .direction(Direction::Column)
        .with_gap(10.0)
        .push(
            Card::new("Active Control Parameters").push(
                Text::new(format!(
                    "Kp={:.2}  Ki={:.2}  Kd={:.2}  TempLimit={:.1}C",
                    active.kp, active.ki, active.kd, active.temp_limit_c
                ))
                .color_role(ColorRole::Text),
            ),
        );

    if mode.blocks_writes() {
        col = col.push(
            Element::new(Role::Alert, format!("interlock_locked: {}", mode.label()))
                .padding_xy(12.0, 10.0)
                .radii([6.0; 4])
                .fill_role(ColorRole::Surface)
                .border_role(2.0, ColorRole::Danger)
                .push(
                    Text::new(format!(
                        "[E] LOCKED: writes blocked while mode is {}",
                        mode.label()
                    ))
                    .color_role(ColorRole::Danger),
                ),
        );
    }

    if let Some(reason) = last_rejection {
        col = col.push(
            Element::new(Role::Alert, format!("Calibration rejected: {reason}"))
                .padding_xy(10.0, 8.0)
                .radii([6.0; 4])
                .fill_role(ColorRole::Surface)
                .border_role(1.0, ColorRole::Warning)
                .push(
                    Text::caption(format!("[!] Rejected: {reason}")).color_role(ColorRole::Warning),
                ),
        );
    }

    if let Some((req_id, proposal)) = pending.first() {
        let blocked = mode.blocks_writes()
            || coordinator
                .bounds()
                .validate(proposal.kp, proposal.ki, proposal.kd, proposal.temp_limit_c)
                .is_err();
        let hit = enforce_hit_target(
            Size {
                width: 160.0,
                height: 48.0,
            },
            PointerPrecision::Coarse,
        );
        // `EI-07`: Destructive calibration approvals MUST NEVER allow default Enter/Space submit.
        debug_assert!(!allows_default_submit(ActionIntent::Destructive));

        let mut approve_btn = Element::new(
            Role::Button,
            format!("Approve calibration {}", proposal.proposal_id),
        )
        .min_width(hit.width)
        .height(hit.height)
        .padding_xy(12.0, 8.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .radii([6.0; 4])
        .fill_role(if blocked {
            ColorRole::Border
        } else {
            ColorRole::Danger
        })
        .intent(ActionIntent::Destructive)
        .push(
            Text::new(if blocked {
                "APPROVE (BLOCKED)"
            } else {
                "CONFIRM HITL"
            })
            .color_role(if blocked {
                ColorRole::TextMuted
            } else {
                ColorRole::OnAccent
            }),
        );
        if blocked {
            approve_btn = approve_btn.states(AxStates::DISABLED);
        } else {
            approve_btn = approve_btn.action(format!("hitl:approve:{}", req_id.0));
        }

        let reject_btn = Element::new(
            Role::Button,
            format!("Reject calibration {}", proposal.proposal_id),
        )
        .min_width(hit.width)
        .height(hit.height)
        .padding_xy(12.0, 8.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .radii([6.0; 4])
        .fill_role(ColorRole::Elevated)
        .border_role(1.0, ColorRole::Border)
        .action(format!("hitl:reject:{}", req_id.0))
        .push(Text::new("REJECT").color_role(ColorRole::Text));

        col = col.push(
            Card::new(format!("Pending Proposal {}", proposal.proposal_id))
                .accent_border(true)
                .push(
                    Element::row(8.0)
                        .align(Align::Center)
                        .push(Badge::new("DESTRUCTIVE").tone(BadgeTone::Danger))
                        .push(Text::caption(&proposal.rationale).color_role(ColorRole::TextMuted)),
                )
                .push(
                    Text::new(format!(
                        "Kp {:.2}->{:.2}  Ki {:.2}->{:.2}  Kd {:.2}->{:.2}  Lim {:.1}->{:.1}C",
                        active.kp,
                        proposal.kp,
                        active.ki,
                        proposal.ki,
                        active.kd,
                        proposal.kd,
                        active.temp_limit_c,
                        proposal.temp_limit_c
                    ))
                    .color_role(ColorRole::Text),
                )
                .push(Element::row(12.0).push(approve_btn).push(reject_btn)),
        );
    } else {
        col = col.push(Card::new("No pending calibrations").push(
            Text::caption("[OK] Waiting for AI/engineer proposal").color_role(ColorRole::TextMuted),
        ));
    }

    View::Element(col)
}
