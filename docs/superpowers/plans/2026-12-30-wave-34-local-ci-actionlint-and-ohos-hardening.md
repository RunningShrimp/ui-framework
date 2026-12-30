# Wave 34 实施计划：本地 CI 复现脚本、`actionlint` 清理与 HarmonyOS 加固

> **基线**: `dcae40f`（自 `feat/wave33-ohos-focused-ime-wayland-key-repeat-android-ime-macos-gpu-skip` 切出分支 `feat/wave34-local-ci-actionlint-and-ohos-hardening`）
> **状态**: `Wave 34A–34C 代码、复审与双站 Live 验证完成（基线提交 5a754cc）；文档对账完成，Final Post-Docs Gate: pending`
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

---

## Wave 34C 收口摘要（`9fb3482` / `f4ba3f8` / `5a754cc`）

> **门禁与诚实边界**：**`Final Post-Docs Gate: pending`**（于本 docs 提交时）。本地 CI、容器、模拟器、仿真器与转译层结果不替代物理真机硅片或商业 AGC 签收（维持 **not 8/8 GA; `pending-physical-board / pending-commercial-agc`**）。

### 提交与独立复审（`dcae40f..5a754cc`）

- `9fb3482`：`docs(wave34a): plan wave 34 local-ci runner, actionlint cleanup, and ohos hardening`（`1 file, +90`）。
- `f4ba3f8`：`feat(wave34b): add local-ci runner, fix actionlint warnings, and harden ohos demo/cross-check`（`8 files, +693/-18`；集成 `11/11` + bonus `clippy` PASS；独立复审 `6949e7fa` **`APPROVE`**，`0 Critical / 0 Important / 5 Minor`）。
- `5a754cc`：`fix(wave34b): fail-close tab release probe and preserve cross-check/rustflags defaults`（`3 files, +28/-15`：Tab 释放 fail-closed `-102`、保留 `CROSS_CHECK_JOBS` 未设置默认行为、保留 Podman `RUSTFLAGS`、数值化 NDK 目录排序）。

### Station 1：全量 `bash scripts/local-ci.sh`（`5a754cc`，exit `0`，`4m7s` / `247s`，零警告，无 `--skip-*`）

| 阶段 | 结果 | 耗时 | 摘要 |
| --- | :---: | :---: | --- |
| `lint` | `PASS` | `1s` | `actionlint .github/workflows/*.yml` OK（`0` diagnostics）；`shellcheck -S warning`（8 个脚本）OK；`AGENTS.md` `2,841 / 3,000` 字符；`forma-kernel` `8,457 / 15,000` LOC；根 `Cargo.lock` `uniffi == 0` |
| `gates-macos` | `PASS` | `119s` | `gate.sh` `12/12`（`1,473 passed / 0 failed` + `backdrop` `2 passed / 0 failed` + `macos_ime` `3 passed / 0 failed`，`gpu` `49 passed / 0 failed`，`arch-lint` `11 crates / 0 violations`，`codegen-ir --check` OK，`reproducible-build` OK，`governance smoke` OK）；`forma-platform --features gpu` `181 passed / 0 failed`；`forma-design --no-default-features --lib` `107 passed / 0 failed`；`forma-text --no-default-features --lib` `33 passed / 0 failed`；`check-ios-sim.sh` 默认 PASS（`swift test` `8 passed / 0 failed`）；`wasm32-unknown-unknown` 构建 OK；`node --check`（`e2e.mjs` + 4 个 `packages/forma-ts/src/` 文件）；`forma-ts` `6 passed / 0 failed` |
| `gates-linux` | `PASS` | `58s` | Podman `rust:1.99-trixie`（`SUMMARY: rc1=0 rc2=0 rc3=0 rc4=0 rc5=0 rc6=0 rc7=0 rc8=0`）：workspace `1,429 passed / 0 failed`；`linux-wayland,fbdev` `146 passed / 0 failed`；`forma-render --features gpu` OK（`rc3`）；`forma-workbench`/`forma-hmi-twin`/`forma-inspect` `--features linux-wayland` OK（`rc4`–`rc6`）；`forma-design --no-default-features --lib` `107 passed / 0 failed`；`forma-text --no-default-features --lib` `33 passed / 0 failed` |
| `android-ndk` | `PASS` | `9s` | NDK `27.2.12479018`（`API=24`），`check-android: OK(runtime-ts 在 aarch64-linux-android 上通过 C 工具链与 bindgen 检查)` |
| `cross-check` | `PASS` | `41s` | `cross-check: OK (23 crate-slots × 5 平台检查线)`（`x86_64-pc-windows-gnu`、`aarch64-linux-android`、`aarch64-apple-ios`、`aarch64-unknown-linux-ohos`、Podman `linux-gnu gtk-ffi`） |
| `standalone` | `PASS` | `10s` | `132 passed / 0 failed`（6 manifests / 7 commands）：`forma-inspect` `44 passed / 0 failed`、`forma-hmi-twin` `console` `17 passed / 0 failed` / `device` `15 passed / 0 failed`、`forma-ohos-napi` `9 passed / 0 failed`、`forma-uniffi` `29 passed / 0 failed`、`forma-embedded-mcu` `9 passed / 0 failed`、`forma-embedded-rpi` `9 passed / 0 failed` |
| `embedded` | `PASS` | `9s` | `thumbv8m.main-none-eabihf`（`design=2,333,022 B`, `kernel=1,745,316 B`, `layout=2,584,260 B`, `render_embedded=212,572 B`）、`thumbv7em-none-eabihf`（`design=2,332,782 B`, `kernel=1,745,180 B`, `layout=2,584,076 B`, `render_embedded=212,448 B`）、`riscv32imac-unknown-none-elf`（`design=2,332,734 B`, `kernel=1,746,308 B`, `layout=2,581,404 B`, `render_embedded=215,412 B`）；注：macOS BSD `size` 不支持 `-t`（已由 `\|\| true` 抑制，`.rlib` `wc -c` 统计正常） |

### Station 2：HarmonyOS NEXT 8-Marker 交互式 E2E（`5a754cc`，单次调用）

- `Mate 90 Pro`（`71.760s`，exit `0`）：冷启动期 `hdc probe` 在 attempts `1–6` 重试（超时 + `E001005`）并于 **attempt 7 成功**（验证 Wave 32 15 次退避重试循环）。
- `MateBook Pro`（`48.090s`，exit `0`）：零重试。
- `OHOS_SLIM_SIZE so_bytes=2857616 host_so_bytes=24480 hap_bytes=2898519 hap_headroom_3mib=247209`：`libforma_ohos_napi.so` `2,857,616 B` / `2.73 MiB`；`libforma_ohos_host.so` `24,480 B` / `23.91 KiB`（零 `libc++_shared.so`/`libstdc++`，`DT_NEEDED`: `[libace_ndk.z.so, libace_napi.z.so, libnative_window.so, libhilog_ndk.z.so, libc.so]`）；`entry-unsigned.hap` `2,898,519 B` / `2.76 MiB`（`-101,481 B` under `3.00 MB` & `-247,209 B` under `3 MiB`）；`entry-signed.hap`: `Mate 90 Pro` `2,967,536 B`（`-32,464 B` under `3.00 MB`）、`MateBook Pro` `2,967,523 B`（`-32,477 B` under `3.00 MB`）。
- 全部 8 项 Hilog 标记 + `E2E_STATS` 双端逐字通过（`ax=4`、`IME_COMPOSITION began=1 updated=1 ended=1 cancelled=1 ok=true`、`TEXT_INPUT rc=1 ok=true`、`FHMC_ROUNDTRIP bytes=23 ok=true`）；全部 5 台模拟器已停止。

### 沿用基线与后续动作

- Win11 Prism 与 iOS Simulator 活体站沿用 [审计报告 §13](../../research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md)；Ubuntu Wayland 与 Android 15 AVD 活体站沿用 [审计报告 §14](../../research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md)。
- 详细对账见 [审计报告 §15](../../research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md)、[`README.md`](../../../README.md) 与 [`CHANGELOG.md`](../../../CHANGELOG.md)。
- **`Final Post-Docs Gate: pending`**（待本 docs 提交后执行 `bash scripts/local-ci.sh --job lint,gates-macos,standalone` 及全仓卫生审计）。
