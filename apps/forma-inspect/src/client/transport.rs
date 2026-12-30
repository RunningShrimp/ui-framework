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
            token_env: token_env.or_else(|| Some(DEFAULT_TOKEN_ENV.to_owned())),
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
        TargetEndpoint::UnixSocket { path, token_env } => {
            if path.trim().is_empty()
                || !path.starts_with('/')
                || path.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n')
            {
                return Err(FormaError::InvalidOperation {
                    reason: String::from(
                        "unix socket path must be an absolute path without control bytes",
                    ),
                });
            }
            if let Some(var) = token_env
                && (var.trim().is_empty() || var.bytes().any(|b| b.is_ascii_control() || b == b' '))
            {
                return Err(FormaError::InvalidOperation {
                    reason: String::from("token_env must be a valid environment variable name"),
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
    if let Some(tok) = token {
        if tok.bytes().any(|b| b == b'\r' || b == b'\n') {
            return Err(FormaError::InvalidOperation {
                reason: String::from("Bearer token contains CR/LF characters"),
            });
        }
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
        if status_line.split_whitespace().nth(1) != Some("200") {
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
            TargetEndpoint::UnixSocket { path, token_env } => {
                let p = Path::new(&path);
                validate_unix_mode_0600(p)?;
                let token = read_bearer_token(token_env.as_deref().or(Some(DEFAULT_TOKEN_ENV)));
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
        parse_audit_ergonomics_reply(&raw)
    }

    fn query_telemetry(&mut self) -> Result<(f32, f32), FormaError> {
        let raw = self.call_tool("forma/query_telemetry", "{}")?;
        parse_telemetry_reply(&raw)
    }

    fn query_profiler(
        &mut self,
    ) -> Result<(forma_runtime::ProfilerSnapshot, u64, String), FormaError> {
        let raw = self.call_tool("forma/query_telemetry", "{}")?;
        parse_profiler_reply(&raw)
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

/// Unwrap JSON embedded inside an MCP `tools/call` `content[0].text` block.
///
/// Matches `crates/forma-cli/src/attach.rs::unwrap_tool_json`, failing closed when missing or
/// non-JSON (since Wave A `d51de50`, upstream `crates/forma-ax/src/transport.rs` serializes
/// structured `PayloadValue::Map` via `payload_to_json(output)` when `untrusted_text` is absent,
/// while `forma-inspect` parsers still fail closed against malformed or legacy `"ok"` replies).
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `raw` is not valid JSON or lacks a JSON payload.
pub fn unwrap_tool_json(raw: &str) -> Result<Value, FormaError> {
    let result: Value =
        serde_json::from_str(raw.trim()).map_err(|err| FormaError::InvalidOperation {
            reason: format!("invalid MCP tool reply JSON: {err}"),
        })?;
    if let Some(text) = result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
    {
        return serde_json::from_str::<Value>(text).map_err(|err| FormaError::InvalidOperation {
            reason: format!("MCP tool content[0].text is not valid JSON (`{text}`): {err}"),
        });
    }
    Ok(result)
}

/// Parse a `forma/audit_ergonomics` reply strictly (never fails open to zero violations).
///
/// Accepts `violations` either as a JSON array or as a stringified JSON array (the wire shape
/// emitted by `forma-ax::use_cases::query::audit_ergonomics`).
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `violations` is missing, malformed, or lacks
/// required item fields (`invariant`, `node.index`, `message`).
pub fn parse_audit_ergonomics_reply(raw: &str) -> Result<Vec<ErgonomicIssue>, FormaError> {
    let parsed = unwrap_tool_json(raw)?;
    let owned_list;
    let list: &[Value] = match parsed.get("violations") {
        Some(Value::Array(items)) => items.as_slice(),
        Some(Value::String(encoded)) => {
            owned_list = serde_json::from_str::<Vec<Value>>(encoded).map_err(|err| {
                FormaError::InvalidOperation {
                    reason: format!(
                        "audit_ergonomics reply `violations` string is not a JSON array: {err}"
                    ),
                }
            })?;
            owned_list.as_slice()
        }
        _ => {
            return Err(FormaError::InvalidOperation {
                reason: String::from(
                    "audit_ergonomics reply missing `violations` array or stringified array",
                ),
            });
        }
    };
    let mut out = Vec::with_capacity(list.len());
    for item in list {
        let invariant = item
            .get("invariant")
            .and_then(Value::as_str)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: String::from("audit_ergonomics violation missing `invariant`"),
            })?;
        let node_index_u64 = item
            .get("node")
            .and_then(|n| n.get("index"))
            .and_then(Value::as_u64)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: String::from("audit_ergonomics violation missing `node.index`"),
            })?;
        let node_index =
            u32::try_from(node_index_u64).map_err(|_| FormaError::InvalidOperation {
                reason: format!(
                    "audit_ergonomics violation `node.index` out of range: {node_index_u64}"
                ),
            })?;
        let message = item.get("message").and_then(Value::as_str).ok_or_else(|| {
            FormaError::InvalidOperation {
                reason: String::from("audit_ergonomics violation missing `message`"),
            }
        })?;
        out.push(ErgonomicIssue {
            invariant: invariant.to_owned(),
            node_eid: format!("@n{node_index}"),
            node_index,
            message: message.to_owned(),
            severity: String::from("warn"),
        });
    }
    Ok(out)
}

fn finite_non_neg_f32(value: f64, label: &str) -> Result<f32, FormaError> {
    if !value.is_finite() || value < 0.0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("query_telemetry `{label}` must be finite and non-negative"),
        });
    }
    let narrowed = value as f32;
    if !narrowed.is_finite() || narrowed < 0.0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("query_telemetry `{label}` overflowed finite f32 range"),
        });
    }
    Ok(narrowed)
}

/// Parse a `forma/query_telemetry` reply strictly (never fails open to `(0.0, 0.0)`).
///
/// Accepts both direct `{ frame_ms, rss_mb }` replies and the `forma-ax::query_telemetry` wire
/// shape (`frame_ns.{last|mean}` in nanoseconds and `rss_bytes`, allowing `rss_bytes: null` only
/// when `rss_supported` is explicitly `false`).
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if timing or RSS fields are missing, invalid, negative,
/// or non-finite.
pub fn parse_telemetry_reply(raw: &str) -> Result<(f32, f32), FormaError> {
    let parsed = unwrap_tool_json(raw)?;
    let frame_ms = if let Some(raw_ms) = parsed.get("frame_ms") {
        let ms = raw_ms
            .as_f64()
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: String::from("query_telemetry reply has non-numeric `frame_ms`"),
            })?;
        finite_non_neg_f32(ms, "frame_ms")?
    } else if let Some(frame_ns) = parsed.get("frame_ns").and_then(Value::as_object) {
        let ns_value = match frame_ns.get("last") {
            Some(v) if !v.is_null() => Some(v),
            _ => frame_ns.get("mean").filter(|v| !v.is_null()),
        };
        let ns = ns_value
            .and_then(Value::as_f64)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: String::from(
                    "query_telemetry reply `frame_ns` missing numeric `last` or `mean`",
                ),
            })?;
        if !ns.is_finite() || ns < 0.0 {
            return Err(FormaError::InvalidOperation {
                reason: String::from("query_telemetry `frame_ns` must be finite and non-negative"),
            });
        }
        finite_non_neg_f32(ns / 1_000_000.0, "frame_ns")?
    } else {
        return Err(FormaError::InvalidOperation {
            reason: String::from("query_telemetry reply missing numeric `frame_ms` or `frame_ns`"),
        });
    };

    let rss_mb = if let Some(raw_mb) = parsed.get("rss_mb") {
        let mb = raw_mb
            .as_f64()
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: String::from("query_telemetry reply has non-numeric `rss_mb`"),
            })?;
        finite_non_neg_f32(mb, "rss_mb")?
    } else if let Some(raw_bytes) = parsed.get("rss_bytes") {
        if raw_bytes.is_null() {
            if parsed.get("rss_supported").and_then(Value::as_bool) == Some(false) {
                0.0
            } else {
                return Err(FormaError::InvalidOperation {
                    reason: String::from(
                        "query_telemetry reply has null `rss_bytes` without `rss_supported: false`",
                    ),
                });
            }
        } else {
            let bytes = raw_bytes
                .as_f64()
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: String::from("query_telemetry reply has non-numeric `rss_bytes`"),
                })?;
            if !bytes.is_finite() || bytes < 0.0 {
                return Err(FormaError::InvalidOperation {
                    reason: String::from(
                        "query_telemetry `rss_bytes` must be finite and non-negative",
                    ),
                });
            }
            finite_non_neg_f32(bytes / (1024.0 * 1024.0), "rss_bytes")?
        }
    } else {
        return Err(FormaError::InvalidOperation {
            reason: String::from("query_telemetry reply missing numeric `rss_mb` or `rss_bytes`"),
        });
    };
    Ok((frame_ms, rss_mb))
}

fn non_neg_u64_field(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    ctx: &str,
) -> Result<u64, FormaError> {
    let raw = obj.get(key).ok_or_else(|| FormaError::InvalidOperation {
        reason: format!("query_telemetry `{ctx}` missing `{key}`"),
    })?;
    if let Some(n) = raw.as_u64() {
        return Ok(n);
    }
    let f = raw.as_f64().ok_or_else(|| FormaError::InvalidOperation {
        reason: format!("query_telemetry `{ctx}.{key}` must be a non-negative integer"),
    })?;
    if !f.is_finite() || f < 0.0 || f.fract() != 0.0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("query_telemetry `{ctx}.{key}` must be a non-negative integer"),
        });
    }
    if f >= u64::MAX as f64 {
        return Err(FormaError::InvalidOperation {
            reason: format!("query_telemetry `{ctx}.{key}` exceeds u64 range"),
        });
    }
    Ok(f as u64)
}

fn non_neg_u32_field(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    ctx: &str,
) -> Result<u32, FormaError> {
    let n = non_neg_u64_field(obj, key, ctx)?;
    u32::try_from(n).map_err(|_| FormaError::InvalidOperation {
        reason: format!("query_telemetry `{ctx}.{key}` exceeds u32 range"),
    })
}

/// Parse `profiler` (`reactive_eval_count`, `reactive_duration_us`, `render_batches`,
/// `draw_calls`) and `memory` (`gpu_bytes`, `backend`) from a `forma/query_telemetry` reply.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `gpu_bytes` is `null`/negative/non-integer,
/// `backend` is missing/empty, or any profiler counter is missing/invalid.
pub fn parse_profiler_reply(
    raw: &str,
) -> Result<(forma_runtime::ProfilerSnapshot, u64, String), FormaError> {
    let parsed = unwrap_tool_json(raw)?;
    let memory = parsed
        .get("memory")
        .and_then(Value::as_object)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: String::from("query_telemetry reply missing `memory` object"),
        })?;
    let gpu_bytes = non_neg_u64_field(memory, "gpu_bytes", "memory")?;
    let backend = memory
        .get("backend")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: String::from("query_telemetry `memory.backend` must be a non-empty string"),
        })?
        .to_owned();
    let profiler = parsed
        .get("profiler")
        .and_then(Value::as_object)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: String::from("query_telemetry reply missing `profiler` object"),
        })?;
    let snapshot = forma_runtime::ProfilerSnapshot {
        reactive_eval_count: non_neg_u64_field(profiler, "reactive_eval_count", "profiler")?,
        reactive_duration_us: non_neg_u64_field(profiler, "reactive_duration_us", "profiler")?,
        render_batches: non_neg_u32_field(profiler, "render_batches", "profiler")?,
        draw_calls: non_neg_u32_field(profiler, "draw_calls", "profiler")?,
    };
    Ok((snapshot, gpu_bytes, backend))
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
        assert!(parse_endpoint_uri("unix://relative/socket.sock", None).is_err());
        assert!(parse_endpoint_uri("http://127.0.0.1:9000", None).is_ok());
        assert!(parse_endpoint_uri("self", None).is_ok());
    }

    #[test]
    fn fail_closed_tool_parsers_reject_ok_text_and_missing_fields() {
        let ok_stub = r#"{"content":[{"type":"text","text":"ok"}]}"#;
        assert!(parse_audit_ergonomics_reply(ok_stub).is_err());
        assert!(parse_telemetry_reply(ok_stub).is_err());
        assert!(parse_audit_ergonomics_reply("{}").is_err());
        assert!(parse_telemetry_reply(r#"{"frame_ms":1.5}"#).is_err());

        let wrapped_audit = r#"{"content":[{"type":"text","text":"{\"violations\":[{\"invariant\":\"EI-01\",\"node\":{\"index\":7},\"message\":\"too small\"}]}"}]}"#;
        let Ok(issues) = parse_audit_ergonomics_reply(wrapped_audit) else {
            panic!("expected wrapped audit reply to parse");
        };
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].invariant, "EI-01");
        assert_eq!(issues[0].node_index, 7);

        let wrapped_tel =
            r#"{"content":[{"type":"text","text":"{\"frame_ms\":2.4,\"rss_mb\":19.5}"}]}"#;
        assert_eq!(parse_telemetry_reply(wrapped_tel).ok(), Some((2.4, 19.5)));
    }

    #[test]
    fn audit_parser_accepts_stringified_violations_and_rejects_malformed_shapes() {
        let wire_audit = r#"{"content":[{"type":"text","text":"{\"checked\":4,\"violations\":\"[{\\\"invariant\\\":\\\"EI-01\\\",\\\"node\\\":{\\\"index\\\":9,\\\"generation\\\":0},\\\"message\\\":\\\"target too small\\\"}]\"}"}]}"#;
        let Ok(issues) = parse_audit_ergonomics_reply(wire_audit) else {
            panic!("expected stringified violations array to parse");
        };
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].invariant, "EI-01");
        assert_eq!(issues[0].node_index, 9);
        assert_eq!(issues[0].message, "target too small");

        let empty_wire =
            r#"{"content":[{"type":"text","text":"{\"checked\":2,\"violations\":\"[]\"}"}]}"#;
        assert_eq!(parse_audit_ergonomics_reply(empty_wire).ok(), Some(vec![]));

        let invalid_json_str =
            r#"{"content":[{"type":"text","text":"{\"violations\":\"[broken\"}"}]}"#;
        assert!(parse_audit_ergonomics_reply(invalid_json_str).is_err());

        let object_str = r#"{"content":[{"type":"text","text":"{\"violations\":\"{}\"}"}]}"#;
        assert!(parse_audit_ergonomics_reply(object_str).is_err());

        let missing_fields = r#"{"content":[{"type":"text","text":"{\"violations\":\"[{\\\"invariant\\\":\\\"EI-01\\\"}]\"}"}]}"#;
        assert!(parse_audit_ergonomics_reply(missing_fields).is_err());
    }

    #[test]
    fn telemetry_parser_accepts_forma_ax_wire_shape_and_fails_closed() {
        let wire_with_rss = r#"{"content":[{"type":"text","text":"{\"frame_ns\":{\"last\":2500000,\"mean\":1500000},\"rss_bytes\":2097152,\"rss_supported\":true}"}]}"#;
        assert_eq!(parse_telemetry_reply(wire_with_rss).ok(), Some((2.5, 2.0)));

        let wire_mean_fallback = r#"{"content":[{"type":"text","text":"{\"frame_ns\":{\"mean\":1250000},\"rss_bytes\":0,\"rss_supported\":true}"}]}"#;
        assert_eq!(
            parse_telemetry_reply(wire_mean_fallback).ok(),
            Some((1.25, 0.0))
        );

        let wire_rss_unsupported = r#"{"content":[{"type":"text","text":"{\"frame_ns\":{\"last\":0},\"rss_bytes\":null,\"rss_supported\":false}"}]}"#;
        assert_eq!(
            parse_telemetry_reply(wire_rss_unsupported).ok(),
            Some((0.0, 0.0))
        );

        let null_rss_supported_true = r#"{"content":[{"type":"text","text":"{\"frame_ns\":{\"last\":1000000},\"rss_bytes\":null,\"rss_supported\":true}"}]}"#;
        assert!(parse_telemetry_reply(null_rss_supported_true).is_err());

        let null_rss_flag_omitted = r#"{"content":[{"type":"text","text":"{\"frame_ns\":{\"last\":1000000},\"rss_bytes\":null}"}]}"#;
        assert!(parse_telemetry_reply(null_rss_flag_omitted).is_err());

        let negative_frame = r#"{"frame_ms":-0.5,"rss_mb":1.0}"#;
        assert!(parse_telemetry_reply(negative_frame).is_err());

        let negative_ns = r#"{"frame_ns":{"last":-100.0},"rss_bytes":null,"rss_supported":false}"#;
        assert!(parse_telemetry_reply(negative_ns).is_err());

        let overflow_f32 = r#"{"frame_ms":1e40,"rss_mb":1.0}"#;
        assert!(parse_telemetry_reply(overflow_f32).is_err());
    }

    #[test]
    fn parse_profiler_reply_accepts_valid_and_fails_closed_on_invalid_fields() {
        let valid = r#"{"memory":{"gpu_bytes":0,"backend":"cpu"},"profiler":{"reactive_eval_count":4,"reactive_duration_us":12,"render_batches":3,"draw_calls":9}}"#;
        let Ok((prof, gpu, backend)) = parse_profiler_reply(valid) else {
            panic!("expected valid profiler reply to parse");
        };
        assert_eq!(gpu, 0);
        assert_eq!(backend, "cpu");
        assert_eq!(
            prof,
            forma_runtime::ProfilerSnapshot {
                reactive_eval_count: 4,
                reactive_duration_us: 12,
                render_batches: 3,
                draw_calls: 9,
            }
        );

        let wrapped = r#"{"content":[{"type":"text","text":"{\"memory\":{\"gpu_bytes\":1024,\"backend\":\"wgpu_gpu\"},\"profiler\":{\"reactive_eval_count\":1,\"reactive_duration_us\":2,\"render_batches\":3,\"draw_calls\":4}}"}]}"#;
        let Ok((w_prof, w_gpu, w_backend)) = parse_profiler_reply(wrapped) else {
            panic!("expected wrapped profiler reply to parse");
        };
        assert_eq!(w_gpu, 1024);
        assert_eq!(w_backend, "wgpu_gpu");
        assert_eq!(w_prof.draw_calls, 4);

        let invalid_cases = [
            // Missing memory / profiler objects
            r#"{"profiler":{"reactive_eval_count":0,"reactive_duration_us":0,"render_batches":0,"draw_calls":0}}"#,
            r#"{"memory":{"gpu_bytes":0,"backend":"cpu"}}"#,
            // Invalid gpu_bytes: null, negative, non-integer, >= u64::MAX (float/overflow)
            r#"{"memory":{"gpu_bytes":null,"backend":"cpu"},"profiler":{"reactive_eval_count":0,"reactive_duration_us":0,"render_batches":0,"draw_calls":0}}"#,
            r#"{"memory":{"gpu_bytes":-1,"backend":"cpu"},"profiler":{"reactive_eval_count":0,"reactive_duration_us":0,"render_batches":0,"draw_calls":0}}"#,
            r#"{"memory":{"gpu_bytes":1.5,"backend":"cpu"},"profiler":{"reactive_eval_count":0,"reactive_duration_us":0,"render_batches":0,"draw_calls":0}}"#,
            r#"{"memory":{"gpu_bytes":18446744073709551615.0,"backend":"cpu"},"profiler":{"reactive_eval_count":0,"reactive_duration_us":0,"render_batches":0,"draw_calls":0}}"#,
            r#"{"memory":{"gpu_bytes":1e20,"backend":"cpu"},"profiler":{"reactive_eval_count":0,"reactive_duration_us":0,"render_batches":0,"draw_calls":0}}"#,
            r#"{"memory":{"gpu_bytes":18446744073709551616,"backend":"cpu"},"profiler":{"reactive_eval_count":0,"reactive_duration_us":0,"render_batches":0,"draw_calls":0}}"#,
            // Missing / empty / whitespace backend
            r#"{"memory":{"gpu_bytes":0},"profiler":{"reactive_eval_count":0,"reactive_duration_us":0,"render_batches":0,"draw_calls":0}}"#,
            r#"{"memory":{"gpu_bytes":0,"backend":""},"profiler":{"reactive_eval_count":0,"reactive_duration_us":0,"render_batches":0,"draw_calls":0}}"#,
            r#"{"memory":{"gpu_bytes":0,"backend":"   "},"profiler":{"reactive_eval_count":0,"reactive_duration_us":0,"render_batches":0,"draw_calls":0}}"#,
            // Missing each profiler counter
            r#"{"memory":{"gpu_bytes":0,"backend":"cpu"},"profiler":{"reactive_duration_us":0,"render_batches":0,"draw_calls":0}}"#,
            r#"{"memory":{"gpu_bytes":0,"backend":"cpu"},"profiler":{"reactive_eval_count":0,"render_batches":0,"draw_calls":0}}"#,
            r#"{"memory":{"gpu_bytes":0,"backend":"cpu"},"profiler":{"reactive_eval_count":0,"reactive_duration_us":0,"draw_calls":0}}"#,
            r#"{"memory":{"gpu_bytes":0,"backend":"cpu"},"profiler":{"reactive_eval_count":0,"reactive_duration_us":0,"render_batches":0}}"#,
            // u32 overflow on render_batches / draw_calls + negative/non-integer counters
            r#"{"memory":{"gpu_bytes":0,"backend":"cpu"},"profiler":{"reactive_eval_count":0,"reactive_duration_us":0,"render_batches":4294967296,"draw_calls":0}}"#,
            r#"{"memory":{"gpu_bytes":0,"backend":"cpu"},"profiler":{"reactive_eval_count":0,"reactive_duration_us":0,"render_batches":0,"draw_calls":4294967296}}"#,
            r#"{"memory":{"gpu_bytes":0,"backend":"cpu"},"profiler":{"reactive_eval_count":2.5,"reactive_duration_us":0,"render_batches":0,"draw_calls":0}}"#,
            r#"{"memory":{"gpu_bytes":0,"backend":"cpu"},"profiler":{"reactive_eval_count":0,"reactive_duration_us":-1,"render_batches":0,"draw_calls":0}}"#,
        ];
        for bad in invalid_cases {
            let err = parse_profiler_reply(bad);
            assert!(
                matches!(err, Err(FormaError::InvalidOperation { .. })),
                "expected InvalidOperation for `{bad}`, got {err:?}"
            );
        }
    }

    #[test]
    fn http_builder_rejects_crlf_token_and_status_parser_requires_exact_200() {
        assert!(build_http_mcp_request("127.0.0.1:8080", Some("bad\r\ntok"), "{}").is_err());
        assert!(
            parse_jsonrpc_response("HTTP/1.1 404 Not Found\r\n\r\n{\"note\":\"200\"}").is_err()
        );
        assert!(parse_jsonrpc_response("HTTP/1.1 2000 Weird\r\n\r\n{}").is_err());
        assert!(parse_jsonrpc_response("HTTP/1.1 200 OK\r\n\r\n{\"result\":{}}").is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn transport_rejects_regular_file_or_symlink_as_unix_socket() {
        let tmp =
            std::env::temp_dir().join(format!("forma-inspect-sock-test-{}", std::process::id()));
        let link =
            std::env::temp_dir().join(format!("forma-inspect-sock-link-{}", std::process::id()));
        let _ = std::fs::remove_file(&link);
        let _ = std::fs::write(&tmp, b"not a socket");
        let _ = std::os::unix::fs::symlink(&tmp, &link);

        let file_res = validate_endpoint(&TargetEndpoint::UnixSocket {
            path: tmp.to_string_lossy().into_owned(),
            token_env: None,
        });
        let link_res = validate_endpoint(&TargetEndpoint::UnixSocket {
            path: link.to_string_lossy().into_owned(),
            token_env: None,
        });
        let _ = std::fs::remove_file(&link);
        let _ = std::fs::remove_file(&tmp);
        assert!(file_res.is_err());
        assert!(link_res.is_err());
    }
}
