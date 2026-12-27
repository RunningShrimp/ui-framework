//! State container for the {{SLICE}} KPI & telemetry dashboard recipe.

/// Tracks alarm acknowledgment and mute flags for the active telemetry banner.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DashboardKpiState {
    /// Whether the active alarm banner has been acknowledged.
    pub alarm_acknowledged: bool,
    /// Whether audible notifications are muted for the active alarm.
    pub alarm_muted: bool,
}

impl DashboardKpiState {
    /// Create a fresh unacknowledged dashboard alarm state.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Toggle the acknowledged flag.
    pub fn toggle_ack(&mut self) {
        self.alarm_acknowledged = !self.alarm_acknowledged;
    }

    /// Toggle the muted flag.
    pub fn toggle_mute(&mut self) {
        self.alarm_muted = !self.alarm_muted;
    }
}
