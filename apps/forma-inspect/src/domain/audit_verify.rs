//! SHA-256 `AuditJournal` hash-chain verification summary (`FI-FD5`).

#[cfg(feature = "mcp")]
use serde_json::{Value, json};

/// Genesis `prev_hash` placeholder matching `forma_ax::journal::GENESIS_HASH`.
pub const GENESIS_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// Result of verifying an append-only `AuditJournal` JSONL hash chain (`FI-FD5`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalVerifySummary {
    /// Number of valid records verified before completion or first break.
    pub checked_records: u64,
    /// `true` when every checked line's SHA-256 digest, `prev_hash`, and `seq` matched.
    pub intact: bool,
    /// 1-based line number of the first integrity break, if any.
    pub broken_at_line: Option<u64>,
    /// Human-readable description of the break, if any.
    pub reason: Option<String>,
    /// Head SHA-256 hex digest of the last valid record (or [`GENESIS_HASH`] if empty).
    pub head_hash_hex: String,
}

impl Default for JournalVerifySummary {
    fn default() -> Self {
        Self {
            checked_records: 0,
            intact: true,
            broken_at_line: None,
            reason: None,
            head_hash_hex: GENESIS_HASH.to_owned(),
        }
    }
}

/// Compute lowercase FIPS 180-4 SHA-256 hex digest (reusing `forma_ax::sha256_hex` under `mcp`).
#[cfg(feature = "mcp")]
#[must_use]
pub fn sha256_hex(data: &[u8]) -> String {
    forma_ax::sha256_hex(data)
}

/// Verify an in-memory JSONL audit journal matching `forma_ax::journal::JournalLine`.
///
/// Checks JSON syntax, required fields, SHA-256 content digest, `prev_hash` continuity across
/// lines, and monotonic `seq` increments. Without the `mcp` feature (which supplies
/// `forma_ax::sha256_hex`), this function fails closed and returns `intact: false`.
#[must_use]
pub fn verify_journal_jsonl(jsonl: &str) -> JournalVerifySummary {
    #[cfg(not(feature = "mcp"))]
    {
        let _ = jsonl;
        JournalVerifySummary {
            checked_records: 0,
            intact: false,
            broken_at_line: Some(1),
            reason: Some(String::from("sha256 verification requires mcp feature")),
            head_hash_hex: GENESIS_HASH.to_owned(),
        }
    }

    #[cfg(feature = "mcp")]
    verify_journal_jsonl_with_sha256(jsonl)
}

#[cfg(feature = "mcp")]
fn verify_journal_jsonl_with_sha256(jsonl: &str) -> JournalVerifySummary {
    let mut checked: u64 = 0;
    let mut prev_hash: Option<String> = None;
    let mut expect_seq: Option<u64> = None;
    let mut head_hash = GENESIS_HASH.to_owned();

    for (idx, raw) in jsonl.lines().enumerate() {
        let line_no = (idx as u64).saturating_add(1);
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            return JournalVerifySummary {
                checked_records: checked,
                intact: false,
                broken_at_line: Some(line_no),
                reason: Some(String::from("malformed json")),
                head_hash_hex: head_hash,
            };
        };
        let Some(claimed) = value.get("hash").and_then(Value::as_str) else {
            return JournalVerifySummary {
                checked_records: checked,
                intact: false,
                broken_at_line: Some(line_no),
                reason: Some(String::from("missing hash field")),
                head_hash_hex: head_hash,
            };
        };
        let Some((line_prev, seq, canonical)) = extract_canonical(&value) else {
            return JournalVerifySummary {
                checked_records: checked,
                intact: false,
                broken_at_line: Some(line_no),
                reason: Some(String::from("missing required journal fields")),
                head_hash_hex: head_hash,
            };
        };
        let actual = sha256_hex(canonical.as_bytes());
        if actual != claimed {
            return JournalVerifySummary {
                checked_records: checked,
                intact: false,
                broken_at_line: Some(line_no),
                reason: Some(String::from("sha256 hash mismatch")),
                head_hash_hex: head_hash,
            };
        }

        if let Some(expected_prev) = &prev_hash
            && line_prev != *expected_prev
        {
            return JournalVerifySummary {
                checked_records: checked,
                intact: false,
                broken_at_line: Some(line_no),
                reason: Some(String::from("prev_hash chain break")),
                head_hash_hex: head_hash,
            };
        }
        if let Some(expected_seq) = expect_seq
            && seq != expected_seq
        {
            return JournalVerifySummary {
                checked_records: checked,
                intact: false,
                broken_at_line: Some(line_no),
                reason: Some(format!("seq gap (expected {expected_seq}, got {seq})")),
                head_hash_hex: head_hash,
            };
        }
        prev_hash = Some(claimed.to_owned());
        head_hash = claimed.to_owned();
        expect_seq = Some(seq.saturating_add(1));
        checked = checked.saturating_add(1);
    }

    JournalVerifySummary {
        checked_records: checked,
        intact: true,
        broken_at_line: None,
        reason: None,
        head_hash_hex: head_hash,
    }
}

#[cfg(feature = "mcp")]
fn extract_canonical(value: &Value) -> Option<(String, u64, String)> {
    let record = value.get("record")?;
    let actor = value.get("actor")?.as_str()?;
    let session = value.get("session")?.as_str()?;
    let prev_hash = value.get("prev_hash")?.as_str()?;
    let seq = record.get("seq")?.as_u64()?;
    let tick_ns = record.get("tick_ns")?.as_u64()?;
    let tool = record.get("tool")?.as_str()?;
    let risk = record.get("risk")?.as_str()?;
    let verdict = record.get("verdict")?.as_str()?;
    let checkpoint = record.get("checkpoint").and_then(Value::as_u64);
    let params_digest = record.get("params_digest")?.as_u64()?;
    // Field order matches `forma_ax::journal::JournalLine::canonical_json`.
    let canonical = json!({
        "actor": actor,
        "session": session,
        "prev_hash": prev_hash,
        "record": {
            "seq": seq,
            "tick_ns": tick_ns,
            "tool": tool,
            "risk": risk,
            "verdict": verdict,
            "checkpoint": checkpoint,
            "params_digest": params_digest,
        },
    })
    .to_string();
    Some((prev_hash.to_owned(), seq, canonical))
}

#[cfg(all(test, feature = "mcp"))]
mod tests {
    use super::*;

    fn seal_line(seq: u64, prev_hash: &str, tool: &str) -> (String, String) {
        let mut obj = json!({
            "actor": "local",
            "session": "self",
            "prev_hash": prev_hash,
            "record": {
                "seq": seq,
                "tick_ns": seq * 1_000_000,
                "tool": tool,
                "risk": "readonly",
                "verdict": "allowed",
                "checkpoint": Value::Null,
                "params_digest": 42u64,
            }
        });
        let hash = sha256_hex(obj.to_string().as_bytes());
        obj["hash"] = json!(hash);
        (obj.to_string(), hash)
    }

    #[test]
    fn verify_journal_detects_intact_and_tampered_sha256_chain() {
        let (l1, h1) = seal_line(0, GENESIS_HASH, "forma/inspect_tree");
        let (l2, h2) = seal_line(1, &h1, "forma/audit_ergonomics");
        let good = format!("{l1}\n{l2}\n");
        let ok = verify_journal_jsonl(&good);
        assert!(ok.intact);
        assert_eq!(ok.checked_records, 2);
        assert_eq!(ok.broken_at_line, None);
        assert_eq!(ok.head_hash_hex, h2);

        let tampered = format!(
            "{l1}\n{}\n",
            l2.replace("audit_ergonomics", "tampered_tool")
        );
        let bad = verify_journal_jsonl(&tampered);
        assert!(!bad.intact);
        assert_eq!(bad.broken_at_line, Some(2));
        assert_eq!(bad.checked_records, 1);
    }

    #[test]
    fn verify_journal_detects_broken_prev_hash_link() {
        let (l1, _h1) = seal_line(0, GENESIS_HASH, "forma/inspect_tree");
        let (l2, _h2) = seal_line(1, GENESIS_HASH, "forma/query_telemetry");
        let broken = format!("{l1}\n{l2}\n");
        let report = verify_journal_jsonl(&broken);
        assert!(!report.intact);
        assert_eq!(report.broken_at_line, Some(2));
        assert_eq!(report.reason.as_deref(), Some("prev_hash chain break"));
    }
}

#[cfg(all(test, not(feature = "mcp")))]
mod tests_no_mcp {
    use super::*;

    #[test]
    fn verify_journal_fails_closed_without_mcp_feature() {
        let report = verify_journal_jsonl("");
        assert!(!report.intact);
        assert_eq!(report.broken_at_line, Some(1));
        assert_eq!(
            report.reason.as_deref(),
            Some("sha256 verification requires mcp feature")
        );
    }
}
