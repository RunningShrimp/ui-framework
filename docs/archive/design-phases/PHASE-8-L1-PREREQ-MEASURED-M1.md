# PHASE-8 · L1 前置本地测量 M1(check_fast + checkpoint drill)

规范出处:ai-native §6.4 并行门禁 L1 前置表;R258(PHASE-8-PARALLEL-GATE-MEASURED-M1)已把 report 路径接上 judge,但 `check_fast_ms` / `checkpoint_drill_pass` 两项 L1 前置仍恒 unknown(无本地源),导致等级永远早退在 L0、指标列不核算。本里程碑给这两项补本地测量源,M1 范围只做"测量并回填",不新增子命令、不引入外部证据文件。

## 设计

### measure_l1_prereqs(lib.rs 私有)

```rust
fn measure_l1_prereqs(repo: &Path) -> (Option<u128>, Option<bool>)
```

- **check_fast_ms**:计时包裹 `crate::check::run_check(repo, &CheckConfig::default())`——默认基线即"编辑后内环快检"语义(§ai-native L253);`Ok` 时返回耗时**微秒**(B-1 修订,见下),`Err` 返回 `None`(测量失败≠门禁通过,不得臆造)。`run_check` 是纯进程内 lint 扫描(无子进程),毫秒级开销,report 路径可承受。
- **checkpoint_drill_pass**:走 `forma_harness::CheckpointCommand` 三步演练 `Create{session:"forma-report-drill",step:0} → List → Restore`,三步全部 `Ok` 才 `Some(true)`;任一步失败(典型:非 git 仓库)`Some(false)`?——**否**,返回 `None`。理由:非 git 仓库是"无源",不是"演练失败";只有 git 可用且演练步骤报错才判 false。区分:先探测 `.git` 目录存在,存在才跑演练。
- Restore 在 clean 工作树上恢复到 HEAD 检查点是无操作,不留脏文件;session 用固定 id `forma-report-drill`,重复 report 会在同一 session/step 幂等覆盖(Checkpoint Create 语义:同 step 重建)。

### report 分支接线

R258 的 `report_gate_inputs` 保持四参不变(纯函数、测试稳定);在 None 臂构造后补两字段:

```rust
let mut inputs = metrics::report_gate_inputs(...);
let (fast_us, drill) = measure_l1_prereqs(&invocation.repo);
inputs.check_fast_ms = fast_us.map(us_to_ms_ceil);
inputs.checkpoint_drill_pass = drill;
metrics::judge_parallel_gate(&inputs)
```

外部证据路径(gate-input 分支)不测:外部数据优先,M1 不在显式证据路径里混入本地测量。

## 验收

1. `measure_l1_prereqs` 在干净 git 仓库返回 `(Some(_), Some(true))`,微秒数非零;非 git 目录返回 `(Some(_), None)`。
2. judge 联动:双源 + audit_clean 补齐后 L1 前置全部 passed,等级可越过 L0 早退(在 trr 等指标已有源时按 §6.4 表逐级核算)。
3. `forma metrics report` 冒烟:gate JSON 不再出现 `check_fast_lt_2s`/`checkpoint_drill` unknown(本地仓库)。
4. 全量门禁 mac + podman 双绿,fmt/clippy/arch-lint 零警告。

## B-1 修订(2026-12-13,评审 ui-framework-REVIEW-2026-12-13)

评审 B-1:`as_millis()` 截断在 Linux 并行调度下把 <1ms 的真实测量记成 `fast_ms=Some(0)`,断言 `> 0` 间歇失败(podman 循环 6/12 红,探针 `PROBE l1: fast_ms=Some(0) drill=Some(true)`)。修订:`measure_l1_prereqs` 内部刻度改微秒(`as_micros`);报告契约 `check_fast_ms` 字段名与毫秒口径、`<2000ms` 阈值均不变,回填经 `us_to_ms_ceil`(div_ceil)向上取整——任何非零测量取整后不得为 0。验收加严:podman 同二进制 `cargo test -p forma-cli` 循环 ≥12 次全绿。

## 非目标

- DER/HCE/escape 三项仍无本地源(§6.2 外部数据源,后续里程碑)。
- 不做 drill 结果持久化/历史窗口。
- 不改 `check_parallel_gate` 兼容入口。
