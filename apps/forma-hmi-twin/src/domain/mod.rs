//! Pure, zero-UI, zero-OS industrial HMI domain model shared by device & console targets.

pub mod alarm;
pub mod calibration;
pub mod safety_limits;
pub mod telemetry;
pub mod twin_state;

pub use alarm::{AlarmBook, AlarmRecord, AlarmSeverity, DeviceMode};
pub use calibration::{
    CALIBRATION_TOOL_NAME, CalibrationCommitResult, CalibrationCoordinator, CalibrationProposal,
    CalibrationSnapshot, DEFAULT_HITL_TTL_MS, MAX_CALIBRATION_SNAPSHOTS, PidParams,
};
pub use safety_limits::{BoundsViolation, SafetyBounds};
pub use telemetry::{TelemetrySample, TelemetryWindow};
pub use twin_state::{
    ALLOWED_FHMC_ROUTES, ContinuityProjection, DEFAULT_ROUTE, TwinDeltaFrame, TwinState,
};
