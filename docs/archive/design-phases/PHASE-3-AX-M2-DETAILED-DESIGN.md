# PHASE-3 AX-M2 详细设计:JSON-RPC 2.0 传输层

> 状态:实现级设计(2026-12-09)。上游:core-engine 规范 §2.2(AI-native 协议面)、AI-native 规范 §2.2/§2.3;ADR-006;`docs/design/PHASE-3-AX-M1-DETAILED-DESIGN.md`。

## 1. 范围

在 AX-M1 的 5 工具(函数式 `ax_server::call`)之上加一层 **MCP 等价 JSON-RPC 2.0 协议面**,使 `forma-ax` 可被任意 MCP 宿主(stdio 传输)直接驱动:

- 方法:`initialize`、`tools/list`、`tools/call`;通知 `notifications/initialized` 静默忽略。
- 传输抽象:`AxTransport`(读一行 = 一个 JSON-RPC 消息;写一行 = 一个响应)。stdio 实现 + 内存 Mock 实现(测试用)。
- 错误映射:`FormaError` → JSON-RPC error 对象(`code`/`message`/`data`)。
- **不在本里程碑**:HTTP/SSE 传输、`resources/*`、`prompts/*`、流式输出、多会话。

## 2. 协议契约

### 2.1 消息

请求:`{"jsonrpc":"2.0","id":<number|string>,"method":"<m>","params":<object>}`。
成功响应:`{"jsonrpc":"2.0","id":<同请求>,"result":<object>}`。
错误响应:`{"jsonrpc":"2.0","id":<同请求或 null>,"error":{"code":<i64>,"message":<string>,"data":<object>}}`。

### 2.2 方法与结果

| 方法 | params | result |
| --- | --- | --- |
| `initialize` | `{}` | `{protocolVersion:"2024-11-05",capabilities:{tools:{}},serverInfo:{name:"forma-ax",version:"0.1.0"}}` |
| `tools/list` | `{}` | `{tools:[{name,description,inputSchema:{type:"object",...}}]}` |
| `tools/call` | `{name:<string>,arguments:<object>}` | `{content:[{type:"text",text:<untrusted_text>}],isError:false}` |
| `notifications/initialized` | — | 无响应(通知) |

`tools/call` 的 `arguments` 直接映射为内部 `PayloadValue::Map`(AX-M1 的 `call` 契约);工具输出必须是 `PayloadValue::Map` 且含 `untrusted_text`,封装为 MCP `content[0].text`(治理规范 §2.2 强制边界)。

### 2.3 错误码

| 场景 | code |
| --- | --- |
| JSON 解析失败 / 非对象 | -32700 |
| 未知方法 | -32601 |
| params 形状错误(tools/call 缺 name/arguments) | -32602 |
| 工具执行失败(`FormaError`) | -32000;`data` 含 `forma_error` 变体名与扩展字段 |
| 内部错误 | -32603 |

工具业务错误(目标不存在/审批盾/参数错)统一走 `-32000` 并带 `data.forma_error`;宿主可读 `content` 判断 `isError`。

## 3. 结构

```text
AxServer
 ├─ handle_line(ctx, line: &str) -> Option<serde_json::Value>   // 纯函数,便于测试
 │    ├─ parse_request(line) -> Request | Err(ParseError)
 │    ├─ dispatch: initialize / tools/list / tools/call / notifications → result | RpcError
 │    └─ envelope(id, result | error) -> Value
 └─ serve(ctx, transport: &mut dyn AxTransport) -> Result<(), std::io::Error>  // stdio 循环
```

- `handle_line` 对通知返回 `None`;对请求返回一个 JSON-RPC 响应对象(序列化由调用方完成)。
- `tools/list` 从 `AxServer::tools()` 现取现序列化,不得缓存(目录静态但版本随 crate 走)。
- `tools/call` 复用 AX-M1 `call`;**不新增工具逻辑**,传输层只做协议翻译。

## 4. 外部依赖

`serde_json`(仅 forma-ax):JSON-RPC 编解码与 MCP 互操作;纯 Rust、无 FFI、零系统依赖。登记于 AGENTS.md「外部依赖登记」。kernel 红线不受影响。

## 5. 测试(transport 模块)

1. `initialize_returns_protocol_version_and_tools_capability`
2. `tools_list_returns_five_static_specs`
3. `tools_call_inspect_tree_returns_untrusted_text_content`
4. `tools_call_unknown_tool_maps_to_rpc_error_with_forma_error_data`
5. `unknown_method_returns_method_not_found`
6. `malformed_json_returns_parse_error`
7. `notification_produces_no_response`
8. `serve_processes_lines_through_stdio_transport`(Cursor<Vec<u8>> 往返)

## 6. 门禁

同全项目四门禁(fmt/clippy -D warnings/test/no_std build)+ podman Linux 交叉验证;新增 crate 内 `unsafe_code` 仍禁;库代码禁 unwrap/expect。

## 7. 未做(显式)

HTTP/SSE 传输、`resources/*`、`prompts/*`、流式 partial 输出、MCP session 管理、`capture_frame`(依赖 render 真后端)。
