//! Embedded edge device UI (`--features device`, `800x480` 3-page layout, `HT-FD3`).

pub mod alarms;
pub mod gauges;
pub mod hitl_local;
pub mod shell;

pub use shell::{
    DEVICE_HEIGHT_DP, DEVICE_WIDTH_DP, DevicePage, DeviceShellState, MIN_TOUCH_TARGET_DP,
    StripBudgetReport, build_device_view, device_theme, mount_device_with_shield,
    render_strip_budget_report,
};
