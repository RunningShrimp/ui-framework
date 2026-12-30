# Wave 37 Parity & A11y Evidence Log (`SPEC-V4-02`)

- **Spec:** `docs/sdd/v4/SPEC-V4-02-MOBILE-OHOS-HOST-PARITY-AND-A11Y-FIXES.md`
- **Branch:** `feat/wave37-mobile-ohos-host-parity-and-a11y-fixes`
- **Baseline HEAD (Tasks 1–6 + Fix Round 1s complete):** `17208d9` (`test(ios): exercise live FUIC sync, text geometry, closestPosition bridge, and honor AX doc.focus`)
  - Note: Wave 37 Task 6 (`WebNavigationHost` + `examples/forma-shell-web-demo` migration) landed at `a9f9000`; Task 1 Fix Round 1 (`17208d9`) followed on top of it. This evidence log refresh is committed immediately on top of `17208d9`.
- **Host OS / Toolchain:** macOS `27.2.1` (`26B131`, arm64), `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `cargo 1.99.1 (5f94df478 2026-08-27)`, `Apple Swift 6.4.4`, `node v26.15.0`, `npm 11.21.3`, `/Users/rs/.cargo/bin/wasm-bindgen`, `/opt/homebrew/bin/wasm-opt`, `/opt/homebrew/bin/python3`, `/Applications/Google Chrome.app/Contents/MacOS/Google Chrome`
- **Linux Container:** `docker.io/library/rust:1.99-trixie` via `/opt/homebrew/bin/podman` (`dbus-daemon`, `dbus-run-session`, `dbus-send`, `pyatspi` NOT installed in stock image; `python3` present)
- **Search Tool Note:** `rg` (ripgrep) is not installed on the local macOS host (`rg: NOT FOUND`). `git grep -n -E` and `grep -rnE` were executed as local equivalents; run the `rg -n` variants on CI runners where ripgrep is installed.

## Task Completion Baseline (`6d1b4ff..17208d9`)

- `e0b4480` — Task 2: `feat(ohos): bifurcate HarmonyOS-PC and Mobile with native window/UDMF/input callbacks`
- `b4bef5e` — Task 5: `feat(linux): implement zero-dep AT-SPI2 DBus 1.0 wire bridge`
- `ede3e63` — Task 4: `fix(win32,ax): propagate CommDlgExtendedError, implement 4 UIA patterns safely, and add named-pipe attach`
- `5ed4959` — Task 3: `fix(mobile): preserve SessionStateSnapshot, enforce native DPR, and pop Android back stack`
- `8252f24` — Task 4 fix round 1/5: `fix(win32,ax,docs): preserve buffered pipe replies, reset aborted accepts, guard stale UIA focus, amend ADR-025`
- `5e7e268` — Task 1: `feat(ios): link Swift host to FormaUniffi/IosSurface, UITextInput geometry, and 120Hz ProMotion`
- `ef9a35f` — Task 3 fix round 1/5: `fix(mobile,ohos): preserve newest route in RouteStack::from_entries and copy FHMC outside g_mutex`
- `a9f9000` — Task 6: `feat(web): extract reusable WebNavigationHost from shell web demo` — extracts reusable `crates/forma-platform/src/web/navigation.rs` (`WebNavigationHost`, `normalize_route`), migrates all four ad-hoc hash/history sites in `examples/forma-shell-web-demo/src/web.rs`, removes unused `"History"`, `"Location"` `web-sys` features from `examples/forma-shell-web-demo/Cargo.toml`, and records the initial evidence log.
- `17208d9` — Task 1 fix round 1: `test(ios): exercise live FUIC sync, text geometry, closestPosition bridge, and honor AX doc.focus` — adds live Swift↔Rust `FUIC` v2 `TextInput` round-trip (`applyFuic` -> `tick` -> `Tab` -> `syncInto` -> `decodeAxTreeJson` + `mapTextGeometry`), fixes `doc.focus` handling in `FormaUniffiBridge.swift`, and exercises `FormaMetalView.closestPosition(to:)` with `uniffiBridge` attached.

## Approved Spec Rulings Reflected in Evidence

1. **Task 2 (OHOS Axis callback SDK correction):** DevEco API 26 SDK verified that `OH_NativeXComponent_RegisterAxisEventCallback` does not exist; the real SDK symbol is `OH_NativeXComponent_RegisterUIInputEventCallback(..., ARKUI_UIINPUTEVENT_TYPE_AXIS)`. AC2 checks `RegisterKeyEventCallback|RegisterMouseEventCallback|RegisterUIInputEventCallback`.
2. **Task 4 (`FormaError::Platform` & `ADR-025` amendment):** Added `FormaError::Platform { code: u32, message: alloc::string::String }` (`no_std + alloc`) at `crates/forma-kernel/src/error.rs:95` and recorded the additive amendment in `docs/adr/ADR-025-V1-API-STABILITY-CONTRACT.md:85`. Target-gated Windows dependency `forma-ax -> forma-platform` (`L4 -> L3`, no cycle, `#![forbid(unsafe_code)]` preserved in `forma-ax`) backs `pipe://` transport in `crates/forma-ax/src/live.rs`, `crates/forma-cli/src/attach.rs`, and `crates/forma-cli/tests/live_ax_attach_e2e.rs` (note: `crates/forma-ax/src/attach.rs` does not exist; `attach.rs` lives in `crates/forma-cli/src/attach.rs`).
3. **Task 5 (Zero-dep AT-SPI2 D-Bus 1.0 wire protocol):** Because `zbus` is absent from the offline cargo cache and stock `rust:1.99-trixie` lacks `dbus-daemon`, `crates/forma-platform/src/linux/atspi_dbus.rs` (`--features linux-atspi`) implements a pure-Rust D-Bus 1.0 binary wire protocol server/client over `UnixStream` (`SASL EXTERNAL`, little-endian framing, `org.freedesktop.DBus`, `org.a11y.atspi.{Accessible,Action,Component}`) with zero new external dependencies.

## `SPEC-V4-02` AC1–AC9 Results

| AC | Criterion | Command Executed | Key Output / Evidence | Status |
| --- | --- | --- | --- | --- |
| **AC1** | `FormaUniffi\|IosSurface` linked in `examples/forma-ios-host/Package.swift`; `swift test` verifies non-zero `caretRect`/`firstRect` and ProMotion `120 Hz` | `git grep -n -E "FormaUniffi\|IosSurface" examples/forma-ios-host/Package.swift`; `ls -la examples/forma-ios-host/.uniffi`; `swift test --package-path examples/forma-ios-host`; `bash scripts/check-ios-sim.sh --run-sim --skip-rquickjs` | grep exit `0` (`Package.swift:15,16,20`, `.uniffi/FormaUniffi.xcframework` staged locally); `17208d9` exercises live Swift↔Rust `FUIC` v2 `TextInput` round-trip (`applyFuic` -> `tick` -> `Tab` -> `syncInto` -> `decodeAxTreeJson` + `mapTextGeometry`), fixes `doc.focus` in `FormaUniffiBridge.swift` (`focused: (states?.focused ?? false) \|\| (doc.focus == node.id)` after catching `inputAx.focused == false`), and exercises `FormaMetalView.closestPosition(to:)` with `uniffiBridge` attached (`NaN` -> `nil` and finite caret hit); strict Swift 6 `swift test` `13/13` passed (`0.153s`, incl. `"UniFFI bridge syncs AX tree roles, live text geometry, and honest IosSurface capabilities"`); iPhone 18 Pro Simulator (`udid=2E61F00D-DDCA-47EF-8D9E-764046021530`) passed `swift test` `13/13` (`0.208s`), `forma-platform` `176/176` (`0 failed; 0 ignored`), and `FORMA_IOS_UIKIT_SIM_PROBE PASS checks=68` | **PASS** (local macOS host + iPhone 18 Pro Simulator); remote GitHub Actions macOS CI `PENDING-CI-IOS-SIM`; physical iOS device `PENDING-HARDWARE-IOS` |
| **AC2** | `Pc2In1.capabilities() != Mobile.capabilities()`; OHOS Key/Mouse/Axis callbacks (`>= 3`); `deviceType` check (`>= 1`) | `git grep -n -E "RegisterKeyEventCallback\|RegisterMouseEventCallback\|RegisterAxisEventCallback\|RegisterUIInputEventCallback" examples/forma-ohos-host/`; `git grep -n "deviceType" examples/forma-ohos-host/entry/src/main/ets/`; `cargo test -p forma-platform harmonyos:: -- --nocapture`; `cargo test -p forma-platform --lib -- form_factor_capabilities_report_only_supported_bits` | 3 real callback APIs at `forma_xcomponent_napi.cpp:1532,1537,1541` (`RegisterKeyEventCallback`, `RegisterMouseEventCallback`, `RegisterUIInputEventCallback(AXIS)` — see Task 2 ruling); `EntryAbility.ets:37,42,44` reads `deviceInfo.deviceType` (grep exit `0`); `harmonyos::` `20 passed; 0 failed` incl. `form_factor_capabilities_report_only_supported_bits ... ok` | **PASS** (local); real MateBook Pro / Mate 90 Pro HAP & UDMF `PENDING-HARDWARE-OHOS` |
| **AC3** | Zero `TARGET_RENDER_WIDTH = 540` or `kHalfScaleThreshold = 1024` in `examples/`; `SessionStateSnapshot` preserved across destroy/recreate; native DPR buffer | `! git grep -n -E "TARGET_RENDER_WIDTH\s*=\s*540\|kHalfScaleThreshold\s*=\s*1024" examples/`; `cargo test -p forma-platform --lib -- surface_double_destroy_preserves_session_snapshot_idempotently`; `cargo test --manifest-path examples/android-e2e/Cargo.toml android_buffer_matches_native_dpr` | grep exit `1` (negated gate `0`, 0 matches); `surface_double_destroy_preserves_session_snapshot_idempotently ... ok`; `android_buffer_matches_native_dpr ... ok` | **PASS** (local); Android/OHOS device/emulator `PENDING-HARDWARE-ANDROID`, `PENDING-HARDWARE-OHOS` |
| **AC4** | Android `OnBackInvokedCallback` pops route stack (`2 -> 1`) | `cargo test --manifest-path examples/android-e2e/Cargo.toml android_back_invoked_pops_route_stack` | `tests::android_back_invoked_pops_route_stack ... ok` (`1 passed; 0 failed`) | **PASS** (local); live Android gesture `PENDING-HARDWARE-ANDROID` |
| **AC5** | `CommDlgExtendedError` checked in `win32/ffi.rs`; non-zero error maps to `Err(FormaError::Platform { .. })`; 4 UIA patterns + `catch_unwind` | `git grep -n "CommDlgExtendedError" crates/forma-platform/src/win32/ffi.rs`; `git grep -n "Platform {" crates/forma-kernel/src/error.rs`; `cargo test -p forma-platform --lib -- win32_file_dialog_distinguishes_cancel_from_commdlg_error uia_pattern_classification_and_state_mapping`; `cargo test -p forma-platform uia_get_pattern_provider_returns_four_patterns_and_catches_panic` | grep exit `0` (`win32/ffi.rs:80,2320-2321`, `error.rs:95`); `ADR-025:85` amended; both `win32::decode` tests `ok` on macOS; `#[cfg(windows)]` `uia_get_pattern_provider_returns_four_patterns_and_catches_panic` compiles 0 tests on macOS host | **PASS** (local pure-decode/guards); live Windows COM/dialog execution `PENDING-CI-WINDOWS` |
| **AC6** | Windows named-pipe `pipe://` `attach` + `inspect_tree` roundtrip | `cargo test -p forma-cli --lib -- pipe` | `attach::tests::attach_windows_named_pipe_roundtrip ... ok` (`1 passed; 0 failed`); live Windows `live_ax_attach_e2e` pipe test gated on Windows (`crates/forma-cli/tests/live_ax_attach_e2e.rs:399`) | **PASS** (local unit test); live `windows-latest` named-pipe E2E `PENDING-CI-WINDOWS` |
| **AC7** | Linux AT-SPI2 D-Bus exposes `Accessible` + `Action::DoAction` | `podman run ... docker.io/library/rust:1.99-trixie bash -c 'cargo test -p forma-platform --features linux-atspi --lib atspi_dbus --offline -j 1'`; also macOS `cargo test -p forma-platform --features linux-atspi atspi_dbus` | Podman Linux exit `0`: `9 passed; 0 failed; 0 ignored` (incl. `atspi_dbus_exposes_accessible_and_invokes_action ... ok`, `wayland_surface_atspi_wiring_applies_tree_and_drains_actions ... ok`, `atspi_bridge_drop_unblocks_blocked_reader_promptly ... ok`); macOS host also `9 passed; 0 failed` | **PASS** (pure-Rust wire protocol in Podman Linux); external `dbus-daemon` / `dbus-send` / `pyatspi` interop `PENDING-CI-LINUX-DBUS` |
| **AC8** | Zero `location.hash` in `examples/forma-shell-web-demo/src/web.rs`; reusable `WebNavigationHost` push/pop/normalize/reentrancy tests; `web-slim` & `wasm32` builds; Chrome Web E2E | `! grep -rnE "location\.hash" examples/forma-shell-web-demo/src/web.rs`; `cargo test -p forma-platform --lib -- web_navigation_host normalize_route`; `cargo build -p forma-platform --no-default-features --features web-slim`; `cargo build -p forma-platform --target wasm32-unknown-unknown`; `cargo build -p forma-shell-web-demo --lib --target wasm32-unknown-unknown`; `cargo clippy -p forma-platform --target wasm32-unknown-unknown -- -D warnings`; `cargo clippy -p forma-shell-web-demo --lib --target wasm32-unknown-unknown -- -D warnings`; `bash scripts/check-web-e2e.sh` | grep exit `1` (negated gate `0`, 0 matches); all 5 `web::navigation` tests `ok`; `web-slim`, `wasm32`, demo `wasm32`, and both `wasm32` clippy runs exit `0`; `scripts/check-web-e2e.sh` (requires Chrome/Chromium, `wasm-bindgen`, `wasm-opt`, `python3`, `node >= 22`, `npm`, and bundled font asset `crates/forma-text/assets/NotoSans-Regular.ttf`) exited `0` (`[web-e2e] PASS`: `raw_gz9=1319598 B`, `opt_gz9=1370632 B`, `E2E PASS`, `#case=selection-controls canonical=... rebuilds_700ms=0 console_errors=0 pageerrors=0`, `forma-ts` `7 pass, 0 fail`) | **PASS** (local unit + headless Chrome hash canonicalization); live browser `push_route("/orders/42")` + `history.back()` CDP roundtrip `PENDING-CI-WEB-CDP` |
| **AC9** | Full dual-OS Wave Exit Gate (`fmt`, `clippy`, workspace tests, `no_std`, `gpu`, `wasm32`, `arch-lint`, `codegen-ir`, Podman Linux, `AGENTS.md <= 3000`, negated greps) | See appendix below | Recorded verbatim below at `a9f9000` (prior to `17208d9` and this doc/header fix commit); Wave 37 full Dual-OS Exit Gate re-runs immediately on the final wave commit (do not reuse `a9f9000` counts as final-commit results) | **PENDING FINAL RE-RUN** (prior run captured at `a9f9000`) |

## Wave Exit Gate Verbatim Evidence

> **Snapshot note:** Verbatim exit-gate outputs in Sections 1–5 below were captured at `a9f9000` (prior to Task 1 Fix Round 1 `17208d9` and this final-review fix commit). Re-run the full Dual-OS Exit Gate on the final wave commit to record fresh final numbers.

### 1. macOS Format, Clippy, `no_std`, GPU, `wasm32`, `arch-lint`, `codegen-ir`, `AGENTS.md`

```text
cargo fmt --all --check -> exit 0 (FMT OK)
cargo clippy --workspace --all-targets --all-features -- -D warnings
  Finished `dev` profile [unoptimized + debuginfo] target(s) in 9.42s -> exit 0 (CLIPPY OK)
cargo build -p forma-kernel --no-default-features
  Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.09s -> exit 0
cargo check -p forma-render --features gpu
  Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.95s -> exit 0
cargo build -p forma-platform --no-default-features --features web-slim
  Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.70s -> exit 0
cargo build -p forma-platform --target wasm32-unknown-unknown
  Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.70s -> exit 0
cargo build -p forma-shell-web-demo --lib --target wasm32-unknown-unknown
  Finished `dev` profile [unoptimized + debuginfo] target(s) in 8.03s -> exit 0
cargo clippy -p forma-platform --target wasm32-unknown-unknown -- -D warnings
  Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.79s -> exit 0
cargo clippy -p forma-shell-web-demo --lib --target wasm32-unknown-unknown -- -D warnings
  Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.20s -> exit 0
cargo run -q -p forma-cli -- arch-lint
  arch-lint: clean (11 crates checked, 0 violations) -> exit 0
cargo run -q -p forma-cli -- codegen-ir --check
  codegen-ir --check OK: forma-design parity and Forma-TS IR v2 artifacts match. -> exit 0
wc -m < AGENTS.md
  2841 -> AGENTS OK (<= 3000)
cargo test --workspace -- --quiet
  macos summary entries=58 passed=1512 failed=0 ignored=0
  (plus harness=false integration tests: backdrop 2/2, macos_ime 3/3, macos_main_thread 7/7) -> exit 0
```

### 2. Targeted Task 6 & Wave 37 Unit Test Output (macOS)

```text
running 9 tests
test harmonyos::framebuffer::tests::form_factor_capabilities_report_only_supported_bits ... ok
test win32::decode::tests::uia_pattern_classification_and_state_mapping ... ok
test win32::decode::tests::win32_file_dialog_distinguishes_cancel_from_commdlg_error ... ok
test web::navigation::tests::web_navigation_host_replace_and_hash_routes_preserve_fragment ... ok
test web::navigation::tests::normalize_route_rejects_unsafe_and_control_inputs ... ok
test tests::surface_double_destroy_preserves_session_snapshot_idempotently ... ok
test web::navigation::tests::web_navigation_host_caps_history_at_limit ... ok
test web::navigation::tests::web_navigation_host_callback_reentrancy_and_external_dedup ... ok
test web::navigation::tests::web_navigation_host_push_and_pop_roundtrip ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 189 filtered out; finished in 0.01s

running 1 test
test attach::tests::attach_windows_named_pipe_roundtrip ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 89 filtered out; finished in 0.00s
```

### 3. Podman Linux Verification (`docker.io/library/rust:1.99-trixie`)

Command executed:

```bash
podman run --rm \
  -v "$PWD:/work" \
  -v "$HOME/.cargo/registry:/usr/local/cargo/registry:ro" \
  -v "$HOME/.cargo/config.toml:/usr/local/cargo/config.toml:ro" \
  -v forma-linux-target:/cargo-target \
  -e CARGO_TARGET_DIR=/cargo-target \
  -w /work \
  docker.io/library/rust:1.99-trixie \
  bash -c 'cargo test -p forma-platform --features linux-atspi --lib atspi_dbus --offline -j 1 && cargo test --workspace --offline -j 1 -- --quiet'
```

```text
Duration: 3m53s -> exit 0
running 9 tests (forma-platform --features linux-atspi --lib atspi_dbus)
test linux::atspi_dbus::tests::dbus_address_parser_accepts_unix_path_and_rejects_unsupported_transports ... ok
test linux::atspi_dbus::tests::atspi_sasl_parser_handles_ok_data_rejected_and_uid_hex ... ok
test linux::atspi_dbus::tests::atspi_role_interactivity_helper_matches_kernel_role ... ok
test linux::atspi_dbus::tests::dbus_wire_rejects_malformed_headers_paths_bools_and_oversized_frames ... ok
test linux::atspi_dbus::tests::dbus_wire_roundtrips_endian_alignment_and_empty_arrays ... ok
test linux::atspi_dbus::tests::atspi_dispatch_maps_roles_states_actions_and_stale_nodes ... ok
test linux::atspi_dbus::tests::live_tests::atspi_bridge_drop_unblocks_blocked_reader_promptly ... ok
test linux::atspi_dbus::tests::live_tests::wayland_surface_atspi_wiring_applies_tree_and_drains_actions ... ok
test linux::atspi_dbus::tests::live_tests::atspi_dbus_exposes_accessible_and_invokes_action ... ok
test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 156 filtered out; finished in 0.06s

linux summary entries=58 passed=1472 failed=0 ignored=0
```

*(Container probe confirmed `dbus-daemon: NOT FOUND`, `dbus-run-session: NOT FOUND`, `dbus-send: NOT FOUND`, `pyatspi: NOT FOUND`, `python3: FOUND`.)*

### 4. Headless Chrome Web E2E (`bash scripts/check-web-e2e.sh`)

Prerequisites checked on host: `wasm-bindgen`, `wasm-opt`, `python3`, `node v26.15.0` (`>= 22`), `npm 11.21.3`, `/Applications/Google Chrome.app/Contents/MacOS/Google Chrome`, and bundled font `crates/forma-text/assets/NotoSans-Regular.ttf`.

```text
Duration: 35s -> exit 0
[web-e2e] wasm sizes: raw=3713994 B (gz9=1319598 B, headroom=253266 B); opt=3294566 B (gz9=1370632 B, headroom=202232 B)
PASS 初始状态 case=buttons-variants ax=130 hash=#case=buttons-variants&platform=web&theme=dark&brand=native&device=medium&scale=1.00&locale=en-US&overlay=000000000&align=center&zoom=1.00&pan=0.0,0.0&k.accent=c%3A3b82f6ff&k.disabled=b%3Afalse&k.label=s%3ASave&k.variant=e%3A0
PASS 搜索查询读写与复位
PASS 指针点击 wb:theme → dark -> high-contrast
PASS 壳事件队列排空
PASS 上屏规划器 full=5 partial=0 skipped=9
PASS Tab 键盘事件派发与排空
E2E PASS
PASS bare / (0 console errors, 0 pageerrors, 0 HTTP>=400)
PASS formaLoadFont hardening (same-origin=true, https-cross-origin=false, data=false)
PASS #case=selection-controls canonical=#case=selection-controls&platform=web&theme=light&brand=native&device=medium&scale=1.00&locale=en-US&overlay=000000000&align=center&zoom=1.00&pan=0.0,0.0&k.checked=b%3Atrue&k.disabled=b%3Afalse&k.radio_option=e%3A0&k.switch_on=b%3Atrue rebuilds_700ms=0 console_errors=0 pageerrors=0
packages/forma-ts: tests 7, pass 7, fail 0 (duration_ms 80.187708)
[web-e2e] PASS
```

### 5. Forbidden-Pattern Negated Grep Checks (`git grep` / `grep` local substitutes for `rg`)

```text
! git grep -n -E "TARGET_RENDER_WIDTH\s*=\s*540|kHalfScaleThreshold\s*=\s*1024" examples/ -> exit 0 (git grep exit 1, 0 matches)
! grep -rnE "location\.hash" examples/forma-shell-web-demo/src/web.rs                      -> exit 0 (0 matches)
! git grep -n 'location\.hash' examples/forma-shell-web-demo/src/web.rs                    -> exit 0 (git grep exit 1, 0 matches)
```

### 6. Remaining Hardware / Remote CI Items (Genuinely Unreachable Locally)

- `PENDING-CI-IOS-SIM`: Remote GitHub Actions macOS CI execution of iOS Simulator `scripts/check-ios-sim.sh` (`AC1`; local `swift test` 13/13 strict Swift 6 and local iPhone 18 Pro Simulator `FORMA_IOS_UIKIT_SIM_PROBE PASS checks=68` / `forma-platform` 176/176 already passed at `17208d9`).
- `PENDING-HARDWARE-IOS`: Physical iOS device `UITextInput` / ProMotion 120 Hz hardware run (`AC1`).
- `PENDING-HARDWARE-OHOS`: Real HarmonyOS MateBook Pro (`2in1`) / Mate 90 Pro (`phone`) HAP launch, `deviceType` bifurcation, UDMF `Add*` ownership/drop order, and native DPR surface destroy/recreate (`AC2`, `AC3`).
- `PENDING-HARDWARE-ANDROID`: Real Android device/emulator native DPR buffer and system `OnBackInvokedCallback` gesture (`AC3`, `AC4`).
- `PENDING-CI-WINDOWS`: Native `windows-latest` execution of `CommDlgExtendedError`, `uia_get_pattern_provider_returns_four_patterns_and_catches_panic`, and `live_ax_attach_e2e` `pipe://` roundtrip (`AC5`, `AC6`).
- `PENDING-CI-LINUX-DBUS`: Linux CI session with `dbus-run-session`, `dbus-daemon`, `dbus-send` / `pyatspi` (and Orca) verifying external client `Accessible` read and `Action::DoAction` against `AtSpiDbusBridge` (`AC7`).
- `PENDING-CI-WEB-CDP`: Live browser CDP test explicitly calling `WebNavigationHost::push_route("/orders/42")` followed by `history.back()` and verifying `popstate` `on_route_change` delivery (`AC8`; `scripts/check-web-e2e.sh` verified hash canonicalization `#case=selection-controls`, not `push_route` + `history.back()`).
