//! WebSocket 宿主示例:每帧一条 MCP 报文,复用 `handle_request` 与治理语义。
//!
//! 运行:`cargo run -p forma-ax --example ws_host_demo`,默认监听 18097 端口
//! (`FORMA_WS_PORT` 可覆盖);随后跑 `ws_client_demo` 做端到端冒烟。

#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

use forma_ax::ws::{
    Opcode, accept_key, decode_frame, decode_message, encode_frame, encode_message,
};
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

/// 从缓冲里解析一个完整帧,返回帧与消费字节数(不足返回 None)。
fn take_frame(buf: &[u8]) -> Option<(forma_ax::ws::Frame, usize)> {
    let (frame, used) = decode_frame(buf)?;
    Some((frame, used))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port: u16 = std::env::var("FORMA_WS_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(18097);
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    eprintln!("ws-host: listening on ws://127.0.0.1:{port}");
    let (mut stream, _) = listener.accept()?;

    let request = read_handshake(&mut stream)?;
    let key = request
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("sec-websocket-key")
                .then(|| value.trim())
        })
        .ok_or("missing Sec-WebSocket-Key")?;
    let accept = accept_key(key);
    let response = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    stream.write_all(response.as_bytes())?;
    stream.flush()?;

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
    let mut pending = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            break;
        }
        pending.extend_from_slice(&buf[..n]);
        while let Some((frame, used)) = take_frame(&pending) {
            match frame.opcode {
                Opcode::Text | Opcode::Binary => {
                    // 数据帧走消息重组:RFC 6455 允许一条消息拆成多个分片。
                    match decode_message(&pending) {
                        Ok(Some((message, total))) => {
                            pending.drain(..total);
                            let text = String::from_utf8_lossy(&message.payload).into_owned();
                            eprintln!("ws-host: <- {text}");
                            match session.handle_request(&mut ctx, &text) {
                                Some(reply) => {
                                    eprintln!("ws-host: -> {reply}");
                                    // 大响应按 16 KiB 分片,验证服务端分片路径。
                                    stream.write_all(&encode_message(
                                        false,
                                        reply.as_bytes(),
                                        16 * 1024,
                                    ))?;
                                }
                                None => eprintln!("ws-host: (notification, no reply)"),
                            }
                        }
                        Ok(None) => break, // 分片未收齐,等更多字节
                        Err(reason) => return Err(reason.into()),
                    }
                }
                Opcode::Ping => {
                    pending.drain(..used);
                    stream.write_all(&encode_frame(Opcode::Pong, &frame.payload))?;
                }
                Opcode::Close => {
                    pending.drain(..used);
                    stream.write_all(&encode_frame(Opcode::Close, &[]))?;
                    eprintln!("ws-host: closed");
                    return Ok(());
                }
                Opcode::Pong => {
                    pending.drain(..used);
                }
                Opcode::Continuation => return Err("分片续帧必须由消息重组消费".into()),
            }
        }
    }
    Ok(())
}
