//! Industrial telemetry sample model and bounded sliding-window buffer (`HT-FD1`).

use std::collections::VecDeque;

/// Single sensor snapshot from the Zone-A thermal & Motor-1 servo edge node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TelemetrySample {
    /// Monotonic sample timestamp (ms).
    pub ts_ms: u64,
    /// Thermal zone temperature in Celsius.
    pub temp_c: f32,
    /// Servo motor speed in RPM.
    pub motor_rpm: f32,
    /// Phase current in Amperes.
    pub current_a: f32,
    /// Normalized load percentage (`0.0..=100.0`).
    pub load_pct: f32,
}

impl TelemetrySample {
    /// Returns `true` when all floating-point readings are finite.
    #[must_use]
    pub const fn is_finite(&self) -> bool {
        self.temp_c.is_finite()
            && self.motor_rpm.is_finite()
            && self.current_a.is_finite()
            && self.load_pct.is_finite()
    }
}

/// Bounded sliding-window buffer retaining the latest `capacity` valid samples.
#[derive(Clone, Debug)]
pub struct TelemetryWindow {
    capacity: usize,
    samples: VecDeque<TelemetrySample>,
}

impl TelemetryWindow {
    /// Creates a new bounded window (minimum capacity clamped to 1).
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            samples: VecDeque::with_capacity(cap),
        }
    }

    /// Maximum number of retained samples.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Number of currently stored samples.
    #[must_use]
    pub fn len(&self) -> usize {
        self.samples.len()
    }

    /// Returns `true` if no samples are buffered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// Appends a sample if all fields are finite, evicting the oldest entry at capacity.
    pub fn push(&mut self, sample: TelemetrySample) -> bool {
        if !sample.is_finite() {
            return false;
        }
        if self.samples.len() >= self.capacity {
            let _ = self.samples.pop_front();
        }
        self.samples.push_back(sample);
        true
    }

    /// Returns the most recent sample, if any.
    #[must_use]
    pub fn latest(&self) -> Option<TelemetrySample> {
        self.samples.back().copied()
    }

    /// Returns an owned snapshot of all buffered samples in chronological order.
    #[must_use]
    pub fn samples(&self) -> Vec<TelemetrySample> {
        self.samples.iter().copied().collect()
    }

    /// Returns the temperature series for sparklines and trend charts.
    #[must_use]
    pub fn temp_series(&self) -> Vec<f32> {
        self.samples.iter().map(|s| s.temp_c).collect()
    }

    /// Returns normalized motor load peaks (`0.0..=1.0`) for waveform views.
    #[must_use]
    pub fn normalized_load_peaks(&self) -> Vec<f32> {
        self.samples
            .iter()
            .map(|s| (s.load_pct / 100.0).clamp(0.0, 1.0))
            .collect()
    }

    /// Computes peak temperature across the retained window.
    #[must_use]
    pub fn peak_temp_c(&self) -> Option<f32> {
        self.samples.iter().map(|s| s.temp_c).reduce(f32::max)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn sample(ts_ms: u64, temp_c: f32) -> TelemetrySample {
        TelemetrySample {
            ts_ms,
            temp_c,
            motor_rpm: 1480.0,
            current_a: 6.4,
            load_pct: 68.0,
        }
    }

    #[test]
    fn sliding_window_evicts_oldest_and_rejects_non_finite() {
        let mut win = TelemetryWindow::new(3);
        assert!(win.push(sample(1, 70.0)));
        assert!(win.push(sample(2, 72.0)));
        assert!(win.push(sample(3, 74.0)));
        assert!(!win.push(sample(4, f32::NAN)));
        assert!(!win.push(sample(5, f32::INFINITY)));
        assert!(win.push(sample(6, 76.0)));

        assert_eq!(win.len(), 3);
        let temps = win.temp_series();
        assert_eq!(temps, vec![72.0, 74.0, 76.0]);
        assert_eq!(win.peak_temp_c(), Some(76.0));
        assert_eq!(win.latest().unwrap().ts_ms, 6);
    }
}
