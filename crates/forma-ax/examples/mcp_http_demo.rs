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
//! cargo run -p forma-ax --example mcp_http_demo &
//! curl -s -X POST localhost:8095/mcp -d '{"jsonrpc":"2.0","id":1,"method":"initialize"}'
//! ```

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

use forma_ax::{AgentActionDispatcher, AxContext, AxServer, GovernedSession};
use forma_engine::FrameEngine;
use forma_kernel::{FormaError, HitlLedger, InsertPos, PayloadValue, ReactiveGraph, Role};

struct NoActions;

impl AgentActionDispatcher for NoActions {
    fn describe(&self, _: &str) -> Option<forma_ax::AgentActionSpec> {
        None
    }

    fn invoke(&mut self, _: &str, _: &PayloadValue) -> Result<PayloadValue, FormaError> {
        Ok(PayloadValue::Null)
    }
}

/// 读取 HTTP 请求头与 `Content-Length` 指定的请求体。
fn read_request(stream: &mut TcpStream) -> std::io::Result<(String, String)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find_headers_end(&buf) {
            let head = String::from_utf8_lossy(&buf[..pos]).to_string();
            let length = content_length(&head);
            let body_start = pos + 4;
            while buf.len() < body_start + length {
                let n = stream.read(&mut chunk)?;
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            let body = String::from_utf8_lossy(&buf[body_start.min(buf.len())..]).to_string();
            return Ok((head, body));
        }
    }
    Ok((String::new(), String::new()))
}

fn find_headers_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn content_length(head: &str) -> usize {
    head.lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            if name.eq_ignore_ascii_case("content-length") {
                value.trim().parse().ok()
            } else {
                None
            }
        })
        .unwrap_or(0)
}

fn request_line(head: &str) -> &str {
    head.lines().next().unwrap_or("")
}

fn respond(stream: &mut TcpStream, status: &str, body: &str) -> std::io::Result<()> {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes())?;
    stream.flush()
}

fn main() -> std::io::Result<()> {
    let port: u16 = std::env::var("FORMA_HTTP_PORT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(8095);

    let mut engine = FrameEngine::new(forma_layout::Size {
        width: 320.0,
        height: 240.0,
    });
    let root = engine.tree.create_node();
    engine.styles.insert(
        root,
        forma_layout::Style {
            size: forma_layout::Size {
                width: forma_layout::Dimension::length(320.0),
                height: forma_layout::Dimension::length(240.0),
            },
            ..forma_layout::Style::default()
        },
    );
    let button = engine.tree.create_node();
    engine
        .tree
        .insert_child(root, button, InsertPos::Append)
        .expect("demo tree is well-formed");
    engine.styles.insert(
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
        .ax
        .register(button, Role::Button, "OK")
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
        let (head, body) = read_request(&mut stream)?;
        let line = request_line(&head);
        if line.starts_with("GET /health") {
            respond(&mut stream, "200 OK", r#"{"status":"ok"}"#)?;
            continue;
        }
        if !line.starts_with("POST /mcp") {
            respond(&mut stream, "404 Not Found", r#"{"error":"not found"}"#)?;
            continue;
        }
        match session.handle_request(&mut ctx, &body) {
            Some(response) => respond(&mut stream, "200 OK", &response)?,
            None => respond(&mut stream, "204 No Content", "")?,
        }
    }
    Ok(())
}
