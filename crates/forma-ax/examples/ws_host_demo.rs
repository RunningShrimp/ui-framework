//! WebSocket 宿主示例:每帧一条 MCP 报文,复用 `handle_request` 与治理语义。
//!
//! 运行:`cargo run -p forma-ax --example ws_host_demo`,默认监听 18097 端口
//! (`FORMA_WS_PORT` 可覆盖);随后跑 `ws_client_demo` 做端到端冒烟。

#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

use forma_ax::ws::{Connection, Event, Opcode, accept_key, encode_frame, encode_message};
use forma_ax::{AgentActionDispatcher, AxContext, AxServer, GovernedSession};
use forma_engine::FrameEngine;
use forma_kernel::{FormaError, HitlLedger, InsertPos, PayloadValue, ReactiveGraph, Role};

/// 演示用:不对外声明任何业务动作。
struct NoActions;

impl AgentActionDispatcher for NoActions {
    fn describe(&self, _: &str) -> Option<forma_ax::AgentActionSpec> {
        None
    }

    fn invoke(&mut self, _: &str, _: &PayloadValue) -> Result<PayloadValue, FormaError> {
        Ok(PayloadValue::Null)
    }
}

/// 读满一次握手请求头(直到 `\r\n\r\n`)。
fn read_handshake(stream: &mut TcpStream) -> std::io::Result<String> {
    let mut buf = [0u8; 4096];
    let mut seen = Vec::new();
    loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            return Ok(String::new());
        }
        seen.extend_from_slice(&buf[..n]);
        if seen.windows(4).any(|w| w == b"\r\n\r\n") {
            return Ok(String::from_utf8_lossy(&seen).into_owned());
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port: u16 = std::env::var("FORMA_WS_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(18097);
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    eprintln!("ws-host: listening on ws://127.0.0.1:{port} (每连接一线程)");
    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let peer = stream
                    .peer_addr()
                    .map(|addr| addr.to_string())
                    .unwrap_or_else(|_| "?".to_owned());
                eprintln!("ws-host: accepted {peer}");
                std::thread::spawn(move || {
                    if let Err(reason) = serve_connection(stream) {
                        eprintln!("ws-host: connection ended: {reason}");
                    }
                });
            }
            Err(err) => eprintln!("ws-host: accept error: {err}"),
        }
    }
    Ok(())
}

/// 单连接:握手 + 逐帧处理;每个连接持有独立 `GovernedSession`(不跨连接共享状态)。
fn serve_connection(mut stream: TcpStream) -> Result<(), String> {
    let request = read_handshake(&mut stream).map_err(|err| err.to_string())?;
    let key = request
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("sec-websocket-key")
                .then(|| value.trim())
        })
        .ok_or_else(|| "missing Sec-WebSocket-Key".to_owned())?;
    let accept = accept_key(key);
    let response = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    stream
        .write_all(response.as_bytes())
        .map_err(|err| err.to_string())?;
    stream.flush().map_err(|err| err.to_string())?;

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
    let mut conn = Connection::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = stream.read(&mut buf).map_err(|err| err.to_string())?;
        if n == 0 {
            break;
        }
        if let Err(reason) = conn.push(&buf[..n]) {
            eprintln!("{reason};关闭连接");
            let mut payload = 1009u16.to_be_bytes().to_vec();
            payload.extend_from_slice(&reason.as_bytes()[..reason.len().min(30)]);
            let _ = stream.write_all(&encode_frame(Opcode::Close, &payload));
            return Ok(());
        }
        loop {
            match conn.poll() {
                Ok(Some(Event::Text(text))) => {
                    eprintln!("ws-host: <- {text}");
                    match session.handle_request(&mut ctx, &text) {
                        Some(reply) => {
                            eprintln!("ws-host: -> {reply}");
                            stream
                                .write_all(&encode_message(false, reply.as_bytes(), 16 * 1024))
                                .map_err(|err| err.to_string())?;
                        }
                        None => eprintln!("ws-host: (notification, no reply)"),
                    }
                }
                Ok(Some(Event::Binary(payload))) => {
                    let text = String::from_utf8_lossy(&payload).into_owned();
                    eprintln!("ws-host: <- {text}");
                    if let Some(reply) = session.handle_request(&mut ctx, &text) {
                        eprintln!("ws-host: -> {reply}");
                        stream
                            .write_all(&encode_message(false, reply.as_bytes(), 16 * 1024))
                            .map_err(|err| err.to_string())?;
                    }
                }
                Ok(Some(Event::Ping(payload))) => {
                    stream
                        .write_all(&encode_frame(Opcode::Pong, &payload))
                        .map_err(|err| err.to_string())?;
                }
                Ok(Some(Event::Pong(_))) => {}
                Ok(Some(Event::Close)) => {
                    stream
                        .write_all(&encode_frame(Opcode::Close, &[]))
                        .map_err(|err| err.to_string())?;
                    eprintln!("ws-host: closed");
                    return Ok(());
                }
                Ok(None) => break,
                Err(reason) => return Err(reason.to_owned()),
            }
        }
    }
    Ok(())
}
