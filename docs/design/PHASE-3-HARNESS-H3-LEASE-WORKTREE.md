# H-M3:Worktree 池与任务租约(详细设计)

> 规范锚点:ai-native §5.1(L1 Git Worktree Pool)、§5.2 Level C(LangGraph/Liza 租约)、
> §6.4(并发上限 L1=1 / L2=2–4 / L3≤8)。前置:H-M2(`d3cb747`/`28d34bb`/`01d4a7f`)。

## 1. 问题

检查点解决了「回到全绿态」,但没有解决**并发隔离**与**僵尸任务**:
- 两个 Agent 任务同时改同一工作树会互相踩踏未提交修改;
- 进程崩溃后,任务占用的资源无人回收,状态丢失。

## 2. Worktree 池(§5.1 L1)

- 每个任务独占 `<repo>/.forma/worktrees/<task-id>` + 临时分支 `agent/<task-id>`
  (基于 `HEAD`),主工作树与 `main` 不被触碰;
- `task-id` 白名单 `[a-z0-9-]{1,64}`,在触达 git 之前校验(防路径穿越/ref 注入);
- 并发上限保守取 **4**(§6.4 L2 上限),超限拒绝而非排队;
- release 用 `git worktree remove --force` + `git branch -D agent/<task>`;
  丢弃未提交内容前,调用方必须先打 Shadow Ref 检查点;
- 环境坑:macOS `/var → /private/var` 符号链接会让路径前缀判断失效,
  列表时对 root 与条目路径做 `canonicalize`。

## 3. 任务租约(§5.2 Level C)

- 状态行:`task_id / lease_expires_at_ms / step_count / token_spent /
  last_green_checkpoint / failure_fingerprints / collapsed_history`;
- 默认 15 分钟租约;每轮有效进展续期 **+5 分钟**(从当前到期时刻延长);
- 单任务单持有者:未过期租约拒绝二次 acquire;到期后可重新取得;
- `reap(now)` 回收过期租约并返回任务 id,供编排器恢复至 `last_green_checkpoint`;
- 同时跟踪 ≤64 个任务(护栏,防状态文件无界增长)。

## 4. 与规范的偏差(留痕)

规范把 Level C 载体写作 `.forma/harness-state.sqlite`。本实现用
**`.forma/harness-state.json`(原子写:临时文件 + rename)** 代替,原因:
- Harness 在交叉检查里是 14 个可移植 crate 槽位之一,SQLite(C 构建)会破坏
  windows-gnu/android 类型检查门禁;
- JSON 快照由 `serde_json`(纯 Rust)提供,语义等价(原子替换、崩溃一致);
- SQLite 后端留作后续**可选特性**,不作为默认,也不改变对外 API。

**作废口径**:此前计划中「SQLite 15 分钟租约」的表述作废,以本节 JSON 载体 + 租约语义为准。

## 5. 工具面(与检查点工具同构)

| 工具名 | 风险分级 |
| --- | --- |
| `forma/worktree_acquire` | `ReversibleMutation` |
| `forma/worktree_list` | `ReadOnly` |
| `forma/worktree_release` | `Destructive`(必须 HITL 证明) |
| `forma/lease_renew` | `ReversibleMutation` |

## 6. 验收

- 6 个 lease 单测(二次 acquire 拒绝/到期重取/续期 +5 分钟/过期拒绝/回收/持久化与坏 id);
- 6 个 worktree 单测(创建/列表/重复拒绝/释放/超限/坏 id);
- 3 个工具测试(目录分级/acquire+list/release 无 HITL 被拒);
- workspace 455 测试 macOS + podman Linux 双绿;交叉检查 14 slots × 2 目标绿。
