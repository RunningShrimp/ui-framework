# PHASE-8 WINDOW BACKFILL M1 — report 实测窗口回填 window_days

规范出处:ai-native §6.4 并行门禁表(`window_14d`: 观察窗 ≥14 天才可判 L2/L3)。
现状:`judge_parallel_gate` 的 `window_14d`/`window_30d` 列只能由显式 gate-input
提供;无 gate-input 时 report 走实测回填链(L1 前置 + TRR/Pass@1/Churn),但
churn 用的是 `config.window_days`(CLI 缺省 14)实测——窗口长度已知却没进
`GateInputs.window_days`,导致 `window_14d` 恒 unknown,链路断裂。

## 方案(只填空,优先级链不变:gate-input > snapshot > external > measured)

1. `merge_churn_auto` 扩为三参:`merge_churn_auto(inputs, churn, window_days: Option<u32>)`
   — churn 回填成功(`Some`)且 `inputs.window_days` 为空时,
   `inputs.window_days = window_days`(实测窗口即证据窗口);显式输入不覆盖。
   - l3_window_days 不在本 M1 范围(L3 需 30 天持续观测,无本地代理)。
   - 既有调用点:promote 分支与 report None 臂,均传 `Some(config.window_days)`,
     且仅在 `measure_churn` 返回 `Some` 时语义成立(函数内以 churn.is_some() 门控)。
2. `GateInputs` 不加字段;`window_days: Option<u32>` 已存在(metrics.rs:700)。

## 验收

- 测试 +3:`merge_churn_auto_fills_window_days_from_measurement`(Some 链)、
  `merge_churn_auto_keeps_explicit_window_days`(显式优先)、
  `merge_churn_auto_without_measurement_leaves_window_unknown`(None 不填)。
- 冒烟:临时 git 仓 `forma metrics report --format json`,`window_14d` 进 passed
  (churn 实测成立、窗口 14)。
- 门禁:fmt/clippy/test + `gate.sh --with-linux` RESULT PASS。
