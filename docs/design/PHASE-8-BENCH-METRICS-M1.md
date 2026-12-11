# PHASE-8 · BENCH-METRICS M1：`bench-suite --run` 产物接入 `forma metrics` Pass@1 证据链

规范出处:`docs/architecture/ai-native-harness-and-governance.md` §6.1(Pass@1 定义与 MVP 目标 ≥0.65)、§6.2(FormaBench-50 回归)。
前置:PHASE-8-FORMABENCH-SUITE-M1(09c12bc 的 R235 已实现 `--run` 执行器)、PHASE-7-CLI-METRICS-M1(trailers 聚合 + 并行门禁)。

## 1. 问题

`run_suite_run`(crates/forma-cli/src/suite.rs)打印 summary 后即丢弃;`forma metrics report` 的
`pass1` 字段恒为 null("需 FormaBench")。两条命令之间没有产物契约,§6.1 的 Pass@1 采集管线
(FormaBench 基准池自动盲测)缺第一段落地。

## 2. 设计

### 2.1 产物契约 `.forma/metrics/bench-run-latest.json`

`bench-suite --run` 执行成功后(无论 exit 0/3,套件校验违例 exit 2 不落盘)把 summary JSON
追加三个字段写入仓库根 `.forma/metrics/bench-run-latest.json`(目录不存在则创建):

```json
{"suite":"formabench-50","ran":50,"passed":50,"failed":0,
 "pass1":1.0,"filter":"all","saved_at":"2026-12-12T02:00:00Z","cases":[...]}
```

- `pass1` = passed/ran(ran==0 时省略字段,不造 0/0)。
- `filter` = "all" 或 `slice:<name>` / `id:<id>` / `tier:<n>`(多旗标交集按旗标序拼接)。
- `saved_at` = RFC3339 UTC(仅 std,手写格式化,禁引外部依赖——cli 现无 chrono)。
- 失败运行也落盘(exit 3):Pass@1 证据链必须记录失败,这正是 §6.3 元环的输入。

### 2.2 命令面

- `bench-suite --run` 增旗标 `--no-save`(缺省落盘;显式关闭用于临时过滤实验)。
- 套件校验违例(exit 2)不落盘:非法套件不构成遥测。

### 2.3 `metrics report` 消费

`MetricsConfig` 增 `bench_run: Option<PathBuf>`(缺省 `<repo>/.forma/metrics/bench-run-latest.json`)。
report 时读取并解析 `pass1`(手写最小 JSON 字段提取?否——forma-cli 已依赖 serde_json,
`#[derive(Deserialize)] struct BenchRunSnapshot { pass1: Option<f64>, ran, passed, failed, filter, saved_at }`,
容错:文件缺失/解析失败 = 字段缺数据,p1 保持 null,不造假数字,M1 裁决延续)。

- JSON 渲染:`"metrics":{"pass1":<v|null>,"pass1_source":".../bench-run-latest.json"|null,...}`。
- MD 渲染:Pass@1 行由 `n/a(需 FormaBench)` 变为 `1.0000(from bench-run-latest.json @ <saved_at>)`。
- HCE 保持 null:§6.2 要求满配/裸 Shell 双跑对照,M3 再做成对运行;本里程碑只接 Pass@1 单边。

### 2.4 红线核对

- 仅改 `crates/forma-cli`(L6 CLI 面),零新依赖,无 unsafe,错误走 `CliError`。
- 落盘路径恒定 `.forma/metrics/bench-run-latest.json`,不覆盖同名手写文件以外的任何内容。

## 3. 测试计划

1. `run_writes_snapshot_with_pass1`:50 条全过 → 快照含 `pass1:1.0`、`filter:"all"`、`saved_at` 非空。
2. `run_failure_still_saves_snapshot`:注入违例 → exit 3 但快照 `pass1<1.0`。
3. `validate_mode_does_not_save`:exit 2 无快照文件。
4. `no_save_flag_skips_snapshot`:`--no-save` 不写文件。
5. `metrics_report_reads_pass1_snapshot`:写好快照后 report JSON `pass1` 填值、`pass1_source` 非空。
6. `metrics_report_missing_snapshot_keeps_null`:无快照 → `pass1:null`(行为不回归)。
