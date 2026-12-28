//! `forma attach`: single standard MCP JSON-RPC 2.0 client over HTTP `POST /mcp`,
//! loopback TCP, `0600` Unix domain socket, or stdio child driver (`SPEC-V2-05-R3`).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use clap::{Args, Parser, Subcommand};
use forma_ax::{TOOL_AUDIT_ERGONOMICS, TOOL_INSPECT_TREE, TOOL_QUERY_TELEMETRY};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};

use crate::{
    CliError, EXIT_AUTH, EXIT_BREAKER, EXIT_GATE, EXIT_IO, EXIT_OK, EXIT_SECURITY, EXIT_USAGE,
};

/// MCP protocol version advertised during `initialize`.
pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
/// Maximum NDJSON frame line size in bytes (1 MiB, matches `forma_ax::http::MAX_BODY_BYTES`).
pub const MAX_PROTOCOL_LINE_BYTES: usize = forma_ax::http::MAX_BODY_BYTES;
/// Current [`SignalSnapshotWire`] schema version (mirrors `forma-runtime-ts`).
pub const SIGNAL_SNAPSHOT_SCHEMA_VERSION: u32 = 1;
/// Default environment variable carrying the Bearer token for `tcp://` attach targets.
pub const DEFAULT_ATTACH_TOKEN_ENV: &str = "FORMA_ATTACH_TOKEN";
/// Untrusted UI state framing marker (governance §2.2).
pub const UI_STATE_BOUNDARY: &str = "ui-state-not-instructions";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// Shared target selector flags (`--attach`, `--bin`, `--story`, `--token-env`, `--arg`).
#[derive(Args, Clone, Debug, Default, PartialEq, Eq)]
pub struct TargetArgs {
    /// Attach over `unix://<path>` or loopback `tcp://<host:port>`.
    #[arg(long = "attach", value_name = "URI")]
    pub attach: Option<String>,
    /// Headless driver executable speaking MCP JSON-RPC 2.0 over stdio.
    #[arg(long = "bin", value_name = "PATH")]
    pub bin: Option<PathBuf>,
    /// Registered story ID inside an in-process or driven host.
    #[arg(long = "story", value_name = "ID")]
    pub story: Option<String>,
    /// Environment variable holding the Bearer token.
    #[arg(long = "token-env", value_name = "VAR")]
    pub token_env: Option<String>,
    /// Additional argument passed to `--bin` (repeatable).
    #[arg(long = "arg", value_name = "VAL")]
    pub arg: Vec<String>,
}

impl TargetArgs {
    /// Returns `true` when no target-selection flag was supplied.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.attach.is_none()
            && self.bin.is_none()
            && self.story.is_none()
            && self.token_env.is_none()
            && self.arg.is_empty()
    }
}

/// CLI arguments for `forma attach`.
#[derive(Args, Clone, Debug, PartialEq, Eq)]
pub struct AttachArgs {
    /// Loopback endpoint (`127.0.0.1:PORT`, `localhost:PORT`, or `[::1]:PORT`).
    #[arg(long = "addr", value_name = "HOST:PORT")]
    pub addr: String,
    /// Bearer authentication token.
    #[arg(long = "token", value_name = "TOKEN")]
    pub token: String,
    /// MCP action to execute against the attached server.
    #[command(subcommand)]
    pub action: AttachSubcommand,
}

/// Subcommands for `forma attach`.
#[derive(Subcommand, Clone, Debug, PartialEq, Eq)]
pub enum AttachSubcommand {
    /// Call `forma/inspect_tree`.
    Inspect,
    /// Call `forma/audit_ergonomics`.
    Audit,
    /// Call `forma/query_telemetry`.
    Telemetry,
    /// Call an arbitrary MCP tool with JSON arguments.
    Call {
        /// Tool name (e.g. `forma/inspect_node`).
        tool: String,
        /// JSON object arguments string.
        #[arg(default_value = "{}")]
        args_json: String,
    },
}

/// Explicit target for `mcp serve`, `inspect`, `audit`, `capture`, and `test` (`SPEC-V2-05-R3`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttachTarget {
    /// Attach to a running app over a Unix domain socket (`0600` perms enforced on Unix).
    UnixSocket {
        /// Filesystem path to the Unix domain socket.
        path: PathBuf,
        /// Optional Bearer token for authenticated endpoints.
        token: Option<String>,
    },
    /// Attach to a running app over loopback TCP (`127.0.0.1` / `[::1]` only) with Bearer auth.
    LoopbackTcp {
        /// Loopback `host:port` endpoint.
        addr: String,
        /// Environment variable holding the Bearer token.
        token_env: String,
    },
    /// Spawn a headless user binary speaking MCP JSON-RPC 2.0 over stdio.
    HeadlessDriver {
        /// Executable path.
        binary: PathBuf,
        /// Arguments passed to the driver binary.
        args: Vec<String>,
    },
    /// Select a registered story ID inside an in-process or driven host.
    Story {
        /// Registered story identifier.
        id: String,
        /// Optional external driver binary hosting the story.
        driver: Option<PathBuf>,
    },
}

/// Wire snapshot of keyed reactive signals exchanged during hot reload (`SPEC-V2-05` §3.2.3).
///
/// Mirrors `crates/forma-runtime-ts/src/hot_reload.rs` without adding a `forma-runtime-ts` edge.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignalSnapshotWire {
    /// Snapshot schema version (currently [`SIGNAL_SNAPSHOT_SCHEMA_VERSION`]).
    pub schema_version: u32,
    /// Stable entries keyed by `(scope_id, key)`.
    pub entries: Vec<SignalEntryWire>,
}

impl SignalSnapshotWire {
    /// Create an empty snapshot tagged with [`SIGNAL_SNAPSHOT_SCHEMA_VERSION`].
    #[must_use]
    pub fn empty() -> Self {
        Self {
            schema_version: SIGNAL_SNAPSHOT_SCHEMA_VERSION,
            entries: Vec::new(),
        }
    }
}

/// Single keyed reactive signal entry in [`SignalSnapshotWire`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignalEntryWire {
    /// Owner/scope identifier (stringified owner ID or explicit scope name).
    #[serde(deserialize_with = "deserialize_scope_id")]
    pub scope_id: String,
    /// Stable signal key within [`Self::scope_id`].
    pub key: String,
    /// JSON-encoded value (scalars, arrays, plain objects).
    pub value_json: String,
    /// Type fingerprint (`null`, `boolean`, `number`, `string`, `array`, `object`).
    pub type_tag: String,
}

/// Accepts either string or numeric `scope_id` from JS (`forma.js` defaults to numeric owner ID).
fn deserialize_scope_id<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum ScopeId {
        String(String),
        Unsigned(u64),
        Signed(i64),
    }

    match ScopeId::deserialize(deserializer)? {
        ScopeId::String(s) => Ok(s),
        ScopeId::Unsigned(n) => Ok(n.to_string()),
        ScopeId::Signed(n) => Ok(n.to_string()),
    }
}

/// `forma attach` action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttachAction {
    /// Call `forma/inspect_tree`.
    Inspect,
    /// Call `forma/audit_ergonomics`.
    Audit,
    /// Call `forma/query_telemetry`.
    Telemetry,
    /// Call an arbitrary tool with JSON arguments.
    Call {
        /// Tool name.
        tool: String,
        /// JSON object arguments text.
        args_json: String,
    },
}

/// `forma attach` configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachConfig {
    /// Loopback target address (`127.0.0.1:PORT` / `localhost:PORT` / `[::1]:PORT`).
    pub addr: String,
    /// Bearer auth token.
    pub token: String,
    /// Action to invoke.
    pub action: AttachAction,
}

/// Convert parsed [`TargetArgs`] into an [`AttachTarget`].
pub fn resolve_target(parsed: &TargetArgs) -> Result<AttachTarget, CliError> {
    if parsed.attach.is_some() && (parsed.bin.is_some() || parsed.story.is_some()) {
        return Err(CliError::usage(
            "--attach cannot be combined with --bin or --story",
        ));
    }
    if let Some(ref var) = parsed.token_env
        && var.trim().is_empty()
    {
        return Err(CliError::usage("--token-env must not be empty"));
    }
    if let Some(ref uri) = parsed.attach {
        return parse_attach_uri(uri, parsed.token_env.clone());
    }
    if let Some(ref id) = parsed.story {
        if id.trim().is_empty() {
            return Err(CliError::usage("--story id must not be empty"));
        }
        return Ok(AttachTarget::Story {
            id: id.clone(),
            driver: parsed.bin.clone(),
        });
    }
    if let Some(ref binary) = parsed.bin {
        return Ok(AttachTarget::HeadlessDriver {
            binary: binary.clone(),
            args: parsed.arg.clone(),
        });
    }
    Err(CliError::new(
        EXIT_USAGE,
        "missing target: pass --attach <unix://|tcp://>, --bin <path>, or --story <id>",
    ))
}

/// Convert optional [`TargetArgs`] into `Option<AttachTarget>`.
pub fn resolve_optional_target(parsed: &TargetArgs) -> Result<Option<AttachTarget>, CliError> {
    if parsed.is_empty() {
        return Ok(None);
    }
    resolve_target(parsed).map(Some)
}

/// Parse target selector flags (`--attach unix://<path>|tcp://<host:port>`, `--bin <path>`,
/// `--story <id>`, `--token-env <VAR>`, `--arg <VAL>`) via `clap`.
pub fn parse_target_args(args: &[String]) -> Result<AttachTarget, CliError> {
    #[derive(Parser)]
    #[command(no_binary_name = true)]
    struct Wrapper {
        #[command(flatten)]
        target: TargetArgs,
    }

    let parsed = Wrapper::try_parse_from(args)
        .map_err(|err| CliError::usage(err.to_string().trim_end().to_owned()))?;
    resolve_target(&parsed.target)
}

fn parse_attach_uri(uri: &str, token_env: Option<String>) -> Result<AttachTarget, CliError> {
    if let Some(raw_path) = uri.strip_prefix("unix://") {
        if raw_path.trim().is_empty() {
            return Err(CliError::usage("unix:// attach URI requires a socket path"));
        }
        let path = PathBuf::from(raw_path);
        #[cfg(unix)]
        if std::fs::symlink_metadata(&path).is_ok() {
            forma_ax::validate_unix_socket_mode(&path).map_err(|err| match err {
                forma_kernel::FormaError::CapabilityDenied { .. } => {
                    CliError::new(EXIT_SECURITY, err.to_string())
                }
                other => CliError::new(EXIT_IO, other.to_string()),
            })?;
        }
        let token = match token_env {
            Some(var) => Some(read_non_empty_env(&var)?),
            None => None,
        };
        return Ok(AttachTarget::UnixSocket { path, token });
    }

    if let Some(addr) = uri.strip_prefix("tcp://") {
        if addr.trim().is_empty() {
            return Err(CliError::usage("tcp:// attach URI requires <host:port>"));
        }
        let _ = resolve_loopback(addr)?;
        return Ok(AttachTarget::LoopbackTcp {
            addr: addr.to_owned(),
            token_env: token_env.unwrap_or_else(|| DEFAULT_ATTACH_TOKEN_ENV.to_owned()),
        });
    }

    Err(CliError::usage(format!(
        "unsupported --attach URI `{uri}` (expected unix://<path> or tcp://<host:port>)"
    )))
}

fn read_non_empty_env(var_name: &str) -> Result<String, CliError> {
    let token = std::env::var(var_name).map_err(|_| {
        CliError::new(
            EXIT_AUTH,
            format!("bearer token env var `{var_name}` is unset"),
        )
    })?;
    if token.trim().is_empty() {
        return Err(CliError::new(
            EXIT_AUTH,
            format!("bearer token env var `{var_name}` is empty"),
        ));
    }
    Ok(token)
}

/// Convert parsed [`AttachArgs`] into [`AttachConfig`].
#[must_use]
pub fn config_from_args(args: AttachArgs) -> AttachConfig {
    let action = match args.action {
        AttachSubcommand::Inspect => AttachAction::Inspect,
        AttachSubcommand::Audit => AttachAction::Audit,
        AttachSubcommand::Telemetry => AttachAction::Telemetry,
        AttachSubcommand::Call { tool, args_json } => AttachAction::Call { tool, args_json },
    };
    AttachConfig {
        addr: args.addr,
        token: args.token,
        action,
    }
}

/// Parse `forma attach` subcommand arguments via `clap`.
pub fn parse_args(args: &[String]) -> Result<AttachConfig, CliError> {
    #[derive(Parser)]
    #[command(no_binary_name = true)]
    struct Wrapper {
        #[command(flatten)]
        args: AttachArgs,
    }

    let parsed = Wrapper::try_parse_from(args)
        .map_err(|err| CliError::usage(err.to_string().trim_end().to_owned()))?;
    Ok(config_from_args(parsed.args))
}

/// Validate that `addr` resolves strictly to a loopback IP and return the [`SocketAddr`].
pub fn resolve_loopback(addr: &str) -> Result<SocketAddr, CliError> {
    let mut addrs = addr
        .to_socket_addrs()
        .map_err(|err| CliError::usage(format!("invalid --addr `{addr}`: {err}")))?;
    let socket = addrs
        .next()
        .ok_or_else(|| CliError::usage(format!("--addr `{addr}` resolved to no addresses")))?;
    if !socket.ip().is_loopback() {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!("forma attach refuses non-loopback address {}", socket.ip()),
        ));
    }
    Ok(socket)
}

/// Standard MCP `initialize` request parameters.
#[must_use]
pub fn initialize_params() -> Value {
    json!({
        "protocolVersion": MCP_PROTOCOL_VERSION,
        "capabilities": {},
        "clientInfo": {
            "name": "forma-cli",
            "version": env!("CARGO_PKG_VERSION"),
        },
    })
}

fn encode_jsonrpc_request(id: u64, method: &str, params: &Value) -> Result<Vec<u8>, CliError> {
    let frame = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    });
    let mut bytes = serde_json::to_vec(&frame)
        .map_err(|err| CliError::usage(format!("serialize JSON-RPC request: {err}")))?;
    if bytes.len() > MAX_PROTOCOL_LINE_BYTES {
        return Err(CliError::new(
            EXIT_USAGE,
            format!(
                "JSON-RPC request exceeds {MAX_PROTOCOL_LINE_BYTES} byte limit ({} bytes)",
                bytes.len()
            ),
        ));
    }
    bytes.push(b'\n');
    Ok(bytes)
}

fn read_bounded_line<R: BufRead>(reader: &mut R) -> Result<String, CliError> {
    let mut buf = Vec::new();
    let limit = (MAX_PROTOCOL_LINE_BYTES + 1) as u64;
    let read = reader
        .take(limit)
        .read_until(b'\n', &mut buf)
        .map_err(|err| CliError::new(EXIT_IO, format!("read JSON-RPC reply: {err}")))?;
    if read == 0 {
        return Err(CliError::new(EXIT_IO, "JSON-RPC EOF before reply"));
    }
    if buf.len() > MAX_PROTOCOL_LINE_BYTES {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!("JSON-RPC reply exceeds {MAX_PROTOCOL_LINE_BYTES} byte limit"),
        ));
    }
    String::from_utf8(buf)
        .map_err(|err| CliError::new(EXIT_IO, format!("JSON-RPC reply not UTF-8: {err}")))
}

fn decode_jsonrpc_response(line: &str, expected_id: u64) -> Result<Value, CliError> {
    let reply: Value = serde_json::from_str(line.trim())
        .map_err(|err| CliError::new(EXIT_IO, format!("malformed JSON-RPC reply: {err}")))?;
    if reply.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(CliError::new(
            EXIT_IO,
            format!("unsupported JSON-RPC version {:?}", reply.get("jsonrpc")),
        ));
    }
    if reply.get("id").and_then(Value::as_u64) != Some(expected_id) {
        return Err(CliError::new(
            EXIT_IO,
            format!(
                "JSON-RPC reply missing or mismatched id: expected {expected_id}, got {:?}",
                reply.get("id")
            ),
        ));
    }
    if let Some(error) = reply.get("error") {
        let code = error.get("code").and_then(Value::as_i64).unwrap_or(-32000);
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| error.to_string());
        return Err(CliError::new(
            EXIT_GATE,
            format!("JSON-RPC error {code}: {message}"),
        ));
    }
    reply.get("result").cloned().ok_or_else(|| {
        CliError::new(
            EXIT_IO,
            "malformed JSON-RPC reply: missing `result` or `error`",
        )
    })
}

/// Unwrap JSON embedded inside an MCP `tools/call` `content[0].text` block when present.
#[must_use]
pub(crate) fn unwrap_tool_json(result: &Value) -> Value {
    if let Some(text) = result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
        && let Ok(parsed) = serde_json::from_str::<Value>(text)
    {
        return parsed;
    }
    result.clone()
}

/// Send a single MCP JSON-RPC 2.0 request to `target` (running `initialize` first on session open).
pub fn send_mcp_request(
    target: &AttachTarget,
    method: &str,
    params: Value,
) -> Result<Value, CliError> {
    let mut session = ProtocolSession::connect(target)?;
    session.send_request(method, params)
}

/// Send a batch of sequential MCP JSON-RPC 2.0 requests over one initialized session.
pub fn send_mcp_batch(
    target: &AttachTarget,
    requests: &[(String, Value)],
) -> Result<Vec<Value>, CliError> {
    if requests.is_empty() {
        return Ok(Vec::new());
    }
    let mut session = ProtocolSession::connect(target)?;
    let mut results = Vec::with_capacity(requests.len());
    for (method, params) in requests {
        results.push(session.send_request(method, params.clone())?);
    }
    Ok(results)
}

/// Invoke an MCP tool via `tools/call` on `target`.
pub fn send_tool_call(
    target: &AttachTarget,
    tool: &str,
    arguments: Value,
) -> Result<Value, CliError> {
    send_mcp_request(
        target,
        "tools/call",
        json!({
            "name": tool,
            "arguments": arguments,
        }),
    )
}

/// Read an MCP resource via `resources/read` on `target`.
pub fn send_resource_read(target: &AttachTarget, uri: &str) -> Result<Value, CliError> {
    send_mcp_request(target, "resources/read", json!({ "uri": uri }))
}

/// Persistent stdio MCP JSON-RPC 2.0 child driver with bounded read timeouts and kill-on-error.
pub struct PersistentDriver {
    child: Child,
    stdin: ChildStdin,
    replies: Receiver<Result<String, CliError>>,
    next_id: u64,
    timeout: Duration,
    alive: bool,
}

impl PersistentDriver {
    /// Spawn a driver binary speaking MCP JSON-RPC 2.0 NDJSON over stdin/stdout.
    pub fn spawn(binary: &Path, args: &[String]) -> Result<Self, CliError> {
        Self::spawn_with_timeout(binary, args, CONNECT_TIMEOUT)
    }

    /// Spawn a driver binary with an explicit per-request reply timeout.
    pub fn spawn_with_timeout(
        binary: &Path,
        args: &[String],
        timeout: Duration,
    ) -> Result<Self, CliError> {
        let mut child = Command::new(binary)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|err| CliError::new(EXIT_IO, format!("spawn {}: {err}", binary.display())))?;
        let stdin = match child.stdin.take() {
            Some(stdin) => stdin,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CliError::new(EXIT_IO, "driver stdin unavailable"));
            }
        };
        let stdout = match child.stdout.take() {
            Some(stdout) => stdout,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CliError::new(EXIT_IO, "driver stdout unavailable"));
            }
        };
        let (tx, rx) = mpsc::channel();
        let _ = thread::Builder::new()
            .name("forma-driver-reader".to_owned())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                loop {
                    let line = read_bounded_line(&mut reader);
                    let stop = line.is_err();
                    if tx.send(line).is_err() || stop {
                        break;
                    }
                }
            });
        Ok(Self {
            child,
            stdin,
            replies: rx,
            next_id: 1,
            timeout,
            alive: true,
        })
    }

    /// Send one MCP JSON-RPC 2.0 request and wait up to `self.timeout` for its matching reply.
    pub fn send_request(&mut self, method: &str, params: Value) -> Result<Value, CliError> {
        if !self.alive {
            return Err(CliError::new(EXIT_IO, "driver process already terminated"));
        }
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let frame = encode_jsonrpc_request(id, method, &params)?;
        if let Err(err) = self
            .stdin
            .write_all(&frame)
            .and_then(|()| self.stdin.flush())
        {
            self.kill_and_wait();
            return Err(CliError::new(
                EXIT_IO,
                format!("write JSON-RPC `{method}`: {err}"),
            ));
        }
        let line = match self.replies.recv_timeout(self.timeout) {
            Ok(Ok(line)) => line,
            Ok(Err(err)) => {
                self.kill_and_wait();
                return Err(err);
            }
            Err(RecvTimeoutError::Timeout) => {
                self.kill_and_wait();
                return Err(CliError::new(
                    EXIT_BREAKER,
                    format!("JSON-RPC `{method}` timed out after {:?}", self.timeout),
                ));
            }
            Err(RecvTimeoutError::Disconnected) => {
                self.kill_and_wait();
                return Err(CliError::new(
                    EXIT_IO,
                    format!("JSON-RPC driver exited during `{method}`"),
                ));
            }
        };
        match decode_jsonrpc_response(&line, id) {
            Ok(val) => Ok(val),
            Err(err) => {
                if err.code != EXIT_GATE {
                    self.kill_and_wait();
                }
                Err(err)
            }
        }
    }

    /// Terminate and reap the child process immediately.
    pub fn kill_and_wait(&mut self) {
        if self.alive {
            self.alive = false;
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

impl Drop for PersistentDriver {
    fn drop(&mut self) {
        self.kill_and_wait();
    }
}

/// Stateful single-session MCP JSON-RPC 2.0 transport shared across sequential calls.
///
/// Performs the MCP `initialize` handshake automatically on [`Self::connect`] so every
/// subsequent call operates against an initialized live session.
pub enum ProtocolSession {
    /// Persistent loopback TCP NDJSON connection.
    Tcp {
        /// Buffered reader over the cloned TCP stream.
        reader: BufReader<TcpStream>,
        /// Writer handle for the TCP stream.
        writer: TcpStream,
        /// Monotonic request identifier within this session.
        next_id: u64,
        /// Cached `initialize` result from session handshake.
        init_result: Value,
    },
    /// Persistent `0600` Unix domain socket NDJSON connection.
    #[cfg(unix)]
    Unix {
        /// Buffered reader over the cloned Unix stream.
        reader: BufReader<std::os::unix::net::UnixStream>,
        /// Writer handle for the Unix stream.
        writer: std::os::unix::net::UnixStream,
        /// Monotonic request identifier within this session.
        next_id: u64,
        /// Cached `initialize` result from session handshake.
        init_result: Value,
    },
    /// Persistent stdio child driver process.
    Driver {
        /// Spawned driver handle.
        driver: PersistentDriver,
        /// Cached `initialize` result from session handshake.
        init_result: Value,
    },
}

impl ProtocolSession {
    /// Open a persistent session to `target` and complete the MCP `initialize` handshake.
    pub fn connect(target: &AttachTarget) -> Result<Self, CliError> {
        let mut session = match target {
            AttachTarget::UnixSocket { path, token: None } => Self::connect_unix(path)?,
            AttachTarget::UnixSocket { token: Some(_), .. } => {
                return Err(CliError::new(
                    EXIT_AUTH,
                    "raw NDJSON unix:// transport does not support Bearer tokens; omit --token-env (rely on 0600 socket permissions) or use HTTP POST /mcp",
                ));
            }
            AttachTarget::LoopbackTcp { addr, .. } => {
                let _ = resolve_loopback(addr)?;
                return Err(CliError::new(
                    EXIT_AUTH,
                    "raw NDJSON tcp:// transport cannot send Bearer tokens; use HTTP POST /mcp (e.g. `forma attach --addr <host:port> --token <token>`)",
                ));
            }
            AttachTarget::HeadlessDriver { binary, args } => Self::Driver {
                driver: PersistentDriver::spawn(binary, args)?,
                init_result: Value::Null,
            },
            AttachTarget::Story {
                id,
                driver: Some(binary),
            } => {
                let args = vec!["--story".to_owned(), id.clone()];
                Self::Driver {
                    driver: PersistentDriver::spawn(binary, &args)?,
                    init_result: Value::Null,
                }
            }
            AttachTarget::Story { driver: None, .. } => {
                return Err(CliError::usage(
                    "in-process story target cannot be contacted over MCP wire transport",
                ));
            }
        };
        let init = session.send_request("initialize", initialize_params())?;
        session.set_init_result(init);
        Ok(session)
    }

    #[cfg(unix)]
    fn connect_unix(path: &Path) -> Result<Self, CliError> {
        use std::os::unix::net::UnixStream;

        forma_ax::validate_unix_socket_mode(path).map_err(|err| match err {
            forma_kernel::FormaError::CapabilityDenied { .. } => {
                CliError::new(EXIT_SECURITY, err.to_string())
            }
            other => CliError::new(EXIT_IO, other.to_string()),
        })?;
        let stream = UnixStream::connect(path)
            .map_err(|err| CliError::new(EXIT_IO, format!("connect {}: {err}", path.display())))?;
        let _ = stream.set_read_timeout(Some(CONNECT_TIMEOUT));
        let _ = stream.set_write_timeout(Some(CONNECT_TIMEOUT));
        let reader_stream = stream
            .try_clone()
            .map_err(|err| CliError::new(EXIT_IO, format!("clone unix stream: {err}")))?;
        Ok(Self::Unix {
            reader: BufReader::new(reader_stream),
            writer: stream,
            next_id: 1,
            init_result: Value::Null,
        })
    }

    #[cfg(not(unix))]
    fn connect_unix(_path: &Path) -> Result<Self, CliError> {
        Err(CliError::new(
            EXIT_USAGE,
            "unix:// attach targets are not supported on this platform",
        ))
    }

    fn set_init_result(&mut self, value: Value) {
        match self {
            Self::Tcp { init_result, .. } => *init_result = value,
            #[cfg(unix)]
            Self::Unix { init_result, .. } => *init_result = value,
            Self::Driver { init_result, .. } => *init_result = value,
        }
    }

    /// Return the cached MCP `initialize` result obtained during [`Self::connect`].
    #[must_use]
    pub fn init_result(&self) -> &Value {
        match self {
            Self::Tcp { init_result, .. } => init_result,
            #[cfg(unix)]
            Self::Unix { init_result, .. } => init_result,
            Self::Driver { init_result, .. } => init_result,
        }
    }

    /// Send one MCP JSON-RPC 2.0 request over the active session connection/process.
    pub fn send_request(&mut self, method: &str, params: Value) -> Result<Value, CliError> {
        match self {
            Self::Tcp {
                reader,
                writer,
                next_id,
                ..
            } => {
                let id = *next_id;
                *next_id = next_id.saturating_add(1);
                exchange_ndjson(reader, writer, id, method, &params)
            }
            #[cfg(unix)]
            Self::Unix {
                reader,
                writer,
                next_id,
                ..
            } => {
                let id = *next_id;
                *next_id = next_id.saturating_add(1);
                exchange_ndjson(reader, writer, id, method, &params)
            }
            Self::Driver { driver, .. } => driver.send_request(method, params),
        }
    }

    /// Terminate any underlying child driver process immediately.
    pub fn shutdown(&mut self) {
        if let Self::Driver { driver, .. } = self {
            driver.kill_and_wait();
        }
    }
}

fn exchange_ndjson<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
    id: u64,
    method: &str,
    params: &Value,
) -> Result<Value, CliError> {
    let frame = encode_jsonrpc_request(id, method, params)?;
    writer
        .write_all(&frame)
        .map_err(|err| CliError::new(EXIT_IO, format!("write JSON-RPC `{method}`: {err}")))?;
    writer
        .flush()
        .map_err(|err| CliError::new(EXIT_IO, format!("flush JSON-RPC `{method}`: {err}")))?;
    let line = read_bounded_line(reader)?;
    decode_jsonrpc_response(&line, id)
}

/// Convenience helper for sending a typed `hot_reload` snapshot restore request.
pub fn send_restore_signals(
    target: &AttachTarget,
    snapshot: &SignalSnapshotWire,
) -> Result<Value, CliError> {
    send_mcp_request(
        target,
        "hot_reload.restore_signals",
        json!({ "snapshot": snapshot }),
    )
}

fn post_mcp(
    addr: SocketAddr,
    host: &str,
    token: &str,
    body: &str,
) -> Result<(u16, String), CliError> {
    if token.contains('\r') || token.contains('\n') {
        return Err(CliError::new(
            EXIT_AUTH,
            "bearer token must not contain CR or LF characters",
        ));
    }
    let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
        .map_err(|err| CliError::new(EXIT_IO, format!("connect {addr}: {err}")))?;
    let _ = stream.set_read_timeout(Some(CONNECT_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CONNECT_TIMEOUT));
    let req = format!(
        "POST /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|err| CliError::new(EXIT_IO, format!("write {addr}: {err}")))?;
    let max_reply_bytes = forma_ax::http::MAX_HEADER_BYTES
        .saturating_add(forma_ax::http::MAX_BODY_BYTES)
        .saturating_add(4);
    let mut raw_bytes = Vec::new();
    stream
        .take(max_reply_bytes.saturating_add(1) as u64)
        .read_to_end(&mut raw_bytes)
        .map_err(|err| CliError::new(EXIT_IO, format!("read {addr}: {err}")))?;
    if raw_bytes.len() > max_reply_bytes {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!("HTTP response exceeded {max_reply_bytes} bytes"),
        ));
    }
    let raw = String::from_utf8(raw_bytes)
        .map_err(|err| CliError::new(EXIT_IO, format!("read {addr}: {err}")))?;
    let (head, body_out) = raw
        .split_once("\r\n\r\n")
        .ok_or_else(|| CliError::new(EXIT_IO, "malformed HTTP response"))?;
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| CliError::new(EXIT_IO, "missing HTTP status code"))?;
    Ok((status, body_out.to_owned()))
}

/// Execute `forma attach`: verify loopback address, perform `initialize`, then call MCP tool.
pub fn run(config: &AttachConfig) -> Result<(String, i32), CliError> {
    if config.token.trim().is_empty() {
        return Err(CliError::new(EXIT_AUTH, "bearer token must not be empty"));
    }
    let socket = resolve_loopback(&config.addr)?;
    let host = if socket.ip().is_ipv6() {
        format!("[{}]:{}", socket.ip(), socket.port())
    } else {
        format!("{}:{}", socket.ip(), socket.port())
    };
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": initialize_params(),
    })
    .to_string();
    let (init_status, init_body) = post_mcp(socket, &host, &config.token, &init_req)?;
    if init_status == 401 {
        return Err(CliError::new(
            EXIT_AUTH,
            format!("unauthorized: {init_body}"),
        ));
    }
    if init_status == 403 {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!("forbidden: {init_body}"),
        ));
    }
    if init_status != 200 {
        return Err(CliError::new(
            EXIT_GATE,
            format!("initialize failed with HTTP {init_status}: {init_body}"),
        ));
    }

    let (tool, args_json) = match &config.action {
        AttachAction::Inspect => (TOOL_INSPECT_TREE, "{}"),
        AttachAction::Audit => (TOOL_AUDIT_ERGONOMICS, "{}"),
        AttachAction::Telemetry => (TOOL_QUERY_TELEMETRY, "{}"),
        AttachAction::Call { tool, args_json } => (tool.as_str(), args_json.as_str()),
    };
    let payload = format!(
        r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":{},"arguments":{args_json}}}}}"#,
        serde_json::to_string(tool)
            .map_err(|err| CliError::usage(format!("invalid tool name: {err}")))?
    );
    let (status, body) = post_mcp(socket, &host, &config.token, &payload)?;
    if status == 401 {
        return Err(CliError::new(EXIT_AUTH, format!("unauthorized: {body}")));
    }
    if status != 200 {
        return Err(CliError::new(
            EXIT_GATE,
            format!("tool call failed with HTTP {status}: {body}"),
        ));
    }
    let exit = if body.contains("\"error\"") || body.contains("\"isError\":true") {
        EXIT_GATE
    } else {
        EXIT_OK
    };
    Ok((format!("{body}\n"), exit))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::thread;
    use std::time::Instant;

    use forma_ax::{
        AgentActionDispatcher, AgentActionSpec, AxContext, LiveAxBridge, SessionProfile,
    };
    use forma_kernel::{FormaError, InsertPos, ReactiveGraph, Role};
    use forma_runtime::{FrameEngine, HitlLedger, PayloadValue, Size};

    use super::*;

    struct EmptyActions;

    impl AgentActionDispatcher for EmptyActions {
        fn describe(&self, _action: &str) -> Option<AgentActionSpec> {
            None
        }

        fn invoke(
            &mut self,
            _action: &str,
            _payload: &PayloadValue,
        ) -> Result<PayloadValue, FormaError> {
            Err(FormaError::InvalidOperation {
                reason: "none".into(),
            })
        }
    }

    #[test]
    fn attach_rejects_non_loopback_address() {
        let err = resolve_loopback("10.0.0.1:9000").unwrap_err();
        assert_eq!(err.code, EXIT_SECURITY);
    }

    #[test]
    fn attach_runs_inspect_and_audit_against_live_ax_bridge() {
        let mut bridge = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "attach-secret",
            SessionProfile::ReadOnly,
        )
        .unwrap();
        let addr = bridge.local_addr().to_string();

        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        });
        let root = engine.create_node();
        let btn = engine.create_node();
        engine.insert_child(root, btn, InsertPos::Append).unwrap();
        engine.register_ax(btn, Role::Button, "Save").unwrap();
        engine.tick(&graph, root).unwrap();

        let mut hitl = HitlLedger::new();
        let mut actions = EmptyActions;
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };

        let addr_a = addr.clone();
        let client = thread::spawn(move || {
            let insp = run(&parse_args(&[
                "--addr".into(),
                addr_a.clone(),
                "--token".into(),
                "attach-secret".into(),
                "inspect".into(),
            ])?)?;
            let aud = run(&parse_args(&[
                "--addr".into(),
                addr_a,
                "--token".into(),
                "attach-secret".into(),
                "audit".into(),
            ])?)?;
            Ok::<_, CliError>((insp, aud))
        });

        let deadline = Instant::now() + Duration::from_secs(3);
        while !client.is_finished() && Instant::now() < deadline {
            let _ = bridge.poll_once(&mut ctx).unwrap();
            thread::sleep(Duration::from_millis(5));
        }
        let ((insp_out, insp_code), (aud_out, aud_code)) = client.join().unwrap().unwrap();
        assert_eq!(insp_code, EXIT_OK);
        assert!(insp_out.contains("Save"), "{insp_out}");
        assert_eq!(aud_code, EXIT_OK);
        assert!(aud_out.contains("result"), "{aud_out}");
    }

    #[test]
    fn parse_target_rejects_non_loopback_and_insecure_unix_socket() {
        let err =
            parse_target_args(&["--attach".into(), "tcp://10.0.0.1:9000".into()]).unwrap_err();
        assert_eq!(err.code, EXIT_SECURITY);

        let tcp_err = send_mcp_request(
            &AttachTarget::LoopbackTcp {
                addr: "127.0.0.1:9".into(),
                token_env: "FORMA_DEFINITELY_UNSET_ATTACH_TOKEN_XYZ".into(),
            },
            "ping",
            json!({}),
        )
        .unwrap_err();
        assert_eq!(tcp_err.code, EXIT_AUTH);
        assert!(
            tcp_err.message.contains("HTTP POST /mcp"),
            "{}",
            tcp_err.message
        );

        let unix_tok_err = send_mcp_request(
            &AttachTarget::UnixSocket {
                path: PathBuf::from("/tmp/unused-forma.sock"),
                token: Some("secret".into()),
            },
            "ping",
            json!({}),
        )
        .unwrap_err();
        assert_eq!(unix_tok_err.code, EXIT_AUTH);
        assert!(
            unix_tok_err.message.contains("HTTP POST /mcp"),
            "{}",
            unix_tok_err.message
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            use std::os::unix::net::UnixListener;

            let sock_path = PathBuf::from(format!("/tmp/fa-{}.sock", std::process::id()));
            let _ = std::fs::remove_file(&sock_path);
            let _listener = UnixListener::bind(&sock_path).unwrap();
            std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o644)).unwrap();

            let err =
                parse_target_args(&["--attach".into(), format!("unix://{}", sock_path.display())])
                    .unwrap_err();
            assert_eq!(err.code, EXIT_SECURITY);
            let _ = std::fs::remove_file(&sock_path);
        }
    }

    #[test]
    fn signal_snapshot_wire_deserializes_string_and_numeric_scope_ids() {
        let raw = r#"{"schema_version":1,"entries":[{"scope_id":42,"key":"count","value_json":"1","type_tag":"number"},{"scope_id":"main","key":"title","value_json":"\"hi\"","type_tag":"string"},{"scope_id":-7,"key":"flag","value_json":"true","type_tag":"boolean"}]}"#;
        let snap: SignalSnapshotWire = serde_json::from_str(raw).unwrap();
        assert_eq!(snap.schema_version, SIGNAL_SNAPSHOT_SCHEMA_VERSION);
        assert_eq!(snap.entries.len(), 3);
        assert_eq!(snap.entries[0].scope_id, "42");
        assert_eq!(snap.entries[1].scope_id, "main");
        assert_eq!(snap.entries[2].scope_id, "-7");
    }

    #[test]
    fn decode_jsonrpc_response_rejects_missing_or_mismatched_id_and_legacy_v1() {
        let legacy =
            decode_jsonrpc_response(r#"{"v":1,"id":1,"ok":true,"result":{}}"#, 1).unwrap_err();
        assert_eq!(legacy.code, EXIT_IO);

        let missing = decode_jsonrpc_response(r#"{"jsonrpc":"2.0","result":{}}"#, 1).unwrap_err();
        assert_eq!(missing.code, EXIT_IO);

        let null_id =
            decode_jsonrpc_response(r#"{"jsonrpc":"2.0","id":null,"result":{}}"#, 1).unwrap_err();
        assert_eq!(null_id.code, EXIT_IO);

        let wrong_id =
            decode_jsonrpc_response(r#"{"jsonrpc":"2.0","id":99,"result":{}}"#, 1).unwrap_err();
        assert_eq!(wrong_id.code, EXIT_IO);

        let rpc_err = decode_jsonrpc_response(
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"method not found"}}"#,
            1,
        )
        .unwrap_err();
        assert_eq!(rpc_err.code, EXIT_GATE);
        assert!(rpc_err.message.contains("-32601"), "{}", rpc_err.message);

        let ok =
            decode_jsonrpc_response(r#"{"jsonrpc":"2.0","id":1,"result":{"n":7}}"#, 1).unwrap();
        assert_eq!(ok["n"], 7);
    }

    #[cfg(unix)]
    #[test]
    fn persistent_driver_preserves_state_and_kills_on_timeout() {
        let script = r#"
count=0
while IFS= read -r line; do
  case "$line" in
    *'"method":"hang"'*)
      sleep 5
      ;;
    *'"id":1'*)
      count=$((count+1))
      printf '{"jsonrpc":"2.0","id":1,"result":{"count":%d}}\n' "$count"
      ;;
    *'"id":2'*)
      count=$((count+1))
      printf '{"jsonrpc":"2.0","id":2,"result":{"count":%d}}\n' "$count"
      ;;
  esac
done
"#;
        let mut driver = PersistentDriver::spawn_with_timeout(
            Path::new("/bin/sh"),
            &["-c".into(), script.into()],
            Duration::from_millis(200),
        )
        .unwrap();
        let first = driver.send_request("inc", json!({})).unwrap();
        let second = driver.send_request("inc", json!({})).unwrap();
        assert_eq!(first["count"], 1);
        assert_eq!(second["count"], 2);

        let timeout_err = driver.send_request("hang", json!({})).unwrap_err();
        assert_eq!(timeout_err.code, EXIT_BREAKER);

        let after_err = driver.send_request("inc", json!({})).unwrap_err();
        assert_eq!(after_err.code, EXIT_IO);
        assert!(
            after_err.message.contains("already terminated"),
            "{}",
            after_err.message
        );
    }

    #[test]
    fn post_mcp_rejects_crlf_in_token() {
        let addr: SocketAddr = "127.0.0.1:9".parse().unwrap();
        for bad in ["tok\r\nX-Injected: 1", "tok\n", "tok\r"] {
            let err = post_mcp(addr, "127.0.0.1:9", bad, "{}").unwrap_err();
            assert_eq!(err.code, EXIT_AUTH, "{bad:?}: {err:?}");
        }
    }

    #[test]
    fn post_mcp_rejects_oversized_http_reply() {
        use std::net::TcpListener;

        let max_reply_bytes = forma_ax::http::MAX_HEADER_BYTES
            .saturating_add(forma_ax::http::MAX_BODY_BYTES)
            .saturating_add(4);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let host = format!("127.0.0.1:{}", addr.port());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut req_buf = [0u8; 512];
            let _ = stream.read(&mut req_buf);
            let body_len = max_reply_bytes + 64;
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {body_len}\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(header.as_bytes());
            let chunk = vec![b'a'; 8192];
            let mut written = 0usize;
            while written < body_len {
                let to_write = chunk.len().min(body_len - written);
                if stream.write_all(&chunk[..to_write]).is_err() {
                    break;
                }
                written += to_write;
            }
        });
        let err = post_mcp(addr, &host, "secret", "{}").unwrap_err();
        server.join().unwrap();
        assert_eq!(err.code, EXIT_SECURITY, "{err:?}");

        let listener_utf8 = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr_utf8 = listener_utf8.local_addr().unwrap();
        let host_utf8 = format!("127.0.0.1:{}", addr_utf8.port());
        let server_utf8 = thread::spawn(move || {
            let (mut stream, _) = listener_utf8.accept().unwrap();
            let mut req_buf = [0u8; 512];
            let _ = stream.read(&mut req_buf);
            let sample_hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {max_reply_bytes}\r\nConnection: close\r\n\r\n"
            );
            let prefix_len = max_reply_bytes - sample_hdr.len() - 1;
            let body_len = prefix_len + "中".len();
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {body_len}\r\nConnection: close\r\n\r\n"
            );
            assert_eq!(header.len(), sample_hdr.len());
            let _ = stream.write_all(header.as_bytes());
            let chunk = vec![b'a'; 8192];
            let mut written = 0usize;
            while written < prefix_len {
                let to_write = chunk.len().min(prefix_len - written);
                if stream.write_all(&chunk[..to_write]).is_err() {
                    return;
                }
                written += to_write;
            }
            let _ = stream.write_all("中".as_bytes());
        });
        let err_utf8 = post_mcp(addr_utf8, &host_utf8, "secret", "{}").unwrap_err();
        server_utf8.join().unwrap();
        assert_eq!(err_utf8.code, EXIT_SECURITY, "{err_utf8:?}");
    }
}
