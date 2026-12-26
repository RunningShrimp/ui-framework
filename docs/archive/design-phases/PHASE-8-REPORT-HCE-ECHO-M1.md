# PHASE-8 · REPORT-HCE-ECHO M1(ai-native §6.2/§6.4)

## 目标
`forma metrics report --format json` 的 `metrics.hce` 字段当前硬编码 `null`,即使外部证据(`--external-evidence` 的 `hce_pp`)已参与 `hce_ge_15pp` 判定也不回显。M1 把判定输入回填进 JSON 输出,形成"证据→判定→展示"闭环。

## 方案
- `ReportMeasured` 增加 `hce_pp: Option<f64>`(单位 pp,与 ExternalEvidence.hce_pp 同源);`run_report` 组装处填 `inputs.hce_pp`。
- `render_report`:新增 `hce_json`,模板 `"hce":null` → `"hce":{hce_json}`。`der` 维持 null(DER 采集未立项)。
- 测试 +2:hce_pp 回显(16.0 进 metrics.hce)与缺省 null(ReportMeasured::default)。

## 非目标
VT/TRR 数值逻辑、gate 判定、`hce` 子命令(已完成于 PHASE-8-HCE-COMMAND-M1)。

## 验收
`cargo test -p forma-cli --lib` 全绿;冒烟 `--external-evidence` 文件含 hce_pp 时 report json metrics.hce 非 null;双平台门禁 PASS。
