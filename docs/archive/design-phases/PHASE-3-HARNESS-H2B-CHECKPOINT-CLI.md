# PHASE 3 · Harness H-M2 第二刀:`forma checkpoint` CLI

> 规范锚点:ai-native §5.2(Level A Shadow Ref)。上一刀:
> [PHASE-3-HARNESS-H2-SHADOW-REFS.md](PHASE-3-HARNESS-H2-SHADOW-REFS.md)。

## 1. 命令面

```
forma checkpoint create  --session <s> --step <n> [--repo <path>]
forma checkpoint list    --session <s> [--repo <path>]
forma checkpoint restore --session <s> --step <n> [--repo <path>]
forma checkpoint diff    --session <s> --step <n> [--repo <path>]
```

- `--repo` 缺省为当前目录;git 语义全部委托 `forma_harness::GitRepo`,CLI 只做参数
  解析与输出编排——MCP 工具(H-M2 第三刀)将复用同一 `run()` 逻辑,避免行为漂移。
- `create` 输出 `created <ref> -> <sha>`;`list` 每行 `<ref> <sha>`;`restore` 输出
  `restored <ref> (<sha>)`;`diff` 输出工作树相对检查点的 `git diff --stat`,无改动
  时输出 `(no changes against checkpoint)`。

## 2. 退出码

| 码 | 含义 |
| --- | --- |
| 0 | 成功 |
| 2 | 用法错误(缺参数/未知 flag/非法 --step) |
| 3 | 运行时失败(git 错误、检查点不存在、非法会话名) |

> **作废(H-M4 更正留痕)**:上表「用法错误 = 2、运行时失败 = 3」自 H-M4 起作废。原因:与规范
> ai-native §2.4 的确定性退出码表冲突(2 = `ARCH_OR_LINT_VIOLATION`,3 =
> `ERGONOMIC_INVARIANT_FAIL`),且规范明令「严禁各子命令自行发明冲突状态码」。现行口径:用法错误与
> 运行时失败统一返回 **1**(`RUNTIME_OR_ENV_ERROR`);完整七值表见
> [PHASE-3-HARNESS-H4-BENCH-GATE.md](PHASE-3-HARNESS-H4-BENCH-GATE.md) §2.7。行为变更:`forma checkpoint`
> 的失败退出码由 2/3 改为 1,调用方若按旧码分支需同步。

## 3. 测试(4 个)

- `missing_session_is_usage_error` / `unknown_flag_is_usage_error`(解析层);
- `checkpoint_lifecycle_roundtrip`:临时仓库 create → list → 改文件 → diff 含 `a.txt`
  → restore 后文件内容回到旧值;
- `restore_unknown_step_fails_with_exit_code`:不存在步骤返回 1(H-M4 起见 §2 作废说明)且消息含
  `checkpoint not found`。

真实仓库冒烟:`forma checkpoint create/list` 于本仓库 HEAD 上跑通,验证后立即
`git update-ref -d` 清理,不留残留引用。

## 4. 边界

- 未做 `delete`/`prune` 子命令(harness 已有对应函数,待 CLI 投影);
- 未接 MCP 工具与 Worktree 池/SQLite 租约(H-M2 后续刀);
- 输出为纯文本,暂不提供 `--json`(先保证行为正确,再谈机器可读面)。
