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

### Wave 22D — Live VM/Hardware Verification, Review & `ADR-025` Re-Lock — Pending
- Full matrix verification across macOS, Linux (Podman), `wasm32-unknown-unknown`, Android (`aarch64-linux-android`), HarmonyOS NAPI, MCU, and RPi, plus live VM/emulator/hardware checks (unit tests and VMs do not replace physical silicon sign-off).
- Complete remaining `bindings/forma-uniffi` `CommandNodeId` mapping audit/fix if required.
- Re-review public surface and update `ADR-025` + `tests/parity/tests/v1_contract_freeze.rs` to lock `v1.0`.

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
