# PHASE-3 · AX-M7:治理 MCP 通道(GovernedSession)

> 规范锚点:ai-native §2.2(仅暴露无害接口、HITL)/§2.3(风险分级);core-engine §6.3(审计/HITL);
> 前置:AX-M6 治理门(`governance.rs`)、AX-M6b(`AxServer::call_governed`)、ADR-006(JSON-RPC 传输)。

## 1 目标与范围

**问题**:AX-M6 的治理门此前只能由宿主代码直接调用;真实 MCP 客户端经 `tools/call` 走的是
`AxServer` 裸路径——风险登记、审计、可逆事务与破坏性 HITL 全部绕开。

**范围(M7)**:在传输层与服务器之间加一层 `GovernedSession`,把 **所有** `tools/call`
路由到治理门;非工具方法(initialize/ping/tools/list)保持原语义。**不做**:stdio 之外的
传输、证明发放 UI、跨进程审计落盘。

## 2 设计

```
MCP 客户端 ──JSON-RPC──▶ GovernedSession.handle_line
                          ├─ method != tools/call ──▶ AxServer.handle_line(原样)
                          └─ tools/call
                               ├─ 未 initialize → -32002
                               ├─ 解析 name/arguments → PayloadValue
                               ├─ tick_ns += 1_000_000(单调时钟)
                               └─ AxServer::call_governed(..., proof=None, tick_ns)
                                    ├─ Ok  → result: tool_result(value)
                                    └─ Err → -32000 + data.forma_error
```

- `GovernedSession::new(server, start_tick_ns)` 自动 `register_specs(&server.tools())`,
  风险等级单一来源仍是工具目录(`AgentToolSpec.risk_tier`)。
- **证明不可伪造**:`HitlApprovalProof` 只存在于宿主内存,经 JSON-RPC 无法携带;
  破坏性工具经 MCP 调用必然 `HitlApprovalRequired`,并落 `AuditVerdict::Blocked`。
- 错误映射沿既有约定:`data.forma_error` 为稳定变体名(如 `HitlApprovalRequired`),
  人类可读文本走 `message`。
- `serve` 与 `AxServer::serve` 同形,`mcp_stdio_demo` 示例改用它,stdio 宿主即受治理。

## 3 测试

| 测试 | 断言 |
| --- | --- |
| `governed_session_routes_tool_call_through_gate_and_audits` | 只读调用成功、审计 1 条且 `Allowed` |
| `governed_session_rejects_destructive_tool_without_proof` | 登记为 Destructive 后 -32000、`forma_error=HitlApprovalRequired`、审计 `Blocked` |

本地 stdio 冒烟:`initialize` → `tools/call name="forma/inspect_tree"` 返回 @eN 快照;
未 initialize 时 tools/call 返回 -32002。

## 4 门禁

fmt/clippy(-D warnings)/workspace 测试/no_std/wasm32 + podman Linux 交叉验证。

## 5 后续

- stdio 之外(HTTP/WebSocket)沿用同一会话类型即可;
- 宿主 UI 侧提供 `gate_mut()` 的人类审批入口,确认后由宿主侧带证明重放;
- 审计记录经快照导出给 AI harness 复盘。
