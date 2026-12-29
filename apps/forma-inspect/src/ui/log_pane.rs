//! Protocol call `DataTable`, incremental-highlighted `LogViewer`, and A2UI 1.0 sandbox (`FI-FD3`, `FI-FD6`).

use forma_kernel::{ColorRole, Role};
use forma_rust_dsl::{
    Align, Badge, BadgeTone, Card, CodeView, DataTable, Direction, Element, LogEntry, LogLevel,
    LogViewer, RichSpan, Text, View,
};
use forma_syntax::SyntaxTheme;
use serde_json::Value;

use crate::domain::{ProtocolLogLevel, filter_tool_calls};
use crate::ui::{InspectAppState, ToolCallCard, ToolStatus};

/// Maximum nodes permitted inside an A2UI 1.0 sandbox payload (`FI-FD6`).
pub const MAX_GENUI_NODES: usize = 150;
/// Maximum nesting depth permitted inside an A2UI 1.0 sandbox payload (`FI-FD6`).
pub const MAX_GENUI_DEPTH: usize = 16;
/// Maximum total payload size in bytes permitted inside an A2UI 1.0 sandbox payload (`FI-FD6`).
pub const MAX_GENUI_BYTES: usize = 64 * 1024;
/// Diagnostic code emitted when an A2UI destructive action requires HITL gating (`EI-07`).
pub const DIAG_EI07_HITL_GATED: &str = "DIAG_EI07_HITL_GATED";
/// Component allowlist for zero-iframe A2UI 1.0 sandbox preview.
pub const TRUST_CATALOG: &[&str] = &[
    "Column",
    "Row",
    "Card",
    "Text",
    "Badge",
    "Button",
    "ProgressBar",
];

/// Validation summary emitted by the A2UI 1.0 JSONL sandbox (`FI-FD6`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct A2uiSandboxReport {
    /// Accepted component count (`<= MAX_GENUI_NODES`), counting nested nodes.
    pub accepted_nodes: usize,
    /// Diagnostic messages (rejections and `DIAG_EI07_HITL_GATED` warnings).
    pub diagnostics: Vec<String>,
    /// Preview labels permitted by [`TRUST_CATALOG`].
    pub preview_labels: Vec<String>,
}

/// Validate A2UI 1.0 JSONL lines recursively against [`TRUST_CATALOG`], payload/node/depth
/// bounds, XSS/scheme/event-handler guards, and fail-closed `EI-07` HITL gating.
#[must_use]
pub fn validate_a2ui_jsonl(source: &str) -> A2uiSandboxReport {
    let mut accepted_nodes = 0usize;
    let mut diagnostics = Vec::new();
    let mut preview_labels = Vec::new();

    if source.len() > MAX_GENUI_BYTES {
        diagnostics.push(format!(
            "payload size {} exceeded MAX_GENUI_BYTES={MAX_GENUI_BYTES}",
            source.len()
        ));
        return A2uiSandboxReport {
            accepted_nodes,
            diagnostics,
            preview_labels,
        };
    }

    for (idx, raw) in source.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if accepted_nodes >= MAX_GENUI_NODES {
            diagnostics.push(format!(
                "line {line_no}: exceeded MAX_GENUI_NODES={MAX_GENUI_NODES}"
            ));
            break;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            diagnostics.push(format!("line {line_no}: malformed JSONL isolated"));
            continue;
        };
        let depth = measure_depth_capped(&value, MAX_GENUI_DEPTH);
        if depth > MAX_GENUI_DEPTH {
            diagnostics.push(format!(
                "line {line_no}: depth {depth} > MAX_GENUI_DEPTH={MAX_GENUI_DEPTH}"
            ));
            continue;
        }

        let mut line_nodes = 0usize;
        let mut line_labels = Vec::new();
        let mut line_diags = Vec::new();
        let budget = MAX_GENUI_NODES.saturating_sub(accepted_nodes);
        if validate_component(
            &value,
            line_no,
            budget,
            &mut line_nodes,
            &mut line_labels,
            &mut line_diags,
        ) {
            accepted_nodes += line_nodes;
            preview_labels.extend(line_labels);
        } else {
            diagnostics.extend(line_diags);
        }
    }

    A2uiSandboxReport {
        accepted_nodes,
        diagnostics,
        preview_labels,
    }
}

fn validate_component(
    val: &Value,
    line_no: usize,
    budget: usize,
    node_count: &mut usize,
    labels: &mut Vec<String>,
    diags: &mut Vec<String>,
) -> bool {
    let Some(map) = val.as_object() else {
        diags.push(format!("line {line_no}: component must be a JSON object"));
        return false;
    };
    let comp = map.get("type").and_then(Value::as_str).unwrap_or("Unknown");
    if !TRUST_CATALOG.contains(&comp) {
        diags.push(format!(
            "line {line_no}: component `{comp}` blocked by TrustCatalog"
        ));
        return false;
    }
    if *node_count >= budget {
        diags.push(format!(
            "line {line_no}: exceeded MAX_GENUI_NODES={MAX_GENUI_NODES}"
        ));
        return false;
    }
    match map.get("destructive") {
        Some(Value::Bool(true)) => {
            diags.push(format!(
                "line {line_no}: {DIAG_EI07_HITL_GATED} destructive `{comp}` blocked pending HITL"
            ));
            return false;
        }
        Some(Value::Bool(false)) | None => {}
        Some(_) => {
            diags.push(format!(
                "line {line_no}: {DIAG_EI07_HITL_GATED} non-boolean `destructive` blocked on `{comp}`"
            ));
            return false;
        }
    }

    *node_count += 1;
    let label = map
        .get("title")
        .or_else(|| map.get("text"))
        .or_else(|| map.get("label"))
        .and_then(Value::as_str)
        .unwrap_or(comp);
    labels.push(format!("{comp}: {label}"));

    for (key, prop_val) in map {
        if is_forbidden_event_key(key) {
            diags.push(format!(
                "line {line_no}: forbidden event handler key `{key}` blocked"
            ));
            return false;
        }
        if let Some(pat) = find_unsafe_pattern(key) {
            diags.push(format!(
                "line {line_no}: unsafe pattern `{pat}` in key `{key}` blocked"
            ));
            return false;
        }
        if key == "children" {
            let Some(children) = prop_val.as_array() else {
                diags.push(format!(
                    "line {line_no}: `children` must be an array of components"
                ));
                return false;
            };
            for child in children {
                if !validate_component(child, line_no, budget, node_count, labels, diags) {
                    return false;
                }
            }
            continue;
        }
        if !validate_property_value(prop_val, line_no, budget, node_count, labels, diags) {
            return false;
        }
    }
    true
}

fn validate_property_value(
    val: &Value,
    line_no: usize,
    budget: usize,
    node_count: &mut usize,
    labels: &mut Vec<String>,
    diags: &mut Vec<String>,
) -> bool {
    match val {
        Value::String(s) => {
            if let Some(pat) = find_unsafe_pattern(s) {
                diags.push(format!(
                    "line {line_no}: unsafe pattern `{pat}` in value blocked"
                ));
                return false;
            }
            true
        }
        Value::Array(items) => items
            .iter()
            .all(|item| validate_property_value(item, line_no, budget, node_count, labels, diags)),
        Value::Object(map) => {
            if map.contains_key("type") {
                return validate_component(val, line_no, budget, node_count, labels, diags);
            }
            for (k, v) in map {
                if is_forbidden_event_key(k) {
                    diags.push(format!(
                        "line {line_no}: forbidden event handler key `{k}` blocked"
                    ));
                    return false;
                }
                if let Some(pat) = find_unsafe_pattern(k) {
                    diags.push(format!(
                        "line {line_no}: unsafe pattern `{pat}` in key `{k}` blocked"
                    ));
                    return false;
                }
                if k == "destructive" {
                    match v {
                        Value::Bool(false) => {}
                        _ => {
                            diags.push(format!(
                                "line {line_no}: {DIAG_EI07_HITL_GATED} nested `destructive` flag blocked"
                            ));
                            return false;
                        }
                    }
                }
                if !validate_property_value(v, line_no, budget, node_count, labels, diags) {
                    return false;
                }
            }
            true
        }
        _ => true,
    }
}

fn is_forbidden_event_key(key: &str) -> bool {
    let trimmed = key.trim().to_ascii_lowercase();
    trimmed.len() > 2 && trimmed.starts_with("on")
}

fn find_unsafe_pattern(raw: &str) -> Option<&'static str> {
    let compact: String = raw
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && !c.is_ascii_control())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    for needle in ["<script", "<iframe", "javascript:", "data:"] {
        if compact.contains(needle) {
            return Some(needle);
        }
    }
    if contains_inline_event_handler(raw) {
        return Some("on*=");
    }
    None
}

/// Detect inline HTML-style `on<alpha>\s*=` assignments while preserving word boundaries.
fn contains_inline_event_handler(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut i = 0usize;
    while i + 3 < bytes.len() {
        let boundary = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if boundary
            && bytes[i] == b'o'
            && bytes[i + 1] == b'n'
            && bytes[i + 2].is_ascii_alphabetic()
        {
            let mut j = i + 3;
            while j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                j += 1;
            }
            while j < bytes.len() && (bytes[j].is_ascii_whitespace() || bytes[j].is_ascii_control())
            {
                j += 1;
            }
            if bytes.get(j) == Some(&b'=') {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn measure_depth_capped(val: &Value, cap: usize) -> usize {
    if cap == 0 {
        return 1;
    }
    match val {
        Value::Array(items) => {
            1 + items
                .iter()
                .map(|v| measure_depth_capped(v, cap - 1))
                .max()
                .unwrap_or(0)
        }
        Value::Object(map) => {
            1 + map
                .values()
                .map(|v| measure_depth_capped(v, cap - 1))
                .max()
                .unwrap_or(0)
        }
        _ => 1,
    }
}

/// Build the MCP protocol tool-call `DataTable` panel (`FI-FD3`).
#[must_use]
pub fn build_calls_pane(state: &InspectAppState) -> View {
    let filtered = filter_tool_calls(&state.calls, &state.call_filter);
    let rows: Vec<Vec<String>> = filtered
        .iter()
        .map(|row| {
            vec![
                format!("#{}", row.seq),
                row.tool_name.clone(),
                row.risk_tier.clone(),
                format!("{} us", row.duration_us),
                if row.ok {
                    String::from("OK")
                } else {
                    row.error_code
                        .clone()
                        .unwrap_or_else(|| String::from("ERR"))
                },
            ]
        })
        .collect();
    let table = DataTable::new(
        "Protocol Calls",
        ["Seq", "Tool", "Risk", "Latency", "Status"],
        rows,
    )
    .compact(true)
    .sticky_header(true)
    .row_action_prefix("call:select");

    let mut panel = Element::new(Role::Generic, "Protocol Calls Panel")
        .direction(Direction::Column)
        .with_gap(6.0)
        .push(
            Element::row(6.0)
                .align(Align::Center)
                .push(Text::title("Protocol Calls").color_role(ColorRole::Text))
                .push(Badge::new(format!("{} calls", filtered.len())).tone(BadgeTone::Info)),
        )
        .push(table);

    if let Some(latest) = filtered.last() {
        let status = if latest.ok {
            ToolStatus::Succeeded
        } else {
            ToolStatus::Failed
        };
        panel = panel.push(
            ToolCallCard::new(&latest.tool_name, status, &latest.payload_digest)
                .duration_ms((latest.duration_us / 1_000) as u32),
        );
    }
    panel.into()
}

/// Build the virtualized `LogViewer` plus incremental JSONL syntax preview (`FI-FD3`).
#[must_use]
pub fn build_logs_pane(state: &InspectAppState) -> View {
    let entries: Vec<LogEntry> = state
        .log_ring
        .filtered(state.log_min_level, &state.log_query)
        .into_iter()
        .map(|rec| {
            let level = match rec.level {
                ProtocolLogLevel::Trace => LogLevel::Trace,
                ProtocolLogLevel::Info => LogLevel::Info,
                ProtocolLogLevel::Warn => LogLevel::Warn,
                ProtocolLogLevel::Error => LogLevel::Error,
            };
            LogEntry::new(rec.timestamp, level, rec.source, rec.message)
        })
        .collect();

    let viewer = LogViewer::new("Protocol Logs", entries)
        .min_level(match state.log_min_level {
            ProtocolLogLevel::Trace => LogLevel::Trace,
            ProtocolLogLevel::Info => LogLevel::Info,
            ProtocolLogLevel::Warn => LogLevel::Warn,
            ProtocolLogLevel::Error => LogLevel::Error,
        })
        .search(&state.log_query)
        .viewport_height(150.0)
        .sticky_bottom(state.log_sticky_bottom)
        .jump_latest_action("log:jump_latest");

    let line_count = state.json_highlighter.line_count();
    let code_text = state.json_highlighter.lines().join("\n");
    let highlighted: Vec<Vec<RichSpan>> = (0..line_count)
        .map(|idx| {
            state
                .json_highlighter
                .line_spans(idx, 12.0, SyntaxTheme::DarkPlus, &[], "", None)
                .into_iter()
                .map(|s| RichSpan {
                    start: s.start,
                    end: s.end,
                    weight: s.weight,
                    size: s.size,
                    color: s.color,
                    italic: s.italic,
                    underline: s.underline,
                    background: s.background,
                })
                .collect()
        })
        .collect();
    let code = CodeView::new("JSONL Payload Preview", code_text)
        .line_numbers(true)
        .highlighted_lines(highlighted);

    Element::new(Role::Generic, "Protocol Logs Panel")
        .direction(Direction::Column)
        .with_gap(6.0)
        .push(viewer)
        .push(code)
        .into()
}

/// Build the zero-iframe A2UI 1.0 JSONL sandbox panel (`FI-FD6`).
#[must_use]
pub fn build_a2ui_pane(state: &InspectAppState) -> View {
    let report = validate_a2ui_jsonl(&state.a2ui_source);
    let mut card = Card::new("A2UI Sandbox Panel").push(
        Element::row(6.0)
            .align(Align::Center)
            .push(Text::title("A2UI 1.0 Sandbox").color_role(ColorRole::Text))
            .push(
                Badge::new(format!(
                    "{}/{} nodes",
                    report.accepted_nodes, MAX_GENUI_NODES
                ))
                .tone(BadgeTone::Info),
            ),
    );
    for preview in &report.preview_labels {
        card = card.push(Text::caption(preview.clone()).color_role(ColorRole::Text));
    }
    for diag in &report.diagnostics {
        let tone = if diag.contains(DIAG_EI07_HITL_GATED) {
            BadgeTone::Warning
        } else {
            BadgeTone::Danger
        };
        card = card.push(Badge::new(diag.clone()).tone(tone));
    }
    card.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a2ui_blocks_nested_disallowed_children_and_counts_tree_nodes() {
        let nested_bad = r#"{"type":"Card","children":[{"type":"Column","children":[{"type":"Script","src":"evil"}]}]}"#;
        let bad_report = validate_a2ui_jsonl(nested_bad);
        assert_eq!(bad_report.accepted_nodes, 0);
        assert!(bad_report.preview_labels.is_empty());
        assert!(
            bad_report
                .diagnostics
                .iter()
                .any(|d| d.contains("TrustCatalog"))
        );

        let nested_ok = r#"{"type":"Card","title":"Summary","children":[{"type":"Text","text":"Ongoing"},{"type":"Badge","label":"Loading data"}]}"#;
        let ok_report = validate_a2ui_jsonl(nested_ok);
        assert_eq!(ok_report.accepted_nodes, 3);
        assert_eq!(ok_report.preview_labels.len(), 3);
        assert!(ok_report.diagnostics.is_empty());

        let nested_in_prop = r#"{"type":"Card","props":{"footer":{"type":"Iframe"}}}"#;
        let prop_report = validate_a2ui_jsonl(nested_in_prop);
        assert_eq!(prop_report.accepted_nodes, 0);
        assert!(
            prop_report
                .diagnostics
                .iter()
                .any(|d| d.contains("TrustCatalog"))
        );
    }

    #[test]
    fn a2ui_blocks_xss_schemes_and_event_handlers_case_insensitively() {
        for payload in [
            r#"{"type":"Text","text":"<ScRiPt>alert(1)</script>"}"#,
            r#"{"type":"Text","text":"<IFRAME src=x>"}"#,
            r#"{"type":"Button","label":"Go","href":"JaVa\tScRiPt:alert(1)"}"#,
            r#"{"type":"Text","text":"DATA:text/html,boom"}"#,
            r#"{"type":"Button","label":"Click","onClick":"run()"}"#,
            r#"{"type":"Card","props":{"ONERROR":"boom"}}"#,
            r#"{"type":"Text","text":"<img onError = alert(1)>"}"#,
        ] {
            let report = validate_a2ui_jsonl(payload);
            assert_eq!(
                report.accepted_nodes, 0,
                "expected payload to be rejected: {payload}"
            );
            assert!(
                report.preview_labels.is_empty(),
                "rejected payload leaked preview label: {payload}"
            );
            assert!(
                !report.diagnostics.is_empty(),
                "expected diagnostic for payload: {payload}"
            );
        }
    }

    #[test]
    fn a2ui_blocks_destructive_items_instead_of_accepting_them() {
        let top = r#"{"type":"Button","label":"Delete","destructive":true}"#;
        let top_report = validate_a2ui_jsonl(top);
        assert_eq!(top_report.accepted_nodes, 0);
        assert!(top_report.preview_labels.is_empty());
        assert!(
            top_report
                .diagnostics
                .iter()
                .any(|d| d.contains(DIAG_EI07_HITL_GATED))
        );

        let nested =
            r#"{"type":"Card","children":[{"type":"Button","label":"Wipe","destructive":true}]}"#;
        let nested_report = validate_a2ui_jsonl(nested);
        assert_eq!(nested_report.accepted_nodes, 0);
        assert!(nested_report.preview_labels.is_empty());
        assert!(
            nested_report
                .diagnostics
                .iter()
                .any(|d| d.contains(DIAG_EI07_HITL_GATED))
        );
    }

    #[test]
    fn a2ui_enforces_byte_node_and_depth_caps() {
        let huge = format!(
            "{{\"type\":\"Text\",\"text\":\"{}\"}}",
            "x".repeat(MAX_GENUI_BYTES + 1)
        );
        let huge_report = validate_a2ui_jsonl(&huge);
        assert_eq!(huge_report.accepted_nodes, 0);
        assert!(
            huge_report
                .diagnostics
                .iter()
                .any(|d| d.contains("MAX_GENUI_BYTES"))
        );

        let children = (0..MAX_GENUI_NODES)
            .map(|i| format!("{{\"type\":\"Text\",\"text\":\"n{i}\"}}"))
            .collect::<Vec<_>>()
            .join(",");
        let too_many = format!("{{\"type\":\"Column\",\"children\":[{children}]}}");
        let node_report = validate_a2ui_jsonl(&too_many);
        assert_eq!(node_report.accepted_nodes, 0);
        assert!(
            node_report
                .diagnostics
                .iter()
                .any(|d| d.contains("MAX_GENUI_NODES"))
        );

        let mut deep = String::from(r#"{"type":"Text","text":"leaf"}"#);
        for _ in 0..MAX_GENUI_DEPTH {
            deep = format!(r#"{{"type":"Column","children":[{deep}]}}"#);
        }
        let depth_report = validate_a2ui_jsonl(&deep);
        assert_eq!(depth_report.accepted_nodes, 0);
        assert!(
            depth_report
                .diagnostics
                .iter()
                .any(|d| d.contains("MAX_GENUI_DEPTH"))
        );
    }
}
