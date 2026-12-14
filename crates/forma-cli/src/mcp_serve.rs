//! `forma mcp serve`:规范命名的 MCP 服务入口(H-M7 M1)。
//!
//! 规范锚点:ai-native §2.4(`--transport stdio|http --profile readonly|sandbox`);
//! 详设 `docs/design/PHASE-7-CLI-MCP-SERVE-M1.md` 与 `PHASE-7-CLI-MCP-HTTP-M1.md`;
//! E7 K8:HTTP 通道补 Bearer/Host/Origin 守卫、读写超时与并发上限;
//! E7 K9:stdio/http 全通道审计台账(`--audit-dir` 落盘 JSONL 哈希链)。

use std::io::{BufRead, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::dev::{DevSessionOptions, SessionAudit, run_dev_with};
use crate::{CliError, EXIT_OK};

/// MCP 服务 profile(§2.4)。E7 K7:两档都过治理门,sandbox 全集 readonly 子集。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpProfile {
    /// 只读档:仅观察类工具。
    ReadOnly,
    /// 沙箱档:全部工具,引擎状态隔离。
    Sandbox,
}

/// MCP 传输通道(§2.4 `--transport stdio|http`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum McpTransportKind {
    /// 标准输入输出(H-M7)。
    #[default]
    Stdio,
    /// 本机 HTTP 回环(单请求单连接;E7 K8 守卫收口)。
    Http,
}

/// 解析 `--transport <t>` 字面量。
pub fn parse_transport(raw: &str) -> Result<McpTransportKind, CliError> {
    match raw {
        "stdio" => Ok(McpTransportKind::Stdio),
        "http" => Ok(McpTransportKind::Http),
        other => Err(CliError::usage(&format!("unsupported transport: {other}"))),
    }
}

/// HTTP 请求体上限(ai-native §2.2 MCP 报文本就极小,1 MiB 已是宽裕护栏)。
const HTTP_BODY_LIMIT: usize = 1024 * 1024;
/// HTTP 缺省监听端口(详设 §2;避免与常见开发端口撞车)。
pub const HTTP_DEFAULT_PORT: u16 = 9345;
/// K8:每连接读写超时(慢连接不占住会话与 accept 线程)。
pub const HTTP_IO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// K8:并发连接上限;超出直接 503。
pub const MAX_HTTP_CONNS: usize = 16;

/// `forma mcp serve` 配置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpServeConfig {
    /// 会话 profile;`None` 归一为 sandbox 缺省语义(K7:仍过治理门)。
    pub profile: Option<McpProfile>,
    /// 传输通道;缺省 stdio。
    pub transport: McpTransportKind,
    /// http 监听端口;缺省 9345。
    pub port: u16,
    /// K8:http 通道必需的 Bearer 令牌;stdio 不需要。
    pub token: Option<String>,
    /// K9:审计台账目录(`audit-*.jsonl` 哈希链);`None` 不落盘。
    pub audit_dir: Option<PathBuf>,
}

impl Default for McpServeConfig {
    fn default() -> Self {
        Self {
            profile: None,
            transport: McpTransportKind::Stdio,
            port: HTTP_DEFAULT_PORT,
            token: None,
            audit_dir: None,
        }
    }
}

/// 解析 `--profile <p>` 字面量。
pub fn parse_profile(raw: &str) -> Result<McpProfile, CliError> {
    match raw {
        "readonly" => Ok(McpProfile::ReadOnly),
        "sandbox" => Ok(McpProfile::Sandbox),
        other => Err(CliError::usage(&format!("unknown profile: {other}"))),
    }
}

/// K9:按配置打开审计台账;http 多连接经 `Arc` 共享同一条链,防各连接 fork 出分叉历史。
fn session_journal(
    config: &McpServeConfig,
) -> Result<Option<Arc<Mutex<forma_ax::AuditJournal>>>, CliError> {
    let Some(dir) = config.audit_dir.as_ref() else {
        return Ok(None);
    };
    let journal = forma_ax::AuditJournal::open(dir)
        .map_err(|error| CliError::usage(&format!("open audit dir {}: {error}", dir.display())))?;
    Ok(Some(Arc::new(Mutex::new(journal))))
}

/// 单个会话(stdio 整条流,或 http 单请求体)共用的执行入口(K7/K9 收口点):
/// 全 profile 过治理门,`--audit-dir` 落盘审计台账。
fn run_session<R: BufRead, W: Write>(
    config: &McpServeConfig,
    reader: R,
    writer: W,
    session: &str,
    journal: Option<Arc<Mutex<forma_ax::AuditJournal>>>,
) -> Result<i32, CliError> {
    let profile = config.profile.map(|p| match p {
        McpProfile::ReadOnly => forma_ax::SessionProfile::ReadOnly,
        McpProfile::Sandbox => forma_ax::SessionProfile::Sandbox,
    });
    let audit = journal
        .map(SessionAudit::Shared)
        .or_else(|| config.audit_dir.clone().map(SessionAudit::Dir));
    let options = DevSessionOptions {
        profile,
        audit,
        actor: "local".to_owned(),
        session: session.to_owned(),
    };
    let code = run_dev_with(reader, writer, options, false)?;
    Ok(code.max(EXIT_OK))
}

/// 启动 stdio MCP 会话(全 profile 过治理门;`--audit-dir` 落盘审计台账)。
pub fn run<R: BufRead, W: Write>(
    config: &McpServeConfig,
    reader: R,
    writer: W,
) -> Result<i32, CliError> {
    let journal = session_journal(config)?;
    run_session(config, reader, writer, "stdio", journal)
}

/// K8:每连接守卫输入(Bearer 令牌 + 监听端口)。
#[derive(Clone)]
struct HttpGuard {
    token: Arc<String>,
    port: u16,
}

/// 把一个 HTTP 请求体交给会话并产出完整 HTTP 响应字节(详设 §2)。
fn handle_http_body(
    config: &McpServeConfig,
    journal: Option<Arc<Mutex<forma_ax::AuditJournal>>>,
    body: &[u8],
) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let result = run_session(
        config,
        std::io::Cursor::new(body.to_vec()),
        &mut out,
        "http",
        journal,
    );
    // 会话级错误(如非法 JSON 行)已由 run_session 的 JSON-RPC error 响应承载;
    // 走到这里仍失败属进程级异常,按 500 报。
    let status = if result.is_ok() {
        "200 OK"
    } else {
        "500 Internal Server Error"
    };
    forma_ax::http::response(status, &out)
}

/// 处理单个 HTTP 连接:解析请求 → 守卫(方法/Bearer/Host/Origin)→ 响应。
fn serve_one(
    stream: &mut TcpStream,
    config: &McpServeConfig,
    guard: &HttpGuard,
    journal: &Option<Arc<Mutex<forma_ax::AuditJournal>>>,
) {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match std::io::Read::read(stream, &mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > HTTP_BODY_LIMIT {
                    let _ = stream.write_all(&forma_ax::http::response(
                        "413 Payload Too Large",
                        b"{\"error\":\"body too large\"}",
                    ));
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                    return;
                }
                // 完整请求才离开读循环;Ok(None)=半截,继续读。
                if matches!(forma_ax::http::parse_request(&buf), Ok(Some(_))) {
                    break;
                }
            }
            Err(_) => return,
        }
    }
    let Some((request, _consumed)) = forma_ax::http::parse_request(&buf).ok().flatten() else {
        return;
    };
    if request.method != "POST" {
        let _ = stream.write_all(&forma_ax::http::response(
            "405 Method Not Allowed",
            b"{\"error\":\"POST only\"}",
        ));
        let _ = stream.shutdown(std::net::Shutdown::Both);
        return;
    }
    // K8:Bearer 令牌精确匹配;http 通道无令牌即拒绝。
    if !forma_ax::http::check_bearer(&guard.token, request.header("authorization")) {
        let _ = stream.write_all(&forma_ax::http::response(
            "401 Unauthorized",
            b"{\"error\":\"missing or invalid bearer token\"}",
        ));
        let _ = stream.shutdown(std::net::Shutdown::Both);
        return;
    }
    // K8:Host 必须回环(防 DNS rebinding 把内网服务暴露到公网域名)。
    if !forma_ax::http::check_host(request.header("host")) {
        let _ = stream.write_all(&forma_ax::http::response(
            "403 Forbidden",
            b"{\"error\":\"host must be loopback\"}",
        ));
        let _ = stream.shutdown(std::net::Shutdown::Both);
        return;
    }
    // K8:Origin 若存在必须本机回环同端口(浏览器跨站防护;非浏览器客户端不带 Origin)。
    if !forma_ax::http::check_origin(request.header("origin"), guard.port) {
        let _ = stream.write_all(&forma_ax::http::response(
            "403 Forbidden",
            b"{\"error\":\"origin not allowed\"}",
        ));
        let _ = stream.shutdown(std::net::Shutdown::Both);
        return;
    }
    let _ = stream.write_all(&handle_http_body(config, journal.clone(), &request.body));
    // 单请求单连接:响应即关闭,客户端 read_to_end 才能等到 EOF。
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

/// 启动 HTTP MCP 会话(K8:必需 `--token`;单请求单连接,每连接一线程)。
pub fn run_http(config: &McpServeConfig) -> Result<i32, CliError> {
    let Some(token) = config.token.clone() else {
        return Err(CliError::usage(
            "--transport http requires --token <secret> (stdio needs none)",
        ));
    };
    let listener = TcpListener::bind(("127.0.0.1", config.port))
        .map_err(|error| CliError::usage(&format!("bind 127.0.0.1:{}: {error}", config.port)))?;
    let guard = HttpGuard {
        token: Arc::new(token),
        port: config.port,
    };
    let journal = session_journal(config)?;
    let active = Arc::new(AtomicUsize::new(0));
    for incoming in listener.incoming() {
        let Ok(stream) = incoming else { continue };
        if active.load(Ordering::SeqCst) >= MAX_HTTP_CONNS {
            let mut stream = stream;
            let _ = stream.write_all(&forma_ax::http::response(
                "503 Service Unavailable",
                b"{\"error\":\"too many connections\"}",
            ));
            let _ = stream.shutdown(std::net::Shutdown::Both);
            continue;
        }
        active.fetch_add(1, Ordering::SeqCst);
        let thread_config = config.clone();
        let thread_guard = guard.clone();
        let thread_journal = journal.clone();
        let thread_active = Arc::clone(&active);
        std::thread::spawn(move || {
            let mut stream = stream;
            let _ = stream.set_read_timeout(Some(HTTP_IO_TIMEOUT));
            let _ = stream.set_write_timeout(Some(HTTP_IO_TIMEOUT));
            serve_one(&mut stream, &thread_config, &thread_guard, &thread_journal);
            thread_active.fetch_sub(1, Ordering::SeqCst);
        });
    }
    Ok(EXIT_OK)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    const TEST_TOKEN: &str = "s3cret";

    fn token_guard() -> HttpGuard {
        HttpGuard {
            token: Arc::new(TEST_TOKEN.to_owned()),
            port: HTTP_DEFAULT_PORT,
        }
    }

    fn token_config() -> McpServeConfig {
        McpServeConfig {
            token: Some(TEST_TOKEN.to_owned()),
            ..McpServeConfig::default()
        }
    }

    /// 起一对回环 socket:客户端发 `head + Content-Length + body`,宿主走 serve_one。
    fn serve_request(head: &str, body: &str) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let head = head.to_owned();
        let body = body.to_owned();
        let client = std::thread::spawn(move || {
            let mut stream = std::net::TcpStream::connect(addr).expect("connect");
            use std::io::Write as _;
            let request = format!("{head}Content-Length: {}\r\n\r\n{body}", body.len());
            stream.write_all(request.as_bytes()).expect("write");
            let mut response = String::new();
            use std::io::Read as _;
            let _ = stream.read_to_string(&mut response);
            response
        });
        let (mut stream, _) = listener.accept().expect("accept");
        serve_one(&mut stream, &token_config(), &token_guard(), &None);
        client.join().expect("join")
    }

    #[test]
    fn profile_literals_map_and_reject() {
        assert_eq!(parse_profile("readonly").unwrap(), McpProfile::ReadOnly);
        assert_eq!(parse_profile("sandbox").unwrap(), McpProfile::Sandbox);
        assert!(parse_profile("yolo").is_err());
    }

    #[test]
    fn serve_roundtrip_answers_initialize() {
        let requests = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n";
        let mut out: Vec<u8> = Vec::new();
        run(
            &McpServeConfig::default(),
            std::io::Cursor::new(requests),
            &mut out,
        )
        .expect("serve");
        let text = String::from_utf8(out).expect("utf8");
        assert!(text.contains("\"id\":1"), "response: {text}");
    }

    #[test]
    fn readonly_profile_filters_tools_and_blocks_call() {
        let init = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n";
        let list = b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n";
        let call =
            b"{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"dispatch_input\"}}\n";
        let mut input: Vec<u8> = Vec::new();
        input.extend_from_slice(init);
        input.extend_from_slice(list);
        input.extend_from_slice(call);
        let config = McpServeConfig {
            profile: Some(McpProfile::ReadOnly),
            ..McpServeConfig::default()
        };
        let mut out: Vec<u8> = Vec::new();
        run(&config, std::io::Cursor::new(input), &mut out).expect("serve");
        let text = String::from_utf8(out).expect("utf8");
        assert!(text.contains("forma/inspect_tree"), "tools/list: {text}");
        assert!(
            !text.contains("\"dispatch_input\",\"description\""),
            "leaked mutation tool: {text}"
        );
        assert!(
            text.contains("blocked by session profile"),
            "call not blocked: {text}"
        );
    }

    #[test]
    fn sandbox_profile_keeps_full_catalog() {
        let init = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n";
        let list = b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n";
        let mut input: Vec<u8> = Vec::new();
        input.extend_from_slice(init);
        input.extend_from_slice(list);
        let config = McpServeConfig {
            profile: Some(McpProfile::Sandbox),
            ..McpServeConfig::default()
        };
        let mut out: Vec<u8> = Vec::new();
        run(&config, std::io::Cursor::new(input), &mut out).expect("serve");
        let text = String::from_utf8(out).expect("utf8");
        assert!(text.contains("dispatch_input"), "catalog: {text}");
    }

    #[test]
    fn transport_literals_map_and_reject() {
        assert_eq!(parse_transport("stdio").unwrap(), McpTransportKind::Stdio);
        assert_eq!(parse_transport("http").unwrap(), McpTransportKind::Http);
        assert!(parse_transport("grpc").is_err());
        assert_eq!(McpServeConfig::default().transport, McpTransportKind::Stdio);
        assert_eq!(McpServeConfig::default().port, HTTP_DEFAULT_PORT);
        // K8/K9 缺省:无令牌、不落盘。
        assert!(McpServeConfig::default().token.is_none());
        assert!(McpServeConfig::default().audit_dir.is_none());
    }

    #[test]
    fn run_http_without_token_is_usage_error() {
        let error = run_http(&McpServeConfig::default()).expect_err("must reject");
        assert!(
            error.message.contains("--token"),
            "error: {}",
            error.message
        );
    }

    #[test]
    fn stdio_audit_dir_writes_verifiable_chain() {
        let dir = std::env::temp_dir().join(format!("forma-mcp-audit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let config = McpServeConfig {
            audit_dir: Some(dir.clone()),
            ..McpServeConfig::default()
        };
        let init = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n";
        let call = b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"forma/inspect_tree\"}}\n";
        let mut input: Vec<u8> = Vec::new();
        input.extend_from_slice(init);
        input.extend_from_slice(call);
        let mut out: Vec<u8> = Vec::new();
        run(&config, std::io::Cursor::new(input), &mut out).expect("serve");
        let report = forma_ax::verify_dir(&dir);
        assert_eq!(report.first_break, None, "report: {report:?}");
        assert!(report.records >= 1, "records: {}", report.records);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn http_body_roundtrips_initialize() {
        let config = McpServeConfig::default();
        let body = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n";
        let response = handle_http_body(&config, None, body);
        let text = String::from_utf8(response).expect("utf8");
        assert!(text.starts_with("HTTP/1.1 200"), "status: {text}");
        assert!(text.contains("\"id\":1"), "body: {text}");
    }

    #[test]
    fn serve_one_answers_post_over_real_socket() {
        let head = "POST / HTTP/1.1\r\nAuthorization: Bearer s3cret\r\nHost: 127.0.0.1\r\n";
        let body = "{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"initialize\",\"params\":{}}\n";
        let response = serve_request(head, body);
        assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
        assert!(response.contains("\"id\":7"), "response: {response}");
    }

    #[test]
    fn serve_one_rejects_get_with_405() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let client = std::thread::spawn(move || {
            let mut stream = std::net::TcpStream::connect(addr).expect("connect");
            use std::io::Write as _;
            stream
                .write_all(b"GET / HTTP/1.1\r\nContent-Length: 0\r\n\r\n")
                .expect("write");
            let mut response = String::new();
            use std::io::Read as _;
            let _ = stream.read_to_string(&mut response);
            response
        });
        let (mut stream, _) = listener.accept().expect("accept");
        serve_one(&mut stream, &token_config(), &token_guard(), &None);
        let response = client.join().expect("join");
        assert!(response.contains("405"), "response: {response}");
    }

    #[test]
    fn http_guard_rejects_missing_bearer_token() {
        let body = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n";
        let response = serve_request("POST / HTTP/1.1\r\nHost: 127.0.0.1\r\n", body);
        assert!(response.contains("401"), "response: {response}");
        assert!(
            response.contains("missing or invalid bearer token"),
            "response: {response}"
        );
    }

    #[test]
    fn http_guard_rejects_non_loopback_host() {
        let body = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n";
        let response = serve_request(
            "POST / HTTP/1.1\r\nAuthorization: Bearer s3cret\r\nHost: evil.example\r\n",
            body,
        );
        assert!(response.contains("403"), "response: {response}");
        assert!(
            response.contains("host must be loopback"),
            "response: {response}"
        );
    }

    #[test]
    fn http_guard_rejects_cross_port_origin() {
        let body = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n";
        let response = serve_request(
            "POST / HTTP/1.1\r\nAuthorization: Bearer s3cret\r\nHost: 127.0.0.1\r\nOrigin: http://127.0.0.1:9999\r\n",
            body,
        );
        assert!(response.contains("403"), "response: {response}");
        assert!(
            response.contains("origin not allowed"),
            "response: {response}"
        );
    }

    #[test]
    fn empty_stream_exits_cleanly() {
        let mut out: Vec<u8> = Vec::new();
        let code = run(
            &McpServeConfig::default(),
            std::io::Cursor::new(b""),
            &mut out,
        )
        .expect("serve");
        assert_eq!(code, 0);
    }
}
