# PHASE-8-AGENTS-JSON-M1 详设：`forma agents --check --json`

## 目标
ai-native §2.4 约定所有检查类子命令支持 `--json` 单行信封，供 harness 机器消费。`agents --check` 当前只有人类可读文本；本里程碑补齐 JSON 口径，语义与文本口径完全同源（同一判定函数）。

## 设计
1. `AgentsConfig` 增字段 `json: bool`（CLI 解析 `--json` 旗标）。
2. `agents.rs` 抽结构化判定 `agent_report(path, config) -> Result<AgentReport, CliError>`：
   ```rust
   pub struct AgentReport {
       pub chars: usize, pub bytes: usize, pub lines: usize,
       pub budget_chars: usize,                 // = AGENTS_BUDGET_CHARS
       pub over: Option<usize>,                 // 超出量,None=达标
       pub missing_sections: Vec<&'static str>, // 仅超预算时报告模板缺失段
   }
   ```
   现有文本渲染改为消费该结构（行为零变化）；`json` 时输出单行信封：
   `{"exit_code":N,"chars":C,"bytes":B,"lines":L,"budget_chars":3000,"over":O|null,"missing_sections":[...]}`
   `exit_code` 与文本口径同一取值逻辑（达标 0；超预算 strict→3 否则 0；缺文件仍走 CliError exit 1）。
3. `main.rs` 无改动（经 `Command::Agents` 分发）；`lib.rs` 解析处加 `--json`。

## 验收
- 测试：达标 JSON（exit 0、over null）、超预算默认 JSON（exit 0、over>0、含 missing_sections）、strict JSON（exit 3）、缺文件 exit 1。
- 全绿门禁：fmt / clippy -D warnings / cargo test --workspace / podman 交叉。

## 非目标
- 不改预算常量与模板段名；不做多仓库扫描（M2）。
