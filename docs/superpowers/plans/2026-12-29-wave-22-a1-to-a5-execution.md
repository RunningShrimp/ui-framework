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
| **A4** | Rebuild lean `genui.rs` in `forma-ax` | Rebuild a recursive default-deny `genui.rs` (~400 LOC) reusing hardened `forma-inspect` rules and wired to `HitlLedger` (deferred to Wave 22B). |
| **A5** | Isolate `bindings/forma-uniffi` | Remove `bindings/forma-uniffi` from root `Cargo.toml` `[workspace] members`, convert it into a standalone `[workspace]` with `bindings/forma-uniffi/NOTICE`, keeping the root workspace pure `MIT OR Apache-2.0` (zero `uniffi` entries in root `Cargo.lock`). |

## 2. Sub-Wave Scope Breakdown

### Wave 22A — Governance, Dependency & Workspace Isolation (current)
- Create this plan document (`docs/superpowers/plans/2026-12-29-wave-22-a1-to-a5-execution.md`).
- **A1**: Update `docs/adr/ADR-025-V1-API-STABILITY-CONTRACT.md` status to `Deferred (Post-Wave-22 / Stage-3 Convergence)` with rationale.
- **A5**:
  - Remove `"bindings/forma-uniffi"` from root `Cargo.toml`.
  - Convert `bindings/forma-uniffi/Cargo.toml` to a standalone `[workspace]` with explicit package metadata and lints.
  - Add `bindings/forma-uniffi/NOTICE` documenting the 9 `MPL-2.0` `uniffi* 0.33.0` crates.
  - Update `scripts/gen-uniffi-bindings.sh` to use `--manifest-path bindings/forma-uniffi/Cargo.toml`.
  - Add `"bindings/forma-uniffi/Cargo.toml"` to `STANDALONE_MANIFESTS` in `crates/forma-cli/src/arch_lint.rs` (6 standalone manifests total; keep `forma-uniffi` in `OUTER_MEMBERS` to forbid core reverse dependencies).
- **A3**:
  - Register `wayland-client` (`0.31`, MIT) and `wayland-protocols` (`0.32`, MIT, `features = ["client"]`) in `docs/design/DEPENDENCY-REGISTRY.md`.
  - Add Linux-only optional deps and wire `linux-wayland = ["dep:wayland-client", "dep:wayland-protocols"]` in `crates/forma-platform/Cargo.toml`.
  - Allow `wayland-client` and `wayland-protocols` for `forma-platform` in `crates/forma-cli/src/arch_lint.rs`.
- **A2**:
  - Document Android `rquickjs` `bindgen` feature (and transitive `bindgen 0.69` BSD-3-Clause build-dep impact) in `docs/design/DEPENDENCY-REGISTRY.md`.
  - Add `[target.'cfg(target_os = "android")'.dependencies]` enabling `rquickjs = { version = "0.9.0", features = ["bindgen"] }` in `crates/forma-runtime-ts/Cargo.toml`.
  - Export dynamic `LIBCLANG_PATH` and `BINDGEN_EXTRA_CLANG_ARGS` (derived from `ANDROID_NDK_HOME`, no hardcoded home paths) in `scripts/check-android.sh`.

### Wave 22B — Runtime Backing, Truthful Ergonomics & `genui.rs`
- Back the remaining 10 `FoldedNode` modifier fields in `forma-runtime`.
- Replace placeholder `EI-05`/`EI-07` status entries with truthful runtime checks in `forma-ax`.
- **A4**: Implement lean recursive default-deny `crates/forma-ax/src/genui.rs` (~400 LOC) connected to `HitlLedger`.
- Fix `forma-uniffi` `CommandNodeId` vs packed `NodeId` mapping bug noted in the 2026-12-29 critical review.

### Wave 22C — Pure-Rust Linux Wayland Backend & 8-Target Parity
- Replace the zero-input Linux Wayland skeleton in `crates/forma-platform/src/linux/` with `wayland-client` + `wayland-protocols` (`xdg-shell`, `wl_seat` keyboard/pointer input, `wl_shm` CPU buffer presentation).
- Verify CI wiring for standalone `bindings/forma-uniffi` and Linux `--features "linux-wayland,fbdev"`.

### Wave 22D — Stage-3 Convergence & `ADR-025` Re-Lock
- Full matrix verification across macOS, Linux (Podman), `wasm32-unknown-unknown`, Android (`aarch64-linux-android`), HarmonyOS NAPI, MCU, and RPi.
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
