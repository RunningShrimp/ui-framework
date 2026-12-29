//! HITL pending approval queue with single-use anti-replay enforcement (`FI-FD5`, `EI-07`).

use std::collections::BTreeSet;

use forma_kernel::FormaError;

/// Maximum pending HITL approval requests (matches `forma_runtime::MAX_PENDING_APPROVALS`).
pub const MAX_PENDING_HITL: usize = 64;
/// Maximum retained HITL items (pending + resolved history) to bound memory.
pub const MAX_HITL_HISTORY: usize = 256;
/// Maximum remembered consumed request IDs for replay rejection.
pub const MAX_CONSUMED_IDS: usize = 1024;

/// Resolution state for a queued HITL approval item.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HitlResolution {
    /// Awaiting explicit human decision.
    #[default]
    Pending,
    /// Approved once by a human operator.
    Approved,
    /// Explicitly rejected by a human operator.
    Rejected,
}

/// Pending or resolved high-risk operation awaiting HITL governance (`FI-FD5`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingHitlItem {
    /// Stable request identifier.
    pub request_id: String,
    /// Matching kernel `HitlLedger` numeric ID.
    pub numeric_id: u64,
    /// Requested action or tool name.
    pub action: String,
    /// Risk tier label (e.g. `"Destructive"`).
    pub risk_tier: String,
    /// Human-readable operation summary.
    pub summary: String,
    /// SHA/FNV parameter digest (raw secrets omitted).
    pub params_digest: String,
    /// Untrusted boundary marker.
    pub boundary: String,
    /// Current resolution state.
    pub resolution: HitlResolution,
    /// Single-use latch preventing replay after approval or rejection.
    pub consumed: bool,
}

/// Transaction checkpoint row displayed in the Audit pane (`FI-FD5`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TxCheckpointRow {
    /// Monotonic sequence number.
    pub seq: u64,
    /// Checkpoint identifier.
    pub checkpoint_id: u64,
    /// Extension or subsystem name.
    pub extension: String,
    /// Operation description.
    pub op: String,
    /// Virtual clock timestamp (ns).
    pub tick_ns: u64,
    /// State label (`"Open"` / `"Committed"` / `"RolledBack"`).
    pub state: String,
}

/// In-memory HITL queue enforcing single-use anti-replay, TOCTOU digest binding, and bounds.
#[derive(Clone, Debug, Default)]
pub struct HitlQueue {
    items: Vec<PendingHitlItem>,
    consumed_ids: BTreeSet<String>,
}

impl HitlQueue {
    /// Create an empty HITL queue.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            items: Vec::new(),
            consumed_ids: BTreeSet::new(),
        }
    }

    /// Enqueue a new pending request, rejecting duplicates, replayed IDs, and saturation.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `request_id` already exists/was consumed or
    /// queue/replay-guard bounds are reached.
    pub fn enqueue(&mut self, item: PendingHitlItem) -> Result<(), FormaError> {
        if self.consumed_ids.contains(&item.request_id)
            || self.items.iter().any(|i| i.request_id == item.request_id)
        {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "duplicate or already-consumed HITL request `{}`",
                    item.request_id
                ),
            });
        }
        if self.pending_count() >= MAX_PENDING_HITL {
            return Err(FormaError::InvalidOperation {
                reason: format!("HITL queue saturated ({MAX_PENDING_HITL} pending)"),
            });
        }
        if self.consumed_ids.len() >= MAX_CONSUMED_IDS {
            return Err(FormaError::InvalidOperation {
                reason: format!("HITL replay ledger saturated ({MAX_CONSUMED_IDS} consumed IDs)"),
            });
        }
        while self.items.len() >= MAX_HITL_HISTORY {
            let Some(pos) = self.items.iter().position(|i| i.consumed) else {
                break;
            };
            self.items.remove(pos);
        }
        self.items.push(item);
        Ok(())
    }

    /// Approve a pending request once; enforces human confirmation and TOCTOU action/digest match.
    ///
    /// # Errors
    /// Returns [`FormaError::HitlApprovalRequired`] if `human_confirmed` is `false`, or
    /// [`FormaError::InvalidOperation`] on missing ID, replay, or action/digest mismatch.
    pub fn approve(
        &mut self,
        request_id: &str,
        expected_action: &str,
        expected_params_digest: &str,
        human_confirmed: bool,
    ) -> Result<PendingHitlItem, FormaError> {
        let Some(item) = self.items.iter_mut().find(|i| i.request_id == request_id) else {
            return Err(FormaError::InvalidOperation {
                reason: format!("unknown HITL request `{request_id}`"),
            });
        };
        if !human_confirmed {
            return Err(FormaError::HitlApprovalRequired {
                tool: item.action.clone(),
            });
        }
        if item.consumed || self.consumed_ids.contains(request_id) {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "HITL request `{request_id}` already consumed (single-use replay rejected)"
                ),
            });
        }
        if item.action != expected_action || item.params_digest != expected_params_digest {
            return Err(FormaError::InvalidOperation {
                reason: format!("HITL proposal mismatch for `{request_id}` (TOCTOU swap rejected)"),
            });
        }
        item.consumed = true;
        item.resolution = HitlResolution::Approved;
        self.consumed_ids.insert(item.request_id.clone());
        Ok(item.clone())
    }

    /// Reject a pending request and consume it so it cannot later be replayed as approved.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if the request is missing or already consumed.
    pub fn reject(&mut self, request_id: &str) -> Result<PendingHitlItem, FormaError> {
        let Some(item) = self.items.iter_mut().find(|i| i.request_id == request_id) else {
            return Err(FormaError::InvalidOperation {
                reason: format!("unknown HITL request `{request_id}`"),
            });
        };
        if item.consumed || self.consumed_ids.contains(request_id) {
            return Err(FormaError::InvalidOperation {
                reason: format!("HITL request `{request_id}` already consumed"),
            });
        }
        item.consumed = true;
        item.resolution = HitlResolution::Rejected;
        self.consumed_ids.insert(item.request_id.clone());
        Ok(item.clone())
    }

    /// Count unresolved pending items.
    #[must_use]
    pub fn pending_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| !i.consumed && i.resolution == HitlResolution::Pending)
            .count()
    }

    /// Return an owned snapshot of all queued items.
    #[must_use]
    pub fn items(&self) -> Vec<PendingHitlItem> {
        self.items.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::session::UI_STATE_BOUNDARY;

    fn sample_item(id: &str) -> PendingHitlItem {
        PendingHitlItem {
            request_id: id.into(),
            numeric_id: 1,
            action: "drop_cache".into(),
            risk_tier: "Destructive".into(),
            summary: "Clear persisted node state cache".into(),
            params_digest: "fnv1a:9f12c4".into(),
            boundary: UI_STATE_BOUNDARY.into(),
            resolution: HitlResolution::Pending,
            consumed: false,
        }
    }

    #[test]
    fn hitl_queue_blocks_non_human_toctou_and_single_use_replay() {
        let mut q = HitlQueue::new();
        assert!(q.enqueue(sample_item("req-1")).is_ok());
        assert!(matches!(
            q.approve("req-1", "drop_cache", "fnv1a:9f12c4", false),
            Err(FormaError::HitlApprovalRequired { .. })
        ));
        // Proposal swap (action or digest mismatch) must be rejected without consuming.
        assert!(
            q.approve("req-1", "other_action", "fnv1a:9f12c4", true)
                .is_err()
        );
        assert!(
            q.approve("req-1", "drop_cache", "fnv1a:000000", true)
                .is_err()
        );
        assert_eq!(q.pending_count(), 1);
        let approved = q.approve("req-1", "drop_cache", "fnv1a:9f12c4", true);
        assert!(approved.is_ok());
        assert_eq!(q.pending_count(), 0);
        // Second redemption and re-enqueue of consumed ID must fail.
        assert!(
            q.approve("req-1", "drop_cache", "fnv1a:9f12c4", true)
                .is_err()
        );
        assert!(q.reject("req-1").is_err());
        assert!(q.enqueue(sample_item("req-1")).is_err());
    }

    #[test]
    fn hitl_queue_rejected_item_cannot_be_approved_later() {
        let mut q = HitlQueue::new();
        assert!(q.enqueue(sample_item("req-2")).is_ok());
        assert!(q.reject("req-2").is_ok());
        assert!(
            q.approve("req-2", "drop_cache", "fnv1a:9f12c4", true)
                .is_err()
        );
    }

    #[test]
    fn hitl_queue_bounds_history_while_preserving_replay_watermark() {
        let mut q = HitlQueue::new();
        for i in 0..(MAX_HITL_HISTORY + 10) {
            let id = format!("hist-{i}");
            let mut item = sample_item(&id);
            item.numeric_id = i as u64;
            assert!(q.enqueue(item).is_ok());
            assert!(q.reject(&id).is_ok());
        }
        assert!(q.items().len() <= MAX_HITL_HISTORY);
        // Even evicted oldest ID remains blocked from replay re-enqueue.
        assert!(q.enqueue(sample_item("hist-0")).is_err());
    }
}
