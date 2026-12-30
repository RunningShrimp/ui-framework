# Wave 35 实施计划：v0.1.0 发布就绪、打包验证与诚实签收

> **基线**: `0841bd2`（自 `feat/wave34-local-ci-actionlint-and-ohos-hardening` 切出分支 `feat/wave35-release-readiness-packaging-and-signoff`）
> **状态**: `Wave 35 已完成（待最终验收与人工发布）`
> **前置波次**: [Wave 34 计划](2026-12-30-wave-34-local-ci-actionlint-and-ohos-hardening.md) · [Wave 33 计划](2026-12-30-wave-33-ohos-focused-ime-wayland-key-repeat-android-ime-macos-gpu-skip.md)
> **关联规范**: [SPEC-V3-05](../../sdd/v3/SPEC-V3-05-FLAGSHIP-APPS-OSS-RELEASE-AND-V1-FREEZE.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md)

---

## 目标与基线

- **目标**：建立诚实的 `v0.1.0` 开源治理与 11 核心 crate `crates.io` 发布就绪状态，交付自动化 `scripts/check-release.sh` 门禁脚本，对齐 CI 工作流与 crate 元数据，修正 Wave 34 文档表述歧义，并固化供人工维护者执行的 L0→L4 拓扑发布与分支晋级操作手册（Runbook）。
- **诚实边界与外部动作禁令**：
  - 维持 **not 8/8 GA; `pending-physical-board / pending-commercial-agc`**；本地 CI、容器、模拟器、仿真器与转译层结果不替代物理真机硅片或商业 AGC 签收。
  - **严禁未授权外部动作**：不执行 `git push`、不开/不合 PR、不打 `git tag`、不执行真实 `cargo publish`。
- **当前基线（`0841bd2`）**：
  - Waves 22–34 已完成；Wave 34 全量 7 阶段 [`scripts/local-ci.sh`](../../../scripts/local-ci.sh) 在 `5a754cc` 耗时 `247s`（`4m7s`）全绿（零警告、未传 `--skip-*`），HarmonyOS NEXT 双端 8-Marker E2E `2/2` 通过，文档后回归门禁已通过。
  - 根工作区版本为 `0.1.0`（11 个核心 `crates/*` 均未设 `publish = false`）；非核心子包 `bindings/forma-ohos-napi`、`bindings/forma-uniffi`、`packages/forma-render-embedded`、`packages/forma-syntax` 显式保持 `publish = false`。
  - 既有的 [RELEASE-SIGN-OFF.md](../../acceptance/RELEASE-SIGN-OFF.md) 保持不动；Wave 35 新建 `docs/acceptance/RELEASE-READINESS-V0.1.md` 作为 `v0.1.0` 诚实发布就绪清单。

---

## 硬约束（Hard Invariants）

- **零新增外部依赖**：严禁新增外部 crate，严禁修改根 `Cargo.toml` / `Cargo.lock`；根 `Cargo.lock` 中 `uniffi == 0`。
- **架构与契约冻结**：严格遵守 `ADR-018`（L0–L4 DAG，11 个核心 crate，零跨层违例）与 `ADR-025`（[`tests/parity/tests/v1_contract_freeze.rs`](../../../tests/parity/tests/v1_contract_freeze.rs) 全绿）。
- **脚本可移植性与干净退出**：`scripts/check-release.sh` 须兼容 macOS Bash 3.2、`set -euo pipefail`、`shellcheck -S warning` 零告警，并通过 `EXIT`/`INT`/`TERM` `trap` 清理临时脚手架目录与任何意外生成的未跟踪 `Cargo.lock`。
- **默认 CI 语义保持一致**：`scripts/local-ci.sh` 新增的 `--job release` 为 opt-in，`--job all` 继续与 GitHub Actions 7 阶段 1:1 对齐。
- **仓库卫生**：`AGENTS.md <= 3000` 字符；`forma-kernel` LOC `<= 15000`；受跟踪文件零个人宿主绝对路径或本地 `file://` URI 及凭据泄露；零残留临时 `Cargo.lock`。
- **子任务隔离**：Wave `35B1–35B4` 文件所有权严格互斥，子任务执行期间**严禁**执行 `git commit`。

---

## 阶段结构

```mermaid
flowchart LR
    W35A["35A: 分支与 Wave 35 计划文档"]
    W35B1["35B1: scripts/check-release.sh + local-ci.sh + chmod 755"]
    W35B2["35B2: ci.yml + e2e-cron.yml + forma-platform 元数据"]
    W35B3["35B3: Wave 34 gates-linux 表述修复 + README 更新"]
    W35B4["35B4: RELEASE-READINESS-V0.1.md 清单与发布 Runbook"]
    W35C["35C: 集成 + 复审 + 双站验证 + 文档对账 + 验收复审 + 门禁 + 摘要"]

    W35A --> W35B1 & W35B2 & W35B3 & W35B4
    W35B1 & W35B2 & W35B3 & W35B4 --> W35C
```

---

## Wave 35A：分支切出与计划文档

1. **分支切出**：确认工作区干净且 `HEAD == 0841bd2`（`feat/wave34-local-ci-actionlint-and-ohos-hardening`），切出分支 `feat/wave35-release-readiness-packaging-and-signoff`。
2. **本计划文档**：新增 `docs/superpowers/plans/2026-12-30-wave-35-release-readiness-packaging-and-signoff.md`，校验零个人绝对路径且全部相对链接有效（未创建的 Wave 35B 产物以纯反引号标注）。
3. **提交**：仅暂存本计划文档并提交 `docs(wave35a): plan wave 35 release readiness, packaging verification, and v0.1.0 sign-off`；不推送远端。

---

## Wave 35B：严格互斥并行矩阵（`35B1–35B4`，零文件重叠，子任务内不提交）

| Worker | 独占文件所有权（严禁跨界） | 核心交付范围 | 关键约束与验收 |
| --- | --- | --- | --- |
| **35B1** | `scripts/check-release.sh`（新建 `0755`）、[`scripts/local-ci.sh`](../../../scripts/local-ci.sh)、[`scripts/reproducible-build.sh`](../../../scripts/reproducible-build.sh)（仅权限）、[`scripts/e2e-governance-smoke.sh`](../../../scripts/e2e-governance-smoke.sh)（仅权限） | 1. 新建 `scripts/check-release.sh`（`0755`，Bash 3.2，`shellcheck -S warning` 零告警，`EXIT`/`INT`/`TERM` `trap` 清理临时脚手架目录与 stray 未跟踪 `Cargo.lock`），实现下表 **6 项发布检查**；<br>2. 更新 `scripts/local-ci.sh`：在 `job_embedded` 中增加 GNU `size` 检测以消除 macOS BSD `size -t` 报错；在 `job_lint` 的 `shellcheck` 清单加入 `scripts/check-release.sh`（第 9 个脚本）；新增 opt-in `--job release` 阶段，保持 `--job all` 与 7 个 CI 阶段 1:1 对应；<br>3. 执行 `chmod 755 scripts/reproducible-build.sh scripts/e2e-governance-smoke.sh`（当前分别为 `0600` 与 `0711`） | 6 项检查全部真实执行、fail-closed；不修改 CI 默认 7 阶段语义；不污染根或子工作区 `Cargo.lock` |
| **35B2** | [`.github/workflows/ci.yml`](../../../.github/workflows/ci.yml)、[`.github/workflows/e2e-cron.yml`](../../../.github/workflows/e2e-cron.yml)、[`crates/forma-platform/Cargo.toml`](../../../crates/forma-platform/Cargo.toml) | 1. `.github/workflows/ci.yml`：JS 语法检查同时覆盖 `packages/forma-ts/src/*.js` 与 `*.mjs`（当前仅检查 `*.js`，漏掉 `index.mjs`）；`embedded-bare-metal` 的 `size -t` 增加 GNU `size` 保护；<br>2. `.github/workflows/e2e-cron.yml`：将 `dtolnay/rust-toolchain@master` 固定为 `dtolnay/rust-toolchain@1.99`，构建改用 `--profile release-small` 且产物路径对齐为 `target/wasm32-unknown-unknown/release-small/forma_shell_web_demo.wasm`；<br>3. `crates/forma-platform/Cargo.toml`：将第 7 行中文 `description` 替换为精炼英文 `crates.io` 描述，与其他 10 个核心 crate 保持风格一致 | 最小原子改动；`actionlint .github/workflows/*.yml` 零告警；不改动 `ci.yml` 其他门禁语义或触发条件 |
| **35B3** | [`docs/research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md`](../../research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md)（仅 §15）、[`CHANGELOG.md`](../../../CHANGELOG.md)（仅 Wave 34）、[Wave 34 计划](2026-12-30-wave-34-local-ci-actionlint-and-ohos-hardening.md)（仅 `gates-linux` 行）、[`README.md`](../../../README.md) | 1. 修正三处文档中 `gates-linux` 的歧义表述（将 `gpu/workbench/hmi-twin/inspect --features linux-wayland` 拆清为 `forma-render --features gpu` 与 `forma-workbench` / `forma-hmi-twin` / `forma-inspect` `--features linux-wayland`）；<br>2. 在 `README.md` 的 Wayland 与 Android 平台成熟度条目补加 `(carried from Wave 33 / §14)`，并在 Quickstart 增加 `bash scripts/check-release.sh` 用法 | 仅修正事实表述与延续注记，不改动审计历史数值，零个人绝对路径 |
| **35B4** | `docs/acceptance/RELEASE-READINESS-V0.1.md`（新建） | 新建诚实的 `v0.1.0` 开源治理与 11 核心 crate `crates.io` 发布就绪清单：<br>1. 逐项映射 `SPEC-V3-05 AC1–AC9`（实测数据已由 Wave 35C 回填）；<br>2. 明确声明 **not 8/8 GA; `pending-physical-board / pending-commercial-agc`**；<br>3. 说明非核心 crate（`forma-uniffi`、`forma-ohos-napi`、`forma-render-embedded`、`forma-syntax`）维持 `publish = false` 的架构与工具链理由；<br>4. 附精确的人工维护者发布 Runbook：L0→L4 拓扑 `cargo publish` 顺序与等待策略，以及符合 [`.github/workflows/branch-flow.yml`](../../../.github/workflows/branch-flow.yml) 的 `feature -> dev -> main` PR 流程与 `git tag v0.1.0` 步骤 | 不修改现有 `RELEASE-SIGN-OFF.md`；不执行任何发布或标签命令；零个人绝对路径与破损链接 |

> **共享禁区**：`35B1–35B4` 均不得修改 `AGENTS.md`、根 `Cargo.toml`/`Cargo.lock`、`apps/forma-inspect/Cargo.toml`、`apps/forma-hmi-twin/Cargo.toml`、`bindings/forma-ohos-napi/Cargo.toml`、`docs/acceptance/RELEASE-SIGN-OFF.md` 及 [`tests/parity/tests/v1_contract_freeze.rs`](../../../tests/parity/tests/v1_contract_freeze.rs)。

### `scripts/check-release.sh` 六项必过检查（`35B1`）

| # | 检查项 | 关键命令与通过判据 |
| :---: | --- | --- |
| 1 | **OSS Governance & Agent Discovery** | 校验 [`LICENSE-MIT`](../../../LICENSE-MIT)、[`LICENSE-APACHE`](../../../LICENSE-APACHE)、[`CONTRIBUTING.md`](../../../CONTRIBUTING.md)、[`SECURITY.md`](../../../SECURITY.md)、[`llms.txt`](../../../llms.txt)、[`docs/acceptance/BENCHMARK-VS-PLAYWRIGHT-ELECTRON.md`](../../acceptance/BENCHMARK-VS-PLAYWRIGHT-ELECTRON.md) 存在且非空；[`.well-known/skills/index.json`](../../../.well-known/skills/index.json) 合法 JSON 且每个引用路径真实存在；[`.github/actions/forma-test/action.yml`](../../../.github/actions/forma-test/action.yml) 合法 YAML；`AGENTS.md <= 3000` 字符；`forma-kernel` LOC `<= 15000` |
| 2 | **Dependency License & Isolation Audit** | `cargo metadata --format-version 1 --locked`：0 个缺失 `license` 字段的依赖；SPDX `OR` 解析后 0 个仅 copyleft（copyleft-only）crate（如 `self_cell` 的 `Apache-2.0 OR GPL-2.0-only` 按 `Apache-2.0` 判定通过）；根 `Cargo.lock` 中 `uniffi == 0` |
| 3 | **Topological `crates.io` Tarball Packaging** | 按 L0→L4 拓扑顺序对 11 个核心 crate 执行 `cargo package --offline --no-verify --allow-dirty`（`forma-kernel` → `forma-layout`、`forma-text`、`forma-render` → `forma-design` → `forma-runtime`、`forma-platform`、`forma-rust-dsl`、`forma-runtime-ts` → `forma-ax`、`forma-cli`），打印每个 `.crate` 精确字节数且均 `< 10 MiB`（`10,485,760 B`）；另执行完整编译校验的 `cargo package --offline --allow-dirty -p forma-kernel` |
| 4 | **Flagship Release Budget & HIL** | `cargo build --offline --locked --release --manifest-path apps/forma-inspect/Cargo.toml` 经 strip 后 `< 8 MiB`（`8,388,608 B`，参照 [`apps/forma-inspect/Cargo.toml`](../../../apps/forma-inspect/Cargo.toml)）；执行 `python3 -m unittest discover -s apps/forma-hmi-twin/hil -v`（覆盖 [`test_hmi_twin.py`](../../../apps/forma-hmi-twin/hil/test_hmi_twin.py)） |
| 5 | **DX CLI User-Journey Smoke** | 依次验证 `forma test --matrix-dlp`、`forma arch-lint`、`forma codegen-ir --check`，并在 `mktemp -d` 临时目录内执行 `forma new` + `forma add`（由 `EXIT`/`INT`/`TERM` `trap` 清理） |
| 6 | **`v1.0` Contract Freeze** | 定位并运行 `v1_contract_freeze` 测试目标（[`tests/parity/tests/v1_contract_freeze.rs`](../../../tests/parity/tests/v1_contract_freeze.rs)），确认全部契约断言通过 |

> 注：[`BENCHMARK-VS-PLAYWRIGHT-ELECTRON.md`](../../acceptance/BENCHMARK-VS-PLAYWRIGHT-ELECTRON.md) 实际位于 `docs/acceptance/` 而非仓库根目录，`scripts/check-release.sh` 须使用该真实路径。

---

## Wave 35C：集成、复审、双站验证、文档对账与收口门禁

1. **集成与提交**：合入 `35B1–35B4`，核验零文件冲突、零残留临时 `Cargo.lock`、零个人绝对路径、`actionlint`/`shellcheck` 干净及权限定位准确后统一提交。
2. **独立只读代码复审**：审查脚本可移植性（Bash 3.2 / trap 清理 / SPDX `OR` 判定）、CI 工作流、`forma-platform` 元数据及 Wave 34/35 文档一致性，修复所有 Critical / Important 问题直至 **`APPROVE`**。
3. **Station 1 — 全量 `bash scripts/check-release.sh`**：验证全部 6 项发布检查通过，记录 11 个 `.crate` 精确字节数、`forma-kernel` 完整打包校验、`forma-inspect` strip 后字节数、HIL 单测、`forma new/add` 冒烟与 `v1_contract_freeze` 结果。
4. **Station 2 — 全量 7 阶段 `bash scripts/local-ci.sh`**：不传任何 `--skip-*`，验证 0 警告、0 macOS BSD `size -t` 错误及 `trap` 清理后零残留临时 `Cargo.lock`。
5. **文档对账**：回填 [`RELEASE-READINESS-V0.1.md`](../../acceptance/RELEASE-READINESS-V0.1.md)（已用 `df80111` 实测证据替换全部占位槽位）、[审计报告](../../research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md) **§16**、[`README.md`](../../../README.md)、[`CHANGELOG.md`](../../../CHANGELOG.md) 并关闭本 Wave 35 计划。
6. **最终独立验收复审 + Final Post-Docs Gate 与全仓卫生校验**：确认代码、脚本、实测证据与文档表述一致；复跑文档后门禁与卫生审计（`AGENTS.md <= 3000`、`forma-kernel <= 15000`、`Cargo.lock` `uniffi == 0`、零个人绝对路径、零残留临时 `Cargo.lock`、工作区干净）。
7. **发布就绪执行摘要**：输出诚实分级结论（`not 8/8 GA; pending-physical-board / pending-commercial-agc`）以及供人工维护者逐条执行的 `cargo publish` / `feature -> dev -> main` PR / `git tag v0.1.0` 命令。

---

## 重规划触发条件（Re-plan Triggers）

遇到以下任一情况时停止硬推，记录实证并触发局部重规划：

1. `cargo package --offline --allow-dirty -p forma-kernel` 无法独立编译打包通过。
2. `cargo metadata --format-version 1 --locked` 发现任何仅 copyleft（copyleft-only）或缺失 `license` 字段的依赖。
3. `apps/forma-inspect` strip 后 release 二进制 `>= 8 MiB`（`8,388,608 B`）或任一 `.crate` 压缩包 `>= 10 MiB`（`10,485,760 B`）。
4. `apps/forma-hmi-twin/hil/test_hmi_twin.py` 或 `v1_contract_freeze` 测试失败。
5. `bash scripts/local-ci.sh` 连续失败 2 次。
6. 检出任何残留临时 `Cargo.lock`、个人绝对路径或凭据泄露。

---

## 执行结果与提交记录（Wave 35C @ `df80111`）

### 提交序列

- `d46038d` — `docs(wave35a): plan wave 35 release readiness, packaging verification, and v0.1.0 sign-off`
- `5b7bcda` — `feat(wave35b): add check-release gate, align workflows/metadata, and draft v0.1.0 release runbook`
- `2738de2` — `fix(wave35b): fail closed on grep errors and enforce offline cargo metadata`（独立复审 **`APPROVE`**，`0 Critical / 0 Important`）
- `df80111` — `fix(wave35c): package workspace crates cleanly via cargo package`（`--exclude-lockfile`，`+2/-1`）
- 文档对账提交：`docs(wave35c): finalize v0.1.0 release readiness sign-off and audit §16`（同步更新 [`RELEASE-READINESS-V0.1.md`](../../acceptance/RELEASE-READINESS-V0.1.md)、[审计报告 §16](../../research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md)、[`README.md`](../../../README.md)、[`CHANGELOG.md`](../../../CHANGELOG.md) 与本计划）

### Station 1：`bash scripts/check-release.sh`（`df80111`，exit `0`，`43s`，`6/6` 通过）

- **1/6 Governance & Discovery**：PASS — `8` 文件、`11` skills（路径均存在）、`action.yml` YAML 合法（`name=forma-test`）、`AGENTS.md=2,841/3,000` 字符、`forma-kernel=8,457/15,000` LOC。
- **2/6 Dependency License & Isolation**：PASS — 审计 `284` 包（`missing=0`, `rejected=0`, `uniffi=0`, `mpl=0`, `dual_notes=1`: `self_cell 1.3.0: Apache-2.0 OR GPL-2.0-only`），根 `Cargo.lock uniffi=0`。
- **3/6 Topological `crates.io` Packaging（`--exclude-lockfile`）**：PASS — `11` 核心 crate 总计 **`3,180,511 B`**（均 `< 10,485,760 B`）；`cargo package --offline --allow-dirty -p forma-kernel` 独立编译校验 PASS（`22` files, `77.4 KiB` compressed, `0.22s`）。
- **4/6 Flagship Budget & HIL**：PASS — `apps/forma-inspect`（`strip = "symbols"`）`pre_strip_bytes=3,447,968`、`stripped=3,448,000`（`+32 B` macOS `strip` Mach-O padding/re-sign，`< 8,388,608`，`0` 编译警告，`31.64s`）；HIL `Ran 5 tests in 3.227s — OK (skipped=1)`（`4 passed`, `1` honest skip `pending-native-build`）。
- **5/6 DX CLI Smoke**：PASS — `forma test --matrix-dlp`（`84 runs across 7 DLPs, 0 violations`）、`forma arch-lint`（`clean (11 crates checked, 0 violations)`）、`forma codegen-ir --check` OK、`forma new release-smoke` + `forma add settings-shell --no-verify`（`5 files`，trap 已清理）。
- **6/6 `v1.0` Contract Freeze**：PASS — `forma-parity::v1_contract_freeze`：`8 passed; 0 failed; 0 ignored`（`0.46s`）。
- **卫生**：干净 `git status -sb`，精确 `4` 个受跟踪 `Cargo.lock`，`0` 个残留临时目录。

### Station 2：全量 `bash scripts/local-ci.sh`（未传 `--skip-*`，`df80111`，exit `0`，`186s` / `3m6s`，`7/7` 通过）

- `lint`（`1s`）：PASS — `actionlint` OK、`shellcheck -S warning` `9` 脚本 OK、`AGENTS.md 2,841/3,000`、`forma-kernel 8,457/15,000`、`uniffi 0`。
- `gates-macos`（`93s`）：PASS — `gate.sh` PASS（workspace `57` suites `1,473/0`、`forma-render --features gpu` `49/0`、`g2` 可复现构建 PASS、治理审计冒烟 `records=1, segments=1, chain=valid`）；`forma-platform` lib `181/0`、`backdrop 2/0`、`macos_ime 3/0`；`forma-design 107/0`；`forma-text 33/0`；`check-ios-sim` default（`swift test 8/0`、Swift 6 typecheck、`aarch64-apple-ios-sim` check）；`forma-ts 6/0`。
- `gates-linux`（`57s`）：PASS — `SUMMARY: rc1=0 rc2=0 rc3=0 rc4=0 rc5=0 rc6=0 rc7=0 rc8=0`；`61` suites `1,715/0`（workspace `1,429/0`、`forma-platform linux-wayland,fbdev` `146/0`、`forma-render --features gpu` OK [`rc3`]、`workbench`/`hmi-twin`/`inspect` `--features linux-wayland` OK [`rc4`–`rc6`]、`design 107/0`、`text 33/0`）。
- `android-ndk`（`8s`）：PASS — `NDK=27.2.12479018 API=24`, `check-android: OK`。
- `cross-check`（`20s`）：PASS — `23 crate-slots × 5` 平台检查线（含 `linux-gnu gtk-ffi (podman)`）。
- `standalone`（`7s`）：PASS — `22` suites `132/0`（`inspect 44`、`hmi-twin console 17 / device 15`、`ohos-napi 9`、`uniffi 29`、`mcu 9`、`rpi 9`）。
- `embedded`（`0s`）：PASS — `3` 个目标（`thumbv8m.main-none-eabihf`、`thumbv7em-none-eabihf`、`riscv32imac-unknown-none-elf`），每目标 `4` 个 `.rlib`；`[embedded] non-GNU size detected; reporting artifact byte lengths`（**`0` 个 BSD `size -t` 报错**）。
- **告警与卫生**：**`0` Rust/clippy warnings**、**`0` Rust errors**、**`0` actionlint/shellcheck warnings**（仅 `1` 条非 Rust `npm warn Unknown env config "disturl"`）；干净 `git status -sb`，精确 `4` 个受跟踪 `Cargo.lock`，`0` 个本轮残留临时目录。

### 镜像经验与诚实边界

- **Test B1 经验**：`--exclude-lockfile` 仅用于未发布兄弟 crate 的离线预发布打包校验，真实执行 `cargo publish` 切勿携带；若本机 Cargo 配置将 `crates-io` 替换为镜像（如 `ustc`），发布时须传 `--registry crates-io`。
- **诚实边界**：维持 **not 8/8 GA; `pending-physical-board / pending-commercial-agc`**；未执行 `git push`、PR、`git tag` 或真实 `cargo publish`。活体平台 E2E 结果沿用 Wave 32–34（审计报告 §13–§15）。
