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

/// Stateful SSE line decoder and 30 Hz frame coalescer.
#[derive(Clone, Debug, Default)]
pub struct SseCoalescer {
    line_buf: String,
    current_event: String,
    current_data: Vec<String>,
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
                let line = std::mem::take(&mut self.line_buf);
                if let Some(ev) = self.process_line(&line, now_ns)
                    && let Some(out) = self.push_event(ev)
                {
                    emitted.push(out);
                }
            } else if self.line_buf.len() < MAX_PROTOCOL_LINE_BYTES {
                self.line_buf.push(ch);
            }
        }
        emitted
    }

    fn process_line(&mut self, line: &str, now_ns: u64) -> Option<SseEvent> {
        if line.is_empty() {
            if self.current_data.is_empty() {
                self.current_event.clear();
                return None;
            }
            let event = if self.current_event.is_empty() {
                String::from("message")
            } else {
                std::mem::take(&mut self.current_event)
            };
            let data = std::mem::take(&mut self.current_data).join("\n");
            return Some(SseEvent {
                event,
                data,
                timestamp_ns: now_ns,
            });
        }
        if line.starts_with(':') {
            return None;
        }
        if let Some(rest) = line.strip_prefix("event:") {
            self.current_event = rest.trim().to_owned();
        } else if let Some(rest) = line.strip_prefix("data:") {
            self.current_data.push(rest.trim_start().to_owned());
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
}
