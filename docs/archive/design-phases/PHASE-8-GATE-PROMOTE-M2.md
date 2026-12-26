# PHASE-8-GATE-PROMOTE-M2 · promote 接入 bench-run 快照证据

规范出处:ai-native §6.4 门禁等级(P1 证据自动化延续,ADR-010 闭环精神)。
前置:PHASE-8-GATE-PROMOTE-M1(ffa24fd,`forma metrics promote` 棘轮核心)、PHASE-8-BENCH-METRICS-M1(d04d2c1,bench-run-latest.json 快照)。

## 问题

M1 的 promote 需要调用者手写 `--gate-input` JSON;R236 已把 bench 套件结果落盘
`.forma/metrics/bench-run-latest.json`(含 pass1),人工搬运是重复劳动且易抄错。

## 设计

1. `MetricsConfig` 新增 `bench_run: Option<PathBuf>`(promote 与 report 共用,默认
   `.forma/metrics/bench-run-latest.json` 相对 repo 根)。
2. `promote_gate` 保持纯函数不动;新增 `merge_bench_snapshot(inputs, snapshot)`:
   - 仅当 `inputs.pass1 == None` 时用快照 `pass1` 回填;显式输入永远优先(不造假数字,
     M1 裁决延续:快照缺失/损坏 = 不回填,字段保持 None → unknown)。
   - 其余字段(check_fast_ms 等)不在快照里,一律不动。
3. exec Metrics promote 分支:读快照 → merge → promote_gate;输出 JSON 增
   `"pass1_source": "bench-run-latest.json" | null` 复用 M2a 的 source 语义。
4. CLI:`forma metrics promote --gate-input <file> [--bench-run <path>]`(缺省路径自动探测,
   `--bench-run` 显式指定;不提供"禁用"旗标——删掉快照文件即禁用)。

## 退出码 / 边界

不变:0=变化落盘 / 2=未变 / 1=I/O。快照缺失不报错。

## 测试清单

- `merge_bench_snapshot_fills_missing_pass1_only`
- `merge_bench_snapshot_explicit_input_wins`
- `promote_uses_default_bench_snapshot_without_flag`(端到端:tmpdir 造 repo 布局)
- `promote_missing_snapshot_keeps_pass1_unknown`
- 既有 5 个 promote 测试保持绿(回归)。

## 非目标

- 不做快照新鲜度校验(saved_at 窗口)——M3 候选。
- 不自动填 trr/p0(快照无此数据)。
