# Wave 41 Re-Audit Evidence Packet (`SPEC-V4-01` .. `SPEC-V4-06`)

> Prepared for a fresh 4-stage dual-track independent audit + cross red-team pass
> comparing against baseline [FINAL_AUDIT_REPORT.md](../../.audit/FINAL_AUDIT_REPORT.md) (`main` = `44aef71`, `dev` = `65e42e2` untouched).
> Every Wave 36–40 and Wave 41 Task 1–4 metric below is taken from verified repository artifacts and task reports.
> Items awaiting hardware/remote CI, Final Fix Wave, or the branch-wide Wave 41 Exit Gate are explicitly marked `PENDING-*` / `runner-pending` / `NEEDS-*` / `UPSTREAM-*` — zero fabricated green entries.

---

## 1. Wave Index (Waves 36–41 Branches, SHAs & Acceptance Docs)

| Wave | Spec | Branch | Tip / Task SHAs | Merge Base | Acceptance Doc | AC Count |
| --- | --- | --- | :---: | :---: | --- | :---: |
| W36 | [`SPEC-V4-01`](../sdd/v4/SPEC-V4-01-CI-TRUTH-GPU-RESILIENCE-AND-KERNEL-SCHED.md) | `feat/wave36-ci-truth-gpu-resilience-and-kernel-sched` | `6d1b4ff` | `44aef71` | [`wave-36-gate-log.md`](wave-36-gate-log.md) | 10 (`AC1..AC10`) |
| W37 | [`SPEC-V4-02`](../sdd/v4/SPEC-V4-02-MOBILE-OHOS-HOST-PARITY-AND-A11Y-FIXES.md) | `feat/wave37-mobile-ohos-host-parity-and-a11y-fixes` | `7824422` | `6d1b4ff` | [`wave-37-parity-evidence.md`](wave-37-parity-evidence.md) | 9 (`AC1..AC9`) |
| W38 | [`SPEC-V4-03`](../sdd/v4/SPEC-V4-03-LINUX-WAYLAND-X11-ZEROCOPY-AND-FOOTPRINT.md) | `feat/wave38-linux-wayland-x11-zerocopy-and-footprint` | `df0015e` | `7824422` | [`wave-38-zerocopy-footprint.md`](wave-38-zerocopy-footprint.md) | 9 (`AC1..AC9`) |
| W39 | [`SPEC-V4-04`](../sdd/v4/SPEC-V4-04-MULTIMODAL-INPUT-TEXT-I18N-AND-OS-SHELL.md) | `feat/wave39-multimodal-input-text-i18n-and-os-shell` | `e7a5504` | `df0015e` | [`wave-39-input-i18n-shell.md`](wave-39-input-i18n-shell.md) | 10 (`AC1..AC10`) |
| W40 | [`SPEC-V4-05`](../sdd/v4/SPEC-V4-05-IDLE-CAPABILITY-HARVEST-AND-DEVEX-REALITY.md) | `feat/wave40-idle-capability-harvest-and-devex-reality` | `654108b` | `e7a5504` | [`wave-40-harvest-and-devex.md`](wave-40-harvest-and-devex.md) | 8 (`AC1..AC8`) |
| W41 | [`SPEC-V4-06`](../sdd/v4/SPEC-V4-06-HYBRID-EMBED-HDR-PIXEL-GOLDENS-AND-AI-A11Y.md) | `feat/wave41-hybrid-embed-hdr-pixel-goldens-and-ai-a11y` | T1 `1ff197c`+`a3e113d`, T2 `9e777f0`+`4fb0b00`, T3 `3d284aa`+`ac2f511`, T4 `6a6bbd7`+`23a8f43`, T5 *this commit* (**Pending Wave 41 Exit Gate** final HEAD SHA) | `654108b` | *this packet* | 9 (`AC1..AC9`) |

**Total ACs indexed:** `10 + 9 + 9 + 10 + 8 + 9 = 55`.

---

## 2. Full 55-AC Traceability Matrix (`SPEC-V4-01..06`)

### 2.1 `SPEC-V4-01` (`AC1..AC10`, [`wave-36-gate-log.md`](wave-36-gate-log.md), tip `6d1b4ff`)

| AC | Spec Requirement | Evidence Artifact / Command | Measured Value | Status |
| --- | --- | --- | --- | --- |
| `SPEC-V4-01-AC1` | Zero `"SKIPPED (no GPU adapter)"` in `crates/` | `git grep -n "SKIPPED (no GPU adapter)" crates/` | Exit `1` (negated gate `0`), `0` matches | PASS (local) |
| `SPEC-V4-01-AC2` | Zero `MainThreadMarker::new() else { return;` in `crates/forma-platform/src/macos/`; 7 originally skipped macOS tests execute `ok` | `git grep` + `cargo test -p forma-platform --features gpu` | `0` matches; `macos_main_thread` `7/7` default, `8/8` `--features gpu` | PASS (local); `PENDING-CI-MACOS` |
| `SPEC-V4-01-AC3` | Zero `test_clipboard` in `{macos,win32}/bridge.rs`; real clipboard integration tests | `git grep` + `crates/forma-platform/tests/win32_clipboard.rs` | `0` matches; compiles on macOS (`0` tests on non-Windows host) | PASS (local); `PENDING-CI-WINDOWS` |
| `SPEC-V4-01-AC4` | Zero `continue-on-error: true` in `.github/workflows/ci.yml`; PR-blocking jobs present; `check-android.sh` fails closed | [`ci.yml`](../../.github/workflows/ci.yml) + `ANDROID_NDK_HOME=/nonexistent bash scripts/check-android.sh` | `0` matches; Windows GPU, `gtk-ffi`, `--matrix-dlp`, `web-cdp-smoke` present; `check-android.sh` exits `1` | PASS (local); `PENDING-CI-REMOTE` |
| `SPEC-V4-01-AC5` | Zero `gpu_available: true` in `crates/forma-platform/src/`; GPU `DeviceLost`/`Outdated` recovery tests | `git grep` + `cargo test -p forma-render --features gpu` | `0` matches; `forma-render --features gpu` `53/53` incl. `device_lost_*`, `surface_lost_*`, `m1_probe_reports_truth_per_environment` | PASS (local) |
| `SPEC-V4-01-AC6` | `forma-ohos-napi` exports `forma_ohos_abi_version() == 1` (later bumped to `2` in W39); no empty `ohos-napi = []`; `FlushBuffer` error aborts once | `cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml` + `forma-platform` abort tests | `forma_ohos_napi` `10/10` (`capi_exports_abi_version_one`, later `2` in W39); no empty feature; abort guards `ok` | PASS (local); `PENDING-HARDWARE-OHOS` |
| `SPEC-V4-01-AC7` | 100k chained `Memo` zero stack overflow and `Owner::drop` reclaims all slots; `forma-kernel` `no_std` | `reactive_100k_chain_does_not_overflow_and_owner_drop_reclaims_all_slots` + `--no-default-features` | `ok` (`0.22s`); `no_std` build clean | PASS (local) |
| `SPEC-V4-01-AC8` | `flush_undo` linear on 10k Signal writes; wasm32/empty `ComputePool` fails loud; `forma-ts` `flushRx` dirty subgraph only | `forma-kernel` undo + `forma-runtime` `compute_pool_*` + `packages/forma-ts` `npm test` | `flush_undo_10k_signals_completes_linearly` `ok` (`0.16s`); both `ComputePool` tests `ok`; `forma-ts` `7 pass, 0 fail` | PASS (local) |
| `SPEC-V4-01-AC9` | `UnifiedHostLoop::step_once` measures `elapsed_in_frame_ns > 0`; Win32/macOS/OHOS VSync drivers `120 Hz` `±5%` | `forma-runtime` elapsed-time + `forma-platform` VSync tests + `DwmFlush\|CVDisplayLink\|OH_NativeVSync_RequestFrame` grep | 3 runtime + 5 platform tests `ok` (live macOS `CVDisplayLink`); all 3 OS symbols present | PASS (local); `PENDING-CI-WINDOWS`, `PENDING-HARDWARE-OHOS` |
| `SPEC-V4-01-AC10` | Dual-OS exit gate (`fmt`, `clippy`, workspace tests, `arch-lint`, `codegen-ir`, `wasm32`, `AGENTS.md`, Podman Linux) | [`wave-36-gate-log.md`](wave-36-gate-log.md) appendix | macOS 58 bins `1487/0/0`; Podman Linux 58 bins `1447/0/0`; `arch-lint` 11 crates / 0 violations; `AGENTS.md` `2841 <= 3000` | PASS (local) |

### 2.2 `SPEC-V4-02` (`AC1..AC9`, [`wave-37-parity-evidence.md`](wave-37-parity-evidence.md), tip `7824422`)

| AC | Spec Requirement | Evidence Artifact / Command | Measured Value | Status |
| --- | --- | --- | --- | --- |
| `SPEC-V4-02-AC1` | `FormaUniffi\|IosSurface` linked in `examples/forma-ios-host/Package.swift`; `swift test` checks `caretRect`/`firstRect` & `120 Hz` | `Package.swift` + `swift test` + `scripts/check-ios-sim.sh --run-sim --skip-rquickjs` | `13/13` strict Swift 6 (`0.153s`); `iPhone 18 Pro` Sim `swift test` `13/13`, `forma-platform` `176/176`, `FORMA_IOS_UIKIT_SIM_PROBE PASS checks=68` | PASS (local + Sim); `PENDING-CI-IOS-SIM`, `PENDING-HARDWARE-IOS` |
| `SPEC-V4-02-AC2` | `Pc2In1.capabilities() != Mobile.capabilities()`; OHOS Key/Mouse/Axis callbacks (`>= 3`); `deviceType` check (`>= 1`) | `Register{Key,Mouse,UIInput}EventCallback` + `EntryAbility.ets` `deviceType` + `harmonyos::` | 3 callbacks at `forma_xcomponent_napi.cpp:1532,1537,1541` (`ARKUI_UIINPUTEVENT_TYPE_AXIS` per T2 ruling); `harmonyos::` `20/0` | PASS (local); `PENDING-HARDWARE-OHOS` |
| `SPEC-V4-02-AC3` | Zero `TARGET_RENDER_WIDTH = 540` / `kHalfScaleThreshold = 1024` in `examples/`; `SessionStateSnapshot` preserved; native DPR buffer | `git grep` + `surface_double_destroy_preserves_session_snapshot_idempotently` + `android_buffer_matches_native_dpr` | `0` matches; both tests `ok` | PASS (local); `PENDING-HARDWARE-ANDROID`, `PENDING-HARDWARE-OHOS` |
| `SPEC-V4-02-AC4` | Android `OnBackInvokedCallback` pops route stack (`2 -> 1`) | `cargo test --manifest-path examples/android-e2e/Cargo.toml android_back_invoked_pops_route_stack` | `1 passed; 0 failed` | PASS (local); `PENDING-HARDWARE-ANDROID` |
| `SPEC-V4-02-AC5` | `CommDlgExtendedError` checked in `win32/ffi.rs`; maps to `Err(FormaError::Platform { .. })`; 4 UIA patterns + `catch_unwind` | `win32/ffi.rs:80,2320-2321`, `error.rs:95`, `ADR-025:85`, `win32::decode` tests | Both decode tests `ok` on macOS (`#[cfg(windows)]` UIA test compiles 0 tests on macOS) | PASS (local decode); `PENDING-CI-WINDOWS` |
| `SPEC-V4-02-AC6` | Windows named-pipe `pipe://` `attach` + `inspect_tree` roundtrip | `cargo test -p forma-cli --lib -- pipe` | `attach_windows_named_pipe_roundtrip` `ok`; live E2E gated on Windows (`live_ax_attach_e2e.rs:399`) | PASS (local unit); `PENDING-CI-WINDOWS` |
| `SPEC-V4-02-AC7` | Linux AT-SPI2 D-Bus exposes `Accessible` + `Action::DoAction` | Podman + macOS `forma-platform --features linux-atspi --lib atspi_dbus` | `9 passed; 0 failed` on both Podman Linux (`0.06s`) and macOS | PASS (pure-Rust wire); `PENDING-CI-LINUX-DBUS` |
| `SPEC-V4-02-AC8` | Zero `location.hash` in `examples/forma-shell-web-demo/src/web.rs`; `WebNavigationHost` `pushState`/`popstate`; Chrome Web E2E | `grep` + 5 `web::navigation` tests + `web-slim`/`wasm32` + [`check-web-e2e.sh`](../../scripts/check-web-e2e.sh) | `0` matches; 5/5 tests `ok`; `raw_gz9=1319598 B`, `opt_gz9=1370632 B`, `E2E PASS`, `forma-ts` `7/7` | PASS (local + Chrome); `PENDING-CI-WEB-CDP` |
| `SPEC-V4-02-AC9` | Full dual-OS exit gate (`arch-lint` + `DEPENDENCY-REGISTRY.md`) | [`wave-37-parity-evidence.md`](wave-37-parity-evidence.md) appendix | Snapshot captured at `a9f9000` (macOS 58 bins `1512/0/0`; Podman Linux 58 bins `1472/0/0`; `AGENTS.md` `2841`) | **PENDING FINAL RE-RUN** (prior run at `a9f9000`) |

### 2.3 `SPEC-V4-03` (`AC1..AC9`, [`wave-38-zerocopy-footprint.md`](wave-38-zerocopy-footprint.md), tip `df0015e`)

| AC | Spec Requirement | Evidence Artifact / Command | Measured Value | Status |
| --- | --- | --- | --- | --- |
| `SPEC-V4-03-AC1` | Wayland `SceneDirect` headless `weston`/`cage` smoke with `wl_shm` write count `== 0`, zero `CapabilityDenied` | Linux `localhost/forma-wayland-vm:trixie` + PR-blocking `weston` CI step | Container `175/175` + `13/13` `wayland_` + live `weston` SHM roundtrip; macOS `205/205` | PASS (local + container); `PENDING-LOCAL-ICD` |
| `SPEC-V4-03-AC2` | X11 `Xvfb :99` first frame, resize, `XSetSelectionOwner` clipboard & `GpuSurfaceSource::X11Window` | `forma-platform --features linux-x11` + PR-blocking `xvfb-run` CI step | `x11_` `9/9` macOS+Podman (`1` ignored `x11_live_xvfb_smoke`); `x11_vulkan_surface_source_is_handled` `1/1` | PASS (local + Podman); `PENDING-LOCAL-XVFB`, `PENDING-FULL-XIM` |
| `SPEC-V4-03-AC3` | Zero `pixels.copy_from_slice` in `linux/wayland/`; Chrome CDP activates real `WebGPU`/`WebGL2` | `WAYLAND_GREP_OK` + Chrome CDP (`webgpu`@DPR=1, SwiftShader `webgl2`@DPR=1.5, `canvas2d`@DPR=2) | `0` matches; all 3 backends `160/160` `wb:theme` RGB delta; `forma-render --features gpu` `55/55` | PASS (local Metal + Chrome + Podman) |
| `SPEC-V4-03-AC4` | Zero hardcoded `probe_vulkan_ohos_surface` `Err(`; OHOS dirty-frame `FlushBuffer` partial `Region` | Dynamic `dlopen("libvulkan.so")` / `dlsym("vkCreateSurfaceOHOS")` + `harmonyos::` | `0` matches on 3 forbidden regexes; partial upload `768 < 16384 B`; `harmonyos::` `22/22` | PASS (local + cross-check); `PENDING-HARDWARE-OHOS` |
| `SPEC-V4-03-AC5` | `check-web-e2e.sh` `(wasm + glue).gz <= 1,258,291 B`; no `png` in `forma-shell-web-demo` | `scripts/check-web-e2e.sh` + `cargo tree --locked -p` | `wasm-opt -Oz`: `1,250,620 B` (`+7,671 B` headroom); `-O1`: `1,207,745 B`; `134` reachable crates, `png` & `forma-syntax` excluded | PASS (local) |
| `SPEC-V4-03-AC6` | Stripped `libforma_ohos_napi.so` `<= 2,500,000 B` | `panic = "abort"` + LLD `discard-eh.lds` | `2,296,120 B <= 2,500,000 B` (`+203,880 B` headroom), 16 `forma_ohos_*` exports intact | PASS (local); `PENDING-CI-OHOS-SDK`, `PENDING-HARDWARE-OHOS` |
| `SPEC-V4-03-AC7` | 1000-frame blur + random font caches bounded `<= budget_bytes`; `ShapeCache` hit `0` clones | `ByteBudgetLru` + `blur_and_font_caches_stay_bounded_over_1000_frames` + `shape_cache_hit_shares_arc_without_clone` | `cache` + `cpu_backend` `2/2` (`0.01s`); `forma-text` `shape_cache_hit_shares_arc_without_clone` `ok` (`2.22s`); `forma-render --features gpu` `57/57` | PASS (local) |
| `SPEC-V4-03-AC8` | PR-blocking `miri` (`forma-kernel`) and `asan-lsan` jobs in `.github/workflows/ci.yml` | [`ci.yml`](../../.github/workflows/ci.yml) + `actionlint` | `actionlint` OK; `0` `continue-on-error`; `bench-gate` `--max-p95-ms 50.0` (debug `p95=8.72ms`) | PASS (YAML); `PENDING-LOCAL-MIRI`, `PENDING-LOCAL-ASAN`, `PENDING-CI-MIRI`, `PENDING-CI-ASAN-LSAN`, `PENDING-CI-BENCH` |
| `SPEC-V4-03-AC9` | Full dual-OS exit gate | [`wave-38-zerocopy-footprint.md`](wave-38-zerocopy-footprint.md) | `W38_MACOS_GATE_OK`, `arch-lint` 11/0, `codegen-ir --check OK`, `AGENTS.md` `2841`, workspace `1521/0`, `forma-uniffi` `32/0`, `forma-ohos-napi` `10/0`, `forma-inspect` `44/0`, `forma-hmi-twin` `17+15/0` | PASS (local macOS; Linux Podman T1/T2/T3) |

### 2.4 `SPEC-V4-04` (`AC1..AC10`, [`wave-39-input-i18n-shell.md`](wave-39-input-i18n-shell.md), tip `e7a5504`)

| AC | Spec Requirement | Evidence Artifact / Command | Measured Value | Status |
| --- | --- | --- | --- | --- |
| `SPEC-V4-04-AC1` | `NativeEvent` multi-touch/modifiers/scroll/pen pressure lossless; `GestureArena::set_viewport` edge thresholds | W39 T1 (`df0015e..e2e2951`) | kernel `137/137` (`9,376` LOC `no_std`), runtime `345/345`, platform `209/209` + `macos_main_thread` `8/8`, Podman Wayland `14/14` & X11 `11/11` | PASS (local + Podman) |
| `SPEC-V4-04-AC2` | Win32/macOS/Wayland/Web rich clipboard (text + HTML + PNG/RGBA) & file DnD `Enter -> Over -> Drop` | W39 T2 (`e2e2951..e2540f6`), `clipboard-png` gated off slim | kernel `138/138` (`9,680` LOC), render `24/24`, platform `228/228` PNG on/off, Wayland/X11 `29/29`; Ruling 5 triggered `-Oz 1,261,972 B -> -O1 1,217,478 B` | PASS (local) |
| `SPEC-V4-04-AC3` | `TextEditorService` copy/paste/undo/redo; `RichEditor` multiline; rich ellipsis preserving spans | W39 T3 (`e2540f6..7aeb82a`) | layout `17/17`, text `37/37`, runtime `349/349`, rust-dsl `113/113`, platform `217/217` + `macos_ime` `4/4` | PASS (local) |
| `SPEC-V4-04-AC4` | Web hidden `<input>` `getBoundingClientRect().left > 0`; macOS `characterIndexForPoint` distinct indices | W39 T3 + `check-web-e2e.sh` | Web `left=161.5px` (both `webgpu`@DPR=1 & `canvas2d`@DPR=2); macOS `macos_ime` `4/4` | PASS (local + Chrome) |
| `SPEC-V4-04-AC5` | Complex scripts (CJK, Arabic RTL BiDi, Hebrew, ZWJ Emoji) `tofu == 0` & non-monochrome `is_color` | [`i18n_rtl_shaping.rs`](../../tests/parity/tests/i18n_rtl_shaping.rs) | `4/4` passed on macOS + Podman Linux (`complex_scripts_zero_tofu_rtl_bidi_and_color_emoji_pixels`) | PASS (local + Podman) |
| `SPEC-V4-04-AC6` | `forma-layout` `LayoutDirection::Rtl` mirrors child X coordinates | `rtl_layout_mirrors_flex_grid_block_and_nested_dirty_rerun` | `ok` on macOS + Podman Linux (`layout` `18/18` T4, `19/19` T6) | PASS (local + Podman) |
| `SPEC-V4-04-AC7` | `I18nCatalog` EN/ZH/AR CLDR plurals; 8 OS `query_system_locale()` valid BCP 47 | `i18n_catalog_arabic_cldr_plural_categories_and_fallback` + `system_locale_all_platforms_return_valid_bcp47` | Both `ok` on macOS + Podman Linux | PASS (local + Podman) |
| `SPEC-V4-04-AC8` | Root layout `SafeAreaInsets` / keyboard / `FoldPosture` `inset` error `<= 1.0 px` | W39 T6 (`b269e88..e7a5504`) | `forma-ohos-napi` `12/12` (ABI v2), `forma-workbench` `6+5+22`, `forma-android-e2e` fold `ok`, `forma-uniffi` `16+9+8`, `swift test` `14/14` | PASS (local); `PENDING-HARDWARE-{OHOS,ANDROID,IOS}` |
| `SPEC-V4-04-AC9` | `platform_capabilities_never_fake_ok` scans all 8 OSes for tray/hotkey/dialog/notification/permission | `cargo test -p forma-platform platform_capabilities_never_fake_ok` | `9/9` suites `ok` (`android`, `harmonyos`, `ios`, `linux`, `linux::wayland`, `linux::x11`, `macos`, `web`, `win32`) | PASS (local); `PENDING-WIN32-HOST`, `PENDING-LIVE-DESKTOP` |
| `SPEC-V4-04-AC10` | Full dual-OS exit gate + WASM `-O1` & OHOS `.so` footprint | [`wave-39-input-i18n-shell.md`](wave-39-input-i18n-shell.md) | `KERNEL_LOC=10078`, `AGENTS.md` `2841`, `arch-lint` 11/0, `codegen-ir --check OK`; WASM `-O1` `1,237,063 B` (`+21,228 B`); OHOS `.so` `2,338,096 B` (`+161,904 B`); Podman Linux core suites clean | PASS (local + Podman) |

### 2.5 `SPEC-V4-05` (`AC1..AC8`, [`wave-40-harvest-and-devex.md`](wave-40-harvest-and-devex.md), tip `654108b`)

| AC | Spec Requirement | Evidence Artifact / Command | Measured Value | Status |
| --- | --- | --- | --- | --- |
| `SPEC-V4-05-AC1` | `idle_harvest_matrix` verifies all 18 anchors / 54 `(tag, platform)` pairs have non-stub bindings | [`idle_harvest_matrix.rs`](../../tests/parity/tests/idle_harvest_matrix.rs) | `3/3` passed (`5.51s`), covering 54/54 pairs; `forma-ohos-napi` `13/13`, `forma-uniffi` `33/33`, `forma-android-e2e` `7/7` | PASS (local + Podman) |
| `SPEC-V4-05-AC2` | `codegen-ir --check-widget-catalog` exits `0` (diff `== 0`) | `cargo run -q -p forma-cli -- codegen-ir --check-widget-catalog` | `78/78 widgets aligned (missing=0, extra=0)`; `forma-ts` `13/13` | PASS (local); `PENDING-TSC-LOCAL` |
| `SPEC-V4-05-AC3` | 100k Fenwick variable-height `<= 1.0 ms` per scroll step; bounded live `NodeId` window | `forma bench --variable-height --items 100000 --frames 500 --json` | `p50=0.000542ms p95=0.000625ms p99=0.000708ms` (`window_rows=15`); `collections` `5/5`, `datatable_virtual_window` `1/1`, `log_viewer` `3/3` | PASS (local) |
| `SPEC-V4-05-AC4` | `forma dev` hot reload preserves host PID & `SignalSnapshot` across text/DTCG/syntax/runtime recovery | `forma-cli --test dev_reload_e2e` | `2/2` macOS (`pid=46584`/`46585` kept alive, `restored=1`) & Podman (`pid=29`/`30` kept alive) | PASS (local + Podman) |
| `SPEC-V4-05-AC5` | Zero hardcoded `frame_ms = 2.1` or `gpu_bytes: None` in `apps/forma-inspect/src/` | `! grep -rnE "frame_ms\s*=\s*2\.1\|gpu_bytes.*(None\|Null)" apps/forma-inspect/src/ crates/forma-ax/src/use_cases/query.rs` | `GREP_CLEAN=1` (exit `0`) | PASS (local) |
| `SPEC-V4-05-AC6` | `since_gen` incremental delta; `overlay_pane` non-empty pixels; live `frame_ms` | `forma-inspect --headless-demo` + `since_gen=99` + standalone tests | `frame_ms=37.407`, `gpu_bytes=0`, `backend=custom`, `render_batches=116`; `reset_required:true`; `apps/forma-inspect` default `30+5+12` | PASS (local); `PENDING-PREEXISTING-INSPECT-NO-MCP-E2E` (`forma_inspect_e2e.rs:401`) |
| `SPEC-V4-05-AC7` | `ThemeProvider` handles Linux Portal / OHOS `ConfigurationUpdate` / Android `uiMode` / iOS `UITraitCollection` | `theme_provider_deduplicates_identical_mode_events` + W40 T1 suites | `ok`; `NEEDS-ABI-V3` for ArkTS live `deviceType`/`ContrastMode::High`; `PENDING-WORKBENCH-ACCENT` | PASS (local); `PENDING-HARDWARE-{ANDROID,IOS,LINUX-PORTAL}` |
| `SPEC-V4-05-AC8` | Full dual-OS exit gate | [`wave-40-harvest-and-devex.md`](wave-40-harvest-and-devex.md) | macOS `KERNEL_LOC=10138`, `AGENTS.md` `2841`, WASM `-O1` `1,236,745 B` (`+21,546 B`), OHOS `.so` `2,338,928 B` (`+161,072 B`); workspace `1616/0` in T4 | PASS (macOS); `PENDING-PODMAN-W40-EXIT` |

### 2.6 `SPEC-V4-06` (`AC1..AC9`, Wave 41 T1–T5, `654108b..HEAD`)

| AC | Spec Requirement | Evidence Artifact / Command | Measured Value | Status |
| --- | --- | --- | --- | --- |
| `SPEC-V4-06-AC1` | Mixed native-view compositing: occluding UI hit beats native view; unoccluded hits native view; rounded/scroll clip `SSIM >= 0.99` | T1 (`1ff197c`+`a3e113d`): `forma-kernel`, `forma-runtime`, `forma-render`, `forma-platform` (`hybrid.rs`, 8 OSes / 9 hosts), `packages/forma-render-embedded` | `forma-kernel` `native_view` `2/2`; `forma-runtime` `native_view` `2/2` (`ir_roundtrip` + `native_view_occluding_hit_test_and_clipped_off_view`); `native_view_rounded_clip_ssim` `ok` (`SSIM >= 0.99`); `forma-platform` `hybrid` `12/12` (incl. separate `HarmonyOS-PC` & `HarmonyOS-Mobile`, `Wayland` & `X11`); `FORMA_OHOS_ABI_VERSION == 2` frozen | PASS (local); `PENDING-HARDWARE-*`, `PENDING-SDK-VERIFY-WIN32`, `NEEDS-ABI-V3` |
| `SPEC-V4-06-AC2` | Video external texture GPU counter probe asserts `readPixels` / `memcpy` calls `== 0` | T1 (`1ff197c`+`a3e113d`): `video_texture_zero_cpu_readback` (`forma-kernel`, `forma-render` CPU & real Metal GPU) | `extension::tests::video_texture_zero_cpu_readback_counters` `ok`; `cpu_backend::tests::video_texture_zero_cpu_readback_cpu_probe` `ok`; `gpu::tests::video_texture_zero_cpu_readback` `ok` | PASS (local Metal) |
| `SPEC-V4-06-AC3` | macOS/iOS swapchains support `DisplayP3` / `Rgba16Float`; `forma-design` preserves P3 floats without truncating to sRGB8 | T2 (`9e777f0`+`4fb0b00`): [`color.rs`](../../crates/forma-design/src/color.rs), `macos`/`ios` `CAMetalLayer` CoreGraphics FFI, `gpu_window.rs` | `forma-design` `115+3` + `no_std` build clean (`design_preserves_display_p3_floats_in_dtcg_and_theme` `ok`, clears stale `wide_colors` on partial overlay); `macos_main_thread` `12/12`; `aarch64-apple-ios-sim --features gpu` `cargo check` clean | PASS (local Metal) |
| `SPEC-V4-06-AC4` | 1000-frame 3-`BackdropBlur` (1 nested) stress test: `CommandEncoder == 1`, `queue.submit == 1`, damaged dirty-rect skips outside blurs | T2 (`9e777f0`+`4fb0b00`): [`dual_kawase.rs`](../../crates/forma-render/src/dual_kawase.rs), `gpu.rs`, `gpu_window.rs` (`three_blurs_including_nested_encode_in_single_command_encoder`, `dirty_rect_outside_blur_halo_skips_blur_passes`, `damaged_frame_preserves_fallback_backdrop_blur`) | `W41-T2 1000-frame counters: forma_encoders=1 forma_submits=1 encoded_blurs=3 vello_internal_submits=2`; `forma-render --features gpu` `66/66` (`67/67` post-T3 fix) | PASS (local Metal); `UPSTREAM-VELLO-0.9-ENCODER` (Ruling 9) |
| `SPEC-V4-06-AC5` | `forma capture --check --backends cpu,gpu,web` exits `0`, all scenes `max_channel_diff <= 2` & `SSIM >= 0.995`; deterministic atlas hash across insertion orders | T3 (`3d284aa`+`ac2f511`): [`glyph_atlas.rs`](../../crates/forma-render/src/glyph_atlas.rs), [`tests/goldens/`](../../tests/goldens/), [`manifest.json`](../../tests/goldens/manifest.json), [`ADR-011`](../adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md) addendum (`forma-cli` `default = ["gpu"]`) | `glyph_atlas_packing_is_independent_of_insertion_order` `ok`; **per-backend self-regression** (`capture --check --backends cpu,gpu,web` compares each backend against its **own** committed golden under `tests/goldens/{cpu,gpu,web}/*.png`): macOS Metal+Chrome exit `0` — `task-3-report.md:289` observed `gpu/default` `max_channel_diff=1, mean_abs_err=0.00009114583333333334, ssim=0.999999962908225` (other 6 scenes `0 / 1.0`), and orchestrator Stage E (`task-2258`) observed `7/7` at `max_channel_diff=0, mean_abs_err=0.0, ssim=1.0` (up to 1-LSB Metal rounding jitter, well within `<= 2` / `>= 0.995`); **cross-backend** `cpu` vs `gpu` `primitives.png` after `dual_kawase.rs` `ALPHA_BLENDING` fix improved `max_channel_diff` `216 -> 6`, `mean_abs_err` `2.124 -> 0.132`, `ssim=0.999652` (remaining `6`-LSB difference at rounded border AA edge `(144, 24)`); `tests/goldens/` `152 KiB < 200 KiB`; Podman offline `forma-cli` build + `capture --check --backends cpu` exit `0` | PASS (macOS Metal+Chrome; Podman CPU); `PENDING-LOCAL-ICD-CHROME-PODMAN` (Ruling 11) |
| `SPEC-V4-06-AC6` | `accesskit_wire` lossless round-trip (`LiveRegion`, `AxRelation`, `agent_actions`); 8-OS `@eN` bridges execute real semantic actions | T4 (`6a6bbd7`+`23a8f43`): Wire v4 atomic upgrade (`ACCESSKIT_WIRE_VERSION = 4`), all 8 OSes + Web ARIA + `bindings/forma-uniffi` + `FormaIosHost` | `forma-kernel` `144/144` (`11,010 LOC`), `forma-runtime` `359/359`, `forma-platform` `253+17` + `wasm32` (`accesskit_decode` `5/5`), `forma-ax` `169+82` (`server_tests` `62/62`), `forma-uniffi` `33/33`, `swift test` `15/15` (`bridgeMapRoleCoversAllIosAxTraitNames` `ok`) | PASS (local); `NEEDS-ABI-V3`, `x86_64-pc-windows-gnu` 9 pre-existing `win32/ffi.rs` errors flagged |
| `SPEC-V4-06-AC7` | `bash scripts/e2e-governance-smoke.sh` green covering `inspect_tree` + HITL ticket issue/redeem + mutating action + A2UI sandbox + `LiveAxBridge` SSE | T4 (`6a6bbd7`): [`e2e-governance-smoke.sh`](../../scripts/e2e-governance-smoke.sh) + [`governance_e2e.rs`](../../crates/forma-ax/tests/governance_e2e.rs) | **3/3 legs GREEN**: Leg A stdio (`eid=@e2`, `checked -> unchecked`, `applied=1`, `records=4`, chain valid), Leg B HTTP+SSE (`401` gate, `event: semantics_diff`, `records=2`, chain valid), Leg C `governance_e2e` `3/3` (`HitlLedger::redeem` + replay reject, A2UI 5 rejects, 30 Hz SSE, `verify_dir` tamper detect) | PASS (local) |
| `SPEC-V4-06-AC8` | `.github/workflows/platform-matrix.yml` passes `actionlint` with zero `exit 0` skips and zero `continue-on-error: true` | T5 (*this commit*): [`platform-matrix.yml`](../../.github/workflows/platform-matrix.yml) (9 distinct platform jobs + `matrix-summary`, triggers: `30 4 * * *`, PR `main`/`release/**`, `workflow_dispatch`) | `/Users/rs/go/bin/actionlint` & `! grep -rnE "exit 0.*skip\|continue-on-error:\s*true"` & Python 10-job/0-skip checks run in T5 verification (`ios-simulator` uses `--skip-rquickjs`; 3 gated jobs exit `2` `runner-pending`). Remote GitHub Actions run ID: **Pending remote CI execution** | PASS (static lint); remote run ID `PENDING-CI-MATRIX-RUN` |
| `SPEC-V4-06-AC9` | Dual-OS exit gate all green and `wave-41-re-audit-packet.md` produced | *this packet* + **Pending Wave 41 Exit Gate** (Section 5) | Packet complete for T1–T5; final branch-wide dual-OS exit gate (`fmt`, `clippy`, macOS+Podman `cargo test --workspace`, `no_std`, `gpu`, `wasm32`, `arch-lint`, `codegen-ir`, `check-web-e2e.sh`, OHOS `.so`, `AGENTS.md <= 3000`) awaits execution after T5 commit | **Pending Wave 41 Exit Gate** |

---

## 3. Fake-Green (`FG-01..FG-28`), Platform Cliff (`PC-01..PC-11`) & Idle Capability (`54/54`) Closure Index

Upstream authority: [`TASK-CHARTER.md`](../sdd/v4/TASK-CHARTER.md) §2.2–§2.4.

### 3.1 Fake-Green Closure (`FG-01..FG-28`, 28/28 addressed in code; hardware/remote CI tags disclosed in §4)

| IDs | Closed By (Wave / Spec) | Verification Anchor |
| --- | --- | --- |
| `FG-01` | W37 / `SPEC-V4-02-R5` (`a9f9000`) | Zero `location.hash` in `examples/forma-shell-web-demo/src/web.rs`; `WebNavigationHost` (`PENDING-CI-WEB-CDP` for live `push_route` + `history.back()`) |
| `FG-02` | W37 / `SPEC-V4-02-R4` (`b4bef5e`) + W41-T4 (`6a6bbd7`) | Pure-Rust AT-SPI2 D-Bus 1.0 bridge + `GetAttributes`/`GetRelationSet` (`PENDING-CI-LINUX-DBUS` for external `dbus-daemon`) |
| `FG-03`, `FG-28` | W37 / `SPEC-V4-02-R3` (`ede3e63`, `8252f24`) + W41-T4 (`23a8f43`) | `CommDlgExtendedError`, 4 UIA patterns + `catch_unwind`, `pipe://` attach, `LIVE_SETTING_*` asserts (`PENDING-CI-WINDOWS`, plus Final Fix Wave `win32/ffi.rs` gnu errors) |
| `FG-04`, `FG-05`, `FG-06`, `FG-08`, `FG-09`, `FG-12`, `FG-13`, `FG-23`, `FG-24`, `FG-25`, `FG-26` | W36 / `SPEC-V4-01-R1..R2` (`6d1b4ff`) | Zero `SKIPPED (no GPU adapter)`, zero `MainThreadMarker` silent return, zero `test_clipboard` mocks, fail-closed `check-android.sh`, PR-blocking `ci.yml` (`PENDING-CI-{MACOS,WINDOWS,REMOTE}`) |
| `FG-07`, `FG-20` | W38 / `SPEC-V4-03-R1` (`47c5c3b..4c22792`) | Wayland `SceneDirect` + zero `pixels.copy_from_slice` + PR-blocking `weston` CI step (`PENDING-LOCAL-ICD`) |
| `FG-10` | W36 (`6d1b4ff`) + W38 (`7824422..47c5c3b`) | `forma_ohos_abi_version` (`1 -> 2` in W39), `AbortBuffer` guard, dynamic `dlopen("libvulkan.so")` probe (`PENDING-HARDWARE-OHOS`) |
| `FG-11` | W36 / `SPEC-V4-01-R2` (`6d1b4ff`) | Zero `gpu_available: true` in `crates/forma-platform/src/`; real probe & device-lost recovery |
| `FG-14` | W37 (`5e7e268`, `17208d9`) + W41-T5 (`platform-matrix.yml`) | `check-ios-sim.sh --run-sim --skip-rquickjs` (`iPhone 18 Pro` `checks=68`) + 9-job honest matrix (`PENDING-CI-IOS-SIM`, `runner-pending` for Android/OHOS) |
| `FG-15`, `FG-16`, `FG-17`, `FG-18` | W36 / `SPEC-V4-01-R4` (`6d1b4ff`) | Real `DwmFlush`, `CVDisplayLink`, `OH_NativeVSync_RequestFrame` drivers (`120 Hz ±5%`) |
| `FG-19` | W36 / `SPEC-V4-01-R3..R4` (`51e5ae2`) | Fail-loud wasm32 `ComputePool`, real `elapsed_in_frame_ns`, dirty-subgraph `flushRx` |
| `FG-21`, `FG-22` | W38 (`ba13908..4d11964`) + W41-T3 (`3d284aa`, `ac2f511`) | Real WebGPU/WebGL2/Canvas2D paths + deterministic `glyph_atlas.rs` + live `cpu,gpu,web` goldens |
| `FG-27` | W36 (`6d1b4ff`) + W41-T4 (`6a6bbd7`) | macOS main-thread tests + `--matrix-dlp` + 3-leg `scripts/e2e-governance-smoke.sh` |

### 3.2 Platform Cliff Closure (`PC-01..PC-11`, 11/11)

- `PC-01` (`gpu_backend_fallback_rendergraph`): W36 + W38 (`SceneDirect` Wayland/X11/OHOS/Web) + W41-T2 (single-encoder HDR/P3 blur)
- `PC-02` (`a11y_semantic_tree_ai`): W37 (AT-SPI2/UIA/iOS) + W41-T4 (Wire v4 `LiveRegion`/`AxRelation`/`agent_actions` across all 8 OSes + Web + UniFFI)
- `PC-03` (`os_shell_tray_menu_hotkey`): W39-T5 (`WindowChromeSpec`, tray, hotkeys, `platform_capabilities_never_fake_ok` `9/9`)
- `PC-04` (`clipboard_drag_drop`): W39-T2 (rich clipboard + DnD, `clipboard-png` gated off slim)
- `PC-05` (`system_dialogs_notif_perm_deeplink`): W37-T4/T6 + W39-T5 (dialogs, XDG Portal, notifications, permissions, `forma-runtime::router`)
- `PC-06` (`mobile_safe_area_foldable`): W37-T3 + W39-T6 (`SafeAreaInsets`, `FoldPosture`, OHOS ABI v2, Android/iOS hooks)
- `PC-07` (`theme_dark_mode_tokens`): W40-T1 (`ThemeProvider`, Linux Portal, OHOS deduplicated dark mode, Android high-contrast)
- `PC-08` (`ime_composition_preedit`): W37-T1 + W39-T3 (Web `<input>` anchor `161.5px`, macOS `characterIndexForPoint`, iOS `UITextInput` geometry)
- `PC-09` (`input_multimodal_pointer_key`): W37-T2 + W39-T1 (`NativeEvent`, `GestureArena::set_viewport`, OHOS Key/Mouse/Axis)
- `PC-10` (`frameless_titlebar_backdrop`): W37-T2 + W39-T5 (`WindowChromeSpec`, DWM/CSD; OHOS inline `EntryAbility.js` tracked under `NEEDS-ABI-V3`)
- `PC-11` (`animation_vsync_interrupt`): W36-T7 (`DwmFlush`, `CVDisplayLink`, `OH_NativeVSync`) + W37-T1 (iOS ProMotion `120 Hz`)

### 3.3 Idle Capability Harvest (`18` anchors / `54` pairs)

All `54/54` `(cross_ref_tag, platform)` pairs are verified by [`tests/parity/tests/idle_harvest_matrix.rs`](../../tests/parity/tests/idle_harvest_matrix.rs) (`3/3` passed in W40-T1 `d0fa7f0`, re-verified green in W41-T4 `6a6bbd7` in `7.17s`).

---

## 4. Honest Cross-Platform Gap Register (`runner-pending`, `PENDING-*`, `NEEDS-*`, `UPSTREAM-*`)

| Category | Exact Tag / Item | Affected Scope | Honest State & Required Action |
| --- | --- | --- | --- |
| **Matrix `runner-pending` (3/9 jobs)** | `android-emulator` | `arm64-v8a` / `pixel7_api35` ([`check-android-run.sh`](../../scripts/check-android-run.sh)) | `ubuntu-latest` x86_64 KVM cannot run `arm64-v8a`; runs fail-closed `check-android.sh`, emits `::error title=runner-pending::`, exits `2` until self-hosted `android-api35` runner + `HAS_ANDROID_RUNNER=true` (`ANDROID_SDK_HOME`/`ANDROID_NDK_HOME`/`ANDROID_JAVA_HOME`). Fork PRs isolated. |
| **Matrix `runner-pending` (3/9 jobs)** | `harmonyos-mobile` | `Mate 90 Pro`, `--hdc-port 10002`, `--out "$RUNNER_TEMP/ohos-mobile-hap"`, `com.forma.ohoshost.mobile` | Emits `runner-pending` and exits `2` until self-hosted DevEco Studio runner (`self-hosted,ohos,mobile`) + `HAS_OHOS_MOBILE_RUNNER=true`. Fork PRs isolated. |
| **Matrix `runner-pending` (3/9 jobs)** | `harmonyos-pc` | `MateBook Pro` / `2in1`, `--hdc-port 10003`, `--out "$RUNNER_TEMP/ohos-pc-hap"`, `com.forma.ohoshost.pc` | Distinct job from Mobile; emits `runner-pending` and exits `2` until self-hosted DevEco Studio runner (`self-hosted,ohos,pc-2in1`) + `HAS_OHOS_PC_RUNNER=true`. Fork PRs isolated. |
| **Wave 41 Ruling 9** | `UPSTREAM-VELLO-0.9-ENCODER` | `forma-render/src/gpu.rs` (`vello 0.9.0`) | Forma consolidates all Forma-owned passes into `forma_encoders=1 forma_submits=1`. `vello 0.9.0`'s private `wgpu_engine::run_recording` still submits its own encoder per non-empty vector segment (`vello_internal_submits=2` in 3-blur interleaved test) and rasterizes to 8-bit `Rgba8`. |
| **Wave 41 Ruling 11** | `PENDING-LOCAL-ICD-CHROME-PODMAN` | Podman Linux (`rust:1.99-trixie`) | Lacks Vulkan ICD and Chrome/Chromium locally. Podman runs `forma-cli` build + `capture --check --backends cpu`; live `cpu,gpu,web` runs on macOS Metal+Chrome and CI `linux-wayland`/`web-cdp`. |
| **Wave 41 T4 Flag (Final Fix Wave)** | `win32/ffi.rs` `x86_64-pc-windows-gnu` (9 errors) | [`crates/forma-platform/src/win32/ffi.rs`](../../crates/forma-platform/src/win32/ffi.rs) lines `1758`, `3230-3239`, `3282` | Discovered during W41-T4 cross-check (outside T4 diff; T4 `LIVE_SETTING_*` asserts passed): `FreeLibrary` unresolved import (`:3282`), `c_void` not in scope (6× `:3230-3239`), `GUID ==` unsupported (2× `:1758`). Tracked for Wave 41 Final Fix Wave before Windows CI merge. |
| **Windows Portability & Cross-Driver AA** | `PENDING-CI-WINDOWS` / `PENDING-CI-MATRIX-RUN` | [`e2e-governance-smoke.sh`](../../scripts/e2e-governance-smoke.sh), [`platform-matrix.yml`](../../.github/workflows/platform-matrix.yml) (`windows`, `linux-wayland`) | (1) `scripts/e2e-governance-smoke.sh` uses POSIX `mktemp -d /tmp/...` and `target/debug/forma` without `.exe` / `cygpath -w` (pre-existing outside T5 scope, also invoked by `ci.yml`). (2) `windows` (DX12 WARP) and `linux-wayland` (Lavapipe) run `capture --check --backends cpu,gpu` against `tests/goldens/gpu/*.png` baselined on macOS Metal (`ac2f511`); cross-driver AA differences `> 2` must be verified on first remote run. (`windows` job pins `actions/setup-python@v5` `3.12` and probes working `python`/`python3`.) |
| **OHOS ABI v2 Freeze** | `NEEDS-ABI-V3` | `bindings/forma-ohos-napi/src/capi.rs` (`FORMA_OHOS_ABI_VERSION == 2`), [`build-ohos-host.sh`](../../scripts/build-ohos-host.sh) | ABI v2 stays frozen. Live ArkTS `deviceInfo.deviceType`, `ContrastMode::High`, `ArkUI_NodeContentHandle*`, and ArkTS a11y push/callback exports require a future atomic ABI v3 bump; inline `EntryAbility.js` omits `setFormFactor`/`applyPcWindowChrome`. |
| **OHOS Harness Caveat** | `test-ohos-hap.sh:1612` | [`scripts/test-ohos-hap.sh`](../../scripts/test-ohos-hap.sh) | Asserts exact `FORMA_TEST_RESULT passed=26 failed=0`. Unchanged in W41-T1/T4 (no new OHOS selftest added); update if future tasks add `harmonyos::*` tests. |
| **iOS CI Flag** | `ios-simulator --skip-rquickjs` | [`scripts/check-ios-sim.sh`](../../scripts/check-ios-sim.sh) | `platform-matrix.yml` passes `--skip-rquickjs` until `scripts/check-ios-rquickjs.sh` runs reliably on hosted `macos-latest`. |
| **WASM Headroom Tight** | `+3,219 B` (`0.25%`) | [`scripts/check-web-e2e.sh`](../../scripts/check-web-e2e.sh) | W41-T4 measured `1,255,072 / 1,258,291 B`. Keep non-Web code strictly `#[cfg]`-gated off `wasm32`. |
| **Pre-existing Test / Tooling Tags** | `PENDING-PREEXISTING-INSPECT-NO-MCP-E2E` | [`forma_inspect_e2e.rs`](../../apps/forma-inspect/tests/forma_inspect_e2e.rs) (`:401`) vs [`log_pane.rs`](../../apps/forma-inspect/src/ui/log_pane.rs) (`:58`) | Fails under `--no-default-features` against pre-existing `2b47a73` fail-closed A2UI stub (`lib 25/0`, `bin 4/0` pass). |
| **Carry-Over CI/Local Tags (W36–W40)** | `PENDING-CI-{MACOS,WINDOWS,REMOTE,IOS-SIM,LINUX-DBUS,WEB-CDP,MIRI,ASAN-LSAN,BENCH,OHOS-SDK,MATRIX-RUN}`, `PENDING-LOCAL-{ICD,XVFB,MIRI,ASAN}`, `PENDING-TSC-LOCAL`, `PENDING-WIN32-HOST`, `PENDING-LIVE-DESKTOP`, `PENDING-FULL-XIM`, `PENDING-WORKBENCH-ACCENT`, `PENDING-PODMAN-W40-EXIT`, `PENDING-SDK-VERIFY-WIN32` | W36–W41 docs | Remote CI runs / local tool gaps honestly retained until first green remote GitHub Actions execution. |
| **Physical Hardware Tags** | `PENDING-HARDWARE-{ANDROID,ANDROID-JNI,IOS,IOS-SIM,OHOS,OHOS-PC,OHOS-MOBILE,LINUX-PORTAL,MACOS-WEBKIT,WIN32-WEBVIEW2,WAYLAND-COMPOSITOR,X11-XVFB}` | 8 platforms | All unverified native/hybrid paths return honest `Err(FormaError::CapabilityDenied)`, zero fake `Ok(())`. |
| **Stage 6C Snapshot Warning** | `historical-stage6c-snapshot` (`7ce1ce9`) | [`android`](evidence/android/manifest.json), [`ios`](evidence/ios/manifest.json), [`harmonyos-mobile`](evidence/harmonyos-mobile/manifest.json), [`harmonyos-pc`](evidence/harmonyos-pc/manifest.json), [`linux`](evidence/linux/manifest.json), [`macos`](evidence/macos/manifest.json), [`web`](evidence/web/manifest.json), [`windows`](evidence/windows/manifest.json) | All 8 manifests explicitly carry `"status": "historical-stage6c-snapshot"` at commit `7ce1ce93633ce0b414bc9506edac24d9b1791890`. They are **NOT** Wave 41 `L3/L4` proof. |
| **Legacy Workflow Hygiene** | `e2e-cron.yml:51` | `.github/workflows/e2e-cron.yml` | Still hardcodes `wasm-bindgen-cli --version 0.2.130` (outside W41-T5 scope). `platform-matrix.yml` uses `ci.yml`'s `Cargo.lock` resolver instead. |

---

## 5. Runtime Footprint, Binary Size & Golden Metrics Snapshot

| Metric | Limit / Redline | W38 (`df0015e`) | W39 (`e7a5504`) | W40 (`654108b`) | W41 T1–T4 Shipped | **Pending Wave 41 Exit Gate** |
| --- | --- | :---: | :---: | :---: | :---: | :---: |
| Final Branch HEAD SHA | — | `df0015e` | `e7a5504` | `654108b` | `23a8f43` (pre-T5) | *pending final exit-gate SHA* |
| Core crates (`ADR-018`) | `== 11` | `11` | `11` | `11` | `11` (`arch-lint` clean) | *pending final `arch-lint`* |
| `forma-kernel` LOC | `< 15,000` | — | `10,078` | `10,138` | `11,010` (`144/144`, `no_std`) | *pending final `wc -l`* |
| `AGENTS.md` chars | `<= 3,000` | `2,841` | `2,841` | `2,841` | `2,841` | *pending final `wc -m`* |
| `forma-shell-web-demo` `total_gz9` | `<= 1,258,291 B` | `1,250,620 B` (`-Oz`) | `1,237,063 B` (`-O1`) | `1,236,745 B` (`-O1`) | `1,255,072 B` (`-O1`, `+3,219 B`, `forma-ts` `14/14`) | *pending final `check-web-e2e.sh`* |
| `libforma_ohos_napi.so` stripped | `<= 2,500,000 B` | `2,296,120 B` | `2,338,096 B` | `2,338,928 B` | ABI v2 frozen (not rebuilt post-T4) | *pending final `build-ohos-host.sh` bytes* |
| 100k Fenwick `p50 / p95 / p99` | `p95 <= 1.0 ms` | — | — | `0.000542 / 0.000625 / 0.000708 ms` | unchanged | *pending final bench if re-run* |
| `tests/goldens/` total size | `< 200 KiB` | — | — | — | `152 KiB` (7 PNGs + `manifest.json`) | *verified at T3 (`ac2f511`)* |
| `capture --check --backends cpu,gpu,web` | `max_diff <= 2`, `SSIM >= 0.995` (per-backend self-regression) | — | — | — | Self-regression (each backend vs own `tests/goldens/{cpu,gpu,web}/*.png`): `task-3-report.md:289` `gpu/default` `max_diff=1, ssim=0.999999962908225` (6 other scenes `0 / 1.0`); Stage E `task-2258` `7/7` `0 / 1.0` (1-LSB Metal jitter); Podman CPU `0 / 1.0`. Cross-backend `cpu` vs `gpu` `primitives.png`: `max_diff` `216 -> 6` (AA edge `(144, 24)`), `mean_abs_err` `2.124 -> 0.132`, `ssim=0.999652` | *pending final exit-gate re-run* |
| 1000-frame 3-blur (1 nested) | `forma_encoders == 1`, `forma_submits == 1` | — | — | — | `forma_encoders=1 forma_submits=1 encoded_blurs=3 vello_internal_submits=2` | *verified at T2 (`4fb0b00`)* |
| Workspace tests (macOS / Podman Linux) | `0 failed` | `1521/0` (macOS) | Core suites green both OSes | `1616/0` (T4 macOS) | T4 per-crate: kernel `144`, runtime `359`, platform `253+17`, ax `169+82`, render+gpu `67`, design `115+3`, uniffi `33`, Swift `15/15` | *pending final macOS & Podman Linux workspace counts* |
| `platform-matrix.yml` run IDs & summary | 9/9 jobs + summary | — | — | — | Workflow created in T5; not yet pushed/run | *pending remote GitHub Actions run ID & `platform-matrix-summary.json`* |

---

## 6. Fresh 4-Stage Red-Team Re-Audit Checklist & Inputs

Maps directly to baseline [FINAL_AUDIT_REPORT.md](../../.audit/FINAL_AUDIT_REPORT.md):

- **Baseline Artifacts:** [`FINAL_AUDIT_REPORT.md`](../../.audit/FINAL_AUDIT_REPORT.md), [`repo_map.json`](../../.audit/repo_map.json), [`cross_redteam.json`](../../.audit/cross_redteam.json), [`func_F1.json`](../../.audit/func_F1.json), [`func_F2.json`](../../.audit/func_F2.json), [`func_F3.json`](../../.audit/func_F3.json), [`func_F4.json`](../../.audit/func_F4.json), [`func_F5.json`](../../.audit/func_F5.json), [`tech_T1.json`](../../.audit/tech_T1.json), [`tech_T2.json`](../../.audit/tech_T2.json), [`tech_T3.json`](../../.audit/tech_T3.json), [`tech_T4.json`](../../.audit/tech_T4.json), [`tech_T5.json`](../../.audit/tech_T5.json), [`ref_cross_ref_tags.json`](../../.audit/ref_cross_ref_tags.json), [`ref_native_api_fingerprints.json`](../../.audit/ref_native_api_fingerprints.json).
- **Stage 1 (Repo Map & Boundaries):**
  - `cargo run -q -p forma-cli -- arch-lint`
  - `cargo run -q -p forma-cli -- codegen-ir --check`
  - `cargo run -q -p forma-cli -- codegen-ir --check-widget-catalog`
  - `cargo build -p forma-kernel --no-default-features`
  - `cargo build -p forma-design --no-default-features`
  - `wc -m < AGENTS.md` (`<= 3000`) & `find crates/forma-kernel -name '*.rs' | xargs wc -l` (`< 15000`)
- **Stage 2 (Functional Domain `F1..F5`):**
  - [`idle_harvest_matrix.rs`](../../tests/parity/tests/idle_harvest_matrix.rs), [`i18n_rtl_shaping.rs`](../../tests/parity/tests/i18n_rtl_shaping.rs), `platform_capabilities_never_fake_ok`
  - [`check-web-e2e.sh`](../../scripts/check-web-e2e.sh), [`check-ios-sim.sh`](../../scripts/check-ios-sim.sh), [`check-android-run.sh`](../../scripts/check-android-run.sh), [`build-ohos-host.sh`](../../scripts/build-ohos-host.sh) (PC vs Mobile split)
- **Stage 3 (Technical Domain `T1..T5`):**
  - `cargo run -q -p forma-cli -- capture --check --backends cpu,gpu,web` + [`tests/goldens/`](../../tests/goldens/)
  - `forma bench --runs 3 --items 1000 --frames 24 --check --max-p95-ms 50.0 --json`
  - `forma bench --variable-height --items 100000 --frames 500 --json`
  - `three_blurs_including_nested_encode_in_single_command_encoder`, `video_texture_zero_cpu_readback`, `miri` & `asan-lsan` CI jobs
- **Stage 4 (Cross Red-Team Anti-Fake-Green):**
  - [`e2e-governance-smoke.sh`](../../scripts/e2e-governance-smoke.sh) (stdio + HTTP/SSE + `governance_e2e.rs`)
  - [`ci.yml`](../../.github/workflows/ci.yml) + [`platform-matrix.yml`](../../.github/workflows/platform-matrix.yml) (`actionlint` + `! grep -rnE "exit 0.*skip|continue-on-error:\s*true"`)
  - Forbidden-pattern sweeps: `SKIPPED (no GPU adapter)`, `MainThreadMarker::new() else { return;`, `test_clipboard`, `gpu_available: true`, `TARGET_RENDER_WIDTH = 540`, `kHalfScaleThreshold = 1024`, `location.hash` in web demo, `pixels.copy_from_slice` in wayland, `frame_ms = 2.1`
