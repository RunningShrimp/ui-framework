# Phase 3 · AX-M6 工具执行治理门

> 日期:2026-12-10 · 状态:已落地 · 锚点:ai-native §4、core-engine §6.3、ADR-006
> 代码:`crates/forma-ax/src/governance.rs` · 示例:`crates/forma-ax/examples/governance_demo.rs`

## 1. 问题

内核已有 RiskTier / HitlLedger / TransactionLog / `require_hitl_approval` 四块积木,
但"工具调用"仍散落在各宿主里:谁来做"未登记即拒绝"、谁保证可逆操作有检查点、
谁把拒绝也留痕?缺一个统一入口,规范里的治理承诺就无法被回归测试钉住。

## 2. 契约

`GovernanceGate::execute(tool, params, proof, tick_ns, handler)`:

| 风险等级 | 执行前 | 执行后 | 审计裁决 |
| --- | --- | --- | --- |
| 未登记 | 直接拒绝 | 不执行 | `blocked` |
| `ReadOnly` | 无 | 无检查点 | `allowed` / 失败 `blocked` |
| `ReversibleMutation` | `TransactionLog::begin_reversible` | 成功 commit / 失败 rollback → 检查点 | `allowed` / `blocked` |
| `Destructive` | `require_hitl_approval` + `HitlLedger::redeem`(一次性) | 执行 | `approved` / 拒绝 `blocked` |

审计记录 `AuditRecord { seq, tick_ns, tool, risk, verdict, checkpoint, params_digest }`:
- `seq` 全局单调不复用;台账上界 `MAX_AUDIT_RECORDS = 1024`(超限淘汰最旧);
- 参数只留 FNV-1a 64 位摘要,明文参数不入日志(降低敏感数据面);
- **拒绝也落审计**(未登记/缺证明/证明重放/执行失败/回滚)。

## 3. 不变量与回归测试

1. 未登记工具必拒绝且不执行 → `unregistered_tool_is_denied_and_audited`;
2. 只读直通不产生检查点 → `readonly_tool_runs_without_checkpoint_and_audits_allowed`;
3. 可逆成功提交、审计带检查点 → `reversible_tool_commits_checkpoint_and_audits_allowed`;
4. 可逆失败回滚且审计 `blocked` → `reversible_failure_rolls_back_and_audits_blocked`;
5. 破坏性缺证明被拒且 handler 未被调用 → `destructive_without_proof_is_blocked_without_execution`;
6. 破坏性证明一次性(重放被拒且落审计) → `destructive_with_valid_proof_runs_once_and_cannot_be_replayed`;
7. 审计序号单调、容量上界 → `audit_log_keeps_monotonic_sequence_and_caps_records`;
8. 参数摘要稳定且可区分 → `params_digest_is_stable_and_distinguishes_params`;
9. 按工具过滤 → `records_for_filters_by_tool`。

## 4. 集成点

- `AxServer` 的工具目录(`AgentToolSpec.risk_tier`)是风险等级的权威来源:
  宿主在启动时 `register_tool(spec.name, spec.risk_tier)`,调用统一经 `execute`;
- ax-example 的 UI-as-API 行动声明可在 handler 内调 `gate.execute("ui_action:<id>", ...)`,
  破坏性行动由审批盾 `HitlLedger::confirm` 预签发证明;
- 审计导出维持 JSON 友好(字段全公开 + `AuditVerdict::as_str`),供宿主写 JSONL。

## 5. 边界

- 本门不实现"人类如何被通知":审批盾 UI 在 events/tree 层,宿主负责把
  `PendingApproval` 渲染成可点击的受保护控件;
- 事务检查点只记录,不执行快照回放(CheckpointLedger 属后续里程碑);
- 并发调用未建模(L6 宿主单线程驱动);多线程宿主需在外层串行化。
