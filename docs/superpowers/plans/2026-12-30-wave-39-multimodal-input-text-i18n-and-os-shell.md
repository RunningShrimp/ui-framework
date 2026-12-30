# Wave 39: Multimodal Input, Rich Text/IME/i18n/RTL & Unified OS Shell Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Restore lossless multimodal input (`NativeEvent`, `GestureArena::set_viewport`, OS cursor sync), implement cross-app DnD and rich clipboard (`ClipboardPayload`), complete text editing shortcuts/undo/selection/rich ellipsis/Web caret-anchored IME/macOS IME hit-testing, ship 8-platform `query_system_locale()` + `I18nCatalog` + `LayoutDirection::Rtl` + optional CJK/Arabic/Emoji font loading (`P1-3`), and deliver unified `WindowChromeSpec`, OS tray/hotkeys/dialogs/Portal/notifications/permissions, framework `Router`, and mobile safe-area/foldable layout injection (`P1-4`).

**Architecture:** `forma-kernel` defines zero-dep `PointerSample`, `ScrollDelta`, `Modifiers`, and `CursorIcon`. `forma-runtime` wires multi-touch `GestureArena`, incremental edit-op undo in `TextEditorService`, and a framework-level `Router`. `forma-design` hosts `I18nCatalog`, `forma-layout` adds `LayoutDirection::Rtl` mirroring, and `forma-platform` exposes honest capability-gated native APIs across all 8 platforms (optional non-Latin/Emoji font packs kept outside default WASM/NAPI bundles).

**Tech Stack:** Rust 2024, `parley 0.14.0`, `taffy 0.9`, `windows-sys 0.59`, AppKit/UIKit, `wayland-protocols`, `x11rb`, `web_sys`, OHOS CAPI, Android JNI.

**Spec:** `docs/sdd/v4/SPEC-V4-04-MULTIMODAL-INPUT-TEXT-I18N-AND-OS-SHELL.md` (with `docs/sdd/v4/TASK-CHARTER.md`)

## Global Constraints

- Core `crates/` strictly locked at **11** (`ADR-018`); `forma-kernel` and `forma-design` remain `no_std + alloc` zero external deps.
- External CJK/Arabic/Hebrew/Emoji font packs MUST be optional/on-demand (MUST NOT bloat default WASM `<= 1.2 MiB` or NAPI `.so <= 2.4 MiB`).
- Every unsupported shell/dialog/notification/permission method MUST return `Err(FormaError::CapabilityDenied)` and pass `platform_capabilities_never_fake_ok`.
- Traces `PC-03`, `PC-04`, `PC-05`, `PC-06`, `PC-08`, `PC-09`, `PC-10`.

## Verified Baseline at `44aef71`

- `NativeEvent` strips mouse button identity, Ctrl/Alt/Meta modifiers, horizontal wheel deltas, multi-touch IDs, and stylus pressure/tilt; `GestureArena::set_viewport` ignores `_width` (`crates/forma-runtime/src/input.rs:289-291`); `pointer_id=0` hardcoded; `FrameEngine::set_cursor` never updates OS cursors.
- Zero OS cross-app DnD/file drop and zero HTML/image clipboard on all 8 platforms.
- `TextEditorService` omits copy/cut/paste, `Ctrl/Cmd+Z/Y/A`, word/vertical/mouse selection and clones full `String` per undo; `RichEditor` omits `multiline: true`; `engine.rs:639` ellipsis drops rich spans; `engine.rs:283` `set_fallbacks` overwrites `Hani`; Web hidden `<input>` is stuck at `left:-9999px;top:0`; macOS `characterIndexForPoint` (`ffi.rs:498-501`) ignores `_point` and `doCommandBySelector` (`ffi.rs:406-408`) is no-op.
- `environment.rs:280-288` locale fallback is dead code across all 8 platforms; no message catalogs, plurals, or Taffy RTL mirroring; embedded Noto lacks Arabic/Hebrew/Indic/Thai/JP/KR/Emoji.
- `WindowChromeSpec` only holds `title: String`; `Router` is Workbench-local; OHOS `on_avoid_area` (`bindings/forma-ohos-napi/src/lib.rs:519-522`) is stored without layout consumption; foldable APIs absent.

## Review Focus

1. **Multi-touch cancellation (`pointer_id=2` lifted while `pointer_id=1` drags)**: `GestureArena` MUST keep `pointer_id=1` active and drop only `pointer_id=2` (pinned in Task 1).
2. **Ellipsis truncation cutting mid-grapheme or mid-rich-span**: MUST respect UAX #29 cluster boundaries and preserve span attributes covering the retained prefix (pinned in Task 3).
3. **Arabic/RTL plural rule edge case (`count = 0, 1, 2, 3, 11, 100`)**: `I18nCatalog` MUST select CLDR categories `zero`/`one`/`two`/`few`/`many`/`other` accurately (pinned in Task 4).
4. **Window drag region overlapping an interactive button**: hit-testing MUST deliver clicks to the interactive button rather than initiating OS window drag (pinned in Task 5).
5. **Foldable hinge rect of zero width (unfolded flat state)**: root layout MUST treat `hinge_rect: Some(zero_rect)` identically to `None` without collapsing content width (pinned in Task 6).

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `crates/forma-kernel/src/events.rs`, `crates/forma-runtime/src/input.rs`, `crates/forma-platform/` | `PointerSample`, `ScrollDelta`, `Modifiers`, `CursorIcon`; `GestureArena::set_viewport(width)` & multi-touch; OS cursor sync |
| Modify | `crates/forma-platform/src/{win32,macos,linux,web,android,ios,harmonyos}/` | `ClipboardPayload` (text/HTML/image/file URI) and `DragDropEvent` |
| Modify | `crates/forma-runtime/src/text_edit.rs`, `crates/forma-text/src/engine.rs`, `crates/forma-platform/src/{web/web_surface.rs,macos/ffi.rs}` | Incremental undo, shortcuts, `RichEditor` multiline, rich ellipsis, append `set_fallbacks`, Web caret-anchored `<input>`, macOS `characterIndexForPoint`/`doCommandBySelector` |
| Create | `crates/forma-design/src/i18n.rs`, `tests/i18n_rtl_shaping.rs` | `I18nCatalog` + CLDR plural rules + CJK/Arabic/Hebrew/Emoji shaping test suite |
| Modify | `crates/forma-layout/src/world.rs`, `crates/forma-text/`, `crates/forma-platform/` | `LayoutDirection::Rtl`, optional external font loader, 8-platform `query_system_locale()` |
| Create | `crates/forma-runtime/src/router.rs` | Framework-level `Router`/`Navigator` with nested routes, guards & Back integration |
| Modify | `crates/forma-platform/`, `crates/forma-rust-dsl/` | Full `WindowChromeSpec`, OS Popup, tray/menu/hotkey/`NSSavePanel`/Portal/notifications/permissions, `SafeAreaInsets` + `FoldPosture` root injection |
| Create | `docs/acceptance/wave-39-input-i18n-shell.md` | Verification record |

---

### Task 1: Full `NativeEvent`, Multi-Touch `GestureArena` & OS Cursor Sync (`SPEC-V4-04-R1`, `PC-09`)

**Files:**
- Modify: `crates/forma-kernel/src/events.rs`
- Modify: `crates/forma-runtime/src/input.rs:280-360`
- Modify: `crates/forma-runtime/src/engine/input.rs`
- Modify: `crates/forma-platform/src/{win32,macos,linux,web,android,ios,harmonyos}/`

**Interfaces:**
- Consumes: platform raw pointer/touch/key/wheel events
- Produces: `PointerSample`, `ScrollDelta`, `Modifiers`, `CursorIcon`; `GestureArena::set_viewport(width: f32)`; `PlatformHost::set_cursor(CursorIcon)`

**Deliverables (产物):**
- Lossless multimodal input structs (`no_std`)
- Real `viewport_width` edge gesture handling & multi-touch `pointer_id` tracking
- OS cursor sync wired from `FrameEngine::set_cursor`

**Acceptance Criteria (验收标准):**
- Test verifies `pointer_id=1,2`, `Ctrl+Alt+Shift+Meta`, `dx=-12.5`, stylus `pressure=0.73` survive end-to-end
- Lifting `pointer_id=2` leaves `pointer_id=1` drag active; edge gesture threshold differs at width `390` vs `1280`

- [ ] **Step 1: Write failing tests**

Add `native_event_preserves_multimodal_fields`, `gesture_arena_multitouch_cancel_preserves_active_pointer`, and `gesture_arena_edge_threshold_tracks_viewport_width`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-kernel native_event && cargo test -p forma-runtime gesture_arena_`
Expected: FAIL.

- [ ] **Step 3: Extend events, fix `set_viewport` / `Touch -> GestureArena` & wire `set_cursor`**

Keep `forma-kernel` zero-dep `no_std`; dispatch `ExtendedEngineInput::Touch` with real `pointer_id` into `GestureArena`; forward `set_cursor` to each platform's OS cursor API.

- [ ] **Step 4: Run tests**

Run: `cargo test -p forma-kernel && cargo test -p forma-runtime input`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-kernel/src/events.rs crates/forma-runtime/src/ crates/forma-platform/src/
git commit -m "feat(input): preserve full multimodal NativeEvent, fix multi-touch GestureArena, and sync OS cursor"
```

### Task 2: Cross-App Drag-and-Drop & Rich `ClipboardPayload` (`SPEC-V4-04-R2`, `PC-04`)

**Files:**
- Modify: `crates/forma-kernel/src/extension.rs` (or `events.rs`)
- Modify: `crates/forma-platform/src/{win32,macos,linux,web,android,ios,harmonyos}/`

**Interfaces:**
- Consumes: `ImageBuffer`
- Produces: `pub struct ClipboardPayload { pub plain_text: Option<String>, pub html: Option<String>, pub image_rgba: Option<ImageBuffer>, pub file_uris: Vec<String> }`; `pub enum DragDropEvent { Enter(Vec<String>, f32, f32), Over(f32, f32), Drop(ClipboardPayload, f32, f32), Leave }`

**Deliverables (产物):**
- Unified `ClipboardPayload` & `DragDropEvent` across all 8 platform adapters (real native APIs where supported, honest `CapabilityDenied` where unavailable)

**Acceptance Criteria (验收标准):**
- Clipboard round-trip tests pass for text, HTML, and RGBA image on Win32, macOS, Wayland, and Web
- File drop simulation delivers `Enter -> Over -> Drop` with exact URI list

- [ ] **Step 1: Write failing tests**

Add `clipboard_payload_text_html_image_roundtrip` and `drag_drop_event_sequence_delivers_uris`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-platform clipboard_payload drag_drop_event`
Expected: FAIL.

- [ ] **Step 3: Implement native clipboard/DnD adapters**

Wire `RegisterDragDrop`/`OpenClipboard` (Win32), `NSDraggingDestination`/`NSPasteboard` (macOS), `wl_data_device` (Wayland), `Xdnd` (X11), `DataTransfer`/`navigator.clipboard` (Web), `OH_UdmfData`/`OH_Pasteboard` (OHOS-PC/Mobile), `startDragAndDrop` (Android), and `UIDragInteraction` (iOS).

- [ ] **Step 4: Run tests**

Run: `cargo test -p forma-platform clipboard drag_drop`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-kernel/src/ crates/forma-platform/src/
git commit -m "feat(platform): add rich ClipboardPayload and cross-app DragDropEvent"
```

### Task 3: Rich Text Editing Shortcuts, Incremental Undo, Rich Ellipsis & IME Geometry (`SPEC-V4-04-R3`, `PC-08`)

**Files:**
- Modify: `crates/forma-runtime/src/text_edit.rs`
- Modify: `crates/forma-text/src/engine.rs:275-320,625-665`
- Modify: `crates/forma-platform/src/web/web_surface.rs`
- Modify: `crates/forma-platform/src/macos/ffi.rs:400-420,490-515`

**Interfaces:**
- Consumes: Task 2 `ClipboardPayload`
- Produces: incremental `EditOp` undo/redo stack, `copy`/`cut`/`paste`/`select_all`/word/vertical/drag selection, `RichEditor` `multiline: true`, span-preserving ellipsis, append-only `set_fallbacks`, dynamic Web `<input>` positioning, real macOS `characterIndexForPoint` and `doCommandBySelector`

**Deliverables (产物):**
- Production-capable `TextEditorService` without full-`String` undo clones or `O(N)` grapheme scans
- Fixed Web IME candidate anchor & macOS IME hit-test/command routing

**Acceptance Criteria (验收标准):**
- `Ctrl+A` → `Ctrl+C` → move → `Ctrl+V` → `Ctrl+Z` → `Ctrl+Y` test passes
- `RichEditor` `\n` produces `>= 2` lines; ellipsis retains bold/color span on prefix and never splits a grapheme cluster
- Web CDP asserts hidden `<input>` `left > 0`; macOS `characterIndexForPoint` returns distinct indices for distinct X coords

- [ ] **Step 1: Write failing tests**

Add `text_editor_shortcuts_and_incremental_undo_roundtrip`, `rich_editor_multiline_and_span_preserving_ellipsis`, `set_fallbacks_preserves_system_hani_chain`, and `macos_character_index_for_point_tracks_x`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-runtime text_editor_shortcuts && cargo test -p forma-text rich_editor_multiline set_fallbacks_preserves`
Expected: FAIL.

- [ ] **Step 3: Implement edits, rich ellipsis, fallback append, Web positioning & macOS selectors**

Replace full-document snapshot clones with reversible `EditOp` deltas; scan grapheme boundaries outward from cursor; preserve `TextSpan`s overlapping truncated prefix; update Web `<input>` inline `left`/`top` on caret change; connect macOS `characterIndexForPoint` and `doCommandBySelector` to `TextEditorService`.

- [ ] **Step 4: Run tests**

Run: `cargo test -p forma-runtime text_edit && cargo test -p forma-text && cargo test -p forma-platform macos_character_index`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-runtime/src/text_edit.rs crates/forma-text/src/engine.rs crates/forma-platform/src/
git commit -m "feat(text,ime): incremental undo, editing shortcuts, rich ellipsis, Web anchor, and macOS IME hit-test"
```

### Task 4: 8-Platform Locale, `I18nCatalog`, `LayoutDirection::Rtl` & Optional Script Fonts (`SPEC-V4-04-R4`)

**Files:**
- Create: `crates/forma-design/src/i18n.rs`
- Modify: `crates/forma-layout/src/world.rs`
- Modify: `crates/forma-text/src/`
- Modify: `crates/forma-platform/src/` (all 8 platforms)
- Create: `tests/i18n_rtl_shaping.rs`

**Interfaces:**
- Consumes: `GlyphRunData::is_color`, BCP 47 locale tag
- Produces: `pub struct I18nCatalog` (CLDR plural `zero|one|two|few|many|other`); `pub fn query_system_locale() -> String`; `LayoutDirection::{Ltr, Rtl}`; `TextEngine::register_optional_font_pack(bytes: &[u8])`

**Deliverables (产物):**
- `no_std` `I18nCatalog` with CLDR plurals
- `LayoutDirection::Rtl` axis mirroring in `forma-layout`
- 8-platform `query_system_locale()` replacing dead `environment.rs:280-288`
- On-demand font pack loader + `is_color` rendering & `tests/i18n_rtl_shaping.rs`

**Acceptance Criteria (验收标准):**
- `I18nCatalog` passes Arabic `0, 1, 2, 3, 11, 100` plural category assertions
- `ar-SA` `LayoutDirection::Rtl` mirrors child X positions strictly
- Complex script golden test (CJK, Arabic RTL BiDi, Hebrew, Emoji ZWJ) reports `tofu == 0` and non-monochrome `is_color` pixels when optional test font pack is mounted
- All 8 platforms return non-empty valid BCP 47 locale strings

- [ ] **Step 1: Write failing tests**

Create `tests/i18n_rtl_shaping.rs` covering CLDR plurals, RTL X-mirroring, complex-script `tofu == 0`, color emoji output, and `query_system_locale()` non-empty validation.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --test i18n_rtl_shaping`
Expected: FAIL.

- [ ] **Step 3: Implement `I18nCatalog`, `LayoutDirection::Rtl`, optional font loader & 8-platform locale queries**

Ensure optional font packs stay strictly outside default WASM/NAPI builds (`RSK-V4-07`).

- [ ] **Step 4: Run tests & `no_std` check**

Run: `cargo test --test i18n_rtl_shaping && cargo build -p forma-design --no-default-features`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-design/src/i18n.rs crates/forma-layout/src/world.rs crates/forma-text/ crates/forma-platform/ tests/i18n_rtl_shaping.rs
git commit -m "feat(i18n): add CLDR I18nCatalog, RTL layout mirroring, 8-platform locale, and optional script fonts"
```

### Task 5: Unified `WindowChromeSpec`, OS Shell/Dialogs/Portal & Framework `Router` (`SPEC-V4-04-R5`, `PC-03`, `PC-05`, `PC-10`)

**Files:**
- Create: `crates/forma-runtime/src/router.rs`
- Modify: `crates/forma-platform/src/{lib,win32,macos,linux,web,android,ios,harmonyos}/`
- Modify: `crates/forma-rust-dsl/`

**Interfaces:**
- Consumes: `PlatformCapabilities`
- Produces: extended `WindowChromeSpec { decorations, transparent_titlebar, drag_regions, resize_border_px, backdrop }`, `TrayHandle`, `GlobalHotkeyHandle`, `SaveFileDialogSpec`, `NotificationSpec`, `PermissionKind`, and `forma_runtime::router::{Router, RouteGuard}`

**Deliverables (产物):**
- Framework-level `Router`/`Navigator` extracted from Workbench
- Full desktop chrome & system integration traits with honest `CapabilityDenied` on unsupported OSes

**Acceptance Criteria (验收标准):**
- Interactive button overlapping `drag_regions` receives click without triggering window drag
- `platform_capabilities_never_fake_ok` asserts every unsupported shell method returns `Err(CapabilityDenied)`
- `Router` supports push/pop/nested route/guard/deep-link dispatch

- [ ] **Step 1: Write failing tests**

Add `chrome_drag_region_yields_to_interactive_button`, `router_nested_stack_and_guard_dispatch`, and extend `platform_capabilities_never_fake_ok`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-runtime router && cargo test -p forma-platform platform_capabilities_never_fake_ok`
Expected: FAIL.

- [ ] **Step 3: Implement `Router`, `WindowChromeSpec`, OS Popup, tray/hotkey/`NSSavePanel`/Portal/notification/permission hooks**

Exclude interactive hit rects from drag regions before returning `HTCAPTION` / `xdg_toplevel::move`. Wire `NSSavePanel`, XDG Portal FileChooser/Notifications/Settings, and Win32/macOS tray/hotkey APIs where supported; keep unsupported platforms strictly returning `CapabilityDenied`.

- [ ] **Step 4: Run tests**

Run: `cargo test -p forma-runtime router && cargo test -p forma-platform platform_capabilities_never_fake_ok`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-runtime/src/router.rs crates/forma-platform/src/ crates/forma-rust-dsl/
git commit -m "feat(shell,router): add frameless WindowChromeSpec, OS shell APIs, and framework Router"
```

### Task 6: Inject Live `SafeAreaInsets` & `FoldPosture` into Root Layout (`SPEC-V4-04-R5`, `PC-06`)

**Files:**
- Modify: `crates/forma-kernel/src/events.rs` (or `types.rs`)
- Modify: `crates/forma-runtime/src/engine/frame.rs`
- Modify: `bindings/forma-ohos-napi/src/lib.rs:515-540`
- Modify: `examples/android-e2e/`, `examples/forma-ios-host/`
- Create: `docs/acceptance/wave-39-input-i18n-shell.md`

**Interfaces:**
- Consumes: OHOS `on_avoid_area` + `foldStatusChange`, Android `WindowInsetsCompat` + `FoldingFeature`, iOS `safeAreaInsets`
- Produces: `pub struct FoldPosture { pub is_foldable: bool, pub state: FoldState, pub hinge_rect: Option<Rect> }` injected into root layout padding/constraints

**Deliverables (产物):**
- End-to-end safe-area, keyboard inset, and foldable hinge layout injection
- `docs/acceptance/wave-39-input-i18n-shell.md`

**Acceptance Criteria (验收标准):**
- Root content `inset` matches injected `SafeAreaInsets` (incl. IME keyboard inset) within `<= 1.0 px`
- `hinge_rect: Some(zero_rect)` yields identical layout to `hinge_rect: None`

- [ ] **Step 1: Write failing tests**

Add `root_layout_applies_live_safe_area_and_keyboard_insets` and `fold_posture_zero_hinge_rect_matches_none`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-runtime safe_area fold_posture`
Expected: FAIL.

- [ ] **Step 3: Wire `SafeAreaInsets` & `FoldPosture` into root layout node**

Read stored OHOS `on_avoid_area` values during frame layout; ignore zero-area hinge rects; forward Android/iOS live insets into the same path.

- [ ] **Step 4: Run tests & record evidence**

Run: `cargo test -p forma-runtime safe_area fold_posture && cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-kernel/ crates/forma-runtime/ bindings/forma-ohos-napi/ examples/ docs/acceptance/wave-39-input-i18n-shell.md
git commit -m "feat(mobile): inject live SafeAreaInsets and FoldPosture into root layout"
```

---

## Wave Exit Gate

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
cargo build -p forma-kernel --no-default-features
cargo build -p forma-design --no-default-features
cargo check -p forma-render --features gpu
cargo build -p forma-platform --target wasm32-unknown-unknown
cargo run -q -p forma-cli -- arch-lint
cargo run -q -p forma-cli -- codegen-ir --check
podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace
test $(wc -m < AGENTS.md) -le 3000
```
