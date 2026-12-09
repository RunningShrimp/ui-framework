# PHASE-2 Forma-Rust M4 · UI-as-API 行动声明(agentAction)

> 状态:已实现(2026-12-09)。规范锚点:core-engine §7.2 `agentAction(...)`;
> ai-native §2.3 族 2 `forma/invoke_agent_action`(`Destructive` 必挂 HITL 审批盾)。

## 1. 范围

Forma-Rust 声明式视图树支持把按钮同时暴露为 AI Agent 工具:

- `AgentActionTool { name, description, risk }`,构造 `new(name, risk)` + `.description(...)`;
- `Button::agent_action(tool)` 声明 UI-as-API 元数据(与 `Button::action` 的宿主闭包绑定独立);
- 挂载产出 `Mounted.agent_actions: Vec<AgentActionRef { name, description, risk, node }>`,
  宿主据此映射 MCP 工具(`forma/invoke_agent_action`),`Destructive` 走 HITL 台账。

非目标:工具 Schema 自动推导、MCP 侧工具注册实现(宿主层)、行动参数编解码。

## 2. 分层

| 层 | 职责 |
| --- | --- |
| forma-rust-dsl | 声明 + 挂载期收集(本层不依赖 L6/MCP) |
| 宿主(如 forma-ax-example) | 把 `agent_actions` 注册为 MCP 工具、执行闭包、挂 HITL |

`RiskTier` 复用 kernel 定义(`ReadOnly/ReversibleMutation/Destructive`),
`requires_hitl()` 由宿主与 kernel `require_hitl_approval` 共同强制。

## 3. 更新语义

`update()` 与语义/行动表一致:按新视图重建 `agent_actions`(旧声明整体替换,
节点复用;行动闭包由宿主按新表重绑 —— 与 M2 `bind` 规则一致)。

## 4. 校验(`FORMA_AI_TOOL_MISSING_RISK_TIER` 的前置约束)

M4 只做元数据收集,不做 schema 校验;宿主注册时应检查 `description` 非空,
否则按 ai-native 治理门禁拒注册(`Error` 不可豁免,AI-M1 承接)。

## 4b. 宿主接线(MCP 工具面)

`forma-ax::UiActionRegistry` 实现 `AgentActionDispatcher`:

- `register(name, description, risk, handler)`(同名替换,与"更新期重建"一致);
- `describe` 返回 `AgentActionSpec{action, risk}`;`invoke` 对 `Destructive`
  直接拒绝(`HitlApprovalRequired`,契约要求工具面先挂 HITL);
- 宿主把 `Mounted.agent_actions` 逐条注册后即可 `AxServer::call(TOOL_INVOKE_AGENT_ACTION, …)`:
  `ReversibleMutation` 直接执行并返回 `result`,`Destructive` 返回
  `approval_required + request_id`(`HitlLedger` 挂待审批)。

示例:`cargo run -p forma-rust-dsl --example agent_host_demo`(increment 执行、wipe 挂起)。

## 5. 测试(dsl 20 测试 + ax 33 测试)

- `mount_registers_agent_action_metadata`:名字/描述/风险/节点四字段落地;
- `update_replaces_agent_action_name`:更新后旧名称消失、新风险生效;
- `counter_demo` 打印宿主视角的工具清单(演示链路)。

## 6. 门禁

macOS 四门禁 + podman Linux 全绿(241 测试),no_std 绿。
