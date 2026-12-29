//! Bounded protocol log ring and tool-call telemetry rows (`FI-FD3`, `FI-NFD1`, `FI-NFD3`).

use std::collections::VecDeque;

use serde_json::Value;

use crate::domain::session::MAX_PROTOCOL_LINE_BYTES;

/// Hard upper bound on retained log entries (prevents unbounded RSS growth).
pub const MAX_LOG_RING_CAPACITY: usize = 10_000;
/// Maximum combined UTF-8 byte length stored per log entry (`FI-NFD1` §3.4: 512 B total).
pub const MAX_LOG_ENTRY_BYTES: usize = 512;
/// Maximum UTF-8 byte length stored for `timestamp`.
pub const MAX_LOG_TIMESTAMP_BYTES: usize = 64;
/// Maximum UTF-8 byte length stored for `source`.
pub const MAX_LOG_SOURCE_BYTES: usize = 128;
/// Maximum UTF-8 byte length stored for `message` (`512 - 64 - 128 = 320 B`).
pub const MAX_LOG_MESSAGE_BYTES: usize =
    MAX_LOG_ENTRY_BYTES - MAX_LOG_TIMESTAMP_BYTES - MAX_LOG_SOURCE_BYTES;

/// Pure-domain protocol log severity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProtocolLogLevel {
    /// Fine-grained transport trace.
    Trace,
    /// Informational event.
    #[default]
    Info,
    /// Recoverable warning.
    Warn,
    /// Transport, schema, or governance error.
    Error,
}

impl ProtocolLogLevel {
    /// Parse a level string case-insensitively.
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "trace" | "debug" => Self::Trace,
            "warn" | "warning" => Self::Warn,
            "error" | "err" | "fatal" => Self::Error,
            _ => Self::Info,
        }
    }

    /// Canonical uppercase label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Trace => "TRACE",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

/// Single bounded protocol log entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtocolLogRecord {
    /// Monotonic sequence number.
    pub seq: u64,
    /// Display timestamp string.
    pub timestamp: String,
    /// Severity level.
    pub level: ProtocolLogLevel,
    /// Originating subsystem or MCP tool.
    pub source: String,
    /// Message text clamped to [`MAX_LOG_ENTRY_BYTES`] on a UTF-8 char boundary.
    pub message: String,
    /// Whether `message` was truncated by the 512 B clamp.
    pub truncated: bool,
}

/// MCP JSON-RPC tool invocation summary displayed in the `DataTable` (`FI-FD3`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCallRow {
    /// Monotonic sequence number.
    pub seq: u64,
    /// MCP tool identifier.
    pub tool_name: String,
    /// Governance risk tier label.
    pub risk_tier: String,
    /// Invocation duration in microseconds.
    pub duration_us: u64,
    /// Whether the tool call succeeded.
    pub ok: bool,
    /// Optional protocol or domain error code.
    pub error_code: Option<String>,
    /// Digest of arguments (raw sensitive arguments never logged).
    pub payload_digest: String,
}

/// Filter criteria for [`ToolCallRow`] tables.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolCallFilter {
    /// Case-insensitive substring filter on tool name.
    pub tool_query: String,
    /// Optional exact risk tier match.
    pub risk_tier: Option<String>,
    /// When `true`, retain only failed invocations.
    pub errors_only: bool,
    /// Optional minimum duration threshold in microseconds.
    pub min_duration_us: Option<u64>,
}

/// Filter tool call rows returning an owned vector (`FI-FD3`).
#[must_use]
pub fn filter_tool_calls(rows: &[ToolCallRow], filter: &ToolCallFilter) -> Vec<ToolCallRow> {
    let q = filter.tool_query.trim().to_ascii_lowercase();
    rows.iter()
        .filter(|row| q.is_empty() || row.tool_name.to_ascii_lowercase().contains(&q))
        .filter(|row| {
            filter
                .risk_tier
                .as_deref()
                .is_none_or(|risk| row.risk_tier.eq_ignore_ascii_case(risk))
        })
        .filter(|row| !filter.errors_only || !row.ok)
        .filter(|row| {
            filter
                .min_duration_us
                .is_none_or(|min_us| row.duration_us >= min_us)
        })
        .cloned()
        .collect()
}

/// Clamp `text` to at most `max_bytes` UTF-8 bytes without splitting a character.
fn clamp_utf8_bytes(text: &str, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text.to_owned(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_owned(), true)
}

/// Fixed-capacity ring buffer capped at [`MAX_LOG_RING_CAPACITY`] entries (`10_000`).
#[derive(Clone, Debug)]
pub struct BoundedLogRing {
    capacity: usize,
    entries: VecDeque<ProtocolLogRecord>,
    dropped_total: u64,
    malformed_lines: u64,
}

impl Default for BoundedLogRing {
    fn default() -> Self {
        Self::new(MAX_LOG_RING_CAPACITY)
    }
}

impl BoundedLogRing {
    /// Create a ring buffer whose capacity is clamped to `1..=MAX_LOG_RING_CAPACITY`.
    #[must_use]
    pub fn new(requested_capacity: usize) -> Self {
        let capacity = requested_capacity.clamp(1, MAX_LOG_RING_CAPACITY);
        Self {
            capacity,
            entries: VecDeque::with_capacity(capacity.min(256)),
            dropped_total: 0,
            malformed_lines: 0,
        }
    }

    /// Push a log record, clamping `timestamp`/`source`/`message` within 512 B total
    /// on UTF-8 char boundaries and evicting oldest entries at capacity.
    pub fn push(&mut self, mut record: ProtocolLogRecord) {
        let (ts, ts_cut) = clamp_utf8_bytes(&record.timestamp, MAX_LOG_TIMESTAMP_BYTES);
        let (src, src_cut) = clamp_utf8_bytes(&record.source, MAX_LOG_SOURCE_BYTES);
        let remaining = MAX_LOG_ENTRY_BYTES.saturating_sub(ts.len() + src.len());
        let (msg, msg_cut) = clamp_utf8_bytes(&record.message, remaining);
        record.timestamp = ts;
        record.source = src;
        record.message = msg;
        record.truncated |= ts_cut || src_cut || msg_cut;
        if self.entries.len() == self.capacity {
            let _ = self.entries.pop_front();
            self.dropped_total = self.dropped_total.saturating_add(1);
        }
        self.entries.push_back(record);
    }

    /// Parse and append a single JSONL protocol line, isolating malformed lines safely.
    ///
    /// # Errors
    /// Returns an error string describing why the single line was rejected; existing entries
    /// remain untouched.
    pub fn push_jsonl_line(&mut self, seq: u64, line: &str) -> Result<(), String> {
        if line.len() > MAX_PROTOCOL_LINE_BYTES {
            self.malformed_lines = self.malformed_lines.saturating_add(1);
            return Err(format!(
                "jsonl line exceeds {MAX_PROTOCOL_LINE_BYTES} byte limit"
            ));
        }
        let value: Value = serde_json::from_str(line).map_err(|err| {
            self.malformed_lines = self.malformed_lines.saturating_add(1);
            format!("malformed jsonl line: {err}")
        })?;
        let Some(obj) = value.as_object() else {
            self.malformed_lines = self.malformed_lines.saturating_add(1);
            return Err(String::from("jsonl line must be a JSON object"));
        };
        let timestamp = obj
            .get("ts")
            .or_else(|| obj.get("timestamp"))
            .and_then(Value::as_str)
            .unwrap_or("00:00:00")
            .to_owned();
        let level = obj
            .get("level")
            .and_then(Value::as_str)
            .map_or(ProtocolLogLevel::Info, ProtocolLogLevel::parse);
        let source = obj
            .get("source")
            .or_else(|| obj.get("tool"))
            .and_then(Value::as_str)
            .unwrap_or("mcp")
            .to_owned();
        let message = obj
            .get("message")
            .or_else(|| obj.get("msg"))
            .and_then(Value::as_str)
            .map_or_else(|| line.to_owned(), str::to_owned);
        self.push(ProtocolLogRecord {
            seq,
            timestamp,
            level,
            source,
            message,
            truncated: false,
        });
        Ok(())
    }

    /// Return entries matching minimum level and case-insensitive substring query.
    #[must_use]
    pub fn filtered(&self, min_level: ProtocolLogLevel, query: &str) -> Vec<ProtocolLogRecord> {
        let q = query.trim().to_ascii_lowercase();
        self.entries
            .iter()
            .filter(|e| e.level >= min_level)
            .filter(|e| {
                q.is_empty()
                    || e.message.to_ascii_lowercase().contains(&q)
                    || e.source.to_ascii_lowercase().contains(&q)
            })
            .cloned()
            .collect()
    }

    /// Return the most recent `count` entries in chronological order.
    #[must_use]
    pub fn tail(&self, count: usize) -> Vec<ProtocolLogRecord> {
        let skip = self.entries.len().saturating_sub(count);
        self.entries.iter().skip(skip).cloned().collect()
    }

    /// Number of currently retained entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the ring holds zero entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Effective ring capacity (`<= 10_000`).
    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Total number of oldest entries evicted due to capacity.
    #[must_use]
    pub const fn dropped_total(&self) -> u64 {
        self.dropped_total
    }

    /// Total number of isolated malformed JSONL lines.
    #[must_use]
    pub const fn malformed_lines(&self) -> u64 {
        self.malformed_lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_log_ring_caps_at_ten_thousand_and_clamps_entry_bytes() {
        let mut ring = BoundedLogRing::new(50_000);
        assert_eq!(ring.capacity(), MAX_LOG_RING_CAPACITY);
        let oversized = "é".repeat(400); // 800 UTF-8 bytes
        for i in 0..10_250_u64 {
            ring.push(ProtocolLogRecord {
                seq: i,
                timestamp: "00:00:01".into(),
                level: ProtocolLogLevel::Info,
                source: "mcp".into(),
                message: oversized.clone(),
                truncated: false,
            });
        }
        assert_eq!(ring.len(), 10_000);
        assert_eq!(ring.dropped_total(), 250);
        let tail = ring.tail(1);
        assert_eq!(tail[0].seq, 10_249);
        assert!(tail[0].truncated);
        assert!(
            tail[0].timestamp.len() + tail[0].source.len() + tail[0].message.len()
                <= MAX_LOG_ENTRY_BYTES
        );
    }

    #[test]
    fn oversized_timestamp_and_source_are_clamped_on_utf8_boundaries() {
        let mut ring = BoundedLogRing::default();
        ring.push(ProtocolLogRecord {
            seq: 1,
            timestamp: "🕒".repeat(40), // 160 UTF-8 bytes
            source: "中".repeat(80),    // 240 UTF-8 bytes
            message: "😀".repeat(200),  // 800 UTF-8 bytes
            level: ProtocolLogLevel::Warn,
            truncated: false,
        });
        let entry = &ring.tail(1)[0];
        assert!(entry.truncated);
        assert!(entry.timestamp.len() <= MAX_LOG_TIMESTAMP_BYTES);
        assert!(entry.source.len() <= MAX_LOG_SOURCE_BYTES);
        let total = entry.timestamp.len() + entry.source.len() + entry.message.len();
        assert!(
            total <= MAX_LOG_ENTRY_BYTES,
            "total entry bytes {total} > 512"
        );
    }

    #[test]
    fn malformed_jsonl_line_is_isolated_without_corrupting_ring() {
        let mut ring = BoundedLogRing::default();
        assert!(
            ring.push_jsonl_line(1, r#"{"level":"warn","source":"sse","message":"ok"}"#)
                .is_ok()
        );
        assert!(ring.push_jsonl_line(2, "{not valid json").is_err());
        assert_eq!(ring.len(), 1);
        assert_eq!(ring.malformed_lines(), 1);
    }
}
