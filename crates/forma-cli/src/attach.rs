//! `forma attach`: single standard MCP JSON-RPC 2.0 client over HTTP/1.1 `POST /mcp`
//! on loopback TCP (`http://` / `tcp://`), `0600` Unix domain sockets (`unix://`), local
//! Windows named pipes (`pipe://`), or stdio child drivers (`SPEC-V2-05-R3`, `SPEC-V4-02-R3`).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use clap::{Args, Parser, Subcommand};
use forma_ax::{TOOL_AUDIT_ERGONOMICS, TOOL_INSPECT_TREE, TOOL_QUERY_TELEMETRY};
use serde_json::{Value, json};

use crate::{
    CliError, EXIT_AUTH, EXIT_BREAKER, EXIT_GATE, EXIT_IO, EXIT_OK, EXIT_SECURITY, EXIT_USAGE,
};

/// MCP protocol version advertised during `initialize`.
pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
/// Maximum HTTP JSON-RPC body size in bytes (1 MiB, matches `forma_ax::http::MAX_BODY_BYTES`).
pub const MAX_PROTOCOL_LINE_BYTES: usize = forma_ax::http::MAX_BODY_BYTES;
/// Default environment variable carrying the Bearer token for attach targets.
pub const DEFAULT_ATTACH_TOKEN_ENV: &str = "FORMA_ATTACH_TOKEN";
/// Untrusted UI state framing marker (governance §2.2).
pub const UI_STATE_BOUNDARY: &str = "ui-state-not-instructions";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// Shared target selector flags (`--attach`, `--bin`, `--story`, `--token-env`, `--arg`).
#[derive(Args, Clone, Debug, Default, PartialEq, Eq)]
pub struct TargetArgs {
    /// Attach over `unix://<path>`, `pipe://<\\.\pipe\forma-ax-id>`, or loopback `http://<host:port>` / `tcp://<host:port>`.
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
    /// Environment variable holding the Bearer authentication token (preferred).
    #[arg(long = "token-env", value_name = "VAR")]
    pub token_env: Option<String>,
    /// Bearer authentication token (deprecated: prefer `--token-env <VAR>`).
    #[arg(long = "token", value_name = "TOKEN")]
    pub token: Option<String>,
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
    /// Attach to a running app over a local Windows named pipe (`\\.\pipe\forma-ax-<id>`).
    NamedPipe {
        /// Validated local Windows named-pipe path.
        path: String,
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
        "missing target: pass --attach <unix://|pipe://|http://|tcp://>, --bin <path>, or --story <id>",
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

fn strip_optional_mcp_path(authority_and_path: &str) -> Result<&str, CliError> {
    let Some((authority, rest)) = authority_and_path.split_once('/') else {
        return Ok(authority_and_path);
    };
    if rest.is_empty() || rest == "mcp" {
        Ok(authority)
    } else {
        Err(CliError::usage(format!(
            "unsupported --attach HTTP path `/{rest}` (expected `/` or `/mcp`)"
        )))
    }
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
            None => std::env::var(DEFAULT_ATTACH_TOKEN_ENV)
                .ok()
                .filter(|v| !v.trim().is_empty()),
        };
        return Ok(AttachTarget::UnixSocket { path, token });
    }

    if let Some(raw_path) = uri.strip_prefix("pipe://") {
        let path =
            forma_runtime::validate_windows_pipe_name(raw_path).map_err(|err| match err {
                forma_kernel::FormaError::CapabilityDenied { .. } => {
                    CliError::new(EXIT_SECURITY, err.to_string())
                }
                other => CliError::new(EXIT_USAGE, other.to_string()),
            })?;
        let token = match token_env {
            Some(var) => Some(read_non_empty_env(&var)?),
            None => std::env::var(DEFAULT_ATTACH_TOKEN_ENV)
                .ok()
                .filter(|v| !v.trim().is_empty()),
        };
        return Ok(AttachTarget::NamedPipe { path, token });
    }

    let tcp_rest = uri
        .strip_prefix("http://")
        .or_else(|| uri.strip_prefix("tcp://"));
    if let Some(raw_addr) = tcp_rest {
        let addr = strip_optional_mcp_path(raw_addr)?;
        if addr.trim().is_empty() {
            return Err(CliError::usage(
                "http:// / tcp:// attach URI requires <host:port>",
            ));
        }
        let _ = resolve_loopback(addr)?;
        return Ok(AttachTarget::LoopbackTcp {
            addr: addr.to_owned(),
            token_env: token_env.unwrap_or_else(|| DEFAULT_ATTACH_TOKEN_ENV.to_owned()),
        });
    }

    Err(CliError::usage(format!(
        "unsupported --attach URI `{uri}` (expected unix://<path>, pipe://<name>, http://<host:port>, or tcp://<host:port>)"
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

/// Convert parsed [`AttachArgs`] into [`AttachConfig`], preferring `--token-env` over deprecated `--token`.
pub fn config_from_args(args: AttachArgs) -> Result<AttachConfig, CliError> {
    let token = match (args.token_env, args.token) {
        (Some(_), Some(_)) => {
            return Err(CliError::usage(
                "pass either --token-env <VAR> or --token <TOKEN>, not both",
            ));
        }
        (Some(var), None) => read_non_empty_env(&var)?,
        (None, Some(tok)) => {
            eprintln!(
                "forma attach: warning: --token exposes secrets in argv; prefer --token-env <VAR>"
            );
            tok
        }
        (None, None) => std::env::var(DEFAULT_ATTACH_TOKEN_ENV)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| {
                CliError::new(
                    EXIT_AUTH,
                    format!(
                        "missing bearer token: pass --token-env <VAR> (or set {DEFAULT_ATTACH_TOKEN_ENV})"
                    ),
                )
            })?,
    };
    let action = match args.action {
        AttachSubcommand::Inspect => AttachAction::Inspect,
        AttachSubcommand::Audit => AttachAction::Audit,
        AttachSubcommand::Telemetry => AttachAction::Telemetry,
        AttachSubcommand::Call { tool, args_json } => AttachAction::Call { tool, args_json },
    };
    Ok(AttachConfig {
        addr: args.addr,
        token,
        action,
    })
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
    config_from_args(parsed.args)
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

/// Parse ergonomics violations from either a direct JSON array or `forma-ax`'s stringified
/// `violations` field inside the unwrapped tool envelope.
pub(crate) fn parse_audit_violations(result: &Value) -> Result<Vec<Value>, CliError> {
    match result {
        Value::Array(items) => Ok(items.clone()),
        _ => match result.get("violations") {
            Some(Value::Array(items)) => Ok(items.clone()),
            Some(Value::String(raw)) => {
                let parsed: Value = serde_json::from_str(raw).map_err(|err| {
                    CliError::new(
                        EXIT_IO,
                        format!("attach audit reply `violations` string is not valid JSON: {err}"),
                    )
                })?;
                match parsed {
                    Value::Array(items) => Ok(items),
                    _ => Err(CliError::new(
                        EXIT_IO,
                        "attach audit reply `violations` JSON string must decode to an array",
                    )),
                }
            }
            _ => Err(CliError::new(
                EXIT_IO,
                "attach audit reply missing `violations` field",
            )),
        },
    }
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

/// Stateful single-session MCP JSON-RPC 2.0 transport matching `forma_ax::LiveAxBridge`.
///
/// Uses HTTP/1.1 `POST /mcp` with Bearer auth for both loopback TCP and `0600` Unix domain
/// sockets, and NDJSON over stdin/stdout for headless child drivers. Performs `initialize`
/// automatically on [`Self::connect`].
pub enum ProtocolSession {
    /// HTTP/1.1 `POST /mcp` loopback TCP session.
    HttpTcp {
        /// Validated loopback socket address.
        addr: SocketAddr,
        /// Formatted `Host` header (`host:port` or `[::1]:port`).
        host: String,
        /// Bearer authentication token.
        token: String,
        /// Per-request HTTP read/write timeout.
        timeout: Duration,
        /// Monotonic request identifier within this session.
        next_id: u64,
        /// Cached `initialize` result from session handshake.
        init_result: Value,
    },
    /// HTTP/1.1 `POST /mcp` over a `0600` Unix domain socket.
    #[cfg(unix)]
    HttpUnix {
        /// Validated Unix domain socket path.
        path: PathBuf,
        /// Optional Bearer authentication token.
        token: Option<String>,
        /// Per-request HTTP read/write timeout.
        timeout: Duration,
        /// Monotonic request identifier within this session.
        next_id: u64,
        /// Cached `initialize` result from session handshake.
        init_result: Value,
    },
    /// HTTP/1.1 `POST /mcp` over a local Windows named pipe (`\\.\pipe\forma-ax-<id>`).
    #[cfg(windows)]
    HttpPipe {
        /// Validated local Windows named-pipe path.
        path: String,
        /// Optional Bearer authentication token.
        token: Option<String>,
        /// Per-request HTTP read/write timeout.
        timeout: Duration,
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

fn format_host_header(socket: SocketAddr) -> String {
    if socket.ip().is_ipv6() {
        format!("[{}]:{}", socket.ip(), socket.port())
    } else {
        format!("{}:{}", socket.ip(), socket.port())
    }
}

fn validate_bearer_token(token: &str) -> Result<(), CliError> {
    if token.trim().is_empty() {
        return Err(CliError::new(EXIT_AUTH, "bearer token must not be empty"));
    }
    if token.contains('\r') || token.contains('\n') {
        return Err(CliError::new(
            EXIT_AUTH,
            "bearer token must not contain CR or LF characters",
        ));
    }
    Ok(())
}

impl ProtocolSession {
    /// Open a session to `target` and complete the MCP `initialize` handshake.
    pub fn connect(target: &AttachTarget) -> Result<Self, CliError> {
        Self::connect_with_timeout(target, CONNECT_TIMEOUT)
    }

    /// Open a session to `target` with an explicit per-request read/write `timeout`
    /// (TCP connect itself stays bounded at `CONNECT_TIMEOUT = 2s`).
    pub fn connect_with_timeout(
        target: &AttachTarget,
        timeout: Duration,
    ) -> Result<Self, CliError> {
        let mut session = match target {
            AttachTarget::UnixSocket { path, token } => {
                Self::connect_unix(path, token.clone(), timeout)?
            }
            AttachTarget::NamedPipe { path, token } => {
                Self::connect_pipe(path, token.clone(), timeout)?
            }
            AttachTarget::LoopbackTcp { addr, token_env } => {
                let socket = resolve_loopback(addr)?;
                let token = read_non_empty_env(token_env)?;
                validate_bearer_token(&token)?;
                Self::HttpTcp {
                    addr: socket,
                    host: format_host_header(socket),
                    token,
                    timeout,
                    next_id: 1,
                    init_result: Value::Null,
                }
            }
            AttachTarget::HeadlessDriver { binary, args } => Self::Driver {
                driver: PersistentDriver::spawn_with_timeout(binary, args, timeout)?,
                init_result: Value::Null,
            },
            AttachTarget::Story {
                id,
                driver: Some(binary),
            } => {
                let args = vec!["--story".to_owned(), id.clone()];
                Self::Driver {
                    driver: PersistentDriver::spawn_with_timeout(binary, &args, timeout)?,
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
    fn connect_unix(
        path: &Path,
        token: Option<String>,
        timeout: Duration,
    ) -> Result<Self, CliError> {
        forma_ax::validate_unix_socket_mode(path).map_err(|err| match err {
            forma_kernel::FormaError::CapabilityDenied { .. } => {
                CliError::new(EXIT_SECURITY, err.to_string())
            }
            other => CliError::new(EXIT_IO, other.to_string()),
        })?;
        if let Some(ref tok) = token {
            validate_bearer_token(tok)?;
        }
        Ok(Self::HttpUnix {
            path: path.to_path_buf(),
            token,
            timeout,
            next_id: 1,
            init_result: Value::Null,
        })
    }

    #[cfg(not(unix))]
    fn connect_unix(
        _path: &Path,
        _token: Option<String>,
        _timeout: Duration,
    ) -> Result<Self, CliError> {
        Err(CliError::new(
            EXIT_USAGE,
            "unix:// attach targets are not supported on this platform",
        ))
    }

    #[cfg(windows)]
    fn connect_pipe(
        path: &str,
        token: Option<String>,
        timeout: Duration,
    ) -> Result<Self, CliError> {
        let validated =
            forma_runtime::validate_windows_pipe_name(path).map_err(|err| match err {
                forma_kernel::FormaError::CapabilityDenied { .. } => {
                    CliError::new(EXIT_SECURITY, err.to_string())
                }
                other => CliError::new(EXIT_USAGE, other.to_string()),
            })?;
        if let Some(ref tok) = token {
            validate_bearer_token(tok)?;
        }
        Ok(Self::HttpPipe {
            path: validated,
            token,
            timeout,
            next_id: 1,
            init_result: Value::Null,
        })
    }

    #[cfg(not(windows))]
    fn connect_pipe(
        _path: &str,
        _token: Option<String>,
        _timeout: Duration,
    ) -> Result<Self, CliError> {
        Err(CliError::new(
            EXIT_USAGE,
            "pipe:// attach targets are not supported on this platform",
        ))
    }

    fn set_init_result(&mut self, value: Value) {
        match self {
            Self::HttpTcp { init_result, .. } => *init_result = value,
            #[cfg(unix)]
            Self::HttpUnix { init_result, .. } => *init_result = value,
            #[cfg(windows)]
            Self::HttpPipe { init_result, .. } => *init_result = value,
            Self::Driver { init_result, .. } => *init_result = value,
        }
    }

    /// Return the cached MCP `initialize` result obtained during [`Self::connect`].
    #[must_use]
    pub fn init_result(&self) -> &Value {
        match self {
            Self::HttpTcp { init_result, .. } => init_result,
            #[cfg(unix)]
            Self::HttpUnix { init_result, .. } => init_result,
            #[cfg(windows)]
            Self::HttpPipe { init_result, .. } => init_result,
            Self::Driver { init_result, .. } => init_result,
        }
    }

    /// Send one MCP JSON-RPC 2.0 request over the active session transport.
    pub fn send_request(&mut self, method: &str, params: Value) -> Result<Value, CliError> {
        match self {
            Self::HttpTcp {
                addr,
                host,
                token,
                timeout,
                next_id,
                ..
            } => {
                let id = *next_id;
                *next_id = next_id.saturating_add(1);
                let frame = encode_jsonrpc_request(id, method, &params)?;
                let body = String::from_utf8(frame)
                    .map_err(|err| CliError::usage(format!("JSON-RPC request not UTF-8: {err}")))?;
                let (status, reply_body) =
                    post_mcp_with_timeout(*addr, host, token, &body, *timeout)?;
                check_http_status(method, status, &reply_body)?;
                decode_jsonrpc_response(&reply_body, id)
            }
            #[cfg(unix)]
            Self::HttpUnix {
                path,
                token,
                timeout,
                next_id,
                ..
            } => {
                let id = *next_id;
                *next_id = next_id.saturating_add(1);
                let frame = encode_jsonrpc_request(id, method, &params)?;
                let body = String::from_utf8(frame)
                    .map_err(|err| CliError::usage(format!("JSON-RPC request not UTF-8: {err}")))?;
                let (status, reply_body) =
                    post_mcp_unix_with_timeout(path, token.as_deref(), &body, *timeout)?;
                check_http_status(method, status, &reply_body)?;
                decode_jsonrpc_response(&reply_body, id)
            }
            #[cfg(windows)]
            Self::HttpPipe {
                path,
                token,
                timeout,
                next_id,
                ..
            } => {
                let id = *next_id;
                *next_id = next_id.saturating_add(1);
                let frame = encode_jsonrpc_request(id, method, &params)?;
                let body = String::from_utf8(frame)
                    .map_err(|err| CliError::usage(format!("JSON-RPC request not UTF-8: {err}")))?;
                let (status, reply_body) =
                    post_mcp_pipe_with_timeout(path, token.as_deref(), &body, *timeout)?;
                check_http_status(method, status, &reply_body)?;
                decode_jsonrpc_response(&reply_body, id)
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

fn check_http_status(context: &str, status: u16, body: &str) -> Result<(), CliError> {
    if status == 401 {
        return Err(CliError::new(EXIT_AUTH, format!("unauthorized: {body}")));
    }
    if status == 403 {
        return Err(CliError::new(EXIT_SECURITY, format!("forbidden: {body}")));
    }
    if status != 200 {
        return Err(CliError::new(
            EXIT_GATE,
            format!("{context} failed with HTTP {status}: {body}"),
        ));
    }
    Ok(())
}

fn write_and_read_http_mcp<S: Read + Write>(
    stream: &mut S,
    host: Option<&str>,
    token: Option<&str>,
    body: &str,
    label: &str,
) -> Result<(u16, String), CliError> {
    let mut req = String::from("POST /mcp HTTP/1.1\r\n");
    if let Some(h) = host {
        req.push_str("Host: ");
        req.push_str(h);
        req.push_str("\r\n");
    }
    if let Some(tok) = token {
        validate_bearer_token(tok)?;
        req.push_str("Authorization: Bearer ");
        req.push_str(tok);
        req.push_str("\r\n");
    }
    req.push_str(&format!(
        "Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    ));
    stream
        .write_all(req.as_bytes())
        .map_err(|err| CliError::new(EXIT_IO, format!("write {label}: {err}")))?;
    let max_reply_bytes = forma_ax::http::MAX_HEADER_BYTES
        .saturating_add(forma_ax::http::MAX_BODY_BYTES)
        .saturating_add(4);
    let mut raw_bytes = Vec::new();
    stream
        .take(max_reply_bytes.saturating_add(1) as u64)
        .read_to_end(&mut raw_bytes)
        .map_err(|err| CliError::new(EXIT_IO, format!("read {label}: {err}")))?;
    if raw_bytes.len() > max_reply_bytes {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!("HTTP response exceeded {max_reply_bytes} bytes"),
        ));
    }
    let raw = String::from_utf8(raw_bytes)
        .map_err(|err| CliError::new(EXIT_IO, format!("read {label}: {err}")))?;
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

fn post_mcp(
    addr: SocketAddr,
    host: &str,
    token: &str,
    body: &str,
) -> Result<(u16, String), CliError> {
    post_mcp_with_timeout(addr, host, token, body, CONNECT_TIMEOUT)
}

fn post_mcp_with_timeout(
    addr: SocketAddr,
    host: &str,
    token: &str,
    body: &str,
    io_timeout: Duration,
) -> Result<(u16, String), CliError> {
    validate_bearer_token(token)?;
    let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
        .map_err(|err| CliError::new(EXIT_IO, format!("connect {addr}: {err}")))?;
    let _ = stream.set_read_timeout(Some(io_timeout));
    let _ = stream.set_write_timeout(Some(io_timeout));
    write_and_read_http_mcp(
        &mut stream,
        Some(host),
        Some(token),
        body,
        &addr.to_string(),
    )
}

#[cfg(unix)]
fn post_mcp_unix_with_timeout(
    path: &Path,
    token: Option<&str>,
    body: &str,
    io_timeout: Duration,
) -> Result<(u16, String), CliError> {
    use std::os::unix::net::UnixStream;

    // Re-check socket type and 0600 permissions on every request to avoid connect-time TOCTOU.
    forma_ax::validate_unix_socket_mode(path).map_err(|err| match err {
        forma_kernel::FormaError::CapabilityDenied { .. } => {
            CliError::new(EXIT_SECURITY, err.to_string())
        }
        other => CliError::new(EXIT_IO, other.to_string()),
    })?;
    if let Some(tok) = token {
        validate_bearer_token(tok)?;
    }
    let mut stream = UnixStream::connect(path)
        .map_err(|err| CliError::new(EXIT_IO, format!("connect {}: {err}", path.display())))?;
    let _ = stream.set_read_timeout(Some(io_timeout));
    let _ = stream.set_write_timeout(Some(io_timeout));
    // Omit `Host` so `LiveAxBridge` substitutes its configured host for both Unix-only and dual listeners.
    write_and_read_http_mcp(&mut stream, None, token, body, &path.display().to_string())
}

#[cfg(windows)]
fn post_mcp_pipe_with_timeout(
    path: &str,
    token: Option<&str>,
    body: &str,
    io_timeout: Duration,
) -> Result<(u16, String), CliError> {
    if let Some(tok) = token {
        validate_bearer_token(tok)?;
    }
    let mut stream = forma_ax::connect_named_pipe(path, io_timeout).map_err(|err| match err {
        forma_kernel::FormaError::CapabilityDenied { .. } => {
            CliError::new(EXIT_SECURITY, err.to_string())
        }
        other => CliError::new(EXIT_IO, other.to_string()),
    })?;
    // Omit `Host` so `LiveAxBridge` applies its local-IPC sentinel while enforcing Origin/Bearer.
    write_and_read_http_mcp(&mut stream, None, token, body, path)
}

/// Execute `forma attach`: verify loopback address, perform `initialize`, then call MCP tool.
pub fn run(config: &AttachConfig) -> Result<(String, i32), CliError> {
    validate_bearer_token(&config.token)?;
    let socket = resolve_loopback(&config.addr)?;
    let host = format_host_header(socket);
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": initialize_params(),
    })
    .to_string();
    let (init_status, init_body) = post_mcp(socket, &host, &config.token, &init_req)?;
    check_http_status("initialize", init_status, &init_body)?;
    let _ = decode_jsonrpc_response(&init_body, 1)?;

    let (tool, args_json) = match &config.action {
        AttachAction::Inspect => (TOOL_INSPECT_TREE, "{}"),
        AttachAction::Audit => (TOOL_AUDIT_ERGONOMICS, "{}"),
        AttachAction::Telemetry => (TOOL_QUERY_TELEMETRY, "{}"),
        AttachAction::Call { tool, args_json } => (tool.as_str(), args_json.as_str()),
    };
    let parsed_args: Value = serde_json::from_str(args_json)
        .map_err(|err| CliError::usage(format!("invalid JSON tool arguments: {err}")))?;
    let call_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": tool,
            "arguments": parsed_args,
        },
    })
    .to_string();
    let (status, body) = post_mcp(socket, &host, &config.token, &call_req)?;
    check_http_status("tool call", status, &body)?;
    let exit = match decode_jsonrpc_response(&body, 2) {
        Ok(result) if result.get("isError").and_then(Value::as_bool) != Some(true) => EXIT_OK,
        Ok(_) | Err(_) => EXIT_GATE,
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

        let http_err =
            parse_target_args(&["--attach".into(), "http://10.0.0.1:9000/mcp".into()]).unwrap_err();
        assert_eq!(http_err.code, EXIT_SECURITY);

        let bad_path =
            parse_target_args(&["--attach".into(), "http://127.0.0.1:9000/other".into()])
                .unwrap_err();
        assert_eq!(bad_path.code, EXIT_USAGE);

        let ok_http =
            parse_target_args(&["--attach".into(), "http://127.0.0.1:9000/mcp".into()]).unwrap();
        assert_eq!(
            ok_http,
            AttachTarget::LoopbackTcp {
                addr: "127.0.0.1:9000".into(),
                token_env: DEFAULT_ATTACH_TOKEN_ENV.into(),
            }
        );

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
            tcp_err
                .message
                .contains("FORMA_DEFINITELY_UNSET_ATTACH_TOKEN_XYZ"),
            "{}",
            tcp_err.message
        );

        let both_err = parse_args(&[
            "--addr".into(),
            "127.0.0.1:9000".into(),
            "--token-env".into(),
            "SOME_VAR".into(),
            "--token".into(),
            "plain".into(),
            "inspect".into(),
        ])
        .unwrap_err();
        assert_eq!(both_err.code, EXIT_USAGE);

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
    fn parse_audit_violations_accepts_array_and_stringified_json_array() {
        let arr = json!({ "checked": 2, "violations": [{ "invariant": "EI-01" }] });
        assert_eq!(parse_audit_violations(&arr).unwrap().len(), 1);

        let stringified = json!({
            "checked": 2,
            "violations": "[{\"invariant\":\"EI-02\"},{\"invariant\":\"EI-04\"}]",
            "boundary": UI_STATE_BOUNDARY,
        });
        assert_eq!(parse_audit_violations(&stringified).unwrap().len(), 2);

        let bad_str = json!({ "checked": 1, "violations": "not-json" });
        assert_eq!(parse_audit_violations(&bad_str).unwrap_err().code, EXIT_IO);

        let non_array_str = json!({ "checked": 1, "violations": "{\"a\":1}" });
        assert_eq!(
            parse_audit_violations(&non_array_str).unwrap_err().code,
            EXIT_IO
        );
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

    #[test]
    fn attach_windows_named_pipe_roundtrip() {
        struct DuplexBuf {
            read: std::io::Cursor<Vec<u8>>,
            written: Vec<u8>,
        }
        impl Read for DuplexBuf {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.read.read(buf)
            }
        }
        impl Write for DuplexBuf {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.written.extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let target =
            parse_target_args(&["--attach".into(), r"pipe://\\.\pipe\forma-ax-test".into()])
                .unwrap();
        assert_eq!(
            target,
            AttachTarget::NamedPipe {
                path: r"\\.\pipe\forma-ax-test".into(),
                token: None,
            }
        );

        let remote_err = parse_target_args(&[
            "--attach".into(),
            r"pipe://\\evil\pipe\forma-ax-test".into(),
        ])
        .unwrap_err();
        assert_eq!(remote_err.code, EXIT_SECURITY);

        let bad_tok = validate_bearer_token("secret\r\nX-Injected: 1").unwrap_err();
        assert_eq!(bad_tok.code, EXIT_AUTH);

        let http_reply = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 46\r\n\r\n{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"n\":\"Save\"}}";
        let mut duplex = DuplexBuf {
            read: std::io::Cursor::new(http_reply.to_vec()),
            written: Vec::new(),
        };
        let req_body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"forma/inspect_tree","arguments":{}}}"#;
        let (status, body) =
            write_and_read_http_mcp(&mut duplex, None, Some("secret"), req_body, "pipe").unwrap();
        assert_eq!(status, 200);
        assert_eq!(body.len(), 46, "{body}");
        let decoded = decode_jsonrpc_response(&body, 1).unwrap();
        assert_eq!(decoded["n"], "Save", "{decoded}");
        let req_text = String::from_utf8(duplex.written).unwrap();
        assert!(
            req_text.contains("Authorization: Bearer secret\r\n"),
            "{req_text}"
        );
        assert!(!req_text.contains("Host:"), "{req_text}");

        #[cfg(not(windows))]
        {
            let err = ProtocolSession::connect(&target)
                .err()
                .expect("expected pipe:// rejection on non-Windows");
            assert_eq!(err.code, EXIT_USAGE);
        }

        #[cfg(windows)]
        {
            let pipe_name = format!(r"\\.\pipe\forma-ax-unit-{}", std::process::id());
            let mut bridge = LiveAxBridge::from_config(forma_ax::LiveAxConfig {
                tcp_addr: None,
                unix_socket: None,
                named_pipe: Some(pipe_name.clone()),
                bearer_token: "pipe-secret".into(),
                profile: SessionProfile::ReadOnly,
            })
            .unwrap();
            assert_eq!(
                bridge.named_pipe_name().as_deref(),
                Some(pipe_name.as_str())
            );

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

            let pipe_ok = pipe_name.clone();
            let pipe_bad = pipe_name.clone();
            let client = thread::spawn(move || {
                let good = AttachTarget::NamedPipe {
                    path: pipe_ok,
                    token: Some("pipe-secret".into()),
                };
                let result = send_tool_call(&good, TOOL_INSPECT_TREE, json!({}))?;
                let bad = AttachTarget::NamedPipe {
                    path: pipe_bad,
                    token: Some("wrong".into()),
                };
                let auth_err = ProtocolSession::connect(&bad)
                    .err()
                    .expect("expected auth rejection for wrong token");
                Ok::<_, CliError>((result, auth_err.code))
            });

            let deadline = Instant::now() + Duration::from_secs(3);
            while !client.is_finished() && Instant::now() < deadline {
                let _ = bridge.poll_once(&mut ctx).unwrap();
                thread::sleep(Duration::from_millis(5));
            }
            let (result, bad_code) = client.join().unwrap().unwrap();
            assert!(result.to_string().contains("Save"), "{result}");
            assert_eq!(bad_code, EXIT_AUTH);

            let crlf_err = post_mcp_pipe(&pipe_name, Some("tok\r\nX: 1"), "{}").unwrap_err();
            assert_eq!(crlf_err.code, EXIT_AUTH);
        }
    }
}
