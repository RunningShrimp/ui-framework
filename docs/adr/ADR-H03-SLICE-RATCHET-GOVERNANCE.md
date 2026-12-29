# ADR-H03: 架构边界治理采用垂直切片 + diff/audit 双模式 + 单调棘轮基线

状态:Superseded by ADR-018 / ADR-024 (2026-12-28) · 原状态:已采纳(2026-12-12,Round 263) · 关联:ai-native §3/§8.2、AGENTS.md §2 红线

> **历史归档说明**：原 `crates/forma-harness/src/arch_gate.rs` 已迁出删除；现行 L0–L4 DAG、依赖登记与 `unsafe` 边界门禁统一由 `crates/forma-cli/src/arch_lint.rs`（`cargo run -q -p forma-cli -- arch-lint`）基于 `cargo metadata` 执行。

## 背景
内核六层 DAG 与切片边界靠文档约定必然概率性遵循并腐化;一刀切全仓硬阻断则让存量历史债淹没内环,Agent 无法聚焦本次改动。

## 决策
**`forma arch-lint --mode diff`(只拦新增违例)/ `--mode audit`(全仓扫描)双模式 + 单调棘轮基线**:基线只可收紧不可放松,带 TTL 过期与语义指纹防篡改守卫;存量违例冻结在基线内,新增违例一律阻断。

## 放弃方案
- 仅靠文档约定:概率性遵循,必然腐化。
- 一刀切全仓硬阻断:存量债淹没内环信号,干扰 Agent 聚焦。

## 实现落点
- `crates/forma-harness/src/arch_gate.rs`:`Violation.fingerprint: String` 语义指纹 + 基线对拍;TTL 与防篡改守卫(PHASE-8-ARCH-LINT-RATCHET-M1~M3,指纹对拍提交 d5ca7b2)。
- `forma-cli arch-lint` 子命令双模式;`cargo run -q -p forma-cli -- arch-lint` 已入提交门禁(AGENTS.md §1)。

## 后果
基线文件成为受管制品,收紧须随重构提交;TTL 保证冻结债定期被重新审视而非永久豁免。
