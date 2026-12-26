# PHASE-8-REPORT-MEASURED-M1 · metrics report 接入 trr/vt 实测值

## 1. 目标
ai-native §6.1 六指标中,report 的 `trr`/`vt` 字段此前恒为 null(占位)。M1 把 R255/R256 已落地的两个本地代理口径(trr_rows/vt_median)接进 report 主路径,使 `forma metrics report` 输出实测值;HCE/DER 仍 null(无数据源不造假,M1 裁决延续)。

## 2. 方案
- `metrics.rs` 新增 `ReportMeasured { trr: Option<f64>, vt_seconds: Option<f64> }`(Default 全 None)。
- `render_json` / `render_md` 各追加尾参 `measured: &ReportMeasured`;JSON 模板 `"trr":null`→`{trr_json}`、`"vt":null`→`{vt_json}`(单位秒,键名不变);markdown TRR/VT 行实测时显示值+(三池代理)/(会话代理) 脚注,无值保持 n/a。
- 新增 `pub fn trr_overall(rows: &[TrrPoolRow]) -> Option<f64>`:三池任务/解决求和,总任务 0 = None。
- lib.rs report 分支:窗口内跑 trr_rows+trr_overall、vt_rows+vt_median,构造 ReportMeasured 传入两个渲染器。
- GateInputs 门槛判定(MIN2/MIN3)不经此路径,不动。

## 3. 非目标
HCE/DER 数据源;PR 时间线真口径;CI 端 TRR 真口径;GateInputs 裁决语义变化。

## 4. 验收
1. `forma metrics report` JSON:`trr`/`vt` 为实测值或 null(git 不可得/无会话)。
2. markdown:实测时 `| TRR | 0.xxxx(三池代理) | >= 0.70 |`、`| VT | Ns(会话代理) | -35% |`。
3. 新增测试:trr_overall 三池求和/空池 None、渲染器实测嵌入;存量测试全部补尾参。
4. `cargo test -p forma-cli --lib` 全绿 + fmt/clippy + mac/podman 双平台门禁。
