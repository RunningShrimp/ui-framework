# Wave 46: Device/Emulator CI Matrix, OS Shell Parity & Cross-OS Live AX Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Eliminate all 3 `exit 2 runner-pending` CI jobs (`android-emulator`, `harmonyos-mobile`, `harmonyos-pc`), enable `rquickjs` & goldens on `ios-simulator`, close OS shell gaps across desktop/mobile/HarmonyOS (`PC-03/04/05/06`), and expand `live_ax_attach_e2e` beyond Windows to Linux `at-spi2-bus` and macOS Accessibility (`PC-10`, `FG-19`).

**Architecture:** Reuses existing OS bridge traits (`OsShellBridge`, clipboard/DnD, `AccessKit` Wire v4) and extends CI runners with real runtime tests, turning build-only/runner-pending matrix slots into verified runtime gates.

**Tech Stack:** Rust 2024, D-Bus `StatusNotifierItem`/`dbusmenu`, macOS `UNUserNotificationCenter`/hotkeys, Win32 `IFileSaveDialog`/Toast/TSF/UIA, Android JNI `ClipboardManager`/`InputConnection`/`FoldingFeature`, Swift 6 `UITextInput`/`UIPasteboard`/`UITouchTypePencil`, `at-spi2-bus`, GitHub Actions YAML.

**Spec:** `docs/sdd/v5/SPEC-V5-05-DEVICE-CI-OS-SHELL-AND-LIVE-A11Y.md` (with `docs/sdd/v5/TASK-CHARTER.md`)

## Global Constraints

- Depends on Waves 43–45.
- Zero `continue-on-error: true`, zero `exit 0` silent CI skips, zero `runner-pending` placeholders after Task 1.
- Traces `FG-19`, `IC-12` (E2E slice), `PC-03/04/05/06/07/10`, baseline `FG-05`.

## Review Focus

1. **Self-hosted runner absence / fork PR security**: ensure fork PRs remain isolated from privileged self-hosted OHOS/Android runners while push/main/dev runs execute real device/emulator tests without `exit 2` placeholders (pinned in Task 1).
2. **Win32 `IFileSaveDialog` cancel vs error**: user cancel (`HRESULT_FROM_WIN32(ERROR_CANCELLED)`) must return `Ok(None)`, distinct from real COM failure `Err(...)` (pinned in Task 2).
3. **Android `InputConnection` composing-text deletion on empty buffer**: must clamp cursor/composing ranges cleanly without integer underflow (pinned in Task 3).
4. **Linux `at-spi2-bus` dangling session daemon in CI**: launch via `dbus-run-session --` so the bus exits cleanly with zero orphan processes (pinned in Task 4).
5. **Tracking `CapabilityDenied` reduction honestly**: log exact before (`336` at `91798d6`) vs after count in the gate log without suppressing genuine unsupported-capability errors (pinned in Task 4).

---

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `.github/workflows/platform-matrix.yml`, `scripts/check-ios-sim.sh` | Activate Android/OHOS-Mobile/OHOS-PC runners (delete 3 `exit 2`); remove `--skip-rquickjs` & add iOS goldens |
| Modify | `crates/forma-platform/src/linux/{wayland,x11}/`, `macos/`, `win32/` | Linux tray/hotkey, macOS hotkey/notifications, Win32 `IFileSaveDialog`/tray menu/Toast/TSF/UIA relations |
| Modify | `crates/forma-platform/src/{harmonyos,android,ios}/`, `examples/{android-e2e,forma-ios-host}/` | `OH_Pasteboard`, Android clipboard/DnD/`InputConnection`/`FoldingFeature`, iOS keyboard inset/`UITextInput`/`UITouchTypePencil`/`UIPasteboard` |
| Modify | `crates/forma-cli/tests/live_ax_attach_e2e.rs`, `.github/workflows/platform-matrix.yml` | Expand `live_ax_attach_e2e` to Linux `at-spi2-bus` & macOS; OHOS v3 & Web ARIA E2E assertions |
| Create | `docs/acceptance/wave-46-device-ci-and-ax-log.md` | Matrix green evidence + `CapabilityDenied` delta vs `336` |

---

### Task 1: Activate 3 `runner-pending` Jobs & Enable iOS `rquickjs` (`SPEC-V5-05-R1`, `FG-19`, Baseline `FG-05`, `PC-07`)

**Files:** `.github/workflows/platform-matrix.yml`, `scripts/check-ios-sim.sh`

**Deliverables (产物):** Live `android-emulator`, `harmonyos-mobile`, `harmonyos-pc` runtime matrix execution (zero `exit 2`), `ios-simulator` running with `rquickjs` and goldens.

**Acceptance Criteria (验收标准):**
- `! rg -n 'runner-pending' .github/workflows/platform-matrix.yml` exits `0`
- `! rg -n -- '--skip-rquickjs' .github/workflows/platform-matrix.yml scripts/check-ios-sim.sh` exits `0`

- [ ] **Step 1: Verify runner provisioning & fork-PR safety rules**
- [ ] **Step 2: Replace the 3 `exit 2 runner-pending` steps and remove `--skip-rquickjs` in `platform-matrix.yml` / `check-ios-sim.sh`**
- [ ] **Step 3: Validate YAML via `actionlint` and run `scripts/check-ios-sim.sh --run-sim`**
- [ ] **Step 4: Commit** `ci(matrix): replace runner-pending jobs with live runtime checks and enable iOS rquickjs`

### Task 2: Desktop OS Shell & Win32 UIA/TSF Parity (`SPEC-V5-05-R2`, `PC-05`, `PC-04`, `PC-10`)

**Files:** `crates/forma-platform/src/linux/`, `crates/forma-platform/src/macos/`, `crates/forma-platform/src/win32/`

**Deliverables (产物):** Linux `StatusNotifierItem`/`dbusmenu`/global hotkey; macOS global hotkey/`UNUserNotificationCenter`; Win32 `IFileSaveDialog` (distinguishing cancel vs error), tray icon+menu, Toast, TSF IME, and non-`VT_EMPTY` UIA relation properties.

**Acceptance Criteria (验收标准):**
- Unit/integration tests pass for each new shell bridge on macOS, Linux (Podman), and Windows GNU cross-check/runner

- [ ] **Step 1: Write failing cancel-vs-error, tray/menu, hotkey, and UIA relation tests**
- [ ] **Step 2: Implement Linux, macOS, and Win32 OS shell & UIA/TSF bridges**
- [ ] **Step 3: Verify across macOS, Podman Linux, and `x86_64-pc-windows-gnu`**
- [ ] **Step 4: Commit** `feat(desktop): add Linux tray/hotkey, macOS hotkey/notif, and Win32 shell/TSF/UIA relations`

### Task 3: HarmonyOS, Android & iOS Clipboard / IME / Foldable Parity (`SPEC-V5-05-R3`, `PC-03`, `PC-04`, `PC-06`)

**Files:** `crates/forma-platform/src/{harmonyos,android,ios}/`, `examples/{android-e2e,forma-ios-host}/`

**Deliverables (产物):** Real `OH_Pasteboard` read/write; Android `ClipboardManager`/DnD, `InputConnection` (empty-buffer safe), and built-in `FoldingFeature` listener; iOS keyboard inset, `UITextInput`, `UITouchTypePencil`, and `UIPasteboard`.

**Acceptance Criteria (验收标准):**
- OHOS/Android clipboard APIs no longer unconditionally return `CapabilityDenied`
- Swift `swift test` verifies keyboard inset, `UITextInput`, and `UITouchTypePencil`

- [ ] **Step 1: Write failing clipboard/IME/empty-buffer/foldable/pencil tests**
- [ ] **Step 2: Implement OHOS, Android, and iOS native bridges**
- [ ] **Step 3: Run `cargo test -p forma-platform` + `swift test`**
- [ ] **Step 4: Commit** `feat(mobile,ohos): implement clipboard, IME, foldable, and Apple Pencil bridges`

### Task 4: Cross-OS `live_ax_attach_e2e` & Gate Log (`SPEC-V5-05-R4`, `IC-12`, `PC-10`)

**Files:** `crates/forma-cli/tests/live_ax_attach_e2e.rs`, `.github/workflows/platform-matrix.yml`, `docs/acceptance/wave-46-device-ci-and-ax-log.md`

**Deliverables (产物):** `live_ax_attach_e2e` passing on Windows, Linux (`dbus-run-session` + `at-spi2-bus`), and macOS (`NSAccessibility`); OHOS v3 & Web ARIA snapshot assertions; `CapabilityDenied` before/after ledger vs `336`.

**Acceptance Criteria (验收标准):**
- `platform-matrix.yml` invokes `live_ax_attach_e2e` in `windows`, `linux-wayland`, and `macos` jobs
- Dual-OS Wave Exit Gate green; `CapabilityDenied` count strictly reduced from `336`

- [ ] **Step 1: Extend `live_ax_attach_e2e.rs` with Linux `at-spi2-bus` and macOS `NSAccessibility` paths**
- [ ] **Step 2: Wire both jobs in `platform-matrix.yml` and confirm green runs**
- [ ] **Step 3: Record metrics & `CapabilityDenied` delta in `docs/acceptance/wave-46-device-ci-and-ax-log.md` and run Wave Exit Gate**
- [ ] **Step 4: Commit** `test(a11y): expand live_ax_attach_e2e to Linux AT-SPI2 and macOS Accessibility`
