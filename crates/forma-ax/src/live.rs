//! 非阻塞回环 HTTP / Unix Domain Socket / Windows Named Pipe MCP 实时桥(`LiveAxBridge`):供任意运行中 FormaUI 应用挂载。
//!
//! 复用 [`crate::http`] 的请求解析、SSE 编码与 K8 守卫(`Host` / `Origin` / 常量时间 `Bearer`)
//! 以及 [`GovernedSession::handle_request`] 的治理分发,零新增外部依赖。
//!
//! 仅绑定 Unix socket 或 Windows named pipe(`pipe://`)的 [`LiveAxConfig`] 实例应使用
//! [`LiveAxBridge::tcp_addr`]、[`LiveAxBridge::unix_socket_path`] 与
//! [`LiveAxBridge::named_pipe_name`] 查询绑定端点;[`LiveAxBridge::local_addr`] 仅在 TCP
//! 已绑定时返回真实地址。

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use forma_kernel::FormaError;
use forma_runtime::FrameEngine;
use forma_runtime::reactor::AsyncSignal;

use crate::compact::{CompactDiff, CompactProjector};
use crate::governance::AuditVerdict;
use crate::http::{
    MAX_BODY_BYTES, MAX_HEADER_BYTES, parse_request, response, sse_frame, sse_headers,
    validate_http_request,
};
use crate::journal::{AuditJournal, DevReloadAuditMeta};
use crate::{AxContext, AxServer, GovernedSession, SessionProfile};

/// Minimum interval between emitted SSE `semantics_diff` frames (30 Hz cap).
pub const SSE_MIN_INTERVAL_NS: u64 = 33_333_333;
/// 单次 `poll_once` 最多处理的 HTTP 请求尝试数(保护 UI 帧预算)。
const MAX_REQUESTS_PER_POLL: usize = 16;
/// Maximum number of parsed, authenticated requests buffered off the UI thread.
const MAX_PENDING_REQUESTS: usize = 32;
/// Maximum number of JSON-RPC lines permitted inside a single HTTP `POST` body.
const MAX_RPC_LINES_PER_BODY: usize = 16;
/// Maximum concurrent off-thread HTTP reader workers.
const MAX_IN_FLIGHT_READERS: usize = 16;
/// Maximum number of concurrent SSE subscriber streams.
const MAX_SSE_CLIENTS: usize = 8;
/// 单条连接读写超时(毫秒)。
const IO_TIMEOUT: Duration = Duration::from_millis(200);
/// Idle sleep for the background accept loop (bounds shutdown latency without spinning).
const LISTENER_IDLE_SLEEP: Duration = Duration::from_millis(2);
/// Maximum time a background reader thread waits for the UI thread to answer an RPC.
const REPLY_WAIT_TIMEOUT: Duration = Duration::from_secs(5);
/// Poll slice while waiting for an RPC reply so shutdown exits promptly.
const REPLY_POLL_SLICE: Duration = Duration::from_millis(50);
/// Method name matched for opt-in `forma dev` hot-reload routing (`SPEC-V4-05-R4`).
const METHOD_DEV_RELOAD_SCRIPT: &str = "dev/reload_script";
/// Actor label recorded for live bridge audit entries.
const LIVE_ACTOR: &str = "live-mcp";
/// Session label recorded for live bridge audit entries.
const LIVE_SESSION: &str = "live";
/// Bounded queue depth for pending hot-reload RPCs.
const MAX_PENDING_DEV_RELOADS: usize = 4;

/// Explicit authorization policy for `dev/reload_script` on [`LiveAxBridge`]
/// (`SPEC-V6-01-R1`, `ADR-025` non-breaking alternative to extending [`SessionProfile`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DevReloadPolicy {
    /// Fail-closed default: reject `dev/reload_script` with `-32604` even when
    /// [`LiveAxBridge::with_dev_reload`] is enabled on [`SessionProfile::Sandbox`].
    #[default]
    Disabled,
    /// Explicit dev-mode opt-in: allow `dev/reload_script` only when the session profile
    /// is not [`SessionProfile::ReadOnly`] and a writable [`AuditJournal`] is attached.
    AllowExplicitDev,
}

impl DevReloadPolicy {
    const fn as_u8(self) -> u8 {
        match self {
            Self::Disabled => 0,
            Self::AllowExplicitDev => 1,
        }
    }

    const fn from_u8(raw: u8) -> Self {
        match raw {
            1 => Self::AllowExplicitDev,
            _ => Self::Disabled,
        }
    }
}

type SharedJournalSlot = Arc<Mutex<Option<Arc<Mutex<AuditJournal>>>>>;
/// Maximum raw `.fuic` v2 binary payload accepted per hot reload (512 KiB; `SPEC-V5-06-R4`).
pub const MAX_RELOAD_FUIC_BYTES: usize = 512 * 1024;
/// Maximum base64-encoded length for `MAX_RELOAD_FUIC_BYTES` (`ceil(512 KiB / 3) * 4`).
pub const MAX_RELOAD_FUIC_BASE64_CHARS: usize = 699_052;

/// Decode a `dev/reload_script` `fuic_base64` payload in L4 `forma-ax` and apply it atomically
/// to `(executor, engine)` via [`forma_runtime::UiCommandExecutor::apply_bytes_rollback_safe`].
///
/// Keeps `serde_json` and `base64` decoding strictly inside L4 (`ADR-018`) while returning a
/// `DevReloadOutcome`-compatible JSON object on both commit and rollback-safe rejection so the
/// host PID stays alive across malformed mid-edit `.fuic` writes (`SPEC-V5-06-R4`).
///
/// # Errors
/// Returns `(jsonrpc_code, message)` for invalid/missing/oversized protocol parameters.
pub fn dispatch_fuic_reload_rpc(
    executor: &mut forma_runtime::UiCommandExecutor,
    engine: &mut forma_runtime::FrameEngine,
    params: &serde_json::Value,
) -> Result<serde_json::Value, (i64, String)> {
    use base64::Engine as _;

    let obj = params.as_object().ok_or_else(|| {
        (
            -32602,
            "dev/reload_script params must be an object".to_owned(),
        )
    })?;
    if obj.contains_key("bundle") || obj.contains_key("dtcg_json") {
        return Err((
            -32602,
            "fuic_base64 cannot be combined with bundle or dtcg_json".to_owned(),
        ));
    }
    let Some(b64_val) = obj.get("fuic_base64") else {
        return Err((-32602, "missing fuic_base64 parameter".to_owned()));
    };
    let Some(b64) = b64_val.as_str() else {
        return Err((-32602, "fuic_base64 must be a string".to_owned()));
    };
    if b64.is_empty() {
        return Err((-32602, "fuic_base64 must not be empty".to_owned()));
    }
    if b64.len() > MAX_RELOAD_FUIC_BASE64_CHARS {
        return Err((
            -32602,
            format!("fuic_base64 exceeds {MAX_RELOAD_FUIC_BASE64_CHARS} char limit"),
        ));
    }

    let started = std::time::Instant::now();
    let pid = std::process::id();
    let bytes = match base64::engine::general_purpose::STANDARD.decode(b64) {
        Ok(b) => b,
        Err(err) => {
            let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            return Ok(serde_json::json!({
                "ok": false,
                "pid": pid,
                "elapsed_ms": elapsed_ms,
                "commands_applied": 0,
                "root_id": executor.root_command_id().map(|id| id.0),
                "restored": 0,
                "skipped": 0,
                "tokens_applied": false,
                "error": {
                    "stage": "fuic_decode",
                    "message": format!("invalid base64 payload: {err}"),
                    "stack": "",
                }
            }));
        }
    };
    if bytes.len() > MAX_RELOAD_FUIC_BYTES {
        return Err((
            -32602,
            format!("decoded .fuic payload exceeds {MAX_RELOAD_FUIC_BYTES} byte limit"),
        ));
    }

    let wire_ok = forma_runtime::decode_batch(&bytes).is_ok();
    match executor.apply_bytes_rollback_safe(engine, &bytes) {
        Ok(report) => {
            let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            Ok(serde_json::json!({
                "ok": true,
                "pid": pid,
                "elapsed_ms": elapsed_ms,
                "commands_applied": report.commands_applied,
                "root_id": report.root.0,
                "node_count": report.node_count,
                "restored": 0,
                "skipped": 0,
                "tokens_applied": false,
                "error": serde_json::Value::Null,
            }))
        }
        Err(err) => {
            let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            let stage = if wire_ok { "fuic_apply" } else { "fuic_decode" };
            Ok(serde_json::json!({
                "ok": false,
                "pid": pid,
                "elapsed_ms": elapsed_ms,
                "commands_applied": 0,
                "root_id": executor.root_command_id().map(|id| id.0),
                "restored": 0,
                "skipped": 0,
                "tokens_applied": false,
                "error": {
                    "stage": stage,
                    "message": err.to_string(),
                    "stack": "",
                }
            }))
        }
    }
}

/// Configuration for [`LiveAxBridge::from_config`].
#[derive(Clone, Debug)]
pub struct LiveAxConfig {
    /// Optional loopback TCP bind address (`127.0.0.1` / `::1`).
    pub tcp_addr: Option<SocketAddr>,
    /// Optional Unix domain socket path (`0600` permissions enforced on Unix).
    pub unix_socket: Option<PathBuf>,
    /// Optional local Windows named-pipe endpoint (`\\.\pipe\forma-ax-<id>`).
    pub named_pipe: Option<String>,
    /// Required non-empty Bearer authentication token.
    pub bearer_token: String,
    /// Session risk profile (`ReadOnly` or `Sandbox`).
    pub profile: SessionProfile,
}

/// Coalesced semantic diff payload emitted to SSE subscribers at ≤ 30 Hz.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemanticsEvent {
    /// Monotonically increasing emitted semantics generation.
    pub semantics_gen: u64,
    /// Host frame sequence number when this event was produced.
    pub frame_seq: u64,
    /// Host monotonic timestamp in nanoseconds.
    pub timestamp_ns: u64,
    /// Bounded `@eN` compact semantic diff text.
    pub diff: String,
}

/// Validate that a Unix socket path is a non-symlink socket with no group or other
/// permission bits set (`mode & 0o077 == 0`).
///
/// # Errors
///
/// Returns [`FormaError::CapabilityDenied`] if the path is a symlink, not a socket, or has
/// group/other permission bits set; returns [`FormaError::InvalidOperation`] if metadata
/// cannot be read.
#[cfg(unix)]
pub fn validate_unix_socket_mode(path: &Path) -> Result<(), FormaError> {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};

    let meta = std::fs::symlink_metadata(path).map_err(|err| FormaError::InvalidOperation {
        reason: format!("stat unix socket {} failed: {err}", path.display()),
    })?;
    let file_type = meta.file_type();
    if file_type.is_symlink() || !file_type.is_socket() {
        return Err(FormaError::CapabilityDenied {
            extension: "ax".into(),
            reason: format!(
                "unix socket path {} is not a non-symlink socket",
                path.display()
            ),
        });
    }
    let mode = meta.permissions().mode();
    if mode & 0o077 != 0 {
        return Err(FormaError::CapabilityDenied {
            extension: "ax".into(),
            reason: format!(
                "unix socket {} has overly permissive mode {mode:#o}; expected 0600",
                path.display()
            ),
        });
    }
    Ok(())
}

enum ClientStream {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixStream),
    #[cfg(windows)]
    NamedPipe(forma_platform::win32::NamedPipeStream),
}

impl ClientStream {
    fn is_tcp(&self) -> bool {
        matches!(self, Self::Tcp(_))
    }

    fn set_nonblocking(&mut self, nonblocking: bool) -> std::io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.set_nonblocking(nonblocking),
            #[cfg(unix)]
            Self::Unix(stream) => stream.set_nonblocking(nonblocking),
            #[cfg(windows)]
            Self::NamedPipe(stream) => stream.set_nonblocking(nonblocking),
        }
    }

    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> std::io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.set_read_timeout(timeout),
            #[cfg(unix)]
            Self::Unix(stream) => stream.set_read_timeout(timeout),
            #[cfg(windows)]
            Self::NamedPipe(stream) => stream.set_read_timeout(timeout),
        }
    }

    fn set_write_timeout(&mut self, timeout: Option<Duration>) -> std::io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.set_write_timeout(timeout),
            #[cfg(unix)]
            Self::Unix(stream) => stream.set_write_timeout(timeout),
            #[cfg(windows)]
            Self::NamedPipe(stream) => stream.set_write_timeout(timeout),
        }
    }

    fn shutdown(&self, how: Shutdown) -> std::io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.shutdown(how),
            #[cfg(unix)]
            Self::Unix(stream) => stream.shutdown(how),
            #[cfg(windows)]
            Self::NamedPipe(stream) => stream.shutdown(),
        }
    }
}

impl Read for ClientStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Tcp(stream) => stream.read(buf),
            #[cfg(unix)]
            Self::Unix(stream) => stream.read(buf),
            #[cfg(windows)]
            Self::NamedPipe(stream) => stream.read(buf),
        }
    }
}

impl Write for ClientStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Tcp(stream) => stream.write(buf),
            #[cfg(unix)]
            Self::Unix(stream) => stream.write(buf),
            #[cfg(windows)]
            Self::NamedPipe(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.flush(),
            #[cfg(unix)]
            Self::Unix(stream) => stream.flush(),
            #[cfg(windows)]
            Self::NamedPipe(stream) => stream.flush(),
        }
    }
}

#[cfg(unix)]
struct UnixSocketIdentity {
    path: PathBuf,
    dev: u64,
    ino: u64,
}

enum PendingItem {
    Rpc {
        lines: Vec<String>,
        reply_tx: SyncSender<Vec<u8>>,
    },
    Sse {
        stream: ClientStream,
    },
}

struct PendingDevReload {
    id: serde_json::Value,
    params: serde_json::Value,
    reply_tx: SyncSender<Vec<u8>>,
}

struct InFlightGuard(Arc<AtomicUsize>);

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone)]
struct ReaderCtx {
    bearer_token: Arc<str>,
    expected_host: Arc<str>,
    profile: SessionProfile,
    dev_reload_enabled: Arc<AtomicBool>,
    dev_reload_policy: Arc<AtomicU8>,
    journal_slot: SharedJournalSlot,
    dev_tick_ns: Arc<AtomicU64>,
    dev_tx: SyncSender<PendingDevReload>,
    tx: SyncSender<PendingItem>,
    async_signal: Arc<Mutex<Option<AsyncSignal>>>,
    shutdown: Arc<AtomicBool>,
    in_flight: Arc<AtomicUsize>,
}

/// 实时应用挂载的非阻塞回环 HTTP / Unix Domain Socket / Windows Named Pipe MCP 桥。
pub struct LiveAxBridge {
    local_addr: Option<SocketAddr>,
    unix_socket_path: Option<PathBuf>,
    named_pipe_name: Option<String>,
    #[cfg(unix)]
    unix_socket_id: Option<UnixSocketIdentity>,
    session: GovernedSession,
    sse_clients: Vec<ClientStream>,
    projector: CompactProjector,
    has_baseline: bool,
    semantics_gen: u64,
    last_sse_emit_ns: Option<u64>,
    async_signal: Arc<Mutex<Option<AsyncSignal>>>,
    rx: Receiver<PendingItem>,
    peeked: Option<PendingItem>,
    dev_reload_enabled: Arc<AtomicBool>,
    dev_reload_policy: Arc<AtomicU8>,
    journal_slot: SharedJournalSlot,
    dev_tick_ns: Arc<AtomicU64>,
    dev_rx: Receiver<PendingDevReload>,
    dev_peeked: Option<PendingDevReload>,
    shutdown: Arc<AtomicBool>,
    listener_thread: Option<JoinHandle<()>>,
}

#[cfg(unix)]
fn remove_owned_unix_socket(id: &UnixSocketIdentity) {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};

    if let Ok(meta) = std::fs::symlink_metadata(&id.path)
        && meta.file_type().is_socket()
        && meta.dev() == id.dev
        && meta.ino() == id.ino
    {
        let _ = std::fs::remove_file(&id.path);
    }
}

impl Drop for LiveAxBridge {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(handle) = self.listener_thread.take() {
            let _ = handle.join();
        }
        #[cfg(unix)]
        if let Some(id) = self.unix_socket_id.take() {
            remove_owned_unix_socket(&id);
        }
    }
}

impl LiveAxBridge {
    /// 绑定仅限回环地址(`127.0.0.1` / `::1`)的非阻塞 MCP 监听器。
    ///
    /// # Errors
    /// - 非回环地址返回 [`FormaError::CapabilityDenied`];
    /// - 空 Bearer token 或监听失败返回 [`FormaError::InvalidOperation`]。
    pub fn bind(
        addr: SocketAddr,
        bearer_token: impl Into<String>,
        profile: SessionProfile,
    ) -> Result<Self, FormaError> {
        Self::from_config(LiveAxConfig {
            tcp_addr: Some(addr),
            unix_socket: None,
            named_pipe: None,
            bearer_token: bearer_token.into(),
            profile,
        })
    }

    /// Construct a [`LiveAxBridge`] from [`LiveAxConfig`] supporting loopback TCP,
    /// `0600` Unix domain sockets, local Windows named pipes (`pipe://`), or any combination.
    ///
    /// # Errors
    ///
    /// - Non-loopback TCP address, unsafe Unix socket mode, or non-local Windows pipe name
    ///   returns [`FormaError::CapabilityDenied`];
    /// - Missing listeners, empty Bearer token, or OS bind errors return [`FormaError::InvalidOperation`].
    pub fn from_config(cfg: LiveAxConfig) -> Result<Self, FormaError> {
        if cfg.bearer_token.trim().is_empty() {
            return Err(FormaError::InvalidOperation {
                reason: "LiveAxBridge requires non-empty bearer token".into(),
            });
        }
        if cfg.tcp_addr.is_none() && cfg.unix_socket.is_none() && cfg.named_pipe.is_none() {
            return Err(FormaError::InvalidOperation {
                reason:
                    "LiveAxBridge requires at least one of tcp_addr, unix_socket, or named_pipe"
                        .into(),
            });
        }

        let (tcp_listener, local_addr) = match cfg.tcp_addr {
            Some(addr) => {
                if !addr.ip().is_loopback() {
                    return Err(FormaError::CapabilityDenied {
                        extension: "ax".into(),
                        reason: format!(
                            "LiveAxBridge requires loopback address, got {}",
                            addr.ip()
                        ),
                    });
                }
                let listener =
                    TcpListener::bind(addr).map_err(|err| FormaError::InvalidOperation {
                        reason: format!("bind {addr} failed: {err}"),
                    })?;
                listener
                    .set_nonblocking(true)
                    .map_err(|err| FormaError::InvalidOperation {
                        reason: format!("set_nonblocking failed: {err}"),
                    })?;
                let bound = listener
                    .local_addr()
                    .map_err(|err| FormaError::InvalidOperation {
                        reason: format!("local_addr failed: {err}"),
                    })?;
                (Some(listener), Some(bound))
            }
            None => (None, None),
        };

        #[cfg(unix)]
        let (unix_listener, unix_socket_path, unix_socket_id) = match cfg.unix_socket {
            Some(path) => {
                let (listener, identity) = bind_unix_socket(&path)?;
                (Some(listener), Some(path), Some(identity))
            }
            None => (None, None, None),
        };

        #[cfg(not(unix))]
        let unix_socket_path: Option<PathBuf> = {
            if cfg.unix_socket.is_some() {
                return Err(FormaError::CapabilityDenied {
                    extension: "ax".into(),
                    reason: "unix domain sockets are not supported on this platform".into(),
                });
            }
            None
        };

        #[cfg(windows)]
        let (pipe_listener, named_pipe_name) = match cfg.named_pipe {
            Some(name) => {
                let listener = forma_platform::win32::NamedPipeListener::bind(&name)?;
                let bound_name = listener.pipe_name();
                (Some(listener), Some(bound_name))
            }
            None => (None, None),
        };

        #[cfg(not(windows))]
        let named_pipe_name: Option<String> = {
            if cfg.named_pipe.is_some() {
                return Err(FormaError::CapabilityDenied {
                    extension: "ax".into(),
                    reason: "Windows named pipes are not supported on this platform".into(),
                });
            }
            None
        };

        let expected_host: Arc<str> = local_addr
            .map_or_else(String::new, |addr| addr.to_string())
            .into();
        let (tx, rx) = mpsc::sync_channel::<PendingItem>(MAX_PENDING_REQUESTS);
        let (dev_tx, dev_rx) = mpsc::sync_channel::<PendingDevReload>(MAX_PENDING_DEV_RELOADS);
        let dev_reload_enabled = Arc::new(AtomicBool::new(false));
        let dev_reload_policy = Arc::new(AtomicU8::new(DevReloadPolicy::Disabled.as_u8()));
        let journal_slot: SharedJournalSlot = Arc::new(Mutex::new(None));
        let dev_tick_ns = Arc::new(AtomicU64::new(0));
        let async_signal: Arc<Mutex<Option<AsyncSignal>>> = Arc::new(Mutex::new(None));
        let shutdown = Arc::new(AtomicBool::new(false));
        let reader_ctx = ReaderCtx {
            bearer_token: cfg.bearer_token.into(),
            expected_host,
            profile: cfg.profile,
            dev_reload_enabled: Arc::clone(&dev_reload_enabled),
            dev_reload_policy: Arc::clone(&dev_reload_policy),
            journal_slot: Arc::clone(&journal_slot),
            dev_tick_ns: Arc::clone(&dev_tick_ns),
            dev_tx,
            tx,
            async_signal: Arc::clone(&async_signal),
            shutdown: Arc::clone(&shutdown),
            in_flight: Arc::new(AtomicUsize::new(0)),
        };

        let listener_thread = match std::thread::Builder::new()
            .name("forma-ax-live".into())
            .spawn(move || {
                accept_loop(
                    tcp_listener,
                    #[cfg(unix)]
                    unix_listener,
                    #[cfg(windows)]
                    pipe_listener,
                    reader_ctx,
                );
            }) {
            Ok(handle) => handle,
            Err(err) => {
                #[cfg(unix)]
                if let Some(id) = unix_socket_id.as_ref() {
                    remove_owned_unix_socket(id);
                }
                return Err(FormaError::InvalidOperation {
                    reason: format!("spawn live ax listener thread failed: {err}"),
                });
            }
        };

        let session = GovernedSession::new(AxServer::new(), 0)
            .with_profile(cfg.profile)
            .with_actor(LIVE_ACTOR)
            .with_session_name(LIVE_SESSION);

        Ok(Self {
            local_addr,
            unix_socket_path,
            named_pipe_name,
            #[cfg(unix)]
            unix_socket_id,
            session,
            sse_clients: Vec::new(),
            projector: CompactProjector::default(),
            has_baseline: false,
            semantics_gen: 0,
            last_sse_emit_ns: None,
            async_signal,
            rx,
            peeked: None,
            dev_reload_enabled,
            dev_reload_policy,
            journal_slot,
            dev_tick_ns,
            dev_rx,
            dev_peeked: None,
            shutdown,
            listener_thread: Some(listener_thread),
        })
    }

    /// Opt into routing `dev/reload_script` RPCs to [`Self::poll_dev_reload`].
    ///
    /// # Security
    ///
    /// Routing alone does **not** authorize script execution. Every `dev/reload_script` RPC
    /// requires all four gates: HTTP `Bearer` + `Host` + `Origin` verification, a session
    /// profile other than [`SessionProfile::ReadOnly`], explicit
    /// [`DevReloadPolicy::AllowExplicitDev`] via [`Self::with_dev_reload_policy`], and an
    /// attached writable [`AuditJournal`] via [`Self::with_journal`]. All `allowed`, `denied`,
    /// and `rolled_back` outcomes are sealed into the SHA-256 hash-chained journal (storing
    /// only payload SHA-256, byte length, classification, and outcome — never raw payloads).
    /// Journal failures fail closed with `-32604`.
    #[must_use]
    pub fn with_dev_reload(self) -> Self {
        self.dev_reload_enabled.store(true, Ordering::Release);
        self
    }

    /// Configure the explicit authorization policy for `dev/reload_script` RPCs
    /// (`SPEC-V6-01-R1`).
    ///
    /// Setting [`DevReloadPolicy::AllowExplicitDev`] also enables `dev/reload_script` routing.
    /// [`SessionProfile::ReadOnly`] and missing or unwritable [`AuditJournal`] instances still
    /// fail closed with `-32604`.
    #[must_use]
    pub fn with_dev_reload_policy(self, policy: DevReloadPolicy) -> Self {
        self.dev_reload_policy
            .store(policy.as_u8(), Ordering::Release);
        if policy == DevReloadPolicy::AllowExplicitDev {
            self.dev_reload_enabled.store(true, Ordering::Release);
        }
        self
    }

    fn dev_reload_policy(&self) -> DevReloadPolicy {
        DevReloadPolicy::from_u8(self.dev_reload_policy.load(Ordering::Acquire))
    }

    /// Drain up to `MAX_PENDING_DEV_RELOADS` queued `dev/reload_script` RPCs on the UI owner
    /// thread without holding an [`AxContext`] borrow on `FrameEngine` / `TsRuntime`.
    pub fn poll_dev_reload<F>(&mut self, mut handler: F) -> usize
    where
        F: FnMut(&serde_json::Value) -> Result<serde_json::Value, (i64, String)>,
    {
        let mut served = 0usize;
        for _ in 0..MAX_PENDING_DEV_RELOADS {
            let item = self
                .dev_peeked
                .take()
                .or_else(|| self.dev_rx.try_recv().ok());
            let Some(item) = item else {
                break;
            };
            let reply = self.dispatch_single_dev_reload(item.id, &item.params, &mut handler);
            let _ = item.reply_tx.try_send(reply.into_bytes());
            served += 1;
        }
        served
    }

    fn dispatch_single_dev_reload<F>(
        &self,
        id: serde_json::Value,
        params: &serde_json::Value,
        handler: &mut F,
    ) -> String
    where
        F: FnMut(&serde_json::Value) -> Result<serde_json::Value, (i64, String)>,
    {
        let profile = self.session.profile().unwrap_or(SessionProfile::ReadOnly);
        if let Some(reason) = dev_reload_denial_reason(profile, self.dev_reload_policy()) {
            let msg = match audit_dev_reload(
                &self.journal_slot,
                &self.dev_tick_ns,
                params,
                AuditVerdict::Blocked,
                "denied",
                false,
            ) {
                Ok(()) => reason.to_owned(),
                Err(err) => format!("{reason}; audit journal write failed: {err}"),
            };
            return jsonrpc_error_response(id, -32604, &msg);
        }
        let journal = match clone_journal(&self.journal_slot) {
            Ok(Some(journal)) => journal,
            Ok(None) => {
                return jsonrpc_error_response(
                    id,
                    -32604,
                    "dev/reload_script requires an attached AuditJournal",
                );
            }
            Err(err) => return jsonrpc_error_response(id, -32604, err),
        };
        let preflight = match journal.lock() {
            Ok(mut guard) => guard.prepare_write().map_err(|err| err.to_string()),
            Err(_) => Err("audit journal lock poisoned".to_owned()),
        };
        if let Err(err) = preflight {
            return jsonrpc_error_response(
                id,
                -32604,
                &format!("dev/reload_script blocked: audit journal write failed: {err}"),
            );
        }
        if !self.session.server().is_initialized() {
            return match audit_dev_reload(
                &self.journal_slot,
                &self.dev_tick_ns,
                params,
                AuditVerdict::Blocked,
                "denied",
                true,
            ) {
                Ok(()) => jsonrpc_error_response(id, -32002, "server not initialized"),
                Err(err) => jsonrpc_error_response(
                    id,
                    -32604,
                    &format!("dev/reload_script blocked: audit journal write failed: {err}"),
                ),
            };
        }
        let handler_res = handler(params);
        let (verdict, outcome) = match &handler_res {
            Ok(result) if result.get("ok").and_then(serde_json::Value::as_bool) == Some(false) => {
                (AuditVerdict::Blocked, "rolled_back")
            }
            Ok(_) => (AuditVerdict::Allowed, "allowed"),
            Err(_) => (AuditVerdict::Blocked, "rolled_back"),
        };
        if let Err(err) = audit_dev_reload(
            &self.journal_slot,
            &self.dev_tick_ns,
            params,
            verdict,
            outcome,
            true,
        ) {
            return jsonrpc_error_response(
                id,
                -32604,
                &format!("dev/reload_script blocked: audit journal write failed: {err}"),
            );
        }
        match handler_res {
            Ok(result) => serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": result,
            })
            .to_string(),
            Err((code, message)) => jsonrpc_error_response(id, code, &message),
        }
    }

    /// Attach a lock-free [`AsyncSignal`] fired when an authenticated request is queued.
    #[must_use]
    pub fn with_async_signal(self, signal: AsyncSignal) -> Self {
        if let Ok(mut guard) = self.async_signal.lock() {
            *guard = Some(signal);
        }
        self
    }

    /// Attach an append-only hash-chained [`AuditJournal`] to persist all tool-call and
    /// `dev/reload_script` audit records.
    #[must_use]
    pub fn with_journal(mut self, journal: AuditJournal) -> Self {
        let shared = Arc::new(Mutex::new(journal));
        self.session.set_journal(Arc::clone(&shared));
        let mut slot = match self.journal_slot.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        *slot = Some(shared);
        drop(slot);
        self
    }

    #[cfg(test)]
    pub(crate) fn set_journal_fail_writes(&self, fail: bool) {
        if let Ok(Some(journal)) = clone_journal(&self.journal_slot)
            && let Ok(mut guard) = journal.lock()
        {
            guard.set_fail_writes(fail);
        }
    }

    /// 返回实际监听的回环地址(支持端口 `0` 自动分配)。
    ///
    /// Note: only valid when a TCP listener is bound. For Unix-only or Windows named-pipe-only
    /// [`LiveAxConfig`] instances, prefer [`Self::tcp_addr`], [`Self::unix_socket_path`], and
    /// [`Self::named_pipe_name`].
    #[must_use]
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
            .unwrap_or_else(|| SocketAddr::from(([0, 0, 0, 0], 0)))
    }

    /// Return the bound loopback TCP address, if a TCP listener is active.
    #[must_use]
    pub const fn tcp_addr(&self) -> Option<SocketAddr> {
        self.local_addr
    }

    /// Return the bound Unix domain socket path, if a Unix listener is active.
    #[must_use]
    pub fn unix_socket_path(&self) -> Option<PathBuf> {
        self.unix_socket_path.clone()
    }

    /// Return the bound Windows named-pipe endpoint name, if a pipe listener is active.
    #[must_use]
    pub fn named_pipe_name(&self) -> Option<String> {
        self.named_pipe_name.clone()
    }

    /// Non-blocking readiness check: peeks one queued authenticated request without needing
    /// an [`AxContext`], and triggers [`AsyncSignal::send`] if attached.
    pub fn poll_wakeup(&mut self) -> bool {
        if self.peeked.is_none()
            && let Ok(item) = self.rx.try_recv()
        {
            self.peeked = Some(item);
        }
        if self.dev_peeked.is_none()
            && let Ok(item) = self.dev_rx.try_recv()
        {
            self.dev_peeked = Some(item);
        }
        let ready = self.peeked.is_some() || self.dev_peeked.is_some();
        if ready {
            notify_signal(&self.async_signal);
        }
        ready
    }

    /// Snapshot `engine` and emit a coalesced `semantics_diff` event to live SSE clients
    /// when the compact semantic tree has changed and at least [`SSE_MIN_INTERVAL_NS`]
    /// has elapsed since the previous emitted event.
    pub fn emit_semantics_if_changed(
        &mut self,
        engine: &FrameEngine,
        frame_seq: u64,
        now_ns: u64,
    ) -> Option<SemanticsEvent> {
        if !self.has_baseline {
            let _ = self
                .projector
                .snapshot_from(engine.tree(), engine.ax(), None, |n| engine.hit_rect(n));
            self.has_baseline = true;
            return None;
        }
        // Coalesce inside the 30 Hz window without advancing the baseline snapshot so
        // intermediate mutations remain visible in the next emitted diff.
        if let Some(last_ns) = self.last_sse_emit_ns
            && now_ns.saturating_sub(last_ns) < SSE_MIN_INTERVAL_NS
        {
            return None;
        }
        let projection = self
            .projector
            .snapshot_from(engine.tree(), engine.ax(), None, |n| engine.hit_rect(n));
        let diff = projection.diff.as_ref()?;
        if is_empty_diff(diff) {
            return None;
        }
        let diff_text = diff.render();
        self.semantics_gen = self.semantics_gen.saturating_add(1);
        self.last_sse_emit_ns = Some(now_ns);
        self.session.server_mut().set_last_diff(diff_text.clone());

        let event = SemanticsEvent {
            semantics_gen: self.semantics_gen,
            frame_seq,
            timestamp_ns: now_ns,
            diff: diff_text,
        };
        let payload = serde_json::json!({
            "semantics_gen": event.semantics_gen,
            "frame_seq": event.frame_seq,
            "timestamp_ns": event.timestamp_ns,
            "diff": event.diff,
            "boundary": crate::use_cases::UI_STATE_BOUNDARY,
        })
        .to_string();
        let frame = sse_frame("semantics_diff", &payload);
        self.sse_clients
            .retain_mut(|client| client.write_all(&frame).is_ok());
        Some(event)
    }

    /// 非阻塞排空最多 [`MAX_REQUESTS_PER_POLL`] 条已解析且通过鉴权的请求;
    /// 绝不在 UI 线程阻塞于网络读/写。
    pub fn poll_once(&mut self, ctx: &mut AxContext<'_>) -> Result<usize, FormaError> {
        let mut served = 0usize;
        for _ in 0..MAX_REQUESTS_PER_POLL {
            let item = self.peeked.take().or_else(|| self.rx.try_recv().ok());
            let Some(item) = item else {
                break;
            };
            match item {
                PendingItem::Rpc { lines, reply_tx } => {
                    let mut replies = Vec::new();
                    for line in &lines {
                        if let Some(reply) = self.session.handle_request(ctx, line) {
                            replies.push(reply);
                        }
                    }
                    let out = if replies.len() == 1 {
                        replies.pop().unwrap_or_default()
                    } else if replies.is_empty() {
                        "{}".to_owned()
                    } else {
                        replies.join("\n")
                    };
                    let _ = reply_tx.try_send(out.into_bytes());
                    served += 1;
                }
                PendingItem::Sse { mut stream } => {
                    if self.sse_clients.len() >= MAX_SSE_CLIENTS {
                        self.prune_sse_clients();
                    }
                    let _ = stream.set_nonblocking(true);
                    if self.sse_clients.len() >= MAX_SSE_CLIENTS {
                        let _ = stream.write_all(&response(
                            "503 Service Unavailable",
                            br#"{"error":"too many sse clients"}"#,
                        ));
                        let _ = stream.shutdown(Shutdown::Both);
                        continue;
                    }
                    if stream.write_all(&sse_headers()).is_err() || stream.flush().is_err() {
                        let _ = stream.shutdown(Shutdown::Both);
                        continue;
                    }
                    self.sse_clients.push(stream);
                    served += 1;
                }
            }
        }
        Ok(served)
    }

    fn prune_sse_clients(&mut self) {
        self.sse_clients.retain_mut(|client| {
            // Non-blocking read detects peer FIN (Ok(0)) or RST immediately without writing noise.
            let mut probe = [0u8; 1];
            match client.read(&mut probe) {
                Ok(0) => return false,
                Err(err) if err.kind() != std::io::ErrorKind::WouldBlock => return false,
                Ok(_) | Err(_) => {}
            }
            // Also probe half-open connections via SSE comment keepalive.
            client.write_all(b": keepalive\n\n").is_ok()
        });
    }
}

fn notify_signal(slot: &Arc<Mutex<Option<AsyncSignal>>>) {
    if let Ok(guard) = slot.lock()
        && let Some(signal) = guard.as_ref()
    {
        signal.send();
    }
}

fn try_acquire_reader(in_flight: &Arc<AtomicUsize>) -> Option<InFlightGuard> {
    let mut cur = in_flight.load(Ordering::Acquire);
    loop {
        if cur >= MAX_IN_FLIGHT_READERS {
            return None;
        }
        match in_flight.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Some(InFlightGuard(Arc::clone(in_flight))),
            Err(actual) => cur = actual,
        }
    }
}

fn accept_loop(
    tcp_listener: Option<TcpListener>,
    #[cfg(unix)] unix_listener: Option<std::os::unix::net::UnixListener>,
    #[cfg(windows)] mut pipe_listener: Option<forma_platform::win32::NamedPipeListener>,
    ctx: ReaderCtx,
) {
    while !ctx.shutdown.load(Ordering::Acquire) {
        let mut accepted = false;
        if let Some(listener) = tcp_listener.as_ref()
            && let Ok((stream, _peer)) = listener.accept()
        {
            accepted = true;
            dispatch_reader(ClientStream::Tcp(stream), ctx.clone());
        }
        #[cfg(unix)]
        if let Some(listener) = unix_listener.as_ref()
            && let Ok((stream, _peer)) = listener.accept()
        {
            accepted = true;
            dispatch_reader(ClientStream::Unix(stream), ctx.clone());
        }
        #[cfg(windows)]
        if let Some(listener) = pipe_listener.as_mut()
            && let Ok(Some(stream)) = listener.try_accept()
        {
            accepted = true;
            dispatch_reader(ClientStream::NamedPipe(stream), ctx.clone());
        }
        if !accepted {
            std::thread::sleep(LISTENER_IDLE_SLEEP);
        }
    }
}

fn dispatch_reader(mut stream: ClientStream, ctx: ReaderCtx) {
    let Some(guard) = try_acquire_reader(&ctx.in_flight) else {
        let _ = stream.set_nonblocking(true);
        let _ = stream.write_all(&response(
            "503 Service Unavailable",
            br#"{"error":"too many concurrent connections"}"#,
        ));
        let _ = stream.shutdown(Shutdown::Both);
        return;
    };
    let _ = std::thread::Builder::new()
        .name("forma-ax-reader".into())
        .spawn(move || handle_incoming_connection(stream, ctx, guard));
}

fn check_request_guards(
    stream: &ClientStream,
    req: &crate::http::HttpRequest,
    expected_host: &str,
    bearer_token: &str,
) -> Option<(&'static str, &'static [u8])> {
    let result = if !stream.is_tcp() && req.header("host").is_none() {
        // Unix socket clients may omit `Host`; supply a loopback sentinel matching
        // `expected_host` so port, Origin, and Bearer guards still run through
        // `validate_http_request`.
        let mut synthetic = req.clone();
        let sentinel = if expected_host.is_empty() {
            "127.0.0.1".to_owned()
        } else {
            expected_host.to_owned()
        };
        synthetic.headers.push(("host".to_owned(), sentinel));
        validate_http_request(&synthetic, bearer_token, expected_host)
    } else {
        validate_http_request(req, bearer_token, expected_host)
    };
    match result {
        Ok(()) => None,
        Err((401, _)) => Some((
            "401 Unauthorized",
            br#"{"error":"missing or invalid bearer token"}"#,
        )),
        Err((403, "origin not allowed")) => {
            Some(("403 Forbidden", br#"{"error":"origin not allowed"}"#))
        }
        Err((403, _)) => Some(("403 Forbidden", br#"{"error":"host must be loopback"}"#)),
        Err(_) => Some(("403 Forbidden", br#"{"error":"forbidden"}"#)),
    }
}

fn handle_incoming_connection(mut stream: ClientStream, ctx: ReaderCtx, _guard: InFlightGuard) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));

    let deadline = std::time::Instant::now() + IO_TIMEOUT;
    let max_total = MAX_HEADER_BYTES
        .saturating_add(MAX_BODY_BYTES)
        .saturating_add(4);
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if ctx.shutdown.load(Ordering::Acquire) {
            return;
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            send_reply(
                &mut stream,
                "408 Request Timeout",
                br#"{"error":"request timed out"}"#,
            );
            return;
        }
        let _ = stream.set_read_timeout(Some(remaining));
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > max_total {
                    send_reply(
                        &mut stream,
                        "413 Payload Too Large",
                        br#"{"error":"request too large"}"#,
                    );
                    return;
                }
                if matches!(parse_request(&buf), Ok(Some(_)) | Err(_)) {
                    break;
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                send_reply(
                    &mut stream,
                    "408 Request Timeout",
                    br#"{"error":"request timed out"}"#,
                );
                return;
            }
            Err(_) => return,
        }
    }
    let req = match parse_request(&buf) {
        Ok(Some((req, _))) => req,
        _ => {
            send_reply(
                &mut stream,
                "400 Bad Request",
                br#"{"error":"invalid http request"}"#,
            );
            return;
        }
    };
    // Enforce Host, Origin, and Bearer authentication BEFORE method/path routing so
    // unauthenticated clients cannot probe valid routes via 404/405 distinctions.
    if let Some((status, body)) =
        check_request_guards(&stream, &req, &ctx.expected_host, &ctx.bearer_token)
    {
        send_reply(&mut stream, status, body);
        return;
    }
    let path = path_without_query(&req.path);
    if req.method == "GET" {
        if path != "/events" {
            send_reply(&mut stream, "404 Not Found", br#"{"error":"not found"}"#);
            return;
        }
        match ctx.tx.try_send(PendingItem::Sse { stream }) {
            Ok(()) => notify_signal(&ctx.async_signal),
            Err(TrySendError::Full(PendingItem::Sse { mut stream }))
            | Err(TrySendError::Disconnected(PendingItem::Sse { mut stream })) => {
                send_reply(
                    &mut stream,
                    "503 Service Unavailable",
                    br#"{"error":"request queue full"}"#,
                );
            }
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {}
        }
        return;
    }
    if req.method != "POST" {
        send_reply(
            &mut stream,
            "405 Method Not Allowed",
            br#"{"error":"POST or GET /events only"}"#,
        );
        return;
    }
    if path != "/" && path != "/mcp" {
        send_reply(&mut stream, "404 Not Found", br#"{"error":"not found"}"#);
        return;
    }
    let Ok(body_str) = std::str::from_utf8(&req.body) else {
        send_reply(
            &mut stream,
            "400 Bad Request",
            br#"{"error":"body must be UTF-8"}"#,
        );
        return;
    };
    let lines: Vec<String> = body_str
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(MAX_RPC_LINES_PER_BODY + 1)
        .map(str::to_owned)
        .collect();
    if lines.len() > MAX_RPC_LINES_PER_BODY {
        send_reply(
            &mut stream,
            "413 Payload Too Large",
            br#"{"error":"too many json-rpc lines"}"#,
        );
        return;
    }
    if ctx.dev_reload_enabled.load(Ordering::Acquire)
        && lines.len() == 1
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&lines[0])
        && let Some(obj) = val.as_object()
        && obj.get("method").and_then(serde_json::Value::as_str) == Some(METHOD_DEV_RELOAD_SCRIPT)
    {
        handle_dev_reload_request(&mut stream, obj, &ctx);
        return;
    }
    let (reply_tx, reply_rx) = mpsc::sync_channel::<Vec<u8>>(1);
    if ctx
        .tx
        .try_send(PendingItem::Rpc { lines, reply_tx })
        .is_err()
    {
        send_reply(
            &mut stream,
            "503 Service Unavailable",
            br#"{"error":"request queue full"}"#,
        );
        return;
    }
    notify_signal(&ctx.async_signal);
    await_reply(&mut stream, &reply_rx, &ctx.shutdown);
}

fn jsonrpc_error_response(id: serde_json::Value, code: i64, message: &str) -> String {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
        },
    })
    .to_string()
}

fn dev_reload_denial_reason(
    profile: SessionProfile,
    policy: DevReloadPolicy,
) -> Option<&'static str> {
    if profile == SessionProfile::ReadOnly {
        Some("dev/reload_script blocked by session profile (readonly)")
    } else if policy == DevReloadPolicy::Disabled {
        Some("dev/reload_script blocked: explicit dev-reload policy required")
    } else {
        None
    }
}

fn classify_dev_reload_payload(params: &serde_json::Value) -> &'static str {
    let Some(obj) = params.as_object() else {
        return "unknown";
    };
    let has_non_null = |key: &str| obj.get(key).is_some_and(|v| !v.is_null());
    match (
        has_non_null("fuic_base64"),
        has_non_null("bundle"),
        has_non_null("dtcg_json"),
    ) {
        (true, false, false) => "fuic_ir",
        (false, true, false) => "js_bundle",
        (false, false, true) => "dtcg_json",
        (false, true, true) => "js_bundle+dtcg_json",
        (false, false, false) => "empty",
        _ => "mixed",
    }
}

fn build_dev_reload_meta(
    params: &serde_json::Value,
    outcome: &str,
) -> Result<(u64, DevReloadAuditMeta), String> {
    let params_bytes =
        serde_json::to_vec(params).map_err(|err| format!("serialize dev_reload params: {err}"))?;
    let payload_sha256 = crate::journal::sha256_hex(&params_bytes);
    let byte_len = u64::try_from(params_bytes.len())
        .map_err(|_| "dev_reload payload length overflows u64".to_owned())?;
    let digest = crate::governance::params_digest(params);
    Ok((
        digest,
        DevReloadAuditMeta {
            payload_sha256,
            byte_len,
            payload_kind: classify_dev_reload_payload(params).to_owned(),
            outcome: outcome.to_owned(),
        },
    ))
}

fn clone_journal(
    slot: &SharedJournalSlot,
) -> Result<Option<Arc<Mutex<AuditJournal>>>, &'static str> {
    let guard = slot
        .lock()
        .map_err(|_| "audit journal slot lock poisoned")?;
    Ok(guard.as_ref().map(Arc::clone))
}

fn next_dev_tick_ns(tick_ns: &AtomicU64) -> u64 {
    tick_ns
        .fetch_add(1_000_000, Ordering::Relaxed)
        .saturating_add(1_000_000)
}

fn audit_dev_reload(
    slot: &SharedJournalSlot,
    tick_ns: &AtomicU64,
    params: &serde_json::Value,
    verdict: AuditVerdict,
    outcome: &str,
    require_present: bool,
) -> Result<(), String> {
    let maybe_journal = clone_journal(slot).map_err(str::to_owned)?;
    let Some(journal) = maybe_journal else {
        return if require_present {
            Err("dev/reload_script requires an attached AuditJournal".to_owned())
        } else {
            Ok(())
        };
    };
    let (digest, meta) = build_dev_reload_meta(params, outcome)?;
    let mut guard = journal
        .lock()
        .map_err(|_| "audit journal lock poisoned".to_owned())?;
    // Advance tick_ns under the journal lock so tick order matches sealed seq order.
    let tick = next_dev_tick_ns(tick_ns);
    guard
        .append_dev_reload(LIVE_ACTOR, LIVE_SESSION, tick, verdict, digest, meta)
        .map_err(|err| err.to_string())?;
    Ok(())
}

fn handle_dev_reload_request(
    stream: &mut ClientStream,
    obj: &serde_json::Map<String, serde_json::Value>,
    ctx: &ReaderCtx,
) {
    let params = obj
        .get("params")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let policy = DevReloadPolicy::from_u8(ctx.dev_reload_policy.load(Ordering::Acquire));
    if let Some(reason) = dev_reload_denial_reason(ctx.profile, policy) {
        let id = obj.get("id").cloned().unwrap_or(serde_json::Value::Null);
        let msg = match audit_dev_reload(
            &ctx.journal_slot,
            &ctx.dev_tick_ns,
            &params,
            AuditVerdict::Blocked,
            "denied",
            false,
        ) {
            Ok(()) => reason.to_owned(),
            Err(err) => format!("{reason}; audit journal write failed: {err}"),
        };
        let body = jsonrpc_error_response(id, -32604, &msg);
        send_reply(stream, "200 OK", body.as_bytes());
        return;
    }
    let Some(id) = obj.get("id").filter(|v| !v.is_null()).cloned() else {
        let body = match audit_dev_reload(
            &ctx.journal_slot,
            &ctx.dev_tick_ns,
            &params,
            AuditVerdict::Blocked,
            "denied",
            true,
        ) {
            Ok(()) => jsonrpc_error_response(
                serde_json::Value::Null,
                -32600,
                "invalid request: dev/reload_script requires non-null id",
            ),
            Err(err) => jsonrpc_error_response(
                serde_json::Value::Null,
                -32604,
                &format!("dev/reload_script blocked: audit journal write failed: {err}"),
            ),
        };
        send_reply(stream, "200 OK", body.as_bytes());
        return;
    };
    let (reply_tx, reply_rx) = mpsc::sync_channel::<Vec<u8>>(1);
    if ctx
        .dev_tx
        .try_send(PendingDevReload {
            id,
            params,
            reply_tx,
        })
        .is_err()
    {
        send_reply(
            stream,
            "503 Service Unavailable",
            br#"{"error":"dev reload queue full"}"#,
        );
        return;
    }
    notify_signal(&ctx.async_signal);
    await_reply(stream, &reply_rx, &ctx.shutdown);
}

fn await_reply(stream: &mut ClientStream, reply_rx: &Receiver<Vec<u8>>, shutdown: &AtomicBool) {
    let reply_deadline = std::time::Instant::now() + REPLY_WAIT_TIMEOUT;
    loop {
        match reply_rx.recv_timeout(REPLY_POLL_SLICE) {
            Ok(bytes) => {
                send_reply(stream, "200 OK", &bytes);
                return;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if shutdown.load(Ordering::Acquire) || std::time::Instant::now() >= reply_deadline {
                    send_reply(
                        stream,
                        "503 Service Unavailable",
                        br#"{"error":"bridge unavailable"}"#,
                    );
                    return;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                send_reply(
                    stream,
                    "503 Service Unavailable",
                    br#"{"error":"bridge unavailable"}"#,
                );
                return;
            }
        }
    }
}

fn path_without_query(path: &str) -> &str {
    path.split_once('?').map_or(path, |(base, _)| base)
}

fn is_empty_diff(diff: &CompactDiff) -> bool {
    diff.added.is_empty() && diff.removed.is_empty() && diff.changed.is_empty()
}

fn send_reply(stream: &mut ClientStream, status: &str, body: &[u8]) {
    let _ = stream.write_all(&response(status, body));
    let _ = stream.shutdown(Shutdown::Both);
}

#[cfg(unix)]
fn probe_current_uid(dir: &Path) -> Result<u32, FormaError> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    use std::sync::atomic::{AtomicU64, Ordering};

    static PROBE_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
    let probe_path = dir.join(format!(
        ".forma-uid-probe-{}-{seq}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    let probe = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&probe_path)
        .map_err(|probe_err| FormaError::InvalidOperation {
            reason: format!("verify ownership in {} failed: {probe_err}", dir.display()),
        })?;
    let uid = probe
        .metadata()
        .map(|m| m.uid())
        .map_err(|err| FormaError::InvalidOperation {
            reason: format!("stat ownership probe in {} failed: {err}", dir.display()),
        });
    drop(probe);
    let _ = std::fs::remove_file(&probe_path);
    uid
}

#[cfg(unix)]
fn socket_parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

#[cfg(unix)]
fn is_allowed_os_symlink(path: &Path, owner: u32) -> bool {
    // Only top-level root-owned compatibility symlinks directly under `/`
    // (e.g. macOS `/var -> private/var`, `/tmp -> private/tmp`) are permitted.
    if owner != 0 {
        return false;
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        return false;
    };
    let mut components = abs.components();
    matches!(
        (components.next(), components.next(), components.next()),
        (
            Some(std::path::Component::RootDir),
            Some(std::path::Component::Normal(_)),
            None
        )
    )
}

#[cfg(unix)]
fn validate_unix_ancestors(dir: &Path, my_uid: u32) -> Result<(), FormaError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let abs = if dir == Path::new(".") {
        std::env::current_dir().map_err(|err| FormaError::InvalidOperation {
            reason: format!("current_dir failed: {err}"),
        })?
    } else if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|err| FormaError::InvalidOperation {
                reason: format!("current_dir failed: {err}"),
            })?
            .join(dir)
    };
    let mut cursor = abs.parent();
    while let Some(ancestor) = cursor {
        let meta =
            std::fs::symlink_metadata(ancestor).map_err(|err| FormaError::InvalidOperation {
                reason: format!(
                    "stat unix socket ancestor {} failed: {err}",
                    ancestor.display()
                ),
            })?;
        let owner = meta.uid();
        let mode = meta.permissions().mode();
        let ft = meta.file_type();
        if ft.is_symlink() {
            // Allow only top-level root-owned OS compatibility symlinks directly under `/`
            // (e.g. macOS /var -> private/var, /tmp -> private/tmp), rejecting deeper or
            // non-root symlink ancestors even when running as uid 0.
            if !is_allowed_os_symlink(ancestor, owner) {
                return Err(FormaError::CapabilityDenied {
                    extension: "ax".into(),
                    reason: format!(
                        "unix socket ancestor {} is not an allowed top-level root symlink",
                        ancestor.display()
                    ),
                });
            }
        } else if !ft.is_dir() {
            return Err(FormaError::CapabilityDenied {
                extension: "ax".into(),
                reason: format!(
                    "unix socket ancestor {} is not a directory",
                    ancestor.display()
                ),
            });
        } else {
            if owner != 0 && owner != my_uid {
                return Err(FormaError::CapabilityDenied {
                    extension: "ax".into(),
                    reason: format!(
                        "unix socket ancestor {} is not owned by root or current user",
                        ancestor.display()
                    ),
                });
            }
            if mode & 0o022 != 0 && mode & 0o1000 == 0 {
                return Err(FormaError::CapabilityDenied {
                    extension: "ax".into(),
                    reason: format!(
                        "unix socket ancestor {} is group/world writable without sticky bit (mode {mode:#o})",
                        ancestor.display()
                    ),
                });
            }
        }
        cursor = ancestor.parent();
    }
    Ok(())
}

#[cfg(unix)]
fn validate_unix_parent_dir(dir: &Path) -> Result<(), FormaError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let dir_meta = std::fs::symlink_metadata(dir).map_err(|err| FormaError::InvalidOperation {
        reason: format!("stat unix socket dir {} failed: {err}", dir.display()),
    })?;
    let ft = dir_meta.file_type();
    if ft.is_symlink() || !ft.is_dir() {
        return Err(FormaError::CapabilityDenied {
            extension: "ax".into(),
            reason: format!(
                "unix socket parent {} must be a real directory (not a symlink)",
                dir.display()
            ),
        });
    }
    let mode = dir_meta.permissions().mode();
    if mode & 0o077 != 0 {
        return Err(FormaError::CapabilityDenied {
            extension: "ax".into(),
            reason: format!(
                "unix socket parent {} has overly permissive mode {mode:#o}; expected 0700",
                dir.display()
            ),
        });
    }
    let my_uid = probe_current_uid(dir)?;
    if dir_meta.uid() != my_uid {
        return Err(FormaError::CapabilityDenied {
            extension: "ax".into(),
            reason: format!(
                "unix socket parent {} is not owned by current user",
                dir.display()
            ),
        });
    }
    validate_unix_ancestors(dir, my_uid)
}

#[cfg(unix)]
fn bind_unix_socket(
    path: &Path,
) -> Result<(std::os::unix::net::UnixListener, UnixSocketIdentity), FormaError> {
    use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};

    // Default bare relative names (e.g. "ax.sock") to "." so parent validation always runs.
    let dir = socket_parent_dir(path);
    match std::fs::symlink_metadata(dir) {
        Ok(_) => validate_unix_parent_dir(dir)?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // Check nearest existing ancestor before creating missing subdirectories.
            let mut probe = dir;
            let (parent, meta) = loop {
                let parent = match probe.parent() {
                    Some(p) if !p.as_os_str().is_empty() => p,
                    _ => Path::new("."),
                };
                match std::fs::symlink_metadata(parent) {
                    Ok(meta) => break (parent, meta),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        if parent == Path::new(".") || parent == probe {
                            return Err(FormaError::InvalidOperation {
                                reason: format!(
                                    "stat unix socket ancestor {} failed: {e}",
                                    parent.display()
                                ),
                            });
                        }
                        probe = parent;
                    }
                    Err(e) => {
                        return Err(FormaError::InvalidOperation {
                            reason: format!(
                                "stat unix socket ancestor {} failed: {e}",
                                parent.display()
                            ),
                        });
                    }
                }
            };
            let ft = meta.file_type();
            // Resolve only top-level root-owned OS compatibility symlinks (e.g. macOS
            // /var -> private/var, /tmp -> private/tmp) before checking directory ownership
            // and mode, since symlink mode is 0777 on Linux.
            let dir_meta = if ft.is_symlink() {
                if !is_allowed_os_symlink(parent, meta.uid()) {
                    return Err(FormaError::CapabilityDenied {
                        extension: "ax".into(),
                        reason: format!(
                            "unix socket ancestor {} is not an allowed top-level root symlink",
                            parent.display()
                        ),
                    });
                }
                std::fs::metadata(parent).map_err(|e| FormaError::InvalidOperation {
                    reason: format!("stat unix socket ancestor {} failed: {e}", parent.display()),
                })?
            } else {
                meta
            };
            if !dir_meta.file_type().is_dir() {
                return Err(FormaError::CapabilityDenied {
                    extension: "ax".into(),
                    reason: format!(
                        "unix socket ancestor {} is not a directory",
                        parent.display()
                    ),
                });
            }
            let dir_mode = dir_meta.permissions().mode();
            if dir_mode & 0o022 != 0 && dir_mode & 0o1000 == 0 {
                return Err(FormaError::CapabilityDenied {
                    extension: "ax".into(),
                    reason: format!(
                        "unix socket ancestor {} is group/world writable without sticky bit",
                        parent.display()
                    ),
                });
            }
            let my_uid = probe_current_uid(parent)?;
            if dir_meta.uid() != 0 && dir_meta.uid() != my_uid {
                return Err(FormaError::CapabilityDenied {
                    extension: "ax".into(),
                    reason: format!(
                        "unix socket ancestor {} is not owned by root or current user",
                        parent.display()
                    ),
                });
            }
            validate_unix_ancestors(parent, my_uid)?;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(|create_err| FormaError::InvalidOperation {
                    reason: format!(
                        "create unix socket dir {} failed: {create_err}",
                        dir.display()
                    ),
                })?;
            // Re-validate via symlink_metadata after creation (no symlink-following chmod)
            // so a raced directory creation or symlink swap fails closed.
            validate_unix_parent_dir(dir)?;
        }
        Err(err) => {
            return Err(FormaError::InvalidOperation {
                reason: format!("stat unix socket dir {} failed: {err}", dir.display()),
            });
        }
    }

    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.file_type().is_socket() {
            return Err(FormaError::CapabilityDenied {
                extension: "ax".into(),
                reason: format!("refusing to replace non-socket path {}", path.display()),
            });
        }
        // Only remove a stale socket if nothing is listening AND it belongs to the current uid.
        match UnixStream::connect(path) {
            Ok(_) => {
                return Err(FormaError::InvalidOperation {
                    reason: format!("unix socket {} is already in use", path.display()),
                });
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                // Already vanished between stat and connect; proceed directly to bind.
            }
            Err(err) if err.kind() == std::io::ErrorKind::ConnectionRefused => {
                let my_uid = probe_current_uid(dir)?;
                if my_uid != meta.uid() {
                    return Err(FormaError::CapabilityDenied {
                        extension: "ax".into(),
                        reason: format!(
                            "refusing to remove stale unix socket {} not owned by current user",
                            path.display()
                        ),
                    });
                }
                std::fs::remove_file(path).map_err(|rm_err| FormaError::InvalidOperation {
                    reason: format!(
                        "remove stale unix socket {} failed: {rm_err}",
                        path.display()
                    ),
                })?;
            }
            Err(err) => {
                return Err(FormaError::InvalidOperation {
                    reason: format!("probe unix socket {} failed: {err}", path.display()),
                });
            }
        }
    }

    let listener = UnixListener::bind(path).map_err(|err| FormaError::InvalidOperation {
        reason: format!("bind unix socket {} failed: {err}", path.display()),
    })?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|err| {
        let _ = std::fs::remove_file(path);
        FormaError::InvalidOperation {
            reason: format!("chmod 0600 {} failed: {err}", path.display()),
        }
    })?;
    if let Err(err) = validate_unix_socket_mode(path) {
        let _ = std::fs::remove_file(path);
        return Err(err);
    }
    let canonical_dir = std::fs::canonicalize(dir).map_err(|err| {
        let _ = std::fs::remove_file(path);
        FormaError::InvalidOperation {
            reason: format!(
                "canonicalize unix socket dir {} failed: {err}",
                dir.display()
            ),
        }
    })?;
    let file_name = path.file_name().ok_or_else(|| {
        let _ = std::fs::remove_file(path);
        FormaError::InvalidOperation {
            reason: format!("unix socket path {} missing file name", path.display()),
        }
    })?;
    let canonical_path = canonical_dir.join(file_name);
    let sock_meta = std::fs::symlink_metadata(&canonical_path).map_err(|err| {
        let _ = std::fs::remove_file(path);
        FormaError::InvalidOperation {
            reason: format!(
                "stat bound unix socket {} failed: {err}",
                canonical_path.display()
            ),
        }
    })?;
    let identity = UnixSocketIdentity {
        path: canonical_path,
        dev: sock_meta.dev(),
        ino: sock_meta.ino(),
    };
    listener.set_nonblocking(true).map_err(|err| {
        remove_owned_unix_socket(&identity);
        FormaError::InvalidOperation {
            reason: format!("set_nonblocking on unix socket failed: {err}"),
        }
    })?;
    Ok((listener, identity))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::thread;

    use forma_kernel::{ReactiveGraph, Role};
    use forma_layout::Size;
    use forma_runtime::{FrameEngine, HitlLedger, PayloadValue};

    use super::*;
    use crate::AgentActionSpec;

    struct NoopActions;

    impl crate::AgentActionDispatcher for NoopActions {
        fn describe(&self, _action: &str) -> Option<AgentActionSpec> {
            None
        }

        fn invoke(
            &mut self,
            _action: &str,
            _payload: &PayloadValue,
        ) -> Result<PayloadValue, FormaError> {
            Err(FormaError::InvalidOperation {
                reason: "noop".into(),
            })
        }
    }

    fn send_http_raw(
        addr: SocketAddr,
        method: &str,
        path: &str,
        host: &str,
        auth: Option<&str>,
        body: &str,
    ) -> String {
        let mut stream = TcpStream::connect(addr).unwrap();
        let auth_hdr = auth
            .map(|t| format!("Authorization: Bearer {t}\r\n"))
            .unwrap_or_default();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\n{auth_hdr}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).unwrap();
        resp
    }

    fn send_http(addr: SocketAddr, host: &str, auth: Option<&str>, body: &str) -> String {
        send_http_raw(addr, "POST", "/mcp", host, auth, body)
    }

    #[test]
    fn live_ax_bridge_rejects_non_loopback_bind_and_empty_token() {
        let bad_ip: SocketAddr = "0.0.0.0:0".parse().unwrap();
        assert!(matches!(
            LiveAxBridge::bind(bad_ip, "secret", SessionProfile::ReadOnly),
            Err(FormaError::CapabilityDenied { .. })
        ));
        let ok_ip: SocketAddr = "127.0.0.1:0".parse().unwrap();
        assert!(matches!(
            LiveAxBridge::bind(ok_ip, "   ", SessionProfile::ReadOnly),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn live_ax_bridge_enforces_host_bearer_and_serves_inspect_tree() {
        let mut bridge = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "test-token",
            SessionProfile::ReadOnly,
        )
        .unwrap();
        let addr = bridge.local_addr();
        let host = format!("127.0.0.1:{}", addr.port());

        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 400.0,
            height: 300.0,
        });
        let root = engine.create_node();
        let btn = engine.create_node();
        engine
            .insert_child(root, btn, forma_kernel::InsertPos::Append)
            .unwrap();
        engine.register_ax(btn, Role::Button, "Run Query").unwrap();
        engine.tick(&graph, root).unwrap();

        let mut hitl = HitlLedger::new();
        let mut actions = NoopActions;
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };

        let host_bad = host.clone();
        let client = thread::spawn(move || {
            let bad_host = send_http(addr, "evil.example:80", Some("test-token"), "{}");
            let bad_auth = send_http(addr, &host_bad, Some("wrong"), "{}");
            let init = send_http(
                addr,
                &host_bad,
                Some("test-token"),
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            );
            let inspect = send_http(
                addr,
                &host_bad,
                Some("test-token"),
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"forma/inspect_tree","arguments":{}}}"#,
            );
            (bad_host, bad_auth, init, inspect)
        });

        let mut total_served = 0;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !client.is_finished() && std::time::Instant::now() < deadline {
            total_served += bridge.poll_once(&mut ctx).unwrap();
            thread::yield_now();
        }
        let (bad_host, bad_auth, init, inspect) = client.join().unwrap();
        assert!(bad_host.starts_with("HTTP/1.1 403"), "{bad_host}");
        assert!(bad_auth.starts_with("HTTP/1.1 401"), "{bad_auth}");
        assert!(init.starts_with("HTTP/1.1 200"), "{init}");
        assert!(inspect.starts_with("HTTP/1.1 200"), "{inspect}");
        assert!(inspect.contains("Run Query"), "{inspect}");
        assert!(total_served >= 2);
    }

    #[test]
    fn sse_events_require_bearer_and_coalesce_at_30hz() {
        let mut bridge = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "sse-token",
            SessionProfile::ReadOnly,
        )
        .unwrap();
        let addr = bridge.tcp_addr().unwrap();
        let host = format!("127.0.0.1:{}", addr.port());

        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 400.0,
            height: 300.0,
        });
        let root = engine.create_node();
        let btn = engine.create_node();
        engine
            .insert_child(root, btn, forma_kernel::InsertPos::Append)
            .unwrap();
        engine.register_ax(btn, Role::Button, "Initial").unwrap();
        engine.tick(&graph, root).unwrap();

        let mut hitl = HitlLedger::new();
        let mut actions = NoopActions;
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };

        // Without Bearer -> 401
        let mut unauth_stream = TcpStream::connect(addr).unwrap();
        let unauth_req =
            format!("GET /events HTTP/1.1\r\nHost: {host}\r\nAccept: text/event-stream\r\n\r\n");
        unauth_stream.write_all(unauth_req.as_bytes()).unwrap();
        let mut unauth_resp = String::new();
        unauth_stream.read_to_string(&mut unauth_resp).unwrap();
        assert!(unauth_resp.starts_with("HTTP/1.1 401"), "{unauth_resp}");

        // With valid Bearer -> 200 OK + text/event-stream
        let mut sse_stream = TcpStream::connect(addr).unwrap();
        sse_stream
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let auth_req = format!(
            "GET /events HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer sse-token\r\nAccept: text/event-stream\r\n\r\n"
        );
        sse_stream.write_all(auth_req.as_bytes()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_millis(500);
        while bridge.poll_once(&mut ctx).unwrap() == 0 && std::time::Instant::now() < deadline {
            thread::yield_now();
        }

        // Seed baseline then mutate twice within 5 ms -> only 1 event emitted.
        assert!(bridge.emit_semantics_if_changed(ctx.engine, 1, 0).is_none());
        ctx.engine.register_ax(btn, Role::Button, "First").unwrap();
        let ev1 = bridge
            .emit_semantics_if_changed(ctx.engine, 2, 1_000_000)
            .expect("first mutation emits event");
        assert_eq!(ev1.semantics_gen, 1);
        assert!(ev1.diff.contains("@e"));
        assert!(ev1.diff.contains("First"));

        ctx.engine.register_ax(btn, Role::Button, "Second").unwrap();
        assert!(
            bridge
                .emit_semantics_if_changed(ctx.engine, 3, 5_000_000)
                .is_none(),
            "second mutation within 5ms must be coalesced"
        );

        // Mutate again after 34 ms -> second event with incremented gen and coalesced diff.
        ctx.engine.register_ax(btn, Role::Button, "Third").unwrap();
        let ev2 = bridge
            .emit_semantics_if_changed(ctx.engine, 4, 35_000_000)
            .expect("mutation after 34ms emits second event");
        assert_eq!(ev2.semantics_gen, 2);
        assert!(ev2.diff.contains("@e"));
        assert!(ev2.diff.contains("Third"));

        // Verify SSE headers and both event frames arrived.
        let mut received = Vec::new();
        let mut buf = [0u8; 4096];
        let read_deadline = std::time::Instant::now() + Duration::from_millis(300);
        while std::time::Instant::now() < read_deadline {
            match sse_stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    received.extend_from_slice(&buf[..n]);
                    let s = String::from_utf8_lossy(&received);
                    if s.contains("\"semantics_gen\":2") {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let text = String::from_utf8_lossy(&received);
        assert!(text.starts_with("HTTP/1.1 200 OK\r\n"), "{text}");
        assert!(
            text.contains("Content-Type: text/event-stream\r\n"),
            "{text}"
        );
        assert!(text.contains("event: semantics_diff\n"), "{text}");
        assert!(text.contains("\"semantics_gen\":1"), "{text}");
        assert!(text.contains("\"semantics_gen\":2"), "{text}");
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_enforces_0600_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "fxu-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        let sock_path = dir.join("a.sock");
        let cfg = LiveAxConfig {
            tcp_addr: None,
            unix_socket: Some(sock_path.clone()),
            named_pipe: None,
            bearer_token: "unix-token".into(),
            profile: SessionProfile::ReadOnly,
        };
        let bridge = LiveAxBridge::from_config(cfg).unwrap();
        assert!(bridge.tcp_addr().is_none());
        assert_eq!(
            bridge.unix_socket_path().as_deref(),
            Some(sock_path.as_path())
        );
        let mode = std::fs::symlink_metadata(&sock_path)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "expected 0600 mode, got {mode:#o}");
        assert!(validate_unix_socket_mode(&sock_path).is_ok());

        let loose_sock = dir.join("l.sock");
        let _loose_listener = std::os::unix::net::UnixListener::bind(&loose_sock).unwrap();
        std::fs::set_permissions(&loose_sock, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            validate_unix_socket_mode(&loose_sock),
            Err(FormaError::CapabilityDenied { .. })
        ));

        // 0600 regular file must also be rejected (not a socket).
        let regular_file = dir.join("r.sock");
        std::fs::write(&regular_file, b"").unwrap();
        std::fs::set_permissions(&regular_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(matches!(
            validate_unix_socket_mode(&regular_file),
            Err(FormaError::CapabilityDenied { .. })
        ));

        // Symlink to a valid 0600 socket must be rejected.
        let link_path = dir.join("s.sock");
        std::os::unix::fs::symlink(&sock_path, &link_path).unwrap();
        assert!(matches!(
            validate_unix_socket_mode(&link_path),
            Err(FormaError::CapabilityDenied { .. })
        ));

        drop(bridge);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_rejects_permissive_or_symlink_parent_dir() {
        use std::os::unix::fs::PermissionsExt;

        let base = std::env::temp_dir().join(format!(
            "fxp-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        let loose_dir = base.join("loose");
        std::fs::create_dir_all(&loose_dir).unwrap();
        std::fs::set_permissions(&loose_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            LiveAxBridge::from_config(LiveAxConfig {
                tcp_addr: None,
                unix_socket: Some(loose_dir.join("ax.sock")),
                named_pipe: None,
                bearer_token: "unix-token".into(),
                profile: SessionProfile::ReadOnly,
            }),
            Err(FormaError::CapabilityDenied { .. })
        ));

        let real_dir = base.join("real");
        std::fs::create_dir_all(&real_dir).unwrap();
        std::fs::set_permissions(&real_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let sym_dir = base.join("sym");
        std::os::unix::fs::symlink(&real_dir, &sym_dir).unwrap();
        assert!(matches!(
            LiveAxBridge::from_config(LiveAxConfig {
                tcp_addr: None,
                unix_socket: Some(sym_dir.join("ax.sock")),
                named_pipe: None,
                bearer_token: "unix-token".into(),
                profile: SessionProfile::ReadOnly,
            }),
            Err(FormaError::CapabilityDenied { .. })
        ));

        // Bare relative filenames always resolve parent to "." so validation cannot be bypassed.
        assert_eq!(socket_parent_dir(Path::new("ax.sock")), Path::new("."));
        assert!(matches!(
            validate_unix_parent_dir(&loose_dir),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            validate_unix_parent_dir(&sym_dir),
            Err(FormaError::CapabilityDenied { .. })
        ));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn sse_prunes_closed_clients_so_ninth_succeeds() {
        let mut bridge = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "sse-slot-token",
            SessionProfile::ReadOnly,
        )
        .unwrap();
        let addr = bridge.tcp_addr().unwrap();
        let host = format!("127.0.0.1:{}", addr.port());

        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 200.0,
            height: 200.0,
        });
        let root = engine.create_node();
        let mut hitl = HitlLedger::new();
        let mut actions = NoopActions;
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };

        let req = format!(
            "GET /events HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer sse-slot-token\r\nAccept: text/event-stream\r\n\r\n"
        );
        let mut streams = Vec::new();
        for _ in 0..MAX_SSE_CLIENTS {
            let mut s = TcpStream::connect(addr).unwrap();
            s.write_all(req.as_bytes()).unwrap();
            streams.push(s);
        }
        let deadline = std::time::Instant::now() + Duration::from_millis(500);
        let mut served = 0;
        while served < MAX_SSE_CLIENTS && std::time::Instant::now() < deadline {
            served += bridge.poll_once(&mut ctx).unwrap();
            thread::yield_now();
        }
        assert_eq!(served, MAX_SSE_CLIENTS);

        // Close all 8 clients and deterministically poll pruning until slots release.
        for stream in &streams {
            let _ = stream.shutdown(Shutdown::Both);
        }
        drop(streams);
        let prune_deadline = std::time::Instant::now() + Duration::from_millis(500);
        while !bridge.sse_clients.is_empty() && std::time::Instant::now() < prune_deadline {
            bridge.prune_sse_clients();
            thread::yield_now();
        }
        assert!(
            bridge.sse_clients.is_empty(),
            "all closed SSE clients must prune"
        );

        let mut ninth = TcpStream::connect(addr).unwrap();
        ninth
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        ninth.write_all(req.as_bytes()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_millis(500);
        while bridge.poll_once(&mut ctx).unwrap() == 0 && std::time::Instant::now() < deadline {
            thread::yield_now();
        }
        let mut buf = [0u8; 256];
        let n = ninth.read(&mut buf).unwrap();
        let head = String::from_utf8_lossy(&buf[..n]);
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
        assert!(
            head.contains("Content-Type: text/event-stream\r\n"),
            "{head}"
        );
    }

    #[test]
    fn async_signal_fires_when_request_arrives() {
        use forma_runtime::reactor::{Reactor, ReactorConfig, VirtualWaiter};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mut reactor = Reactor::new(VirtualWaiter::new(0), ReactorConfig::default());
        let fired = Arc::new(AtomicUsize::new(0));
        let fired_cb = Arc::clone(&fired);
        let signal = reactor.create_async_signal(move || {
            fired_cb.fetch_add(1, Ordering::Relaxed);
        });

        let mut bridge = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "sig-token",
            SessionProfile::ReadOnly,
        )
        .unwrap()
        .with_async_signal(signal);
        let addr = bridge.local_addr();
        let host = format!("127.0.0.1:{}", addr.port());

        let client = thread::spawn(move || {
            send_http(
                addr,
                &host,
                Some("sig-token"),
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            )
        });

        let deadline = std::time::Instant::now() + Duration::from_millis(500);
        while !bridge.poll_wakeup() && std::time::Instant::now() < deadline {
            thread::yield_now();
        }

        let _ = reactor.run_once(1_000_000, 0, None);
        assert_eq!(fired.load(Ordering::Relaxed), 1);

        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 200.0,
            height: 200.0,
        });
        let root = engine.create_node();
        let mut hitl = HitlLedger::new();
        let mut actions = NoopActions;
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        assert_eq!(bridge.poll_once(&mut ctx).unwrap(), 1);
        let resp = client.join().unwrap();
        assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
    }

    #[test]
    fn slow_drip_client_hits_total_read_deadline() {
        let mut bridge = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "drip-token",
            SessionProfile::ReadOnly,
        )
        .unwrap();
        let addr = bridge.local_addr();

        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let barrier_tx = std::sync::Arc::clone(&barrier);
        let client = thread::spawn(move || {
            let mut stream = TcpStream::connect(addr).unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            barrier_tx.wait();
            // Send 1 byte every 60ms (< 200ms per-read timeout) for ~600ms total.
            let payload = b"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\n";
            for byte in payload.iter().take(10) {
                if stream.write_all(std::slice::from_ref(byte)).is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(60));
            }
            let mut resp = String::new();
            let _ = stream.read_to_string(&mut resp);
            resp
        });

        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 200.0,
            height: 200.0,
        });
        let root = engine.create_node();
        let mut hitl = HitlLedger::new();
        let mut actions = NoopActions;
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };

        barrier.wait();
        let start = std::time::Instant::now();
        assert_eq!(bridge.poll_once(&mut ctx).unwrap(), 0);
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_millis(50),
            "slow-drip must never block UI thread poll_once (took {elapsed:?})"
        );
        let resp = client.join().unwrap();
        assert!(
            resp.starts_with("HTTP/1.1 408 Request Timeout"),
            "expected 408 after slow-drip, got {resp:?} (elapsed {elapsed:?})"
        );
    }

    #[test]
    fn live_ax_bridge_with_journal_persists_tool_calls() {
        let dir = std::env::temp_dir().join(format!(
            "forma-ax-live-journal-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        let journal = AuditJournal::open(&dir).unwrap();
        let mut bridge = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "journal-token",
            SessionProfile::ReadOnly,
        )
        .unwrap()
        .with_journal(journal);
        let addr = bridge.local_addr();
        let host = format!("127.0.0.1:{}", addr.port());

        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 320.0,
            height: 240.0,
        });
        let root = engine.create_node();
        engine.register_ax(root, Role::Button, "Save").unwrap();
        engine.tick(&graph, root).unwrap();

        let mut hitl = HitlLedger::new();
        let mut actions = NoopActions;
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };

        let client = thread::spawn(move || {
            let init = send_http(
                addr,
                &host,
                Some("journal-token"),
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            );
            let allowed = send_http(
                addr,
                &host,
                Some("journal-token"),
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"forma/inspect_tree","arguments":{}}}"#,
            );
            let blocked = send_http(
                addr,
                &host,
                Some("journal-token"),
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"forma/dispatch_input","arguments":{"kind":"click","at":[1,1]}}}"#,
            );
            (init, allowed, blocked)
        });

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !client.is_finished() && std::time::Instant::now() < deadline {
            let _ = bridge.poll_once(&mut ctx).unwrap();
            thread::yield_now();
        }
        let (init, allowed, blocked) = client.join().unwrap();
        assert!(init.starts_with("HTTP/1.1 200"), "{init}");
        assert!(allowed.starts_with("HTTP/1.1 200"), "{allowed}");
        assert!(blocked.contains("-32604"), "{blocked}");

        drop(bridge);
        let report = crate::journal::verify_dir(&dir);
        assert!(report.first_break.is_none(), "{report:?}");
        assert_eq!(report.records, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn auth_runs_before_route_probing_and_post_validates_path_and_line_cap() {
        let mut bridge = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "route-token",
            SessionProfile::ReadOnly,
        )
        .unwrap();
        let addr = bridge.local_addr();
        let host = format!("127.0.0.1:{}", addr.port());

        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 200.0,
            height: 200.0,
        });
        let root = engine.create_node();
        let mut hitl = HitlLedger::new();
        let mut actions = NoopActions;
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };

        let host_c = host.clone();
        let client = thread::spawn(move || {
            let unauth_get = send_http_raw(addr, "GET", "/secret", &host_c, None, "");
            let unauth_del = send_http_raw(addr, "DELETE", "/mcp", &host_c, None, "");
            let unauth_post = send_http_raw(addr, "POST", "/wrong", &host_c, None, "{}");
            let bad_path =
                send_http_raw(addr, "POST", "/wrong", &host_c, Some("route-token"), "{}");
            let bad_method =
                send_http_raw(addr, "DELETE", "/mcp", &host_c, Some("route-token"), "{}");
            let too_many_lines = (0..=MAX_RPC_LINES_PER_BODY)
                .map(|i| format!(r#"{{"jsonrpc":"2.0","id":{i},"method":"ping"}}"#))
                .collect::<Vec<_>>()
                .join("\n");
            let over_cap = send_http_raw(
                addr,
                "POST",
                "/mcp",
                &host_c,
                Some("route-token"),
                &too_many_lines,
            );
            let root_ok = send_http_raw(
                addr,
                "POST",
                "/",
                &host_c,
                Some("route-token"),
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            );
            (
                unauth_get,
                unauth_del,
                unauth_post,
                bad_path,
                bad_method,
                over_cap,
                root_ok,
            )
        });

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !client.is_finished() && std::time::Instant::now() < deadline {
            let _ = bridge.poll_once(&mut ctx).unwrap();
            thread::yield_now();
        }
        let (unauth_get, unauth_del, unauth_post, bad_path, bad_method, over_cap, root_ok) =
            client.join().unwrap();
        assert!(unauth_get.starts_with("HTTP/1.1 401"), "{unauth_get}");
        assert!(unauth_del.starts_with("HTTP/1.1 401"), "{unauth_del}");
        assert!(unauth_post.starts_with("HTTP/1.1 401"), "{unauth_post}");
        assert!(bad_path.starts_with("HTTP/1.1 404"), "{bad_path}");
        assert!(bad_method.starts_with("HTTP/1.1 405"), "{bad_method}");
        assert!(over_cap.starts_with("HTTP/1.1 413"), "{over_cap}");
        assert!(root_ok.starts_with("HTTP/1.1 200"), "{root_ok}");
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_drop_preserves_replaced_socket_inode() {
        let base = std::env::temp_dir().join(format!(
            "fxi-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        let sock_path = base.join("ax.sock");
        let bridge = LiveAxBridge::from_config(LiveAxConfig {
            tcp_addr: None,
            unix_socket: Some(sock_path.clone()),
            named_pipe: None,
            bearer_token: "inode-token".into(),
            profile: SessionProfile::ReadOnly,
        })
        .unwrap();

        std::fs::remove_file(&sock_path).unwrap();
        let _replacement = std::os::unix::net::UnixListener::bind(&sock_path).unwrap();
        drop(bridge);
        assert!(
            std::fs::symlink_metadata(&sock_path).is_ok(),
            "Drop must not unlink a socket replaced with a different inode"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_rejects_non_root_symlink_ancestor() {
        use std::os::unix::fs::PermissionsExt;

        let base = std::env::temp_dir().join(format!(
            "fxa-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        let real = base.join("real");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
        let sym = base.join("sym");
        std::os::unix::fs::symlink(&real, &sym).unwrap();
        let err = LiveAxBridge::from_config(LiveAxConfig {
            tcp_addr: None,
            unix_socket: Some(sym.join("nested").join("ax.sock")),
            named_pipe: None,
            bearer_token: "anc-token".into(),
            profile: SessionProfile::ReadOnly,
        });
        assert!(matches!(err, Err(FormaError::CapabilityDenied { .. })));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_allows_only_top_level_root_os_symlinks() {
        assert!(is_allowed_os_symlink(Path::new("/var"), 0));
        assert!(is_allowed_os_symlink(Path::new("/tmp"), 0));
        assert!(!is_allowed_os_symlink(Path::new("/var"), 1000));
        assert!(!is_allowed_os_symlink(Path::new("/tmp/fxa-1/sym"), 0));
        assert!(!is_allowed_os_symlink(Path::new("/var/sym"), 0));
        assert!(!is_allowed_os_symlink(Path::new("/"), 0));
        assert!(!is_allowed_os_symlink(Path::new("/var/../tmp"), 0));
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_refuses_mkdir_under_world_writable_ancestor() {
        use std::os::unix::fs::PermissionsExt;

        let base = std::env::temp_dir().join(format!(
            "fxw-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        let safe_parent = base.join("safe");
        let missing_dir = safe_parent.join("nested");
        std::fs::create_dir_all(&safe_parent).unwrap();
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o777)).unwrap();
        std::fs::set_permissions(&safe_parent, std::fs::Permissions::from_mode(0o700)).unwrap();

        let err = LiveAxBridge::from_config(LiveAxConfig {
            tcp_addr: None,
            unix_socket: Some(missing_dir.join("ax.sock")),
            named_pipe: None,
            bearer_token: "ww-token".into(),
            profile: SessionProfile::ReadOnly,
        });
        assert!(matches!(err, Err(FormaError::CapabilityDenied { .. })));
        assert!(
            !missing_dir.exists(),
            "must not create socket directory under world-writable non-sticky ancestor"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn live_ax_bridge_dev_reload_requires_opt_in_sandbox_and_init() {
        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 320.0,
            height: 240.0,
        });
        let root = engine.create_node();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NoopActions;

        // 1. Default bridge (no with_dev_reload) returns -32601.
        let mut default_bridge = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "tok",
            SessionProfile::Sandbox,
        )
        .unwrap();
        let d_addr = default_bridge.local_addr();
        let d_host = format!("127.0.0.1:{}", d_addr.port());
        let c1 = thread::spawn(move || {
            let init = send_http(
                d_addr,
                &d_host,
                Some("tok"),
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            );
            let reload = send_http(
                d_addr,
                &d_host,
                Some("tok"),
                r#"{"jsonrpc":"2.0","id":2,"method":"dev/reload_script","params":{"bundle":""}}"#,
            );
            (init, reload)
        });
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !c1.is_finished() && std::time::Instant::now() < deadline {
            let _ = default_bridge.poll_once(&mut ctx).unwrap();
            thread::yield_now();
        }
        let (_, d_reload) = c1.join().unwrap();
        assert!(d_reload.contains("-32601"), "{d_reload}");

        // 2. ReadOnly bridge even with with_dev_reload returns -32604.
        let ro_bridge = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "tok",
            SessionProfile::ReadOnly,
        )
        .unwrap()
        .with_dev_reload();
        let ro_addr = ro_bridge.local_addr();
        let ro_host = format!("127.0.0.1:{}", ro_addr.port());
        let ro_resp = send_http(
            ro_addr,
            &ro_host,
            Some("tok"),
            r#"{"jsonrpc":"2.0","id":2,"method":"dev/reload_script","params":{"bundle":"1"}}"#,
        );
        assert!(ro_resp.contains("-32604"), "{ro_resp}");
        drop(ro_bridge);

        // 3. Opt-in Sandbox bridge enforces auth, init, non-null id, batch block, and poll_wakeup peek.
        let dir = TempDirGuard::new("sandbox-opt-in");
        let journal = AuditJournal::open(dir.path()).unwrap();
        let mut bridge = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "tok",
            SessionProfile::Sandbox,
        )
        .unwrap()
        .with_dev_reload_policy(DevReloadPolicy::AllowExplicitDev)
        .with_journal(journal);
        let addr = bridge.local_addr();
        let host = format!("127.0.0.1:{}", addr.port());
        let c3 = thread::spawn(move || {
            let bad_auth = send_http(
                addr,
                &host,
                Some("wrong"),
                r#"{"jsonrpc":"2.0","id":1,"method":"dev/reload_script","params":{"bundle":"1"}}"#,
            );
            let missing_id = send_http(
                addr,
                &host,
                Some("tok"),
                r#"{"jsonrpc":"2.0","method":"dev/reload_script","params":{"bundle":"1"}}"#,
            );
            let null_id = send_http(
                addr,
                &host,
                Some("tok"),
                r#"{"jsonrpc":"2.0","id":null,"method":"dev/reload_script","params":{"bundle":"1"}}"#,
            );
            let uninit = send_http(
                addr,
                &host,
                Some("tok"),
                r#"{"jsonrpc":"2.0","id":2,"method":"dev/reload_script","params":{"bundle":"1"}}"#,
            );
            let init = send_http(
                addr,
                &host,
                Some("tok"),
                r#"{"jsonrpc":"2.0","id":3,"method":"initialize","params":{}}"#,
            );
            let batch = send_http(
                addr,
                &host,
                Some("tok"),
                "{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"dev/reload_script\",\"params\":{\"bundle\":\"1\"}}\n{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"tools/list\",\"params\":{}}",
            );
            let ok = send_http(
                addr,
                &host,
                Some("tok"),
                r#"{"jsonrpc":"2.0","id":6,"method":"dev/reload_script","params":{"bundle":"ok"}}"#,
            );
            (bad_auth, missing_id, null_id, uninit, init, batch, ok)
        });

        let mut woke_on_dev = false;
        let mut served = 0usize;
        let mut handler_calls = 0usize;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !c3.is_finished() && std::time::Instant::now() < deadline {
            if bridge.poll_wakeup() {
                woke_on_dev = true;
            }
            let _ = bridge.poll_once(&mut ctx).unwrap();
            served += bridge.poll_dev_reload(|params| {
                handler_calls += 1;
                assert_eq!(params["bundle"], "ok");
                Ok(serde_json::json!({ "ok": true }))
            });
            thread::yield_now();
        }
        let (bad_auth, missing_id, null_id, uninit, init, batch, ok) = c3.join().unwrap();
        assert!(bad_auth.starts_with("HTTP/1.1 401"), "{bad_auth}");
        assert!(missing_id.contains("-32600"), "{missing_id}");
        assert!(null_id.contains("-32600"), "{null_id}");
        assert!(uninit.contains("-32002"), "{uninit}");
        assert!(init.starts_with("HTTP/1.1 200"), "{init}");
        assert!(batch.contains("-32601"), "{batch}");
        assert!(ok.contains("\"ok\":true"), "{ok}");
        assert!(woke_on_dev);
        assert_eq!(served, 2);
        assert_eq!(handler_calls, 1);
        drop(bridge);
        let report = crate::journal::verify_dir(dir.path());
        assert_eq!(report.first_break, None, "{report:?}");
        assert_eq!(report.records, 4, "{report:?}");
    }

    #[test]
    fn dispatch_fuic_reload_rpc_validates_bounds_and_rolls_back_malformed_bytes() {
        use base64::Engine as _;
        use forma_layout::Size;
        use forma_runtime::ir_schema::NodeKind;
        use forma_runtime::{CommandNodeId, UiCommand, UiCommandExecutor, encode_batch};

        let mut engine = FrameEngine::new(Size {
            width: 320.0,
            height: 240.0,
        });
        let mut exec = UiCommandExecutor::new();

        let valid = encode_batch(&[
            UiCommand::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        let valid_b64 = base64::engine::general_purpose::STANDARD.encode(&valid);
        let ok = dispatch_fuic_reload_rpc(
            &mut exec,
            &mut engine,
            &serde_json::json!({ "fuic_base64": valid_b64 }),
        )
        .unwrap();
        assert_eq!(ok["ok"], true);
        assert_eq!(ok["commands_applied"], 2);
        assert_eq!(ok["root_id"], 1);

        // Oversized base64 rejected pre-decode with -32602.
        let huge = "A".repeat(MAX_RELOAD_FUIC_BASE64_CHARS + 1);
        let err = dispatch_fuic_reload_rpc(
            &mut exec,
            &mut engine,
            &serde_json::json!({ "fuic_base64": huge }),
        )
        .unwrap_err();
        assert_eq!(err.0, -32602);

        // Mixing fuic_base64 with bundle rejected with -32602.
        let mix_err = dispatch_fuic_reload_rpc(
            &mut exec,
            &mut engine,
            &serde_json::json!({ "fuic_base64": valid_b64, "bundle": "1" }),
        )
        .unwrap_err();
        assert_eq!(mix_err.0, -32602);

        // Invalid base64 yields structured ok=false without crashing.
        let bad_b64 = dispatch_fuic_reload_rpc(
            &mut exec,
            &mut engine,
            &serde_json::json!({ "fuic_base64": "!!!not-base64!!!" }),
        )
        .unwrap();
        assert_eq!(bad_b64["ok"], false);
        assert_eq!(bad_b64["error"]["stage"], "fuic_decode");

        // Truncated FUIC bytes yield stage="fuic_decode" and keep root 1 alive.
        let trunc_b64 = base64::engine::general_purpose::STANDARD.encode(&valid[..4]);
        let bad_wire = dispatch_fuic_reload_rpc(
            &mut exec,
            &mut engine,
            &serde_json::json!({ "fuic_base64": trunc_b64 }),
        )
        .unwrap();
        assert_eq!(bad_wire["ok"], false);
        assert_eq!(bad_wire["error"]["stage"], "fuic_decode");
        assert_eq!(exec.root_command_id(), Some(CommandNodeId(1)));
    }

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            use std::sync::atomic::AtomicU64;
            static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);
            let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!(
                "forma-ax-dev-reload-{tag}-{}-{seq}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            Self(dir)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn read_journal_lines(dir: &std::path::Path) -> Vec<serde_json::Value> {
        let mut segments: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("audit-") && n.ends_with(".jsonl"))
            })
            .collect();
        segments.sort();
        let mut lines = Vec::new();
        for seg in segments {
            let text = std::fs::read_to_string(seg).unwrap();
            for line in text.lines() {
                lines.push(serde_json::from_str(line).unwrap());
            }
        }
        lines
    }

    #[test]
    fn dev_reload_rejects_generic_bearer_profile_and_audits_denial() {
        let dir = TempDirGuard::new("reject-generic");
        let journal = AuditJournal::open(dir.path()).unwrap();
        let mut bridge = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "tok",
            SessionProfile::Sandbox,
        )
        .unwrap()
        .with_dev_reload()
        .with_journal(journal);
        let addr = bridge.local_addr();
        let host = format!("127.0.0.1:{}", addr.port());

        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 320.0,
            height: 240.0,
        });
        let root = engine.create_node();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NoopActions;
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };

        let params = serde_json::json!({ "bundle": "console.log(1)" });
        let params_bytes = serde_json::to_vec(&params).unwrap();
        let expected_sha = crate::journal::sha256_hex(&params_bytes);
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "dev/reload_script",
            "params": params,
        })
        .to_string();

        let client = thread::spawn(move || {
            let init = send_http(
                addr,
                &host,
                Some("tok"),
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            );
            let reload = send_http(addr, &host, Some("tok"), &body);
            (init, reload)
        });

        let mut handler_calls = 0usize;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !client.is_finished() && std::time::Instant::now() < deadline {
            let _ = bridge.poll_once(&mut ctx).unwrap();
            let _ = bridge.poll_dev_reload(|_| {
                handler_calls += 1;
                Ok(serde_json::json!({ "ok": true }))
            });
            thread::yield_now();
        }
        let (init, reload) = client.join().unwrap();
        assert!(init.starts_with("HTTP/1.1 200"), "{init}");
        assert!(reload.contains("-32604"), "{reload}");
        assert_eq!(handler_calls, 0);

        drop(bridge);
        let report = crate::journal::verify_dir(dir.path());
        assert_eq!(report.first_break, None, "{report:?}");
        assert_eq!(report.records, 1, "{report:?}");
        let lines = read_journal_lines(dir.path());
        let rec = &lines[0]["record"];
        assert_eq!(rec["tool"], "dev/reload_script");
        assert_eq!(rec["risk"], "destructive");
        assert_eq!(rec["verdict"], "blocked");
        assert_eq!(rec["dev_reload"]["outcome"], "denied");
        assert_eq!(rec["dev_reload"]["payload_kind"], "js_bundle");
        assert_eq!(rec["dev_reload"]["byte_len"], params_bytes.len() as u64);
        assert_eq!(rec["dev_reload"]["payload_sha256"], expected_sha);
    }

    #[test]
    fn dev_reload_records_sha256_chain_for_allow_and_rollback() {
        let dir = TempDirGuard::new("allow-rollback");
        let journal = AuditJournal::open(dir.path()).unwrap();
        let mut bridge = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "tok",
            SessionProfile::Sandbox,
        )
        .unwrap()
        .with_dev_reload_policy(DevReloadPolicy::AllowExplicitDev)
        .with_journal(journal);
        let addr = bridge.local_addr();
        let host = format!("127.0.0.1:{}", addr.port());

        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 320.0,
            height: 240.0,
        });
        let root = engine.create_node();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NoopActions;
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };

        let params_ok = serde_json::json!({ "bundle": "ok()", "dtcg_json": null });
        let params_err = serde_json::json!({ "bundle": "bad()", "dtcg_json": "{}" });
        let ok_bytes = serde_json::to_vec(&params_ok).unwrap();
        let err_bytes = serde_json::to_vec(&params_err).unwrap();
        let ok_sha = crate::journal::sha256_hex(&ok_bytes);
        let err_sha = crate::journal::sha256_hex(&err_bytes);
        let body_ok = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "dev/reload_script",
            "params": params_ok,
        })
        .to_string();
        let body_err = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "dev/reload_script",
            "params": params_err,
        })
        .to_string();

        let client = thread::spawn(move || {
            let init = send_http(
                addr,
                &host,
                Some("tok"),
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            );
            let r_ok = send_http(addr, &host, Some("tok"), &body_ok);
            let r_err = send_http(addr, &host, Some("tok"), &body_err);
            (init, r_ok, r_err)
        });

        let mut call_idx = 0usize;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !client.is_finished() && std::time::Instant::now() < deadline {
            let _ = bridge.poll_once(&mut ctx).unwrap();
            let _ = bridge.poll_dev_reload(|_| {
                call_idx += 1;
                if call_idx == 1 {
                    Ok(serde_json::json!({ "ok": true }))
                } else {
                    Err((-32000, "rollback".to_owned()))
                }
            });
            thread::yield_now();
        }
        let (init, r_ok, r_err) = client.join().unwrap();
        assert!(init.starts_with("HTTP/1.1 200"), "{init}");
        assert!(r_ok.contains("\"ok\":true"), "{r_ok}");
        assert!(r_err.contains("-32000"), "{r_err}");
        assert_eq!(call_idx, 2);

        drop(bridge);
        let report = crate::journal::verify_dir(dir.path());
        assert_eq!(report.first_break, None, "{report:?}");
        assert_eq!(report.records, 2, "{report:?}");
        let lines = read_journal_lines(dir.path());
        let l0 = &lines[0]["record"];
        let l1 = &lines[1]["record"];
        assert_eq!(l0["verdict"], "allowed");
        assert_eq!(l0["dev_reload"]["outcome"], "allowed");
        assert_eq!(l0["dev_reload"]["payload_kind"], "js_bundle");
        assert_eq!(l0["dev_reload"]["byte_len"], ok_bytes.len() as u64);
        assert_eq!(l0["dev_reload"]["payload_sha256"], ok_sha);
        assert_eq!(lines[1]["prev_hash"], lines[0]["hash"]);
        assert_eq!(l1["verdict"], "blocked");
        assert_eq!(l1["dev_reload"]["outcome"], "rolled_back");
        assert_eq!(l1["dev_reload"]["payload_kind"], "js_bundle+dtcg_json");
        assert_eq!(l1["dev_reload"]["byte_len"], err_bytes.len() as u64);
        assert_eq!(l1["dev_reload"]["payload_sha256"], err_sha);
        assert!(
            l1["tick_ns"].as_u64().unwrap() > l0["tick_ns"].as_u64().unwrap(),
            "tick_ns must advance monotonically"
        );
    }

    #[test]
    fn dev_reload_fails_closed_when_audit_journal_write_fails() {
        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 320.0,
            height: 240.0,
        });
        let root = engine.create_node();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NoopActions;
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };

        // Subcase A: pre-handler failure blocks execution (handler_calls == 0, -32604).
        let dir_pre = TempDirGuard::new("fail-pre");
        let journal_pre = AuditJournal::open(dir_pre.path()).unwrap();
        let mut bridge_pre = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "tok",
            SessionProfile::Sandbox,
        )
        .unwrap()
        .with_dev_reload_policy(DevReloadPolicy::AllowExplicitDev)
        .with_journal(journal_pre);
        bridge_pre.set_journal_fail_writes(true);
        let addr = bridge_pre.local_addr();
        let host = format!("127.0.0.1:{}", addr.port());
        let client_pre = thread::spawn(move || {
            let init = send_http(
                addr,
                &host,
                Some("tok"),
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            );
            let reload = send_http(
                addr,
                &host,
                Some("tok"),
                r#"{"jsonrpc":"2.0","id":2,"method":"dev/reload_script","params":{"bundle":"x"}}"#,
            );
            (init, reload)
        });
        let mut pre_calls = 0usize;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !client_pre.is_finished() && std::time::Instant::now() < deadline {
            let _ = bridge_pre.poll_once(&mut ctx).unwrap();
            let _ = bridge_pre.poll_dev_reload(|_| {
                pre_calls += 1;
                Ok(serde_json::json!({ "ok": true }))
            });
            thread::yield_now();
        }
        let (init, reload) = client_pre.join().unwrap();
        assert!(init.starts_with("HTTP/1.1 200"), "{init}");
        assert!(reload.contains("-32604"), "{reload}");
        assert_eq!(pre_calls, 0);
        drop(bridge_pre);

        // Subcase B: post-handler mid-stream write failure never leaks Ok(result).
        let dir_post = TempDirGuard::new("fail-post");
        let journal_post = AuditJournal::open(dir_post.path()).unwrap();
        let mut bridge_post = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "tok",
            SessionProfile::Sandbox,
        )
        .unwrap()
        .with_dev_reload_policy(DevReloadPolicy::AllowExplicitDev)
        .with_journal(journal_post);
        let addr_post = bridge_post.local_addr();
        let host_post = format!("127.0.0.1:{}", addr_post.port());
        let client_post = thread::spawn(move || {
            let init = send_http(
                addr_post,
                &host_post,
                Some("tok"),
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            );
            let reload = send_http(
                addr_post,
                &host_post,
                Some("tok"),
                r#"{"jsonrpc":"2.0","id":2,"method":"dev/reload_script","params":{"bundle":"x"}}"#,
            );
            (init, reload)
        });
        let slot = Arc::clone(&bridge_post.journal_slot);
        let mut post_calls = 0usize;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !client_post.is_finished() && std::time::Instant::now() < deadline {
            let _ = bridge_post.poll_once(&mut ctx).unwrap();
            let _ = bridge_post.poll_dev_reload(|_| {
                post_calls += 1;
                if let Ok(Some(journal)) = clone_journal(&slot) {
                    journal.lock().unwrap().set_fail_writes(true);
                }
                Ok(serde_json::json!({ "ok": true, "secret_leaked": true }))
            });
            thread::yield_now();
        }
        let (init_post, reload_post) = client_post.join().unwrap();
        assert!(init_post.starts_with("HTTP/1.1 200"), "{init_post}");
        assert!(reload_post.contains("-32604"), "{reload_post}");
        assert!(!reload_post.contains("secret_leaked"), "{reload_post}");
        assert_eq!(post_calls, 1);
    }

    #[test]
    fn dev_reload_audits_ok_false_payload_as_rolled_back_and_denies_without_journal() {
        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 320.0,
            height: 240.0,
        });
        let root = engine.create_node();
        engine.tick(&graph, root).unwrap();
        let mut hitl = HitlLedger::new();
        let mut actions = NoopActions;
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };

        // Subcase A: Ok({"ok": false, ...}) is audited as rolled_back.
        let dir_a = TempDirGuard::new("ok-false");
        let journal_a = AuditJournal::open(dir_a.path()).unwrap();
        let mut bridge_a = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "tok",
            SessionProfile::Sandbox,
        )
        .unwrap()
        .with_dev_reload_policy(DevReloadPolicy::AllowExplicitDev)
        .with_journal(journal_a);
        let addr_a = bridge_a.local_addr();
        let host_a = format!("127.0.0.1:{}", addr_a.port());
        let client_a = thread::spawn(move || {
            let init = send_http(
                addr_a,
                &host_a,
                Some("tok"),
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            );
            let reload = send_http(
                addr_a,
                &host_a,
                Some("tok"),
                r#"{"jsonrpc":"2.0","id":2,"method":"dev/reload_script","params":{"fuic_base64":"AAAA","bundle":null}}"#,
            );
            (init, reload)
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !client_a.is_finished() && std::time::Instant::now() < deadline {
            let _ = bridge_a.poll_once(&mut ctx).unwrap();
            let _ = bridge_a.poll_dev_reload(|_| {
                Ok(serde_json::json!({ "ok": false, "error": { "stage": "fuic_decode" } }))
            });
            thread::yield_now();
        }
        let (_, reload_a) = client_a.join().unwrap();
        assert!(reload_a.contains("\"ok\":false"), "{reload_a}");
        drop(bridge_a);
        let report_a = crate::journal::verify_dir(dir_a.path());
        assert_eq!(report_a.first_break, None, "{report_a:?}");
        assert_eq!(report_a.records, 1, "{report_a:?}");
        let lines_a = read_journal_lines(dir_a.path());
        assert_eq!(lines_a[0]["record"]["verdict"], "blocked");
        assert_eq!(lines_a[0]["record"]["dev_reload"]["outcome"], "rolled_back");
        assert_eq!(
            lines_a[0]["record"]["dev_reload"]["payload_kind"],
            "fuic_ir"
        );

        // Subcase B: AllowExplicitDev without journal fails closed with -32604.
        let mut bridge_b = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "tok",
            SessionProfile::Sandbox,
        )
        .unwrap()
        .with_dev_reload_policy(DevReloadPolicy::AllowExplicitDev);
        let addr_b = bridge_b.local_addr();
        let host_b = format!("127.0.0.1:{}", addr_b.port());
        let client_b = thread::spawn(move || {
            let init = send_http(
                addr_b,
                &host_b,
                Some("tok"),
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            );
            let reload = send_http(
                addr_b,
                &host_b,
                Some("tok"),
                r#"{"jsonrpc":"2.0","id":2,"method":"dev/reload_script","params":{"bundle":"x"}}"#,
            );
            (init, reload)
        });
        let mut calls_b = 0usize;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !client_b.is_finished() && std::time::Instant::now() < deadline {
            let _ = bridge_b.poll_once(&mut ctx).unwrap();
            let _ = bridge_b.poll_dev_reload(|_| {
                calls_b += 1;
                Ok(serde_json::json!({ "ok": true }))
            });
            thread::yield_now();
        }
        let (_, reload_b) = client_b.join().unwrap();
        assert!(reload_b.contains("-32604"), "{reload_b}");
        assert_eq!(calls_b, 0);
        drop(bridge_b);

        // Subcase C: ReadOnly + AllowExplicitDev + journal denies with -32604 and audits denial.
        let dir_c = TempDirGuard::new("readonly-allow");
        let journal_c = AuditJournal::open(dir_c.path()).unwrap();
        let bridge_c = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "tok",
            SessionProfile::ReadOnly,
        )
        .unwrap()
        .with_dev_reload_policy(DevReloadPolicy::AllowExplicitDev)
        .with_journal(journal_c);
        let addr_c = bridge_c.local_addr();
        let host_c = format!("127.0.0.1:{}", addr_c.port());
        let reload_c = send_http(
            addr_c,
            &host_c,
            Some("tok"),
            r#"{"jsonrpc":"2.0","id":2,"method":"dev/reload_script","params":{"bundle":null}}"#,
        );
        assert!(reload_c.contains("-32604"), "{reload_c}");
        drop(bridge_c);
        let report_c = crate::journal::verify_dir(dir_c.path());
        assert_eq!(report_c.first_break, None, "{report_c:?}");
        assert_eq!(report_c.records, 1, "{report_c:?}");
        let lines_c = read_journal_lines(dir_c.path());
        assert_eq!(lines_c[0]["record"]["verdict"], "blocked");
        assert_eq!(lines_c[0]["record"]["dev_reload"]["outcome"], "denied");
        assert_eq!(lines_c[0]["record"]["dev_reload"]["payload_kind"], "empty");
    }
}
