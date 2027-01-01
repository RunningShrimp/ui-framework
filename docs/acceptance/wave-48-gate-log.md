# Wave 48 Acceptance Gate Log (`SPEC-V6-01`)

- **Spec:** `docs/sdd/v6/SPEC-V6-01-SECURITY-CI-TRUTH-AND-SAFETY-HYGIENE.md`
- **Plan:** `docs/superpowers/plans/2026-12-31-wave-48-security-ci-truth-and-safety-hygiene.md`
- **Branch:** `feat/wave48-security-ci-truth-and-safety-hygiene`
- **Base Commit:** `b47eeb0` (`docs/sdd-v6-specs-and-plans`; SDD v5 `main` baseline `c6825fc`)
- **Pre-stamp HEAD (after Task 6 + Step 6 verification):** `daf9270` (7 code/test/doc commits: `0b005f9`, `51fafb7`, `f89de8e`, `9d30045`, `fcc9d48`, `6141c4a`, `daf9270`)
  - Task 1 (`P0-2`, `FG-06`, `R1`): `0b005f9`
  - Task 2 (`P0-5`, `FG-14`, `R2`): `51fafb7`
  - Task 3 (`P0-5`, `IC-09`, `R3`, `R4`): `f89de8e`
  - Task 4 (`P0-6`, `PG-14`, `R4`, `R5`): `9d30045`, `fcc9d48`
  - Task 5 (`R-W46-01`, `R6`): `6141c4a`
  - Task 6 (`R7`, `AC7`, `AC8` template): `daf9270` (fixes 3 doc nits in `docs/acceptance/wave-47-reaudit-packet.md:79,96,110` and adds this gate log template)
- **Host OS / Toolchain:** macOS arm64, `rustc 1.99.1 (58cf8f9c3 2026-10-13)`
- **Linux Container:** `localhost/forma-wayland-vm:trixie` (`rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `--offline --locked -j 1`; `dbus-run-session` absent locally so live AT-SPI probe skipped; live Weston/Xvfb runs of the 2 newly wired orphan tests deferred to `PENDING-CI-REMOTE`)

## `SPEC-V6-01` AC1–AC8 Tracking Table

| AC | Audit IDs | Criterion | Exact Command | Local / Task Output Snapshot | Dual-OS / Remote Closure Status |
| --- | --- | --- | --- | --- | --- |
| **AC1** | `P0-2`, `FG-06` | `dev/reload_script` requires explicit dev-mode gate (`-32604` on generic Bearer profile), writes SHA-256 hash-chained `AuditJournal` entries for allow/deny/rollback, fails closed on journal write error, and records actual non-zero `passed` counts (`> 0 passed; 0 failed`) | `cargo test -p forma-ax -- dev_reload journal governance && cargo test -p forma-cli --test dev_reload_e2e -- --test-threads=1` | `forma-ax` filtered: `30 passed; 0 failed` (includes `dev_reload_rejects_generic_bearer_profile_and_audits_denial`, `dev_reload_records_sha256_chain_for_allow_and_rollback`, `dev_reload_fails_closed_when_audit_journal_write_fails`; full `forma-ax`: `176+2+11+3+4+62` = `258/0`); `dev_reload_e2e`: `5 passed; 0 failed; 3 ignored` (macOS & Podman) | `CLOSED_LOCAL` (Dual-OS) |
| **AC2** | `P0-5`, `FG-14` | `dev_reload_fuic_rolls_back_malformed_mid_edit_and_keeps_state` is cross-platform (`#[cfg(unix)]` / `#[cfg(windows)]`), uses atomic temp + `rename`, and has RAII `Drop` cleanup | `cargo test -p forma-cli --test dev_reload_e2e -- --test-threads=1 && cargo check -p forma-cli --test dev_reload_e2e --target x86_64-pc-windows-gnu && awk '/fn dev_reload_fuic_rolls_back_malformed_mid_edit_and_keeps_state/,/^}/' crates/forma-cli/tests/dev_reload_e2e.rs \| { ! grep -q "AttachTarget::UnixSocket"; }` | `dev_reload_e2e`: `5 passed; 0 failed; 3 ignored` (macOS & Podman); `cargo check -p forma-cli --test dev_reload_e2e --target x86_64-pc-windows-gnu`: PASS (`0` warnings); `awk` scoped `AttachTarget::UnixSocket` negative check: PASS (`exit 0`) | `CLOSED_LOCAL` / `PENDING-CI-REMOTE` (native `windows-latest` runtime `dev_reload_fuic`) |
| **AC3** | `P0-5`, `IC-09` | Both orphaned Linux compositor tests wired with `--ignored --exact` in `ci.yml` and `platform-matrix.yml` | `grep -nE "wayland_weston_subsurface_mount_position_z_order_destroy\|x11_hybrid_shape_live_xvfb" .github/workflows/ci.yml .github/workflows/platform-matrix.yml` | `ORPHAN_WAYLAND_REFS=2` (`ci.yml:146`, `platform-matrix.yml:196`), `ORPHAN_X11_REFS=2` (`ci.yml:159`, `platform-matrix.yml:316`), both wired with `--ignored --exact` | `CLOSED_STATIC` / `PENDING-CI-REMOTE` (remote Weston + Xvfb live runs) |
| **AC4** | `P0-5` | Zero `dtolnay/rust-toolchain@master`, zero `allow-skip-podman` in `ci.yml`, `e2e-cron.yml` SwiftShader WebGL flags + real WebGL2/WebGPU adapter creation probe + `trap ` + `if-no-files-found: error`, `actionlint` clean, and `lsan-gpu.supp` breadth guard test reports actual non-zero `passed` counts (`> 0 passed; 0 failed`) | `! grep -rn "dtolnay/rust-toolchain@master" .github/workflows/ && ! grep -rn "allow-skip-podman" .github/workflows/ci.yml && grep -q "if-no-files-found: error" .github/workflows/e2e-cron.yml && grep -q -- "--enable-unsafe-swiftshader" .github/workflows/e2e-cron.yml && grep -q -- "--use-angle=swiftshader-webgl" .github/workflows/e2e-cron.yml && grep -q "trap " .github/workflows/e2e-cron.yml && grep -q 'getContext("webgl2")' .github/workflows/e2e-cron.yml && grep -q 'navigator.gpu.requestAdapter' .github/workflows/e2e-cron.yml && actionlint .github/workflows/*.yml && cargo test -p forma-cli --lib -- arch_lint_rejects_broad_lsan_supp_pattern` | `CONTINUE_ON_ERROR=0`, `TOOLCHAIN_MASTER=0`, `ALLOW_SKIP_PODMAN=0`; `e2e-cron.yml` probe lines (`:97-99` `trap`, `:128` `--enable-unsafe-swiftshader`, `:130` `--use-angle=swiftshader-webgl`, `:210` `getContext("webgl2")`, `:226` `navigator.gpu.requestAdapter`, `:249` `ADAPTER_PROBE`, `:270` `if-no-files-found: error`); `ci.yml:520-536` `guard lsan-gpu.supp stays driver-only` self-test; `actionlint`: PASS; `shellcheck`: PASS; `arch_lint_rejects_broad_lsan_supp_pattern`: `1 passed; 0 failed` | `CLOSED_LOCAL` / `PENDING-CI-REMOTE` (remote `e2e-cron.yml` SwiftShader `ADAPTER_PROBE` & `nightly-2026-10-15` GPU `asan-lsan`) |
| **AC5** | `P0-6`, `PG-14` | 4-line lookback `// SAFETY:` scan across `crates/`, `bindings/`, `packages/`, `examples/` (covering `unsafe {`, multiline `unsafe\n{`, `unsafe fn`, `unsafe impl`) reports `missing=0`; `arch-lint` rejects unannotated exempt outer hosts | `cargo test -p forma-cli --lib -- arch_lint && cargo run -q -p forma-cli -- arch-lint` (+ 4-line lookback `// SAFETY:` scan across `crates/`, `bindings/`, `packages/`, `examples/`) | `cargo test -p forma-cli --lib -- arch_lint`: `19 passed; 0 failed; 0 ignored`; `arch-lint`: `clean (11 crates checked, 0 violations)` (lexer-aware 4-dir `SAFETY:` check == `0` missing; raw Python regex flagged `3` string literals inside `arch_lint.rs:672,678,679`, not real `unsafe` blocks) | `CLOSED_LOCAL` (Dual-OS) |
| **AC6** | `R-W46-01`, `R6` | `win32/ffi.rs` `RoInitGuard` + `ts_advise_sink` null-vtable/borrow guard, `harmonyos/ffi.rs` `GetData` non-null cleanup on error, `linux/x11/ffi.rs` `DlCloseGuard` on init failure, with actual non-zero `passed` counts (`> 0 passed; 0 failed`) | `cargo test -p forma-platform --features linux-x11 --lib -- x11_dlclose_on_init_failure harmonyos_getdata_destroys_nonnull_on_error win32_ro_init_guard win32_advise_sink_validates_vtable_and_borrow_before_release && cargo check -p forma-platform --target x86_64-pc-windows-gnu && cargo check -p forma-platform --target aarch64-unknown-linux-ohos` | 4/4 tests PASS across Dual-OS: macOS `3 passed; 0 failed` (`win32_ro_init_guard_balances_only_s_ok_and_s_false`, `win32_advise_sink_validates_vtable_and_borrow_before_release`, `harmonyos_getdata_destroys_nonnull_on_error`) + Podman `linux-x11` `292/0/2` (includes `x11_dlclose_on_init_failure`); `x86_64-pc-windows-gnu --tests` & `aarch64-unknown-linux-ohos`: PASS | `CLOSED_LOCAL` (Dual-OS) |
| **AC7** | `R7` | `docs/acceptance/wave-47-reaudit-packet.md` `:79` splits `R-W46-01` in-place as `DEFERRED (Wave 46)`, `:96` fixes `15.1 MiB -> 14.74 MiB`, `:110` adds `live AT-SPI probe skipped`, line count stays `186` | `sed -n '110p' docs/acceptance/wave-47-reaudit-packet.md \| grep -q 'live AT-SPI probe skipped' && sed -n '96p' docs/acceptance/wave-47-reaudit-packet.md \| grep -qF '14.74 MiB' && ! grep -qF '15.1 MiB' docs/acceptance/wave-47-reaudit-packet.md && sed -n '79p' docs/acceptance/wave-47-reaudit-packet.md \| grep -q 'DEFERRED (Wave 46)' && ! sed -n '79p' docs/acceptance/wave-47-reaudit-packet.md \| grep -qE 'PENDING-\*[^)]*R-W46-01' && test "$(wc -l < docs/acceptance/wave-47-reaudit-packet.md)" -eq 186` | `AC7_110_OK`, `AC7_96_OK`, `AC7_NO_15_1_OK`, `AC7_79_OK` (negative `PENDING-*` tuple check PASS), `AC7_LINES_186_OK` | `CLOSED_LOCAL` |
| **AC8** | Exit Gate | Dual-OS workspace gate green (`fmt`, `clippy`, `test`, `arch-lint`, `forma-kernel --no-default-features`, `< 15,000` LOC, `AGENTS.md <= 3,000` chars) | macOS + Podman Linux exit gate commands below | macOS: `62 suites, 1812 passed, 0 failed, 3 ignored`; Podman Linux: `62 suites, 1771 passed, 0 failed, 3 ignored`; `KERNEL_LOC=11693`, `AGENTS_MD_CHARS=2841`, `CORE_CRATES=11` | `CLOSED_LOCAL` (Dual-OS; remote/hardware items tracked below) |

## Verbatim Dual-OS Wave 48 Exit Gate Metrics

> Every metric line below is populated strictly from observed Dual-OS Exit Gate outputs. Failed/skipped/deferred caveats are preserved verbatim.

```text
PRE_STAMP_HEAD:           daf9270 (branch feat/wave48-security-ci-truth-and-safety-hygiene, base b47eeb0; commits: 0b005f9, 51fafb7, f89de8e, 9d30045, fcc9d48, 6141c4a, daf9270)
REVIEWER_VERDICT:         APPROVED_WITH_NOTES (W48 Final Branch Reviewer: 0 Critical, all 23 deferred minors SAFE TO DEFER)
CORE_CRATES:              11 (NO_OHOS_LOCK)
KERNEL_LOC:               11693 (< 15000)
AGENTS_MD_CHARS:          2841 (<= 3000)

# macOS Host Exit Gate
MACOS_RUSTC:              rustc 1.99.1 (58cf8f9c3 2026-10-13)
MACOS_FMT:                PASS (cargo fmt --all --check)
MACOS_CLIPPY:             PASS (cargo clippy --workspace --all-targets --all-features -- -D warnings)
MACOS_TEST_WORKSPACE:     62 suites, 1812 passed, 0 failed, 3 ignored (cargo test --workspace --quiet; forma-ax 176+2+11+3+4+62=258/0; forma-render --features gpu Metal 83/0/0; macos_main_thread 16/16; live_ax_attach_e2e 2/2; swift test examples/forma-ios-host 21 tests passed)
MACOS_DEV_RELOAD_E2E:     5 passed; 0 failed; 3 ignored (cargo test -p forma-cli --test dev_reload_e2e -- --test-threads=1)
MACOS_KERNEL_NO_STD:      PASS (cargo build -p forma-kernel --no-default-features; forma-design --no-default-features PASS; wasm32-unknown-unknown PASS)
MACOS_ARCH_LINT:          clean (11 crates checked, 0 violations)
MACOS_CODEGEN_CAPTURE:    codegen-ir --check OK; --check-widget-catalog: 79/79 widgets aligned (missing=0, extra=0, stubs=0); capture --check --backends cpu,gpu --platform macos-aarch64: True, count: 12, min_ssim: 0.999999972606801, max_diff: 1
MACOS_WEB_E2E:            PASS (scripts/check-web-e2e.sh: web_slim total_gz9=412,820 / 1,192,755 B (headroom +779,935 B, concat_gz9=413,156 B), full_demo total_gz9=1,258,035 / 1,258,291 B (headroom +256 B, concat_gz9=1,258,346 B), WebGPU scene_direct=5 cpu_uploads=0 atlas_uploads=331, COOP/COEP cross_origin_isolated=true shared_array_buffer=true, canvas2d@DPR=2 PASS, forma-ts 20/20)
WINDOWS_GNU_TESTS_CHECK:  PASS_SCOPED: cargo check -p forma-cli --test dev_reload_e2e --target x86_64-pc-windows-gnu passed 0 warnings; cargo check -p forma-platform --target x86_64-pc-windows-gnu --tests PASS; note full cargo check -p forma-cli --tests hits pre-existing out-of-scope attach.rs:1682 (post_mcp_pipe missing) & live_ax_attach_e2e.rs:25 (unused NEXT_SOCK_SEQ), tracked for Wave 51
OHOS_TARGET_CHECK:        PASS (cargo check -p forma-platform --target aarch64-unknown-linux-ohos; 2/9 OHOS hardware/cross runtime checks remain exit 2 non-local)
ANDROID_NDK_CHECK:        PASS (ANDROID_NDK_HOME=... cargo check -p forma-android-e2e --target aarch64-linux-android; 2 pre-existing dead_code warnings at lib.rs:25,27)
ACTIONLINT:               PASS (actionlint .github/workflows/*.yml; shellcheck scripts/check-web-e2e.sh scripts/check-ios-sim.sh scripts/cross-check.sh PASS; CONTINUE_ON_ERROR=0, TOOLCHAIN_MASTER=0, ALLOW_SKIP_PODMAN=0, ORPHAN_WAYLAND_REFS=2, ORPHAN_X11_REFS=2)
SAFETY_AUDIT_4LINE:       0 missing (lexer-aware 4-dir SAFETY: check across crates/, bindings/, packages/, examples/; note raw Python regex flagged 3 string literals inside arch_lint.rs:672,678,679, not real unsafe blocks)
AC7_PACKET_ERRATA:        AC7_110_OK, AC7_96_OK, AC7_NO_15_1_OK, AC7_79_OK, AC7_LINES_186_OK

# Podman Linux Exit Gate
PODMAN_IMAGE:             localhost/forma-wayland-vm:trixie (--offline --locked -j 1; disk headroom: 12G free, 91% used)
PODMAN_RUSTC:             rustc 1.99.1 (58cf8f9c3 2026-10-13)
PODMAN_FMT:               PASS (cargo fmt --all --check)
PODMAN_CLIPPY:            PASS (cargo clippy --workspace --all-targets --all-features -- -D warnings)
PODMAN_TEST_WORKSPACE:    62 suites, 1771 passed, 0 failed, 3 ignored (cargo test --workspace --offline --locked -j 1 --quiet; dev_reload_e2e -- --test-threads=1: 5 passed; 0 failed; 3 ignored; forma-render --features gpu Lavapipe 83 passed; 0 failed; 0 ignored; live_ax_attach_e2e: 1/1 passed (TCP/Unix/pipe bridge only; live AT-SPI probe skipped — dbus-run-session absent locally; CI requires FORMA_REQUIRE_LIVE_ATSPI=1))
PODMAN_X11_TESTS:         linux-portal 265/0; linux-x11 292/0/2 (-D warnings clean in Task 5; note linux-x11,gpu pre-existing unused re-export GpuAttachError at x11/ffi.rs:131); linux-atspi 265/0; WAYLAND_FBDEV_CHECK_OK; FORMA_DESIGN_NO_STD_OK
PODMAN_ARCH_LINT:         clean (11 crates checked, 0 violations)
PODMAN_KERNEL_NO_STD:     PASS (cargo build -p forma-kernel --no-default-features)
PODMAN_COMPOSITOR_ORPHANS: PENDING-CI-REMOTE (live Weston/Xvfb runs of the 2 newly wired orphan tests deferred to remote CI runners)
```

## Task 6 Errata Verification Output (`sed -n '79p;96p;110p'`)

```text
| **Remote CI / Hardware / Owner Closure Status** | Explicit `PENDING-*` ledger (`R-CI-01`, `R-GLD-01`, `R-HW-01..04`, `R-OWN-01`); separate `DEFERRED (Wave 46)` safety nits (`R-W46-01`, non-remote CI/hardware/owner item, scheduled for Wave 48) | Never conflated with local green or remote/hardware/owner blockers; zero fake-green entries |
| `R-PERF-01` | `collection-view` Peak RSS | Podman Linux release `bench --check` (`collection-view`): `peak_rss_bytes = 82,489,344` (`78.7 MiB` `VmHWM` vs `134,217,728 B` budget; steady `rss_bytes = 15,454,208`) | `PASS (within budget, follow-up)` | Tracked for follow-up (`78.7 MiB` `VmHWM` transient high-water mark vs `14.74 MiB` steady RSS, `15,454,208 B`); `variable-height 100k` `peak_rss_bytes = 6,963,200` (`<= 20,971,520`) |
- `cargo test -p forma-cli --test live_ax_attach_e2e`: `2/2 passed` (macOS) / `1/1 passed` (Podman Linux: TCP/Unix/pipe bridge only, live AT-SPI probe skipped — `dbus-run-session` absent locally; CI requires `FORMA_REQUIRE_LIVE_ATSPI=1`)
```

## Explicit Pending Remote / Hardware / Follow-Up Ledger

- `PENDING-CI-REMOTE`: Remote GitHub Actions execution of `.github/workflows/ci.yml`, `platform-matrix.yml` (`windows-latest` native runtime `dev_reload_fuic`, Weston `wayland_weston_subsurface_mount_position_z_order_destroy`, Xvfb `x11_hybrid_shape_live_xvfb`, pinned `dtolnay/rust-toolchain` SHA, Podman-enforced `cross-check.sh`), `e2e-cron.yml` (live SwiftShader WebGL2/WebGPU `ADAPTER_PROBE` + `if-no-files-found: error`), and remote `nightly-2026-10-15` GPU `asan-lsan`.
- `PENDING-HARDWARE-OHOS` / `PENDING-HARDWARE-*`: 38 non-local OS goldens, 2/9 OHOS `exit 2`, and physical HarmonyOS/mobile/desktop device gates remain outside Wave 48 scope (tracked under `SPEC-V6-01` §5 and later waves).
- **Pre-existing Out-of-Scope Tracked Items:** `attach.rs:1682` (`post_mcp_pipe` missing on `x86_64-pc-windows-gnu --tests`) & `live_ax_attach_e2e.rs:25` (unused `NEXT_SOCK_SEQ`), tracked for Wave 51; `x11/ffi.rs:131` pre-existing unused re-export `GpuAttachError` under `linux-x11,gpu`; `crates/forma-android-e2e/src/lib.rs:25,27` 2 pre-existing `dead_code` warnings.
- **Adjacent Wave 47 Packet Echoes (untouched under strict `:79,96,110` Task 6 scope):** `docs/acceptance/wave-47-reaudit-packet.md` lines `:59`, `:90`, `:93`, `:166`, and `:186` retain pre-existing phrasing echoes (`:59` W46 summary column with `:3387`; `:90` `R-HW-02` `1/1` note without `live AT-SPI probe skipped` — optional follow-up; `:93` `R-W46-01` citing `:3387` vs `:3389`; `:166` `PODMAN_LIVE_AX_ATTACH: 1/1 passed` without `live AT-SPI probe skipped`; `:186` checklist item 10 listing `R-W46-01` alongside `R-CI-01..R-OWN-01`). Flagged transparently rather than silently widening the 3-line Task 6 patch.
