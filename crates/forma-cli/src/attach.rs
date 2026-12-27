//! `forma attach`:连接任意运行中 FormaUI 应用的回环 HTTP MCP 客户端。

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

use forma_ax::{TOOL_AUDIT_ERGONOMICS, TOOL_INSPECT_TREE, TOOL_QUERY_TELEMETRY};

use crate::{CliError, EXIT_AUTH, EXIT_GATE, EXIT_IO, EXIT_OK, EXIT_SECURITY};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// `forma attach` 目标操作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttachAction {
    /// 调用 `forma/inspect_tree`。
    Inspect,
    /// 调用 `forma/audit_ergonomics`。
    Audit,
    /// 调用 `forma/query_telemetry`。
    Telemetry,
    /// 调用任意指定工具及 JSON 参数。
    Call {
        /// 工具名。
        tool: String,
        /// JSON 对象参数文本。
        args_json: String,
    },
}

/// `forma attach` 参数配置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachConfig {
    /// 回环目标地址(`127.0.0.1:PORT` / `localhost:PORT` / `[::1]:PORT`)。
    pub addr: String,
    /// Bearer 鉴权令牌。
    pub token: String,
    /// 待执行操作。
    pub action: AttachAction,
}

/// 解析 `forma attach` 子命令参数。
pub fn parse_args(args: &[String]) -> Result<AttachConfig, CliError> {
    let mut addr: Option<String> = None;
    let mut token: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--addr" => {
                i += 1;
                addr = Some(
                    args.get(i)
                        .ok_or_else(|| CliError::usage("--addr requires a value"))?
                        .clone(),
                );
            }
            "--token" => {
                i += 1;
                token = Some(
                    args.get(i)
                        .ok_or_else(|| CliError::usage("--token requires a value"))?
                        .clone(),
                );
            }
            other => positional.push(other.to_owned()),
        }
        i += 1;
    }
    let addr = addr.ok_or_else(|| {
        CliError::usage(
            "usage: forma attach --addr <127.0.0.1:PORT> --token <TOKEN> <inspect|audit|telemetry|call <TOOL> [JSON]>",
        )
    })?;
    let token = token.ok_or_else(|| CliError::usage("forma attach requires --token <TOKEN>"))?;
    let action = match positional.first().map(String::as_str) {
        Some("inspect") => AttachAction::Inspect,
        Some("audit") => AttachAction::Audit,
        Some("telemetry") => AttachAction::Telemetry,
        Some("call") => {
            let tool = positional
                .get(1)
                .ok_or_else(|| CliError::usage("forma attach call requires <TOOL>"))?
                .clone();
            let args_json = positional
                .get(2)
                .cloned()
                .unwrap_or_else(|| "{}".to_owned());
            AttachAction::Call { tool, args_json }
        }
        _ => {
            return Err(CliError::usage(
                "forma attach expects one of: inspect, audit, telemetry, call <TOOL> [JSON]",
            ));
        }
    };
    Ok(AttachConfig {
        addr,
        token,
        action,
    })
}

/// 校验目标地址严格为回环地址并返回解析后的 [`SocketAddr`]。
pub fn resolve_loopback(addr: &str) -> Result<SocketAddr, CliError> {
    let mut addrs = addr
        .to_socket_addrs()
        .map_err(|err| CliError::usage(format!("invalid --addr `{addr}`: {err}")))?;
    let socket = addrs
        .next()
        .ok_or_else(|| CliError::usage(format!("--addr `{addr}` resolved to no addresses")))?;
    if !socket.ip().is_loopback() {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!("forma attach refuses non-loopback address {}", socket.ip()),
        ));
    }
    Ok(socket)
}

fn post_mcp(
    addr: SocketAddr,
    host: &str,
    token: &str,
    body: &str,
) -> Result<(u16, String), CliError> {
    let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
        .map_err(|err| CliError::new(EXIT_IO, format!("connect {addr}: {err}")))?;
    let _ = stream.set_read_timeout(Some(CONNECT_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CONNECT_TIMEOUT));
    let req = format!(
        "POST /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|err| CliError::new(EXIT_IO, format!("write {addr}: {err}")))?;
    let mut raw = String::new();
    stream
        .read_to_string(&mut raw)
        .map_err(|err| CliError::new(EXIT_IO, format!("read {addr}: {err}")))?;
    let (head, body_out) = raw
        .split_once("\r\n\r\n")
        .ok_or_else(|| CliError::new(EXIT_IO, "malformed HTTP response"))?;
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| CliError::new(EXIT_IO, "missing HTTP status code"))?;
    Ok((status, body_out.to_owned()))
}

/// 执行 `forma attach`:先握手 `initialize`,再调用目标 MCP 工具。
pub fn run(config: &AttachConfig) -> Result<(String, i32), CliError> {
    let socket = resolve_loopback(&config.addr)?;
    let host = if socket.ip().is_ipv6() {
        format!("[{}]:{}", socket.ip(), socket.port())
    } else {
        format!("{}:{}", socket.ip(), socket.port())
    };
    let (init_status, init_body) = post_mcp(
        socket,
        &host,
        &config.token,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
    )?;
    if init_status == 401 {
        return Err(CliError::new(
            EXIT_AUTH,
            format!("unauthorized: {init_body}"),
        ));
    }
    if init_status == 403 {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!("forbidden: {init_body}"),
        ));
    }
    if init_status != 200 {
        return Err(CliError::new(
            EXIT_GATE,
            format!("initialize failed with HTTP {init_status}: {init_body}"),
        ));
    }

    let (tool, args_json) = match &config.action {
        AttachAction::Inspect => (TOOL_INSPECT_TREE, "{}"),
        AttachAction::Audit => (TOOL_AUDIT_ERGONOMICS, "{}"),
        AttachAction::Telemetry => (TOOL_QUERY_TELEMETRY, "{}"),
        AttachAction::Call { tool, args_json } => (tool.as_str(), args_json.as_str()),
    };
    let payload = format!(
        r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":{},"arguments":{args_json}}}}}"#,
        serde_json::to_string(tool)
            .map_err(|err| CliError::usage(format!("invalid tool name: {err}")))?
    );
    let (status, body) = post_mcp(socket, &host, &config.token, &payload)?;
    if status == 401 {
        return Err(CliError::new(EXIT_AUTH, format!("unauthorized: {body}")));
    }
    if status != 200 {
        return Err(CliError::new(
            EXIT_GATE,
            format!("tool call failed with HTTP {status}: {body}"),
        ));
    }
    let exit = if body.contains("\"error\"") || body.contains("\"isError\":true") {
        EXIT_GATE
    } else {
        EXIT_OK
    };
    Ok((format!("{body}\n"), exit))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::thread;
    use std::time::Instant;

    use forma_ax::{
        AgentActionDispatcher, AgentActionSpec, AxContext, LiveAxBridge, SessionProfile,
    };
    use forma_kernel::{FormaError, HitlLedger, InsertPos, PayloadValue, ReactiveGraph, Role};
    use forma_layout::Size;
    use forma_runtime::FrameEngine;

    use super::*;

    struct EmptyActions;

    impl AgentActionDispatcher for EmptyActions {
        fn describe(&self, _action: &str) -> Option<AgentActionSpec> {
            None
        }

        fn invoke(
            &mut self,
            _action: &str,
            _payload: &PayloadValue,
        ) -> Result<PayloadValue, FormaError> {
            Err(FormaError::InvalidOperation {
                reason: "none".into(),
            })
        }
    }

    #[test]
    fn attach_rejects_non_loopback_address() {
        let err = resolve_loopback("10.0.0.1:9000").unwrap_err();
        assert_eq!(err.code, EXIT_SECURITY);
    }

    #[test]
    fn attach_runs_inspect_and_audit_against_live_ax_bridge() {
        let mut bridge = LiveAxBridge::bind(
            "127.0.0.1:0".parse().unwrap(),
            "attach-secret",
            SessionProfile::ReadOnly,
        )
        .unwrap();
        let addr = bridge.local_addr().to_string();

        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        });
        let root = engine.create_node();
        let btn = engine.create_node();
        engine.insert_child(root, btn, InsertPos::Append).unwrap();
        engine.register_ax(btn, Role::Button, "Save").unwrap();
        engine.tick(&graph, root).unwrap();

        let mut hitl = HitlLedger::new();
        let mut actions = EmptyActions;
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };

        let addr_a = addr.clone();
        let client = thread::spawn(move || {
            let insp = run(&parse_args(&[
                "--addr".into(),
                addr_a.clone(),
                "--token".into(),
                "attach-secret".into(),
                "inspect".into(),
            ])?)?;
            let aud = run(&parse_args(&[
                "--addr".into(),
                addr_a,
                "--token".into(),
                "attach-secret".into(),
                "audit".into(),
            ])?)?;
            Ok::<_, CliError>((insp, aud))
        });

        let deadline = Instant::now() + Duration::from_secs(3);
        while !client.is_finished() && Instant::now() < deadline {
            let _ = bridge.poll_once(&mut ctx).unwrap();
            thread::sleep(Duration::from_millis(5));
        }
        let ((insp_out, insp_code), (aud_out, aud_code)) = client.join().unwrap().unwrap();
        assert_eq!(insp_code, EXIT_OK);
        assert!(insp_out.contains("Save"), "{insp_out}");
        assert_eq!(aud_code, EXIT_OK);
        assert!(aud_out.contains("result"), "{aud_out}");
    }
}
