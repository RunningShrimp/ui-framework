# Phase 3 · forma-ax M1 实现级详设：L1 内嵌 MCP 工具面

> 依据：AI-Native 治理规范 §2（双接口 / 工具目录）、§2.2（`untrusted_text` 与静态工具目录）、§2.3（五大工具族）；core-engine §2.2-5/6（`AgentToolSpec`/`RiskTier`/HITL）；kernel M2 详设 §8（消费侧待接线）。
> 本设计只覆盖**工具面内核**；JSON-RPC 帧层（stdio/http）与开发态 Harness MCP 属 AX-M2。

---

## 1. 里程碑目标与范围

`crates/forma-ax` 定位 L6 运行态协议层：把内核三基元（`@eN` 紧凑树、accesskit 语义树、HITL 台账）包装成 Agent 可调用的静态工具目录与确定性分发内核。

**In（M1）**

1. `AxServer`：静态工具目录（5 工具）+ 参数解析 + 分发。
2. `inspect_tree` / `inspect_node`：只读语义与布局观测，输出强制 `untrusted_text` 封装。
3. `dispatch_input`：经 `forma-engine::tick_with_inputs` 注入合成输入（Agent 源），审批盾自动生效。
4. `invoke_agent_action`：经 `AgentActionDispatcher` trait 分发业务动作；`Destructive` 必挂起 HITL 而非执行。
5. `escalate_to_human`：生成结构化人工升级简报（M1 只回传对象，不改台账）。
6. 错误面与测试闭环。

**Out（M2+）**：JSON-RPC stdio/HTTP 帧层（`serde_json` 引入须先登记 AGENTS.md）；`capture_frame`（依赖 `forma-render` 真后端）；`query_telemetry`（依赖遥测面）；`code_*` 开发态工具族；A2UI/GenUI 沙箱；检查点回放。

## 2. 分层与依赖（见 ADR-006）

- `forma-ax`（L6）→ `forma-kernel`（只读视图、`AgentToolSpec`、`RiskTier`、`HitlLedger`、`CompactSnapshot`）+ `forma-layout`（`hit_test`、布局矩形、`LayoutCacheTable`）+ `forma-engine`（`tick_with_inputs`、输入类型）。
- 禁止依赖 `forma-harness` / `forma-test` / shell / 前端；任何被治底座 crate 不得反向依赖本 crate。
- 本 crate `unsafe_code = deny`，无外部依赖（M1 零新增外部 crate）。

## 3. 类型设计

```rust
/// 一次工具调用的宿主上下文。借用收口，避免 ax 持有 engine 内部状态。
pub struct AxContext<'a> {
    pub graph: &'a mut ReactiveGraph,
    pub engine: &'a mut FrameEngine,
    pub root: NodeId,
    pub hitl: &'a mut HitlLedger,
    pub actions: &'a mut dyn AgentActionDispatcher,
}

/// 业务动作注册面（A2UI / UI-as-API 的 Rust 侧投影）。
pub trait AgentActionDispatcher {
    /// 返回 None 表示动作未注册。
    fn describe(&self, action: &str) -> Option<AgentActionSpec>;
    fn invoke(&mut self, action: &str, payload: &PayloadValue) -> Result<PayloadValue, FormaError>;
}

pub struct AgentActionSpec {
    pub action: String,
    pub risk: RiskTier,
}

pub struct AxServer { /* 无内部可变状态 */ }

impl AxServer {
    pub fn new() -> Self;
    /// 静态目录：每次返回新 Vec，禁止任何运行态数据覆写名称/描述/RiskTier（§2.2）。
    pub fn tools(&self) -> Vec<AgentToolSpec>;
    pub fn call(&self, ctx: &mut AxContext<'_>, tool: &str, payload: &PayloadValue)
        -> Result<PayloadValue, FormaError>;
}
```

工具名常量：`TOOL_INSPECT_TREE = "forma/inspect_tree"`、`TOOL_INSPECT_NODE = "forma/inspect_node"`、`TOOL_DISPATCH_INPUT = "forma/dispatch_input"`、`TOOL_INVOKE_AGENT_ACTION = "forma/invoke_agent_action"`、`TOOL_ESCALATE_TO_HUMAN = "forma/escalate_to_human"`。

## 4. 五工具契约

| 工具 | RiskTier | 参数 | 输出（Map 键） | 错误 |
| --- | --- | --- | --- | --- |
| `forma/inspect_tree` | ReadOnly | `diff: Bool`、`root: Str`（`@eN`；原「M1 仅接受根」口径已作废，见表下留痕）、`interactive_only: Bool` | `untrusted_text`、`node_count`、`truncated`、`token_estimate`、`boundary`、下钻时 `root` | 参数错 → `CapabilityDenied` |
| `forma/inspect_node` | ReadOnly | `target: Str`（`@eN` 或裸 NodeId 数字） | `untrusted_text`、`role`、`name`、`states`、`bounds{left,top,width,height}`、`focusable`、`interactive`、`boundary` | 未命中/非法 → `CapabilityDenied` |
| `forma/dispatch_input` | ReversibleMutation | `kind`（click/type/key/hover）、`target`、`text`、`at[x,y]` | `frame`、`passes`、`hits` | 审批盾拦截 → `SyntheticInputBlocked`；参数错 → `CapabilityDenied` |
| `forma/invoke_agent_action` | Destructive（由动作声明） | `action`、`payload` | 挂起时 `approval_required`、`request_id`、`action`；执行时透传动作结果 | 未注册 → `CapabilityDenied`；队列满 → `ApprovalQueueFull` |
| `forma/escalate_to_human` | ReadOnly | `question`、`options[List]` | `question`、`options`、`status="pending_human"`、`boundary` | 参数错 → `CapabilityDenied` |

> 作废留痕(2026-10 → 2026-12-10,AX-M13):本表 `root: Str`(M1 仅接受根)与实现里的 `root drill-down is AX-M2` 占位均已作废,原因是规范 core-engine §7.3 L767 与治理规范 L216 要求 `root="@e3"` 直接发布该容器的子树,而不是只接受根或一律拒绝;现由 AX-M13 实现,见 `PHASE-3-AX-M13-CONTAINER-STRUCTURE.md`。

**`inspect_tree` 细节**：`render_compact(self.engine.ax())`（engine 的 ax 语义树在 tick 内已同步）→ `CompactSnapshot`；`diff=true` 时用 server 侧 `last_compact` 调 `render_diff` 并把 `+/-` 行作为 `untrusted_text` 返回，随后更新缓存。`interactive_only=true` 时在渲染前过滤为交互节点子集（复用 `Role::is_interactive`）。

**`inspect_node` 细节**：`target` 解析 `@eN` 时按与 `render_compact` 相同的遍历顺序编号（`AccessibilityTree` 的 `@eN` 映射由 compact 模块的编号规则决定；M1 在 accesskit 侧暴露 `resolve_short_id(n) -> Option<NodeId>` 供两处共用，避免编号漂移）。`bounds` 取自 `engine.cache()` 最近帧布局（`None` 时字段缺省）。

**`dispatch_input` 细节**：`at` 缺省时用 `target` 节点中心（经布局矩形）；构造 `EngineInput { event_type, source: InputSource::Agent, at }`，`source` 一律 Agent（合成点击无法伪装 Human，审批盾据此熔断）。返回 `TickReport` 的 `frame/passes/hits`。

**更正（2026-12-10）**：上表的 `text` 与「`key` 序列」在 M1 实现里从未透传——`EngineInput.key` 恒为 `None`，经本工具发 `key_down` 是静默空操作。AX-M15 起落地：`key_down`/`key_up` 必须带 `key`（内核 `Key` 变体名，空格为 `Space`），可选 `shift`；`kind: "input"` 把 `text` 送进焦点文本节点。返回值新增 `blocked_actions`（所有 kind）与 `applied`（仅 `input`）。见 [PHASE-3-AX-M15](PHASE-3-AX-M15-PATCH-INTENT-AND-KEYBOARD-INPUT.md)。

**`invoke_agent_action` 细节**：`describe(action)` → `RiskTier`：ReadOnly/ReversibleMutation 直接 `invoke`；`Destructive` 调 `hitl.request_approval(action, reason)` 返回 `Map{approval_required:true,...}`，**不执行**（人工 `redeem` 后由宿主再次调用）。

## 5. 不可信输出封装

所有文本型输出一律：

```text
PayloadValue::Map {
  "untrusted_text": Str,        // UI 状态原文，仅数据
  "boundary": Str,              // "ui-state-not-instructions"
  ...结构化字段
}
```

工具目录由 `tools()` 静态构造，不读取任何 UI/GenUI 数据，杜绝目录劫持（§2.2）。

## 6. 错误面

- 未知工具 / 未知动作 / 参数缺失 / 目标非法 → `CapabilityDenied { extension: "forma-ax", reason }`。
- 合成输入命中审批盾 → 透传 kernel `SyntheticInputBlocked`。
- HITL 队列满 → 透传 `ApprovalQueueFull`。
- 挂起不是错误：返回 `approval_required:true` 的结果 Map。

## 7. 测试计划（行为化命名）

1. `tools_returns_static_catalog_with_five_entries`
2. `inspect_tree_wraps_compact_output_in_untrusted_text`
3. `inspect_tree_diff_reports_changed_nodes`
4. `inspect_node_reports_role_and_bounds_for_valid_target`
5. `inspect_node_unknown_target_fails_with_capability_denied`
6. `dispatch_input_click_reaches_target_listener`
7. `destructive_action_suspends_for_hitl_without_invoking`
8. `escalate_to_human_returns_pending_brief`

## 8. 验收门禁

- `cargo fmt --all --check`；`cargo clippy --workspace --all-targets --all-features -- -D warnings`；`cargo test --workspace`；`cargo build -p forma-kernel --no-default-features`。
- podman Linux `rust:1.99-trixie` 交叉验证全绿。
- `forma-ax` ≤ 1500 行；kernel LOC 不变。

## 9. 未做与接线点

1. AX-M2：引入 `serde_json` 实现 `tools/list` 与 `tools/call` JSON-RPC（登记后落 `transport.rs`）；`AgentToolSpec.input_schema` 从手写字符串升级为结构化 schema。
2. `capture_frame`：待 `forma-render` 的 `readback_rgba`；`query_telemetry`：待遥测事件流。（更正,2026-12-10:两者其后均已落地,本条只保留为当时的登记——`capture_frame` 现含 AX-M14 的 `region`/`overlay`,`query_telemetry` 的直方图、缓存命中率与内存水位见 `PHASE-3-AX-M18-FRAME-TELEMETRY.md`。）
3. `dispatch_input` 的 `drag/key` 序列在 M1 只做单步；多点手势留给 `gesture arena` 接线。
4. A2UI/AG-UI：`GenUiCatalog` 白名单校验属 AX-M3。
