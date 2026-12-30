//! JSON-RPC 2.0 传输层(MCP 等价协议面,PHASE-3 AX-M2 详设 §2/§3)。
//!
//! 本模块只做协议翻译:JSON-RPC 报文 ⇆ [`AxServer`] 的 5 工具函数面;
//! 不新增工具逻辑。传输抽象 [`AxTransport`] 一行为一个消息,stdio 实现
//! [`StdioTransport`] 供真实宿主使用,内存实现供测试。

use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};

use forma_kernel::{FormaError, RiskTier};
use forma_runtime::PayloadValue;
use serde_json::{Value, json};

use crate::governance::GovernanceGate;
use crate::journal::AuditJournal;
use crate::{AxContext, AxServer, TOOL_INVOKE_AGENT_ACTION};

/// 传输抽象:读一行 = 收一条 JSON-RPC 消息;写一行 = 回一条响应。
pub trait AxTransport {
    /// 读取一行;`Ok(None)` 表示流结束。
    fn read_line(&mut self) -> Result<Option<String>, std::io::Error>;
    /// 写出一行(不含换行符;实现负责补齐分隔符)。
    fn write_line(&mut self, line: &str) -> Result<(), std::io::Error>;
}

/// stdio 传输:标准输入/输出逐行收发。
pub struct StdioTransport<R: BufRead, W: Write> {
    reader: R,
    writer: W,
}

impl<R: BufRead, W: Write> StdioTransport<R, W> {
    /// 以给定读写端构造。
    pub fn new(reader: R, writer: W) -> Self {
        Self { reader, writer }
    }
}

impl<R: BufRead, W: Write> AxTransport for StdioTransport<R, W> {
    fn read_line(&mut self) -> Result<Option<String>, std::io::Error> {
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) => Ok(None),
            Ok(_) => Ok(Some(line)),
            Err(err) => Err(err),
        }
    }

    fn write_line(&mut self, line: &str) -> Result<(), std::io::Error> {
        self.writer.write_all(line.as_bytes())?;
        self.writer.write_all(b"\n")?;
        self.writer.flush()
    }
}

/// 内存传输:非 stdio 宿主(HTTP/WebSocket/内嵌调用)与测试的落点。
///
/// 输入行先进先出读出,输出按行累积。宿主可把一条报文 `push_line` 后调用
/// [`GovernedSession::handle_request`] 取单条响应,也可交给 `serve` 跑完整流。
#[derive(Clone, Debug, Default)]
pub struct MemoryTransport {
    input: VecDeque<String>,
    output: Vec<String>,
}

impl MemoryTransport {
    /// 空传输。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 追加一行输入。
    pub fn push_line(&mut self, line: impl Into<String>) {
        self.input.push_back(line.into());
    }

    /// 取走已写出的全部输出行。
    pub fn take_output(&mut self) -> Vec<String> {
        core::mem::take(&mut self.output)
    }

    /// 已写出的输出行(只读)。
    #[must_use]
    pub fn output(&self) -> &[String] {
        &self.output
    }
}

impl AxTransport for MemoryTransport {
    fn read_line(&mut self) -> Result<Option<String>, std::io::Error> {
        Ok(self.input.pop_front())
    }

    fn write_line(&mut self, line: &str) -> Result<(), std::io::Error> {
        self.output.push(line.to_owned());
        Ok(())
    }
}

/// JSON-RPC 错误对象。
#[derive(Clone, Debug)]
struct RpcError {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl RpcError {
    fn new(code: i64, message: impl Into<String>, data: Option<Value>) -> Self {
        Self {
            code,
            message: message.into(),
            data,
        }
    }
}

impl AxServer {
    /// 处理一行输入:请求返回一个响应对象,通知返回 `None`(详设 §2.1)。
    ///
    /// 纯函数式:解析/分发/封包一步完成,便于宿主与测试直接驱动。
    pub fn handle_line(&mut self, ctx: &mut AxContext<'_>, line: &str) -> Option<Value> {
        dispatch_json_rpc(self, ctx, line, None, |server, ctx, action| match action {
            ToolAction::Call { name, payload } => server.call(ctx, name, payload),
            ToolAction::ProfileBlocked { .. } => Ok(PayloadValue::Null),
        })
    }

    /// stdio 服务循环:逐行读取,直到流结束(详设 §3)。
    pub fn serve<T: AxTransport + ?Sized>(
        &mut self,
        ctx: &mut AxContext<'_>,
        transport: &mut T,
    ) -> Result<(), std::io::Error> {
        serve_lines(transport, |line| self.handle_line(ctx, line))
    }

    /// 处理一条消息并序列化为响应字符串(非 stdio 宿主:HTTP/WS 每请求调用一次)。
    #[must_use]
    pub fn handle_request(&mut self, ctx: &mut AxContext<'_>, line: &str) -> Option<String> {
        self.handle_line(ctx, line)
            .map(|response| serde_json::to_string(&response).unwrap_or_else(|_| "{}".to_owned()))
    }

    fn tools_list_result(&self, profile: Option<SessionProfile>) -> Value {
        let tools: Vec<Value> = self
            .tools()
            .into_iter()
            .filter(|spec| {
                profile != Some(SessionProfile::ReadOnly) || spec.risk_tier == RiskTier::ReadOnly
            })
            .map(|spec| {
                json!({
                    "name": spec.name,
                    "description": spec.description,
                    "inputSchema": id_map_to_value(&spec.input_schema),
                })
            })
            .collect();
        json!({ "tools": tools })
    }
}

enum ToolAction<'a> {
    Call {
        name: &'a str,
        payload: &'a PayloadValue,
    },
    ProfileBlocked {
        name: &'a str,
        risk: RiskTier,
        arguments: &'a Value,
    },
}

/// 唯一 JSON-RPC 2.0 主循环(`SPEC-02-R3.1`):`AxServer` 与 `GovernedSession` 共用。
fn dispatch_json_rpc<F>(
    server: &mut AxServer,
    ctx: &mut AxContext<'_>,
    line: &str,
    profile: Option<SessionProfile>,
    on_tool: F,
) -> Option<Value>
where
    F: FnOnce(
        &mut AxServer,
        &mut AxContext<'_>,
        ToolAction<'_>,
    ) -> Result<PayloadValue, FormaError>,
{
    let value: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return Some(error_envelope(Value::Null, -32700, "parse error", None)),
    };
    let Some(obj) = value.as_object() else {
        return Some(error_envelope(
            Value::Null,
            -32700,
            "parse error: message is not an object",
            None,
        ));
    };
    let id = obj.get("id").cloned().unwrap_or(Value::Null);
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Some(error_envelope(
            id,
            -32600,
            "invalid request: missing method",
            None,
        ));
    };
    if method == "notifications/initialized" {
        server.mark_initialized();
        return None;
    }
    if method.starts_with("notifications/") {
        return None;
    }
    if method != "initialize" && !server.is_initialized() {
        return Some(error_envelope(
            id,
            -32002,
            "server not initialized: send initialize first",
            None,
        ));
    }
    let params = obj.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => {
            server.mark_initialized();
            Ok(initialize_result(&params))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(server.tools_list_result(profile)),
        "tools/call" => dispatch_tools_call(server, ctx, &params, profile, on_tool),
        "resources/list" => Ok(resources_list_result(server)),
        "resources/read" => dispatch_resources_read(server, ctx, &params),
        "resources/subscribe" => dispatch_resources_subscribe(server, &params),
        "resources/unsubscribe" => dispatch_resources_unsubscribe(server, &params),
        other => Err(RpcError::new(
            -32601,
            format!("method not found: {other}"),
            None,
        )),
    };
    Some(match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(err) => error_envelope(id, err.code, err.message, err.data),
    })
}

fn dispatch_tools_call<F>(
    server: &mut AxServer,
    ctx: &mut AxContext<'_>,
    params: &Value,
    profile: Option<SessionProfile>,
    on_tool: F,
) -> Result<Value, RpcError>
where
    F: FnOnce(
        &mut AxServer,
        &mut AxContext<'_>,
        ToolAction<'_>,
    ) -> Result<PayloadValue, FormaError>,
{
    let Some(obj) = params.as_object() else {
        return Err(RpcError::new(
            -32602,
            "invalid params: object expected",
            None,
        ));
    };
    let Some(name) = obj.get("name").and_then(Value::as_str) else {
        return Err(RpcError::new(
            -32602,
            "invalid params: missing `name`",
            None,
        ));
    };
    let arguments = obj
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    let payload = crate::governance::json_to_payload(&arguments);
    if profile == Some(SessionProfile::ReadOnly) {
        let effective_risk = if name == TOOL_INVOKE_AGENT_ACTION {
            Some(crate::server::action_risk_for(ctx, &payload))
        } else {
            server
                .tools()
                .into_iter()
                .find(|spec| spec.name == name)
                .map(|spec| spec.risk_tier)
        };
        if effective_risk != Some(RiskTier::ReadOnly) {
            on_tool(
                server,
                ctx,
                ToolAction::ProfileBlocked {
                    name,
                    risk: effective_risk.unwrap_or(RiskTier::Destructive),
                    arguments: &arguments,
                },
            )
            .map_err(|err| {
                RpcError::new(
                    -32000,
                    err.to_string(),
                    Some(json!({ "forma_error": forma_error_kind(&err) })),
                )
            })?;
            return Err(RpcError::new(
                -32604,
                format!("tool blocked by session profile (readonly): {name}"),
                None,
            ));
        }
    }
    match on_tool(
        server,
        ctx,
        ToolAction::Call {
            name,
            payload: &payload,
        },
    ) {
        Ok(output) => Ok(tool_result(&output)),
        Err(err) => Err(RpcError::new(
            -32000,
            err.to_string(),
            Some(json!({ "forma_error": forma_error_kind(&err) })),
        )),
    }
}

fn serve_lines<T: AxTransport + ?Sized>(
    transport: &mut T,
    mut handle: impl FnMut(&str) -> Option<Value>,
) -> Result<(), std::io::Error> {
    while let Some(line) = transport.read_line()? {
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = handle(&line) {
            let encoded = serde_json::to_string(&response).map_err(std::io::Error::other)?;
            transport.write_line(&encoded)?;
        }
    }
    Ok(())
}

/// 会话 profile(§2.4 `forma mcp serve --profile`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionProfile {
    /// 只读:仅暴露/放行 `RiskTier::ReadOnly` 工具。
    ReadOnly,
    /// 沙箱:全部工具(语义与 `None` 等价,显式声明用)。
    Sandbox,
}

/// 治理会话(AX-M7):把 MCP 的 `tools/call` 统一路由到 [`GovernanceGate`]。
///
/// 非工具方法原样委托 [`AxServer::handle_line`];工具调用先过治理门
/// (风险登记 → 审计 → 可逆事务 → 破坏性 HITL 证明)。`HitlApprovalProof`
/// 只能由宿主侧人类入口注入,JSON-RPC 报文中不携带,也无法伪造——
/// 破坏性工具经 MCP 调用一律被拒并落审计。
///
/// `--profile readonly`(§2.4)经 [`SessionProfile::ReadOnly`] 过滤工具目录并拦截越级调用。
pub struct GovernedSession {
    server: AxServer,
    gate: GovernanceGate,
    tick_ns: u64,
    profile: Option<SessionProfile>,
    actor: String,
    session: String,
    journal: Option<Arc<Mutex<AuditJournal>>>,
    /// 下一个待密封序号(K9;审计 seq 自 0 起,故初值 0 =「一条都还没漏」)。
    journal_watermark: u64,
}

impl GovernedSession {
    /// 以给定服务器与起始时钟构造;按当前工具目录自动登记风险等级。
    #[must_use]
    pub fn new(server: AxServer, start_tick_ns: u64) -> Self {
        let mut gate = GovernanceGate::new(start_tick_ns);
        gate.register_specs(&server.tools());
        Self {
            server,
            gate,
            tick_ns: start_tick_ns,
            profile: None,
            actor: "local".to_owned(),
            session: "stdio".to_owned(),
            journal: None,
            journal_watermark: 0,
        }
    }

    /// 设置会话 profile(§2.4):`ReadOnly` 过滤工具目录并拦截越级调用。
    #[must_use]
    pub fn with_profile(mut self, profile: SessionProfile) -> Self {
        self.profile = Some(profile);
        self
    }

    /// 设置审计 actor(K9:宿主侧身份,缺省 `local`)。
    #[must_use]
    pub fn with_actor(mut self, actor: impl Into<String>) -> Self {
        self.actor = actor.into();
        self
    }

    /// 设置审计 session 标识(K9:传输通道/会话来源,缺省 `stdio`)。
    #[must_use]
    pub fn with_session_name(mut self, session: impl Into<String>) -> Self {
        self.session = session.into();
        self
    }

    /// 挂载共享审计台账(K9):`tools/call` 的审计记录按 seq 水位增量密封进
    /// 磁盘 JSONL 段(哈希链)。`Arc<Mutex<..>>` 使同一进程内多个会话共享一条链。
    #[must_use]
    pub fn with_journal(mut self, journal: Arc<Mutex<AuditJournal>>) -> Self {
        self.set_journal(journal);
        self
    }

    /// Replace the attached audit journal in place (used by `LiveAxBridge::with_journal`).
    pub(crate) fn set_journal(&mut self, journal: Arc<Mutex<AuditJournal>>) {
        self.journal = Some(journal);
    }

    /// 会话 profile(只读)。
    #[must_use]
    pub fn profile(&self) -> Option<SessionProfile> {
        self.profile
    }

    /// 底层服务器(只读)。
    #[must_use]
    pub fn server(&self) -> &AxServer {
        &self.server
    }

    /// Crate-internal mutable access for `LiveAxBridge` metadata mirrors
    /// (`last_diff_text`, `command_specs`); tool calls still flow through `GovernanceGate`.
    pub(crate) fn server_mut(&mut self) -> &mut AxServer {
        &mut self.server
    }

    /// Update the latest incremental compact semantic diff served by `forma://tree/diff`.
    pub fn set_last_diff(&mut self, diff: String) {
        self.server.set_last_diff(diff);
    }

    /// 治理门(审计/HITL 台账读取)。
    #[must_use]
    pub fn gate(&self) -> &GovernanceGate {
        &self.gate
    }

    /// 治理门可变入口(人类确认/取消审批)。
    pub fn gate_mut(&mut self) -> &mut GovernanceGate {
        &mut self.gate
    }

    /// 从传输层逐行读取并处理,直到 EOF(与 [`AxServer::serve`] 同形)。
    pub fn serve<T: AxTransport + ?Sized>(
        &mut self,
        ctx: &mut AxContext<'_>,
        transport: &mut T,
    ) -> Result<(), std::io::Error> {
        serve_lines(transport, |line| self.handle_line(ctx, line))
    }

    /// 处理一条消息并序列化为响应字符串(非 stdio 宿主入口)。
    #[must_use]
    pub fn handle_request(&mut self, ctx: &mut AxContext<'_>, line: &str) -> Option<String> {
        self.handle_line(ctx, line)
            .map(|response| serde_json::to_string(&response).unwrap_or_else(|_| "{}".to_owned()))
    }

    /// 处理一行 JSON-RPC:共用 [`dispatch_json_rpc`],`tools/call` 经治理门并密封审计台账。
    pub fn handle_line(&mut self, ctx: &mut AxContext<'_>, line: &str) -> Option<Value> {
        let profile = self.profile;
        let gate = &mut self.gate;
        let tick_ns = &mut self.tick_ns;
        let journal = self.journal.clone();
        let actor = self.actor.as_str();
        let session = self.session.as_str();
        let watermark = &mut self.journal_watermark;
        dispatch_json_rpc(
            &mut self.server,
            ctx,
            line,
            profile,
            |server, ctx, action| {
                *tick_ns = tick_ns.saturating_add(1_000_000);
                let result = match action {
                    ToolAction::Call { name, payload } => {
                        // MCP 通道不携带 HITL 证明:破坏性工具在此必然被治理门拒绝。
                        server
                            .call_governed(ctx, gate, name, payload, None, *tick_ns)
                            .map(|outcome| outcome.value)
                    }
                    ToolAction::ProfileBlocked {
                        name,
                        risk,
                        arguments,
                    } => {
                        gate.record_blocked(name, risk, arguments, *tick_ns);
                        Ok(PayloadValue::Null)
                    }
                };
                // K9:每次工具调用后密封新增审计记录(含被拒调用——审计先于响应)。
                flush_journal_inner(gate, journal.as_deref(), actor, session, watermark).map_err(
                    |error| FormaError::InvalidOperation {
                        reason: format!("audit journal write failed: {error}"),
                    },
                )?;
                result
            },
        )
    }
}

/// K9:把治理门审计记录中 seq 高于水位的新增条目密封进共享台账。
fn flush_journal_inner(
    gate: &GovernanceGate,
    journal: Option<&Mutex<AuditJournal>>,
    actor: &str,
    session: &str,
    watermark: &mut u64,
) -> Result<(), std::io::Error> {
    let pending: Vec<crate::governance::AuditRecord> = gate
        .audit()
        .records()
        .iter()
        .filter(|record| record.seq >= *watermark)
        .cloned()
        .collect();
    if pending.is_empty() {
        return Ok(());
    }
    let Some(journal) = journal else {
        return Ok(());
    };
    let mut journal = journal
        .lock()
        .map_err(|error| std::io::Error::other(format!("journal lock poisoned: {error}")))?;
    for record in pending {
        journal.append(actor, session, &record)?;
        *watermark = record.seq + 1;
    }
    Ok(())
}

/// 支持的 MCP 协议版本(新→旧;协商规则:请求方版本受支持则回显,否则用最新)。
const PROTOCOL_VERSIONS: [&str; 2] = ["2025-03-26", "2024-11-05"];

fn initialize_result(params: &Value) -> Value {
    let requested = params.get("protocolVersion").and_then(Value::as_str);
    let version = match requested {
        Some(v) if PROTOCOL_VERSIONS.contains(&v) => v,
        _ => PROTOCOL_VERSIONS[0],
    };
    json!({
        "protocolVersion": version,
        "capabilities": {
            "tools": { "listChanged": false },
            "resources": { "subscribe": true, "listChanged": false },
        },
        "serverInfo": { "name": "forma-ax", "version": env!("CARGO_PKG_VERSION") },
    })
}

fn resources_list_result(server: &AxServer) -> Value {
    let mut resources = vec![
        json!({
            "uri": "forma://tree/compact",
            "name": "Compact semantic tree",
            "description": "Live @eN compact semantic snapshot of the active FormaUI scene.",
            "mimeType": "text/plain",
        }),
        json!({
            "uri": "forma://tree/diff",
            "name": "Semantic tree diff",
            "description": "Latest incremental @eN compact semantic diff.",
            "mimeType": "text/plain",
        }),
        json!({
            "uri": "forma://commands",
            "name": "Registered commands",
            "description": "Mirrored command and tool specifications.",
            "mimeType": "application/json",
        }),
        json!({
            "uri": "forma://telemetry",
            "name": "Frame telemetry",
            "description": "Frame loop P0..P7 latency statistics and frame counter.",
            "mimeType": "application/json",
        }),
        json!({
            "uri": "forma://audit/ergonomics",
            "name": "Ergonomics audit",
            "description": "EI-01..08 invariants and APCA contrast report.",
            "mimeType": "application/json",
        }),
    ];
    for spec in server.ui_resources() {
        resources.push(json!({
            "uri": spec.uri,
            "name": spec.name,
            "description": spec.description,
            "mimeType": spec.mime_type,
        }));
    }
    json!({ "resources": resources })
}

fn dispatch_resources_read(
    server: &AxServer,
    ctx: &mut AxContext<'_>,
    params: &Value,
) -> Result<Value, RpcError> {
    let uri = params
        .get("uri")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new(-32602, "invalid params: missing `uri`", None))?;
    let (mime_type, text) = match uri {
        "forma://tree/compact" => (
            "text/plain",
            crate::render_compact(ctx.engine.ax()).render(),
        ),
        "forma://tree/diff" => ("text/plain", server.last_diff().to_owned()),
        "forma://commands" => {
            let specs: Vec<Value> = server
                .command_specs()
                .iter()
                .map(|spec| {
                    json!({
                        "name": spec.name,
                        "description": spec.description,
                        "inputSchema": id_map_to_value(&spec.input_schema),
                        "riskTier": risk_tier_name(spec.risk_tier),
                    })
                })
                .collect();
            (
                "application/json",
                serde_json::to_string(&specs).unwrap_or_else(|_| "[]".to_owned()),
            )
        }
        "forma://telemetry" => {
            let stats = ctx.engine.telemetry();
            let doc = json!({
                "frames": stats.frames(),
                "frame_last_ns": stats.frame_last_ns(),
                "frame_mean_ns": stats.frame_mean_ns(),
                "frame_max_ns": stats.frame_max_ns(),
                "frame_p99_ns": stats.frame_p99_ns(),
            });
            (
                "application/json",
                serde_json::to_string(&doc).unwrap_or_else(|_| "{}".to_owned()),
            )
        }
        "forma://audit/ergonomics" => (
            "application/json",
            crate::audit::audit(ctx.engine).to_json(),
        ),
        other => {
            if let Some(spec) = server.ui_resources().iter().find(|r| r.uri == other) {
                (spec.mime_type.as_str(), spec.payload.clone())
            } else {
                return Err(RpcError::new(
                    -32002,
                    format!("resource not found: {other}"),
                    None,
                ));
            }
        }
    };
    Ok(json!({
        "contents": [{
            "uri": uri,
            "mimeType": mime_type,
            "text": text,
            "boundary": crate::use_cases::UI_STATE_BOUNDARY,
        }]
    }))
}

fn dispatch_resources_subscribe(server: &mut AxServer, params: &Value) -> Result<Value, RpcError> {
    let uri = params
        .get("uri")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new(-32602, "invalid params: missing `uri`", None))?;
    if !server.has_resource(uri) {
        return Err(RpcError::new(
            -32002,
            format!("resource not found: {uri}"),
            None,
        ));
    }
    server
        .subscribe_resource(uri)
        .map_err(|err| RpcError::new(-32000, err.to_string(), None))?;
    Ok(json!({}))
}

fn dispatch_resources_unsubscribe(
    server: &mut AxServer,
    params: &Value,
) -> Result<Value, RpcError> {
    let uri = params
        .get("uri")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new(-32602, "invalid params: missing `uri`", None))?;
    server.unsubscribe_resource(uri);
    Ok(json!({}))
}

fn risk_tier_name(tier: RiskTier) -> &'static str {
    match tier {
        RiskTier::ReadOnly => "read_only",
        RiskTier::ReversibleMutation => "reversible_mutation",
        RiskTier::Destructive => "destructive",
    }
}

fn error_envelope(id: Value, code: i64, message: impl Into<String>, data: Option<Value>) -> Value {
    let message: String = message.into();
    let mut error = json!({ "code": code, "message": message });
    if let Some(data) = data {
        error["data"] = data;
    }
    json!({"jsonrpc": "2.0", "id": id, "error": error})
}

fn tool_result(output: &PayloadValue) -> Value {
    let content = match output {
        PayloadValue::Map(map) => match map.get("type") {
            // §2.3 族 4:视觉验证结果为 MCP image 内容块(base64 PNG),
            // 与文本结果并列透传,宿主可直接渲染。
            Some(PayloadValue::Str(kind)) if kind == "image" => {
                let data = match map.get("data") {
                    Some(PayloadValue::Str(s)) => s.clone(),
                    _ => String::new(),
                };
                let mime = match map.get("mimeType") {
                    Some(PayloadValue::Str(s)) => s.clone(),
                    _ => "image/png".into(),
                };
                let mut block = json!({ "type": "image", "data": data, "mimeType": mime });
                if let Some(PayloadValue::Str(boundary)) = map.get("boundary") {
                    block["boundary"] = Value::String(boundary.clone());
                }
                block
            }
            // Always emit the full JSON payload so `boundary` and structured metadata
            // (`node_count`, `truncated`, `bounds`, `previous`, etc.) survive on the wire.
            _ => {
                let encoded = serde_json::to_string(&crate::governance::payload_to_json(output))
                    .unwrap_or_else(|_| "{}".into());
                json!({ "type": "text", "text": encoded })
            }
        },
        other => json!({ "type": "text", "text": format!("{other:?}") }),
    };
    json!({
        "content": [content],
        "isError": false,
    })
}

fn forma_error_kind(err: &FormaError) -> String {
    // Debug 首词即变体名;不用 Display 因为那面向人类。
    let debug = format!("{err:?}");
    let first = debug.split(['(', ' ', '{']).next().unwrap_or("FormaError");
    if first.is_empty() {
        "FormaError".into()
    } else {
        first.into()
    }
}

fn id_map_to_value(input_schema: &str) -> Value {
    serde_json::from_str(input_schema).unwrap_or_else(|_| json!({ "type": "object" }))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::governance::AuditVerdict;
    use crate::{
        AgentActionDispatcher, AgentActionSpec, TOOL_CAPTURE_FRAME, TOOL_INSPECT_TREE,
        TOOL_INVOKE_AGENT_ACTION,
    };
    use forma_kernel::{InsertPos, NodeId, ReactiveGraph, RiskTier, Role};
    use forma_runtime::{FrameEngine, HitlLedger};

    fn viewport() -> forma_layout::Size<f32> {
        forma_layout::Size {
            width: 200.0,
            height: 200.0,
        }
    }

    fn sample_tree(engine: &mut FrameEngine) -> NodeId {
        let root = engine.create_node();
        let _ = engine.set_style(
            root,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(100.0),
                    height: forma_layout::Dimension::length(100.0),
                },
                ..forma_layout::Style::default()
            },
        );
        let child = engine.create_node();
        engine.insert_child(root, child, InsertPos::Append).unwrap();
        let _ = engine.set_style(
            child,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(50.0),
                    height: forma_layout::Dimension::length(50.0),
                },
                ..forma_layout::Style::default()
            },
        );
        root
    }

    struct NullActions;

    impl AgentActionDispatcher for NullActions {
        fn describe(&self, _: &str) -> Option<AgentActionSpec> {
            None
        }

        fn invoke(&mut self, _: &str, _: &PayloadValue) -> Result<PayloadValue, FormaError> {
            Ok(PayloadValue::Null)
        }
    }

    struct MockTransport {
        input: Vec<String>,
        output: Vec<String>,
    }

    impl AxTransport for MockTransport {
        fn read_line(&mut self) -> Result<Option<String>, std::io::Error> {
            if self.input.is_empty() {
                Ok(None)
            } else {
                Ok(Some(self.input.remove(0)))
            }
        }

        fn write_line(&mut self, line: &str) -> Result<(), std::io::Error> {
            self.output.push(line.to_string());
            Ok(())
        }
    }

    #[test]
    fn initialize_returns_protocol_version_and_tools_capability() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::with_initialized_session();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let resp = server
            .handle_line(
                &mut ctx,
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
            )
            .unwrap();
        assert_eq!(resp["result"]["protocolVersion"], "2024-11-05");
        assert!(resp["result"]["capabilities"]["tools"].is_object());
        assert_eq!(resp["id"], 1);
    }

    #[test]
    fn tools_list_returns_every_catalog_spec() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::with_initialized_session();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let resp = server
            .handle_line(
                &mut ctx,
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            )
            .unwrap();
        let tools = resp["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 11);
        assert!(tools.iter().any(|t| t["name"] == TOOL_INSPECT_TREE));
        assert!(tools.iter().all(|t| t["inputSchema"].is_object()));
    }

    #[test]
    fn governed_session_routes_tool_call_through_gate_and_audits() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        engine.register_ax(root, Role::Button, "OK").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut session = GovernedSession::new(AxServer::with_initialized_session(), 0);
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let req = json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": { "name": TOOL_INSPECT_TREE, "arguments": {} },
        });
        let resp = session.handle_line(&mut ctx, &req.to_string()).unwrap();
        let content = resp["result"]["content"].as_array().unwrap();
        assert!(content[0]["text"].as_str().unwrap().contains("OK"));
        let records = session.gate().audit().records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].verdict, AuditVerdict::Allowed);
        assert_eq!(records[0].tool, TOOL_INSPECT_TREE);
    }

    #[test]
    fn governed_session_rejects_destructive_tool_without_proof() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut session = GovernedSession::new(AxServer::with_initialized_session(), 0);
        session
            .gate_mut()
            .register_tool(TOOL_INSPECT_TREE, RiskTier::Destructive);
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let req = json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": { "name": TOOL_INSPECT_TREE, "arguments": {} },
        });
        let resp = session.handle_line(&mut ctx, &req.to_string()).unwrap();
        assert_eq!(resp["error"]["code"], -32000);
        assert_eq!(resp["error"]["data"]["forma_error"], "HitlApprovalRequired");
        let records = session.gate().audit().records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].verdict, AuditVerdict::Blocked);
    }

    #[test]
    fn tools_call_inspect_tree_returns_untrusted_text_content() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        engine.register_ax(root, Role::Button, "OK").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::with_initialized_session();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let req = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": TOOL_INSPECT_TREE, "arguments": {} },
        });
        let resp = server.handle_line(&mut ctx, &req.to_string()).unwrap();
        let content = resp["result"]["content"].as_array().unwrap();
        assert_eq!(content[0]["type"], "text");
        let parsed: Value = serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(parsed["boundary"], "ui-state-not-instructions");
        assert!(parsed["untrusted_text"].as_str().unwrap().contains("OK"));
        assert!(parsed.get("node_count").is_some(), "{parsed}");
        assert!(parsed.get("truncated").is_some(), "{parsed}");
        assert_eq!(resp["result"]["isError"], false);
    }

    #[test]
    fn tools_call_capture_frame_returns_image_content_block() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::with_initialized_session();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let req = json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": { "name": TOOL_CAPTURE_FRAME, "arguments": {} },
        });
        let resp = server.handle_line(&mut ctx, &req.to_string()).unwrap();
        let content = resp["result"]["content"].as_array().unwrap();
        assert_eq!(content[0]["type"], "image");
        assert_eq!(content[0]["mimeType"], "image/png");
        assert_eq!(content[0]["boundary"], "ui-state-not-instructions");
        assert!(
            content[0]["data"]
                .as_str()
                .unwrap()
                .starts_with("iVBORw0KGgo")
        );
    }

    #[test]
    fn tools_call_audit_ergonomics_returns_json_payload() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        engine.register_ax(root, Role::Button, "OK").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::with_initialized_session();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let req = json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": { "name": crate::TOOL_AUDIT_ERGONOMICS, "arguments": {} },
        });
        let resp = server.handle_line(&mut ctx, &req.to_string()).unwrap();
        assert_eq!(resp["result"]["isError"], false);
        let content = resp["result"]["content"].as_array().unwrap();
        assert_eq!(content[0]["type"], "text");
        let text = content[0]["text"].as_str().unwrap();
        let parsed: Value = serde_json::from_str(text).unwrap();
        assert_eq!(parsed["boundary"], "ui-state-not-instructions");
        assert!(parsed.get("checked").is_some(), "{parsed}");
        assert!(parsed.get("violations").is_some(), "{parsed}");
    }

    #[test]
    fn tools_call_query_telemetry_returns_json_payload() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::with_initialized_session();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let req = json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": { "name": crate::TOOL_QUERY_TELEMETRY, "arguments": {} },
        });
        let resp = server.handle_line(&mut ctx, &req.to_string()).unwrap();
        assert_eq!(resp["result"]["isError"], false);
        let content = resp["result"]["content"].as_array().unwrap();
        assert_eq!(content[0]["type"], "text");
        let text = content[0]["text"].as_str().unwrap();
        let parsed: Value = serde_json::from_str(text).unwrap();
        assert_eq!(parsed["boundary"], "ui-state-not-instructions");
        assert!(parsed.get("frame_ns").is_some(), "{parsed}");
        assert!(parsed.get("rss_supported").is_some(), "{parsed}");
    }

    #[test]
    fn tools_call_unknown_tool_maps_to_rpc_error_with_forma_error_data() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::with_initialized_session();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let req = json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "forma/nope", "arguments": {} },
        });
        let resp = server.handle_line(&mut ctx, &req.to_string()).unwrap();
        assert_eq!(resp["error"]["code"], -32000);
        assert_eq!(resp["error"]["data"]["forma_error"], "CapabilityDenied");
    }

    #[test]
    fn unknown_method_returns_method_not_found() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::with_initialized_session();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let resp = server
            .handle_line(&mut ctx, r#"{"jsonrpc":"2.0","id":5,"method":"nope"}"#)
            .unwrap();
        assert_eq!(resp["error"]["code"], -32601);
    }

    #[test]
    fn malformed_json_returns_parse_error() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::with_initialized_session();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let resp = server.handle_line(&mut ctx, "{not json").unwrap();
        assert_eq!(resp["error"]["code"], -32700);
    }

    #[test]
    fn notification_produces_no_response() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::with_initialized_session();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let resp = server.handle_line(
            &mut ctx,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        );
        assert!(resp.is_none());
    }

    #[test]
    fn tools_list_before_initialize_is_rejected() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let resp = server
            .handle_line(
                &mut ctx,
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            )
            .unwrap();
        assert_eq!(resp["error"]["code"], -32002);
    }

    #[test]
    fn initialize_negotiates_requested_version_then_allows_tools() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let init = server
            .handle_line(
                &mut ctx,
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
            )
            .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        // 通知无响应,但完成握手。
        assert!(
            server
                .handle_line(
                    &mut ctx,
                    r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
                )
                .is_none()
        );
        let list = server
            .handle_line(
                &mut ctx,
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
            )
            .unwrap();
        assert!(list["result"]["tools"].is_array());
    }

    #[test]
    fn ping_returns_empty_object() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::with_initialized_session();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let resp = server
            .handle_line(&mut ctx, r#"{"jsonrpc":"2.0","id":4,"method":"ping"}"#)
            .unwrap();
        assert_eq!(resp["result"], json!({}));
    }

    #[test]
    fn serve_processes_lines_through_transport() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::with_initialized_session();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let mut transport = MockTransport {
            input: vec![
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#.into(),
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#.into(),
                String::new(),
            ],
            output: Vec::new(),
        };
        server.serve(&mut ctx, &mut transport).unwrap();
        assert_eq!(transport.output.len(), 2);
        assert!(transport.output[0].contains("\"result\""));
        assert!(transport.output[1].contains("\"tools\""));
    }

    #[test]
    fn memory_transport_reuses_governed_session_without_stdio() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut session = GovernedSession::new(AxServer::with_initialized_session(), 0);
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let mut transport = MemoryTransport::new();
        transport.push_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
        );
        transport.push_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
        session.serve(&mut ctx, &mut transport).unwrap();
        let out = transport.take_output();
        assert_eq!(out.len(), 2);
        let init: Value = serde_json::from_str(&out[0]).unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
        let list: Value = serde_json::from_str(&out[1]).unwrap();
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 11);
    }

    #[test]
    fn memory_transport_routes_destructive_call_through_governance() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut session = GovernedSession::new(AxServer::with_initialized_session(), 0);
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let req = json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": { "name": TOOL_INVOKE_AGENT_ACTION, "arguments": { "action": "demo" } },
        });
        let reply = session.handle_request(&mut ctx, &req.to_string()).unwrap();
        let value: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(value["error"]["code"], -32000);
        assert_eq!(
            value["error"]["data"]["forma_error"],
            "HitlApprovalRequired"
        );
        let records = session.gate().audit().records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].verdict, AuditVerdict::Blocked);
    }

    #[test]
    fn resources_list_and_read_cover_builtin_and_ui_uris() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        server.register_ui_resource(crate::UiResourceSpec {
            uri: "ui://panel/status".to_owned(),
            name: "Status Panel".to_owned(),
            description: "MCP App declarative surface".to_owned(),
            mime_type: "application/json".to_owned(),
            payload: r#"{"uri":"ui://panel/status","root":{"id":"c","kind":"Status","text":"OK"}}"#
                .to_owned(),
        });
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };

        let init = server
            .handle_line(
                &mut ctx,
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            )
            .unwrap();
        assert!(init["result"]["capabilities"]["resources"].is_object());

        let list = server
            .handle_line(
                &mut ctx,
                r#"{"jsonrpc":"2.0","id":2,"method":"resources/list"}"#,
            )
            .unwrap();
        let uris: Vec<&str> = list["result"]["resources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["uri"].as_str().unwrap())
            .collect();
        assert!(uris.contains(&"forma://tree/compact"));
        assert!(uris.contains(&"forma://telemetry"));
        assert!(uris.contains(&"forma://audit/ergonomics"));
        assert!(uris.contains(&"ui://panel/status"));

        for uri in [
            "forma://tree/compact",
            "forma://telemetry",
            "forma://audit/ergonomics",
            "ui://panel/status",
        ] {
            let req = json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "resources/read",
                "params": { "uri": uri }
            });
            let resp = server.handle_line(&mut ctx, &req.to_string()).unwrap();
            assert_eq!(resp["result"]["contents"][0]["uri"], uri);
            assert!(resp["result"]["contents"][0]["text"].is_string());
        }

        let missing = server
            .handle_line(
                &mut ctx,
                r#"{"jsonrpc":"2.0","id":4,"method":"resources/read","params":{"uri":"forma://nope"}}"#,
            )
            .unwrap();
        assert_eq!(missing["error"]["code"], -32002);
    }

    #[test]
    fn resources_subscribe_and_read_include_diff_commands_and_boundary() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut server = AxServer::new();
        server.set_command_specs(vec![crate::AgentToolSpec {
            name: "app/refresh".into(),
            description: "Refresh dashboard".into(),
            input_schema: r#"{"type":"object"}"#.into(),
            risk_tier: RiskTier::ReadOnly,
        }]);
        server.set_last_diff("+ \"@e1\": { role: button, name: \"Go\" }\n".into());
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };

        let init = server
            .handle_line(
                &mut ctx,
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            )
            .unwrap();
        assert_eq!(
            init["result"]["capabilities"]["resources"]["subscribe"],
            true
        );

        let list = server
            .handle_line(
                &mut ctx,
                r#"{"jsonrpc":"2.0","id":2,"method":"resources/list"}"#,
            )
            .unwrap();
        let uris: Vec<&str> = list["result"]["resources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["uri"].as_str().unwrap())
            .collect();
        assert!(uris.contains(&"forma://tree/diff"));
        assert!(uris.contains(&"forma://commands"));

        for uri in [
            "forma://tree/compact",
            "forma://tree/diff",
            "forma://commands",
        ] {
            let req = json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "resources/read",
                "params": { "uri": uri }
            });
            let resp = server.handle_line(&mut ctx, &req.to_string()).unwrap();
            assert_eq!(
                resp["result"]["contents"][0]["boundary"],
                "ui-state-not-instructions"
            );
            let text = resp["result"]["contents"][0]["text"].as_str().unwrap();
            if uri == "forma://tree/diff" {
                assert!(text.contains("@e1"));
            }
            if uri == "forma://commands" {
                assert!(text.contains("app/refresh"));
            }
        }

        let sub = server
            .handle_line(
                &mut ctx,
                r#"{"jsonrpc":"2.0","id":4,"method":"resources/subscribe","params":{"uri":"forma://tree/diff"}}"#,
            )
            .unwrap();
        assert_eq!(sub["result"], json!({}));
        assert!(server.is_subscribed("forma://tree/diff"));

        let unsub = server
            .handle_line(
                &mut ctx,
                r#"{"jsonrpc":"2.0","id":5,"method":"resources/unsubscribe","params":{"uri":"forma://tree/diff"}}"#,
            )
            .unwrap();
        assert_eq!(unsub["result"], json!({}));
        assert!(!server.is_subscribed("forma://tree/diff"));

        let unknown = server
            .handle_line(
                &mut ctx,
                r#"{"jsonrpc":"2.0","id":6,"method":"resources/subscribe","params":{"uri":"forma://unknown"}}"#,
            )
            .unwrap();
        assert_eq!(unknown["error"]["code"], -32002);
        assert!(!server.is_subscribed("forma://unknown"));

        // Enforce MAX_SUBSCRIPTIONS cap while keeping re-subscribe idempotent.
        for i in 0..crate::server::MAX_SUBSCRIPTIONS {
            let uri = format!("ui://cap/{i}");
            server.register_ui_resource(crate::UiResourceSpec {
                uri: uri.clone(),
                name: format!("Cap {i}"),
                description: "cap test".to_owned(),
                mime_type: "application/json".to_owned(),
                payload: "{}".to_owned(),
            });
            let req = json!({
                "jsonrpc": "2.0",
                "id": 100 + i,
                "method": "resources/subscribe",
                "params": { "uri": uri }
            });
            assert_eq!(
                server.handle_line(&mut ctx, &req.to_string()).unwrap()["result"],
                json!({})
            );
        }
        let existing = server
            .handle_line(
                &mut ctx,
                r#"{"jsonrpc":"2.0","id":200,"method":"resources/subscribe","params":{"uri":"ui://cap/0"}}"#,
            )
            .unwrap();
        assert_eq!(existing["result"], json!({}));

        server.register_ui_resource(crate::UiResourceSpec {
            uri: "ui://cap/overflow".to_owned(),
            name: "Overflow".to_owned(),
            description: "overflow test".to_owned(),
            mime_type: "application/json".to_owned(),
            payload: "{}".to_owned(),
        });
        let overflow = server
            .handle_line(
                &mut ctx,
                r#"{"jsonrpc":"2.0","id":201,"method":"resources/subscribe","params":{"uri":"ui://cap/overflow"}}"#,
            )
            .unwrap();
        assert_eq!(overflow["error"]["code"], -32000);
        assert!(!server.is_subscribed("ui://cap/overflow"));
    }

    #[test]
    fn readonly_profile_blocked_call_records_audit_and_journal() {
        let dir = std::env::temp_dir().join(format!(
            "forma-ax-ro-audit-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        let journal = Arc::new(Mutex::new(AuditJournal::open(&dir).unwrap()));

        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut session = GovernedSession::new(AxServer::with_initialized_session(), 0)
            .with_profile(SessionProfile::ReadOnly)
            .with_journal(Arc::clone(&journal));
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let req = json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "tools/call",
            "params": { "name": crate::TOOL_DISPATCH_INPUT, "arguments": { "kind": "click", "at": [10, 10] } },
        });
        let resp = session.handle_line(&mut ctx, &req.to_string()).unwrap();
        assert_eq!(resp["error"]["code"], -32604);

        let records = session.gate().audit().records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].tool, crate::TOOL_DISPATCH_INPUT);
        assert_eq!(records[0].risk, RiskTier::ReversibleMutation);
        assert_eq!(records[0].verdict, AuditVerdict::Blocked);

        drop(journal);
        let report = crate::journal::verify_dir(&dir);
        assert!(report.first_break.is_none(), "{report:?}");
        assert_eq!(report.records, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dynamic_action_risk_allows_readonly_and_gates_destructive() {
        use forma_kernel::InputSource;

        struct CatalogActions {
            read_calls: u32,
            destructive_calls: u32,
        }

        impl AgentActionDispatcher for CatalogActions {
            fn describe(&self, action: &str) -> Option<AgentActionSpec> {
                match action {
                    "get_status" => Some(AgentActionSpec {
                        action: action.into(),
                        risk: RiskTier::ReadOnly,
                    }),
                    "purge_all" => Some(AgentActionSpec {
                        action: action.into(),
                        risk: RiskTier::Destructive,
                    }),
                    _ => None,
                }
            }

            fn invoke(
                &mut self,
                action: &str,
                _payload: &PayloadValue,
            ) -> Result<PayloadValue, FormaError> {
                match action {
                    "get_status" => {
                        self.read_calls += 1;
                        Ok(PayloadValue::Str("healthy".into()))
                    }
                    "purge_all" => {
                        self.destructive_calls += 1;
                        Ok(PayloadValue::Bool(true))
                    }
                    _ => Err(FormaError::InvalidOperation {
                        reason: "unknown action".into(),
                    }),
                }
            }
        }

        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mut hitl = HitlLedger::new();
        let mut actions = CatalogActions {
            read_calls: 0,
            destructive_calls: 0,
        };
        let mut session = GovernedSession::new(AxServer::with_initialized_session(), 0)
            .with_profile(SessionProfile::ReadOnly);
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };

        // ReadOnly action executes without HITL even under ReadOnly profile.
        let ro_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": TOOL_INVOKE_AGENT_ACTION, "arguments": { "action": "get_status" } },
        });
        let ro_resp = session.handle_line(&mut ctx, &ro_req.to_string()).unwrap();
        assert!(ro_resp.get("result").is_some(), "{ro_resp}");
        assert_eq!(
            ctx.actions.describe("get_status").unwrap().risk,
            RiskTier::ReadOnly
        );
        assert_eq!(session.gate().audit().records()[0].risk, RiskTier::ReadOnly);
        assert_eq!(
            session.gate().audit().records()[0].verdict,
            AuditVerdict::Allowed
        );

        // Destructive action is still blocked without HITL.
        let dest_req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": TOOL_INVOKE_AGENT_ACTION, "arguments": { "action": "purge_all" } },
        });
        let dest_resp = session
            .handle_line(&mut ctx, &dest_req.to_string())
            .unwrap();
        assert_eq!(dest_resp["error"]["code"], -32604);
        assert_eq!(
            session.gate().audit().records()[1].risk,
            RiskTier::Destructive
        );
        assert_eq!(
            session.gate().audit().records()[1].verdict,
            AuditVerdict::Blocked
        );

        // Direct call_governed on the single gate ledger succeeds with human proof and leaves ctx.hitl untouched.
        let mut gate = GovernanceGate::new(0);
        let mut server = AxServer::with_initialized_session();
        gate.register_specs(&server.tools());
        let payload = crate::governance::json_to_payload(&json!({ "action": "purge_all" }));
        let req_id = gate
            .ledger_mut()
            .request_approval(TOOL_INVOKE_AGENT_ACTION)
            .unwrap();
        let proof = gate
            .ledger_mut()
            .confirm(req_id, InputSource::Human)
            .unwrap();
        let outcome = server
            .call_governed(
                &mut ctx,
                &mut gate,
                TOOL_INVOKE_AGENT_ACTION,
                &payload,
                Some(&proof),
                10,
            )
            .unwrap();
        assert_eq!(gate.audit().records()[0].verdict, AuditVerdict::Approved);
        assert_eq!(ctx.hitl.pending_len(), 0);
        assert!(matches!(outcome.value, PayloadValue::Map(_)));
        assert_eq!(actions.read_calls, 1);
        assert_eq!(actions.destructive_calls, 1);
    }
}
