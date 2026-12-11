//! `forma mcp serve`:规范命名的 MCP 服务入口(H-M7 M1)。
//!
//! 规范锚点:ai-native §2.4(`--transport stdio|http --profile readonly|sandbox`);
//! 详设 `docs/design/PHASE-7-CLI-MCP-SERVE-M1.md` 与 `PHASE-7-CLI-MCP-HTTP-M1.md`;
//! profile 过滤已落(H-M7),http 通道为 H-M8 M1(单请求单连接)。

use std::io::{BufRead, Write};
use std::net::{TcpListener, TcpStream};

use crate::dev::run_dev_with;
use crate::{CliError, EXIT_OK};

/// MCP 服务 profile(§2.4)。M1 仅解析校验,过滤语义留 M2。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpProfile {
    /// 只读档:仅观察类工具(过滤待 M2)。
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
    /// 本机 HTTP 回环(H-M8 M1,单请求单连接)。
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

/// `forma mcp serve` 配置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpServeConfig {
    /// 会话 profile;`None` 等价 sandbox 缺省语义(不过滤)。
    pub profile: Option<McpProfile>,
    /// 传输通道;缺省 stdio。
    pub transport: McpTransportKind,
    /// http 监听端口;缺省 9345。
    pub port: u16,
}

impl Default for McpServeConfig {
    fn default() -> Self {
        Self {
            profile: None,
            transport: McpTransportKind::Stdio,
            port: HTTP_DEFAULT_PORT,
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

/// 把一个 HTTP 请求体交给会话并产出完整 HTTP 响应字节(详设 §2)。
fn handle_http_body(config: &McpServeConfig, body: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let result = run(config, std::io::Cursor::new(body.to_vec()), &mut out);
    // 会话级错误(如非法 JSON 行)已由 run 的 JSON-RPC error 响应承载;
    // 走到这里仍失败属进程级异常,按 500 报。
    let status = if result.is_ok() {
        "200 OK"
    } else {
        "500 Internal Server Error"
    };
    forma_ax::http::response(status, &out)
}

/// 处理单个 HTTP 连接:解析请求 → 校验方法与体积 → 响应(详设 §2)。
fn serve_one(stream: &mut TcpStream, config: &McpServeConfig) {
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
    let _ = stream.write_all(&handle_http_body(config, &request.body));
    // 单请求单连接:响应即关闭,客户端 read_to_end 才能等到 EOF。
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

/// 启动 HTTP MCP 会话(单请求单连接;详设 `PHASE-7-CLI-MCP-HTTP-M1.md`)。
pub fn run_http(config: &McpServeConfig) -> Result<i32, CliError> {
    let listener = TcpListener::bind(("127.0.0.1", config.port))
        .map_err(|error| CliError::usage(&format!("bind 127.0.0.1:{}: {error}", config.port)))?;
    for incoming in listener.incoming() {
        let Ok(mut stream) = incoming else { continue };
        serve_one(&mut stream, config);
    }
    Ok(EXIT_OK)
}

/// 启动 stdio MCP 会话;`--profile readonly` 走治理会话(工具目录过滤 + 越级拦截)。
pub fn run<R: BufRead, W: Write>(
    config: &McpServeConfig,
    reader: R,
    writer: W,
) -> Result<i32, CliError> {
    let profile = config.profile.map(|p| match p {
        McpProfile::ReadOnly => forma_ax::SessionProfile::ReadOnly,
        McpProfile::Sandbox => forma_ax::SessionProfile::Sandbox,
    });
    let code = run_dev_with(reader, writer, profile, false)?;
    Ok(code.max(EXIT_OK))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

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
    }

    #[test]
    fn http_body_roundtrips_initialize() {
        let config = McpServeConfig::default();
        let body = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n";
        let response = handle_http_body(&config, body);
        let text = String::from_utf8(response).expect("utf8");
        assert!(text.starts_with("HTTP/1.1 200"), "status: {text}");
        assert!(text.contains("\"id\":1"), "body: {text}");
    }

    #[test]
    fn serve_one_answers_post_over_real_socket() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let client = std::thread::spawn(move || {
            let mut stream = std::net::TcpStream::connect(addr).expect("connect");
            use std::io::Write as _;
            let body = "{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"initialize\",\"params\":{}}\n";
            let request = format!(
                "POST / HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(request.as_bytes()).expect("write");
            let mut response = String::new();
            use std::io::Read as _;
            let _ = stream.read_to_string(&mut response);
            response
        });
        let (mut stream, _) = listener.accept().expect("accept");
        serve_one(&mut stream, &McpServeConfig::default());
        let response = client.join().expect("join");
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
        serve_one(&mut stream, &McpServeConfig::default());
        let response = client.join().expect("join");
        assert!(response.contains("405"), "response: {response}");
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
