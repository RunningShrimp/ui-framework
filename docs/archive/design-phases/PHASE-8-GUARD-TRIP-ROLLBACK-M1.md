# PHASE-8-GUARD-TRIP-ROLLBACK-M1 · 熔断即回滚闭环(ai-native §5.2×§5.3)

规范出处:§5.2「任务状态从 Level C 快照恢复到 last_green_checkpoint」+ §5.3 Trip 动作
「rollback to last_green_checkpoint + escalate」。R275 的 `breaker` 只输出判定;
M1 把 Trip 的回滚半边接通:判定 Trip → 解析 last_green_checkpoint(Level C 租约字段)
→ 恢复对应 Level A Shadow Ref 工作树 → 释放租约。升级半边(§5.4 escalate)已独立存在。

## 形态

新增 `crates/forma-harness/src/guard.rs`:

```rust
pub struct GuardOutcome { pub verdict: BreakerVerdict, pub restored: Option<String> }
pub fn enforce(
    input: &BreakerInput,
    limits: &BreakerLimits,
    repo: &Path,
    lease: &LeaseManager,
    task_id: &str,
    now_ms: u64,
) -> Result<GuardOutcome, FormaError>;
```

- evaluate → Continue/Warn: renew(task_id, now) 并原样返回(restored=None)。
- Trip: lookup 租约取 last_green_checkpoint(形如 `refs/forma-checkpoints/<s>/<nnn>`);
  有 → GitRepo::restore_worktree(ShadowRef{name, commit: rev-parse 该 ref}) +
  release(task_id);无 → 仍 release(无锚可回,如实退化);restored=Some(ref 名/None)。
- ref 名非法(非 SHADOW_REF_PREFIX)→ InvalidOperation(防注入)。

CLI:`forma guard --repo <path> --task <id> [--now-ms <u64>] [--steps/--tokens/…计数旗标,
同 breaker] [--json]`——Trip exit 6(与 breaker 一致),否则 0;输出信封
{tool:"guard",verdict,restored?}。Trip 时 stderr 照常。

## 测试

- 临时仓库+租约:mark_green 到 shadow ref → 步数超标 enforce → 工作树回到绿点、
  restored=Some、租约已释放。
- Trip 但无租约/无 last_green → restored=None、不报错。
- Continue → renew 后租约在、restored=None。
- 非法 last_green_checkpoint 字符串 → InvalidOperation。

## 验证

`cargo test -p forma-harness --lib guard && cargo test -p forma-cli --lib guard`
→ fmt/clippy/gate.sh/cross-check.sh → 提交。
