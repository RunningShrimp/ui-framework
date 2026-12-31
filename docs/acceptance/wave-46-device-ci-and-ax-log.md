# Wave 46 Acceptance Gate Log (`SPEC-V5-05`)

- **Spec:** `docs/sdd/v5/SPEC-V5-05-DEVICE-CI-OS-SHELL-AND-LIVE-A11Y.md`
- **Branch:** `feat/wave46-device-ci-os-shell-and-live-a11y`
- **Base Commit:** `d2e3d83` (`docs(acceptance): stamp Wave 45 dual-OS exit gate metrics`); spec baseline `91798d6`
  - Task 1: `2b28500` (`ci(matrix): run Android emulator on macos-latest, enable iOS rquickjs, keep OHOS guards fail-closed`)
  - Task 2: `f21eef2` (`feat(desktop): add Linux tray/hotkey, macOS hotkey/notif, and Win32 shell/TSF/UIA relations`)
  - Task 2 fix: `2f31d4b` (`fix(desktop): fix non-null UNUserNotificationCenter block, BindShortcuts cancel, tray v4 dedup, and WM_DESTROY TSF teardown`)
  - Task 3: `bf59f06` (`feat(mobile,ohos): implement clipboard, IME, foldable, and Apple Pencil bridges`)
  - Task 3 fix: `081a409` (`fix(android): fix DragDropEvent::Enter type, setComposingRegion sync, and 4 MiB JNI string cap`)
  - Task 4: `(this commit)` (`test(a11y): expand live_ax_attach_e2e to Linux AT-SPI2 and macOS Accessibility`)
- **Host OS / Toolchain:** macOS (arm64), `rustc 1.99.1`, `node v26.15.0`, `actionlint` installed, Google Chrome + `wasm-bindgen` + `wasm-opt` installed
- **Linux Container:** `localhost/forma-wayland-vm:trixie` (`--offline --locked -j 1`, `forma-linux-target` volume) via Podman (`dbus-run-session`, `dbus-send`, `dbus-daemon`, `at-spi2-core`, and `node` are **not** installed in the image; `pgrep` is installed)

## `SPEC-V5-05` AC1–AC7 Tracking Table

| AC | Criterion | Evidence / Commit | Task Local Status | Final Dual-OS / Remote Status |
| --- | --- | --- | --- | --- |
| **AC1** | `! git grep -n 'runner-pending' .github/workflows/platform-matrix.yml` exits `0`; platform jobs `real-test`; `ios-simulator` omits `--skip-rquickjs` | Task 1 (`2b28500`); verified `! git grep -n 'runner-pending'` exits `0` (`EXIT=1` on raw grep); **honest count: 7/9 hosted `real-test` vs 2/9 hardware-gated OHOS `exit 2`** (`harmonyos-mobile:788`, `harmonyos-pc:889`, emitting `unprovisioned-self-hosted-runner` / `fork-pr-isolated`) | **PASS (7/9 hosted; 2/9 OHOS hardware-gated)** | `PENDING-STEP6-GATE` / `PENDING-CI-REMOTE` / `PENDING-HARDWARE-*` |
| **AC2** | Linux `StatusNotifierItem`/hotkey, macOS hotkey/notif, Win32 `IFileSaveDialog`/tray/Toast/TSF/UIA relation unit + CI tests pass | Task 2 (`f21eef2`, `2f31d4b`); `macos_main_thread` `15/15 passed` | **PASS (macOS local)** | `PENDING-STEP6-GATE` / `PENDING-CI-REMOTE` / `PENDING-HARDWARE-*` |
| **AC3** | OHOS `OH_Pasteboard` & Android `ClipboardManager` no longer unconditionally return `CapabilityDenied`; iOS `swift test` asserts keyboard inset, `UITextInput`, `UITouchTypePencil` | Task 3 (`bf59f06`, `081a409`); unconditional stubs removed from `android/{mod,surface}.rs`, `ios/{mod,surface}.rs`, `harmonyos/ffi.rs` | **PASS (source + unit)** | `PENDING-STEP6-GATE` / `PENDING-HARDWARE-*` |
| **AC4** | `platform-matrix.yml` runs `live_ax_attach_e2e` in `windows`, `linux-wayland` (`at-spi2-core` + `dbus-run-session --` + post-exit `pgrep` check), and `macos` (`NSAccessibility` main-thread); OHOS v3 & Web ARIA DOM mirror assertions green | Task 4 (`(this commit)`); macOS `live_ax_attach_e2e` `2/2 passed` (with and without `-- --nocapture`); `bindings/forma-ohos-napi` `18/18 passed` (incl. `capi_get_ax_snapshot_v3_handles_null_short_buf_and_roundtrips_rich_fields`, already run by `.github/workflows/ci.yml:285-293`); `web::aria_mirror` `3/3 passed`; `tests/e2e/e2e.mjs` Chrome CDP Pass 1 (`webgpu@DPR=1`) & Pass 2 (`canvas2d@DPR=2`) both `PASS ARIA 镜像 DOM 校验 nodes=90/90 interactive_labeled=26 focused=1`; `actionlint .github/workflows/platform-matrix.yml` exit `0` | **PASS (local macOS + OHOS v3 + Chrome CDP)** | `PENDING-STEP6-GATE` / `PENDING-CI-REMOTE` / `PENDING-HARDWARE-VOICEOVER-TCC` / `PENDING-HARDWARE-ORCA-EMBED` |
| **AC5** | `FG-19` (Android cross-track mismatch) closed | Tasks 1 & 3 (`2b28500`, `bf59f06`, `081a409`) | **PENDING-STEP6-GATE** | `PENDING-STEP6-GATE` |
| **AC6** | Split `CapabilityDenied` ledger vs `91798d6` (`336`) and `d2e3d83` (`400`) recorded honestly without suppressing genuine fail-closed guards | Split ledger below (exact reproducible grep commands) | **RECORDED (escalated for owner ruling — see below)** | `PENDING-STEP6-GATE` |
| **AC7** | Unified Dual-OS Wave Exit Gate green | Pending final Wave 46 Step 6 stamp | `PENDING-STEP6-GATE` | `PENDING-STEP6-GATE` |

## `CapabilityDenied` Split Ledger (`SPEC-V5-05-AC6`)

### 1. Reproducible Raw Grep Counts (`crates/forma-platform/`)

```bash
# Uppercase variant / doc references (SPEC-V5-05-AC6 baseline = 336 at 91798d6)
git grep -n 'CapabilityDenied' 91798d6 -- crates/forma-platform/ | wc -l
git grep -n 'CapabilityDenied' d2e3d83 -- crates/forma-platform/ | wc -l
git grep -n 'CapabilityDenied' 081a409 -- crates/forma-platform/ | wc -l
grep -rn   'CapabilityDenied' crates/forma-platform/ | wc -l

# Lowercase helper mentions and call sites
git grep -n 'capability_denied'  <REF> -- crates/forma-platform/ | wc -l
git grep -n 'capability_denied(' <REF> -- crates/forma-platform/ | wc -l
```

| Ref | Meaning | `CapabilityDenied` | `capability_denied` | `capability_denied(` | Delta vs `91798d6` (`336`) | Delta vs `d2e3d83` (`400`) |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `91798d6` | Spec baseline (`SPEC-V5-05-AC6`) | `336` | `293` | `265` | `0` | `-64` |
| `d2e3d83` | Wave 45 Dual-OS Exit Gate (pre-Wave-46) | `400` | `329` | `300` | `+64` (`+68 / -4`) | `0` |
| `081a409` | Post-Tasks 1–3 HEAD | `436` | `376` | `344` | `+100` | `+36` (`+71 / -35`) |
| Task 4 working tree | Post-Task 4 (adds `0` `CapabilityDenied` hits) | `436` | `376` | `344` | `+100` | `+36` |

### 2. Split Classification Table (Strict Honesty — Zero Suppressed Fail-Closed Guards)

| Category | Scope | Verified Breakdown | Policy |
| --- | --- | --- | --- |
| **(a) Eliminated unimplemented-capability stubs (Wave 46)** | Tasks 2 & 3 (`28` stubs eliminated across desktop/mobile/OHOS tracks) | **Task 2 (`f21eef2` + `2f31d4b`) — `13` desktop `OsShell`/UIA stubs/fallbacks replaced:** overrode `12` default `OsShell` fallback methods (Wayland `create_tray`, `remove_tray`, `register_global_hotkey`, `unregister_global_hotkey`; X11 `create_tray`, `remove_tray`, `register_global_hotkey`, `unregister_global_hotkey`; macOS `register_global_hotkey`, `unregister_global_hotkey`, `send_notification`, `request_permission`) plus Win32 `IFileSaveDialog`/tray/Toast/TSF/UIA relations (`win32/ffi.rs`, `win32/surface.rs`, `-1` test assertion line in `macos_main_thread.rs`). **Task 3 (`bf59f06` + `081a409`) — `15` mobile/OHOS clipboard/IME/foldable stubs replaced:** removed `14` unconditional `capability_denied(` stub call sites (`android/mod.rs` `-3`, `android/surface.rs` `-3`, `ios/mod.rs` `-3`, `ios/surface.rs` `-3`, `harmonyos/ffi.rs` `-2`) plus `harmonyos/pc_ffi.rs` pasteboard probe (`34` uppercase `CapabilityDenied` lines removed across docs/code/tests). | **Eliminated** via real OS implementations |
| **(b) Legitimate fail-closed guards (retained by design)** | Waves 43–45 + Wave 46 runtime checks | **Waves 43–45 (`91798d6..d2e3d83`, `+64` net):** `harmonyos/desktop_2in1.rs` (`+17`), `harmonyos/stage.rs` (`+12`), `linux/portal.rs` (`+5`), `ios/hybrid.rs` (`+4`), `harmonyos/hybrid.rs` (`+4`), `tests/hybrid_contract_suite.rs` (`+3`), `win32/hybrid.rs` (`+3`), `linux/x11/hybrid.rs` (`+3`), `linux/wayland/hybrid.rs` (`+3`), `android/hybrid.rs` (`+3`), `tests/macos_main_thread.rs` (`+2`), `harmonyos/ffi.rs` (`+2`), `harmonyos/surface.rs` (`+1`), `linux/{x11,wayland}/tests.rs` (`+1` each). **Wave 46 runtime OS-absent/permission/detached guards (`d2e3d83..081a409`):** Task 2 added `+18` lines (`linux/tray.rs` `+6`, `macos_main_thread.rs` `+6`, `linux/portal.rs` `+4`, `linux/x11/surface.rs` `+1`, `linux/wayland/mod.rs` `+1`); Task 3 added `+53` lines (`harmonyos/pc_ffi.rs` `+13`, `ios/mod.rs` `+9`, `android/mod.rs` `+8`, `ios/surface.rs` `+6`, `android/surface.rs` `+6`, `harmonyos/mod.rs` `+5`, `android/lifecycle.rs` `+4`, `harmonyos/surface.rs` `+2`). | **Retained** — never removed or downgraded to chase a grep count |

> **Owner Ruling Note:** Raw `git grep -n 'CapabilityDenied'` rose (`336` → `400` → `436`) because every real OS bridge documents and returns honest runtime fail-closed errors when a daemon, library (`libpasteboard.so`), permission (`rc=201`/`801`), JNI bridge, or detached host is absent. All `28` targeted unconditional stubs were replaced; escalating raw grep threshold wording in `SPEC-V5-05-AC6` for owner ruling rather than suppressing genuine errors.

## Task 4 Verification Evidence (Local Run)

- **macOS (`rustc 1.99.1`, arm64):**
  - `cargo test -p forma-cli --test live_ax_attach_e2e`: `live_ax_attach_e2e: 2/2 passed`
  - `cargo test -p forma-cli --test live_ax_attach_e2e -- --nocapture`: `live_ax_attach_e2e: 2/2 passed`
  - `cargo test -p forma-platform --lib web::aria_mirror`: `3 passed; 0 failed`
  - `cargo test -p forma-platform --test macos_main_thread`: `macos_main_thread tests: 15/15 passed`
  - `cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml`: `18 passed; 0 failed` (stray `bindings/forma-ohos-napi/Cargo.lock` removed after run)
  - `cargo fmt --all --check`: exit `0`
  - `cargo run -q -p forma-cli -- arch-lint`: `arch-lint: clean (11 crates checked, 0 violations)`
  - `cargo clippy --workspace --all-targets --all-features -- -D warnings`: exit `0`
  - `actionlint .github/workflows/platform-matrix.yml`: exit `0`
  - `node --check tests/e2e/e2e.mjs`: exit `0`
  - `cargo check -p forma-platform --target aarch64-unknown-linux-ohos`: exit `0`
  - `tests/e2e/e2e.mjs` live Chrome CDP (against `release-small` `forma_shell_web_demo.wasm`):
    - Pass 1 (`webgpu @ DPR=1`): `PASS ARIA 镜像 DOM 校验 nodes=90/90 interactive_labeled=26 focused=1` / `E2E PASS`
    - Pass 2 (`canvas2d @ DPR=2`): `PASS ARIA 镜像 DOM 校验 nodes=90/90 interactive_labeled=26 focused=1` / `E2E PASS`
  - **Pre-existing Web Bundle Budget Failure (flagged, untouched by Task 4):** `bash scripts/check-web-e2e.sh` exited `1` at step 2/5: `total_gz9 (opt_wasm + js = 1268729) > 1258291 (1.2 MiB)` (`headroom=-10438 B`). Task 4 added zero `wasm32` code.
- **Podman Linux (`localhost/forma-wayland-vm:trixie`, `--offline --locked -j 1`):**
  - `cargo test -p forma-cli --test live_ax_attach_e2e --offline --locked -j 1`: exit `0`, compiled cleanly with zero warnings (`linux-atspi` path); `SKIPPED (dbus-run-session not installed; CI requires FORMA_REQUIRE_LIVE_ATSPI=1)` / `live_ax_attach_e2e: 1/1 passed`
  - `FORMA_REQUIRE_LIVE_ATSPI=1 cargo test -p forma-cli --test live_ax_attach_e2e --offline --locked -j 1`: exit `101` (fail-closed verified): `FORMA_REQUIRE_LIVE_ATSPI=1 but dbus-run-session is not installed on PATH`
  - Live `dbus-run-session` + `at-spi-bus-launcher` + `dbus-send` execution awaits `at-spi2-core`/`dbus` on GitHub Actions `ubuntu-latest` (`PENDING-CI-REMOTE`).

## Honest Caveats & Pending Remote / Hardware Gates

1. **`PENDING-CI-REMOTE`:** Remote GitHub Actions execution of `platform-matrix.yml` (`windows`, `linux-wayland` `at-spi2-core` + `dbus-run-session --` + post-exit `pgrep` orphan check, `macos` `live_ax_attach_e2e`, `web-cdp` ARIA DOM assertions, and Task 1's device/simulator jobs) plus `ci.yml:285-293` (OHOS v3 `bindings/forma-ohos-napi` test suite).
2. **`PENDING-HARDWARE-VOICEOVER-TCC`:** macOS `live_ax_attach_e2e` verifies live in-process AppKit `NSAccessibility` hierarchy, properties, `accessibilityPerformPress`, `resolve_a11y_reverse_action` in `MacSurface::take_semantic_actions()`, post-close cleanup, and weak-parent deallocation on our owned `NSWindow`/`NSView`/`FormaAxElement`. Cross-process `AXUIElementCreateApplication` / live VoiceOver speech-cursor attachment requires macOS TCC Accessibility trust unavailable on headless CI.
3. **`PENDING-HARDWARE-ORCA-EMBED`:** `atspi_dbus.rs` serves `org.a11y.atspi.{Accessible,Action,Component}` over real `dbus-run-session` + `at-spi-bus-launcher`, but does not yet register via `org.a11y.atspi.Socket.Embed` with `org.a11y.atspi.Registry` for Orca screen-reader root enumeration.
4. **`PENDING-HARDWARE-*`:** Physical HarmonyOS mobile/PC (`exit 2` unprovisioned self-hosted runners), live Android/iOS hardware features, and real desktop display/compositor/TCC/VoiceOver/Orca verification remain hardware-gated.
5. **`PENDING-NODE-PODMAN`:** `node`, `dbus-run-session`, `dbus-send`, `dbus-daemon`, and `at-spi2-core` are not installed in `localhost/forma-wayland-vm:trixie`; live AT-SPI2 bus E2E runs on GitHub Actions `ubuntu-latest` (`FORMA_REQUIRE_LIVE_ATSPI=1`) and `tests/e2e/e2e.mjs` runs on macOS + GitHub Actions Linux.
6. **`PENDING-STEP6-GATE`:** Unified Dual-OS Wave Exit Gate results to be stamped verbatim after Task 4 lands and the Web 1.2 MiB budget regression (`-10438 B`) is triaged.

## Dual-OS Wave Exit Gate (`PENDING-STEP6-GATE`)

- macOS: `PENDING-STEP6-GATE`
- Podman Linux: `PENDING-STEP6-GATE`
- Cross-targets & `no_std`: `PENDING-STEP6-GATE`
- Architecture, IR & Safety Gates: `PENDING-STEP6-GATE`
