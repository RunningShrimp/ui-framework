# ADR-014: metrics 评估类子命令的确定性退出码派生映射

- 状态:已裁决(2026-12-13)
- 关联:ai-native §2.4 确定性退出码规范;PHASE-8-GATE-PROMOTE-M1;PHASE-8-HCE-COMMAND-M1;PHASE-8-HCE-COMMAND-M1 退出码节;评审 ui-framework-REVIEW-2026-12-13.md M-12。

## 背景

§2.4 全局退出码表只定义 0-6 的**工程语义**,未写各子命令如何把判定结论映射进该表;
metrics 评估类子命令(`hce`/`promote`/`regress`/`trr`/`vt`/`report`/`--check-parallel-gate`)
在实现里各自落了映射,其中 `hce` fail 与 `promote` 未变更是**裸字面量 2**(lib.rs),
且映射关系只存在于 PHASE 详设文档——评审 M-12 定性为契约漂移面。

## 决策

1. metrics 评估类子命令的退出码是 §2.4 全局表的**派生映射**,由本 ADR 一次定义;
   实现代码一律引用 `EXIT_*` 命名常量并注释本 ADR,禁止裸字面量。
2. `metrics hce`:verdict `pass`/`insufficient` → `0`;`fail` → `2`。
   `2` 在此取 ARCH_OR_LINT_VIOLATION 的**广义语义:静态/判据族判负**——hce 是
   CI 直接当门禁用的判据命令,判负与 arch-lint 违例同码(阻断合并,回流自愈)。
3. `metrics promote`:升级并落盘 → `0`;判定后等级未变(含证据回落棘轮保持)→ `2`
   (棘轮未前进视同「基线退化族」信号,提示编排器目标等级未达成;文件不重写);
   `--gate-input` 缺失等 usage 错误 → `1`(RUNTIME_OR_ENV_ERROR,经 `CliError::usage`)。
4. `metrics regress`:verdict `fail` → `4`(PERF_OR_BUDGET_REGRESSION);其余 `0`。
5. `trr`/`vt`/`report`/`--check-parallel-gate` → 恒 `0`:它们是**证据输出命令**,
   判定结论在 JSON(verdict/level/changed/gate),编排器自行裁决(PARALLEL-GATE-M2 先例)。

## 理由

- 行为与 PHASE-8-GATE-PROMOTE-M1(退出码节:0=落盘/2=未变)与 PHASE-8-HCE-COMMAND-M1
  (fail exit 2)既有契约、既有测试(`promote_steps_one_level_per_run` 等)完全一致,零行为变化;
- 把派生映射从 PHASE 文档升格到架构规范,消除「spec 只定义全局语义、子命令语义散落详设」的漂移;
- 命名常量化后,后续再改映射必须动 ADR,评审可静态 diff 出字面量回归。

## 放弃的方案

- promote 未变更改 exit 0:破坏既有契约与依赖该信号的编排逻辑;「棘轮未前进」值得非零提示。
- 为 hce/promote 发明 7/8 新码:违反 §2.4「严禁各子命令自行发明冲突状态码」。