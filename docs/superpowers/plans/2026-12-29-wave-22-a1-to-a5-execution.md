# Wave 22 Execution Plan: Stage-3 Strategic Decisions (A1–A5)

- **Date**: 2026-12-29
- **Branch**: `feat/wave22-stage3-decisions`
- **Baseline**: `HEAD 0ff6e98` (`feat/wave21-audit-remediation`)
- **Decisions Source**: `docs/superpowers/plans/2026-12-29-wave-21-p0-remediation-and-slimming.md` §9

## 1. Locked Strategic Decisions (A1–A5)

| ID | Decision | Summary |
| --- | --- | --- |
| **A1** | Defer `ADR-025` `v1.0` freeze | Mark `ADR-025` as `Deferred (Post-Wave-22 / Stage-3 Convergence)` until the 10 unbacked `FoldedNode` modifier fields, truthful `EI-05`/`EI-07` checks, and Stage-3 cleanup are complete. |
| **A2** | Keep 8-target parity & fix Android `rquickjs` | Enable `rquickjs/bindgen` only on `target_os = "android"`, export dynamic `LIBCLANG_PATH` and `BINDGEN_EXTRA_CLANG_ARGS` in `scripts/check-android.sh`, and keep all 8 platform targets moving together. |
| **A3** | Official Linux Wayland crates | Register and add optional Linux-only `wayland-client` (`0.31`, MIT) and `wayland-protocols` (`0.32`, MIT, `features = ["client"]`) under `forma-platform`'s `linux-wayland` feature to replace the zero-input skeleton without pulling GTK4. |
| **A4** | Rebuild lean `genui.rs` in `forma-ax` | Rebuild a recursive default-deny `genui.rs` (rebuilt, ~700 LOC formatted) reusing hardened `forma-inspect` rules and wired to `HitlLedger` (deferred to Wave 22B). |
| **A5** | Isolate `bindings/forma-uniffi` | Remove `bindings/forma-uniffi` from root `Cargo.toml` `[workspace] members`, convert it into a standalone `[workspace]` with `bindings/forma-uniffi/NOTICE`, keeping the root workspace pure `MIT OR Apache-2.0` (zero `uniffi` entries in root `Cargo.lock`). |

## 2. Sub-Wave Scope Breakdown

### Wave 22A — Governance, Dependency & Workspace Isolation — Completed (`0de5bcf`)
- Created this plan document (`docs/superpowers/plans/2026-12-29-wave-22-a1-to-a5-execution.md`).
- **A1**: Updated `docs/adr/ADR-025-V1-API-STABILITY-CONTRACT.md` status to `Deferred (Post-Wave-22 / Stage-3 Convergence)` with rationale.
- **A5**:
  - Removed `"bindings/forma-uniffi"` from root `Cargo.toml`.
  - Converted `bindings/forma-uniffi/Cargo.toml` to a standalone `[workspace]` with explicit package metadata, lints, and `bindings/forma-uniffi/Cargo.lock`.
  - Added `bindings/forma-uniffi/NOTICE` documenting the 9 `MPL-2.0` `uniffi* 0.33.0` crates (root `Cargo.lock` has `0` `uniffi` entries).
  - Updated `scripts/gen-uniffi-bindings.sh` to use `--manifest-path bindings/forma-uniffi/Cargo.toml`.
  - Added `"bindings/forma-uniffi/Cargo.toml"` to `STANDALONE_MANIFESTS` in `crates/forma-cli/src/arch_lint.rs` (6 standalone manifests total; `forma-uniffi` remains in `OUTER_MEMBERS` to forbid core reverse dependencies).
- **A3**:
  - Registered `wayland-client` (`0.31`, MIT) and `wayland-protocols` (`0.32`, MIT, `features = ["client"]`) in `docs/design/DEPENDENCY-REGISTRY.md`.
  - Added Linux-only optional deps and wired `linux-wayland = ["dep:wayland-client", "dep:wayland-protocols"]` in `crates/forma-platform/Cargo.toml`.
  - Allowed `wayland-client` and `wayland-protocols` for `forma-platform` in `crates/forma-cli/src/arch_lint.rs`.
- **A2**:
  - Documented Android `rquickjs` `bindgen` feature (and transitive `bindgen 0.69` BSD-3-Clause build-dep impact) in `docs/design/DEPENDENCY-REGISTRY.md`.
  - Added `[target.'cfg(target_os = "android")'.dependencies]` enabling `rquickjs = { version = "0.9.0", features = ["bindgen"] }` in `crates/forma-runtime-ts/Cargo.toml`.
  - Exported dynamic `LIBCLANG_PATH` and `BINDGEN_EXTRA_CLANG_ARGS` (derived from `ANDROID_NDK_HOME`, no hardcoded home paths) in `scripts/check-android.sh`.

### Wave 22B — Runtime Backing, `genui.rs`, `wayland-client` Rewrite & 8-Platform Tests — Completed (`2b47a73`)
- Backed all 10 `FoldedNode` modifier fields (`opacity`, `z_index`, `content_clamp_ch`, `cursor`, `focusable`, `focus_order`, `ax_live`, `transitions`, `when_state`, `agent_actions`) in `forma-runtime` (with replace/unmount cleanup).
- Added truthful runtime checks for `EI-05` (`reduced_motion && motion_active`) and `EI-07` (`ActionIntent::Destructive` role + non-empty accessible name) in `crates/forma-ax/src/audit.rs::audit_with`.
- **A4**: Rebuilt recursive default-deny `crates/forma-ax/src/genui.rs` (`TrustCatalog`, `EI-08`, `EI-07` `HitlLedger` gate) with `crates/forma-ax/tests/genui_tests.rs`; `apps/forma-inspect/src/ui/log_pane.rs` re-exports from `forma-ax::genui` under `feature = "mcp"`.
- **A3 (implementation)**: Replaced hand-rolled `wayland_ffi` in `crates/forma-platform/src/linux/ffi.rs` with zero-`unsafe` `wayland-client 0.31` + `wayland-protocols 0.32` in `crates/forma-platform/src/linux/wayland.rs`.
- Fixed HarmonyOS API 19+ symbol `OH_ArkUI_XComponent_GetNativeWindow` in `crates/forma-platform/src/harmonyos/ffi.rs`, aligned `IosSurface::close` to `close_window_checked` in `crates/forma-platform/src/ios/surface.rs`, and added unit test suites across `win32`, `ios`, and `harmonyos` surfaces/FFI.
- Note: `bindings/forma-uniffi` `CommandNodeId` vs packed `NodeId` mapping review remains pending (not modified in `2b47a73`).

### Wave 22C — CI & Docs Reconciliation — Completed (`3e0f7dc`)
- Updated `.github/workflows/ci.yml`: added `bindings/forma-uniffi/Cargo.toml` (6 standalone manifests), `linux-wayland,fbdev` clippy/test on `ubuntu-latest`, and root `Cargo.lock` `uniffi` isolation check.
- Reconciled `README.md`, `CHANGELOG.md`, `llms.txt`, `docs/sdd/README.md`, `docs/architecture/FORMAUI-ARCHITECTURE-MASTER.md`, and this plan with verified Wave 22A/22B state while keeping platform maturity claims honest.

### Wave 22D — Live VM/Emulator Verification, Scoped Review & Fixes — Completed Pending Final HEAD Gate
- **Review & Fix Commits**:
  - Branch progression: `0de5bcf` (Wave 22A), `2b47a73` (Wave 22B), `3e0f7dc` (Wave 22C).
  - `fb376e1` (Wave 22D-Fix):
    - Closed **3 Critical** findings: `genui.rs` nested `props.risk` EI-07 bypass, single payload-bound `HitlLedger::redeem_bound` avoiding multi-destructive proof burn, and obfuscated `on*` inline handler & URL control-char rejection.
    - Closed **6 Important** findings: `wayland.rs` damage drain/no pre-commit mutation, `RetiredPoolQueue` deferred buffer destruction + `MAX_RETIRED_SHM_POOLS = 4` backpressure, and `dispatch_nonblocking` fatal disconnect cleanup; `forma-runtime` `when_state_has_unbacked` truthful reporting & `opacity_explicit` `Append([Opacity(1.0)])` reset; `audit.rs` EI-07 `focusable == Some(false)` & destructive `AgentAction` checks.
    - Also added `resize_window` open guard and fixed doc drift. Independent scoped re-review returned **`APPROVE`**.
  - `e5f5c80` (Wave 22D-Win-Fix): gated `xdg_runtime_dir_validation_rejects_missing_relative_and_traversal` with `#[cfg(unix)]` (zero prod code edits; `+1` test line).
- **Verification Matrix** (exact commit SHA tested per row; post-doc final dual gate is **pending final HEAD gate**):

| Target / Suite | Commit | Result | Notes |
| --- | --- | --- | --- |
| 6 standalone workspaces | `3e0f7dc` | **96 passed / 0 failed** | `forma-inspect` 41, `forma-hmi-twin` 12, `forma-ohos-napi` 2, `forma-uniffi` 25, `forma-embedded-mcu` 9, `forma-embedded-rpi` 7; 3 stray untracked lockfiles cleaned. |
| Podman Linux `rust:1.99-trixie` workspace | `3e0f7dc` | **1362 passed / 0 failed** | `cargo test --workspace -j 1` (container 3.8 GiB RAM needs `-j 1`; `rustfmt`/`clippy` not installed in container image). |
| Podman Linux `rust:1.99-trixie` `forma-platform` | `fb376e1` | **91 passed / 0 failed** | `--features "linux-wayland,fbdev"`. |
| Android NDK | `3e0f7dc` | **PASS (exit 0)** | `scripts/check-android.sh` exit 0 (`92,231 B` `bindings.rs` generated by `rust-bindgen 0.69.5`); `forma-platform --target aarch64-linux-android` exit 0. |
| iOS `27.2` Simulator (`iPhone 18 Pro`) | `3e0f7dc` | **93 passed / 0 failed** | Includes 11/11 new `ios::ffi` / `ios::surface` tests. |
| Parallels `Ubuntu 26.04 ARM64` live `wayland-0` (`gnome-shell`) | `fb376e1` | **91 passed / 0 failed** | `strace` verified real `connect("/run/user/1000/wayland-0") = 0`, `wl_compositor`/`wl_shm`/`wl_output`/`SCM_RIGHTS`, double-buffered `ftruncate` `614400 -> 960000`, `eof_disconnect` `Broken pipe`. |
| Parallels `Windows 11` Prism `x86-64` | `e5f5c80` | **90 passed / 0 failed** | Includes 5/5 new `win32::surface::*` tests; initial `fb376e1` run was `90/1` (fixed in `e5f5c80`). |
| HarmonyOS NEXT `Mate 90 Pro` (API 26, `OpenHarmony-7.0.0.130`) | `fb376e1` | **Cross-compile/link PASS; live exec blocked (`REMOTE_RC=127`, 0/20)** | `OH_ArkUI_XComponent_GetNativeWindow` verified in SDK `libace_ndk.z.so`; standalone `hdc shell` binary blocked by SELinux `u:r:sh:s0` `Permission denied` on `/system/lib64/platformsdk/libark_jsruntime.so` (requires signed AppSpawn `.hap` harness for live `libace_ndk.z.so` tests). |

- **Honest Caveat**: VM/emulator verification is **not** physical silicon sign-off.
- **Post-Doc Final Dual Gate**: pending final HEAD gate (macOS + Podman final verification not yet executed for this docs commit).
- **Post-Wave-22 Backlog**:
  - Split `crates/forma-platform/src/linux/wayland.rs` (3,356 lines).
  - Audit `bindings/forma-uniffi` `CommandNodeId` mapping.
  - Build HarmonyOS signed AppSpawn `.hap` test harness for live `libace_ndk.z.so` execution.
  - Lock `ADR-025` `v1.0` (`docs/adr/ADR-025-V1-API-STABILITY-CONTRACT.md` + `tests/parity/tests/v1_contract_freeze.rs`) after Stage-3 convergence.

## 3. Verification Gates (Wave 22A)

1. `cargo check --workspace`
2. Root `Cargo.lock` contains zero `uniffi` packages (`grep -c 'name = "uniffi' Cargo.lock || true` prints `0`).
3. `cargo test --manifest-path bindings/forma-uniffi/Cargo.toml` (generates `bindings/forma-uniffi/Cargo.lock`).
4. `cargo run -q -p forma-cli -- arch-lint` (clean, 0 violations, validates all 6 standalone manifests).
5. `ANDROID_NDK_HOME="$HOME/android-env/sdk/ndk/27.2.12479018" CARGO_TARGET_DIR=/tmp/forma-w22-android bash scripts/check-android.sh`.
6. Linux check via Podman: `cargo check -p forma-platform --features "linux-wayland,fbdev"`.
7. Zero hardcoded absolute user home paths in modified or newly created repository files.

## 4. Re-Plan Triggers

- `wayland-client` or `wayland-protocols` fails to fetch or introduces any non-permissive license conflict.
- `rquickjs` `0.9.0` `bindgen` fails against host/NDK `libclang` (do **not** silently upgrade `rquickjs` major version; stop and report exact logs).
- `bindings/forma-uniffi` standalone resolution reveals an unexpected circular dependency or workspace coupling blocker.
