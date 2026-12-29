//! Inspector drawer, EI-01..08 issues, `HitlApprovalCard` (`EI-07`), and Audit Journal pane (`FI-FD4`, `FI-FD5`).

use forma_kernel::{ColorRole, FormaError, NodeId, RiskTier, Role};
use forma_runtime::{ApprovalRequestId, FrameEngine};
use forma_rust_dsl::{
    AlertBanner, Align, Badge, BadgeTone, Card, DataTable, Direction, Element, Mounted,
    SegmentedControl, Text, View,
};

use crate::domain::{HitlResolution, PendingHitlItem};
use crate::ui::{HitlApprovalCard, InspectAppState};

/// Build the right Inspector & HITL governance panel (`EI-07` non-default approve focus).
#[must_use]
pub fn build_inspector_and_hitl_pane(state: &InspectAppState) -> View {
    let mut panel = Element::new(Role::Generic, "HITL Governance Panel")
        .direction(Direction::Column)
        .with_gap(8.0)
        .padding(8.0)
        .fill_role(ColorRole::Surface)
        .border_role(1.0, ColorRole::Border)
        .radii([8.0; 4]);

    // Selected node properties card (`FI-FD2`).
    let mut props = Card::new("Node Properties")
        .push(Text::title("Inspector").color_role(ColorRole::Text))
        .push(
            Text::caption(format!("Selected: {}", state.selected_node_eid))
                .color_role(ColorRole::Text),
        );
    if let Some(node) = find_node(&state.tree_roots, &state.selected_node_eid) {
        props = props
            .push(
                Text::caption(format!(
                    "#{}/g{} | role: {} | dirty: {}",
                    node.node_index, node.generation, node.role, node.dirty_flags
                ))
                .color_role(ColorRole::Text),
            )
            .push(
                Text::caption(format!("name: {} | style: {}", node.name, node.style_role))
                    .color_role(ColorRole::Text),
            );
    }
    panel = panel.push(props);

    // Adaptive env switcher (`FI-FD4`).
    let scheme_idx = usize::from(state.env_preset.scheme.eq_ignore_ascii_case("Light"));
    let contrast_idx = usize::from(
        state
            .env_preset
            .contrast
            .eq_ignore_ascii_case("HighContrast"),
    );
    panel = panel.push(
        Card::new("Adaptive Environment")
            .push(
                SegmentedControl::new("Color Scheme", ["Dark", "Light"], scheme_idx)
                    .action_prefix("env:scheme"),
            )
            .push(
                SegmentedControl::new("Contrast Mode", ["Standard", "HighContrast"], contrast_idx)
                    .action_prefix("env:contrast"),
            ),
    );

    // EI-01..08 ergonomic issues (`FI-FD4`).
    let mut ei_card = Card::new("Ergonomic Issues").push(
        Element::row(6.0)
            .align(Align::Center)
            .push(Text::new("EI Checks").color_role(ColorRole::Text))
            .push(
                Badge::new(format!("{}", state.ergonomic_issues.len())).tone(
                    if state.ergonomic_issues.is_empty() {
                        BadgeTone::Success
                    } else {
                        BadgeTone::Warning
                    },
                ),
            ),
    );
    for issue in state.ergonomic_issues.iter().take(4) {
        ei_card = ei_card.push(
            Text::caption(format!(
                "[{}] {} {}",
                issue.invariant, issue.node_eid, issue.message
            ))
            .color_role(ColorRole::Text),
        );
    }
    panel = panel.push(ei_card);

    // HITL Queue (`FI-FD5`, `EI-07`).
    let items = state.hitl_queue.items();
    panel = panel.push(
        Element::row(6.0)
            .align(Align::Center)
            .push(
                Element::new(Role::Heading, "HITL Queue")
                    .push(Text::title("HITL Queue").color_role(ColorRole::Text)),
            )
            .push(
                Badge::new(format!("{} pending", state.hitl_queue.pending_count())).tone(
                    if state.hitl_queue.pending_count() > 0 {
                        BadgeTone::Danger
                    } else {
                        BadgeTone::Success
                    },
                ),
            ),
    );
    for item in &items {
        panel = panel.push(build_hitl_card(item));
    }

    panel.into()
}

/// Convert a [`PendingHitlItem`] into the canonical recipe [`HitlApprovalCard`].
///
/// The Approve button is marked `.destructive()` (EI-07 blocks Enter/Space default submit)
/// and protected by [`HitlApprovalCard::arm_shield`] after mount.
#[must_use]
pub fn build_hitl_card(item: &PendingHitlItem) -> HitlApprovalCard {
    let risk = match item.risk_tier.to_ascii_lowercase().as_str() {
        "readonly" => RiskTier::ReadOnly,
        "reversible" | "reversiblemutation" => RiskTier::ReversibleMutation,
        _ => RiskTier::Destructive,
    };
    HitlApprovalCard::new(
        ApprovalRequestId(item.numeric_id),
        &item.action,
        risk,
        format!("{} ({})", item.summary, item.boundary),
    )
    .diff_preview(format!("digest: {}", item.params_digest))
    .actions(
        format!("hitl:approve:{}", item.request_id),
        format!("hitl:reject:{}", item.request_id),
    )
    .approved(item.resolution == HitlResolution::Approved)
}

/// Arm the kernel `EI-07` approval shield on every mounted pending HITL Approve button.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if any pending HITL item's approve button is missing
/// from `mounted` so unshielded approval controls fail closed.
pub fn arm_hitl_shields(
    engine: &mut FrameEngine,
    mounted: &Mounted,
    state: &InspectAppState,
) -> Result<(), FormaError> {
    for item in &state.hitl_queue.items() {
        if item.resolution == HitlResolution::Pending {
            let card = build_hitl_card(item);
            if !card.arm_shield(engine, mounted) {
                return Err(FormaError::InvalidOperation {
                    reason: format!(
                        "failed to arm EI-07 approval shield for HITL request `{}`",
                        item.request_id
                    ),
                });
            }
        }
    }
    Ok(())
}

/// Actively move initial keyboard focus onto the safe Reject button of the first pending HITL
/// item (`EI-07`: focus MUST never default to Approve).
pub fn apply_default_safe_focus(
    engine: &mut FrameEngine,
    mounted: &Mounted,
    state: &InspectAppState,
) -> Option<NodeId> {
    let pending = state
        .hitl_queue
        .items()
        .into_iter()
        .find(|item| item.resolution == HitlResolution::Pending)?;
    let safe_action = default_safe_focus_action(&pending);
    let reject_ref = mounted.actions.iter().find(|a| a.name == safe_action)?;
    engine.set_focus(Some(reject_ref.node)).ok()?;
    Some(reject_ref.node)
}

/// Return the safe default focus action name for a HITL item (`EI-07`: NEVER approve).
#[must_use]
pub fn default_safe_focus_action(item: &PendingHitlItem) -> String {
    format!("hitl:reject:{}", item.request_id)
}

/// Build the SHA-256 `AuditJournal` verification and `TransactionLog` rollback pane (`FI-FD5`).
#[must_use]
pub fn build_audit_pane(state: &InspectAppState) -> View {
    let banner = if state.journal_summary.intact {
        AlertBanner::new(
            BadgeTone::Success,
            "Audit Chain OK",
            format!(
                "{} records verified | head {}",
                state.journal_summary.checked_records,
                state
                    .journal_summary
                    .head_hash_hex
                    .chars()
                    .take(12)
                    .collect::<String>()
            ),
        )
    } else {
        AlertBanner::new(
            BadgeTone::Danger,
            "Audit Chain BROKEN",
            format!(
                "Break at line {}: {}",
                state.journal_summary.broken_at_line.unwrap_or(0),
                state
                    .journal_summary
                    .reason
                    .as_deref()
                    .unwrap_or("integrity check failed")
            ),
        )
    };
    let rows: Vec<Vec<String>> = state
        .tx_rows
        .iter()
        .map(|tx| {
            vec![
                format!("CP#{}", tx.checkpoint_id),
                tx.extension.clone(),
                tx.op.clone(),
                tx.state.clone(),
            ]
        })
        .collect();
    let tx_table = DataTable::new(
        "Transaction Checkpoints",
        ["Checkpoint", "Extension", "Operation", "State"],
        rows,
    )
    .compact(true)
    .sticky_header(true)
    .row_action_prefix("tx:rollback");

    Element::new(Role::Generic, "Audit Journal Panel")
        .direction(Direction::Column)
        .with_gap(6.0)
        .push(banner)
        .push(tx_table)
        .into()
}

fn find_node<'a>(
    roots: &'a [crate::domain::TreeNodeRecord],
    eid: &str,
) -> Option<&'a crate::domain::TreeNodeRecord> {
    for node in roots {
        if node.eid == eid {
            return Some(node);
        }
        if let Some(found) = find_node(&node.children, eid) {
            return Some(found);
        }
    }
    None
}
