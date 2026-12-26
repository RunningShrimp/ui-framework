# PHASE-8 · `forma/check_arch` M1(族 4 · 确定性门禁与测试)

## 1. 规范锚点与目标

- ai-native §2.3 族 4 行:`forma/check_arch` | ReadOnly | ≤ 50 违例 / ≤ 2,000 tok | 执行垂直切片边界门禁(默认 `mode="diff"`,支持 `mode="audit"`)并对照棘轮基线。
- §2.1 单源同构:MCP Tool 的执行处理器与 CLI 子命令共享同一 Rust 核心(不得出现两份规则实现)。
- AGENTS.md 红线 1/2/2b + 外部依赖登记对拍 = 现有 `forma arch-lint` 执行体(crates/forma-cli/src/arch_lint.rs)。

**M1 目标**:把 arch-lint 规则核心(Violation/白名单表/discover_crates/dependency_names/lint_crate/render)下沉到 `forma-harness::arch_gate` 作为唯一真源;`forma arch-lint` CLI 变薄绑定(保留 CliError/退出码);harness 新增 `forma/check_arch` MCP 工具面直接调同一核心。

## 2. 工具契约

```rust
pub struct CheckArchCommand {
    /// 仓库根(绝对路径)。
    pub repo: String,
    /// "diff"(默认)或 "audit";M1 两态同一扫描,diff 的 git 范围收紧延后 M2。
    pub mode: Option<String>, // "diff" | "audit"
}
pub fn execute(command: &CheckArchCommand) -> Result<String, FormaError>;
pub struct ArchGateProvider; // AgentToolProvider,ReadOnly,TOOL_CHECK_ARCH = "forma/check_arch"
```

- 输出:`arch-gate: clean (N crates checked)` 或逐行 `- {crate}: dep \`{dep}\` violates {rule}` + `arch-gate: K violations` + 缩窄提示;对拍表外 crate 追加 `arch-gate: M crate(s) not in boundary map (unlinted): …`(B-2 修订,见 §5)。
- 硬上限:违例 ≤ 50 条,超限截断并附 `truncated: N -> 50; narrow_hint`;全文 ≤ 2,000 字符。
- 错误:`repo` 不存在/无 `crates/` → FormaError::InvalidOperation(usage 语义)。
- mode 非法值拒绝。

## 3. 下沉与同构

- `crates/forma-harness/src/arch_gate.rs`:核心类型与函数(自 cli 原文迁移,规则零改动)。
- `crates/forma-cli/src/arch_lint.rs`:改为 `pub use forma_harness::arch_gate::{…}` 薄绑定 + `run_arch_lint`(CliError::usage 包装)+ exit_code(绑定 EXIT_OK/EXIT_ARCH_OR_LINT)。CLI 测试保留 clean_workspace_passes 集成线;规则单测迁至 harness。
- 红线核查:harness 已依赖 forma-kernel(FormaError/PayloadValue),无新增反向依赖;arch-lint CLI 仍只依赖 harness。

## 4. 测试计划(harness +6)

1. clean_workspace_passes(真仓全绿)。
2. kernel_external_dependency_is_a_violation(rule=external-registry)。
3. engine_dependency_on_render_is_a_violation(rule=red-1/2/2b)。
4. execute_clean_repo_reports_crate_count。
5. execute_rejects_bad_mode。
6. execute_truncates_over_cap(>50 违例截断 + narrow_hint)。
7. usage_error_when_no_crates_dir。

CLI 侧保留既有 clean_workspace_passes(经薄绑定复用核心)。

## 5. B-2 修订(2026-12-13,评审 ui-framework-REVIEW-2026-12-13)

原实现只解析 `[dependencies]` 段,`[target.'cfg'.…]`/dev/build 段是逃逸面(kernel 加 `[target.'cfg(any())'.dependencies]` bypass 后 clean exit 0);白名单外 crate 直接静默跳过。修订:`dependency_names` 覆盖全部 `*dependencies` 表与嵌套子表头(子表键 version/features 不当依赖名,去重保序);`ArchLintOutput` 增 `unlinted: Vec<String>`,`run_arch_scan` 对 `allowed_path_deps` 为 None 的 crate 记入并在渲染尾部显式列出(退出码不变,`unlinted_note()` 为空时零输出保持既有 clean 行格式);测试 +3(target_section_dependency_is_linted / nested_dependency_table_declares_dep_without_feature_keys / unlinted_crates_are_reported_not_skipped_silently,arch_gate 合计 10)。

## 6. 非目标(M2+)

- diff 模式的 git 变更范围收紧、`.forma/ratchet-baseline.json` 棘轮对照。
- 垂直切片边界(`@slice/<name>` import 图)扫描——现 M1 仅红线 1/2/2b + 外部依赖登记(与 arch-lint 同口径)。
- run_tests 编排壳(独立后续里程碑)。
