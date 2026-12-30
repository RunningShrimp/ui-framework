//! `forma mcp serve`: stdio / stateful loopback HTTP + SSE JSON-RPC MCP server (`SPEC-01-R3.5`).
//!
//! Pins the `!Send`/`!Sync` `LiveMcpSession` onto a single dedicated owner thread so HTTP
//! state persists across sequential POSTs and semantic diffs fan out over `GET /events` SSE.
//! External proxy targets flow through `GovernanceGate`, `SessionProfile`, and `AuditJournal`
//! on both stdio and HTTP transports.

use std::io::{BufRead, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use forma_ax::compact::CompactProjector;
use forma_ax::{
    AgentActionDispatcher, AgentActionSpec, AuditJournal, AuditRecord, AxContext, AxServer,
    AxTransport, GovernanceGate, GovernedSession, SessionProfile, StdioTransport,
};
use forma_kernel::{FormaError, NodeId, ReactiveGraph, RiskTier};
use forma_runtime::{FrameEngine, HitlLedger, PayloadValue, Size};
use serde_json::{Value, json};

use crate::attach::{AttachTarget, MCP_PROTOCOL_VERSION, ProtocolSession, UI_STATE_BOUNDARY};
use crate::inspect::{DEFAULT_STORY, VIEWPORT_H, VIEWPORT_W, build_story_on};
use crate::{CliError, EXIT_AUTH, EXIT_IO, EXIT_OK, EXIT_USAGE};

/// Default loopback HTTP bind address.
pub const HTTP_DEFAULT_ADDR: &str = "127.0.0.1:9345";
const MAX_HTTP_REQUEST_BYTES: usize =
    forma_ax::http::MAX_HEADER_BYTES + forma_ax::http::MAX_BODY_BYTES + 4;
const MAX_RPC_LINES_PER_BODY: usize = 16;
const HTTP_IO_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_HTTP_CONNS: usize = 16;
const MAX_SSE_SUBSCRIBERS: usize = 8;
const SSE_CHANNEL_CAP: usize = 64;
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(20);
const RESOURCE_LIST_POLICY: &str = "resources/list";
const RESOURCE_READ_POLICY: &str = "resources/read";

const ALLOWED_RESOURCE_URIS: &[&str] = &[
    "forma://tree/compact",
    "forma://tree/diff",
    "forma://commands",
    "forma://telemetry",
    "forma://audit/ergonomics",
];

/// Empty action dispatcher used when hosting standalone in-process stories without app actions.
struct EmptyDispatcher;

impl AgentActionDispatcher for EmptyDispatcher {
    fn describe(&self, _action: &str) -> Option<AgentActionSpec> {
        None
    }

    fn invoke(
        &mut self,
        _action: &str,
        _payload: &PayloadValue,
    ) -> Result<PayloadValue, FormaError> {
        Err(FormaError::InvalidOperation {
            reason: "no registered actions".into(),
        })
    }
}

/// MCP transport channel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum McpTransportKind {
    /// Standard input/output JSON-RPC stream.
    #[default]
    Stdio,
    /// Loopback HTTP POST JSON-RPC + `GET /events` SSE server.
    Http,
}

/// `forma mcp serve` configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpServeConfig {
    /// Session governance profile (`readonly` or `sandbox`).
    pub profile: Option<SessionProfile>,
    /// Transport mode (`stdio` or `http`).
    pub transport: McpTransportKind,
    /// Target app or story bound to the session.
    pub target: AttachTarget,
    /// Loopback HTTP bind address (e.g. `127.0.0.1:9345`).
    pub http_addr: String,
    /// Environment variable name holding the HTTP Bearer token.
    pub token_env: Option<String>,
    /// Optional audit journal directory (`audit-*.jsonl` hash chain).
    pub audit_dir: Option<PathBuf>,
    /// Opt in to GPU backend when available.
    pub gpu: bool,
}

impl Default for McpServeConfig {
    fn default() -> Self {
        Self {
            profile: None,
            transport: McpTransportKind::Stdio,
            target: AttachTarget::Story {
                id: DEFAULT_STORY.to_owned(),
                driver: None,
            },
            http_addr: HTTP_DEFAULT_ADDR.to_owned(),
            token_env: None,
            audit_dir: None,
            gpu: false,
        }
    }
}

/// Parse `--profile readonly|sandbox`.
pub fn parse_profile(raw: &str) -> Result<SessionProfile, CliError> {
    match raw {
        "readonly" => Ok(SessionProfile::ReadOnly),
        "sandbox" => Ok(SessionProfile::Sandbox),
        other => Err(CliError::new(
            EXIT_USAGE,
            format!("unknown profile `{other}` (expected readonly|sandbox)"),
        )),
    }
}

/// Parse `--transport stdio|http`.
pub fn parse_transport(raw: &str) -> Result<McpTransportKind, CliError> {
    match raw {
        "stdio" => Ok(McpTransportKind::Stdio),
        "http" => Ok(McpTransportKind::Http),
        other => Err(CliError::new(
            EXIT_USAGE,
            format!("unsupported transport `{other}` (expected stdio|http)"),
        )),
    }
}

/// Validate that `--http` resolves strictly to a loopback IP before binding any socket.
pub fn validate_http_bind(addr: &str) -> Result<SocketAddr, CliError> {
    let mut addrs = addr
        .to_socket_addrs()
        .map_err(|e| CliError::new(EXIT_USAGE, format!("invalid --http `{addr}`: {e}")))?;
    let socket = addrs.next().ok_or_else(|| {
        CliError::new(
            EXIT_USAGE,
            format!("--http `{addr}` resolved to no addresses"),
        )
    })?;
    if !socket.ip().is_loopback() {
        return Err(CliError::new(
            EXIT_USAGE,
            format!("--http address must be loopback, got {}", socket.ip()),
        ));
    }
    Ok(socket)
}

fn open_journal(dir: &Option<PathBuf>) -> Result<Option<Arc<Mutex<AuditJournal>>>, CliError> {
    let Some(path) = dir else {
        return Ok(None);
    };
    let journal = AuditJournal::open(path)
        .map_err(|e| CliError::new(EXIT_IO, format!("open audit dir {}: {e}", path.display())))?;
    Ok(Some(Arc::new(Mutex::new(journal))))
}

fn flush_proxy_journal(
    gate: &GovernanceGate,
    journal: Option<&Mutex<AuditJournal>>,
    actor: &str,
    session: &str,
    watermark: &mut u64,
) -> Result<(), CliError> {
    let pending: Vec<AuditRecord> = gate
        .audit()
        .records()
        .iter()
        .filter(|record| record.seq >= *watermark)
        .cloned()
        .collect();
    if pending.is_empty() {
        return Ok(());
    }
    let Some(journal) = journal else {
        return Ok(());
    };
    let mut guard = journal
        .lock()
        .map_err(|err| CliError::new(EXIT_IO, format!("journal lock poisoned: {err}")))?;
    for record in pending {
        guard
            .append(actor, session, &record)
            .map_err(|err| CliError::new(EXIT_IO, format!("audit journal write failed: {err}")))?;
        *watermark = record.seq + 1;
    }
    Ok(())
}

fn collect_rpc_lines(body: &str) -> Option<Vec<&str>> {
    let lines: Vec<&str> = body
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(MAX_RPC_LINES_PER_BODY + 1)
        .collect();
    if lines.len() > MAX_RPC_LINES_PER_BODY {
        None
    } else {
        Some(lines)
    }
}

fn error_json(id: Value, code: i32, message: impl Into<String>) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message.into() },
    })
    .to_string()
}

fn default_init_result(params: &Value) -> Value {
    let requested = params.get("protocolVersion").and_then(Value::as_str);
    let version = match requested {
        Some("2025-03-26" | "2024-11-05") => requested.unwrap_or(MCP_PROTOCOL_VERSION),
        _ => MCP_PROTOCOL_VERSION,
    };
    json!({
        "protocolVersion": version,
        "capabilities": {
            "tools": { "listChanged": false },
            "resources": { "subscribe": false, "listChanged": false },
        },
        "serverInfo": { "name": "forma-cli-proxy", "version": env!("CARGO_PKG_VERSION") },
    })
}

/// `!Send`/`!Sync` persistent MCP session pinned to a single owner thread.
struct LiveMcpSession {
    graph: ReactiveGraph,
    engine: FrameEngine,
    root: NodeId,
    hitl: HitlLedger,
    actions: EmptyDispatcher,
    session: GovernedSession,
    projector: CompactProjector,
    semantics_gen: u64,
    started: Instant,
    last_sse_emit_ns: Option<u64>,
    sse_subscribers: Vec<SyncSender<Vec<u8>>>,
}

impl LiveMcpSession {
    fn open(
        config: &McpServeConfig,
        story_id: &str,
        session_name: &str,
        journal: Option<Arc<Mutex<AuditJournal>>>,
    ) -> Result<Self, CliError> {
        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: VIEWPORT_W,
            height: VIEWPORT_H,
        });
        let root = build_story_on(&mut engine, story_id, 4)
            .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
        engine.set_backend(forma_render::make_backend(
            VIEWPORT_W as u16,
            VIEWPORT_H as u16,
            config.gpu,
        ));
        engine
            .tick(&graph, root)
            .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;

        let mut session = GovernedSession::new(AxServer::default(), 0)
            .with_profile(config.profile.unwrap_or(SessionProfile::Sandbox))
            .with_actor("local".to_owned())
            .with_session_name(session_name.to_owned());
        if let Some(j) = journal {
            session = session.with_journal(j);
        }
        let mut projector = CompactProjector::default();
        let _ = projector.snapshot_from(engine.tree(), engine.ax(), None, |n| engine.hit_rect(n));

        Ok(Self {
            graph,
            engine,
            root,
            hitl: HitlLedger::new(),
            actions: EmptyDispatcher,
            session,
            projector,
            semantics_gen: 0,
            started: Instant::now(),
            last_sse_emit_ns: None,
            sse_subscribers: Vec::new(),
        })
    }

    fn handle_rpc_batch(&mut self, body: &str) -> String {
        let Some(lines) = collect_rpc_lines(body) else {
            return error_json(Value::Null, -32600, "too many json-rpc lines");
        };
        let mut replies = Vec::new();
        for line in lines {
            let maybe_reply = {
                let mut ctx = AxContext {
                    graph: &self.graph,
                    engine: &mut self.engine,
                    root: self.root,
                    hitl: &mut self.hitl,
                    actions: &mut self.actions,
                };
                self.session.handle_request(&mut ctx, line)
            };
            if let Some(reply) = maybe_reply {
                replies.push(reply);
            }
            self.emit_semantics_diff_if_changed();
        }
        if replies.len() == 1 {
            replies.pop().unwrap_or_default()
        } else if replies.is_empty() {
            "{}".to_owned()
        } else {
            replies.join("\n")
        }
    }

    fn emit_semantics_diff_if_changed(&mut self) {
        // Gate on the 30 Hz SSE interval BEFORE advancing `self.projector` so intermediate
        // mutations inside the window remain visible in the next coalesced diff.
        let now_ns = self.started.elapsed().as_nanos() as u64;
        if let Some(last_ns) = self.last_sse_emit_ns
            && now_ns.saturating_sub(last_ns) < forma_ax::SSE_MIN_INTERVAL_NS
        {
            return;
        }
        let projection =
            self.projector
                .snapshot_from(self.engine.tree(), self.engine.ax(), None, |n| {
                    self.engine.hit_rect(n)
                });
        let Some(diff) = projection.diff else {
            return;
        };
        let diff_text = diff.render();
        if diff_text.trim().is_empty() {
            return;
        }
        self.semantics_gen = self.semantics_gen.saturating_add(1);
        self.session.set_last_diff(diff_text.clone());
        self.last_sse_emit_ns = Some(now_ns);
        let payload = json!({
            "semantics_gen": self.semantics_gen,
            "timestamp_ns": now_ns,
            "diff": diff_text,
            "boundary": UI_STATE_BOUNDARY,
        })
        .to_string();
        let frame = forma_ax::http::sse_frame("semantics_diff", &payload);
        self.sse_subscribers
            .retain(|tx| match tx.try_send(frame.clone()) {
                Ok(()) | Err(TrySendError::Full(_)) => true,
                Err(TrySendError::Disconnected(_)) => false,
            });
    }

    fn subscribe_sse(&mut self, tx: SyncSender<Vec<u8>>) -> bool {
        self.sse_subscribers.retain(|existing| {
            !matches!(
                existing.try_send(b": keepalive\n\n".to_vec()),
                Err(TrySendError::Disconnected(_))
            )
        });
        if self.sse_subscribers.len() >= MAX_SSE_SUBSCRIBERS {
            return false;
        }
        self.sse_subscribers.push(tx);
        true
    }
}

struct ProxySession {
    target: AttachTarget,
    profile: SessionProfile,
    session: Option<ProtocolSession>,
    driver_started: bool,
    gate: GovernanceGate,
    journal: Option<Arc<Mutex<AuditJournal>>>,
    journal_watermark: u64,
    actor: String,
    session_name: String,
    tick_ns: u64,
    initialized: bool,
    init_result: Option<Value>,
}

impl ProxySession {
    fn open(
        target: AttachTarget,
        profile: SessionProfile,
        session_name: &str,
        journal: Option<Arc<Mutex<AuditJournal>>>,
    ) -> Result<Self, CliError> {
        let eager_driver = matches!(
            &target,
            AttachTarget::HeadlessDriver { .. }
                | AttachTarget::Story {
                    driver: Some(_),
                    ..
                }
        );
        let (session, init_result) = if eager_driver {
            let s = ProtocolSession::connect(&target)?;
            let init = s.init_result().clone();
            (Some(s), Some(init))
        } else {
            (None, None)
        };

        let mut gate = GovernanceGate::new(0);
        gate.register_specs(&AxServer::default().tools());
        gate.register_tool(RESOURCE_LIST_POLICY, RiskTier::ReadOnly);
        gate.register_tool(RESOURCE_READ_POLICY, RiskTier::ReadOnly);

        Ok(Self {
            target,
            profile,
            session,
            driver_started: eager_driver,
            gate,
            journal,
            journal_watermark: 0,
            actor: "local".to_owned(),
            session_name: session_name.to_owned(),
            tick_ns: 0,
            initialized: false,
            init_result,
        })
    }

    fn record_blocked(&mut self, tool: &str, params: &Value) -> Result<(), CliError> {
        self.tick_ns = self.tick_ns.saturating_add(1_000_000);
        let _ = self.gate.execute(tool, params, None, self.tick_ns, |_| {
            Err(FormaError::CapabilityDenied {
                extension: tool.to_owned(),
                reason: "blocked by proxy governance policy".into(),
            })
        });
        flush_proxy_journal(
            &self.gate,
            self.journal.as_deref(),
            &self.actor,
            &self.session_name,
            &mut self.journal_watermark,
        )
    }

    fn handle_json_rpc_line(&mut self, line: &str) -> Option<String> {
        let req: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(err) => {
                return Some(error_json(
                    Value::Null,
                    -32700,
                    format!("parse error: {err}"),
                ));
            }
        };
        let Some(obj) = req.as_object() else {
            return Some(error_json(
                Value::Null,
                -32600,
                "invalid request: object expected",
            ));
        };
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            let id = obj.get("id").cloned().unwrap_or(Value::Null);
            return Some(error_json(id, -32600, "invalid request: missing method"));
        };
        if method == "notifications/initialized" {
            self.initialized = true;
            return None;
        }
        if method.starts_with("notifications/") {
            return None;
        }
        // JSON-RPC notifications omit `id` and must not receive a response frame.
        let id = obj.get("id")?.clone();
        let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

        if method != "initialize" && !self.initialized {
            if let Err(err) = self.record_blocked(method, &params) {
                return Some(error_json(id, -32000, err.message));
            }
            return Some(error_json(
                id,
                -32002,
                "server not initialized: send initialize first",
            ));
        }

        match method {
            "initialize" => {
                self.initialized = true;
                let result = self
                    .init_result
                    .clone()
                    .unwrap_or_else(|| default_init_result(&params));
                Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string())
            }
            "ping" => Some(json!({ "jsonrpc": "2.0", "id": id, "result": {} }).to_string()),
            "tools/list" => {
                let tools: Vec<Value> = AxServer::default()
                    .tools()
                    .into_iter()
                    .filter(|spec| {
                        self.profile != SessionProfile::ReadOnly
                            || spec.risk_tier == RiskTier::ReadOnly
                    })
                    .map(|spec| {
                        let schema = serde_json::from_str::<Value>(&spec.input_schema)
                            .unwrap_or_else(|_| json!({ "type": "object" }));
                        json!({
                            "name": spec.name,
                            "description": spec.description,
                            "inputSchema": schema,
                        })
                    })
                    .collect();
                Some(
                    json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": tools } }).to_string(),
                )
            }
            "resources/list" => {
                Some(self.forward_read_only_op(id, RESOURCE_LIST_POLICY, "resources/list", params))
            }
            "tools/call" => Some(self.handle_tools_call(id, &params)),
            "resources/read" => Some(self.handle_resources_read(id, &params)),
            other => {
                if let Err(err) = self.record_blocked(other, &params) {
                    return Some(error_json(id, -32000, err.message));
                }
                Some(error_json(id, -32601, format!("method not found: {other}")))
            }
        }
    }

    fn handle_tools_call(&mut self, id: Value, params: &Value) -> String {
        let Some(obj) = params.as_object() else {
            return error_json(id, -32602, "invalid params: object expected");
        };
        let Some(name) = obj.get("name").and_then(Value::as_str) else {
            return error_json(id, -32602, "invalid params: missing `name`");
        };
        let arguments = obj.get("arguments").cloned().unwrap_or_else(|| json!({}));

        let Some(risk) = self.gate.risk_of(name) else {
            if let Err(err) = self.record_blocked(name, &arguments) {
                return error_json(id, -32000, err.message);
            }
            return error_json(id, -32604, format!("tool blocked (unregistered): {name}"));
        };

        if self.profile == SessionProfile::ReadOnly && risk != RiskTier::ReadOnly {
            if let Err(err) = self.record_blocked(name, &arguments) {
                return error_json(id, -32000, err.message);
            }
            return error_json(
                id,
                -32604,
                format!("tool blocked by session profile (readonly): {name}"),
            );
        }

        if self.session.is_none() && self.driver_started {
            if let Err(err) = self.record_blocked(name, &arguments) {
                return error_json(id, -32000, err.message);
            }
            return error_json(id, -32000, "driver process already terminated");
        }

        self.tick_ns = self.tick_ns.saturating_add(1_000_000);
        let tick_ns = self.tick_ns;
        let forward_params = json!({
            "name": name,
            "arguments": arguments,
        });
        let target = &self.target;
        let session_slot = &mut self.session;
        let exec_res = self.gate.execute(name, &arguments, None, tick_ns, |_| {
            if session_slot.is_none() {
                let connected = ProtocolSession::connect(target).map_err(|err| {
                    FormaError::InvalidOperation {
                        reason: err.message,
                    }
                })?;
                *session_slot = Some(connected);
            }
            let Some(session) = session_slot.as_mut() else {
                return Err(FormaError::InvalidOperation {
                    reason: "upstream session unavailable".into(),
                });
            };
            let res = session.send_request("tools/call", forward_params);
            match res {
                Ok(val) => Ok(val),
                Err(err) => {
                    if err.code != crate::EXIT_GATE
                        && let Some(mut s) = session_slot.take()
                    {
                        s.shutdown();
                    }
                    Err(FormaError::InvalidOperation {
                        reason: err.message,
                    })
                }
            }
        });
        if let Err(err) = flush_proxy_journal(
            &self.gate,
            self.journal.as_deref(),
            &self.actor,
            &self.session_name,
            &mut self.journal_watermark,
        ) {
            return error_json(id, -32000, err.message);
        }
        match exec_res {
            Ok(outcome) => {
                json!({ "jsonrpc": "2.0", "id": id, "result": outcome.value }).to_string()
            }
            Err(FormaError::HitlApprovalRequired { tool }) => {
                error_json(id, -32604, format!("tool blocked (HITL required): {tool}"))
            }
            Err(err) => error_json(id, -32000, err.to_string()),
        }
    }

    fn handle_resources_read(&mut self, id: Value, params: &Value) -> String {
        let Some(uri) = params.get("uri").and_then(Value::as_str) else {
            return error_json(id, -32602, "invalid params: missing `uri`");
        };
        if !ALLOWED_RESOURCE_URIS.contains(&uri) {
            if let Err(err) = self.record_blocked(RESOURCE_READ_POLICY, params) {
                return error_json(id, -32000, err.message);
            }
            return error_json(id, -32604, format!("resource blocked: {uri}"));
        }
        self.forward_read_only_op(
            id,
            RESOURCE_READ_POLICY,
            "resources/read",
            json!({ "uri": uri }),
        )
    }

    fn forward_read_only_op(
        &mut self,
        id: Value,
        policy: &str,
        method: &str,
        params: Value,
    ) -> String {
        if self.session.is_none() && self.driver_started {
            if let Err(err) = self.record_blocked(policy, &params) {
                return error_json(id, -32000, err.message);
            }
            return error_json(id, -32000, "driver process already terminated");
        }
        self.tick_ns = self.tick_ns.saturating_add(1_000_000);
        let tick_ns = self.tick_ns;
        let target = &self.target;
        let session_slot = &mut self.session;
        let init_result_slot = &mut self.init_result;
        let exec_res = self.gate.execute(policy, &params, None, tick_ns, |_| {
            if session_slot.is_none() {
                let connected = ProtocolSession::connect(target).map_err(|err| {
                    FormaError::InvalidOperation {
                        reason: err.message,
                    }
                })?;
                *init_result_slot = Some(connected.init_result().clone());
                *session_slot = Some(connected);
            }
            let Some(session) = session_slot.as_mut() else {
                return Err(FormaError::InvalidOperation {
                    reason: "upstream session unavailable".into(),
                });
            };
            match session.send_request(method, params.clone()) {
                Ok(val) => Ok(val),
                Err(err) => {
                    if err.code != crate::EXIT_GATE
                        && let Some(mut s) = session_slot.take()
                    {
                        s.shutdown();
                    }
                    Err(FormaError::InvalidOperation {
                        reason: err.message,
                    })
                }
            }
        });
        if let Err(err) = flush_proxy_journal(
            &self.gate,
            self.journal.as_deref(),
            &self.actor,
            &self.session_name,
            &mut self.journal_watermark,
        ) {
            return error_json(id, -32000, err.message);
        }
        match exec_res {
            Ok(outcome) => {
                json!({ "jsonrpc": "2.0", "id": id, "result": outcome.value }).to_string()
            }
            Err(err) => error_json(id, -32000, err.to_string()),
        }
    }
}

fn run_stdio_proxy<R: BufRead, W: Write>(
    target: &AttachTarget,
    profile: SessionProfile,
    journal: Option<Arc<Mutex<AuditJournal>>>,
    reader: R,
    writer: W,
) -> Result<i32, CliError> {
    let mut proxy = ProxySession::open(target.clone(), profile, "stdio", journal)?;
    let mut transport = StdioTransport::new(reader, writer);
    while let Some(line) = transport
        .read_line()
        .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?
    {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(reply) = proxy.handle_json_rpc_line(trimmed) {
            transport
                .write_line(&reply)
                .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
        }
    }
    Ok(EXIT_OK)
}

/// Serve a stdio MCP JSON-RPC session (opens `--audit-dir` for both local and proxy targets).
pub fn run_stdio<R: BufRead, W: Write>(
    config: &McpServeConfig,
    reader: R,
    writer: W,
) -> Result<i32, CliError> {
    let journal = open_journal(&config.audit_dir)?;
    match &config.target {
        AttachTarget::Story { id, driver: None } => {
            let mut live = LiveMcpSession::open(config, id, "stdio", journal)?;
            let res = {
                let mut ctx = AxContext {
                    graph: &live.graph,
                    engine: &mut live.engine,
                    root: live.root,
                    hitl: &mut live.hitl,
                    actions: &mut live.actions,
                };
                let mut transport = StdioTransport::new(reader, writer);
                live.session.serve(&mut ctx, &mut transport)
            };
            res.map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
            Ok(EXIT_OK)
        }
        external => run_stdio_proxy(
            external,
            config.profile.unwrap_or(SessionProfile::Sandbox),
            journal,
            reader,
            writer,
        ),
    }
}

enum McpCommand {
    Rpc {
        body: String,
        reply: SyncSender<Result<String, CliError>>,
    },
    SubscribeSse {
        tx: SyncSender<Vec<u8>>,
        reply: SyncSender<bool>,
    },
    Shutdown,
}

fn spawn_owner_thread(
    config: McpServeConfig,
    journal: Option<Arc<Mutex<AuditJournal>>>,
) -> Result<(Sender<McpCommand>, JoinHandle<()>), CliError> {
    let (cmd_tx, cmd_rx) = mpsc::channel::<McpCommand>();
    let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), CliError>>(1);
    let handle = thread::Builder::new()
        .name("forma-mcp-owner".to_owned())
        .spawn(move || owner_loop(config, journal, cmd_rx, ready_tx))
        .map_err(|e| CliError::new(EXIT_IO, format!("spawn mcp owner thread: {e}")))?;
    match ready_rx.recv() {
        Ok(Ok(())) => Ok((cmd_tx, handle)),
        Ok(Err(err)) => {
            let _ = handle.join();
            Err(err)
        }
        Err(_) => {
            let _ = handle.join();
            Err(CliError::new(
                EXIT_IO,
                "mcp owner thread exited during startup",
            ))
        }
    }
}

fn owner_loop(
    config: McpServeConfig,
    journal: Option<Arc<Mutex<AuditJournal>>>,
    cmd_rx: Receiver<McpCommand>,
    ready_tx: SyncSender<Result<(), CliError>>,
) {
    enum OwnerBackend {
        Local(Box<LiveMcpSession>),
        Proxy(Box<ProxySession>),
    }

    let mut backend = match &config.target {
        AttachTarget::Story { id, driver: None } => {
            match LiveMcpSession::open(&config, id, "http", journal) {
                Ok(s) => OwnerBackend::Local(Box::new(s)),
                Err(err) => {
                    let _ = ready_tx.send(Err(err));
                    return;
                }
            }
        }
        other => match ProxySession::open(
            other.clone(),
            config.profile.unwrap_or(SessionProfile::Sandbox),
            "http",
            journal,
        ) {
            Ok(p) => OwnerBackend::Proxy(Box::new(p)),
            Err(err) => {
                let _ = ready_tx.send(Err(err));
                return;
            }
        },
    };
    let _ = ready_tx.send(Ok(()));

    while let Ok(cmd) = cmd_rx.recv() {
        match cmd {
            McpCommand::Rpc { body, reply } => {
                let out = match &mut backend {
                    OwnerBackend::Local(session) => session.handle_rpc_batch(&body),
                    OwnerBackend::Proxy(proxy) => {
                        let Some(lines) = collect_rpc_lines(&body) else {
                            let _ = reply.send(Ok(error_json(
                                Value::Null,
                                -32600,
                                "too many json-rpc lines",
                            )));
                            continue;
                        };
                        let mut replies = Vec::new();
                        for line in lines {
                            if let Some(r) = proxy.handle_json_rpc_line(line) {
                                replies.push(r);
                            }
                        }
                        if replies.len() == 1 {
                            replies.pop().unwrap_or_default()
                        } else if replies.is_empty() {
                            "{}".to_owned()
                        } else {
                            replies.join("\n")
                        }
                    }
                };
                let _ = reply.send(Ok(out));
            }
            McpCommand::SubscribeSse { tx, reply } => {
                let accepted = match &mut backend {
                    OwnerBackend::Local(session) => session.subscribe_sse(tx),
                    OwnerBackend::Proxy(_) => false,
                };
                let _ = reply.send(accepted);
            }
            McpCommand::Shutdown => break,
        }
    }
}

#[derive(Clone)]
struct HttpGuard {
    token: Arc<String>,
    expected_host: Arc<String>,
}

fn check_guards(
    stream: &mut TcpStream,
    req: &forma_ax::http::HttpRequest,
    guard: &HttpGuard,
) -> bool {
    match forma_ax::http::validate_http_request(req, &guard.token, &guard.expected_host) {
        Ok(()) => true,
        Err((code, msg)) => {
            let status = match code {
                401 => "401 Unauthorized",
                403 => "403 Forbidden",
                _ => "400 Bad Request",
            };
            let body = json!({ "error": msg }).to_string();
            reply(stream, status, body.as_bytes());
            false
        }
    }
}

fn serve_connection(mut stream: TcpStream, owner: &Sender<McpCommand>, guard: &HttpGuard) {
    let deadline = Instant::now() + HTTP_IO_TIMEOUT;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            reply(
                &mut stream,
                "408 Request Timeout",
                br#"{"error":"request timeout"}"#,
            );
            return;
        }
        let _ = stream.set_read_timeout(Some(remaining));
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > MAX_HTTP_REQUEST_BYTES {
                    reply(
                        &mut stream,
                        "413 Payload Too Large",
                        br#"{"error":"request too large"}"#,
                    );
                    return;
                }
                if matches!(forma_ax::http::parse_request(&buf), Ok(Some(_)) | Err(_)) {
                    break;
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                reply(
                    &mut stream,
                    "408 Request Timeout",
                    br#"{"error":"request timeout"}"#,
                );
                return;
            }
            Err(_) => return,
        }
    }
    let Some((request, _)) = forma_ax::http::parse_request(&buf).ok().flatten() else {
        reply(
            &mut stream,
            "400 Bad Request",
            br#"{"error":"invalid http request"}"#,
        );
        return;
    };
    let path = request
        .path
        .split_once('?')
        .map_or(request.path.as_str(), |(base, _)| base);

    if request.method == "GET" && path == "/events" {
        if !check_guards(&mut stream, &request, guard) {
            return;
        }
        let (sse_tx, sse_rx) = mpsc::sync_channel::<Vec<u8>>(SSE_CHANNEL_CAP);
        let (ack_tx, ack_rx) = mpsc::sync_channel::<bool>(1);
        if owner
            .send(McpCommand::SubscribeSse {
                tx: sse_tx,
                reply: ack_tx,
            })
            .is_err()
        {
            reply(
                &mut stream,
                "503 Service Unavailable",
                br#"{"error":"session shutting down"}"#,
            );
            return;
        }
        if ack_rx.recv().unwrap_or(false) {
            if stream.write_all(&forma_ax::http::sse_headers()).is_err() || stream.flush().is_err()
            {
                let _ = stream.shutdown(Shutdown::Both);
                return;
            }
            while let Ok(frame) = sse_rx.recv() {
                if stream.write_all(&frame).is_err() || stream.flush().is_err() {
                    break;
                }
            }
            let _ = stream.shutdown(Shutdown::Both);
        } else {
            reply(
                &mut stream,
                "503 Service Unavailable",
                br#"{"error":"too many sse clients or unsupported target"}"#,
            );
        }
        return;
    }

    if request.method != "POST" {
        reply(
            &mut stream,
            "405 Method Not Allowed",
            br#"{"error":"POST or GET /events only"}"#,
        );
        return;
    }
    if !check_guards(&mut stream, &request, guard) {
        return;
    }
    let Ok(body) = String::from_utf8(request.body) else {
        reply(
            &mut stream,
            "400 Bad Request",
            br#"{"error":"body must be UTF-8"}"#,
        );
        return;
    };
    if collect_rpc_lines(&body).is_none() {
        reply(
            &mut stream,
            "413 Payload Too Large",
            br#"{"error":"too many json-rpc lines"}"#,
        );
        return;
    }
    let (reply_tx, reply_rx) = mpsc::sync_channel::<Result<String, CliError>>(1);
    if owner
        .send(McpCommand::Rpc {
            body,
            reply: reply_tx,
        })
        .is_err()
    {
        reply(
            &mut stream,
            "503 Service Unavailable",
            br#"{"error":"session unavailable"}"#,
        );
        return;
    }
    match reply_rx.recv() {
        Ok(Ok(out)) => reply(&mut stream, "200 OK", out.as_bytes()),
        _ => reply(
            &mut stream,
            "500 Internal Server Error",
            br#"{"error":"mcp session failure"}"#,
        ),
    }
}

fn reply(stream: &mut TcpStream, status: &str, body: &[u8]) {
    let _ = stream.write_all(&forma_ax::http::response(status, body));
    let _ = stream.shutdown(Shutdown::Both);
}

/// Running loopback HTTP MCP server handle; shuts down cleanly on drop.
pub struct HttpServerHandle {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    owner_tx: Sender<McpCommand>,
    accept_thread: Option<JoinHandle<()>>,
    owner_thread: Option<JoinHandle<()>>,
}

impl HttpServerHandle {
    /// Bound loopback socket address.
    #[must_use]
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }
}

impl Drop for HttpServerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.owner_tx.send(McpCommand::Shutdown);
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.owner_thread.take() {
            let _ = handle.join();
        }
    }
}

struct ActiveConnGuard(Arc<AtomicUsize>);

impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Start a persistent loopback HTTP + SSE MCP server with a single owner thread.
pub fn start_http_server(
    config: &McpServeConfig,
    token: String,
) -> Result<HttpServerHandle, CliError> {
    if token.trim().is_empty() {
        return Err(CliError::new(EXIT_AUTH, "bearer token must not be empty"));
    }
    let bind_addr = validate_http_bind(&config.http_addr)?;
    let listener = TcpListener::bind(bind_addr)
        .map_err(|e| CliError::new(EXIT_IO, format!("bind {bind_addr}: {e}")))?;
    let addr = listener
        .local_addr()
        .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;

    let journal = open_journal(&config.audit_dir)?;
    let (owner_tx, owner_thread) = spawn_owner_thread(config.clone(), journal)?;
    let expected_host = if addr.ip().is_ipv6() {
        format!("[{}]:{}", addr.ip(), addr.port())
    } else {
        format!("{}:{}", addr.ip(), addr.port())
    };
    let guard = HttpGuard {
        token: Arc::new(token),
        expected_host: Arc::new(expected_host),
    };
    let stop = Arc::new(AtomicBool::new(false));
    let active = Arc::new(AtomicUsize::new(0));
    let stop_accept = Arc::clone(&stop);
    let tx_accept = owner_tx.clone();
    let accept_thread = thread::Builder::new()
        .name("forma-mcp-http".to_owned())
        .spawn(move || {
            while !stop_accept.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        if active.load(Ordering::SeqCst) >= MAX_HTTP_CONNS {
                            reply(
                                &mut stream,
                                "503 Service Unavailable",
                                br#"{"error":"too many connections"}"#,
                            );
                            continue;
                        }
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(HTTP_IO_TIMEOUT));
                        let _ = stream.set_write_timeout(Some(HTTP_IO_TIMEOUT));
                        active.fetch_add(1, Ordering::SeqCst);
                        let conn_guard = ActiveConnGuard(Arc::clone(&active));
                        let g = guard.clone();
                        let tx = tx_accept.clone();
                        let _ = thread::spawn(move || {
                            let _guard = conn_guard;
                            serve_connection(stream, &tx, &g);
                        });
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(ACCEPT_POLL_INTERVAL);
                    }
                    Err(_) => break,
                }
            }
        })
        .map_err(|e| CliError::new(EXIT_IO, format!("spawn mcp accept thread: {e}")))?;

    Ok(HttpServerHandle {
        addr,
        stop,
        owner_tx,
        accept_thread: Some(accept_thread),
        owner_thread: Some(owner_thread),
    })
}

/// Resolve the Bearer token from `--token-env` and run the loopback HTTP + SSE MCP server.
pub fn run_http(config: &McpServeConfig) -> Result<i32, CliError> {
    let var_name = config.token_env.as_deref().ok_or_else(|| {
        CliError::new(
            EXIT_USAGE,
            "--transport http requires --token-env <ENV_VAR>",
        )
    })?;
    let token = std::env::var(var_name).map_err(|_| {
        CliError::new(
            EXIT_AUTH,
            format!("bearer token env var `{var_name}` is unset"),
        )
    })?;
    let handle = start_http_server(config, token)?;
    if let Some(accept) = handle.accept_thread.as_ref() {
        while !accept.is_finished() {
            thread::sleep(Duration::from_millis(100));
        }
    }
    drop(handle);
    Ok(EXIT_OK)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn unique_temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "forma-mcp-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn stdio_answers_initialize_and_inspect() {
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"forma/inspect_tree\",\"arguments\":{}}}\n"
        );
        let mut out = Vec::new();
        let code = run_stdio(
            &McpServeConfig::default(),
            std::io::Cursor::new(input),
            &mut out,
        )
        .unwrap();
        assert_eq!(code, EXIT_OK);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("\"id\":1"), "{text}");
        assert!(text.contains("Item 1"), "{text}");
    }

    #[test]
    fn http_requires_token_env_and_guards_requests() {
        let err = run_http(&McpServeConfig {
            transport: McpTransportKind::Http,
            ..McpServeConfig::default()
        })
        .unwrap_err();
        assert_eq!(err.code, EXIT_USAGE);

        let cfg = McpServeConfig {
            transport: McpTransportKind::Http,
            http_addr: "127.0.0.1:0".into(),
            ..McpServeConfig::default()
        };
        let handle = start_http_server(&cfg, "secret".into()).unwrap();
        let addr = handle.local_addr();
        let host = format!("{}:{}", addr.ip(), addr.port());
        let mut s = TcpStream::connect(addr).unwrap();
        let body = "{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"initialize\",\"params\":{}}\n";
        let req = format!(
            "POST / HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer secret\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        let _ = s.read_to_string(&mut resp);
        assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
        assert!(resp.contains("\"id\":7"), "{resp}");
    }

    #[test]
    fn readonly_profile_blocks_mutation_tool() {
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"dispatch_input\"}}\n"
        );
        let mut out = Vec::new();
        run_stdio(
            &McpServeConfig {
                profile: Some(SessionProfile::ReadOnly),
                ..McpServeConfig::default()
            },
            std::io::Cursor::new(input),
            &mut out,
        )
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("blocked by session profile"), "{text}");
    }

    #[test]
    fn http_mcp_persists_state_across_sequential_posts_and_rejects_non_loopback() {
        let err = validate_http_bind("0.0.0.0:9345").unwrap_err();
        assert_eq!(err.code, EXIT_USAGE);

        let cfg = McpServeConfig {
            transport: McpTransportKind::Http,
            profile: Some(SessionProfile::Sandbox),
            http_addr: "127.0.0.1:0".into(),
            target: AttachTarget::Story {
                id: "list".into(),
                driver: None,
            },
            ..McpServeConfig::default()
        };
        let handle = start_http_server(&cfg, "persist-secret".into()).unwrap();
        let addr = handle.local_addr();
        let host = format!("{}:{}", addr.ip(), addr.port());

        let send = |auth: Option<&str>, body: &str| -> (u16, String) {
            let mut s = TcpStream::connect(addr).unwrap();
            let auth_line = auth
                .map(|t| format!("Authorization: Bearer {t}\r\n"))
                .unwrap_or_default();
            let req = format!(
                "POST /mcp HTTP/1.1\r\nHost: {host}\r\n{auth_line}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            s.write_all(req.as_bytes()).unwrap();
            let mut resp = String::new();
            let _ = s.read_to_string(&mut resp);
            let (head, body_out) = resp.split_once("\r\n\r\n").unwrap();
            let code = head
                .lines()
                .next()
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap()
                .parse::<u16>()
                .unwrap();
            (code, body_out.to_owned())
        };

        let (unauth_code, _) = send(
            None,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        );
        assert_eq!(unauth_code, 401);

        let (init_code, _) = send(
            Some("persist-secret"),
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        );
        assert_eq!(init_code, 200);

        let (insp_code, insp_body) = send(
            Some("persist-secret"),
            r#"{"jsonrpc":"2.0","id":2,"method":"resources/read","params":{"uri":"forma://tree/compact"}}"#,
        );
        assert_eq!(insp_code, 200);
        assert!(insp_body.contains("Item 1"), "{insp_body}");

        let target_eid = insp_body
            .split("Item 1")
            .next()
            .and_then(|prefix| prefix.rfind("@e"))
            .and_then(|idx| {
                insp_body[idx..]
                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '@')
                    .next()
            })
            .unwrap()
            .to_owned();

        let patch = format!(
            r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"forma/patch_nodes","arguments":{{"patches":[{{"target":"{target_eid}","state":"checked"}}]}}}}}}"#
        );
        let (patch_code, patch_body) = send(Some("persist-secret"), &patch);
        assert_eq!(patch_code, 200);
        assert!(!patch_body.contains("\"isError\":true"), "{patch_body}");

        let (read_code, read_body) = send(
            Some("persist-secret"),
            r#"{"jsonrpc":"2.0","id":4,"method":"resources/read","params":{"uri":"forma://tree/compact"}}"#,
        );
        assert_eq!(read_code, 200);
        assert!(read_body.contains("checked"), "{read_body}");
        drop(handle);
    }

    #[test]
    fn http_sse_events_streams_semantics_diff_after_mutation() {
        let cfg = McpServeConfig {
            transport: McpTransportKind::Http,
            profile: Some(SessionProfile::Sandbox),
            http_addr: "127.0.0.1:0".into(),
            target: AttachTarget::Story {
                id: "list".into(),
                driver: None,
            },
            ..McpServeConfig::default()
        };
        let handle = start_http_server(&cfg, "sse-secret".into()).unwrap();
        let addr = handle.local_addr();
        let host = format!("{}:{}", addr.ip(), addr.port());

        let mut sse = TcpStream::connect(addr).unwrap();
        sse.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let get = format!(
            "GET /events HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer sse-secret\r\n\r\n"
        );
        sse.write_all(get.as_bytes()).unwrap();
        let mut header_buf = [0u8; 256];
        let n = sse.read(&mut header_buf).unwrap();
        let headers = String::from_utf8_lossy(&header_buf[..n]);
        assert!(headers.starts_with("HTTP/1.1 200"), "{headers}");
        assert!(headers.contains("text/event-stream"), "{headers}");

        let mut init_post = TcpStream::connect(addr).unwrap();
        let init_body = r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{}}"#;
        let init_req = format!(
            "POST /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer sse-secret\r\nContent-Length: {}\r\n\r\n{init_body}",
            init_body.len()
        );
        init_post.write_all(init_req.as_bytes()).unwrap();
        let mut init_resp = String::new();
        init_post.read_to_string(&mut init_resp).unwrap();
        assert!(init_resp.starts_with("HTTP/1.1 200"), "{init_resp}");

        let mut post = TcpStream::connect(addr).unwrap();
        let insp_body = r#"{"jsonrpc":"2.0","id":1,"method":"resources/read","params":{"uri":"forma://tree/compact"}}"#;
        let insp_req = format!(
            "POST /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer sse-secret\r\nContent-Length: {}\r\n\r\n{insp_body}",
            insp_body.len()
        );
        post.write_all(insp_req.as_bytes()).unwrap();
        let mut insp_resp = String::new();
        post.read_to_string(&mut insp_resp).unwrap();
        let target_eid = insp_resp
            .split("Item 1")
            .next()
            .and_then(|prefix| prefix.rfind("@e"))
            .and_then(|idx| {
                insp_resp[idx..]
                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '@')
                    .next()
            })
            .unwrap()
            .to_owned();

        let mut post2 = TcpStream::connect(addr).unwrap();
        let patch = format!(
            r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"forma/patch_nodes","arguments":{{"patches":[{{"target":"{target_eid}","state":"checked"}}]}}}}}}"#
        );
        let patch_req = format!(
            "POST /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer sse-secret\r\nContent-Length: {}\r\n\r\n{patch}",
            patch.len()
        );
        post2.write_all(patch_req.as_bytes()).unwrap();
        let mut patch_resp = String::new();
        post2.read_to_string(&mut patch_resp).unwrap();
        assert!(!patch_resp.contains("\"isError\":true"), "{patch_resp}");

        let mut event_buf = [0u8; 1024];
        let en = sse.read(&mut event_buf).unwrap();
        let event_text = String::from_utf8_lossy(&event_buf[..en]);
        assert!(event_text.contains("event: semantics_diff"), "{event_text}");
        assert!(event_text.contains("checked"), "{event_text}");
    }

    #[test]
    fn forma_tree_diff_requires_initialize_and_is_journaled() {
        let dir = unique_temp_dir("diff-journal");
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = McpServeConfig {
            profile: Some(SessionProfile::Sandbox),
            target: AttachTarget::Story {
                id: "list".into(),
                driver: None,
            },
            audit_dir: Some(dir.clone()),
            ..McpServeConfig::default()
        };
        let journal = open_journal(&cfg.audit_dir).unwrap();
        let mut live = LiveMcpSession::open(&cfg, "list", "http", journal).unwrap();

        let uninit = live.handle_rpc_batch(
            r#"{"jsonrpc":"2.0","id":1,"method":"resources/read","params":{"uri":"forma://tree/diff"}}"#,
        );
        assert!(uninit.contains("-32002"), "{uninit}");

        let _ =
            live.handle_rpc_batch(r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{}}"#);
        let insp = live.handle_rpc_batch(
            r#"{"jsonrpc":"2.0","id":3,"method":"resources/read","params":{"uri":"forma://tree/compact"}}"#,
        );
        let target_eid = insp
            .split("Item 1")
            .next()
            .and_then(|prefix| prefix.rfind("@e"))
            .and_then(|idx| {
                insp[idx..]
                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '@')
                    .next()
            })
            .unwrap()
            .to_owned();
        let patch = format!(
            r#"{{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{{"name":"forma/patch_nodes","arguments":{{"patches":[{{"target":"{target_eid}","state":"checked"}}]}}}}}}"#
        );
        let patch_resp = live.handle_rpc_batch(&patch);
        assert!(!patch_resp.contains("\"isError\":true"), "{patch_resp}");

        let diff_resp = live.handle_rpc_batch(
            r#"{"jsonrpc":"2.0","id":5,"method":"resources/read","params":{"uri":"forma://tree/diff"}}"#,
        );
        assert!(diff_resp.contains("checked"), "{diff_resp}");

        let report = forma_ax::journal::verify_dir(&dir);
        assert!(report.first_break.is_none(), "{report:?}");
        assert!(report.records >= 1, "{report:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn proxy_enforces_initialize_blocks_readonly_and_unknown_and_journals_calls() {
        let dir = unique_temp_dir("proxy-journal");
        let _ = std::fs::remove_dir_all(&dir);
        let script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"id":1'*)
      printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26","serverInfo":{"name":"mock"}}}\n'
      ;;
    *'"id":2'*)
      printf '{"jsonrpc":"2.0","id":2,"result":{"contents":[{"uri":"forma://tree/compact","mimeType":"text/plain","text":"@e1 button Save"}]}}\n'
      ;;
    *'"id":3'*)
      printf '{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"@e1 button Save"}],"isError":false}}\n'
      ;;
    *'"id":4'*)
      printf '{"jsonrpc":"2.0","id":4,"result":{"resources":[{"uri":"forma://tree/compact"}]}}\n'
      ;;
  esac
done
"#;
        let target = AttachTarget::HeadlessDriver {
            binary: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), script.into()],
        };
        let journal = open_journal(&Some(dir.clone())).unwrap();
        let mut proxy =
            ProxySession::open(target, SessionProfile::ReadOnly, "stdio", journal).unwrap();

        // `notifications/initialized` marks the proxy session initialized per MCP spec.
        assert!(
            proxy
                .handle_json_rpc_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
                .is_none()
        );
        let ping_after_notify = proxy
            .handle_json_rpc_line(r#"{"jsonrpc":"2.0","id":9,"method":"ping","params":{}}"#)
            .unwrap();
        let ping_json: Value = serde_json::from_str(&ping_after_notify).unwrap();
        assert!(ping_json.get("result").is_some(), "{ping_after_notify}");
        proxy.initialized = false;

        // Calls before `initialize` fail with -32002.
        let pre_init = proxy
            .handle_json_rpc_line(
                r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"forma/inspect_tree","arguments":{}}}"#,
            )
            .unwrap();
        let pre_json: Value = serde_json::from_str(&pre_init).unwrap();
        assert_eq!(pre_json["error"]["code"], -32002, "{pre_init}");

        // `initialize` completes handshake.
        let init_reply = proxy
            .handle_json_rpc_line(r#"{"jsonrpc":"2.0","id":11,"method":"initialize","params":{}}"#)
            .unwrap();
        let init_json: Value = serde_json::from_str(&init_reply).unwrap();
        assert_eq!(init_json["result"]["protocolVersion"], "2025-03-26");

        // Unknown methods return -32601.
        let unknown_method = proxy
            .handle_json_rpc_line(
                r#"{"jsonrpc":"2.0","id":12,"method":"bogus/method","params":{}}"#,
            )
            .unwrap();
        let unknown_json: Value = serde_json::from_str(&unknown_method).unwrap();
        assert_eq!(unknown_json["error"]["code"], -32601, "{unknown_method}");

        // Blocked mutating/destructive/unknown tools return -32604 without hitting upstream.
        for (id, tool) in [
            (13, "forma/patch_nodes"),
            (14, "forma/invoke_agent_action"),
            (15, "forma/dispatch_input"),
            (16, "forma/unknown_tool"),
        ] {
            let req = format!(
                r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"{tool}","arguments":{{}}}}}}"#
            );
            let reply = proxy.handle_json_rpc_line(&req).unwrap();
            let parsed: Value = serde_json::from_str(&reply).unwrap();
            assert_eq!(parsed["error"]["code"], -32604, "{tool}: {reply}");
        }

        // Unknown resource URI is blocked with -32604.
        let bad_res = proxy
            .handle_json_rpc_line(
                r#"{"jsonrpc":"2.0","id":17,"method":"resources/read","params":{"uri":"forma://secret"}}"#,
            )
            .unwrap();
        let bad_res_json: Value = serde_json::from_str(&bad_res).unwrap();
        assert_eq!(bad_res_json["error"]["code"], -32604, "{bad_res}");

        // Allowed resource read and read-only tool call reach upstream and succeed.
        let res_reply = proxy
            .handle_json_rpc_line(
                r#"{"jsonrpc":"2.0","id":18,"method":"resources/read","params":{"uri":"forma://tree/compact"}}"#,
            )
            .unwrap();
        let res_json: Value = serde_json::from_str(&res_reply).unwrap();
        assert_eq!(res_json["result"]["contents"][0]["text"], "@e1 button Save");

        let tool_reply = proxy
            .handle_json_rpc_line(
                r#"{"jsonrpc":"2.0","id":19,"method":"tools/call","params":{"name":"forma/inspect_tree","arguments":{}}}"#,
            )
            .unwrap();
        let tool_json: Value = serde_json::from_str(&tool_reply).unwrap();
        assert_eq!(tool_json["result"]["isError"], false);

        // `resources/list` routes through GovernanceGate and AuditJournal.
        let list_reply = proxy
            .handle_json_rpc_line(
                r#"{"jsonrpc":"2.0","id":20,"method":"resources/list","params":{}}"#,
            )
            .unwrap();
        let list_json: Value = serde_json::from_str(&list_reply).unwrap();
        assert_eq!(
            list_json["result"]["resources"][0]["uri"], "forma://tree/compact",
            "{list_reply}"
        );

        // Once terminated, ProxySession must fail closed and still record audit.
        proxy.session = None;
        let dead_reply = proxy
            .handle_json_rpc_line(
                r#"{"jsonrpc":"2.0","id":21,"method":"tools/call","params":{"name":"forma/inspect_tree","arguments":{}}}"#,
            )
            .unwrap();
        assert!(dead_reply.contains("already terminated"), "{dead_reply}");

        // Verify AuditJournal hash chain captured BOTH allowed and blocked calls.
        let report = forma_ax::journal::verify_dir(&dir);
        assert!(report.first_break.is_none(), "{report:?}");
        assert!(
            report.records >= 10,
            "expected >=10 sealed entries, got {report:?}"
        );
        let entries_text = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| std::fs::read_to_string(e.path()).unwrap())
            .collect::<String>();
        assert!(
            entries_text.contains("\"verdict\":\"allowed\""),
            "{entries_text}"
        );
        assert!(
            entries_text.contains("\"verdict\":\"blocked\""),
            "{entries_text}"
        );
        assert!(entries_text.contains("forma/patch_nodes"), "{entries_text}");
        assert!(
            entries_text.contains("forma/inspect_tree"),
            "{entries_text}"
        );
        assert!(entries_text.contains("resources/list"), "{entries_text}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn stdio_and_http_proxy_both_open_and_seal_audit_journal() {
        let script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"id":1'*)
      printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26"}}\n'
      ;;
    *'"id":2'*)
      printf '{"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"ok"}],"isError":false}}\n'
      ;;
  esac
done
"#;
        let target = AttachTarget::HeadlessDriver {
            binary: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), script.into()],
        };

        // 1. stdio proxy honors --audit-dir.
        let stdio_dir = unique_temp_dir("stdio-proxy-audit");
        let _ = std::fs::remove_dir_all(&stdio_dir);
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"forma/inspect_tree\",\"arguments\":{}}}\n"
        );
        let mut out = Vec::new();
        run_stdio(
            &McpServeConfig {
                profile: Some(SessionProfile::ReadOnly),
                transport: McpTransportKind::Stdio,
                target: target.clone(),
                audit_dir: Some(stdio_dir.clone()),
                ..McpServeConfig::default()
            },
            std::io::Cursor::new(input),
            &mut out,
        )
        .unwrap();
        let stdio_report = forma_ax::journal::verify_dir(&stdio_dir);
        assert!(stdio_report.first_break.is_none(), "{stdio_report:?}");
        assert_eq!(stdio_report.records, 1, "{stdio_report:?}");
        let _ = std::fs::remove_dir_all(&stdio_dir);

        // 2. HTTP proxy honors --audit-dir.
        let http_dir = unique_temp_dir("http-proxy-audit");
        let _ = std::fs::remove_dir_all(&http_dir);
        let cfg = McpServeConfig {
            profile: Some(SessionProfile::ReadOnly),
            transport: McpTransportKind::Http,
            http_addr: "127.0.0.1:0".into(),
            target,
            audit_dir: Some(http_dir.clone()),
            ..McpServeConfig::default()
        };
        let handle = start_http_server(&cfg, "proxy-secret".into()).unwrap();
        let addr = handle.local_addr();
        let host = format!("{}:{}", addr.ip(), addr.port());
        let post = |body: &str| {
            let mut s = TcpStream::connect(addr).unwrap();
            let req = format!(
                "POST /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer proxy-secret\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            s.write_all(req.as_bytes()).unwrap();
            let mut resp = String::new();
            let _ = s.read_to_string(&mut resp);
            resp
        };
        let _ = post(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
        let blocked = post(
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"forma/patch_nodes","arguments":{}}}"#,
        );
        assert!(blocked.contains("-32604"), "{blocked}");
        drop(handle);

        let http_report = forma_ax::journal::verify_dir(&http_dir);
        assert!(http_report.first_break.is_none(), "{http_report:?}");
        assert_eq!(http_report.records, 1, "{http_report:?}");
        let _ = std::fs::remove_dir_all(&http_dir);
    }

    #[test]
    fn live_mcp_session_throttles_sse_without_dropping_intermediate_diff() {
        let cfg = McpServeConfig {
            profile: Some(SessionProfile::Sandbox),
            target: AttachTarget::Story {
                id: "list".into(),
                driver: None,
            },
            ..McpServeConfig::default()
        };
        let mut live = LiveMcpSession::open(&cfg, "list", "http", None).unwrap();
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(8);
        assert!(live.subscribe_sse(tx));

        let _ =
            live.handle_rpc_batch(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
        let insp = live.handle_rpc_batch(
            r#"{"jsonrpc":"2.0","id":2,"method":"resources/read","params":{"uri":"forma://tree/compact"}}"#,
        );
        let target_eid = insp
            .split("Item 1")
            .next()
            .and_then(|prefix| prefix.rfind("@e"))
            .and_then(|idx| {
                insp[idx..]
                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '@')
                    .next()
            })
            .unwrap()
            .to_owned();

        // First mutation emits immediately (`last_sse_emit_ns` was None).
        let patch_checked = format!(
            r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"forma/patch_nodes","arguments":{{"patches":[{{"target":"{target_eid}","state":"checked"}}]}}}}}}"#
        );
        let _ = live.handle_rpc_batch(&patch_checked);
        let first_frame = String::from_utf8(rx.try_recv().unwrap()).unwrap();
        assert!(first_frame.contains("checked"), "{first_frame}");
        assert_eq!(live.semantics_gen, 1);

        // Second mutation immediately after must be coalesced without advancing projector.
        let patch_disabled = format!(
            r#"{{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{{"name":"forma/patch_nodes","arguments":{{"patches":[{{"target":"{target_eid}","state":"disabled"}}]}}}}}}"#
        );
        let _ = live.handle_rpc_batch(&patch_disabled);
        assert!(rx.try_recv().is_err(), "second diff should be throttled");
        assert_eq!(live.semantics_gen, 1);

        // Once the throttle window elapses, the deferred mutation MUST still emit.
        live.last_sse_emit_ns = Some(0);
        if let Some(earlier) = live.started.checked_sub(Duration::from_nanos(
            forma_ax::SSE_MIN_INTERVAL_NS + 1_000_000,
        )) {
            live.started = earlier;
        }
        live.emit_semantics_diff_if_changed();
        let second_frame = String::from_utf8(rx.try_recv().unwrap()).unwrap();
        assert!(second_frame.contains("disabled"), "{second_frame}");
        assert_eq!(live.semantics_gen, 2);
    }

    #[test]
    fn http_server_rejects_rpc_batch_exceeding_line_limit_with_413() {
        let cfg = McpServeConfig {
            profile: Some(SessionProfile::ReadOnly),
            transport: McpTransportKind::Http,
            http_addr: "127.0.0.1:0".into(),
            target: AttachTarget::Story {
                id: "list".into(),
                driver: None,
            },
            ..McpServeConfig::default()
        };
        let handle = start_http_server(&cfg, "batch-secret".into()).unwrap();
        let addr = handle.local_addr();
        let host = format!("{}:{}", addr.ip(), addr.port());
        let too_many_lines = (0..=MAX_RPC_LINES_PER_BODY)
            .map(|i| format!(r#"{{"jsonrpc":"2.0","id":{i},"method":"ping"}}"#))
            .collect::<Vec<_>>()
            .join("\n");
        let mut s = TcpStream::connect(addr).unwrap();
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer batch-secret\r\nContent-Length: {}\r\n\r\n{too_many_lines}",
            too_many_lines.len()
        );
        s.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        let _ = s.read_to_string(&mut resp);
        assert!(
            resp.starts_with("HTTP/1.1 413 Payload Too Large"),
            "expected 413 for >{MAX_RPC_LINES_PER_BODY} lines, got {resp}"
        );
        drop(handle);
    }
}
