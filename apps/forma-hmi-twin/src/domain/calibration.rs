//! Non-bypassable 5-step HITL calibration pipeline (`HT-FD5`, `HT-NFD4`).
//!
//! Enforced order:
//! 1. [`DeviceMode`] interlock check (`InterlockLocked` / `EmergencyStop` rejected).
//! 2. [`SafetyBounds`] check (including `is_finite()`, prohibiting `NaN`/`Inf`).
//! 3. Proposal-bound, TTL-enforced, single-use [`HitlLedger::redeem`] verification.
//! 4. [`TransactionLog`] pre-change rollback checkpoint (capped at [`MAX_CALIBRATION_SNAPSHOTS`]).
//! 5. FIPS 180-4 SHA-256 hash-chained [`AuditJournal`] record (in-memory chain and optional disk sink).

use std::collections::BTreeMap;
use std::path::Path;

use forma_ax::{
    AuditJournal, AuditLog, AuditRecord, AuditVerdict, GENESIS_HASH, JournalLine, TransactionLog,
    sha256_hex,
};
use forma_kernel::{CheckpointId, FormaError, InputSource, RiskTier};
use forma_runtime::{ApprovalRequestId, HitlApprovalProof, HitlLedger};
use serde_json::json;

use super::alarm::DeviceMode;
use super::safety_limits::SafetyBounds;

/// Canonical MCP tool name bound to every PID calibration HITL approval proof.
pub const CALIBRATION_TOOL_NAME: &str = "propose_pid_calibration";

/// Default HITL approval token time-to-live (5 minutes, in milliseconds).
pub const DEFAULT_HITL_TTL_MS: u64 = 300_000;

/// Upper bound on retained pre-change rollback snapshots (oldest evicted first).
pub const MAX_CALIBRATION_SNAPSHOTS: usize = 256;

/// Active PID and thermal threshold controller parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PidParams {
    /// Proportional gain.
    pub kp: f32,
    /// Integral gain.
    pub ki: f32,
    /// Derivative gain.
    pub kd: f32,
    /// Thermal alarm threshold in Celsius.
    pub temp_limit_c: f32,
}

impl Default for PidParams {
    fn default() -> Self {
        Self {
            kp: 1.2,
            ki: 0.35,
            kd: 0.12,
            temp_limit_c: 85.0,
        }
    }
}

/// Calibration proposal submitted by an AI diagnostics agent or engineer.
#[derive(Clone, Debug, PartialEq)]
pub struct CalibrationProposal {
    /// Proposal identifier.
    pub proposal_id: String,
    /// Target equipment zone (e.g. `"Zone-A"`).
    pub target_zone: String,
    /// Proposed proportional gain.
    pub kp: f32,
    /// Proposed integral gain.
    pub ki: f32,
    /// Proposed derivative gain.
    pub kd: f32,
    /// Proposed thermal shutdown threshold in Celsius.
    pub temp_limit_c: f32,
    /// Rationale explaining why the adjustment is proposed.
    pub rationale: String,
    /// Optional display identifier of the issued HITL approval token.
    pub hitl_token_id: Option<String>,
}

impl CalibrationProposal {
    /// Projects proposed scalar values into [`PidParams`].
    #[must_use]
    pub const fn params(&self) -> PidParams {
        PidParams {
            kp: self.kp,
            ki: self.ki,
            kd: self.kd,
            temp_limit_c: self.temp_limit_c,
        }
    }
}

/// Saved pre-change checkpoint allowing one-click rollback.
#[derive(Clone, Debug, PartialEq)]
pub struct CalibrationSnapshot {
    /// Transaction checkpoint identifier.
    pub tx_id: u64,
    /// Proposal identifier associated with this commit.
    pub proposal_id: String,
    /// Parameters active before the commit.
    pub previous: PidParams,
    /// Parameters committed by the transaction.
    pub applied: PidParams,
    /// SHA-256 hex hash of the sealed audit record.
    pub audit_hash_hex: String,
}

/// Immutable binding recorded when a human confirms a specific proposal.
#[derive(Clone, Debug, PartialEq, Eq)]
struct IssuedApproval {
    proposal_id: String,
    proposal_digest: u64,
    issued_at_ms: u64,
}

/// Explicit outcome of attempting to commit a [`CalibrationProposal`].
#[derive(Clone, Debug, PartialEq)]
pub enum CalibrationCommitResult {
    /// All 5 pipeline gates passed; parameters updated and sealed in audit chain.
    Applied {
        /// Transaction checkpoint id for rollback.
        tx_id: u64,
        /// Lowercase 64-hex FIPS 180-4 SHA-256 audit hash.
        audit_hash_hex: String,
    },
    /// Rejected at gate 2 due to non-finite or out-of-range parameter.
    RejectedSafetyBounds {
        /// Parameter field name.
        field: String,
        /// Rejected value.
        value: f32,
        /// Inclusive minimum.
        min: f32,
        /// Inclusive maximum.
        max: f32,
    },
    /// Rejected at gate 1 due to hardware interlock or emergency stop.
    RejectedInterlock {
        /// Active safety mode blocking writes.
        mode: DeviceMode,
    },
    /// Rejected at gate 3 because the single-use HITL proof was missing, mismatched (TOCTOU), or replayed.
    RejectedMissingOrReplayedHitl,
    /// Rejected at gate 3 because the issued HITL proof exceeded its TTL or predated `now_ms`.
    RejectedExpiredHitl,
    /// Rejected at gate 4 or 5 because transaction checkpointing or audit journal sealing failed.
    RejectedPersistenceOrTx {
        /// Failure cause description.
        reason: String,
    },
}

/// Stateful coordinator owning active parameters, `HitlLedger`, `TransactionLog`,
/// rollback snapshots, and the SHA-256 audit chain (in-memory + optional disk `AuditJournal`).
#[derive(Debug)]
pub struct CalibrationCoordinator {
    bounds: SafetyBounds,
    active: PidParams,
    hitl: HitlLedger,
    hitl_ttl_ms: u64,
    tx_log: TransactionLog,
    audit_log: AuditLog,
    journal: Option<AuditJournal>,
    tail_hash: String,
    snapshots: BTreeMap<CheckpointId, CalibrationSnapshot>,
    pending_proposals: BTreeMap<ApprovalRequestId, CalibrationProposal>,
    issued_proofs: BTreeMap<u64, IssuedApproval>,
}

impl Default for CalibrationCoordinator {
    fn default() -> Self {
        Self::new(SafetyBounds::default(), PidParams::default())
    }
}

impl CalibrationCoordinator {
    /// Creates an in-memory calibration coordinator (zero filesystem I/O).
    #[must_use]
    pub fn new(bounds: SafetyBounds, initial: PidParams) -> Self {
        Self {
            bounds,
            active: initial,
            hitl: HitlLedger::new(),
            hitl_ttl_ms: DEFAULT_HITL_TTL_MS,
            tx_log: TransactionLog::new(),
            audit_log: AuditLog::new(),
            journal: None,
            tail_hash: GENESIS_HASH.to_owned(),
            snapshots: BTreeMap::new(),
            pending_proposals: BTreeMap::new(),
            issued_proofs: BTreeMap::new(),
        }
    }

    /// Overrides the HITL approval token TTL in milliseconds.
    #[must_use]
    pub const fn with_hitl_ttl_ms(mut self, ttl_ms: u64) -> Self {
        self.hitl_ttl_ms = ttl_ms;
        self
    }

    /// Active HITL approval token TTL in milliseconds.
    #[must_use]
    pub const fn hitl_ttl_ms(&self) -> u64 {
        self.hitl_ttl_ms
    }

    /// Attaches a persistent disk-backed [`AuditJournal`] under `dir`.
    ///
    /// # Errors
    /// Returns an IO error if the journal directory cannot be created or opened.
    pub fn attach_journal_dir(&mut self, dir: &Path) -> std::io::Result<()> {
        let journal = AuditJournal::open(dir)?;
        self.tail_hash = journal.tail_hash().to_owned();
        self.journal = Some(journal);
        Ok(())
    }

    /// Active safety bounds.
    #[must_use]
    pub const fn bounds(&self) -> SafetyBounds {
        self.bounds
    }

    /// Currently applied PID parameters.
    #[must_use]
    pub const fn active_params(&self) -> PidParams {
        self.active
    }

    /// Read-only reference to the underlying [`HitlLedger`].
    #[must_use]
    pub const fn hitl(&self) -> &HitlLedger {
        &self.hitl
    }

    /// Read-only reference to the underlying [`TransactionLog`].
    #[must_use]
    pub const fn transactions(&self) -> &TransactionLog {
        &self.tx_log
    }

    /// Read-only reference to the in-memory [`AuditLog`].
    #[must_use]
    pub const fn audit_log(&self) -> &AuditLog {
        &self.audit_log
    }

    /// Latest sealed FIPS 180-4 SHA-256 hex digest in the audit chain.
    #[must_use]
    pub fn tail_hash(&self) -> &str {
        &self.tail_hash
    }

    /// Returns all committed calibration rollback snapshots (oldest to newest).
    #[must_use]
    pub fn history(&self) -> Vec<CalibrationSnapshot> {
        self.snapshots.values().cloned().collect()
    }

    /// Returns pending HITL proposals paired with their request ids.
    #[must_use]
    pub fn pending_proposals(&self) -> Vec<(ApprovalRequestId, CalibrationProposal)> {
        self.pending_proposals
            .iter()
            .map(|(id, p)| (*id, p.clone()))
            .collect()
    }

    /// Validates bounds before enqueuing a proposal for human HITL confirmation.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] when parameters are out-of-range or non-finite,
    /// or [`FormaError::ApprovalQueueFull`] if the HITL pending queue is saturated.
    pub fn submit_proposal(
        &mut self,
        proposal: CalibrationProposal,
    ) -> Result<ApprovalRequestId, FormaError> {
        if let Err(v) =
            self.bounds
                .validate(proposal.kp, proposal.ki, proposal.kd, proposal.temp_limit_c)
        {
            return Err(FormaError::InvalidOperation {
                reason: format!("{}={} outside [{}, {}]", v.field, v.value, v.min, v.max),
            });
        }
        let id = self.hitl.request_approval(CALIBRATION_TOOL_NAME)?;
        self.pending_proposals.insert(id, proposal);
        Ok(id)
    }

    /// Confirms a pending proposal strictly from [`InputSource::Human`], binding the
    /// issued proof serial to that exact proposal's ID, digest, and issuance timestamp.
    ///
    /// # Errors
    /// Returns [`FormaError::HitlApprovalRequired`] if `source != InputSource::Human` or unknown.
    pub fn confirm_proposal(
        &mut self,
        request_id: ApprovalRequestId,
        source: InputSource,
        now_ms: u64,
    ) -> Result<HitlApprovalProof, FormaError> {
        let proof = self.hitl.confirm(request_id, source)?;
        let Some(proposal) = self.pending_proposals.remove(&request_id) else {
            let _ = self.hitl.redeem(&proof);
            return Err(FormaError::HitlApprovalRequired {
                tool: CALIBRATION_TOOL_NAME.to_owned(),
            });
        };
        let digest = proposal_digest(&proposal);
        self.issued_proofs.insert(
            proof.serial(),
            IssuedApproval {
                proposal_id: proposal.proposal_id,
                proposal_digest: digest,
                issued_at_ms: now_ms,
            },
        );
        Ok(proof)
    }

    /// Cancels and removes a pending proposal by `request_id`.
    ///
    /// # Errors
    /// Returns [`FormaError::HitlApprovalRequired`] if `request_id` is unknown.
    pub fn reject_proposal(&mut self, request_id: ApprovalRequestId) -> Result<(), FormaError> {
        let _ = self.hitl.cancel(request_id)?;
        let _ = self.pending_proposals.remove(&request_id);
        Ok(())
    }

    /// Executes the non-bypassable 5-step calibration commit pipeline:
    /// 1. [`DeviceMode`] interlock check.
    /// 2. [`SafetyBounds`] finiteness & hard-clamp check.
    /// 3. Proposal-bound, TTL-enforced, single-use [`HitlLedger::redeem`].
    /// 4. [`TransactionLog`] rollback checkpoint creation.
    /// 5. FIPS 180-4 SHA-256 [`AuditJournal`] sealing.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_calibration(
        &mut self,
        proposal: &CalibrationProposal,
        proof: Option<&HitlApprovalProof>,
        mode: DeviceMode,
        actor: &str,
        session: &str,
        tick_ns: u64,
        now_ms: u64,
    ) -> CalibrationCommitResult {
        let digest = proposal_digest(proposal);

        // Step 1: Hardware interlock / E-Stop check.
        if mode.blocks_writes() {
            let _ = self.seal_audit(
                actor,
                session,
                tick_ns,
                CALIBRATION_TOOL_NAME,
                RiskTier::Destructive,
                AuditVerdict::Blocked,
                None,
                digest,
            );
            return CalibrationCommitResult::RejectedInterlock { mode };
        }

        // Step 2: SafetyBounds hard clamp (including is_finite()).
        if let Err(v) =
            self.bounds
                .validate(proposal.kp, proposal.ki, proposal.kd, proposal.temp_limit_c)
        {
            let _ = self.seal_audit(
                actor,
                session,
                tick_ns,
                CALIBRATION_TOOL_NAME,
                RiskTier::Destructive,
                AuditVerdict::Blocked,
                None,
                digest,
            );
            return CalibrationCommitResult::RejectedSafetyBounds {
                field: v.field,
                value: v.value,
                min: v.min,
                max: v.max,
            };
        }

        // Step 3: Proposal-bound, TTL-checked, single-use HITL proof.
        let Some(proof) = proof else {
            let _ = self.seal_audit(
                actor,
                session,
                tick_ns,
                CALIBRATION_TOOL_NAME,
                RiskTier::Destructive,
                AuditVerdict::Blocked,
                None,
                digest,
            );
            return CalibrationCommitResult::RejectedMissingOrReplayedHitl;
        };
        if proof.tool() != CALIBRATION_TOOL_NAME {
            let _ = self.issued_proofs.remove(&proof.serial());
            let _ = self.hitl.redeem(proof);
            let _ = self.seal_audit(
                actor,
                session,
                tick_ns,
                CALIBRATION_TOOL_NAME,
                RiskTier::Destructive,
                AuditVerdict::Blocked,
                None,
                digest,
            );
            return CalibrationCommitResult::RejectedMissingOrReplayedHitl;
        }
        let Some(issued) = self.issued_proofs.remove(&proof.serial()) else {
            let _ = self.hitl.redeem(proof);
            let _ = self.seal_audit(
                actor,
                session,
                tick_ns,
                CALIBRATION_TOOL_NAME,
                RiskTier::Destructive,
                AuditVerdict::Blocked,
                None,
                digest,
            );
            return CalibrationCommitResult::RejectedMissingOrReplayedHitl;
        };
        // Burn proof in ledger on any mismatch/expiry so it can never be replayed.
        if issued.proposal_id != proposal.proposal_id || issued.proposal_digest != digest {
            let _ = self.hitl.redeem(proof);
            let _ = self.seal_audit(
                actor,
                session,
                tick_ns,
                CALIBRATION_TOOL_NAME,
                RiskTier::Destructive,
                AuditVerdict::Blocked,
                None,
                digest,
            );
            return CalibrationCommitResult::RejectedMissingOrReplayedHitl;
        }
        if now_ms < issued.issued_at_ms
            || now_ms.saturating_sub(issued.issued_at_ms) > self.hitl_ttl_ms
        {
            let _ = self.hitl.redeem(proof);
            let _ = self.seal_audit(
                actor,
                session,
                tick_ns,
                CALIBRATION_TOOL_NAME,
                RiskTier::Destructive,
                AuditVerdict::Blocked,
                None,
                digest,
            );
            return CalibrationCommitResult::RejectedExpiredHitl;
        }
        if self.hitl.redeem(proof).is_err() {
            let _ = self.seal_audit(
                actor,
                session,
                tick_ns,
                CALIBRATION_TOOL_NAME,
                RiskTier::Destructive,
                AuditVerdict::Blocked,
                None,
                digest,
            );
            return CalibrationCommitResult::RejectedMissingOrReplayedHitl;
        }

        // Step 4: TransactionLog pre-change rollback checkpoint.
        let handle =
            match self
                .tx_log
                .begin_reversible("forma-hmi-twin", CALIBRATION_TOOL_NAME, tick_ns)
            {
                Ok(h) => h,
                Err(err) => {
                    let _ = self.seal_audit(
                        actor,
                        session,
                        tick_ns,
                        CALIBRATION_TOOL_NAME,
                        RiskTier::Destructive,
                        AuditVerdict::Blocked,
                        None,
                        digest,
                    );
                    return CalibrationCommitResult::RejectedPersistenceOrTx {
                        reason: format!("tx begin failed: {err}"),
                    };
                }
            };
        let Some(checkpoint) = self.tx_log.checkpoint_of(&handle) else {
            let _ = self.tx_log.rollback(handle);
            return CalibrationCommitResult::RejectedPersistenceOrTx {
                reason: "tx checkpoint missing".to_owned(),
            };
        };

        // Step 5: Seal FIPS 180-4 SHA-256 audit hash before committing active params;
        // roll back the open transaction cleanly if persistence fails.
        let audit_hash_hex = match self.seal_audit(
            actor,
            session,
            tick_ns,
            CALIBRATION_TOOL_NAME,
            RiskTier::Destructive,
            AuditVerdict::Approved,
            Some(checkpoint),
            digest,
        ) {
            Ok(hash) => hash,
            Err(err) => {
                let _ = self.tx_log.rollback(handle);
                return CalibrationCommitResult::RejectedPersistenceOrTx {
                    reason: format!("audit journal write failed: {err}"),
                };
            }
        };

        if let Err(err) = self.tx_log.commit(handle) {
            return CalibrationCommitResult::RejectedPersistenceOrTx {
                reason: format!("tx commit failed: {err}"),
            };
        }

        let previous = self.active;
        let applied = proposal.params();
        self.active = applied;
        self.record_snapshot(
            checkpoint,
            CalibrationSnapshot {
                tx_id: checkpoint.0,
                proposal_id: proposal.proposal_id.clone(),
                previous,
                applied,
                audit_hash_hex: audit_hash_hex.clone(),
            },
        );

        CalibrationCommitResult::Applied {
            tx_id: checkpoint.0,
            audit_hash_hex,
        }
    }

    fn record_snapshot(&mut self, checkpoint: CheckpointId, snapshot: CalibrationSnapshot) {
        while self.snapshots.len() >= MAX_CALIBRATION_SNAPSHOTS {
            let Some(oldest) = self.snapshots.keys().next().copied() else {
                break;
            };
            let _ = self.snapshots.remove(&oldest);
        }
        self.snapshots.insert(checkpoint, snapshot);
    }

    /// Restores the parameters recorded prior to `tx_id` and seals a rollback audit record.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if interlocked or journal write fails, or
    /// [`FormaError::TransactionStale`] if `tx_id` does not match an available rollback snapshot.
    pub fn rollback_to(
        &mut self,
        tx_id: u64,
        mode: DeviceMode,
        actor: &str,
        session: &str,
        tick_ns: u64,
    ) -> Result<PidParams, FormaError> {
        if mode.blocks_writes() {
            return Err(FormaError::InvalidOperation {
                reason: format!("rollback blocked while device mode is {}", mode.label()),
            });
        }
        let cp = CheckpointId(tx_id);
        let Some(snapshot) = self.snapshots.get(&cp).cloned() else {
            return Err(FormaError::TransactionStale { checkpoint: cp });
        };
        let handle =
            self.tx_log
                .begin_reversible("forma-hmi-twin", "rollback_calibration", tick_ns)?;
        let rollback_cp = self.tx_log.rollback(handle)?;
        let digest = params_fnv1a(&snapshot.previous);
        let _ = self
            .seal_audit(
                actor,
                session,
                tick_ns,
                "rollback_calibration",
                RiskTier::ReversibleMutation,
                AuditVerdict::Allowed,
                Some(rollback_cp),
                digest,
            )
            .map_err(|err| FormaError::InvalidOperation {
                reason: format!("audit journal write failed during rollback: {err}"),
            })?;
        self.active = snapshot.previous;
        Ok(self.active)
    }

    #[allow(clippy::too_many_arguments)]
    fn seal_audit(
        &mut self,
        actor: &str,
        session: &str,
        tick_ns: u64,
        tool: &str,
        risk: RiskTier,
        verdict: AuditVerdict,
        checkpoint: Option<CheckpointId>,
        params_digest: u64,
    ) -> std::io::Result<String> {
        let seq = self
            .audit_log
            .push(tick_ns, tool, risk, verdict, checkpoint, params_digest);
        let record = AuditRecord {
            seq,
            tick_ns,
            tool: tool.to_owned(),
            risk,
            verdict,
            checkpoint,
            params_digest,
        };
        if let Some(journal) = self.journal.as_mut() {
            let hash = journal.append(actor, session, &record)?;
            self.tail_hash = hash.clone();
            return Ok(hash);
        }
        let line = JournalLine::of_record(actor, session, &self.tail_hash, &record);
        let canonical = line.canonical_json().to_string();
        let hash = sha256_hex(canonical.as_bytes());
        self.tail_hash = hash.clone();
        Ok(hash)
    }
}

fn proposal_digest(p: &CalibrationProposal) -> u64 {
    let payload = json!({
        "id": p.proposal_id,
        "zone": p.target_zone,
        "kp": p.kp,
        "ki": p.ki,
        "kd": p.kd,
        "temp_limit_c": p.temp_limit_c,
    })
    .to_string();
    fnv1a_64(payload.as_bytes())
}

fn params_fnv1a(p: &PidParams) -> u64 {
    let payload = json!({
        "kp": p.kp,
        "ki": p.ki,
        "kd": p.kd,
        "temp_limit_c": p.temp_limit_c,
    })
    .to_string();
    fnv1a_64(payload.as_bytes())
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    use forma_ax::verify_dir;

    use super::*;

    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    fn sample_proposal(id: &str, kp: f32) -> CalibrationProposal {
        CalibrationProposal {
            proposal_id: id.to_owned(),
            target_zone: "Zone-A".to_owned(),
            kp,
            ki: 0.4,
            kd: 0.18,
            temp_limit_c: 82.0,
            rationale: "Reduce thermal overshoot".to_owned(),
            hitl_token_id: None,
        }
    }

    #[test]
    fn five_step_pipeline_blocks_interlock_bounds_missing_and_replay_then_commits_and_rolls_back() {
        let mut coord = CalibrationCoordinator::default();
        let initial = coord.active_params();

        let dir = std::env::temp_dir().join(format!(
            "forma-hmi-twin-cal-{}-{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        coord.attach_journal_dir(&dir).unwrap();

        // 1. Interlock blocks writes even with valid bounds.
        let p_ok = sample_proposal("prop-1", 1.8);
        assert_eq!(
            coord.commit_calibration(&p_ok, None, DeviceMode::EmergencyStop, "op", "s1", 10, 100),
            CalibrationCommitResult::RejectedInterlock {
                mode: DeviceMode::EmergencyStop
            }
        );

        // 2. Bounds check blocks out-of-range & NaN.
        let p_oob = sample_proposal("prop-oob", 9.9);
        assert!(matches!(
            coord.commit_calibration(&p_oob, None, DeviceMode::Normal, "op", "s1", 20, 100),
            CalibrationCommitResult::RejectedSafetyBounds { ref field, .. } if field == "kp"
        ));
        let p_nan = sample_proposal("prop-nan", f32::NAN);
        assert!(matches!(
            coord.commit_calibration(&p_nan, None, DeviceMode::Normal, "op", "s1", 21, 100),
            CalibrationCommitResult::RejectedSafetyBounds { ref field, .. } if field == "kp"
        ));

        // 3. Missing HITL proof & Agent confirmation rejected.
        assert_eq!(
            coord.commit_calibration(&p_ok, None, DeviceMode::Normal, "op", "s1", 30, 100),
            CalibrationCommitResult::RejectedMissingOrReplayedHitl
        );
        let req = coord.submit_proposal(p_ok.clone()).unwrap();
        assert!(
            coord
                .confirm_proposal(req, InputSource::Agent, 100)
                .is_err()
        );

        // 4 + 5. Human confirmation issues proposal-bound single-use proof, commits, checkpoints, seals SHA-256.
        let proof = coord
            .confirm_proposal(req, InputSource::Human, 1_000)
            .unwrap();
        assert!(coord.pending_proposals().is_empty());
        let (tx_id, hash) = match coord.commit_calibration(
            &p_ok,
            Some(&proof),
            DeviceMode::Normal,
            "op",
            "s1",
            40,
            1_500,
        ) {
            CalibrationCommitResult::Applied {
                tx_id,
                audit_hash_hex,
            } => (tx_id, audit_hash_hex),
            other => panic!("expected Applied, got {other:?}"),
        };
        assert_eq!(hash.len(), 64);
        assert_eq!(coord.active_params().kp, 1.8);
        assert_eq!(coord.tail_hash(), hash);

        // Replay of the same proof MUST be rejected.
        assert_eq!(
            coord.commit_calibration(
                &p_ok,
                Some(&proof),
                DeviceMode::Normal,
                "op",
                "s1",
                50,
                1_600
            ),
            CalibrationCommitResult::RejectedMissingOrReplayedHitl
        );

        // Rollback restores pre-change PID values.
        let restored = coord
            .rollback_to(tx_id, DeviceMode::Normal, "op", "s1", 60)
            .unwrap();
        assert_eq!(restored, initial);
        assert_eq!(coord.active_params(), initial);

        let report = verify_dir(&dir);
        assert_eq!(report.first_break, None);
        assert!(report.records >= 6);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn proof_for_proposal_a_cannot_commit_proposal_b_and_preserves_duplicate_pending_requests() {
        let mut coord = CalibrationCoordinator::default();
        let prop_a = sample_proposal("dup-id", 1.3);
        let prop_b = sample_proposal("dup-id", 5.0);

        let req_a = coord.submit_proposal(prop_a.clone()).unwrap();
        let req_b = coord.submit_proposal(prop_b.clone()).unwrap();
        let proof_a = coord
            .confirm_proposal(req_a, InputSource::Human, 1_000)
            .unwrap();

        // Confirming req_a MUST remove only req_a, leaving req_b intact.
        let remaining = coord.pending_proposals();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].0, req_b);

        // TOCTOU: proof bound to A (kp=1.3) MUST NOT authorize B (kp=5.0).
        assert_eq!(
            coord.commit_calibration(
                &prop_b,
                Some(&proof_a),
                DeviceMode::Normal,
                "op",
                "s1",
                10,
                1_100
            ),
            CalibrationCommitResult::RejectedMissingOrReplayedHitl
        );
        assert_eq!(coord.active_params(), PidParams::default());

        // Mismatch burned proof_a, so replaying it for prop_a MUST also fail.
        assert_eq!(
            coord.commit_calibration(
                &prop_a,
                Some(&proof_a),
                DeviceMode::Normal,
                "op",
                "s1",
                11,
                1_150
            ),
            CalibrationCommitResult::RejectedMissingOrReplayedHitl
        );
    }

    #[test]
    fn expired_or_backdated_hitl_proof_is_rejected_and_audited() {
        let mut coord = CalibrationCoordinator::default().with_hitl_ttl_ms(5_000);
        let prop = sample_proposal("exp-1", 1.6);
        let req = coord.submit_proposal(prop.clone()).unwrap();
        let proof = coord
            .confirm_proposal(req, InputSource::Human, 10_000)
            .unwrap();

        let before = coord.audit_log().records().len();
        assert_eq!(
            coord.commit_calibration(
                &prop,
                Some(&proof),
                DeviceMode::Normal,
                "op",
                "s1",
                20,
                15_001
            ),
            CalibrationCommitResult::RejectedExpiredHitl
        );
        assert_eq!(coord.audit_log().records().len(), before + 1);
        assert_eq!(
            coord.audit_log().records().last().unwrap().verdict,
            AuditVerdict::Blocked
        );

        // Backdated clock must also be rejected.
        let req2 = coord.submit_proposal(prop.clone()).unwrap();
        let proof2 = coord
            .confirm_proposal(req2, InputSource::Human, 20_000)
            .unwrap();
        assert_eq!(
            coord.commit_calibration(
                &prop,
                Some(&proof2),
                DeviceMode::Normal,
                "op",
                "s1",
                21,
                19_999
            ),
            CalibrationCommitResult::RejectedExpiredHitl
        );
    }

    #[test]
    fn snapshots_ring_caps_at_max_calibration_snapshots() {
        let mut coord = CalibrationCoordinator::default();
        for i in 0..=(MAX_CALIBRATION_SNAPSHOTS + 2) {
            let prop = sample_proposal(&format!("cap-{i}"), 1.0 + (i as f32 * 0.005));
            let req = coord.submit_proposal(prop.clone()).unwrap();
            let proof = coord
                .confirm_proposal(req, InputSource::Human, 1_000 + i as u64)
                .unwrap();
            let res = coord.commit_calibration(
                &prop,
                Some(&proof),
                DeviceMode::Normal,
                "op",
                "s1",
                i as u64,
                1_000 + i as u64,
            );
            assert!(matches!(res, CalibrationCommitResult::Applied { .. }));
        }
        assert_eq!(coord.history().len(), MAX_CALIBRATION_SNAPSHOTS);
        assert_eq!(coord.history()[0].tx_id, 3);
    }
}
