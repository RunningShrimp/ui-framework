//! `forma test`: headless semantic + EI-01..08 + APCA audit and `--matrix-dlp` sweep
//! with `<2k token` structured diagnostic bundles (`SPEC-V2-05-R3`).

use std::sync::Arc;

use forma_ax::audit::audit_with;
use forma_ax::{TOOL_AUDIT_ERGONOMICS, TOOL_SET_ADAPTIVE_ENV, render_compact};
use forma_design::environment::{AdaptiveResolution, EnvironmentInput};
use forma_design::{
    ColorScheme, ContrastMode, PackSpec, Platform, PointerPrecision, Theme, WindowSizeClass,
    embedded_hmi_pack, pack_spec, resolve,
};
use forma_kernel::extension::{MAX_TEXT_SCALE, MIN_TEXT_SCALE};
use forma_kernel::{AdaptiveEnvironment, FormaError, ReactiveGraph};
use forma_runtime::{FrameEngine, Size};
use serde_json::{Value, json};

use crate::CliError;
use crate::attach::{AttachTarget, send_mcp_batch, send_tool_call, unwrap_tool_json};
use crate::inspect::{DEFAULT_STORY, build_story, build_story_on};

/// Default upper bound on diagnostic output characters (`<2k tokens`).
pub const DEFAULT_MAX_DIAGNOSTIC_CHARS: usize = 6000;

/// Seven official platform DLP IDs swept by default under `--matrix-dlp`.
pub const DEFAULT_MATRIX_DLPS: [&str; 7] = [
    "apple-hig-macos",
    "apple-hig-ios",
    "windows-fluent2",
    "gnome-adwaita",
    "android-m3-expressive",
    "harmonyos-mobile",
    "harmonyos-pc",
];

const MATRIX_SCHEMES: [(&str, ColorScheme); 2] =
    [("light", ColorScheme::Light), ("dark", ColorScheme::Dark)];

const MATRIX_VIEWPORTS: [(&str, f32, f32); 2] =
    [("compact", 390.0, 844.0), ("expanded", 1024.0, 768.0)];

/// Configuration for `forma test`.
#[derive(Clone, Debug, PartialEq)]
pub struct TestConfig {
    /// Optional target app or story under test (`None` selects `DEFAULT_STORY`).
    pub target: Option<AttachTarget>,
    /// Sweep the 7 default platform DLPs × `{light, dark}` × `scales` × `{compact, expanded}`.
    pub matrix_dlp: bool,
    /// Include `web-adaptive` in the `--matrix-dlp` sweep.
    pub include_web: bool,
    /// Include `embedded-hmi` in the `--matrix-dlp` sweep.
    pub include_hmi: bool,
    /// Include `high-contrast` in the `--matrix-dlp` sweep.
    pub include_hc: bool,
    /// Dynamic text scale factors swept under `--matrix-dlp` (`0.8..=3.0`).
    pub scales: Vec<f32>,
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
            target: None,
            matrix_dlp: false,
            include_web: false,
            include_hmi: false,
            include_hc: false,
            scales: vec![1.0, 2.0, 3.0],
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

/// Parse `--scale` comma-separated scale factors within `MIN_TEXT_SCALE..=MAX_TEXT_SCALE`.
pub fn parse_scales_csv(raw: &str) -> Result<Vec<f32>, CliError> {
    let mut scales = Vec::new();
    for part in raw.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            return Err(CliError::usage(format!(
                "--scale contains an empty entry in `{raw}`"
            )));
        }
        let value = trimmed
            .parse::<f32>()
            .map_err(|_| CliError::usage(format!("invalid --scale factor `{trimmed}`")))?;
        if !value.is_finite() || !(MIN_TEXT_SCALE..=MAX_TEXT_SCALE).contains(&value) {
            return Err(CliError::usage(format!(
                "--scale factor `{value}` must be in {MIN_TEXT_SCALE}..={MAX_TEXT_SCALE}"
            )));
        }
        scales.push(value);
    }
    if scales.is_empty() {
        return Err(CliError::usage("--scale requires at least one factor"));
    }
    Ok(scales)
}

/// Validate `forma test` configuration.
pub fn validate(cfg: &TestConfig) -> Result<(), String> {
    if !cfg.min_target_px.is_finite() || cfg.min_target_px <= 0.0 {
        return Err("--min-target-px must be a positive finite number".into());
    }
    if cfg.max_diagnostic_chars < 128 {
        return Err("--max-diagnostic-chars must be >= 128".into());
    }
    if cfg.scales.is_empty() {
        return Err("--scale requires at least one factor".into());
    }
    for &scale in &cfg.scales {
        if !scale.is_finite() || !(MIN_TEXT_SCALE..=MAX_TEXT_SCALE).contains(&scale) {
            return Err(format!(
                "--scale factor `{scale}` must be in {MIN_TEXT_SCALE}..={MAX_TEXT_SCALE}"
            ));
        }
    }
    Ok(())
}

/// Resolve a single DLP pack specification by ID without silent fallback.
pub(crate) fn resolve_dlp_spec(id: &str) -> Result<PackSpec, FormaError> {
    if let Some(spec) = pack_spec(id) {
        return Ok(spec.clone());
    }
    if id == "embedded-hmi" {
        return Ok(embedded_hmi_pack());
    }
    Err(FormaError::InvalidOperation {
        reason: format!("unknown DLP pack `{id}`"),
    })
}

/// Resolve the DLP specs to sweep under `--matrix-dlp` (7 default platform DLPs + opt-in extras).
pub fn resolve_matrix_dlps(
    include_web: bool,
    include_hmi: bool,
    include_hc: bool,
) -> Result<Vec<PackSpec>, FormaError> {
    let mut specs = Vec::with_capacity(
        DEFAULT_MATRIX_DLPS.len()
            + usize::from(include_web)
            + usize::from(include_hmi)
            + usize::from(include_hc),
    );
    for id in DEFAULT_MATRIX_DLPS {
        specs.push(resolve_dlp_spec(id)?);
    }
    if include_web {
        specs.push(resolve_dlp_spec("web-adaptive")?);
    }
    if include_hmi {
        specs.push(resolve_dlp_spec("embedded-hmi")?);
    }
    if include_hc {
        specs.push(resolve_dlp_spec("high-contrast")?);
    }
    Ok(specs)
}

/// Run headless semantic + ergonomics + APCA audit (single target or `--matrix-dlp` sweep).
pub fn run_test(cfg: &TestConfig) -> Result<TestOutcome, FormaError> {
    if cfg.matrix_dlp {
        return run_matrix_test(cfg);
    }
    match &cfg.target {
        None => run_story_single(cfg, DEFAULT_STORY),
        Some(AttachTarget::Story { id, driver: None }) => run_story_single(cfg, id),
        Some(external) => run_attached_single(cfg, external),
    }
}

fn story_item_count(story_name: &str) -> usize {
    if story_name == "list" { 50 } else { 4 }
}

fn run_story_single(cfg: &TestConfig, story_name: &str) -> Result<TestOutcome, FormaError> {
    let (engine, _root) = build_story(story_name, story_item_count(story_name))?;
    let report = audit_with(&engine, cfg.min_target_px);
    let compact = render_compact(engine.ax()).render();
    let violations = report.violations.len();
    let passed = violations == 0;

    let text = if cfg.json {
        let violation_items: Vec<Value> = report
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
        format_bounded_single_json(
            passed,
            story_name,
            report.checked,
            violation_items,
            &compact,
            cfg.max_diagnostic_chars,
        )
    } else {
        let mut out = if passed {
            format!(
                "test: ok ({story_name}, {} checked, 0 violations)\n",
                report.checked
            )
        } else {
            format!(
                "test: failed ({story_name}, {} checked, {violations} violations)\n",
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

fn run_attached_single(cfg: &TestConfig, target: &AttachTarget) -> Result<TestOutcome, FormaError> {
    let params = json!({ "min_target_px": cfg.min_target_px });
    let raw = send_tool_call(target, TOOL_AUDIT_ERGONOMICS, params)
        .map_err(|e| FormaError::InvalidOperation { reason: e.message })?;
    let result = unwrap_tool_json(&raw);
    let violations = extract_violation_values(&result)?;
    let violation_count = violations.len();
    let passed = violation_count == 0;
    let text = if cfg.json {
        format_bounded_attached_json(passed, violations, cfg.max_diagnostic_chars)
    } else {
        format!("test: attached ({violation_count} violations)\n")
    };
    Ok(TestOutcome {
        text,
        passed,
        violations: violation_count,
    })
}

fn run_matrix_test(cfg: &TestConfig) -> Result<TestOutcome, FormaError> {
    let specs = resolve_matrix_dlps(cfg.include_web, cfg.include_hmi, cfg.include_hc)?;
    let dlp_ids: Vec<String> = specs.iter().map(|s| s.id.clone()).collect();
    let mut runs = 0_usize;
    let mut failures: Vec<Value> = Vec::new();

    for spec in &specs {
        let platform = platform_for_dlp(&spec.id);
        let pointer = pointer_for_platform(platform);
        let contrast = if spec.id == "high-contrast" {
            ContrastMode::High
        } else {
            ContrastMode::Standard
        };
        let reduced_motion = spec.id == "embedded-hmi";

        for (scheme_name, scheme) in MATRIX_SCHEMES {
            for &scale in &cfg.scales {
                for (viewport_name, width, height) in MATRIX_VIEWPORTS {
                    let size_class = WindowSizeClass::from_width(width as u32);
                    let env_input = EnvironmentInput {
                        window_width_dp: width as u32,
                        pointer,
                        text_scale: scale,
                        contrast,
                        reduced_motion,
                        platform,
                        ..EnvironmentInput::default()
                    };
                    let resolution: AdaptiveResolution = resolve(&env_input);
                    let effective_min_target = cfg
                        .min_target_px
                        .max(f32::from(resolution.min_hit_target_dp));
                    runs += 1;

                    let cell_failures = match &cfg.target {
                        None => run_story_matrix_cell(
                            DEFAULT_STORY,
                            spec,
                            platform,
                            pointer,
                            scheme,
                            contrast,
                            reduced_motion,
                            scale,
                            width,
                            height,
                            effective_min_target,
                        )?,
                        Some(AttachTarget::Story { id, driver: None }) => run_story_matrix_cell(
                            id,
                            spec,
                            platform,
                            pointer,
                            scheme,
                            contrast,
                            reduced_motion,
                            scale,
                            width,
                            height,
                            effective_min_target,
                        )?,
                        Some(external) => run_attached_matrix_cell(
                            external,
                            spec,
                            platform,
                            pointer,
                            scheme_name,
                            contrast,
                            reduced_motion,
                            scale,
                            width,
                            height,
                            effective_min_target,
                        )?,
                    };

                    for (invariant, node, message) in cell_failures {
                        failures.push(json!({
                            "dlp": spec.id,
                            "scheme": scheme_name,
                            "scale": scale,
                            "viewport": viewport_name,
                            "size_class": size_class_label(size_class),
                            "invariant": invariant,
                            "node": node,
                            "message": message,
                        }));
                    }
                }
            }
        }
    }

    let violations = failures.len();
    let passed = violations == 0;
    let text = if cfg.json {
        format_bounded_matrix_json(
            passed,
            &dlp_ids,
            runs,
            violations,
            failures,
            cfg.max_diagnostic_chars,
        )
    } else {
        format_matrix_text(
            passed,
            dlp_ids.len(),
            runs,
            violations,
            &failures,
            cfg.max_diagnostic_chars,
        )
    };

    Ok(TestOutcome {
        text,
        passed,
        violations,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_story_matrix_cell(
    story_name: &str,
    spec: &PackSpec,
    platform: Platform,
    pointer: PointerPrecision,
    scheme: ColorScheme,
    contrast: ContrastMode,
    reduced_motion: bool,
    scale: f32,
    width: f32,
    height: f32,
    min_target_px: f32,
) -> Result<Vec<(String, String, String)>, FormaError> {
    let mut engine = FrameEngine::new(Size { width, height });
    let env = AdaptiveEnvironment {
        platform: platform_name(platform).to_owned(),
        dlp: spec.id.clone(),
        primary_pointer: pointer,
        text_scale: scale,
        contrast_mode: contrast,
        color_scheme: scheme,
        reduced_motion,
        ..AdaptiveEnvironment::default()
    };
    let theme = Theme::for_environment(platform, &env);
    engine.set_adaptive_environment(env)?;
    engine.set_theme(Arc::new(theme));
    let root = build_story_on(&mut engine, story_name, story_item_count(story_name))?;
    let graph = ReactiveGraph::new();
    engine.tick(&graph, root)?;
    let report = audit_with(&engine, min_target_px);
    Ok(report
        .violations
        .into_iter()
        .map(|v| {
            (
                v.invariant.to_owned(),
                format!("@e{}", v.node.index),
                v.message,
            )
        })
        .collect())
}

#[allow(clippy::too_many_arguments)]
fn run_attached_matrix_cell(
    target: &AttachTarget,
    spec: &PackSpec,
    platform: Platform,
    pointer: PointerPrecision,
    scheme_name: &str,
    contrast: ContrastMode,
    reduced_motion: bool,
    scale: f32,
    width: f32,
    height: f32,
    min_target_px: f32,
) -> Result<Vec<(String, String, String)>, FormaError> {
    let contrast_str = match contrast {
        ContrastMode::Standard => "standard",
        ContrastMode::High => "high",
        ContrastMode::ForcedColors => "forced_colors",
    };
    let pointer_str = match pointer {
        PointerPrecision::Coarse => "coarse",
        PointerPrecision::Fine => "fine",
        PointerPrecision::None => "none",
    };
    let ops = vec![
        (
            "tools/call".to_owned(),
            json!({
                "name": TOOL_SET_ADAPTIVE_ENV,
                "arguments": {
                    "window_size": { "width": width, "height": height },
                    "pointer": pointer_str,
                    "text_scale": scale,
                    "contrast_mode": contrast_str,
                    "color_scheme": scheme_name,
                    "reduced_motion": reduced_motion,
                    "platform": platform_name(platform),
                    "dlp": spec.id,
                },
            }),
        ),
        (
            "tools/call".to_owned(),
            json!({
                "name": TOOL_AUDIT_ERGONOMICS,
                "arguments": {
                    "min_target_px": min_target_px,
                },
            }),
        ),
    ];
    let replies = send_mcp_batch(target, &ops)
        .map_err(|e| FormaError::InvalidOperation { reason: e.message })?;
    let raw_audit = replies.get(1).ok_or_else(|| FormaError::InvalidOperation {
        reason: "attach matrix audit reply missing".into(),
    })?;
    let audit_reply = unwrap_tool_json(raw_audit);
    let items = extract_violation_values(&audit_reply)?;
    let mut parsed = Vec::with_capacity(items.len());
    for item in items {
        let invariant = item
            .get("invariant")
            .and_then(Value::as_str)
            .unwrap_or("EI-??")
            .to_owned();
        let node = match item.get("node") {
            Some(Value::String(s)) if s.starts_with("@e") => s.clone(),
            Some(Value::Object(obj)) => obj
                .get("index")
                .and_then(Value::as_u64)
                .map_or_else(|| "@e?".to_owned(), |idx| format!("@e{idx}")),
            _ => "@e?".to_owned(),
        };
        let message = item
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        parsed.push((invariant, node, message));
    }
    Ok(parsed)
}

fn extract_violation_values(result: &Value) -> Result<Vec<Value>, FormaError> {
    match result {
        Value::Array(items) => Ok(items.clone()),
        _ => match result.get("violations") {
            Some(Value::Array(items)) => Ok(items.clone()),
            _ => Err(FormaError::InvalidOperation {
                reason: "attach audit reply missing `violations` array".into(),
            }),
        },
    }
}

fn format_bounded_single_json(
    passed: bool,
    story_name: &str,
    checked: u32,
    mut violations: Vec<Value>,
    compact: &str,
    max_chars: usize,
) -> String {
    let mut truncated = false;
    loop {
        let base = json!({
            "passed": passed,
            "story": story_name,
            "checked": checked,
            "violations": violations,
            "compact_tree": "",
            "truncated": truncated,
        });
        let base_len = serde_json::to_string(&base)
            .map(|s| s.chars().count())
            .unwrap_or(usize::MAX);
        if base_len <= max_chars {
            let tree_budget = max_chars - base_len;
            let tree = truncate_chars(compact, tree_budget);
            let tree_truncated = tree.len() < compact.len();
            let bundle = json!({
                "passed": passed,
                "story": story_name,
                "checked": checked,
                "violations": violations,
                "compact_tree": tree,
                "truncated": truncated || tree_truncated,
            });
            let encoded = serde_json::to_string(&bundle).unwrap_or_else(|_| "{}".to_owned());
            if encoded.chars().count() <= max_chars {
                return encoded;
            }
            if !tree.is_empty() {
                let no_tree = json!({
                    "passed": passed,
                    "story": story_name,
                    "checked": checked,
                    "violations": violations,
                    "compact_tree": "",
                    "truncated": true,
                });
                let encoded_no_tree =
                    serde_json::to_string(&no_tree).unwrap_or_else(|_| "{}".to_owned());
                if encoded_no_tree.chars().count() <= max_chars {
                    return encoded_no_tree;
                }
            }
        }
        if violations.pop().is_some() {
            truncated = true;
            continue;
        }
        return json!({
            "passed": passed,
            "truncated": true,
        })
        .to_string();
    }
}

fn format_bounded_attached_json(passed: bool, violations: Vec<Value>, max_chars: usize) -> String {
    let total_violations = violations.len();
    let mut kept = Vec::new();
    let mut truncated = false;
    let empty = json!({
        "passed": passed,
        "attached": true,
        "total_violations": total_violations,
        "violations": [],
        "truncated": false,
    });
    let mut current_len = serde_json::to_string(&empty)
        .map(|s| s.chars().count())
        .unwrap_or(usize::MAX);
    if current_len > max_chars {
        return json!({
            "passed": passed,
            "truncated": true,
        })
        .to_string();
    }
    for item in violations {
        let item_len = serde_json::to_string(&item)
            .map(|s| s.chars().count())
            .unwrap_or(0);
        let sep = usize::from(!kept.is_empty());
        if current_len + sep + item_len <= max_chars {
            current_len += sep + item_len;
            kept.push(item);
        } else {
            truncated = true;
            break;
        }
    }
    let bundle = json!({
        "passed": passed,
        "attached": true,
        "total_violations": total_violations,
        "violations": kept,
        "truncated": truncated,
    });
    let encoded = serde_json::to_string(&bundle).unwrap_or_else(|_| "{}".to_owned());
    if encoded.chars().count() <= max_chars {
        encoded
    } else {
        json!({
            "passed": passed,
            "truncated": true,
        })
        .to_string()
    }
}

fn format_bounded_matrix_json(
    passed: bool,
    dlps: &[String],
    runs: usize,
    total_violations: usize,
    failures: Vec<Value>,
    max_chars: usize,
) -> String {
    let mut kept_dlps: Vec<String> = dlps.to_vec();
    let mut truncated = false;
    let base_len = loop {
        let empty_bundle = json!({
            "passed": passed,
            "matrix_dlp": true,
            "dlps": kept_dlps,
            "runs": runs,
            "total_violations": total_violations,
            "failures": [],
            "truncated": truncated,
        });
        let len = serde_json::to_string(&empty_bundle)
            .map(|s| s.chars().count())
            .unwrap_or(usize::MAX);
        if len <= max_chars {
            break len;
        }
        if kept_dlps.pop().is_some() {
            truncated = true;
            continue;
        }
        return json!({
            "passed": passed,
            "runs": runs,
            "total_violations": total_violations,
            "failures": [],
            "truncated": true,
        })
        .to_string();
    };
    let mut kept = Vec::new();
    let mut current_len = base_len;
    for entry in failures {
        let entry_len = serde_json::to_string(&entry)
            .map(|s| s.chars().count())
            .unwrap_or(0);
        let sep = usize::from(!kept.is_empty());
        if current_len + sep + entry_len <= max_chars {
            current_len += sep + entry_len;
            kept.push(entry);
        } else {
            truncated = true;
            break;
        }
    }
    let bundle = json!({
        "passed": passed,
        "matrix_dlp": true,
        "dlps": kept_dlps,
        "runs": runs,
        "total_violations": total_violations,
        "failures": kept,
        "truncated": truncated,
    });
    let encoded = serde_json::to_string(&bundle).unwrap_or_else(|_| "{}".to_owned());
    if encoded.chars().count() <= max_chars {
        encoded
    } else {
        json!({
            "passed": passed,
            "runs": runs,
            "total_violations": total_violations,
            "failures": [],
            "truncated": true,
        })
        .to_string()
    }
}

fn format_matrix_text(
    passed: bool,
    dlp_count: usize,
    runs: usize,
    violations: usize,
    failures: &[Value],
    max_chars: usize,
) -> String {
    let mut out = if passed {
        format!("test: matrix ok ({runs} runs across {dlp_count} DLPs, 0 violations)")
    } else {
        format!(
            "test: matrix failed ({runs} runs across {dlp_count} DLPs, {violations} violations)"
        )
    };
    for f in failures {
        let line = format!(
            "\n- [{} | {} | {}x | {}] {} {}: {}",
            f["dlp"].as_str().unwrap_or("?"),
            f["scheme"].as_str().unwrap_or("?"),
            f["scale"].as_f64().unwrap_or(1.0),
            f["viewport"].as_str().unwrap_or("?"),
            f["invariant"].as_str().unwrap_or("?"),
            f["node"].as_str().unwrap_or("@e?"),
            f["message"].as_str().unwrap_or(""),
        );
        if out.chars().count() + line.chars().count() > max_chars {
            out.push_str("\n...(truncated)");
            break;
        }
        out.push_str(&line);
    }
    truncate_chars(&out, max_chars)
}

fn pointer_for_platform(platform: Platform) -> PointerPrecision {
    match platform {
        Platform::Ios | Platform::Android | Platform::HarmonyMobile => PointerPrecision::Coarse,
        Platform::MacOS
        | Platform::Windows
        | Platform::LinuxGnome
        | Platform::HarmonyPc
        | Platform::Web => PointerPrecision::Fine,
    }
}

pub(crate) fn platform_for_dlp(dlp_id: &str) -> Platform {
    match dlp_id {
        "apple-hig-macos" => Platform::MacOS,
        "apple-hig-ios" => Platform::Ios,
        "windows-fluent2" => Platform::Windows,
        "gnome-adwaita" => Platform::LinuxGnome,
        "android-m3-expressive" => Platform::Android,
        "harmonyos-mobile" => Platform::HarmonyMobile,
        "harmonyos-pc" => Platform::HarmonyPc,
        "web-adaptive" => Platform::Web,
        _ => Platform::LinuxGnome,
    }
}

fn platform_name(platform: Platform) -> &'static str {
    match platform {
        Platform::MacOS => "macos",
        Platform::Ios => "ios",
        Platform::Windows => "windows",
        Platform::LinuxGnome => "linux",
        Platform::Android => "android",
        Platform::HarmonyMobile => "harmonyos-mobile",
        Platform::HarmonyPc => "harmonyos-pc",
        Platform::Web => "web",
    }
}

fn size_class_label(size_class: WindowSizeClass) -> &'static str {
    match size_class {
        WindowSizeClass::Compact => "compact",
        WindowSizeClass::Medium => "medium",
        WindowSizeClass::Expanded => "expanded",
        WindowSizeClass::Large => "large",
        WindowSizeClass::XLarge => "xlarge",
    }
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

    use forma_design::builtin_specs;

    use super::*;

    #[test]
    fn default_story_passes_and_respects_diagnostic_budget() {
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
            target: Some(AttachTarget::Story {
                id: "list".into(),
                driver: None,
            }),
            json: true,
            max_diagnostic_chars: 256,
            ..TestConfig::default()
        })
        .unwrap();
        assert!(outcome.text.chars().count() <= 256, "{}", outcome.text);
        let parsed: Value = serde_json::from_str(&outcome.text).unwrap();
        assert!(parsed.is_object(), "{parsed}");

        // Tightest allowed budget (128 chars) must still emit valid JSON across all helpers.
        let single_tiny = format_bounded_single_json(
            false,
            "very-long-story-name-exceeding-minimum-budget",
            99,
            vec![json!({"invariant":"EI-01","node":"@e1","message":"too small".repeat(20)})],
            &"tree ".repeat(50),
            128,
        );
        assert!(single_tiny.chars().count() <= 128, "{single_tiny}");
        assert!(
            serde_json::from_str::<Value>(&single_tiny).is_ok(),
            "{single_tiny}"
        );

        let attached_tiny = format_bounded_attached_json(
            false,
            vec![json!({"invariant":"EI-02","node":"@e2","message":"low contrast".repeat(20)})],
            128,
        );
        assert!(attached_tiny.chars().count() <= 128, "{attached_tiny}");
        assert!(
            serde_json::from_str::<Value>(&attached_tiny).is_ok(),
            "{attached_tiny}"
        );

        let matrix_tiny = format_bounded_matrix_json(
            false,
            &DEFAULT_MATRIX_DLPS
                .iter()
                .map(|s| (*s).to_owned())
                .collect::<Vec<_>>(),
            84,
            10,
            vec![json!({"dlp":"apple-hig-macos","message":"fail".repeat(30)})],
            128,
        );
        assert!(matrix_tiny.chars().count() <= 128, "{matrix_tiny}");
        assert!(
            serde_json::from_str::<Value>(&matrix_tiny).is_ok(),
            "{matrix_tiny}"
        );
    }

    #[test]
    fn matrix_dlp_sweeps_seven_platform_dlps_by_default_and_opt_in_extras() {
        assert_eq!(DEFAULT_MATRIX_DLPS.len(), 7);
        let builtin_ids: Vec<&str> = builtin_specs().iter().map(|s| s.id.as_str()).collect();
        for id in DEFAULT_MATRIX_DLPS {
            assert!(builtin_ids.contains(&id), "missing `{id}` in builtin_specs");
        }
        assert!(resolve_dlp_spec("nonexistent-dlp").is_err());

        let default_outcome = run_test(&TestConfig {
            matrix_dlp: true,
            scales: vec![1.0, 2.0, 3.0],
            json: true,
            ..TestConfig::default()
        })
        .unwrap();
        assert!(default_outcome.passed, "{}", default_outcome.text);
        let parsed: serde_json::Value = serde_json::from_str(&default_outcome.text).unwrap();
        let dlps: Vec<&str> = parsed["dlps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(dlps, DEFAULT_MATRIX_DLPS.to_vec());
        assert_eq!(parsed["runs"].as_u64().unwrap(), 7 * 2 * 3 * 2);

        let extras_outcome = run_test(&TestConfig {
            matrix_dlp: true,
            include_web: true,
            include_hmi: true,
            include_hc: true,
            scales: vec![1.0, 2.0],
            json: true,
            ..TestConfig::default()
        })
        .unwrap();
        let extras: serde_json::Value = serde_json::from_str(&extras_outcome.text).unwrap();
        let extra_dlps: Vec<&str> = extras["dlps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(extra_dlps.len(), 10);
        assert!(extra_dlps.contains(&"web-adaptive"));
        assert!(extra_dlps.contains(&"embedded-hmi"));
        assert!(extra_dlps.contains(&"high-contrast"));
        assert_eq!(extras["runs"].as_u64().unwrap(), 10 * 2 * 2 * 2);
    }

    #[test]
    fn matrix_dlp_json_failure_bundle_stays_within_budget_and_names_tuple() {
        let outcome = run_test(&TestConfig {
            matrix_dlp: true,
            scales: vec![1.0, 2.0, 3.0],
            min_target_px: 48.0,
            json: true,
            max_diagnostic_chars: DEFAULT_MAX_DIAGNOSTIC_CHARS,
            ..TestConfig::default()
        })
        .unwrap();
        assert!(!outcome.passed);
        assert!(outcome.violations > 0);
        assert!(outcome.text.chars().count() <= DEFAULT_MAX_DIAGNOSTIC_CHARS);
        let parsed: serde_json::Value = serde_json::from_str(&outcome.text).unwrap();
        let first = &parsed["failures"][0];
        assert!(first["dlp"].is_string());
        assert!(matches!(first["scheme"].as_str(), Some("light" | "dark")));
        assert!(first["scale"].is_number());
        assert!(matches!(
            first["viewport"].as_str(),
            Some("compact" | "expanded")
        ));
        assert!(first["invariant"].is_string());
        assert!(first["node"].as_str().unwrap().starts_with("@e"));
    }

    #[test]
    fn parse_scales_csv_validates_bounds() {
        assert_eq!(
            parse_scales_csv("1.0, 2.0,3.0").unwrap(),
            vec![1.0, 2.0, 3.0]
        );
        assert!(parse_scales_csv("").is_err());
        assert!(parse_scales_csv("0.5").is_err());
        assert!(parse_scales_csv("4.0").is_err());
        assert!(parse_scales_csv("abc").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn attached_matrix_dlp_sends_color_scheme_for_each_cell() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;
        use std::path::PathBuf;

        let expected_cells =
            DEFAULT_MATRIX_DLPS.len() * MATRIX_SCHEMES.len() * MATRIX_VIEWPORTS.len();
        let sock_path = PathBuf::from(format!("/tmp/fc-matrix-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).unwrap();
        std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let server = std::thread::spawn(move || {
            let mut seen_schemes = Vec::new();
            for _ in 0..expected_cells {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());

                let mut init_line = String::new();
                reader.read_line(&mut init_line).unwrap();
                let init_req: Value = serde_json::from_str(&init_line).unwrap();
                assert_eq!(init_req["jsonrpc"], "2.0");
                assert_eq!(init_req["method"], "initialize");
                writeln!(
                    stream,
                    "{}",
                    json!({
                        "jsonrpc": "2.0",
                        "id": init_req["id"],
                        "result": { "protocolVersion": "2025-03-26" }
                    })
                )
                .unwrap();
                stream.flush().unwrap();

                for _ in 0..2 {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let req: Value = serde_json::from_str(&line).unwrap();
                    assert_eq!(req["jsonrpc"], "2.0");
                    assert_eq!(req["method"], "tools/call");
                    let name = req["params"]["name"].as_str().unwrap();
                    let result = if name == TOOL_SET_ADAPTIVE_ENV {
                        let scheme = req["params"]["arguments"]["color_scheme"]
                            .as_str()
                            .unwrap()
                            .to_owned();
                        seen_schemes.push(scheme);
                        json!({})
                    } else {
                        assert_eq!(name, TOOL_AUDIT_ERGONOMICS);
                        json!({
                            "content": [{ "type": "text", "text": "[]" }],
                            "isError": false
                        })
                    };
                    let reply = json!({
                        "jsonrpc": "2.0",
                        "id": req["id"],
                        "result": result,
                    });
                    writeln!(stream, "{reply}").unwrap();
                    stream.flush().unwrap();
                }
            }
            seen_schemes
        });

        let outcome = run_test(&TestConfig {
            target: Some(AttachTarget::UnixSocket {
                path: sock_path.clone(),
                token: None,
            }),
            matrix_dlp: true,
            scales: vec![1.0],
            json: true,
            ..TestConfig::default()
        })
        .unwrap();
        let seen_schemes = server.join().unwrap();
        let _ = std::fs::remove_file(&sock_path);
        assert!(outcome.passed, "{}", outcome.text);
        assert_eq!(seen_schemes.len(), expected_cells);
        let light_count = seen_schemes
            .iter()
            .filter(|s| s.as_str() == "light")
            .count();
        let dark_count = seen_schemes.iter().filter(|s| s.as_str() == "dark").count();
        assert_eq!(light_count, expected_cells / 2);
        assert_eq!(dark_count, expected_cells / 2);
    }
}
