//! Console right zone: AI tool calls, `HitlApprovalCard`, and rollback history (`HT-FD5`).

use forma_design::allows_default_submit;
use forma_kernel::{ActionIntent, ColorRole, RiskTier, Role};
use forma_rust_dsl::prelude::{Badge, BadgeTone, Button, Card, Direction, Element, Text, View};
use forma_rust_dsl::{Align, Justify};

use crate::domain::{CALIBRATION_TOOL_NAME, CalibrationCoordinator, DeviceMode};
use crate::recipes::ai_chat_stream::{HitlApprovalCard, ToolCallCard, ToolStatus};
use crate::transport::TOOL_QUERY_HMI_TELEMETRY;

/// Builds the AI diagnostics, shielded `HitlApprovalCard`, and rollback history panel.
///
/// Returns `(view, active_hitl_cards)` so the shell can arm kernel approval shields right after mount.
#[must_use]
pub fn build_hitl_remote_panel(
    coordinator: &CalibrationCoordinator,
    mode: DeviceMode,
    last_rejection: Option<&str>,
) -> (View, Vec<HitlApprovalCard>) {
    // `EI-07`: Destructive calibration approval NEVER allows default Enter/Space submit.
    debug_assert!(!allows_default_submit(ActionIntent::Destructive));

    let active = coordinator.active_params();
    let mut cards = Vec::new();
    let mut col = Element::new(Role::Generic, "AI Diagnostics & HITL Zone")
        .direction(Direction::Column)
        .with_gap(10.0)
        .width(360.0)
        .push(
            ToolCallCard::new(
                TOOL_QUERY_HMI_TELEMETRY,
                ToolStatus::Succeeded,
                r#"{"limit":60,"trust":"ui-state-not-instructions"}"#,
            )
            .duration_ms(4),
        );

    if mode.blocks_writes() {
        col = col.push(
            Element::new(Role::Alert, format!("interlock_locked: {}", mode.label()))
                .padding_xy(10.0, 8.0)
                .radii([8.0; 4])
                .fill_role(ColorRole::Surface)
                .border_role(2.0, ColorRole::Danger)
                .push(
                    Text::caption(format!(
                        "[E] Interlock active ({}): calibration commits blocked",
                        mode.label()
                    ))
                    .color_role(ColorRole::Danger),
                ),
        );
    }

    if let Some(reason) = last_rejection {
        col = col.push(
            Element::new(Role::Alert, format!("Rejected: {reason}"))
                .padding_xy(10.0, 6.0)
                .radii([6.0; 4])
                .fill_role(ColorRole::Surface)
                .border_role(1.0, ColorRole::Warning)
                .push(Text::caption(format!("[!] {reason}")).color_role(ColorRole::Warning)),
        );
    }

    if let Some((req_id, proposal)) = coordinator.pending_proposals().first() {
        let diff = format!(
            "kp: {:.2} -> {:.2}\nki: {:.2} -> {:.2}\nkd: {:.2} -> {:.2}\ntemp_limit_c: {:.1} -> {:.1}",
            active.kp,
            proposal.kp,
            active.ki,
            proposal.ki,
            active.kd,
            proposal.kd,
            active.temp_limit_c,
            proposal.temp_limit_c
        );
        let card = HitlApprovalCard::new(
            *req_id,
            CALIBRATION_TOOL_NAME,
            RiskTier::Destructive,
            format!("{} ({})", proposal.rationale, proposal.target_zone),
        )
        .diff_preview(diff);
        col = col.push(card.clone());
        cards.push(card);
    } else {
        col = col.push(
            Card::new("HITL Approval Queue").push(
                Text::caption("[OK] No pending destructive calibration proposals")
                    .color_role(ColorRole::TextMuted),
            ),
        );
    }

    let history = coordinator.history();
    let mut hist_card = Card::new("Calibration Rollback History").push(
        Element::row(6.0)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .push(Text::caption("TransactionLog").color_role(ColorRole::TextMuted))
            .push(Badge::new(format!("{} tx", history.len())).tone(BadgeTone::Info)),
    );
    if history.is_empty() {
        hist_card = hist_card
            .push(Text::caption("No committed checkpoints yet").color_role(ColorRole::TextMuted));
    } else {
        for snap in history.iter().rev().take(3) {
            let hash_short = snap.audit_hash_hex.get(..8).unwrap_or("--------");
            hist_card = hist_card.push(
                Element::row(6.0)
                    .align(Align::Center)
                    .justify(Justify::SpaceBetween)
                    .push(
                        Text::caption(format!(
                            "tx#{} {} (kp {:.2}->{:.2}) [{hash_short}]",
                            snap.tx_id, snap.proposal_id, snap.previous.kp, snap.applied.kp
                        ))
                        .color_role(ColorRole::Text),
                    )
                    .push(
                        Button::new("Rollback")
                            .action(format!("calibration:rollback:{}", snap.tx_id)),
                    ),
            );
        }
    }
    col = col.push(hist_card);

    (View::Element(col), cards)
}
