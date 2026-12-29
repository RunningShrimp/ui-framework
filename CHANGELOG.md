# Changelog

All notable changes to FormaUI are documented in this file.

## [Unreleased]

- **Wave 24 8-platform P0 hemostasis, capability unblock & review sign-off (`d569306`, `0778499`, `6f49db9`)** ([plan](docs/superpowers/plans/2026-12-29-wave-24-8-platform-p0-hemostasis-and-capability-plan.md)):
  - **24A (`d569306`, 6 files, `+158/-4`)**: Recorded 8-platform audit and roadmap, replaced banner in `docs/acceptance/RELEASE-SIGN-OFF.md`, prepared platform Cargo features (`NSAppearance`, `Win32_Graphics_Dwm`, `Performance`), and extended `rquickjs/bindgen` targets; `wgpu/dx12` deferred to Wave 25 (`range-alloc` absent from offline `Cargo.lock`/registry cache).
  - **24B (`0778499`, 24 files, `+2775/-404`)**: Executed 5 parallel workers fixing GPU window format negotiation (`forma-render`), macOS lifecycle/shortcut/appearance handling, Win32 `!Send + !Sync`/DWM/IME/VK safety, HarmonyOS API 26 NDK ABI & multi-window + `bindings/forma-ohos-napi` skeleton, and Android/iOS/Web/`forma-design`/`forma-ax` P0 gaps. `llvm-nm -u` verified `OH_CursorInfo_Create`/`Destroy` and `OH_ArkUI_AccessibilityElementInfoSetElementId` cleanly linked (`0778499`).
  - **24C-Fix (`6f49db9`, 13 files, `+754/-123`)**: Closed 2 Critical + 4 Important review findings (HiDPI regressions, Win32 IME, iOS single-window lifecycle, `forma.js` `NaN`, wasm clock export `set_monotonic_clock_ns`) and upgraded `scripts/test-ohos-hap.sh` to a 26-test harness.
  - **Independent review (`75f69d26`)**: Scoped re-review of `0778499..6f49db9` returned **`APPROVE`** (`0 Critical, 0 Important`, zero prod `unwrap`/`expect`, zero personal absolute paths, `Cargo.lock` untouched / `uniffi == 0`).
  - **Verified matrix (`6f49db9`)**:
    - macOS `forma-render --features gpu`: **48 passed / 0 failed** (live GPU `Bgra8Unorm` WGSL blit pipeline verified, `0 SKIPPED`).
    - macOS `forma-platform --features gpu`: **123 passed / 0 failed** + `backdrop` `2/2`.
    - Windows `x86_64-pc-windows-gnu` `forma-render --features gpu`: `cargo check` exit `0`, `0` warnings (`Win32Hwnd` `wgpu::rwh` arm).
    - iOS `27.2` Simulator (`iPhone 18 Pro`): **106 passed / 0 failed** (`16/16` `ios::*`, incl. `ios_surface_rejects_second_open_while_window_is_active` & `ios_surface_reopen_after_close_presents_to_new_window`, `0` warnings).
    - HarmonyOS NEXT `Mate 90 Pro` (API `26`, `OpenHarmony-7.0.0.130`): `scripts/test-ohos-hap.sh` exit `0` (`1m24s`), `DLSYM_SUMMARY ok=5/5` (incl. `OH_CursorInfo_Create` & `OH_CursorInfo_Destroy`), `FORMA_TEST_RESULT passed=26 failed=0 exec_rc=127 sym_ok=5/5` (all 4 new Wave 24B tests `ok`, clean JSON-verified shutdown of all 5 emulators).
    - Parallels `Windows 11` Prism `x86-64`: **101 passed / 0 failed** (`15/15` `win32::*`, `0.39s`, incl. `win32_surface_ime_state_is_isolated_per_window_and_cleared_on_close`, `win32_surface_empty_preedit_followed_by_ime_end_emits_single_cancel`, `win32_surface_is_not_send_or_sync`).
  - **Pending / caveats**: Final post-doc dual gate is **pending final HEAD gate**; VM/emulator verification != physical silicon sign-off (`pending-physical-board` / `pending-commercial-agc` unchanged); `wgpu/dx12` deferred to Wave 25 (`range-alloc` absent from offline `Cargo.lock`/registry cache); `forma-embedded-rpi` `'备'` glyph regeneration deferred cleanly (`generated_font.rs` out of Wave 24B5 scope); `set_monotonic_clock_ns` + `web-sys/Performance` exported and ready for Wave 25 Web host wiring.

- **Wave 23 convergence, HarmonyOS AppSpawn verification & `v1.0` lock (`0fea54b`, `ceb80a3`, `dc3077d`)** ([plan](docs/superpowers/plans/2026-12-29-wave-23-convergence-and-v1-lock.md)):
  - **23A (`0fea54b`)**:
    - Split `crates/forma-platform/src/linux/wayland.rs` (3,356 lines) into `crates/forma-platform/src/linux/wayland/{mod,state,wire,tests}.rs` (`772` / `766` / `1,105` / `722` lines; `0` `unsafe`, `0` prod `unwrap`/`expect`, preserving `#[cfg(unix)]` on `xdg_runtime_dir_validation_rejects_missing_relative_and_traversal`).
    - Fixed `bindings/forma-uniffi/src/session.rs` `resolve_event` fabricated generation-0 `CommandNodeId` collision via bounded `HistoricalNodeIds` FIFO cache (`MAX_HISTORICAL_NODE_IDS = 4096`) and cycle-safe `RemoveSubtree` snapshots; unknown `CommandNodeId` dropped cleanly (`29/0` tests; residual ABI caveats: `apply_fuic` returns `Ok(0)` when root is `None`, `UiEvent` carries `CommandNodeId` instead of `NodeId`).
    - Unified `crates/forma-design/src/dlp.rs` & `lib.rs` `builtin_specs() -> Vec<PackSpec>` and `pack_spec(&str) -> Option<PackSpec>` across `std` and `no_std` (internal `OnceLock` cache under `std`; net `-8` prod LOC; `cargo build -p forma-design --no-default-features` exit `0`; caveat: `platform.rs` test module lacks `use alloc::format;` under `no_std`).
    - Locked `docs/adr/ADR-025-V1-API-STABILITY-CONTRACT.md` as **`Accepted (v1.0 Locked — Wave 23)`** (including `forma_ax::genui` A2UI 1.0 surface, `HitlLedger::confirm_bound`/`redeem_bound`, uniform `PackSpec` APIs, and live `EI-05`/`EI-07` `audit_with` checks) and strengthened `tests/parity/tests/v1_contract_freeze.rs` to **8/8**.
  - **23B (`ceb80a3`, hardened in `dc3077d`)**:
    - Added `scripts/test-ohos-hap.sh` (`1,411` lines after `dc3077d`, zero checked-in certs/keys, DevEco resolved via `${DEVECO_STUDIO_HOME:-/Applications/DevEco-Studio.app/Contents}`, `--bundle` regex validation exiting `2` on invalid input, `--features ohos-selftest`, `grep -F` emulator lookup, using `scripts/ohos-package-release.sh --gen-dev-certs --mode self-signed`).
    - Added non-default `ohos-selftest = []` feature in `crates/forma-platform/Cargo.toml` (zero new deps), gated 5 shared `selftest_*` helpers under `any(test, feature = "ohos-selftest")`, strictly gated `#[unsafe(no_mangle)] pub extern "C" fn forma_ohos_run_ffi_selftest(index: u32) -> i32` under `feature = "ohos-selftest"` on `all(target_os = "linux", target_env = "ohos")` (no raw pointers, wrapped in `std::panic::catch_unwind(...).unwrap_or(-2)`). Default OHOS release `cdylib` verified via `llvm-nm -D` to have `0` `forma_ohos_run_ffi_selftest` symbols.
    - Verified live inside HarmonyOS NEXT `Mate 90 Pro` (API `26`, `OpenHarmony-7.0.0.130`) AppSpawn (`o:r:normal_hap:s0:...`): `dlopen`/`dlsym` **3/3 OK** (`OH_ArkUI_XComponent_GetNativeWindow`, `OH_NativeWindow_NativeWindowRequestBuffer`, `OH_InputMethodProxy_NotifyCursorUpdate`); `normal_hap` SELinux blocks `execve` (`errno=13`) from bundle `libs/arm64/` and `cacheDir`; in-process `dlopen` executed **22/22 `harmonyos::*` tests (`5/5` Wave 22 `ffi` + `5/5` Wave 22 `surface` + `12/12` existing, `0 failed`)**. Re-verified after `dc3077d`: `DLSYM_SUMMARY ok=3/3`, `FORMA_TEST_RESULT passed=22 failed=0 exec_rc=127 sym_ok=3/3`, clean uninstall.
  - **Pending / caveats**: Independent review (`7e32a878`) returned `APPROVE` and both Important items closed in `dc3077d`; Wave 23C final dual gates (`bash scripts/gate.sh`, Podman Linux, Ubuntu `wayland-0` smoke) are **pending**; VM/emulator verification does not replace physical silicon sign-off (`pending-physical-board` / `pending-commercial-agc` unchanged).
- **Wave 22 Stage-3 decisions & remediation (`0de5bcf`, `2b47a73`)** ([plan](docs/superpowers/plans/2026-12-29-wave-22-a1-to-a5-execution.md)):
  - **A1 (`ADR-025` deferred)**: `docs/adr/ADR-025-V1-API-STABILITY-CONTRACT.md` marked `Deferred (Post-Wave-22 / Stage-3 Convergence)` pending full Stage-3 sign-off.
  - **A2 (Android `rquickjs` `bindgen`)**: Enabled `rquickjs/bindgen` on `target_os = "android"` in `crates/forma-runtime-ts/Cargo.toml` with dynamic `LIBCLANG_PATH` and `BINDGEN_EXTRA_CLANG_ARGS` in `scripts/check-android.sh`.
  - **A3 (Linux Wayland rewrite)**: Replaced hand-rolled `wayland_ffi` in `crates/forma-platform/src/linux/ffi.rs` with zero-`unsafe` `wayland-client 0.31` + `wayland-protocols 0.32` (`features = ["client"]`) under `linux-wayland`.
  - **A4 (A2UI 1.0 `genui`)**: Rebuilt `crates/forma-ax/src/genui.rs` (`TrustCatalog`, recursive default-deny validation, `EI-08`, and `EI-07` `HitlLedger` gating) with tests in `crates/forma-ax/tests/genui_tests.rs`; `apps/forma-inspect/src/ui/log_pane.rs` re-exports from `forma-ax::genui` under `feature = "mcp"`.
  - **A5 (`forma-uniffi` isolation)**: Removed `bindings/forma-uniffi` from root `Cargo.toml` into a standalone `[workspace]` with its own `Cargo.lock` and `bindings/forma-uniffi/NOTICE` (9 `MPL-2.0` `uniffi* 0.33.0` crates; root `Cargo.lock` has `0` `uniffi` entries; 6 standalone manifests enforced by `arch-lint` and CI).
  - **Runtime & audit truthfulness**: Backed all 10 `FoldedNode` modifier fields (`opacity`, `z_index`, `content_clamp_ch`, `cursor`, `focusable`, `focus_order`, `ax_live`, `transitions`, `when_state`, `agent_actions`) in `forma-runtime`; added runtime `EI-05` (`reduced_motion && motion_active`) and `EI-07` (`ActionIntent::Destructive` role/name) checks in `forma-ax::audit::audit_with`.
  - **Platform fixes & unit tests**: Updated HarmonyOS API 19+ symbol to `OH_ArkUI_XComponent_GetNativeWindow` in `crates/forma-platform/src/harmonyos/ffi.rs`, aligned `IosSurface::close` to `close_window_checked` in `crates/forma-platform/src/ios/surface.rs`, and added unit tests across `win32`, `ios`, and `harmonyos` surfaces/FFI (unit tests and emulators/VMs do not constitute physical silicon GA sign-off).
  - **CI & docs reconciliation**: Added `bindings/forma-uniffi/Cargo.toml` (6 standalone manifests), `linux-wayland,fbdev` clippy/test, and root `Cargo.lock` `uniffi` isolation check to `.github/workflows/ci.yml`.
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
