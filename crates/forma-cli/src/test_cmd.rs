//! `forma test`: headless semantic + EI-01..08 + APCA audit with `<2k token` diagnostics.

use forma_ax::audit::audit_with;
use forma_ax::render_compact;
use forma_kernel::FormaError;
use serde_json::json;

use crate::inspect::{SceneKind, build_and_tick};

/// Default upper bound on diagnostic output characters (`<2k tokens`).
pub const DEFAULT_MAX_DIAGNOSTIC_CHARS: usize = 6000;

/// Configuration for `forma test`.
#[derive(Clone, Debug, PartialEq)]
pub struct TestConfig {
    /// Target scene (`demo` or `list`).
    pub scene: SceneKind,
    /// Item count when testing `list`.
    pub items: usize,
    /// EI-01 minimum hit target size in logical px.
    pub min_target_px: f32,
    /// Emit structured JSON diagnostic bundle.
    pub json: bool,
    /// Hard character budget for serialized diagnostics.
    pub max_diagnostic_chars: usize,
}

impl Default for TestConfig {
    fn default() -> Self {
        Self {
            scene: SceneKind::Demo,
            items: 4,
            min_target_px: 24.0,
            json: false,
            max_diagnostic_chars: DEFAULT_MAX_DIAGNOSTIC_CHARS,
        }
    }
}

/// Outcome of running `forma test`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestOutcome {
    /// Rendered text or JSON diagnostic bundle.
    pub text: String,
    /// Whether zero ergonomics violations were detected.
    pub passed: bool,
    /// Violation count.
    pub violations: usize,
}

/// Validate `forma test` configuration.
pub fn validate(cfg: &TestConfig) -> Result<(), String> {
    if !cfg.min_target_px.is_finite() || cfg.min_target_px <= 0.0 {
        return Err("--min-target-px must be a positive finite number".into());
    }
    if cfg.items == 0 {
        return Err("--items must be >= 1".into());
    }
    if cfg.max_diagnostic_chars < 128 {
        return Err("--max-diagnostic-chars must be >= 128".into());
    }
    Ok(())
}

/// Run headless semantic + ergonomics + APCA audit and produce a bounded diagnostic bundle.
pub fn run_test(cfg: &TestConfig) -> Result<TestOutcome, FormaError> {
    let (engine, _nodes) = build_and_tick(cfg.scene, cfg.items)?;
    let report = audit_with(&engine, cfg.min_target_px);
    let compact = render_compact(engine.ax()).render();
    let violations = report.violations.len();
    let passed = violations == 0;
    let scene_name = match cfg.scene {
        SceneKind::Demo => "demo",
        SceneKind::List => "list",
    };

    let text = if cfg.json {
        let violation_items: Vec<serde_json::Value> = report
            .violations
            .iter()
            .map(|v| {
                json!({
                    "invariant": v.invariant,
                    "node": format!("@e{}", v.node.index),
                    "message": v.message,
                })
            })
            .collect();
        let base_overhead = serde_json::to_string(&json!({
            "passed": passed,
            "scene": scene_name,
            "checked": report.checked,
            "violations": violation_items,
            "compact_tree": "",
        }))
        .map(|s| s.len())
        .unwrap_or(128);
        let budget = cfg.max_diagnostic_chars.saturating_sub(base_overhead);
        let truncated_tree = truncate_chars(&compact, budget);
        let bundle = json!({
            "passed": passed,
            "scene": scene_name,
            "checked": report.checked,
            "violations": violation_items,
            "compact_tree": truncated_tree,
        });
        let raw = serde_json::to_string(&bundle).unwrap_or_else(|_| "{}".to_owned());
        truncate_chars(&raw, cfg.max_diagnostic_chars)
    } else {
        let mut out = if passed {
            format!(
                "test: ok ({scene_name}, {} checked, 0 violations)\n",
                report.checked
            )
        } else {
            format!(
                "test: failed ({scene_name}, {} checked, {violations} violations)\n",
                report.checked
            )
        };
        for v in &report.violations {
            out.push_str(&format!(
                "- {} @e{}: {}\n",
                v.invariant, v.node.index, v.message
            ));
        }
        out.push_str(&compact);
        truncate_chars(&out, cfg.max_diagnostic_chars)
    };

    Ok(TestOutcome {
        text,
        passed,
        violations,
    })
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    const SUFFIX: &str = "...(truncated)";
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_owned();
    }
    if max_chars <= SUFFIX.len() {
        return s.chars().take(max_chars).collect();
    }
    let keep = max_chars - SUFFIX.len();
    let mut out: String = s.chars().take(keep).collect();
    out.push_str(SUFFIX);
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn demo_scene_passes_and_respects_diagnostic_budget() {
        let outcome = run_test(&TestConfig {
            json: true,
            ..TestConfig::default()
        })
        .unwrap();
        assert!(outcome.passed, "{}", outcome.text);
        assert_eq!(outcome.violations, 0);
        assert!(outcome.text.chars().count() <= DEFAULT_MAX_DIAGNOSTIC_CHARS);
        let parsed: serde_json::Value = serde_json::from_str(&outcome.text).unwrap();
        assert_eq!(parsed["passed"], true);
        assert!(parsed["compact_tree"].is_string());
    }

    #[test]
    fn json_bundle_truncates_compact_tree_when_budget_is_tight() {
        let outcome = run_test(&TestConfig {
            scene: SceneKind::List,
            items: 50,
            json: true,
            max_diagnostic_chars: 256,
            ..TestConfig::default()
        })
        .unwrap();
        assert!(outcome.text.chars().count() <= 256);
    }
}
