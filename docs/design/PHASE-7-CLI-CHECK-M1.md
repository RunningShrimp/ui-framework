# PHASE-7-CLI-CHECK-M1 · `forma check --fast` 内环快检

规范锚点:ai-native L253(`forma check --fast` = `--mode diff` `--json`,聚合 Lint + 切片门禁 + Tier 1 单测,内环 < 2 s)+ 总纲 L240(垂直切片门禁:仅扫描变更文件与 1 阶依赖闭包,零容忍新增跨切片违规与 EI 硬编码违例,存量债进抗行号漂移棘轮基线)。

## 1. 范围裁决(M1)

三聚合面中 M1 交付**可确定性复现的两面**,第三面(Tier 1 单测)委派给 `cargo test -p`(见 §2 裁决):

- **Lint 面**:沿 `git diff --name-only` 取变更文件(缺省 HEAD 工作树,`--base <ref>` 可选),逐文件跑既有 `audit_ergonomics` 静态规则面无法逐行复用——M1 聚焦**切片门禁面**,Lint 面输出 `lint: delegated (forma audit)` 占位行,不造假数字。
- **切片门禁面**:复用 `arch_lint` 的依赖发现器,对**变更 crate 及其 1 阶依赖闭包**(读 Cargo.toml 依赖图)跑红线 1/2/2b;新增违例即 fail。存量债棘轮:M1 以「当前已绿」为基线,新违例 = 与基线集合的差集(基线存 `.forma/check-baseline.json`,首次运行自动写)。
- **Tier 1 单测面**:M1 裁决为**不内嵌 cargo test**——内环 < 2 s 的预算下嵌测试即超时,且壳命令层包 cargo 属重复造轮子;`--json` 输出 `"tier1": "delegated"`,文档注明由 CI 外环承接。这是 M1 诚实降级,写进详设待规范核对时不再升级。

## 2. 设计

- `crates/forma-cli/src/check.rs`:`CheckConfig{base, json}`;`changed_crates(repo, base) -> Vec<String>`(git diff 文件路径 → crate 名映射);`dependency_closure(crate, root) -> BTreeSet<String>`(解析 `crates/*/Cargo.toml` 的 path 依赖);`run_check(...) -> CheckReport{violations: Vec<ArchViolation>, baseline: usize, new_violations: usize}`。
- 新违例判定:违规集合 − 基线集合(基线文件含全部当前违例的规范字符串)。违例字符串含 crate+dep+规则,不含行号,天然抗漂移(§L240)。
- 输出:人类可读逐行 + `--json` 结构化;退出码:有新增违例 → 2(`ARCH_OR_LINT_VIOLATION`),否则 0。

## 3. 测试

1. unchanged_workspace_is_clean(真实仓库 diff 空 → new_violations=0, exit 0)。
2. baseline_admits_existing_debt(temp fixture:基线文件预写违例 → 不报新增)。
3. new_dependency_violation_is_reported(fixture:干净基线 + 越层依赖 → 新增 1,exit 2)。
4. json_output_carries_fields(结构化字段齐全)。

## 4. 非目标

Lint 规则内联执行、Tier 1 cargo test 内嵌、TS 面扫描、`--mode full`(M2+)。

## 5. M-1 修订(2026-12-13,评审 REVIEW-2026-12-13 §3 M-1)

评审实证三处假阴性源头,本次全部收口:

1. **首拍静默收编 → `--write-baseline` 显式同意**:基线缺失且存在违例时,`run_check` 拒绝(`check baseline missing (…): N current violation(s) would be silently admitted as debt; rerun with --write-baseline to seed it`,usage exit 1),不再把现存违例静默写成基线;`--write-baseline` 后播种并在输出加 `baseline: seeded N violation(s) as debt (--write-baseline)` 行、`--json` 增 `baseline_seeded`。零违例首拍仍静默播种空基线(诚实 bootstrap,无收编风险)。
2. **缺省 diff 基准改 HEAD**:`changed_crates` 无 `--base` 时显式传 `HEAD`(暂存与未暂存都算变更)——旧行为只比工作树 vs 暂存区,`git add` 之后 diff 为空 → scanned 0 → 假阴性 clean,与 §1「缺省 HEAD」注释矛盾。
3. **`--mode` 拒绝未知值**:解析只接受 `fast`(出现即接受但值收下丢弃 → 现按值校验,`unknown --mode <v> (only 'fast' is supported)` usage 拒绝)。
4. **render 措辞修正**(顺手,同文件历史缺陷):clean 行原把**总违例数**误标为 "new violation(s)",改为 `check: clean (N new violation(s); M admitted as baseline debt)`,N 恒为真实新增数。

`CheckConfig` 增 `write_baseline: bool`;`CheckReport` 增 `baseline_seeded: bool`。测试新增:首拍需显式同意(拒绝且基线文件不落盘)、consent 后播种、缺省 HEAD 口径(仅暂存的违例仍被抓,exit 2)、`--mode` 拒绝/接受、`--write-baseline` 解析。e2e 重放(真实仓库克隆):首拍拒绝 exit 1 → `--write-baseline` 播种 1 条 → `--mode diff` 拒绝 → 仅暂存场景 scanned 含该 crate(旧实现为 0)。
