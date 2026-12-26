# PHASE-8-CLI-AUDIT-MATRIX-JSON-M1 — `forma audit --matrix --json` 无头信封

规范出处:ai-native §8.1 Step 5(外环 Failure Artifact 为 <1.2k Tokens JSON)、§2(无头 CLI 输出契约)。

## 目标
`forma audit --matrix --json` 输出与 text 版同判的 JSON 信封,退出码契约不变。

## 改动面
- `crates/forma-cli/src/audit_matrix.rs`:把 `run_matrix_audit` 的执行段提取为 `run_matrix_collect() -> Result<MatrixOutcome, FormaError>`;`MatrixOutcome{scenarios: usize, violations: Vec<MatrixFinding>}`,`MatrixFinding{index: usize, combo: String, invariant: String, node: usize, message: String}`。`render_matrix_text(&MatrixOutcome)`(现文本逐字符不变)与 `render_matrix_json(&MatrixOutcome)`(serde_json,无外部依赖新增——复用 metrics.rs 同款手写/serde 现状,以 audit/metrics 现有 JSON 实现方式为准,保持一致)。json 形状:`{"command":"audit-matrix","scenarios":N,"verdict":"clean|violations","violations":[{"index","combo","invariant","node","message"}]}`。
- `crates/forma-cli/src/lib.rs`:audit 派发加 `--matrix --json` 组合(M2 中 fix/report 语义不变);无 --json 走 text。

## 非目标
不加 `ci` 档、不扩 5-DLP、不改违例判定逻辑。

## 验收
1. `forma audit --matrix --json` 输出可 `json.load`,verdict/scenarios 与 text 版一致。
2. clean 情形 verdict="clean",violations=[]。
3. 既有 text 输出字节不变(现有测试全绿 + 新增 json 断言 ≥2 个)。
4. 门禁:cargo fmt/clippy/test + gate.sh 快线 PASS。

## 退出码
沿用 audit 契约(json 不改变退出码;violations 时与 text 同码)。

## M-2 修订(2026-12-13,评审 ui-framework-REVIEW-2026-12-13)

上述「同码」契约曾破约:派发层按文本 `contains(" violations")` 推退出码,紧凑 JSON(`"verdict":"violations"`)漏判为 exit 0。已修复:退出码由 `MatrixOutcome.violations.len()` 结构化决定(详见 PHASE-7-CLI-AUDIT-M1.md §3c);重放 `--matrix fast --json` 得 exit 3。
