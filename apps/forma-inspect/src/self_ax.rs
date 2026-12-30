//! Built-in self-inspection `LiveAxBridge` host (`FI-FD6`, `SPEC-V3-05-R1`).

use std::net::SocketAddr;

use forma_ax::{
    AgentActionDispatcher, AgentActionSpec, AxContext, LiveAxBridge, LiveAxConfig, SemanticsEvent,
    SessionProfile,
};
use forma_kernel::{FormaError, NodeId, ReactiveGraph, RiskTier};
use forma_runtime::{FrameEngine, HitlLedger, PayloadValue};

/// No-op read-only action dispatcher exposing self-inspection metadata.
struct SelfActionDispatcher;

impl AgentActionDispatcher for SelfActionDispatcher {
    fn describe(&self, action: &str) -> Option<AgentActionSpec> {
        match action {
            "inspect:self_refresh" => Some(AgentActionSpec {
                action: action.to_owned(),
                risk: RiskTier::ReadOnly,
            }),
            "inspect:export_bundle" => Some(AgentActionSpec {
                action: action.to_owned(),
                risk: RiskTier::ReversibleMutation,
            }),
            _ => None,
        }
    }

    fn invoke(
        &mut self,
        action: &str,
        _payload: &PayloadValue,
    ) -> Result<PayloadValue, FormaError> {
        match action {
            "inspect:self_refresh" => Ok(PayloadValue::Str(String::from("refreshed"))),
            _ => Err(FormaError::CapabilityDenied {
                extension: String::from("forma-inspect"),
                reason: format!("action `{action}` is not permitted in self-inspect bridge"),
            }),
        }
    }
}

/// Embedded `LiveAxBridge` allowing external `forma attach` to inspect `Forma-Inspect` itself.
pub struct SelfAxHost {
    bridge: LiveAxBridge,
    dispatcher: SelfActionDispatcher,
}

impl SelfAxHost {
    /// Start a loopback TCP `LiveAxBridge` bound to `127.0.0.1:<port>` with `ReadOnly` profile.
    ///
    /// # Errors
    /// Returns [`FormaError`] if the Bearer token is empty or binding fails.
    pub fn start_loopback(port: u16, bearer_token: impl Into<String>) -> Result<Self, FormaError> {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        Self::start_config(LiveAxConfig {
            tcp_addr: Some(addr),
            unix_socket: None,
            named_pipe: None,
            bearer_token: bearer_token.into(),
            profile: SessionProfile::ReadOnly,
        })
    }

    /// Start a `LiveAxBridge` from explicit [`LiveAxConfig`].
    ///
    /// # Errors
    /// Returns [`FormaError`] if endpoint validation or binding fails.
    pub fn start_config(config: LiveAxConfig) -> Result<Self, FormaError> {
        let bridge = LiveAxBridge::from_config(config)?;
        Ok(Self {
            bridge,
            dispatcher: SelfActionDispatcher,
        })
    }

    /// Return the bound loopback TCP address, if active.
    #[must_use]
    pub const fn tcp_addr(&self) -> Option<SocketAddr> {
        self.bridge.tcp_addr()
    }

    /// Return the bound Unix domain socket path, if active.
    #[must_use]
    pub fn unix_socket_path(&self) -> Option<std::path::PathBuf> {
        self.bridge.unix_socket_path()
    }

    /// Poll pending MCP HTTP requests against `Forma-Inspect`'s own `FrameEngine`.
    ///
    /// # Errors
    /// Returns [`FormaError`] if request dispatch fails.
    pub fn poll_once(
        &mut self,
        graph: &ReactiveGraph,
        engine: &mut FrameEngine,
        root: NodeId,
        hitl: &mut HitlLedger,
    ) -> Result<usize, FormaError> {
        let mut ctx = AxContext {
            graph,
            engine,
            root,
            hitl,
            actions: &mut self.dispatcher,
        };
        self.bridge.poll_once(&mut ctx)
    }

    /// Emit a coalesced `<= 30 Hz` SSE diff if `Forma-Inspect`'s own semantic tree changed.
    pub fn emit_if_changed(
        &mut self,
        engine: &FrameEngine,
        frame_seq: u64,
        now_ns: u64,
    ) -> Option<SemanticsEvent> {
        self.bridge
            .emit_semantics_if_changed(engine, frame_seq, now_ns)
    }
}
