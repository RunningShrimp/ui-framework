# PHASE-8 · EXTERNAL-EVIDENCE M1:DER/VT 外部证据文件槽位

规范出处:ai-native §6(证据链外部数据源)、§6.4(GateInputs 全字段可选,缺项=unknown 不造假数字)。

## 1. 问题

`--check-parallel-gate` 的 DER / HCE / VT / P0/P1 逃逸等字段目前只能靠调用方手写一整份
`--gate-input` JSON 注入;没有 repo 内固定约定,§6.4 的并发门禁在 L2/L3 恒 unknown。
本里程碑给 CLI 一个**仓库内固定路径的外部证据文件**,让 harness 之外的
issue tracker / PR 时间线数据以单一 JSON 文件落地并被门禁与报告消费。

## 2. 设计

### 2.1 证据文件(约定路径,零新依赖)

- 约定路径:`docs/evidence/external.json`(serde_json 解析,依赖已在 DEPENDENCY-REGISTRY 登记)。
- schema = `metrics::ExternalEvidence`,全字段 `Option`:
  `trr, pass1, der, p0_escapes, p1_escapes, hce_pp, vt_median_min` + `source: Option<String>`
  (自由文本,仅透传渲染,不参与判定)。
- 非法 JSON / 文件不可读 → `CliError::usage`(与 gate-input 同口径);字段多余键忽略
  (serde 默认),缺文件且未显式传参 → 静默跳过(缺项=unknown 语义不变)。

### 2.3 合并语义(单一纯函数)

`merge_external(inputs: GateInputs, ext: &ExternalEvidence) -> GateInputs`:
**只填空**(inputs 字段 Some 则外部证据不覆盖)——显式 gate-input 优先级最高,
与既有 `merge_bench_snapshot` / `merge_churn_auto` 的优先级链一致:
gate-input > bench snapshot > external evidence > measured churn > null。

### 2.2 CLI 面

- `forma metrics report --external-evidence <path>`:证据并入 `GateInputs` 后
  `judge_parallel_gate`;未传参时若约定路径存在则自动加载(带 `evidence_source` 注记)。
- `forma metrics promote --external-evidence <path>`:同合并语义进 `promote_gate`。
- report JSON 顶层新增 `"evidence_source": <path|null>`。

### 2.4 验收口径

1. `merge_external` 只填空:gate-input 已有 der 时外部 der 不覆盖(逐字段断言)。
2. 证据文件含 `{"der":0.014,"vt_median_min":8.0}` 时,`judge_parallel_gate` 的
   `der_lt_0015`/`vt_median_lt_10min` 从 unknown 变 passed(L3 视其余项而定)。
3. 非法 JSON → usage 错误;缺文件未显式传参 → 不报错、判定不变。

## 3. 范围

- 改:`crates/forma-cli/src/metrics.rs`(ExternalEvidence/merge_external/约定路径常量)、
  `crates/forma-cli/src/lib.rs`(MetricsConfig 两个调用点 + parse flag)。
- 不改:判定逻辑(judge_parallel_gate)、trailer、ratchet、promote 语义。
