<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->

# PHASE-11 验收应用 E9-M3:Agent 面板(F7)+ 审计视图完整化(F8)详设

- 状态:已定稿(2026-12-14)
- 关联:验收计划 `docs/acceptance/FORMAUI-8-PLATFORM-ACCEPTANCE-PLAN.md` §3 F7/F8;
  M1 详设 `PHASE-11-ACCEPTANCE-APP-E9-M1.md`;AX-M7/AX-M13/AX-M15/AX-M19;E7 治理四门。

## 1. 范围与出范围

- 范围:F7(计划 :80)=「Agent 面板:经内嵌 MCP 读 `@eN` 快照/增量 Diff、调用只读工具与受控变更」;
  F8(:81)=「审计查询/导出逐条对账」的 UI 完整化(M1 已有 1:1 行投影,本轮补查询/导出/摘要头)。
- 出范围:F9-F12(真机/端上运行级,归 E10);stdio/HTTP 网络传输(协议级 E2E 用进程内
  `GovernedSession::handle_request` 直驱,网络面归 E7 已交付的 `forma mcp serve`);新框架能力
  (forma-ax 已具备全部基础设施,本轮纯应用层组合,零新外部依赖)。

## 2. 交付物

| 文件 | 内容 | 出处 |
| --- | --- | --- |
| `crates/forma-acceptance-app/src/agent_panel.rs` | Agent 面板:`WorkbenchActions` 分发器桥接 `Workbench.run`,MCP 协议级 E2E 场景(`run_agent_panel_scenario`) | F7 |
| `crates/forma-acceptance-app/src/actions.rs` | `export_audit()`(canonical JSON 数组)+ `audit_rows_matching()`(工具/裁决过滤查询) | F8 |
| `crates/forma-acceptance-app/src/workbench.rs` | `audit_view` 增摘要头行(总数 + 首末 seq) | F8 |
| `crates/forma-acceptance-app/src/lib.rs` | `pub mod agent_panel;` 接线 | — |

## 3. F7 结构映射(全部复用 forma-ax 既有设施)

| 面板需求 | 既有设施 | 本轮组合 |
| --- | --- | --- |
| 内嵌 MCP 会话 | `forma_ax::GovernedSession`(E7:统一治理门/审计/HITL) | `new(AxServer::with_initialized_session(), 0)` + `with_actor/with_session_name` |
| `@eN` 快照 | `forma/inspect_tree`(AX-M13 紧凑投影) | `tools/call` JSON-RPC 报文直驱 |
| 增量 Diff | `inspect_tree {diff:true}`(空 diff 回退全量,非空给 diff 行) | patch 后再取,diff 文本含变更行 |
| 只读工具 | `inspect_tree`/`inspect_node`/`query_telemetry` 等只读目录 | `SessionProfile::ReadOnly` 过滤目录断言 |
| 受控变更 | `forma/patch_nodes`(Reversible → 自动事务检查点 + 审计) | patch 交互锚 `state` 位(实测契约:投影仅交互节点/语义容器设锚,叶文本补丁不进投影 diff),断言 `applied` + 审计 `checkpoint` 存在 |
| 业务动作(UI-as-API) | `forma/invoke_agent_action` + `AgentActionDispatcher` | `WorkbenchActions` 桥接 `Workbench.run` 服务于带证明的服务器级路径;E7 transport 契约下 MCP 通道不携带 HITL 证明,invoke 经 `GovernedSession` 一律被门拒 → 宿主按钮先批 1 条作同门对账基准 |
| 破坏性动作 | `invoke_agent_action`(门目录 Destructive)经 MCP 被治理门拒(error.code=-32000) | 断言两次 invoke 均 `-32000` + 审计 Blocked×2 + 存储不迁移;挂起/审批属宿主侧 HITL(M1 F4 已覆盖) |
| Token 上限 | 快照紧凑投影字符数确定(场景固定) | `SNAPSHOT_CHAR_BUDGET = 4_096` 断言 `snapshot_chars <= 预算` |

## 4. 场景脚本(`run_agent_panel_scenario`,全部走 JSON-RPC 字符串)

1. 组装:`Workbench::new(LIST_TOTAL, None)` + 480x800 CPU 引擎 + `build_workbench`(挂 M1 视图)+
   `GovernedSession`(actor="forma-agent", session="forma-e9-m3");`WorkbenchActions{&mut Workbench}` 作
   `AxContext.actions`。
2. 宿主基准(同门同账):`Workbench.run(TOOL_APPROVE, {"id":0}, None, tick)` 经工作台治理门批准
   1 条 → 存储 1 迁移 + 工作台审计 1 行;后续对账必须包含这条宿主行。
3. `initialize` → `tools/list`(11 内嵌工具,含 inspect_tree/patch_nodes/invoke_agent_action)。
4. `inspect_tree {}` → 快照文本;解析 `批准` 交互锚 `@eN`(YAML 形制 `"@eN": { role: .., name: ".." }`);
   记录 `snapshot_chars`(≤ 4_096)。
5. `SessionProfile::ReadOnly` 会话再 `tools/list` → 目录仅含只读工具(逐个 `RiskTier::ReadOnly`)。
6. `patch_nodes {patches:[{target:"@eN", state:"disabled"}]}` → 受控变更:`applied>=1`,
   会话审计 1 条 Allowed 且 `checkpoint.is_some()`(E7 可逆自动事务)。
7. `inspect_tree {diff:true}` → 增量 Diff 非空(diff 行含变更标记),记录 `diff_chars`。
8. `invoke_agent_action {action:"workbench.approve"…}` 与 `{action:"workbench.rollback_delete"…}`
   两次调用 → 依 transport 契约(MCP 通道不携带 HITL 证明,门目录 Destructive)均返回
   `error.code=-32000`;会话审计各落 1 条 Blocked;工作台存储仍只有宿主批准的 1 条迁移。
9. 对账:`export_audit()` 解析后与 `gate.audit().records()` 1:1(seq/tool/verdict/params_digest 逐条相等)。

## 5. F8 完整化

- `Workbench::export_audit(&self) -> String`:canonical JSON 数组,每条
  `{seq, tick_ns, tool, verdict, params_digest, checkpoint}`(verdict 用小写 wire 名,checkpoint 为
  数字或 null);对账载体,MCP/宿主/报告三方同源。
- `Workbench::audit_rows_matching(&self, tool: Option<&str>, verdict: Option<&str>) -> Vec<AuditRow>`:
  视图级查询(逐条对账的过滤入口)。
- `audit_view` 头行:`审计视图 · N 条 · seq a..b`(键 `audit-summary`,置于行列表首位)。

## 6. 验证级别(如实声明)

- 本轮证据 = 进程内 MCP **协议级**(JSON-RPC 报文进出 `GovernedSession::handle_request`,与 stdio
  传输共用同一处理管线),不是网络级;真机/远程 MCP 归 E10。
- 快照字符预算是**面板场景断言**(Token 上限验收口径),不是框架全局承诺。

## 7. 风险

- `@eN` 叶文本锚定与 `patch_nodes` 叶文本语义以 forma-ax 既有测试为据(server.rs `Step::Text` →
  `leaf_texts`);若场景实测锚定差异,以实测为准修正解析,不改框架。
  **实测结论(已修正)**:紧凑投影仅交互节点/标题/语义容器设锚(kernel compact.rs `is_anchor`),
  Text/Generic 不设锚;投影为 YAML 形制 `"@eN": { role: .., name: ".." }`。场景锚解析与补丁载荷
  已按此修正(`state` 位补丁,投影 diff 可见)。
- **transport 契约(实测确认)**:`GovernedSession` 的 MCP 通道不携带 HITL 证明
  (transport.rs「MCP 通道不携带 HITL 证明:破坏性工具在此必然被治理门拒绝」),
  `invoke_agent_action` 在门目录登记为 Destructive → 经 MCP 的 invoke 一律 `-32000` 拒绝。
  挂起/审批闭环属宿主侧 HITL(M1 F4);详设 §4 原拟「MCP 内挂起」按此修正。
- borrow 结构:分发器持 `&mut Workbench`,会话持 `&mut AxContext`;两者不相交,单线程场景内无冲突。