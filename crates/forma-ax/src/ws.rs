//! WebSocket(RFC 6455)最小帧层:握手 accept-key、文本/控制帧编解码。
//!
//! 覆盖 MCP 宿主需要的部分:文本/二进制帧承载 JSON-RPC 报文,分片按 RFC 6455 §5.4
//! 重组(受 [`MAX_MESSAGE_BYTES`] 约束),ping/pong/close 控制帧由宿主先于消息解码处理;
//! 不做压缩扩展。宿主把「一条报文」交给 [`crate::GovernedSession::handle_request`],
//! 与 stdio/HTTP 完全同构。
//!
//! 规范锚点:AI-native §2.2(MCP 传输可替换)、ADR-006(协议层与传输解耦)。

/// WebSocket 帧操作码(RFC 6455 §5.2)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opcode {
    /// 续帧(本实现不发出,解码时返回错误并关闭)。
    Continuation,
    /// 文本帧(UTF-8 JSON 报文)。
    Text,
    /// 二进制帧(本实现视为协议错误)。
    Binary,
    /// 关闭。
    Close,
    /// 心跳。
    Ping,
    /// 心跳应答。
    Pong,
}

impl Opcode {
    /// opcode 数值 → 枚举;0x3..=0x7 与 0xB..=0xF 保留。
    #[must_use]
    pub fn from_u8(value: u8) -> Option<Self> {
        match value {
            0x0 => Some(Self::Continuation),
            0x1 => Some(Self::Text),
            0x2 => Some(Self::Binary),
            0x8 => Some(Self::Close),
            0x9 => Some(Self::Ping),
            0xA => Some(Self::Pong),
            _ => None,
        }
    }

    /// 枚举 → opcode 数值。
    #[must_use]
    pub fn as_u8(self) -> u8 {
        match self {
            Self::Continuation => 0x0,
            Self::Text => 0x1,
            Self::Binary => 0x2,
            Self::Close => 0x8,
            Self::Ping => 0x9,
            Self::Pong => 0xA,
        }
    }
}

/// 解析出的一帧。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// 操作码。
    pub opcode: Opcode,
    /// 已完成去掩码的负载。
    pub payload: Vec<u8>,
    /// 是否为消息末帧(RFC 6455 §5.2 FIN 位)。
    pub fin: bool,
}

/// RFC 6455 握手用的固定 GUID。
pub const HANDSHAKE_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// 由客户端 `Sec-WebSocket-Key` 计算 `Sec-WebSocket-Accept`。
#[must_use]
pub fn accept_key(client_key: &str) -> String {
    let mut input = client_key.trim().to_owned();
    input.push_str(HANDSHAKE_GUID);
    base64_encode(&sha1(input.as_bytes()))
}

/// 把一条完整消息编码为**服务端→客户端**帧(不掩码,fin=1)。
#[must_use]
pub fn encode_frame(opcode: Opcode, payload: &[u8]) -> Vec<u8> {
    encode_frame_with_fin(opcode, payload, true)
}

/// 编码单帧,`fin` 控制 FIN 位(分片的首/中间帧为 `false`)。
#[must_use]
pub fn encode_frame_with_fin(opcode: Opcode, payload: &[u8], fin: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 10);
    let fin_bit = if fin { 0x80 } else { 0 };
    out.push(fin_bit | opcode.as_u8());
    if payload.len() < 126 {
        out.push(payload.len() as u8);
    } else if payload.len() <= u16::MAX as usize {
        out.push(126);
        out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        out.push(127);
        out.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    out.extend_from_slice(payload);
    out
}

/// 从缓冲区解析**客户端→服务端**的一帧(必须掩码;fin 必须为 1)。
///
/// 返回 `Some((frame, consumed))`;数据不完整返回 `None`。
#[must_use]
pub fn decode_frame(buf: &[u8]) -> Option<(Frame, usize)> {
    if buf.len() < 2 {
        return None;
    }
    let fin = buf[0] & 0x80 != 0;
    let opcode = Opcode::from_u8(buf[0] & 0x0F)?;
    let masked = buf[1] & 0x80 != 0;
    if !masked {
        return None;
    }
    let mut offset = 2;
    let len = match buf[1] & 0x7F {
        126 => {
            if buf.len() < 4 {
                return None;
            }
            let len = u16::from_be_bytes([buf[2], buf[3]]) as usize;
            offset = 4;
            len
        }
        127 => {
            if buf.len() < 10 {
                return None;
            }
            let len = u64::from_be_bytes([
                buf[2], buf[3], buf[4], buf[5], buf[6], buf[7], buf[8], buf[9],
            ]) as usize;
            offset = 10;
            len
        }
        len => usize::from(len),
    };
    if buf.len() < offset + 4 {
        return None;
    }
    let mask = [
        buf[offset],
        buf[offset + 1],
        buf[offset + 2],
        buf[offset + 3],
    ];
    offset += 4;
    if buf.len() < offset + len {
        return None;
    }
    let payload = buf[offset..offset + len]
        .iter()
        .enumerate()
        .map(|(i, byte)| byte ^ mask[i % 4])
        .collect();
    Some((
        Frame {
            opcode,
            payload,
            fin,
        },
        offset + len,
    ))
}

/// 客户端编码:带掩码的完整帧(测试与示例客户端用)。
#[must_use]
pub fn encode_masked_frame(opcode: Opcode, payload: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 14);
    out.push(0x80 | opcode.as_u8());
    if payload.len() < 126 {
        out.push(0x80 | payload.len() as u8);
    } else if payload.len() <= u16::MAX as usize {
        out.push(0x80 | 126);
        out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        out.push(0x80 | 127);
        out.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    out.extend_from_slice(&mask);
    out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    out
}

/// 客户端解析**服务端→客户端**帧(不掩码;fin 必须为 1)。
#[must_use]
pub fn decode_server_frame(buf: &[u8]) -> Option<(Frame, usize)> {
    if buf.len() < 2 {
        return None;
    }
    let fin = buf[0] & 0x80 != 0;
    let opcode = Opcode::from_u8(buf[0] & 0x0F)?;
    if buf[1] & 0x80 != 0 {
        return None;
    }
    let mut offset = 2;
    let len = match buf[1] & 0x7F {
        126 => {
            if buf.len() < 4 {
                return None;
            }
            offset = 4;
            u16::from_be_bytes([buf[2], buf[3]]) as usize
        }
        127 => {
            if buf.len() < 10 {
                return None;
            }
            offset = 10;
            u64::from_be_bytes([
                buf[2], buf[3], buf[4], buf[5], buf[6], buf[7], buf[8], buf[9],
            ]) as usize
        }
        len => usize::from(len),
    };
    if buf.len() < offset + len {
        return None;
    }
    Some((
        Frame {
            opcode,
            payload: buf[offset..offset + len].to_vec(),
            fin,
        },
        offset + len,
    ))
}

/// 单条消息重组上限(1 MiB):超过即协议错误,避免无界内存。
pub const MAX_MESSAGE_BYTES: usize = 1 << 20;

/// 重组完成的一条 WebSocket 消息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// 是否二进制消息(Text 帧为 `false`)。
    pub binary: bool,
    /// 完整负载。
    pub payload: Vec<u8>,
}

/// 从缓冲区重组一条**客户端→服务端**消息(允许 Text/Binary + 多个 Continuation 分片)。
///
/// 返回 `Ok(Some((message, consumed)))` 表示一条完整消息;数据不足返回 `Ok(None)`
/// (调用方保留缓冲并继续 `poll`);协议错误(新数据帧打断分片、无起始的续帧、
/// 消息内出现控制帧、超过 [`MAX_MESSAGE_BYTES`])返回 `Err(原因)`。
pub fn decode_message(buf: &[u8]) -> Result<Option<(Message, usize)>, &'static str> {
    let mut offset = 0;
    let mut binary: Option<bool> = None;
    let mut payload = Vec::new();
    loop {
        let Some((frame, used)) = decode_frame(&buf[offset..]) else {
            return Ok(None);
        };
        offset += used;
        match frame.opcode {
            Opcode::Text | Opcode::Binary => {
                if binary.is_some() {
                    return Err("数据帧打断了未完成的分片消息");
                }
                let is_binary = frame.opcode == Opcode::Binary;
                if frame.fin {
                    return Ok(Some((
                        Message {
                            binary: is_binary,
                            payload: frame.payload,
                        },
                        offset,
                    )));
                }
                binary = Some(is_binary);
                payload = frame.payload;
            }
            Opcode::Continuation => {
                let Some(is_binary) = binary else {
                    return Err("续帧前没有起始数据帧");
                };
                if payload.len().saturating_add(frame.payload.len()) > MAX_MESSAGE_BYTES {
                    return Err("消息超过 MAX_MESSAGE_BYTES");
                }
                payload.extend_from_slice(&frame.payload);
                if frame.fin {
                    return Ok(Some((
                        Message {
                            binary: is_binary,
                            payload,
                        },
                        offset,
                    )));
                }
            }
            Opcode::Ping | Opcode::Pong | Opcode::Close => {
                return Err("控制帧必须由宿主在消息解码前处理");
            }
        }
    }
}

/// 连接级事件(按到达顺序;控制帧可穿插在分片之间,RFC 6455 §5.4)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// 完整文本消息(UTF-8 校验由调用方决定是否解析 JSON)。
    Text(String),
    /// 完整二进制消息。
    Binary(Vec<u8>),
    /// ping(负载由宿主原样回 pong)。
    Ping(Vec<u8>),
    /// pong(通常忽略)。
    Pong(Vec<u8>),
    /// close(宿主应回 close 并结束连接)。
    Close,
}

/// 有状态连接解码器:维护未完成分片,允许控制帧穿插在分片之间。
///
/// 与 [`decode_message`] 的区别:后者要求一次调用拿到完整消息且不允许消息内出现控制帧;
/// 本类型按「到达多少解析多少」工作,适合真实 TCP 流。消息内超过
/// [`MAX_MESSAGE_BYTES`] 或分片结构非法时返回 `Err`,宿主应关闭连接。
#[derive(Default)]
pub struct Connection {
    buf: Vec<u8>,
    frag: Option<(bool, Vec<u8>)>,
    closed: bool,
}

/// 未消费字节上限:宿主若不及时 `poll`,继续喂数据会让内存无界增长。
pub const MAX_BUFFERED_BYTES: usize = 4 * 1024 * 1024;

impl Connection {
    /// 空连接(尚无收到字节)。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 追加到达字节;可重复调用(半包/粘包由内部缓冲处理)。
    ///
    /// 背压:未消费缓冲超过 [`MAX_BUFFERED_BYTES`] 时拒绝并返回错误,
    /// 由宿主决定关闭连接(本层不静默丢字节)。
    pub fn push(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        if self.buf.len().saturating_add(bytes.len()) > MAX_BUFFERED_BYTES {
            return Err("未消费缓冲超过 MAX_BUFFERED_BYTES");
        }
        self.buf.extend_from_slice(bytes);
        Ok(())
    }

    /// 取下一个完整事件;数据不足返回 `Ok(None)`,保持缓冲与分片状态。
    pub fn poll(&mut self) -> Result<Option<Event>, &'static str> {
        loop {
            let Some((frame, used)) = decode_frame(&self.buf) else {
                return Ok(None);
            };
            self.buf.drain(..used);
            match frame.opcode {
                Opcode::Text | Opcode::Binary => {
                    if self.frag.is_some() {
                        return Err("数据帧打断了未完成的分片消息");
                    }
                    let is_binary = frame.opcode == Opcode::Binary;
                    if frame.fin {
                        return Ok(Some(self.finish(is_binary, frame.payload)));
                    }
                    self.frag = Some((is_binary, frame.payload));
                }
                Opcode::Continuation => {
                    let Some((is_binary, mut payload)) = self.frag.take() else {
                        return Err("续帧前没有起始数据帧");
                    };
                    if payload.len().saturating_add(frame.payload.len()) > MAX_MESSAGE_BYTES {
                        return Err("消息超过 MAX_MESSAGE_BYTES");
                    }
                    payload.extend_from_slice(&frame.payload);
                    if frame.fin {
                        return Ok(Some(self.finish(is_binary, payload)));
                    }
                    self.frag = Some((is_binary, payload));
                }
                Opcode::Ping => return Ok(Some(Event::Ping(frame.payload))),
                Opcode::Pong => return Ok(Some(Event::Pong(frame.payload))),
                Opcode::Close => {
                    self.closed = true;
                    return Ok(Some(Event::Close));
                }
            }
        }
    }

    /// 连接是否已收到 close 帧。
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    fn finish(&self, binary: bool, payload: Vec<u8>) -> Event {
        if binary {
            return Event::Binary(payload);
        }
        match String::from_utf8(payload) {
            Ok(text) => Event::Text(text),
            // 非法 UTF-8 在帧层不 panic:文本消息交给调用方时按替换字符处理前先标记。
            Err(err) => Event::Binary(err.into_bytes()),
        }
    }
}

/// 把一条**服务端→客户端**消息按 `max_fragment` 字节分片编码(RFC 6455 §5.4)。
///
/// 空消息编码为单个 FIN=1 空帧;`max_fragment` 为 0 时按 1 处理。
#[must_use]
pub fn encode_message(binary: bool, payload: &[u8], max_fragment: usize) -> Vec<u8> {
    let opcode = if binary { Opcode::Binary } else { Opcode::Text };
    let max_fragment = max_fragment.max(1);
    if payload.is_empty() {
        return encode_frame_with_fin(opcode, &[], true);
    }
    let mut out = Vec::new();
    let mut offset = 0;
    while offset < payload.len() {
        let end = (offset + max_fragment).min(payload.len());
        let first = offset == 0;
        let fin = end == payload.len();
        let op = if first { opcode } else { Opcode::Continuation };
        out.extend(encode_frame_with_fin(op, &payload[offset..end], fin));
        offset = end;
    }
    out
}

/// 从缓冲区重组一条**服务端→客户端**消息(客户端测试/示例用,与 [`decode_message`] 对称)。
pub fn decode_server_message(buf: &[u8]) -> Result<Option<(Message, usize)>, &'static str> {
    let mut offset = 0;
    let mut binary: Option<bool> = None;
    let mut payload = Vec::new();
    loop {
        let Some((frame, used)) = decode_server_frame(&buf[offset..]) else {
            return Ok(None);
        };
        offset += used;
        match frame.opcode {
            Opcode::Text | Opcode::Binary => {
                if binary.is_some() {
                    return Err("数据帧打断了未完成的分片消息");
                }
                let is_binary = frame.opcode == Opcode::Binary;
                if frame.fin {
                    return Ok(Some((
                        Message {
                            binary: is_binary,
                            payload: frame.payload,
                        },
                        offset,
                    )));
                }
                binary = Some(is_binary);
                payload = frame.payload;
            }
            Opcode::Continuation => {
                let Some(is_binary) = binary else {
                    return Err("续帧前没有起始数据帧");
                };
                if payload.len().saturating_add(frame.payload.len()) > MAX_MESSAGE_BYTES {
                    return Err("消息超过 MAX_MESSAGE_BYTES");
                }
                payload.extend_from_slice(&frame.payload);
                if frame.fin {
                    return Ok(Some((
                        Message {
                            binary: is_binary,
                            payload,
                        },
                        offset,
                    )));
                }
            }
            Opcode::Ping | Opcode::Pong | Opcode::Close => {
                return Err("控制帧必须由宿主在消息解码前处理");
            }
        }
    }
}

/// 最小 SHA-1(FIPS 180-4),仅用于握手;不是密码学用途。
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    let (chunks, _) = msg.as_chunks::<64>();
    for chunk in chunks {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, value) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&value.to_be_bytes());
    }
    out
}

/// 标准字母表 Base64(带 `=` 填充)。
fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((triple >> 18) & 0x3F) as usize] as char);
        out.push(ALPHABET[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn rfc6455_handshake_vector_matches() {
        // RFC 6455 §1.3 的示例 key → accept。
        assert_eq!(
            accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn masked_text_frame_roundtrip() {
        let payload = br#"{"jsonrpc":"2.0","id":1}"#;
        let mut frame = vec![0x81, 0x80 | payload.len() as u8];
        let mask = [1u8, 2, 3, 4];
        frame.extend_from_slice(&mask);
        frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        let (decoded, consumed) = decode_frame(&frame).unwrap();
        assert_eq!(decoded.opcode, Opcode::Text);
        assert_eq!(decoded.payload, payload);
        assert_eq!(consumed, frame.len());
    }

    #[test]
    fn partial_frame_returns_none_until_complete() {
        let payload = b"hello";
        let mut frame = vec![0x81, 0x80 | payload.len() as u8];
        let mask = [9u8, 8, 7, 6];
        frame.extend_from_slice(&mask);
        frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        for cut in 1..frame.len() {
            assert!(decode_frame(&frame[..cut]).is_none(), "cut={cut}");
        }
        assert!(decode_frame(&frame).is_some());
    }

    #[test]
    fn server_frames_are_unmasked_and_fin() {
        let bytes = encode_frame(Opcode::Pong, b"ping-data");
        assert_eq!(bytes[0], 0x80 | 0x0A);
        assert_eq!(bytes[1], 9);
        assert_eq!(&bytes[2..], b"ping-data");
    }

    #[test]
    fn unmasked_client_frame_is_rejected() {
        let frame = encode_frame(Opcode::Text, b"x");
        assert!(decode_frame(&frame).is_none());
    }

    #[test]
    fn masked_encode_then_decode_roundtrip() {
        let bytes = encode_masked_frame(Opcode::Text, br#"{"id":7}"#, [5, 6, 7, 8]);
        let (frame, consumed) = decode_frame(&bytes).unwrap();
        assert_eq!(frame.opcode, Opcode::Text);
        assert_eq!(frame.payload, br#"{"id":7}"#);
        assert_eq!(consumed, bytes.len());
    }

    #[test]
    fn server_frame_decode_roundtrip() {
        let bytes = encode_frame(Opcode::Text, b"ok");
        let (frame, _) = decode_server_frame(&bytes).unwrap();
        assert_eq!(frame.opcode, Opcode::Text);
        assert_eq!(frame.payload, b"ok");
        assert!(
            decode_frame(&bytes).is_none(),
            "server frame 不应被客户端解码器接受"
        );
    }

    #[test]
    fn fragmented_text_message_assembles() {
        let mask = [1u8, 2, 3, 4];
        let mut bytes = encode_masked_frame(Opcode::Text, b"hel", mask);
        bytes[0] &= 0x7F; // 清 FIN:首片未结束
        bytes.extend(encode_masked_frame(Opcode::Continuation, b"lo", mask));
        // 续帧开销 2 字节头 + 4 字节掩码 + 2 字节负载:首字节在 len-8。
        let last_frame = bytes.len() - 8;
        bytes[last_frame] |= 0x80; // 末片 FIN=1
        let (message, consumed) = decode_message(&bytes).unwrap().unwrap();
        assert!(!message.binary);
        assert_eq!(message.payload, b"hello");
        assert_eq!(consumed, bytes.len());
    }

    #[test]
    fn binary_message_sets_flag() {
        let mask = [7u8, 7, 7, 7];
        let bytes = encode_masked_frame(Opcode::Binary, &[0, 1, 2], mask);
        let (message, _) = decode_message(&bytes).unwrap().unwrap();
        assert!(message.binary);
        assert_eq!(message.payload, [0, 1, 2]);
    }

    #[test]
    fn continuation_without_start_is_rejected() {
        let mask = [1u8, 2, 3, 4];
        let bytes = encode_masked_frame(Opcode::Continuation, b"x", mask);
        assert!(decode_message(&bytes).is_err());
    }

    #[test]
    fn control_frame_inside_message_is_rejected() {
        let mask = [1u8, 2, 3, 4];
        let mut bytes = encode_masked_frame(Opcode::Text, b"a", mask);
        bytes[0] &= 0x7F;
        bytes.extend(encode_masked_frame(Opcode::Ping, b"", mask));
        assert!(decode_message(&bytes).is_err());
    }

    #[test]
    fn oversized_message_is_rejected() {
        let mask = [1u8, 2, 3, 4];
        let big = vec![b'x'; MAX_MESSAGE_BYTES + 1];
        let mut bytes = encode_masked_frame(Opcode::Text, &big[..1], mask);
        bytes[0] &= 0x7F;
        bytes.extend(encode_masked_frame(Opcode::Continuation, &big[1..], mask));
        assert!(decode_message(&bytes).is_err());
    }

    #[test]
    fn partial_fragment_returns_none() {
        let mask = [1u8, 2, 3, 4];
        let mut bytes = encode_masked_frame(Opcode::Text, b"a", mask);
        bytes[0] &= 0x7F;
        assert!(decode_message(&bytes).unwrap().is_none());
    }

    #[test]
    fn encode_message_fragments_and_roundtrips() {
        let payload = b"0123456789";
        let bytes = encode_message(false, payload, 4);
        // 首帧 FIN=0,续帧 FIN=0,末帧 FIN=1。
        assert_eq!(bytes[0], 0x01);
        let (message, consumed) = decode_server_message(&bytes).unwrap().unwrap();
        assert!(!message.binary);
        assert_eq!(message.payload, payload);
        assert_eq!(consumed, bytes.len());
    }

    #[test]
    fn encode_message_empty_payload_is_single_frame() {
        let bytes = encode_message(true, b"", 8);
        assert_eq!(bytes[0], 0x82);
        let (message, _) = decode_server_message(&bytes).unwrap().unwrap();
        assert!(message.binary);
        assert!(message.payload.is_empty());
    }

    #[test]
    fn server_fragmented_binary_message_roundtrip() {
        let payload: Vec<u8> = (0..=255).collect();
        let bytes = encode_message(true, &payload, 100);
        let (message, _) = decode_server_message(&bytes).unwrap().unwrap();
        assert!(message.binary);
        assert_eq!(message.payload, payload);
    }

    #[test]
    fn base64_roundtrip_known_values() {
        assert_eq!(base64_encode(b"Man"), "TWFu");
        assert_eq!(base64_encode(b"Ma"), "TWE=");
        assert_eq!(base64_encode(b"M"), "TQ==");
        assert_eq!(base64_encode(b""), "");
    }

    #[test]
    fn connection_reassembles_fragments_across_single_byte_pushes() {
        let first = encode_masked_frame(Opcode::Text, b"hel", [1, 2, 3, 4]);
        let mut first_fragment = first;
        // 把首帧改成 FIN=0:首字节 0x81 → 0x01。
        first_fragment[0] = 0x01;
        let second = encode_masked_frame(Opcode::Continuation, b"lo", [5, 6, 7, 8]);
        let mut second_fragment = second;
        second_fragment[0] = 0x80; // Continuation + FIN=1
        let mut conn = Connection::new();
        for byte in first_fragment.iter().chain(second_fragment.iter()) {
            conn.push(std::slice::from_ref(byte)).unwrap();
        }
        assert_eq!(conn.poll().unwrap(), Some(Event::Text("hello".to_owned())));
        assert_eq!(conn.poll().unwrap(), None);
    }

    #[test]
    fn control_frame_between_fragments_is_delivered_before_message() {
        let mut first = encode_masked_frame(Opcode::Text, b"a", [1, 2, 3, 4]);
        first[0] = 0x01;
        let ping = encode_masked_frame(Opcode::Ping, b"p", [9, 9, 9, 9]);
        let mut last = encode_masked_frame(Opcode::Continuation, b"b", [5, 6, 7, 8]);
        last[0] = 0x80;
        let mut conn = Connection::new();
        conn.push(&first).unwrap();
        conn.push(&ping).unwrap();
        conn.push(&last).unwrap();
        assert_eq!(conn.poll().unwrap(), Some(Event::Ping(b"p".to_vec())));
        assert_eq!(conn.poll().unwrap(), Some(Event::Text("ab".to_owned())));
    }

    #[test]
    fn binary_message_emits_binary_event() {
        let bytes = encode_masked_frame(Opcode::Binary, &[0, 1, 2], [1, 2, 3, 4]);
        let mut conn = Connection::new();
        conn.push(&bytes).unwrap();
        assert_eq!(conn.poll().unwrap(), Some(Event::Binary(vec![0, 1, 2])));
    }

    #[test]
    fn close_frame_marks_connection_closed() {
        let bytes = encode_masked_frame(Opcode::Close, &[], [1, 2, 3, 4]);
        let mut conn = Connection::new();
        conn.push(&bytes).unwrap();
        assert_eq!(conn.poll().unwrap(), Some(Event::Close));
        assert!(conn.is_closed());
    }

    #[test]
    fn connection_continuation_without_start_is_rejected() {
        let mut bytes = encode_masked_frame(Opcode::Continuation, b"x", [1, 2, 3, 4]);
        bytes[0] = 0x80;
        let mut conn = Connection::new();
        conn.push(&bytes).unwrap();
        assert!(conn.poll().is_err());
    }

    #[test]
    fn push_is_rejected_when_unconsumed_buffer_exceeds_cap() {
        let payload = vec![b'a'; 900 * 1024];
        let frame = encode_masked_frame(Opcode::Text, &payload, [1, 2, 3, 4]);
        let mut conn = Connection::new();
        for _ in 0..4 {
            assert!(conn.push(&frame).is_ok());
        }
        // 4 × 900 KiB > 4 MiB? 不,4×900KiB=3.6MiB;再推一帧才超。
        assert!(conn.push(&frame).is_err());
        // 消费一帧后腾出空间,可继续接收。
        let event = conn.poll().expect("poll").expect("event");
        assert!(matches!(event, Event::Text(_)));
        assert!(conn.push(&frame).is_ok());
    }

    #[test]
    fn two_connections_decode_interleaved_frames_independently() {
        let mask = [9u8, 8, 7, 6];
        // A 的首片(清 FIN)与 B 的完整帧交错 push:B 不受 A 的半包影响。
        let mut first_a = encode_masked_frame(Opcode::Text, b"hello ", mask);
        first_a[0] &= 0x7F;
        let frame_b = encode_masked_frame(Opcode::Text, b"other", [1, 2, 3, 4]);
        let cont_a = encode_masked_frame(Opcode::Continuation, b"world", mask);

        let mut a = Connection::new();
        let mut b = Connection::new();
        b.push(&frame_b).unwrap();
        a.push(&first_a).unwrap();
        assert_eq!(b.poll().unwrap(), Some(Event::Text("other".to_owned())));
        assert_eq!(a.poll().unwrap(), None, "A 尚未收到续帧,不应产出事件");
        a.push(&cont_a).unwrap();
        assert_eq!(
            a.poll().unwrap(),
            Some(Event::Text("hello world".to_owned()))
        );
        assert_eq!(b.poll().unwrap(), None);
    }
}
