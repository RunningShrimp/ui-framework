# Wave 28 实施计划：GPU 瞬态恢复、桌面 IME/UIA/Wayland 实装与 HarmonyOS 瘦身

> **基线**: `4c8fc1e`（自 `feat/wave27-eight-platform-convergence-and-polish` 切出分支 `feat/wave28-gpu-resilience-ime-and-ohos-slim`）
> **状态**: Wave 28A–28C 实施与顺序 Live 验证完成（独立复审 **`APPROVE`**，`0 Critical / 0 Important`；Final Dual Gate 待本 docs 提交后立即执行）。
> **前置波次**: [Wave 27 计划](2026-12-30-wave-27-eight-platform-convergence-and-polish.md)
> **关联规范**: [SPEC-V3-03](../../sdd/v3/SPEC-V3-03-HARMONYOS-NEXT-NATIVE-AND-MULTILANG-API.md) · [ADR-008](../../adr/ADR-008-native-window-backend-and-unsafe-boundary.md) · [ADR-011](../../adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md)

---

## 硬约束（Hard Invariants）

- **零新增外部依赖**：严禁修改根 `Cargo.toml` / `Cargo.lock`；`git diff Cargo.lock` 必须为空；根 `Cargo.lock` 中 `uniffi == 0`。
- **架构与契约冻结**：严格遵守 `ADR-018`（L0–L4 DAG，11 个核心 crate，零跨层违例）与 `ADR-025`（`tests/parity/tests/v1_contract_freeze.rs` `8/8`）。
- **内存与 Panic 安全**：全仓 `unsafe_code = deny`（仅 `ADR-008`/`011`/`018` 受控 FFI 单点破例）；库生产代码零 `unwrap`/`expect`；错误统一 `forma_kernel::FormaError`。
- **扁平公共 API**：严禁非 `unsafe` 的 `pub fn` 裸指针参数或返回（`*const`/`*mut`）；公共 API 零借用生命周期返回（`<'a>`）。
- **仓库卫生**：`AGENTS.md <= 3000` 字符（本波次不改）；受跟踪文件严禁写入个人宿主绝对路径；独立子工作区测试后立即清理临时 `Cargo.lock`。
- **诚实证据口径**：模拟器、转译层与无头验证不得替代物理真机硅片或商业 AGC 签收（保持 `pending-physical-board` / `pending-commercial-agc`）。

---

## 阶段结构

```mermaid
flowchart LR
    W28A["28A: 分支/计划/特性瘦身/macos_ime 脚手架"]
    W28B1["28B1: GPU 瞬态 Occluded/Timeout 恢复"]
    W28B2["28B2: macOS NSTextInputClient CJK IME"]
    W28B3["28B3: Wayland wl_output 热插拔 + zwp_text_input_v3"]
    W28B4["28B4: Win32 UIA 多窗同步 / BSTR NUL / HWND 实测"]
    W28B5["28B5: HarmonyOS slim .hap / C++ 锁收口 / 体积报告"]
    W28C["28C: 集成审查 + 顺序 Live 站 + 文档对账 + 双门禁"]

    W28A --> W28B1 & W28B2 & W28B3 & W28B4 & W28B5
    W28B1 & W28B2 & W28B3 & W28B4 & W28B5 --> W28C
```

---

## Wave 28A：分支、特性瘦身与 `macos_ime` 测试脚手架

1. **分支切出**：自 `4c8fc1e` 切出 `feat/wave28-gpu-resilience-ime-and-ohos-slim`。
2. **本计划文档**：新增 `docs/superpowers/plans/2026-12-30-wave-28-gpu-resilience-ime-and-ohos-slim.md`。
3. **`bindings/forma-ohos-napi/Cargo.toml`**：
   - `forma-platform` 改为 `default-features = false, features = ["cpu"]`，断开默认内嵌 Latin/CJK 字体与分词词典（避免 `.hap` 默认膨胀至 ~10 MB）。
   - 保留 `default = []` 与 `ohos-napi = []`，新增显式可选特性：`embedded-latin-font`、`embedded-cjk-font`、`cjk-segmentation`（均透传至 `forma-runtime/*`）。
4. **`apps/forma-hmi-twin/Cargo.toml`**：
   - `forma-platform` 改为 `default-features = false, features = ["cpu"]`，保持 `console` 与 `device` 特性定义不变，避免 `device` 路径被默认特性意外带入大字体资产。
5. **`crates/forma-platform/Cargo.toml` + `crates/forma-platform/tests/macos_ime.rs`**：
   - 在 `backdrop` 测试项后新增 `[[test]] name = "macos_ime" harness = false`。
   - 新增最小可编译占位 `crates/forma-platform/tests/macos_ime.rs`（主线程 AppKit IME 集成测试，在 `28B2` 中填充）。

---

## Wave 28B：严格互斥并行矩阵（`28B1–28B5`，零文件重叠）

| Worker | 独占文件所有权（严禁跨界） | 核心交付范围 | 关键约束与验收 |
| --- | --- | --- | --- |
| **28B1** | `crates/forma-render/src/gpu_window.rs`、`examples/forma-workbench/src/main.rs` | GPU 瞬态 `Occluded` / `Timeout` 弹性恢复：避免单次瞬态 acquire 失败永久降级回 CPU；工作台按帧结果准确切换/重试并在恢复后重新走 `SceneDirect` | 零新增外依；单测覆盖 `Occluded`/`Timeout` 瞬态重试与硬错误回退边界 |
| **28B2** | `crates/forma-platform/src/macos/ffi.rs`、`crates/forma-platform/src/macos/surface.rs`、`crates/forma-platform/tests/macos_ime.rs` | macOS `NSTextInputClient` CJK IME 完整挂载（marked/commit/cancel、选区与候选框坐标），补齐主线程 `macos_ime` 集成测试 | 受控 FFI `unsafe` 单点；零 `unwrap`/`expect`；`cargo test -p forma-platform --test macos_ime` 通过 |
| **28B3** | `crates/forma-platform/src/linux/wayland/{mod.rs,state.rs,wire.rs,tests.rs}` | Linux Wayland 热插拔 `wl_output`（scale/几何变更动态追踪）与 `zwp_text_input_v3` IME 协议绑定与状态机 | 严格零 `unsafe`；Wayland 单测全绿，供 `28C` Ubuntu 26.04 ARM64 `wayland-0` 实跑 |
| **28B4** | `crates/forma-platform/src/win32/{ffi.rs,surface.rs}` | Win32 UIA 多窗口同步、BSTR 内嵌 NUL 卫生处理，以及真实 HWND `WM_GETOBJECT` 派发测试 | 零 `unwrap`/`expect`；`x86_64-pc-windows-gnu --features gpu` 零警告，供 `28C` Windows 11 Prism 实跑 |
| **28B5** | `bindings/forma-ohos-napi/src/{lib.rs,capi.rs}`、`examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp`、`scripts/build-ohos-host.sh` | HarmonyOS slim `.hap` 运行时验证、C++ 锁粒度与异常/生命周期收口、构建脚本体积分解报告 | `lib.rs` 零 `unsafe`；`capi.rs` 保持受控单点 FFI；临时 `Cargo.lock` 清理干净 |

> **共享禁区**：`28B1–28B5` 均不得修改 `AGENTS.md`、根 `Cargo.toml`/`Cargo.lock`、`crates/forma-platform/Cargo.toml`、`bindings/forma-ohos-napi/Cargo.toml`、`apps/forma-hmi-twin/Cargo.toml` 及 `tests/parity/tests/v1_contract_freeze.rs`。

---

## Wave 28C：集成、复审、顺序 Live 站与最终双门禁

1. **集成与提交**：合并 `28B1–28B5` 改动，核验零文件冲突、零未跟踪临时产物、零个人路径。
2. **独立只读复审循环**：独立审查达到 **`APPROVE`**（0 Critical / 0 Important）。
3. **顺序 Live 验证站（避免并发争用模拟器/宿主机资源）**：
   - **Station 1 — macOS GPU + IME + Web E2E**：macOS 原生 GPU 恢复验证、`cargo test -p forma-platform --test macos_ime`、`scripts/check-web-e2e.sh`。
   - **Station 2 — Ubuntu 26.04 ARM64 Live `wayland-0`**：真实 Wayland 会话验证 `wl_output` 热插拔与 `zwp_text_input_v3` 路径。
   - **Station 3 — Windows 11 Prism Live UIA `WM_GETOBJECT`**：验证多窗 UIA 同步、BSTR NUL 处理与真实 HWND `WM_GETOBJECT` 测试。
   - **Station 4 — HarmonyOS `Mate 90 Pro` + `MateBook Pro` slim `.hap`**：实测瘦身 `.hap` 体积报告与真渲染帧日志，结束后优雅停止模拟器。
4. **文档对账**：回填实测数据、体积变化与任何计划偏差（诚实标注 `pending-physical-board` / `pending-commercial-agc`）。
5. **最终验收复审**：独立复审确认代码与文档证据链一致。
6. **最终双门禁（Final Dual Gates）**：
   - macOS 全量门禁：`gate.sh`（fmt、clippy `-D warnings`、workspace test 含 `v1_contract_freeze` `8/8`、`arch-lint`、`codegen-ir --check`、`AGENTS.md` 预算、`Cargo.lock` 校验）。
   - 6 个独立子工作区验证（并确认无遗留临时 `Cargo.lock`）。
   - Podman Linux 统一 `/target` 交叉门禁。

---

## 执行与实测验证汇总（Execution & Verification Summary）

- **提交链路**：`2ff2073`（Wave 28A：`5 files, +94/-2`）、`5d36180`（Wave 28B：`15 files, +2064/-112`）、`6c03391`（Wave 28B-Fix：`4 files, +68/-3`；独立复审闭环：`REQUEST_CHANGES` → `6c03391` → **`APPROVE`**，`0 Critical / 0 Important`）。
- **macOS（AppKit / Metal）**：挂载 `FormaContentView`（`NSView` 子类，遵循 `NSTextInputClient` 11 个必需方法）；`tests/macos_ime.rs` 零 `unsafe`（`ADR-008` 破例的安全 `#[doc(hidden)] ime_probe_*` 包装并由 `ime_probe_conforms_to_client` 断言守卫）；非组合态 `Cmd`/`Ctrl`/`Space` 绕过 IME；空提交转为取消而非发射 `""`；`actual_range` 写入 `NSNotFound`；`gpu_window.rs` 瞬态 `Occluded`/`Timeout` 跳帧与 `forma-workbench` `supports_scene_direct()` 门控。Live：`macos_ime` **`1/1`**、`backdrop` **`2/2`**、`forma-platform --lib` **`166/0`**；`FORMA_GPU=1` Metal 冒烟（`1120×700` PNG `82,502 B`，exit `0`）——**无 `falling back to PresentFrame::CpuPixels`**。
- **Web（`wasm32`）**：`scripts/check-web-e2e.sh` **PASS**（`32s`），`raw = 3,696,935 B` / **`raw_gz9 = 1,313,699 B`**（余量 `259,165 B`），`opt = 3,280,046 B` / **`opt_gz9 = 1,364,810 B`**（余量 `208,054 B`），裸 `/` 0 console/page/HTTP>=400 错误，`E2E PASS`，`packages/forma-ts` **`6/0`**。
- **Linux Wayland**：零 `unsafe` 动态 `wl_output` 热插拔（`wl_registry` `Global`/`GlobalRemove` + `unregister_output` 缩放重算）+ 可选 `zwp_text_input_v3` 双缓冲 IME（commit-before-preedit 顺序、陈旧 `Leave` 守卫、`destroy_window` 取消事件转发、`Drop` 顺序）。Live Parallels `Ubuntu 26.04 ARM64` `wayland-0`：`forma-platform --features linux-wayland,fbdev` **`132/0`**（含 live compositor SHM roundtrip 与 3 项新增热插拔/IME 测试），`forma-workbench --features linux-wayland` exit `0`（`1120×700` PNG `76,099 B`）。
- **Windows 11（ARM64 Prism `x86_64` 转译）**：多窗口 UIA 快照同步（`apply_accesskit` 更新全部已开 HWND，仅在焦点目标触发一次 `UIA_AutomationFocusChangedEventId`；`open()` 以 `AxUpdateDelta::default()` 同步既有 AX 状态）、`wide_no_embedded_nul` BSTR 卫生处理与真实 live HWND `SendMessageW(WM_GETOBJECT, 0, UiaRootObjectId)` 测试。Live Parallels `Windows 11` Prism：`forma-platform --lib` **`145/0`**、**`win32::*` `38/0`**（`set_variant_bstr_strips_embedded_nul ... ok`、`live_hwnd_wm_getobject_returns_uia_provider_and_syncs_all_windows ... ok`，零警告）。
- **HarmonyOS NEXT（`Mate 90 Pro` Mobile & `MateBook Pro` PC `2in1` 模拟器）**：`bindings/forma-ohos-napi/Cargo.toml` 切换 `forma-platform` 为 `default-features = false, features = ["cpu"]`（`embedded-latin-font`/`embedded-cjk-font`/`cjk-segmentation` 改为 opt-in），`apps/forma-hmi-twin/Cargo.toml` 同步解耦（`console` **`12/0`**、`device` **`14/0`**）。Slim `forma-ohos-napi` 单测 **`7/0`**（零内嵌字体校验浅/深色 RGBA 帧，`distinct_colors >= 4`、`ax_count == 3`）；C++ `EnsureSessionCreatedLocked` / `OnSurfaceChangedCB` 单锁原子提交窗口、尺寸与 session（`clang++ -Wall -Wextra -Werror` exit `0`）。Live（`OHOS_SLIM_SIZE`）：stripped `libforma_ohos_napi.so` **`4,479,488 B`**（较 Wave 27 `10,044,256 B` 缩减 **`5,564,768 B` / `-55.40%`**，`DT_NEEDED` 仅 `[libc.so]`），`libforma_ohos_host.so` **`423,072 B`**（零 `libc++_shared.so`），`entry-unsigned.hap` **`4,914,683 B`**（`entry-signed.hap`：`Mate 90 Pro` **`5,006,154 B`** / `MateBook Pro` **`5,006,135 B`**）。双端 live Hilog `FORMA_OHOS_FRAME_PRESENTED source=rust_cpu_backend ... ax=3`：**`Mate 90 Pro`（`1280×2598`，`44s`，exit `0`）**、**`MateBook Pro`（`2090×1324`，`39s`，exit `0`）**。**诚实说明**：初期 `< 3 MB` 瘦身目标尚未达成（实测 `.so` `4,479,488 B` / unsigned `.hap` `4,914,683 B`，后续继续专项压缩）。
- **遗留非阻塞审查 Nit**：macOS `MAC_IME_DEFAULT_RECT` 泄漏 / thread-local ID 作用域 / `Option+Space`；Wayland 迟到 `wl_output.scale` 幽灵条目；GPU `PresentOutcome` 跳帧可观测性；Win32 共享 `Win32HostAxState`。
- **门禁与真实口径**：Final Dual Gate（`gate.sh` + Podman Linux）将于本次 docs 提交后立即执行（pending）。模拟器、虚拟机与 Prism 转译结果**不构成**物理硬件或商业 AGC 签收（保持 `pending-physical-board` / `pending-commercial-agc`）。
