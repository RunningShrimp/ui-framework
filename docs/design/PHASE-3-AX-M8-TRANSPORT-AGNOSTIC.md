# AX-M8 · 传输无关的治理会话接入

> 依据:ai-native §2.1(MCP 等价协议面)+ §2.3(宿主工具面)。
> 结论:治理路径 `GovernedSession` 不再绑定 stdio;HTTP/WebSocket/内嵌宿主可按「一条报文一次调用」直接复用,行为与 stdio 完全一致。

## 现状与缺口

`transport.rs` 已有 [`AxTransport`] 抽象(读一行/写一行)与 `StdioTransport`,但缺两件东西:

1. 一个**库内**的非 stdio 实现(此前只有测试里的 `MockTransport`);
2. 按报文处理的便捷入口——HTTP/WS 宿主通常一次请求只能处理一行,不该被迫跑 `serve` 循环。

## 新增面

```rust
// 传输实现:内存(内嵌/测试/HTTP 适配器的落点)
let mut t = MemoryTransport::new();
t.push_line(request_line);
session.serve(&mut ctx, &mut t)?;           // 或逐条:
let reply = session.handle_request(&mut ctx, line); // -> Option<String>

// 非治理的纯工具面同形
let reply = server.handle_request(&mut ctx, line);
```

- `MemoryTransport`:`push_line` / `take_output` / `output`;实现 `AxTransport`,零 I/O。
- `AxServer::handle_request` 与 `GovernedSession::handle_request`:解析→分发→序列化一条完成;通知返回 `None`,请求返回 `Some(JSON 字符串)`。
- 语义不变:`tools/call` 仍先过治理门(风险登记→审计→可逆事务→破坏性 HITL),未 `initialize` 仍 `-32002`;破坏性工具经 MCP 仍无证明可带、必然被拒并落审计。

## 宿主接法(示例)

```text
HTTP  handler: body → session.handle_request(ctx, &body) → 200 application/json
WS    loop:   每收到一帧 → handle_request;响应帧原样回写
内嵌:         直接调 handle_request,不经任何 socket
```

## 验证

- `memory_transport_reuses_governed_session_without_stdio`:initialize + tools/list 两条报文,协议版本协商与 9 工具目录与 stdio 一致。
- `memory_transport_routes_destructive_call_through_governance`:`forma/invoke_agent_action`(Destructive)无证明 → `-32000` + `HitlApprovalRequired`,审计记 `Blocked` 一条。
- 全 crate 57 测试通过;workspace 455 → 457(新增 2)。

## 边界

- 传输抽象是逐行文本(JSON-RPC 换行分隔);帧式传输(WebSocket binary)需宿主自行转换。
- 并发模型未变:一个 `GovernedSession` 一次只处理一条(内部 `&mut self`);多连接需各自会话或外部串行化。

## 附录:HTTP 宿主示例(`mcp_http_demo`)

`crates/forma-ax/examples/mcp_http_demo.rs` 把「一条报文一次调用」落到真实 HTTP:

```bash
FORMA_HTTP_PORT=18095 cargo run -q -p forma-ax --example mcp_http_demo &
curl -s --max-time 3 localhost:18095/health
curl -s --max-time 3 -X POST localhost:18095/mcp \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize"}'
curl -s --max-time 3 -X POST localhost:18095/mcp \
  -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"forma/invoke_agent_action","arguments":{}}}'
```

实测(macOS 与 `podman run rust:1.99-trixie` 结果一致):

```
health: {"status":"ok"}
init:   {"id":1,"jsonrpc":"2.0","result":{"capabilities":{"tools":{"listChanged":false}},...}}
call:   {"error":{"code":-32000,"data":{"forma_error":"HitlApprovalRequired"},...}}
```

- 通知(无 `id`)回 `204 No Content`;非法报文回 200 + `-32600` 错误包(协议层不崩连接)。

### HTTP 解析模块(`forma_ax::http`,M8e)

请求解析从示例搬入库并由单元测试覆盖(示例只留 socket 读写):

- `parse_request(&[u8]) -> Result<Option<(HttpRequest, usize)>, &'static str>`:
  数据不足返回 `Ok(None)`(调用方保缓冲继续读),完成返回 `Ok(Some((req, consumed)))`,
  `consumed` 支持管道化;header 名大小写不敏感,`Content-Length` 非法返回 `Err`;
- `response(status, body) -> Vec<u8>`:固定 `Content-Type: application/json` 与
  `Connection: close`,长度按字节计;
- 6 个单测:完整 POST、半头、半体、大小写、非法长度、响应形状。
- 边界不变:不做 chunked/keep-alive/TLS。
- 示例只解析 `Content-Length` + `Connection: close`,不做 TLS/chunked/keep-alive——生产宿主可换成 hyper/axum,只需把请求体交给 `handle_request`。
- 破坏性工具经 HTTP 仍无 HITL 证明可用,必被拒并落审计:传输改变,治理语义不变。

## 边界

- `handle_request` 是同步阻塞的,单连接串行;并发宿主需按连接建独立 `GovernedSession`(审计/台账隔离)。
- WebSocket 同理:每帧文本 = 一条报文;二进制帧需先转 UTF-8 JSON 文本。

## WebSocket 适配(M8b 落地)

`ws.rs` 提供最小 RFC 6455 编解码(文本/二进制/关闭/ping/pong;分片按 §5.4 重组,
控制帧可穿插在分片之间;不做 `permessage-deflate`),宿主示例 `examples/ws_host_demo.rs`
用有状态 `Connection` 逐事件消费,每条**消息**一条报文:

```
ws://127.0.0.1:18097   ← ws_host_demo(默认端口,FORMA_WS_PORT 覆盖)
```

- 握手:`Sec-WebSocket-Key` → `Sec-WebSocket-Accept`(SHA-1 + base64,仅握手用);
- 服务端帧不掩码;客户端帧必须掩码(`encode_masked_frame`/`decode_frame`);
- 数据帧分片按 RFC 6455 §5.4 重组(`decode_message` / `decode_server_message`):`Text`/`Binary` 起始 + 若干 `Continuation`,`FIN=1` 收尾;单条消息上限 `MAX_MESSAGE_BYTES = 1 MiB`,超限、无起始续帧、消息内夹控制帧均报协议错误;控制帧由宿主在消息层之前逐帧处理;
- `Text` → `GovernedSession::handle_request`,有响应经 `encode_message(false, …, 16 KiB)` 分片回 `Text`,通知不回;
- `Ping` 回同载荷 `Pong`;`Close` 回 `Close` 后断开;
- 冒烟客户端 `examples/ws_client_demo.rs`:initialize → tools/list → 破坏性调用(断言 `-32000`/`HitlApprovalRequired`);
- 并发冒烟:同一宿主同时跑两个 `ws_client_demo` 实例,均完成 initialize/tools-list/破坏性拒绝,宿主日志两条 accepted/closed(2026-12-10 实测)。

### WS 并发冒烟脚本(M8g)

`scripts/ws-concurrency-smoke.sh [N]`(默认 3):构建示例 → 起宿主(端口 `FORMA_WS_PORT`,默认 18097,就绪以日志 `listening on` 判定,避免探测连接计入 accepted)→ 并发跑 N 个客户端 → 逐个断言「握手 101 / tools/list 9 / 破坏性调用 -32000」→ 校验宿主 accepted 数。任一项失败以非零退出。

本机实测(2026-12-10):`bash scripts/ws-concurrency-smoke.sh 4` → 4 客户端全 PASS,宿主 accepted 4。

### WS 背压冒烟(M8h)

`scripts/ws-backpressure-smoke.sh`:构建示例 → 起宿主(`FORMA_WS_PORT`,默认 18114,就绪以日志 `listening on` 判定)→ 运行 `ws_backpressure_client` 示例:完成握手后发送一条 **5 MiB 的掩码文本帧且不读取响应**,断言宿主回 `Close(1009)`(原因含 `MAX_BUFFERED_BYTES`)并在其后断开。断连判定接受 FIN 或 RST(宿主写 Close 后立即关闭,内核可能回 RST)。失败非零退出。

本机实测(2026-12-10):`PASS`,收到 `Close(1009): 未消费缓冲超过 MAX_BUFF...`,宿主日志含 `未消费缓冲超过 MAX_BUFFERED_BYTES;关闭连接`。

### WS 背压(M8f)

`Connection::push` 现在返回 `Result`:未消费缓冲超过 `MAX_BUFFERED_BYTES`(4 MiB)即拒绝,由宿主发 `Close(1009)` 并断开;`poll` 消费后空间释放可继续接收。目的是让「宿主读得慢」不会变成无界内存增长,而不是静默丢字节。

### HTTP 负向用例(M8e 补强,2026-12-10)

`http::parse_request` 增加上限并覆盖错误路径;宿主对解析错误回 `400` 后关闭连接,对解析成功的畸形 JSON 回 JSON-RPC `-32700`:

| 用例 | 行为 | 单元/冒烟 |
| --- | --- | --- |
| 请求头 > 16 KiB | `Err("请求头超限")` → 400 | `oversized_headers_are_rejected_without_waiting_for_terminator` |
| `Content-Length` 非数字 | `Err` → 400 | `invalid_content_length_is_rejected` |
| 重复 `Content-Length` 不一致 | `Err` → 400 | `conflicting_content_length_headers_are_rejected` |
| `Content-Length` > 1 MiB | `Err` → 400 | `oversized_body_length_is_rejected_before_buffering` |
| `Transfer-Encoding: chunked` | `Err("不支持 Transfer-Encoding: chunked")` → 400(不静默当空体) | `transfer_encoding_chunked_is_rejected_with_clear_error` / `transfer_encoding_chunked_is_case_insensitive` |
| 缺 `Content-Length` | 体按 0 计 → 空体 → `-32700` | 本地冒烟 |
| 非 JSON 体 | `-32700 parse error` | 本地冒烟 |
| 半包(头/体未齐) | `Ok(None)` 继续读 | `incomplete_headers_return_none` |

### 实测(2026-12-10)

macOS 与 `podman run rust:1.99-trixie` 容器内均通过:

| 断言 | 结果 |
| --- | --- |
| 握手 101 | 通过 |
| initialize protocolVersion | `2025-03-26` |
| tools/list 工具数 | 9 |
| 破坏性调用被治理门拒绝 | `-32000` + `HitlApprovalRequired` |

单元测试:`ws` 模块 23 个(accept-key 已知向量、掩码往返、服务端帧解析、ping/pong 形状、SHA-1/base64、分片重组/二进制标志/无起始续帧/控制帧混入/超限/半包、连接级事件流、多连接交错独立)。

### 边界

- 不做 `permessage-deflate`;不做扩展协商;
- 示例宿主已改为**accept 循环 + 每连接一线程**(`ws_host_demo`),每连接持有独立 `GovernedSession`(无跨连接共享状态);解码器是**每连接一个 `Connection`**、实例间状态完全独立、可交错 push/poll(`two_connections_decode_interleaved_frames_independently`);跨连接共享业务状态需要另行设计(`GovernedSession` 不实现 `Send`),不内置线程池与 epoll;
- 与 HTTP 示例共享同一 `handle_request`,治理语义零差异。

### 连接级解码器(`Connection`,M8d)

`decode_message` 适合「一次拿到完整消息」的缓冲;真实 TCP 流用 `Connection`:

- `push(bytes)` 追加到达字节(半包/粘包由内部处理);
- `poll() -> Result<Option<Event>, &'static str>` 返回 `Text/Binary/Ping/Pong/Close`
  之一,数据不足返回 `Ok(None)` 并保留缓冲与分片状态;
- 控制帧允许穿插在分片之间(RFC 6455 §5.4),按到达顺序先于消息返回;
- 消息超过 `MAX_MESSAGE_BYTES` 或分片结构非法返回 `Err`,宿主应关闭连接;
- `is_closed()` 在收到 close 帧后为真。

`ws_host_demo` 已改用该解码器:读循环只做 `push`,事件循环按事件类型处理
(Text/Binary → `handle_request`;Ping → Pong;Close → 回包后退出)。
