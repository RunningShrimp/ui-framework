//! `forma audit`: EI-01..08 & APCA contrast audit on a live `AttachTarget` or story (`SPEC-01-R3.5`).
//!
//! Never injects synthetic failing widgets; exit code reflects actual violations only.

use std::sync::Arc;

use forma_ax::TOOL_AUDIT_ERGONOMICS;
use forma_ax::audit::audit_with;
use forma_design::{ContrastMode, Theme};
use forma_kernel::ReactiveGraph;
use forma_runtime::{FrameEngine, Size};
use serde_json::{Value, json};

use crate::attach::{
    AttachTarget, UI_STATE_BOUNDARY, parse_audit_violations, send_tool_call, unwrap_tool_json,
};
use crate::inspect::{DEFAULT_STORY, VIEWPORT_H, VIEWPORT_W, build_story_on};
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
        && crate::test_cmd::resolve_dlp_spec(dlp_id).is_err()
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
    let mut engine = FrameEngine::new(Size {
        width: VIEWPORT_W,
        height: VIEWPORT_H,
    });
    if let Some(dlp_id) = &config.dlp {
        let spec = crate::test_cmd::resolve_dlp_spec(dlp_id)
            .map_err(|_| CliError::usage(format!("unknown DLP `{dlp_id}`")))?;
        let mut env = engine.adaptive_environment();
        env.dlp = spec.id.clone();
        if spec.id == "high-contrast" {
            env.contrast_mode = ContrastMode::High;
        }
        if spec.id == "embedded-hmi" {
            env.reduced_motion = true;
        }
        let platform = crate::test_cmd::platform_for_dlp(&spec.id);
        let theme = Theme::for_environment(platform, &env);
        engine
            .set_adaptive_environment(env)
            .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
        engine.set_theme(Arc::new(theme));
    }
    let root = build_story_on(&mut engine, story_id, config.items)
        .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
    let graph = ReactiveGraph::new();
    engine
        .tick(&graph, root)
        .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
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
    let raw = send_tool_call(target, TOOL_AUDIT_ERGONOMICS, params)?;
    let result = unwrap_tool_json(&raw);
    let violations = match result.get("violations") {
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
        _ => parse_audit_violations(&result)?.len(),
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

    #[cfg(unix)]
    #[test]
    fn attached_audit_fails_closed_when_violations_missing() {
        use std::io::{Read, Write};
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;
        use std::path::PathBuf;

        let sock_path = PathBuf::from(format!("/tmp/fc-audit-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).unwrap();
        std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let server = std::thread::spawn(move || {
            for idx in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                let req = loop {
                    let n = stream.read(&mut chunk).unwrap();
                    assert!(n > 0, "unexpected EOF on HTTP request {idx}");
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some((parsed, _)) = forma_ax::http::parse_request(&buf).unwrap() {
                        break parsed;
                    }
                };
                assert_eq!(req.method, "POST");
                assert_eq!(req.path, "/mcp");
                let rpc: Value = serde_json::from_slice(&req.body).unwrap();
                assert_eq!(rpc["jsonrpc"], "2.0");
                let body = if idx == 0 {
                    assert_eq!(rpc["method"], "initialize");
                    json!({
                        "jsonrpc": "2.0",
                        "id": rpc["id"],
                        "result": { "protocolVersion": "2025-03-26" }
                    })
                } else {
                    assert_eq!(rpc["method"], "tools/call");
                    assert_eq!(rpc["params"]["name"], TOOL_AUDIT_ERGONOMICS);
                    json!({
                        "jsonrpc": "2.0",
                        "id": rpc["id"],
                        "result": { "checked": 3 }
                    })
                };
                let resp = forma_ax::http::response("200 OK", body.to_string().as_bytes());
                stream.write_all(&resp).unwrap();
                stream.flush().unwrap();
            }
        });

        let err = run_audit(&AuditConfig {
            target: AttachTarget::UnixSocket {
                path: sock_path.clone(),
                token: None,
            },
            ..AuditConfig::default()
        })
        .unwrap_err();
        let _ = std::fs::remove_file(&sock_path);
        assert_eq!(err.code, EXIT_IO);
        assert!(err.message.contains("violations"), "{}", err.message);
        server.join().unwrap();
    }

    #[test]
    fn embedded_hmi_dlp_is_accepted_and_applied_before_tick() {
        let cfg = AuditConfig {
            dlp: Some("embedded-hmi".into()),
            ..AuditConfig::default()
        };
        validate(&cfg).unwrap();
        let outcome = run_audit(&cfg).unwrap();
        assert!(outcome.text.contains("audit:"), "{}", outcome.text);
    }
}
