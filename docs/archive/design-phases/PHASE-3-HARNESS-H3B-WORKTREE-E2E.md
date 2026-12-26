# H-M3b · Worktree 端到端走查(验收)

> 依据:ai-native §5.1 L1(每任务独立工作树)+ §5.2 Level A(Shadow Ref 检查点)。
> 结论:示例 `crates/forma-harness/examples/worktree_e2e.rs` 一次跑通,主工作树零污染。

## 链路

```
WorktreePool::acquire(task)
  → git worktree add .forma/worktrees/<task> -b agent/<task> HEAD
  → 工作树内改文件 + git commit(分支 agent/<task> 前进)
  → execute_checkpoint(Create{repo: 工作树, session, step})
      → refs/forma-checkpoints/<session>/<step:03> 指向该提交(HEAD 不动)
  → 断言:主 HEAD 未移动 / 主受跟踪文件干净 / 文件只存在于工作树
  → WorktreePool::release(task)
  → git worktree remove --force + git branch -D agent/<task>
  → 断言:目录与分支消失,主 HEAD 仍不变
```

## 运行

```bash
cargo run -p forma-harness --example worktree_e2e
```

输出末行:`worktree e2e: OK (main HEAD <sha> unchanged)`。

## 验收点

| # | 断言 | 说明 |
|---|---|---|
| 1 | 工作树提交推进 `agent/<task>`,主 HEAD 不动 | 隔离性 |
| 2 | `git status --porcelain --untracked-files=no` 干净 | 主树受跟踪文件无污染 |
| 3 | 检查点 ref 形如 `refs/forma-checkpoints/<session>/001` 且指向工作树 HEAD | Level A 语义 |
| 4 | release 后目录/分支消失 | 资源回收 |

## 已知边界

- 走查要求当前目录是 git 仓库(非仓库环境打印 `skip` 并退出 0);
- 分支名含进程号,避免与并行任务冲突;
- 工作树根 `.forma/worktrees/` 已在 `.gitignore` 中(未跟踪),主树状态断言不受影响。
