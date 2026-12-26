# PHASE-8-BREAKER-M1 — 四维熔断器（ai-native §5.3）

## 目标

把 §5.3 的「成功快、失败慢」四维硬熔断从文字规范落成确定性引擎：`forma-harness`
新增纯函数 `breaker` 模块，`forma` CLI 暴露 `breaker --eval` 子命令，供
Harness 循环在每步后判定 Continue / Warn / Trip。M1 只做判定与诊断输出，
不绑定租约文件（后续 M2 再接 `.forma/harness-state.json` 自动喂入）。

## 四维输入与默认阈值（§5.3 表格为真相源）

| 维度 | 字段 | 默认阈值 | 触发动作 |
| --- | --- | --- | --- |
| 最大执行步数 | `steps: u32` | `max_steps=25` | Trip（回滚+升级 exit 6） |
| Token/费用预算 | `tokens: u64` | `max_budget_tokens=120_000`，80% 先 Warn | 80% Warn（禁新增探索）；100% Trip |
| 单轮自愈重试 | `self_heals: u32` | `max_self_heal_retries=3` | Trip |
| 重复失败指纹 | `repeat_fingerprints: u32` | `repeat_fingerprint_limit=2` | Trip（Doom Loop） |

## 形态

```rust
pub struct BreakerLimits { max_steps: u32, max_budget_tokens: u64,
    budget_warn_percent: u64, /* 默认 80 */ max_self_heal_retries: u32,
    repeat_fingerprint_limit: u32 }   // Default = 上表
pub struct BreakerInput { steps, tokens, self_heals, repeat_fingerprints }
pub enum BreakerVerdict { Continue, Warn { dimension: &'static str, percent: u64 },
    Trip { dimension: &'static str, action: &'static str } }
pub fn evaluate(input: &BreakerInput, limits: &BreakerLimits) -> BreakerVerdict;
```

判定顺序（先严后宽）：repeat_fingerprints → self_heals → tokens(≥100%) →
steps → tokens(≥80% Warn) → Continue。Trip 动作文案固定「rollback to
last_green_checkpoint + escalate (exit 6)」。

## CLI

`forma breaker --steps N --tokens N --self-heals N --repeat N [--json]`
- `--json`：`{"tool":"breaker","verdict":"continue|warn|trip","dimension":…,"percent":…}`
- 退出码：Continue=0、Warn=0、Trip=6（对齐 §5.4 escalation exit 6）。
- 缺省维度按 0 计（未提供即未超）。

## 测试（行为化命名，一个测试一个行为）

`evaluate`：`repeat_fingerprint_limit_trips_first`、`self_heal_cap_trips`、
`token_budget_trips_at_hundred_percent`、`steps_cap_trips`、
`token_budget_warns_at_eighty_percent`、`within_all_limits_continues`、
`trip_priority_is_repeat_then_selfheal_then_tokens_then_steps`、
`zero_input_continues_with_defaults`、`custom_limits_are_honored`。
CLI：`breaker_json_envelope_shapes_trip`、`breaker_trips_map_to_exit_six`、
`breaker_warn_exits_zero`。

## 验收与门禁

- forma-cli lib 全绿；fmt / clippy -D warnings / `cargo test --workspace` /
  arch-lint / agents 预算 / metrics report / podman rust:1.99-trixie 全量 PASS。
- 红线：库代码禁 unwrap/expect；错误走 `FormaError`；无外部新依赖。
