# PHASE-8 FormaBench-50 回归用例集 M1(ai-native §6.2/§8.3 Phase 4)

## 目标

把「双周多模型 FormaBench-50 HCE 回归」的**用例注册表**落成仓库内静态资产 + 可校验 CLI,
M1 只做"注册表 + 加载/校验",不执行用例本身(执行面留给 FormaBench 引擎后续里程碑)。

## 数据面

- 注册表:`formabench/suite.json`(仓库内静态资产,serde_json;仓禁新增 toml 依赖)。
- 形制:

```json
{
  "version": 1,
  "name": "formabench-50",
  "cases": [
    { "id": "FB-01", "slice": "kernel", "tier": 1, "seed": 1,
      "invariants": ["EI-01"] }
  ]
}
```

- 字段语义:`id` 用例号(全局唯一);`slice` 垂直切片;`tier` 1|2|3(测试金字塔层);
  `seed` 复现种子(§4.5 复现命令含 `--seed`,禁止 0);`invariants` 关联
  `EI-01..EI-08` 断言器(§4.4)。

## CLI 面

`forma bench-suite --validate [path]`(缺省 `formabench/suite.json`):

- 加载失败/JSON 非法 → RUNTIME exit 1(`CliError::runtime`,错误即 Prompt 文案)。
- 校验规则(全部确定性,违反 → exit 2 `ARCH_OR_LINT_VIOLATION`):
  1. `cases.len() == 50`(SUITE_SIZE);
  2. `id` 非空且全局唯一;
  3. `tier ∈ {1,2,3}`;
  4. `seed > 0`;
  5. `invariants` 每项匹配 `EI-0[1-8]`;
  6. `slice` 非空。
- 输出:stdout 单行 JSON
  `{"suite":"formabench-50","cases":50,"valid":true,"errors":[]}`;
  失败时 `errors` 为逐条人读文案,exit 2。

## 实现落点

- 新模块 `crates/forma-cli/src/suite.rs`:`SUITE_SIZE=50`、`SuiteCase`/`SuiteManifest`
  (serde Deserialize)、`load_suite(path)`、`validate(&manifest) -> Vec<String>`、
  `run_suite_validate(path) -> Result<i32, CliError>`。
- `lib.rs`:新 `Command::BenchSuite { path: PathBuf }` + 解析臂 `bench-suite` +
  exec 臂(exit 0/2 直接透传,不折进 CliError)。
- 零新依赖(serde/serde_json 已登记);kernel 零改动。

## 测试(行为化命名,tempdir 隔离,显式路径)

1. `valid_suite_of_50_passes_with_exit_0`
2. `forty_nine_cases_fail_with_case_count_error`
3. `duplicate_case_id_is_reported`
4. `invalid_tier_is_reported`
5. `zero_seed_is_reported`
6. `malformed_json_is_runtime_error`

## 冒烟

- `cargo run -q -p forma-cli -- bench-suite --validate` → exit 0,`"cases":50`。
