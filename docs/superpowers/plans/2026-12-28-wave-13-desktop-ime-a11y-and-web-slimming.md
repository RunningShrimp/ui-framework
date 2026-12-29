# Wave 13: Desktop IME, Clipboard, Native A11y, Wayland `<40 MB` RSS & Web Slimming Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver production desktop input ergonomics (full `KeyModifiers`, right-click, multi-touch, CJK IME, clipboard & file dialogs), automatic P7 AccessKit v3 geometry sync with native Win32 UIA / Linux AT-SPI2 / macOS VoiceOver reverse actions, a lightweight Linux Wayland backend cutting RSS below `40 MB`, and Web `web-slim` (`matchMedia` live listeners, WebGPU fallback, icon tofu fix, `< 1.5 MB` gzip).

**Architecture:** `forma-kernel` (L0 `no_std`) defines `KeyModifiers`, `PointerButton`, bounded `TouchPoint`, `FileDialogRequest`, and default-denied `OsShellBridge::open_file_dialog`. `forma-runtime` (L3) automatically syncs AccessKit v3 bounds and `ImeCursorRect` in P7 and routes `EngineInput::SemanticAction`. `forma-platform` (L3) isolates OS-specific IME, clipboard, UIA, AT-SPI2, VoiceOver, Wayland, and WebGPU code strictly inside platform modules, keeping safe state machines testable across hosts.

**Tech Stack:** Rust 2024 (`rust-version = "1.92"`), macOS AppKit/ObjC (`NSTextInputClient`, `NSPasteboard`, `NSOpenPanel`, `NSAccessibility`), Win32 (`WM_IME_COMPOSITION`, UIA COM, `IFileDialog`), Linux Wayland (`wl_surface`, `xdg_toplevel`, `zwp_text_input_v3`, AT-SPI2, optional GTK4 fallback), Web (`wasm-bindgen`, WebGPU, `wasm-opt -Oz`), Podman `docker.io/library/rust:1.99-trixie`.

**Spec:** `docs/sdd/v3/SPEC-V3-02-DESKTOP-IME-A11Y-AND-WEB-SLIMMING.md` (with `docs/sdd/v3/TASK-CHARTER.md` and `docs/adr/ADR-010-ACCESSKIT-V3-GEOMETRY-PAYLOAD.md`)

## Global Constraints

- Core `crates/` strictly locked at **11** (`ADR-018`); `forma-kernel` remains `no_std + alloc` zero external deps.
- Any new conditional OS dependency (`wayland-client`, `windows`, `zbus`/AT-SPI2) MUST be registered in `docs/design/DEPENDENCY-REGISTRY.md` under `#[cfg(target_os = ...)]` before editing `Cargo.toml`.
- Workspace `unsafe_code = deny` (unsafe isolated solely in platform `ffi.rs` with `// SAFETY:` comments); zero `unwrap`/`expect` in library code; unified `forma_kernel::FormaError`.
- Flat Rust API: zero `<'a>` borrowed lifetimes returned from public APIs; `NodeId` stays `Copy`.
- Security caps: clipboard read/write bounded to `<= 4 MiB` and capability-gated; `TouchPoint` array bounded to `10` points.
- Budgets: Linux Wayland Workbench `VmRSS < 40 MB`; Web `web-slim` `wasm-opt -Oz` gzip `< 1,572,864` bytes (`1.5 MiB`); `AGENTS.md <= 3000` chars.

## Verified Baseline at 558a51a

- Linux GTK4 basic input controllers and Web `aria_mirror.rs` incremental `diff_aria_mirror` / `sync_aria_dom` (`crates/forma-platform/src/web/aria_mirror.rs:105,163`) ALREADY landed — do NOT re-implement them.
- `crates/forma-kernel/src/extension.rs:589-596` `OsShellBridge::{read_clipboard, write_clipboard}` still returns `None`/`CapabilityDenied`.
- `bindings/forma-uniffi/src/session.rs:886` `dispatch_key` still accepts only `shift: bool`.
- `crates/forma-platform/src/web/env_signals.rs:94` `poll` only maps snapshots; no live `matchMedia` listener registration exists yet.
- Linux GTK4 Workbench RSS baseline is `215.9 MB`; Web WASM gzip baseline is `5.34 MB`.

## Review Focus

1. **Oversized clipboard payload (`> 4 MiB`) or unauthorized Agent call**: `write_clipboard` MUST return `FormaError` and leave OS clipboard unchanged; unauthorized `open_file_dialog` MUST return `CapabilityDenied` (pinned in Task 4).
2. **More than 10 simultaneous `TouchPoint`s**: extra contacts beyond index 9 MUST be dropped safely without panic or heap allocation (pinned in Task 1).
3. **Rapid CJK IME preedit/replace/cancel sequence**: empty `preedit` cancel MUST clear composition highlight cleanly without polluting Undo history (pinned in Task 3).
4. **Reverse Accessibility `Press` targeting an unmounted/stale `NodeId`**: MUST be ignored safely (no panic, no wrong-node click) (pinned in Task 5).
5. **Browser without `navigator.gpu` (WebGPU unavailable)**: `WebGpuCanvasTarget` MUST fall back transparently to Canvas2D `CanvasTarget` with zero unhandled JS Promise rejection (pinned in Task 7).

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `crates/forma-kernel/src/extension.rs` | Add `KeyModifiers`, `PointerButton`, `TouchPoint`, `FileDialogRequest`, `OsShellBridge::open_file_dialog` |
| Modify | `crates/forma-runtime/src/engine/input.rs` | Route `KeyModifiers`, `PointerButton::Secondary`, `TouchPoint`, `ImePreedit`/`ImeCommit`, `SemanticAction` |
| Modify | `crates/forma-runtime/src/engine/frame.rs` | P7 automatic AccessKit v3 bounds sync + `ImeCursorRect` emission |
| Modify | `bindings/forma-uniffi/src/session.rs` | Add `FormaSession::dispatch_key_v2(key_name, modifiers: u8)` |
| Modify | `crates/forma-platform/src/macos/{ffi,bridge,surface}.rs` | `NSTextInputClient` IME, `NSPasteboard`, `NSOpenPanel`, VoiceOver `NSAccessibilityPerformPress` |
| Modify | `crates/forma-platform/src/win32/{ffi,decode,surface}.rs` | `WM_IME_COMPOSITION`, Win32 Clipboard, `IFileDialog`, UIA `IInvokeProvider` |
| Modify | `crates/forma-platform/src/linux/{ffi,keymap,surface}.rs` | `GtkIMContext` fallback, clipboard/portal, AT-SPI2 `Action::DoAction` |
| Create | `crates/forma-platform/src/linux/wayland.rs` | Lightweight Wayland (`wl_surface`/`xdg_toplevel`/`zwp_text_input_v3`/`wl_shm`) backend |
| Modify | `crates/forma-platform/src/web/{env_signals,canvas,web_surface}.rs` | Live `matchMedia` listeners, `WebGpuCanvasTarget` w/ Canvas2D fallback, `web-slim` external font hook |
| Modify | `docs/design/DEPENDENCY-REGISTRY.md` | Register conditional OS deps for Wayland / UIA / AT-SPI2 |

---

### Task 1: Unified `KeyModifiers`, `PointerButton`, `TouchPoint` & `dispatch_key_v2` (`SPEC-V3-02-R1`)

**Files:**
- Modify: `crates/forma-kernel/src/extension.rs`
- Modify: `crates/forma-runtime/src/engine/input.rs`
- Modify: `bindings/forma-uniffi/src/session.rs:886`
- Test: `crates/forma-runtime/src/engine_tests.rs`, `bindings/forma-uniffi/src/session.rs`

**Interfaces:**
- Consumes: existing `FrameEngine` input queue & `FormaSession`
- Produces: `KeyModifiers { SHIFT, CTRL, ALT, META }`, `PointerButton`, `TouchPoint`, `FormaSession::dispatch_key_v2(&self, key_name: String, modifiers: u8) -> Result<(), FormaFfiError>`

- [ ] **Step 1: Write the failing tests**

Add `keymap_roundtrips_ctrl_meta_alt_and_right_click`, `touch_batch_caps_at_ten_points_without_panic` (feeds 12 touches, asserts 10 retained), and `uniffi_dispatch_key_v2_fires_ctrl_shift_k`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-runtime keymap_roundtrips_ctrl_meta_alt touch_batch_caps_at_ten_points && cargo test -p forma-uniffi uniffi_dispatch_key_v2`
Expected: FAIL (`KeyModifiers` / `dispatch_key_v2` not defined).

- [ ] **Step 3: Implement input types in `forma-kernel`, routing in `engine/input.rs`, and `dispatch_key_v2` in `forma-uniffi`**

Keep legacy `dispatch_key(key_name, shift: bool)` delegating to `dispatch_key_v2` with `KeyModifiers::SHIFT` if `shift`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-kernel && cargo test -p forma-runtime keymap_roundtrips touch_batch_caps && cargo test -p forma-uniffi uniffi_dispatch_key_v2`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-kernel/src/extension.rs crates/forma-runtime/src/engine/input.rs bindings/forma-uniffi/src/session.rs
git commit -m "feat(input): add KeyModifiers, PointerButton, bounded TouchPoint, and dispatch_key_v2"
```

### Task 2: P7 Automatic AccessKit v3 Bounds & `ImeCursorRect` Sync (`SPEC-V3-02-R2`, `SPEC-V3-02-R4`)

**Files:**
- Modify: `crates/forma-runtime/src/engine/frame.rs`
- Modify: `crates/forma-runtime/src/engine/input.rs`
- Test: `crates/forma-runtime/src/engine_tests.rs`

**Interfaces:**
- Consumes: `GeometryIndex` (P4), `AccessibilityTree`
- Produces: automatic P7 `AccessKitV3Update` bounds sync, `pub struct ImeCursorRect { pub x: f32, pub y: f32, pub width: f32, pub height: f32 }`, `EngineInput::SemanticAction { node_id: NodeId, action: AxAction }`

- [ ] **Step 1: Write the failing tests**

Add `p7_auto_syncs_accesskit_v3_bounds_on_node_move` (moves node `x += 50.0`, steps 1 frame without manual refresh call, asserts `bounds.x` increased by `50.0` within `0.5 px`) and `p7_emits_ime_cursor_rect_within_1px`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-runtime p7_auto_syncs_accesskit_v3_bounds p7_emits_ime_cursor_rect`
Expected: FAIL.

- [ ] **Step 3: Wire P7 auto-sync in `engine/frame.rs` and `SemanticAction` dispatch in `engine/input.rs`**

Project updated `GeometryIndex` world rects into `AccessKitV3Update` whenever `DirtyFlags::LAYOUT | SEMANTICS` was touched; publish `ImeCursorRect` for the focused text editor node.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-runtime p7_auto_syncs_accesskit_v3_bounds p7_emits_ime_cursor_rect`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-runtime/src/engine/frame.rs crates/forma-runtime/src/engine/input.rs crates/forma-runtime/src/engine_tests.rs
git commit -m "feat(runtime): auto-sync AccessKit v3 bounds and ImeCursorRect in P7"
```

### Task 3: Desktop CJK IME Bridges (macOS / Win32 / Linux) (`SPEC-V3-02-R2`)

**Files:**
- Modify: `crates/forma-platform/src/macos/ffi.rs`
- Modify: `crates/forma-platform/src/win32/ffi.rs`
- Modify: `crates/forma-platform/src/linux/ffi.rs`
- Test: `crates/forma-platform/src/{macos,win32,linux}/surface.rs`

**Interfaces:**
- Consumes: `EngineInput::ImePreedit`, `EngineInput::ImeCommit`, `ImeCursorRect` (Task 2)
- Produces: pure-safe `ImeBridgeState` state machine wired to `NSTextInputClient`, `WM_IME_COMPOSITION`, `GtkIMContext` / `zwp_text_input_v3`

- [ ] **Step 1: Write the failing test**

Add `cjk_ime_preedit_commit_and_cancel_preserve_undo_history` replaying `preedit="zhong"` → `preedit="中"` → `commit="中"` and a separate `preedit="ni"` → `preedit=""` cancel sequence, asserting zero lost chars and clean Undo stack.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p forma-platform cjk_ime_preedit_commit_and_cancel`
Expected: FAIL (`ImeBridgeState` not implemented).

- [ ] **Step 3: Implement IME adapter hooks isolated inside each platform's `ffi.rs`**

Wire `setMarkedText`/`insertText`/`firstRectForCharacterRange` (macOS), `WM_IME_STARTCOMPOSITION`/`WM_IME_COMPOSITION`/`ImmSetCompositionWindow` (Win32), and `GtkIMContext` preedit/commit/cursor-location (Linux).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-platform cjk_ime_preedit_commit_and_cancel`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/macos/ffi.rs crates/forma-platform/src/win32/ffi.rs crates/forma-platform/src/linux/ffi.rs
git commit -m "feat(platform): add desktop CJK IME bridges for macOS, Win32, and Linux"
```

### Task 4: Desktop Clipboard & Native File Dialog (`SPEC-V3-02-R3`)

**Files:**
- Modify: `crates/forma-kernel/src/extension.rs:563-600`
- Modify: `crates/forma-platform/src/macos/bridge.rs`
- Modify: `crates/forma-platform/src/win32/ffi.rs`
- Modify: `crates/forma-platform/src/linux/ffi.rs`
- Test: `crates/forma-platform/src/macos/bridge.rs`

**Interfaces:**
- Consumes: `OsShellBridge` trait
- Produces: `FileDialogRequest`, `OsShellBridge::open_file_dialog`, `MAX_CLIPBOARD_BYTES: usize = 4 * 1024 * 1024`

- [ ] **Step 1: Write the failing tests**

Add `clipboard_roundtrips_utf8_and_rejects_over_4mib` (asserts `4 MiB + 1` returns `FormaError`) and `open_file_dialog_denies_unauthorized_context` (asserts `FormaError::CapabilityDenied`).

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-platform clipboard_roundtrips_utf8 open_file_dialog_denies`
Expected: FAIL.

- [ ] **Step 3: Implement `FileDialogRequest` and native clipboard/dialog bridges**

Enforce `MAX_CLIPBOARD_BYTES` and capability check before touching `NSPasteboard`/`NSOpenPanel`, Win32 Clipboard/`IFileDialog`, or Linux clipboard/XDG portal.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-kernel && cargo test -p forma-platform clipboard_roundtrips_utf8 open_file_dialog_denies`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-kernel/src/extension.rs crates/forma-platform/src/macos/bridge.rs crates/forma-platform/src/win32/ffi.rs crates/forma-platform/src/linux/ffi.rs
git commit -m "feat(platform): wire bounded desktop clipboard and native file dialogs"
```

### Task 5: Native A11y Bridges (VoiceOver Callbacks, Win32 UIA, Linux AT-SPI2) (`SPEC-V3-02-R4`)

**Files:**
- Modify: `crates/forma-platform/src/macos/ffi.rs:410-445`
- Modify: `crates/forma-platform/src/win32/ffi.rs`
- Modify: `crates/forma-platform/src/linux/ffi.rs`
- Modify: `docs/design/DEPENDENCY-REGISTRY.md`
- Test: `crates/forma-platform/src/macos/bridge.rs`

**Interfaces:**
- Consumes: `AccessKitV3Update`, `EngineInput::SemanticAction` (Task 2)
- Produces: reverse action dispatch from `NSAccessibilityPerformPress`, Win32 UIA `IInvokeProvider::Invoke`, Linux AT-SPI2 `Action::DoAction`

- [ ] **Step 1: Write the failing test**

Add `a11y_reverse_press_dispatches_target_and_ignores_stale_node_id` verifying valid `NodeId` triggers click action and unmounted `NodeId` is ignored cleanly.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p forma-platform a11y_reverse_press_dispatches_target`
Expected: FAIL.

- [ ] **Step 3: Implement VoiceOver callback, Win32 UIA provider, and Linux AT-SPI2 bridge**

Keep `unsafe` COM/ObjC/DBus hooks strictly inside platform `ffi.rs`; guard with `#[cfg(target_os = ...)]` and register any new OS dep in `DEPENDENCY-REGISTRY.md`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-platform a11y_reverse_press_dispatches_target`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/macos/ffi.rs crates/forma-platform/src/win32/ffi.rs crates/forma-platform/src/linux/ffi.rs docs/design/DEPENDENCY-REGISTRY.md
git commit -m "feat(a11y): add VoiceOver reverse actions, Win32 UIA, and Linux AT-SPI2 bridges"
```

### Task 6: Lightweight Linux Wayland Backend (`< 40 MB` RSS) (`SPEC-V3-02-R5`)

**Files:**
- Create: `crates/forma-platform/src/linux/wayland.rs`
- Modify: `crates/forma-platform/src/linux/mod.rs`
- Modify: `crates/forma-platform/Cargo.toml`
- Modify: `docs/design/DEPENDENCY-REGISTRY.md`
- Test: `crates/forma-platform/src/linux/wayland.rs`

**Interfaces:**
- Consumes: `GpuSurfaceSource::WaylandSurface` (Wave 12), `ImeBridgeState` (Task 3)
- Produces: `pub struct WaylandWindowSurface`, feature flag `linux-wayland` (with `gtk4` kept as optional fallback)

- [ ] **Step 1: Write the failing test**

Add `wayland_shm_buffer_lifecycle_and_resize_zero_panic` testing logical-to-physical resize, damage rect forwarding, and clean drop without loading GTK4 symbols.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p forma-platform wayland_shm_buffer_lifecycle`
Expected: FAIL (`wayland.rs` missing).

- [ ] **Step 3: Implement `wayland.rs` using `wl_surface` + `xdg_toplevel` + `wgpu`/SHM**

Register conditional Linux Wayland dep in `DEPENDENCY-REGISTRY.md`. Avoid linking GLib/GTK4/Pango on the `linux-wayland` feature path.

- [ ] **Step 4: Verify tests and RSS in Linux Podman / desktop**

Run: `cargo test -p forma-platform wayland_shm_buffer_lifecycle` and measure `VmRSS` via `/proc/<pid>/status` confirming `< 40 MB` on Wayland Workbench run.
Expected: PASS and `VmRSS < 40 MB`.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/linux/wayland.rs crates/forma-platform/src/linux/mod.rs crates/forma-platform/Cargo.toml docs/design/DEPENDENCY-REGISTRY.md
git commit -m "feat(linux): add lightweight Wayland backend targeting under 40 MB RSS"
```

### Task 7: Web `matchMedia` Live Listeners, WebGPU, Icon Tofu Fix & `web-slim` (`SPEC-V3-02-R6`)

**Files:**
- Modify: `crates/forma-platform/src/web/env_signals.rs:32-110`
- Modify: `crates/forma-platform/src/web/canvas.rs:18-95`
- Modify: `crates/forma-platform/src/web/web_surface.rs`
- Modify: `crates/forma-platform/Cargo.toml`
- Test: `crates/forma-platform/src/web/env_signals.rs`

**Interfaces:**
- Consumes: `forma_design::icons::IconRegistry`, existing `CanvasTarget`
- Produces: `pub struct MediaQueryWatcher`, `pub struct WebGpuCanvasTarget` (auto-fallback to `CanvasTarget`), feature `web-slim`

- [ ] **Step 1: Write the failing tests**

Add `media_query_watcher_emits_color_scheme_change_in_one_frame` and `web_gpu_fallback_selects_canvas2d_when_unavailable` verifying zero unhandled error when `navigator.gpu` is absent.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-platform media_query_watcher_emits_color_scheme_change web_gpu_fallback_selects_canvas2d`
Expected: FAIL.

- [ ] **Step 3: Implement live `MediaQueryWatcher`, WebGPU detection, `IconRegistry` glyph fix, and `web-slim` profile**

Skip bundling the 2.33 MiB embedded font under `web-slim`; emit vector paths from `IconRegistry` instead of Unicode `⌘`/`⌥` text glyphs.

- [ ] **Step 4: Run tests and measure WASM gzip size**

Run: `cargo build -p forma-platform --target wasm32-unknown-unknown --no-default-features --features web-slim --release` followed by `wasm-opt -Oz` and `gzip -c <out>.wasm | wc -c`
Expected: PASS and gzip size `< 1,572,864` bytes (`1.5 MiB`).

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/web/env_signals.rs crates/forma-platform/src/web/canvas.rs crates/forma-platform/src/web/web_surface.rs crates/forma-platform/Cargo.toml
git commit -m "feat(web): add live matchMedia, WebGPU fallback, vector icons, and web-slim profile"
```

## Wave Exit Gate

- [ ] Run full dual-OS gate:
  - `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace`
  - `cargo build -p forma-kernel --no-default-features && cargo build -p forma-platform --target wasm32-unknown-unknown`
  - `cargo run -q -p forma-cli -- arch-lint && cargo run -q -p forma-cli -- codegen-ir --check`
  - Linux Wayland RSS `< 40 MB` evidence recorded; Web `web-slim` gzip `< 1.5 MiB` verified.
  - `podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace`
  - `test $(wc -m < AGENTS.md) -le 3000`
