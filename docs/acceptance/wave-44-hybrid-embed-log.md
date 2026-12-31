# Wave 44 Acceptance Gate Log (`SPEC-V5-03`)

- **Spec:** `docs/sdd/v5/SPEC-V5-03-HYBRID-SURFACE-HOST-8-PLATFORM.md`
- **Branch:** `feat/wave44-hybrid-surface-host-8-platform`
- **Base Commit (`git rev-parse --short HEAD` at branch start):** `a795c49` (`docs(acceptance): stamp Wave 43 dual-OS exit gate metrics`)
  - Task 1: `ec48442` (`feat(win32): implement real HybridSurfaceHost native view mounting`)
  - Task 1 fix: `24d59d5` (`fix(win32): prevent hidden-sync z-order desync and rollback failed reparent SetWindowPos`)
  - Task 2: `c2441f7` (`feat(platform): implement real macOS NSView and Wayland subsurface hybrid mounting`)
  - Task 3: `f04a2b4` (`feat(mobile,ohos): replace map-only/denied hybrid stubs with real native callbacks`)
  - Task 4: `(this commit)` (`feat(hybrid): add X11 SHAPE clipping and 9-backend contract suite`)
- **Host OS / Toolchain:** macOS (arm64), `rustc 1.99.1` (exact version stamped at Step 6 gate)
- **Linux Container:** `localhost/forma-wayland-vm:trixie` (`--offline --locked -j 1`, host registry + `forma-linux-target` volume) via Podman
- **Search Tool Note:** `rg` (ripgrep) is not installed on the local macOS host; `git grep -nE` was used as the local equivalent.

## `SPEC-V5-03` AC1–AC7 Tracking Table

| AC | Criterion | Evidence / Commit | Task 4 Local Status | Final Dual-OS / Hardware Status |
| --- | --- | --- | --- | --- |
| **AC1** | `! rg -n 'PENDING-SDK-VERIFY-WIN32\|PENDING-HARDWARE-MACOS-WEBKIT\|PENDING-HARDWARE-WAYLAND-COMPOSITOR' crates/forma-platform/src/` exits `0` | `! git grep -nE 'PENDING-SDK-VERIFY-WIN32\|PENDING-HARDWARE-MACOS-WEBKIT\|PENDING-HARDWARE-WAYLAND-COMPOSITOR' crates/forma-platform/src/` -> `ALL_MACOS_CLEAN` (exit `0`) | **PASS** (verified locally) | `PENDING-STEP6-GATE` |
| **AC2** | macOS `harness=false` main-thread test verifies child `NSView` mount, Z-order, geometry sync, and unmount (`subviews.count`) | Task 2 (`c2441f7`) implemented live `NSView` / `CALayer` / lazy `WebKit.framework` mounting in `macos/hybrid.rs` + `macos/ffi.rs` | **PASS** (landed in `c2441f7`; contract check in `hybrid_contract_suite.rs`) | `PENDING-STEP6-GATE` |
| **AC3** | Wayland `weston` test verifies `wl_subcompositor` child surface lifecycle; X11 `xvfb` test asserts non-zero `SHAPE` request packets when `shape_ext_available == true` | Task 2 (`c2441f7`) Wayland `wl_subsurface` implementation; Task 4 `x11::hybrid` (`MAX_SHAPE_RECTS_PER_PACKET = 2046`, `16 + 8 * 2046 = 16,384 B` exact X11 core minimum, `QueryExtension("SHAPE")` with 2 s `WouldBlock`/`Interrupted` deadline, `SK_BOUNDING` + `SK_INPUT` emission, `shaped_views` inserted only when `!resolved.hidden` after `SK_BOUNDING` write succeeds) verified over `UnixStream::pair()` (`6/6` macOS, Podman below); `#[ignore] x11_hybrid_shape_live_xvfb` added in `crates/forma-platform/src/linux/x11/tests.rs` | **PASS** (wire-level over `UnixStream::pair()`) | `PENDING-CI-REMOTE` (`Xvfb` absent locally & in Podman container; see caveat below) / `PENDING-STEP6-GATE` |
| **AC4** | Win32 cross-compile and Windows runner integration test verify child view mount/destroy cycle and zero handle leaks | Tasks 1 (`ec48442`, `24d59d5`) live child `HWND` + optional `dcomp.dll` + hidden-sync Z-order & failed reparent rollback | **PASS** (cross-target geometry verified locally) | `PENDING-HARDWARE-WINDOWS` / `PENDING-STEP6-GATE` |
| **AC5** | Android/iOS host bridge tests (`swift test` + Android JVM/JNI contract test) assert `mount()` invokes create callback and `unmount()` invokes destroy callback (not map-only) | Task 3 (`f04a2b4`) `AndroidHybridJniBridge` & `IosHybridHostBridge`; Task 4 `hybrid_contract_suite.rs` verifies `create`/`update`/`destroy`, duplicate-`mount`, `StaleNode`, and detached `CapabilityDenied` callbacks | **PASS** (Rust callback contract verified locally) | `PENDING-HARDWARE-ANDROID-JNI`, `PENDING-HARDWARE-IOS-SIM` / `PENDING-STEP6-GATE` |
| **AC6** | HarmonyOS PC/Mobile contract tests verify `NodeContent` mount/sync via ABI v3 dispatch while keeping Mobile `Z <= 999` and safe-inset clipping | Task 3 (`f04a2b4`) `OhosNodeContentBridge`; Task 4 `hybrid_contract_suite.rs` verifies PC (`2000`, `window_id = 7`) vs Mobile (`999`, `HarmonySafeInsets` clip, `window_id = 0`) + callback lifecycle | **PASS** (Rust callback contract verified locally) | `PENDING-HARDWARE-OHOS` / `PENDING-STEP6-GATE` |
| **AC7** | Unified `hybrid_contract_suite` verifies mount, clipping, Z-order, and hit-test passthrough across all 9 backends with zero regression | `crates/forma-platform/tests/hybrid_contract_suite.rs`: `4/4` default, `5/5` `--features linux-x11` on macOS; Podman Linux below | **PASS** (macOS + Podman Linux) | `PENDING-STEP6-GATE` |

## Honest Caveats & Pending Remote / Hardware Gates

1. **`PENDING-CI-REMOTE` (Live `Xvfb` `SHAPE` test):** `crates/forma-platform/src/linux/x11/tests.rs::x11_hybrid_shape_live_xvfb` is marked `#[ignore]` because neither the local macOS host nor `localhost/forma-wayland-vm:trixie` installs `Xvfb`. Note that `.github/workflows/ci.yml:147` and `.github/workflows/platform-matrix.yml:235` currently only run `x11_live_xvfb_smoke`, **not** `x11_hybrid_shape_live_xvfb`; wiring `--ignored x11_hybrid_shape_live_xvfb` into those workflows is tracked as a follow-up outside Task 4.
2. **`PENDING-HARDWARE-WINDOWS`:** Live Win32 child `HWND` / GDI region / `dcomp.dll` / `WebView2Loader.dll` handle-leak and visual verification requires a Windows runner.
3. **`PENDING-HARDWARE-ANDROID-JNI`:** Live `libandroid.so` `AHardwareBuffer` / API 29+ `ASurfaceTransaction` and JVM/JNI `FrameLayout` view attachment requires an Android device/emulator.
4. **`PENDING-HARDWARE-IOS-SIM`:** Live UIKit/`WKWebView`/`CVMetalTextureCache` mounting and Swift host bridge runtime execution requires an iOS Simulator/device.
5. **`PENDING-HARDWARE-OHOS`:** Live `OH_ArkUI_NodeContent` C-ABI v3 registration (`forma_ohos_node_content_register`) and ArkTS `ArkUI_NodeContentHandle*` runtime attachment requires a HarmonyOS device/emulator (also carrying forward Wave 43 `surface.rs:1424` and `hybrid.rs:16` items).
6. **Zero CPU readback honesty (`HybridSurfaceHost` API limitation):** `HybridSurfaceHost` does not expose an `ExternalTextureCounters` handle yet. Rather than asserting a tautological unwired `ExternalTextureCounters::new().snapshot()`, `hybrid_contract_suite.rs` documents honestly that the pure geometry and wire calls tested perform no GPU/CPU pixel readbacks.
7. **`web::hybrid::WebHybridSurfaceHost` duplicate `mount` behavior:** `crates/forma-platform/src/web/hybrid.rs:198-199` (gated on `wasm32`) silently replaces the existing `MountedWebOverlay` DOM entry on duplicate `mount` (dropping the previous `outer` element) instead of returning `FormaError::InvalidOperation`. Unmodified in Task 4 (only `pub mod hybrid;` visibility and `#[cfg(any(target_arch = "wasm32", test))]` gating of `NativeViewId` were changed).

## Task 4 Local Verification Evidence

```text
cargo test -p forma-platform --test hybrid_contract_suite
  -> test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out

cargo test -p forma-platform --features linux-x11 --test hybrid_contract_suite
  -> test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out

cargo test -p forma-platform --features linux-x11 --lib x11::hybrid
  -> test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 281 filtered out

cargo test -p forma-platform --lib x11::hybrid
  -> test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 264 filtered out

cargo fmt --all --check -> exit 0
cargo clippy -p forma-platform --all-targets -- -D warnings -> exit 0
cargo clippy -p forma-platform --features linux-x11 --all-targets -- -D warnings -> exit 0
! git grep -nE 'PENDING-SDK-VERIFY-WIN32|PENDING-HARDWARE-MACOS-WEBKIT|PENDING-HARDWARE-WAYLAND-COMPOSITOR' crates/forma-platform/src/ -> ALL_MACOS_CLEAN (exit 0)
```

- **Podman Linux (`localhost/forma-wayland-vm:trixie`, `--offline --locked -j 1`, host registry + `forma-linux-target` volume, exit `0`):**
  - `cargo test -p forma-platform --features linux-x11 --offline --locked -j 1 x11::hybrid` -> `test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 244 filtered out; finished in 0.02s`
  - `cargo test -p forma-platform --features linux-x11 --offline --locked -j 1 --test hybrid_contract_suite` -> `test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s`
  - `cargo test -p forma-platform --features linux-x11 --offline --locked -j 1 --lib -- --ignored --list x11_hybrid_shape_live_xvfb` -> `linux::x11::tests::x11_hybrid_shape_live_xvfb: test` (`1 test, 0 benchmarks`)

## Dual-OS Wave Exit Gate (`PENDING-STEP6-GATE`)

- **macOS (`cargo fmt`, `clippy --workspace --all-targets --all-features -- -D warnings`, `cargo test --workspace`):** `PENDING-STEP6-GATE`
- **Podman Linux (`localhost/forma-wayland-vm:trixie`, `--offline --locked -j 1`, `cargo test --workspace`, feature matrix):** `PENDING-STEP6-GATE`
- **Cross-targets (`aarch64-unknown-linux-ohos`, `x86_64-pc-windows-gnu`, `wasm32-unknown-unknown`) & `forma-kernel --no-default-features`:** `PENDING-STEP6-GATE`
- **`arch-lint` / `codegen-ir --check` / `AGENTS.md <= 3000` chars / `forma-kernel < 15000` LOC / `SAFETY_AUDIT`:** `PENDING-STEP6-GATE`
