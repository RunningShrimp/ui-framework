//! WS 背压探测客户端:握手后灌入一条大于 `MAX_BUFFERED_BYTES` 的帧,不读取响应体,
//! 断言宿主返回 `Close(1009)` 且随后关闭 TCP。
//!
//! 用法:`cargo run -p forma-ax --example ws_backpressure_client`(端口取 `FORMA_WS_PORT`,默认 18097)。
//! 退出码 0 = 收到 1009 并看到 EOF;1 = 任一断言失败。
//!
//! 规范锚点:AI-native §2.2(MCP 传输)、`ws::MAX_BUFFERED_BYTES`(4 MiB 背压上限)。

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use forma_ax::ws::{Opcode, accept_key, decode_server_frame, encode_masked_frame};

fn port() -> u16 {
    std::env::var("FORMA_WS_PORT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(18097)
}

fn main() {
    if let Err(message) = run() {
        eprintln!("FAIL: {message}");
        std::process::exit(1);
    }
    println!("PASS: host closed with 1009 after oversized frame");
}

fn run() -> Result<(), String> {
    let address = format!("127.0.0.1:{}", port());
    let mut stream = TcpStream::connect(&address).map_err(|err| format!("连接失败: {err}"))?;
    let key = "dGhlIHNhbXBsZSBub25jZQ==";
    let handshake = format!(
        "GET / HTTP/1.1\r\nHost: {address}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    stream
        .write_all(handshake.as_bytes())
        .map_err(|err| format!("写握手失败: {err}"))?;

    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 8 * 1024 {
            return Err("握手响应头超限".to_owned());
        }
        let n = stream
            .read(&mut byte)
            .map_err(|err| format!("读握手失败: {err}"))?;
        if n == 0 {
            return Err("握手阶段连接被关闭".to_owned());
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head);
    if !head.starts_with("HTTP/1.1 101") {
        return Err(format!("握手未返回 101: {head}"));
    }
    let expected = accept_key(key);
    if !head.contains(&expected) {
        return Err("握手 Sec-WebSocket-Accept 不匹配".to_owned());
    }

    // 一帧就超过 4 MiB 背压上限;客户端故意不读,模拟慢读连接。
    let payload = vec![b'a'; 5 * 1024 * 1024];
    let frame = encode_masked_frame(Opcode::Text, &payload, [1, 2, 3, 4]);
    stream
        .write_all(&frame)
        .map_err(|err| format!("写超限帧失败: {err}"))?;

    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|err| format!("设置超时失败: {err}"))?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = stream
            .read(&mut chunk)
            .map_err(|err| format!("等待 Close 超时/读失败: {err}"))?;
        if n == 0 {
            return Err("未收到 Close(1009) 连接就关闭了".to_owned());
        }
        buf.extend_from_slice(&chunk[..n]);
        while let Some((frame, consumed)) = decode_server_frame(&buf) {
            buf.drain(..consumed);
            if frame.opcode == Opcode::Close {
                if frame.payload.len() < 2 {
                    return Err("Close 帧缺少状态码".to_owned());
                }
                let code = u16::from_be_bytes([frame.payload[0], frame.payload[1]]);
                if code != 1009 {
                    return Err(format!("Close 状态码 {code},期望 1009"));
                }
                let reason = String::from_utf8_lossy(&frame.payload[2..]).into_owned();
                println!("收到 Close(1009): {reason}");
                return expect_eof(&mut stream);
            }
        }
    }
}

fn expect_eof(stream: &mut TcpStream) -> Result<(), String> {
    let mut byte = [0u8; 1];
    match stream.read(&mut byte) {
        Ok(0) => Ok(()),
        Ok(n) => Err(format!("Close 后仍有 {n} 字节")),
        // 宿主在发送 Close 后立即关闭连接;若客户端仍有未读数据,内核可能回 RST 而非 FIN,
        // 两者都表示"连接已断开",对背压断言等价。
        Err(err)
            if matches!(
                err.kind(),
                std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
            ) =>
        {
            Ok(())
        }
        Err(err) => Err(format!("Close 后读失败: {err}")),
    }
}
