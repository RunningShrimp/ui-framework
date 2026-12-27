//! 非阻塞回环 HTTP MCP 实时桥(`LiveAxBridge`):供任意运行中 FormaUI 应用挂载。
//!
//! 复用了 [`crate::http`] 的请求解析与 K8 守卫(`Host` / `Origin` / 常量时间 `Bearer`)
//! 以及 [`GovernedSession::handle_request`] 的治理分发,零新增外部依赖。

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

use forma_kernel::FormaError;

use crate::http::{
    MAX_BODY_BYTES, MAX_HEADER_BYTES, check_bearer, check_host, check_origin, parse_request,
    response,
};
use crate::{AxContext, AxServer, GovernedSession, SessionProfile};

/// 单次 `poll_once` 最多处理的 HTTP 请求数(保护 UI 帧预算)。
const MAX_REQUESTS_PER_POLL: usize = 16;
/// 单条连接读写超时(毫秒)。
const IO_TIMEOUT: Duration = Duration::from_millis(200);

/// 实时应用挂载的非阻塞回环 HTTP MCP 桥。
pub struct LiveAxBridge {
    listener: TcpListener,
    local_addr: SocketAddr,
    bearer_token: String,
    session: GovernedSession,
}

impl LiveAxBridge {
    /// 绑定仅限回环地址(`127.0.0.1` / `::1`)的非阻塞 MCP 监听器。
    ///
    /// # Errors
    /// - 非回环地址返回 [`FormaError::CapabilityDenied`];
    /// - 空 Bearer token 或监听失败返回 [`FormaError::InvalidOperation`]。
    pub fn bind(
        addr: SocketAddr,
        bearer_token: impl Into<String>,
        profile: SessionProfile,
    ) -> Result<Self, FormaError> {
        if !addr.ip().is_loopback() {
            return Err(FormaError::CapabilityDenied {
                extension: "ax".into(),
                reason: format!("LiveAxBridge requires loopback address, got {}", addr.ip()),
            });
        }
        let token = bearer_token.into();
        if token.trim().is_empty() {
            return Err(FormaError::InvalidOperation {
                reason: "LiveAxBridge requires non-empty bearer token".into(),
            });
        }
        let listener = TcpListener::bind(addr).map_err(|err| FormaError::InvalidOperation {
            reason: format!("bind {addr} failed: {err}"),
        })?;
        listener
            .set_nonblocking(true)
            .map_err(|err| FormaError::InvalidOperation {
                reason: format!("set_nonblocking failed: {err}"),
            })?;
        let local_addr = listener
            .local_addr()
            .map_err(|err| FormaError::InvalidOperation {
                reason: format!("local_addr failed: {err}"),
            })?;
        let session = GovernedSession::new(AxServer::new(), 0)
            .with_profile(profile)
            .with_actor("live-mcp")
            .with_session_name("live");
        Ok(Self {
            listener,
            local_addr,
            bearer_token: token,
            session,
        })
    }

    /// 返回实际监听的回环地址(支持端口 `0` 自动分配)。
    #[must_use]
    pub const fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// 非阻塞排空最多 [`MAX_REQUESTS_PER_POLL`] 条待处理 HTTP MCP 请求,
    /// 返回本次成功响应的请求数。
    pub fn poll_once(&mut self, ctx: &mut AxContext<'_>) -> Result<usize, FormaError> {
        let mut served = 0usize;
        while served < MAX_REQUESTS_PER_POLL {
            let mut stream = match self.listener.accept() {
                Ok((stream, _peer)) => stream,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            };
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
            let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
            if self.handle_connection(&mut stream, ctx) {
                served += 1;
            }
        }
        Ok(served)
    }

    fn handle_connection(&mut self, stream: &mut TcpStream, ctx: &mut AxContext<'_>) -> bool {
        let max_total = MAX_HEADER_BYTES
            .saturating_add(MAX_BODY_BYTES)
            .saturating_add(4);
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() > max_total {
                        send_reply(
                            stream,
                            "413 Payload Too Large",
                            br#"{"error":"request too large"}"#,
                        );
                        return false;
                    }
                    if matches!(parse_request(&buf), Ok(Some(_)) | Err(_)) {
                        break;
                    }
                }
                Err(_) => return false,
            }
        }
        let req = match parse_request(&buf) {
            Ok(Some((req, _))) => req,
            _ => {
                send_reply(
                    stream,
                    "400 Bad Request",
                    br#"{"error":"invalid http request"}"#,
                );
                return false;
            }
        };
        if req.method != "POST" {
            send_reply(
                stream,
                "405 Method Not Allowed",
                br#"{"error":"POST only"}"#,
            );
            return false;
        }
        if !check_host(req.header("host")) {
            send_reply(
                stream,
                "403 Forbidden",
                br#"{"error":"host must be loopback"}"#,
            );
            return false;
        }
        if !check_origin(req.header("origin"), self.local_addr.port()) {
            send_reply(
                stream,
                "403 Forbidden",
                br#"{"error":"origin not allowed"}"#,
            );
            return false;
        }
        if !check_bearer(&self.bearer_token, req.header("authorization")) {
            send_reply(
                stream,
                "401 Unauthorized",
                br#"{"error":"missing or invalid bearer token"}"#,
            );
            return false;
        }
        let Ok(body_str) = std::str::from_utf8(&req.body) else {
            send_reply(
                stream,
                "400 Bad Request",
                br#"{"error":"body must be UTF-8"}"#,
            );
            return false;
        };
        let mut replies = Vec::new();
        for line in body_str.lines().map(str::trim).filter(|l| !l.is_empty()) {
            if let Some(reply) = self.session.handle_request(ctx, line) {
                replies.push(reply);
            }
        }
        let out = if replies.len() == 1 {
            replies.pop().unwrap_or_default()
        } else if replies.is_empty() {
            "{}".to_owned()
        } else {
            replies.join("\n")
        };
        send_reply(stream, "200 OK", out.as_bytes());
        true
    }
}

fn send_reply(stream: &mut TcpStream, status: &str, body: &[u8]) {
    let _ = stream.write_all(&response(status, body));
    let _ = stream.shutdown(Shutdown::Both);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::thread;

    use forma_kernel::{HitlLedger, PayloadValue, ReactiveGraph, Role};
    use forma_layout::Size;
    use forma_runtime::FrameEngine;

    use super::*;
    use crate::AgentActionSpec;

    struct NoopActions;

    impl crate::AgentActionDispatcher for NoopActions {
        fn describe(&self, _action: &str) -> Option<AgentActionSpec> {
            None
        }

        fn invoke(
            &mut self,
            _action: &str,
            _payload: &PayloadValue,
        ) -> Result<PayloadValue, FormaError> {
            Err(FormaError::InvalidOperation {
                reason: "noop".into(),
            })
        }
    }

    fn send_http(addr: SocketAddr, host: &str, auth: Option<&str>, body: &str) -> String {
        let mut stream = TcpStream::connect(addr).unwrap();
        let auth_hdr = auth
            .map(|t| format!("Authorization: Bearer {t}\r\n"))
            .unwrap_or_default();
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: {host}\r\n{auth_hdr}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).unwrap();
        resp
    }

    #[test]
    fn live_ax_bridge_rejects_non_loopback_bind_and_empty_token() {
        let bad_ip: SocketAddr = "0.0.0.0:0".parse().unwrap();
        assert!(matches!(
            LiveAxBridge::bind(bad_ip, "secret", SessionProfile::ReadOnly),
            Err(FormaError::CapabilityDenied { .. })
        ));
        let ok_ip: SocketAddr = "127.0.0.1:0".parse().unwrap();
        assert!(matches!(
            LiveAxBridge::bind(ok_ip, "   ", SessionProfile::ReadOnly),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn live_ax_bridge_enforces_host_bearer_and_serves_inspect_tree() {
        let mut bridge = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "test-token",
            SessionProfile::ReadOnly,
        )
        .unwrap();
        let addr = bridge.local_addr();
        let host = format!("127.0.0.1:{}", addr.port());

        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 400.0,
            height: 300.0,
        });
        let root = engine.create_node();
        let btn = engine.create_node();
        engine
            .insert_child(root, btn, forma_kernel::InsertPos::Append)
            .unwrap();
        engine.register_ax(btn, Role::Button, "Run Query").unwrap();
        engine.tick(&graph, root).unwrap();

        let mut hitl = HitlLedger::new();
        let mut actions = NoopActions;
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };

        let host_bad = host.clone();
        let client = thread::spawn(move || {
            let bad_host = send_http(addr, "evil.example:80", Some("test-token"), "{}");
            let bad_auth = send_http(addr, &host_bad, Some("wrong"), "{}");
            let init = send_http(
                addr,
                &host_bad,
                Some("test-token"),
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            );
            let inspect = send_http(
                addr,
                &host_bad,
                Some("test-token"),
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"forma/inspect_tree","arguments":{}}}"#,
            );
            (bad_host, bad_auth, init, inspect)
        });

        let mut total_served = 0;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !client.is_finished() && std::time::Instant::now() < deadline {
            total_served += bridge.poll_once(&mut ctx).unwrap();
            thread::sleep(Duration::from_millis(5));
        }
        let (bad_host, bad_auth, init, inspect) = client.join().unwrap();
        assert!(bad_host.starts_with("HTTP/1.1 403"), "{bad_host}");
        assert!(bad_auth.starts_with("HTTP/1.1 401"), "{bad_auth}");
        assert!(init.starts_with("HTTP/1.1 200"), "{init}");
        assert!(inspect.starts_with("HTTP/1.1 200"), "{inspect}");
        assert!(inspect.contains("Run Query"), "{inspect}");
        assert!(total_served >= 2);
    }
}
