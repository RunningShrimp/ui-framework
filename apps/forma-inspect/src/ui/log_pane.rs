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
    /// Accepted component count (`<= MAX_GENUI_NODES`).
    pub accepted_nodes: usize,
    /// Diagnostic messages (rejections and `DIAG_EI07_HITL_GATED` warnings).
    pub diagnostics: Vec<String>,
    /// Preview labels permitted by [`TRUST_CATALOG`].
    pub preview_labels: Vec<String>,
}

/// Validate A2UI 1.0 JSONL lines against [`TRUST_CATALOG`], node/depth limits, and `EI-07`.
#[must_use]
pub fn validate_a2ui_jsonl(source: &str) -> A2uiSandboxReport {
    let mut accepted_nodes = 0usize;
    let mut diagnostics = Vec::new();
    let mut preview_labels = Vec::new();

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
        let depth = measure_depth(&value);
        if depth > MAX_GENUI_DEPTH {
            diagnostics.push(format!(
                "line {line_no}: depth {depth} > MAX_GENUI_DEPTH={MAX_GENUI_DEPTH}"
            ));
            continue;
        }
        let comp = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("Unknown");
        if !TRUST_CATALOG.contains(&comp) {
            diagnostics.push(format!(
                "line {line_no}: component `{comp}` blocked by TrustCatalog"
            ));
            continue;
        }
        if value
            .get("destructive")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            diagnostics.push(format!(
                "line {line_no}: {DIAG_EI07_HITL_GATED} destructive `{comp}` routed through HITL"
            ));
        }
        let label = value
            .get("title")
            .or_else(|| value.get("text"))
            .or_else(|| value.get("label"))
            .and_then(Value::as_str)
            .unwrap_or(comp);
        preview_labels.push(format!("{comp}: {label}"));
        accepted_nodes += 1;
    }

    A2uiSandboxReport {
        accepted_nodes,
        diagnostics,
        preview_labels,
    }
}

fn measure_depth(val: &Value) -> usize {
    match val {
        Value::Array(items) => 1 + items.iter().map(measure_depth).max().unwrap_or(0),
        Value::Object(map) => 1 + map.values().map(measure_depth).max().unwrap_or(0),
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
