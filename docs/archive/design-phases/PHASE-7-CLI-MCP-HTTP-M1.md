# PHASE-7 · CLI H-M8 `forma mcp serve --transport http`(M1)

- 规范锚点:ai-native §2.4 L251(`forma mcp serve`:`--transport stdio|http --profile readonly|sandbox`);Round H-M7 落了 stdio 通道与 profile 解析,本里程碑补 http 通道(M1:单请求单连接,无 keep-alive/流式)。
- 现状:`forma-ax/src/http.rs` 已有 `HttpRequest::parse_request` / `response` 编解码原语(服务器无关,纯函数、有测试);`mcp_serve.rs` 的 `run<R,W>` 只接 `StdioTransport`。

## 1. 目标
`forma mcp serve --transport http` 在 `127.0.0.1:9345`(可用 `--port` 覆盖)起 TCP 监听;每个连接读一个 HTTP 请求,把 body 交给同一 `AxServer`(stdio 与 http 共享 server 构造路径),以 `ax::http::response` 回写后关连接。

## 2. 设计
- `mcp_serve.rs` 增 `McpTransportKind { Stdio, Http }` + `parse_transport(raw)`(未知值 → `CliError`,usage 退出 1);`McpServeConfig` 增 `transport`、`port`。
- 核心逻辑放可测函数 `handle_http_body(server: &mut AxServer, body: &[u8]) -> Vec<u8>`:body → server(与 stdio 同一 `serve` 入口语义)→ 响应字节。TCP 循环 `serve_http(port, server)`:accept → 读至 `parse_request` 返回完整请求(或 64KB 上限防炸)→ 405 非 POST → 413 超 1MiB → `handle_http_body` → 写回 → 关闭。
- 测试(无需真实网络):`handle_http_body` 级别做 initialize/tools list 往返;TCP 层用 `TcpListener::bind(127.0.0.1:0)` + 线程客户端做一条真实往返(端口 0 随机,无端口冲突)。

## 3. 非目标
keep-alive/分块编码/并发连接(逐连接串行);TLS;`--app-target` 运行态挂载(M2);ws 通道( `ax::ws` 已有独立实现,不在本 CLI 面)。

## 4. 验收
- `--transport http` 起 127.0.0.1:9345,POST initialize 得 JSON-RPC 响应,Content-Type: application/json。
- 未知 transport 值 usage 退出 1;非 POST 405;body 超 1MiB 413。
- fmt/clippy `-D warnings`、workspace 测试、no_std、arch-lint、podman Linux 全绿。

## 4. 实现留痕

- 落点:`mcp_serve.rs` McpTransportKind/parse_transport/McpServeConfig{transport,port}(HTTP_DEFAULT_PORT=9345,手写 Default)、handle_http_body(200/500)、serve_one(读循环 4096 chunk,>1 MiB→413,完整请求才 break,非 POST→405,写后 `shutdown(Both)`)、run_http(bind 127.0.0.1)。
- CLI:lib.rs `--transport stdio|http`(parse_transport)+ `--port`;execute 分支按 transport 分派。
- 两个真 socket 测试曾连环挂起,双根因:①读循环用 `is_ok()` 把半截请求(Ok(None))当完整,break 后无响应;②写完响应不 shutdown,客户端 read_to_end 等 EOF 永远阻塞。修复后 70/0。
- M2 非目标:keep-alive/并发连接/TLS/流式响应;M1 单请求单连接。
