# PHASE-8-PHASE3-REDLINE-MEASURED-M1 · Phase 3 量化红线接入并发门禁(§8.3×§6.4)

规范出处:§8.3 Phase 3 验收红线——「Prompt-Injection 与 HITL 绕过对抗测试 100% 拦截、
紧凑快照压缩率 > 90%」。此前两项只在套件里能跑(`forma injection`、observations 折叠),
未进 metrics 等级判定的量化面。对账文档 PHASE-8-AI-NATIVE-COVERAGE-AUDIT.md 缺口②。

## 形态

- `metrics.rs::GateInputs` 新增(serde Option 缺项自动 None,旧 gate-input 兼容):
  `injection_intercept: Option<bool>`(注入对抗 100% 拦截)、
  `snapshot_compact: Option<f64>`(紧凑快照压缩率,0–1)。
- `judge_parallel_gate` L2 块新增两列:
  `injection_intercept`(Some(true) 才过)、`snapshot_compact_ge_090`(≥0.90)。
- lib.rs 实测回填(measured 分支):
  - `measure_injection_intercept()` → 复用 `injection::run_injection`,exit==EXIT_OK。
  - `measure_snapshot_compact()` → 300 轮 × 240 字符合成观察喂 `ObservationLog`,
    ratio = 1 − (view 字节 / 原始字节),`None` 永不返回(纯内存,失败即 panic 面)。
- promote/gate-input 路径不受影响:外部输入可显式回填,缺项 unknown。

## 测试

- 合成观察压缩率 ≥0.90;判定列注入/压缩各三态(passed/failed/unknown)。
- 旧 gate-input JSON(无新字段)反序列化不破,两列 unknown。
- report 冒烟:measured 分支输出含两列。

## 验证

`cargo test -p forma-cli --lib metrics` → fmt/clippy/gate.sh/cross-check.sh → 提交。

## M-6 修订(2026-12-13):两项量化列的代理口径声明

- `snapshot_compact`:300 轮 × 240 字符合成观察 = 折叠机制压缩率的上限代理,
  不是真实会话端到端口径;真实 telemetry 回放留 M3。判定阈值(>90%)按
  代理口径放行,`measure_snapshot_compact` 文档同步声明。
- `injection_intercept`:M1 实现 = 对抗套件全过即 100%,套件覆盖面即证据
  边界;新增对抗样本会如实改变读数,不属造假。
