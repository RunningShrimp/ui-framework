//! `forma audit`: EI-01..08 & APCA contrast audit on a real target scene (`SPEC-01-R3.5`).
//!
//! Never injects synthetic failing widgets; exit code reflects actual violations only.

use forma_ax::audit::audit_with;
use forma_kernel::FormaError;

use crate::inspect::{SceneKind, build_and_tick};

/// `forma audit` configuration.
#[derive(Clone, Debug, PartialEq)]
pub struct AuditConfig {
    /// Target scene to audit (`demo` or `list`).
    pub scene: SceneKind,
    /// Item count when auditing the `list` scene.
    pub items: usize,
    /// EI-01 minimum hit target floor in logical px.
    pub min_target_px: f32,
    /// Emit structured JSON report (`ErgonomicsReport::to_json`).
    pub json: bool,
}

impl Default for AuditConfig {
    fn default() -> Self {
        Self {
            scene: SceneKind::Demo,
            items: 4,
            min_target_px: 24.0,
            json: false,
        }
    }
}

/// Result of running `audit`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditOutcome {
    /// Rendered text or JSON output.
    pub text: String,
    /// Number of violations detected.
    pub violations: usize,
}

/// Validate `audit` configuration.
pub fn validate(config: &AuditConfig) -> Result<(), String> {
    if !config.min_target_px.is_finite() || config.min_target_px <= 0.0 {
        return Err("--min-target-px must be a positive finite number".into());
    }
    if config.items == 0 {
        return Err("--items must be >= 1".into());
    }
    Ok(())
}

/// Execute EI-01..08 + APCA audit on the requested scene.
pub fn run_audit(config: &AuditConfig) -> Result<AuditOutcome, FormaError> {
    let (engine, _nodes) = build_and_tick(config.scene, config.items)?;
    let report = audit_with(&engine, config.min_target_px);
    let violations = report.violations.len();
    let text = if config.json {
        format!("{}\n", report.to_json())
    } else {
        let mut out = if violations == 0 {
            format!("audit: clean ({} checked)\n", report.checked)
        } else {
            format!(
                "audit: {} checked, {violations} violations\n",
                report.checked
            )
        };
        for v in &report.violations {
            out.push_str(&format!(
                "- {} @e{}: {}\n",
                v.invariant, v.node.index, v.message
            ));
        }
        for s in report.ei_status {
            out.push_str(&format!(
                "ei {} {}: {}\n",
                s.invariant,
                s.state.as_str(),
                s.evidence
            ));
        }
        out
    };
    Ok(AuditOutcome { text, violations })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn demo_scene_audit_has_no_synthetic_button_failure() {
        let outcome = run_audit(&AuditConfig::default()).unwrap();
        assert_eq!(outcome.violations, 0, "{}", outcome.text);
        assert!(outcome.text.contains("audit: clean"), "{}", outcome.text);
        assert!(
            outcome.text.contains("ei EI-05 implemented"),
            "{}",
            outcome.text
        );
    }

    #[test]
    fn json_output_is_valid_json() {
        let outcome = run_audit(&AuditConfig {
            json: true,
            ..AuditConfig::default()
        })
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(&outcome.text).unwrap();
        assert!(value.get("checked").is_some());
        assert!(value.get("violations").is_some());
    }

    #[test]
    fn rejects_non_positive_target_floor() {
        assert!(
            validate(&AuditConfig {
                min_target_px: 0.0,
                ..AuditConfig::default()
            })
            .is_err()
        );
    }
}
