//! WebSocket 冒烟客户端:握手 + initialize + tools/list + 破坏性调用(应被治理门拒绝)。
//!
//! 先启动 `ws_host_demo`,再运行本示例。

#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::io::{Read, Write};
use std::net::TcpStream;

use forma_ax::ws::{Opcode, decode_server_frame, encode_masked_frame};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port: u16 = std::env::var("FORMA_WS_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(18097);
    let mut stream = TcpStream::connect(("127.0.0.1", port))?;
    let handshake = format!(
        "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    stream.write_all(handshake.as_bytes())?;

    let mut header = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        stream.read_exact(&mut byte)?;
        header.push(byte[0]);
        if header.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let response = String::from_utf8_lossy(&header);
    eprintln!("ws-client: {}", response.lines().next().unwrap_or(""));
    assert!(response.starts_with("HTTP/1.1 101"), "handshake failed");

    let mut buf = [0u8; 65536];
    let mut pending = Vec::new();
    let mut ask = |stream: &mut TcpStream, pending: &mut Vec<u8>, payload: &str| -> String {
        let frame = encode_masked_frame(Opcode::Text, payload.as_bytes(), [1, 2, 3, 4]);
        stream.write_all(&frame).unwrap();
        loop {
            if let Some((frame, used)) = decode_server_frame(pending) {
                pending.drain(..used);
                return String::from_utf8_lossy(&frame.payload).into_owned();
            }
            let n = stream.read(&mut buf).unwrap();
            pending.extend_from_slice(&buf[..n]);
        }
    };

    let init = ask(
        &mut stream,
        &mut pending,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"ws-smoke","version":"1"}}}"#,
    );
    eprintln!("initialized: {init}");
    let list = ask(
        &mut stream,
        &mut pending,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
    );
    eprintln!("tools/list: {}", &list[..list.len().min(120)]);
    let call = ask(
        &mut stream,
        &mut pending,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"forma/invoke_agent_action","arguments":{"action":"erase","args":{"q":"all"}}}}"#,
    );
    eprintln!("destructive call: {call}");
    assert!(call.contains("-32000"), "destructive call must be rejected");
    assert!(call.contains("HitlApprovalRequired"));
    stream.write_all(&encode_masked_frame(Opcode::Close, &[], [5, 6, 7, 8]))?;
    Ok(())
}
