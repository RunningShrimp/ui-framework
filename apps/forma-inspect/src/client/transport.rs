//! Loopback HTTP, `0600` Unix socket, and stdio MCP transport validation (`FI-FD1`, `FI-NFD2`).

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

use forma_kernel::FormaError;
use serde_json::{Value, json};

use crate::client::InspectClient;
use crate::domain::{
    ErgonomicIssue, MAX_PROTOCOL_LINE_BYTES, TargetEndpoint, UI_STATE_BOUNDARY,
    validate_loopback_addr,
};

/// Attach wire protocol version (matches `forma-cli::attach`).
pub const ATTACH_PROTOCOL_VERSION: u32 = 1;
/// MCP JSON-RPC protocol version advertised during `initialize`.
pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
/// Default environment variable carrying the Bearer token.
pub const DEFAULT_TOKEN_ENV: &str = "FORMA_ATTACH_TOKEN";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const IO_TIMEOUT: Duration = Duration::from_millis(500);

/// Parse a CLI `--attach` URI into a validated [`TargetEndpoint`].
///
/// Supported forms:
/// - `self` / `self://live-ax`
/// - `unix:///abs/path/to/socket`
/// - `http://127.0.0.1:PORT` / `tcp://127.0.0.1:PORT` / bare `127.0.0.1:PORT`
///
/// # Errors
/// Returns [`FormaError::CapabilityDenied`] for non-loopback hosts or unsupported schemes, and
/// [`FormaError::InvalidOperation`] for malformed URIs.
pub fn parse_endpoint_uri(
    uri: &str,
    token_env: Option<String>,
) -> Result<TargetEndpoint, FormaError> {
    let trimmed = uri.trim();
    if trimmed == "self" || trimmed == "self://live-ax" {
        return Ok(TargetEndpoint::SelfLoopback);
    }
    if let Some(path) = trimmed.strip_prefix("unix://") {
        let ep = TargetEndpoint::UnixSocket {
            path: path.to_owned(),
        };
        validate_endpoint(&ep)?;
        return Ok(ep);
    }
    let addr = if let Some(rest) = trimmed.strip_prefix("http://") {
        rest
    } else if let Some(rest) = trimmed.strip_prefix("tcp://") {
        rest
    } else if trimmed.contains("://") {
        return Err(FormaError::CapabilityDenied {
            extension: String::from("forma-inspect"),
            reason: format!("unsupported endpoint scheme in `{trimmed}`"),
        });
    } else {
        trimmed
    };
    let ep = TargetEndpoint::LoopbackHttp {
        addr: addr.to_owned(),
        token_env: token_env.or_else(|| Some(DEFAULT_TOKEN_ENV.to_owned())),
    };
    validate_endpoint(&ep)?;
    Ok(ep)
}

/// Validate endpoint safety before opening any socket (`FI-NFD2`).
///
/// - Rejects non-loopback TCP hosts (`0.0.0.0`, LAN IPs, arbitrary hostnames).
/// - Rejects Unix sockets that are symlinks, non-sockets, or carry group/other permission bits.
/// - Rejects control chars / null bytes in stdio commands and paths.
///
/// # Errors
/// Returns [`FormaError::CapabilityDenied`] or [`FormaError::InvalidOperation`] on violation.
pub fn validate_endpoint(endpoint: &TargetEndpoint) -> Result<(), FormaError> {
    match endpoint {
        TargetEndpoint::LoopbackHttp { addr, token_env } => {
            validate_loopback_addr(addr)?;
            if let Some(var) = token_env
                && (var.trim().is_empty() || var.bytes().any(|b| b.is_ascii_control() || b == b' '))
            {
                return Err(FormaError::InvalidOperation {
                    reason: String::from("token_env must be a valid environment variable name"),
                });
            }
            Ok(())
        }
        TargetEndpoint::UnixSocket { path } => {
            if path.trim().is_empty() || path.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n') {
                return Err(FormaError::InvalidOperation {
                    reason: String::from("unix socket path is empty or contains invalid bytes"),
                });
            }
            let p = Path::new(path);
            if p.exists() || p.is_symlink() {
                validate_unix_mode_0600(p)?;
            }
            Ok(())
        }
        TargetEndpoint::StdioCommand { program, args } => {
            if program.trim().is_empty()
                || program.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n')
            {
                return Err(FormaError::InvalidOperation {
                    reason: String::from("stdio program path is empty or invalid"),
                });
            }
            if args
                .iter()
                .any(|a| a.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n'))
            {
                return Err(FormaError::InvalidOperation {
                    reason: String::from("stdio argument contains control characters"),
                });
            }
            Ok(())
        }
        TargetEndpoint::SelfLoopback => Ok(()),
    }
}

#[cfg(all(unix, feature = "mcp"))]
fn validate_unix_mode_0600(path: &Path) -> Result<(), FormaError> {
    forma_ax::validate_unix_socket_mode(path)
}

#[cfg(all(unix, not(feature = "mcp")))]
fn validate_unix_mode_0600(path: &Path) -> Result<(), FormaError> {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};

    let meta = std::fs::symlink_metadata(path).map_err(|err| FormaError::InvalidOperation {
        reason: format!("stat unix socket {} failed: {err}", path.display()),
    })?;
    let file_type = meta.file_type();
    if file_type.is_symlink() || !file_type.is_socket() {
        return Err(FormaError::CapabilityDenied {
            extension: String::from("forma-inspect"),
            reason: format!("unix socket {} is not a non-symlink socket", path.display()),
        });
    }
    let mode = meta.permissions().mode();
    if mode & 0o077 != 0 {
        return Err(FormaError::CapabilityDenied {
            extension: String::from("forma-inspect"),
            reason: format!(
                "unix socket {} has unsafe mode {mode:#o}; expected 0600",
                path.display()
            ),
        });
    }
    Ok(())
}

#[cfg(not(unix))]
fn validate_unix_mode_0600(_path: &Path) -> Result<(), FormaError> {
    Err(FormaError::CapabilityDenied {
        extension: String::from("forma-inspect"),
        reason: String::from("unix domain sockets are not supported on this platform"),
    })
}

/// Read a Bearer token strictly from an environment variable (never logged or persisted).
#[must_use]
pub fn read_bearer_token(token_env: Option<&str>) -> Option<String> {
    let var = token_env?;
    let value = std::env::var(var).ok()?;
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Build an HTTP/1.1 `POST /mcp` request honoring [`MAX_PROTOCOL_LINE_BYTES`].
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `body` exceeds the line limit or `host` has CRLF.
pub fn build_http_mcp_request(
    host_header: &str,
    token: Option<&str>,
    body: &str,
) -> Result<String, FormaError> {
    if body.len() > MAX_PROTOCOL_LINE_BYTES {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "MCP request exceeds {MAX_PROTOCOL_LINE_BYTES} byte limit ({} bytes)",
                body.len()
            ),
        });
    }
    if host_header.bytes().any(|b| b == b'\r' || b == b'\n') {
        return Err(FormaError::InvalidOperation {
            reason: String::from("HTTP Host header contains CRLF"),
        });
    }
    let mut req = format!(
        "POST /mcp HTTP/1.1\r\nHost: {host_header}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(tok) = token
        && !tok.bytes().any(|b| b == b'\r' || b == b'\n')
    {
        req.push_str(&format!("Authorization: Bearer {tok}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    Ok(req)
}

/// Parse an HTTP/1.1 response body and extract the JSON-RPC 2.0 `result` text or error.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] for oversized/malformed responses or HTTP/RPC errors.
pub fn parse_jsonrpc_response(raw: &str) -> Result<String, FormaError> {
    if raw.len() > MAX_PROTOCOL_LINE_BYTES + 16 * 1024 {
        return Err(FormaError::InvalidOperation {
            reason: String::from("MCP reply exceeds maximum allowed size"),
        });
    }
    let body = if let Some((headers, rest)) = raw.split_once("\r\n\r\n") {
        let status_line = headers.lines().next().unwrap_or_default();
        if !status_line.contains(" 200 ") && !status_line.ends_with(" 200") {
            return Err(FormaError::InvalidOperation {
                reason: format!("HTTP MCP call failed: {status_line}"),
            });
        }
        rest
    } else {
        raw
    };
    let value: Value =
        serde_json::from_str(body.trim()).map_err(|err| FormaError::InvalidOperation {
            reason: format!("invalid JSON-RPC response: {err}"),
        })?;
    if let Some(err) = value.get("error") {
        return Err(FormaError::InvalidOperation {
            reason: format!("MCP error: {err}"),
        });
    }
    let result = value.get("result").cloned().unwrap_or(value);
    Ok(result.to_string())
}

/// Lightweight loopback HTTP / `0600` Unix socket MCP client (`FI-FD1`).
#[derive(Clone, Debug, Default)]
pub struct LoopbackMcpClient {
    endpoint: Option<TargetEndpoint>,
    initialized: bool,
    next_id: u64,
}

impl LoopbackMcpClient {
    /// Create a disconnected client.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            endpoint: None,
            initialized: false,
            next_id: 1,
        }
    }

    fn ensure_initialized(&mut self) -> Result<(), FormaError> {
        if self.initialized {
            return Ok(());
        }
        if matches!(
            self.endpoint,
            Some(TargetEndpoint::LoopbackHttp { .. } | TargetEndpoint::UnixSocket { .. })
        ) {
            let _ = self.send_jsonrpc(
                "initialize",
                json!({
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": {
                        "name": "forma-inspect",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                }),
            )?;
        }
        self.initialized = true;
        Ok(())
    }

    fn send_jsonrpc(&mut self, method: &str, params: Value) -> Result<String, FormaError> {
        let Some(endpoint) = self.endpoint.clone() else {
            return Err(FormaError::InvalidOperation {
                reason: String::from("inspect client is not connected"),
            });
        };
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        })
        .to_string();

        match endpoint {
            TargetEndpoint::LoopbackHttp { addr, token_env } => {
                validate_loopback_addr(&addr)?;
                let socket_addr: SocketAddr = resolve_loopback_socket(&addr)?;
                let token = read_bearer_token(token_env.as_deref());
                let raw_req = build_http_mcp_request(&addr, token.as_deref(), &payload)?;
                let mut stream = TcpStream::connect_timeout(&socket_addr, CONNECT_TIMEOUT)
                    .map_err(|err| FormaError::InvalidOperation {
                        reason: format!("connect {addr} failed: {err}"),
                    })?;
                let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
                let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
                stream.write_all(raw_req.as_bytes()).map_err(|err| {
                    FormaError::InvalidOperation {
                        reason: format!("write to {addr} failed: {err}"),
                    }
                })?;
                let mut buf = Vec::new();
                stream
                    .take((MAX_PROTOCOL_LINE_BYTES + 16 * 1024 + 1) as u64)
                    .read_to_end(&mut buf)
                    .map_err(|err| FormaError::InvalidOperation {
                        reason: format!("read from {addr} failed: {err}"),
                    })?;
                let text = std::str::from_utf8(&buf).map_err(|_| FormaError::InvalidOperation {
                    reason: String::from("MCP reply was not valid UTF-8"),
                })?;
                parse_jsonrpc_response(text)
            }
            #[cfg(unix)]
            TargetEndpoint::UnixSocket { path } => {
                let p = Path::new(&path);
                validate_unix_mode_0600(p)?;
                let token = read_bearer_token(Some(DEFAULT_TOKEN_ENV));
                let raw_req = build_http_mcp_request("127.0.0.1", token.as_deref(), &payload)?;
                let mut stream = std::os::unix::net::UnixStream::connect(p).map_err(|err| {
                    FormaError::InvalidOperation {
                        reason: format!("connect unix://{path} failed: {err}"),
                    }
                })?;
                let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
                let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
                stream.write_all(raw_req.as_bytes()).map_err(|err| {
                    FormaError::InvalidOperation {
                        reason: format!("write unix://{path} failed: {err}"),
                    }
                })?;
                let mut buf = Vec::new();
                stream
                    .take((MAX_PROTOCOL_LINE_BYTES + 16 * 1024 + 1) as u64)
                    .read_to_end(&mut buf)
                    .map_err(|err| FormaError::InvalidOperation {
                        reason: format!("read unix://{path} failed: {err}"),
                    })?;
                let text = std::str::from_utf8(&buf).map_err(|_| FormaError::InvalidOperation {
                    reason: String::from("MCP reply was not valid UTF-8"),
                })?;
                parse_jsonrpc_response(text)
            }
            #[cfg(not(unix))]
            TargetEndpoint::UnixSocket { .. } => Err(FormaError::CapabilityDenied {
                extension: String::from("forma-inspect"),
                reason: String::from("unix sockets unsupported on this platform"),
            }),
            TargetEndpoint::StdioCommand { .. } => Err(FormaError::CapabilityDenied {
                extension: String::from("forma-inspect"),
                reason: String::from("stdio driver requires external process session"),
            }),
            TargetEndpoint::SelfLoopback => Ok(json!({
                "boundary": UI_STATE_BOUNDARY,
                "protocol_version": ATTACH_PROTOCOL_VERSION,
                "note": "use SelfAxHost in-process bridge for self://live-ax",
            })
            .to_string()),
        }
    }
}

fn resolve_loopback_socket(addr: &str) -> Result<SocketAddr, FormaError> {
    if let Ok(parsed) = addr.parse::<SocketAddr>() {
        if !parsed.ip().is_loopback() {
            return Err(FormaError::CapabilityDenied {
                extension: String::from("forma-inspect"),
                reason: format!("non-loopback IP rejected: {}", parsed.ip()),
            });
        }
        return Ok(parsed);
    }
    if let Some(port_str) = addr
        .strip_prefix("localhost:")
        .or_else(|| addr.strip_prefix("LOCALHOST:"))
    {
        let port: u16 = port_str.parse().map_err(|_| FormaError::InvalidOperation {
            reason: format!("invalid localhost port in `{addr}`"),
        })?;
        return Ok(SocketAddr::from(([127, 0, 0, 1], port)));
    }
    Err(FormaError::CapabilityDenied {
        extension: String::from("forma-inspect"),
        reason: format!("refusing non-loopback address `{addr}`"),
    })
}

impl InspectClient for LoopbackMcpClient {
    fn connect(&mut self, endpoint: &TargetEndpoint) -> Result<(), FormaError> {
        validate_endpoint(endpoint)?;
        self.endpoint = Some(endpoint.clone());
        self.initialized = false;
        Ok(())
    }

    fn inspect_tree(&mut self) -> Result<String, FormaError> {
        self.call_tool("forma/inspect_tree", "{}")
    }

    fn audit_ergonomics(&mut self) -> Result<Vec<ErgonomicIssue>, FormaError> {
        let raw = self.call_tool("forma/audit_ergonomics", "{}")?;
        let parsed: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        let list = parsed
            .get("violations")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(list
            .into_iter()
            .map(|item| {
                let node_index = item
                    .get("node")
                    .and_then(|n| n.get("index"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as u32;
                ErgonomicIssue {
                    invariant: item
                        .get("invariant")
                        .and_then(Value::as_str)
                        .unwrap_or("EI-?")
                        .to_owned(),
                    node_eid: format!("@n{node_index}"),
                    node_index,
                    message: item
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    severity: String::from("warn"),
                }
            })
            .collect())
    }

    fn query_telemetry(&mut self) -> Result<(f32, f32), FormaError> {
        let raw = self.call_tool("forma/query_telemetry", "{}")?;
        let parsed: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        let frame_ms = parsed
            .get("frame_ms")
            .and_then(Value::as_f64)
            .unwrap_or(0.0) as f32;
        let rss_mb = parsed.get("rss_mb").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        Ok((frame_ms, rss_mb))
    }

    fn call_tool(&mut self, tool: &str, args_json: &str) -> Result<String, FormaError> {
        self.ensure_initialized()?;
        let arguments: Value =
            serde_json::from_str(args_json).map_err(|err| FormaError::InvalidOperation {
                reason: format!("invalid tool arguments JSON: {err}"),
            })?;
        self.send_jsonrpc(
            "tools/call",
            json!({
                "name": tool,
                "arguments": arguments,
            }),
        )
    }

    fn disconnect(&mut self) {
        self.endpoint = None;
        self.initialized = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_rejects_non_loopback_hosts_and_bad_schemes() {
        assert!(parse_endpoint_uri("http://example.com:8080", None).is_err());
        assert!(parse_endpoint_uri("tcp://10.0.0.5:9000", None).is_err());
        assert!(parse_endpoint_uri("0.0.0.0:9000", None).is_err());
        assert!(parse_endpoint_uri("ftp://127.0.0.1:21", None).is_err());
        assert!(parse_endpoint_uri("http://127.0.0.1:9000", None).is_ok());
        assert!(parse_endpoint_uri("self", None).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn transport_rejects_regular_file_or_symlink_as_unix_socket() {
        let tmp =
            std::env::temp_dir().join(format!("forma-inspect-sock-test-{}", std::process::id()));
        let _ = std::fs::write(&tmp, b"not a socket");
        let res = validate_endpoint(&TargetEndpoint::UnixSocket {
            path: tmp.to_string_lossy().into_owned(),
        });
        let _ = std::fs::remove_file(&tmp);
        assert!(res.is_err());
    }
}
