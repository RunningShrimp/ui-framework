//! SCADA alarm lifecycle and hardware interlock derivation (`HT-FD2`).

/// Operational safety mode of the edge controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceMode {
    /// Normal closed-loop operation; HITL-approved writes permitted.
    Normal,
    /// Degraded telemetry or warning condition; writes still gated by HITL + bounds.
    Degraded,
    /// Interlock latched due to critical alarm or unreset fault; all writes blocked.
    InterlockLocked,
    /// Hardware emergency stop active; all writes blocked until manual site reset.
    EmergencyStop,
}

impl DeviceMode {
    /// Returns `true` when remote or local parameter writes must be blocked.
    #[must_use]
    pub const fn blocks_writes(self) -> bool {
        matches!(self, Self::InterlockLocked | Self::EmergencyStop)
    }

    /// Stable machine label for telemetry, UI, and audit logs.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Degraded => "DEGRADED",
            Self::InterlockLocked => "INTERLOCK_LOCKED",
            Self::EmergencyStop => "EMERGENCY_STOP",
        }
    }
}

/// Four-tier SCADA alarm severity ordered by urgency.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AlarmSeverity {
    /// Informational notification.
    Info,
    /// Caution / approaching limit.
    Warn,
    /// Critical fault latching interlock until cleared.
    Critical,
    /// Emergency stop forcing immediate lockout.
    EStop,
}

impl AlarmSeverity {
    /// Textual label paired with icon and color for triple encoding (`HT-NFD2`).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Critical => "CRITICAL",
            Self::EStop => "E-STOP",
        }
    }

    /// Non-color ASCII symbol for triple encoding on monochrome/colorblind displays.
    #[must_use]
    pub const fn icon_glyph(self) -> &'static str {
        match self {
            Self::Info => "[i]",
            Self::Warn => "[!]",
            Self::Critical => "[X]",
            Self::EStop => "[E]",
        }
    }
}

/// Single SCADA alarm entry managed through raise -> ack -> silence -> clear.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlarmRecord {
    /// Monotonic alarm identifier.
    pub id: u64,
    /// Severity tier.
    pub severity: AlarmSeverity,
    /// Short industrial fault code (e.g. `"ALM-OVERTEMP"`).
    pub code: String,
    /// Human-readable fault summary.
    pub message: String,
    /// Timestamp when the alarm was raised (ms).
    pub raised_ts_ms: u64,
    /// Whether an operator has acknowledged the alarm.
    pub acknowledged: bool,
    /// Whether audible notification is silenced.
    pub silenced: bool,
}

/// Deterministic alarm register that derives [`DeviceMode`] from active alarms.
#[derive(Clone, Debug, Default)]
pub struct AlarmBook {
    next_id: u64,
    active: Vec<AlarmRecord>,
    degraded: bool,
}

impl AlarmBook {
    /// Creates an empty alarm register.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            next_id: 1,
            active: Vec::new(),
            degraded: false,
        }
    }

    /// Sets an external degraded flag (e.g. communication loss / sensor fallback).
    pub fn set_degraded(&mut self, degraded: bool) {
        self.degraded = degraded;
    }

    /// Raises a new alarm record and returns its assigned identifier.
    pub fn raise(
        &mut self,
        severity: AlarmSeverity,
        code: impl Into<String>,
        message: impl Into<String>,
        ts_ms: u64,
    ) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.active.push(AlarmRecord {
            id,
            severity,
            code: code.into(),
            message: message.into(),
            raised_ts_ms: ts_ms,
            acknowledged: false,
            silenced: false,
        });
        id
    }

    /// Acknowledges an active alarm. Returns `true` if found.
    pub fn acknowledge(&mut self, id: u64) -> bool {
        if let Some(alarm) = self.active.iter_mut().find(|a| a.id == id) {
            alarm.acknowledged = true;
            return true;
        }
        false
    }

    /// Silences an active alarm. Returns `true` if found.
    pub fn silence(&mut self, id: u64) -> bool {
        if let Some(alarm) = self.active.iter_mut().find(|a| a.id == id) {
            alarm.silenced = true;
            return true;
        }
        false
    }

    /// Clears an alarm. `Critical` and `EStop` alarms require prior acknowledgment
    /// so safety interlocks cannot be bypassed accidentally.
    pub fn clear(&mut self, id: u64) -> bool {
        let Some(pos) = self.active.iter().position(|a| a.id == id) else {
            return false;
        };
        let needs_ack = self.active[pos].severity >= AlarmSeverity::Critical;
        if needs_ack && !self.active[pos].acknowledged {
            return false;
        }
        self.active.remove(pos);
        true
    }

    /// Resets `EStop` alarms only after explicit acknowledgment (`site_reset`).
    pub fn reset_estop(&mut self) -> usize {
        let before = self.active.len();
        self.active
            .retain(|a| a.severity != AlarmSeverity::EStop || !a.acknowledged);
        before.saturating_sub(self.active.len())
    }

    /// Evaluates a thermal reading against `temp_limit_c` and raises a `Critical`
    /// alarm if exceeded and no unacknowledged over-temp alarm is already active.
    pub fn evaluate_temperature(
        &mut self,
        temp_c: f32,
        temp_limit_c: f32,
        ts_ms: u64,
    ) -> Option<u64> {
        if !temp_c.is_finite() || !temp_limit_c.is_finite() {
            return Some(self.raise(
                AlarmSeverity::Critical,
                "ALM-SENSOR",
                "Non-finite temperature reading detected",
                ts_ms,
            ));
        }
        if temp_c > temp_limit_c
            && !self
                .active
                .iter()
                .any(|a| a.code == "ALM-OVERTEMP" && a.severity == AlarmSeverity::Critical)
        {
            return Some(self.raise(
                AlarmSeverity::Critical,
                "ALM-OVERTEMP",
                format!("Zone-A temperature {temp_c:.1}C exceeded limit {temp_limit_c:.1}C"),
                ts_ms,
            ));
        }
        None
    }

    /// Returns an owned list of active alarms ordered highest-severity first.
    #[must_use]
    pub fn active(&self) -> Vec<AlarmRecord> {
        let mut copy = self.active.clone();
        copy.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.id.cmp(&b.id)));
        copy
    }

    /// Returns the number of unacknowledged alarms.
    #[must_use]
    pub fn unacknowledged_count(&self) -> usize {
        self.active.iter().filter(|a| !a.acknowledged).count()
    }

    /// Derives the authoritative safety [`DeviceMode`] from active alarms.
    #[must_use]
    pub fn derive_mode(&self) -> DeviceMode {
        if self
            .active
            .iter()
            .any(|a| a.severity == AlarmSeverity::EStop)
        {
            return DeviceMode::EmergencyStop;
        }
        if self
            .active
            .iter()
            .any(|a| a.severity == AlarmSeverity::Critical)
        {
            return DeviceMode::InterlockLocked;
        }
        if self.degraded
            || self
                .active
                .iter()
                .any(|a| a.severity == AlarmSeverity::Warn)
        {
            return DeviceMode::Degraded;
        }
        DeviceMode::Normal
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn critical_and_estop_derive_interlock_and_require_ack_to_clear() {
        let mut book = AlarmBook::new();
        assert_eq!(book.derive_mode(), DeviceMode::Normal);

        let warn_id = book.raise(AlarmSeverity::Warn, "ALM-DRIFT", "Minor drift", 100);
        assert_eq!(book.derive_mode(), DeviceMode::Degraded);
        assert!(book.clear(warn_id));
        assert_eq!(book.derive_mode(), DeviceMode::Normal);

        let crit_id = book.evaluate_temperature(88.5, 85.0, 200).unwrap();
        assert_eq!(book.derive_mode(), DeviceMode::InterlockLocked);
        assert!(book.derive_mode().blocks_writes());
        assert!(
            !book.clear(crit_id),
            "unacknowledged critical must not clear"
        );

        assert!(book.silence(crit_id));
        assert!(book.acknowledge(crit_id));
        assert!(book.clear(crit_id));
        assert_eq!(book.derive_mode(), DeviceMode::Normal);

        let estop_id = book.raise(AlarmSeverity::EStop, "ALM-ESTOP", "Panel E-Stop", 300);
        assert_eq!(book.derive_mode(), DeviceMode::EmergencyStop);
        assert_eq!(book.reset_estop(), 0);
        assert!(book.acknowledge(estop_id));
        assert_eq!(book.reset_estop(), 1);
        assert_eq!(book.derive_mode(), DeviceMode::Normal);
    }
}
