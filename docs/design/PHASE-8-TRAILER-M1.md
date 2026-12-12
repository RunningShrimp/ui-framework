# PHASE-8-TRAILER-M1 · `forma trailer` — §6.1 Commit Trailer 遥测契约生成端

规范出处:`docs/architecture/ai-native-harness-and-governance.md` §6.1「标准化 Git Commit Trailer
遥测契约」。聚合端 `metrics.rs::parse_trailers` 已落地(零人工成本聚合的前提是 trailer 由
Harness 生成最终 Commit 时自动附加);本里程碑补齐**生成端**:一个确定性渲染器,把会话遥测
渲染为契约 trailer 文本,MCP 工具面与 CLI 共用同一 Rust 函数。

## 目标

`forma trailer --session <id> --model <id> --steps <n> --tokens <n> [--self-heals <n>]
[--audit-matrix <s>] [--reviewer <s>] [--version <v>] [--json]`

输出契约文本块(恰为 §6.1 示例的字段与顺序);`--json` 输出诊断信封,载荷含 `trailer`
全文与逐字段值。

## 契约(与 §6.1 示例逐字段对齐)

```text
Forma-Agent-Session: <id>
Agent-Authored: true
Agent-Model: <model-id>
Harness-Version: forma-harness@<version>
Harness-Steps: <n>
Harness-Tokens: <n>
Harness-Self-Heals: <n>
Harness-Audit-Matrix: <s>
Reviewer-Agent: <s>
```

- 字段顺序固定;`Agent-Authored: true` 恒为常量(本 CLI 产物即 AI 提交)。
- `--self-heals` 缺省 0;`--audit-matrix` 缺省 `none`;`--reviewer` 缺省 `pending`;
  `--version` 缺省 `0.4.2`(缺省值写死并在 /// 标注,非配置)。
- 校验(违例 → `CliError::usage`,退出码 1):
  - session 非空且以 `sess-` 开头;
  - model 非空且不含空白;
  - steps/tokens/self-heals 为非负整数;
  - audit-matrix/reviewer 不含换行。

## 确定性

同一组输入恒产出同一字节序列(无时间戳、无随机、无环境读取)。与聚合端闭环:
`parse_trailers(&trailer_text)` 必须还原出逐字段一致的 `TelemetryRecord`——这是唯一
验收口径,单测直接断言。

## 不做(Out of Scope)

- 不自动执行 `git commit`(生成端只产出文本,附加动作留给 Harness/人);
- 不做 DER/VT 外部数据源接入(§6.1 采集管线,依赖 issue tracker/PR 时间线,另立里程碑);
- 不改 `parse_trailers`/`TelemetryRecord` 结构。

## 实现落点

- 新文件 `crates/forma-cli/src/trailer.rs`:`TrailerInput` + `render_trailer(&TrailerInput)
  -> String`(纯函数)+ `render_json(&TrailerInput) -> String`(信封,`tool:"forma/trailer"`,
  `exit_code:0`,`trailer` 字段载荷全文)+ 常量 `TOOL_NAME`、缺省值;测试:
  契约文本逐行对拍、`render→parse_trailers` 往返一致、usage 违例四例。
- `lib.rs`:`Command::Trailer` + parse 臂 + 执行臂(exit 0;usage → exit 1)。
- `docs --commands` 速查表追加 `trailer` 行(如有 commands 主题表)。

## 验收

1. `cargo test -p forma-cli --lib` 全绿(新增 ≥6);
2. CLI 冒烟:`forma trailer ...` 文本与 `metrics` 聚合端 `parse_trailers` 往返一致;
3. mac + podman Linux 双平台门禁全绿后提交。
