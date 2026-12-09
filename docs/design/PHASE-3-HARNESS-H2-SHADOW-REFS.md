# PHASE 3 · Harness H-M2 第一刀:Git Shadow Ref 检查点

> 规范锚点:ai-native §5.2(三级原子检查点;Level A = Shadow Ref,零污染提交史)。
> 上一里程碑:[PHASE-3-HARNESS-H1-SESSION-CONTROL.md](PHASE-3-HARNESS-H1-SESSION-CONTROL.md)。

## 1. 为什么是 Shadow Ref

Rollback 必须在 **<50ms、零污染、可并发** 的前提下恢复提示词、工具调用与工作树
(ai-native §5.2)。Level A 用 git 私有命名空间承载「实验状态」:

- 命名:`refs/forma-checkpoints/<session>/<step:03>`,例如
  `refs/forma-checkpoints/sess-1/003`;
- 写入:`git update-ref <name> <HEAD-sha>` —— 只建引用,不动 `HEAD`、不产生提交;
- 恢复:`git read-tree --reset -u <sha>` —— 只回滚索引与工作树,提交史不变;
- 清理:`git update-ref -d <name>`;会话结束用 `prune_session` 批量清空。

失败实验被拒后,引用可整体删除,仓库历史里**不会留下任何痕迹**。

## 2. 实现(`crates/forma-harness/src/git.rs`)

| 类型/函数 | 语义 |
| --- | --- |
| `GitRepo::new(root)` | 仓库句柄,所有 git 调用经同一入口,错误统一 `FormaError::InvalidOperation` |
| `head()` | `git rev-parse HEAD` |
| `create_shadow_ref(session, step)` | 校验会话名 → `update-ref` 指向当前 `HEAD` |
| `list_shadow_refs(session)` | `for-each-ref --format=%(refname) %(objectname)` 解析并按名排序 |
| `restore_worktree(&ShadowRef)` | 校验前缀 → `read-tree --reset -u` |
| `delete_shadow_ref` / `prune_session` | 单删/整会话清理 |
| `shadow_ref_name(session, step)` | 命名规则集中一处 |

**输入校验**:会话名仅允许 `[A-Za-z0-9_-]{1,64}`;恢复/删除只接受
`refs/forma-checkpoints/` 前缀的引用,防止误操作 `refs/heads/*`。

## 3. 测试(3 个,临时仓库)

- `shadow_ref_roundtrip_restores_worktree_without_moving_head`:两个提交状态间建检查点,
  恢复后工作树内容回到旧状态且 `HEAD` 不动;
- `list_and_prune_scoped_to_session`:两个会话的引用互不串扰,`prune` 只清本会话;
- `invalid_session_and_foreign_ref_are_rejected`:非法会话名与外来 ref 均被拒绝。

## 4. 边界与后续

- 本刀只覆盖 Level A 的 git 封装;**Worktree 池**、SQLite 租约(H-M2 后续)与
  `forma checkpoint` CLI / MCP 工具投影尚未接线;
- Kernel 检查点(`kernel::CheckpointId`)与 Shadow Ref 的绑定仍由
  `CheckpointRegistry` 负责,两套编号在 `Checkpoint` 结构里联合登记。
