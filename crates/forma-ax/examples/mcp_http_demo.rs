//! MCP over HTTP 最小宿主示例(AX-M8 传输无关的落地演示)。
//!
//! 行为:`POST /mcp` 的请求体是一条 JSON-RPC 2.0 报文;宿主调用
//! [`GovernedSession::handle_request`] 处理并回 `application/json`;
//! 通知(无响应)回 `204 No Content`;`GET /health` 回 `ok`。
//!
//! 这不是生产 HTTP 服务器:只管 `Content-Length` + `Connection: close`,
//! 不做 chunked/TLS/keep-alive——传输与协议语义解耦才是本示例要证明的点。
//!
//! 跑法:
//! ```text
//! FORMA_HTTP_TOKEN=dev-secret cargo run -p forma-ax --example mcp_http_demo &
//! curl -s -X POST http://127.0.0.1:8095/mcp \
//!   -H "Authorization: Bearer dev-secret" \
//!   -d '{"jsonrpc":"2.0","id":1,"method":"initialize"}'
//! ```

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

use forma_ax::http::{HttpRequest, parse_request, response, validate_http_request};
use forma_ax::{AgentActionDispatcher, AxContext, AxServer, GovernedSession};
use forma_kernel::{FormaError, InsertPos, ReactiveGraph, Role};
use forma_runtime::{FrameEngine, HitlLedger, PayloadValue};

struct NoActions;

impl AgentActionDispatcher for NoActions {
    fn describe(&self, _: &str) -> Option<forma_ax::AgentActionSpec> {
        None
    }

    fn invoke(&mut self, _: &str, _: &PayloadValue) -> Result<PayloadValue, FormaError> {
        Ok(PayloadValue::Null)
    }
}

/// 读取一条完整请求(不足则继续读;解析错误以字符串返回,由宿主动回 400)。
fn read_request(stream: &mut TcpStream) -> Result<Option<HttpRequest>, String> {
    let mut pending = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        match parse_request(&pending) {
            Ok(Some((request, used))) => {
                pending.drain(..used);
                return Ok(Some(request));
            }
            Ok(None) => {}
            Err(reason) => return Err(reason.to_owned()),
        }
        let n = stream.read(&mut chunk).map_err(|err| err.to_string())?;
        if n == 0 {
            return Ok(None);
        }
        pending.extend_from_slice(&chunk[..n]);
    }
}

fn main() -> std::io::Result<()> {
    let port: u16 = std::env::var("FORMA_HTTP_PORT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(8095);
    let bearer_token = std::env::var("FORMA_HTTP_TOKEN")
        .ok()
        .filter(|token| !token.trim().is_empty())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "FORMA_HTTP_TOKEN must be set to a non-empty bearer token",
            )
        })?;
    let expected_host = format!("127.0.0.1:{port}");

    let mut engine = FrameEngine::new(forma_layout::Size {
        width: 320.0,
        height: 240.0,
    });
    let root = engine.create_node();
    let _ = engine.set_style(
        root,
        forma_layout::Style {
            size: forma_layout::Size {
                width: forma_layout::Dimension::length(320.0),
                height: forma_layout::Dimension::length(240.0),
            },
            ..forma_layout::Style::default()
        },
    );
    let button = engine.create_node();
    engine
        .insert_child(root, button, InsertPos::Append)
        .expect("demo tree is well-formed");
    let _ = engine.set_style(
        button,
        forma_layout::Style {
            size: forma_layout::Size {
                width: forma_layout::Dimension::length(120.0),
                height: forma_layout::Dimension::length(40.0),
            },
            ..forma_layout::Style::default()
        },
    );
    engine
        .register_ax(button, Role::Button, "OK")
        .expect("button is a valid interactive node");

    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    let mut hitl = HitlLedger::new();
    let mut actions = NoActions;
    let mut session = GovernedSession::new(AxServer::new(), 0);
    let mut ctx = AxContext {
        graph: &graph,
        engine: &mut engine,
        root,
        hitl: &mut hitl,
        actions: &mut actions,
    };

    let listener = TcpListener::bind(("127.0.0.1", port))?;
    eprintln!("forma-ax mcp http demo: listening on http://127.0.0.1:{port}/mcp");
    for incoming in listener.incoming() {
        let mut stream = match incoming {
            Ok(stream) => stream,
            Err(_) => continue,
        };
        let request = match read_request(&mut stream) {
            Ok(Some(request)) => request,
            Ok(None) => break,
            Err(reason) => {
                let body = format!(r#"{{"error":"{reason}"}}"#);
                stream.write_all(&response("400 Bad Request", body.as_bytes()))?;
                break;
            }
        };
        if request.method == "GET" && request.path.starts_with("/health") {
            stream.write_all(&response("200 OK", br#"{"status":"ok"}"#))?;
            continue;
        }
        if request.method != "POST" || !request.path.starts_with("/mcp") {
            stream.write_all(&response("404 Not Found", br#"{"error":"not found"}"#))?;
            continue;
        }
        if let Err((code, message)) = validate_http_request(&request, &bearer_token, &expected_host)
        {
            let status = match code {
                401 => "401 Unauthorized",
                403 => "403 Forbidden",
                _ => "400 Bad Request",
            };
            let body = format!(r#"{{"error":"{message}"}}"#);
            stream.write_all(&response(status, body.as_bytes()))?;
            continue;
        }
        let body = String::from_utf8_lossy(&request.body).into_owned();
        match session.handle_request(&mut ctx, &body) {
            Some(reply) => stream.write_all(&response("200 OK", reply.as_bytes()))?,
            None => stream.write_all(&response("204 No Content", b""))?,
        }
    }
    Ok(())
}
