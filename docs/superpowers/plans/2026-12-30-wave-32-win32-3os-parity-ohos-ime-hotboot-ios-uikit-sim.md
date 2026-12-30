# Wave 32 实施计划：Win32 多窗口 IME 隔离与三端视觉一致性、HarmonyOS 文本输入/热启动加固与 iOS UIKit 模拟器探针

> **基线**: `cfc2774`（自 `feat/wave31-ci-ios-sim-ohos-e2e-and-readme-truth` 切出分支 `feat/wave32-win32-3os-parity-ohos-ime-hotboot-ios-uikit-sim`）
> **状态**: `Wave 32A/32B/32B-Fix 与 4 站 Live 验证已完成，Wave 32C 文档对账收口中`（`2076568` / `1b9f60a` / `7d58945`，scoped re-review **`APPROVE`**；**`Final Dual Gate`（`gate.sh` + Podman）于本 docs 提交时为 `pending`**）；维持 **not 8/8 GA; `pending-physical-board / pending-commercial-agc`**。
> **前置波次**: [Wave 31 计划](2026-12-30-wave-31-ci-ios-sim-ohos-e2e-and-readme-truth.md) · [Wave 30 计划](2026-12-30-wave-30-ohos-under-3mib-hap-inspect-gui-and-wayland-offers.md)
> **关联规范**: [SPEC-V3-03](../../sdd/v3/SPEC-V3-03-HARMONYOS-NEXT-NATIVE-AND-MULTILANG-API.md) · [SPEC-V3-05](../../sdd/v3/SPEC-V3-05-FLAGSHIP-APPS-OSS-RELEASE-AND-V1-FREEZE.md) · [ADR-008](../../adr/ADR-008-native-window-backend-and-unsafe-boundary.md) · [ADR-011](../../adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md)

---

## 硬约束（Hard Invariants）

- **零新增外部依赖**：严禁新增外部 crate，严禁修改根 `Cargo.toml` / `Cargo.lock`；`git diff cfc2774 -- Cargo.lock` 必须为空；根 `Cargo.lock` 中 `uniffi == 0`。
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
    W32A["32A: 分支与 Wave 32 计划文档"]
    W32B1["32B1: OHOS onTextInput / 热启动探测 / 7-Marker E2E"]
    W32B2["32B2: Win32 多窗口 IME 光标隔离与单测"]
    W32B3["32B3: iOS UIKit 模拟器运行时探针 (独立入口)"]
    W32B4["32B4: README / CHANGELOG 对账 Wave 31C 实测"]
    W32C["32C: 集成 + 复审 + 4 顺序 Live 站 + §13 对账 + 验收复审 + 双门禁"]

    W32A --> W32B1 & W32B2 & W32B3 & W32B4
    W32B1 & W32B2 & W32B3 & W32B4 --> W32C
```

---

## Wave 32A：分支切出与计划文档

1. **分支切出**：确认工作区干净且 `HEAD == cfc2774`，切出分支 `feat/wave32-win32-3os-parity-ohos-ime-hotboot-ios-uikit-sim`。
2. **本计划文档**：新增 `docs/superpowers/plans/2026-12-30-wave-32-win32-3os-parity-ohos-ime-hotboot-ios-uikit-sim.md`，核验全部相对链接有效且零个人宿主绝对路径。
3. **提交**：仅暂存本计划文档并提交 `docs(wave32a): plan wave 32 win32 3-os parity, ohos ime/hotboot, and ios uikit sim probe`。

---

## Wave 32B：严格互斥并行矩阵（`32B1–32B4`，零文件重叠，子任务内不提交）

| Worker | 独占文件所有权（严禁跨界） | 核心交付范围 | 关键约束与验收 |
| --- | --- | --- | --- |
| **32B1** | `bindings/forma-ohos-napi/src/capi.rs`、`examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp`、`scripts/build-ohos-host.sh` | 1. 在 `capi.rs` 新增 C ABI `forma_ohos_session_on_text_input`（保持 `catch_unwind` ABI 边界防护与输入校验，不暴露非 `unsafe` 裸指针公有 Rust API）；<br>2. 在 `forma_xcomponent_napi.cpp` 暴露零 `libc++` 依赖的 `onTextInput` N-API 绑定，安全转发文本输入事件到会话（保持 `-fno-exceptions -fno-rtti`）；<br>3. 加固 `scripts/build-ohos-host.sh` 热启动 `hdc file send` 探测循环：`15` 次退避重试（backoff）并保留诊断 `stdout`/`stderr`（修复 Wave 31C attempt #1 静默退出盲区）；<br>4. 在 E2E 探针中加入 `AVOID_AREA` 与 `TEXT_INPUT` 探测，并把 `--sign-and-test` Hilog 必需断言扩展到 **`7` 项**（既有 5 项：`rust_so=1`、`SURFACE_CREATED`、`dark=0 ax=3`、`dark=1 ax=3`、`FHMC_ROUNDTRIP ok=true` + 新增 2 项：`AVOID_AREA`、`TEXT_INPUT`） | 保持零 `libc++_shared.so`/`libstdc++` 与签名 `.hap < 3,000,000 B`；零新增依赖；维持 `bindings/forma-ohos-napi/Cargo.toml` 默认 `panic = "unwind"`；供 `32C` Station 3 双端实跑 |
| **32B2** | `crates/forma-platform/src/win32/decode.rs`、`crates/forma-platform/src/win32/ffi.rs`、`crates/forma-platform/src/win32/mod.rs`、`crates/forma-platform/src/win32/surface.rs` | 实现按窗口（per-HWND）隔离的 Win32 IME 光标矩形状态：<br>1. 状态与纯逻辑辅助：`ime_cursor_rects`、`default_ime_cursor_rect`、`ime_caret_point`、`set_window_ime_cursor_rect`、`clear_ime_state_for_window`；<br>2. 窗口更新入口：`update_window_ime_caret_rect`（确保窗口 A 的 IME 光标更新或销毁清理不污染窗口 B）；<br>3. 补充可移植（non-Windows 宿主可运行）单元测试与 `#[cfg(windows)]` Live Win32 多 HWND 隔离测试 | 遵守 `ADR-008` 受控 FFI 边界；生产代码零 `unwrap`/`expect`；零新增依赖；供 `32C` Station 2 Win11 Prism 实跑 |
| **32B3** | `examples/forma-ios-host/Tests/FormaUIKitSimProbe/main.swift`（新建，**不加入 `Package.swift`**）、`scripts/check-ios-sim.sh` | 1. 新增独立可执行 UIKit 模拟器运行时探针 `FormaUIKitSimProbe/main.swift`（`@MainActor`），覆盖：`FormaTextPosition`/`FormaTextRange`、`FormaEnvironmentState`、`FormaMetalView`、`UITextInput` 读写/选区 roundtrip、VoiceOver `buildAccessibilityElements` + `accessibilityActivate` 以及 `teardown`，通过时打印 `FORMA_IOS_UIKIT_SIM_PROBE PASS`；<br>2. 仅通过 `scripts/check-ios-sim.sh` 接入：默认模式增加 `iphonesimulator` SDK `-typecheck`（不启动模拟器），`--run-sim` 模式编译并在 `xcrun simctl spawn` 下实跑该探针 | **严禁修改 `examples/forma-ios-host/Package.swift`**（避免破坏宿主 macOS `swift test` 无 UIKit 构建）；维持 `set -euo pipefail` 与退出 trap 关机；零个人路径；供 `32C` Station 1 实跑 |
| **32B4** | `README.md`、`CHANGELOG.md` | 1. 同步 Wave 31C HarmonyOS 实测字节数：`host_so_bytes` **`21,440 B`**、unsigned `.hap` **`2,889,671 B` / `2.76 MiB`**、signed `.hap` **`2,959,984 B`**（`Mate 90 Pro`）/ **`2,959,989 B`**（`MateBook Pro`）；<br>2. 明确 iOS 模拟器/SDK 口径为 **`iOS 27.2 Simulator / iPhoneSimulator27.3.sdk`**；<br>3. 统一规范 Wave 31 测试通过计数写法（与审计报告 §12 对齐，避免混用歧义）；<br>4. 明确保留 **`not 8/8 GA; pending-physical-board / pending-commercial-agc`** | 零个人绝对路径；所有数据严格对应 git 历史与实测输出，不夸大 GA 状态 |

> **共享禁区**：`32B1–32B4` 均不得修改 `AGENTS.md`、根 `Cargo.toml`/`Cargo.lock`、`examples/forma-ios-host/Package.swift`、`apps/forma-inspect/Cargo.toml`/`Cargo.lock`、`apps/forma-hmi-twin/Cargo.toml`/`Cargo.lock`、`bindings/forma-ohos-napi/Cargo.toml`、`crates/forma-platform/Cargo.toml` 及 `tests/parity/tests/v1_contract_freeze.rs`；且 `32B1–32B4` 执行期间**严禁**执行 `git commit`。

---

## Wave 32C：集成、复审、4 顺序 Live 站、文档对账、验收复审与最终双门禁

1. **集成与提交**：合入 `32B1–32B4` 改动，核验零文件冲突、零残留临时 `Cargo.lock`、零个人路径、`git diff cfc2774 -- Cargo.lock` 为空以及静态门禁通过后统一提交。
2. **独立只读代码复审**：审查全部改动与测试覆盖，修复所有 Critical / Important 问题直至 **`APPROVE`**。
3. **4 个顺序 Live 验证站（避免并发争用宿主机/模拟器/虚拟机资源）**：
   - **Station 1 — iOS Simulator**：执行 `scripts/check-ios-sim.sh --run-sim`，确认包含 `FORMA_IOS_UIKIT_SIM_PROBE PASS` 以及原有 `swift test`、Swift 6 `-typecheck`、`aarch64-apple-ios-sim --features gpu`、`check-ios-rquickjs.sh` 与模拟器 `forma-platform --lib`。
   - **Station 2 — Windows 11 Prism**：执行 `win32::*` Live 多 HWND IME 光标隔离测试，并运行 `apps/forma-hmi-twin --gui` 与 `apps/forma-inspect --gui` 截图，参与 **3-OS PNG SHA-256 一致性比对**（对照 macOS 与 Linux 渲染基线）。
   - **Station 3 — HarmonyOS**：依次在 `Mate 90 Pro` -> `MateBook Pro` 执行 `scripts/build-ohos-host.sh --sign-and-test`，验证热启动探测诊断加固、全部 **`7` 项** Hilog 交互式 E2E 断言（含 `AVOID_AREA` 与 `TEXT_INPUT`）、零 `libc++_shared.so` 以及签名 `.hap < 3.00 MB`。
   - **Station 4 — Web + macOS 旗舰 GUI 一致性**：执行 `scripts/check-web-e2e.sh` 以及 macOS `apps/forma-hmi-twin --gui` 与 `apps/forma-inspect --gui` 冒烟截图，完成 **SHA-256 一致性比对**（临时 PNG 验证后清理，不入仓）。
4. **文档对账**：更新 [`FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md`](../../research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md) **§13**、[`README.md`](../../../README.md)、[`CHANGELOG.md`](../../../CHANGELOG.md) 与本 Wave 32 计划，回填实测输出、字节数、SHA-256 比对结论、测试计数与诚实限制（维持 `pending-physical-board / pending-commercial-agc`）。
5. **最终验收复审**：独立复审确认代码、测试、4 站 Live 证据与文档表述严格一致。
6. **最终双门禁（Final Dual Gates）与全仓卫生审计**：
   - macOS：`scripts/gate.sh` + 额外检查项 + **6 个独立子工作区**验证（确认无残留临时 `Cargo.lock`）。
   - Podman Linux：`rc1..rc8` 交叉/核心门禁。
   - 全仓卫生审计：`AGENTS.md <= 3000` 字符、零个人绝对路径、`git diff cfc2774 -- Cargo.lock` 为空、`v1_contract_freeze` `8/8`、清洁 `git status -sb`。

---

## 重规划触发条件（Re-plan Triggers）

遇到以下任一情况时停止硬推，记录实证并触发局部重规划：

1. **`simctl spawn` UIKit 初始化受阻**：`FormaUIKitSimProbe` 在无宿主 `UIApplication` / `AppDelegate` 场景下无法完成 UIKit 窗口或 `UITextInput` 初始化（需评估最小宿主 `.app` bundle 或受控探针模式）。
2. **Win11 Prism 离线构建或快照异常**：Prism 环境下无法完成离线构建、多 HWND 测试或 GUI 截屏（需排查工具链/图形栈/离屏渲染路径并诚实降级记录）。
3. **HarmonyOS 签名 `.hap > 3,000,000 B`**：新增 `forma_ohos_session_on_text_input`、`onTextInput` 或 E2E 探针导致任一端签名 `.hap` 超过 `3,000,000 B`（需先瘦身回收余量再合入）。
4. **跨 crate 回归**：改动引发 `forma-platform`、`forma-ohos-napi`、`forma-hmi-twin`、`forma-inspect` 或工作区既有测试/契约回归（含 `ADR-018` `arch-lint` 或 `ADR-025` `v1_contract_freeze`）。

---

## 执行收口摘要（Wave 32C 文档对账，`7d58945`）

- **提交链**（`cfc2774..7d58945`）：
  - `2076568` — `docs(wave32a): plan wave 32 win32 3-os parity, ohos ime/hotboot, and ios uikit sim probe`（`1 file, +85`）。
  - `1b9f60a` — `feat(wave32b): add win32 per-window ime caret, ohos text-input & hotboot probe, and ios uikit sim probe`（`11 files, +834/-35`；集成 `13/13` PASS：`cargo test --workspace` **`1,466 passed / 0 failed`**、`arch-lint` `11 crates / 0 violations`、`x86_64-pc-windows-gnu` check+clippy `0` warnings、`forma-ohos-napi` **`8 passed / 0 failed`**、`swift test` **`8 passed / 0 failed`**、`check-ios-sim.sh` 默认模式 PASS）。
  - `7d58945` — `fix(wave32b): guard win32 close ownership, preserve ohos text-input rc, and harden probe`（`6 files, +134/-62`；关闭独立复审 `649f0eb7` 全部 `2 Important + 3 Minor`，prod net `-9` LOC；scoped re-review **`APPROVE`**，`0 Critical / 0 Important`）。
  - 上表 `32B2` 所有权行已补充 `win32/decode.rs` 与 `win32/mod.rs`（关闭复审 `649f0eb7` Minor #7）。
- **4 个顺序 Live 验证站（`7d58945`）**：
  1. **Station 1 — iOS Simulator**（`iPhone 18 Pro`，`2E61F00D-DDCA-47EF-8D9E-764046021530`，iOS `27.2` Simulator / `iPhoneSimulator27.3.sdk`）：`bash scripts/check-ios-sim.sh --run-sim` exit `0`（`28s`，`0` warnings，`sim_shutdown=trap`）：`swift test` **`8 passed / 0 failed`**、Swift 6 `-typecheck` OK（host + probe）、`aarch64-apple-ios-sim --features gpu`（`-D warnings`）`0` warnings、`check-ios-rquickjs.sh` OK、simulator `forma-platform --lib` **`147 passed / 0 failed`**（`ios::*` **`22 passed / 0 failed`**）、**`FORMA_IOS_UIKIT_SIM_PROBE PASS checks=45`**。
  2. **Station 2 — Windows 11 Prism**（`x86_64`，`rustc 1.99.1`）：`forma-platform --lib --offline` exit `0`（**`152 passed / 0 failed`**，`win32::*` **`42 passed / 0 failed`**，4 项新增 IME 光标隔离/所有权/解码测试 `ok`）；首次 Win32 旗舰 GUI 快照（`FORMA_SMOKE_SECS=1`，`--offline`）：`apps/forma-hmi-twin --gui` **`81,851 B`**, `1280×800`, SHA-256 `26ea0bb1c8a8f35fe62c7c8ebce5ef20029b2497d53dd656f9308ba0aacf6e3c`（与 macOS 逐字节一致）；`apps/forma-inspect --gui` **`145,183 B`**, `1280×800`, SHA-256 `2bd4b1d4022ff0349d9697649f0e5267963673ed2e829ba2268bcf2f494fc377`（**macOS、Win11 Prism、Wave 30 Ubuntu Wayland 三端逐字节 SHA-256 一致**）；`WIN_LEFTOVER_COUNT=0`、`HOST_FORMA_W32_LEFTOVER_COUNT=0`，全部 3 台 VM `suspended`。
  3. **Station 3 — HarmonyOS NEXT 7-Marker E2E**（`Mate 90 Pro` & `MateBook Pro`）：双端 **attempt #1 直接通过**（`54s` / `54s`，零 `WARN: hdc probe`）；`OHOS_SLIM_SIZE so_bytes=2854096 host_so_bytes=22384 hap_bytes=2892043 hap_headroom_3mib=253685`；`libforma_ohos_napi.so` `2,854,096 B`（`2.72 MiB`）、`libforma_ohos_host.so` `22,384 B`（`21.86 KiB`，零 `libc++_shared.so`/`libstdc++`，`DT_NEEDED`：`[libace_ndk.z.so, libace_napi.z.so, libnative_window.so, libhilog_ndk.z.so, libc.so]`）、`entry-unsigned.hap` `2,892,043 B`（`2.76 MiB`，低于 `3.00 MB` `107,957 B` & 低于 `3 MiB` `253,685 B`）、`entry-signed.hap`：`Mate 90 Pro` `2,957,594 B`（`-42,406 B`）、`MateBook Pro` `2,957,609 B`（`-42,391 B`）。双端全部 7 项 Hilog 标记 + `E2E_STATS` 通过（`FORMA_OHOS_HOST_READY rust_so=1`、`FORMA_OHOS_SURFACE_CREATED`、`dark=0 ax=3`、`dark=1 ax=3`、`FORMA_OHOS_AVOID_AREA ok=true`、`FORMA_OHOS_TEXT_INPUT rc=0 ok=true`、`FORMA_OHOS_FHMC_ROUNDTRIP bytes=23 ok=true`、`FORMA_OHOS_E2E_STATS darkOk=true ... frames=2 touches=0 ax=3 rustSo=true`）；其中 `rc=0` 反映未聚焦演示场景（无激活的可编辑文本节点）——UTF-8 `'Forma鸿蒙'` 派发零错误，不宣称文本变更。完成后全部 5 台模拟器已停止。
  4. **Station 4 — Web E2E + macOS 三端一致性**：`bash scripts/check-web-e2e.sh` exit `0`（`31.54s`，`raw_gz9=1,313,699 B`，`opt_gz9=1,364,810 B`，裸 `/` `0` errors，`E2E PASS` [`full=5 partial=0 skipped=9`]，`formaLoadFont` 加固 OK，`forma-ts` **`6 passed / 0 failed`**）；macOS `apps/forma-hmi-twin --gui`（`81,851 B`，`PARITY_MATCH=true` vs Win11）与 `apps/forma-inspect --gui`（`145,183 B`，`PARITY_MATCH=true` vs Win11 & Wave 30 Ubuntu Wayland）。
- **未重跑 / 待完成项与诚实边界**：
  - Ubuntu Wayland 与 Android AVD 本轮未重跑，沿用审计报告 [§11 / §12](../../research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md)。
  - **`Final Dual Gate`（`gate.sh` + Podman Linux）于本 docs 提交时为 `pending`**。
  - `Cargo.lock` 与 `cfc2774` 无差异（`git diff cfc2774 -- Cargo.lock` 为空）。
  - 维持 **not 8/8 GA; `pending-physical-board / pending-commercial-agc`**。
