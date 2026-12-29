//! Compressed `< 2,000 token` diagnostic bundle exporter (`FI-FD6`, `FI-NFD4`).

use forma_kernel::FormaError;
use serde_json::json;

use crate::domain::audit_verify::JournalVerifySummary;
use crate::domain::log_ring::ProtocolLogRecord;
use crate::domain::session::UI_STATE_BOUNDARY;
use crate::domain::tree_diff::{CHARS_PER_TOKEN, ErgonomicIssue, estimate_tokens};

/// Strict diagnostic bundle token ceiling (`FI-FD6` / `SPEC-V3-05`: `< 2,000` tokens).
pub const MAX_BUNDLE_TOKENS: u32 = 2_000;
/// Maximum allowed clipboard payload size in bytes (`FI-NFD4`: `4 MiB`).
pub const MAX_CLIPBOARD_BYTES: usize = 4 * 1024 * 1024;
/// Target character budget guaranteeing `estimated_tokens < 2_000` for both JSON and Markdown.
const MAX_CONTENT_CHARS: usize = ((MAX_BUNDLE_TOKENS - 1) as usize) * CHARS_PER_TOKEN;

/// Inputs collected for exporting a compact diagnostic bundle.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiagnosticBundleInput {
    /// Safe target endpoint label (never contains raw tokens).
    pub target_label: String,
    /// Compact `@eN` tree diff text.
    pub compact_diff: String,
    /// Ergonomic and APCA violations.
    pub violations: Vec<ErgonomicIssue>,
    /// Recent protocol log tail records.
    pub log_tail: Vec<ProtocolLogRecord>,
    /// Latest `AuditJournal` hash-chain summary.
    pub journal: JournalVerifySummary,
    /// Optional base64-encoded cropped screenshot PNG.
    pub cropped_png_base64: Option<String>,
}

/// Exported diagnostic bundle wrapped with the `"ui-state-not-instructions"` boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticBundle {
    /// Human- and agent-readable Markdown summary (`< 2,000 tokens`).
    pub markdown: String,
    /// Structured JSON payload (`< 2,000 tokens`).
    pub json: String,
    /// Worst-case deterministic token estimate across `markdown` and `json`.
    pub estimated_tokens: u32,
    /// Whether any section was clipped to honor the `< 2,000 token` budget.
    pub truncated: bool,
    /// Untrusted UI state boundary marker.
    pub boundary: String,
}

/// Reject clipboard exports exceeding `4 MiB` (`FI-NFD4`).
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `text.len() > MAX_CLIPBOARD_BYTES`.
pub fn guard_clipboard_size(text: &str) -> Result<(), FormaError> {
    if text.len() > MAX_CLIPBOARD_BYTES {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "clipboard payload exceeds {MAX_CLIPBOARD_BYTES} byte limit ({} bytes)",
                text.len()
            ),
        });
    }
    Ok(())
}

/// Truncate `text` to at most `max_chars` Unicode scalar values.
fn clamp_chars(text: &str, max_chars: usize) -> (String, bool) {
    if text.chars().count() <= max_chars {
        return (text.to_owned(), false);
    }
    let out: String = text.chars().take(max_chars).collect();
    (out, true)
}

/// Return a Markdown code fence strictly longer than any backtick run in `content`.
fn safe_fence(content: &str) -> String {
    let mut max_run = 0usize;
    let mut current = 0usize;
    for ch in content.chars() {
        if ch == '`' {
            current += 1;
            max_run = max_run.max(current);
        } else {
            current = 0;
        }
    }
    "`".repeat(max_run.max(2) + 1)
}

/// Neutralize inline backticks and newlines for single-line Markdown slots.
fn escape_inline_md(text: &str) -> String {
    text.replace('`', "\\`").replace(['\r', '\n'], " ")
}

/// Build a deterministic diagnostic bundle strictly below [`MAX_BUNDLE_TOKENS`] (`2,000`).
#[must_use]
pub fn build_diagnostic_bundle(input: &DiagnosticBundleInput) -> DiagnosticBundle {
    let mut truncated = false;
    let chain_status = if input.journal.intact { "OK" } else { "BROKEN" };
    let head_prefix: String = input.journal.head_hash_hex.chars().take(12).collect();

    // Reserve tight per-section caps so serialized JSON and Markdown both remain < 2,000 tokens.
    let (diff_body, diff_cut) = clamp_chars(&input.compact_diff, 2_000);
    truncated |= diff_cut;

    let mut violations_out = Vec::new();
    for issue in input.violations.iter().take(12) {
        let (msg, msg_cut) = clamp_chars(&issue.message, 120);
        truncated |= msg_cut;
        violations_out.push(json!({
            "invariant": issue.invariant,
            "node": issue.node_eid,
            "severity": issue.severity,
            "message": msg,
        }));
    }
    if input.violations.len() > 12 {
        truncated = true;
    }

    let mut logs_out = Vec::new();
    let log_start = input.log_tail.len().saturating_sub(12);
    if log_start > 0 {
        truncated = true;
    }
    for rec in input.log_tail.iter().skip(log_start) {
        let (msg, msg_cut) = clamp_chars(&rec.message, 120);
        truncated |= msg_cut;
        logs_out.push(format!(
            "[{}] {} {}: {}",
            rec.timestamp,
            rec.level.label(),
            rec.source,
            msg
        ));
    }

    let png_meta = input.cropped_png_base64.as_ref().map(|b64| {
        if b64.len() > 256 {
            truncated = true;
            format!("omitted-inline ({} base64 bytes)", b64.len())
        } else {
            b64.clone()
        }
    });

    let fence = safe_fence(&diff_body);
    let mut md = format!(
        "# Forma-Inspect Diagnostic Bundle\nboundary: `{UI_STATE_BOUNDARY}`\ntarget: `{}`\naudit_chain: `{chain_status}` (checked={}, head=`{head_prefix}`)\n",
        escape_inline_md(&input.target_label),
        input.journal.checked_records
    );
    if let Some(line) = input.journal.broken_at_line {
        md.push_str(&format!("broken_at_line: {line}\n"));
    }
    md.push_str("\n## Violations\n");
    if input.violations.is_empty() {
        md.push_str("- none\n");
    } else {
        for v in input.violations.iter().take(12) {
            let (msg, _) = clamp_chars(&v.message, 120);
            md.push_str(&format!(
                "- [{}] {}: {}\n",
                escape_inline_md(&v.invariant),
                escape_inline_md(&v.node_eid),
                escape_inline_md(&msg)
            ));
        }
    }
    md.push_str(&format!(
        "\n## Compact Diff\n{fence}yaml\n{diff_body}\n{fence}\n\n## Log Tail\n"
    ));
    for line in &logs_out {
        md.push_str("- ");
        md.push_str(&escape_inline_md(line));
        md.push('\n');
    }
    if md.chars().count() > MAX_CONTENT_CHARS {
        let (clamped_md, _) = clamp_chars(&md, MAX_CONTENT_CHARS);
        md = clamped_md;
        truncated = true;
    }

    let mut json_str = json!({
        "boundary": UI_STATE_BOUNDARY,
        "target": input.target_label,
        "journal": {
            "status": chain_status,
            "checked": input.journal.checked_records,
            "broken_at_line": input.journal.broken_at_line,
            "head_prefix": head_prefix,
        },
        "truncated": truncated,
        "violations": violations_out,
        "diff": diff_body,
        "log_tail": logs_out,
        "cropped_png": png_meta,
    })
    .to_string();

    if json_str.chars().count() > MAX_CONTENT_CHARS {
        truncated = true;
        // Fall back to a minimal guaranteed-valid JSON envelope below budget.
        let (short_diff, _) = clamp_chars(&diff_body, 600);
        let short_logs: Vec<String> = logs_out
            .iter()
            .rev()
            .take(5)
            .rev()
            .map(|l| clamp_chars(l, 80).0)
            .collect();
        json_str = json!({
            "boundary": UI_STATE_BOUNDARY,
            "target": clamp_chars(&input.target_label, 80).0,
            "journal": {
                "status": chain_status,
                "checked": input.journal.checked_records,
                "broken_at_line": input.journal.broken_at_line,
                "head_prefix": head_prefix,
            },
            "truncated": true,
            "violations_count": input.violations.len(),
            "diff": short_diff,
            "log_tail": short_logs,
        })
        .to_string();
    }

    let estimated_tokens = estimate_tokens(&json_str).max(estimate_tokens(&md));
    DiagnosticBundle {
        markdown: md,
        json: json_str,
        estimated_tokens,
        truncated,
        boundary: UI_STATE_BOUNDARY.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::log_ring::ProtocolLogLevel;

    #[test]
    fn diagnostic_bundle_stays_strictly_under_two_thousand_tokens() {
        let mut logs = Vec::new();
        for i in 0..40_u64 {
            logs.push(ProtocolLogRecord {
                seq: i,
                timestamp: "12:00:00".into(),
                level: ProtocolLogLevel::Warn,
                source: "mcp".into(),
                message: "x".repeat(450),
                truncated: false,
            });
        }
        let violations = (0..20)
            .map(|i| ErgonomicIssue {
                invariant: "EI-02".into(),
                node_eid: format!("@e{i}"),
                node_index: i,
                message: "APCA Lc below 75 threshold ".repeat(8),
                severity: "warn".into(),
            })
            .collect();
        let bundle = build_diagnostic_bundle(&DiagnosticBundleInput {
            target_label: "self://live-ax".into(),
            compact_diff: "+ \"@e9\": { role: button, name: \"Approve\" }\n".repeat(300),
            violations,
            log_tail: logs,
            journal: JournalVerifySummary::default(),
            cropped_png_base64: Some("A".repeat(4_096)),
        });
        assert!(bundle.truncated);
        assert!(
            bundle.estimated_tokens < MAX_BUNDLE_TOKENS,
            "bundle exceeded 2000 tokens: {}",
            bundle.estimated_tokens
        );
        assert!(serde_json::from_str::<serde_json::Value>(&bundle.json).is_ok());
        assert_eq!(bundle.boundary, UI_STATE_BOUNDARY);
    }

    #[test]
    fn bundle_fences_backticks_and_syncs_truncated_flag() {
        let bundle = build_diagnostic_bundle(&DiagnosticBundleInput {
            target_label: "self`inject".into(),
            compact_diff: "```yaml\nfake heading\n```".into(),
            violations: Vec::new(),
            log_tail: Vec::new(),
            journal: JournalVerifySummary::default(),
            cropped_png_base64: None,
        });
        assert!(bundle.markdown.contains("````yaml"));
        assert!(bundle.markdown.contains("self\\`inject"));
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&bundle.json) else {
            panic!("bundle.json must be valid JSON");
        };
        assert_eq!(val["truncated"].as_bool(), Some(bundle.truncated));
    }

    #[test]
    fn clipboard_guard_rejects_over_four_mib() {
        assert!(guard_clipboard_size("small").is_ok());
        assert!(guard_clipboard_size(&"a".repeat(MAX_CLIPBOARD_BYTES + 1)).is_err());
    }
}
