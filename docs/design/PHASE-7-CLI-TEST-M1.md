# PHASE-7-CLI-TEST-M1 · `forma test --slice` 行为优先无头测试运行器

规范锚点:ai-native L255(`forma test`:`--slice <name>` `--tier 1|2|3` `--seed <n>` `--artifact-dir <dir>`,Vitest / cargo-nextest 统一封装,Tier 1 < 1 s)、L756(Reproduce First:改码前必须先 `forma test --slice <name>` 复现)、L802(失败 → Exit 3 红色基线)。

## 1. 范围裁决(M1)

统一封装 M1 只接 **cargo-nextest 语义的 `cargo test`**(nextest 未进依赖登记,引入需登记;`cargo test --package <crate> <filter>` 等价 Tier 1 切片运行);Vitest 面留 M2(TS 前端测试尚无基建)。

- **slice → crate 映射**:`--slice <name>` 解析为 `crates/forma-<name>`(名字即 crate 短名,如 `forma test --slice kernel`);不存在的 slice → usage 退出 1。
- **tier**:`--tier 1`(缺省)= `cargo test -p <crate>`(lib 单测,Unit);`2` = 追加 `--tests`(集成);`3` = 全 workspace(显式全量)。M1 不区分行为/视觉标签——层级即范围,这是对 L255 的最小诚实子集。
- **seed**:`--seed <n>` 注入 `FORMA_TEST_SEED` 环境变量(确定性随机面为 M2,先固化通道)。
- **artifact-dir**:失败时把 `cargo test` 原始输出写 `<dir>/forma-test-<slice>.log`。
- **退出码**:对齐 §2.4 —— 测试失败 → 3(`PERF_OR_BUDGET_REGRESSION`?不对:测试失败属 `RUNTIME_OR_ENV_ERROR=1`?裁决:复用 L802 红色基线语义 = **Exit 3**?L802 写「确认红色基线 (Exit 3)」而 §2.4 表 3 = `ERGONOMIC_INVARIANT_FAIL`。冲突裁决:Exit 3 在 L802 的语境是「行为基线违规」,与 ergonomics 同档——**M1 采用 Exit 3**(测试失败 = 行为不变量破坏),留痕不二次发明;usage 错误 1。
- **输出**:转发 cargo 输出尾部(失败时全量),人类可读;`--json` 汇总 `{slice, tier, passed, failed}`。

## 2. 测试

1. unknown_slice_is_usage_error(exit 1,不跑 cargo)。
2. tier3_requires_slice_removed(裁决:`--tier 3` 允许无 slice = 全 workspace)。
3. runner_builds_expected_command(纯函数 `test_command(slice, tier) -> Vec<String>` 断言参数序)。
4. failing_slice_maps_to_exit_three(临时 git fixture + 假 slice 名?——不行,需真 crate;改用注入:`run_with_runner(cmd_runner, ...)`,测试注入假 runner 返回失败 → exit 3)。runner 抽象成 `Fn(&[&str]) -> std::process::Output`。

## 3. 非目标

Vitest 封装、SSIM 视觉回归、DLP×自适应矩阵(L241 属外环 Tier 2/3 编排,M2+)、自愈包生成、行为标签路由。
