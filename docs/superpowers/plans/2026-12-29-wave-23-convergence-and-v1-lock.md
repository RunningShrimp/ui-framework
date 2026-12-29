# Wave 23 Execution Plan: Polish, HarmonyOS AppSpawn Verification & `v1.0` Lock

- **Date**: 2026-12-29
- **Branch**: `feat/wave23-polish-and-v1-convergence`
- **Baseline**: `HEAD e59146f` (`feat/wave22-stage3-decisions`)
- **Upstream Plans**: [Wave 22 A1–A5](./2026-12-29-wave-22-a1-to-a5-execution.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md)

## 1. Objective

Close the post-Wave-22 backlog items before cutting the `v1.0` contract lock:

1. Split oversized `crates/forma-platform/src/linux/wayland.rs` into maintainable submodules with zero `unsafe` and zero production `unwrap`/`expect`.
2. Fix `bindings/forma-uniffi` `CommandNodeId` generation-0 collision in `resolve_event`.
3. Unify `forma-design` `builtin_specs()` and `pack_spec()` signatures across `std` and `no_std`.
4. Lock `ADR-025` as `Accepted (v1.0 Locked — Wave 23)` and strengthen `tests/parity/tests/v1_contract_freeze.rs`.
5. Build a zero-secret HarmonyOS NEXT signed AppSpawn `.hap` test harness and verify `harmonyos::*` NDK tests live inside the `Mate 90 Pro` emulator.
6. Reconcile repository documentation and run final dual-platform verification gates and independent review.

## 2. Sub-Wave Breakdown & Recorded Results

### Wave 23A — Wayland Split, `forma-uniffi` Fix, `forma-design` Unification & `ADR-025` Lock — Completed (`0fea54b`)

- **Wayland module split**: Replaced `crates/forma-platform/src/linux/wayland.rs` (3,356 lines) with `crates/forma-platform/src/linux/wayland/`:
  - `mod.rs`: `772` lines
  - `state.rs`: `766` lines
  - `wire.rs`: `1,105` lines
  - `tests.rs`: `722` lines
  - Maintained `0` `unsafe` blocks, `0` production `unwrap`/`expect`, and preserved `#[cfg(unix)]` on `xdg_runtime_dir_validation_rejects_missing_relative_and_traversal` in `tests.rs`.
- **`bindings/forma-uniffi/src/session.rs`**: Fixed `resolve_event` fabricated generation-0 `CommandNodeId` collision using a bounded `HistoricalNodeIds` FIFO cache (`MAX_HISTORICAL_NODE_IDS = 4096`) and cycle-safe `RemoveSubtree` subtree snapshots. Unknown `CommandNodeId` values are dropped cleanly. Verified `29 passed / 0 failed`.
  - *Residual ABI caveats*: `apply_fuic` returns `Ok(0)` when root is `None`, and `UiEvent` carries `CommandNodeId` (`u32`) rather than packed `NodeId`.
- **`crates/forma-design/src/dlp.rs` & `crates/forma-design/src/lib.rs`**: Unified `builtin_specs() -> Vec<PackSpec>` and `pack_spec(&str) -> Option<PackSpec>` across `std` and `no_std` (internal `OnceLock` cache under `std`; net `-8` prod LOC; `cargo build -p forma-design --no-default-features` exit `0`).
  - *Caveat*: Do not overclaim `forma-design --no-default-features --lib` unit tests; the `platform.rs` test module lacks `use alloc::format;` under `no_std`, even though the `--no-default-features` library build passes.
- **`ADR-025` `v1.0` Lock & Freeze Tests**: Updated `docs/adr/ADR-025-V1-API-STABILITY-CONTRACT.md` to **`Accepted (v1.0 Locked — Wave 23)`**, covering `forma_ax::genui` A2UI 1.0 surface, `HitlLedger::confirm_bound`/`redeem_bound`, uniform `PackSpec` APIs, and live `EI-05`/`EI-07` checks in `audit_with`. Strengthened `tests/parity/tests/v1_contract_freeze.rs` to **8/8** tests (adding `v1_contract_freeze_hitl_bound_and_genui_a2ui_surface` and `v1_contract_freeze_live_ei05_and_ei07_via_audit_with`).

### Wave 23B — HarmonyOS AppSpawn `.hap` Harness & Live Emulator Verification — Completed (`ceb80a3`, hardened in `dc3077d`)

- **Harness script**: Created `scripts/test-ohos-hap.sh` (`1,407` lines at `ceb80a3`; `1,411` lines after `dc3077d`) with zero checked-in certificates or keys. Resolves DevEco Studio via `${DEVECO_STUDIO_HOME:-/Applications/DevEco-Studio.app/Contents}`, validates `--bundle` against `^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z0-9_]+)+$` (exit `2` on invalid input), passes `--features ohos-selftest`, uses `grep -F` for emulator lookup, and delegates ephemeral dev signing to `scripts/ohos-package-release.sh --gen-dev-certs --mode self-signed`.
- **In-process FFI selftest entrypoint**: Extracted 5 shared `selftest_*` helpers (`selftest_wait_and_close_fence_negative_fd`, `selftest_wait_fence_fd_negative_fd_times_out`, `selftest_null_handle_guards`, `selftest_dispatch_a11y_action_guards`, `selftest_stride_and_buffer_validation`) gated under `any(test, feature = "ohos-selftest")`, and added `#[unsafe(no_mangle)] pub extern "C" fn forma_ohos_run_ffi_selftest(index: u32) -> i32` in `crates/forma-platform/src/harmonyos/ffi.rs` (`dc3077d`: non-default `ohos-selftest = []` feature in `crates/forma-platform/Cargo.toml` with zero new deps; export strictly gated under `feature = "ohos-selftest"` on `all(target_os = "linux", target_env = "ohos")`, no raw pointers, body wrapped in `std::panic::catch_unwind(...).unwrap_or(-2)`).
  - *Default release symbol check*: Default OHOS release `cdylib` verified via `llvm-nm -D` to export `0` `forma_ohos_run_ffi_selftest` symbols.
- **Live emulator result** (`Mate 90 Pro`, API `26`, `OpenHarmony-7.0.0.130`, AppSpawn context `o:r:normal_hap:s0:...`):
  - `dlopen`/`dlsym`: **3/3 OK** (`OH_ArkUI_XComponent_GetNativeWindow`, `OH_NativeWindow_NativeWindowRequestBuffer`, `OH_InputMethodProxy_NotifyCursorUpdate`).
  - Sandbox finding: `normal_hap` SELinux blocks `execve` (`errno=13`) from bundle `libs/arm64/` and `cacheDir`.
  - In-process `dlopen` execution: **22/22 `harmonyos::*` tests passed** (`5/5` Wave 22 `ffi` + `5/5` Wave 22 `surface` + `12/12` existing, `0 failed`). Re-verified after `dc3077d`: `DLSYM_SUMMARY ok=3/3`, `FORMA_TEST_RESULT passed=22 failed=0 exec_rc=127 sym_ok=3/3`, clean uninstall.

### Wave 23C — Documentation Reconciliation, Final Dual Gates & Review — In Progress

- **Docs reconciled (7 files)**: this plan, `README.md`, `CHANGELOG.md`, `llms.txt`, `docs/sdd/README.md`, `docs/architecture/FORMAUI-ARCHITECTURE-MASTER.md`, and `docs/acceptance/VM-AND-EMULATOR-SOLUTIONS.md`.
- **Independent review (`7e32a878`)**: verdict **`APPROVE`**; both Important items closed in `dc3077d` (`ohos-selftest` feature gate + `catch_unwind`, `--bundle` regex validation + `grep -F`).
- **Final dual gates**: **Pending** — the following have **not** yet been executed on final Wave 23 HEAD:
  - `bash scripts/gate.sh` (macOS host gate)
  - Podman Linux `rust:1.99-trixie` verification
  - Ubuntu `wayland-0` live compositor smoke test

## 3. Honest Caveats & Non-Goals

- VM/emulator verification (including HarmonyOS `Mate 90 Pro` AppSpawn `.hap` tests) does **not** equal physical silicon sign-off. `pending-physical-board` and `pending-commercial-agc` statuses remain unchanged.
- `forma-design` `--no-default-features` library build passes (`exit 0`), but `--no-default-features --lib` unit tests are blocked by a missing `use alloc::format;` in `platform.rs`'s test module.
- `bindings/forma-uniffi` residual ABI caveats remain documented (`apply_fuic` returns `Ok(0)` when root is `None`; `UiEvent` carries `CommandNodeId` instead of packed `NodeId`).
