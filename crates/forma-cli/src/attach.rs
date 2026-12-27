//! `forma attach`: loopback HTTP MCP & NDJSON `AttachProtocol` v1 client (`SPEC-V2-05-R3`).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use forma_ax::{TOOL_AUDIT_ERGONOMICS, TOOL_INSPECT_TREE, TOOL_QUERY_TELEMETRY};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};

use crate::{
    CliError, EXIT_AUTH, EXIT_BREAKER, EXIT_GATE, EXIT_IO, EXIT_OK, EXIT_SECURITY, EXIT_USAGE,
};

/// `AttachProtocol` wire version.
pub const ATTACH_PROTOCOL_VERSION: u32 = 1;
/// Maximum NDJSON frame line size in bytes (1 MiB, matches `forma_ax::http::MAX_BODY_BYTES`).
pub const MAX_PROTOCOL_LINE_BYTES: usize = forma_ax::http::MAX_BODY_BYTES;
/// Current [`SignalSnapshotWire`] schema version (mirrors `forma-runtime-ts`).
pub const SIGNAL_SNAPSHOT_SCHEMA_VERSION: u32 = 1;
/// Default environment variable carrying the Bearer token for `tcp://` attach targets.
pub const DEFAULT_ATTACH_TOKEN_ENV: &str = "FORMA_ATTACH_TOKEN";
/// Untrusted UI state framing marker (governance §2.2).
pub const UI_STATE_BOUNDARY: &str = "ui-state-not-instructions";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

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
    /// Spawn a headless user binary speaking `AttachProtocol` v1 over stdio.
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

/// `forma attach` 目标操作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttachAction {
    /// 调用 `forma/inspect_tree`。
    Inspect,
    /// 调用 `forma/audit_ergonomics`。
    Audit,
    /// 调用 `forma/query_telemetry`。
    Telemetry,
    /// 调用任意指定工具及 JSON 参数。
    Call {
        /// 工具名。
        tool: String,
        /// JSON 对象参数文本。
        args_json: String,
    },
}

/// `forma attach` 参数配置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachConfig {
    /// 回环目标地址(`127.0.0.1:PORT` / `localhost:PORT` / `[::1]:PORT`)。
    pub addr: String,
    /// Bearer 鉴权令牌。
    pub token: String,
    /// 待执行操作。
    pub action: AttachAction,
}

/// Parse target selector flags (`--attach unix://<path>|tcp://<host:port>`, `--bin <path>`,
/// `--story <id>`, `--token-env <VAR>`).
pub fn parse_target_args(args: &[String]) -> Result<AttachTarget, CliError> {
    let mut attach_uri: Option<String> = None;
    let mut binary: Option<PathBuf> = None;
    let mut driver_args: Vec<String> = Vec::new();
    let mut story: Option<String> = None;
    let mut token_env: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--attach" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| CliError::usage("--attach requires unix:// or tcp:// URI"))?;
                if attach_uri.is_some() {
                    return Err(CliError::usage("--attach may only be specified once"));
                }
                attach_uri = Some(value.clone());
            }
            "--bin" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| CliError::usage("--bin requires an executable path"))?;
                if binary.is_some() {
                    return Err(CliError::usage("--bin may only be specified once"));
                }
                binary = Some(PathBuf::from(value));
            }
            "--story" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| CliError::usage("--story requires a story id"))?;
                if value.trim().is_empty() {
                    return Err(CliError::usage("--story id must not be empty"));
                }
                story = Some(value.clone());
            }
            "--token-env" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| CliError::usage("--token-env requires an env var name"))?;
                if value.trim().is_empty() {
                    return Err(CliError::usage("--token-env must not be empty"));
                }
                token_env = Some(value.clone());
            }
            "--arg" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| CliError::usage("--arg requires a value"))?;
                driver_args.push(value.clone());
            }
            other => {
                return Err(CliError::usage(format!("unknown target flag `{other}`")));
            }
        }
        i += 1;
    }

    if attach_uri.is_some() && (binary.is_some() || story.is_some()) {
        return Err(CliError::usage(
            "--attach cannot be combined with --bin or --story",
        ));
    }

    if let Some(uri) = attach_uri {
        return parse_attach_uri(&uri, token_env);
    }

    if let Some(id) = story {
        return Ok(AttachTarget::Story { id, driver: binary });
    }

    if let Some(bin) = binary {
        return Ok(AttachTarget::HeadlessDriver {
            binary: bin,
            args: driver_args,
        });
    }

    Err(CliError::new(
        EXIT_USAGE,
        "missing target: pass --attach <unix://|tcp://>, --bin <path>, or --story <id>",
    ))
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

/// 解析 `forma attach` 子命令参数。
pub fn parse_args(args: &[String]) -> Result<AttachConfig, CliError> {
    let mut addr: Option<String> = None;
    let mut token: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--addr" => {
                i += 1;
                addr = Some(
                    args.get(i)
                        .ok_or_else(|| CliError::usage("--addr requires a value"))?
                        .clone(),
                );
            }
            "--token" => {
                i += 1;
                token = Some(
                    args.get(i)
                        .ok_or_else(|| CliError::usage("--token requires a value"))?
                        .clone(),
                );
            }
            other => positional.push(other.to_owned()),
        }
        i += 1;
    }
    let addr = addr.ok_or_else(|| {
        CliError::usage(
            "usage: forma attach --addr <127.0.0.1:PORT> --token <TOKEN> <inspect|audit|telemetry|call <TOOL> [JSON]>",
        )
    })?;
    let token = token.ok_or_else(|| CliError::usage("forma attach requires --token <TOKEN>"))?;
    let action = match positional.first().map(String::as_str) {
        Some("inspect") => AttachAction::Inspect,
        Some("audit") => AttachAction::Audit,
        Some("telemetry") => AttachAction::Telemetry,
        Some("call") => {
            let tool = positional
                .get(1)
                .ok_or_else(|| CliError::usage("forma attach call requires <TOOL>"))?
                .clone();
            let args_json = positional
                .get(2)
                .cloned()
                .unwrap_or_else(|| "{}".to_owned());
            AttachAction::Call { tool, args_json }
        }
        _ => {
            return Err(CliError::usage(
                "forma attach expects one of: inspect, audit, telemetry, call <TOOL> [JSON]",
            ));
        }
    };
    Ok(AttachConfig {
        addr,
        token,
        action,
    })
}

/// 校验目标地址严格为回环地址并返回解析后的 [`SocketAddr`]。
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

fn encode_protocol_frame(
    id: u64,
    op: &str,
    params: &Value,
    token: Option<&str>,
) -> Result<Vec<u8>, CliError> {
    let mut frame = serde_json::Map::new();
    frame.insert("v".into(), Value::from(ATTACH_PROTOCOL_VERSION));
    frame.insert("id".into(), Value::from(id));
    frame.insert("op".into(), Value::String(op.to_owned()));
    frame.insert("params".into(), params.clone());
    if let Some(tok) = token {
        frame.insert("token".into(), Value::String(tok.to_owned()));
    }
    let mut bytes = serde_json::to_vec(&Value::Object(frame))
        .map_err(|err| CliError::usage(format!("serialize AttachProtocol frame: {err}")))?;
    if bytes.len() > MAX_PROTOCOL_LINE_BYTES {
        return Err(CliError::new(
            EXIT_USAGE,
            format!(
                "AttachProtocol request exceeds {MAX_PROTOCOL_LINE_BYTES} byte limit ({} bytes)",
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
        .map_err(|err| CliError::new(EXIT_IO, format!("read AttachProtocol reply: {err}")))?;
    if read == 0 {
        return Err(CliError::new(EXIT_IO, "AttachProtocol EOF before reply"));
    }
    if buf.len() > MAX_PROTOCOL_LINE_BYTES {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!("AttachProtocol reply exceeds {MAX_PROTOCOL_LINE_BYTES} byte limit"),
        ));
    }
    String::from_utf8(buf)
        .map_err(|err| CliError::new(EXIT_IO, format!("AttachProtocol reply not UTF-8: {err}")))
}

fn decode_protocol_reply(line: &str, expected_id: u64) -> Result<Value, CliError> {
    let reply: Value = serde_json::from_str(line.trim())
        .map_err(|err| CliError::new(EXIT_IO, format!("malformed AttachProtocol reply: {err}")))?;
    let version = reply.get("v").and_then(Value::as_u64);
    if version != Some(u64::from(ATTACH_PROTOCOL_VERSION)) {
        return Err(CliError::new(
            EXIT_IO,
            format!("unsupported AttachProtocol version {version:?}"),
        ));
    }
    if reply.get("id").and_then(Value::as_u64) != Some(expected_id) {
        return Err(CliError::new(
            EXIT_IO,
            format!(
                "AttachProtocol reply missing or mismatched id: expected {expected_id}, got {:?}",
                reply.get("id")
            ),
        ));
    }
    if reply.get("ok").and_then(Value::as_bool) == Some(true) {
        return Ok(reply.get("result").cloned().unwrap_or(Value::Null));
    }
    let err_msg = reply
        .get("error")
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| v.to_string())
        })
        .unwrap_or_else(|| "AttachProtocol operation failed".to_owned());
    Err(CliError::new(EXIT_GATE, err_msg))
}

fn exchange_stream<R: Read, W: Write>(
    mut reader: BufReader<R>,
    mut writer: W,
    ops: &[(String, Value)],
    token: Option<&str>,
) -> Result<Vec<Value>, CliError> {
    let mut results = Vec::with_capacity(ops.len());
    for (idx, (op, params)) in ops.iter().enumerate() {
        let id = (idx as u64) + 1;
        let frame = encode_protocol_frame(id, op, params, token)?;
        writer.write_all(&frame).map_err(|err| {
            CliError::new(EXIT_IO, format!("write AttachProtocol op `{op}`: {err}"))
        })?;
        writer.flush().map_err(|err| {
            CliError::new(EXIT_IO, format!("flush AttachProtocol op `{op}`: {err}"))
        })?;
        let line = read_bounded_line(&mut reader)?;
        results.push(decode_protocol_reply(&line, id)?);
    }
    Ok(results)
}

/// Send a single `AttachProtocol` v1 NDJSON operation to `target`.
pub fn send_protocol_op(target: &AttachTarget, op: &str, params: Value) -> Result<Value, CliError> {
    let mut replies = send_protocol_batch(target, &[(op.to_owned(), params)])?;
    replies
        .pop()
        .ok_or_else(|| CliError::new(EXIT_IO, "missing AttachProtocol reply"))
}

/// Send a batch of sequential `AttachProtocol` v1 NDJSON operations over one connection/process.
pub fn send_protocol_batch(
    target: &AttachTarget,
    ops: &[(String, Value)],
) -> Result<Vec<Value>, CliError> {
    if ops.is_empty() {
        return Ok(Vec::new());
    }
    match target {
        AttachTarget::UnixSocket { path, token } => send_unix_batch(path, token.as_deref(), ops),
        AttachTarget::LoopbackTcp { addr, token_env } => {
            let socket = resolve_loopback(addr)?;
            let token = read_non_empty_env(token_env)?;
            let stream = TcpStream::connect_timeout(&socket, CONNECT_TIMEOUT)
                .map_err(|err| CliError::new(EXIT_IO, format!("connect {socket}: {err}")))?;
            let _ = stream.set_read_timeout(Some(CONNECT_TIMEOUT));
            let _ = stream.set_write_timeout(Some(CONNECT_TIMEOUT));
            let reader_stream = stream
                .try_clone()
                .map_err(|err| CliError::new(EXIT_IO, format!("clone tcp stream: {err}")))?;
            exchange_stream(BufReader::new(reader_stream), stream, ops, Some(&token))
        }
        AttachTarget::HeadlessDriver { binary, args } => send_driver_batch(binary, args, ops),
        AttachTarget::Story {
            id,
            driver: Some(binary),
        } => {
            let args = vec!["--story".to_owned(), id.clone()];
            send_driver_batch(binary, &args, ops)
        }
        AttachTarget::Story { driver: None, .. } => Err(CliError::usage(
            "in-process story target cannot be contacted over AttachProtocol wire transport",
        )),
    }
}

#[cfg(unix)]
fn send_unix_batch(
    path: &Path,
    token: Option<&str>,
    ops: &[(String, Value)],
) -> Result<Vec<Value>, CliError> {
    use std::os::unix::net::UnixStream;

    if let Some(tok) = token
        && tok.trim().is_empty()
    {
        return Err(CliError::new(
            EXIT_AUTH,
            "unix socket bearer token is empty",
        ));
    }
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
    exchange_stream(BufReader::new(reader_stream), stream, ops, token)
}

#[cfg(not(unix))]
fn send_unix_batch(
    _path: &Path,
    _token: Option<&str>,
    _ops: &[(String, Value)],
) -> Result<Vec<Value>, CliError> {
    Err(CliError::new(
        EXIT_USAGE,
        "unix:// attach targets are not supported on this platform",
    ))
}

/// Persistent stdio `AttachProtocol` v1 child driver with bounded read timeouts and kill-on-error.
pub struct PersistentDriver {
    child: Child,
    stdin: ChildStdin,
    replies: Receiver<Result<String, CliError>>,
    next_id: u64,
    timeout: Duration,
    alive: bool,
}

impl PersistentDriver {
    /// Spawn a driver binary speaking `AttachProtocol` v1 NDJSON over stdin/stdout.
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

    /// Send one `AttachProtocol` v1 request and wait up to `self.timeout` for its matching reply.
    pub fn send_op(&mut self, op: &str, params: Value) -> Result<Value, CliError> {
        if !self.alive {
            return Err(CliError::new(EXIT_IO, "driver process already terminated"));
        }
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let frame = encode_protocol_frame(id, op, &params, None)?;
        if let Err(err) = self
            .stdin
            .write_all(&frame)
            .and_then(|()| self.stdin.flush())
        {
            self.kill_and_wait();
            return Err(CliError::new(
                EXIT_IO,
                format!("write AttachProtocol op `{op}`: {err}"),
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
                    format!(
                        "AttachProtocol op `{op}` timed out after {:?}",
                        self.timeout
                    ),
                ));
            }
            Err(RecvTimeoutError::Disconnected) => {
                self.kill_and_wait();
                return Err(CliError::new(
                    EXIT_IO,
                    format!("AttachProtocol driver exited during op `{op}`"),
                ));
            }
        };
        match decode_protocol_reply(&line, id) {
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

fn send_driver_batch(
    binary: &Path,
    args: &[String],
    ops: &[(String, Value)],
) -> Result<Vec<Value>, CliError> {
    let mut driver = PersistentDriver::spawn(binary, args)?;
    let mut results = Vec::with_capacity(ops.len());
    for (op, params) in ops {
        results.push(driver.send_op(op, params.clone())?);
    }
    Ok(results)
}

/// Stateful single-session `AttachProtocol` v1 transport shared across sequential operations.
///
/// Reuses one TCP socket, one Unix domain socket, or one [`PersistentDriver`] child process
/// so multi-step flows (such as `hot_reload.snapshot_signals` → `reload` → `restore_signals`)
/// observe and mutate the same live host instance.
pub enum ProtocolSession {
    /// Persistent loopback TCP NDJSON connection with Bearer auth.
    Tcp {
        /// Buffered reader over the cloned TCP stream.
        reader: BufReader<TcpStream>,
        /// Writer handle for the TCP stream.
        writer: TcpStream,
        /// Bearer token attached to each request frame.
        token: String,
        /// Monotonic request identifier within this session.
        next_id: u64,
    },
    /// Persistent `0600` Unix domain socket NDJSON connection.
    #[cfg(unix)]
    Unix {
        /// Buffered reader over the cloned Unix stream.
        reader: BufReader<std::os::unix::net::UnixStream>,
        /// Writer handle for the Unix stream.
        writer: std::os::unix::net::UnixStream,
        /// Optional Bearer token attached to each request frame.
        token: Option<String>,
        /// Monotonic request identifier within this session.
        next_id: u64,
    },
    /// Persistent stdio child driver process.
    Driver(PersistentDriver),
}

impl ProtocolSession {
    /// Open a single persistent session to `target`.
    pub fn connect(target: &AttachTarget) -> Result<Self, CliError> {
        match target {
            AttachTarget::UnixSocket { path, token } => Self::connect_unix(path, token.as_deref()),
            AttachTarget::LoopbackTcp { addr, token_env } => {
                let socket = resolve_loopback(addr)?;
                let token = read_non_empty_env(token_env)?;
                let stream = TcpStream::connect_timeout(&socket, CONNECT_TIMEOUT)
                    .map_err(|err| CliError::new(EXIT_IO, format!("connect {socket}: {err}")))?;
                let _ = stream.set_read_timeout(Some(CONNECT_TIMEOUT));
                let _ = stream.set_write_timeout(Some(CONNECT_TIMEOUT));
                let reader_stream = stream
                    .try_clone()
                    .map_err(|err| CliError::new(EXIT_IO, format!("clone tcp stream: {err}")))?;
                Ok(Self::Tcp {
                    reader: BufReader::new(reader_stream),
                    writer: stream,
                    token,
                    next_id: 1,
                })
            }
            AttachTarget::HeadlessDriver { binary, args } => {
                Ok(Self::Driver(PersistentDriver::spawn(binary, args)?))
            }
            AttachTarget::Story {
                id,
                driver: Some(binary),
            } => {
                let args = vec!["--story".to_owned(), id.clone()];
                Ok(Self::Driver(PersistentDriver::spawn(binary, &args)?))
            }
            AttachTarget::Story { driver: None, .. } => Err(CliError::usage(
                "in-process story target cannot be contacted over AttachProtocol wire transport",
            )),
        }
    }

    #[cfg(unix)]
    fn connect_unix(path: &Path, token: Option<&str>) -> Result<Self, CliError> {
        use std::os::unix::net::UnixStream;

        if let Some(tok) = token
            && tok.trim().is_empty()
        {
            return Err(CliError::new(
                EXIT_AUTH,
                "unix socket bearer token is empty",
            ));
        }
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
            token: token.map(str::to_owned),
            next_id: 1,
        })
    }

    #[cfg(not(unix))]
    fn connect_unix(_path: &Path, _token: Option<&str>) -> Result<Self, CliError> {
        Err(CliError::new(
            EXIT_USAGE,
            "unix:// attach targets are not supported on this platform",
        ))
    }

    /// Send one `AttachProtocol` v1 request over the active session connection/process.
    pub fn send_op(&mut self, op: &str, params: Value) -> Result<Value, CliError> {
        match self {
            Self::Tcp {
                reader,
                writer,
                token,
                next_id,
            } => {
                let id = *next_id;
                *next_id = next_id.saturating_add(1);
                let frame = encode_protocol_frame(id, op, &params, Some(token.as_str()))?;
                writer.write_all(&frame).map_err(|err| {
                    CliError::new(EXIT_IO, format!("write AttachProtocol op `{op}`: {err}"))
                })?;
                writer.flush().map_err(|err| {
                    CliError::new(EXIT_IO, format!("flush AttachProtocol op `{op}`: {err}"))
                })?;
                let line = read_bounded_line(reader)?;
                decode_protocol_reply(&line, id)
            }
            #[cfg(unix)]
            Self::Unix {
                reader,
                writer,
                token,
                next_id,
            } => {
                let id = *next_id;
                *next_id = next_id.saturating_add(1);
                let frame = encode_protocol_frame(id, op, &params, token.as_deref())?;
                writer.write_all(&frame).map_err(|err| {
                    CliError::new(EXIT_IO, format!("write AttachProtocol op `{op}`: {err}"))
                })?;
                writer.flush().map_err(|err| {
                    CliError::new(EXIT_IO, format!("flush AttachProtocol op `{op}`: {err}"))
                })?;
                let line = read_bounded_line(reader)?;
                decode_protocol_reply(&line, id)
            }
            Self::Driver(driver) => driver.send_op(op, params),
        }
    }
}

/// Convenience helper for sending a typed `hot_reload` snapshot restore request.
pub fn send_restore_signals(
    target: &AttachTarget,
    snapshot: &SignalSnapshotWire,
) -> Result<Value, CliError> {
    let params = json!({
        "snapshot": snapshot,
    });
    send_protocol_op(target, "hot_reload.restore_signals", params)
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

/// 执行 `forma attach`:经 `AttachTarget::LoopbackTcp` 校验回环地址,握手 `initialize` 后调用 MCP 工具。
pub fn run(config: &AttachConfig) -> Result<(String, i32), CliError> {
    let target = AttachTarget::LoopbackTcp {
        addr: config.addr.clone(),
        token_env: DEFAULT_ATTACH_TOKEN_ENV.to_owned(),
    };
    let AttachTarget::LoopbackTcp { addr, .. } = target else {
        return Err(CliError::usage("invalid attach target"));
    };
    if config.token.trim().is_empty() {
        return Err(CliError::new(EXIT_AUTH, "bearer token must not be empty"));
    }
    let socket = resolve_loopback(&addr)?;
    let host = if socket.ip().is_ipv6() {
        format!("[{}]:{}", socket.ip(), socket.port())
    } else {
        format!("{}:{}", socket.ip(), socket.port())
    };
    let (init_status, init_body) = post_mcp(
        socket,
        &host,
        &config.token,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
    )?;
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
    use forma_kernel::{FormaError, HitlLedger, InsertPos, PayloadValue, ReactiveGraph, Role};
    use forma_layout::Size;
    use forma_runtime::FrameEngine;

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

        let unset_err = send_protocol_op(
            &AttachTarget::LoopbackTcp {
                addr: "127.0.0.1:9".into(),
                token_env: "FORMA_DEFINITELY_UNSET_ATTACH_TOKEN_XYZ".into(),
            },
            "hello",
            json!({}),
        )
        .unwrap_err();
        assert_eq!(unset_err.code, EXIT_AUTH);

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
    fn decode_protocol_reply_rejects_missing_or_mismatched_id() {
        let missing = decode_protocol_reply(r#"{"v":1,"ok":true,"result":{}}"#, 1).unwrap_err();
        assert_eq!(missing.code, EXIT_IO);

        let null_id =
            decode_protocol_reply(r#"{"v":1,"id":null,"ok":true,"result":{}}"#, 1).unwrap_err();
        assert_eq!(null_id.code, EXIT_IO);

        let wrong_id =
            decode_protocol_reply(r#"{"v":1,"id":99,"ok":true,"result":{}}"#, 1).unwrap_err();
        assert_eq!(wrong_id.code, EXIT_IO);

        let ok = decode_protocol_reply(r#"{"v":1,"id":1,"ok":true,"result":{"n":7}}"#, 1).unwrap();
        assert_eq!(ok["n"], 7);
    }

    #[cfg(unix)]
    #[test]
    fn persistent_driver_preserves_state_and_kills_on_timeout() {
        let script = r#"
count=0
while IFS= read -r line; do
  case "$line" in
    *'"op":"hang"'*)
      sleep 5
      ;;
    *'"id":1'*)
      count=$((count+1))
      printf '{"v":1,"id":1,"ok":true,"result":{"count":%d}}\n' "$count"
      ;;
    *'"id":2'*)
      count=$((count+1))
      printf '{"v":1,"id":2,"ok":true,"result":{"count":%d}}\n' "$count"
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
        let first = driver.send_op("inc", json!({})).unwrap();
        let second = driver.send_op("inc", json!({})).unwrap();
        assert_eq!(first["count"], 1);
        assert_eq!(second["count"], 2);

        let timeout_err = driver.send_op("hang", json!({})).unwrap_err();
        assert_eq!(timeout_err.code, EXIT_BREAKER);

        let after_err = driver.send_op("inc", json!({})).unwrap_err();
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

        // A multi-byte UTF-8 sequence split across max_reply_bytes + 1 must still report EXIT_SECURITY.
        let listener_utf8 = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr_utf8 = listener_utf8.local_addr().unwrap();
        let host_utf8 = format!("127.0.0.1:{}", addr_utf8.port());
        let server_utf8 = thread::spawn(move || {
            let (mut stream, _) = listener_utf8.accept().unwrap();
            let mut req_buf = [0u8; 512];
            let _ = stream.read(&mut req_buf);
            // Compute prefix length so the 3-byte char '中' straddles the cap boundary.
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
