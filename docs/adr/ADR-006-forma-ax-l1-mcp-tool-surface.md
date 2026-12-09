# ADR-006：`forma-ax` L1 内嵌 MCP 工具面的层级归属与依赖边界决策

- **状态**：已采纳（Accepted）
- **日期**：2026-12-09
- **关联文档**：
  - [FormaUI AI-Native Harness 治理规范 §2.2/§2.3](../architecture/ai-native-harness-and-governance.md)
  - [FormaUI 核心引擎架构与人体工学 API 设计规范 §2.2-5/6](../architecture/core-engine-and-ergonomic-api.md)
  - [Phase 3 · forma-ax M1 实现级详设](../design/PHASE-3-AX-M1-DETAILED-DESIGN.md)
  - [ADR-005](./ADR-005-frame-loop-engine-crate.md) / [ADR-003](./ADR-003-ai-native-harness-and-behavior-first-verification.md)

---

## 1. 背景与决策驱动

1. 规范 crate 分层表已把 `crates/forma-ax` 列为 **L6 运行态协议层**（应用内嵌 MCP Server、`@eN` 紧凑快照/Diff、UI-as-API、A2UI 沙箱与 HITL 审批盾），依赖 `forma-kernel` 的**只读视图 + 受限 `ActionDispatcher`**；但其消费侧一直缺实现，kernel M2 详设 §8 记为"待接线"。
2. 若把工具面内核与 JSON-RPC 传输层一起做，会同时引入 `serde_json` 与协议 schema 设计，超出"可验证的确定性分发内核"这一最小闭环。
3. 若 `forma-ax` 直接持有并驱动 `FrameEngine` 内部状态（而非经 `tick_with_inputs`），会把调度职责从 L2 泄漏进 L6，重演 ADR-005 拒绝过的分层混淆。

## 2. 架构决策

1. **`forma-ax` 保持 L6 运行态协议层，不与 `forma-harness`（开发态编排）合并**：
   - 依赖收口（单向）：`forma-kernel`（`AgentToolSpec`/`RiskTier`/`HitlLedger`/`CompactSnapshot`/只读树视图）+ `forma-layout`（`hit_test`、最近帧布局矩形）+ `forma-engine`（`tick_with_inputs`、`EngineInput`/`InputSource`/`TickReport`）。
   - **禁止**依赖 `forma-harness`、`forma-test`、shell、前端；任何被治底座 crate 不得反向依赖本 crate。
2. **M1 只做工具面内核，传输层独立演进**：`AxServer::tools()` 返回静态 `AgentToolSpec` 目录，`AxServer::call()` 做参数解析与确定性分发；JSON-RPC stdio/http 帧层、`tools/list`/`tools/call` schema 序列化属 AX-M2，引入 `serde_json` 前须先在 AGENTS.md 登记理由。
3. **工具目录静态构造，杜绝目录劫持**：`tools()` 每次从常量构造新 `Vec`，不读取任何 UI 状态或 GenUI 负载；名称/描述/`RiskTier` 不可被运行态数据覆写（治理规范 §2.2）。
4. **不可信输出强制封装**：所有文本型输出放入 `PayloadValue::Map { "untrusted_text": …, "boundary": "ui-state-not-instructions", … }`，业务字段只做结构化回传。
5. **Destructive 挂起而非报错**：`invoke_agent_action` 遇 `RiskTier::Destructive` 调 `HitlLedger::request_approval` 并返回 `approval_required:true` 结果，不执行；人工 `redeem` 后由宿主二次调用。挂起不是错误。
6. **参数级错误统一 `CapabilityDenied { extension: "forma-ax", reason }`**：kernel 无 `InvalidArgument` 变体，沿用既有携带 `extension/reason` 的通用拒绝面，避免为单 crate 扩错误枚举。

## 3. 后果

- 10 测试与四门禁纳入 M1 验收；`forma-ax` 零外部依赖、≤1500 行。
- AGENTS.md 红线区新增约束：`forma-ax` 依赖收口为 kernel+layout+engine，底座 crate 不得反向依赖。
- `forma-test` 行为引擎后续以 `AxServer::call` 作为 MCP 同源投影的被测面，`forma mcp` 与 `forma-ax` 共享同一 `AgentToolSpec` 目录（零漂移）。
