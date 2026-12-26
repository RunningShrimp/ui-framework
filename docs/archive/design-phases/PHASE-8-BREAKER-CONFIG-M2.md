# PHASE-8-BREAKER-CONFIG-M2 · 阈值配置覆盖(ai-native §5.3)

规范出处:`docs/architecture/ai-native-harness-and-governance.md` §5.3(628–647 行)。
M1(提交 5f0c5bc/e35415a)只用 `BreakerLimits::default()` 硬编码阈值;M2 允许仓库级微调。

## 形态

`crates/forma-harness/src/breaker.rs` 新增:

```rust
pub const BREAKER_CONFIG_RELPATH: &str = ".forma/breaker.toml";
impl BreakerLimits {
    /// 读取 `<repo>/.forma/breaker.toml` 覆盖默认阈值;文件缺失 → 默认值。
    pub fn from_repo(repo: &Path) -> Result<Self, FormaError>;
}
```

- 解析器:**零新依赖**的极简 `key = value` 行解析(跳过空行/`#` 注释;非 u64 值 →
  `InvalidOperation` 携带行内容)。合法键:`max_steps`、`max_budget_tokens`、
  `budget_warn_percent`、`max_self_heal_retries`、`repeat_fingerprint_limit`;
  未知键 → `InvalidOperation`(防拼错静默失效)。解析后走既有 `validate()`。
- CLI:`forma breaker` 执行体改用 `BreakerLimits::from_repo(&repo)`。
  **旗标不覆盖阈值**(实现期裁定):`--steps`/`--tokens` 等旗标语义是"喂当前计数"。
  若让旗标同时抬升对应阈值,`--tokens 100000` 会使 max=100000,trip 检查(≥max)
  先于 warn(≥80%),Warn 分支从此不可达——M1 既有测试 `breaker_warn_exits_zero`
  也依赖该语义。阈值调整只走 `.forma/breaker.toml`;`BreakerFlagOverrides`
  保留为 harness 公共 API(供 MCP 工具族显式覆盖,自担 Warn 可达性)。

## 测试

- 配置文件覆盖各键生效;缺失文件回默认;注释/空行跳过;未知键与非数字值报错;
  越界值(如 warn 120)被 validate 拒绝。
- CLI:配置 max_steps=3 + `--steps 30` → 旗标胜出 trip;仅配置 → 配置生效。

## 验证

`cargo test -p forma-harness --lib breaker && cargo test -p forma-cli --lib breaker`
→ fmt/clippy/gate.sh/cross-check.sh → 提交。
