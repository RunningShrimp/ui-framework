# PHASE-8 · 三级检查点 Level B 任务循环自动接通 M1

规范出处:`docs/architecture/ai-native-harness-and-governance.md` §5.2(Level B 微内核
运行态检查点:每次 ReversibleMutation / Agent 探索交互前自动记录)。
审计缺口源:`docs/design/PHASE-8-AI-NATIVE-COVERAGE-AUDIT.md` ③「Level B 内核
CheckpointId 与任务循环自动接通未做」。前置:`PHASE-8-CHECKPOINT-SHADOW-M1`
(Level A Shadow Ref 工具面)、`checkpoints.rs` CheckpointRegistry 联合锚点。

## 1. 缺口
`CheckpointRegistry.create` 已可携带 `Option<CheckpointId>`,但没有任何路径**自动**
签发内核检查点:`forma/checkpoint_create` 只写 Level A Shadow Ref,内核 TransactionLog
无人调用——Level B 时机(变更前/全绿后)全靠人肉,违反 §5.2「自动记录」。

## 2. 设计:`AutoAnchor`(forma-harness/checkpoints.rs)
把 `CheckpointRegistry`(编排)与 `forma_kernel::TransactionLog`(内核账本)绑定成
单一入口,任务循环每个 mutating 步只调它:

```rust
pub struct AutoAnchor {
    registry: CheckpointRegistry,
    log: TransactionLog,
    pending: Option<(u64 /*registry id*/, TransactionHandle)>,
}

impl AutoAnchor {
    pub fn new(start_ns: u64) -> Self;
    /// 变更前自动记录(§5.2 Level B 时机):内核 begin_reversible 签发 CheckpointId,
    /// 同步登记非绿锚点;返回 registry id。已有 pending 未决时拒绝(InvalidInput)——
    /// 先 after_green/abort,禁止事务叠加。
    pub fn before_mutation(&mut self, step, extension, op) -> Result<u64, FormaError>;
    /// 内环全绿后:commit pending → 登记 green=true 联合锚点(含内核 CheckpointId)。
    pub fn after_green(&mut self, step, code_ref) -> Result<(u64, CheckpointId), FormaError>;
    /// 变更失败:rollback pending,registry 锚点保留(失败指纹留痕用),返回 CheckpointId。
    pub fn abort(&mut self) -> Result<CheckpointId, FormaError>;
    /// 只读透出(registry/log 的代理:items/last_green/rollback_target/undoable)。
    pub fn registry(&self) -> &CheckpointRegistry;  pub fn log(&self) -> &TransactionLog;
    /// 回滚目标(最近全绿锚点;熔断器 §5.3 TRIP_ACTION 的目标来源)。
    pub fn rollback_target(&self) -> Option<&Checkpoint>;
}
```

## 3. 不做(M1 边界)
- CLI 工具面不加新命令:`forma/checkpoint_*` 既有语义不变;AutoAnchor 由运行时
  (Session 任务循环)进程内调用,M2 才进 Session 自动钩子。
- 内核不新增 API:`TransactionLog/TransactionHandle` 已导出(line 75-77)。
- Level C sqlite 持久化仍属 H-M2。

## 4. 验证
- 单测(harness):before_mutation 签发且 registry 登记非绿;after_green 提交并置绿 +
  rollback_target 命中;abort 回滚且 undoable 不含该 id;pending 未决时再 before_mutation
  报 InvalidInput;熔断链路 rollback_target → kernel id 与 registry 一致。
- 门禁:cargo test -p forma-harness → fmt/clippy -D → gate.sh → cross-check;提交后 sleep 20 复验。
