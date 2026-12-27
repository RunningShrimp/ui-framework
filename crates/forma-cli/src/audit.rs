//! `forma audit`: EI-01..08 & APCA contrast audit on a live `AttachTarget` or story (`SPEC-01-R3.5`).
//!
//! Never injects synthetic failing widgets; exit code reflects actual violations only.

use forma_ax::audit::audit_with;
use serde_json::{Value, json};

use crate::attach::{AttachTarget, UI_STATE_BOUNDARY, send_protocol_op};
use crate::inspect::{DEFAULT_STORY, build_story};
use crate::{CliError, EXIT_IO};

/// `forma audit` configuration.
#[derive(Clone, Debug, PartialEq)]
pub struct AuditConfig {
    /// Target app or in-process story to audit.
    pub target: AttachTarget,
    /// Item count when auditing the `list` story.
    pub items: usize,
    /// EI-01 minimum hit target floor in logical px.
    pub min_target_px: f32,
    /// Optional design language pack ID to apply before auditing.
    pub dlp: Option<String>,
    /// Emit structured JSON report (`ErgonomicsReport::to_json`).
    pub json: bool,
}

impl Default for AuditConfig {
    fn default() -> Self {
        Self {
            target: AttachTarget::Story {
                id: DEFAULT_STORY.to_owned(),
                driver: None,
            },
            items: 4,
            min_target_px: 24.0,
            dlp: None,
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
    if let Some(dlp_id) = &config.dlp
        && forma_design::dlp::pack(dlp_id).is_none()
    {
        return Err(format!("unknown DLP `{dlp_id}`"));
    }
    Ok(())
}

/// Execute EI-01..08 + APCA audit on the requested target.
pub fn run_audit(config: &AuditConfig) -> Result<AuditOutcome, CliError> {
    match &config.target {
        AttachTarget::Story { id, driver: None } => run_story_audit(config, id),
        external => run_attached_audit(config, external),
    }
}

fn run_story_audit(config: &AuditConfig, story_id: &str) -> Result<AuditOutcome, CliError> {
    let (mut engine, _root) =
        build_story(story_id, config.items).map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
    if let Some(dlp_id) = &config.dlp {
        if forma_design::dlp::pack(dlp_id).is_none() {
            return Err(CliError::usage(format!("unknown DLP `{dlp_id}`")));
        }
        let mut env = engine.adaptive_environment();
        env.dlp = dlp_id.clone();
        engine
            .set_adaptive_environment(env)
            .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
    }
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

fn run_attached_audit(
    config: &AuditConfig,
    target: &AttachTarget,
) -> Result<AuditOutcome, CliError> {
    let mut params = json!({ "min_target_px": config.min_target_px });
    if let Some(dlp_id) = &config.dlp {
        params["dlp"] = Value::String(dlp_id.clone());
    }
    let result = send_protocol_op(target, "audit", params)?;
    let violations = match result.get("violations") {
        Some(Value::Array(items)) => items.len(),
        Some(Value::Number(n)) => {
            let count = n.as_u64().ok_or_else(|| {
                CliError::new(
                    EXIT_IO,
                    "attach audit reply `violations` must be a non-negative integer",
                )
            })?;
            usize::try_from(count).map_err(|_| {
                CliError::new(EXIT_IO, "attach audit reply `violations` overflowed usize")
            })?
        }
        _ => {
            return Err(CliError::new(
                EXIT_IO,
                "attach audit reply missing `violations` field",
            ));
        }
    };
    let text = if config.json {
        format!(
            "{}\n",
            json!({
                "result": result,
                "violations": violations,
                "boundary": UI_STATE_BOUNDARY,
            })
        )
    } else {
        format!("audit: {violations} violations\n{result}\n")
    };
    Ok(AuditOutcome { text, violations })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn default_story_audit_has_no_synthetic_button_failure() {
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
    fn rejects_non_positive_target_floor_and_unknown_dlp() {
        assert!(
            validate(&AuditConfig {
                min_target_px: 0.0,
                ..AuditConfig::default()
            })
            .is_err()
        );
        assert!(
            validate(&AuditConfig {
                dlp: Some("dlp-no-such-pack".into()),
                ..AuditConfig::default()
            })
            .is_err()
        );
    }

    #[test]
    fn attached_audit_fails_closed_when_violations_missing() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            let reply = json!({
                "v": 1,
                "id": req["id"],
                "ok": true,
                "result": { "checked": 3 }
            });
            writeln!(stream, "{reply}").unwrap();
            stream.flush().unwrap();
        });

        let err = run_audit(&AuditConfig {
            target: AttachTarget::LoopbackTcp {
                addr,
                token_env: "PATH".into(),
            },
            ..AuditConfig::default()
        })
        .unwrap_err();
        assert_eq!(err.code, EXIT_IO);
        assert!(err.message.contains("violations"), "{}", err.message);
        server.join().unwrap();
    }
}
