//! `forma mcp serve`: stdio / stateful loopback HTTP + SSE JSON-RPC MCP server (`SPEC-01-R3.5`).
//!
//! Pins the `!Send`/`!Sync` `LiveMcpSession` onto a single dedicated owner thread so HTTP
//! state persists across sequential POSTs and semantic diffs fan out over `GET /events` SSE.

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
    AuditJournal, AxContext, AxServer, GovernedSession, SessionProfile, StdioTransport,
};
use forma_kernel::{HitlLedger, NodeId, ReactiveGraph};
use forma_layout::Size;
use forma_runtime::FrameEngine;
use serde_json::{Value, json};

use crate::attach::{AttachTarget, PersistentDriver, UI_STATE_BOUNDARY, send_protocol_op};
use crate::inspect::{DEFAULT_STORY, VIEWPORT_H, VIEWPORT_W, build_story_on};
use crate::{CliError, EXIT_AUTH, EXIT_IO, EXIT_OK, EXIT_USAGE};

/// Default loopback HTTP bind address.
pub const HTTP_DEFAULT_ADDR: &str = "127.0.0.1:9345";
const HTTP_BODY_LIMIT: usize = 1024 * 1024;
const HTTP_IO_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_HTTP_CONNS: usize = 16;
const MAX_SSE_SUBSCRIBERS: usize = 8;
const SSE_CHANNEL_CAP: usize = 64;
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(20);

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

/// `!Send`/`!Sync` persistent MCP session pinned to a single owner thread.
struct LiveMcpSession {
    graph: ReactiveGraph,
    engine: FrameEngine,
    root: NodeId,
    hitl: HitlLedger,
    actions: forma_ax::UiActionRegistry,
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
            hitl: HitlLedger::default(),
            actions: forma_ax::UiActionRegistry::new(),
            session,
            projector,
            semantics_gen: 0,
            started: Instant::now(),
            last_sse_emit_ns: None,
            sse_subscribers: Vec::new(),
        })
    }

    fn handle_rpc_batch(&mut self, body: &str) -> String {
        let mut replies = Vec::new();
        for line in body.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let mut ctx = AxContext {
                graph: &self.graph,
                engine: &mut self.engine,
                root: self.root,
                hitl: &mut self.hitl,
                actions: &mut self.actions,
            };
            if let Some(reply) = self.session.handle_request(&mut ctx, line) {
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

        let now_ns = self.started.elapsed().as_nanos() as u64;
        if let Some(last_ns) = self.last_sse_emit_ns
            && now_ns.saturating_sub(last_ns) < forma_ax::SSE_MIN_INTERVAL_NS
        {
            return;
        }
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

const READONLY_PROXY_TOOLS: &[&str] = &[
    forma_ax::TOOL_INSPECT_TREE,
    forma_ax::TOOL_INSPECT_NODE,
    forma_ax::TOOL_QUERY_TELEMETRY,
    forma_ax::TOOL_CAPTURE_FRAME,
    forma_ax::TOOL_AUDIT_ERGONOMICS,
    forma_ax::TOOL_ESCALATE_TO_HUMAN,
];

const READONLY_PROXY_METHODS: &[&str] = &[
    "tools/list",
    "resources/list",
    "resources/templates/list",
    "resources/subscribe",
    "resources/unsubscribe",
    "ping",
    "hello",
    "inspect",
    "inspect_node",
    "diff_since",
    "audit",
    "capture",
    "commands.list",
];

struct ProxySession {
    target: AttachTarget,
    profile: SessionProfile,
    driver: Option<PersistentDriver>,
}

impl ProxySession {
    fn open(target: AttachTarget, profile: SessionProfile) -> Result<Self, CliError> {
        let driver = match &target {
            AttachTarget::HeadlessDriver { binary, args } => {
                Some(PersistentDriver::spawn(binary, args)?)
            }
            AttachTarget::Story {
                id,
                driver: Some(binary),
            } => {
                let args = vec!["--story".to_owned(), id.clone()];
                Some(PersistentDriver::spawn(binary, &args)?)
            }
            AttachTarget::UnixSocket { .. }
            | AttachTarget::LoopbackTcp { .. }
            | AttachTarget::Story { driver: None, .. } => None,
        };
        Ok(Self {
            target,
            profile,
            driver,
        })
    }

    fn send_op(&mut self, op: &str, params: Value) -> Result<Value, CliError> {
        if let Some(driver) = self.driver.as_mut() {
            let result = driver.send_op(op, params);
            if let Err(ref err) = result
                && err.code != crate::EXIT_GATE
            {
                driver.kill_and_wait();
                self.driver = None;
            }
            return result;
        }
        match &self.target {
            AttachTarget::HeadlessDriver { .. }
            | AttachTarget::Story {
                driver: Some(_), ..
            } => Err(CliError::new(EXIT_IO, "driver process already terminated")),
            AttachTarget::UnixSocket { .. }
            | AttachTarget::LoopbackTcp { .. }
            | AttachTarget::Story { driver: None, .. } => {
                send_protocol_op(&self.target, op, params)
            }
        }
    }

    fn handle_json_rpc_line(&mut self, line: &str) -> Option<String> {
        let req: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(err) => {
                return Some(
                    json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32700, "message": format!("parse error: {err}") },
                    })
                    .to_string(),
                );
            }
        };
        // JSON-RPC notifications omit `id` and must not receive a response frame.
        let id = req.get("id")?.clone();
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
        let (op, op_params, resource_uri) = match method {
            "initialize" => ("hello", json!({}), None),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                if self.profile == SessionProfile::ReadOnly && !READONLY_PROXY_TOOLS.contains(&name)
                {
                    return Some(
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": {
                                "code": -32000,
                                "message": format!("tool blocked by session profile (readonly): {name}"),
                            },
                        })
                        .to_string(),
                    );
                }
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let mapped = match name {
                    forma_ax::TOOL_INSPECT_TREE => "inspect",
                    forma_ax::TOOL_INSPECT_NODE => "inspect_node",
                    forma_ax::TOOL_AUDIT_ERGONOMICS => "audit",
                    forma_ax::TOOL_CAPTURE_FRAME => "capture",
                    forma_ax::TOOL_INVOKE_AGENT_ACTION => "commands.invoke",
                    forma_ax::TOOL_SET_ADAPTIVE_ENV => "env.set",
                    other => other,
                };
                (mapped, args, None)
            }
            "resources/read" => {
                let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
                let (mapped, args) = match uri {
                    "forma://tree/compact" => ("inspect", json!({})),
                    "forma://tree/diff" => ("diff_since", json!({ "semantics_gen": 0 })),
                    "forma://commands" => ("commands.list", json!({})),
                    other => ("resources/read", json!({ "uri": other })),
                };
                (mapped, args, Some(uri.to_owned()))
            }
            other => {
                if self.profile == SessionProfile::ReadOnly
                    && !READONLY_PROXY_METHODS.contains(&other)
                {
                    return Some(
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": {
                                "code": -32000,
                                "message": format!("method blocked by session profile (readonly): {other}"),
                            },
                        })
                        .to_string(),
                    );
                }
                (other, params, None)
            }
        };
        let reply = match self.send_op(op, op_params) {
            Ok(result) => {
                let wrapped = if let Some(uri) = resource_uri {
                    let (mime_type, text) = match uri.as_str() {
                        "forma://tree/compact" => (
                            "text/plain",
                            result
                                .get("snapshot")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                                .unwrap_or_else(|| result.to_string()),
                        ),
                        "forma://tree/diff" => (
                            "text/plain",
                            result
                                .get("diff")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                                .unwrap_or_else(|| result.to_string()),
                        ),
                        _ => ("application/json", result.to_string()),
                    };
                    json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": mime_type,
                            "text": text,
                            "boundary": UI_STATE_BOUNDARY,
                        }]
                    })
                } else if method == "tools/call" {
                    let text = result
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| result.to_string());
                    json!({
                        "content": [{
                            "type": "text",
                            "text": text,
                        }],
                        "isError": false,
                    })
                } else {
                    result
                };
                json!({ "jsonrpc": "2.0", "id": id, "result": wrapped })
            }
            Err(err) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32000, "message": err.message },
            }),
        };
        Some(reply.to_string())
    }
}

fn run_stdio_proxy<R: BufRead, W: Write>(
    target: &AttachTarget,
    profile: SessionProfile,
    mut reader: R,
    mut writer: W,
) -> Result<i32, CliError> {
    let mut proxy = ProxySession::open(target.clone(), profile)?;
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
        if read == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(reply) = proxy.handle_json_rpc_line(trimmed) {
            writer
                .write_all(reply.as_bytes())
                .and_then(|()| writer.write_all(b"\n"))
                .and_then(|()| writer.flush())
                .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
        }
    }
    Ok(EXIT_OK)
}

/// Serve a stdio MCP JSON-RPC session.
pub fn run_stdio<R: BufRead, W: Write>(
    config: &McpServeConfig,
    reader: R,
    writer: W,
) -> Result<i32, CliError> {
    match &config.target {
        AttachTarget::Story { id, driver: None } => {
            let journal = open_journal(&config.audit_dir)?;
            let mut live = LiveMcpSession::open(config, id, "stdio", journal)?;
            let mut ctx = AxContext {
                graph: &live.graph,
                engine: &mut live.engine,
                root: live.root,
                hitl: &mut live.hitl,
                actions: &mut live.actions,
            };
            let mut transport = StdioTransport::new(reader, writer);
            live.session
                .serve(&mut ctx, &mut transport)
                .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
            Ok(EXIT_OK)
        }
        external => run_stdio_proxy(
            external,
            config.profile.unwrap_or(SessionProfile::Sandbox),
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
                        let mut replies = Vec::new();
                        for line in body.lines().map(str::trim).filter(|l| !l.is_empty()) {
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
    port: u16,
}

fn check_guards(
    stream: &mut TcpStream,
    req: &forma_ax::http::HttpRequest,
    guard: &HttpGuard,
) -> bool {
    if !forma_ax::http::check_bearer(&guard.token, req.header("authorization")) {
        reply(
            stream,
            "401 Unauthorized",
            br#"{"error":"missing or invalid bearer token"}"#,
        );
        return false;
    }
    if !forma_ax::http::check_host(req.header("host")) {
        reply(
            stream,
            "403 Forbidden",
            br#"{"error":"host must be loopback"}"#,
        );
        return false;
    }
    if !forma_ax::http::check_origin(req.header("origin"), guard.port) {
        reply(
            stream,
            "403 Forbidden",
            br#"{"error":"origin not allowed"}"#,
        );
        return false;
    }
    true
}

fn serve_connection(mut stream: TcpStream, owner: &Sender<McpCommand>, guard: &HttpGuard) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > HTTP_BODY_LIMIT {
                    reply(
                        &mut stream,
                        "413 Payload Too Large",
                        br#"{"error":"body too large"}"#,
                    );
                    return;
                }
                if matches!(forma_ax::http::parse_request(&buf), Ok(Some(_)) | Err(_)) {
                    break;
                }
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
    let guard = HttpGuard {
        token: Arc::new(token),
        port: addr.port(),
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
        let mut s = TcpStream::connect(addr).unwrap();
        let body = "{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"initialize\",\"params\":{}}\n";
        let req = format!(
            "POST / HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret\r\nContent-Length: {}\r\n\r\n{body}",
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

        // Initialize session, read tree, then trigger a semantic mutation via POST.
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
        let dir = std::env::temp_dir().join(format!(
            "forma-mcp-diff-journal-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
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
    fn proxy_wraps_mcp_envelopes_and_skips_notifications() {
        let script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"id":1'*)
      printf '{"v":1,"id":1,"ok":true,"result":{"snapshot":"@e1 button Save"}}\n'
      ;;
    *'"id":2'*)
      printf '{"v":1,"id":2,"ok":true,"result":{"ok":true}}\n'
      ;;
  esac
done
"#;
        let target = AttachTarget::HeadlessDriver {
            binary: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), script.into()],
        };
        let mut proxy = ProxySession::open(target, SessionProfile::Sandbox).unwrap();
        assert!(
            proxy
                .handle_json_rpc_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
                .is_none()
        );
        let res_reply = proxy
            .handle_json_rpc_line(
                r#"{"jsonrpc":"2.0","id":1,"method":"resources/read","params":{"uri":"forma://tree/compact"}}"#,
            )
            .unwrap();
        let res_json: Value = serde_json::from_str(&res_reply).unwrap();
        assert_eq!(
            res_json["result"]["contents"][0]["uri"],
            "forma://tree/compact"
        );
        assert_eq!(res_json["result"]["contents"][0]["text"], "@e1 button Save");
        assert_eq!(
            res_json["result"]["contents"][0]["boundary"],
            UI_STATE_BOUNDARY
        );

        let tool_reply = proxy
            .handle_json_rpc_line(
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"forma/inspect_tree","arguments":{}}}"#,
            )
            .unwrap();
        let tool_json: Value = serde_json::from_str(&tool_reply).unwrap();
        assert_eq!(tool_json["result"]["content"][0]["type"], "text");
        assert_eq!(tool_json["result"]["isError"], false);

        // Once terminated, ProxySession must fail closed instead of respawning the driver.
        proxy.driver = None;
        let err = proxy.send_op("inspect", json!({})).unwrap_err();
        assert_eq!(err.code, EXIT_IO);
        assert!(
            err.message.contains("already terminated"),
            "{}",
            err.message
        );
    }

    #[cfg(unix)]
    #[test]
    fn proxy_readonly_profile_blocks_mutations_and_unknown_tools() {
        let script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"id":1'*)
      printf '{"v":1,"id":1,"ok":true,"result":{"snapshot":"@e1 button Save"}}\n'
      ;;
    *'"id":2'*)
      printf '{"v":1,"id":2,"ok":true,"result":{"tools":[]}}\n'
      ;;
    *'"id":3'*)
      printf '{"v":1,"id":3,"ok":true,"result":{"commands":[]}}\n'
      ;;
    *)
      printf '{"v":1,"id":99,"ok":true,"result":{"unexpected":true}}\n'
      ;;
  esac
done
"#;
        let target = AttachTarget::HeadlessDriver {
            binary: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), script.into()],
        };
        let mut proxy = ProxySession::open(target, SessionProfile::ReadOnly).unwrap();

        for (id, tool) in [
            (2, "forma/patch_nodes"),
            (3, "forma/invoke_agent_action"),
            (4, "forma/dispatch_input"),
            (5, "forma/unknown_tool"),
            (6, "unknown_tool"),
        ] {
            let req = format!(
                r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"{tool}","arguments":{{}}}}}}"#
            );
            let reply = proxy.handle_json_rpc_line(&req).unwrap();
            let parsed: Value = serde_json::from_str(&reply).unwrap();
            assert_eq!(parsed["error"]["code"], -32000, "{tool}: {reply}");
            assert!(
                parsed["error"]["message"]
                    .as_str()
                    .unwrap_or("")
                    .contains("blocked by session profile (readonly)"),
                "{tool}: {reply}"
            );
        }

        // Direct non-allowlisted JSON-RPC methods must fail closed before reaching the driver.
        for (id, method) in [
            (7, "commands.invoke"),
            (8, "env.set"),
            (9, "hot_reload.reload"),
            (10, "hot_reload.restore_signals"),
            (11, "unknown.op"),
        ] {
            let req = format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{{}}}}"#);
            let reply = proxy.handle_json_rpc_line(&req).unwrap();
            let parsed: Value = serde_json::from_str(&reply).unwrap();
            assert_eq!(parsed["error"]["code"], -32000, "{method}: {reply}");
            assert!(
                parsed["error"]["message"]
                    .as_str()
                    .unwrap_or("")
                    .contains("method blocked by session profile (readonly)"),
                "{method}: {reply}"
            );
        }

        // Read-only tool remains allowed and reaches the driver as id=1.
        let ok_reply = proxy
            .handle_json_rpc_line(
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"forma/inspect_tree","arguments":{}}}"#,
            )
            .unwrap();
        let ok_json: Value = serde_json::from_str(&ok_reply).unwrap();
        assert_eq!(ok_json["result"]["isError"], false, "{ok_reply}");
        assert!(
            ok_json["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .contains("@e1 button Save"),
            "{ok_reply}"
        );

        // Allowlisted read-only direct methods remain allowed and reach the driver (id=2, id=3).
        let tools_reply = proxy
            .handle_json_rpc_line(r#"{"jsonrpc":"2.0","id":12,"method":"tools/list","params":{}}"#)
            .unwrap();
        let tools_json: Value = serde_json::from_str(&tools_reply).unwrap();
        assert_eq!(tools_json["result"]["tools"], json!([]), "{tools_reply}");

        let cmds_reply = proxy
            .handle_json_rpc_line(
                r#"{"jsonrpc":"2.0","id":13,"method":"commands.list","params":{}}"#,
            )
            .unwrap();
        let cmds_json: Value = serde_json::from_str(&cmds_reply).unwrap();
        assert_eq!(cmds_json["result"]["commands"], json!([]), "{cmds_reply}");
    }
}
