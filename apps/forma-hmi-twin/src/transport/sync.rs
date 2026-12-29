//! Bounded offline delta synchronization queue (`HT-FD4`, `HT-NFD3`).

use std::collections::VecDeque;

use crate::domain::TwinDeltaFrame;

/// Default maximum number of buffered delta frames retained while offline.
pub const DEFAULT_SYNC_QUEUE_CAPACITY: usize = 64;

/// Disconnect grace window (ms) after which the device shows `Local Autonomous`.
pub const OFFLINE_THRESHOLD_MS: u64 = 3_000;

/// Bounded FIFO delta queue preserving the latest operational telemetry offline.
#[derive(Clone, Debug)]
pub struct TwinSyncQueue {
    capacity: usize,
    pending: VecDeque<TwinDeltaFrame>,
    dropped_count: u64,
    last_contact_ms: u64,
    connected: bool,
}

impl TwinSyncQueue {
    /// Creates a new bounded delta sync queue.
    #[must_use]
    pub fn new(capacity: usize, initial_ms: u64) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            pending: VecDeque::with_capacity(cap),
            dropped_count: 0,
            last_contact_ms: initial_ms,
            connected: true,
        }
    }

    /// Enqueues an outbound delta frame, dropping the oldest frame when saturated.
    pub fn enqueue(&mut self, frame: TwinDeltaFrame) {
        if self.pending.len() >= self.capacity {
            let _ = self.pending.pop_front();
            self.dropped_count = self.dropped_count.saturating_add(1);
        }
        self.pending.push_back(frame);
    }

    /// Records a successful heartbeat/ack from the companion console.
    pub fn record_contact(&mut self, now_ms: u64) {
        self.last_contact_ms = now_ms;
        self.connected = true;
    }

    /// Marks the companion link as disconnected.
    pub fn mark_disconnected(&mut self) {
        self.connected = false;
    }

    /// Returns `true` when the edge device must display the `Local Autonomous` badge.
    #[must_use]
    pub const fn is_local_autonomous(&self, now_ms: u64) -> bool {
        !self.connected || now_ms.saturating_sub(self.last_contact_ms) > OFFLINE_THRESHOLD_MS
    }

    /// Drains up to `max_frames` queued deltas in FIFO order once reconnected.
    #[must_use]
    pub fn drain_batch(&mut self, max_frames: usize) -> Vec<TwinDeltaFrame> {
        let count = max_frames.min(self.pending.len());
        self.pending.drain(..count).collect()
    }

    /// Number of queued delta frames awaiting sync.
    #[must_use]
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// Total frames evicted due to offline queue saturation.
    #[must_use]
    pub const fn dropped_count(&self) -> u64 {
        self.dropped_count
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use crate::domain::TwinState;

    use super::*;

    #[test]
    fn offline_queue_caps_size_and_triggers_local_autonomous_after_3s() {
        let mut twin = TwinState::seeded("edge-01", "Zone-A");
        let mut queue = TwinSyncQueue::new(2, 1_000);
        assert!(!queue.is_local_autonomous(3_500));
        assert!(queue.is_local_autonomous(4_001));

        for seq in 1..=3_u64 {
            let sample = crate::domain::TelemetrySample {
                ts_ms: 1_000 + seq * 1_000,
                temp_c: 70.0 + seq as f32,
                motor_rpm: 1480.0,
                current_a: 6.2,
                load_pct: 65.0,
            };
            queue.enqueue(twin.ingest_sample(sample).unwrap());
        }
        assert_eq!(queue.pending_len(), 2);
        assert_eq!(queue.dropped_count(), 1);
        let batch = queue.drain_batch(4);
        assert_eq!(batch.len(), 2);
        assert_eq!(batch[0].seq, 2);
        assert_eq!(batch[1].seq, 3);

        queue.mark_disconnected();
        assert!(queue.is_local_autonomous(1_500));
        queue.record_contact(5_000);
        assert!(!queue.is_local_autonomous(5_500));
    }
}
