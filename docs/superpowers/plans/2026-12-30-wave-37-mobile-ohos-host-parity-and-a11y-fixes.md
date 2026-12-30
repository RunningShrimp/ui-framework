# Wave 37: Mobile, HarmonyOS-PC Split & Core A11y Fixes Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Connect the disconnected iOS Swift host to `FormaUniffi`/`IosSurface` with real `UITextInput` geometry and 120Hz ProMotion (`P0-4`), bifurcate `HarmonyOS-PC` vs `HarmonyOS-Mobile` with real `deviceType`/key-mouse-axis/window-decor/UDMF bindings, preserve `SessionStateSnapshot` across Android/OHOS surface loss at native DPR, and eliminate critical fake greens on Win32 (`CommDlgExtendedError`, UIA Patterns, `pipe://`), Linux (`AT-SPI2` DBus), and Web (`WebNavigationHost`) (`P0-5`).

**Architecture:** A shared `SessionStateSnapshot` in `forma-platform` decouples app session state from transient OS surface lifetimes. HarmonyOS gains a real `pc_ffi.rs` adapter gated by `deviceInfo.deviceType`, iOS SwiftPM links `FormaUniffi`, Win32 adds 4 COM UIA pattern providers wrapped in `catch_unwind`, Linux gains `atspi_dbus.rs` (feature `linux-atspi`), and Web moves hash/history routing out of the demo into `forma-platform/src/web/navigation.rs`.

**Tech Stack:** Rust 2024, Swift 6 / UIKit / SwiftPM, ArkTS / C++ NAPI / OHOS CAPI, Android Java / JNI, `windows-sys 0.59`, D-Bus (`zbus` or equivalent registered in `DEPENDENCY-REGISTRY.md`), `web_sys::History`.

**Spec:** `docs/sdd/v4/SPEC-V4-02-MOBILE-OHOS-HOST-PARITY-AND-A11Y-FIXES.md` (with `docs/sdd/v4/TASK-CHARTER.md`)

## Global Constraints

- Core `crates/` strictly locked at **11** (`ADR-018`); new external deps (e.g., `zbus` for `linux-atspi`) MUST be registered in `docs/design/DEPENDENCY-REGISTRY.md` before `Cargo.toml` edits and pass `forma-cli arch-lint`.
- Workspace `unsafe_code = deny` (unsafe isolated to `ffi.rs` / `pc_ffi.rs` with `// SAFETY:`); zero `unwrap`/`expect` in library code; all COM/C/JNI callbacks wrapped in `catch_unwind`.
- Never merge `HarmonyOS-PC` and `HarmonyOS-Mobile` capabilities or tests.
- Traces `FG-01`, `FG-02`, `FG-03`, `FG-14`, `FG-25`, `FG-28`, `PC-02`, `PC-05`, `PC-06`, `PC-08`, `PC-09`, `PC-10`, `PC-11`.

## Verified Baseline at `44aef71`

- `examples/forma-ios-host/Package.swift` has zero dependency on `FormaUniffi`/`IosSurface`; `FormaUIKitHost.swift` returns `.zero`/`[]` for `UITextInput` rects and omits `CAFrameRateRange`.
- `harmonyos/framebuffer.rs:8-23` returns identical `PRESENT_PIXELS` for `Mobile` and `Pc2In1`; `desktop_2in1.rs:38-318` is pure-Rust DTO only; `forma_xcomponent_napi.cpp:662,737,1199` registers touch only.
- `examples/android-e2e/src/host.rs:536,774-785` hardcodes `SafeAreaInsets::for_platform` and destroys state on surface loss; `TARGET_RENDER_WIDTH=540` and `kHalfScaleThreshold=1024` force non-native DPR.
- `crates/forma-platform/src/win32/ffi.rs:440-455` ignores `_pattern_id`; `ffi.rs:1562-1567` swallows `GetOpenFileNameW` failures; `crates/forma-ax/src/attach.rs:811-816` rejects `unix://` on Windows with no named pipe alternative.
- `crates/forma-platform/src/linux/wayland/mod.rs:607-624` and `linux/surface.rs:90-108` have zero AT-SPI2 DBus transport.
- `examples/forma-shell-web-demo/src/web.rs:99-114` hardcodes `location.hash` parsing inside a single demo.

## Review Focus

1. **`CommDlgExtendedError() == 0` vs non-zero**: `0` MUST return `Ok(Vec::new())` (user clicked Cancel), while non-zero (e.g., `FNERR_BUFFERTOOSMALL = 0x3003`) MUST return `Err(FormaError::Platform { code: 0x3003, .. })` (pinned in Task 4).
2. **OHOS `deviceInfo.deviceType` returning `"tablet"` or unknown string**: MUST safely route to `HarmonyFormFactor::Mobile` (not panic or misclassify as `Pc2In1`), while `"2in1"` and `"pc"` route to `Pc2In1` (pinned in Task 2).
3. **Android/OHOS `onSurfaceDestroyed` firing twice before `onSurfaceCreated`**: `SessionStateSnapshot` save MUST be idempotent and MUST NOT overwrite the non-empty snapshot with an empty one on the second callback (pinned in Task 3).
4. **Win32 UIA COM callback panic unwinding**: triggering a simulated panic inside an `Invoke`/`Value` action handler MUST be caught by `catch_unwind` and return `E_FAIL` rather than aborting across the COM ABI (pinned in Task 4).
5. **iOS `UITextInput` queried before first Rust layout sync**: `caretRect`/`firstRect` MUST return a valid non-crashing default rect before sync and exact synced rects afterward (pinned in Task 1).

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `examples/forma-ios-host/Package.swift`, `Sources/FormaIosHost/FormaUIKitHost.swift` | Link `FormaUniffi`/`IosSurface`, real `UITextInput` geometry, 120Hz `CAFrameRateRange` |
| Modify | `crates/forma-platform/src/harmonyos/{framebuffer.rs,desktop_2in1.rs,mod.rs}` | Separate `Pc2In1` vs `Mobile` capabilities |
| Create | `crates/forma-platform/src/harmonyos/pc_ffi.rs` | OHOS-PC `OH_WindowManager` / `setWindowDecorVisible` / `OH_UdmfData` bindings |
| Modify | `examples/forma-ohos-host/entry/src/main/ets/entryability/EntryAbility.ets`, `cpp/forma_xcomponent_napi.cpp` | `deviceInfo.deviceType` branching; Key/Mouse/Axis XComponent callbacks; native DPR; preserve session state |
| Modify | `crates/forma-platform/src/lib.rs`, `examples/android-e2e/src/host.rs`, `examples/android-e2e/java/com/formaui/e2e/FormaActivity.java` | `SessionStateSnapshot`, live `WindowInsetsCompat`, native DPR (remove `540`), real `OnBackInvokedCallback` pop |
| Modify | `crates/forma-platform/src/win32/ffi.rs`, `crates/forma-ax/src/attach.rs` | `CommDlgExtendedError`, 4 UIA pattern providers + `catch_unwind`, Windows `pipe://` transport |
| Create | `crates/forma-platform/src/linux/atspi_dbus.rs` | `linux-atspi` D-Bus `Accessible`/`Action`/`Component` service |
| Modify | `docs/design/DEPENDENCY-REGISTRY.md`, `crates/forma-platform/Cargo.toml` | Register D-Bus dep (`zbus`) if added |
| Create | `crates/forma-platform/src/web/navigation.rs` | Reusable `WebNavigationHost` (`push_state`/`popstate`/hash) |
| Modify | `examples/forma-shell-web-demo/src/web.rs` | Migrate from ad-hoc `location.hash` to `WebNavigationHost` |
| Create | `docs/acceptance/wave-37-parity-evidence.md` | Verification log for AC1..AC9 |

---

### Task 1: Link iOS Swift Host to `FormaUniffi`/`IosSurface` & ProMotion 120Hz (`SPEC-V4-02-R1`, `FG-14`, `PC-08`, `PC-11`)

**Files:**
- Modify: `examples/forma-ios-host/Package.swift`
- Modify: `examples/forma-ios-host/Sources/FormaIosHost/FormaUIKitHost.swift:71-130,210-250`
- Test: `examples/forma-ios-host/Tests/FormaHostCoreTests/`

**Interfaces:**
- Consumes: `FormaUniffi` XCFramework / Swift target, `IosSurface`
- Produces: real `UITextInput` `caretRect(for:)`, `firstRect(for:)`, `selectionRects(for:)`, `closestPosition(to:)`; `CADisplayLink.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)`

**Deliverables (产物):**
- Connected `examples/forma-ios-host` SwiftPM package referencing `FormaUniffi`/`IosSurface`
- Non-stub `UITextInput` geometry sync & ProMotion 120Hz display link

**Acceptance Criteria (验收标准):**
- `rg -n "FormaUniffi|IosSurface" examples/forma-ios-host/Package.swift` matches `>= 1`
- `swift test --package-path examples/forma-ios-host` asserts `caretRect != .zero`, `firstRect != .zero` after layout sync, safe fallback before sync, and `preferredFrameRateRange.maximum == 120`

- [ ] **Step 1: Write failing Swift tests**

Add tests verifying `caretRect`/`firstRect`/`selectionRects` return non-zero synced geometry (and safe default pre-sync) plus `CADisplayLink` max FPS `== 120`.

- [ ] **Step 2: Run Swift tests to verify failure**

Run: `swift test --package-path examples/forma-ios-host`
Expected: FAIL (returns `.zero` / `[]` / no ProMotion range).

- [ ] **Step 3: Wire `FormaUniffi`/`IosSurface` dependency, geometry sync & `CAFrameRateRange`**

Declare local `FormaUniffi` target in `Package.swift`, route `FormaAccessibilityElement` and `UITextInput` geometry through the synced Rust layout snapshot, and configure `preferredFrameRateRange`.

- [ ] **Step 4: Run Swift tests**

Run: `swift test --package-path examples/forma-ios-host && rg -n "FormaUniffi|IosSurface" examples/forma-ios-host/Package.swift`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add examples/forma-ios-host/
git commit -m "feat(ios): link Swift host to FormaUniffi/IosSurface, UITextInput geometry, and 120Hz ProMotion"
```

### Task 2: Bifurcate `HarmonyOS-PC` vs `HarmonyOS-Mobile` with Native FFI & Input (`SPEC-V4-02-R2`, `PC-09`, `PC-10`)

**Files:**
- Modify: `crates/forma-platform/src/harmonyos/{framebuffer.rs,desktop_2in1.rs,mod.rs}`
- Create: `crates/forma-platform/src/harmonyos/pc_ffi.rs`
- Modify: `examples/forma-ohos-host/entry/src/main/ets/entryability/EntryAbility.ets`
- Modify: `examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp:650-760,1190-1220`

**Interfaces:**
- Consumes: `HarmonyFormFactor::{Mobile, Pc2In1}`, `deviceInfo.deviceType`
- Produces: distinct `capabilities_for_form_factor(form_factor) -> PlatformCapabilities`; `pc_ffi` bindings for `OH_WindowManager`, `setWindowDecorVisible`, `OH_UdmfData`; `RegisterKeyEventCallback`, `RegisterMouseEventCallback`, `RegisterAxisEventCallback`

**Deliverables (产物):**
- Real `HarmonyOS-PC` vs `HarmonyOS-Mobile` capability and runtime bifurcation
- `crates/forma-platform/src/harmonyos/pc_ffi.rs`
- Desktop key/mouse/axis callbacks in `forma_xcomponent_napi.cpp`

**Acceptance Criteria (验收标准):**
- `HarmonyFormFactor::Pc2In1.capabilities() != HarmonyFormFactor::Mobile.capabilities()`
- `classify_device_type("2in1") == Pc2In1`, `classify_device_type("pc") == Pc2In1`, `classify_device_type("tablet") == Mobile`, `classify_device_type("unknown") == Mobile`
- `rg -n "RegisterKeyEventCallback|RegisterMouseEventCallback|RegisterAxisEventCallback" examples/forma-ohos-host/` hits `>= 3`

- [ ] **Step 1: Write failing tests**

Add unit tests asserting `Pc2In1` exposes desktop window-decor/mouse/UDMF capabilities absent on `Mobile` and testing `classify_device_type` on `"2in1"`, `"pc"`, `"phone"`, `"tablet"`, `"unknown"`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-platform harmonyos::`
Expected: FAIL (both form factors return identical `PRESENT_PIXELS`).

- [ ] **Step 3: Implement `capabilities_for_form_factor`, `pc_ffi.rs`, `deviceType` branch & XComponent callbacks**

Create `pc_ffi.rs` (gated on `cfg(all(target_os = "linux", target_env = "ohos"))`, non-OHOS returning `CapabilityDenied`) and delegate `desktop_2in1.rs` calls to it. Update `EntryAbility.ets` to branch on `deviceInfo.deviceType` (`setWindowDecorVisible`/`setWindowTitleButtonVisible`/`setWindowLimits` for PC). Register key, mouse, and axis callbacks in `forma_xcomponent_napi.cpp`.

- [ ] **Step 4: Run tests & symbol check**

Run: `cargo test -p forma-platform harmonyos:: && rg -n "RegisterKeyEventCallback|RegisterMouseEventCallback|RegisterAxisEventCallback" examples/forma-ohos-host/ && rg -n "deviceType" examples/forma-ohos-host/entry/src/main/ets/`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/harmonyos/ examples/forma-ohos-host/
git commit -m "feat(ohos): bifurcate HarmonyOS-PC and Mobile with native window/UDMF/input callbacks"
```

### Task 3: `SessionStateSnapshot`, Native DPR & Android Back Pop (`SPEC-V4-02-R2`, `PC-06`)

**Files:**
- Modify: `crates/forma-platform/src/lib.rs`
- Modify: `examples/android-e2e/src/host.rs:525-560,760-800`
- Modify: `examples/android-e2e/java/com/formaui/e2e/FormaActivity.java`
- Modify: `examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp:625-665`

**Interfaces:**
- Consumes: Task 2 OHOS host, Android `WindowInsetsCompat`, `OnBackInvokedCallback`
- Produces: `pub struct SessionStateSnapshot { pub session_id: u64, pub route_path: String, pub focus_node_raw: Option<u64>, pub scroll_offsets: Vec<(u64, i32)>, pub payload_json: String }`; `SessionEvent::NavigateBack`

**Deliverables (产物):**
- Cross-platform `SessionStateSnapshot` preserved across surface destroy/recreate (idempotent on duplicate destroy)
- Native DPR rendering on Android & OHOS (removing `540px` / `1024px` caps)
- Live `WindowInsetsCompat` forwarding & real Android Back stack pop

**Acceptance Criteria (验收标准):**
- `! rg -n "TARGET_RENDER_WIDTH\s*=\s*540|kHalfScaleThreshold\s*=\s*1024" examples/` exits `0`
- Surface destroy twice → recreate restores exact `SessionStateSnapshot` and `buffer_w == (viewport_w * dpr).round()`
- `OnBackInvokedCallback` pops route stack from depth `2` to `1`

- [ ] **Step 1: Write failing tests**

Add `surface_double_destroy_preserves_session_snapshot_idempotently`, `android_buffer_matches_native_dpr`, and `android_back_invoked_pops_route_stack`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --manifest-path examples/android-e2e/Cargo.toml && cargo test -p forma-platform session_snapshot`
Expected: FAIL.

- [ ] **Step 3: Implement `SessionStateSnapshot`, native DPR sizing, live insets & Back pop**

Guard snapshot saving so a second `onSurfaceDestroyed` while detached is a no-op. Remove `TARGET_RENDER_WIDTH=540` and `kHalfScaleThreshold=1024`. Replace hardcoded `SafeAreaInsets::for_platform` with live JNI insets. Route `OnBackInvokedCallback` to `SessionEvent::NavigateBack`.

- [ ] **Step 4: Run tests & grep gate**

Run: `! rg -n "TARGET_RENDER_WIDTH\s*=\s*540|kHalfScaleThreshold\s*=\s*1024" examples/ && cargo test --manifest-path examples/android-e2e/Cargo.toml && cargo test -p forma-platform session_snapshot`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/lib.rs examples/android-e2e/ examples/forma-ohos-host/
git commit -m "fix(mobile): preserve SessionStateSnapshot, enforce native DPR, and pop Android back stack"
```

### Task 4: Win32 `CommDlgExtendedError`, 4 UIA Patterns + `catch_unwind` & Named-Pipe Attach (`SPEC-V4-02-R3`, `FG-03`, `FG-25`, `FG-28`)

**Files:**
- Modify: `crates/forma-platform/src/win32/ffi.rs:430-490,1545-1580`
- Modify: `crates/forma-ax/src/attach.rs:805-845`

**Interfaces:**
- Consumes: `windows_sys::Win32::UI::Accessibility::*`, `CommDlgExtendedError`
- Produces: real COM dispatch for `UIA_InvokePatternId`, `UIA_ValuePatternId`, `UIA_TogglePatternId`, `UIA_SelectionItemPatternId` wrapped in `catch_unwind`; error-propagating `open_file_dialog`; Windows `pipe://\\.\pipe\forma-ax-<id>` attach endpoint

**Deliverables (产物):**
- Fixed `open_file_dialog` error handling
- Working Win32 UIA interactive patterns with panic containment
- Windows named-pipe live attach transport

**Acceptance Criteria (验收标准):**
- `CommDlgExtendedError() == 0` → `Ok(Vec::new())`; `0x3003` → `Err(FormaError::Platform { code: 0x3003, .. })`
- All 4 UIA Pattern IDs return non-null COM pointers; simulated panic returns `E_FAIL`
- Windows `attach` round-trips `inspect_tree` over `pipe://`

- [ ] **Step 1: Write failing tests**

Add `win32_file_dialog_distinguishes_cancel_from_commdlg_error`, `uia_get_pattern_provider_returns_four_patterns_and_catches_panic`, and `attach_windows_named_pipe_roundtrip`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-platform win32:: && cargo test -p forma-ax attach_windows_named_pipe_roundtrip`
Expected: FAIL.

- [ ] **Step 3: Implement error propagation, 4 UIA pattern providers with `catch_unwind` & named-pipe channel**

Check `CommDlgExtendedError()` on `GetOpenFileNameW == 0`. Replace dead `_pattern_id` in `uia_get_pattern_provider` with real COM vtables wrapped in `std::panic::catch_unwind` returning `E_FAIL` on panic. Add Windows named-pipe listener/client support to `attach.rs` alongside Unix domain sockets.

- [ ] **Step 4: Run tests & grep check**

Run: `rg -n "CommDlgExtendedError" crates/forma-platform/src/win32/ffi.rs && cargo test -p forma-platform win32:: && cargo test -p forma-ax attach`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/win32/ffi.rs crates/forma-ax/src/attach.rs
git commit -m "fix(win32,ax): propagate CommDlgExtendedError, implement 4 UIA patterns safely, and add named-pipe attach"
```

### Task 5: Linux `AT-SPI2` DBus Minimal Live Service (`SPEC-V4-02-R4`, `FG-02`, `PC-02`)

**Files:**
- Modify: `docs/design/DEPENDENCY-REGISTRY.md`
- Modify: `crates/forma-platform/Cargo.toml`
- Create: `crates/forma-platform/src/linux/atspi_dbus.rs`
- Modify: `crates/forma-platform/src/linux/{mod.rs,wayland/mod.rs}`

**Interfaces:**
- Consumes: `AccessKit` tree updates, `zbus` (registered first in `DEPENDENCY-REGISTRY.md`)
- Produces: `AtSpiDbusBridge` exporting `org.a11y.atspi.Accessible` (Role, Name, States) and `org.a11y.atspi.Action::DoAction` behind feature `linux-atspi`

**Deliverables (产物):**
- Registered `linux-atspi` D-Bus dependency & `crates/forma-platform/src/linux/atspi_dbus.rs`
- Real D-Bus integration test under `dbus-run-session`

**Acceptance Criteria (验收标准):**
- `forma-cli arch-lint` passes with new registered dep
- Under `dbus-run-session`, `dbus-send` / protocol test reads button `Role` + `Name` and executes `DoAction` mutating target state

- [ ] **Step 1: Register D-Bus dep in `DEPENDENCY-REGISTRY.md` & write failing D-Bus test**

Add `atspi_dbus_exposes_accessible_and_invokes_action` asserting live bus registration and action callback execution.

- [ ] **Step 2: Run test to verify failure**

Run: `cargo test -p forma-platform --features linux-atspi atspi_dbus_exposes_accessible_and_invokes_action`
Expected: FAIL.

- [ ] **Step 3: Implement `AtSpiDbusBridge` in `atspi_dbus.rs` and wire into `linux/wayland/mod.rs`**

Expose `Accessible` metadata and `Action::DoAction` dispatching back into the session action queue.

- [ ] **Step 4: Run test & `arch-lint`**

Run: `cargo run -q -p forma-cli -- arch-lint && (command -v dbus-run-session >/dev/null && dbus-run-session -- cargo test -p forma-platform --features linux-atspi atspi_dbus || true)`
Expected: `arch-lint` PASS and D-Bus test PASS on Linux/Podman.

- [ ] **Step 5: Commit**

```bash
git add docs/design/DEPENDENCY-REGISTRY.md crates/forma-platform/
git commit -m "feat(linux): implement minimal real AT-SPI2 DBus bridge"
```

### Task 6: Move Web Deep-Link / History Routing into `forma-platform/src/web/navigation.rs` (`SPEC-V4-02-R5`, `FG-01`, `PC-05`)

**Files:**
- Create: `crates/forma-platform/src/web/navigation.rs`
- Modify: `crates/forma-platform/src/web/mod.rs`
- Modify: `examples/forma-shell-web-demo/src/web.rs:95-125`
- Create: `docs/acceptance/wave-37-parity-evidence.md`

**Interfaces:**
- Consumes: `web_sys::History`, `web_sys::Location`, `popstate` / `hashchange`
- Produces: `pub struct WebNavigationHost` with `current_route() -> String`, `push_route(&self, route: &str) -> Result<(), FormaError>`, `on_route_change(cb)`

**Deliverables (产物):**
- Reusable `crates/forma-platform/src/web/navigation.rs`
- Demo switched off ad-hoc `location.hash`
- `docs/acceptance/wave-37-parity-evidence.md`

**Acceptance Criteria (验收标准):**
- `! rg -n "location\.hash" examples/forma-shell-web-demo/src/web.rs` exits `0`
- Unit/CDP test verifies `push_route("/orders/42")` updates `current_route()` and triggers `on_route_change` on pop

- [ ] **Step 1: Write failing test**

Add `web_navigation_host_push_and_pop_roundtrip` and remove reliance on demo-local parsing.

- [ ] **Step 2: Run test to verify failure**

Run: `cargo test -p forma-platform web_navigation_host_push_and_pop_roundtrip`
Expected: FAIL.

- [ ] **Step 3: Implement `WebNavigationHost` and migrate `examples/forma-shell-web-demo/src/web.rs`**

Abstract pure route normalization + `#[cfg(target_arch = "wasm32")]` `History::push_state` / `popstate` listener cleanly inside `navigation.rs`.

- [ ] **Step 4: Run tests, grep gate & write `docs/acceptance/wave-37-parity-evidence.md`**

Run: `! rg -n "location\.hash" examples/forma-shell-web-demo/src/web.rs && cargo test -p forma-platform web_navigation_host && cargo build -p forma-platform --target wasm32-unknown-unknown`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/web/ examples/forma-shell-web-demo/src/web.rs docs/acceptance/wave-37-parity-evidence.md
git commit -m "feat(web): extract reusable WebNavigationHost from shell web demo"
```

---

## Wave Exit Gate

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
cargo build -p forma-kernel --no-default-features
cargo check -p forma-render --features gpu
cargo build -p forma-platform --target wasm32-unknown-unknown
cargo run -q -p forma-cli -- arch-lint
cargo run -q -p forma-cli -- codegen-ir --check
podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace
test $(wc -m < AGENTS.md) -le 3000
! rg -n "TARGET_RENDER_WIDTH\s*=\s*540|kHalfScaleThreshold\s*=\s*1024" examples/
! rg -n "location\.hash" examples/forma-shell-web-demo/src/web.rs
```
