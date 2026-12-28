# ADR-H01: Agent 交互协议采用同源双接口(MCP + 无头 CLI 共享 forma-harness 内核)

状态:Superseded by ADR-018 / ADR-024 (2026-12-28) · 原状态:已采纳(2026-12-12,Round 263) · 关联:ai-native §2/§8.2、ADR-003、ADR-006

> **历史归档说明**：原 `crates/forma-harness` 已按 `ADR-018` 删除收敛；同源双接口现由 L4 `crates/forma-ax`（单一 MCP JSON-RPC 2.0 工具面）与 `crates/forma-cli`（13 命令无头 CLI）承载。

## 背景
Agent 需要同时服务三类调用方:IDE 内 MCP 客户端(运行态自省、长会话观察折叠)、CI/Git Hook(无头、单进程、JSON 信封)、人类终端(纯文本)。若只走 MCP,CI 集成要拉起服务进程且不可脱离运行态;若只走 CLI,丢失运行态实时自省与工具挂载。

## 决策
**同源双接口**:MCP 与无头 CLI 共享 `forma-harness` 内核工具面,CLI 侧以 JSON 信封输出判定结果。

## 放弃方案
- 仅提供 MCP:CI/Git Hook 集成笨重,退出码契约无法承载。
- 仅提供 CLI:丢失运行态实时自省、长会话观察折叠与 UI-as-API 工具挂载。

## 实现落点
- `crates/forma-harness`:code_view / code_edit_atomic / run_tests / docs / check_arch 五工具族(PHASE-8-HARNESS-{SYMBOL-GRAPH,CODE-VIEW,CODE-EDIT-M2,RUN-TESTS,DOCS-TOOL,CHECK-ARCH}-M1)。
- `crates/forma-cli`:audit/fix/check/test/metrics/escalate/agents/docs 全子命令 JSON 信封(各 `--json` 旗标 + `render_json(envelope)`);退出码契约见 ai-native §2.4。

## 后果
工具行为单点维护;新增能力须双接口同步暴露;MCP 传输层(serve)仍按 ADR-006 L1 规划推进。
