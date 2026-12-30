//! Protocol call `DataTable`, incremental-highlighted `LogViewer`, and A2UI 1.0 sandbox (`FI-FD3`, `FI-FD6`).

use forma_kernel::{ColorRole, Role};
use forma_rust_dsl::{
    Align, Badge, BadgeTone, Card, CodeView, DataTable, Direction, Element, LogEntry, LogLevel,
    LogViewer, RichSpan, Text, View,
};
use forma_syntax::SyntaxTheme;

use crate::domain::{ProtocolLogLevel, filter_tool_calls};
use crate::ui::{InspectAppState, ToolCallCard, ToolStatus};

#[cfg(feature = "mcp")]
pub use forma_ax::genui::{
    A2uiSandboxReport, DIAG_EI07_HITL_GATED, MAX_GENUI_BYTES, MAX_GENUI_DEPTH, MAX_GENUI_NODES,
    TRUST_CATALOG, validate_a2ui_jsonl,
};

/// Maximum nodes permitted inside an A2UI 1.0 sandbox payload (`FI-FD6`).
#[cfg(not(feature = "mcp"))]
pub const MAX_GENUI_NODES: usize = 150;
/// Maximum nesting depth permitted inside an A2UI 1.0 sandbox payload (`FI-FD6`).
#[cfg(not(feature = "mcp"))]
pub const MAX_GENUI_DEPTH: usize = 16;
/// Maximum total payload size in bytes permitted inside an A2UI 1.0 sandbox payload (`FI-FD6`).
#[cfg(not(feature = "mcp"))]
pub const MAX_GENUI_BYTES: usize = 64 * 1024;
/// Diagnostic code emitted when an A2UI destructive action requires HITL gating (`EI-07`).
#[cfg(not(feature = "mcp"))]
pub const DIAG_EI07_HITL_GATED: &str = "DIAG_EI07_HITL_GATED";
/// Component allowlist for zero-iframe A2UI 1.0 sandbox preview.
#[cfg(not(feature = "mcp"))]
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
#[cfg(not(feature = "mcp"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct A2uiSandboxReport {
    /// Accepted component count (`<= MAX_GENUI_NODES`), counting nested nodes.
    pub accepted_nodes: usize,
    /// Diagnostic messages (rejections and `DIAG_EI07_HITL_GATED` warnings).
    pub diagnostics: Vec<String>,
    /// Preview labels permitted by [`TRUST_CATALOG`].
    pub preview_labels: Vec<String>,
}

/// Fail-closed stub when built without the `mcp` feature (which supplies `forma_ax::genui`).
#[cfg(not(feature = "mcp"))]
#[must_use]
pub fn validate_a2ui_jsonl(_source: &str) -> A2uiSandboxReport {
    A2uiSandboxReport {
        accepted_nodes: 0,
        diagnostics: vec![String::from("A2UI sandbox validation requires mcp feature")],
        preview_labels: Vec::new(),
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

#[cfg(all(test, feature = "mcp"))]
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
