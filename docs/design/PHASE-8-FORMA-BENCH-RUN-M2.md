# PHASE-8 · FORMA-BENCH-RUN M2(§6.2/§8.3 Phase 4,执行面)

- 日期:2026-12-12 · 状态:已实现 · 依赖:PHASE-8-FORMABENCH-SUITE-M1(注册表+校验)、
  PHASE-7-CLI-AUDIT-M1(EI 断言器)、forma-ax::audit(AI-M5)。

## 目标
把 `bench-suite` 从"仅校验"推进到"可执行":每条用例经确定性场景(seed 复现)驱动
真实帧循环(engine tick),再用 `forma_ax::audit` 对该用例声明的 `invariants` 子集断言。
全部通过 exit 0;任一用例失败 exit 3(`ERGONOMIC_INVARIANT_FAIL`,§2.4)。

## 场景确定性(slice × seed → 同一场景)
- 视口 320×240;`build_scene(engine, 3 + seed % 5)`(ListItem 列表,命名);
- 追加 1 个 Button(48×48,命名,挂 scene.list)——合规目标;多按钮会引入
  EI-01 相邻热区间距约束,M2 场景保持单按钮(断言面仍覆盖 EI-01/08 尺寸与命名);
- `engine.tick` 后 `audit_with(min_target_px = 24)`;
- 过滤:只计 `case.invariants` 声明的不变量违例;空 = 通过。
- 负向对照:内部 `run_case(violation_injection: true)` 注入 10×10 小目标,单测断言
  它必然触发 EI-01 失败——证明断言器不是恒真(探针可失败才算探针)。

## CLI 面
`forma bench-suite [--validate | --run] [--suite path] [--filter FB-xx] [--slice s] [--tier N]`

- 无 flag = `--validate`(M1 兼容,exit 0/2);`--validate --run` 互斥(usage 错误 exit 2? →
  usage 走 CliError,exit 1 文案)。选 `--run`:
  - 先跑 M1 六规则校验,违例 → exit 2(不执行);
  - 逐用例执行,stdout 单行 JSON:
    `{"suite":..,"ran":N,"passed":P,"failed":F,"cases":[{"id","slice","tier","invariants","pass","violations":[..]}]}`
  - `--filter/--slice/--tier` 为执行子集选择(可叠加,交集语义);ran=0 合法(exit 0)。
- 退出码:0 全过 / 1 运行期错误 / 2 套件校验违例 / 3 任一用例不变量违例。

## 实现落点
- `suite.rs`:新增 `CaseOutcome`、`run_case(case, injection) -> Result<CaseOutcome, FormaError>`、
  `run_suite_run(path, filter) -> Result<(String, i32), CliError>`;
  `Command::BenchSuite(BenchSuiteConfig { path, run, filter, slice, tier })` 替换单 PathBuf
  (解析臂同步改;`--validate`/`--run` 默认 validate)。
- 零新依赖;kernel 零改动;engine/ax/layout 已在 forma-cli 依赖面(audit.rs 同面)。

## 测试(行为化命名,tempdir/显式路径)
1. `run_mode_on_valid_suite_reports_50_passes_exit_0`
2. `slice_filter_runs_only_matching_cases`
3. `tier_filter_intersects_slice_filter`
4. `unknown_filter_id_reports_zero_ran_exit_0`
5. `injected_violation_fails_its_case_exit_3`(负向对照,证明探针可失败)
6. `invalid_suite_still_blocked_before_run_exit_2`
7. `validate_and_run_flags_are_mutex`

## 冒烟
- `forma bench-suite --run` → exit 0,`"ran":50,"failed":0`。
- `forma bench-suite --run --slice kernel` → exit 0,`"ran":4`。
