# PHASE-8 · 三级检查点 Level B 任务循环自动接通 M2(Session 钩子)

规范出处:ai-native §5.2 Level B(变更前/全绿后自动记录)。前置:R287
`AutoAnchor`(PHASE-8-CHECKPOINT-AUTO-M1,`checkpoints.rs`)。
审计缺口③的收口一:M1 只提供进程内入口,M2 把它挂进任务循环状态机。

## 1. 设计(Session 可选锚点)
`Session` 增加可选 `anchor: Option<AutoAnchor>`,不改变既有状态机语义:

```rust
/// 挂载任务循环自动锚点(虚拟刻度起步;重复挂载拒绝——锚点生命周期=会话)。
pub fn attach_anchor(&mut self, start_ns: u64) -> Result<(), FormaError>;
/// 变更前自动记录(§5.2 时机①):委托 AutoAnchor.before_mutation,步标签=当前 steps。
pub fn anchor_before_mutation(&mut self, extension: &str, op: &str) -> Result<u64, FormaError>;
/// mark_verified 时自动提交未决事务(时机②):内部调用 after_green(code_ref=None)。
/// 未挂锚点或无未决事务时静默跳过(不改变 mark_verified 原语义)。
/// (after_green 在此为内部实现细节,不单独立公开方法)
pub fn anchor_abort(&mut self) -> Result<CheckpointId, FormaError>;  // 变更失败显式回滚
pub fn anchor(&self) -> Option<&AutoAnchor>;                          // 只读(回滚目标/registry)
```

- 未挂锚点时 `anchor_before_mutation`/`anchor_abort` 报 `InvalidOperation`
  (自动记录是显式 opt-in;不隐式为所有会话付费)。
- `mark_verified` 自动提交只清 pending,失败(如未决不存在)不破坏验证语义。

## 2. 不做
- CLI 工具面不变;CheckpointLedger(sqlite)Level C 仍属 H-M2;
- 不把 steps 自增耦合进 anchor(锚点只标注当前步号)。

## 3. 验证(behavior 命名测试,session.rs tests)
- attach_anchor_rejects_second_mount;
- anchor_before_mutation_registers_pending_on_current_step;
- mark_verified_auto_commits_pending_anchor(registry 出现绿锚点+undoable 含之);
- mark_verified_without_anchor_keeps_semantics(既有行为回归);
- anchor_abort_rolls_back_pending;
- anchor_calls_error_without_mount。
- 门禁:harness 全绿→fmt/clippy→gate.sh→cross-check→原子提交+sleep20。
