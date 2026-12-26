# Changelog

All notable changes to FormaUI are documented in this file.

## [0.1.0] - 2026-12-27

首个 `v0.1.0` 正式发布版本：完成 `ADR-017` / `ADR-018` 架构收敛，交付统一 8 端自举 Widgetbook（`forma-workbench` v2），并在 8 个目标平台上完成实跑 `GA` 验收。详情见 [`docs/acceptance/RELEASE-SIGN-OFF.md`](docs/acceptance/RELEASE-SIGN-OFF.md)。

### Architecture (`ADR-017` / `ADR-018`)

- 核心 crate 由 `23` 收敛为 **`11`**（`L0–L4` 单向 DAG）：
  - `L0`: `forma-kernel`（`no_std`，0 外部依赖，`6,906` LOC）
  - `L1`: `forma-layout`、`forma-text`、`forma-render`
  - `L2`: `forma-design`（0 外部依赖，仅依 `forma-kernel`）
  - `L3`: `forma-runtime`、`forma-platform`（纯 `rlib`、无 `[dev-dependencies]`、`unsafe` 严格隔离至 `src/{android,harmonyos,ios,linux,macos,win32}/ffi.rs`，安全 `pub fn` 零裸指针）、`forma-rust-dsl`、`forma-runtime-ts`
  - `L4`: `forma-ax`、`forma-cli`
- `forma-cli arch-lint` 基于 `cargo metadata` 校验依赖边界与 `unsafe` 隔离清单（`11 crates, 0 violations`）。

### Framework API & Widgets

- 布局与安全区：`SafeAreaInsets`、`EdgeInsets`、`Justify::{SpaceBetween, SpaceAround}`、`FlexWrap`（`Element::flex_wrap`），以及扩展 `NodePropPatch`（`padding_insets`、`flex_grow`、`flex_wrap`、`min_width`、`max_width`、`max_height`）。
- 引擎与交互：`FrameEngine::scroll_by`、`Element::action` 及控件 `.action(...)` 构建器，支持跨端统一语义命中与坐标发现。
- 现代控件集（`crates/forma-rust-dsl/src/widgets.rs`）：新增/升级 `Badge`、`Chip`、`Divider`、`Card`、`ProgressBar`、`AlertBanner`、`SegmentedControl`、`DataTable`、`Accordion`，以及可交互增强版 `Tabs`、`TreeView`、`Slider`。

### Self-Hosted Workbench (`examples/forma-workbench` v2)

- 8/8 端运行同一套生产级 `forma-workbench` v2：
  - `12` 个 Stories（覆盖 `Forma-Rust` 与 `Forma-TS`）。
  - `10` 个内置 Addons（含内嵌 W3C DTCG 2025.10 JSON 主题 `dlp-sunset-dtcg`、`AlignmentOption`、8dp 网格与安全区叠加）。
  - Command Palette、宿端 DLP 原生驱动外壳。
  - 3 档响应式布局：Desktop 3 栏、Tablet 2 栏、Mobile 安全区 + 4 页签底栏。

### 8-Platform GA Verification & Gates

- 门禁基线：macOS `cargo test --workspace`（`963 passed / 0 failed`）、Podman Linux `rust:1.99-trixie`（`947 passed / 0 failed`）、`cargo clippy --workspace --all-targets --all-features -- -D warnings`、`forma-cli arch-lint`（`11 crates, 0 violations`）、`AGENTS.md` `2,708 / 3,000` chars。
- 8/8 端实跑 `GA`：macOS（`macOS 27.2.1` `arm64`）、Linux GNOME（`Ubuntu 26.04 LTS` GTK4 Wayland `aarch64`）、Windows 11（`ARM64` Win32）、Web（`wasm32-unknown-unknown` Chrome 159 CDP）、iOS 27.2（Simulator 3× `IOSurface`）、Android 15（API 35 竖屏 16 KiB `PT_LOAD` APK）、HarmonyOS Mobile 与 HarmonyOS PC `2in1`（`OpenHarmony-7.0.0.130` 调试签名 `XComponent` HAP）。

### Known Limitations

- Windows 11 ARM64、Android、iOS、Web、HarmonyOS Mobile 与 PC `2in1` 以 `--no-default-features`（禁用 QuickJS `Forma-TS`）构建；TS stories 在这些端展示静态回退元数据。
- HarmonyOS HAP 使用 DevEco Studio 本地 OpenHarmony 调试签名，尚未接入 AppGallery Connect（AGC）正式发布签名。
- iOS 27.2 模拟器通过共享 `handleTouchPhase:point:` 派发触控并以 3× 整数放大写入 `IOSurfaceRef`；真机签名、VoiceOver 与 UIKit IME 为后续事项。
- Linux 回退字体下 `U+2318`（`⌘`）显示为方框（tofu）。
- macOS 与 Web 的验收截图采于最后 1 分钟 tofu / `DataTable` / 页脚打磨之前；其余 6 端运行含该打磨版本。
- 冻结的 `crates/forma-design/src/dlp.rs` 矩阵中当前 8 端 `ButtonOrder` 均为 `PrimaryTrailing`（仅 `dlp-high-contrast` 使用 `PrimaryLeading`）。
- Web 端 `forma_kernel::Key` 尚缺 `Backspace`，且 `wasm32` 无符号回退字体时搜索/树折叠图标显示方框。
