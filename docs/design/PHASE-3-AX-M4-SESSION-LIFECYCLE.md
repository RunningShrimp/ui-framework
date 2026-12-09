# Phase 3 · AX-M4:MCP 会话生命周期(initialize / initialized / ping)

> 状态:实现记录 · 2026-12-09
> 上游:ai-native §2.2(MCP 工具面)、ADR-006(AX 分层);前置 AX-M1 2226bd8 / AX-M2 cbc53bf / AX-M3 46181aa

## 1. 范围

MCP JSON-RPC 会话生命周期的最小完整实现:

1. `initialize` 协商:`params.protocolVersion` 若在支持列表(2025-03-26 / 2024-11-05)内回显,否则回最新;返回 `capabilities.tools.listChanged=false` 与 `serverInfo{name:"forma-ax",version}`。
2. `notifications/initialized`:无响应,标记握手完成。
3. **握手门禁**:`tools/list` / `tools/call` / `ping` 在 `initialize` 之前返回 JSON-RPC `-32002 server not initialized`;其余未知方法仍 `-32601`。
4. `ping` → `{}`(保活)。
5. 嵌入式宿主已完成协商时可用 `AxServer::with_initialized_session()` 直达工具面(不改变 `call()` 的嵌入式语义)。

## 2. 决策

- **会话状态挂在 `AxServer`**(`initialized: bool`),不引入额外 Session 对象:工具面本身无跨请求可变状态(projector 仅缓存快照),单布尔即可表达生命周期。
- **多客户端隔离**:每个客户端独立持有 `AxServer` 实例(§2.2 无共享会话假设);共享引擎由宿主侧编排,不在协议层耦合。
- 版本协商采用"回显受支持版本,否则用服务端最新"的保守规则,便于客户端渐进升级。

## 3. 测试(新增 4,transport 共 10)

1. `tools_list_before_initialize_is_rejected` → `-32002`。
2. `initialize_negotiates_requested_version_then_allows_tools` → 回显 2025-03-26;`notifications/initialized` 无响应;随后 tools/list 成功。
3. `ping_returns_empty_object`。
4. 既有 `initialize_returns_protocol_version_and_tools_capability` 改为带 params 校验回显。

## 4. 门禁

四门禁 + podman Linux 交叉验证(同 AGENTS.md);stdio demo 以 `initialize` 开头的人工管道验证保留。
