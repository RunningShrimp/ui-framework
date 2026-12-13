# PHASE-7 · CLI AUDIT M1(`forma audit`)

规范锚点:core-engine L146(dev/inspect/audit/bench/fix/docs 命令族)、§6.1 EI-01/02/03/04/08 人体工学不变量;实现基座 `forma_ax::audit::audit_with`(AX-M5,c4ae283)。

## 1. 目标与非目标

- **目标**:CLI 一次性运行 EI 静态审计,输出「错误即 Prompt」式违规行(精确到 `@eN` 与修复建议)。
- **M1 非目标**:退出码门禁(`--gate`,留 H 系列后续)、`--fix` 自动修复、对比度像素采样(需渲染帧)。

## 2. 设计

- `crates/forma-cli/src/audit.rs`:
  - `AuditConfig { min_target_px: f32 }`,默认 24.0,`validate` 要求 > 0;
  - `run_audit(&AuditConfig) -> Result<String, FormaError>`:复用 `inspect::build_scene` 场景 + 追加一个 10×10 Button(带名,保证确定性触发 EI-01 目标尺寸违例),tick 一帧后 `audit_with(engine, min_target_px)`;
  - 输出:首行 `audit: {checked} checked, {n} violations`,每条违例 `- {invariant} @e{index}: {message}`;零违例时 `audit: clean ({checked} checked)`。
- `lib.rs`:`audit` 子命令,仅 `--min-target-px` 旗标。

## 3. 测试

- 默认场景必触发 1 条 EI-01(小目标按钮);`min_target_px` 收紧到 8.0 时同一场景转 clean;`min_target_px=0` 被 validate 拒绝。

## 3b. 更正留痕(2026-12-11)

M1 曾将违例退出码设为 0(不区分)且 docs 速查表自造 1 usage 口径;规范 ai-native §2.4 明确 `3 = ERGONOMIC_INVARIANT_FAIL`。已改为:违例输出退出码 3(`audit::exit_code`),零违例 0。

## 3c. M-2 修订(2026-12-13,评审 ui-framework-REVIEW-2026-12-13)

§3b 的 `audit::exit_code` 原实现对**渲染文本**做 `contains(" violations")` 嗅探;矩阵 JSON 信封是紧凑序列化(`"verdict":"violations"` 不含空格子串),导致 `audit --matrix --json` 红判 exit 0(评审附录A重放)。修订:`run_audit` 返回 `AuditOutcome { text, violations }`,`exit_code(violations: usize)` 由结构化违例数决定退出码;矩阵路径由 `MatrixOutcome.violations.len()` 直接供数。回归测试:`tests::audit_matrix_json_verdict_drives_exit_status`(派发层)与 `audit::tests::compact_json_envelope_carries_no_sniffable_violations_word`(回归锚)。e2e 重放:`--matrix fast --json` exit 3、text exit 3、`--min-target-px 8` exit 0。

## 4. 门禁

fmt/clippy `-D warnings`/`cargo test --workspace` + podman Linux + kernel no_std。
