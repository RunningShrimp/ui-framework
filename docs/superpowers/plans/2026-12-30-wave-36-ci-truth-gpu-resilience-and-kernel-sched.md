# Wave 36: CI Truth, GPU Resilience & Kernel Scheduler Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Eliminate silent test skips/mocks and hardcoded GPU probes (`P0-1`, `P0-2`), add full GPU device-loss recovery and OHOS ABI version handshake, fix `Owner::drop` leaks / recursive `mark_check_downstream` / quadratic reactive scans / `wasm32` `ComputePool` swallowing (`P0-3`), and wire real frame timing plus native VSync drivers on Windows, macOS, and HarmonyOS.

**Architecture:** `forma-render` introduces `GpuProbeResult` and `DeviceRecoveryState` so all 8 platform backends derive capabilities honestly and recreate `wgpu::Device`/`Queue`/`vello::Renderer` on loss. `forma-kernel` makes `Owner` RAII-safe via `Drop` and converts downstream dirty marking to an explicit stack with O(1) epoch-marked undo deduplication. `forma-runtime` measures true monotonic `elapsed_in_frame_ns` and surfaces `ComputePool` thread unavailability on `wasm32`, while `forma-platform` binds native VSync drivers (`DwmFlush`, `CVDisplayLink`, `OH_NativeVSync`).

**Tech Stack:** Rust 2024, `wgpu 29`, `vello 0.9`, `windows-sys 0.59`, `objc2` (macOS), `wasm-bindgen`/`web_sys`, QuickJS/Node.js (`packages/forma-ts`), GitHub Actions YAML, Podman `rust:1.99-trixie`.

**Spec:** `docs/sdd/v4/SPEC-V4-01-CI-TRUTH-GPU-RESILIENCE-AND-KERNEL-SCHED.md` (with `docs/sdd/v4/TASK-CHARTER.md`)

## Global Constraints

- Core `crates/` strictly locked at **11** (`ADR-018`); `forma-kernel` remains `no_std + alloc` with zero external dependencies.
- Workspace `unsafe_code = deny` (unsafe isolated solely in platform `ffi.rs` and `gpu_window.rs` with `// SAFETY:` comments); zero `unwrap`/`expect` in library code; unified `forma_kernel::FormaError`.
- Flat Rust API: zero `<'a>` borrowed lifetimes returned from public APIs; `NodeId` stays `Copy`.
- Zero new external dependencies unless registered first in `docs/design/DEPENDENCY-REGISTRY.md`.
- `AGENTS.md` strictly `<= 3000` characters; zero `continue-on-error: true` in `.github/workflows/ci.yml`.
- Traces `FG-04..06`, `FG-08..13`, `FG-15..19`, `FG-23..27`, `PC-01`, `PC-11`.

## Verified Baseline at `44aef71`

- `crates/forma-render/src/gpu.rs:1062-1065` (12 sites) and `gpu_window.rs` (2 sites) print `SKIPPED (no GPU adapter)` and silently pass.
- `crates/forma-platform/src/macos/surface.rs:1236-1240,1344,1558,1599-1607,1709`, `ffi.rs:1657`, `bridge.rs:679` silently `return;` when `MainThreadMarker::new()` is `None`.
- `crates/forma-platform/src/macos/bridge.rs:344-366` and `win32/bridge.rs:452-474` swap OS clipboard calls for in-memory `test_clipboard` under `#[cfg(test)]`.
- `.github/workflows/ci.yml:91-95,133-140,146-149` skips Windows GPU, never tests `gtk-ffi`, builds `wasm32` without running tests, omits `--matrix-dlp`; `scripts/check-android.sh:15-24` exits `0` without NDK.
- `win32/surface.rs:652-662`, `macos/surface.rs:990-1002`, `android/surface.rs:368-378`, `ios/surface.rs:444-447` hardcode `gpu_available: true` / unchecked openness.
- `bindings/forma-ohos-napi/Cargo.toml:31` declares empty `ohos-napi = []`; `capi.rs` exports no ABI version function; OHOS `FlushBuffer` error paths omit `AbortBuffer`.
- `crates/forma-kernel/src/reactive.rs:431,978`: `Owner` has no `Drop`, `mark_check_downstream` recurses without cap, `flush_undo` is `O(U^2)`.
- `crates/forma-runtime/src/compute.rs:193-208` swallows `spawn` errors on `wasm32`; `host.rs:208-216` passes `elapsed_in_frame_ns = 0`.

## Review Focus

1. **Cloud CI runners lacking physical GPUs after removing `SKIPPED`**: Windows/Linux CI jobs MUST configure WARP / Lavapipe software adapters and fail loudly if zero adapters enumerate rather than silently skipping (pinned in Tasks 1 & 2).
2. **Double-dispose or drop-after-dispose on `Owner`**: calling `owner.dispose()` explicitly and then letting `Owner::drop` run MUST be strictly idempotent without double-decrementing slot counters (pinned in Task 5).
3. **Re-entrant `DeviceLost` during `recover_device_and_surface`**: if recreation fails twice, state MUST transition cleanly to `DeviceRecoveryState::FailedFallbackCpu` without infinite recursion or panic (pinned in Task 3).
4. **OHOS `FlushBuffer` returning error with invalid/null buffer**: calling `AbortBuffer` MUST guard against null window/buffer pointers and still surface the original `FormaError` (pinned in Task 4).
5. **Monotonic clock returning equal start/end timestamps on fast CPUs**: `UnifiedHostLoop::step_once` MUST use real `MonotonicClock` subtraction (tested with deterministic fake step clock `delta = 1_500_000 ns`) so real elapsed time is never hardcoded to `0` (pinned in Task 6).

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `crates/forma-render/src/gpu.rs` | Remove 12 `SKIPPED (no GPU adapter)` early returns |
| Modify | `crates/forma-render/src/gpu_window.rs` | Remove 2 skips; add `GpuProbeResult`, `DeviceRecoveryState`, `recover_device_and_surface`, device-lost & uncaptured error callbacks |
| Modify | `crates/forma-platform/src/macos/{surface,ffi,bridge}.rs` | Main-thread test harness (remove 7 silent returns); remove `test_clipboard` mock; real GPU probe; `CVDisplayLink` `VsyncDriver` |
| Modify | `crates/forma-platform/src/win32/{surface,bridge}.rs` | Remove `test_clipboard` mock; real GPU probe; `DwmFlush`/DXGI `VsyncDriver` |
| Modify | `crates/forma-platform/src/{android,ios}/surface.rs` | Replace hardcoded `gpu_available: true` / openness check with `GpuProbeResult` |
| Modify | `crates/forma-platform/src/web/canvas.rs` | Register `webglcontextlost` and `webglcontextrestored` listeners |
| Modify | `.github/workflows/ci.yml`, `scripts/check-android.sh` | PR-blocking Windows GPU, Linux `gtk-ffi`, Web CDP smoke, `--matrix-dlp`; non-zero exit when NDK missing |
| Modify | `bindings/forma-ohos-napi/{Cargo.toml,src/capi.rs}`, `crates/forma-platform/src/harmonyos/surface.rs` | Remove empty `ohos-napi = []`, export `forma_ohos_abi_version() -> u32`, call `AbortBuffer` on `FlushBuffer` failure, add `OH_NativeVSync` driver |
| Modify | `crates/forma-kernel/src/reactive.rs` | `Owner::drop`, iterative `mark_check_downstream`, epoch-indexed `flush_undo`, O(1) `detach_deps` |
| Modify | `crates/forma-runtime/src/{compute,host}.rs`, `packages/forma-ts/src/forma.js` | `ComputePool` `wasm32` explicit error, real `elapsed_in_frame_ns`, dirty-queue `flushRx` |
| Create | `docs/acceptance/wave-36-gate-log.md` | Machine-checkable AC1..AC10 verification log |

---

### Task 1: Eliminate Silent GPU Skips, macOS Main-Thread Returns & Clipboard Mocks (`SPEC-V4-01-R1`, `FG-04`, `FG-09`, `FG-23`, `FG-24`, `FG-26`, `FG-27`)

**Files:**
- Modify: `crates/forma-render/src/gpu.rs:1050-1080`
- Modify: `crates/forma-render/src/gpu_window.rs`
- Modify: `crates/forma-platform/src/macos/{surface,ffi,bridge}.rs`
- Modify: `crates/forma-platform/src/win32/bridge.rs:452-474`

**Interfaces:**
- Consumes: `forma_render::gpu::gpu_available()`, OS clipboard APIs (`NSPasteboard`, `OpenClipboard`)
- Produces: strict `assert_gpu_adapter_available()` helper in test module; macOS main-thread executor helper for `#[cfg(test)]`; separated `clipboard_codec` pure unit tests + real OS clipboard integration tests

**Deliverables (产物):**
- Zero-skip GPU tests in `forma-render`
- Main-thread-executed macOS platform tests (7 previously skipped tests run for real)
- Real `NSPasteboard` / `OpenClipboard` integration tests replacing memory `test_clipboard` mocks

**Acceptance Criteria (验收标准):**
- `! rg -n "SKIPPED \(no GPU adapter\)" crates/` exits `0`
- `! rg -n "MainThreadMarker::new\(\) else \{ return;" crates/forma-platform/src/macos/` exits `0`
- `! rg -n "test_clipboard" crates/forma-platform/src/{macos,win32}/bridge.rs` exits `0`

- [ ] **Step 1: Confirm red baseline via grep & test**

Run: `rg -c "SKIPPED \(no GPU adapter\)" crates/; rg -c "MainThreadMarker::new\(\) else \{ return;" crates/forma-platform/src/macos/; rg -c "test_clipboard" crates/forma-platform/src/{macos,win32}/bridge.rs`
Expected: non-zero counts (14 GPU skips, 7+ macOS returns, clipboard mock hits).

- [ ] **Step 2: Replace GPU silent skips with explicit adapter requirement**

Replace every `eprintln!("SKIPPED (no GPU adapter)"); return;` with `let adapter = require_test_adapter();` (which panics with clear diagnostics if no hardware or software adapter such as WARP/Lavapipe is present).

- [ ] **Step 3: Route the 7 macOS tests onto main thread and split clipboard mock out**

Dispatch the 7 AppKit/VoiceOver tests onto the macOS main thread (via custom test harness or `dispatch::Queue::main().exec_sync` where the test binary owns main runloop) so assertions execute and fail if broken. Remove `#[cfg(test)]` `test_clipboard` redirections from `macos/bridge.rs` and `win32/bridge.rs`; test pure UTF-8/MIME codec separately and exercise real OS clipboard in `#[test]`.

- [ ] **Step 4: Run verification**

Run: `! rg -n "SKIPPED \(no GPU adapter\)" crates/ && ! rg -n "MainThreadMarker::new\(\) else \{ return;" crates/forma-platform/src/macos/ && ! rg -n "test_clipboard" crates/forma-platform/src/{macos,win32}/bridge.rs && cargo test -p forma-render --features gpu && cargo test -p forma-platform`
Expected: all greps return zero hits and tests PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-render/src/ crates/forma-platform/src/
git commit -m "test: remove silent GPU skips, macOS main-thread returns, and clipboard mocks"
```

### Task 2: Harden PR-Blocking CI Workflows & `check-android.sh` (`SPEC-V4-01-R1`, `FG-05`, `FG-06`, `FG-08`, `FG-12`, `FG-13`, `FG-25`)

**Files:**
- Modify: `.github/workflows/ci.yml:91-175`
- Modify: `.github/workflows/e2e-cron.yml:1-25`
- Modify: `scripts/check-android.sh:15-24`

**Interfaces:**
- Consumes: Task 1 strict GPU test suite, `scripts/check-web-e2e.sh`, `forma test --matrix-dlp`
- Produces: PR-blocking CI steps for Windows GPU (WARP), Linux `gtk-ffi` + Lavapipe GPU, Web CDP smoke, `--matrix-dlp`; fail-closed `check-android.sh`

**Deliverables (产物):**
- Updated `.github/workflows/ci.yml` (zero `continue-on-error`)
- Fail-closed `scripts/check-android.sh`

**Acceptance Criteria (验收标准):**
- `! rg -n "continue-on-error:\s*true" .github/workflows/ci.yml` exits `0`
- `ANDROID_NDK_HOME=/nonexistent bash scripts/check-android.sh` exits non-zero
- `ci.yml` contains Windows GPU, Linux `gtk-ffi`, `--matrix-dlp`, and PR Web CDP smoke steps

- [ ] **Step 1: Verify red baseline**

Run: `ANDROID_NDK_HOME=/nonexistent bash scripts/check-android.sh; echo "exit=$?"`
Expected: `exit=0` (silent skip defect confirmed).

- [ ] **Step 2: Update `scripts/check-android.sh` to fail closed without NDK**

Exit `1` with explicit stderr message when `ANDROID_NDK_HOME` / `ANDROID_HOME` NDK toolchain is absent instead of `exit 0`.

- [ ] **Step 3: Promote Windows GPU, Linux `gtk-ffi`, Web CDP smoke, and `--matrix-dlp` into `.github/workflows/ci.yml`**

Remove `if: runner.os != 'Windows'` skip on GPU step (install/enable WARP software adapter on Windows and `mesa-vulkan-drivers` Lavapipe on Ubuntu). Add `gtk-ffi` package install + `cargo test -p forma-platform --features gtk-ffi`, `forma test --matrix-dlp`, and a lightweight PR-blocking Chrome CDP smoke job. Ensure zero `continue-on-error: true`.

- [ ] **Step 4: Run local verification**

Run: `ANDROID_NDK_HOME=/nonexistent bash scripts/check-android.sh; test $? -ne 0 && ! rg -n "continue-on-error:\s*true" .github/workflows/ci.yml && (command -v actionlint >/dev/null && actionlint .github/workflows/ci.yml || true)`
Expected: `check-android.sh` fails loudly, zero `continue-on-error`, workflow syntax valid.

- [ ] **Step 5: Commit**

```bash
git add .github/workflows/ci.yml .github/workflows/e2e-cron.yml scripts/check-android.sh
git commit -m "ci: enforce PR-blocking GPU, gtk-ffi, Web CDP, matrix-dlp, and fail-closed Android check"
```

### Task 3: Real GPU Capability Probing & Full Device-Loss Recovery (`SPEC-V4-01-R2`, `FG-08`, `FG-11`, `FG-13`, `PC-01`)

**Files:**
- Modify: `crates/forma-render/src/gpu_window.rs:730-820`
- Modify: `crates/forma-platform/src/{win32,macos,android,ios}/surface.rs`
- Modify: `crates/forma-platform/src/web/canvas.rs:235-280`

**Interfaces:**
- Consumes: `wgpu::Device`, `wgpu::Instance::enumerate_adapters`
- Produces: `pub struct GpuProbeResult { pub adapter_available: bool, pub is_software_adapter: bool, pub compositor_materials: bool }`, `pub enum DeviceRecoveryState`, `pub fn probe_gpu_capabilities() -> GpuProbeResult`, `GpuWindowBackend::recover_device_and_surface(&mut self) -> Result<DeviceRecoveryState, FormaError>`, Web `webglcontextlost`/`webglcontextrestored` hook

**Deliverables (产物):**
- Real GPU probing replacing all 4 platform hardcodes
- Full `Device`/`Queue`/`Renderer`/`Surface` recovery state machine + Web context-loss listeners

**Acceptance Criteria (验收标准):**
- `! rg -n "gpu_available:\s*true" crates/forma-platform/src/` exits `0`
- Unit tests assert recovery returns `DeviceRecoveryState::Recovered { generation: 1 }` on first loss and `FailedFallbackCpu` after 2 consecutive simulated failures (no infinite loop/panic)

- [ ] **Step 1: Write failing tests**

Add `device_lost_recreates_device_and_increments_generation`, `repeated_device_loss_falls_back_to_cpu_without_looping`, and `platform_scene_direct_never_hardcodes_gpu_available` asserting real probe behavior.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-render --features gpu device_lost_recreates_device_and_increments_generation repeated_device_loss_falls_back_to_cpu_without_looping`
Expected: FAIL (`DeviceRecoveryState` / `recover_device_and_surface` undefined).

- [ ] **Step 3: Implement `GpuProbeResult`, device-lost/uncaptured callbacks, Web listeners & remove platform hardcodes**

Wire `device.on_uncaptured_error` and `device.set_device_lost_callback` using `AtomicBool`/`AtomicU8`; bound recovery retries to `MAX_RECOVERY_ATTEMPTS = 2` before returning `FailedFallbackCpu`. Replace hardcoded `gpu_available: true` in `win32`/`macos`/`android` and openness-only check in `ios` with `probe_gpu_capabilities()`. Register `webglcontextlost` (`prevent_default()`) and `webglcontextrestored` callbacks in `web/canvas.rs`.

- [ ] **Step 4: Run tests and grep gate**

Run: `! rg -n "gpu_available:\s*true" crates/forma-platform/src/ && cargo test -p forma-render --features gpu && cargo test -p forma-platform`
Expected: PASS and zero hardcoded `gpu_available: true`.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-render/src/gpu_window.rs crates/forma-platform/src/
git commit -m "fix(render,platform): real GPU probing, device-loss recovery, and Web context-loss hooks"
```

### Task 4: OHOS ABI Version Handshake, Non-Empty `ohos-napi` Feature & `AbortBuffer` Guard (`SPEC-V4-01-R2`, `FG-10`)

**Files:**
- Modify: `bindings/forma-ohos-napi/Cargo.toml:25-40`
- Modify: `bindings/forma-ohos-napi/src/capi.rs`
- Modify: `crates/forma-platform/src/harmonyos/surface.rs:510-560`

**Interfaces:**
- Consumes: `OH_NativeWindow_NativeWindowFlushBuffer`, `OH_NativeWindow_NativeWindowAbortBuffer`
- Produces: `#[unsafe(no_mangle)] pub extern "C" fn forma_ohos_abi_version() -> u32` (returns `1`); `abort_buffer_calls()` test counter

**Deliverables (产物):**
- Fixed `bindings/forma-ohos-napi/Cargo.toml` feature graph
- Exported `forma_ohos_abi_version` symbol for `dlopen`/`dlsym`
- Null-safe `AbortBuffer` rollback on every `FlushBuffer` failure path

**Acceptance Criteria (验收标准):**
- `forma_ohos_abi_version() == 1` verified via unit test and `nm`/`dlsym`
- Injected `FlushBuffer` failure invokes `AbortBuffer` exactly once (even guarding null pointers)
- Zero empty `ohos-napi = []` feature declaration

- [ ] **Step 1: Write failing tests**

Add `capi_exports_abi_version_one` in `bindings/forma-ohos-napi/src/capi.rs` and `flush_buffer_error_aborts_buffer_exactly_once` (+ null-pointer guard case) in `crates/forma-platform/src/harmonyos/surface.rs`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml capi_exports_abi_version_one && cargo test -p forma-platform flush_buffer_error_aborts_buffer_exactly_once`
Expected: FAIL.

- [ ] **Step 3: Implement `forma_ohos_abi_version`, fix `ohos-napi` feature wiring & add `AbortBuffer` calls**

Forward `ohos-napi` to real `napi-ohos`/`napi-derive-ohos` optional deps (or delete the fake empty feature if already unconditional behind `cfg(target_env = "ohos")`). Export `forma_ohos_abi_version() -> u32 { 1 }`. Guard `OH_NativeWindow_NativeWindowAbortBuffer` with non-null window/buffer checks on all `FlushBuffer != 0` branches while preserving the original `FormaError`.

- [ ] **Step 4: Run tests**

Run: `cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml && cargo test -p forma-platform harmonyos::`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add bindings/forma-ohos-napi/ crates/forma-platform/src/harmonyos/surface.rs
git commit -m "fix(ohos): export ABI version symbol, remove empty ohos-napi feature, and abort failed buffers"
```

### Task 5: `Owner::drop` RAII, Iterative `mark_check_downstream` & Linear `flush_undo` (`SPEC-V4-01-R3`)

**Files:**
- Modify: `crates/forma-kernel/src/reactive.rs:94-120,425-470,965-1010`

**Interfaces:**
- Consumes: `GraphCore`, `Owner`, `OwnerCell`, `NodeRef`
- Produces: `impl Drop for Owner` (idempotent with `Owner::dispose`); iterative `mark_check_downstream`; `O(1)` epoch-indexed `flush_undo` deduplication; `swap_remove`-based `detach_deps`; `#[cfg(any(test, feature = "diagnostics"))] pub fn active_slot_count(&self) -> usize`

**Deliverables (产物):**
- Leak-free `Owner` RAII drop implementation
- Stack-safe iterative dirty propagation
- Linear-time `flush_undo` and `detach_deps`

**Acceptance Criteria (验收标准):**
- 100,000-node chained `Memo` updates complete with zero stack overflow
- Dropping an undisposed child `Owner` AND calling `dispose()` then dropping both return `active_slot_count()` to baseline `0`
- `cargo build -p forma-kernel --no-default-features` exits `0`

- [ ] **Step 1: Write failing tests**

Add `reactive_100k_chain_does_not_overflow_and_owner_drop_reclaims_all_slots` and `owner_dispose_followed_by_drop_is_idempotent` plus `flush_undo_10k_signals_completes_linearly`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-kernel reactive_100k_chain_does_not_overflow_and_owner_drop_reclaims_all_slots owner_dispose_followed_by_drop_is_idempotent`
Expected: FAIL (slot leak / stack overflow).

- [ ] **Step 3: Implement `Owner::drop`, explicit `Vec<NodeRef>` workstack & epoch dedup**

Add `disposed: bool` guard on `OwnerCell` so `Drop` safely skips if already disposed. Replace recursive `mark_check_downstream` with an iterative `Vec<NodeRef>` stack and visited epoch tag (no `subs.clone()`). Replace `flush_undo.iter().any()` with an `undo_epoch: Vec<u32>` check and `detach_deps` `Vec::retain` with indexed swap-remove.

- [ ] **Step 4: Run tests & `no_std` build**

Run: `cargo test -p forma-kernel && cargo build -p forma-kernel --no-default-features`
Expected: PASS and `no_std` exits `0`.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-kernel/src/reactive.rs
git commit -m "fix(kernel): add idempotent Owner::drop, iterative dirty propagation, and O(1) undo dedup"
```

### Task 6: `ComputePool` `wasm32` Fail-Loud, Real `elapsed_in_frame_ns` & Dirty-Queue `flushRx` (`SPEC-V4-01-R3`, `R4`, `FG-19`)

**Files:**
- Modify: `crates/forma-runtime/src/compute.rs:190-225`
- Modify: `crates/forma-runtime/src/host.rs:195-240`
- Modify: `packages/forma-ts/src/forma.js:1005-1035`

**Interfaces:**
- Consumes: `MonotonicClock`, `Reactor::run_once`
- Produces: `ComputePool::new` returning `Err(FormaError::CapabilityDenied)` when workers cannot spawn; `UnifiedHostLoop::step_once` passing real `elapsed_in_frame_ns`; `forma.js` `dirtyQueue`-driven `flushRx`

**Deliverables (产物):**
- Fail-loud `ComputePool` on `wasm32`
- Real monotonic frame timing in `UnifiedHostLoop::step_once`
- Non-quadratic `flushRx` in `packages/forma-ts/src/forma.js`

**Acceptance Criteria (验收标准):**
- `wasm32` / zero-worker `ComputePool` returns explicit `Err(FormaError::CapabilityDenied)` rather than silently queuing
- Fake clock advancing `1_500_000 ns` during frame produces `elapsed_in_frame_ns == 1_500_000` (not `0`)
- `npm test` in `packages/forma-ts` verifies 1,000 unrelated `rxNodes` are not scanned on a single dirty signal write

- [ ] **Step 1: Write failing tests**

Add `compute_pool_zero_workers_returns_capability_denied`, `unified_host_loop_reports_measured_elapsed_frame_ns` (using deterministic clock advancing `1_500_000 ns`), and a `forma-ts` test asserting `flushRx` visit count `<= 2` when 1 of 1,000 signals changes.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-runtime compute_pool_zero_workers_returns_capability_denied unified_host_loop_reports_measured_elapsed_frame_ns && npm --prefix packages/forma-ts test`
Expected: FAIL.

- [ ] **Step 3: Implement explicit spawn error, clock delta measurement & JS `dirtyQueue`**

Propagate `thread::Builder::spawn` failure as `Err(FormaError::CapabilityDenied("worker-spawn-unavailable"))`. Measure `frame_end.saturating_sub(frame_start)` around frame execution in `host.rs:208-216` and wire `UnifiedHostLoop` into the desktop reference host loop. Replace full `rxNodes` scan in `forma.js:1011` with an incremental `dirtyQueue`.

- [ ] **Step 4: Run tests**

Run: `cargo test -p forma-runtime && npm --prefix packages/forma-ts test`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-runtime/src/compute.rs crates/forma-runtime/src/host.rs packages/forma-ts/src/forma.js
git commit -m "fix(runtime,ts): fail-loud wasm ComputePool, measure real frame elapsed_ns, and optimize flushRx"
```

### Task 7: Wire Native `VsyncDriver` on Windows, macOS & HarmonyOS (`SPEC-V4-01-R4`, `FG-15`, `FG-16`, `FG-17`, `FG-18`, `PC-11`)

**Files:**
- Modify: `crates/forma-platform/src/win32/surface.rs:585-625`
- Modify: `crates/forma-platform/src/macos/surface.rs:745-790`
- Modify: `crates/forma-platform/src/harmonyos/surface.rs:515-555`
- Create: `docs/acceptance/wave-36-gate-log.md`

**Interfaces:**
- Consumes: `VsyncScheduler` / `VsyncDriver` trait (`poll_tick_ns`, `target_refresh_hz`, `request_next_tick`)
- Produces: `Win32VsyncDriver` (`DwmFlush`/DXGI waitable), `MacVsyncDriver` (`CVDisplayLink`), `OhosVsyncDriver` (`OH_NativeVSync_RequestFrame` with injectable FFI table for host unit tests)

**Deliverables (产物):**
- Three native VSync driver implementations (covering Windows, macOS, HarmonyOS-PC, HarmonyOS-Mobile)
- `docs/acceptance/wave-36-gate-log.md` capturing AC1..AC10 outputs

**Acceptance Criteria (验收标准):**
- All three drivers report `120.0 Hz` period `8_333_333 ns` within `±5%` in pacing tests
- `rg -n "DwmFlush|CVDisplayLink|OH_NativeVSync_RequestFrame" crates/forma-platform/src/` hits all three platforms

- [ ] **Step 1: Write failing tests**

Add `vsync_driver_120hz_period_within_5_percent` in `win32`, `macos`, and `harmonyos` `surface.rs` test modules.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-platform vsync_driver_120hz_period_within_5_percent`
Expected: FAIL.

- [ ] **Step 3: Implement `Win32VsyncDriver`, `MacVsyncDriver`, and `OhosVsyncDriver`**

Isolate native calls inside each platform's `ffi.rs` with `// SAFETY:` comments, expose safe `VsyncDriver` impls in `surface.rs`, and fall back to monotonic timer cleanly only when display handle is unavailable (emitting diagnostic flag).

- [ ] **Step 4: Run tests & record gate evidence**

Run: `cargo test -p forma-platform vsync_driver_120hz_period_within_5_percent && rg -n "DwmFlush|CVDisplayLink|OH_NativeVSync_RequestFrame" crates/forma-platform/src/`
Record all Wave 36 AC1..AC10 results in `docs/acceptance/wave-36-gate-log.md`.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/ docs/acceptance/wave-36-gate-log.md
git commit -m "feat(platform): wire Win32 DwmFlush, macOS CVDisplayLink, and OHOS OH_NativeVSync drivers"
```

---

## Wave Exit Gate

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
cargo build -p forma-kernel --no-default-features
cargo check -p forma-render --features gpu
cargo build -p forma-platform --target wasm32-unknown-unknown
cargo run -q -p forma-cli -- arch-lint
cargo run -q -p forma-cli -- codegen-ir --check
podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace
test $(wc -m < AGENTS.md) -le 3000
! rg -n "SKIPPED \(no GPU adapter\)" crates/
! rg -n "MainThreadMarker::new\(\) else \{ return;" crates/forma-platform/src/macos/
! rg -n "test_clipboard" crates/forma-platform/src/{macos,win32}/bridge.rs
! rg -n "gpu_available:\s*true" crates/forma-platform/src/
! rg -n "continue-on-error:\s*true" .github/workflows/ci.yml
```
