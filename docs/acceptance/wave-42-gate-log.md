# Wave 42 Acceptance Gate Log (`SPEC-V5-01`)

- **Spec:** `docs/sdd/v5/SPEC-V5-01-NO-STD-CI-TRUTH-AND-SAFETY-HYGIENE.md`
- **Branch:** `feat/wave42-no-std-ci-truth-and-safety-hygiene`
- **Pre-commit HEAD (Tasks 1–4 complete):** `1e22a8d` (`fix(ohos): close libpasteboard dlopen leak, sync EntryAbility.js, parse HAP test counts`)
  - Task 1: `e6131ac` (`fix(no_std): repair --no-default-features lib test compilation in kernel, layout, and design`)
  - Task 2: `ec8c7cd` (`fix(inspect): restore --no-default-features E2E and compute real APCA overlay status`)
  - Task 3: `232951c` (`fix(core): remove GPU test skips, propagate ComputePool panics, bound dep_depth`)
  - Task 4: `1e22a8d` (`fix(ohos): close libpasteboard dlopen leak, sync EntryAbility.js, parse HAP test counts`)
  - Task 5: `bac4886` (CI toolchain pinning, `cross-check.sh` fail-closed hardening, stale `pkg/`/`pkg12/` cleanup, 34 `// SAFETY:` comments, and this gate log)
- **Host OS / Toolchain:** macOS (arm64), `rustc 1.99.1 (58cf8f9c3 2026-10-13)`
- **Linux Container:** `docker.io/library/rust:1.99-trixie` via `/opt/homebrew/bin/podman`
- **Search Tool Note:** `rg` (ripgrep) is not installed on the local macOS host; `git grep -nE` and `grep -rnE` were executed as local equivalents. Run the `rg -n` variants on CI runners where ripgrep is installed.

## `FG-01` Audit Citation Correction (`SPEC-V5-01-R5`)

- **Erroneous Citation:** `.audit/tech_T5.json` (`T5-04`) claimed `live_ax_attach_e2e` executes on Linux (`.github/workflows/platform-matrix.yml:172,180,238`) and macOS (`.github/workflows/platform-matrix.yml:290,297`).
- **Verified Truth:** `git grep -n live_ax_attach_e2e .github/workflows/` returns exactly **one** workflow match:
  ```text
  .github/workflows/platform-matrix.yml:75:          cargo test -p forma-cli --test live_ax_attach_e2e -- --nocapture
  ```
- **Scope Impact:** `live_ax_attach_e2e` runs **Windows-only** at `platform-matrix.yml:75` until Wave 46 (`SPEC-V5-05-R4`): `linux-wayland` runs `e2e-governance-smoke.sh` (no `matrix-dlp`, `platform-matrix.yml:178-179`), `linux-x11` runs X11/Xvfb smoke + `atspi_dbus` without either (`platform-matrix.yml:214-239`), and `macos` runs both `matrix-dlp` and `e2e-governance-smoke.sh` (`platform-matrix.yml:287-297`).

## `SPEC-V5-01` AC1–AC8 Tracking Table

| AC | Criterion | Evidence / Commit | Local Task 5 Status | Final Gate / Remote Status |
| --- | --- | --- | --- | --- |
| **AC1** | `forma-design`, `forma-kernel`, `forma-layout` `--no-default-features --lib --no-run` exit `0` | Implemented in Task 1 (`e6131ac`) | Prior commit (`e6131ac`) | **PASS** (Dual-OS: `forma-design` `115 passed; 0 failed`, `forma-kernel` & `forma-layout` `--lib --no-run` PASS) |
| **AC2** | `apps/forma-inspect` `--no-default-features` tests exit `0`; no hardcoded `APCA_PASS_RGBA` in `overlay_pane.rs`; low-contrast failure test passes | Implemented in Task 2 (`ec8c7cd`) | Prior commit (`ec8c7cd`) | **PASS** (Dual-OS: `--no-default-features` `26+4+6 = 36 passed; 0 failed`, `--all-features` `36+5+12 = 53 passed; 0 failed`; `overlay_pane.rs` grep PASS) |
| **AC3** | Zero `if !super::gpu_available() { return` in `crates/forma-render/src/gpu.rs`; `cargo test -p forma-render --features gpu` passes | Implemented in Task 3 (`232951c`) | Prior commit (`232951c`) | **PASS** (`cargo check -p forma-render --features gpu` & `cargo test -p forma-render --features gpu`: `67 passed; 0 failed`; `gpu.rs` grep PASS) |
| **AC4** | `forma-runtime` worker panic propagation regression test passes; `forma-kernel` deep `dep_depth` (>64) non-overflow test passes | Implemented in Task 3 (`232951c`) | Prior commit (`232951c`) | **PASS** (Dual-OS workspace tests PASS: macOS `1,699 passed; 0 failed; 2 ignored`, Linux `1,658 passed; 0 failed; 2 ignored`) |
| **AC5** | `harmonyos/ffi.rs` `dlopen("libpasteboard.so")` uses `DlHandleGuard`; `build-ohos-host.sh` contains `setFormFactor` & `applyPcWindowChrome`; `test-ohos-hap.sh` does not hardcode `passed=26 failed=0` | Implemented in Task 4 (`1e22a8d`); `DlHandleGuard::drop` comment generalized in Task 5 (`harmonyos/ffi.rs:360-361`) | Prior commit (`1e22a8d`) + caveats below | **PASS** (host `build-ohos-host.sh` & `test-ohos-hap.sh` anti-fake-green greps PASS); `PENDING-HARDWARE-OHOS` (emulator `--sign-and-test` for `@ohos:deviceInfo`) |
| **AC6** | No floating `dtolnay/rust-toolchain@nightly\b` in `.github/workflows/`; `e2e-cron.yml` resolves `wasm-bindgen` dynamically from `Cargo.lock`; `scripts/cross-check.sh` fails closed without podman; `pkg/` and `pkg12/` absent and ignored | `! grep -rnE 'dtolnay/rust-toolchain@nightly\b' .github/workflows/` -> exit `0`; `! grep -rn 'TODO(post-first-green)' .github/workflows/` -> exit `0`; `! grep -rn 'continue-on-error: *true' .github/workflows/` -> exit `0`; `e2e-cron.yml` `awk` -> `0.2.130`; `actionlint .github/workflows/*.yml` -> exit `0`; `bash -n scripts/cross-check.sh && shellcheck scripts/cross-check.sh` -> exit `0`; stub `cargo` missing-podman matrix -> default `rc=1`, `--allow-skip-podman` `rc=0`, `CROSS_CHECK_SKIP_PODMAN=1` `rc=0`, `--bogus` `rc=2`; `test ! -e examples/forma-shell-web-demo/pkg && test ! -e examples/forma-shell-web-demo/pkg12` -> exit `0` (`.gitignore:2` already matches `examples/forma-shell-web-demo/pkg*`, zero `.gitignore` edit needed) | **PASS** (local, `bac4886`) | **PASS** (local + `actionlint .github/workflows/*.yml`: `OK`); `PENDING-CI-REMOTE` (`nightly-2026-10-15` Miri/ASan + Ubuntu `gtk-ffi`) |
| **AC7** | Python `SAFETY:` audit across `crates/`, `apps/`, `bindings/` production `unsafe {` blocks reports `0` missing within 5 lines above | `total_prod_unsafe=519 missing_safety=0` (down from `34` missing at baseline); comment-only edits across `android`, `ios`, `harmonyos`, `linux`, `macos`, and `win32` `ffi.rs`; `cargo fmt --all --check` -> exit `0` | **PASS** (local, `bac4886`) | **PASS** (`total_prod_unsafe=519 missing=0`; Linux `linux-x11`, `linux-wayland,fbdev`, `linux-atspi`, `linux-portal` PASS; `gtk-ffi`: `SKIPPED_NO_GTK4_IN_VM`, `PENDING-CI-REMOTE` via native `gates (ubuntu-latest)` at `ci.yml:150-155`) |
| **AC8** | Unified Dual-OS Wave Exit Gate (macOS + Podman Linux `fmt`, `clippy`, `test`, `arch-lint`, `codegen-ir --check`, `AGENTS.md` budget) | `FinalBranchReviewer` (`496cbc9..bac4886`): `APPROVE`; macOS (`task-2801`) + Podman Linux (`task-2820`) exit `0`; `AGENTS.md`: `2,841 <= 3,000` chars; `forma-kernel`: `11,143 < 15,000` LOC | **PASS** (`bac4886`) | **PASS** (Dual-OS exit gate stamped below; `PENDING-CI-REMOTE` for `nightly-2026-10-15` Miri/ASan + Ubuntu `gtk-ffi`) |

## Task 4 Carry-Over Caveats (OHOS)

1. **`EntryAbility.js` runtime coverage:** `@ohos:deviceInfo`, `setFormFactor`, and `applyPcWindowChrome` added to the generated `EntryAbility.js` in `scripts/build-ohos-host.sh` currently have `es2abc` syntax-only coverage until emulator `--sign-and-test` runs.
2. **Hardcoded C probe constant:** `scripts/test-ohos-hap.sh:1265,1270` still hardcodes `26` in the embedded C probe (`failed = 26;` and `passed == 26`).
3. **Pre-existing SIGPIPE risk:** `scripts/test-ohos-hap.sh:1608` uses `echo "$HILOG_OUT" | grep -q 'DLSYM_SUMMARY ok=5/5'`, which carries a pre-existing SIGPIPE risk under `pipefail` when `$HILOG_OUT` is large.
4. **Pre-existing OHOS warning:** `crates/forma-platform/src/harmonyos/hybrid.rs:16` emits `warning: unused import: forma_runtime::capability_denied` on `aarch64-unknown-linux-ohos`.

*(Pre-existing Win32 warnings also observed during `x86_64-pc-windows-gnu` check — left untouched in Task 5: `crates/forma-platform/src/win32/hybrid.rs:10,14` unused `capability_denied` import and `EXT` constant, and `crates/forma-platform/src/win32/surface.rs:971` unnecessary parentheses around pattern.)*

## Task 5 Local Verification Evidence (Verbatim Summary)

```text
# Toolchain pin, TODO, continue-on-error, e2e-cron awk, actionlint, shellcheck, pkg/pkg12, fmt
! grep -rnE 'dtolnay/rust-toolchain@nightly\b' .github/workflows/  -> exit 0 (OK: no floating @nightly)
! grep -rn 'TODO(post-first-green)' .github/workflows/              -> exit 0 (OK: no TODO(post-first-green))
! grep -rn 'continue-on-error: *true' .github/workflows/            -> exit 0 (OK: no continue-on-error: true)
resolved wasm-bindgen version: 0.2.130
! grep -n '0\.2\.130' .github/workflows/e2e-cron.yml                -> exit 0 (OK: e2e-cron has no hardcoded 0.2.130)
actionlint .github/workflows/*.yml                                -> exit 0
bash -n scripts/cross-check.sh && shellcheck scripts/cross-check.sh -> exit 0
test ! -e examples/forma-shell-web-demo/pkg && test ! -e examples/forma-shell-web-demo/pkg12 -> exit 0
.gitignore:2:examples/forma-shell-web-demo/pkg*	examples/forma-shell-web-demo/pkg
.gitignore:2:examples/forma-shell-web-demo/pkg*	examples/forma-shell-web-demo/pkg12
cargo fmt --all --check                                             -> exit 0

# Synthetic stub cargo matrix (missing podman in PATH)
default (missing podman) rc=1
  ERROR: podman 不可用;Linux gtk-ffi 类型检查需原生 Linux 容器(传 --allow-skip-podman 或设 CROSS_CHECK_SKIP_PODMAN=1 显式跳过)
--allow-skip-podman (missing podman) rc=0
  SKIP: podman 不可用(--allow-skip-podman);跳过 Linux gtk-ffi 容器类型检查
  cross-check: OK (22 crate-slots; 4/5 平台检查线,linux-gnu gtk-ffi skipped)
CROSS_CHECK_SKIP_PODMAN=1 (missing podman) rc=0
  SKIP: CROSS_CHECK_SKIP_PODMAN=1;跳过 Linux gtk-ffi 容器类型检查(M7.7 §4)
  cross-check: OK (22 crate-slots; 4/5 平台检查线,linux-gnu gtk-ffi skipped)
--bogus rc=2
  ERROR: unknown argument '--bogus' (supported: --allow-skip-podman)

# Python SAFETY audit (crates/, apps/, bindings/, excluding tests/benches/target/#[cfg(test)])
total_prod_unsafe=519 missing_safety=0

# Cross-target cargo check forma-platform (zero warnings in any edited ffi.rs)
cargo check -p forma-platform                                      -> exit 0 (0.61s)
cargo check -p forma-platform --target aarch64-unknown-linux-ohos  -> exit 0 (0.85s; 1 pre-existing warning in harmonyos/hybrid.rs:16)
cargo check -p forma-platform --target x86_64-pc-windows-gnu       -> exit 0 (6.35s; 3 pre-existing warnings in win32/hybrid.rs & win32/surface.rs)
cargo check -p forma-platform --target aarch64-linux-android       -> exit 0 (6.46s)
cargo check -p forma-platform --target aarch64-apple-ios           -> exit 0 (7.10s)

# AGENTS.md budget
wc -m < AGENTS.md -> 2841 (<= 3000)
```

## Dual-OS Wave Exit Gate (Stamped)

- **FinalBranchReviewer (`496cbc9..bac4886`):** `APPROVE` (0 Critical, 0 Important, 9 Minor triaged).
- **macOS (`rustc 1.99.1`, `task-2801`, exit `0`):**
  - `cargo fmt --all --check`: PASS
  - `cargo clippy --workspace --all-targets --all-features -- -D warnings`: PASS
  - `cargo test --workspace --quiet`: `1,699 passed; 0 failed; 2 ignored` (62 suites)
  - `cargo test -p forma-design --no-default-features --lib`: `115 passed; 0 failed`
  - `cargo test -p forma-kernel --no-default-features --lib --no-run` & `cargo test -p forma-layout --no-default-features --lib --no-run`: PASS
  - `cargo test --manifest-path apps/forma-inspect/Cargo.toml --no-default-features`: `26+4+6 = 36 passed; 0 failed`
  - `cargo test --manifest-path apps/forma-inspect/Cargo.toml --all-features`: `36+5+12 = 53 passed; 0 failed`
  - `cargo build -p forma-kernel --no-default-features`: PASS
  - `cargo check -p forma-render --features gpu` & `cargo test -p forma-render --features gpu`: `67 passed; 0 failed`
  - `cargo build -p forma-platform --target wasm32-unknown-unknown`: PASS
  - `cargo run -q -p forma-cli -- arch-lint`: `clean (11 crates checked, 0 violations)`
  - `cargo run -q -p forma-cli -- codegen-ir --check`: `OK`
  - `AGENTS.md`: `2,841 <= 3,000` chars; `forma-kernel`: `11,143 < 15,000` LOC
  - Anti-fake-green greps (`gpu.rs`, `overlay_pane.rs`, `ci.yml`, `build-ohos-host.sh`, `test-ohos-hap.sh`, `pkg`/`pkg12` absent): ALL PASS
  - `actionlint .github/workflows/*.yml`: `OK`
  - Python `SAFETY:` audit: `total_prod_unsafe=519 missing=0`
- **Podman Linux (`localhost/forma-wayland-vm:trixie`, `rustc 1.99.1`, `--offline --locked -j 1`, exit `0`):**
  - `cargo test --workspace`: `1,658 passed; 0 failed; 2 ignored` (62 suites)
  - `cargo test -p forma-design --no-default-features --lib`: `115 passed; 0 failed`
  - `cargo test -p forma-kernel --no-default-features --lib --no-run` & `cargo test -p forma-layout --no-default-features --lib --no-run`: PASS
  - `cargo test --manifest-path apps/forma-inspect/Cargo.toml --no-default-features`: `26+4+6 = 36 passed; 0 failed`
  - `cargo test --manifest-path apps/forma-inspect/Cargo.toml --all-features`: `36+5+12 = 53 passed; 0 failed`
  - Feature checks: `linux-x11`, `linux-wayland,fbdev`, `linux-atspi`, `linux-portal` ALL PASS (`gtk-ffi`: `SKIPPED_NO_GTK4_IN_VM`, covered by native `gates (ubuntu-latest)` at `ci.yml:150-155`).
- **Pending Remote / Hardware Gates (Explicitly Retained):**
  - `PENDING-HARDWARE-OHOS`: emulator `--sign-and-test` for `@ohos:deviceInfo`
  - `PENDING-CI-REMOTE`: `nightly-2026-10-15` Miri/ASan + Ubuntu `gtk-ffi`
