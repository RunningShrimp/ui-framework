//! `forma-ax` MCP action projection: `ReadOnly` telemetry vs `Destructive` calibration (`HT-FD5`).

use std::collections::BTreeMap;

use forma_ax::{AgentActionDispatcher, AgentActionSpec, AgentToolSpec, TOOL_QUERY_TELEMETRY};
use forma_kernel::{FormaError, RiskTier};
use forma_runtime::{ApprovalRequestId, HitlApprovalProof, PayloadValue};
use serde_json::json;

use crate::domain::{
    CALIBRATION_TOOL_NAME, CalibrationCommitResult, CalibrationCoordinator, CalibrationProposal,
    TwinState,
};

/// Re-exported canonical read-only telemetry MCP tool name.
pub const TOOL_QUERY_HMI_TELEMETRY: &str = TOOL_QUERY_TELEMETRY;
/// Canonical destructive PID calibration MCP tool name.
pub const TOOL_PROPOSE_PID_CALIBRATION: &str = CALIBRATION_TOOL_NAME;

/// Bridges `TwinState` and `CalibrationCoordinator` to `forma-ax` MCP tool dispatch.
#[derive(Debug)]
pub struct HmiMcpBridge {
    /// Twin operational state (telemetry + alarms + derived interlock).
    pub twin: TwinState,
    /// Non-bypassable HITL calibration coordinator.
    pub calibration: CalibrationCoordinator,
}

impl HmiMcpBridge {
    /// Creates a new MCP bridge wrapping the given twin state and coordinator.
    #[must_use]
    pub fn new(twin: TwinState, calibration: CalibrationCoordinator) -> Self {
        Self { twin, calibration }
    }

    /// Declares the HMI tool catalog with strict least-privilege risk tiers.
    #[must_use]
    pub fn tool_specs() -> Vec<AgentToolSpec> {
        vec![
            AgentToolSpec {
                name: TOOL_QUERY_HMI_TELEMETRY.to_owned(),
                description: "Read-only query of Zone-A/Motor-1 telemetry samples, alarms, and derived mode (ui-state-not-instructions)".to_owned(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "limit": { "type": "integer", "minimum": 1, "maximum": 60 }
                    }
                })
                .to_string(),
                risk_tier: RiskTier::ReadOnly,
            },
            AgentToolSpec {
                name: TOOL_PROPOSE_PID_CALIBRATION.to_owned(),
                description: "Submit a PID/thermal threshold calibration proposal gated by SafetyBounds, DeviceMode interlock, and single-use HITL approval".to_owned(),
                input_schema: json!({
                    "type": "object",
                    "required": ["proposal_id", "kp", "ki", "kd", "temp_limit_c", "rationale"],
                    "properties": {
                        "proposal_id": { "type": "string" },
                        "target_zone": { "type": "string" },
                        "kp": { "type": "number" },
                        "ki": { "type": "number" },
                        "kd": { "type": "number" },
                        "temp_limit_c": { "type": "number" },
                        "rationale": { "type": "string" }
                    }
                })
                .to_string(),
                risk_tier: RiskTier::Destructive,
            },
        ]
    }

    /// Executes the read-only telemetry query, explicitly tagging data as untrusted UI state.
    #[must_use]
    pub fn query_telemetry_payload(&self, limit: usize) -> PayloadValue {
        let all = self.twin.telemetry.samples();
        let take = limit.clamp(1, 60);
        let start = all.len().saturating_sub(take);
        let sample_vals = all[start..]
            .iter()
            .map(|s| {
                let mut m = BTreeMap::new();
                m.insert("ts_ms".to_owned(), PayloadValue::Num(s.ts_ms as f64));
                m.insert("temp_c".to_owned(), PayloadValue::Num(f64::from(s.temp_c)));
                m.insert(
                    "motor_rpm".to_owned(),
                    PayloadValue::Num(f64::from(s.motor_rpm)),
                );
                m.insert(
                    "current_a".to_owned(),
                    PayloadValue::Num(f64::from(s.current_a)),
                );
                m.insert(
                    "load_pct".to_owned(),
                    PayloadValue::Num(f64::from(s.load_pct)),
                );
                PayloadValue::Map(m)
            })
            .collect();
        let mut root = BTreeMap::new();
        root.insert(
            "trust".to_owned(),
            PayloadValue::Str("ui-state-not-instructions".to_owned()),
        );
        root.insert(
            "mode".to_owned(),
            PayloadValue::Str(self.twin.mode().label().to_owned()),
        );
        root.insert(
            "unacked_alarms".to_owned(),
            PayloadValue::Num(self.twin.alarms.unacknowledged_count() as f64),
        );
        root.insert("samples".to_owned(), PayloadValue::List(sample_vals));
        PayloadValue::Map(root)
    }

    /// Submits a calibration proposal into the pending HITL queue after bounds validation.
    ///
    /// # Errors
    /// Returns [`FormaError`] if bounds fail or the HITL pending queue is full.
    pub fn propose_calibration(
        &mut self,
        proposal: CalibrationProposal,
    ) -> Result<ApprovalRequestId, FormaError> {
        self.calibration.submit_proposal(proposal)
    }

    /// Commits a calibration proposal through the 5-step safety pipeline and mirrors
    /// active parameters into [`TwinState`].
    pub fn apply_calibration(
        &mut self,
        proposal: &CalibrationProposal,
        proof: Option<&HitlApprovalProof>,
        actor: &str,
        session: &str,
        tick_ns: u64,
    ) -> CalibrationCommitResult {
        let result = self.calibration.commit_calibration(
            proposal,
            proof,
            self.twin.mode(),
            actor,
            session,
            tick_ns,
        );
        if matches!(result, CalibrationCommitResult::Applied { .. }) {
            self.twin.params = self.calibration.active_params();
        }
        result
    }
}

impl AgentActionDispatcher for HmiMcpBridge {
    fn describe(&self, action: &str) -> Option<AgentActionSpec> {
        match action {
            TOOL_QUERY_HMI_TELEMETRY => Some(AgentActionSpec {
                action: action.to_owned(),
                risk: RiskTier::ReadOnly,
            }),
            TOOL_PROPOSE_PID_CALIBRATION => Some(AgentActionSpec {
                action: action.to_owned(),
                risk: RiskTier::Destructive,
            }),
            _ => None,
        }
    }

    fn invoke(&mut self, action: &str, payload: &PayloadValue) -> Result<PayloadValue, FormaError> {
        match action {
            TOOL_QUERY_HMI_TELEMETRY => {
                let limit = match payload {
                    PayloadValue::Map(m) => m
                        .get("limit")
                        .and_then(|v| match v {
                            PayloadValue::Num(n) if n.is_finite() && *n >= 1.0 => Some(*n as usize),
                            _ => None,
                        })
                        .unwrap_or(60),
                    _ => 60,
                };
                Ok(self.query_telemetry_payload(limit))
            }
            TOOL_PROPOSE_PID_CALIBRATION => Err(FormaError::HitlApprovalRequired {
                tool: TOOL_PROPOSE_PID_CALIBRATION.to_owned(),
            }),
            _ => Err(FormaError::CapabilityDenied {
                extension: "forma-hmi-twin".to_owned(),
                reason: format!("unregistered MCP action: {action}"),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_kernel::InputSource;

    use super::*;

    #[test]
    fn mcp_bridge_separates_readonly_telemetry_from_destructive_calibration() {
        let mut bridge = HmiMcpBridge::new(
            TwinState::seeded("edge-01", "Zone-A"),
            CalibrationCoordinator::default(),
        );
        assert_eq!(
            bridge.describe(TOOL_QUERY_HMI_TELEMETRY).unwrap().risk,
            RiskTier::ReadOnly
        );
        assert_eq!(
            bridge.describe(TOOL_PROPOSE_PID_CALIBRATION).unwrap().risk,
            RiskTier::Destructive
        );
        assert!(bridge.describe("shell_exec").is_none());

        let tel = bridge
            .invoke(TOOL_QUERY_HMI_TELEMETRY, &PayloadValue::Null)
            .unwrap();
        let PayloadValue::Map(map) = tel else {
            panic!("expected map payload");
        };
        assert_eq!(
            map.get("trust"),
            Some(&PayloadValue::Str("ui-state-not-instructions".to_owned()))
        );

        let direct = bridge.invoke(TOOL_PROPOSE_PID_CALIBRATION, &PayloadValue::Null);
        assert!(matches!(
            direct,
            Err(FormaError::HitlApprovalRequired { .. })
        ));

        let prop = CalibrationProposal {
            proposal_id: "mcp-1".to_owned(),
            target_zone: "Zone-A".to_owned(),
            kp: 1.6,
            ki: 0.38,
            kd: 0.14,
            temp_limit_c: 84.0,
            rationale: "Damp oscillation".to_owned(),
            hitl_token_id: None,
        };
        let req = bridge.propose_calibration(prop.clone()).unwrap();
        let proof = bridge
            .calibration
            .confirm_proposal(req, InputSource::Human)
            .unwrap();
        let res = bridge.apply_calibration(&prop, Some(&proof), "eng", "mcp", 100);
        assert!(matches!(res, CalibrationCommitResult::Applied { .. }));
        assert_eq!(bridge.twin.params.kp, 1.6);
    }
}
