//! 极简 HTTP/1.1 请求解析与响应序列化(仅宿主示例使用,不引入依赖)。
//!
//! 覆盖 MCP over HTTP 需要的子集:`Content-Length` 定长体、header 名大小写不敏感、
//! 一次调用解析一条请求;明确拒绝 `Transfer-Encoding: chunked`(MCP 报文均为定长体),
//! 不做 keep-alive/TLS。
//!
//! 规范锚点:AI-native §2.2(MCP 传输可替换)、ADR-006(协议层与传输解耦)。

/// 请求头上限(含请求行;防止无界缓冲)。
pub const MAX_HEADER_BYTES: usize = 16 * 1024;
/// 请求体上限(与 `ws::MAX_MESSAGE_BYTES` 同量级;超出返回 `Err`)。
pub const MAX_BODY_BYTES: usize = 1024 * 1024;

/// 解析后的请求(method/path/headers/body)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    /// 请求方法(原样,大写比较由调用方决定)。
    pub method: String,
    /// 请求路径(含 query,未解码)。
    pub path: String,
    /// 请求头(名称统一小写,值 trim;K8 守卫输入)。
    pub headers: Vec<(String, String)>,
    /// 请求体(按 `Content-Length` 截取)。
    pub body: Vec<u8>,
}

impl HttpRequest {
    /// 大小写不敏感取第一个匹配头(存储键已统一小写,查询名同样归一)。
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        let wanted = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(key, _)| key == &wanted)
            .map(|(_, value)| value.as_str())
    }
}

/// 从缓冲区解析一条完整请求。
///
/// - 数据不足(头或体未到齐)返回 `Ok(None)`,调用方保留缓冲继续读;
/// - 返回 `Ok(Some((request, consumed)))`,`consumed` 为本次消费字节数(支持管道化);
/// - 请求行非法或 `Content-Length` 非法返回 `Err`。
pub fn parse_request(buf: &[u8]) -> Result<Option<(HttpRequest, usize)>, &'static str> {
    let Some(head_end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
        if buf.len() > MAX_HEADER_BYTES {
            return Err("请求头超限(> 16 KiB)");
        }
        return Ok(None);
    };
    if head_end > MAX_HEADER_BYTES {
        return Err("请求头超限(> 16 KiB)");
    }
    let head = std::str::from_utf8(&buf[..head_end]).map_err(|_| "请求头不是 UTF-8")?;
    let mut lines = head.split("\r\n");
    let request_line = lines.next().ok_or("缺少请求行")?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().ok_or("缺少方法")?;
    let path = parts.next().ok_or("缺少路径")?;
    let mut content_length: Option<usize> = None;
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        // Reject any Transfer-Encoding header: parser only supports fixed-length bodies.
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err("不支持 Transfer-Encoding");
        }
        if name.eq_ignore_ascii_case("content-length") {
            let parsed: usize = value.trim().parse().map_err(|_| "Content-Length 非法")?;
            if let Some(prev) = content_length
                && prev != parsed
            {
                return Err("Content-Length 冲突(重复头不一致)");
            }
            content_length = Some(parsed);
        }
        headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
    }
    let length = content_length.unwrap_or(0);
    if length > MAX_BODY_BYTES {
        return Err("请求体超限(> 1 MiB)");
    }
    let body_start = head_end + 4;
    let consumed = body_start.checked_add(length).ok_or("请求体长度溢出")?;
    if buf.len() < consumed {
        return Ok(None);
    }
    Ok(Some((
        HttpRequest {
            method: method.to_owned(),
            path: path.to_owned(),
            headers,
            body: buf[body_start..consumed].to_vec(),
        },
        consumed,
    )))
}

/// K8 守卫:Bearer 令牌精确匹配(逐字节异或折叠,长度差异也不提前返回)。
#[must_use]
pub fn check_bearer(expected: &str, provided: Option<&str>) -> bool {
    if expected.is_empty() {
        return false;
    }
    let Some(provided) = provided.and_then(|raw| raw.strip_prefix("Bearer ")) else {
        return false;
    };
    let expected_bytes = expected.as_bytes();
    let provided_bytes = provided.as_bytes();
    let mut diff = expected_bytes.len() ^ provided_bytes.len();
    for (index, byte) in expected_bytes.iter().enumerate() {
        diff |= usize::from(*byte ^ provided_bytes.get(index).copied().unwrap_or(0));
    }
    diff == 0
}

/// K8 守卫:Host 必须回环(防 DNS rebinding 把内网服务暴露到公网域名)。
#[must_use]
pub fn check_host(host: Option<&str>) -> bool {
    let Some(host) = host else {
        return false;
    };
    // 去端口:IPv6 括号形态 `[::1]:8080`,其余取最后一个 `:` 之后为端口。
    let bare = if let Some(rest) = host.strip_prefix('[') {
        match rest.split_once(']') {
            Some((inner, port)) => {
                let valid_port = port.is_empty()
                    || port
                        .strip_prefix(':')
                        .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
                return inner == "::1" && valid_port;
            }
            None => return false,
        }
    } else {
        match host.rsplit_once(':') {
            Some((name, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => {
                name
            }
            _ => host,
        }
    };
    bare == "127.0.0.1" || bare == "localhost"
}

/// K8 守卫:Origin 若存在必须是本机回环同端口(浏览器跨站防护;非浏览器客户端不带 Origin)。
#[must_use]
pub fn check_origin(origin: Option<&str>, port: u16) -> bool {
    let Some(origin) = origin else {
        return true;
    };
    origin == format!("http://127.0.0.1:{port}") || origin == format!("http://localhost:{port}")
}

fn parse_host_port(host: &str) -> Option<u16> {
    let port_str = if let Some(rest) = host.strip_prefix('[') {
        let (_, after_bracket) = rest.split_once(']')?;
        after_bracket.strip_prefix(':')?
    } else {
        let (_, port) = host.rsplit_once(':')?;
        port
    };
    port_str.parse::<u16>().ok()
}

fn single_header<'a>(req: &'a HttpRequest, name: &str) -> Result<Option<&'a str>, ()> {
    let mut found = None;
    for (key, value) in &req.headers {
        if key.eq_ignore_ascii_case(name) {
            if found.is_some() {
                return Err(());
            }
            found = Some(value.as_str());
        }
    }
    Ok(found)
}

/// K8 HTTP request guard wrapping [`check_host`], [`check_origin`], and [`check_bearer`].
///
/// Rejects:
/// - `(403, "host must be loopback")` when `Host` is missing, duplicated, non-loopback, omits a
///   port when `expected_host` specifies one, or carries a port that disagrees with `expected_host`;
/// - `(403, "origin not allowed")` when `Origin` is duplicated, or present and not loopback on
///   `expected_host`'s port (or when `expected_host` has no port, e.g. Unix domain sockets);
/// - `(401, "missing or invalid bearer token")` when `Authorization` is duplicated, missing, or
///   does not match non-empty `bearer_token` in constant time.
pub fn validate_http_request(
    req: &HttpRequest,
    bearer_token: &str,
    expected_host: &str,
) -> Result<(), (u16, &'static str)> {
    let host = single_header(req, "host").map_err(|()| (403, "host must be loopback"))?;
    if !check_host(host) {
        return Err((403, "host must be loopback"));
    }
    let expected_port = parse_host_port(expected_host);
    // Reject missing or mismatched numeric port on loopback Host headers when expected_host has one.
    if let Some(expected) = expected_port
        && host.and_then(parse_host_port) != Some(expected)
    {
        return Err((403, "host must be loopback"));
    }
    let origin = single_header(req, "origin").map_err(|()| (403, "origin not allowed"))?;
    let origin_ok = match expected_port {
        Some(port) => check_origin(origin, port),
        None => origin.is_none(),
    };
    if !origin_ok {
        return Err((403, "origin not allowed"));
    }
    let authorization = single_header(req, "authorization")
        .map_err(|()| (401, "missing or invalid bearer token"))?;
    if !check_bearer(bearer_token, authorization) {
        return Err((401, "missing or invalid bearer token"));
    }
    Ok(())
}

/// 序列化一条 `Connection: close` 的 JSON 响应。
#[must_use]
pub fn response(status: &str, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(body);
    out
}

/// Serialize HTTP/1.1 headers for a Server-Sent Events (`text/event-stream`) stream.
#[must_use]
pub fn sse_headers() -> Vec<u8> {
    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\nX-Accel-Buffering: no\r\n\r\n".to_vec()
}

/// Format a single Server-Sent Events frame, normalizing CRLF/bare CR into `data:` lines.
#[must_use]
pub fn sse_frame(event: &str, data: &str) -> Vec<u8> {
    let mut out = String::new();
    // Strip CR/LF before checking emptiness so event="\r\n" emits no empty event field.
    let clean_event: String = event
        .chars()
        .filter(|ch| *ch != '\r' && *ch != '\n')
        .collect();
    if !clean_event.is_empty() {
        out.push_str("event: ");
        out.push_str(&clean_event);
        out.push('\n');
    }
    if data.is_empty() {
        out.push_str("data: \n");
    } else {
        // Normalize CRLF first, then bare CR so no raw '\r' can smuggle an SSE field break.
        let normalized = data.replace("\r\n", "\n").replace('\r', "\n");
        for line in normalized.split('\n') {
            out.push_str("data: ");
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push('\n');
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn parses_post_with_body_and_consumes_exactly() {
        let raw = b"POST /mcp HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}EXTRA";
        let (request, consumed) = parse_request(raw).unwrap().unwrap();
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, "/mcp");
        assert_eq!(request.body, b"{}");
        assert_eq!(consumed, raw.len() - "EXTRA".len());
    }

    #[test]
    fn incomplete_headers_return_none() {
        assert!(
            parse_request(b"POST /mcp HTTP/1.1\r\nContent-Len")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn incomplete_body_returns_none_until_all_bytes_arrive() {
        let head = b"POST /mcp HTTP/1.1\r\nContent-Length: 4\r\n\r\n";
        let mut raw = head.to_vec();
        raw.extend_from_slice(b"{\"a");
        assert!(parse_request(&raw).unwrap().is_none());
        raw.push(b'}');
        let (request, _) = parse_request(&raw).unwrap().unwrap();
        assert_eq!(request.body, b"{\"a}");
    }

    #[test]
    fn content_length_header_is_case_insensitive() {
        let raw = b"GET /health HTTP/1.1\r\ncontent-length: 0\r\n\r\n";
        let (request, _) = parse_request(raw).unwrap().unwrap();
        assert_eq!(request.path, "/health");
        assert!(request.body.is_empty());
    }

    #[test]
    fn oversized_headers_are_rejected_without_waiting_for_terminator() {
        let mut raw = b"GET / HTTP/1.1\r\nX-Pad: ".to_vec();
        raw.resize(MAX_HEADER_BYTES + 8, b'a');
        assert_eq!(parse_request(&raw), Err("请求头超限(> 16 KiB)"));
    }

    #[test]
    fn oversized_body_length_is_rejected_before_buffering() {
        let raw = format!(
            "POST /mcp HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            MAX_BODY_BYTES + 1
        );
        assert_eq!(parse_request(raw.as_bytes()), Err("请求体超限(> 1 MiB)"));
    }

    #[test]
    fn conflicting_content_length_headers_are_rejected() {
        let raw = b"POST /mcp HTTP/1.1\r\nContent-Length: 2\r\nContent-Length: 3\r\n\r\n{}";
        assert_eq!(parse_request(raw), Err("Content-Length 冲突(重复头不一致)"));
        let zero_then_nonzero =
            b"POST /mcp HTTP/1.1\r\nContent-Length: 0\r\nContent-Length: 100\r\n\r\n";
        assert_eq!(
            parse_request(zero_then_nonzero),
            Err("Content-Length 冲突(重复头不一致)")
        );
    }

    #[test]
    fn invalid_content_length_is_rejected() {
        let raw = b"POST /mcp HTTP/1.1\r\nContent-Length: abc\r\n\r\n";
        assert!(parse_request(raw).is_err());
    }

    #[test]
    fn headers_are_captured_case_insensitively() {
        let raw = b"POST / HTTP/1.1\r\nContent-Length: 0\r\nX-FORMA-Token: abc\r\n\r\n";
        let (request, _) = parse_request(raw).unwrap().unwrap();
        assert_eq!(request.header("x-forma-token"), Some("abc"));
        assert_eq!(request.header("X-Forma-Token"), Some("abc"));
        assert_eq!(request.header("missing"), None);
    }

    #[test]
    fn bearer_guard_requires_exact_prefix_and_bytes() {
        assert!(check_bearer("s3cret", Some("Bearer s3cret")));
        assert!(!check_bearer("s3cret", Some("Bearer wrong")));
        assert!(!check_bearer("s3cret", Some("s3cret")));
        assert!(!check_bearer("s3cret", Some("Bearer s3cret2")));
        assert!(!check_bearer("s3cret", None));
        assert!(!check_bearer("", Some("Bearer ")));
    }

    #[test]
    fn host_guard_only_allows_loopback() {
        assert!(check_host(Some("127.0.0.1:9345")));
        assert!(check_host(Some("localhost:9345")));
        assert!(check_host(Some("127.0.0.1")));
        assert!(check_host(Some("[::1]")));
        assert!(check_host(Some("[::1]:8080")));
        assert!(check_host(Some("[::1]:9345")));
        assert!(!check_host(Some("[::1]evil.com")));
        assert!(!check_host(Some("[::1]:abc")));
        assert!(!check_host(Some("[::1]:")));
        assert!(!check_host(Some("evil.example.com:9345")));
        assert!(!check_host(Some("192.168.1.10:9345")));
        assert!(!check_host(None));
    }

    #[test]
    fn origin_guard_allows_loopback_same_port_or_absent() {
        assert!(check_origin(None, 9345));
        assert!(check_origin(Some("http://127.0.0.1:9345"), 9345));
        assert!(check_origin(Some("http://localhost:9345"), 9345));
        assert!(!check_origin(Some("http://127.0.0.1:9999"), 9345));
        assert!(!check_origin(Some("http://evil.example.com"), 9345));
    }

    #[test]
    fn transfer_encoding_chunked_is_rejected_with_clear_error() {
        let raw = b"POST /mcp HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{}";
        assert_eq!(parse_request(raw), Err("不支持 Transfer-Encoding"));
        let gzip = b"POST /mcp HTTP/1.1\r\nTransfer-Encoding: gzip\r\n\r\n";
        assert_eq!(parse_request(gzip), Err("不支持 Transfer-Encoding"));
    }

    #[test]
    fn transfer_encoding_chunked_is_case_insensitive() {
        let raw = b"POST /mcp HTTP/1.1\r\ntransfer-encoding: Chunked\r\n\r\n";
        assert_eq!(parse_request(raw), Err("不支持 Transfer-Encoding"));
    }

    #[test]
    fn response_has_length_and_close_header() {
        let bytes = response("200 OK", b"{\"ok\":true}");
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(text.contains("Content-Length: 11\r\n"));
        assert!(text.contains("Connection: close\r\n"));
        assert!(text.ends_with("{\"ok\":true}"));
    }

    #[test]
    fn sse_frame_formats_event_and_blank_terminator() {
        assert_eq!(
            sse_frame("semantics_diff", "{\"gen\":1}"),
            b"event: semantics_diff\ndata: {\"gen\":1}\n\n"
        );
        assert_eq!(
            sse_frame("semantics_diff", "line1\nline2"),
            b"event: semantics_diff\ndata: line1\ndata: line2\n\n"
        );
        assert_eq!(
            sse_frame("semantics_diff", "a\rb"),
            b"event: semantics_diff\ndata: a\ndata: b\n\n"
        );
        assert_eq!(
            sse_frame("semantics_diff", "a\r\r\nb"),
            b"event: semantics_diff\ndata: a\ndata: \ndata: b\n\n"
        );
        assert_eq!(sse_frame("\r\n", "payload"), b"data: payload\n\n");
        let headers = String::from_utf8(sse_headers()).unwrap();
        assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(headers.contains("Content-Type: text/event-stream\r\n"));
        assert!(headers.ends_with("\r\n\r\n"));
    }

    #[test]
    fn validate_http_request_rejects_missing_bearer_bad_host_and_bad_origin() {
        let make_req = |headers: Vec<(&str, &str)>| HttpRequest {
            method: "POST".to_owned(),
            path: "/mcp".to_owned(),
            headers: headers
                .into_iter()
                .map(|(k, v)| (k.to_ascii_lowercase(), v.to_owned()))
                .collect(),
            body: Vec::new(),
        };

        let ok = make_req(vec![
            ("Host", "127.0.0.1:9345"),
            ("Origin", "http://localhost:9345"),
            ("Authorization", "Bearer s3cret"),
        ]);
        assert_eq!(
            validate_http_request(&ok, "s3cret", "127.0.0.1:9345"),
            Ok(())
        );

        let missing_bearer = make_req(vec![("Host", "127.0.0.1:9345")]);
        assert_eq!(
            validate_http_request(&missing_bearer, "s3cret", "127.0.0.1:9345"),
            Err((401, "missing or invalid bearer token"))
        );

        let bad_host = make_req(vec![
            ("Host", "evil.example.com:9345"),
            ("Authorization", "Bearer s3cret"),
        ]);
        assert_eq!(
            validate_http_request(&bad_host, "s3cret", "127.0.0.1:9345"),
            Err((403, "host must be loopback"))
        );

        let wrong_port_host = make_req(vec![
            ("Host", "127.0.0.1:9999"),
            ("Authorization", "Bearer s3cret"),
        ]);
        assert_eq!(
            validate_http_request(&wrong_port_host, "s3cret", "127.0.0.1:9345"),
            Err((403, "host must be loopback"))
        );

        let bad_origin = make_req(vec![
            ("Host", "127.0.0.1:9345"),
            ("Origin", "http://127.0.0.1:9999"),
            ("Authorization", "Bearer s3cret"),
        ]);
        assert_eq!(
            validate_http_request(&bad_origin, "s3cret", "127.0.0.1:9345"),
            Err((403, "origin not allowed"))
        );

        let origin_without_port = make_req(vec![
            ("Host", "127.0.0.1"),
            ("Origin", "http://127.0.0.1:9345"),
            ("Authorization", "Bearer s3cret"),
        ]);
        assert_eq!(
            validate_http_request(&origin_without_port, "s3cret", ""),
            Err((403, "origin not allowed"))
        );

        let host_without_port = make_req(vec![
            ("Host", "127.0.0.1"),
            ("Authorization", "Bearer s3cret"),
        ]);
        assert_eq!(
            validate_http_request(&host_without_port, "s3cret", "127.0.0.1:9345"),
            Err((403, "host must be loopback"))
        );

        let dup_host = make_req(vec![
            ("Host", "127.0.0.1:9345"),
            ("Host", "evil.example.com:9345"),
            ("Authorization", "Bearer s3cret"),
        ]);
        assert_eq!(
            validate_http_request(&dup_host, "s3cret", "127.0.0.1:9345"),
            Err((403, "host must be loopback"))
        );

        let dup_origin = make_req(vec![
            ("Host", "127.0.0.1:9345"),
            ("Origin", "http://localhost:9345"),
            ("Origin", "http://evil.example.com"),
            ("Authorization", "Bearer s3cret"),
        ]);
        assert_eq!(
            validate_http_request(&dup_origin, "s3cret", "127.0.0.1:9345"),
            Err((403, "origin not allowed"))
        );

        let dup_auth = make_req(vec![
            ("Host", "127.0.0.1:9345"),
            ("Authorization", "Bearer s3cret"),
            ("Authorization", "Bearer wrong"),
        ]);
        assert_eq!(
            validate_http_request(&dup_auth, "s3cret", "127.0.0.1:9345"),
            Err((401, "missing or invalid bearer token"))
        );
    }
}
