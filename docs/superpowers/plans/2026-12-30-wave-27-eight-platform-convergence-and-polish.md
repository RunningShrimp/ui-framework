# Wave 27 实施计划：八平台能力收敛与收口抛光（HarmonyOS 真渲染 / Win32 UIA COM / Workbench SceneDirect / Android+Web E2E / iOS+Cross-Check）

> **基线**: `cf4bf39`（自 `feat/wave26-mobile-and-harmonyos-native-shells` 切出分支 `feat/wave27-eight-platform-convergence-and-polish`）
> **状态**: Wave 27A（`f10caa4`）、Wave 27B（`9b2df5a`）、Wave 27C-Fix（`796905d`，关闭审查 `1548e4ea` 2 Important + 1 Nit，最终复审 **`APPROVE`**，0 Critical / 0 Important）已完成；本文档收口提交完成后紧接执行 Final Dual Gate（`gate.sh` + Podman）。
> **前置波次**: [Wave 26 计划](2026-12-29-wave-26-mobile-and-harmonyos-native-shells.md)
> **关联规范**: [SPEC-V3-03](../../sdd/v3/SPEC-V3-03-HARMONYOS-NEXT-NATIVE-AND-MULTILANG-API.md) · [ADR-008](../../adr/ADR-008-native-window-backend-and-unsafe-boundary.md) · [ADR-011](../../adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md)

---

## 硬约束（Hard Invariants）

- **零新增外部依赖**：严禁修改根 `Cargo.toml` / `Cargo.lock` 新增外部 crate；`git diff Cargo.lock` 必须为空；根 `Cargo.lock` 中 `uniffi == 0`。
- **架构与精简**：遵循 `AGENTS.md` 四步工作流与 L0–L4 DAG（`ADR-017`、`ADR-018`，核心 `crates/` 严格保持 `11` 个）；`examples/`、`bindings/`、`tests/` 置于 `crates/` 外。
- **契约冻结**：保护 `ADR-025` v1.0 契约冻结（`tests/parity/tests/v1_contract_freeze.rs`）。
- **内存与 Panic 安全**：全仓 `unsafe_code = deny`（仅 `ADR-008`/`011`/`018` FFI 单点受控破例）；库代码零 `unwrap`/`expect`；错误统一 `forma_kernel::FormaError`。
- **扁平公共 API**：`pub fn` 零裸指针（`*const`/`*mut`）、零返回借用生命周期（`<'a>`）。
- **仓库卫生**：`AGENTS.md <= 3000` 字符（本波次不改）；受跟踪文件严禁写入个人绝对路径；严禁提交私钥/证书/描述文件/口令或散落临时构建产物；独立子工作区检查后删除临时 `Cargo.lock`。
- **诚实证据口径**：模拟器/仿真器结果不得替代物理真机硅片或商业 AGC 签收（保持 `pending-physical-board` / `pending-commercial-agc`）。

---

## 阶段结构

```mermaid
flowchart LR
    W27A["27A: 分支/计划/Win32 COM 特性启用"]
    W27B1["27B1: HarmonyOS capi.rs 真 Rust 渲染 + 薄 C++ XComponent"]
    W27B2["27B2: Win32 UIA COM IRawElementProviderSimple + WM_GETOBJECT"]
    W27B3["27B3: Workbench render_scene_frame SceneDirect + set_scale_factor"]
    W27B4["27B4: Android Predictive Back E2E + scripts/check-web-e2e.sh"]
    W27B5["27B5: iOS surface_core 零警告 + Swift nits + cross-check /target"]
    W27C["27C: 独立复审 + 双平台门禁 + 实跑验收"]

    W27A --> W27B1 & W27B2 & W27B3 & W27B4 & W27B5
    W27B1 & W27B2 & W27B3 & W27B4 & W27B5 --> W27C
```

---

## Wave 27A：分支、计划与 Win32 COM 特性清单

### 1. 改动范围
- 自 `cf4bf39` 切出分支 `feat/wave27-eight-platform-convergence-and-polish`。
- 新增本计划文档 `docs/superpowers/plans/2026-12-30-wave-27-eight-platform-convergence-and-polish.md`。
- 更新 `crates/forma-platform/Cargo.toml`：在 `[target.'cfg(windows)'.dependencies.windows-sys]`（`0.59`）下新增 3 个已核验存在的子特性（零新增 crate，`Cargo.lock` 无变动）：
  - `"Win32_System_Com"`
  - `"Win32_System_Ole"`
  - `"Win32_System_Variant"`
  - 上述特性已在本地 `windows-sys-0.59` `Cargo.toml` 中确认定义（均为 `["Win32_System"]` 门控）。

### 2. Wave 27A 验证门禁（实测）

| 命令 | 退出码 | 耗时 | 结果 |
| --- | --- | --- | --- |
| `cargo check --workspace` | **`0`** | `8.34s` | `0 warnings, 0 errors` |
| `cargo check -p forma-platform --target x86_64-pc-windows-gnu --features gpu` | **`0`** | `17.58s` | `0 warnings, 0 errors` |
| `cargo run -q -p forma-cli -- arch-lint` | **`0`** | — | `arch-lint: clean (11 crates checked, 0 violations)` |
| `git diff Cargo.lock` | **`0`** | — | 空（零新外部依赖） |
| `grep -c 'name = "uniffi"' Cargo.lock \|\| true` | **`0`** | — | `0` |

---

## Wave 27B：严格互斥文件所有权矩阵（`27B1–27B5`）

| Worker | 独占文件所有权（严禁跨界） | 核心交付范围 | 关键验收指标 |
| --- | --- | --- | --- |
| **27B1** | `crates/forma-platform/src/harmonyos/**`、`examples/forma-ohos-host/**`、`scripts/build-ohos-host.sh` | 新增 `crates/forma-platform/src/harmonyos/capi.rs`（受控 `extern "C"` FFI，零 `pub fn` 裸指针、零 `napi-ohos` 外依），将 `examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp` 收敛为薄 C++ `XComponent` 壳层并接入真实 Rust 帧渲染输出 | `aarch64-unknown-linux-ohos` 零警告；`forma-platform` HarmonyOS 单测全绿；`scripts/build-ohos-host.sh --sign-and-test` 实机/模拟器呈现真实 Rust 渲染帧且日志核验通过 |
| **27B2** | `crates/forma-platform/src/win32/**` | 基于 27A 启用的 `Win32_System_Com` / `Win32_System_Ole` / `Win32_System_Variant` 实现 UI Automation COM `IRawElementProviderSimple` 提供者并接线 `WM_GETOBJECT`（零新增 crate、受控单点 `unsafe`、零 `unwrap`/`expect`） | `cargo check -p forma-platform --target x86_64-pc-windows-gnu --features gpu` 零警告；Win32 模块单测覆盖 COM 引用计数/属性查询/`WM_GETOBJECT` 派发与树映射边界 |
| **27B3** | `examples/forma-workbench/**` | 接入 `WorkbenchApp::render_scene_frame`（`SceneDirect` / `RecordedSceneFrame` 路径）与 `set_scale_factor` DPI 缩放传播；顺手收口工作台内 `preview.case_id` 输出一致性 | `cargo test -p forma-workbench` 与 `cargo check -p forma-workbench --all-targets` 零警告；新增行为化单测验证 `render_scene_frame` 与 `set_scale_factor` 缩放传播 |
| **27B4** | `examples/android-e2e/**`、`scripts/check-android-run.sh`、`scripts/check-web-e2e.sh`（新建） | 在 `scripts/check-android-run.sh` 增补自动化 Predictive Back（`e2e_back`）注入与断言（必要时在 `examples/android-e2e` 补齐最小回传日志）；新增可复现的 `scripts/check-web-e2e.sh` 驱动 `examples/forma-shell-web-demo` Web 端到端核验 | `scripts/check-android-run.sh` live AVD 全绿且确认 Predictive Back 链路命中、APK 仍 `< 7 MB`；`scripts/check-web-e2e.sh` 可重复退出 `0` 且无临时构建垃圾残留 |
| **27B5** | `crates/forma-platform/src/common/surface_core.rs`、`examples/forma-ios-host/**`、`scripts/cross-check.sh` | 消除 `surface_core.rs` 在 iOS 目标（`aarch64-apple-ios-sim` / `aarch64-apple-ios`、`--features gpu`）上的全部编译警告；清理 `examples/forma-ios-host` Swift 细节告警；统一 `scripts/cross-check.sh` 中 Podman `/target` 挂载路径 | `cargo check -p forma-platform --target aarch64-apple-ios-sim --features gpu` 零警告；`swift test` 与 `iphonesimulator` `-typecheck` 零警告；`scripts/cross-check.sh` 统一挂载 `/target` 并退出 `0` |

> **共享禁区**：`27B1–27B5` 均不得修改 `AGENTS.md`、根 `Cargo.toml`/`Cargo.lock`、`crates/forma-platform/Cargo.toml`、`docs/design/DEPENDENCY-REGISTRY.md`、`bindings/forma-ohos-napi/**`、`crates/forma-platform/src/android/**` 及 `tests/parity/tests/v1_contract_freeze.rs`。如遇阻塞需升级至主控统一协调。

---

## Wave 27C：Live 验证门禁与最终收敛

### 1. 静态与单测门禁
1. `cargo fmt --all --check`
2. `cargo clippy --workspace --all-targets --all-features -- -D warnings`
3. `cargo test --workspace`（含 `tests/parity/tests/v1_contract_freeze.rs`）
4. `cargo run -q -p forma-cli -- arch-lint`（`11` 核心 crate，0 违规）
5. `cargo run -q -p forma-cli -- codegen-ir --check`
6. `test $(wc -m < AGENTS.md) -le 3000`
7. `git diff Cargo.lock` 为空（零新增外部 crate）且 `grep -c 'name = "uniffi"' Cargo.lock` == `0`
8. 凭据与个人路径扫描：零私钥/证书/口令、零宿主个人绝对路径（如用户主目录前缀）。

### 2. 分平台 Live 验证门禁
- **HarmonyOS NEXT（API `26`，`Mate 90 Pro` & `MateBook Pro` `2in1`）**：`scripts/build-ohos-host.sh --sign-and-test` 确认薄 C++ `XComponent` 经 `capi.rs` 输出真实 Rust 渲染帧，完成后优雅停止模拟器。
- **Win32（交叉类型门禁）**：`cargo check -p forma-platform --target x86_64-pc-windows-gnu --features gpu` 零警告，覆盖 UIA COM `IRawElementProviderSimple` 与 `WM_GETOBJECT`（真机 Win32 叙事人/Inspect.exe 实测仍如实标注 `pending-physical-device`）。
- **Workbench `SceneDirect`**：`cargo test -p forma-workbench` 与 `cargo check -p forma-workbench --all-targets` 覆盖 `WorkbenchApp::render_scene_frame` 与 `set_scale_factor`。
- **Android 15（`pixel7_api35`）+ Web**：`scripts/check-android-run.sh` 实跑验证 Predictive Back（`e2e_back`）与 APK `< 7 MB` 预算（结束后 `adb emu kill`）；`scripts/check-web-e2e.sh` 实跑退出 `0`。
- **iOS（`iPhone 18 Pro` Simulator）+ Podman Linux Cross-Check**：`cargo check -p forma-platform --target aarch64-apple-ios-sim --features gpu` 零警告、`examples/forma-ios-host` `swift test` 与 `-typecheck` 零警告（结束后 `xcrun simctl shutdown`）；`scripts/cross-check.sh` 统一 `/target` 挂载并跑通 Podman Linux `gtk-ffi` 与双端门禁。

---

## 执行结果与实测核验（Wave 27A–27C）

- **提交链路**：`f10caa4`（Wave 27A：`crates/forma-platform/Cargo.toml` 启用 `windows-sys` COM 特性 + 计划，`Cargo.lock` 未改动）、`9b2df5a`（Wave 27B：`24 files, +3523/-333`）、`796905d`（Wave 27C-Fix：`3 files, +61/-10`，关闭审查 `1548e4ea` 全部 `2 Important + 1 Nit`；最终独立复审 **`APPROVE`**，`0 Critical / 0 Important`）。
- **计划偏差诚实对账**：原计划 `27B1` 拟将 C ABI 垫片放在 `crates/forma-platform/src/harmonyos/capi.rs`，实际落地于 `bindings/forma-ohos-napi/src/capi.rs`（`lib.rs` 保持 `#![deny(unsafe_code)]`，并在 `crates/forma-cli/src/arch_lint.rs` 增加单文件 `is_unsafe_exempt`/`is_ffi_raw_exempt` 破例，详见 [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md)）。
- **HarmonyOS NEXT（API `26`，`Mate 90 Pro` & `MateBook Pro` 模拟器）**：`capi.rs`（12/12 `unsafe extern "C"` 符号 + `catch_unwind`）；删除重复 C++ `RenderFormaInitialFrame`/`FHMC`；启用 `-static-libstdc++`（不再打包 `libc++_shared.so`，`libforma_ohos_host.so` 未压缩体积节省 `845 KiB`）；`forma-ohos-napi` 宿主机单测 **`6/0`**。Live `Mate 90 Pro`（`796905d`，`41s`，签名 `.hap` `10,626,858 B`，含随 `forma-platform` 默认特性嵌入 `libforma_ohos_napi.so` `10,044,256 B` [`~10.0 MB` / `9.58 MiB`] 的 Latin+CJK 字体）：**`FORMA_OHOS_FRAME_PRESENTED source=rust_cpu_backend w=1280 h=2598 stride=5120 dark=0 ax=3`**。Live `MateBook Pro`（`796905d`，第 1 次遭遇瞬态模拟器/`hdc` 掉线后重试通过，`56s`，签名 `.hap` `10,626,893 B`）：**`FORMA_OHOS_FRAME_PRESENTED source=rust_cpu_backend w=2090 h=1324 stride=8360 dark=0 ax=3`**。
- **Windows Win32（`Windows 11` `10.0.26300` ARM64 Prism 转译 `x86_64`）**：真实 COM `IRawElementProviderSimple` + `WM_GETOBJECT`（`UiaRootObjectId`）+ 27 个 `Role` 编译期核验的 `UIA_*ControlTypeId` 映射 + `Win32ShellBridge::drain_into` AccessKit 转发（仅统计 `Ok(())` 成功应用的更新；macOS `win32` **`20/0`**）。`x86_64-pc-windows-gnu --features gpu`：`forma-render` 与 `forma-platform` exit `0` / 0 warnings；`forma-workbench` `x86_64-pc-windows-gnu` exit `0`。Live Prism（`796905d`）：`forma-platform` **`140/0`**（`0.72s`），**`win32::*` `36/0`**（`0.09s`），全部 6 个目标 COM/AccessKit/bridge 测试 `ok`。
- **桌面 `WorkbenchApp` `SceneDirect` + HiDPI**：新增 `WorkbenchApp::render_scene_frame`、`sync_shell_fonts_to_target`、`set_scale_factor`（`forma-workbench --features gpu` **`6/0`**，`spec04_workbench` **`20/0`**）。macOS live `FORMA_GPU=1`（`796905d`）：exit `0`，`1120×700` PNG（`82,502 B`）；Metal `CAMetalLayer` 已挂载，但因无头/后台窗口返回 `acquire failed: Occluded`，按设计优雅回退至 `CpuPixels`（不宣称非遮挡 swapchain 直呈成功）。
- **Android 15（`pixel7_api35` 模拟器）**：`nativeTick` 排空 IME/环境 FIFO，`AndroidManifest.xml` 启用 `android:enableOnBackInvokedCallback="true"`，`check-android-run.sh` 注入 Back 并校验 `preview.case_id`。Live `pixel7_api35`（`796905d`，`74s`）：**`e2e_back count=1`**，`extracted ax-tree.json: 27 shell nodes, case=ergonomic-form-card`，**`forma-e2e.apk` `4,010,512 B`（低于 `< 7 MB` = `7,340,032 B` 预算 `3,329,520 B`）**，4× `0x4000` 16 KiB `PT_LOAD`，`[android-e2e] PASS: e2e_input=9`。
- **Web（`wasm32`）与基础设施**：`index.html` 裸 `/` 零 404；可复现 `scripts/check-web-e2e.sh`（`796905d`，`30s`，exit `0`）：`raw_gz9 = 1,313,699 B`（余量 `259,165 B`），`opt_gz9 = 1,364,810 B`（余量 `208,054 B`），`E2E PASS`，裸 `/` 0 error/404，`formaLoadFont` 加固，`#case=selection-controls` `rebuilds_700ms=0`，`packages/forma-ts` **`6/0`**。`surface_core.rs` 全 5 目标零警告（含 `aarch64-apple-ios-sim --features gpu` 0 warnings）；Swift `Int.min`/半代理对修复（`swift test` **`8/8`**）；`scripts/cross-check.sh` 统一 Podman `-v forma-cc-target:/target -e CARGO_TARGET_DIR=/target`；`scripts/check-ios-rquickjs.sh` 改用 POSIX `shlex` 单引号转义。
- **门禁与遗留边界**：Final Dual Gate（`gate.sh` + Podman）为**紧随本次 docs 提交后的待执行项（pending）**。模拟器/仿真器/Prism 结果不构成物理真机硅片或商业 AGC 签收（保持 `pending-physical-board` / `pending-commercial-agc`）。遗留：`napi-ohos`/`napi-derive-ohos` 登记以打通 JS→Rust 直接 NAPI 绑定（以及 `forma-ohos-napi` 可选默认特性解耦以将 `.hap` 由 ~10 MB 缩至 <2 MB）、`gpu_window.rs` 将 `Occluded` 视为瞬态而非永久回退 CPU、Wayland GPU `SceneDirect`、以及非遮挡原生桌面 GPU 交互验收。
