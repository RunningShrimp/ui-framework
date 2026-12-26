//! `forma mcp serve`: stdio / loopback HTTP JSON-RPC MCP server (`SPEC-01-R3.5`).
//!
//! Hosts the headless MCP session directly over stdio or loopback HTTP.

use std::io::{BufRead, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use forma_ax::{
    AuditJournal, AxContext, AxServer, GovernedSession, SessionProfile, StdioTransport,
};
use forma_kernel::{HitlLedger, ReactiveGraph};
use forma_layout::Size;
use forma_runtime::FrameEngine;

use crate::inspect::{SceneKind, VIEWPORT_H, VIEWPORT_W, build_demo_scene, build_list_scene};
use crate::{CliError, EXIT_AUTH, EXIT_IO, EXIT_OK, EXIT_USAGE};

/// Default loopback HTTP bind address.
pub const HTTP_DEFAULT_ADDR: &str = "127.0.0.1:9345";
const HTTP_BODY_LIMIT: usize = 1024 * 1024;
const HTTP_IO_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_HTTP_CONNS: usize = 16;

/// MCP transport channel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum McpTransportKind {
    /// Standard input/output JSON-RPC stream.
    #[default]
    Stdio,
    /// Loopback HTTP POST JSON-RPC server.
    Http,
}

/// `forma mcp serve` configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpServeConfig {
    /// Session governance profile (`readonly` or `sandbox`).
    pub profile: Option<SessionProfile>,
    /// Transport mode (`stdio` or `http`).
    pub transport: McpTransportKind,
    /// Target scene bound to the session.
    pub scene: SceneKind,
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
            scene: SceneKind::List,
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

fn open_journal(dir: &Option<PathBuf>) -> Result<Option<Arc<Mutex<AuditJournal>>>, CliError> {
    let Some(path) = dir else {
        return Ok(None);
    };
    let journal = AuditJournal::open(path)
        .map_err(|e| CliError::new(EXIT_IO, format!("open audit dir {}: {e}", path.display())))?;
    Ok(Some(Arc::new(Mutex::new(journal))))
}

fn run_session<R: BufRead, W: Write>(
    config: &McpServeConfig,
    reader: R,
    writer: W,
    session_name: &str,
    journal: Option<Arc<Mutex<AuditJournal>>>,
) -> Result<i32, CliError> {
    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(Size {
        width: VIEWPORT_W,
        height: VIEWPORT_H,
    });
    let scene = match config.scene {
        SceneKind::Demo => build_demo_scene(&mut engine),
        SceneKind::List => build_list_scene(&mut engine, 4),
    }
    .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
    engine.set_backend(forma_render::make_backend(
        VIEWPORT_W as u16,
        VIEWPORT_H as u16,
        config.gpu,
    ));
    engine
        .tick(&graph, scene.root)
        .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;

    let mut hitl = HitlLedger::default();
    let mut actions = forma_ax::UiActionRegistry::new();
    let mut ctx = AxContext {
        graph: &graph,
        engine: &mut engine,
        root: scene.root,
        hitl: &mut hitl,
        actions: &mut actions,
    };
    let mut transport = StdioTransport::new(reader, writer);
    let mut session = GovernedSession::new(AxServer::default(), 0)
        .with_profile(config.profile.unwrap_or(SessionProfile::Sandbox))
        .with_actor("local".to_owned())
        .with_session_name(session_name.to_owned());
    if let Some(j) = journal {
        session = session.with_journal(j);
    }
    session
        .serve(&mut ctx, &mut transport)
        .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
    Ok(EXIT_OK)
}

/// Serve a stdio MCP JSON-RPC session.
pub fn run_stdio<R: BufRead, W: Write>(
    config: &McpServeConfig,
    reader: R,
    writer: W,
) -> Result<i32, CliError> {
    let journal = open_journal(&config.audit_dir)?;
    run_session(config, reader, writer, "stdio", journal)
}

#[derive(Clone)]
struct HttpGuard {
    token: Arc<String>,
    port: u16,
}

fn serve_one(
    stream: &mut TcpStream,
    config: &McpServeConfig,
    guard: &HttpGuard,
    journal: &Option<Arc<Mutex<AuditJournal>>>,
) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > HTTP_BODY_LIMIT {
                    reply(
                        stream,
                        "413 Payload Too Large",
                        br#"{"error":"body too large"}"#,
                    );
                    return;
                }
                if matches!(forma_ax::http::parse_request(&buf), Ok(Some(_))) {
                    break;
                }
            }
            Err(_) => return,
        }
    }
    let Some((request, _)) = forma_ax::http::parse_request(&buf).ok().flatten() else {
        return;
    };
    if request.method != "POST" {
        reply(
            stream,
            "405 Method Not Allowed",
            br#"{"error":"POST only"}"#,
        );
        return;
    }
    if !forma_ax::http::check_bearer(&guard.token, request.header("authorization")) {
        reply(
            stream,
            "401 Unauthorized",
            br#"{"error":"missing or invalid bearer token"}"#,
        );
        return;
    }
    if !forma_ax::http::check_host(request.header("host")) {
        reply(
            stream,
            "403 Forbidden",
            br#"{"error":"host must be loopback"}"#,
        );
        return;
    }
    if !forma_ax::http::check_origin(request.header("origin"), guard.port) {
        reply(
            stream,
            "403 Forbidden",
            br#"{"error":"origin not allowed"}"#,
        );
        return;
    }
    let mut out = Vec::new();
    let status = match run_session(
        config,
        std::io::Cursor::new(request.body),
        &mut out,
        "http",
        journal.clone(),
    ) {
        Ok(_) => "200 OK",
        Err(_) => "500 Internal Server Error",
    };
    reply(stream, status, &out);
}

fn reply(stream: &mut TcpStream, status: &str, body: &[u8]) {
    let _ = stream.write_all(&forma_ax::http::response(status, body));
    let _ = stream.shutdown(Shutdown::Both);
}

/// Resolve the Bearer token from `--token-env` and start loopback HTTP MCP server.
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
    let listener = TcpListener::bind(&config.http_addr)
        .map_err(|e| CliError::new(EXIT_IO, format!("bind {}: {e}", config.http_addr)))?;
    let addr = listener
        .local_addr()
        .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
    if !addr.ip().is_loopback() {
        return Err(CliError::new(
            EXIT_USAGE,
            format!("--http address must be loopback, got {}", addr.ip()),
        ));
    }
    let guard = HttpGuard {
        token: Arc::new(token),
        port: addr.port(),
    };
    let journal = open_journal(&config.audit_dir)?;
    let active = Arc::new(AtomicUsize::new(0));
    for incoming in listener.incoming() {
        let Ok(mut stream) = incoming else { continue };
        if active.load(Ordering::SeqCst) >= MAX_HTTP_CONNS {
            reply(
                &mut stream,
                "503 Service Unavailable",
                br#"{"error":"too many connections"}"#,
            );
            continue;
        }
        active.fetch_add(1, Ordering::SeqCst);
        let cfg = config.clone();
        let g = guard.clone();
        let j = journal.clone();
        let count = Arc::clone(&active);
        std::thread::spawn(move || {
            let _ = stream.set_read_timeout(Some(HTTP_IO_TIMEOUT));
            let _ = stream.set_write_timeout(Some(HTTP_IO_TIMEOUT));
            serve_one(&mut stream, &cfg, &g, &j);
            count.fetch_sub(1, Ordering::SeqCst);
        });
    }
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

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            let mut s = TcpStream::connect(addr).unwrap();
            let body = "{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"initialize\",\"params\":{}}\n";
            let req = format!(
                "POST / HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            s.write_all(req.as_bytes()).unwrap();
            let mut resp = String::new();
            let _ = s.read_to_string(&mut resp);
            resp
        });
        let (mut stream, _) = listener.accept().unwrap();
        let guard = HttpGuard {
            token: Arc::new("secret".into()),
            port: addr.port(),
        };
        serve_one(&mut stream, &McpServeConfig::default(), &guard, &None);
        let resp = client.join().unwrap();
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
}
