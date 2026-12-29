# Changelog

All notable changes to FormaUI are documented in this file.

## [Unreleased]

- **Wave 21 P0 security & FFI audit**: Critical architecture review completed (`BLOCK` verdict until P0 items close and real CI coverage lands); see [`docs/research/FORMAUI-CRITICAL-ARCHITECTURE-REVIEW-2026-12-29.md`](docs/research/FORMAUI-CRITICAL-ARCHITECTURE-REVIEW-2026-12-29.md) and [`docs/superpowers/plans/2026-12-29-wave-21-p0-remediation-and-slimming.md`](docs/superpowers/plans/2026-12-29-wave-21-p0-remediation-and-slimming.md).
- **Platform honesty & key parity**: Aligned maturity wording with [`README.md`](README.md) (macOS/Web most advanced; Win32, Linux, Android, iOS, and HarmonyOS remain early/preview rather than 8/8 GA). `Key::Backspace` is now present in `crates/forma-kernel/src/events.rs`.
- **Supply chain & CI**: Workspace MSRV bumped to `1.96` (`parley 0.14.0`), `forma-render` `png` upgraded to `0.18`, `ci.yml` pinned to `dtolnay/rust-toolchain@1.99` with iOS/OHOS cross-check targets, GPU tests, and standalone workspace checks; `scripts/e2e-governance-smoke.sh` verifies full JSON-RPC error absence and SHA-256 audit hash-chain continuity.

## [0.1.0] - 2026-12-27

首个 `v0.1.0` 基线版本：完成 `ADR-017` / `ADR-018` 架构收敛并交付统一 Widgetbook（`forma-workbench` v2）。历史验收快照见 [`docs/acceptance/RELEASE-SIGN-OFF.md`](docs/acceptance/RELEASE-SIGN-OFF.md)；**注：当前平台成熟度以 [`README.md`](README.md) 与 [`docs/research/FORMAUI-CRITICAL-ARCHITECTURE-REVIEW-2026-12-29.md`](docs/research/FORMAUI-CRITICAL-ARCHITECTURE-REVIEW-2026-12-29.md) 为准（非 8/8 GA）。**

### Architecture (`ADR-017` / `ADR-018`)

- 核心 crate 由 `23` 收敛为 **`11`**（`L0–L4` 单向 DAG）：
  - `L0`: `forma-kernel`（`no_std`，0 外部依赖；`v0.1.0` 时期 `6,906` LOC，当前基线 `8,457` LOC）
  - `L1`: `forma-layout`、`forma-text`、`forma-render`
  - `L2`: `forma-design`（0 外部依赖，仅依 `forma-kernel`）
  - `L3`: `forma-runtime`、`forma-platform`（纯 `rlib`、无 `[dev-dependencies]`、`unsafe` 严格隔离至 `src/{android,harmonyos,ios,linux,macos,win32}/ffi.rs`，安全 `pub fn` 零裸指针）、`forma-rust-dsl`、`forma-runtime-ts`
  - `L4`: `forma-ax`、`forma-cli`
- `forma-cli arch-lint` 基于 `cargo metadata` 校验依赖边界与 `unsafe` 隔离清单（`11 crates, 0 violations`）。

### Framework API & Widgets

- 布局与安全区：`SafeAreaInsets`、`EdgeInsets`、`Justify::{SpaceBetween, SpaceAround}`、`FlexWrap`（`Element::flex_wrap`），以及扩展 `NodePropPatch`（`padding_insets`、`flex_grow`、`flex_wrap`、`min_width`、`max_width`、`max_height`）。
- 引擎与交互：`FrameEngine::scroll_by`、`Element::action` 及控件 `.action(...)` 构建器，支持跨端统一语义命中与坐标发现。
- 现代控件集（`crates/forma-rust-dsl/src/widgets/`）：新增/升级 `Badge`、`Chip`、`Divider`、`Card`、`ProgressBar`、`AlertBanner`、`SegmentedControl`、`DataTable`、`Accordion`，以及可交互增强版 `Tabs`、`TreeView`、`Slider`。

### Self-Hosted Workbench (`examples/forma-workbench` v2)

- 跨端共享同一套 `forma-workbench` v2：
  - `31` 个 Stories（`24` 个精选故事 + `7` 个由 `CORE_WIDGET_META` 派生的核心控件故事，覆盖 `Forma-Rust` 与 `Forma-TS`）。
  - `10` 个内置 Addons（含内嵌 W3C DTCG 2025.10 JSON 主题 `dlp-sunset-dtcg`、`AlignmentOption`、8dp 网格与安全区叠加）。
  - Command Palette、宿端 DLP 原生驱动外壳。
  - 3 档响应式布局：Desktop 3 栏、Tablet 2 栏、Mobile 安全区 + 4 页签底栏。

### Cross-Platform Preview Verification & Gates

- 历史 `v0.1.0` 门禁基线：macOS `cargo test --workspace`（`963 passed / 0 failed`）、Podman Linux `rust:1.99-trixie`（`947 passed / 0 failed`）、`cargo clippy --workspace --all-targets --all-features -- -D warnings`、`forma-cli arch-lint`（`11 crates, 0 violations`）、`AGENTS.md` `2,708 / 3,000` chars。
- 平台状态勘误：macOS 与 Web 为最成熟目标；Win32、Linux（GTK4 / Wayland `wl_shm` / DRM-KMS & `fbdev`）、Android 15（API 35）、iOS 27.2 Simulator 与 HarmonyOS Mobile / PC `2in1`（调试签名 HAP）均处于 **early / preview** 阶段（见 [`README.md`](README.md) 与 [2026-12-29 架构审查报告](docs/research/FORMAUI-CRITICAL-ARCHITECTURE-REVIEW-2026-12-29.md)）。

### Known Limitations

- Windows 11 ARM64、Android、iOS、Web、HarmonyOS Mobile 与 PC `2in1` 以 `--no-default-features`（禁用 QuickJS `Forma-TS`）构建；TS stories 在这些端展示静态回退元数据。
- HarmonyOS HAP 使用 DevEco Studio 本地 OpenHarmony 调试签名，尚未接入 AppGallery Connect（AGC）正式发布签名。
- iOS 27.2 模拟器通过共享 `handleTouchPhase:point:` 派发触控并以 3× 整数放大写入 `IOSurfaceRef`；真机签名、VoiceOver 与 UIKit IME 为后续事项。
- Linux 回退字体下 `U+2318`（`⌘`）显示为方框（tofu）。
- macOS 与 Web 的验收截图采于最后 1 分钟 tofu / `DataTable` / 页脚打磨之前；其余 6 端运行含该打磨版本。
- 冻结的 `crates/forma-design/src/dlp.rs` 矩阵中当前 8 端 `ButtonOrder` 均为 `PrimaryTrailing`（仅 `dlp-high-contrast` 使用 `PrimaryLeading`）。
- `forma_kernel::Key::Backspace` 已在 `crates/forma-kernel/src/events.rs` 中实现；`wasm32` 无符号回退字体时搜索/树折叠图标仍可能显示方框。
