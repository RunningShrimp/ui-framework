# AX-M6b 治理门 ↔ 工具目录接线（实现级设计）

> 规范锚点：ai-native §4（工具治理）+ core-engine §6.3（风险分级/HITL/事务/审计）。
> 前置：`PHASE-3-AX-M6-GOVERNANCE.md`（治理门本体）、`PHASE-3-AX-M1…M5`（工具面与审计）。

## 1. 范围

把 M6 的 `GovernanceGate` 与 `AxServer` 的 **9 工具目录** 接成一条入口：

- 目录 `AxServer::tools()` 的 `AgentToolSpec.risk_tier` 直接登记进治理门（`register_specs`）；
- 新增 `AxServer::call_governed`：与 `call` 同一分发面，执行前过治理门；
- 结果携带审计序号与事务检查点（`GovernedCall`）。

MCP 传输层（`handle_line`/`tools_call`）保持原路径，治理接线由宿主在调用侧组合
（`call_governed` 复用 `call` 的分发表，不复制工具逻辑）。

## 2. 契约

```text
GovernanceGate::register_specs(&[AgentToolSpec])
AxServer::call_governed(
    &mut self, ctx, gate, tool, payload,
    proof: Option<&HitlApprovalProof>, tick_ns: u64,
) -> Result<GovernedCall { value, audit_seq, checkpoint }, FormaError>
```

| 工具（目录） | RiskTier | call_governed 行为 |
| --- | --- | --- |
| inspect_tree / inspect_node / query_telemetry / capture_frame / audit_ergonomics / escalate_to_human | ReadOnly | 直通 + 审计 Allowed，无检查点 |
| dispatch_input | ReversibleMutation | 自动 begin → commit/rollback；成功返回 `Some(CheckpointId)` |
| advance_clock | ReversibleMutation | 自动 begin → commit/rollback；成功返回 `Some(CheckpointId)` |
| invoke_agent_action | Destructive | 必须人类证明；`redeem` 一次性核销；无证明被拒并落 Blocked |

> 2026-12-10 更正（AX-M16）：`advance_clock` 原列在 ReadOnly 行且无理由。规范 ai-native §2.3 把它定为 ReversibleMutation，且该工具现在会跑帧、改滚动偏移，已移到本行。详见 PHASE-3-AX-M16-ADVANCE-CLOCK-SETTLE.md。

## 3. 数据面

- `PayloadValue ⇄ serde_json::Value` 一一映射（`governance::payload_to_json` / `json_to_payload`），
  同一套数据面供 MCP JSON-RPC 与治理门参数摘要使用；
- 审计只存参数 FNV-1a 64 摘要，不存明文（M6 既有约束）。

## 4. 不变量

1. 未登记工具：拒绝（`InvalidOperation`）且审计 Blocked —— 治理门权威，调用方不能自述降级；
2. 只读工具不产生检查点，不改变事务日志；
3. 可逆工具成功必产出一个 `Committed` 检查点；失败 `RolledBack` 且审计 Blocked；
4. 破坏性工具必须携带与工具名串绑的人类证明；`redeem` 后同一 serial 重放必失败；
5. 拒绝、执行失败、回滚全部落审计（宁可多记）；
6. `call_governed` 不改变 `call` 的语义与既有测试面。

## 5. 测试

`crates/forma-ax/src/server.rs` tests：

| 测试 | 断言 |
| --- | --- |
| governed_call_read_only_passes_and_audits | Allowed 审计 1 条、无检查点、审计序号 0 |
| governed_call_reversible_tool_commits_checkpoint | 执行体命中、`CheckpointId(0)`、事务记录 1 条 |
| governed_call_blocks_destructive_without_human_proof | `HitlApprovalRequired` + Blocked 审计 |
| governed_call_destructive_proof_is_redeemed_once | 首次执行（业务失败）后同 proof 重放被拒 |
| governed_call_unknown_tool_is_blocked_and_audited | `InvalidOperation` + Blocked 审计 |

## 6. 边界

- MCP 会话内“人类批准”的传递通道（审批盾/会话 UI）不在本里程碑；适配器由宿主把
  `HitlApprovalProof` 传给 `call_governed`；
- `GovernanceGate` 内部台账与 `AxContext.hitl` 是两份状态：宿主应统一持有（取消一方的
  独立使用），否则证明签发与核销会分属两本账；
- 工具的“业务级 HITL”（动作注册表）与治理门级 HITL 叠加时以治理门为外层。
