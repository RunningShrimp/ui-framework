# Wave 36 Acceptance Gate Log (`SPEC-V4-01`)

- **Spec:** `docs/sdd/v4/SPEC-V4-01-CI-TRUTH-GPU-RESILIENCE-AND-KERNEL-SCHED.md`
- **Branch:** `feat/wave36-ci-truth-gpu-resilience-and-kernel-sched`
- **Pre-commit HEAD (Tasks 1–6 complete):** `51e5ae2` (`fix(runtime,ts): fail-loud wasm ComputePool, measure real frame elapsed_ns, and optimize flushRx`)
  - Note: This gate log is committed together with Wave 36 Task 7 immediately on top of `51e5ae2`.
- **Host OS / Toolchain:** macOS (arm64), `rustc 1.99.1 (58cf8f9c3 2026-10-13)`
- **Linux Container:** `docker.io/library/rust:1.99-trixie` via `/opt/homebrew/bin/podman`
- **Search Tool Note:** `rg` (ripgrep) is not installed on the local macOS host; `git grep -n -E` was executed as the local equivalent. Run the `rg -n` variants on CI runners where ripgrep is installed.

## Task Completion Baseline

- Tasks 1–6 (`f790f06`, `2a7fbbd`, `57ab167`, `f40a188`, `315e763`, `36c8a6a`, `c4709ab`, `51e5ae2`) are committed on this branch and verified below.
- Task 7 adds `VsyncDriver` / `VsyncSource` / `VsyncFallbackReason` / `VsyncPacer`, `Win32VsyncDriver` (`DwmFlush` / `DwmGetCompositionTimingInfo`), `MacVsyncDriver` (`CVDisplayLink`), `OhosVsyncDriver` (`OH_NativeVSync_RequestFrame`), and this gate log.

## `SPEC-V4-01` AC1–AC10 Results

| AC | Criterion | Command Executed | Exit Code | Key Output / Evidence | Status |
| --- | --- | --- | --- | --- | --- |
| **AC1** | Zero `"SKIPPED (no GPU adapter)"` in `crates/` | `git grep -n "SKIPPED (no GPU adapter)" crates/` (`rg` unavailable locally) | `1` (negated gate: `0`) | 0 matches | **PASS** (local) |
| **AC2** | Zero `MainThreadMarker::new() else { return;` in `crates/forma-platform/src/macos/`; macOS main-thread tests actually execute | `git grep -n "MainThreadMarker::new() else { return;" crates/forma-platform/src/macos/` + `cargo test -p forma-platform --features gpu` | grep `1` (negated `0`); test `0` | 0 matches; `macos_main_thread tests: 7/7 passed` (default) and `8/8 passed` (`--features gpu`) | **PASS** (local); remote GitHub Actions macOS log `PENDING-CI-MACOS` |
| **AC3** | Zero `test_clipboard` in `{macos,win32}/bridge.rs`; real clipboard integration tests | `git grep -n "test_clipboard" crates/forma-platform/src/macos/bridge.rs crates/forma-platform/src/win32/bridge.rs` | `1` (negated gate: `0`) | 0 matches; `tests/win32_clipboard.rs` compiles (0 tests on macOS host) | **PASS** (local); live Win32 execution `PENDING-CI-WINDOWS` |
| **AC4** | Zero `continue-on-error: true` in `.github/workflows/ci.yml`; PR-blocking jobs present; `check-android.sh` fails closed | `git grep -n -E "continue-on-error:\s*true" .github/workflows/ci.yml`; `grep -nE "matrix-dlp\|gtk-ffi\|gpu\|cdp\|smoke\|windows" .github/workflows/ci.yml`; `ANDROID_NDK_HOME=/nonexistent bash scripts/check-android.sh` | grep `1` (negated `0`); script `1` (expected fail-closed) | 0 `continue-on-error: true` hits; `ci.yml` includes `windows-latest`, `matrix-dlp`, `gtk-ffi`, `gpu check/test`, `windows dx12 warp check`, `web-cdp-smoke`; `check-android.sh` exits `1` with `ERROR —— 未检测到有效的 Android NDK` | **PASS** (local); live CI run of `gtk-ffi`/Windows GPU/Web CDP `PENDING-CI-REMOTE` |
| **AC5** | Zero `gpu_available: true` in `crates/forma-platform/src/`; GPU probe & recovery tests pass | `git grep -n -E "gpu_available:\s*true" crates/forma-platform/src/`; `cargo test -p forma-render --features gpu -- --nocapture gpu_window::tests::device_lost_recreates_device_and_increments_generation gpu_window::tests::surface_lost_rebuilds_and_increments_generation gpu::tests::m1_probe_reports_truth_per_environment` | grep `1` (negated `0`); test `0` | 0 matches; `forma-render --features gpu` 53/53 passed, incl. `device_lost_recreates_device_and_increments_generation`, `surface_lost_rebuilds_and_increments_generation`, `m1_probe_reports_truth_per_environment` | **PASS** (local) |
| **AC6** | `forma-ohos-napi` exports `forma_ohos_abi_version() == 1`; no empty `ohos-napi = []`; `FlushBuffer` error aborts buffer once | `cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml`; `grep -n "ohos-napi" bindings/forma-ohos-napi/Cargo.toml`; `cargo test -p forma-platform -- flush_buffer_error_aborts_buffer_exactly_once abort_buffer_null_pointer_guards_skip_ffi_call` | `0` / `0` / `0` | `forma_ohos_napi`: 10/10 passed (`capi_exports_abi_version_one ... ok`); only line `4:name = "forma-ohos-napi"` (no empty feature); `flush_buffer_error_aborts_buffer_exactly_once ... ok` and `abort_buffer_null_pointer_guards_skip_ffi_call ... ok` | **PASS** (local); OHOS device `dlsym`/HAP `PENDING-HARDWARE-OHOS` |
| **AC7** | 100k chained `Memo` does not overflow stack and `Owner::drop` reclaims all slots; `forma-kernel` builds `no_std` | `cargo test -p forma-kernel reactive_100k_chain_does_not_overflow_and_owner_drop_reclaims_all_slots`; `cargo build -p forma-kernel --no-default-features` | `0` / `0` | `reactive::tests::reactive_100k_chain_does_not_overflow_and_owner_drop_reclaims_all_slots ... ok` (`0.22s`); `no_std` build clean | **PASS** (local) |
| **AC8** | `flush_undo` linear on 10k Signal writes; wasm32/empty `ComputePool` fails loud; `forma-ts` `flushRx` visits dirty subgraph only | `cargo test -p forma-kernel -- --nocapture undo`; `cargo test -p forma-runtime -- --nocapture compute_pool_zero_workers_returns_capability_denied compute_pool_try_submit_rejects_empty_workers`; `(cd packages/forma-ts && npm test)` | `0` / `0` / `0` | `reactive::tests::flush_undo_10k_signals_completes_linearly ... ok` (`0.16s`; `flush_undo` resides in `forma-kernel/src/reactive.rs:2337`, not `forma-runtime`); both `ComputePool` fail-loud tests `ok`; `forma-ts`: `7 pass, 0 fail` incl. `flushRx dirtyQueue visits only affected effect among 1000 unrelated signals` | **PASS** (local) |
| **AC9** | `UnifiedHostLoop::step_once` measures real `elapsed_in_frame_ns > 0`; Win32/macOS/OHOS VSync drivers hit `120 Hz` (`8_333_333 ns ±5%`) | `cargo test -p forma-runtime -- --nocapture unified_host_loop_reports_measured_elapsed_frame_ns unified_host_loop_step_with_host_frame_measures_elapsed_ns unified_host_loop_feeds_measured_elapsed_ns_into_next_reactor_budget`; `cargo test -p forma-platform -- vsync_driver_120hz_period_within_5_percent cv_time_period_ns_validates_indefinite_and_120hz mac_vsync_driver_new_reports_valid_refresh_hz_and_drops_cleanly`; `git grep -n -E "DwmFlush\|CVDisplayLink\|OH_NativeVSync_RequestFrame" crates/forma-platform/src/` | `0` / `0` / `0` | All 3 `forma-runtime` elapsed-time tests `ok`; all 5 `forma-platform` VSync tests `ok` (incl. live macOS `CVDisplayLink` smoke in `0.28s`/`0.36s`); grep hits all 3 platforms (`win32/ffi.rs`, `macos/ffi.rs`, `harmonyos/ffi.rs`) | **PASS** (local); live Win32 `DwmFlush` `PENDING-CI-WINDOWS`, live OHOS `OH_NativeVSync` `PENDING-HARDWARE-OHOS` |
| **AC10** | Full fmt/clippy/test/arch-lint/codegen-ir/wasm32/AGENTS/Podman Linux exit gate | See Wave Exit Gate appendix below | `0` on all gates | macOS workspace: 58 binaries, `1487 passed, 0 failed, 0 ignored`; Podman Linux: 58 binaries, `1447 passed, 0 failed, 0 ignored`; clippy (workspace + wasm32) clean; `arch-lint` 11 crates / 0 violations; `codegen-ir --check` OK; `AGENTS.md` `2841 <= 3000` chars | **PASS** (local) |

## Wave Exit Gate Verbatim Evidence

### 1. Formatting, Clippy, Workspace Tests, `no_std`, GPU, `wasm32`, `arch-lint`, `codegen-ir`

```text
cargo fmt --all --check                                         -> exit 0 (FMT EXIT=0, after formatting Task 7 files; note: macOS `cargo test --workspace` ran just before formatting-only `cargo fmt --all`, while post-`fmt` `forma-platform` VSync/abort tests and Podman Linux `cargo test --workspace` ran after `cargo fmt --all`)
cargo clippy --workspace --all-targets --all-features -- -D warnings
  Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.51s -> exit 0
cargo test --workspace -- --quiet
  macOS aggregate: 58 binaries, 1487 passed; 0 failed; 0 ignored -> exit 0
  (forma-platform lib: 182 passed; 0 failed; forma-render --features gpu: 53 passed; 0 failed;
   forma-platform --features gpu: 185 passed; 0 failed, backdrop 2/2, macos_ime 3/3, macos_main_thread 8/8)
cargo build -p forma-kernel --no-default-features
  Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.02s -> exit 0
cargo check -p forma-render --features gpu
  Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.60s -> exit 0
cargo build -p forma-platform --target wasm32-unknown-unknown
  Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.37s -> exit 0
cargo clippy -p forma-platform --target wasm32-unknown-unknown -- -D warnings
  Finished `dev` profile [unoptimized + debuginfo] target(s) in 11.05s -> exit 0
cargo run -q -p forma-cli -- arch-lint
  arch-lint: clean (11 crates checked, 0 violations) -> exit 0
cargo run -q -p forma-cli -- codegen-ir --check
  codegen-ir --check OK: forma-design parity and Forma-TS IR v2 artifacts match. -> exit 0
test $(wc -m < AGENTS.md) -le 3000
  2841 -> AGENTS.md OK (<=3000) -> exit 0
```

### 2. Podman Linux Verification (`docker.io/library/rust:1.99-trixie`)

Command executed (read-only host registry + mirror config + named volume to avoid tmpfs OOM):

```bash
podman run --rm \
  -v "$PWD:/work" \
  -v "$HOME/.cargo/registry:/usr/local/cargo/registry:ro" \
  -v "$HOME/.cargo/config.toml:/usr/local/cargo/config.toml:ro" \
  -v forma-linux-target:/cargo-target \
  -e CARGO_TARGET_DIR=/cargo-target \
  -w /work \
  docker.io/library/rust:1.99-trixie \
  cargo test --workspace --offline -j 1 -- --quiet
```

```text
Duration: 4m12s -> exit 0
Podman Linux aggregate: 58 binaries, 1447 passed; 0 failed; 0 ignored
forma-platform lib: 146 passed; 0 failed; 0 ignored (includes all three host-compiled vsync_driver_120hz_period_within_5_percent tests)
```

*(Note: an initial parallel attempt without `-j 1` hit Podman VM tmpfs OOM during `forma-runtime-ts` linking (`ld terminated with signal 9 [Killed]`); retrying with `-j 1` and a named volume succeeded cleanly.)*

### 3. Native VSync Symbol Proof

```text
git grep -n -E "DwmFlush|CVDisplayLink|OH_NativeVSync_RequestFrame" crates/forma-platform/src/
  crates/forma-platform/src/harmonyos/ffi.rs:640:    pub fn OH_NativeVSync_RequestFrame(
  crates/forma-platform/src/harmonyos/ffi.rs:739:    let rc = unsafe { OH_NativeVSync_RequestFrame(owned.ptr, Some(ohos_vsync_callback), data) };
  crates/forma-platform/src/macos/ffi.rs:1748:    fn CVDisplayLinkCreateWithActiveCGDisplays(
  crates/forma-platform/src/macos/ffi.rs:1750:    fn CVDisplayLinkSetOutputCallback(
  crates/forma-platform/src/macos/ffi.rs:1755:    fn CVDisplayLinkStart(display_link: *mut CVDisplayLink) -> CVReturn;
  crates/forma-platform/src/macos/ffi.rs:1756:    fn CVDisplayLinkStop(display_link: *mut CVDisplayLink) -> CVReturn;
  crates/forma-platform/src/macos/ffi.rs:1757:    fn CVDisplayLinkGetNominalOutputVideoRefreshPeriod(display_link: *mut CVDisplayLink) -> CVTime;
  crates/forma-platform/src/macos/ffi.rs:1758:    fn CVDisplayLinkRelease(display_link: *mut CVDisplayLink);
  crates/forma-platform/src/win32/ffi.rs:25:    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmFlush,
  crates/forma-platform/src/win32/ffi.rs:1804:    let hr = unsafe { DwmFlush() };
exit=0
```

### 4. Forbidden-Pattern Negated Grep Checks (`git grep` local substitute for `rg`)

```text
! git grep -n "SKIPPED (no GPU adapter)" crates/                                                              -> exit 0 (0 matches)
! git grep -n "MainThreadMarker::new() else { return;" crates/forma-platform/src/macos/                       -> exit 0 (0 matches)
! git grep -n "test_clipboard" crates/forma-platform/src/macos/bridge.rs crates/forma-platform/src/win32/bridge.rs -> exit 0 (0 matches)
! git grep -n -E "gpu_available:\s*true" crates/forma-platform/src/                                           -> exit 0 (0 matches)
! git grep -n -E "continue-on-error:\s*true" .github/workflows/ci.yml                                         -> exit 0 (0 matches)
```

### 5. Remaining Remote CI / Hardware Items (Genuinely Unreachable Locally)

- `PENDING-CI-MACOS`: GitHub Actions `macos-latest` run log for `AC2` / `macos_main_thread`.
- `PENDING-CI-WINDOWS`: Native Windows runner execution of `win32_clipboard`, `windows dx12 warp check`, and `DwmFlush` / `DwmGetCompositionTimingInfo` compilation & live pacing (`AC3`, `AC4`, `AC9`).
- `PENDING-CI-REMOTE`: Remote GitHub Actions runs of Linux `gtk-ffi` + `--features gtk` link check and PR-blocking `web-cdp-smoke` (`AC4`).
- `PENDING-HARDWARE-OHOS`: Real HarmonyOS Mobile / PC 2in1 device `dlsym` check for `forma_ohos_abi_version`, `OH_NativeWindow` abort path, and live `OH_NativeVSync_RequestFrame` pacing (`AC6`, `AC9`).
