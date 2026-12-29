//! Digital twin state, bounded delta frames, and `FHMC` continuity projection (`HT-FD4`).

use forma_kernel::FormaError;
use forma_platform::harmonyos::ContinuityEnvelope;
use serde_json::{Value, json};

use super::alarm::{AlarmBook, DeviceMode};
use super::calibration::PidParams;
use super::telemetry::{TelemetrySample, TelemetryWindow};

/// Default route displayed on companion console startup.
pub const DEFAULT_ROUTE: &str = "/overview";

/// Strict `FHMC` route whitelist allowed during HarmonyOS `onContinue` handoff (`HT-NFD4`).
pub const ALLOWED_FHMC_ROUTES: &[&str] = &["/overview", "/alarms", "/calibration", "/topology"];

/// Incremental state frame exchanged between device edge node and companion console.
#[derive(Clone, Debug, PartialEq)]
pub struct TwinDeltaFrame {
    /// Monotonic frame sequence number.
    pub seq: u64,
    /// Origin node identifier.
    pub node_id: String,
    /// Latest telemetry sample included in the delta.
    pub sample: TelemetrySample,
    /// Authoritative safety mode derived on the device.
    pub mode: DeviceMode,
    /// Active PID parameters.
    pub params: PidParams,
    /// Count of unacknowledged alarms.
    pub unacked_alarms: usize,
}

impl TwinDeltaFrame {
    /// Serializes this frame into compact JSON bytes (always excludes HITL proofs).
    #[must_use]
    pub fn to_json_bytes(&self) -> Vec<u8> {
        json!({
            "seq": self.seq,
            "node_id": self.node_id,
            "ts_ms": self.sample.ts_ms,
            "temp_c": self.sample.temp_c,
            "motor_rpm": self.sample.motor_rpm,
            "current_a": self.sample.current_a,
            "load_pct": self.sample.load_pct,
            "mode": self.mode.label(),
            "kp": self.params.kp,
            "ki": self.params.ki,
            "kd": self.params.kd,
            "temp_limit_c": self.params.temp_limit_c,
            "unacked_alarms": self.unacked_alarms,
        })
        .to_string()
        .into_bytes()
    }
}

/// Safe, credential-free continuity view state carried inside `FHMC` (`<= 128 KiB`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContinuityProjection {
    /// Whitelisted destination route.
    pub route: String,
    /// Selected equipment zone (e.g. `"Zone-A"`).
    pub selected_zone: String,
    /// Time window span in seconds.
    pub window_secs: u32,
    /// Number of active unacknowledged alarms at handoff time.
    pub unacked_alarms: usize,
    /// Whether writes are currently interlock-locked.
    pub interlock_locked: bool,
}

impl ContinuityProjection {
    /// Encodes this projection into a bounded, checksummed `FHMC` packet.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `route` is outside
    /// [`ALLOWED_FHMC_ROUTES`] or the packet exceeds `128 KiB`.
    pub fn encode_fhmc(&self) -> Result<Vec<u8>, FormaError> {
        let state_json = json!({
            "zone": self.selected_zone,
            "window_secs": self.window_secs,
            "unacked_alarms": self.unacked_alarms,
            "interlock_locked": self.interlock_locked,
        })
        .to_string()
        .into_bytes();
        ContinuityEnvelope::new(self.route.clone(), state_json).encode(ALLOWED_FHMC_ROUTES)
    }

    /// Decodes and validates an incoming `FHMC` packet strictly against [`ALLOWED_FHMC_ROUTES`].
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] on bad magic, version, checksum, oversize,
    /// disallowed route, or missing fields.
    pub fn decode_fhmc(bytes: &[u8]) -> Result<Self, FormaError> {
        let env = ContinuityEnvelope::decode(bytes, ALLOWED_FHMC_ROUTES)?;
        let value: Value = serde_json::from_slice(&env.state_json).map_err(|err| {
            FormaError::InvalidOperation {
                reason: format!("invalid FHMC continuity JSON: {err}"),
            }
        })?;
        let selected_zone = value
            .get("zone")
            .and_then(Value::as_str)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "FHMC continuity JSON missing 'zone'".to_owned(),
            })?
            .to_owned();
        let window_secs = value
            .get("window_secs")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "FHMC continuity JSON missing valid 'window_secs'".to_owned(),
            })?;
        let unacked_alarms = value
            .get("unacked_alarms")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "FHMC continuity JSON missing valid 'unacked_alarms'".to_owned(),
            })?;
        let interlock_locked = value
            .get("interlock_locked")
            .and_then(Value::as_bool)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "FHMC continuity JSON missing valid 'interlock_locked'".to_owned(),
            })?;
        Ok(Self {
            route: env.route,
            selected_zone,
            window_secs,
            unacked_alarms,
            interlock_locked,
        })
    }
}

/// Shared twin state synchronized between device and console targets.
#[derive(Clone, Debug)]
pub struct TwinState {
    /// Edge node identifier.
    pub node_id: String,
    /// Active zone identifier.
    pub selected_zone: String,
    /// Bounded sliding telemetry buffer.
    pub telemetry: TelemetryWindow,
    /// Alarm register and interlock derivation.
    pub alarms: AlarmBook,
    /// Active PID parameters mirrored from calibration coordinator.
    pub params: PidParams,
    /// Monotonic delta frame sequence counter.
    next_seq: u64,
}

impl TwinState {
    /// Initializes a twin state seeded with a realistic baseline sample.
    #[must_use]
    pub fn seeded(node_id: impl Into<String>, zone: impl Into<String>) -> Self {
        let mut telemetry = TelemetryWindow::new(60);
        for (i, temp) in [68.4_f32, 69.8, 71.1, 72.5, 73.2, 74.2]
            .into_iter()
            .enumerate()
        {
            let idx = i as f32;
            let _ = telemetry.push(TelemetrySample {
                ts_ms: (i as u64) * 1_000,
                temp_c: temp,
                motor_rpm: 1450.0 + idx * 6.0,
                current_a: 6.1 + idx * 0.08,
                load_pct: 62.0 + idx * 1.2,
            });
        }
        Self {
            node_id: node_id.into(),
            selected_zone: zone.into(),
            telemetry,
            alarms: AlarmBook::new(),
            params: PidParams::default(),
            next_seq: 1,
        }
    }

    /// Ingests a telemetry sample, evaluates thermal alarms, and emits a delta frame if valid.
    pub fn ingest_sample(&mut self, sample: TelemetrySample) -> Option<TwinDeltaFrame> {
        if !self.telemetry.push(sample) {
            return None;
        }
        let _ =
            self.alarms
                .evaluate_temperature(sample.temp_c, self.params.temp_limit_c, sample.ts_ms);
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        Some(TwinDeltaFrame {
            seq,
            node_id: self.node_id.clone(),
            sample,
            mode: self.alarms.derive_mode(),
            params: self.params,
            unacked_alarms: self.alarms.unacknowledged_count(),
        })
    }

    /// Current safety mode derived from active alarms.
    #[must_use]
    pub fn mode(&self) -> DeviceMode {
        self.alarms.derive_mode()
    }

    /// Builds a credential-free `FHMC` continuity projection for `route`.
    #[must_use]
    pub fn continuity_projection(&self, route: impl Into<String>) -> ContinuityProjection {
        ContinuityProjection {
            route: route.into(),
            selected_zone: self.selected_zone.clone(),
            window_secs: u32::try_from(self.telemetry.capacity()).unwrap_or(60),
            unacked_alarms: self.alarms.unacknowledged_count(),
            interlock_locked: self.mode().blocks_writes(),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_platform::harmonyos::MAX_CONTINUITY_BYTES;

    use super::*;

    #[test]
    fn fhmc_projection_roundtrips_whitelisted_route_and_rejects_unlisted_route() {
        let twin = TwinState::seeded("edge-01", "Zone-A");
        let proj = twin.continuity_projection("/alarms");
        let wire = proj.encode_fhmc().unwrap();
        assert!(wire.len() <= MAX_CONTINUITY_BYTES);
        let decoded = ContinuityProjection::decode_fhmc(&wire).unwrap();
        assert_eq!(decoded, proj);

        let evil = twin.continuity_projection("/admin/exec");
        assert!(evil.encode_fhmc().is_err());
    }

    #[test]
    fn ingesting_over_temp_sample_raises_critical_alarm_and_interlock() {
        let mut twin = TwinState::seeded("edge-01", "Zone-A");
        let frame = twin
            .ingest_sample(TelemetrySample {
                ts_ms: 9_000,
                temp_c: 88.5,
                motor_rpm: 1520.0,
                current_a: 7.9,
                load_pct: 91.0,
            })
            .unwrap();
        assert_eq!(frame.mode, DeviceMode::InterlockLocked);
        assert_eq!(frame.unacked_alarms, 1);
    }
}
