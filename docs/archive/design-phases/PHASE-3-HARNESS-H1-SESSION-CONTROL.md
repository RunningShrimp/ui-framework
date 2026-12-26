# PHASE-3 · HARNESS-H1:会话控制面(状态机 / 四维熔断 / 观察折叠 / 检查点 / 升级简报)

> 规范锚点:`docs/architecture/ai-native-harness-and-governance.md` §1.3(控制面 crate)、§3(五态状态机)、§5.2(三级检查点)、§5.3(四维熔断 + Doer/Reviewer)、§5.4(有界升级简报)。
> 里程碑:H-M1(纯逻辑控制面)。H-M2(Git Worktree/Shadow Ref、SQLite 租约、CLI 投影)不在本里程碑。

## 1. 范围与边界

新建 `crates/forma-harness`(L6):

- 只依赖 `forma-kernel`(`CheckpointId`);不依赖前端/平台 crate,零 `unsafe`;
- 提供确定性状态机、四维熔断器、观察折叠器、检查点登记与升级简报渲染;
- 不落盘、不执行 git、不调度进程——这些属于 H-M2 的副作用层,方便在 CI 与单测中以纯函数验证。

## 2. 会话状态机(§3)

`SessionState`: `Constrain → Inform → Verify → Correct → Escalate | Done`。

| 动作 | 迁移 | 熔断判定 |
| --- | --- | --- |
| `begin_work` | Constrain → Inform | — |
| `record_step(tokens)` | → Inform | 步数 > 25 → `MaxSteps`;tokens ≥ 120k → `BudgetExhausted`;≥ 96k → `ConvergeWarning` |
| `note_failure(fp)` | → Verify | 同指纹连续 2 次 → `RepeatFingerprint` |
| `retry_self_heal()` | → Correct | 3 次 → `SelfHealExhausted` |
| `mark_verified()` | → Verify,清空失败计数 | — |
| `record_review(verdict)` | Approve → Done;首拒 → Correct;二次拒 → `ReviewerRejected` | — |
| `escalate_active(reason)` | → Escalate | — |

阈值常量(`max_steps=25`、`max_budget=120k`、`self_heal=3`、`fingerprint=2`)是护栏而非配置(与 AGENTS.md 红线 5 同口径)。

## 3. 四维熔断(§5.3)

- 步数:`MAX_STEPS = 25`;
- 预算:`MAX_BUDGET_TOKENS = 120_000`,80% 注入 `ConvergeWarning`(禁止新增探索);
- 自愈:`MAX_SELF_HEAL_RETRIES = 3`;
- 重复指纹:`REPEAT_FINGERPRINT_LIMIT = 2`(Doom Loop)。

任一触发即进入 `Escalate` 并记录 `EscalationReason`(供简报与遥测一致化:`MAX_STEPS` / `BUDGET_EXHAUSTED` / `SELF_HEAL_EXHAUSTED` / `REPEAT_FAILURE_FINGERPRINT` / `REVIEWER_REJECTED`)。

## 4. 观察折叠(§2.2 Context Engineering)

`ObservationLog`:保留最近 `KEEP_RECENT_ROUNDS = 5` 轮原文,更早轮次折叠为摘要;摘要硬上限 `MAX_SUMMARY_CHARS = 1200`,超出以 `…` 截断——防止摘要本身撑爆上下文窗口。

## 5. 检查点编排(§5.2)

`CheckpointRegistry` 登记 Level A(代码 Shadow Ref 名)+ Level B(`kernel::CheckpointId`)联合锚点:

- `create(step, code_ref, kernel, green)`;`green` 为真时更新 `last_green`;
- `rollback_target()` 只返回最近全绿检查点(实验检查点不会覆盖回滚目标);
- Level C(会话状态持久化)在 H-M2 以 SQLite 落地,本层只维护内存索引。

## 6. 有界升级简报(§5.4)

`EscalationBrief::render()` 输出一页 Markdown:任务号 + 退出码 6、触发原因与细节、消耗步数/Token/耗时、已验证项、精确阻塞点、根因假设、建议选项(A/B/C);

- 硬预算 `MAX_BRIEF_TOKENS = 1500`(按 4 char/token 估算),超出截断并标 `…`;
- 可选区块(阻塞点/假设/选项)为空时省略。

## 7. 测试清单(14)

状态机与熔断:`steps_over_max_escalate_and_rollback_reason_is_stable`、`budget_crossing_eighty_percent_warns_then_exhausts`、`same_failure_fingerprint_twice_breaks_the_doom_loop`、`self_heal_retries_give_up_after_three_attempts`、`reviewer_rejects_once_then_second_reject_escalates`、`approve_moves_session_to_done_and_freezes_fuses`;
观察折叠:`keeps_the_five_most_recent_rounds_verbatim`、`summary_is_capped_and_never_exceeds_budget`、`fewer_than_five_rounds_need_no_collapsing`;
检查点:`last_green_tracks_only_green_checkpoints`、`non_green_checkpoint_does_not_overwrite_rollback_target`;
简报:`brief_carries_reason_exit_code_and_options`、`oversized_brief_is_truncated_within_token_budget`、`empty_optional_sections_are_omitted`。

## 8. 验证与门禁

- `cargo test -p forma-harness`(14);workspace 全量、fmt、clippy `-D warnings`、no_std 线、podman Linux 容器复跑;
- `examples/session_demo.rs` 走查「11 步 → 相同指纹二连 → 熔断 → 简报 + 回滚目标」并打印简报(≈95 tokens)。

## 9. 后续(H-M2)

1. `git` Shadow Ref 写入/恢复(`refs/forma-checkpoints/*`)与 Worktree 池;
2. SQLite 会话状态机 + 15 分钟任务租约(续期/过期恢复);
3. `forma` CLI 投影(`checkpoint create|list|diff|restore`)与 MCP `forma/checkpoint_*` 工具;
4. Reviewer 独立上下文的拉起协议与四份客观证据打包。
