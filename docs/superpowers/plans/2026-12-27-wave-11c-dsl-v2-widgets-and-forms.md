# Wave 11C — DSL v2, Compound Widgets, Four-Island Closure & Schema Forms Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver FormaUI v2 Wave 11C on top of `5ee9b12` with zero duplication against `main` (`7c88c3e`) and Waves 11A–11B: unify `forma-rust-dsl` onto a zero-`<'a>` DSL v2 core (`ViewContext`, `SignalHandle<T>`, `Binding<T>`, `Modifier`, `UiCommandExecutorV2`, `MountedApp`), replace all theme-fallback leaks and ASCII chrome placeholders with `Environment`/DTCG resolution and Wave 11A's 25 filled `IconId`s, consolidate `widgets/` (`26 → 16` files + `auto_form.rs` = `17`, **non-test LOC `≤ 5,548`**, `≥ 40%` reduction vs. live `9,248` non-test LOC), close all four runtime islands (`overlay_stack`, `GestureArena`, persistent `VirtualWindowState`, persistent `IncrementalHighlighter`), unify `FormState` + `FormController` + 13-variant `AutoForm`, and fold in adjacent Wave 11B runtime/Android cleanups.

**Architecture:** Re-uses every Wave 11A (`forma-kernel::{env, command, table, accesskit, reactive}`, `forma-design::{color, icons, meta, schema, style, typography}`) and Wave 11B (`forma-runtime::{ir_schema, ir_v2, modifier, paint, state_store, resource, motion, input, host, present}`) foundation without altering `ir.rs` v1 or adding crates/dependencies. `View` stays the concrete 7-variant enum carrying `Element` with `Modifier`, `OverlaySpec`, `CustomPaint`, `shadow_level`, `gestures`, and keyed `ax_relations`; host closures live strictly in `ViewContext` split into ephemeral per-render callbacks and persistent setup callbacks/commands; widget state persists in `FrameEngine::state_store_mut()` keyed by generational `NodeId`; and `FormState` (L2 `no_std + alloc`) becomes the single headless core behind `FormController` (L3 reactive + per-field `ComputeBridge` async validation) and `AutoForm`.

**Tech Stack:** Rust (workspace edition `2024`, rust-version `1.92`), `forma-kernel` (`no_std + alloc`), `forma-design` (`no_std + alloc`, zero ext deps), `forma-layout`, `forma-runtime`, `forma-rust-dsl`, `forma-platform` (Android doc comment cleanup only), `bindings/forma-uniffi` (mechanical call-site migration only).

**Spec:** `docs/adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md`, `docs/sdd/v2/IMPLEMENTATION-ROADMAP.md`, `docs/sdd/v2/SPEC-V2-02-MODIFIER-PIPELINE-AND-VIEW-DSL-V2.md`, `docs/sdd/v2/SPEC-V2-03-COMPOUND-WIDGETS-SLOTS-AND-DTCG.md`, `docs/sdd/v2/SPEC-V2-04-FORMS-MOTION-AND-ESCAPE-HATCHES.md`

---

## Global Constraints

- **11 core crates strictly locked (`ADR-018`)**: zero new crates under `crates/`; **zero `forma-runtime -> forma-design` dependency**; zero new external dependencies (`DEPENDENCY-REGISTRY.md` unchanged).
- **Safety & errors**: `unsafe_code = deny` (`#![forbid(unsafe_code)]` preserved on `forma-runtime` and `forma-rust-dsl`); zero `unwrap`/`expect` in library code (allowed only in `#[cfg(test)] mod tests`); unified `forma_kernel::FormaError`; `missing_docs = warn` clean (every public item carries `///` citing spec origin; `//` explains *why* only).
- **Flat Rust API**: `NodeId` is `Copy` generational handle; reactive handles (`SignalHandle<T>`, `MemoHandle<T>`, `Binding<T>`) are `Clone` and **not** `Copy` (`ADR-013`); zero `<'a>` borrowed lifetime parameters or borrowing iterators in public APIs.
- **Frame-loop invariants**: `MAX_REACTIVE_DEPTH=64`, `MAX_LAYOUT_PASSES=4`, `LAYOUT_HYSTERESIS_DP=4.0`; P1 diamond glitch-free single evaluation; P3 through frame end forbids Signal writes (`ReactiveGraph::write_guard` at `crates/forma-kernel/src/reactive.rs:103`) and node add/remove (`FrameEngine::check_tree_mutation` at `crates/forma-runtime/src/engine.rs:983`); interactive nodes carry `Role` + non-empty `AccessibleName` (`EI-08`); destructive actions block Enter/Space and require human confirmation / `HitlLedger` (`EI-07`).
- **Scope guard**: Leave `crates/forma-runtime/src/ir.rs` (v1) untouched (deleted in Wave 11D). Do **not** implement Wave 11D features (`forma-runtime-ts`, `wasm32` IR v2, `bindings/forma-uniffi` `sync_tree`/`FfiActionHandler`/`FfiResolvedTokensV2`) or Wave 11E features (`forma-ax` Live/A2UI, `forma-cli` 12 commands, `recipes/`, Live Workbench). Minimal mechanical call-site updates in existing workspace consumers — including `bindings/forma-uniffi/src/session.rs` (`L19-22, 365, 372`) — are required strictly to keep `cargo test --workspace` green.
- **Exit gate**:
  - `cargo build -p forma-kernel --no-default-features`
  - `cargo build -p forma-design --no-default-features`
  - `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint`
  - Linux Podman: `podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie env CARGO_BUILD_JOBS=1 cargo test --workspace -- --test-threads=2`
  - Static & LOC gates: `grep -rn "DefaultPack" crates/forma-rust-dsl/src/widgets/` returns `0` hits; `grep -rn "fallback_resolved_tokens\|checkmark_item" crates/forma-rust-dsl/src/` returns `0` hits; ASCII chrome placeholder grep (ignoring `//` / `///` doc comments) returns `0` hits; `counter_app` setup/view closure + `MountedApp::mount` call `<= 16 LOC` (excluding `main()`'s headless click + PNG capture driver); `widgets/` consolidated to `16` files + `auto_form.rs` = **`17` files**, **non-test LOC `<= 5,548`** (`>= 40%` reduction vs. live `9,248` non-test LOC).

---

## Live Baseline (`5ee9b12`) & Verified Spec Discrepancies

The draft SDDs were audited against `00dd255`. Re-auditing `5ee9b12` (after `main` `7c88c3e` + Waves 11A–11B) establishes these exact deltas:

| Area | Draft SDD Claim (`00dd255`) | Live Code at `5ee9b12` (Verified) | Wave 11C Handling |
| --- | --- | --- | --- |
| `app.rs` / `mount.rs` | `MountedApp`/`TestApp` and portal/drag helpers missing | `crates/forma-rust-dsl/src/app.rs` (428 LOC: `MountedApp`, `TestApp`) and `mount.rs:56,92,100` (`sync_overlays`, `sync_mounted`, `active_drag_for_action`) already exist on IR v1 | Reconcile in place onto `ViewContext` + `UiCommandExecutorV2` (Task 3); preserve `TestApp`, `sync_overlays`, `sync_mounted`, `active_drag_for_action` |
| `DefaultPack` in `widgets/` | 53–54 direct `DefaultPack.tokens()` calls in `widgets/` | `0` direct calls in `widgets/`, **16 indirect calls** to `crate::view::fallback_resolved_tokens()` (`view.rs:32-34`) across 9 files (`media_input.rs:100`, `display.rs:28,154,300`, `charts.rs:145,312,444`, `responsive.rs:285`, `data.rs:422`, `navigation.rs:53,468`, `input.rs:86`, `input_advanced.rs:52`, `charts_extra.rs:114,253,481`) + `responsive.rs:3` doc comment; **19 total `DefaultPack` hits** in `forma-rust-dsl/src/` (`primitives.rs`: 4, `mount.rs`: 3 prod + 1 test, `view.rs`: 5 prod + 1 test, `widgets/responsive.rs:3`) | Remove all 16 `fallback_resolved_tokens()` callers, delete `fallback_resolved_tokens()` and production `DefaultPack` imports from `view.rs`, `primitives.rs`, `mount.rs`, and `widgets/` (Tasks 3, 5, 6) |
| `widgets/` file & LOC count | 25 files, 9,878 total LOC (`SPEC-V2-03`) | **26 files** (incl. `responsive.rs`, 534 LOC), **10,894 total LOC / 9,248 non-test LOC** (`text_code.rs`: 635, `markdown.rs`: 494) | Consolidate `26 → 16` files (folding slimmed `responsive.rs` into `layout.rs`) + `auto_form.rs` = **17 files**, targeting **non-test LOC `≤ 5,548`** (`≥ 40%` reduction vs. `9,248`); place verbose new integration tests under `crates/forma-rust-dsl/tests/` |
| ASCII placeholders & `checkmark_item` | Listed across 7 files | **12 code sites across 9 files**: `mobile_layout.rs:222` (`">"`), `layout.rs:193` (`"v"`/`">"`), `feedback.rs:154,257` (`"×"`), `sheets.rs:90,226` (`"×"`), `overlay.rs:70` (`"v"`), `data.rs:113,115` (`"v "`/`"> "`), `bars.rs:146` (`"..."`; doc comments at `bars.rs:66,88`), `calendar.rs:127` (`">"`), `forms.rs:399` (`"^"`/`"v"`). Duplicate `checkmark_item` at `widgets/mod.rs:9` (`data.rs:427`, `navigation.rs:473`) | Replace all code sites with `IconId::{ChevronRight, ChevronDown, ChevronUp, Close, MoreHorizontal, Check}`, delete `checkmark_item`, and gate ASCII check ignoring `//`/`///` comments (Tasks 5, 6) |
| Overlays | 0 callers | `overlay.rs:85,176,253,312` already wire `Select`, `ModalDialog`, `Popover`, `Tooltip` via `.overlay(...)`; `ConfirmPopover`, `CommandPalette`, `Drawer`, `BottomSheet`, `ToastStack` are still inline; `ModalDialog::open_on` (`overlay.rs:197`) remains | Wire remaining 5 overlays to `OverlaySpec` / `overlay_stack` and delete `ModalDialog::open_on` (Task 5) |
| `CodeView` highlighter & `LogViewer` scroll | Inline rebuilds | `text_code.rs:283` already exposes `to_element_with_cache(&mut IncrementalHighlighter)` (bypassed by `to_element()` at `L275`); `log_viewer.rs:186` constructs fresh `VirtualWindowState::new(...)` per call without spacers or `"Jump to latest"` | Store both in `FrameEngine::state_store_mut()` keyed by `NodeId`; track `set_document` call count via `#[cfg(test)]` counter in `forma-rust-dsl/src/widgets/text_code.rs` (Task 6) |
| `PartStyle.shadow` | `Option<ShadowToken>` (`SPEC-V2-03` §4.3) | Live `crates/forma-design/src/style.rs:278` uses `Option<ShadowLevel>` (`dlp::ShadowLevel`; `ShadowToken` does not exist) | Use live `ShadowLevel` everywhere; add `shadow_level: Option<ShadowLevel>` on `Element` resolved in `mount.rs` via `PaintTokens::shadows` → `engine.set_shadow` (Tasks 3, 4) |
| `ir_v2.rs` border role, `layer.inset`, & gesture callbacks | Assumed wired | `ir_v2.rs:2747` (`ModifierMode::Replace`) omits `bind_border_role(node, None)`; `ir_v2.rs:2880-2896` (`PaintLayerKind::Border`) resolves literal color once without `bind_border_role`; `engine.rs` has no multi-layer `PaintLayer.inset` renderer yet; `ir_v2.rs:2988-3025` discards `_command`/`_callback`/`_cb_id` and hardcodes `fallback: None` | Fix `bind_border_role` + add `gesture_dispatch` in `ir_v2.rs` + `FrameEngine::clear_gestures` (Task 1); keep `FUIC` v2 wire format unchanged; route DSL `Element.gestures` straight to `engine.register_gesture` preserving `Some(GestureA11yFallback)` (Tasks 3, 8); **defer per-node multi-layer `PaintLayer.inset` P5 rendering to the render wave** (Task 3 asserts `fold_modifiers` output accurately) |
| `FormState` vs `FormController` | `SPEC-V2-04` introduces `FormController` independently | `main` added `crates/forma-design/src/state/form.rs` (252 LOC, **0 external callers** across repo) alongside Wave 11A `schema.rs` (1,158 LOC, all 13 `FieldKind` variants + `export_json_schema`) | Upgrade `state/form.rs` in place onto `FormSchema`/`FormValue`/`SyncRule`/`CrossFieldRule`/`EI-07` and delete duplicate `FieldRule`; `FormController` wraps `FormState` + reactive handles + per-field `ComputeBridge` map (Task 7) |
| `FrameEngine` `AxRelation`, `last_scene`, `reduced_motion`, `ReactiveGraph::check_write_guard` | Assumed present | `AccessibilityTree::{set_relation, relation}` (`accesskit.rs:485,509`) not forwarded on `FrameEngine`; `engine.rs:1339,1346` (`set_backend`, `on_backend_resize`) skip clearing `last_scene`/`last_scene_root`; `engine.rs:1561,1575` skip `self.motion.set_reduced_motion(...)`; `reactive.rs:103,694` has `write_guard`/`set_write_guard` but no read/check getter | Fix all four + add `FrameEngine::clear_gestures` (`input.rs:281` `GestureArena::remove_node`) + `UiCommandExecutorV2::{command_id_of, root_command_id}` in Task 1 |
| `bindings/forma-uniffi/src/session.rs` & `crates/forma-rust-dsl/SKILL.md` | Not listed in draft plan | `session.rs:19-22, 365, 372` imports and calls `mount_with_style`/`update_with_style` (workspace member at `Cargo.toml:4`); `SKILL.md:7` still documents `Scope` | Update `SKILL.md` in Task 3; apply minimal mechanical `session.rs` migration in Task 8 (no Wave 11D features) |
| `android/{damage,surface}.rs` doc comments | Stale `present_damaged` | `damage.rs:6` and `surface.rs:5` cite deleted `PresentTarget::present_damaged` (`present.rs:75` uses `present_frame`; `android/surface.rs:135` uses `present_rows`) | Fix doc comments in Task 1 |
| **Deferred (out-of-scope)** | `BitmapGlyph<'a>`, `geometry.rs:_scale`, P5 multi-layer `PaintLayer.inset` | `crates/forma-render/src/embedded/font.rs:230` (`BitmapGlyph<'a>`) requires a `forma-render` breaking API/ADR; `crates/forma-runtime/src/geometry.rs:98` (`_scale`) and P5 `PaintLayer.inset` rendering require renderer changes | Explicitly deferred to render wave; untouched in Wave 11C |

---

## Review Focus

Five input classes / failure modes the specs imply that naive task tests miss — each pinned to an explicit test in its owning task:

1. **Toggling `reduced_motion` `true → false`, swapping/resizing backend, and live `border_role` re-resolution through `ir_v2.rs`**: spatial transitions must re-enable after `reduced_motion` turns back `false`, `last_recorded_scene()` must return `None` immediately after `set_backend` / `on_backend_resize`, and `UiCommandExecutorV2` must re-resolve `PaintLayerKind::Border(Role)` on theme change and clear it on `ModifierMode::Replace` (pinned in **Task 1**).
2. **Stale ephemeral callbacks vs. persistent setup handlers & signal-reset prevention across rebuilds**: rebuilding `counter_app` when `count` changes must never reset `count` to `0`, must drop superseded per-render `CallbackId`s without firing stale handlers or duplicating listeners, and must preserve persistent `on_command` / `register_agent_action` handlers across re-renders (pinned in **Task 3**).
3. **Overlay dismissal & `RangeSlider` crossover clamping under `PointerPrecision::Coarse`**: clicking outside `Drawer`/`BottomSheet`/`CommandPalette` must swallow the click without hitting underlying buttons, `Esc` must restore pre-open focus, and dragging `RangeSlider` low handle past high handle must clamp to `min_gap` without crossover (pinned in **Tasks 5 & 6**).
4. **Uncontrolled FSM eviction on unmount & `CodeView` edit-line cache preservation**: unmounting `Tabs`/`LogViewer`/`CodeView` must drop their `NodeStateStore` entries (`state_store_entries == 0`), and editing line 250 of a 500-line `CodeView` must reuse the cached `IncrementalHighlighter` via `update_line` without re-calling `set_document` (pinned in **Task 6**).
5. **Per-field async validation isolation, deterministic stale-epoch race, `EI-07` destructive submit, & `FieldKind::Array` bounds**: editing field B must not cancel field A's in-flight async check; delivering epoch-1 after epoch-2 via channel/barrier must drop epoch-1 (`dropped_stale == 1`) and keep `AxStates::BUSY` set until epoch-2 finishes; submitting a `Destructive` form via `Key::Enter` or `InputSource::Agent` must fail; `push_array_item`/`remove_array_item` must enforce `max_items`/`min_items` and link `AxRelation::ErrorMessage` via unique target keys (pinned in **Task 7**).

---

## File Map

| Action | File | Responsibility |
| --- | --- | --- |
| Modify | `crates/forma-kernel/src/reactive.rs` | Add `ReactiveGraph::check_write_guard(&self) -> Result<(), FormaError>` reading `self.core.write_guard` (`L103`) |
| Modify | `crates/forma-runtime/src/engine.rs` | Clear `last_scene`/`last_scene_root` in `set_backend` & `on_backend_resize`; sync `self.motion.set_reduced_motion(...)` in `set_adaptive_environment` & `apply_environment_signal`; expose `set_ax_relation`, `ax_relation`, and `clear_gestures` |
| Modify | `crates/forma-runtime/src/ir_v2.rs` | Add `command_id_of`, `root_command_id`, `dispatch_gesture_outcomes`; call `bind_border_role(node, None)` on `ModifierMode::Replace` (`L2747`) and `bind_border_role(node, Some(role))` on `PaintLayerKind::Border(Role)` (`L2880`); store `gesture_dispatch` instead of discarding `_command`/`_callback`/`_cb_id` (`L2988-3025`) |
| Modify | `crates/forma-platform/src/android/damage.rs`, `crates/forma-platform/src/android/surface.rs` | Update stale `PresentTarget::present_damaged` doc comments to `present_frame` / `present_rows` |
| Create | `crates/forma-rust-dsl/src/context.rs` | Zero-`<'a>` `ViewContext` (`ReactiveGraph` stored directly without double-`Rc`), `SignalHandle<T>`, `Binding<T>`, `MemoHandle<T>`, ephemeral render callback table vs. persistent setup callback/command tables, `env_get`, `check_signal_write` |
| Delete | `crates/forma-rust-dsl/src/scope.rs` | Replaced by `context.rs` |
| Modify | `crates/forma-rust-dsl/SKILL.md` | Replace stale `Scope` docs (`L7`) with `ViewContext`, `ModifierExt`, `MountedApp::mount` |
| Modify | `crates/forma-rust-dsl/src/view.rs` | Keep concrete 7-variant `View` enum (`View::Element(Element)` single carrier); add `modifier: Modifier`, `shadow_level: Option<ShadowLevel>`, `custom_paint: Option<CustomPaint>`, `gestures: Vec<(GestureBinding, Option<CommandId>, Option<CallbackId>)>`, `ax_relations: Vec<(AxRelation, String)>`; add `ModifierExt` trait (`.on_click`, `.on_input`, `.padding_all`, `.gap_dp`, etc.); add free constructors (`column`, `row`, `stack`, `scroll`, `text`, `title`, `caption`, `button`, `input`, `checkbox`, `radio`, `IntoViews`); remove `DefaultPack` calls from `TextKind`/`Input`/`Checkbox`/`Radio` (delete `fallback_resolved_tokens()` in Task 6) |
| Modify | `crates/forma-rust-dsl/src/mount.rs` | Reconcile `View` onto `UiCommandExecutorV2` (`FUIC` v2 / `fold_modifiers`); preserve `sync_overlays`, `sync_mounted`, `active_drag_for_action`; adapt `PaintHook` → `CustomPaint::Dynamic`; resolve `shadow_level` via `PaintTokens::shadows`; register `Element.gestures` directly on `engine.register_gesture` preserving `Some(GestureA11yFallback)`; resolve keyed `ax_relations` via unique `Element.key -> NodeId` table (error on missing/duplicate); delete `mount_with_style`/`update_with_style` and production `DefaultPack` calls |
| Modify | `crates/forma-rust-dsl/src/app.rs` | Unify `MountedApp::mount<F: FnMut() -> Result<View, FormaError> + 'static>(engine, cx, build)`; clear ephemeral render callbacks before rebuild while keeping persistent commands/handlers; drain `engine.drain_gesture_outcomes()` and dispatch `Element.gestures` callbacks; preserve `TestApp` |
| Modify | `crates/forma-rust-dsl/src/primitives.rs` | Remove 4 `DefaultPack.tokens()` calls (`L198,353,652,759`); emit semantic `ColorRole`/`BorderSpec::role`/`SurfaceRole` ops |
| Modify | `crates/forma-rust-dsl/examples/counter_demo.rs` | `counter_app` setup/view closure + `MountedApp::mount` `<= 16 LOC` (excluding `main()`'s headless click + PNG capture driver) |
| Modify | `crates/forma-rust-dsl/src/lib.rs` | Export DSL v2 symbols (`ViewContext`, `SignalHandle`, `MemoHandle`, `Binding`, `Modifier`, `ModifierExt`, `ViewModifier`, `CustomPaint`, `Controllable`, `Slot`, `PartOverride`, `CompoundWidget`, `PortalSpec`, `PaintHook`, `Icon`, `FormController`, `FieldBinding`, `FormMeta`, `FieldValidation`, `AutoForm`, free constructors, `CORE_WIDGET_META`) |
| Modify | `crates/forma-rust-dsl/src/widgets/mod.rs` | Add `Controllable<T>`, `Slot`, `PartOverride`, `CompoundWidget`, `PortalSpec`, `PaintHook`, `adapt_paint_hook`, `merge_part_style`, `Icon` widget, `CORE_WIDGET_META`; delete `checkmark_item`; re-export consolidated 17 modules |
| Consolidate | `display.rs` (absorbs `display_extra.rs`), `menus.rs` (absorbs `command_palette.rs`), `overlay.rs` (absorbs `sheets.rs`), `feedback.rs`, `navigation.rs`, `layout.rs` (absorbs slimmed `responsive.rs`) | Batch 1 consolidation (4 files deleted) |
| Consolidate | `bars.rs`, `pickers.rs` (absorbs `calendar.rs`), `charts.rs` (absorbs `charts_extra.rs`), `input.rs` (absorbs `input_advanced.rs` & `media_input.rs`), `forms.rs`, `data.rs`, `log_viewer.rs`, `text_code.rs` (absorbs `markdown.rs`), new `mobile.rs` (absorbs `mobile_layout.rs` & `mobile_nav.rs`) | Batch 2 consolidation (7 files deleted, `fallback_resolved_tokens` + `checkmark_item` deleted) |
| Modify | `crates/forma-design/src/state/form.rs` | Upgrade `FormState` in place to operate on `FormSchema`/`FormValue`/`SyncRule`/`CrossFieldRule`/`ActionIntent` (`no_std + alloc`); delete duplicate string-only `FieldRule` |
| Create | `crates/forma-rust-dsl/src/form.rs` | `FormController` (`!Send + !Sync`), per-field `BTreeMap<String, ComputeBridge<Option<String>>>`, `FieldBinding`, `FormMeta`, `FieldValidation`, `AsyncFieldValidator`, `confirm_phrase` + `EI-07` |
| Create | `crates/forma-rust-dsl/src/widgets/auto_form.rs` | `AutoForm` rendering all 13 `FieldKind` variants (`override_field` uses `Rc<dyn Fn(&FieldBinding) -> View + 'static>`), keyed `AxRelation::{ErrorMessage, DescribedBy}`, `EI-07` submit blocking |
| Create (optional tests) | `crates/forma-rust-dsl/tests/wave11c_widgets.rs` | Verbose widget/form/island integration tests (keeps `widgets/*.rs` lean for the `<= 5,548` non-test LOC target without squeezing test coverage) |
| Modify (hygiene only) | `bindings/forma-uniffi/src/session.rs` (`L19-22, 365, 372`), `crates/forma-rust-dsl/examples/*.rs`, `crates/forma-rust-dsl/tests/spec03_widgets.rs`, `crates/forma-cli/src/{bench,scaffold}.rs` (`scaffold.rs:80-101`), `examples/forma-acceptance-app/**`, `examples/forma-shell-web-demo/examples/explorer/**`, `examples/forma-workbench/**`, `tests/parity/**` | Minimal mechanical call-site updates (`Scope`, `mount_with_style`, `update_with_style`, `MountedApp::new`/`on_action`/`tick`, `ModalDialog::open_on`, `Tabs::new`) to keep `cargo test --workspace` green — zero Wave 11D/11E features |

---

### Task 1: Adjacent Wave 11B Cleanups + Runtime/Kernel Seams (`reactive.rs`, `engine.rs`, `ir_v2.rs`, Android docs)

**Files:**
- Modify: `crates/forma-kernel/src/reactive.rs:694-700`
- Modify: `crates/forma-runtime/src/engine.rs:1265-1275`, `1338-1352`, `1560-1595`, `1835-1845`
- Modify: `crates/forma-runtime/src/ir_v2.rs:2228-2285`, `2740-2755`, `2878-2898`, `2985-3040`
- Modify: `crates/forma-platform/src/android/damage.rs:1-10`
- Modify: `crates/forma-platform/src/android/surface.rs:1-10`
- Test: `crates/forma-kernel/src/reactive.rs`, `crates/forma-runtime/src/engine_tests.rs`, `crates/forma-runtime/src/ir_v2.rs`

**Interfaces:**
- Consumes: `AccessibilityTree::{set_relation, relation}` (`crates/forma-kernel/src/accesskit.rs:485,509`), `TransitionRuntime::set_reduced_motion` (`crates/forma-runtime/src/motion.rs:651`), `GestureArena::remove_node` (`crates/forma-runtime/src/input.rs:281`), `FrameEngine::bind_border_role` (`crates/forma-runtime/src/engine.rs:1444`), `ReactiveGraph::core.write_guard` (`crates/forma-kernel/src/reactive.rs:103`)
- Produces:
  - `ReactiveGraph::check_write_guard(&self) -> Result<(), FormaError>` (returns `Err(FormaError::GuardViolation(phase))` if `write_guard` is `Some(phase)`)
  - `FrameEngine::set_ax_relation(&mut self, node: NodeId, rel: AxRelation, target: Option<NodeId>) -> Result<(), FormaError>`
  - `FrameEngine::ax_relation(&self, node: NodeId, rel: AxRelation) -> Option<NodeId>`
  - `FrameEngine::clear_gestures(&mut self, node: NodeId)`
  - `UiCommandExecutorV2::command_id_of(&self, node: NodeId) -> Option<CommandNodeId>`
  - `UiCommandExecutorV2::root_command_id(&self) -> Option<CommandNodeId>`
  - `UiCommandExecutorV2::dispatch_gesture_outcomes(&mut self, outcomes: &[GestureOutcome])` (pushes `UiEventV2::{Command, Callback, Drag}` for raw `FUIC` v2 `Drag`/`Gesture` bindings without altering wire format)

- [ ] **Step 1: Write failing tests**

- `reactive.rs`: `check_write_guard_matches_active_frame_phase` — returns `Ok(())` by default, `Err(FormaError::GuardViolation(FramePhase::LayoutTextCoPass))` when `set_write_guard(Some(FramePhase::LayoutTextCoPass))` is active, and `Ok(())` after `set_write_guard(None)`.
- `engine_tests.rs`:
  - `set_backend_and_resize_clear_last_recorded_scene`: tick to populate `last_recorded_scene().is_some()`, call `on_backend_resize(320, 240)` -> `None`; tick again, call `set_backend(Box::new(NullBackend::default()))` -> `None`.
  - `reduced_motion_toggle_true_then_false_resyncs_transition_runtime`: start enter transition, call `set_adaptive_environment` with `reduced_motion = true` (active cleared, new spatial transition snaps immediately), then call `apply_environment_signal(EnvironmentSignal::ReducedMotionChanged(false))` and assert a new spatial transition reports `motion_active() == true`.
  - `frame_engine_forwards_ax_relation_and_clear_gestures`: set/get/clear `AxRelation::ErrorMessage`; register a `Gesture::Tap`, call `clear_gestures(node)`, assert `gestures_missing_a11y_fallback()` does not contain `node`.
- `ir_v2.rs` `mod tests` (Review Focus #1):
  - `executor_v2_exposes_command_id_of_and_root_command_id`: `CreateNode(7)` + `Commit(7)` -> `root_command_id() == Some(CommandNodeId(7))` and `command_id_of(node) == Some(CommandNodeId(7))`.
  - `executor_v2_binds_and_clears_border_role_on_theme_change_and_replace`: apply `ModifierOp::Border(BorderSpec::role(1.0, ColorRole::Border))`, override `engine.set_resolved_tokens(...)`, tick, assert `engine.border(node).unwrap().color` updates dynamically; apply `ModifierMode::Replace` with empty ops and assert `engine.border(node).is_none()` and a second token swap does not resurrect it.
  - `executor_v2_dispatches_drag_and_gesture_events`: apply `ModifierOp::Drag` with `command = Some(cmd)` and `callback = Some(cb)` plus `ModifierOp::Gesture` with `cb2`, call `exec.dispatch_gesture_outcomes(&[GestureOutcome::Drag { node, phase: GesturePhase::Changed, delta: Point { x: 12.0, y: 0.0 } }, GestureOutcome::DoubleTap { node, at: Point { x: 4.0, y: 4.0 } }])`, assert `drain_events()` emits matching `UiEventV2::Command(cmd)`, `UiEventV2::Callback(cb)`, `UiEventV2::Drag { .. }`, and `UiEventV2::Callback(cb2)`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-kernel -- check_write_guard_matches_active_frame_phase && cargo test -p forma-runtime -- set_backend_and_resize_clear_last_recorded_scene reduced_motion_toggle_true_then_false_resyncs_transition_runtime frame_engine_forwards_ax_relation_and_clear_gestures executor_v2_exposes_command_id_of_and_root_command_id executor_v2_binds_and_clears_border_role_on_theme_change_and_replace executor_v2_dispatches_drag_and_gesture_events`
Expected: FAIL (missing methods and stale `last_scene` / `reduced_motion` / `border_role` / discarded gesture callbacks).

- [ ] **Step 3: Implement minimal edits**

1. `crates/forma-kernel/src/reactive.rs`: add `pub fn check_write_guard(&self) -> Result<(), FormaError>` checking `self.core.write_guard.get()`.
2. `crates/forma-runtime/src/engine.rs`:
   - `set_backend` (`L1339`) and `on_backend_resize` (`L1346`): clear `self.last_scene = None; self.last_scene_root = None;`.
   - `set_adaptive_environment` (`L1561`) and `apply_environment_signal` (`L1575`): unconditionally call `self.motion.set_reduced_motion(self.visual.adaptive_env.reduced_motion);` (keeping `if reduced { self.motion.clear_active(); self.scene.mark_geometry_dirty(); }`).
   - Add `set_ax_relation`, `ax_relation` (delegating to `self.ax`), and `clear_gestures` (delegating to `self.input.arena.remove_node(node)`).
3. `crates/forma-runtime/src/ir_v2.rs`:
   - Add `command_id_of(node)` (via `self.node_to_id.get(node).copied()`) and `root_command_id()` (returning `self.last_root`).
   - At `L2747` (`ModifierMode::Replace`): add `engine.bind_border_role(node, None);`.
   - At `L2880-2896` (`PaintLayerKind::Border(spec)`): on `ColorSpecV2::Role { role, fallback }`, call `engine.bind_border_role(node, Some(*role))` (and set `Stroke` using current token or `fallback`); on `ColorSpecV2::Literal`, call `engine.bind_border_role(node, None)`.
   - Add `gesture_dispatch: NodeTable<Vec<GestureDispatchEntry>>` (cleared inside `clear_executor_listeners` at `L3034`), populate it in `apply_folded_modifiers` (`L2988-3025`) instead of discarding `_command`/`_callback`/`_cb_id`, and implement `dispatch_gesture_outcomes(&mut self, outcomes: &[GestureOutcome])` matching live `GestureOutcome::Drag { node, phase, delta }`, `Tap`, `DoubleTap`, `LongPress`, `Pinch`, `Pan`, `EdgeSwipe`.
4. `crates/forma-platform/src/android/{damage.rs:6, surface.rs:5}`: replace stale `PresentTarget::present_damaged` doc text with `PresentTarget::present_frame` (`present_rows` on the internal Android blit path).

- [ ] **Step 4: Run tests to verify pass**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo build -p forma-kernel --no-default-features && cargo test -p forma-kernel -- check_write_guard_matches_active_frame_phase && cargo test -p forma-runtime -- set_backend_and_resize_clear_last_recorded_scene reduced_motion_toggle_true_then_false_resyncs_transition_runtime frame_engine_forwards_ax_relation_and_clear_gestures executor_v2_exposes_command_id_of_and_root_command_id executor_v2_binds_and_clears_border_role_on_theme_change_and_replace executor_v2_dispatches_drag_and_gesture_events && cargo check -p forma-platform`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign
git add crates/forma-kernel/src/reactive.rs crates/forma-runtime/src/engine.rs crates/forma-runtime/src/engine_tests.rs crates/forma-runtime/src/ir_v2.rs crates/forma-platform/src/android/damage.rs crates/forma-platform/src/android/surface.rs
git commit -m "fix(kernel,runtime,platform): add write-guard getter, sync reduced_motion, clear last_scene, wire border_role/AxRelation/IRv2 gestures, and fix Android docs"
```

---

### Task 2: Zero-`<'a>` DSL v2 Reactive & Callback Context (`context.rs`)

**Files:**
- Create: `crates/forma-rust-dsl/src/context.rs`
- Modify: `crates/forma-rust-dsl/src/lib.rs` (add `pub mod context;`, keep `scope` until Task 3 swaps it)
- Test: `#[cfg(test)] mod tests` in `crates/forma-rust-dsl/src/context.rs`

**Interfaces:**
- Consumes: `forma_kernel::{CommandId, Effect, EnvironmentScope, EnvKey, FormaError, Memo, Owner, ReactiveContext, ReactiveGraph, RiskTier, Signal}`, `ReactiveGraph::check_write_guard` (Task 1), `forma_runtime::CallbackId`
- Produces:
  - `pub struct ViewContext` (`Clone`, `'static`, zero `<'a>`; holds `graph: ReactiveGraph` **directly** — no double-`Rc`, since `ReactiveGraph` derives `Clone` at `crates/forma-kernel/src/reactive.rs:569`)
    - `pub fn new(graph: ReactiveGraph) -> Self`
    - `pub fn graph(&self) -> ReactiveGraph`
    - `pub fn env(&self) -> EnvironmentScope`
    - `pub fn env_get<T: Clone + PartialEq + 'static>(&self, key: &EnvKey<T>) -> Result<T, FormaError>` (calls `self.inner.owner.env().get(&self.inner.ctx, key)`, matching `crates/forma-kernel/src/env.rs:158-162`)
    - `pub fn signal<T: PartialEq + Clone + 'static>(&self, initial: T) -> Result<SignalHandle<T>, FormaError>`
    - `pub fn memo<T: PartialEq + Clone + 'static>(&self, compute: impl FnMut() -> Result<T, FormaError> + 'static) -> Result<MemoHandle<T>, FormaError>`
    - `pub fn effect(&self, run: impl FnMut() -> Result<(), FormaError> + 'static) -> Result<Effect, FormaError>`
    - **Ephemeral per-render callbacks** (cleared before every reactive rebuild):
      - `pub fn register_render_callback(&self, handler: impl FnMut() + 'static) -> CallbackId`
      - `pub fn clear_render_callbacks(&self)`
    - **Persistent setup callbacks & commands** (survive re-renders until `dispose()`):
      - `pub fn register_persistent_callback(&self, handler: impl FnMut() + 'static) -> CallbackId`
      - `pub fn invoke_callback(&self, id: CallbackId) -> bool` (checks render map then persistent map)
      - `pub fn on_command(&self, id: CommandId, handler: impl FnMut() + 'static)`
      - `pub fn invoke_command(&self, id: CommandId) -> bool`
      - `pub fn register_agent_action(&self, name: impl Into<String>, description: impl Into<String>, risk: RiskTier, handler: impl FnMut() + 'static) -> CommandId`
    - `pub fn check_signal_write(&self) -> Result<(), FormaError>` (delegates directly to `self.inner.graph.check_write_guard()` — real P3–P7 guard, zero fake wrapper!)
    - `pub fn take_last_error(&self) -> Option<FormaError>`
    - `pub fn flush(&self) -> Result<(), FormaError>`
    - `pub fn dispose(self) -> Result<(), FormaError>`
  - `pub struct SignalHandle<T>` (`Clone`, **NOT** `Copy` per `ADR-013`): `get`, `try_set`, `set` (records error into `last_error`), `update`
  - `pub type Binding<T> = SignalHandle<T>;`
  - `pub struct MemoHandle<T>` (`Clone`, **NOT** `Copy`): `get`

- [ ] **Step 1: Write failing tests in `crates/forma-rust-dsl/src/context.rs`**

- `view_context_signal_memo_effect_glitch_free_and_non_copy`: verify diamond memo evaluates once per `flush()`, `try_set` equal value returns `Ok(false)`, `set` after `dispose()` records `Some(FormaError::Disposed)` via `take_last_error()` without panicking, and `SignalHandle<u32>`/`MemoHandle<u32>` are `'static + Clone` (non-`Copy`).
- `view_context_separates_ephemeral_render_callbacks_from_persistent_handlers`: register a render callback (`r`), a persistent callback (`p`), and an `on_command` handler (`c`); call `clear_render_callbacks()`; assert `invoke_callback(r) == false`, `invoke_callback(p) == true`, and `invoke_command(c) == true`.
- `view_context_env_get_and_check_signal_write_delegate_to_kernel`: provide `ENV_DENSITY` on `cx.env()` and read via `cx.env_get(&ENV_DENSITY)`; set `cx.graph().set_write_guard(Some(FramePhase::LayoutTextCoPass))` and assert `cx.check_signal_write()` returns `Err(FormaError::GuardViolation(FramePhase::LayoutTextCoPass))`, then clear and assert `Ok(())`.
- `view_context_dispose_invalidates_signals`: assert `signal.get()` returns `Err(FormaError::Disposed)` after `cx.dispose()`.

- [ ] **Step 2: Run test to verify failure**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl -- context::tests`
Expected: FAIL (module `context` missing).

- [ ] **Step 3: Implement `crates/forma-rust-dsl/src/context.rs` and declare `pub mod context;` in `lib.rs`**

Partition callback IDs cleanly (e.g., monotonic `Cell<u32>` counter shared across both `render_callbacks` and `persistent_callbacks` maps so IDs never collide). Never store a second `Rc` around `ReactiveGraph` or return borrowed references.

- [ ] **Step 4: Run tests to verify pass**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl -- context::tests`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign
git add crates/forma-rust-dsl/src/context.rs crates/forma-rust-dsl/src/lib.rs
git commit -m "feat(rust-dsl): add zero-lifetime ViewContext, SignalHandle, Binding, env_get, and split callback registries"
```

---

### Task 3: Unified DSL v2 (`View::Element`, `ModifierExt`, `UiCommandExecutorV2`, `MountedApp::mount`, `counter_demo.rs`, `SKILL.md`)

**Files:**
- Delete: `crates/forma-rust-dsl/src/scope.rs`
- Modify: `crates/forma-rust-dsl/src/view.rs`
- Modify: `crates/forma-rust-dsl/src/mount.rs`
- Modify: `crates/forma-rust-dsl/src/app.rs`
- Modify: `crates/forma-rust-dsl/src/primitives.rs` (remove all 4 `DefaultPack.tokens()` calls at `L198,353,652,759`)
- Modify: `crates/forma-rust-dsl/src/lib.rs` (replace `scope::*` with `context::*`; re-export `Modifier`, `ModifierExt`, `ModifierOp`, `ViewModifier`, `CustomPaint`, `CallbackEvent`, `CallbackId`, `Insets`, `SizeSpec`, `ColorSpecV2`, `RadiusSpec`, free constructors)
- Modify: `crates/forma-rust-dsl/examples/counter_demo.rs`
- Modify: `crates/forma-rust-dsl/SKILL.md:7` (update stale `Scope` contract to `ViewContext` / `ModifierExt` / `MountedApp::mount`)

**Interfaces:**
- Consumes: `ViewContext`, `SignalHandle<T>`, `Binding<T>`, `MemoHandle<T>`, `register_render_callback`, `clear_render_callbacks`, `invoke_callback`, `invoke_command`, `register_agent_action` (Task 2); `UiCommandExecutorV2`, `UiCommandV2`, `ModifierMode`, `OverlayCommand`, `NodeKindV2`, `command_id_of`, `root_command_id` (Task 1 & Wave 11B); `Modifier`, `ModifierOp`, `ViewModifier`, `BorderSpec`, `ColorSpecV2`, `Insets`, `RadiusSpec`, `SizeSpec`, `CallbackEvent`, `CallbackId`, `CustomPaint`, `fold_modifiers` (Wave 11B); `FrameEngine::{set_ax_relation, clear_gestures, register_gesture, drain_gesture_outcomes}` (Task 1 & Wave 11B); `ShadowLevel` (`forma_design::dlp::ShadowLevel`)
- Produces:
  - Concrete `View` stays the live **7-variant enum** (`Element(Element)`, `Text(Text)`, `Button(Button)`, `ScrollView(ScrollView)`, `Input(Input)`, `Checkbox(Checkbox)`, `Radio(Radio)` — single carrier `View::Element(Element)`, no duplicate `View::Container`).
  - `Element` gains `pub modifier: Modifier`, `pub shadow_level: Option<ShadowLevel>`, `pub custom_paint: Option<CustomPaint>`, `pub gestures: Vec<(GestureBinding, Option<CommandId>, Option<CallbackId>)>`, `pub ax_relations: Vec<(AxRelation, String)>` (retains `overlay: Option<OverlaySpec>` and `border_role(width, ColorRole)`).
  - Local `pub trait ModifierExt: Sized` implemented for foreign `forma_runtime::Modifier`:
    - `fn on_click(self, cx: &ViewContext, cb: impl FnMut() + 'static) -> Self` (registers ephemeral render callback)
    - `fn on_input(self, cx: &ViewContext, cb: impl FnMut() + 'static) -> Self`
    - `fn on_click_persistent(self, cx: &ViewContext, cb: impl FnMut() + 'static) -> Self` (registers persistent setup callback)
    - `fn padding_all(self, dp: f32) -> Self` (wraps `Insets::all(dp)`)
    - `fn size_fixed(self, w: f32, h: f32) -> Self` (wraps `SizeSpec::Fixed`)
    - `fn background_role(self, role: ColorRole) -> Self` (wraps `ColorSpecV2::Role { role, fallback: None }`)
    - `fn radius_all(self, r: f32) -> Self` (wraps `RadiusSpec::Explicit([r; 4])`)
    - *(For agent actions, use live `Modifier::agent_action(self, name, description, risk: RiskTier)` at `crates/forma-runtime/src/modifier.rs:770-775` — **`description` before `risk`**.)*
  - Free constructors in `view.rs` returning `View` (wrapping `View::Element` / `Text` / `Button` / `Input` / `Checkbox` / `Radio`): `column`, `row`, `stack`, `scroll`, `text`, `title`, `caption`, `button`, `input`, `checkbox`, `radio`, and `pub trait IntoViews`.
  - `mount.rs`: unified `mount`, `update`, `unmount`, `sync_overlays`, `sync_mounted`, `active_drag_for_action` over `UiCommandExecutorV2` (deletes `mount_with_style`/`update_with_style` and production `DefaultPack` calls at `mount.rs:721,1235,1332`). Resolves:
    - `shadow_level: Option<ShadowLevel>` against active `PaintTokens::shadows` into `engine.set_shadow`.
    - `ax_relations: Vec<(AxRelation, String)>` in a deterministic post-creation pass using the batch's unique `Element.key -> NodeId` `BTreeMap` (returning `Err(FormaError::InvalidOperation { .. })` on duplicate or missing target key — never matching `AxName`, never silently dropping).
    - `Element.gestures` directly via `engine.clear_gestures(node)` + `engine.register_gesture(node, binding)` (preserving `Some(GestureA11yFallback)` without altering `FUIC` v2 wire format or duplicating `fallback: None` entries through `UiCommandExecutorV2`).
  - **Single exact `MountedApp::mount` signature** in `app.rs` (reconciling `main`'s `app.rs` and preserving `TestApp`):
    ```rust
    pub fn mount<F>(
        engine: FrameEngine,
        cx: ViewContext,
        build: F,
    ) -> Result<Self, FormaError>
    where
        F: FnMut() -> Result<View, FormaError> + 'static,
    ```
    Setup-once usage: `let view_fn = counter_app(cx.clone())?; let mut app = MountedApp::mount(engine, cx, view_fn)?;` (note `counter_app` setup/view + `MountedApp::mount` is **`<= 16 LOC`**, excluding `main()`'s headless click + PNG capture driver).

- [ ] **Step 1: Write failing tests**

1. `crates/forma-rust-dsl/src/app.rs` `mod tests`:
   - `counter_dsl_v2_increments_without_signal_reset_or_stale_callbacks` (`SPEC-V2-02-AC1` + Review Focus #2): mount `counter_app(cx)` via `MountedApp::mount`, register one persistent `cx.on_command(...)`, click `"Increment"` twice; assert text becomes `"Count: 1"` then `"Count: 2"`, button `NodeId` is unchanged across ticks, superseded render callbacks from frame 1 return `false` when probed, and the persistent `on_command` handler still fires.
   - `test_app_supports_press_key_and_type_text`: keep existing `TestApp` contract green on unified `MountedApp`.
2. `crates/forma-rust-dsl/src/mount.rs` `mod tests`:
   - `fold_modifiers_preserves_padding_background_order_and_single_node` (`SPEC-V2-02-AC3`, explicitly scoped to `fold_modifiers` + single-node allocation because P5 multi-layer `PaintLayer.inset` rendering is deferred to the render wave): verify `.padding_all(16.0).background_role(ColorRole::Accent)` produces `PaintLayer.inset == Insets::all(16.0)` while `.background_role(ColorRole::Accent).padding_all(16.0)` produces `PaintLayer.inset == Insets::zero()`, and `UiCommandExecutorV2` allocates exactly `1` `NodeId` per node.
   - `ax_relations_resolve_by_unique_key_and_error_on_missing`: valid key links `engine.ax_relation(input, AxRelation::ErrorMessage) == Some(err_node)`; missing key and duplicate key both return `Err(FormaError::InvalidOperation { .. })`.
   - `destructive_shortcut_blocked_and_border_role_live`: `ActionIntent::Destructive` + `Key::Enter` increments `blocked_actions`; swapping `engine.set_resolved_tokens(...)` updates `engine.border(node)` without `DefaultPack`.
3. `crates/forma-rust-dsl/src/view.rs` `mod tests`:
   - `public_dsl_api_has_zero_borrowed_lifetimes` (`SPEC-V2-02-AC2`): `'static` compile-time checks on `View`, `Element`, `Modifier`, `ViewContext`, `SignalHandle<u32>`, `MemoHandle<u32>`, `MountedApp`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl -- counter_dsl_v2_increments_without_signal_reset_or_stale_callbacks fold_modifiers_preserves_padding_background_order_and_single_node ax_relations_resolve_by_unique_key_and_error_on_missing destructive_shortcut_blocked_and_border_role_live`
Expected: FAIL.

- [ ] **Step 3: Implement `view.rs`, `mount.rs`, `app.rs`, `primitives.rs`, `SKILL.md`, delete `scope.rs`, rewrite `counter_demo.rs`**

Keep `pub(crate) fn fallback_resolved_tokens()` in `view.rs` strictly until Task 6 deletes its final widget callers and removes it. Delete `DefaultPack` calls inside `TextKind::style`/`Input`/`Checkbox`/`Radio`, `primitives.rs` (`L198,353,652,759`), and `mount.rs` (`L721,1235,1332`). In `MountedApp::refresh()`, call `self.cx.clear_render_callbacks()` immediately before re-invoking `(self.build)()`, never touching persistent callbacks/commands. In `MountedApp::tick()`, drain `engine.drain_gesture_outcomes()` and dispatch registered `Element.gestures` callbacks alongside `UiCommandExecutorV2::drain_events()`. Do **not** wrap `tick_with_inputs` in any fake P3 flag (`FrameEngine` already flips `ReactiveGraph::write_guard` strictly for P3–P7).

- [ ] **Step 4: Run tests to verify pass**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl --lib && cargo run -p forma-rust-dsl --example counter_demo`
Expected: PASS; `counter_demo` prints count `1` and writes `target/rust-dsl-demo/counter.png`.

- [ ] **Step 5: Commit**

```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign
git add crates/forma-rust-dsl/src/scope.rs crates/forma-rust-dsl/src/view.rs crates/forma-rust-dsl/src/mount.rs crates/forma-rust-dsl/src/app.rs crates/forma-rust-dsl/src/primitives.rs crates/forma-rust-dsl/src/lib.rs crates/forma-rust-dsl/examples/counter_demo.rs crates/forma-rust-dsl/SKILL.md
git commit -m "feat(rust-dsl): unify DSL v2 onto View::Element, ModifierExt, UiCommandExecutorV2, and MountedApp::mount"
```

---

### Task 4: Compound Widget Foundations (`Controllable<T>`, `Slot`, `PartOverride`, `CompoundWidget`, `PortalSpec`, `PaintHook`, `merge_part_style`, `Icon`)

**Files:**
- Modify: `crates/forma-rust-dsl/src/widgets/mod.rs`
- Modify: `crates/forma-rust-dsl/src/lib.rs` (re-export foundation types)
- Test: `#[cfg(test)] mod tests` in `crates/forma-rust-dsl/src/widgets/mod.rs`

**Interfaces:**
- Consumes: `Binding<T>` (`context.rs`, Task 2); `Modifier` (`forma_runtime::modifier`); `PartId`, `PartStyle`, `PartStyleDelegate`, `PaintTokens`, `ControlKind`, `ControlVisualState`, `ControlStyleDelegate`, `ShadowLevel`, `IconId`, `IconRegistry` (`forma_design`, Wave 11A); `ResolvedTokenSet` (`Copy`, `forma_kernel::extension:904`); `OverlayKind`, `CustomPaint` (`forma_runtime`)
- Produces (in `crate::widgets`):
  - `pub enum Controllable<T: Clone + PartialEq + 'static> { Uncontrolled { default: T }, Controlled { binding: Binding<T> } }` (`default_value`, `bound`, `is_controlled`, `resolve_with`)
  - `pub struct Slot` (`new(impl Into<View>)`, `into_view(self) -> View`)
  - `pub enum PartOverride { Modifier(Modifier), Style(PartStyle), Delegate(Arc<dyn ControlStyleDelegate>) }` + `From<Modifier>`, `From<PartStyle>` (uses live `ShadowLevel` on `PartStyle`)
  - `pub trait CompoundWidget: Sized { fn part(self, id: PartId, spec: impl Into<PartOverride>) -> Self; fn agent_action(self, id: impl Into<String>) -> Self; fn modifier(self, m: Modifier) -> Self; }`
  - `pub struct PortalSpec { pub kind: OverlayKind, pub anchor: Option<NodeId>, pub dismiss_on_outside: bool, pub modal_scrim: bool, pub trap_focus: bool }` (`From<PortalSpec> for OverlaySpec`)
  - `pub type PaintHook = Arc<dyn Fn(&PaintTokens, Rect, ControlVisualState, &mut Vec<SceneItem>) + Send + Sync>;`
  - `pub(crate) fn adapt_paint_hook(hook: PaintHook, tokens: PaintTokens, state: ControlVisualState) -> CustomPaint` — returns `CustomPaint::Dynamic(Arc::new(move |rect, resolved| { let mut pt = tokens; pt.tokens = *resolved; let mut items = Vec::new(); hook(&pt, rect, state, &mut items); items }))` (called by `mount.rs` so live theme overrides update `pt.tokens` at P5 record time)
  - Exact `merge_part_style` signature (`SPEC-V2-03` §10 item 3: delegate → `PartOverride::Style` → `PartOverride::Modifier`, preserving `Role` + non-empty `AccessibleName`):
    ```rust
    pub(crate) fn merge_part_style(
        base: Element,
        delegate: &dyn PartStyleDelegate,
        control: ControlKind,
        part: PartId,
        state: ControlVisualState,
        tokens: &ResolvedTokenSet,
        override_spec: Option<&PartOverride>,
    ) -> Element
    ```
  - `pub struct Icon { pub id: IconId, pub size: f32, pub color_role: ColorRole, pub label: Option<String>, pub modifier: Modifier }` rendering inside `CustomPaint::Dynamic` via live 4-arg **`IconRegistry::with_builtins().to_scene_item(id, rect, tokens.get(color_role), None)`** (`crates/forma-design/src/icons.rs:691-697`).

- [ ] **Step 1: Write failing tests in `crates/forma-rust-dsl/src/widgets/mod.rs`**

- `controllable_distinguishes_uncontrolled_and_controlled_binding`: `default_value(2).is_controlled() == false`, `bound(sig).is_controlled() == true`, `resolve_with` reads `sig.get()` when controlled.
- `icon_renders_vector_path_tinted_from_active_tokens`: mount `Icon::new(IconId::Check).size(16.0).color_role(ColorRole::Accent)`, swap `engine.set_resolved_tokens(...)`, tick, assert emitted `SceneItem::Path` color matches overridden `ColorRole::Accent`.
- `adapt_paint_hook_receives_live_resolved_tokens`: invoke wrapped `CustomPaint::Dynamic` with a modified `ResolvedTokenSet` and assert the hook receives the overridden tokens inside `PaintTokens.tokens`.
- `merge_part_style_applies_delegate_then_style_then_modifier_and_keeps_role`: verify `PartStyle.shadow` sets `element.shadow_level`, `PartOverride::Modifier` overrides `PartStyle`, and `Role::ComboBox` + non-empty `AccessibleName` survive.

- [ ] **Step 2: Run tests to verify failure**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl -- controllable_distinguishes_uncontrolled_and_controlled_binding icon_renders_vector_path_tinted_from_active_tokens adapt_paint_hook_receives_live_resolved_tokens merge_part_style_applies_delegate_then_style_then_modifier_and_keeps_role`
Expected: FAIL.

- [ ] **Step 3: Implement foundations in `crates/forma-rust-dsl/src/widgets/mod.rs` and re-export in `lib.rs`**

Keep `checkmark_item` temporarily strictly until Task 6 replaces its last 2 callers (`data.rs:427`, `navigation.rs:473`) and deletes it.

- [ ] **Step 4: Run tests to verify pass**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl -- widgets::tests`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign
git add crates/forma-rust-dsl/src/widgets/mod.rs crates/forma-rust-dsl/src/lib.rs
git commit -m "feat(rust-dsl): add Controllable, Slot, PartOverride, CompoundWidget, PortalSpec, PaintHook, merge_part_style, and Icon"
```

---

### Task 5: Widget Consolidation Batch 1 (`display`, `menus`, `overlay`, `feedback`, `navigation`, `layout`)

**Files:**
- Modify: `crates/forma-rust-dsl/src/widgets/display.rs` (merge `display_extra.rs`), Delete: `display_extra.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/menus.rs` (merge `command_palette.rs`), Delete: `command_palette.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/overlay.rs` (merge `sheets.rs`; delete `ModalDialog::open_on`), Delete: `sheets.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/feedback.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/navigation.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/layout.rs` (merge slimmed `responsive.rs`), Delete: `responsive.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/mod.rs`, `crates/forma-rust-dsl/src/lib.rs`
- Test: `crates/forma-rust-dsl/tests/wave11c_widgets.rs` (keeps `widgets/*.rs` lean for the non-test LOC target)

**Interfaces:**
- Consumes: Task 4 foundations (`Controllable<T>`, `Slot`, `PartOverride`, `CompoundWidget`, `PortalSpec`, `Icon`, `merge_part_style`); live `Gesture::Drag { axis, threshold_dp }`, `GesturePhase::{Began, Changed, Ended, Cancelled}`, `GestureOutcome::Drag { node, phase, delta }` (`crates/forma-runtime/src/input.rs:56-143`); `FrameEngine::{push_overlay, pop_overlay, overlay_count, state_store_mut}`
- Produces:
  - `display.rs`: `BadgeTone::color_roles(self) -> (ColorRole, ColorRole)` (deletes `palette()`), shared `Pill`, compound `Card`, `EmptyState`, `Avatar`, `AvatarGroup`, `Skeleton`, `SkeletonShape`, `Divider`.
  - `menus.rs`: shared `MenuPopup` + `PortalSpec` (`OverlayKind::Modal` for `CommandPalette`, `OverlayKind::Popover` for `MenuBar`/`ContextMenu`), `MenuState` persistence in `NodeStateStore`.
  - `overlay.rs`: unified `PortalOverlay` wiring **all** overlays (`Select`, `ModalDialog`, `Popover`, `Tooltip`, `ConfirmPopover`, `Drawer`, `BottomSheet`) onto `OverlaySpec`/`overlay_stack`; compound `Select` (`IconId::ChevronDown`, slots `leading`/`trailing`/`empty`/`header`/`footer`/`item_renderer`, `Controllable<Option<usize>>` + `Controllable<bool>`); compound `ModalDialog` (`IconId::Close`, deletes `open_on()`); `Drawer`/`BottomSheet` replace `"×"` (`sheets.rs:90,226`) with `IconId::Close`.
  - `feedback.rs`: replace `"×"` (`L154,257`) with `IconId::Close`; wire `ToastStack` to `OverlayKind::Toast`.
  - `navigation.rs`: compound `Tabs` (`Controllable<usize>` persisting `TabsState` in `NodeStateStore`, slots `leading`/`trailing`/`panel`/`tab_renderer`), `Stepper` replaces `checkmark_item` (`L473`) with `IconId::Check`, shared `SelectableBar`.
  - `layout.rs`: compound `Accordion` (`IconId::{ChevronDown, ChevronRight}`, replaces `"v"`/`">"` at `L193`, `Controllable<bool>` persisting `OverlayState`); `SplitPane` wired to `Gesture::Drag { axis, threshold_dp: None }` + `GestureA11yFallback` (clamping ratio to `[0.1, 0.9]`); slimmed `ResponsiveGrid`/`AdaptiveShell`/`ContainerQueryBox` (deletes `responsive.rs:3` `DefaultPack` doc and `L285` `fallback_resolved_tokens()`).

- [ ] **Step 1: Write failing tests in `crates/forma-rust-dsl/tests/wave11c_widgets.rs`**

- `display_and_navigation_resolve_dark_and_high_contrast_without_fallback`: mount `Card`, `Badge`, `Tabs`, `Accordion` under Light/Dark/HighContrast `ResolvedTokenSet`s; assert borders, badge fills, and active tab indicators match overridden roles (`Light != Dark`).
- `all_overlay_widgets_use_portal_stack_swallow_outside_click_and_restore_focus` (`SPEC-V2-03-AC6` + Review Focus #3): open `Select`, `Popover`, `Tooltip`, `ConfirmPopover`, `ModalDialog`, `CommandPalette`, `Drawer`, `BottomSheet`, `ToastStack`; verify `engine.overlay_count()` increments per open, outside click on `Drawer`/`BottomSheet`/`CommandPalette` does not fire underlying button, and `Key::Escape` pops overlay and restores pre-open focus.
- `uncontrolled_tabs_and_accordion_persist_fsm_in_state_store` (`SPEC-V2-03-AC3`): click tab 2 / header, re-render same view tree, assert `TabsState::selected() == 2` with `AxStates::SELECTED` and `Accordion` stays expanded.
- `compound_select_slots_preserve_combobox_role_and_ei01_hit_floor` (`SPEC-V2-03-AC5`): mount `Select` with custom `leading`, `empty`, `item_renderer`, and `PartId::Trigger` height `10.0` under `PointerPrecision::Coarse`; assert `Role::ComboBox`, non-empty `AccessibleName`, and hit height `>= 48.0`.
- `split_pane_drag_via_gesture_arena_clamps_ratio`: emit `GestureOutcome::Drag { node, phase: GesturePhase::Changed, delta }` past `0.95` and assert ratio clamps to `0.9`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl --test wave11c_widgets`
Expected: FAIL.

- [ ] **Step 3: Consolidate Batch 1 modules (delete 4 merged files)**

Keep all public widget names re-exported from `widgets/mod.rs` and `lib.rs` (only removing `ModalDialog::open_on`, `BadgeTone::palette`, and ASCII/fallback helpers). Note `bars.rs:66,88` doc comments and all Batch 2 files stay untouched until Task 6.

- [ ] **Step 4: Run tests and targeted greps**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl --test wave11c_widgets && ! grep -rn "fallback_resolved_tokens\|DefaultPack\|checkmark_item" crates/forma-rust-dsl/src/widgets/{display,menus,overlay,feedback,navigation,layout}.rs`
Expected: PASS; grep returns `0` matches in all 6 Batch 1 files.

- [ ] **Step 5: Commit**

```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign
git add crates/forma-rust-dsl/src/widgets/ crates/forma-rust-dsl/src/lib.rs crates/forma-rust-dsl/tests/wave11c_widgets.rs
git commit -m "refactor(rust-dsl): consolidate display/menus/overlay/feedback/navigation/layout widgets with icons, portals, and live theme"
```

---

### Task 6: Widget Consolidation Batch 2 — Persistent Islands, Zero `DefaultPack` & Non-Test LOC `≤ 5,548`

**Files:**
- Modify: `crates/forma-rust-dsl/src/widgets/bars.rs` (replace `"..."` at `L146` with `IconId::MoreHorizontal`; keep doc comments accurate)
- Modify: `crates/forma-rust-dsl/src/widgets/pickers.rs` (merge `calendar.rs`), Delete: `calendar.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/charts.rs` (merge `charts_extra.rs`), Delete: `charts_extra.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/input.rs` (merge `input_advanced.rs` & `media_input.rs`), Delete: `input_advanced.rs`, `media_input.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/forms.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/data.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/log_viewer.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/text_code.rs` (merge `markdown.rs`), Delete: `markdown.rs`
- Create: `crates/forma-rust-dsl/src/widgets/mobile.rs` (merge `mobile_layout.rs` & `mobile_nav.rs`), Delete: `mobile_layout.rs`, `mobile_nav.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/mod.rs` (delete `checkmark_item`), `crates/forma-rust-dsl/src/view.rs` (delete `fallback_resolved_tokens()` and `DefaultPack` imports), `crates/forma-rust-dsl/src/lib.rs`
- Test: append Batch 2 tests to `crates/forma-rust-dsl/tests/wave11c_widgets.rs`

**Interfaces:**
- Consumes: Task 4 foundations, Task 5 (`BadgeTone::color_roles`, `SelectableBar`), Wave 11B (`NodeStateStore`, `NodeStateKey<T>`, `Gesture::Drag`, `GesturePhase::{Began, Changed, Ended, Cancelled}`, `GestureOutcome::Drag { node, phase, delta }`, `CustomPaint::Dynamic`, `IncrementalHighlighter`)
- Produces:
  - `pickers.rs`: replaces `">"` (`calendar.rs:127`) with `IconId::ChevronRight`; shares `DragTrack` with `input.rs` (`RangeSlider` clamps to `min_gap`, zero crossover).
  - `charts.rs`: shared `ChartFrame` + `CustomPaint::Dynamic` resolving palette strictly from `&ResolvedTokenSet`.
  - `input.rs`: shared `DragTrack` driving `Slider` (`Controllable<f64>`) & `SeekBar` (preview on `GesturePhase::Changed`, commit on `GesturePhase::Ended`); `Rating` uses `CustomPaint::Dynamic`.
  - `forms.rs`: `FormField` exposes keyed `AxRelation::DescribedBy` / `AxRelation::ErrorMessage` targets; `Combobox` replaces `"^"`/`"v"` (`L399`) with `IconId::{ChevronUp, ChevronDown}`.
  - `data.rs`: compound `DataTable` (`IconId::{Check, ChevronDown, ChevronRight}` replacing `checkmark_item` at `L427` and `"v "`/`"> "` at `L113,115`), plus `pub(crate)` persistent `VirtualList` kernel persisting `VirtualWindowState` in `FrameEngine::state_store_mut()`.
  - `log_viewer.rs`: reuses `VirtualList` (`VirtualAnchor::BottomSticky`), emits `top_spacer`/`bottom_spacer` nodes and `"Jump to latest"` button calling `scroll_to_bottom()`.
  - `text_code.rs`: preserves all `main` inline markdown span parsing (`parse_inline_markdown`, `parse_markdown_blocks`, `MarkdownBlock`, `MarkdownView`, `ParsedInline`); `CodeView` persists `IncrementalHighlighter` in `NodeStateStore` (`update_line` on single-line edit, never re-calling `set_document` when language & line count match). Add `#[cfg(test)]` `AtomicUsize` counter **inside `crates/forma-rust-dsl/src/widgets/text_code.rs`** (right at the `cache.set_document(...)` branch around `L297` — **never** inside L1 `forma-text`) with `#[cfg(test)] pub(crate) fn highlighter_set_document_count() -> usize` / `reset_highlighter_set_document_count()`.
  - `mobile.rs`: absorbs `mobile_layout.rs` + `mobile_nav.rs`; replaces `">"` (`mobile_layout.rs:222`) with `IconId::ChevronRight`; uses `BadgeTone::color_roles`.
  - Deletes `checkmark_item` (`widgets/mod.rs:9`), `fallback_resolved_tokens()` (`view.rs:32-34`), and all `DefaultPack` imports in `crates/forma-rust-dsl/src/{view,widgets}`.

- [ ] **Step 1: Write failing tests in `crates/forma-rust-dsl/tests/wave11c_widgets.rs` (and `CodeView` counter unit test inside `text_code.rs`)**

- `drag_arena_drives_slider_range_slider_and_seekbar_without_crossover` (`SPEC-V2-03-AC7` + Review Focus #3): dispatch `PointerDown → PointerMove → PointerUp` beyond `DRAG_THRESHOLD_COARSE_DP (8.0)` on `Slider`, `RangeSlider` (attempting low-past-high crossover), and `SeekBar`; verify quantized ratio, `min_gap` clamp, and `Changed` preview vs. `Ended` commit.
- `log_viewer_persists_bottom_sticky_and_emits_spacers` (`SPEC-V2-03-AC8`): 10,000 log lines with `BottomSticky`; append 50 (stays pinned), scroll up `200dp` (`sticky == false`), append 50 (stays unpinned), assert `< 25` row nodes + non-zero spacers, click `"Jump to latest"` -> re-pins.
- `code_view_persists_incremental_highlighter_and_evicts_on_unmount` (`SPEC-V2-03-AC9` + Review Focus #4): mount 500-line Rust file, edit line 250 only, assert `highlighter_set_document_count() == 1`; unmount `CodeView`, `LogViewer`, and `Tabs` and assert `engine.table_counts().state_store_entries == 0`.
- `charts_and_rating_track_runtime_theme_changes` (`SPEC-V2-03-AC2`): swap `engine.set_resolved_tokens(dark_tokens)` and verify `SceneItem` stroke/fill colors update without widget reconstruction.
- `markdown_inline_spans_preserved`: assert bold/italic/code/link inline spans match `main`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl --test wave11c_widgets`
Expected: FAIL.

- [ ] **Step 3: Consolidate Batch 2 modules (delete 7 merged files, `checkmark_item`, `fallback_resolved_tokens`)**

Execute merges listed above keeping all public widget names re-exported from `widgets/mod.rs` and `lib.rs`. Keep `widgets/*.rs` lean (reusing `FieldShell`, `SelectableBar`, `DragTrack`, `PortalOverlay`, `Pill`, `VirtualList`, `ChartFrame`) to hit **non-test LOC `≤ 5,548`**.

- [ ] **Step 4: Run tests and static theme/icon/LOC gates**

Run:
```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && \
cargo test -p forma-rust-dsl --lib --test wave11c_widgets && \
! grep -rn "DefaultPack" crates/forma-rust-dsl/src/widgets/ && \
! grep -rn "fallback_resolved_tokens\|checkmark_item" crates/forma-rust-dsl/src/ && \
! (grep -rnE '"v"|"v "|"> "|">"|"\^"|"×"|"\.\.\."' crates/forma-rust-dsl/src/widgets/ | grep -vE ':[0-9]+:[[:space:]]*//') && \
test "$(ls crates/forma-rust-dsl/src/widgets/*.rs | wc -l | tr -d ' ')" -eq 16 && \
NON_TEST=$(awk 'FNR==1{skip=0} /^#\[cfg\(test\)\]/{skip=1} !skip{c++} END{print c}' crates/forma-rust-dsl/src/widgets/*.rs) && \
echo "widgets non-test LOC = $NON_TEST (target <= 5548)" && \
test "$NON_TEST" -le 5548
```
Expected: PASS; `0` matches for `DefaultPack`, `fallback_resolved_tokens`, `checkmark_item`, and non-comment ASCII placeholders; `16` files (`17` after Task 7 adds `auto_form.rs`); `NON_TEST <= 5548` (`≥ 40%` reduction vs. `9,248`).

- [ ] **Step 5: Commit**

```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign
git add crates/forma-rust-dsl/src/widgets/ crates/forma-rust-dsl/src/view.rs crates/forma-rust-dsl/src/lib.rs crates/forma-rust-dsl/tests/wave11c_widgets.rs
git commit -m "refactor(rust-dsl): consolidate remaining widgets, close virtual/highlight/drag islands, and drop DefaultPack fallbacks"
```

---

### Task 7: Unified `FormState` (`forma-design`) + `FormController` (`forma-rust-dsl`) + 13-Variant `AutoForm`

**Files:**
- Modify: `crates/forma-design/src/state/form.rs` (upgrade in place; delete duplicate `FieldRule`)
- Modify: `crates/forma-design/src/state/mod.rs`, `crates/forma-design/src/lib.rs`
- Create: `crates/forma-rust-dsl/src/form.rs`
- Create: `crates/forma-rust-dsl/src/widgets/auto_form.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/mod.rs`, `crates/forma-rust-dsl/src/lib.rs`
- Test: `crates/forma-design/src/state/form.rs`, `crates/forma-rust-dsl/src/form.rs`, `crates/forma-rust-dsl/tests/wave11c_widgets.rs`

**Interfaces:**
- Consumes: `FormSchema`, `FieldSchema`, `FieldKind` (all 13 variants: `Text`, `Email`, `Number`, `Range`, `Bool`, `Select`, `DateRange`, `Otp`, `Rating`, `Tags`, `Files`, `Nested`, `Array`), `FormValue`, `BoolWidgetStyle`, `SelectOption`, `SyncRule`, `CrossFieldRule`, `validate_text_format`, `export_json_schema` (`crates/forma-design/src/schema.rs`); `ActionIntent`, `AxRelation`, `AxStates`, `InputSource`, `PayloadValue`, `FormaError` (`forma-kernel`); `ComputePool`, `ComputeBridge`, `CancellationToken`, `CommitReport` (`forma-runtime::compute`); `ViewContext::{check_signal_write, signal}`, `Binding<FormValue>` (Task 2); `FormField` & Tier-2 input widgets (Tasks 5–6); keyed `ax_relations` resolution (Task 3)
- Produces:
  - **`forma_design::state::form`** (`no_std + alloc`, zero ext deps):
    - `pub enum FieldValidation { Valid, Pending, Invalid { code: String, message: String } }`
    - `pub struct FieldState { pub path: String, pub value: FormValue, pub initial: FormValue, pub dirty: bool, pub touched: bool, pub validation: FieldValidation }`
    - `pub struct FormState`: `new(schema: FormSchema) -> Self`, `schema`, `field`, `set_value(&mut self, path: &str, value: FormValue) -> bool`, `mark_touched`, `set_pending`, `apply_async_result`, `push_array_item`, `remove_array_item`, `set_destructive_confirmed(&mut self, confirmed: bool, source: InputSource) -> Result<(), FormaError>`, `try_submit(&mut self, source: InputSource, confirm_phrase: Option<&str>) -> Result<BTreeMap<String, FormValue>, FormaError>`, `reset`, `is_dirty`, `is_touched`, `is_valid`, `is_validating`, `confirmed_destructive`, `submit_count`, `json_schema`
  - **`forma_rust_dsl::form`** (`Clone`, `!Send + !Sync` via `Rc<RefCell<FormControllerInner>>`):
    - Per-field async bridges: `bridges: BTreeMap<String, ComputeBridge<Option<String>>>` (so editing field B **never** cancels field A's in-flight async check!)
    - `pub struct FormMeta { pub dirty: bool, pub touched: bool, pub pristine: bool, pub valid: bool, pub validating: bool, pub submitting: bool, pub submit_allowed: bool, pub confirmed_destructive: bool }`
    - `pub struct FieldBinding { pub path: String, pub label: String, pub helper: Option<String>, pub required: bool, pub value: FormValue, pub dirty: bool, pub touched: bool, pub validation: FieldValidation, pub binding: Binding<FormValue> }` (`error_text(&self) -> Option<String>`, `ax_states(&self) -> AxStates`)
    - `pub type AsyncFieldValidator = Arc<dyn Fn(&FormValue, &BTreeMap<String, FormValue>, &CancellationToken) -> Option<String> + Send + Sync>;`
    - Methods on `FormController`: `new(cx: &ViewContext, schema: FormSchema) -> Result<Self, FormaError>`, `register_async_validator`, `field`, `meta`, `set_value(&self, path, value, pool: Option<&ComputePool>)`, `mark_touched`, `push_array_item`, `remove_array_item`, `poll_async(&self, budget_ns: u64) -> CommitReport`, `set_confirm_phrase(&self, phrase: Option<String>)`, `try_submit(&self, source: InputSource, confirm_phrase: Option<&str>) -> Result<BTreeMap<String, FormValue>, FormaError>`, `set_destructive_confirmed(&self, confirmed: bool, source: InputSource) -> Result<(), FormaError>`, `reset`, `json_schema`, `validate_payload`
  - **`forma_rust_dsl::widgets::auto_form::AutoForm`**:
    - `new(controller: FormController) -> Self`
    - `override_field(self, path: impl Into<String>, render: impl Fn(&FieldBinding) -> View + 'static) -> Self` (stored as **`Rc<dyn Fn(&FieldBinding) -> View + 'static>`** — NOT `Arc<... + Send + Sync>`, matching `!Send + !Sync` `FormController`)
    - `gap(self, gap: f32) -> Self`
    - `to_element(&self) -> Element` (exhaustive match on all 13 `FieldKind` variants with zero wildcard arm; assigns unique target keys `"field:{path}:error"` and `"field:{path}:helper"` linked via `ax_relations: vec![(AxRelation::ErrorMessage, ...), (AxRelation::DescribedBy, ...)]`; sets `AxStates::{REQUIRED, INVALID, BUSY}`; attaches submit `Button` carrying `schema.submit_intent`)

- [ ] **Step 1: Write failing tests**

- `forma-design/src/state/form.rs`: `form_state_validates_sync_cross_rules_array_bounds_and_destructive_ei07` (`SPEC-V2-04-AC3, AC5` + Review Focus #5): tests `Required`, `Format(Email)`, `MatchesField`, `CrossFieldRule`, `push_array_item`/`remove_array_item` bounds, `try_submit(InputSource::Agent, Some("DELETE"))` returning `Err(FormaError::HitlApprovalRequired { .. })`, wrong phrase rejected, human `"DELETE"` succeeds.
- `forma-rust-dsl/src/form.rs`:
  - `form_controller_async_validator_drops_stale_epoch_and_toggles_busy` (`SPEC-V2-04-AC4` + Review Focus #5): **deterministic** synchronization using `std::sync::mpsc::channel` + `std::sync::Barrier` (zero `thread::sleep`): submit epoch 1 (`"a"`), wait on barrier until worker 1 enters, submit epoch 2 (`"b"`), release worker 1 to finish **first**, call `poll_async`, assert `report.dropped_stale == 1` and `AxStates::BUSY` stays set; then release worker 2, call `poll_async`, assert epoch 2 error/valid result commits and `BUSY` clears.
  - `form_controller_editing_field_b_does_not_cancel_field_a_async_check`: start async check on field `"a"`, mutate field `"b"` with its own async check, complete both, assert both results commit with `dropped_stale == 0`.
  - `form_controller_custom_layout_shares_validation_state` (`SPEC-V2-04-AC2`): bind custom input via `controller.field("email")`, update to `"ok@example.com"`, assert `meta().dirty == true`, `meta().valid == true`, `error_text().is_none()`.
- `crates/forma-rust-dsl/tests/wave11c_widgets.rs`:
  - `auto_form_renders_all_13_field_kinds_with_keyed_ax_links` (`SPEC-V2-04-AC1`): mount all 13 `FieldKind` variants via `MountedApp`, invalidate email + keep helper; assert `AxStates::REQUIRED | AxStates::INVALID`, `engine.ax_relation(input_node, AxRelation::ErrorMessage)` points to `"field:email:error"` `Text`, and `AxRelation::DescribedBy` points to `"field:email:helper"` `Text`.
  - `auto_form_destructive_submit_blocks_enter_and_respects_high_contrast` (`SPEC-V2-04-AC5, AC6`): dispatch `Key::Enter` on focused destructive form -> increments `blocked_actions`; mount under `ContrastMode::ForcedColors` -> zero `DefaultPack` color leaks.

- [ ] **Step 2: Run tests to verify failure**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-design -- form_state_validates_sync_cross_rules_array_bounds_and_destructive_ei07 && cargo test -p forma-rust-dsl -- form_controller_ && cargo test -p forma-rust-dsl --test wave11c_widgets -- auto_form_`
Expected: FAIL.

- [ ] **Step 3: Implement unified `FormState`, `FormController`, and `AutoForm`**

In `FormController::set_value`, call `self.cx.check_signal_write()?` first (rejecting P3–P7 writes with `FormaError::GuardViolation`), then advance only that field's `ComputeBridge` epoch and cancel only that field's prior job. Keep `confirm_phrase` in `FormControllerInner` so `AutoForm` confirmation inputs wire cleanly into `try_submit(source, confirm_phrase.or(stored))`. Confirm `widgets/` file count is now `17` (`16` + `auto_form.rs`).

- [ ] **Step 4: Run tests to verify pass**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo build -p forma-design --no-default-features && cargo test -p forma-design -- state::form && cargo test -p forma-rust-dsl -- form::tests && cargo test -p forma-rust-dsl --test wave11c_widgets -- auto_form_`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign
git add crates/forma-design/src/state/form.rs crates/forma-design/src/state/mod.rs crates/forma-design/src/lib.rs crates/forma-rust-dsl/src/form.rs crates/forma-rust-dsl/src/widgets/auto_form.rs crates/forma-rust-dsl/src/widgets/mod.rs crates/forma-rust-dsl/src/lib.rs crates/forma-rust-dsl/tests/wave11c_widgets.rs
git commit -m "feat(design,rust-dsl): unify FormState with FormSchema and add FormController + 13-variant AutoForm"
```

---

### Task 8: `GestureArena` Wiring, `CORE_WIDGET_META`, Workspace Consumer Migration (incl. `bindings/forma-uniffi`) & Exit Gate

**Files:**
- Modify: `crates/forma-rust-dsl/src/widgets/mod.rs` (add `pub const CORE_WIDGET_META: &[ComponentMeta]`)
- Modify: `crates/forma-rust-dsl/src/app.rs`, `crates/forma-rust-dsl/src/mount.rs` (verify end-to-end `GestureBinding` registration + `drain_gesture_outcomes` dispatch + `gestures_missing_a11y_fallback().is_empty()` on built-in widgets)
- Modify (minimal mechanical call-site updates ONLY — zero Wave 11D/11E features):
  - **`bindings/forma-uniffi/src/session.rs` (`L19-22, 365, 372`)**: replace `mount_with_style`/`update_with_style` imports & calls with `mount`/`update` (setting resolved tokens on `self.engine` via `set_resolved_tokens` from `resolve_tokens_from`); leave `sync_tree`/`FfiActionHandler`/`FfiResolvedTokensV2` strictly untouched for Wave 11D.
  - `crates/forma-rust-dsl/examples/{agent_host_demo,form_demo,list_page_demo,motion_demo,scene_transition_demo}.rs`
  - `crates/forma-rust-dsl/tests/spec03_widgets.rs`
  - `crates/forma-cli/src/{bench,scaffold}.rs` (explicitly migrating `scaffold.rs:80-101` `MountedApp::new` / `app.on_action` / `app.tick` template to `ViewContext` + `MountedApp::mount`!)
  - `examples/forma-acceptance-app/{src/workbench.rs,tests/{adaptive,agent_panel,editor,headless,keyboard}.rs}`
  - `examples/forma-shell-web-demo/examples/explorer/{main.rs,cases/mod.rs}`
  - `examples/forma-workbench/{examples/wave10_gallery.rs,src/{addons,preview,preview_wave8b,preview_wave8c,preview_wave8d,ui}.rs,src/kits/*.rs,tests/spec04_workbench.rs}`
  - `tests/parity/tests/{parity,parity_high_level,parity_m4_text}.rs`
- Test: `crates/forma-rust-dsl/tests/wave11c_widgets.rs`

**Interfaces:**
- Consumes: Tasks 1–7 complete APIs; `ComponentMeta`, `PropMeta`, `PropKind`, `SlotMeta`, `PartMeta`, `BehaviorProbeMeta` (`crates/forma-design/src/meta.rs`); live `Role` variants (`crates/forma-kernel/src/accesskit.rs:33-85`); live `Gesture::DoubleTap { window_ns }`, `Gesture::LongPress { duration_ns }`, `Gesture::Combine(GestureCombinator, Vec<Gesture>)`, `GestureOutcome::Drag { node, phase, delta }` (`crates/forma-runtime/src/input.rs:56-143`)
- Produces:
  - `pub const CORE_WIDGET_META: &[ComponentMeta]` (`7` entries using **only real live `forma_kernel::Role` variants**):
    - `"select"` → `Role::ComboBox`
    - `"data-table"` → `Role::Grid`
    - `"modal-dialog"` → `Role::Dialog`
    - `"tabs"` → `Role::TabList`
    - `"accordion"` → `Role::Button`
    - `"card"` → `Role::Generic`
    - `"auto-form"` → `Role::Generic`
  - Workspace compiling and passing on macOS + Linux Podman

- [ ] **Step 1: Write failing tests in `crates/forma-rust-dsl/tests/wave11c_widgets.rs`**

- `core_widget_meta_covers_compound_widgets_and_auto_form`: assert all 7 IDs exist with exact `Role`s (`ComboBox`, `Grid`, `Dialog`, `TabList`, `Button`, `Generic`, `Generic`), non-empty `summary`/`snippet`, and non-empty `probes`.
- `mounted_app_dispatches_gesture_outcomes_and_keeps_ei08_fallbacks`: mount a node with `Gesture::Combine(GestureCombinator::Exclusive, vec![Gesture::DoubleTap { window_ns: DOUBLE_TAP_WINDOW_NS }, Gesture::LongPress { duration_ns: LONG_PRESS_DURATION_NS }])` + `Some(GestureA11yFallback { .. })` and a `SplitPane` drag handle; verify `engine.gestures_missing_a11y_fallback().is_empty()`, double-tap triggers its callback, and `active_drag_for_action` reports delta during active drag.

- [ ] **Step 2: Run tests to verify failure**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl --test wave11c_widgets -- core_widget_meta_covers_compound_widgets_and_auto_form mounted_app_dispatches_gesture_outcomes_and_keeps_ei08_fallbacks`
Expected: FAIL.

- [ ] **Step 3: Add `CORE_WIDGET_META`, complete `GestureArena` dispatch verification, and migrate workspace call sites**

Migrate all consumer call sites listed above (including `bindings/forma-uniffi/src/session.rs:19-22, 365, 372` and `crates/forma-cli/src/scaffold.rs:80-101`). Do **not** modify `crates/forma-runtime/src/ir.rs`, `forma-runtime-ts`, `forma-ax` Live/A2UI, or add `forma-cli` commands.

- [ ] **Step 4: Run full Wave 11C Exit Gate (macOS + Linux Podman + static & LOC gates)**

Run:
```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && \
cargo build -p forma-kernel --no-default-features && \
cargo build -p forma-design --no-default-features && \
cargo fmt --all --check && \
cargo clippy --workspace --all-targets --all-features -- -D warnings && \
cargo test --workspace && \
cargo run -q -p forma-cli -- arch-lint && \
! grep -rn "DefaultPack" crates/forma-rust-dsl/src/widgets/ && \
! grep -rn "fallback_resolved_tokens\|checkmark_item" crates/forma-rust-dsl/src/ && \
! (grep -rnE '"v"|"v "|"> "|">"|"\^"|"×"|"\.\.\."' crates/forma-rust-dsl/src/widgets/ | grep -vE ':[0-9]+:[[:space:]]*//') && \
test "$(ls crates/forma-rust-dsl/src/widgets/*.rs | wc -l | tr -d ' ')" -eq 17 && \
NON_TEST=$(awk 'FNR==1{skip=0} /^#\[cfg\(test\)\]/{skip=1} !skip{c++} END{print c}' crates/forma-rust-dsl/src/widgets/*.rs) && \
echo "widgets non-test LOC = $NON_TEST (target <= 5548)" && \
test "$NON_TEST" -le 5548
```
And Linux Podman gate:
```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && \
podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie env CARGO_BUILD_JOBS=1 cargo test --workspace -- --test-threads=2
```
Expected: ALL commands exit `0`; `arch-lint` passes (11 core crates, zero new ext deps, zero `forma-runtime -> forma-design`); `17` widget files (`16` + `auto_form.rs`); `NON_TEST <= 5548`.

- [ ] **Step 5: Commit**

```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign
git add -A bindings/forma-uniffi/src/session.rs crates/forma-rust-dsl crates/forma-cli/src/bench.rs crates/forma-cli/src/scaffold.rs examples/forma-acceptance-app examples/forma-shell-web-demo/examples/explorer examples/forma-workbench tests/parity
git commit -m "feat(rust-dsl,workspace): add CORE_WIDGET_META, wire GestureArena outcomes, and migrate DSL v2 call sites"
```

---

## Self-Review

1. **Spec & Review-Finding Coverage**: All 12 reviewer findings resolved against live `5ee9b12` — `bindings/forma-uniffi/src/session.rs` mechanical migration (Task 8); `ir_v2.rs` `bind_border_role` + `gesture_dispatch` + honest `layer.inset` scope (Tasks 1 & 3); exact live signatures for `EnvironmentScope::get`, `Modifier::agent_action` + `ModifierExt`, `IconRegistry::to_scene_item(..., None)`, `CORE_WIDGET_META` live `Role` variants, and `Gesture`/`GesturePhase`/`GestureOutcome` names (Tasks 2–8); real `ReactiveGraph::check_write_guard` (Tasks 1, 2, 7); single `View::Element(Element)` representation + keyed `ax_relations` resolution (Tasks 3, 7); single `MountedApp::mount` signature + ephemeral vs. persistent callbacks + `scaffold.rs:80-101` (Tasks 2, 3, 8); per-field `ComputeBridge` map + `confirm_phrase` + `Rc` `override_field` + barrier/channel deterministic test (Task 7); `adapt_paint_hook` + full `merge_part_style` signature + `shadow_level` + consistent `NON_TEST <= 5548` LOC target (Tasks 4, 6, 8); ASCII grep comment filter (Tasks 6, 8); `SKILL.md:7` update (Task 3); `CodeView` counter inside `forma-rust-dsl` (Task 6); no double-`Rc` on `ReactiveGraph` and `counter_demo.rs <= 16 LOC` scope clarified (Tasks 2, 3).
2. **Step Scan**: Every task follows failing test → run to fail → minimal edit with exact verified signatures → run to pass → commit. Zero vague placeholders or redundant function bodies.
3. **Type Consistency**: Every signature referenced across tasks matches the producing task verbatim (`check_write_guard`, `set_ax_relation`, `ax_relation`, `clear_gestures`, `command_id_of`, `root_command_id`, `dispatch_gesture_outcomes`, `env_get`, `check_signal_write`, `register_render_callback`, `clear_render_callbacks`, `register_persistent_callback`, `ModifierExt`, `adapt_paint_hook`, `merge_part_style`, `FormState::try_submit`, `FormController::try_submit`, `CORE_WIDGET_META`).
4. **Review Focus**: All 5 uncovered failure modes are pinned to explicit tests in Tasks 1, 3, 5, 6, and 7.
5. **Proportion**: Concise, decision-dense plan well below the combined length of `SPEC-V2-02/03/04` (2,421 lines).
