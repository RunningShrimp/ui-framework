# Wave 33 实施计划：HarmonyOS 聚焦态 IME/组合输入、Wayland 确定性按键连发、Android IME 与 macOS GPU 跳帧观测

> **基线**: `9287f25`（自 `feat/wave32-win32-3os-parity-ohos-ime-hotboot-ios-uikit-sim` 切出分支 `feat/wave33-ohos-focused-ime-wayland-key-repeat-android-ime-macos-gpu-skip`）
> **状态**: `Wave 33A 进行中`
> **前置波次**: [Wave 32 计划](2026-12-30-wave-32-win32-3os-parity-ohos-ime-hotboot-ios-uikit-sim.md) · [Wave 31 计划](2026-12-30-wave-31-ci-ios-sim-ohos-e2e-and-readme-truth.md)
> **关联规范**: [SPEC-V3-03](../../sdd/v3/SPEC-V3-03-HARMONYOS-NEXT-NATIVE-AND-MULTILANG-API.md) · [SPEC-V3-05](../../sdd/v3/SPEC-V3-05-FLAGSHIP-APPS-OSS-RELEASE-AND-V1-FREEZE.md) · [ADR-008](../../adr/ADR-008-native-window-backend-and-unsafe-boundary.md) · [ADR-011](../../adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md)

---

## 硬约束（Hard Invariants）

- **零新增外部依赖**：严禁新增外部 crate，严禁修改根 `Cargo.toml` / `Cargo.lock`；`git diff 9287f25 -- Cargo.lock` 必须为空；根 `Cargo.lock` 中 `uniffi == 0`。
- **架构与契约冻结**：严格遵守 `ADR-018`（L0–L4 DAG，11 个核心 crate，零跨层违例）与 `ADR-025`（`tests/parity/tests/v1_contract_freeze.rs` `8/8`）。
- **内存与 Panic 安全**：全仓 `unsafe_code = deny`（仅 `ADR-008`/`011`/`018` 受控 FFI 单点破例）；库与生产代码零 `unwrap`/`expect`；错误统一 `forma_kernel::FormaError`；`bindings/forma-ohos-napi/Cargo.toml` 保持默认 `panic = "unwind"` 以维持 `capi.rs` 的 `catch_unwind` ABI 边界防护。
- **扁平公共 API**：严禁非 `unsafe` 的 `pub fn` 裸指针参数或返回（`*const`/`*mut`）；公共 API 零借用生命周期返回（`<'a>`）。
- **HarmonyOS 零 C++ 运行时与包体红线**：`libforma_ohos_host.so` 维持 `-fno-exceptions -fno-rtti` 且零 `libc++_shared.so`/`libstdc++`；签名后 `.hap` 必须 `< 3,000,000 B`（`< 3.00 MB` & `< 3 MiB`）。
- **仓库卫生**：`AGENTS.md <= 3000` 字符；受跟踪文件严禁写入个人宿主绝对路径或本地 `file://` URI；独立子工作区（`bindings/forma-ohos-napi`、`examples/forma-embedded-mcu`、`examples/forma-embedded-rpi` 等）禁止残留临时 `Cargo.lock`。
- **诚实证据口径**：模拟器、仿真器、虚拟机与转译层结果不替代物理真机硅片或商业 AGC 签收（维持 **not 8/8 GA; `pending-physical-board / pending-commercial-agc`**）。

---

## 阶段结构

```mermaid
flowchart LR
    W33A["33A: 分支与 Wave 33 计划文档"]
    W33B1["33B1: OHOS 聚焦 TextInput / on_key / on_composition / 8-Marker E2E"]
    W33B2["33B2: Wayland 确定性按键连发引擎"]
    W33B3["33B3: macOS GPU 跳帧计数与 SkippedStatic"]
    W33B4["33B4: Android 可打印键转发与 FormaIME 断言"]
    W33C["33C: 集成 + 复审 + 4 顺序 Live 站 + §14 对账 + 验收复审 + 双门禁"]

    W33A --> W33B1 & W33B2 & W33B3 & W33B4
    W33B1 & W33B2 & W33B3 & W33B4 --> W33C
```

---

## Wave 33A：分支切出与计划文档

1. **分支切出**：确认工作区干净且 `HEAD == 9287f25`，切出分支 `feat/wave33-ohos-focused-ime-wayland-key-repeat-android-ime-macos-gpu-skip`。
2. **本计划文档**：新增 `docs/superpowers/plans/2026-12-30-wave-33-ohos-focused-ime-wayland-key-repeat-android-ime-macos-gpu-skip.md`，核验全部相对链接有效且零个人宿主绝对路径或本地 `file://` URI。
3. **提交**：仅暂存本计划文档并提交 `docs(wave33a): plan wave 33 ohos focused ime, wayland key repeat, android ime, and macos gpu skip`。

---

## Wave 33B：严格互斥并行矩阵（`33B1–33B4`，零文件重叠，子任务内不提交）

| Worker | 独占文件所有权（严禁跨界） | 核心交付范围 | 关键约束与验收 |
| --- | --- | --- | --- |
| **33B1** | `bindings/forma-ohos-napi/src/lib.rs`、`bindings/forma-ohos-napi/src/capi.rs`、`examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp`、`scripts/build-ohos-host.sh` | 1. 在 `lib.rs` 演示场景中于 `cta_btn` 之前新增可编辑 `Quick Note` `TextInput` 节点，使无障碍树节点数变为 `ax=4`（支持聚焦后接收文本变更与组合输入）；<br>2. 在 `capi.rs` 新增 `on_key` 与 `on_composition` C-ABI 入口（维持 `catch_unwind` ABI 边界防护与输入校验，不暴露非 `unsafe` 裸指针公有 Rust API）；<br>3. 在 `forma_xcomponent_napi.cpp` 暴露零 `libc++` 依赖的 N-API 绑定（保持 `-fno-exceptions -fno-rtti`），使用统一错误码 `kErrJsInvalidArg = -101` 与 `kErrJsUnavailable = -102` 拒绝非法参数与不可用会话；<br>4. 更新 `scripts/build-ohos-host.sh` `--sign-and-test` Hilog 必需断言至 **`8` 项**：`rust_so=1`、`SURFACE_CREATED`、`dark=0 ax=4`、`dark=1 ax=4`、`AVOID_AREA ok=true`、`IME_COMPOSITION began=1 updated=1 ended=1 cancelled=1 ok=true`、`TEXT_INPUT rc=1 ok=true`、`FHMC_ROUNDTRIP bytes=[1-9][0-9]* ok=true` | 保持零 `libc++_shared.so`/`libstdc++` 与签名 `.hap < 3,000,000 B`；零新增依赖；维持 `bindings/forma-ohos-napi/Cargo.toml` 默认 `panic = "unwind"`；供 `33C` Station 1 双端实跑 |
| **33B2** | `crates/forma-platform/src/linux/wayland/state.rs`、`crates/forma-platform/src/linux/wayland/wire.rs`、`crates/forma-platform/src/linux/wayland/tests.rs` | 实现 Wayland 确定性按键连发引擎（不依赖墙钟 `sleep`）：<br>1. 定义 `MAX_KEY_REPEATS_PER_TICK = 8` 与 `ActiveKeyRepeat` 状态；<br>2. 在 `state.rs` / `wire.rs` 接入 `on_keyboard_key_at` 与 `tick_key_repeat` 确定性时间戳驱动接口，并在 `destroy_window` 时停止/清理活跃按键连发状态；<br>3. 在 `tests.rs` 补充纯确定性、无 `sleep` 单元测试（覆盖首次延迟、连发节奏、单 tick 上限 `8` 钳制、释放按键与 `destroy_window` 停止） | 生产代码零 `unwrap`/`expect`；零新增依赖；遵守 `ADR-008` 安全边界；供 `33C` Station 2 Ubuntu Wayland 实跑 |
| **33B3** | `crates/forma-platform/src/macos/surface.rs`、`crates/forma-platform/src/macos/mod.rs` | 为 macOS GPU 呈现补充瞬态跳帧观测：<br>1. 在 `MacSurface` 新增 `gpu_skipped_present_count` 计数接口（并在 `mod.rs` 提供非 macOS stub 以保持跨平台签名一致）；<br>2. 当 `present_frame*` 调用返回 `Ok(None)`（瞬态 GPU 跳过）时累加计数并返回 `PresentOutcome::SkippedStatic`，而非虚报 `PresentedFull`/`PresentedPartial`；<br>3. 补充对应单元测试覆盖瞬态跳帧分支与计数递增 | 生产代码零 `unwrap`/`expect`；遵守 `ADR-008`/`ADR-011` 受控边界；零新增依赖；供 `33C` Station 4 `FORMA_GPU=1` 冒烟验证 |
| **33B4** | `examples/android-e2e/java/com/formaui/e2e/FormaSurfaceView.java`、`examples/android-e2e/src/host.rs`、`scripts/check-android-run.sh` | 打通 Android E2E 文本输入链路：<br>1. 在 `FormaSurfaceView.java` 的 `onKeyDown` 中将可打印 Unicode 字符转发到 `nativeOnTextInput`；<br>2. 在 `examples/android-e2e/src/host.rs` 输出包含实际文本内容的 `e2e_ime` logcat 标记；<br>3. 在 `scripts/check-android-run.sh` 中增加 `adb shell input text FormaIME` 注入及对应 `e2e_ime` logcat 断言 | 零新增依赖；生产代码零 `unwrap`/`expect`；保持脚本 `set -euo pipefail` 与退出清理；供 `33C` Station 3 Android 15 AVD 实跑 |

> **共享禁区**：`33B1–33B4` 均不得修改 `AGENTS.md`、根 `Cargo.toml`/`Cargo.lock`、`bindings/forma-ohos-napi/Cargo.toml`、`crates/forma-platform/Cargo.toml`、`examples/android-e2e/Cargo.toml`、`apps/forma-hmi-twin/Cargo.toml`、`apps/forma-inspect/Cargo.toml` 及 `tests/parity/tests/v1_contract_freeze.rs`；且 `33B1–33B4` 执行期间**严禁**执行 `git commit`。

---

## Wave 33C：集成、复审、4 顺序 Live 站、文档对账、验收复审与最终双门禁

1. **集成与提交**：合入 `33B1–33B4` 改动，核验零文件冲突、零残留临时 `Cargo.lock`、零个人宿主绝对路径、`git diff 9287f25 -- Cargo.lock` 为空以及静态门禁通过后统一提交。
2. **独立只读代码复审**：审查全部改动与测试覆盖，修复所有 Critical / Important 问题直至 **`APPROVE`**（`0 Critical / 0 Important`）。
3. **4 个顺序 Live 验证站（避免并发争用宿主机/模拟器/虚拟机资源）**：
   - **Station 1 — HarmonyOS NEXT**：依次在 `Mate 90 Pro` -> `MateBook Pro` 执行 `scripts/build-ohos-host.sh --sign-and-test`，验证全部 **`8` 项** Hilog 断言（含 `ax=4`、`IME_COMPOSITION began=1 updated=1 ended=1 cancelled=1 ok=true`、`TEXT_INPUT rc=1 ok=true` 与 `FHMC_ROUNDTRIP bytes=[1-9][0-9]* ok=true`）、零 `libc++_shared.so` 以及签名后 `.hap < 3.00 MB`（`< 3,000,000 B`）。
   - **Station 2 — Ubuntu `26.04 ARM64` Wayland**：实跑 Wayland 按键连发测试与严格剪贴板检查，并运行 `apps/forma-hmi-twin --gui` 截取快照完成 **3-OS PNG SHA-256 一致性比对**（对照 macOS 与 Win11 Prism 基线；临时 PNG 验证后清理，不入仓）。
   - **Station 3 — Android 15 AVD**：执行 `scripts/check-android-run.sh`，验证包含 `adb shell input text FormaIME` 与 `e2e_ime` logcat 在内的全量 E2E 断言。
   - **Station 4 — Web E2E + macOS GPU 冒烟**：执行 `scripts/check-web-e2e.sh` 与 macOS `FORMA_GPU=1` 下 `examples/forma-workbench`（`--features gpu`）冒烟验证。
4. **文档对账**：更新 [`FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md`](../../research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md) **§14**、[`README.md`](../../../README.md)、[`CHANGELOG.md`](../../../CHANGELOG.md) 与本 Wave 33 计划，回填实测输出、字节数、SHA-256 比对结论、测试计数与诚实边界（维持 `pending-physical-board / pending-commercial-agc`）。
5. **最终验收复审**：独立复审确认代码、测试、4 站 Live 证据与文档表述严格一致。
6. **最终双门禁（Final Dual Gates）与全仓卫生审计**：
   - macOS：`scripts/gate.sh` + 额外检查项 + **6 个独立子工作区**验证（确认无残留临时 `Cargo.lock`）。
   - Podman Linux：`rc1..rc8` 交叉/核心门禁。
   - 全仓卫生审计：`AGENTS.md <= 3000` 字符、零个人宿主绝对路径或本地 `file://` URI、`git diff 9287f25 -- Cargo.lock` 为空、`v1_contract_freeze` `8/8`、清洁 `git status -sb`。

---

## 重规划触发条件（Re-plan Triggers）

遇到以下任一情况时停止硬推，记录实证并触发局部重规划：

1. **HarmonyOS 签名 `.hap > 3,000,000 B`**：新增 `Quick Note` `TextInput` 节点、`on_key`/`on_composition` C-ABI、N-API 绑定或 8-marker E2E 探针导致任一端签名 `.hap` 超过 `3,000,000 B`（需先瘦身回收余量再合入）。
2. **`KEYCODE_TAB` 聚焦未命中**：HarmonyOS 演示场景中通过 `KEYCODE_TAB` 无法将焦点稳定切至 `Quick Note` `TextInput` 节点并触发 `TEXT_INPUT rc=1`（需定位焦点环顺序/事件路由并重规划聚焦验证路径）。
3. **Android `input text FormaIME` 路由未命中**：Android 15 AVD 下 `adb shell input text FormaIME` 未经 `FormaSurfaceView.onKeyDown` 转发至 `nativeOnTextInput` 或未产生预期 `e2e_ime` logcat（需排查 `InputConnection` / 软键盘 / `KeyEvent` 路由路径）。
4. **跨 crate 回归**：改动引发 `forma-platform`、`forma-ohos-napi`、`android-e2e`、`forma-hmi-twin`、`forma-workbench` 或工作区既有测试/契约回归（含 `ADR-018` `arch-lint` 或 `ADR-025` `v1_contract_freeze`）。
