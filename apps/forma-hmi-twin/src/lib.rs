//! `Forma-HMI-Twin`: dual-target industrial edge HMI & companion console (`SPEC-V3-05` `R2`).

pub mod domain;
pub mod recipes;
pub mod transport;
#[cfg(feature = "console")]
pub mod ui_console;
#[cfg(feature = "device")]
pub mod ui_device;

use forma_kernel::{FormaError, InputSource};
use serde_json::{Value, json};

use domain::{
    AlarmSeverity, CalibrationCommitResult, CalibrationCoordinator, CalibrationProposal,
    ContinuityProjection, DEFAULT_HITL_TTL_MS, TwinState,
};
use transport::{HmiMcpBridge, TwinSyncQueue};

/// Runs a deterministic HIL verification scenario by name and returns structured JSON.
///
/// Supported scenarios: `"fault_alarm_interlock"`, `"out_of_bounds"`, `"hitl_lifecycle"`,
/// `"hitl_expiry"`, `"fhmc_whitelist"`, `"offline_autonomous"`, `"all"`.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `scenario` is unknown.
pub fn run_hil_scenario(scenario: &str) -> Result<Value, FormaError> {
    match scenario {
        "fault_alarm_interlock" => Ok(scenario_fault_alarm_interlock()),
        "out_of_bounds" => Ok(scenario_out_of_bounds()),
        "hitl_lifecycle" => Ok(scenario_hitl_lifecycle()),
        "hitl_expiry" => Ok(scenario_hitl_expiry()),
        "fhmc_whitelist" => Ok(scenario_fhmc_whitelist()),
        "offline_autonomous" => Ok(scenario_offline_autonomous()),
        "all" => Ok(json!({
            "fault_alarm_interlock": scenario_fault_alarm_interlock(),
            "out_of_bounds": scenario_out_of_bounds(),
            "hitl_lifecycle": scenario_hitl_lifecycle(),
            "hitl_expiry": scenario_hitl_expiry(),
            "fhmc_whitelist": scenario_fhmc_whitelist(),
            "offline_autonomous": scenario_offline_autonomous(),
        })),
        other => Err(FormaError::InvalidOperation {
            reason: format!("unknown HIL scenario: {other}"),
        }),
    }
}

fn scenario_fault_alarm_interlock() -> Value {
    let mut bridge = HmiMcpBridge::new(
        TwinState::seeded("edge-01", "Zone-A"),
        CalibrationCoordinator::default(),
    );
    let _ = bridge.ingest_sample(domain::TelemetrySample {
        ts_ms: 8_000,
        temp_c: 88.5,
        motor_rpm: 1510.0,
        current_a: 7.8,
        load_pct: 92.0,
    });
    let critical_mode = bridge.twin().mode();
    let prop = CalibrationProposal {
        proposal_id: "hil-interlock".to_owned(),
        target_zone: "Zone-A".to_owned(),
        kp: 1.5,
        ki: 0.35,
        kd: 0.12,
        temp_limit_c: 85.0,
        rationale: "Attempt write during interlock".to_owned(),
        hitl_token_id: None,
    };
    let blocked_by_interlock = matches!(
        bridge.apply_calibration(&prop, None, "hil", "s1", 8_001, 8_001),
        CalibrationCommitResult::RejectedInterlock { .. }
    );
    let estop_id = bridge.raise_alarm(AlarmSeverity::EStop, "ALM-ESTOP", "HIL E-Stop", 8_010);
    let estop_mode = bridge.twin().mode();
    let reset_without_ack = bridge.reset_estop();
    let _ = bridge.acknowledge_alarm(estop_id);
    let reset_with_ack = bridge.reset_estop();
    json!({
        "critical_mode": critical_mode.label(),
        "blocked_by_interlock": blocked_by_interlock,
        "estop_mode": estop_mode.label(),
        "reset_without_ack": reset_without_ack,
        "reset_with_ack": reset_with_ack,
    })
}

fn scenario_out_of_bounds() -> Value {
    let mut coord = CalibrationCoordinator::default();
    let oob_kp = CalibrationProposal {
        proposal_id: "hil-oob-kp".to_owned(),
        target_zone: "Zone-A".to_owned(),
        kp: 12.0,
        ki: 0.35,
        kd: 0.12,
        temp_limit_c: 85.0,
        rationale: "Excessive gain".to_owned(),
        hitl_token_id: None,
    };
    let nan_kd = CalibrationProposal {
        kd: f32::NAN,
        kp: 1.5,
        proposal_id: "hil-nan-kd".to_owned(),
        ..oob_kp.clone()
    };
    let kp_rejected = matches!(
        coord.commit_calibration(&oob_kp, None, domain::DeviceMode::Normal, "hil", "s1", 10, 100),
        CalibrationCommitResult::RejectedSafetyBounds { ref field, .. } if field == "kp"
    );
    let nan_rejected = matches!(
        coord.commit_calibration(&nan_kd, None, domain::DeviceMode::Normal, "hil", "s1", 11, 100),
        CalibrationCommitResult::RejectedSafetyBounds { ref field, .. } if field == "kd"
    );
    json!({
        "kp_rejected": kp_rejected,
        "nan_rejected": nan_rejected,
        "submit_oob_rejected": coord.submit_proposal(oob_kp).is_err(),
    })
}

fn scenario_hitl_lifecycle() -> Value {
    let mut bridge = HmiMcpBridge::new(
        TwinState::seeded("edge-01", "Zone-A"),
        CalibrationCoordinator::default(),
    );
    let initial_kp = bridge.calibration().active_params().kp;
    let prop = CalibrationProposal {
        proposal_id: "hil-hitl-1".to_owned(),
        target_zone: "Zone-A".to_owned(),
        kp: 1.75,
        ki: 0.38,
        kd: 0.15,
        temp_limit_c: 83.0,
        rationale: "Damp overshoot".to_owned(),
        hitl_token_id: None,
    };
    let tampered = CalibrationProposal {
        kp: 4.9,
        ..prop.clone()
    };
    let missing_rejected = matches!(
        bridge.apply_calibration(&prop, None, "hil", "s1", 100, 1_000),
        CalibrationCommitResult::RejectedMissingOrReplayedHitl
    );

    // TOCTOU: proof bound to `prop` must reject modified `tampered` proposal.
    let toctou_rejected = bridge
        .propose_calibration(prop.clone())
        .ok()
        .and_then(|req| bridge.confirm_proposal(req, InputSource::Human, 1_000).ok())
        .is_some_and(|proof| {
            matches!(
                bridge.apply_calibration(&tampered, Some(&proof), "operator", "hil", 105, 1_050),
                CalibrationCommitResult::RejectedMissingOrReplayedHitl
            )
        });

    let req_ok = bridge.propose_calibration(prop.clone()).ok();
    let (agent_rejected, applied, tx_id, hash_len, replay_rejected, rolled_back_kp) =
        if let Some(req) = req_ok {
            let agent_rej = bridge
                .confirm_proposal(req, InputSource::Agent, 1_100)
                .is_err();
            let proof_opt = bridge.confirm_proposal(req, InputSource::Human, 1_100).ok();
            let (ok, tx, hlen) = match bridge.apply_calibration(
                &prop,
                proof_opt.as_ref(),
                "operator",
                "hil",
                110,
                1_200,
            ) {
                CalibrationCommitResult::Applied {
                    tx_id,
                    audit_hash_hex,
                } => (true, tx_id, audit_hash_hex.len()),
                _ => (false, 0, 0),
            };
            let replay_rej = matches!(
                bridge.apply_calibration(&prop, proof_opt.as_ref(), "operator", "hil", 120, 1_300),
                CalibrationCommitResult::RejectedMissingOrReplayedHitl
            );
            let rb = bridge
                .rollback_to(tx, "operator", "hil", 130)
                .map(|p| p.kp)
                .unwrap_or(-1.0);
            (agent_rej, ok, tx, hlen, replay_rej, rb)
        } else {
            (false, false, 0, 0, false, -1.0)
        };
    json!({
        "missing_rejected": missing_rejected,
        "toctou_rejected": toctou_rejected,
        "agent_rejected": agent_rejected,
        "applied": applied,
        "tx_id": tx_id,
        "audit_hash_len": hash_len,
        "replay_rejected": replay_rejected,
        "initial_kp": initial_kp,
        "rolled_back_kp": rolled_back_kp,
    })
}

fn scenario_hitl_expiry() -> Value {
    let mut bridge = HmiMcpBridge::new(
        TwinState::seeded("edge-01", "Zone-A"),
        CalibrationCoordinator::default(),
    );
    let prop = CalibrationProposal {
        proposal_id: "hil-exp-1".to_owned(),
        target_zone: "Zone-A".to_owned(),
        kp: 1.65,
        ki: 0.36,
        kd: 0.14,
        temp_limit_c: 84.0,
        rationale: "Check TTL expiry".to_owned(),
        hitl_token_id: None,
    };
    let expired_rejected = bridge
        .propose_calibration(prop.clone())
        .ok()
        .and_then(|req| bridge.confirm_proposal(req, InputSource::Human, 1_000).ok())
        .is_some_and(|proof| {
            matches!(
                bridge.apply_calibration(
                    &prop,
                    Some(&proof),
                    "operator",
                    "hil",
                    200,
                    1_000 + DEFAULT_HITL_TTL_MS + 1,
                ),
                CalibrationCommitResult::RejectedExpiredHitl
            )
        });
    json!({
        "ttl_ms": DEFAULT_HITL_TTL_MS,
        "expired_rejected": expired_rejected,
    })
}

fn scenario_fhmc_whitelist() -> Value {
    let twin = TwinState::seeded("edge-01", "Zone-A");
    let ok_proj = twin.continuity_projection("/calibration");
    let encoded = ok_proj.encode_fhmc().ok();
    let roundtrip_ok = encoded
        .as_deref()
        .and_then(|bytes| ContinuityProjection::decode_fhmc(bytes).ok())
        .is_some_and(|decoded| decoded == ok_proj);
    let evil_rejected = twin
        .continuity_projection("/admin/../shell")
        .encode_fhmc()
        .is_err();
    json!({
        "roundtrip_ok": roundtrip_ok,
        "wire_bytes": encoded.as_ref().map_or(0, Vec::len),
        "evil_rejected": evil_rejected,
    })
}

fn scenario_offline_autonomous() -> Value {
    let mut twin = TwinState::seeded("edge-01", "Zone-A");
    let mut queue = TwinSyncQueue::new(2, 1_000);
    let online_at_2s = !queue.is_local_autonomous(2_000);
    let offline_at_5s = queue.is_local_autonomous(5_000);
    for idx in 1..=3_u64 {
        if let Some(frame) = twin.ingest_sample(domain::TelemetrySample {
            ts_ms: 1_000 + idx * 1_000,
            temp_c: 74.0 + idx as f32,
            motor_rpm: 1480.0,
            current_a: 6.3,
            load_pct: 66.0,
        }) {
            queue.enqueue(frame);
        }
    }
    json!({
        "online_at_2s": online_at_2s,
        "offline_at_5s": offline_at_5s,
        "pending_len": queue.pending_len(),
        "dropped_count": queue.dropped_count(),
    })
}
