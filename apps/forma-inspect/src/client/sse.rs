//! Streaming SSE parser and `<= 30 Hz` coalescer (`FI-FD3`, `FI-NFD1`).

use crate::domain::MAX_PROTOCOL_LINE_BYTES;

/// Minimum interval between emitted SSE frames (30 Hz ceiling, matching `forma_ax`).
#[cfg(feature = "mcp")]
pub const SSE_MIN_INTERVAL_NS: u64 = forma_ax::SSE_MIN_INTERVAL_NS;
/// Minimum interval between emitted SSE frames (30 Hz ceiling).
#[cfg(not(feature = "mcp"))]
pub const SSE_MIN_INTERVAL_NS: u64 = 33_333_333;

/// Parsed Server-Sent Event frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SseEvent {
    /// SSE `event:` type (defaults to `"message"`).
    pub event: String,
    /// SSE `data:` payload.
    pub data: String,
    /// Local monotonic receipt timestamp (ns).
    pub timestamp_ns: u64,
}

/// Maximum cumulative byte size buffered for a single SSE frame.
pub const MAX_SSE_FRAME_BYTES: usize = MAX_PROTOCOL_LINE_BYTES;
/// Maximum number of `data:` lines accepted in a single SSE frame.
pub const MAX_SSE_DATA_LINES: usize = 256;

/// Stateful SSE line decoder and 30 Hz frame coalescer.
#[derive(Clone, Debug, Default)]
pub struct SseCoalescer {
    line_buf: String,
    current_event: String,
    current_data: Vec<String>,
    current_data_bytes: usize,
    oversized_frame: bool,
    discarding_line: bool,
    dropped_oversized_frames: u64,
    pending: Option<SseEvent>,
    last_emit_ns: Option<u64>,
    emitted_count: u64,
    coalesced_count: u64,
}

impl SseCoalescer {
    /// Create a fresh SSE coalescer.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            line_buf: String::new(),
            current_event: String::new(),
            current_data: Vec::new(),
            current_data_bytes: 0,
            oversized_frame: false,
            discarding_line: false,
            dropped_oversized_frames: 0,
            pending: None,
            last_emit_ns: None,
            emitted_count: 0,
            coalesced_count: 0,
        }
    }

    /// Feed a raw UTF-8 SSE text chunk and return events admitted under the 30 Hz cap.
    pub fn feed_chunk(&mut self, chunk: &str, now_ns: u64) -> Vec<SseEvent> {
        let mut emitted = Vec::new();
        for ch in chunk.chars() {
            if ch == '\r' {
                continue;
            }
            if ch == '\n' {
                if self.discarding_line {
                    self.discarding_line = false;
                    continue;
                }
                let line = std::mem::take(&mut self.line_buf);
                if let Some(ev) = self.process_line(&line, now_ns)
                    && let Some(out) = self.push_event(ev)
                {
                    emitted.push(out);
                }
            } else if self.oversized_frame {
                // Track non-empty trailing lines in an oversized frame so their `\n`
                // does not close the frame prematurely before the blank-line terminator.
                self.discarding_line = true;
            } else {
                // Check final UTF-8 byte length BEFORE pushing so oversized lines drop the frame.
                if self.line_buf.len().saturating_add(ch.len_utf8()) > MAX_SSE_FRAME_BYTES {
                    self.oversized_frame = true;
                    self.discarding_line = true;
                    self.line_buf.clear();
                    self.current_data.clear();
                    self.current_data_bytes = 0;
                    self.current_event.clear();
                } else {
                    self.line_buf.push(ch);
                }
            }
        }
        emitted
    }

    fn process_line(&mut self, line: &str, now_ns: u64) -> Option<SseEvent> {
        if line.is_empty() {
            if self.oversized_frame {
                self.oversized_frame = false;
                self.discarding_line = false;
                self.current_event.clear();
                self.current_data.clear();
                self.current_data_bytes = 0;
                self.dropped_oversized_frames = self.dropped_oversized_frames.saturating_add(1);
                return None;
            }
            if self.current_data.is_empty() {
                self.current_event.clear();
                self.current_data_bytes = 0;
                return None;
            }
            let event = if self.current_event.is_empty() {
                String::from("message")
            } else {
                std::mem::take(&mut self.current_event)
            };
            let data = std::mem::take(&mut self.current_data).join("\n");
            self.current_data_bytes = 0;
            return Some(SseEvent {
                event,
                data,
                timestamp_ns: now_ns,
            });
        }
        if self.oversized_frame || line.starts_with(':') {
            return None;
        }
        if let Some(rest) = line.strip_prefix("event:") {
            self.current_event = rest.trim().to_owned();
        } else if let Some(rest) = line.strip_prefix("data:") {
            let trimmed = rest.trim_start();
            let next_bytes = self
                .current_data_bytes
                .saturating_add(trimmed.len())
                .saturating_add(usize::from(!self.current_data.is_empty()));
            if self.current_data.len() >= MAX_SSE_DATA_LINES || next_bytes > MAX_SSE_FRAME_BYTES {
                self.oversized_frame = true;
                self.current_data.clear();
                self.current_data_bytes = 0;
                self.current_event.clear();
            } else {
                self.current_data_bytes = next_bytes;
                self.current_data.push(trimmed.to_owned());
            }
        }
        None
    }

    /// Submit a decoded event; coalesces rapid intermediate frames inside [`SSE_MIN_INTERVAL_NS`].
    pub fn push_event(&mut self, event: SseEvent) -> Option<SseEvent> {
        let now_ns = event.timestamp_ns;
        let can_emit = self
            .last_emit_ns
            .is_none_or(|last| now_ns.saturating_sub(last) >= SSE_MIN_INTERVAL_NS);
        if can_emit {
            self.pending = None;
            self.last_emit_ns = Some(now_ns);
            self.emitted_count = self.emitted_count.saturating_add(1);
            Some(event)
        } else {
            if self.pending.is_some() {
                self.coalesced_count = self.coalesced_count.saturating_add(1);
            }
            self.pending = Some(event);
            None
        }
    }

    /// Emit any buffered event once the 30 Hz cooldown window has elapsed.
    pub fn flush_due(&mut self, now_ns: u64) -> Option<SseEvent> {
        let ready = self
            .last_emit_ns
            .is_none_or(|last| now_ns.saturating_sub(last) >= SSE_MIN_INTERVAL_NS);
        if !ready {
            return None;
        }
        let mut ev = self.pending.take()?;
        ev.timestamp_ns = now_ns;
        self.last_emit_ns = Some(now_ns);
        self.emitted_count = self.emitted_count.saturating_add(1);
        Some(ev)
    }

    /// Total frames emitted downstream.
    #[must_use]
    pub const fn emitted_count(&self) -> u64 {
        self.emitted_count
    }

    /// Total intermediate frames folded away by 30 Hz coalescing.
    #[must_use]
    pub const fn coalesced_count(&self) -> u64 {
        self.coalesced_count
    }

    /// Total frames dropped due to exceeding byte or line-count limits.
    #[must_use]
    pub const fn dropped_oversized_frames(&self) -> u64 {
        self.dropped_oversized_frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_coalescer_caps_delivery_at_thirty_hz() {
        let mut coalescer = SseCoalescer::new();
        let first = coalescer.feed_chunk("event: semantics_diff\ndata: one\n\n", 0);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].data, "one");

        // Rapid burst within 33.3 ms must coalesce rather than emit.
        let mid1 = coalescer.feed_chunk("event: semantics_diff\ndata: two\n\n", 10_000_000);
        let mid2 = coalescer.feed_chunk("event: semantics_diff\ndata: three\n\n", 20_000_000);
        assert!(mid1.is_empty());
        assert!(mid2.is_empty());
        assert_eq!(coalescer.coalesced_count(), 1);

        // Once cooldown passes, latest payload flushes.
        let flushed = coalescer.flush_due(40_000_000);
        assert_eq!(flushed.as_ref().map(|e| e.data.as_str()), Some("three"));
        assert_eq!(coalescer.emitted_count(), 2);
    }

    #[test]
    fn sse_drops_oversized_line_and_excess_data_lines_cleanly() {
        let mut coalescer = SseCoalescer::new();
        let huge = format!("data: {}\n\n", "a".repeat(MAX_SSE_FRAME_BYTES + 8));
        assert!(coalescer.feed_chunk(&huge, 0).is_empty());
        assert_eq!(coalescer.dropped_oversized_frames(), 1);

        let mut many_lines = String::new();
        for _ in 0..=MAX_SSE_DATA_LINES {
            many_lines.push_str("data: x\n");
        }
        many_lines.push('\n');
        assert!(coalescer.feed_chunk(&many_lines, 50_000_000).is_empty());
        assert_eq!(coalescer.dropped_oversized_frames(), 2);

        // Subsequent valid frame must still decode normally.
        let valid = coalescer.feed_chunk("data: ok\n\n", 100_000_000);
        assert_eq!(valid.len(), 1);
        assert_eq!(valid[0].data, "ok");
    }

    #[test]
    fn sse_drops_multiline_intraline_overflow_without_orphan_event() {
        let mut coalescer = SseCoalescer::new();
        let overflow = format!(
            "event: x\ndata: {}\ndata: trailing\n\n",
            "a".repeat(MAX_SSE_FRAME_BYTES + 16)
        );
        assert!(coalescer.feed_chunk(&overflow, 0).is_empty());
        assert!(coalescer.flush_due(100_000_000).is_none());
        assert_eq!(coalescer.dropped_oversized_frames(), 1);

        let after = coalescer.feed_chunk("event: ok\ndata: after\n\n", 200_000_000);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].event, "ok");
        assert_eq!(after[0].data, "after");
    }

    #[test]
    fn sse_drops_multiline_overflow_with_multiple_trailing_lines() {
        let mut coalescer = SseCoalescer::new();
        let overflow = format!(
            "event: x\ndata: {}\ndata: trailing\ndata: more\n\n",
            "c".repeat(MAX_SSE_FRAME_BYTES + 16)
        );
        assert!(coalescer.feed_chunk(&overflow, 0).is_empty());
        assert!(coalescer.flush_due(100_000_000).is_none());
        assert_eq!(coalescer.dropped_oversized_frames(), 1);

        let after = coalescer.feed_chunk("event: ok\ndata: clean\n\n", 200_000_000);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].event, "ok");
        assert_eq!(after[0].data, "clean");
    }

    #[test]
    fn sse_drops_single_line_overflow_cleanly() {
        let mut coalescer = SseCoalescer::new();
        let overflow = format!("data: {}\n\n", "b".repeat(MAX_SSE_FRAME_BYTES + 16));
        assert!(coalescer.feed_chunk(&overflow, 0).is_empty());
        assert!(coalescer.flush_due(100_000_000).is_none());
        assert_eq!(coalescer.dropped_oversized_frames(), 1);
    }
}
