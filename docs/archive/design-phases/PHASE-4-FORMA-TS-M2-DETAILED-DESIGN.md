# Phase 4 · Forma-TS 宿主 M2 详设:反应式重渲染 + agentAction/HITL

> 状态:设计稿(实现前定稿)· 2026-12-09
> 上游:总纲 L220 / core-engine §2.3、§3.3、§4.1、§7.2;ADR-001 §3、ADR-004;FORM A-TS M1(64e8d3f:e7caaa5)

## 1. 范围与非目标

**做**:①宿主增量更新面 `updateNode`/`tick`;②内嵌 Forma-TS 反应式核心 `forma.js`(signal/computed/effect,显式零魔法);③`agentAction` 运行时 + HITL 挂起/人工确认;④宿主 API 表扩展与错误映射;⑤测试与演示。

**不做**:JS 侧虚拟 DOM/差分编译(M1 已是"JS 描述树直建保留树");MCP 传输层深化(归 AX-M2 之后);Forma-Rust 前端(M3 起)。

## 2. 宿主 API 表(M2 增量)

| 宿主函数 | 签名 | 语义 |
| --- | --- | --- |
| `updateNode` | `(handle, propsJson) -> 0/-1` | 合并更新属性(结构同 `createNode` 的 Props,另加 `text`)并标脏 |
| `tick` | `() -> f64` | 驱动一帧(P1 flush → P3 布局 → P4 光栅 → P7 增量),返回帧序号 |
| `registerAction` | `(name, description, risk, fn) -> 0/-1` | 注册业务动作;`risk ∈ {"read_only","reversible","destructive"}`;重名拒绝 |
| `runAction` | `(name, payloadJson) -> 0/-1` | 执行动作:`destructive` 且无人工确认 → 挂起并返回 `approval_required`;其余立即执行 |
| `approveAction` | `(requestId) -> 0/-1` | 人工确认通道:HitlLedger `confirm`+`redeem` 后执行挂起的 JS 动作 |
| `pendingAction` | `() -> f64` | 最近挂起请求 id(无则 0) |

错误统一 `-1` + `forma.lastError()`;`approval_required` 的 lastError 为 JSON:`{"code":"approval_required","request":N}` —— Agent 可据此等待人工,但不得自批。

## 3. 内嵌反应式核心 `forma.js`

- `signal(v)`:`get()/set()`;`computed(fn)` 惰性 dirty 标记;`effect(fn)` 立即执行 + 依赖信号变更时同步重跑(显式,无隐式代理)。
- `agentAction({name, description, risk, input, run})` → `registerAction`,返回 `{invokeFromUser(payload), invokeFromAgent(payload)}`:
  - `invokeFromUser` 直接执行(人已在 UI 上下文);
  - `invokeFromAgent` 走 `runAction`(Destructive 触发审批盾)。
- `defineView(name, fn)` → 直接调用 `fn(props)`(M1 语义保留)。
- effect 重跑时由用户代码调用 `forma.updateNode(...)` + `forma.tick()`(可封装 `render()`);保持同步确定性,不引入微任务队列。

## 4. HITL 语义与安全边界

1. `runAction` 为 `destructive` 时:若该动作无既有人工确认 → `HitlLedger::request_approval(tool)`(队列满 `ApprovalQueueFull` 熔断)→ 返回 `approval_required` 并暴露 request id。
2. `approveAction(id)`:以 `InputSource::Human` 走 `confirm`(Agent/System 不可签发),随后 `redeem(serial, tool)` 一次性核销,成功才调用 JS `run`;任何失败回 `-1` 且保留原请求供重试/取消。
3. 已确认动作重放:`redeem` 单次有效,二次调用 `HitlApprovalRequired`(禁止绕过)。
4. 动作执行期异常:JS 异常经 IIFE try/catch 回字符串,宿主映射 `InvalidOperation`;动作失败不吞错。

## 5. 测试(行为化命名)

1. `update_node_changes_text_and_repaints`:updateNode 改文本后 tick,像素/文本节点变化。
2. `tick_advances_frame_and_reruns_layout`:两次 tick 帧号递增。
3. `destructive_action_requires_approval_before_run`:注册 destructive 动作,runAction → `approval_required` 且 run 未执行;approveAction(id) → 执行且计数器 +1。
4. `reversible_action_runs_immediately`:非 destructive 直接执行。
5. `approve_unknown_request_fails_closed`:未知 id → -1。
6. `replayed_approval_is_rejected`:同一 id 二次确认 → -1。

## 6. 门禁

`cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo build -p forma-kernel --no-default-features` + podman Linux(rust:1.99-trixie)交叉验证;demo 产出 PNG 视觉核验。

## 7. 验收

- 6 个新测试全绿;演示从「静态树」升级为「信号驱动更新 → tick 重绘」,并演示 destructive 动作的 approval_required → approve → 执行闭环。
- 不引入新外部依赖;runtime-ts 仍仅依赖 kernel/layout/text/engine/render/design + rquickjs + serde_json。
