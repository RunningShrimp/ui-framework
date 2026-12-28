//! Transport layer: bounded offline delta sync queue and `forma-ax` MCP bridge.

pub mod mcp_bridge;
pub mod sync;

pub use mcp_bridge::{HmiMcpBridge, TOOL_PROPOSE_PID_CALIBRATION, TOOL_QUERY_HMI_TELEMETRY};
pub use sync::{DEFAULT_SYNC_QUEUE_CAPACITY, OFFLINE_THRESHOLD_MS, TwinSyncQueue};
