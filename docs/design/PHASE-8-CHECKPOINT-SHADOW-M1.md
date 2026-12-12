# PHASE-8-CHECKPOINT-SHADOW · 实现盘点(§5.2 Level A 已落地,无新增代码)

规范出处:`docs/architecture/ai-native-harness-and-governance.md` §5.2(606–626 行)。
本文件替代同轮早前误立的 M1 详设:动工前盘点发现 Level A Shadow Refs 检查点**已完整实现**,
CLI/MCP/内核三层齐备,重复开发已回退(`crates/forma-cli/src/checkpoint.rs` 草稿及 lib.rs
重复接线全部撤销,276/0 绿)。

## 现状盘点(提交 e35415a 时点)

- **执行体**:`crates/forma-harness/src/checkpoint.rs` —— `CheckpointCommand`
  {Create/List/Restore/Diff} + `execute()` 是 CLI 与 MCP 工具共用的唯一执行体;
  Shadow Ref 写入 `refs/forma-checkpoints/<session>/<step>`,零污染正式提交史。
- **状态机辅助**:`crates/forma-harness/src/checkpoints.rs` —— Level A ref 名、
  Level C 状态机字段(last_green_checkpoint 等)。
- **CLI**:`forma checkpoint <create|list|restore|diff> --repo <path> [flags]`
  (`crates/forma-cli/src/lib.rs::parse_checkpoint` + `Command::Checkpoint` 分派)。
- **MCP 工具族**:`TOOL_CHECKPOINT_CREATE/LIST/RESTORE/DIFF` 经
  `command_from_call` 同源接入。
- **演练闭环**:`run_checkpoint_drill`(lib.rs ~935 行)在 L1 前置实测
  (PHASE-8-L1-PREREQ-MEASURED-M1)中做 create→list→restore 三步冒烟。

## M2 候选(真正未覆盖的增量)

1. Level C:`.forma/harness-state.sqlite` 持久化 task_id/lease_expires_at/step_count/
   token_spent(租约默认 15 分钟、进展续期 5 分钟,§5.2 末段)。
2. `--scope` 参数显式化与 Level B(内核 `CheckpointId`+TransactionLog COW)接通。
3. 外环全绿后「初始基线→最终检查点」整理为单一原子 Conventional Commit 的 squash 工具。
