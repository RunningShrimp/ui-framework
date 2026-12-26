# PHASE-8 · bench 基线快照落盘 M1(§6.2 配套)

日期:2026-12-12 · 前置:PHASE-8-BENCH-COMPARE-M1(43fa4b7)

## 目标
`forma bench` 增加 `--save-baseline <path>`:本次校准后的信封一次性落盘,产物可直接喂给
`forma bench-compare --baseline`(以及 `bench --baseline` 棘轮对拍),消除「手抄 stdout JSON」
这条最容易抄错字段的人肉链路。

## 设计
1. `bench::save_baseline(path: &Path, envelope: &Envelope) -> Result<(), BenchError>`
   —— 写 `envelope.to_json()` + 换行;I/O 失败走既有 `BenchError::Io`(exit 1)。
   复用 `to_json()` 保证落盘内容与 stdout `--json` 完全同源;`load_baseline` 校验
   `schema_version==1.1 && tool=="forma/bench"`,同源写入天然可回读。
2. CLI:`parse_bench` 新增 `--save-baseline <path>`;`Command::Bench` 变为
   `(BenchConfig, Option<PathBuf> /*读基线*/, Option<PathBuf> /*存基线*/)`。
   执行臂在 `finalize` 之后落盘;stdout 输出与退出码语义不变(落盘不产生额外输出,
   保持 `--json` 输出可管道化)。写入失败是运行期错误(CliError,exit 1)。
3. 不做的事:不引入基线目录约定/版本迁移;不自动覆盖保护(基线文件本来就是工具产物,
   覆盖是预期行为);`bench-suite` 不动。

## 验收
- `bench --save-baseline p.json --json` 的 stdout 与 p.json 内容一致(除尾换行)。
- 落盘文件可直接作为 `bench-compare --baseline` 与 `bench --baseline` 消费。
- 单测:save→load 往返相等;不可写路径返回 Io 错误。
- mac fmt/clippy/test + podman Linux 全绿。
