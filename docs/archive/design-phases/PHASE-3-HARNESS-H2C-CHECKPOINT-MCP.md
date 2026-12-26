# H-M2 第三刀:检查点 MCP 工具面(详细设计)

> 规范锚点:ai-native §5.2(三级原子检查点)、§5.3(风险分级)、§2.3(工具目录)。
> 前置:H-M2 第一刀 `git.rs`(提交 `d3cb747`)、第二刀 `forma checkpoint` CLI(提交 `28d34bb`)。

## 1. 问题

检查点能力此前有两个入口:CLI(`forma checkpoint ...`)与库函数(`GitRepo`)。
Agent 侧没有工具面,意味着 MCP 会话无法自主创建/回滚检查点,只能人工在终端操作。
若再为 MCP 写一套实现,会出现「CLI 与工具行为漂移」。

## 2. 方案:单一执行体 + 薄工具适配

```
CLI(参数解析/退出码)      MCP(JSON schema/风险分级/HITL)
        \                      /
         v                    v
   forma_harness::checkpoint::CheckpointCommand  ← 唯一命令模型
                    |
                    v
        forma_harness::checkpoint::execute  ← 唯一 git 语义实现
```

- `CheckpointCommand::{Create, List, Restore, Diff}` 携带 `repo: PathBuf`(工具侧
  缺省 `.`,CLI 侧来自 `--repo`);
- `execute(&CheckpointCommand) -> Result<String, FormaError>` 是 CLI 与工具共用的
  唯一实现(命令内不依赖 stdin/stdout);
- CLI 的 `run()` 简化为 `execute(command).map_err(CliError::from)`,删除重复的
  `find_shadow`/分支逻辑。

## 3. 工具面

| 工具名 | 风险分级 | 语义 |
| --- | --- | --- |
| `forma/checkpoint_create` | `ReadOnly` | 在 HEAD 上创建 Shadow Ref |
| `forma/checkpoint_list` | `ReadOnly` | 列出会话检查点 |
| `forma/checkpoint_diff` | `ReadOnly` | 工作树相对检查点的 diff --stat |
| `forma/checkpoint_restore` | `ReversibleMutation` | 恢复索引与工作树(不动 HEAD) |

- `restore` 走 `require_hitl_approval`:宿主未配置 HITL 策略时由宿主决定是否放行,
  内核只保证「凭 `HitlApprovalProof` 才能执行 Destructive/Reversible 类写操作」的
  判定入口存在;
- payload 校验在触达 git 之前完成(缺 `session`/`step` 直接 `InvalidOperation`),
  失败不产生任何 ref。

## 4. 兼容性与风险

- Shadow Ref 命名空间 `refs/forma-checkpoints/<session>/<step:03>`,与 CLI 完全一致;
- `execute` 只读 git 仓储、不写 `.git` 之外的文件;`restore` 只动索引/工作树;
- 工具面不暴露 `delete`/`prune`(留给治理作业,避免 Agent 误删历史);
- 后续:Worktree 池与 SQLite 15 分钟租约(§5.2 Level B)在 H-M3 接入。

## 5. 验收

- `tool_catalog_declares_expected_risk_tiers`:四个工具的风险分级正确;
- `create_then_list_through_tool_interface`:工具面创建后可列出(与 CLI 共享实现);
- `missing_session_is_rejected_before_git`:参数缺失在 git 前被拒;
- CLI 4 单测(`forma-cli`)+ harness 20 单测全绿,行为一致;
- workspace 四门禁 + podman Linux + 交叉检查照旧。
