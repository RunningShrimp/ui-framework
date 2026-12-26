# PHASE-8-CHECKPOINT-FINALIZE-M2 · 检查点整理为单原子提交(ai-native §5.2)

规范出处:ai-native-harness-and-governance.md §5.2 Shadow Refs 末段——探索中的 10–20 个
中间检查点,仅当任务全部通过外环与 Reviewer 审查后,由 Harness 基于「初始基线 → 最终
全绿检查点」整理为 **1 个干净的原子 Conventional Commit**。

## 形态

- `crates/forma-harness/src/git.rs` 新增 `GitRepo::finalize(base_session, base_step,
  head_session, head_step, message) -> Result<String, FormaError>`:
  1. 解析 base/head 两个 shadow ref 提交(不存在 → `InvalidOperation`);
  2. `head_tree = rev-parse <head>^{tree}`;`base_parent = rev-parse <base>^`(无父则省略 -p);
  3. `commit-tree <head_tree> -p <base_parent> -m <message>` → 返回干净提交 id。
  不移动 HEAD、不删 shadow refs(留给显式 prune),纯 plumbing 只读+新对象。
- `CheckpointCommand::Finalize { repo, base_session, base_step, head_session, head_step,
  message }` + execute 分支(输出 `finalized <id>`)+ risk_tier=ReadOnly。
- CLI `forma checkpoint finalize --repo <path> --base <s>/<n> --head <s>/<n>
  [--message <m>]`(默认 message "feat: finalized checkpoint range")。

## 测试

- 临时仓库:base(步 1)→ 两次探索检查点 → head(步 3);finalize 产出的提交树与 head
  一致、父提交与 base 的父一致;message 正确;head=base 时产出无父提交?——不允许,
  base==head 报 InvalidOperation(无从整理)。
- base 不存在 → 报错含 `checkpoint not found`。
- CLI 分派 exit 0 与输出形状。

## 验证

`cargo test -p forma-harness --lib checkpoint && cargo test -p forma-cli --lib checkpoint`
→ fmt/clippy/gate.sh/cross-check.sh → 提交。
