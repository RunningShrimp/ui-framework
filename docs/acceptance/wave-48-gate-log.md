# Wave 48 Acceptance Gate Log (`SPEC-V6-01`)

- **Spec:** `docs/sdd/v6/SPEC-V6-01-SECURITY-CI-TRUTH-AND-SAFETY-HYGIENE.md`
- **Plan:** `docs/superpowers/plans/2026-12-31-wave-48-security-ci-truth-and-safety-hygiene.md`
- **Branch:** `feat/wave48-security-ci-truth-and-safety-hygiene`
- **Base Commit:** `b47eeb0` (`docs/sdd-v6-specs-and-plans`; SDD v5 `main` baseline `c6825fc`)
- **Pre-stamp HEAD (after Task 6 + Step 6 verification):** `PENDING-STEP6-GATE`
  - Task 1 (`P0-2`, `FG-06`, `R1`): `0b005f9`
  - Task 2 (`P0-5`, `FG-14`, `R2`): `51fafb7`
  - Task 3 (`P0-5`, `IC-09`, `R3`, `R4`): `f89de8e`
  - Task 4 (`P0-6`, `PG-14`, `R4`, `R5`): `9d30045`, `fcc9d48`
  - Task 5 (`R-W46-01`, `R6`): `6141c4a`
  - Task 6 (`R7`, `AC7`, `AC8` template): this commit (fixes 3 doc nits in `docs/acceptance/wave-47-reaudit-packet.md:79,96,110` and adds this gate log template)
- **Host OS / Toolchain:** `PENDING-STEP6-GATE` (macOS arm64, `rustc --version`)
- **Linux Container:** `PENDING-STEP6-GATE` (exact Podman image tag executed — e.g. `docker.io/library/rust:1.99-trixie` or `localhost/forma-wayland-vm:trixie`; note absent binaries such as `dbus-run-session`/`Xvfb`/`weston` if applicable)

## `SPEC-V6-01` AC1–AC8 Tracking Table

| AC | Audit IDs | Criterion | Exact Command | Local / Task Output Snapshot | Dual-OS / Remote Closure Status |
| --- | --- | --- | --- | --- | --- |
| **AC1** | `P0-2`, `FG-06` | `dev/reload_script` requires explicit dev-mode gate (`-32604` on generic Bearer profile), writes SHA-256 hash-chained `AuditJournal` entries for allow/deny/rollback, fails closed on journal write error, and records actual non-zero `passed` counts (`> 0 passed; 0 failed`) | `cargo test -p forma-ax -- dev_reload journal governance && cargo test -p forma-cli --test dev_reload_e2e -- --test-threads=1` | `PENDING-STEP6-GATE` | `PENDING-STEP6-GATE` |
| **AC2** | `P0-5`, `FG-14` | `dev_reload_fuic_rolls_back_malformed_mid_edit_and_keeps_state` is cross-platform (`#[cfg(unix)]` / `#[cfg(windows)]`), uses atomic temp + `rename`, and has RAII `Drop` cleanup | `cargo test -p forma-cli --test dev_reload_e2e -- --test-threads=1 && cargo check -p forma-cli --tests --target x86_64-pc-windows-gnu && ! grep -n "AttachTarget::UnixSocket" crates/forma-cli/tests/dev_reload_e2e.rs` | `PENDING-STEP6-GATE` | `PENDING-STEP6-GATE` / `PENDING-CI-REMOTE` (`windows-latest` execution) |
| **AC3** | `P0-5`, `IC-09` | Both orphaned Linux compositor tests wired with `--ignored --exact` in `ci.yml` and `platform-matrix.yml` | `grep -nE "wayland_weston_subsurface_mount_position_z_order_destroy\|x11_hybrid_shape_live_xvfb" .github/workflows/ci.yml .github/workflows/platform-matrix.yml` | `PENDING-STEP6-GATE` | `PENDING-STEP6-GATE` / `PENDING-CI-REMOTE` (remote Weston + Xvfb `1 passed; 0 ignored`) |
| **AC4** | `P0-5` | Zero `dtolnay/rust-toolchain@master`, zero `allow-skip-podman` in `ci.yml`, `e2e-cron.yml` SwiftShader WebGL flags + real WebGL2/WebGPU adapter creation probe + `trap ` + `if-no-files-found: error`, `actionlint` clean, and `lsan-gpu.supp` breadth guard test reports actual non-zero `passed` counts (`> 0 passed; 0 failed`) | `! grep -rn "dtolnay/rust-toolchain@master" .github/workflows/ && ! grep -rn "allow-skip-podman" .github/workflows/ci.yml && grep -q "if-no-files-found: error" .github/workflows/e2e-cron.yml && grep -q -- "--enable-unsafe-swiftshader" .github/workflows/e2e-cron.yml && grep -q -- "--use-angle=swiftshader-webgl" .github/workflows/e2e-cron.yml && grep -q "trap " .github/workflows/e2e-cron.yml && grep -q 'getContext("webgl2")' .github/workflows/e2e-cron.yml && grep -q 'navigator.gpu.requestAdapter' .github/workflows/e2e-cron.yml && actionlint .github/workflows/*.yml && cargo test -p forma-cli -- arch_lint_rejects_broad_lsan_supp_pattern` | `PENDING-STEP6-GATE` | `PENDING-STEP6-GATE` / `PENDING-CI-REMOTE` (remote workflow runs & WebGL/WebGPU adapter probe) |
| **AC5** | `P0-6`, `PG-14` | 4-line lookback `// SAFETY:` scan across `crates/`, `bindings/`, `packages/`, `examples/` (covering `unsafe {`, multiline `unsafe\n{`, `unsafe fn`, `unsafe impl`) reports `missing=0`; `arch-lint` rejects unannotated exempt outer hosts | `cargo test -p forma-cli -- arch_lint && cargo run -q -p forma-cli -- arch-lint` (+ 4-line lookback `// SAFETY:` scan across `crates/`, `bindings/`, `packages/`, `examples/`) | `PENDING-STEP6-GATE` | `PENDING-STEP6-GATE` |
| **AC6** | `R-W46-01`, `R6` | `win32/ffi.rs` `RoInitGuard` + `ts_advise_sink` null-vtable/borrow guard, `harmonyos/ffi.rs` `GetData` non-null cleanup on error, `linux/x11/ffi.rs` `DlCloseGuard` on init failure, with actual non-zero `passed` counts (`> 0 passed; 0 failed`) | `cargo test -p forma-platform --features linux-x11 -- x11_dlclose_on_init_failure harmonyos_getdata_destroys_nonnull_on_error win32_ro_init_guard win32_advise_sink_validates_vtable_and_borrow_before_release && cargo check -p forma-platform --target x86_64-pc-windows-gnu && cargo check -p forma-platform --target aarch64-unknown-linux-ohos` | `PENDING-STEP6-GATE` | `PENDING-STEP6-GATE` |
| **AC7** | `R7` | `docs/acceptance/wave-47-reaudit-packet.md` `:79` splits `R-W46-01` in-place as `DEFERRED (Wave 46)`, `:96` fixes `15.1 MiB -> 14.74 MiB`, `:110` adds `live AT-SPI probe skipped`, line count stays `186` | `sed -n '110p' docs/acceptance/wave-47-reaudit-packet.md \| grep -q 'live AT-SPI probe skipped' && sed -n '96p' docs/acceptance/wave-47-reaudit-packet.md \| grep -q '14.74 MiB' && ! grep -q '15.1 MiB' docs/acceptance/wave-47-reaudit-packet.md && sed -n '79p' docs/acceptance/wave-47-reaudit-packet.md \| grep -q 'DEFERRED (Wave 46)' && test "$(wc -l < docs/acceptance/wave-47-reaudit-packet.md)" -eq 186` | `PENDING-STEP6-GATE` | `PENDING-STEP6-GATE` |
| **AC8** | Exit Gate | Dual-OS workspace gate green (`fmt`, `clippy`, `test`, `arch-lint`, `forma-kernel --no-default-features`, `< 15,000` LOC, `AGENTS.md <= 3,000` chars) | macOS + Podman Linux exit gate commands below | `PENDING-STEP6-GATE` | `PENDING-STEP6-GATE` |

## Verbatim Dual-OS Wave 48 Exit Gate Metrics

> Populate every pending Step 6 metric line strictly from real command output captured during the Dual-OS Exit Gate. Preserve any failed/skipped caveats verbatim.

```text
PRE_STAMP_HEAD:           PENDING-STEP6-GATE
REVIEWER_VERDICT:         PENDING-STEP6-GATE
CORE_CRATES:              PENDING-STEP6-GATE (expect: 11)
KERNEL_LOC:               PENDING-STEP6-GATE (expect: < 15000; Wave 47 pre-W48 baseline: 11693)
AGENTS_MD_CHARS:          PENDING-STEP6-GATE (expect: <= 3000; Wave 47 pre-W48 baseline: 2841)

# macOS Host Exit Gate
MACOS_RUSTC:              PENDING-STEP6-GATE
MACOS_FMT:                PENDING-STEP6-GATE (cargo fmt --all --check)
MACOS_CLIPPY:             PENDING-STEP6-GATE (cargo clippy --workspace --all-targets --all-features -- -D warnings)
MACOS_TEST_WORKSPACE:     PENDING-STEP6-GATE (cargo test --workspace)
MACOS_DEV_RELOAD_E2E:     PENDING-STEP6-GATE (cargo test -p forma-cli --test dev_reload_e2e -- --test-threads=1)
MACOS_KERNEL_NO_STD:      PENDING-STEP6-GATE (cargo build -p forma-kernel --no-default-features)
MACOS_ARCH_LINT:          PENDING-STEP6-GATE (cargo run -q -p forma-cli -- arch-lint)
WINDOWS_GNU_TESTS_CHECK:  PENDING-STEP6-GATE (cargo check -p forma-cli --tests --target x86_64-pc-windows-gnu && cargo check -p forma-platform --target x86_64-pc-windows-gnu)
OHOS_TARGET_CHECK:        PENDING-STEP6-GATE (cargo check -p forma-platform --target aarch64-unknown-linux-ohos)
ANDROID_NDK_CHECK:        PENDING-STEP6-GATE (if ANDROID_NDK_HOME set; otherwise record SKIPPED_NO_NDK)
ACTIONLINT:               PENDING-STEP6-GATE (actionlint .github/workflows/*.yml)
SAFETY_AUDIT_4LINE:       PENDING-STEP6-GATE (crates/, bindings/, packages/, examples/; expect missing=0)
AC7_PACKET_ERRATA:        PENDING-STEP6-GATE (line-scoped :79 DEFERRED (Wave 46), :96 14.74 MiB / zero 15.1 MiB, :110 live AT-SPI probe skipped, wc -l == 186)

# Podman Linux Exit Gate
PODMAN_IMAGE:             PENDING-STEP6-GATE
PODMAN_RUSTC:             PENDING-STEP6-GATE
PODMAN_FMT:               PENDING-STEP6-GATE (cargo fmt --all --check)
PODMAN_CLIPPY:            PENDING-STEP6-GATE (cargo clippy --workspace --all-targets --all-features -- -D warnings)
PODMAN_TEST_WORKSPACE:    PENDING-STEP6-GATE (cargo test --workspace)
PODMAN_X11_TESTS:         PENDING-STEP6-GATE (cargo test -p forma-platform --features linux-x11)
PODMAN_ARCH_LINT:         PENDING-STEP6-GATE (cargo run -q -p forma-cli -- arch-lint)
PODMAN_KERNEL_NO_STD:     PENDING-STEP6-GATE (cargo build -p forma-kernel --no-default-features)
PODMAN_COMPOSITOR_ORPHANS: PENDING-STEP6-GATE (record 1/0 results if weston/xvfb available, else SKIPPED_NO_COMPOSITOR + PENDING-CI-REMOTE)
```

## Task 6 Errata Verification Output (`sed -n '79p;96p;110p'`)

```text
PENDING-STEP6-GATE
```

## Explicit Pending Remote / Hardware / Follow-Up Ledger

- `PENDING-CI-REMOTE`: Remote GitHub Actions execution of `.github/workflows/ci.yml`, `platform-matrix.yml` (`windows-latest` `dev_reload_e2e`, Weston `wayland_weston_subsurface_mount_position_z_order_destroy`, Xvfb `x11_hybrid_shape_live_xvfb`, pinned `dtolnay/rust-toolchain` SHA, Podman-enforced `cross-check.sh`), and `e2e-cron.yml` (SwiftShader WebGL2/WebGPU adapter probe + `if-no-files-found: error`).
- `PENDING-HARDWARE-OHOS` / `PENDING-HARDWARE-*`: Physical HarmonyOS/mobile/desktop device gates remain outside Wave 48 scope (tracked under `SPEC-V6-01` §5 and later waves).
- **Adjacent Wave 47 Packet Echoes (untouched under strict `:79,96,110` Task 6 scope):** `docs/acceptance/wave-47-reaudit-packet.md` lines `:59`, `:90`, `:93`, `:166`, and `:186` retain pre-existing phrasing echoes (`:59` W46 summary column with `:3387`; `:90` `R-HW-02` `1/1` note without `live AT-SPI probe skipped` — optional follow-up; `:93` `R-W46-01` citing `:3387` vs `:3389`; `:166` `PODMAN_LIVE_AX_ATTACH: 1/1 passed` without `live AT-SPI probe skipped`; `:186` checklist item 10 listing `R-W46-01` alongside `R-CI-01..R-OWN-01`). Flagged transparently rather than silently widening the 3-line Task 6 patch.
