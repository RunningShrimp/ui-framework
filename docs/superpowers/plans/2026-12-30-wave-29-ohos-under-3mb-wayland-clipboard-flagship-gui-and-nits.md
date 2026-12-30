# Wave 29 实施计划：HarmonyOS `< 3 MB` 体积压缩、Wayland 剪贴板、旗舰应用原生 GUI 与审查 Nit 收口

> **基线**: `b503ff3`（自 `feat/wave28-gpu-resilience-ime-and-ohos-slim` 切出分支 `feat/wave29-ohos-under-3mb-wayland-clipboard-flagship-gui-and-nits`）
> **状态**: Wave 29A 进行中（计划文档、`release-small` 构建配置与 `forma-hmi-twin` GUI 依赖清单）。
> **前置波次**: [Wave 28 计划](2026-12-30-wave-28-gpu-resilience-ime-and-ohos-slim.md)
> **关联规范**: [SPEC-V3-03](../../sdd/v3/SPEC-V3-03-HARMONYOS-NEXT-NATIVE-AND-MULTILANG-API.md) · [SPEC-V3-05](../../sdd/v3/SPEC-V3-05-FLAGSHIP-APPS-OSS-RELEASE-AND-V1.md) · [ADR-008](../../adr/ADR-008-native-window-backend-and-unsafe-boundary.md) · [ADR-011](../../adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md)

---

## 硬约束（Hard Invariants）

- **零新增外部依赖**：严禁修改根 `Cargo.toml` / `Cargo.lock`；`git diff b503ff3 -- Cargo.lock` 必须为空；根 `Cargo.lock` 中 `uniffi == 0`。
- **架构与契约冻结**：严格遵守 `ADR-018`（L0–L4 DAG，11 个核心 crate，零跨层违例）与 `ADR-025`（`tests/parity/tests/v1_contract_freeze.rs` `8/8`）。
- **内存与 Panic 安全**：全仓 `unsafe_code = deny`（仅 `ADR-008`/`011`/`018` 受控 FFI 单点破例）；库生产代码零 `unwrap`/`expect`；错误统一 `forma_kernel::FormaError`；`bindings/forma-ohos-napi/Cargo.toml` **禁止**设置 `panic = "abort"`（必须保留默认 `panic = "unwind"` 以维持 `bindings/forma-ohos-napi/src/capi.rs` 的 `std::panic::catch_unwind` ABI 边界防护）。
- **扁平公共 API**：严禁非 `unsafe` 的 `pub fn` 裸指针参数或返回（`*const`/`*mut`）；公共 API 零借用生命周期返回（`<'a>`）。
- **仓库卫生**：`AGENTS.md <= 3000` 字符；受跟踪文件严禁写入个人宿主绝对路径；独立子工作区（`bindings/forma-ohos-napi`、`examples/forma-embedded-mcu`、`examples/forma-embedded-rpi`）测试后立即清理临时 `Cargo.lock`。
- **诚实证据口径**：模拟器、转译层与无头验证不得替代物理真机硅片或商业 AGC 签收（保持 `pending-physical-board` / `pending-commercial-agc`）。

---

## 阶段结构

```mermaid
flowchart LR
    W29A["29A: 分支/计划/release-small/hmi-twin 清单"]
    W29B1["29B1: OHOS release-small + 有限坐标守卫"]
    W29B2["29B2: Wayland wl_data_device_manager 剪贴板 + late-scale Nit"]
    W29B3["29B3: macOS 原子窗口 ID / caret 隔离 / Option+Space"]
    W29B4["29B4: Win32 每窗 UIA has_keyboard_focus 隔离"]
    W29B5["29B5: apps/forma-hmi-twin 原生桌面 --gui"]
    W29C["29C: 集成 + 复审 + 4 顺序 Live 站 + 文档对账 + 最终双门禁"]

    W29A --> W29B1 & W29B2 & W29B3 & W29B4 & W29B5
    W29B1 & W29B2 & W29B3 & W29B4 & W29B5 --> W29C
```

---

## Wave 29A：分支、计划与 Manifest Profile/依赖准备

1. **分支切出**：自 `b503ff3` 切出 `feat/wave29-ohos-under-3mb-wayland-clipboard-flagship-gui-and-nits`。
2. **本计划文档**：新增 `docs/superpowers/plans/2026-12-30-wave-29-ohos-under-3mb-wayland-clipboard-flagship-gui-and-nits.md`。
3. **`bindings/forma-ohos-napi/Cargo.toml`**：
   - 追加体积优先构建配置 `[profile.release-small]`（`inherits = "release"`、`opt-level = "z"`、`lto = "fat"`、`codegen-units = 1`、`strip = "symbols"`）。
   - 保持默认 `panic = "unwind"`，**严禁**添加 `panic = "abort"`，确保 `capi.rs` 的 `catch_unwind` 在 Rust/C 边界持续有效。
4. **`apps/forma-hmi-twin/Cargo.toml`**：
   - 增加已在 `apps/forma-hmi-twin/Cargo.lock` 中锁定的直接路径依赖：`forma-layout = { path = "../../crates/forma-layout" }` 与 `forma-render = { path = "../../crates/forma-render" }`。
   - 在 `[features]` 下新增可选特性 `linux-wayland = ["forma-platform/linux-wayland"]`。
   - 保持 `default = ["console"]`、`device = ["dep:forma-render-embedded"]`、`console = ["forma-runtime/embedded-latin-font", "forma-runtime/embedded-cjk-font"]` 不变。
5. **离线与架构预检**：
   - `cargo test --manifest-path apps/forma-hmi-twin/Cargo.toml --offline`
   - `cargo test --manifest-path apps/forma-hmi-twin/Cargo.toml --no-default-features --features device --offline`
   - Podman Linux `rust:1.99-trixie` 离线 `cargo check -j 1 --offline --manifest-path apps/forma-hmi-twin/Cargo.toml --features linux-wayland`
   - `cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml --offline`（执行后立即删除 `bindings/forma-ohos-napi/Cargo.lock`）
   - `cargo run -q -p forma-cli -- arch-lint`

---

## Wave 29B：严格互斥并行矩阵（`29B1–29B5`，零文件重叠）

| Worker | 独占文件所有权（严禁跨界） | 核心交付范围 | 关键约束与验收 |
| --- | --- | --- | --- |
| **29B1** | `scripts/build-ohos-host.sh`、`bindings/forma-ohos-napi/src/{lib.rs,capi.rs}`、`crates/forma-platform/src/harmonyos/{ffi.rs,surface.rs,ime_a11y.rs}`（按需限定 `harmonyos/`） | 切换构建脚本使用 `--profile release-small` 冲击 `< 3 MB` 瘦身目标（同时输出分项体积与 `DT_NEEDED` 审计，保留 `panic = "unwind"`）；为 HarmonyOS 坐标/尺寸入口补齐有限值（finite）守卫，防止 `NaN`/`Inf` 污染渲染与命中测试 | `lib.rs` 零 `unsafe`；`capi.rs` 保持受控单点 FFI 与 `catch_unwind`；临时 `Cargo.lock` 及时清理；如实记录最终 `.so`/`.hap` 实测字节数 |
| **29B2** | `crates/forma-platform/src/linux/wayland/{mod.rs,state.rs,wire.rs,tests.rs}` | 零 `unsafe` 实装 Wayland `wl_data_device_manager` / `wl_data_device` / `wl_data_source` / `wl_data_offer` 剪贴板读写路径；修复 Wave 28 遗留的迟到 `wl_output.scale` 幽灵条目 Nit（仅更新已注册有效 output） | 严格零 `unsafe`；单测覆盖剪贴板 offer/selection/send/receive 与迟到 `scale` 忽略逻辑，供 `29C` `wayland-0` 实跑 |
| **29B3** | `crates/forma-platform/src/macos/{ffi.rs,surface.rs}`、`crates/forma-platform/tests/macos_ime.rs` | 修复 Wave 28 遗留 macOS Nit：原子化全局窗口 ID 分配（消除 thread-local ID 跨线程碰撞）、caret/marked 矩形按窗口/视图隔离（消除 `MAC_IME_DEFAULT_RECT` 共享泄漏）、以及 `Option+Space` 等非破坏性组合键路由 | 受控 FFI `unsafe` 单点；零 `unwrap`/`expect`；主线程 `macos_ime` 与 `forma-platform --lib` 通过 |
| **29B4** | `crates/forma-platform/src/win32/{ffi.rs,surface.rs}` | 修复 Wave 28 遗留 Win32 Nit：将共享 `Win32HostAxState` 焦点判定收口为按窗口/HWND 隔离的 UIA `has_keyboard_focus`，防止多窗口同时报告键盘焦点 | 零 `unwrap`/`expect`；`x86_64-pc-windows-gnu --features gpu` 零警告，供 `29C` Windows 11 Prism 实跑 |
| **29B5** | `apps/forma-hmi-twin/src/{main.rs,lib.rs,ui_console/**}`（限定 `apps/forma-hmi-twin/src/`，不改 `Cargo.toml`/`Cargo.lock`） | 为旗舰双端应用 `apps/forma-hmi-twin` 接入 `--gui` 原生桌面窗口模式（复用 `forma-layout`、`forma-render` 与 `forma-platform`，保留既有 CLI/headless `console` 与 `device` 路径） | 零新增依赖；零 `unwrap`/`expect`；`console`、`device` 与 Linux `--features linux-wayland` 编译/测试全绿 |

> **共享禁区**：`29B1–29B5` 均不得修改 `AGENTS.md`、根 `Cargo.toml`/`Cargo.lock`、`bindings/forma-ohos-napi/Cargo.toml`、`apps/forma-hmi-twin/Cargo.toml`、`crates/forma-platform/Cargo.toml` 及 `tests/parity/tests/v1_contract_freeze.rs`。

---

## Wave 29C：集成、复审、顺序 Live 站与最终双门禁

1. **集成与提交**：合入 `29B1–29B5` 改动，核验零文件冲突、零残留临时 `Cargo.lock`、零个人路径、`git diff b503ff3 -- Cargo.lock` 为空。
2. **独立只读复审循环**：修复全部 Critical / Important 问题直至 **`APPROVE`**。
3. **4 个顺序 Live 验证站（避免并发争用模拟器/宿主机资源）**：
   - **Station 1 — macOS 原生 + `forma-hmi-twin --gui`**：运行 `cargo test -p forma-platform --test macos_ime`、`forma-platform --lib` 与 `apps/forma-hmi-twin --gui` 冒烟（并复核 `Option+Space`、原子窗口 ID 与 caret 隔离）。
   - **Station 2 — Ubuntu 26.04 ARM64 Live `wayland-0`**：验证 `wl_data_device_manager` 剪贴板 roundtrip、迟到 `wl_output.scale` 修复及 `forma-hmi-twin --features linux-wayland --gui` 冒烟。
   - **Station 3 — Windows 11 Prism Live UIA**：验证多窗 UIA `has_keyboard_focus` 隔离与既有 `WM_GETOBJECT` / BSTR NUL 回归。
   - **Station 4 — HarmonyOS `Mate 90 Pro` + `MateBook Pro` `release-small` `.hap`**：实测 `release-small` 体积分解（目标 `< 3 MB`，如实报告最终 `.so` 与 `.hap` 字节数及 `DT_NEEDED`）与真渲染帧 Hilog，验证后优雅停止模拟器。
4. **文档对账**：回填全部实测字节数、测试计数、计划偏差与遗留非阻塞项（诚实标注 `pending-physical-board` / `pending-commercial-agc`）。
5. **最终验收复审**：独立复审确认代码、测试与文档证据链一致。
6. **最终双门禁（Final Dual Gates）**：
   - macOS 全量门禁：`fmt`、`clippy --workspace --all-targets --all-features -- -D warnings`、`cargo test --workspace`（含 `v1_contract_freeze` `8/8`）、`arch-lint`、`codegen-ir --check`、`AGENTS.md` 预算与根 `Cargo.lock` 校验。
   - 独立子工作区验证（并确保无遗留临时 `Cargo.lock`）。
   - Podman Linux 统一 `/target` 交叉门禁。

---

## 执行与实测验证汇总（待 Wave 29C 回填）

- _Wave 29A 进行中；实测结果将在 Wave 29C 顺序 Live 验证站与双门禁完成后回填。_
