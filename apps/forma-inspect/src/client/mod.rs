//! Client transport and `<= 30 Hz` SSE coalescer for `Forma-Inspect` (`FI-FD1`, `FI-FD3`).

pub mod sse;
pub mod transport;

use forma_kernel::FormaError;

use crate::domain::{ErgonomicIssue, TargetEndpoint};

pub use sse::{
    MAX_SSE_DATA_LINES, MAX_SSE_FRAME_BYTES, SSE_MIN_INTERVAL_NS, SseCoalescer, SseEvent,
};
pub use transport::{
    ATTACH_PROTOCOL_VERSION, LoopbackMcpClient, MCP_PROTOCOL_VERSION, build_http_mcp_request,
    parse_audit_ergonomics_reply, parse_endpoint_uri, parse_jsonrpc_response, parse_profiler_reply,
    parse_telemetry_reply, read_bearer_token, unwrap_tool_json, validate_endpoint,
};

/// Abstract inspection client trait decoupled from UI rendering (`FI-FD1`).
pub trait InspectClient {
    /// Validate and connect to `endpoint`.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] for disallowed endpoints or auth errors, and
    /// [`FormaError::InvalidOperation`] for transport failures.
    fn connect(&mut self, endpoint: &TargetEndpoint) -> Result<(), FormaError>;

    /// Request compact `@eN` tree text via `forma/inspect_tree`.
    ///
    /// # Errors
    /// Returns [`FormaError`] when disconnected or on protocol failure.
    fn inspect_tree(&mut self) -> Result<String, FormaError>;

    /// Request ergonomic audit violations via `forma/audit_ergonomics`.
    ///
    /// # Errors
    /// Returns [`FormaError`] when disconnected or on protocol failure.
    fn audit_ergonomics(&mut self) -> Result<Vec<ErgonomicIssue>, FormaError>;

    /// Request `(frame_ms, rss_mb)` via `forma/query_telemetry`.
    ///
    /// # Errors
    /// Returns [`FormaError`] when disconnected or on protocol failure.
    fn query_telemetry(&mut self) -> Result<(f32, f32), FormaError>;

    /// Request `(ProfilerSnapshot, gpu_bytes, backend)` via `forma/query_telemetry`.
    ///
    /// # Errors
    /// Returns [`FormaError`] when disconnected or on protocol/validation failure.
    fn query_profiler(
        &mut self,
    ) -> Result<(forma_runtime::ProfilerSnapshot, u64, String), FormaError>;

    /// Invoke an arbitrary MCP tool returning raw JSON text.
    ///
    /// # Errors
    /// Returns [`FormaError`] when disconnected or on protocol failure.
    fn call_tool(&mut self, tool: &str, args_json: &str) -> Result<String, FormaError>;

    /// Disconnect cleanly and release transport state.
    fn disconnect(&mut self);
}
