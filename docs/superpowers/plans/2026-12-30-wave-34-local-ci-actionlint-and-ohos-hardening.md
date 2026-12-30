# Wave 34 实施计划：本地 CI 复现脚本、`actionlint` 清理与 HarmonyOS 加固

> **基线**: `dcae40f`（自 `feat/wave33-ohos-focused-ime-wayland-key-repeat-android-ime-macos-gpu-skip` 切出分支 `feat/wave34-local-ci-actionlint-and-ohos-hardening`）
> **状态**: `Wave 34A 进行中`
> **前置波次**: [Wave 33 计划](2026-12-30-wave-33-ohos-focused-ime-wayland-key-repeat-android-ime-macos-gpu-skip.md) · [Wave 32 计划](2026-12-30-wave-32-win32-3os-parity-ohos-ime-hotboot-ios-uikit-sim.md)
> **关联规范**: [SPEC-V3-03](../../sdd/v3/SPEC-V3-03-HARMONYOS-NEXT-NATIVE-AND-MULTILANG-API.md) · [SPEC-V3-05](../../sdd/v3/SPEC-V3-05-FLAGSHIP-APPS-OSS-RELEASE-AND-V1-FREEZE.md) · [ADR-008](../../adr/ADR-008-native-window-backend-and-unsafe-boundary.md) · [ADR-011](../../adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md)

---

## 背景与工具现状

- 宿主环境未安装独立的 `local-ci` CLI 二进制；但已可用 `actionlint` 与 `shellcheck`。
- 因此 Wave 34 引入仓库自持、可复用的 `scripts/local-ci.sh`（新建，`0755`），完整镜像 [`.github/workflows/ci.yml`](../../../.github/workflows/ci.yml) 的全部 `5` 个 job（`gates`、`android-ndk-smoke`、`portable-cross-check`、`standalone-workspaces`、`embedded-bare-metal`）并前置 `actionlint`/`shellcheck` 静态检查，避免在缺少远端 runner 时依赖手工拼接命令。
- 预检基线已确认 [`.github/workflows/ci.yml`](../../../.github/workflows/ci.yml) 存在 `2` 条 `actionlint`/`shellcheck` 警告：第 `70` 行 `SC2046`（未引用 `$(wc -m < AGENTS.md)`）与第 `75–76` 行 `SC2038`（`find ... | xargs wc -l`）。

---

## 硬约束（Hard Invariants）

- **零新增外部依赖**：严禁新增外部 crate，严禁修改根 `Cargo.toml` / `Cargo.lock`；`git diff dcae40f -- Cargo.lock` 必须为空；根 `Cargo.lock` 中 `uniffi == 0`。
- **架构与契约冻结**：严格遵守 `ADR-018`（L0–L4 DAG，11 个核心 crate，零跨层违例）与 `ADR-025`（`tests/parity/tests/v1_contract_freeze.rs` `8/8`）。
- **内存与 Panic 安全**：全仓 `unsafe_code = deny`（仅 `ADR-008`/`011`/`018` 受控 FFI 单点破例）；库与生产代码零 `unwrap`/`expect`；错误统一 `forma_kernel::FormaError`；`bindings/forma-ohos-napi/Cargo.toml` 保持默认 `panic = "unwind"` 以维持 `capi.rs` 的 `catch_unwind` ABI 边界防护。
- **扁平公共 API**：严禁非 `unsafe` 的 `pub fn` 裸指针参数或返回（`*const`/`*mut`）；公共 API 零借用生命周期返回（`<'a>`）。
- **HarmonyOS 零 C++ 运行时与包体红线**：`libforma_ohos_host.so` 维持 `-fno-exceptions -fno-rtti` 且零 `libc++_shared.so`/`libstdc++`；签名后 `.hap` 必须 `< 3,000,000 B`（`< 3.00 MB` & `< 3 MiB`）。
- **默认 CI 行为不变**：`scripts/cross-check.sh` 新增环境变量开关必须为 opt-in，默认参数与 GitHub Actions `portable-cross-check` 行为完全一致。
- **仓库卫生**：`AGENTS.md <= 3000` 字符（当前 `2841`）；受跟踪文件严禁写入个人宿主绝对路径或本地 `file://` URI；独立子工作区（`bindings/forma-ohos-napi`、`examples/forma-embedded-mcu`、`examples/forma-embedded-rpi` 等）及 `scripts/local-ci.sh` 运行后禁止残留临时 `Cargo.lock`。
- **诚实证据口径**：本地脚本、模拟器、仿真器、虚拟机与转译层结果不替代物理真机硅片或商业 AGC 签收（维持 **not 8/8 GA; `pending-physical-board / pending-commercial-agc`**）。

---

## 阶段结构

```mermaid
flowchart LR
    W34A["34A: 分支与 Wave 34 计划文档"]
    W34B1["34B1: scripts/local-ci.sh + ci.yml actionlint 修复"]
    W34B2["34B2: OHOS 容量/小视口缩放 + modifiers 钳制 + Tab 配对"]
    W34B3["34B3: scripts/cross-check.sh opt-in 环境变量"]
    W34B4["34B4: README 延续注记/Quickstart + Wave 33 SHA-256 内联"]
    W34C["34C: 集成 + 复审 + Station 1 local-ci + Station 2 OHOS + §15 对账 + 验收复审 + 门禁"]

    W34A --> W34B1 & W34B2 & W34B3 & W34B4
    W34B1 & W34B2 & W34B3 & W34B4 --> W34C
```

---

## Wave 34A：分支切出与计划文档

1. **分支切出**：确认工作区干净且 `HEAD == dcae40f`，切出分支 `feat/wave34-local-ci-actionlint-and-ohos-hardening`。
2. **本计划文档**：新增 `docs/superpowers/plans/2026-12-30-wave-34-local-ci-actionlint-and-ohos-hardening.md`，核验全部相对链接有效且零个人宿主绝对路径或本地 `file://` URI。
3. **提交**：仅暂存本计划文档并提交 `docs(wave34a): plan wave 34 local-ci runner, actionlint cleanup, and ohos hardening`。

---

## Wave 34B：严格互斥并行矩阵（`34B1–34B4`，零文件重叠，子任务内不提交）

| Worker | 独占文件所有权（严禁跨界） | 核心交付范围 | 关键约束与验收 |
| --- | --- | --- | --- |
| **34B1** | `scripts/local-ci.sh`（新建 `0755`）、`.github/workflows/ci.yml` | 1. 新建仓库自持 `scripts/local-ci.sh`（`set -euo pipefail`，权限 `0755`），支持 `--job`、`--skip-podman`、`--skip-android`，覆盖 `7` 个阶段：`lint`（`actionlint`/`shellcheck`）、`gates-macos`、`gates-linux`、`android-ndk`（调用 [scripts/check-android.sh](../../../scripts/check-android.sh)）、`cross-check`（调用 [scripts/cross-check.sh](../../../scripts/cross-check.sh)）、`standalone`、`embedded`；镜像 `.github/workflows/ci.yml` 全部 `5` 个 job；退出时通过 `trap` 清理临时生成的 `Cargo.lock`；<br>2. 修复 [`.github/workflows/ci.yml`](../../../.github/workflows/ci.yml) 中 `actionlint`/`shellcheck` 告警：第 `70` 行 `SC2046`（引用 `$(wc -m < AGENTS.md)`）与第 `75–76` 行 `SC2038`（`find crates/forma-kernel -name '*.rs' -print0 \| xargs -0 wc -l` 或 `-exec wc -l {} +`） | 仅做最小原子修复，不改动 CI 门禁语义；`actionlint .github/workflows/ci.yml` 与 `shellcheck scripts/local-ci.sh` 零告警；`scripts/local-ci.sh` 不得污染根或子工作区 `Cargo.lock` |
| **34B2** | `bindings/forma-ohos-napi/src/lib.rs`、`examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp`、`scripts/build-ohos-host.sh` | 1. 在 `bindings/forma-ohos-napi/src/lib.rs` 将演示命令预分配容量由 `with_capacity(46)` 调整为 `with_capacity(48)`，补齐小视口等比缩放（tiny-viewport proportional scaling），并新增覆盖 `120×80`、`240×120`、`1280×2598`、`2090×1324` 四组尺寸的单元测试；<br>2. 在 `examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp` 将 `mod_raw > 255.0` 判为非法参数并返回 `kErrJsInvalidArg`（`-101`）；<br>3. 在 [scripts/build-ohos-host.sh](../../../scripts/build-ohos-host.sh) 将 `KEYCODE_TAB`（`2049`）注入改为成对的按下 + 抬起（paired Tab press+release） | 生产代码零 `unwrap`/`expect`；保持零 `libc++_shared.so`/`libstdc++`、`-fno-exceptions -fno-rtti`、`panic = "unwind"` 与签名 `.hap < 3,000,000 B`；供 `34C` Station 2 双端实跑 |
| **34B3** | `scripts/cross-check.sh` | 在 [scripts/cross-check.sh](../../../scripts/cross-check.sh) 增加 opt-in 环境变量：`CROSS_CHECK_OFFLINE=1`（离线透传 `--offline`）、`CROSS_CHECK_JOBS`（控制并行度/透传 `-j`）与 `CROSS_CHECK_SKIP_PODMAN=1`（显式跳过容器 `linux-gnu gtk-ffi` 检查并告警） | 未设置上述变量时必须与默认 GitHub Actions `portable-cross-check` 行为零差异；`shellcheck scripts/cross-check.sh` 零告警 |
| **34B4** | `README.md`、`docs/superpowers/plans/2026-12-30-wave-33-ohos-focused-ime-wayland-key-repeat-android-ime-macos-gpu-skip.md` | 1. 在 [`README.md`](../../../README.md) 的 Win32 与 iOS 成熟度条目补充 `(carried from Wave 32 / §13)`，并在 Quickstart 增加 `bash scripts/local-ci.sh` 用法；<br>2. 在 [Wave 33 计划](2026-12-30-wave-33-ohos-focused-ime-wayland-key-repeat-android-ime-macos-gpu-skip.md) 第 `97` 行内联 `forma-inspect` 3-OS SHA-256（`2bd4b1d4022ff0349d9697649f0e5267963673ed2e829ba2268bcf2f494fc377`） | 仅文档最小改动，不修改任何代码或审计历史数字；核验相对链接有效且零个人宿主绝对路径 |

> **共享禁区**：`34B1–34B4` 均不得修改 `AGENTS.md`、根 `Cargo.toml`/`Cargo.lock`、`bindings/forma-ohos-napi/Cargo.toml`、`crates/forma-platform/Cargo.toml`、`examples/android-e2e/Cargo.toml`、`apps/forma-hmi-twin/Cargo.toml`、`apps/forma-inspect/Cargo.toml` 及 `tests/parity/tests/v1_contract_freeze.rs`；且 `34B1–34B4` 执行期间**严禁**执行 `git commit`。

---

## Wave 34C：集成、复审、双站 Live 验证、文档对账、验收复审与收口门禁

1. **集成与提交**：合入 `34B1–34B4` 改动，核验零文件冲突、零残留临时 `Cargo.lock`、零个人宿主绝对路径、`git diff dcae40f -- Cargo.lock` 为空、`actionlint` / `shellcheck` 干净以及静态检查通过后统一提交。
2. **独立只读代码复审**：审查全部脚本、Rust/C++ 改动、单元测试覆盖与文档一致性，修复所有 Critical / Important 问题直至 **`APPROVE`**（`0 Critical / 0 Important`）。
3. **2 个顺序 Live 验证站（避免争用宿主机/容器/模拟器资源）**：
   - **Station 1 — 全量本地 CI**：执行 `bash scripts/local-ci.sh`，顺序跑通全部 **`7` 个阶段**（`lint`、`gates-macos`、`gates-linux`、`android-ndk`、`cross-check`、`standalone`、`embedded`），确认 `trap` 清理后零残留临时 `Cargo.lock`。
   - **Station 2 — HarmonyOS NEXT 双端**：依次在 `Mate 90 Pro` -> `MateBook Pro` 执行 `bash scripts/build-ohos-host.sh --sign-and-test`，验证 `with_capacity(48)`、小视口缩放、`mod_raw > 255.0 -> -101`、成对 Tab 按下/抬起、`8` 项 Hilog 断言、零 `libc++_shared.so`/`libstdc++` 及签名后 `.hap < 3,000,000 B`。
4. **文档对账**：更新 [审计报告](../../research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md) **§15**、[`README.md`](../../../README.md)、[`CHANGELOG.md`](../../../CHANGELOG.md) 与本 Wave 34 计划，回填 `local-ci.sh` `7` 阶段结果、`actionlint`/`shellcheck` 清理、OHOS 双端实测字节数/断言与诚实边界（维持 **not 8/8 GA; `pending-physical-board / pending-commercial-agc`**）。
5. **最终验收复审**：独立复审确认代码、脚本、测试、双站 Live 证据与文档表述严格一致。
6. **文档后回归门禁与全仓卫生审计**：
   - 执行 `bash scripts/local-ci.sh --job lint,gates-macos,standalone` 确认文档对账后脚本/lint/核心门禁/独立工作区全绿。
   - 全仓卫生审计：`AGENTS.md <= 3000` 字符、零个人宿主绝对路径或本地 `file://` URI、`git diff dcae40f -- Cargo.lock` 为空、根 `Cargo.lock` 中 `uniffi == 0`、零残留临时 `Cargo.lock`、清洁 `git status -sb`。

---

## 重规划触发条件（Re-plan Triggers）

遇到以下任一情况时停止硬推，记录实证并触发局部重规划：

1. **裸金属 MCU / `cross-check.sh` / `check-android.sh` 失败**：`embedded`（`thumbv8m.main` / `thumbv7em` / `riscv32imac`）、`scripts/cross-check.sh` 或 `scripts/check-android.sh` 在 `scripts/local-ci.sh` 中失败（需区分宿主工具链缺失与真实代码回归后再决定修法或局部重规划）。
2. **HarmonyOS 签名 `.hap > 3,000,000 B`**：`34B2` 改动导致 `Mate 90 Pro` 或 `MateBook Pro` 签名 `.hap` 超过 `3,000,000 B`（需先回收体积余量再合入）。
3. **Podman VM ENOSPC**：`gates-linux` 或 `cross-check` 容器卷/镜像空间不足触发 `ENOSPC`（需清理无用构建缓存/评估存储配额，避免盲目重试）。
