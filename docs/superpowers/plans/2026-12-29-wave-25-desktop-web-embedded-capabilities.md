# Wave 25 实施计划：桌面 / Web / 嵌入式能力补齐与 `<1.5 MiB` 收敛

> **基线**: `ccdf7c8`（分支 `feat/wave25-desktop-web-embedded-capabilities`，交付提交 `5edc207` / `c4819a3` / `4dfc5d1`，最终独立复审 **`APPROVE`**）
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

## Wave 25A：清单与特性解耦（已完成：`5edc207`，`8 files, +133/-11`）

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

## Wave 25B：严格互斥文件所有权矩阵（已完成：`c4819a3`，`29 files, +5570/-929`）

| Worker | 独占文件所有权（严禁跨界） | 核心交付任务 | 验收指标 |
| --- | --- | --- | --- |
| **25B1** | `crates/forma-platform/src/web/*`、`examples/forma-shell-web-demo/src/*`、`packages/forma-ts/*` | ① 收敛 `wasm32` 包体积（关闭 CJK 词典与内嵌 CJK 字体路径，接通按需动态字体策略与 `web-sys/Performance` 单调时钟）；② 补齐 `FuicWebHost` `CpuBackend` 渲染、输入、`check_write_guard` 与 `requestApproval` 并清零未消费旁路队列；③ 为 `packages/forma-ts` 补充/修复 `npm test` | `examples/forma-shell-web-demo`（`wasm-opt -Oz` + `gzip -9`）**`< 1.5 MiB`**；`packages/forma-ts` `npm test` 全绿；`cargo tree` 确认 `cjk-segmentation`/`embedded-cjk-font`/`parley/complex-scripts` 关闭 |
| **25B2** | `crates/forma-platform/src/linux/wayland/*`、`crates/forma-platform/src/linux/surface.rs`、`crates/forma-platform/src/linux/keymap.rs`、`examples/forma-workbench/src/main.rs` | ① 接入 `zxdg_decoration_manager_v1` SSD 协商与 CSD 回退；② 支持 HiDPI 缩放与 VSync 帧回调驱动；③ 将 `WaylandWindowSurface` 接入 `forma-workbench` 原生启动路径（GTK4 保留为维护冻结） | Podman Linux `cargo check/test -p forma-platform --features linux-wayland` 及 `forma-workbench --features linux-wayland` 全绿；Wayland SSD/HiDPI/VSync 与 workbench 启动单测/冒烟通过 |
| **25B3** | `crates/forma-platform/src/macos/*` | ① 补齐 VoiceOver 层级（`accessibilityParent`、`accessibilityEnabled`、`accessibilityFocused`、`accessibilitySelected`、`accessibilityValue`、`accessibilityIdentifier` 与 `NSAccessibilityPostNotification`）；② 收敛脏帧刷新循环与 `MacShellBridge::drain_into` 生命周期消费 | `cargo test -p forma-platform` macOS VoiceOver 层级、通知触发与脏帧循环单测全绿 |
| **25B4** | `crates/forma-render/src/gpu_window.rs`、`crates/forma-platform/src/win32/*` | ① 打通 `Win32Hwnd` `wgpu` DX12 真实 `SceneDirect` 表面创建路径；② 通过 `Win32_System_Registry` 读取 `AppsUseLightTheme` 接入深浅主题；③ 补齐原生菜单与 `Win32ShellBridge` 消费边界 | `cargo check -p forma-render --target x86_64-pc-windows-gnu --features gpu` 与 `forma-platform --target x86_64-pc-windows-gnu` 零警告通过；宿主/Win32 单测覆盖 `SceneDirect`、主题、菜单与 `Win32ShellBridge` |
| **25B5** | `examples/forma-embedded-rpi/src/*`、`crates/forma-platform/src/linux/fbdev.rs`、`crates/forma-platform/src/harmonyos/surface.rs`、`crates/forma-design/src/*`（仅在 `no_std` 修复需要时） | ① 为 `forma-embedded-rpi` 补齐 `'备'` 字形并接入 `forma_design::embedded_hmi_pack()`；② 实现直连条带流式渲染（减少全屏中转缓冲）；③ 为 `HarmonyosSurface` 所有内部事件/命令队列补齐有界上限与溢出保护；④ 验证 `forma-design --no-default-features --lib` | `forma-embedded-rpi` 渲染包含 `'备'`、消费 `embedded_hmi_pack()` 并走条带直推；`cargo test -p forma-design --no-default-features --lib` 全绿；`HarmonyosSurface` 有界队列单测全绿（物理树莓派签收保持 `pending-physical-board`） |

---

## Wave 25C：独立审查、实测结果与收尾（`4dfc5d1`，`14 files, +571/-69`）

### 独立审查闭环
- 首轮独立审查 `dc0f5110` 报出 `2 Critical + 6 Important + Nits`。
- `4dfc5d1`（Wave 25C-Fix）逐项关闭全部问题并完成 Web `<1.5 MiB` 收敛。
- 最终独立复审结论：**`APPROVE`**（`0 Critical, 0 Important`）；根 `Cargo.lock` 中 `uniffi == 0`。

### `4dfc5d1` 实测汇总

| 领域 | 实际交付与验证结论 | 关键数据 / 诚实边界 |
| --- | --- | --- |
| **Web (`wasm32`)** | 解耦 `cjk-segmentation`、`embedded-cjk-font`、`parley/complex-scripts`，且在 `forma-shell-web-demo` 关闭默认 `embedded-latin-font`（保留 opt-in feature）；补齐 `FuicWebHost`（`CpuBackend::render_rgba()`、`register_font_data`、`dispatch_pointer`/`dispatch_key` 及 5 个 `#[wasm_bindgen]` 导出）；`TextEngine::register_font_data` 驱逐 `ShapeCache` 并注册通用/Hani 回退 | `release-small`：`rustc_wasm` `4,693,737 B`（`gz9 = 1,536,066 B`）、`raw_bindgen` `3,696,922 B`（**`gz9 = 1,313,706 B` / `1.25 MiB`**，低于 `1.5 MiB` 约 `259,158 B` / `253.1 KiB`，较 Wave 24 `5,863,273 B` [`5.59 MiB`] 下降 **`77.6%`**）、`opt_oz`（`wasm-opt -Oz`, binaryen 134）`3,280,033 B`（**`gz9 = 1,364,815 B` / `1.30 MiB`**，低于 `1.5 MiB` 约 `208,049 B` / `203.2 KiB`）；Chrome CDP `tests/e2e/e2e.mjs` **`E2E PASS`**（`console.error=0 pageerror=0`, `full=5 partial=0 skipped=10`, `wb:theme dark -> high-contrast`, dynamic local font `true`, cross-origin/`data:` rejected `false`, `#case=selection-controls` canonicalized `+42 ticks / 0 rebuilds / +42 skipped`）；`forma-text` **`33/0`**（default 与 `--no-default-features`）；`packages/forma-ts` `npm test` **`6/0 PASS`**（零 npm 依赖，`node --test`） |
| **Linux 桌面 Wayland（`Ubuntu 26.04 ARM64`, `wayland-0` GNOME Shell）** | 零 `unsafe` SSD 协商（`zxdg_decoration_manager_v1`）、HiDPI `wl_output` 缩放（在 `commit_shm_frame` 内以 `is_multiple_of` + 曼哈顿距离对齐）、`wl_surface.frame` VSync 节拍（100 ms 超时回退，无僵尸 `frame_pacers`）、`forma-workbench --features linux-wayland` 宿端启动入口与统一 `HostLoopState` | `forma-platform --features linux-wayland,fbdev --lib` **`114/0`**（含 `wayland_live_compositor_shm_roundtrip_when_display_available ... ok`）；live `forma-workbench --features linux-wayland` exit `0`，输出 `1120x700` RGBA PNG（`76,099 B`），**debug 构建**峰值 RSS `182,156 kB`（`~177.9 MiB`，非 release 单窗口 RSS）；延后项：零 `unsafe` 规则阻塞 Wayland GPU `SceneDirect`（`GpuWindowBackend::attach` 为 `unsafe fn` 且纯 Rust `wayland-backend` 不暴露 `display_ptr`/`as_ptr`），`WorkbenchApp` 尚缺 `RecordedSceneFrame` 与 `set_scale_factor` 访问器 |
| **macOS** | VoiceOver 层级（`accessibilityParent` 经主线程 `Weak` 析构探针验证为弱引用/零循环引用，`accessibilityEnabled`/`Focused`/`Selected`/`Value`/`Identifier`，`Role::Tab` 省略 `"0"`/`"1"`，`NSAccessibilityLayoutChangedNotification` 与 `NSAccessibilityFocusedUIElementChangedNotification`，销毁时清空子节点）；Retina 实时缩小曼哈顿距离修复（`image_size_points`）；实现 `MacShellBridge::sync_window_chrome` 并接线 `drain_into`（`is_dark_mode()` / `read_accessibility_snapshot()`）；`forma-workbench` live 环境信号排空、脏帧循环与 `FORMA_GPU=1` 显式回退日志 | `macos` **`36/0`**、`--features gpu` **`36/0`** |
| **Windows Win32（`Windows 11` `10.0.26300` ARM64 Prism 转译 `x86_64`）** | 启用 `wgpu/dx12`（新增 `range-alloc v0.1.5`，`MIT OR Apache-2.0`，根 `Cargo.lock` `uniffi == 0`）；`SetStretchBltMode(hdc, COLORONCOLOR)`；真实 OS 偏好（`RegGetValueW` 读取 `AppsUseLightTheme`、`SPI_GETHIGHCONTRAST`、`SPI_GETCLIENTAREAANIMATION`）；安全 `WM_SETTINGCHANGE`（`wparam == 0` 守卫 `lparam`）；原生菜单 `MenuHandle` RAII + `WM_COMMAND`；`Win32ShellBridge`（`OsShellBridge` 对齐）；`SceneDirect` GPU attach（`#[cfg(feature = "gpu")]`）；恢复默认 `clipboard_authorized = true` | 交叉编译 `x86_64-pc-windows-gnu`：`forma-render --features gpu` exit `0`（0 warnings）、`forma-platform --features gpu` exit `0`（0 warnings）；Prism（ARM64 转译 `x86_64`）实跑：`forma-platform` **`120/0`**（`0.93s`），`win32::*` **`27/0`**（含 `win32_surface_new_authorizes_clipboard_and_denies_file_dialog`、6 `bridge`、9 `decode`、12 `surface`） |
| **Embedded Linux RPi & 平台尾项** | 重烘焙 `'备'`（`U+5907`，`200/200` 字形，`missing=0`，Flash `20,222 B`，`+136 B`）；接入 `forma_design::embedded_hmi_pack()`；`DirectBackendSink` 直连条带流式（省 `600 KiB` @ `320x240`、`6.0 MiB` @ `1024x768`）；记录 DRM 双缓冲全视口契约；`forma-design` 修复 `use alloc::format;`；`HarmonyosSurface` 旁路队列 256 FIFO 上限与 `x`/`y`/`delta_x`/`delta_y` `is_finite()` 守卫 | `Ubuntu 26.04 ARM64` 实测：`forma-embedded-rpi` **`9/0`**，`--frames 5 --dump-ppm` `1024x768`（`strips=48`, `evdev=11`, `font_flash=20222B`, debug `sustained_fps=31.40`, `2,359,312 B` P6 PPM）；`forma-design --no-default-features --lib` **`107/0`**；`HarmonyosSurface` macOS **`15/0`**，OHOS 测试编译通过 |

### 门禁清单与当前状态
- **Final dual gate (`gate.sh` + Podman Linux)**：**pending next step** — 将在本文档提交后立即执行，此处不提前宣称未运行命令已通过。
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

### Wave 26 遗留项与诚实边界
- 移动与鸿蒙原生宿主工程：ArkTS `XComponent` + `hvigor`、`MateBook Pro` PC `2in1`、Android Kotlin/JNI `SurfaceView` + live `rquickjs`/UniFFI、iOS SwiftPM/`UIWindowScene`/`XCFramework`/Metal `SceneDirect`。
- 桌面与 Web 尾项：Win32 UIA 实时树、Wayland `SceneDirect` + `WorkbenchApp` `RecordedSceneFrame`/`set_scale_factor`、`examples/forma-shell-web-demo` 可选内嵌字体资源以避免默认 404 控制台告警。
- 虚拟机 / 模拟器 / Prism 转译验证不替代物理树莓派、Windows 11 独显 DX12、桌面或移动端真机硅片签收（`pending-physical-board` / `pending-commercial-agc` 不变）。
- 独立子工作区（`bindings/forma-ohos-napi`、`examples/forma-embedded-mcu`、`examples/forma-embedded-rpi`）构建后必须删除临时 `Cargo.lock`。
