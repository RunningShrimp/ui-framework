# PHASE-8 · External Sources Import M1（详设先行）

规范出处：`docs/architecture/ai-native.md` §6（DER=issue tracker 根因标签；VT=PR 时间线事件；HCE=对照评测双跑）。本仓库无在线 issue tracker / PR API 凭据，M1 约定**离线导出文件**为采集面：各数据源以平台导出的 JSON 落到本地，`metrics evidence-import` 解析、计算并合并写入外部证据文件（`docs/evidence/external.json`，即 `ExternalEvidence` schema，见 PHASE-8-EXTERNAL-EVIDENCE-M1 / PHASE-8-METRICS-EVIDENCE-BASELINE-M1）。

## 1. 目标与非目标

目标：`metrics evidence-import` 子命令，支持三类输入，任选其一或多项：

- `--der <file>`：缺陷逃逸导出。schema `{"ai_prs": <u64>, "escaped": [{"severity": "P0"|"P1"|"<other>"}]}`。
  计算：`der = escaped.len() / ai_prs`；`p0_escapes = count(P0)`；`p1_escapes = count(P1)`。`ai_prs == 0` → 报错拒绝（避免除零造 0.0）。
- `--vt <file>`：PR 时间线导出。schema `{"prs": [{"first_green_commit_min": <u64>, "approved_min": <u64>}]}`（epoch 分钟）。
  计算：`vt_median_min = median(approved_min - first_green_commit_min)`；空数组 → 报错拒绝。偶数个取中间两值均值。
- `--hce <file>`：对照评测双跑导出。schema `{"pass1_full": <f64 0..1>, "pass1_raw": <f64 0..1>}`。
  计算：`hce_pp = (pass1_full - pass1_raw) * 100`。任一越界 [0,1] → 报错拒绝。

合并语义：与 `save_hce_evidence` 同口径——目标已是 JSON 对象则**只覆盖本次计算出的键**、保留其余；非对象 → 报错。`--evidence <path>` 指定目标（缺省 `DEFAULT_EXTERNAL_EVIDENCE`）。输出一行摘要（写入路径 + 本次设置的键）。

非目标：不联网拉取（DER/VT 在线化留给有 tracker/PR API 凭据的后续里程碑）；不改 report/triage/promote 判定逻辑；不引入新外部依赖（继续用 workspace 已登记 serde_json）。

## 2. 实现落点

- `crates/forma-cli/src/metrics.rs`：
  - `pub struct DerExport { ai_prs, escaped }` / `VtExport { prs }` / `HceExport { pass1_full, pass1_raw }`（serde Deserialize，私有字段结构 + `#[serde(deny_unknown_fields)]` 不加——宽松解析导出平台附加字段）。
  - `pub fn import_der(raw: &str) -> Result<ExternalEvidencePatch, String>` 等三个纯解析函数（输入字符串，返回只含本次计算键的 patch），便于单测。
  - `pub fn evidence_import(path: &Path, patches: &[ExternalEvidencePatch]) -> Result<Vec<&'static str>, String>`：依次合并写入，返回设置键名列表（供 CLI 摘要）。
  - patch 用 `ExternalEvidencePatch { der, p0_escapes, p1_escapes, vt_median_min, hce_pp: Option<f64> }` + `fn keys(&self) -> &[&'static str]`。
- `crates/forma-cli/src/lib.rs`：`parse_evidence` 增加 `--import-der/--import-vt/--import-hce <path>`（收集 `Vec<(kind, PathBuf)>`，任一存在即 import 模式；与 `--check/--init` 互斥，同给报 usage）；exec 分支：读文件→解析→`evidence_import`→打印 `imported keys=[...] -> <path>`。

## 3. 验收与测试

- `import_der_rejects_zero_ai_prs` / `import_vt_median_even_average_of_middle_two` / `import_hce_rejects_out_of_range_pass1`（行为化命名，`#[cfg(test)] mod tests`）。
- CLI 冒烟：tmp 写三类导出 → import → `metrics evidence --check` 评级按字段齐全度上升（unknown 减少）。
- 门禁：`cargo test -p forma-cli --lib`、fmt/clippy `-D warnings`、`bash scripts/gate.sh --with-linux`。

## 4. 风险

导出平台 schema 与本约定不符 → 解析报错即拒绝，不猜字段（零幻觉）。median 用排序后切片，禁 `unwrap`（clippy deny），空/奇偶分支显式处理。
