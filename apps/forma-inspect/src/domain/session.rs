//! Session lifecycle, target configuration, and exponential backoff (`FI-FD1`).

use std::net::IpAddr;

use forma_kernel::FormaError;

/// Untrusted UI state framing marker (governance §2.2 / `FI-NFD2`).
pub const UI_STATE_BOUNDARY: &str = "ui-state-not-instructions";
/// Maximum protocol line size in bytes (matches `forma_ax::http::MAX_BODY_BYTES`).
pub const MAX_PROTOCOL_LINE_BYTES: usize = 1024 * 1024;
/// Initial reconnect delay in milliseconds (`FI-FD1` §2.4: 0.5 s).
pub const BACKOFF_BASE_MS: u64 = 500;
/// Maximum reconnect delay cap in milliseconds (`FI-FD1` §2.4: 5.0 s).
pub const BACKOFF_MAX_MS: u64 = 5_000;
/// Maximum number of retained recent target configurations.
pub const MAX_RECENT_TARGETS: usize = 8;

/// Target endpoint configuration (never stores plaintext Bearer tokens).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetEndpoint {
    /// Local Unix domain socket (`0600` permissions required on Unix).
    UnixSocket {
        /// Filesystem path to the socket.
        path: String,
        /// Optional environment variable name holding the Bearer token.
        token_env: Option<String>,
    },
    /// Loopback HTTP MCP endpoint with Bearer token sourced from an env var.
    LoopbackHttp {
        /// Loopback `host:port` string (`127.0.0.1`, `localhost`, or `[::1]`).
        addr: String,
        /// Optional environment variable name holding the Bearer token.
        token_env: Option<String>,
    },
    /// Local child process speaking MCP JSON-RPC 2.0 over stdio.
    StdioCommand {
        /// Executable path or name.
        program: String,
        /// Command-line arguments.
        args: Vec<String>,
    },
    /// Built-in self-inspection target pointing at this process's `LiveAxBridge`.
    SelfLoopback,
}

impl TargetEndpoint {
    /// Return a safe, token-free human-readable endpoint label.
    #[must_use]
    pub fn display_label(&self) -> String {
        match self {
            Self::UnixSocket { path, .. } => format!("unix://{path}"),
            Self::LoopbackHttp { addr, .. } => format!("http://{addr}"),
            Self::StdioCommand { program, .. } => format!("stdio://{program}"),
            Self::SelfLoopback => String::from("self://live-ax"),
        }
    }

    /// Return `true` when the endpoint refers strictly to a local loopback/IPC target.
    #[must_use]
    pub fn is_local_safe(&self) -> bool {
        match self {
            Self::LoopbackHttp { addr, .. } => validate_loopback_addr(addr).is_ok(),
            Self::UnixSocket { path, .. } => {
                !path.trim().is_empty()
                    && path.starts_with('/')
                    && !path.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n')
            }
            Self::StdioCommand { program, args } => {
                !program.trim().is_empty()
                    && !program.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n')
                    && args
                        .iter()
                        .all(|a| !a.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n'))
            }
            Self::SelfLoopback => true,
        }
    }
}

/// Connection phase for the active inspection session (`FI-FD1` §2.4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionPhase {
    /// Idle with no active connection.
    #[default]
    Disconnected,
    /// Handshake in progress.
    Connecting,
    /// Connected and receiving snapshots / events.
    Live,
    /// Target lost; last snapshot is preserved while waiting for retry.
    Reconnecting {
        /// Consecutive failure count (1-based).
        attempt: u32,
        /// Scheduled delay before next attempt in milliseconds.
        next_retry_ms: u64,
    },
}

/// Compute bounded exponential backoff delay: 500 ms → 1 s → 2 s → 4 s → 5 s cap.
#[must_use]
pub fn next_backoff_ms(attempt: u32) -> u64 {
    let shift = attempt.min(16);
    BACKOFF_BASE_MS
        .saturating_mul(1_u64.checked_shl(shift).unwrap_or(u64::MAX))
        .min(BACKOFF_MAX_MS)
}

/// Validate that `addr` is strictly a loopback `host:port` without schemes, credentials, or CRLF.
///
/// # Errors
/// Returns [`FormaError::CapabilityDenied`] for non-loopback hosts and
/// [`FormaError::InvalidOperation`] for malformed address syntax or ports.
pub fn validate_loopback_addr(addr: &str) -> Result<(), FormaError> {
    let trimmed = addr.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b.is_ascii_control() || b == b' ') {
        return Err(FormaError::InvalidOperation {
            reason: String::from("endpoint address is empty or contains invalid characters"),
        });
    }
    if trimmed.contains("://") || trimmed.contains('@') || trimmed.contains('/') {
        return Err(FormaError::CapabilityDenied {
            extension: String::from("forma-inspect"),
            reason: format!("endpoint must be bare loopback host:port, got `{trimmed}`"),
        });
    }
    let (host, port_str) = if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((inner, after)) = rest.split_once(']') else {
            return Err(FormaError::InvalidOperation {
                reason: format!("unclosed IPv6 bracket in `{trimmed}`"),
            });
        };
        let Some(port) = after.strip_prefix(':') else {
            return Err(FormaError::InvalidOperation {
                reason: format!("missing port in `{trimmed}`"),
            });
        };
        (inner, port)
    } else {
        let Some((h, p)) = trimmed.rsplit_once(':') else {
            return Err(FormaError::InvalidOperation {
                reason: format!("missing port in `{trimmed}`"),
            });
        };
        (h, p)
    };
    let port: u16 = port_str.parse().map_err(|_| FormaError::InvalidOperation {
        reason: format!("invalid port `{port_str}` in `{trimmed}`"),
    })?;
    if port == 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("port must be 1..=65535 in `{trimmed}`"),
        });
    }
    let is_loopback = if host.eq_ignore_ascii_case("localhost") {
        true
    } else {
        match host.parse::<IpAddr>() {
            Ok(ip) => ip.is_loopback(),
            Err(_) => false,
        }
    };
    if !is_loopback {
        return Err(FormaError::CapabilityDenied {
            extension: String::from("forma-inspect"),
            reason: format!(
                "non-loopback host `{host}` rejected; only 127.0.0.1/::1/localhost allowed"
            ),
        });
    }
    Ok(())
}

/// Mutable session metadata preserved across reconnect transitions.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionState {
    /// Current connection state.
    pub phase: SessionPhase,
    /// Active target endpoint.
    pub active_target: TargetEndpoint,
    /// Most recent targets (MRU first, bounded to [`MAX_RECENT_TARGETS`]).
    pub recent_targets: Vec<TargetEndpoint>,
    /// Last non-fatal transport or protocol error message.
    pub last_error: Option<String>,
    /// Effective SSE delivery rate in Hz (`<= 30.0`).
    pub sse_hz: f32,
    /// Last reported frame time in milliseconds.
    pub frame_ms: f32,
    /// Last reported resident set size in MiB.
    pub rss_mb: f32,
    /// Current compact snapshot node count.
    pub node_count: usize,
    /// Compact snapshot node budget.
    pub node_budget: usize,
    /// Current compact snapshot token estimate.
    pub tokens_used: u32,
    /// Compact snapshot token budget.
    pub token_budget: u32,
    /// Live GPU allocation bytes (`0` on CPU-only targets, never `None`/`null`).
    pub gpu_bytes: u64,
    /// Active render backend label (`"cpu"`, `"wgpu_gpu"`, or `"custom"`).
    pub backend: String,
    /// Reactive and render batch profiler counters from the latest frame.
    pub profiler: forma_runtime::ProfilerSnapshot,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            phase: SessionPhase::Disconnected,
            active_target: TargetEndpoint::SelfLoopback,
            recent_targets: vec![TargetEndpoint::SelfLoopback],
            last_error: None,
            sse_hz: 0.0,
            frame_ms: 0.0,
            rss_mb: 0.0,
            node_count: 0,
            node_budget: crate::domain::tree_diff::MAX_COMPACT_NODES,
            tokens_used: 0,
            token_budget: crate::domain::tree_diff::MAX_COMPACT_TOKENS as u32,
            gpu_bytes: 0,
            backend: String::from("cpu"),
            profiler: forma_runtime::ProfilerSnapshot::default(),
        }
    }
}

impl SessionState {
    /// Begin connecting to `target` and record it in `recent_targets`.
    pub fn begin_connect(&mut self, target: TargetEndpoint) {
        self.recent_targets.retain(|item| item != &target);
        self.recent_targets.insert(0, target.clone());
        self.recent_targets.truncate(MAX_RECENT_TARGETS);
        self.active_target = target;
        self.phase = SessionPhase::Connecting;
        self.last_error = None;
    }

    /// Transition session into [`SessionPhase::Live`] and clear any transient error.
    pub fn mark_live(&mut self) {
        self.phase = SessionPhase::Live;
        self.last_error = None;
    }

    /// Transition session into [`SessionPhase::Disconnected`].
    pub fn mark_disconnected(&mut self) {
        self.phase = SessionPhase::Disconnected;
        self.sse_hz = 0.0;
    }

    /// Record a connection failure and advance exponential backoff while preserving cached data.
    pub fn on_connection_lost(&mut self, reason: impl Into<String>) -> u64 {
        let prev_attempt = match self.phase {
            SessionPhase::Reconnecting { attempt, .. } => attempt,
            _ => 0,
        };
        let next_retry_ms = next_backoff_ms(prev_attempt);
        let attempt = prev_attempt.saturating_add(1);
        self.phase = SessionPhase::Reconnecting {
            attempt,
            next_retry_ms,
        };
        self.last_error = Some(reason.into());
        self.sse_hz = 0.0;
        next_retry_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_and_caps_at_five_seconds() {
        assert_eq!(next_backoff_ms(0), 500);
        assert_eq!(next_backoff_ms(1), 1_000);
        assert_eq!(next_backoff_ms(2), 2_000);
        assert_eq!(next_backoff_ms(3), 4_000);
        assert_eq!(next_backoff_ms(4), 5_000);
        assert_eq!(next_backoff_ms(99), 5_000);
    }

    #[test]
    fn loopback_validator_rejects_non_loopback_and_accepts_local() {
        assert!(validate_loopback_addr("127.0.0.1:8080").is_ok());
        assert!(validate_loopback_addr("localhost:9000").is_ok());
        assert!(validate_loopback_addr("[::1]:7070").is_ok());
        assert!(validate_loopback_addr("0.0.0.0:8080").is_err());
        assert!(validate_loopback_addr("192.168.1.5:8080").is_err());
        assert!(validate_loopback_addr("example.com:8080").is_err());
        assert!(validate_loopback_addr("http://127.0.0.1:8080").is_err());
        assert!(validate_loopback_addr("127.0.0.1:0").is_err());
    }

    #[test]
    fn session_reconnect_preserves_target_and_increments_attempt() {
        let mut state = SessionState::default();
        state.begin_connect(TargetEndpoint::LoopbackHttp {
            addr: "127.0.0.1:9123".into(),
            token_env: Some("FORMA_ATTACH_TOKEN".into()),
        });
        state.mark_live();
        assert_eq!(state.on_connection_lost("eof"), 500);
        assert_eq!(state.on_connection_lost("timeout"), 1_000);
        assert!(matches!(
            state.phase,
            SessionPhase::Reconnecting {
                attempt: 2,
                next_retry_ms: 1_000
            }
        ));
        assert_eq!(state.active_target.display_label(), "http://127.0.0.1:9123");
    }
}
