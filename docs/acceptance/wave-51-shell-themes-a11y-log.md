# Wave 51 Acceptance Gate Log (`SPEC-V6-04`)

- **Spec:** `docs/sdd/v6/SPEC-V6-04-DESKTOP-MOBILE-SHELL-THEMES-AND-LIVE-A11Y.md`
- **Plan:** `docs/superpowers/plans/2026-12-31-wave-51-desktop-mobile-shell-themes-and-live-a11y.md`
- **Branch:** `feat/wave51-desktop-mobile-shell-themes-and-live-a11y`
- **Base Commit:** `e23a627` (fast-forwarded from Wave 50 `feat/wave50-harmonyos-parity-scenedirect-and-multiwindow`)
- **Pre-Task-6 HEAD:** `9a7a30f` (Tasks 1–5 + review fix waves)
  - Task 1 (`R1`, `AC1`, `FG-03`, `FG-07`, `T3-10`): `ae95f5a`, `cd70d39`, `fba4124` (macOS `NSStatusItem` icon/menu/click -> `ShellEvent`, `NSVisualEffectView` resize sync, frameless traffic-light hiding, `NSTextInputClient` substring/attributes/replacement, `NSAccessibility` relations & custom actions)
  - Task 2 (`R2`, `AC2`, `FG-09`, `IC-05`, `T4-06`): `65c0cb8`, `1e49e2e` (UniFFI `FfiColorScheme`/`FfiContrastMode`/`DarkHighContrast`/`set_appearance`, UIKit `syncEnvironment()` wiring, live Rust `UIAccessibilityCustomAction` dispatch, per-node `baseWritingDirection` & live `characterRange(at:)`, `scripts/build-ios-xcframework.sh` `--size-json`/`--budget-bytes` gate)
  - Task 3 (`R3`, `AC3`, `FG-15`, `IC-06`): `97ed47c`, `52cdf01` (Android `DynamicAccentChanged` recoloring + `reduced_motion`, `AndroidSurface::capabilities()` adding `SAFE_AREA`/`IME`/`CLIPBOARD`, Java multi-touch/pressure/tilt/scroll/hover JNI, `FormaInputConnection` `CursorAnchorInfo`/`showSoftInput`, `FormaFoldTracker` dynamic density; fix round guarded primary taps, bounded `pending_events`, anchored IME caret)
  - Task 4 (`R4`, `AC4`, `FG-13`, `IC-08`): `800ce32`, `a2fbd75` (portal `reduced-motion` decoding, Linux `Workbench` `explicit_theme` arbitration, Wayland `SceneDirect` default with `CpuPixels` fallback, desktop `OsShell` RAII tray/hotkey/deep-link session; fix round deduplicated `GlassOpacityChanged` & tolerated invalid OS values)
  - Task 5 (`R5`, `AC5`, `FG-04`, `PG-09`, `ADR-030`): `c8b8eb5`, `9a7a30f` (`ADR-030` Branch B removing bare `WebView2Loader.dll` probe, COM `IFileOpenDialog` replacing `GetOpenFileNameW`, `DwmExtendFrameIntoClientArea` error propagation, Win32 tray `HICON`/`HMENU`/`ACCEL`/`hwnd == 0` guard/`drain_shell_events()`, TSF real geometry, `forma-cli` live UIA `IRawElementProviderSimple` + `IInvokeProvider` probe; fix round routed `WM_COMMAND` accels, disjoint tray IDs, `HACCEL` gen guard, COM `lp_vtbl` UIA dispatch)
  - Task 6 (`R6`, `AC6`, `IC-10`, `PG-11`): Task 6 commit (this file) — `parse_deep_link_uri` + `OsPermissionBridge` + `OsShell::{query_permission, request_permission, dispatch_deep_link}` across all 7 non-Web platforms (`macos`, `win32`, `linux` GTK/Wayland/X11, `android`, `ios`, `harmonyos-pc`, `harmonyos-mobile`) + Wave 51 acceptance log
- **Host OS / Toolchain:** macOS arm64 + Podman Linux (`localhost/forma-wayland-vm:trixie`)
- **Scope Guardrails:** `crates/forma-kernel` untouched (`11,693 < 15,000` LOC, zero external deps, `no_std + alloc`); `crates/forma-runtime` untouched in Task 6; `AGENTS.md = 2,841 <= 3,000` chars; `11` core crates (`arch-lint`: 0 violations); zero new external Cargo dependencies; `bindings/forma-ohos-napi/Cargo.lock` absent.

## `SPEC-V6-04` AC1–AC7 Tracking Table

| AC | Audit IDs | Criterion | Exact Command | Task / Verified Evidence | Closure Status |
| --- | --- | --- | --- | --- | --- |
| **AC1** | `P1-3`, `FG-03`, `FG-07`, `T3-10` | macOS `NSStatusItem` icon/menu/click, backdrop resize, frameless traffic lights, IME substring/replacement, AX relations | `cargo test -p forma-platform -- macos_status_item_icon_menu_click macos_backdrop_resize macos_frameless_hides_traffic_lights macos_ime_substring_and_replacement macos_ax_relations` + `macos_main_thread`, `backdrop`, `macos_ime` | Task 1 (`ae95f5a..fba4124`) passed; Task 6 re-verified `macos_main_thread` `19/19`, `backdrop` `3/3`, `macos_ime` `5/5` | `PASS_LOCAL` |
| **AC2** | `P1-3`, `P1-6`, `FG-09`, `IC-05`, `T4-06` | iOS `setAppearance` forwarding, live `UIAccessibilityCustomAction`, `UITextInput` bidi/range, XCFramework size budget gate | `cargo test --manifest-path bindings/forma-uniffi/Cargo.toml`, `swift test --package-path examples/forma-ios-host`, `scripts/build-ios-xcframework.sh --macos-only --debug --size-json ... --budget-bytes {1,500000000}` | Task 2 (`65c0cb8..1e49e2e`): UniFFI `34/34`, Swift `25/25`, iOS Simulator `swiftc -typecheck` exit `0`, `--budget-bytes 1` exited `1`, `--debug` slice measured `403,710,044 B` (`--budget-bytes 500000000` exited `0`) | `PASS_LOCAL` (`PENDING-HARDWARE-IOS` for device UIKit/release archive) |
| **AC3** | `P1-3`, `P1-6`, `FG-15`, `IC-06` | Android dynamic accent + `reduced_motion`, `SAFE_AREA`/`IME`/`CLIPBOARD` caps, Java multi-touch/IME/dynamic density | `cargo test -p forma-android-e2e -- dynamic_accent reduced_motion`, `cargo check -p forma-platform --target aarch64-linux-android --tests` | Task 3 (`97ed47c..52cdf01`): `forma-android-e2e` `11/11`, `android::` `29/29`, `aarch64-linux-android --tests` check exit `0`; `examples/android-e2e` NDK compile blocked locally (`ANDROID_NDK_HOME` unset) | `PASS_LOCAL` (`PENDING-HARDWARE-ANDROID` for NDK/Gradle/device) |
| **AC4** | `P1-3`, `FG-13`, `IC-08` | Linux portal `reduced-motion`, Workbench `explicit_theme`, Wayland `SceneDirect` fallback, desktop `OsShell` lifecycle | Podman `cargo test -p forma-platform --features linux-portal -- portal_reduced_motion`; `cargo test -p forma-workbench -- explicit_theme os_shell_lifecycle` | Task 4 (`800ce32..a2fbd75`): `portal_reduced_motion` + `linux_appearance_state` `2/2`, `forma-workbench` `explicit_theme` + `os_shell_lifecycle` `2/2` (`bin` `7/7`), `wasm32` `cpu` + `web-slim` checks exit `0` | `PASS_LOCAL` |
| **AC5** | `P1-3`, `FG-04`, `PG-09` | Win32 `ADR-030` (Branch B), `IFileOpenDialog`, DWM error propagation, tray/hotkey/`hwnd == 0` guard, TSF geometry, live UIA probe | `cargo test -p forma-platform -- win32_`, `cargo check -p forma-platform --target x86_64-pc-windows-gnu --tests`, `windows-latest` `live_ax_attach_e2e` | Task 5 (`c8b8eb5..9a7a30f`): `ADR-030` Branch B locked, `0` `WebView2Loader` & `GetOpenFileNameW` hits, cross-target `x86_64-pc-windows-gnu --tests` PASS; Windows runtime UIA/COM execution deferred to runner | `PASS_LOCAL` / `PENDING-CI-WINDOWS` |
| **AC6** | `P1-6`, `IC-10`, `PG-11` | Cross-7-platform `OsShell` honest `query_permission`/`request_permission` (zero fake `Granted`) + `parse_deep_link_uri`/`dispatch_deep_link` | `cargo test -p forma-platform -- os_shell_permission_query os_shell_deeplink_dispatch` | Task 6 verified on macOS (`2/2`, plus `forma-platform --lib` `330/330`, `macos_main_thread` `19/19`) and Podman Linux `--features linux-portal,linux-wayland,linux-x11` (`2/2`, `--all-targets` check exit `0`; `X11Surface` compile-checked only — needs live X11 socket) | `PASS_LOCAL` (hardware/OS prompt gates below) |
| **AC7** | Exit Gate | Full Dual-OS workspace gate (`fmt`, `clippy --workspace --all-targets --all-features -- -D warnings`, `test --workspace`, `arch-lint`, `AGENTS.md <= 3,000`, Web E2E) | Dual-OS (`macOS` + `Podman Linux`) + Cross-Target + `scripts/check-web-e2e.sh` | Verified at `075263a` (see stamped summary below); covering checks re-ran after final review fix wave | `PASS_AT_075263A` (fix-wave checks re-run) |

## Cross-7-Platform `OsShell` Permission & Deep-Link Matrix (Task 6)

| # | Platform | Surface Type(s) | `query_permission` / `request_permission` Behavior | Intended OS Host Deep-Link Caller Contract → `ShellEvent::DeepLinkOpened` | Honesty Guarantee |
| --- | --- | --- | --- | --- | --- |
| 1 | `macos` | `MacSurface` | `Notifications` queries/requests `UNUserNotificationCenter` asynchronously (`getNotificationSettingsWithCompletionHandler:` / `requestAuthorizationWithOptions:completionHandler:` into `NOTIF_AUTH_STATUS` `AtomicI8`, default `PromptRequired`) without blocking the main thread — **eventually consistent (one-call lag)**: first `query_permission` returns `PromptRequired`, and subsequent calls return the latest completed OS callback; unbundled `.app` and other kinds return `CapabilityDenied` | `NSApplicationDelegate::application:openURLs:` → `OsShell::dispatch_deep_link` → `drain_shell_events()` (live delegate hook remains hardware/signing item) | Zero fake `Granted`; unknown/unfired async callback stays `PromptRequired` |
| 2 | `win32` | `Win32Surface` | Honest `CapabilityDenied` (`Notifications` requires packaged AUMID + `Windows.UI.Notifications`; other kinds require WinRT `DeviceAccessInformation` broker) | Custom protocol activation / `WM_COPYDATA` → `OsShell::dispatch_deep_link` → `drain_shell_events()` (live OS hook remains runner item) | Zero fake `Granted` |
| 3 | `linux` | `LinuxSurface` (GTK4), `WaylandWindowSurface`, `X11Surface` (`X11Surface` compile-checked on Linux only; live X11 socket required to instantiate) | Routes to `linux::portal::{query,request}_permission_status`: returns honest `CapabilityDenied` when `linux-portal` disabled, session bus unreachable, or `PermissionStore` broker unconfigured | Desktop URI handler / `GApplication::open` / argv → `OsShell::dispatch_deep_link` → `drain_shell_events()` (live OS hook remains runner item) | Zero fake `Granted` |
| 4 | `android` | `AndroidSurface` | Delegates to optional `OsPermissionBridge` (`set_permission_bridge`); detached returns `CapabilityDenied` | `Activity.onNewIntent` / `getIntent().getDataString()` → `OsShell::dispatch_deep_link` → `drain_shell_events()` (live OS hook remains hardware item) | Zero fake `Granted`; bridge required |
| 5 | `ios` | `IosSurface` | Delegates to optional `OsPermissionBridge` (`set_permission_bridge`); detached returns `CapabilityDenied` | `UISceneDelegate::scene(_:openURLContexts:)` → `OsShell::dispatch_deep_link` → `drain_shell_events()` (live OS hook remains hardware item) | Zero fake `Granted`; bridge required |
| 6 | `harmonyos-pc` | `HarmonyosSurface` (`HarmonyFormFactor::Pc2In1`) | Delegates to optional `OsPermissionBridge` (`set_permission_bridge`, tagged `"HarmonyOS PC"`); detached returns `CapabilityDenied` | `UIAbility.onNewWant` / `want.uri` → `OsShell::dispatch_deep_link` → `drain_shell_events()` (live OS hook remains hardware item) | Zero fake `Granted`; bridge required |
| 7 | `harmonyos-mobile` | `HarmonyosSurface` (`HarmonyFormFactor::Mobile`) | Delegates to optional `OsPermissionBridge` (`set_permission_bridge`, tagged `"HarmonyOS Mobile"`); detached returns `CapabilityDenied` | `UIAbility.onNewWant` / `want.uri` → `OsShell::dispatch_deep_link` → `drain_shell_events()` (live OS hook remains hardware item) | Zero fake `Granted`; bridge required |

Shared URI parser (`forma_platform::shell::parse_deep_link_uri`):
- Caps length at `MAX_DEEP_LINK_URI_BYTES = 2048`.
- Rejects empty/whitespace-only strings, ASCII whitespace, control characters, NUL bytes, missing `:`, invalid RFC 3986 scheme grammar, bare `scheme://` / `scheme:`, and `javascript:` / `vbscript:` / `data:`.
- Normalizes scheme prefix to lowercase (RFC 3986 §3.1) while preserving path/query/fragment case.
- Enqueues `ShellEvent::DeepLinkOpened { uri }` into a bounded drop-oldest FIFO capped at `MAX_SHELL_EVENT_QUEUE = 256`.

Note: Web is explicitly excluded from Wave 51 `PG-11` scope (`SPEC-V6-04 §5`).

## Task 6 Scoped Verification Output

- `cargo test -p forma-platform -- os_shell_permission_query os_shell_deeplink_dispatch` (macOS): `2 passed; 0 failed; 328 filtered out`
- `cargo test -p forma-platform --lib -- --quiet` (macOS): `330 passed; 0 failed; 0 ignored`
- `cargo test -p forma-platform --test macos_main_thread` (macOS): `19/19 passed` (`backdrop`: `3/3`, `macos_ime`: `5/5`)
- `cargo fmt --all --check`: exit `0`
- `cargo clippy -p forma-platform --all-targets -- -D warnings`: exit `0`
- `cargo check -p forma-platform --target aarch64-unknown-linux-ohos --tests`: exit `0`
- `cargo check -p forma-platform --target aarch64-linux-android --tests`: exit `0`
- `cargo check -p forma-platform --target x86_64-pc-windows-gnu --tests`: exit `0`
- `cargo check -p forma-platform --target aarch64-apple-ios`: exit `0`
- `cargo check -p forma-platform --no-default-features --features web-slim --target wasm32-unknown-unknown`: exit `0` (8 pre-existing warnings in `web/canvas.rs` untouched)
- `cargo check -p forma-platform --target x86_64-unknown-linux-gnu --features linux-portal,linux-wayland,linux-x11` (from macOS): blocked by `yeslogic-fontconfig-sys` missing cross `pkg-config`; verified natively inside Podman Linux below instead
- Podman Linux (`localhost/forma-wayland-vm:trixie`):
  - `cargo test --offline --locked -j 1 -p forma-platform --features linux-portal,linux-wayland,linux-x11 -- os_shell_permission_query os_shell_deeplink_dispatch`: `2 passed; 0 failed; 325 filtered out`
  - `cargo check --offline --locked -j 1 -p forma-platform --features linux-portal,linux-wayland,linux-x11 --all-targets`: exit `0`
  - `cargo check --offline --locked -j 1 -p forma-platform --features gtk`: pre-existing `E0277: gtk_ffi::GtkWindowHandles: Copy is not satisfied` at `crates/forma-platform/src/linux/surface.rs:354` (shifted from `:309` prior to Task 6's `OsShell` impl; no errors in Task 6 code)
- `cargo run -q -p forma-cli -- arch-lint`: `arch-lint: clean (11 crates checked, 0 violations)`
- `wc -m AGENTS.md`: `2841` (`<= 3000`); `forma-kernel` LOC: `11693` (`< 15000`); `! test -e bindings/forma-ohos-napi/Cargo.lock`: clean

## Hosted-CI vs Hardware / Runner Gate Matrix

| Gate / Platform | Hosted CI (`macos-latest` / `ubuntu-latest`) | Dedicated Runner / Physical Hardware Required | Honest Status |
| --- | --- | --- | --- |
| macOS (`MacSurface`) | Unit + live AppKit `macos_main_thread` / `backdrop` / `macos_ime` + unbundled `CapabilityDenied` guard | Bundled `.app` with `CFBundleIdentifier` for live `UNUserNotificationCenter` permission dialog & `application:openURLs:` LaunchServices delivery | `PASS_LOCAL` (unbundled); bundled `.app` prompt is hardware/signing gate |
| Windows (`Win32Surface`) | Cross-compile `x86_64-pc-windows-gnu --tests` + pure `decode.rs` tests | `windows-latest`: `IFileOpenDialog`, DWM Acrylic/Mica, custom `HICON`/`HACCEL`, TSF geometry, live UIA `IRawElementProviderSimple` + `Invoke` (`live_ax_attach_e2e`), packaged AUMID Toast/WinRT permissions & protocol activation | `PENDING-CI-WINDOWS` |
| Linux (`Wayland` / `X11` / `GTK4`) | Podman `linux-portal,linux-wayland,linux-x11` compile + unit tests + pure `portal.rs` decoders | Live session D-Bus `PermissionStore` / desktop URI launch; **note pre-existing break**: `--features gtk` fails with `E0277` (`GtkWindowHandles: Copy` at `linux/surface.rs:354`, formerly `:309`) | `PASS_LOCAL` (Wayland/X11/Portal); `--features gtk` pre-existing break tracked for `ADR-028` (Wave 53) |
| Android (`AndroidSurface` + `forma-android-e2e`) | Host `forma-android-e2e` tests + `forma-platform --target aarch64-linux-android --tests` + `OsPermissionBridge` & deep-link FIFO tests | Android NDK r27+/Gradle SDK build of `host.rs`/`.java`, runtime permission dialog (`ActivityResultLauncher`), `onNewIntent` URI delivery, multi-touch stylus pressure/tilt, `CursorAnchorInfo` IME caret | `PENDING-HARDWARE-ANDROID` |
| iOS (`IosSurface` + `forma-ios-host`) | UniFFI tests + SwiftPM macOS host tests + iOS Simulator `swiftc -typecheck` + XCFramework size gate + `OsPermissionBridge` & deep-link FIFO tests | Physical iPhone / Xcode release archive, real `UNUserNotificationCenter`/`AVCaptureDevice` permission prompts, `scene(_:openURLContexts:)` Universal Links, VoiceOver custom actions | `PENDING-HARDWARE-IOS` |
| HarmonyOS-PC (`Pc2In1`) | Host stub + `OsPermissionBridge` + `dispatch_deep_link` + `aarch64-unknown-linux-ohos --tests` check | Physical MateBook Pro `2in1`, `OH_AbilityAccessCtrl` permission prompts, `UIAbility.onNewWant` deep links, `VK_OHOS_surface` swapchain | `PENDING-HARDWARE-OHOS` |
| HarmonyOS-Mobile (`Mobile`) | Host stub + `OsPermissionBridge` + `dispatch_deep_link` + `aarch64-unknown-linux-ohos --tests` check | Physical Mate 90 Pro, `OH_AbilityAccessCtrl` permission prompts, `UIAbility.onNewWant` deep links, runtime `IMEKit`/`AccessibilityProvider` IPC | `PENDING-HARDWARE-OHOS` |
| Web (`WebSurface`) | Excluded from Wave 51 `PG-11` (`SPEC-V6-04 §5`); `web-slim` compiles cleanly | Separate Web track (Worker/WASM budget, ARIA reverse listeners, CDP attach) | Out of scope for Wave 51 |

## Non-Desktop `LiveAxBridge` / `forma-inspect` Remote Attach Roadmap (Wave 53 / `SPEC-V6-06-R2`)

Desktop platforms (`macOS` `NSAccessibility`, `Linux` `AT-SPI2`, `Windows` `UIA` probe pending `windows-latest`) already attach via TCP / `0600` Unix socket / NamedPipe in `crates/forma-cli/tests/live_ax_attach_e2e.rs`. Non-desktop live attach converges in **Wave 53 (`SPEC-V6-06-R2`)** with mandatory reuse of Wave 48's `GovernanceGate`, `AuditJournal` (SHA-256 hash-chained payloads), and `SessionProfile::ReadOnly` fail-closed (`-32604`):

1. **Web (`WS` / Chrome CDP bridge)**: Add WebSocket / CDP relay carrying the shared `LiveAxBridge` JSON-RPC frame format; add reverse DOM event listeners (`click`/`focus`/`blur` via `data-forma-id`) in `crates/forma-platform/src/web/aria_mirror.rs` with clean teardown on unmount/`Drop`.
2. **Android (`adb forward` loopback)**: Expose authenticated loopback endpoint in `examples/android-e2e` tunneled over `adb forward tcp:<host> tcp:<device>`, wired into `forma-inspect --attach adb://...` with TalkBack semantic tree projection and state-preserving reload.
3. **iOS (USB proxy tunnel)**: Forward loopback `LiveAxBridge` frames over `iproxy`/USB mux into `examples/forma-ios-host`, wired into `forma-inspect --attach usb://ios...` with `UIAccessibility` `@eN` snapshots.
4. **HarmonyOS Mobile & PC (`hdc fport` / USB proxy)**: Tunnel `LiveAxBridge` frames over `hdc fport` / USB proxy into `examples/forma-ohos-host`, wired into `forma-inspect --attach usb://ohos...` with `OH_ArkUI_AccessibilityProvider` snapshots and `AuditJournal` verification.

## Verified Exit Gate Stamp (`075263a`, pre-final-fix-wave)

> Full Dual-OS, Cross-Target, and Web E2E gates below ran and passed at commit `075263a`; covering tests and lint checks for the final review fix wave were re-run on top of this commit.

- **macOS (`075263a`):**
  - Workspace tests: `61 suites, 1864 passed, 0 failed, 3 ignored`
  - Bindings: `forma-uniffi` `34/34`; `forma-ohos-napi` `23/23` (`Cargo.lock` absent)
  - Gates: `fmt`, `clippy --workspace --all-targets --all-features -- -D warnings`, `arch-lint` (`11` crates, `0` violations), `codegen-ir --check`, `forma-kernel --no-default-features`, `AGENTS.md = 2841 <= 3000`, `forma-kernel = 11693 < 15000` LOC
  - Cross-target checks (all exit `0`): `aarch64-unknown-linux-ohos`, `aarch64-linux-android --tests`, `x86_64-pc-windows-gnu --tests`, `forma-cli --target x86_64-pc-windows-gnu --test live_ax_attach_e2e`, `wasm32-unknown-unknown`
- **Podman Linux (`075263a`, `localhost/forma-wayland-vm:trixie`, `--offline --locked -j 1`):**
  - Workspace tests: `61 suites, 1818 passed, 0 failed, 3 ignored`
  - `portal_reduced_motion`: `1/1`
  - `os_shell_permission_query` + `os_shell_deeplink_dispatch` (`linux-portal,linux-wayland,linux-x11`): `2/2` (`X11Surface` compile-checked via `--all-targets`; not instantiated in unit tests due to live X11 socket requirement)
  - Feature check `linux-wayland,fbdev,gpu,linux-portal`: OK; `forma-kernel --no-default-features`: OK; `arch-lint`: clean
- **Web E2E (`075263a`, `scripts/check-web-e2e.sh`):**
  - PASS — `web_slim.total_gz9 = 428,089 B` (`ceiling = 1,192,755 B`, `headroom = 764,666 B`)
  - `full_demo.total_gz9 = 1,226,239 B` (`internal_target = 1,228,800 B` PASS, `ceiling = 1,258,291 B`, `headroom = 32,052 B`)
  - Pass 1 / Worker / A2 / A3 / Pass 1b / Pass 2 + `forma-ts` `20/20` PASS

## Deferred Minor Review Findings (Tasks 1–5)

Addressed in the final review fix wave (tracked in `.superpowers/sdd/2026-12-31-wave-51-desktop-mobile-shell-themes-and-live-a11y/final-fix-wave-report.md`); zero Critical or unaddressed Important findings remain open from Tasks 1–6.
