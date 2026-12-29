# Wave 25 实施计划：桌面 / Web / 嵌入式能力补齐与 `<1.5 MiB` 收敛

> **基线**: `ccdf7c8`（分支 `feat/wave25-desktop-web-embedded-capabilities`）
> **前置波次**: [Wave 24 计划](2026-12-29-wave-24-8-platform-p0-hemostasis-and-capability-plan.md)
> **硬约束**:
> - 遵循 `AGENTS.md` 四步工作流与 L0–L4 DAG（`ADR-017`、`ADR-018`）
> - 保护 `ADR-025` v1.0 契约冻结（`tests/parity/tests/v1_contract_freeze.rs`）
> - 全仓 `unsafe_code = deny`（仅 `ADR-008`/`011`/`018` 单点受控破例）；库代码零 `unwrap`/`expect`
> - 公共 API 禁裸指针（`pub fn` 零 `*const`/`*mut`）、禁返回借用生命周期（`<'a>`）
> - 根 `Cargo.lock` 中 `uniffi == 0`；`AGENTS.md <= 3000` 字符；禁在受跟踪文件写入个人绝对路径
> - 独立子工作区（`bindings/forma-ohos-napi`、`examples/forma-embedded-mcu`、`examples/forma-embedded-rpi`）禁止残留临时 `Cargo.lock`

---

## 阶段结构

```mermaid
flowchart LR
    W25A["25A: 分支/计划/清单解耦/wgpu dx12 评估"]
    W25B1["25B1: Web <1.5 MiB + FuicWebHost + forma-ts"]
    W25B2["25B2: Wayland SSD/HiDPI/VSync + Workbench 启动"]
    W25B3["25B3: macOS VoiceOver 层级 + 脏帧循环"]
    W25B4["25B4: Win32 SceneDirect/主题/菜单/ShellBridge"]
    W25B5["25B5: Embedded RPi '备'/HMI 包/条带流 + OHOS 有界队列"]
    W25C["25C: 独立复审 + 双平台门禁 + 证据收敛"]

    W25A --> W25B1 & W25B2 & W25B3 & W25B4 & W25B5
    W25B1 & W25B2 & W25B3 & W25B4 & W25B5 --> W25C
```

---

## Wave 25A：清单与特性解耦（当前阶段）

### 交付清单
1. 从 `ccdf7c8` 创建分支 `feat/wave25-desktop-web-embedded-capabilities`。
2. 编写本实施计划文档，锁定 `25B1–25B5` 严格互斥文件所有权矩阵与验收指标。
3. 解耦 `examples/forma-workbench/Cargo.toml`：
   - 对 `forma-platform`、`forma-runtime`、`forma-rust-dsl`、`forma-text` 设置 `default-features = false`。
   - 暴露特性：`default = ["ts", "cpu", "cjk-segmentation", "embedded-latin-font", "embedded-cjk-font"]`、`cpu`、`gpu`、`ts`、`gtk`、`linux-wayland`、`cjk-segmentation`、`embedded-latin-font`、`embedded-cjk-font`。
4. 更新 `examples/forma-shell-web-demo/Cargo.toml`：
   - `forma-platform` 开启 `default-features = false, features = ["cpu"]`（复用既有 `forma-render` 依赖，零新增 crate，解锁 `FuicWebHost` CPU 渲染）。
   - `forma-workbench` 设置 `default-features = false, features = ["embedded-latin-font"]`，确认 `cjk-segmentation`、`embedded-cjk-font`、`parley/complex-scripts` 全关。
5. 更新 `crates/forma-platform/Cargo.toml`：
   - Linux `wayland-protocols` 增加 `"unstable"`（`features = ["client", "unstable"]`），提供 `zxdg_decoration_manager_v1`（零新增 crate）。
   - Windows `windows-sys` 增加 `"Win32_System_Registry"`，供 `AppsUseLightTheme` 读取（零新增 crate）。
   - 核验 `objc2-app-kit 0.3.2` 既有特性（`NSAccessibility`、`NSAccessibilityConstants`、`NSAccessibilityProtocols`、`NSAccessibilityElement`）已完整覆盖 `NSAccessibilityPostNotification`、`accessibilityParent`、`accessibilityEnabled`、`accessibilityFocused`、`accessibilitySelected`、`accessibilityValue`、`accessibilityIdentifier`，无需新增特性或 crate。
6. 评估 `crates/forma-render/Cargo.toml` 的 `wgpu` `"dx12"` 特性：
   - 经 `ustc` 镜像解析仅新增 1 个传递 crate：`range-alloc 0.1.5`（`MIT OR Apache-2.0`，仅 `cfg(windows)`）；既有 `bit-set`（`Apache-2.0 OR MIT`）、`once_cell`（`MIT OR Apache-2.0`）、`windows-core`（`MIT OR Apache-2.0`）、`windows`（`MIT OR Apache-2.0`）已在 `Cargo.lock` 中且均为宽松许可。
   - `uniffi` 计数保持 `0`。
   - 已登记至 [`docs/design/DEPENDENCY-REGISTRY.md`](../../design/DEPENDENCY-REGISTRY.md) 并同步 Podman `forma-cc-registry` 缓存，验证 `x86_64-pc-windows-gnu` 与 Podman Linux 双绿。
7. 更新 `examples/forma-embedded-rpi/Cargo.toml`：新增 `forma-design = { path = "../../crates/forma-design", default-features = false }`，验证 `--offline` 并清理独立工作区临时 `Cargo.lock`。

---

## Wave 25B：严格互斥文件所有权矩阵（并行执行）

| Worker | 独占文件所有权（严禁跨界） | 核心交付任务 | 验收指标 |
| --- | --- | --- | --- |
| **25B1** | `crates/forma-platform/src/web/*`、`examples/forma-shell-web-demo/src/*`、`packages/forma-ts/*` | ① 收敛 `wasm32` 包体积（关闭 CJK 词典与内嵌 CJK 字体路径，接通按需动态字体策略与 `web-sys/Performance` 单调时钟）；② 补齐 `FuicWebHost` `CpuBackend` 渲染、输入、`check_write_guard` 与 `requestApproval` 并清零未消费旁路队列；③ 为 `packages/forma-ts` 补充/修复 `npm test` | `examples/forma-shell-web-demo`（`wasm-opt -Oz` + `gzip -9`）**`< 1.5 MiB`**；`packages/forma-ts` `npm test` 全绿；`cargo tree` 确认 `cjk-segmentation`/`embedded-cjk-font`/`parley/complex-scripts` 关闭 |
| **25B2** | `crates/forma-platform/src/linux/wayland/*`、`crates/forma-platform/src/linux/surface.rs`、`crates/forma-platform/src/linux/keymap.rs`、`examples/forma-workbench/src/main.rs` | ① 接入 `zxdg_decoration_manager_v1` SSD 协商与 CSD 回退；② 支持 HiDPI 缩放与 VSync 帧回调驱动；③ 将 `WaylandWindowSurface` 接入 `forma-workbench` 原生启动路径（GTK4 保留为维护冻结） | Podman Linux `cargo check/test -p forma-platform --features linux-wayland` 及 `forma-workbench --features linux-wayland` 全绿；Wayland SSD/HiDPI/VSync 与 workbench 启动单测/冒烟通过 |
| **25B3** | `crates/forma-platform/src/macos/*` | ① 补齐 VoiceOver 层级（`accessibilityParent`、`accessibilityEnabled`、`accessibilityFocused`、`accessibilitySelected`、`accessibilityValue`、`accessibilityIdentifier` 与 `NSAccessibilityPostNotification`）；② 收敛脏帧刷新循环与 `MacShellBridge::drain_into` 生命周期消费 | `cargo test -p forma-platform` macOS VoiceOver 层级、通知触发与脏帧循环单测全绿 |
| **25B4** | `crates/forma-render/src/gpu_window.rs`、`crates/forma-platform/src/win32/*` | ① 打通 `Win32Hwnd` `wgpu` DX12 真实 `SceneDirect` 表面创建路径；② 通过 `Win32_System_Registry` 读取 `AppsUseLightTheme` 接入深浅主题；③ 补齐原生菜单与 `Win32ShellBridge` 消费边界 | `cargo check -p forma-render --target x86_64-pc-windows-gnu --features gpu` 与 `forma-platform --target x86_64-pc-windows-gnu` 零警告通过；宿主/Win32 单测覆盖 `SceneDirect`、主题、菜单与 `Win32ShellBridge` |
| **25B5** | `examples/forma-embedded-rpi/src/*`、`crates/forma-platform/src/linux/fbdev.rs`、`crates/forma-platform/src/harmonyos/surface.rs`、`crates/forma-design/src/*`（仅在 `no_std` 修复需要时） | ① 为 `forma-embedded-rpi` 补齐 `'备'` 字形并接入 `forma_design::embedded_hmi_pack()`；② 实现直连条带流式渲染（减少全屏中转缓冲）；③ 为 `HarmonyosSurface` 所有内部事件/命令队列补齐有界上限与溢出保护；④ 验证 `forma-design --no-default-features --lib` | `forma-embedded-rpi` 渲染包含 `'备'`、消费 `embedded_hmi_pack()` 并走条带直推；`cargo test -p forma-design --no-default-features --lib` 全绿；`HarmonyosSurface` 有界队列单测全绿（物理树莓派签收保持 `pending-physical-board`） |

---

## Wave 25C：独立审查、验证门禁与收尾

### 门禁清单
1. **格式与静态检查**：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets --all-features -- -D warnings`
2. **工作区与契约测试**：`cargo test --workspace`（含 `tests/parity/tests/v1_contract_freeze.rs`）、`cargo test -p forma-design --no-default-features --lib`
3. **架构与预算门禁**：`cargo run -q -p forma-cli -- arch-lint`、`cargo run -q -p forma-cli -- codegen-ir --check`、`test $(wc -m < AGENTS.md) -le 3000`、`grep -c 'name = "uniffi"' Cargo.lock` == `0`
4. **跨端与渲染构建**：
   - `cargo build -p forma-kernel --no-default-features`
   - `cargo check -p forma-render --features gpu` / `cargo test -p forma-render --features gpu`
   - `cargo check -p forma-render --target x86_64-pc-windows-gnu --features gpu`
   - `cargo build -p forma-platform --target wasm32-unknown-unknown`
   - `cargo check -p forma-shell-web-demo --target wasm32-unknown-unknown` + `wasm-opt -Oz` + `gzip -9`（目标 **`< 1.5 MiB`**）
   - `packages/forma-ts`：`npm test`
   - `examples/forma-embedded-rpi`：离线检查并确认无残留 `Cargo.lock`
5. **Podman Linux 双跑（`docker.io/library/rust:1.99-trixie`，`bash -c`，`-j 1`）**：
   - `cargo check --offline -j 1 -p forma-platform --features linux-wayland,fbdev`
   - `cargo check --offline -j 1 -p forma-workbench --features linux-wayland`
   - `cargo check --offline -j 1 --workspace`（及 `25C` 全量 `fmt`/`clippy`/`test`）

### 诚实边界
- 桌面/Web/Podman 测试不替代物理树莓派、Windows 11 独显 DX12 真机或商业 AGC 签名（`pending-physical-board` / `pending-commercial-agc`）。
- 独立子工作区（`bindings/forma-ohos-napi`、`examples/forma-embedded-mcu`、`examples/forma-embedded-rpi`）构建后必须删除临时 `Cargo.lock`。
