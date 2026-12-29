//! 非阻塞回环 HTTP / Unix Domain Socket MCP 实时桥(`LiveAxBridge`):供任意运行中 FormaUI 应用挂载。
//!
//! 复用 [`crate::http`] 的请求解析、SSE 编码与 K8 守卫(`Host` / `Origin` / 常量时间 `Bearer`)
//! 以及 [`GovernedSession::handle_request`] 的治理分发,零新增外部依赖。
//!
//! Unix-only [`LiveAxConfig`] 实例(无 TCP 监听器)应使用 [`LiveAxBridge::tcp_addr`] 与
//! [`LiveAxBridge::unix_socket_path`] 查询绑定端点;[`LiveAxBridge::local_addr`] 仅在 TCP
//! 已绑定时返回真实地址。

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use forma_kernel::FormaError;
use forma_runtime::FrameEngine;
use forma_runtime::reactor::AsyncSignal;

use crate::compact::{CompactDiff, CompactProjector};
use crate::http::{
    MAX_BODY_BYTES, MAX_HEADER_BYTES, parse_request, response, sse_frame, sse_headers,
    validate_http_request,
};
use crate::journal::AuditJournal;
use crate::{AxContext, AxServer, GovernedSession, SessionProfile};

/// Minimum interval between emitted SSE `semantics_diff` frames (30 Hz cap).
pub const SSE_MIN_INTERVAL_NS: u64 = 33_333_333;
/// 单次 `poll_once` 最多处理的 HTTP 请求尝试数(保护 UI 帧预算)。
const MAX_REQUESTS_PER_POLL: usize = 16;
/// Maximum number of concurrent SSE subscriber streams.
const MAX_SSE_CLIENTS: usize = 8;
/// 单条连接读写超时(毫秒)。
const IO_TIMEOUT: Duration = Duration::from_millis(200);

/// Configuration for [`LiveAxBridge::from_config`].
#[derive(Clone, Debug)]
pub struct LiveAxConfig {
    /// Optional loopback TCP bind address (`127.0.0.1` / `::1`).
    pub tcp_addr: Option<SocketAddr>,
    /// Optional Unix domain socket path (`0600` permissions enforced on Unix).
    pub unix_socket: Option<PathBuf>,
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
}

impl ClientStream {
    fn is_tcp(&self) -> bool {
        matches!(self, Self::Tcp(_))
    }

    fn set_nonblocking(&self, nonblocking: bool) -> std::io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.set_nonblocking(nonblocking),
            #[cfg(unix)]
            Self::Unix(stream) => stream.set_nonblocking(nonblocking),
        }
    }

    fn set_read_timeout(&self, timeout: Option<Duration>) -> std::io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.set_read_timeout(timeout),
            #[cfg(unix)]
            Self::Unix(stream) => stream.set_read_timeout(timeout),
        }
    }

    fn set_write_timeout(&self, timeout: Option<Duration>) -> std::io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.set_write_timeout(timeout),
            #[cfg(unix)]
            Self::Unix(stream) => stream.set_write_timeout(timeout),
        }
    }

    fn shutdown(&self, how: Shutdown) -> std::io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.shutdown(how),
            #[cfg(unix)]
            Self::Unix(stream) => stream.shutdown(how),
        }
    }
}

impl Read for ClientStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Tcp(stream) => stream.read(buf),
            #[cfg(unix)]
            Self::Unix(stream) => stream.read(buf),
        }
    }
}

impl Write for ClientStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Tcp(stream) => stream.write(buf),
            #[cfg(unix)]
            Self::Unix(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.flush(),
            #[cfg(unix)]
            Self::Unix(stream) => stream.flush(),
        }
    }
}

/// 实时应用挂载的非阻塞回环 HTTP / Unix Domain Socket MCP 桥。
pub struct LiveAxBridge {
    tcp_listener: Option<TcpListener>,
    local_addr: Option<SocketAddr>,
    #[cfg(unix)]
    unix_listener: Option<std::os::unix::net::UnixListener>,
    unix_socket_path: Option<PathBuf>,
    bearer_token: String,
    session: GovernedSession,
    sse_clients: Vec<ClientStream>,
    projector: CompactProjector,
    has_baseline: bool,
    semantics_gen: u64,
    last_sse_emit_ns: Option<u64>,
    async_signal: Option<AsyncSignal>,
    pending_tcp: Option<TcpStream>,
    #[cfg(unix)]
    pending_unix: Option<std::os::unix::net::UnixStream>,
}

impl Drop for LiveAxBridge {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(path) = self.unix_socket_path.take() {
            let _ = std::fs::remove_file(path);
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
            bearer_token: bearer_token.into(),
            profile,
        })
    }

    /// Construct a [`LiveAxBridge`] from [`LiveAxConfig`] supporting loopback TCP,
    /// `0600` Unix domain sockets, or both.
    ///
    /// # Errors
    ///
    /// - Non-loopback TCP address or unsafe Unix socket mode returns [`FormaError::CapabilityDenied`];
    /// - Missing listeners, empty Bearer token, or OS bind errors return [`FormaError::InvalidOperation`].
    pub fn from_config(cfg: LiveAxConfig) -> Result<Self, FormaError> {
        if cfg.bearer_token.trim().is_empty() {
            return Err(FormaError::InvalidOperation {
                reason: "LiveAxBridge requires non-empty bearer token".into(),
            });
        }
        if cfg.tcp_addr.is_none() && cfg.unix_socket.is_none() {
            return Err(FormaError::InvalidOperation {
                reason: "LiveAxBridge requires at least one of tcp_addr or unix_socket".into(),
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
        let (unix_listener, unix_socket_path) = match cfg.unix_socket {
            Some(path) => {
                let listener = bind_unix_socket(&path)?;
                (Some(listener), Some(path))
            }
            None => (None, None),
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

        let session = GovernedSession::new(AxServer::new(), 0)
            .with_profile(cfg.profile)
            .with_actor("live-mcp")
            .with_session_name("live");

        Ok(Self {
            tcp_listener,
            local_addr,
            #[cfg(unix)]
            unix_listener,
            unix_socket_path,
            bearer_token: cfg.bearer_token,
            session,
            sse_clients: Vec::new(),
            projector: CompactProjector::default(),
            has_baseline: false,
            semantics_gen: 0,
            last_sse_emit_ns: None,
            async_signal: None,
            pending_tcp: None,
            #[cfg(unix)]
            pending_unix: None,
        })
    }

    /// Attach a lock-free [`AsyncSignal`] fired by [`Self::poll_wakeup`] when a client connects.
    #[must_use]
    pub fn with_async_signal(mut self, signal: AsyncSignal) -> Self {
        self.async_signal = Some(signal);
        self
    }

    /// Attach an append-only hash-chained [`AuditJournal`] to persist all tool-call audit records.
    #[must_use]
    pub fn with_journal(mut self, journal: AuditJournal) -> Self {
        self.session.set_journal(Arc::new(Mutex::new(journal)));
        self
    }

    /// 返回实际监听的回环地址(支持端口 `0` 自动分配)。
    ///
    /// Note: only valid when a TCP listener is bound. For Unix-only [`LiveAxConfig`] instances,
    /// prefer [`Self::tcp_addr`] and [`Self::unix_socket_path`].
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

    /// Non-blocking readiness check: peeks/accepts one pending connection without needing
    /// an [`AxContext`], and triggers [`AsyncSignal::send`] if attached.
    pub fn poll_wakeup(&mut self) -> bool {
        let mut ready = self.pending_tcp.is_some();
        #[cfg(unix)]
        {
            ready |= self.pending_unix.is_some();
        }
        if !ready
            && let Some(listener) = self.tcp_listener.as_ref()
            && let Ok((stream, _peer)) = listener.accept()
        {
            self.pending_tcp = Some(stream);
            ready = true;
        }
        #[cfg(unix)]
        if !ready
            && let Some(listener) = self.unix_listener.as_ref()
            && let Ok((stream, _peer)) = listener.accept()
        {
            self.pending_unix = Some(stream);
            ready = true;
        }
        if ready && let Some(signal) = self.async_signal.as_ref() {
            signal.send();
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

    /// 非阻塞排空最多 [`MAX_REQUESTS_PER_POLL`] 条待处理 HTTP MCP 请求,
    /// 返回本次成功响应的请求数。
    pub fn poll_once(&mut self, ctx: &mut AxContext<'_>) -> Result<usize, FormaError> {
        let mut attempts = 0usize;
        let mut served = 0usize;
        while attempts < MAX_REQUESTS_PER_POLL {
            let Some(stream) = self.next_connection() else {
                break;
            };
            attempts += 1;
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
            let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
            if self.handle_connection(stream, ctx) {
                served += 1;
            }
        }
        Ok(served)
    }

    fn next_connection(&mut self) -> Option<ClientStream> {
        if let Some(stream) = self.pending_tcp.take() {
            return Some(ClientStream::Tcp(stream));
        }
        #[cfg(unix)]
        if let Some(stream) = self.pending_unix.take() {
            return Some(ClientStream::Unix(stream));
        }
        if let Some(listener) = self.tcp_listener.as_ref()
            && let Ok((stream, _peer)) = listener.accept()
        {
            return Some(ClientStream::Tcp(stream));
        }
        #[cfg(unix)]
        if let Some(listener) = self.unix_listener.as_ref()
            && let Ok((stream, _peer)) = listener.accept()
        {
            return Some(ClientStream::Unix(stream));
        }
        None
    }

    fn check_request_guards(
        &self,
        stream: &ClientStream,
        req: &crate::http::HttpRequest,
    ) -> Option<(&'static str, &'static [u8])> {
        let expected_host = self
            .local_addr
            .map_or_else(String::new, |addr| addr.to_string());
        let result = if !stream.is_tcp() && req.header("host").is_none() {
            // Unix socket clients may omit `Host`; supply a loopback sentinel matching
            // `expected_host` so port, Origin, and Bearer guards still run through
            // `validate_http_request`.
            let mut synthetic = req.clone();
            let sentinel = if expected_host.is_empty() {
                "127.0.0.1".to_owned()
            } else {
                expected_host.clone()
            };
            synthetic.headers.push(("host".to_owned(), sentinel));
            validate_http_request(&synthetic, &self.bearer_token, &expected_host)
        } else {
            validate_http_request(req, &self.bearer_token, &expected_host)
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

    fn handle_connection(&mut self, mut stream: ClientStream, ctx: &mut AxContext<'_>) -> bool {
        let deadline = std::time::Instant::now() + IO_TIMEOUT;
        let max_total = MAX_HEADER_BYTES
            .saturating_add(MAX_BODY_BYTES)
            .saturating_add(4);
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                send_reply(
                    &mut stream,
                    "408 Request Timeout",
                    br#"{"error":"request timed out"}"#,
                );
                return false;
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
                        return false;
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
                    return false;
                }
                Err(_) => return false,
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
                return false;
            }
        };
        if req.method == "GET" && path_without_query(&req.path) == "/events" {
            if let Some((status, body)) = self.check_request_guards(&stream, &req) {
                send_reply(&mut stream, status, body);
                return false;
            }
            if self.sse_clients.len() >= MAX_SSE_CLIENTS {
                self.prune_sse_clients();
            }
            if self.sse_clients.len() >= MAX_SSE_CLIENTS {
                send_reply(
                    &mut stream,
                    "503 Service Unavailable",
                    br#"{"error":"too many sse clients"}"#,
                );
                return false;
            }
            if stream.write_all(&sse_headers()).is_err() || stream.flush().is_err() {
                let _ = stream.shutdown(Shutdown::Both);
                return false;
            }
            let _ = stream.set_nonblocking(true);
            self.sse_clients.push(stream);
            return true;
        }
        if req.method == "GET" {
            send_reply(&mut stream, "404 Not Found", br#"{"error":"not found"}"#);
            return false;
        }
        if req.method != "POST" {
            send_reply(
                &mut stream,
                "405 Method Not Allowed",
                br#"{"error":"POST or GET /events only"}"#,
            );
            return false;
        }
        if let Some((status, body)) = self.check_request_guards(&stream, &req) {
            send_reply(&mut stream, status, body);
            return false;
        }
        let Ok(body_str) = std::str::from_utf8(&req.body) else {
            send_reply(
                &mut stream,
                "400 Bad Request",
                br#"{"error":"body must be UTF-8"}"#,
            );
            return false;
        };
        let mut replies = Vec::new();
        for line in body_str.lines().map(str::trim).filter(|l| !l.is_empty()) {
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
        send_reply(&mut stream, "200 OK", out.as_bytes());
        true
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
    Ok(())
}

#[cfg(unix)]
fn bind_unix_socket(path: &Path) -> Result<std::os::unix::net::UnixListener, FormaError> {
    use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};

    // Default bare relative names (e.g. "ax.sock") to "." so parent validation always runs.
    let dir = socket_parent_dir(path);
    match std::fs::symlink_metadata(dir) {
        Ok(_) => validate_unix_parent_dir(dir)?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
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
    listener
        .set_nonblocking(true)
        .map_err(|err| FormaError::InvalidOperation {
            reason: format!("set_nonblocking on unix socket failed: {err}"),
        })?;
    Ok(listener)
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

    fn send_http(addr: SocketAddr, host: &str, auth: Option<&str>, body: &str) -> String {
        let mut stream = TcpStream::connect(addr).unwrap();
        let auth_hdr = auth
            .map(|t| format!("Authorization: Bearer {t}\r\n"))
            .unwrap_or_default();
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: {host}\r\n{auth_hdr}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).unwrap();
        resp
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
            thread::sleep(Duration::from_millis(5));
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
        bridge.poll_once(&mut ctx).unwrap();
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
            thread::sleep(Duration::from_millis(2));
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
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(served, MAX_SSE_CLIENTS);

        // Close all 8 clients so slots must be pruned before accepting the 9th.
        drop(streams);
        thread::sleep(Duration::from_millis(20));

        let mut ninth = TcpStream::connect(addr).unwrap();
        ninth
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        ninth.write_all(req.as_bytes()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_millis(500);
        while bridge.poll_once(&mut ctx).unwrap() == 0 && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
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
            thread::sleep(Duration::from_millis(2));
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

        let connected = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let connected_tx = std::sync::Arc::clone(&connected);
        let client = thread::spawn(move || {
            let mut stream = TcpStream::connect(addr).unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            connected_tx.store(true, std::sync::atomic::Ordering::Release);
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

        while !connected.load(std::sync::atomic::Ordering::Acquire) {
            thread::sleep(Duration::from_millis(1));
        }
        // Let the kernel queue the loopback connection before calling poll_once once.
        thread::sleep(Duration::from_millis(10));
        let start = std::time::Instant::now();
        assert_eq!(bridge.poll_once(&mut ctx).unwrap(), 0);
        let elapsed = start.elapsed();
        let resp = client.join().unwrap();
        assert!(
            resp.starts_with("HTTP/1.1 408 Request Timeout"),
            "expected 408 after slow-drip, got {resp:?} (elapsed {elapsed:?})"
        );
        assert!(
            elapsed < Duration::from_millis(550),
            "slow-drip stalled poll_once for {elapsed:?}"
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
            thread::sleep(Duration::from_millis(5));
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
}
