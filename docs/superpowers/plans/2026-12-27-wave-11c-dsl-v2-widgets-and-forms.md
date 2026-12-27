# Wave 11C — DSL v2, Compound Widgets, Four-Island Closure & Schema Forms Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver FormaUI v2 Wave 11C on top of `5ee9b12` with zero duplication against `main` (`7c88c3e`) and Waves 11A–11B: unify `forma-rust-dsl` onto a zero-`<'a>` DSL v2 core (`ViewContext`, `SignalHandle<T>`, `Binding<T>`, `Modifier`, `UiCommandExecutorV2`, `MountedApp`), replace all theme-fallback leaks and ASCII chrome placeholders with `Environment`/DTCG resolution and Wave 11A's 25 filled `IconId`s, consolidate `widgets/` (`26 → 16` files + `auto_form.rs` = `17`, non-test LOC `≤ 5,900`), close all four runtime islands (`overlay_stack`, `GestureArena`, persistent `VirtualWindowState`, persistent `IncrementalHighlighter`), unify `FormState` + `FormController` + 13-variant `AutoForm`, and fold in adjacent Wave 11B runtime/Android cleanups.

**Architecture:** Re-uses every Wave 11A (`forma-kernel::{env, command, table, accesskit}`, `forma-design::{color, icons, meta, schema, style, typography}`) and Wave 11B (`forma-runtime::{ir_schema, ir_v2, modifier, paint, state_store, resource, motion, input, host, present}`) foundation without altering `ir.rs` v1 or adding crates/dependencies. Pure data `View` + `Modifier` values emit `UiCommandV2` batches into `UiCommandExecutorV2`, host closures live strictly in `ViewContext` keyed by `CallbackId(u32)` / `CommandId(u64)`, widget state persists in `FrameEngine::state_store_mut()` keyed by generational `NodeId`, and `FormState` (L2 `no_std + alloc`) becomes the single headless core behind `FormController` (L3 reactive + `ComputePool` async) and `AutoForm`.

**Tech Stack:** Rust (workspace edition/rust-version), `forma-kernel` (`no_std + alloc`), `forma-design` (`no_std + alloc`, zero ext deps), `forma-layout`, `forma-runtime`, `forma-rust-dsl`, `forma-platform` (Android doc comment cleanup only).

**Spec:** `docs/adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md`, `docs/sdd/v2/IMPLEMENTATION-ROADMAP.md`, `docs/sdd/v2/SPEC-V2-02-MODIFIER-PIPELINE-AND-VIEW-DSL-V2.md`, `docs/sdd/v2/SPEC-V2-03-COMPOUND-WIDGETS-SLOTS-AND-DTCG.md`, `docs/sdd/v2/SPEC-V2-04-FORMS-MOTION-AND-ESCAPE-HATCHES.md`

---

## Global Constraints

- **11 core crates strictly locked (`ADR-018`)**: zero new crates under `crates/`; **zero `forma-runtime -> forma-design` dependency**; zero new external dependencies (`DEPENDENCY-REGISTRY.md` unchanged).
- **Safety & errors**: `unsafe_code = deny` (`#![forbid(unsafe_code)]` preserved on `forma-runtime` and `forma-rust-dsl`); zero `unwrap`/`expect` in library code (allowed only in `#[cfg(test)] mod tests`); unified `forma_kernel::FormaError`; `missing_docs = warn` clean (every public item carries `///` citing spec origin; `//` explains *why* only).
- **Flat Rust API**: `NodeId` is `Copy` generational handle; reactive handles (`SignalHandle<T>`, `MemoHandle<T>`, `Binding<T>`) are `Clone` and **not** `Copy` (`ADR-013`); zero `<'a>` borrowed lifetime parameters or borrowing iterators in public APIs.
- **Frame-loop invariants**: `MAX_REACTIVE_DEPTH=64`, `MAX_LAYOUT_PASSES=4`, `LAYOUT_HYSTERESIS_DP=4.0`; P1 diamond glitch-free single evaluation; P3 through frame end forbids Signal writes and node add/remove; interactive nodes carry `Role` + non-empty `AccessibleName` (`EI-08`); destructive actions block Enter/Space and require human confirmation / `HitlLedger` (`EI-07`).
- **Scope guard**: Leave `crates/forma-runtime/src/ir.rs` (v1) untouched (deleted in Wave 11D). Do **not** implement Wave 11D (`forma-runtime-ts`, `wasm32` IR v2, `bindings/forma-uniffi`) or Wave 11E (`forma-ax` Live/A2UI, `forma-cli` 12 commands, `recipes/`, Live Workbench). Minimal mechanical call-site updates in existing workspace consumers are allowed strictly to keep `cargo test --workspace` green.
- **Exit gate**:
  - `cargo build -p forma-kernel --no-default-features`
  - `cargo build -p forma-design --no-default-features`
  - `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint`
  - Linux Podman: `podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie env CARGO_BUILD_JOBS=1 cargo test --workspace -- --test-threads=2`
  - Theme & icon gates: `grep -rn "DefaultPack" crates/forma-rust-dsl/src/widgets/` returns 0 hits; `grep -rn "fallback_resolved_tokens" crates/forma-rust-dsl/src/` returns 0 hits; ASCII chrome placeholder grep returns 0 hits; `counter_demo.rs` view/setup `<= 15 LOC` + `1 LOC` mount (`<= 16 LOC` total logic); `widgets/` consolidated to `16` files + `auto_form.rs` = `17` files with non-test LOC `<= 5,900` (and `>= 40%` reduction vs. `9,248` non-test baseline or `10,894` total baseline).

---

## Live Baseline (`5ee9b12`) & Verified Spec Discrepancies

The draft SDDs were audited against `00dd255`. Re-auditing `5ee9b12` (after `main` `7c88c3e` + Waves 11A–11B) establishes these exact deltas so zero work is duplicated:

| Area | Draft SDD Claim (`00dd255`) | Live Code at `5ee9b12` (Verified) | Wave 11C Handling |
| --- | --- | --- | --- |
| `app.rs` / `mount.rs` | `MountedApp`/`TestApp` and portal/drag helpers missing | `crates/forma-rust-dsl/src/app.rs` (428 LOC: `MountedApp`, `TestApp`) and `mount.rs:56,92,100` (`sync_overlays`, `sync_mounted`, `active_drag_for_action`) already exist on IR v1 | Reconcile in place onto `ViewContext` + `UiCommandExecutorV2` (Task 3); keep `TestApp`, `sync_overlays`, `sync_mounted`, `active_drag_for_action` |
| `DefaultPack` in `widgets/` | 53–54 direct `DefaultPack.tokens()` calls in `widgets/` | `0` direct calls in `widgets/`, **16 indirect calls** to `crate::view::fallback_resolved_tokens()` (which wraps `DefaultPack.tokens()` at `view.rs:32-34`) across 9 files (`media_input.rs:100`, `display.rs:28,154,300`, `charts.rs:145,312,444`, `responsive.rs:285`, `data.rs:422`, `navigation.rs:53,468`, `input.rs:86`, `input_advanced.rs:52`, `charts_extra.rs:114,253,481`) + `responsive.rs:3` doc comment; **19 total `DefaultPack` hits** in `forma-rust-dsl/src/` (`primitives.rs`: 4, `mount.rs`: 3 prod + 1 test, `view.rs`: 5 prod + 1 test, `widgets/responsive.rs:3`) | Remove all 16 `fallback_resolved_tokens()` callers, delete `fallback_resolved_tokens()` and `DefaultPack` imports from production code in `view.rs`, `primitives.rs`, `mount.rs`, and `widgets/` (Tasks 3, 5, 6) |
| `widgets/` file & LOC count | 25 files, 9,878 total LOC (`SPEC-V2-03`) | **26 files** (includes `responsive.rs`, 534 LOC), **10,894 total LOC / 9,248 non-test LOC** (`text_code.rs` is 635 LOC, `markdown.rs` is 494 LOC) | Consolidate `26 → 16` files (folding slimmed `responsive.rs` into `layout.rs`) + `auto_form.rs` = **17 files**, targeting `≤ 5,900` total LOC (`≥ 44%` reduction vs. `10,894`) |
| ASCII placeholders & `checkmark_item` | Listed across 7 files | **12 code sites across 9 files**: `mobile_layout.rs:222` (`">"`), `layout.rs:193` (`"v"`/`">"`), `feedback.rs:154,257` (`"×"`), `sheets.rs:90,226` (`"×"`), `overlay.rs:70` (`"v"`), `data.rs:113,115` (`"v "`/`"> "`), `bars.rs:146` (`"..."`), `calendar.rs:127` (`">"`), `forms.rs:399` (`"^"`/`"v"`). Duplicate `checkmark_item` in `widgets/mod.rs:9` called by `data.rs:427` & `navigation.rs:473` | Replace all with `IconId::{ChevronRight, ChevronDown, ChevronUp, Close, MoreHorizontal, Check}` and delete `checkmark_item` (Tasks 5, 6) |
| Overlay wiring | 0 callers | `overlay.rs:85,176,253,312` already wire `Select`, `ModalDialog`, `Popover`, `Tooltip` via `.overlay(...)`; `ConfirmPopover`, `CommandPalette`, `Drawer`, `BottomSheet`, `ToastStack` are still inline; `ModalDialog::open_on` (`overlay.rs:197`) remains | Wire remaining 5 overlays to `OverlaySpec` / `OverlayCommand::Open` and delete `ModalDialog::open_on` (Task 5) |
| `CodeView` highlighter & `LogViewer` scroll | Inline rebuilds | `text_code.rs:283` already exposes `to_element_with_cache(&mut IncrementalHighlighter)` (still bypassed by `to_element()` at `L275`); `log_viewer.rs:186` still constructs fresh `VirtualWindowState::new(...)` per call without spacer nodes or `"Jump to latest"` | Store both in `FrameEngine::state_store_mut()` keyed by `NodeId` (Task 6) |
| `PartStyle.shadow` | `Option<ShadowToken>` (`SPEC-V2-03` §4.3) | Live `crates/forma-design/src/style.rs:278` uses `Option<ShadowLevel>` (`dlp::ShadowLevel`; `ShadowToken` does not exist) | Use live `ShadowLevel` everywhere in `PartOverride` and widgets (Task 4) |
| `FormState` vs `FormController` | `SPEC-V2-04` introduces `FormController` independently | `main` added `crates/forma-design/src/state/form.rs` (252 LOC, **0 external callers** across repo) alongside Wave 11A `crates/forma-design/src/schema.rs` (1,158 LOC, all 13 `FieldKind` variants + `export_json_schema`) | Upgrade `state/form.rs` in place to hold `FormSchema`-backed sync state (`dirty`/`touched`/`errors`/`EI-07`) and delete string-only `FieldRule` duplicate; `FormController` in `forma-rust-dsl/src/form.rs` wraps `FormState` + reactive handles + `ComputeBridge` async validation (Task 7) |
| `FrameEngine` `AxRelation` & `last_scene` & `reduced_motion` | Assumed present | `AccessibilityTree::{set_relation, relation}` exist (`accesskit.rs:485,509`), **not** forwarded on `FrameEngine`; `engine.rs:1339,1346` (`set_backend`, `on_backend_resize`) do **not** clear `self.last_scene` / `self.last_scene_root`; `engine.rs:1561,1575` (`set_adaptive_environment`, `apply_environment_signal`) call `self.motion.clear_active()` when `reduced` is true, **never** calling `self.motion.set_reduced_motion(self.visual.adaptive_env.reduced_motion)` | Fix all three in Task 1 |
| `UiCommandExecutorV2` reverse lookup | Needed by reconciliation | `ir_v2.rs:2274` exposes `node_id(cmd_id)` and maintains `node_to_id: NodeTable<CommandNodeId>` (`L2230`), but lacks `command_id_of(node)` and `root_command_id()` | Add both read-only getters in Task 1 |
| `android/{damage,surface}.rs` doc comments | Stale `present_damaged` | `damage.rs:6` and `surface.rs:5` cite deleted `PresentTarget::present_damaged` (`present.rs:75` uses `present_frame`; `android/surface.rs:135` uses `present_rows`) | Fix doc comments in Task 1 |
| **Deferred (out-of-scope)** | `BitmapGlyph<'a>` & `geometry.rs:_scale` | `crates/forma-render/src/embedded/font.rs:230` (`BitmapGlyph<'a>`) requires a `forma-render` breaking API change / ADR; `crates/forma-runtime/src/geometry.rs:98` (`_scale` ignored) requires P5/renderer transform scaling | Explicitly deferred to render wave; untouched in Wave 11C |

---

## Review Focus

Five input classes / failure modes the specs imply that no naive task test covers — each is pinned to a test inside its owning task:

1. **Toggling `reduced_motion` `true → false` and swapping/resizing backend**: subsequent spatial transitions must re-enable after `reduced_motion` turns back `false`, and `last_recorded_scene()` must return `None` immediately after `set_backend` / `on_backend_resize` (pinned in **Task 1**).
2. **Stale callback / command dispatch & signal-reset prevention across reactive rebuilds**: rebuilding `counter_app` when `count` changes must never reset `count` to `0`, and unmounting/re-rendering must drop stale `CallbackId` entries without firing freed handlers or allocating duplicate listeners (pinned in **Task 3**).
3. **Overlay dismissal & `RangeSlider` crossover clamping under `PointerPrecision::Coarse`**: clicking outside `Drawer`/`BottomSheet`/`CommandPalette` must swallow the click without hitting underlying buttons, `Esc` must restore pre-open focus, and dragging `RangeSlider` low handle past high handle must clamp to `min_gap` without crossover (pinned in **Tasks 5 & 6**).
4. **Uncontrolled FSM eviction on unmount & `CodeView` edit-line cache preservation**: unmounting `Tabs`/`LogViewer`/`CodeView` must drop their `NodeStateStore` entries (`state_store_entries` returns to `0`), and editing line 250 of a 500-line `CodeView` must reuse the cached `IncrementalHighlighter` via `update_line` without re-calling `set_document` (pinned in **Task 6**).
5. **Async form validation race, `EI-07` destructive submit, & `FieldKind::Array` bounds**: delivering epoch-1 async validation after epoch-2 mutation must drop epoch-1 (`dropped_stale == 1`) and clear `AxStates::BUSY` only when epoch-2 settles; submitting a `Destructive` form with `Key::Enter` or `InputSource::Agent` must fail; `push_array_item` / `remove_array_item` must enforce `min_items`/`max_items` and update `AxRelation::ErrorMessage` (pinned in **Task 7**).

---

## File Map

| Action | File | Responsibility |
| --- | --- | --- |
| Modify | `crates/forma-runtime/src/engine.rs` | Clear `last_scene`/`last_scene_root` in `set_backend` & `on_backend_resize`; sync `self.motion.set_reduced_motion(...)` in `set_adaptive_environment` & `apply_environment_signal`; expose `set_ax_relation` / `ax_relation` |
| Modify | `crates/forma-runtime/src/ir_v2.rs` | Add `UiCommandExecutorV2::command_id_of` and `root_command_id` |
| Modify | `crates/forma-platform/src/android/damage.rs`, `crates/forma-platform/src/android/surface.rs` | Update stale `PresentTarget::present_damaged` doc comments to `present_frame` / `present_rows` |
| Create | `crates/forma-rust-dsl/src/context.rs` | Zero-`<'a>` `ViewContext`, `SignalHandle<T>`, `Binding<T>`, `MemoHandle<T>`, `CallbackId` dispatch map, `AgentActionSpec` list, `EnvironmentScope` access |
| Delete | `crates/forma-rust-dsl/src/scope.rs` | Replaced by `context.rs` |
| Modify | `crates/forma-rust-dsl/src/view.rs` | Slim `View` v2 (`Container`, `Text`, `Button`, `Input`, `Toggle`, `Overlay`), free constructors (`column`, `row`, `stack`, `scroll`, `text`, `title`, `caption`, `button`, `input`, `checkbox`, `radio`, `IntoViews`), `Modifier`-based structs, `CustomPaint` re-export, delete `fallback_resolved_tokens()` & `DefaultPack` imports |
| Modify | `crates/forma-rust-dsl/src/mount.rs` | Reconcile `View` v2 onto `UiCommandExecutorV2` (`FUIC` v2 / `fold_modifiers`), preserve `sync_overlays`, `sync_mounted`, `active_drag_for_action`, forward `CustomPaint::Dynamic` & `GestureBinding` & `AxRelation`, remove `DefaultPack` & `mount_with_style`/`update_with_style` split |
| Modify | `crates/forma-rust-dsl/src/app.rs` | Unify `MountedApp::mount(engine, cx, build)` (zero-boilerplate reactive setup-once closure), integrate `GestureArena` outcome draining + `CallbackId` dispatch, preserve `TestApp` |
| Modify | `crates/forma-rust-dsl/src/primitives.rs` | Remove 4 `DefaultPack.tokens()` calls; compose `Modifier` / semantic `ColorRole` / `BorderSpec::role` |
| Modify | `crates/forma-rust-dsl/examples/counter_demo.rs` | Rewrite to `<= 16 LOC` view/setup + mount (no signal-reset bug) |
| Modify | `crates/forma-rust-dsl/src/lib.rs` | Export DSL v2 symbols (`ViewContext`, `SignalHandle`, `MemoHandle`, `Binding`, `Modifier`, `ViewModifier`, `CustomPaint`, `Controllable`, `Slot`, `PartOverride`, `CompoundWidget`, `PortalSpec`, `Icon`, `FormController`, `FieldBinding`, `FormMeta`, `FieldValidation`, `AutoForm`, free constructors, `CORE_WIDGET_META`) |
| Modify | `crates/forma-rust-dsl/src/widgets/mod.rs` | Add `Controllable<T>`, `Slot`, `PartOverride`, `CompoundWidget`, `PortalSpec`, `PaintHook`, `Icon` widget, `CORE_WIDGET_META`; delete `checkmark_item`; re-export consolidated 17 modules |
| Consolidate (Modify) | `crates/forma-rust-dsl/src/widgets/display.rs` | Absorbs `display_extra.rs`; `BadgeTone::color_roles`, `Pill`, compound `Card`, `Icon`-backed `EmptyState`/`Avatar` |
| Consolidate (Modify) | `crates/forma-rust-dsl/src/widgets/menus.rs` | Absorbs `command_palette.rs`; `CommandPalette` wired to `OverlayKind::Modal` |
| Consolidate (Modify) | `crates/forma-rust-dsl/src/widgets/overlay.rs` | Absorbs `sheets.rs`; compound `Select` & `ModalDialog`, portal `ConfirmPopover`/`Drawer`/`BottomSheet`; deletes `ModalDialog::open_on` |
| Modify | `crates/forma-rust-dsl/src/widgets/feedback.rs` | `IconId::Close`, `ToastStack` wired to `OverlayKind::Toast` |
| Modify | `crates/forma-rust-dsl/src/widgets/navigation.rs` | Compound `Tabs`, `Controllable<usize>`, `IconId::Check` |
| Consolidate (Modify) | `crates/forma-rust-dsl/src/widgets/layout.rs` | Absorbs slimmed `responsive.rs`; compound `Accordion`, `GestureArena`-wired `SplitPane`, `IconId::{ChevronDown, ChevronRight}` |
| Modify | `crates/forma-rust-dsl/src/widgets/bars.rs` | `IconId::MoreHorizontal`, semantic roles |
| Consolidate (Modify) | `crates/forma-rust-dsl/src/widgets/pickers.rs` | Absorbs `calendar.rs`; `IconId::ChevronRight`, shared `DragTrack` for `RangeSlider` |
| Consolidate (Modify) | `crates/forma-rust-dsl/src/widgets/charts.rs` | Absorbs `charts_extra.rs`; `ChartFrame` + `CustomPaint::Dynamic` |
| Consolidate (Modify) | `crates/forma-rust-dsl/src/widgets/input.rs` | Absorbs `input_advanced.rs` & `media_input.rs`; shared `DragTrack` via `GestureArena` for `Slider`/`SeekBar`, `Controllable<f64>`, `CustomPaint::Dynamic` |
| Modify | `crates/forma-rust-dsl/src/widgets/forms.rs` | `FormField` (`AxRelation::ErrorMessage`/`DescribedBy`), `IconId::{ChevronUp, ChevronDown}`, `Controllable<T>` |
| Modify | `crates/forma-rust-dsl/src/widgets/data.rs` | Compound `DataTable`, shared persistent `VirtualList` kernel in `NodeStateStore`, `IconId::{Check, ChevronDown, ChevronRight}` |
| Modify | `crates/forma-rust-dsl/src/widgets/log_viewer.rs` | Reuses `VirtualList` kernel with persistent `VirtualWindowState` (`BottomSticky`, spacers, `"Jump to latest"`) |
| Consolidate (Modify) | `crates/forma-rust-dsl/src/widgets/text_code.rs` | Absorbs `markdown.rs` (preserving inline spans); persists `IncrementalHighlighter` in `NodeStateStore` |
| Create (Consolidate) | `crates/forma-rust-dsl/src/widgets/mobile.rs` | Absorbs `mobile_layout.rs` & `mobile_nav.rs`; `IconId::ChevronRight`, `BadgeTone::color_roles` |
| Delete (Merged) | `display_extra.rs`, `command_palette.rs`, `sheets.rs`, `responsive.rs`, `calendar.rs`, `charts_extra.rs`, `input_advanced.rs`, `media_input.rs`, `markdown.rs`, `mobile_layout.rs`, `mobile_nav.rs` | All 11 files merged into the 16 consolidated widget modules |
| Modify | `crates/forma-design/src/state/form.rs` | Upgrade `FormState` in place to operate on `FormSchema`/`FormValue`/`SyncRule`/`CrossFieldRule`/`ActionIntent` (`no_std + alloc`); delete duplicate string-only `FieldRule` |
| Create | `crates/forma-rust-dsl/src/form.rs` | `FormController`, `FieldBinding`, `FormMeta`, `FieldValidation`, `AsyncFieldValidator`, `ComputePool`/`ComputeBridge` async validation, `EI-07` confirm guard |
| Create | `crates/forma-rust-dsl/src/widgets/auto_form.rs` | `AutoForm` rendering all 13 `FieldKind` variants with `AxStates::{REQUIRED, INVALID, BUSY}`, `AxRelation::ErrorMessage`, `AxRelation::DescribedBy`, `EI-07` submit blocking, `override_field` |
| Modify (hygiene only) | `crates/forma-rust-dsl/examples/*.rs`, `crates/forma-rust-dsl/tests/spec03_widgets.rs`, `crates/forma-cli/src/{bench,scaffold}.rs`, `examples/forma-acceptance-app/**`, `examples/forma-shell-web-demo/examples/explorer/**`, `examples/forma-workbench/**`, `tests/parity/**` | Mechanical call-site updates to keep `cargo test --workspace` green (no Wave 11D/11E features) |

---

### Task 1: Adjacent Wave 11B Cleanups + `FrameEngine` `AxRelation` & `UiCommandExecutorV2` Seams

**Files:**
- Modify: `crates/forma-runtime/src/engine.rs:1265-1275`, `1338-1352`, `1560-1595`
- Modify: `crates/forma-runtime/src/ir_v2.rs:2270-2285`
- Modify: `crates/forma-platform/src/android/damage.rs:1-10`
- Modify: `crates/forma-platform/src/android/surface.rs:1-10`
- Test: inline `#[cfg(test)] mod tests` in `engine.rs` (or `crates/forma-runtime/src/engine_tests.rs`) and `ir_v2.rs`

**Interfaces:**
- Consumes: `forma_kernel::{AxRelation, NodeId, FormaError}`, `AccessibilityTree::{set_relation, relation}` (`crates/forma-kernel/src/accesskit.rs:485,509`), `TransitionRuntime::set_reduced_motion` (`crates/forma-runtime/src/motion.rs:651`), `NodeTable::get` (`node_to_id` at `ir_v2.rs:2230`)
- Produces:
  - `FrameEngine::set_ax_relation(&mut self, node: NodeId, rel: AxRelation, target: Option<NodeId>) -> Result<(), FormaError>`
  - `FrameEngine::ax_relation(&self, node: NodeId, rel: AxRelation) -> Option<NodeId>`
  - `UiCommandExecutorV2::command_id_of(&self, node: NodeId) -> Option<CommandNodeId>`
  - `UiCommandExecutorV2::root_command_id(&self) -> Option<CommandNodeId>`

- [ ] **Step 1: Write failing tests for stale `last_scene`, `reduced_motion` toggle `true → false`, `AxRelation` forwarding, and `UiCommandExecutorV2` reverse lookup**

In `crates/forma-runtime/src/engine_tests.rs`:
- `set_backend_and_resize_clear_last_recorded_scene`: tick a tree to populate `last_recorded_scene().is_some()`, call `engine.on_backend_resize(320, 240)` and assert `engine.last_recorded_scene().is_none()`; tick again, call `engine.set_backend(Box::new(NullBackend::default()))`, and assert `engine.last_recorded_scene().is_none()`.
- `reduced_motion_toggle_true_then_false_resyncs_transition_runtime`: start an enter transition, enable `reduced_motion = true` via `set_adaptive_environment` (assert active transitions cleared and a new spatial transition snaps immediately), then switch `reduced_motion = false` via `apply_environment_signal(EnvironmentSignal::ReducedMotionChanged(false))` and assert a newly started spatial transition reports `motion_active() == true`.
- `frame_engine_forwards_ax_relation_set_and_get`: register `input` and `err` nodes, call `engine.set_ax_relation(input, AxRelation::ErrorMessage, Some(err)).unwrap()`, assert `engine.ax_relation(input, AxRelation::ErrorMessage) == Some(err)`, clear with `None`, assert `None`.

In `crates/forma-runtime/src/ir_v2.rs` `mod tests`:
- `executor_v2_exposes_command_id_of_and_root_command_id`: apply `CreateNode { id: CommandNodeId(7), .. }` + `Commit { root: CommandNodeId(7) }`, assert `exec.root_command_id() == Some(CommandNodeId(7))` and `exec.command_id_of(exec.node_id(CommandNodeId(7)).unwrap()) == Some(CommandNodeId(7))`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-runtime -- set_backend_and_resize_clear_last_recorded_scene reduced_motion_toggle_true_then_false_resyncs_transition_runtime frame_engine_forwards_ax_relation_set_and_get executor_v2_exposes_command_id_of_and_root_command_id`
Expected: FAIL (missing methods `set_ax_relation`, `ax_relation`, `command_id_of`, `root_command_id`, and assertion failures on `last_recorded_scene` / `motion_active`).

- [ ] **Step 3: Implement minimal edits**

1. `crates/forma-runtime/src/engine.rs`:
   - In `set_backend` (`L1339`) and `on_backend_resize` (`L1346`): clear `self.last_scene = None; self.last_scene_root = None;` alongside `self.has_valid_scene = false;`.
   - In `set_adaptive_environment` (`L1561`) and `apply_environment_signal` (`L1575`): unconditionally call `self.motion.set_reduced_motion(self.visual.adaptive_env.reduced_motion);` right after `self.visual.*` returns (keep `if reduced { self.motion.clear_active(); self.scene.mark_geometry_dirty(); }`).
   - Near `set_ax_states` (`L1267`): add `set_ax_relation` and `ax_relation` delegating to `self.ax.set_relation` / `self.ax.relation`.
2. `crates/forma-runtime/src/ir_v2.rs`:
   - Near `node_id` (`L2274`): add `pub fn command_id_of(&self, node: NodeId) -> Option<CommandNodeId>` reading `self.node_to_id.get(node).copied()`, and `pub const fn root_command_id(&self) -> Option<CommandNodeId>` returning `self.last_root`.
3. `crates/forma-platform/src/android/damage.rs:6` and `crates/forma-platform/src/android/surface.rs:5`:
   - Replace stale `PresentTarget::present_damaged` / `present_damaged()` doc references with `PresentTarget::present_frame` (`present_rows` on the internal Android blit path).

- [ ] **Step 4: Run tests to verify pass**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-runtime -- set_backend_and_resize_clear_last_recorded_scene reduced_motion_toggle_true_then_false_resyncs_transition_runtime frame_engine_forwards_ax_relation_set_and_get executor_v2_exposes_command_id_of_and_root_command_id && cargo check -p forma-platform`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign
git add crates/forma-runtime/src/engine.rs crates/forma-runtime/src/engine_tests.rs crates/forma-runtime/src/ir_v2.rs crates/forma-platform/src/android/damage.rs crates/forma-platform/src/android/surface.rs
git commit -m "fix(runtime,platform): sync reduced_motion, clear stale last_scene, expose AxRelation/IRv2 getters, and fix Android docs"
```

---

### Task 2: Zero-`<'a>` DSL v2 Reactive & Callback Context (`context.rs`)

**Files:**
- Create: `crates/forma-rust-dsl/src/context.rs`
- Modify: `crates/forma-rust-dsl/src/lib.rs` (add `pub mod context;` and re-export new symbols alongside existing exports until Task 3 swaps `scope.rs`)
- Test: `#[cfg(test)] mod tests` in `crates/forma-rust-dsl/src/context.rs`

**Interfaces:**
- Consumes: `forma_kernel::{CommandId, Effect, EnvironmentScope, FormaError, Memo, Owner, ReactiveContext, ReactiveGraph, RiskTier, Signal}`, `forma_runtime::{CallbackEvent, CallbackId}`
- Produces:
  - `pub struct ViewContext` (`Clone`, `'static`, zero `<'a>`)
    - `pub fn new(graph: ReactiveGraph) -> Self`
    - `pub fn graph(&self) -> ReactiveGraph` (clones underlying `Rc<ReactiveGraph>` or exposes internal accessor `pub(crate) fn reactive_graph(&self) -> &ReactiveGraph`)
    - `pub fn env(&self) -> EnvironmentScope`
    - `pub fn signal<T: PartialEq + Clone + 'static>(&self, initial: T) -> Result<SignalHandle<T>, FormaError>`
    - `pub fn memo<T: PartialEq + Clone + 'static>(&self, compute: impl FnMut() -> Result<T, FormaError> + 'static) -> Result<MemoHandle<T>, FormaError>`
    - `pub fn effect(&self, run: impl FnMut() -> Result<(), FormaError> + 'static) -> Result<Effect, FormaError>`
    - `pub fn register_callback(&self, handler: impl FnMut() + 'static) -> CallbackId`
    - `pub fn invoke_callback(&self, id: CallbackId) -> bool`
    - `pub fn clear_callbacks(&self)`
    - `pub fn on_command(&self, id: CommandId, handler: impl FnMut() + 'static)`
    - `pub fn invoke_command(&self, id: CommandId) -> bool`
    - `pub fn register_agent_action(&self, name: impl Into<String>, risk: RiskTier, description: impl Into<String>, handler: impl FnMut() + 'static) -> CommandId`
    - `pub fn take_last_error(&self) -> Option<FormaError>`
    - `pub(crate) fn set_p3_guard(&self, active: bool)`
    - `pub(crate) fn check_signal_write(&self) -> Result<(), FormaError>` (returns `Err(FormaError::InvalidOperation { .. })` when P3–P7 guard is active)
    - `pub fn flush(&self) -> Result<(), FormaError>`
    - `pub fn dispose(self) -> Result<(), FormaError>`
  - `pub struct SignalHandle<T>` (`Clone`, **NOT** `Copy` per `ADR-013`)
    - `pub fn get(&self) -> Result<T, FormaError>`
    - `pub fn try_set(&self, value: T) -> Result<bool, FormaError>`
    - `pub fn set(&self, value: T)` (records any `FormaError` on context's `last_error` cell — zero `unwrap`/`expect`)
    - `pub fn update(&self, f: impl FnOnce(&mut T)) -> Result<bool, FormaError>`
  - `pub type Binding<T> = SignalHandle<T>;`
  - `pub struct MemoHandle<T>` (`Clone`, **NOT** `Copy`)
    - `pub fn get(&self) -> Result<T, FormaError>`

- [ ] **Step 1: Write failing tests in `crates/forma-rust-dsl/src/context.rs`**

- `view_context_signal_memo_effect_glitch_free_and_non_copy`:
  - Assert `SignalHandle<u32>` and `MemoHandle<u32>` satisfy `Clone` + `'static` (and verify zero lifetime parameters on `ViewContext`, `SignalHandle<T>`, `MemoHandle<T>`).
  - Verify diamond memo updates once per `flush()`, `try_set` equal value returns `Ok(false)`, `set` on a disposed context records `Some(FormaError::Disposed)` via `take_last_error()` without panicking.
- `view_context_callbacks_commands_and_env_scope_round_trip`:
  - Register a callback -> `invoke_callback(id)` returns `true` and increments counter; `clear_callbacks()` -> `invoke_callback(id)` returns `false`.
  - Register an agent action -> returns deterministic `CommandId::from_name(name)` -> `invoke_command(id)` fires handler.
  - Provide `ENV_DENSITY` on `cx.env()` and verify `cx.env().get(&ENV_DENSITY)` reads the provided value.
- `view_context_dispose_invalidates_signals`:
  - Create signal before `dispose()`, call `cx.dispose().unwrap()`, assert `signal.get()` returns `Err(FormaError::Disposed)`.

- [ ] **Step 2: Run test to verify failure**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl -- context::tests`
Expected: FAIL (module `context` does not exist).

- [ ] **Step 3: Implement `crates/forma-rust-dsl/src/context.rs` and wire `pub mod context;` in `lib.rs`**

Internally wrap `Rc<ViewContextInner>` holding `graph: ReactiveGraph` (`#[derive(Clone, Default)]` at `crates/forma-kernel/src/reactive.rs:569`), `owner: Owner`, `ctx: ReactiveContext`, `callbacks: RefCell<BTreeMap<CallbackId, Rc<RefCell<dyn FnMut()>>>>`, `commands: RefCell<BTreeMap<CommandId, Rc<RefCell<dyn FnMut()>>>>`, `next_callback_id: Cell<u32>`, `last_error: RefCell<Option<FormaError>>`, `agent_actions: RefCell<Vec<AgentActionRecord>>`. Never expose borrowed references or `Ref<'a, _>`. In `SignalHandle<T>::set`, route any `Err(err)` into `last_error` so library code has zero panics.

- [ ] **Step 4: Run tests to verify pass**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl -- context::tests`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign
git add crates/forma-rust-dsl/src/context.rs crates/forma-rust-dsl/src/lib.rs
git commit -m "feat(rust-dsl): add zero-lifetime ViewContext, SignalHandle, Binding alias, and CallbackId registry"
```

---

### Task 3: Unified DSL v2 `View` / `Modifier` / `UiCommandExecutorV2` / `MountedApp` & `counter_demo.rs` (`≤ 16 LOC`)

**Files:**
- Delete: `crates/forma-rust-dsl/src/scope.rs`
- Modify: `crates/forma-rust-dsl/src/view.rs`
- Modify: `crates/forma-rust-dsl/src/mount.rs`
- Modify: `crates/forma-rust-dsl/src/app.rs`
- Modify: `crates/forma-rust-dsl/src/primitives.rs` (remove all 4 `DefaultPack.tokens()` calls at `L198,353,652,759`; emit semantic `ColorRole`/`BorderSpec::role`/`Modifier`)
- Modify: `crates/forma-rust-dsl/src/lib.rs` (replace `scope::*` exports with `context::*`, re-export `Modifier`, `ModifierOp`, `ViewModifier`, `CustomPaint`, `CallbackEvent`, `CallbackId`, free constructors)
- Modify: `crates/forma-rust-dsl/examples/counter_demo.rs`
- Test: inline tests in `view.rs`, `mount.rs`, `app.rs`

**Interfaces:**
- Consumes: `ViewContext`, `SignalHandle<T>`, `Binding<T>`, `MemoHandle<T>` (Task 2); `UiCommandExecutorV2`, `UiCommandV2`, `ModifierMode`, `OverlayCommand`, `DragCommand`, `NodeKindV2`, `command_id_of`, `root_command_id` (Task 1 & Wave 11B); `Modifier`, `ModifierOp`, `ViewModifier`, `CallbackEvent`, `CallbackId`, `BorderSpec`, `ColorSpecV2`, `CustomPaint` (Wave 11B); `FrameEngine::set_ax_relation` (Task 1)
- Produces:
  - Free constructors in `view.rs`: `column`, `row`, `stack`, `scroll`, `text`, `title`, `caption`, `button`, `input`, `checkbox`, `radio`, and `pub trait IntoViews` (accepting arrays, `Vec<View>`, single `View`, tuples)
  - `Modifier` extension trait or builder helpers in `view.rs` / `prelude`: `.on_click(&cx, cb)`, `.on_input(&cx, cb)`, `.agent_action(name, risk, desc)` returning `Modifier` (attaching `CallbackId` / `CommandId` into `ViewContext` while keeping `Modifier` pure data)
  - `Element` retains `pub modifier: Modifier`, `pub overlay: Option<OverlaySpec>`, `pub custom_paint: Option<CustomPaint>`, `pub ax_relations: Vec<(AxRelation, String)>`, `border_role(width, ColorRole)` (no literal `DefaultPack` lookups in `Input`/`Checkbox`/`Radio`/`TextKind`)
  - `mount.rs`: unified `mount`, `update`, `unmount`, `sync_overlays`, `sync_mounted`, `active_drag_for_action` driven by `UiCommandExecutorV2` (deletes `mount_with_style` / `update_with_style` split and `DefaultPack` calls at `mount.rs:721,1235,1332`; resolves `SurfaceRole` materials using `ENV_RESOLVED_TOKENS` / active `StylePackage` passed via `EnvironmentScope` or `FrameEngine::set_resolved_tokens`)
  - `MountedApp::mount(engine: FrameEngine, cx: ViewContext, build: impl Fn(&ViewContext) -> Result<View, FormaError> + 'static) -> Result<Self, FormaError>` (also supports setup-once closure `counter_app(cx)` returning `impl Fn() -> Result<View, FormaError>`, reconciling `main`'s `MountedApp` with `SPEC-V2-02` §4.1 while preserving `TestApp`)
  - `counter_demo.rs`: `<= 15 LOC` view/setup + `1 LOC` mount (`<= 16 LOC` total core app code, zero signal-reset bug)

- [ ] **Step 1: Write failing tests**

1. `crates/forma-rust-dsl/src/app.rs` `mod tests`:
   - `counter_dsl_v2_increments_without_signal_reset_or_node_replacement` (`SPEC-V2-02-AC1` + Review Focus #2): mount `counter_app(cx)` via `MountedApp::mount`, record button `NodeId`, click `"Increment"` twice; assert displayed text becomes `"Count: 1"` then `"Count: 2"`, button `NodeId` stays identical across ticks, and stale `CallbackId`s from prior render are cleared (exactly 1 active listener per button).
   - `test_app_supports_press_key_and_type_text`: keep existing `TestApp` contract green on v2 `MountedApp`.
2. `crates/forma-rust-dsl/src/mount.rs` `mod tests`:
   - `modifier_padding_background_order_and_single_node_allocation` (`SPEC-V2-02-AC3`): verify `.padding(16.0).background(Accent)` vs `.background(Accent).padding(16.0)` emit distinct ordered `PaintLayer`s through `UiCommandExecutorV2` and allocate exactly `1` `NodeId` per node.
   - `destructive_shortcut_and_agent_action_blocked` (`SPEC-V2-02-AC9`): verify `ActionIntent::Destructive` + `Key::Enter` increments `blocked_actions` without invoking callback.
   - `mount_preserves_border_role_without_default_pack`: change `engine.set_resolved_tokens(...)` and assert `engine.border(node)` reflects the new `ColorRole::Border`.
3. `crates/forma-rust-dsl/src/view.rs` `mod tests`:
   - `public_dsl_api_has_zero_borrowed_lifetimes_and_non_copy_handles` (`SPEC-V2-02-AC2`): type-level check confirming `View`, `Modifier`, `ViewContext`, `SignalHandle<u32>`, `MemoHandle<u32>`, `MountedApp` are `'static`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl -- counter_dsl_v2_increments_without_signal_reset_or_node_replacement modifier_padding_background_order_and_single_node_allocation destructive_shortcut_and_agent_action_blocked`
Expected: FAIL (missing `MountedApp::mount`, free constructors, `UiCommandExecutorV2` path).

- [ ] **Step 3: Implement `view.rs`, `mount.rs`, `app.rs`, `primitives.rs`, delete `scope.rs`, rewrite `counter_demo.rs`**

- Delete `crates/forma-rust-dsl/src/scope.rs`.
- In `view.rs`: keep `OverlaySpec`, `border_role`, `CustomPaint` (re-export from `forma_runtime`), add `modifier: Modifier`, slim duplicated fields on `Element`/`Button`/`Input`/`Checkbox`/`Radio` into `Modifier` ops, add free constructors + `IntoViews`, and delete `DefaultPack` calls inside `TextKind::style`/`Input`/`Checkbox`/`Radio` (defer resolution to `mount.rs` / `UiCommandExecutorV2`). Keep `pub(crate) fn fallback_resolved_tokens()` in place strictly until Task 6 deletes its final widget callers and removes it entirely.
- In `mount.rs`: compile `View` diffs into `Vec<UiCommandV2>` executed through `UiCommandExecutorV2::apply_batch` (reusing `command_id_of` from Task 1 for keyed reconciliation and `sync_overlays` stale-overlay pruning). Forward `CustomPaint::Dynamic` via `register_custom_paint_callback`, forward `ModifierOp::BindCallback` / `Command` / `Shortcut` / `Gesture` / `Drag`. Preserve `sync_overlays`, `sync_mounted`, and `active_drag_for_action`. Delete `mount_with_style`, `update_with_style`, and `DefaultPack` imports in production code.
- In `app.rs`: unify `MountedApp::mount(engine, cx, build)` to execute `cx.flush()` in P1, re-render inside `tick()`, invoke callbacks/commands strictly in P0/P1, toggle `cx.set_p3_guard(true)` across P3–P7 (and back to `false` on return, including error paths), clear superseded render callbacks via `cx.clear_callbacks()` before re-registering (preventing stale/duplicate listeners), and drain `engine.drain_gesture_outcomes()`. Keep `TestApp` working cleanly over the unified `MountedApp`.
- In `primitives.rs`: drop all 4 `DefaultPack.tokens()` calls (`L198,353,652,759`); emit semantic `ColorRole`/`BorderSpec::role`/`SurfaceRole` ops instead.
- In `examples/counter_demo.rs`: implement setup-once `counter_app(cx)` (`<= 15 LOC` + `1 LOC` `MountedApp::mount`), zero manual layout hit-test boilerplate, zero duplicate view rebuild.

- [ ] **Step 4: Run tests to verify pass**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl --lib && cargo run -p forma-rust-dsl --example counter_demo`
Expected: PASS; `counter_demo` prints incremented count `1` and writes `target/rust-dsl-demo/counter.png`.

*(Note: workspace consumers of removed `Scope`/`mount_with_style` are migrated cleanly in Task 8; run `forma-rust-dsl` unit tests + `counter_demo` here.)*

- [ ] **Step 5: Commit**

```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign
git add crates/forma-rust-dsl/src/scope.rs crates/forma-rust-dsl/src/view.rs crates/forma-rust-dsl/src/mount.rs crates/forma-rust-dsl/src/app.rs crates/forma-rust-dsl/src/primitives.rs crates/forma-rust-dsl/src/lib.rs crates/forma-rust-dsl/examples/counter_demo.rs
git commit -m "feat(rust-dsl): unify DSL v2 onto UiCommandExecutorV2, Modifier, and setup-once MountedApp"
```

---

### Task 4: Compound Widget Foundations (`Controllable<T>`, `Slot`, `PartOverride`, `CompoundWidget`, `Icon`, `PortalSpec`, `PaintHook`, `ComponentMeta`)

**Files:**
- Modify: `crates/forma-rust-dsl/src/widgets/mod.rs`
- Modify: `crates/forma-rust-dsl/src/lib.rs` (re-export new foundation types)
- Test: `#[cfg(test)] mod tests` in `crates/forma-rust-dsl/src/widgets/mod.rs`

**Interfaces:**
- Consumes: `Binding<T>` (`context.rs`, Task 2); `Modifier` (`forma_runtime::modifier`); `PartId`, `PartStyle`, `PaintTokens`, `ControlStyleDelegate`, `ShadowLevel`, `IconId`, `IconRegistry`, `ComponentMeta` (`forma_design`, Wave 11A); `OverlayKind` (`forma_runtime`); `CustomPaint` (`forma_runtime::paint`)
- Produces (in `crate::widgets`):
  - `pub enum Controllable<T: Clone + PartialEq + 'static> { Uncontrolled { default: T }, Controlled { binding: Binding<T> } }` with `default_value`, `bound`, `is_controlled`, `resolve_with(default_or_stored: T) -> T`
  - `pub struct Slot` (`Clone`, `Debug`) with `new(impl Into<View>)`, `into_view(self) -> View`
  - `pub enum PartOverride { Modifier(Modifier), Style(PartStyle), Delegate(Arc<dyn ControlStyleDelegate>) }` + `From<Modifier>`, `From<PartStyle>` (uses live `ShadowLevel` on `PartStyle`!)
  - `pub trait CompoundWidget: Sized { fn part(self, id: PartId, spec: impl Into<PartOverride>) -> Self; fn agent_action(self, id: impl Into<String>) -> Self; fn modifier(self, m: Modifier) -> Self; }`
  - `pub struct PortalSpec { pub kind: OverlayKind, pub anchor: Option<NodeId>, pub dismiss_on_outside: bool, pub modal_scrim: bool, pub trap_focus: bool }` (convertible to `OverlaySpec`)
  - `pub type PaintHook = Arc<dyn Fn(&PaintTokens, Rect, ControlVisualState, &mut Vec<SceneItem>) + Send + Sync>;`
  - `pub struct Icon { pub id: IconId, pub size: f32, pub color_role: ColorRole, pub label: Option<String>, pub modifier: Modifier }` rendering via `IconRegistry::with_builtins().to_scene_item(...)` inside `CustomPaint::Dynamic` so tint tracks the active `ResolvedTokenSet` (`label == None` marks decorative inside a labeled parent; standalone interactive icons carry non-empty `label` per `EI-08`)
  - Helper `pub(crate) fn merge_part_style(base: Element, part: Option<&PartOverride>) -> Element` applying `PartStyleDelegate` → `PartOverride::Style` → `PartOverride::Modifier` order (`SPEC-V2-03` §10 item 3)

- [ ] **Step 1: Write failing tests in `crates/forma-rust-dsl/src/widgets/mod.rs`**

- `controllable_distinguishes_uncontrolled_and_controlled_binding`: verify `default_value(2).is_controlled() == false`, `bound(sig).is_controlled() == true`, and `resolve_with` reads `sig.get()` when controlled.
- `icon_renders_vector_path_tinted_from_active_tokens`: mount `Icon::new(IconId::Check).size(16.0).color_role(ColorRole::Accent)`, change `engine.set_resolved_tokens(...)`, tick, assert emitted `SceneItem::Path` color matches the overridden `ColorRole::Accent` (zero `DefaultPack` fallback).
- `part_override_merges_style_then_modifier_without_stripping_role`: apply `PartOverride::Style` + `PartOverride::Modifier` on a `Role::ComboBox` node and assert `Role::ComboBox` and non-empty `AccessibleName` survive.

- [ ] **Step 2: Run test to verify failure**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl -- controllable_distinguishes_uncontrolled_and_controlled_binding icon_renders_vector_path_tinted_from_active_tokens part_override_merges_style_then_modifier_without_stripping_role`
Expected: FAIL (types missing).

- [ ] **Step 3: Implement foundations in `crates/forma-rust-dsl/src/widgets/mod.rs` and re-export in `lib.rs`**

Keep `checkmark_item` marked strictly temporary until Task 6 replaces its last 2 callers (`data.rs:427`, `navigation.rs:473`) and deletes it. Use `forma_design::icons::IconRegistry::with_builtins()` wrapped in `CustomPaint::Dynamic` for `Icon` (resolving `tokens.get(self.color_role)` at P5 record time).

- [ ] **Step 4: Run tests to verify pass**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl -- widgets::tests`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign
git add crates/forma-rust-dsl/src/widgets/mod.rs crates/forma-rust-dsl/src/lib.rs
git commit -m "feat(rust-dsl): add Controllable, Slot, PartOverride, CompoundWidget, PortalSpec, PaintHook, and Icon widget"
```

---

### Task 5: Widget Consolidation Batch 1 — Theme Purity, Icons & Overlays (`display`, `menus`, `overlay`, `feedback`, `navigation`, `layout`)

**Files:**
- Modify: `crates/forma-rust-dsl/src/widgets/display.rs` (merge `display_extra.rs`)
- Delete: `crates/forma-rust-dsl/src/widgets/display_extra.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/menus.rs` (merge `command_palette.rs`)
- Delete: `crates/forma-rust-dsl/src/widgets/command_palette.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/overlay.rs` (merge `sheets.rs`; delete `ModalDialog::open_on`)
- Delete: `crates/forma-rust-dsl/src/widgets/sheets.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/feedback.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/navigation.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/layout.rs` (merge slimmed `responsive.rs`)
- Delete: `crates/forma-rust-dsl/src/widgets/responsive.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/mod.rs`, `crates/forma-rust-dsl/src/lib.rs` (update module declarations & re-exports)

**Interfaces:**
- Consumes: `Controllable<T>`, `Slot`, `PartOverride`, `CompoundWidget`, `PortalSpec`, `Icon`, `merge_part_style` (Task 4); `FrameEngine::push_overlay`/`pop_overlay`/`overlay_count` + `GestureArena` (Wave 11B); `NodeStateStore` (`FrameEngine::state_store_mut()`)
- Produces:
  - `display.rs`: `BadgeTone::color_roles(self) -> (ColorRole, ColorRole)` (deletes `palette()`), shared `Pill` helper for `Badge`/`Chip`/`StatusDot`, compound `Card` (`CompoundWidget` + slots `leading`/`header`/`trailing`/`media`/`body`/`footer`, `PartId::{Root, Header, Title, Subtitle, Leading, Trailing, Body, Footer, Separator}`), `EmptyState`, `Avatar`, `AvatarGroup`, `Skeleton`, `SkeletonShape`, `Divider` — **0 `fallback_resolved_tokens()` calls**.
  - `menus.rs`: shared `MenuPopup` + `PortalSpec` (`OverlayKind::Modal` for `CommandPalette`, `OverlayKind::Popover` for `MenuBar`/`ContextMenu`), `MenuState` persistence via `NodeStateStore`.
  - `overlay.rs`: unified `PortalOverlay` wiring **all** overlays (`Select`, `ModalDialog`, `Popover`, `Tooltip`, `ConfirmPopover`, `Drawer`, `BottomSheet`) onto `OverlaySpec` / `overlay_stack`; compound `Select` (`Role::ComboBox`, `IconId::ChevronDown`, slots `leading`/`trailing`/`empty`/`header`/`footer`/`item_renderer`, `Controllable<Option<usize>>` + `Controllable<bool>`); compound `ModalDialog` (`IconId::Close`, slots `header`/`leading`/`body`/`footer`/`actions`, deletes `open_on()`); `Drawer`/`BottomSheet` replace `"×"` (`sheets.rs:90,226`) with `IconId::Close`.
  - `feedback.rs`: replace `"×"` (`L154,257`) with `IconId::Close`; wire `ToastStack` to `OverlayKind::Toast` (`dismiss_on_outside = false`, `modal_scrim = false`).
  - `navigation.rs`: compound `Tabs` (`Controllable<usize>` persisting `TabsState` in `NodeStateStore`, slots `leading`/`trailing`/`panel`/`tab_renderer`, `PartId::{Root, TabList, Tab, Indicator, TabPanel}`); `Stepper` replaces `checkmark_item` (`L473`) with `IconId::Check`; shared `SelectableBar` helper for `SegmentedControl`/`Breadcrumb`/`Pagination`/`Stepper` — **0 `fallback_resolved_tokens()` calls**.
  - `layout.rs`: compound `Accordion` (`IconId::{ChevronDown, ChevronRight}`, replaces `"v"`/`">"` at `L193`, `Controllable<bool>` persisting `OverlayState`); `SplitPane` wired to `GestureArena` drag (`Gesture::Drag`, clamping ratio to `[0.1, 0.9]`); slimmed `ResponsiveGrid`, `AdaptiveShell`, `ContainerQueryBox` consuming `ViewportMetrics` + `Modifier` (deletes `responsive.rs:3` `DefaultPack` doc and `L285` `fallback_resolved_tokens()`).

- [ ] **Step 1: Write failing tests covering Batch 1 + Review Focus #3 (overlay dismissal)**

- `display_and_navigation_resolve_dark_and_high_contrast_without_fallback`: mount `Card`, `Badge`, `Tabs`, `Accordion` under custom `ResolvedTokenSet`s (Light, Dark, HighContrast); assert borders, badge fills, and active tab indicators match overridden roles (`Light != Dark`).
- `all_overlay_widgets_use_portal_stack_swallow_outside_click_and_restore_focus` (`SPEC-V2-03-AC6` + Review Focus #3): open `Select`, `Popover`, `Tooltip`, `ConfirmPopover`, `ModalDialog`, `CommandPalette`, `Drawer`, `BottomSheet`, `ToastStack`; assert `engine.overlay_count()` increments per open, outside click on `Drawer`/`BottomSheet`/`CommandPalette` does **not** trigger an underlying button, and `Key::Escape` pops the overlay and restores pre-open focus.
- `uncontrolled_tabs_and_accordion_persist_fsm_in_state_store` (`SPEC-V2-03-AC3`): mount `Tabs::new(...).default_index(0)` and `Accordion::new("Details").default_expanded(false)`, click tab 2 / header, re-render the same view tree; assert `TabsState::selected() == 2` with `AxStates::SELECTED` and `Accordion` stays expanded.
- `compound_select_slots_preserve_combobox_role_and_ei01_hit_floor` (`SPEC-V2-03-AC5`): mount `Select` with custom `leading`, `empty`, `item_renderer`, and `PartId::Trigger` height `10.0` under `PointerPrecision::Coarse`; assert `Role::ComboBox`, non-empty `AccessibleName`, and effective hit height `>= 48.0`.
- `split_pane_drag_via_gesture_arena_clamps_ratio`: dispatch pointer drag on `SplitPane` handle past `0.95` and assert ratio clamps to `0.9`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl -- display_and_navigation_resolve_dark_and_high_contrast_without_fallback all_overlay_widgets_use_portal_stack_swallow_outside_click_and_restore_focus uncontrolled_tabs_and_accordion_persist_fsm_in_state_store compound_select_slots_preserve_combobox_role_and_ei01_hit_floor split_pane_drag_via_gesture_arena_clamps_ratio`
Expected: FAIL.

- [ ] **Step 3: Consolidate and migrate Batch 1 modules (deleting 4 merged files)**

Execute the merges in the Files block above, keeping all public widget names re-exported from `widgets/mod.rs` and `lib.rs` (only removing `ModalDialog::open_on`, `BadgeTone::palette`, and ASCII/fallback helpers). Do **not** alter `markdown.rs` or other Batch 2 files yet.

- [ ] **Step 4: Run tests and targeted greps**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl --lib && ! grep -rn "fallback_resolved_tokens\|DefaultPack\|checkmark_item" crates/forma-rust-dsl/src/widgets/{display,menus,overlay,feedback,navigation,layout}.rs`
Expected: PASS; grep finds zero matches in all 6 Batch 1 files.

- [ ] **Step 5: Commit**

```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign
git add crates/forma-rust-dsl/src/widgets/ crates/forma-rust-dsl/src/lib.rs
git commit -m "refactor(rust-dsl): consolidate display/menus/overlay/feedback/navigation/layout widgets with icons, portals, and live theme"
```

---

### Task 6: Widget Consolidation Batch 2 — Persistent Islands, Zero `DefaultPack` & `≤ 5,900` LOC (`bars`, `pickers`, `charts`, `input`, `forms`, `data`, `log_viewer`, `text_code`, `mobile`)

**Files:**
- Modify: `crates/forma-rust-dsl/src/widgets/bars.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/pickers.rs` (merge `calendar.rs`)
- Delete: `crates/forma-rust-dsl/src/widgets/calendar.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/charts.rs` (merge `charts_extra.rs`)
- Delete: `crates/forma-rust-dsl/src/widgets/charts_extra.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/input.rs` (merge `input_advanced.rs` & `media_input.rs`)
- Delete: `crates/forma-rust-dsl/src/widgets/input_advanced.rs`, `crates/forma-rust-dsl/src/widgets/media_input.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/forms.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/data.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/log_viewer.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/text_code.rs` (merge `markdown.rs`)
- Delete: `crates/forma-rust-dsl/src/widgets/markdown.rs`
- Create: `crates/forma-rust-dsl/src/widgets/mobile.rs` (merge `mobile_layout.rs` & `mobile_nav.rs`)
- Delete: `crates/forma-rust-dsl/src/widgets/mobile_layout.rs`, `crates/forma-rust-dsl/src/widgets/mobile_nav.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/mod.rs` (delete `checkmark_item`!), `crates/forma-rust-dsl/src/view.rs` (delete `fallback_resolved_tokens()` and `DefaultPack` imports!), `crates/forma-rust-dsl/src/lib.rs`

**Interfaces:**
- Consumes: Task 4 (`Controllable<T>`, `Slot`, `PartOverride`, `CompoundWidget`, `Icon`), Task 5 (`BadgeTone::color_roles`, `SelectableBar`), Wave 11B (`NodeStateStore`, `NodeStateKey<T>`, `GestureArena`, `CustomPaint::Dynamic`, `IncrementalHighlighter`)
- Produces:
  - `bars.rs`: replaces `"..."` (`L146`) with `IconId::MoreHorizontal`.
  - `pickers.rs`: replaces `">"` (`calendar.rs:127`) with `IconId::ChevronRight`; shares `DragTrack` helper with `input.rs` so `RangeSlider` tracks nearest thumb via `GestureArena` and clamps to `min_gap` with zero crossover.
  - `charts.rs`: shared `ChartFrame` + `CustomPaint::Dynamic` resolving palette strictly from `&ResolvedTokenSet` at P5 record time (**0 `fallback_resolved_tokens()` calls**).
  - `input.rs`: shared `DragTrack` (`GestureArena`) driving `Slider` (`Controllable<f64>`) & `SeekBar` (preview on `Changed`, commit on `Ended`); `Rating` uses `CustomPaint::Dynamic` (**0 `fallback_resolved_tokens()` calls**).
  - `forms.rs`: `FormField` carries `helper`/`error` relation targets (`AxRelation::DescribedBy`, `AxRelation::ErrorMessage`); `Combobox` replaces `"^"`/`"v"` (`L399`) with `IconId::{ChevronUp, ChevronDown}`.
  - `data.rs`: compound `DataTable` (`CompoundWidget` + slots `header`/`footer`/`toolbar`/`empty`/`loading`/`cell_renderer`/`row_detail`, `IconId::{Check, ChevronDown, ChevronRight}` replacing `checkmark_item` at `L427` and `"v "`/`"> "` at `L113,115`), plus `pub(crate)` persistent `VirtualList` kernel storing `VirtualWindowState` in `FrameEngine::state_store_mut()` under a static `NodeStateKey<VirtualWindowState>`.
  - `log_viewer.rs`: reuses `VirtualList` kernel with `VirtualAnchor::BottomSticky`, emitting real `top_spacer` / `bottom_spacer` nodes and `"Jump to latest"` button calling `scroll_to_bottom()`.
  - `text_code.rs`: preserves all `main` inline markdown span parsing (`parse_inline_markdown`, `parse_markdown_blocks`, `MarkdownBlock`, `MarkdownView`, `ParsedInline`); `CodeView` persists `IncrementalHighlighter` in `NodeStateStore` under a static `NodeStateKey<IncrementalHighlighter>` (calls `update_line` on single-line edits, never re-calls `set_document` on unchanged language/line count; exposes `highlighter_set_document_count` diagnostic hook in `#[cfg(test)]`).
  - `mobile.rs`: absorbs `mobile_layout.rs` + `mobile_nav.rs`; replaces `">"` (`mobile_layout.rs:222`) with `IconId::ChevronRight`; uses `BadgeTone::color_roles`.
  - Deletes `checkmark_item` (`widgets/mod.rs:9`), `fallback_resolved_tokens()` (`view.rs:32-34`), and every `DefaultPack` import in `crates/forma-rust-dsl/src/view.rs` & `widgets/`.

- [ ] **Step 1: Write failing tests covering Batch 2 + Review Focus #3 (`RangeSlider`) & #4 (eviction & `CodeView` cache)**

- `drag_arena_drives_slider_range_slider_and_seekbar_without_crossover` (`SPEC-V2-03-AC7` + Review Focus #3): dispatch `PointerDown → PointerMove → PointerUp` beyond `DRAG_THRESHOLD_COARSE_DP (8.0)` on `Slider`, `RangeSlider` (attempting to drag low handle past high handle), and `SeekBar`; assert `Slider` updates quantized ratio, `RangeSlider` clamps to `min_gap`, and `SeekBar` emits preview during `Changed` and commits on `Ended`.
- `log_viewer_persists_bottom_sticky_and_emits_spacers` (`SPEC-V2-03-AC8`): mount 10,000 log lines with `BottomSticky`; append 50 lines (stays pinned); scroll up `200dp` (`sticky == false`); append 50 more (stays unpinned); assert `< 25` rendered rows with non-zero `top_spacer`/`bottom_spacer`; click `"Jump to latest"` -> re-pins.
- `code_view_persists_incremental_highlighter_and_evicts_on_unmount` (`SPEC-V2-03-AC9` + Review Focus #4): mount 500-line Rust file, edit line 250 only, verify `set_document` ran once and `update_line` ran once; unmount `CodeView`, `LogViewer`, and `Tabs` and assert `engine.table_counts().state_store_entries == 0`.
- `charts_and_rating_track_runtime_theme_changes` (`SPEC-V2-03-AC2`): mount `BarChart`, `LineChart`, `DonutChart`, `Gauge`, `Rating`; swap `engine.set_resolved_tokens(dark_tokens)` and assert rendered `SceneItem` stroke/fill colors update without widget reconstruction.
- `markdown_inline_spans_preserved`: assert bold/italic/code/link inline spans still parse and emit `RichSpan`s identically to `main`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl -- drag_arena_drives_slider_range_slider_and_seekbar_without_crossover log_viewer_persists_bottom_sticky_and_emits_spacers code_view_persists_incremental_highlighter_and_evicts_on_unmount charts_and_rating_track_runtime_theme_changes`
Expected: FAIL.

- [ ] **Step 3: Consolidate and migrate Batch 2 modules (deleting 7 merged files + `checkmark_item` + `fallback_resolved_tokens`)**

Perform all merges listed in Files, keeping `widgets/mod.rs` and `lib.rs` re-exports intact. Verify `crates/forma-rust-dsl/src/` has **0** production references to `DefaultPack` or `fallback_resolved_tokens`.

- [ ] **Step 4: Run tests and all static theme/icon/LOC gates**

Run:
```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && \
cargo test -p forma-rust-dsl --lib && \
! grep -rn "DefaultPack" crates/forma-rust-dsl/src/widgets/ && \
! grep -rn "fallback_resolved_tokens\|checkmark_item" crates/forma-rust-dsl/src/ && \
! grep -rnE '"v"|"v "|"> "|">"|"\^"|"×"|"\.\.\."' crates/forma-rust-dsl/src/widgets/ && \
ls crates/forma-rust-dsl/src/widgets/*.rs | wc -l && \
wc -l crates/forma-rust-dsl/src/widgets/*.rs
```
Expected: PASS; `0` matches for `DefaultPack`, `fallback_resolved_tokens`, `checkmark_item`, and ASCII chrome literals; exactly `16` files in `widgets/` (becomes `17` after Task 7 adds `auto_form.rs`); total `widgets/` LOC `<= 5,900`.

- [ ] **Step 5: Commit**

```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign
git add crates/forma-rust-dsl/src/widgets/ crates/forma-rust-dsl/src/view.rs crates/forma-rust-dsl/src/lib.rs
git commit -m "refactor(rust-dsl): consolidate remaining widgets, close virtual/highlight/drag islands, and eliminate DefaultPack fallbacks"
```

---

### Task 7: Unified `FormState` (`forma-design`) + `FormController` (`forma-rust-dsl`) + 13-Variant `AutoForm`

**Files:**
- Modify: `crates/forma-design/src/state/form.rs` (upgrade in place; delete duplicate `FieldRule`)
- Modify: `crates/forma-design/src/state/mod.rs`, `crates/forma-design/src/lib.rs` (update exports if `FieldRule` removed)
- Create: `crates/forma-rust-dsl/src/form.rs`
- Create: `crates/forma-rust-dsl/src/widgets/auto_form.rs`
- Modify: `crates/forma-rust-dsl/src/widgets/mod.rs`, `crates/forma-rust-dsl/src/lib.rs`

**Interfaces:**
- Consumes: `FormSchema`, `FieldSchema`, `FieldKind` (all 13 variants: `Text`, `Email`, `Number`, `Range`, `Bool`, `Select`, `DateRange`, `Otp`, `Rating`, `Tags`, `Files`, `Nested`, `Array`), `FormValue`, `BoolWidgetStyle`, `SelectOption`, `SyncRule`, `CrossFieldRule`, `validate_text_format`, `export_json_schema` (`crates/forma-design/src/schema.rs`); `ActionIntent`, `AxRelation`, `AxStates`, `InputSource`, `PayloadValue`, `FormaError` (`forma-kernel`); `ComputePool`, `ComputeBridge`, `CancellationToken`, `CommitReport`, `TaskPriority` (`forma-runtime::compute`); `FrameEngine::set_ax_relation` (Task 1); `ViewContext`, `SignalHandle<FormValue>` / `Binding<FormValue>` (Task 2); `FormField` & Tier-2 input widgets (Tasks 5–6)
- Produces:
  - **`forma_design::state::form`**:
    - `pub enum FieldValidation { Valid, Pending, Invalid { code: String, message: String } }`
    - `pub struct FieldState { pub path: String, pub value: FormValue, pub initial: FormValue, pub dirty: bool, pub touched: bool, pub validation: FieldValidation }`
    - `pub struct FormState` (upgraded, `no_std + alloc`, zero ext deps):
      - `pub fn new(schema: FormSchema) -> Self`
      - `pub fn schema(&self) -> &FormSchema`
      - `pub fn field(&self, path: &str) -> Option<&FieldState>`
      - `pub fn set_value(&mut self, path: &str, value: FormValue) -> bool` (updates `dirty`, runs field `SyncRule`s + `CrossFieldRule`s)
      - `pub fn mark_touched(&mut self, path: &str) -> bool`
      - `pub fn set_pending(&mut self, path: &str)` / `pub fn apply_async_result(&mut self, path: &str, error: Option<String>)`
      - `pub fn push_array_item(&mut self, path: &str) -> Result<(), FormaError>` (enforces `max_items`)
      - `pub fn remove_array_item(&mut self, path: &str, index: usize) -> Result<(), FormaError>` (enforces `min_items`)
      - `pub fn set_destructive_confirmed(&mut self, confirmed: bool, source: InputSource) -> Result<(), FormaError>` (`InputSource::Human` required)
      - `pub fn try_submit(&mut self, source: InputSource, confirm_phrase: Option<&str>) -> Result<BTreeMap<String, FormValue>, FormaError>` (`EI-07`: blocks `ActionIntent::Destructive` unless human-confirmed and matching `require_confirm_phrase`)
      - `pub fn reset(&mut self)`
      - `pub fn is_dirty(&self) -> bool` / `pub fn is_touched(&self) -> bool` / `pub fn is_valid(&self) -> bool` / `pub fn is_validating(&self) -> bool` / `pub fn confirmed_destructive(&self) -> bool` / `pub fn submit_count(&self) -> u32`
      - `pub fn json_schema(&self) -> String` (delegates to `export_json_schema`)
  - **`forma_rust_dsl::form`**:
    - `pub struct FormMeta { pub dirty: bool, pub touched: bool, pub pristine: bool, pub valid: bool, pub validating: bool, pub submitting: bool, pub submit_allowed: bool, pub confirmed_destructive: bool }`
    - `pub struct FieldBinding { pub path: String, pub label: String, pub helper: Option<String>, pub required: bool, pub value: FormValue, pub dirty: bool, pub touched: bool, pub validation: FieldValidation, pub binding: Binding<FormValue> }` (`error_text(&self) -> Option<String>`, `ax_states(&self) -> AxStates`)
    - `pub type AsyncFieldValidator = Arc<dyn Fn(&FormValue, &BTreeMap<String, FormValue>, &CancellationToken) -> Option<String> + Send + Sync>;`
    - `pub struct FormController` (`Clone`, backed by `Rc<RefCell<FormControllerInner>>` + `ViewContext` signals + `ComputeBridge<(String, u64, Option<String>)>`) with `new(cx: &ViewContext, schema: FormSchema) -> Result<Self, FormaError>`, `register_async_validator`, `field`, `meta`, `set_value(&self, path, value, pool: Option<&ComputePool>)`, `mark_touched`, `push_array_item`, `remove_array_item`, `poll_async(&self, budget_ns: u64) -> CommitReport`, `try_submit`, `set_destructive_confirmed`, `reset`, `json_schema`, `validate_payload`
  - **`forma_rust_dsl::widgets::auto_form::AutoForm`**:
    - `new(controller: FormController) -> Self`
    - `override_field(self, path: impl Into<String>, render: impl Fn(&FieldBinding) -> View + Send + Sync + 'static) -> Self`
    - `gap(self, gap: f32) -> Self`
    - `to_element(&self) -> Element` (handles all **13** `FieldKind` variants exhaustively with no wildcard arm; attaches `AxStates::{REQUIRED, INVALID, BUSY}`, `AxRelation::ErrorMessage` + `AxRelation::DescribedBy` targets, and submit `Button` carrying `schema.submit_intent` so `EI-07` blocks Enter/Space on `Destructive` forms)

- [ ] **Step 1: Write failing tests in `forma-design/src/state/form.rs`, `forma-rust-dsl/src/form.rs`, and `forma-rust-dsl/src/widgets/auto_form.rs`**

- `form_state_validates_sync_cross_rules_array_bounds_and_destructive_ei07` (`SPEC-V2-04-AC3, AC5` + Review Focus #5): test `Required`, `Format(TextFormat::Email)`, `MatchesField`, `CrossFieldRule`, `push_array_item` / `remove_array_item` rejecting past `max_items`/`min_items`, `try_submit(InputSource::Agent, Some("DELETE"))` returning `Err(FormaError::HitlApprovalRequired { .. })`, human submit with wrong phrase failing, and human submit with `"DELETE"` succeeding.
- `form_controller_async_validator_drops_stale_epoch_and_toggles_busy` (`SPEC-V2-04-AC4` + Review Focus #5): spawn slow epoch-1 check (`"a"`) and fast epoch-2 check (`"b"`) via `ComputePool`; assert `AxStates::BUSY` while pending, deliver epoch-1 first, call `poll_async`, assert `report.dropped_stale == 1` and `BUSY` stays set until epoch-2 completes, then assert final `FieldValidation` matches epoch-2.
- `form_controller_custom_layout_shares_validation_state` (`SPEC-V2-04-AC2`): bind custom input via `controller.field("email")`, update to `"ok@example.com"`, assert `meta().dirty == true`, `meta().valid == true`, `error_text().is_none()`.
- `auto_form_renders_all_13_field_kinds_with_ax_error_and_described_by_links` (`SPEC-V2-04-AC1`): construct a `FormSchema` containing all 13 `FieldKind` variants (`Text`, `Email`, `Number`, `Range`, `Bool` Checkbox & Switch, `Select`, `DateRange`, `Otp`, `Rating`, `Tags`, `Files`, `Nested`, `Array`), mount via `MountedApp`, invalidate email field + keep helper text; assert `engine.ax().entries()` has `AxStates::REQUIRED | AxStates::INVALID`, `engine.ax_relation(input_node, AxRelation::ErrorMessage)` points to the error `Text` node, and `engine.ax_relation(input_node, AxRelation::DescribedBy)` points to the helper `Text` node.
- `auto_form_destructive_submit_blocks_enter_and_respects_high_contrast` (`SPEC-V2-04-AC5, AC6`): dispatch `Key::Enter` on focused destructive form -> increments `blocked_actions`, zero submit; mount under `ContrastMode::ForcedColors` -> zero `DefaultPack` color leaks.

- [ ] **Step 2: Run tests to verify failure**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-design -- form_state_validates_sync_cross_rules_array_bounds_and_destructive_ei07 && cargo test -p forma-rust-dsl -- form_controller_ auto_form_`
Expected: FAIL.

- [ ] **Step 3: Implement unified `FormState`, `FormController`, and `AutoForm`**

- Upgrade `crates/forma-design/src/state/form.rs` strictly `no_std + alloc` (use `alloc::*` paths, delete duplicate `FieldRule`, reuse `validate_text_format` & `export_json_schema` from `crate::schema`).
- Implement `crates/forma-rust-dsl/src/form.rs` calling `self.cx.check_signal_write()?` inside `set_value` (rejecting P3–P7 mutations with `FormaError::InvalidOperation`), cancelling any prior field job and advancing monotonic `epoch` on every new async validation request, and draining on the UI thread via `ComputeBridge::drain_budgeted(budget_ns)`.
- Implement `crates/forma-rust-dsl/src/widgets/auto_form.rs` matching all 13 `FieldKind` variants exhaustively and emitting `AxRelation::ErrorMessage` / `AxRelation::DescribedBy` entries resolved by `mount.rs` via `FrameEngine::set_ax_relation`.

- [ ] **Step 4: Run tests to verify pass**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo build -p forma-design --no-default-features && cargo test -p forma-design -- state::form && cargo test -p forma-rust-dsl -- form::tests widgets::auto_form::tests`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign
git add crates/forma-design/src/state/form.rs crates/forma-design/src/state/mod.rs crates/forma-design/src/lib.rs crates/forma-rust-dsl/src/form.rs crates/forma-rust-dsl/src/widgets/auto_form.rs crates/forma-rust-dsl/src/widgets/mod.rs crates/forma-rust-dsl/src/lib.rs
git commit -m "feat(design,rust-dsl): unify FormState with FormSchema and add FormController + 13-variant AutoForm"
```

---

### Task 8: `GestureArena` Wiring, `ComponentMeta` Registrations, Consumer Migration & Full Exit Gate

**Files:**
- Modify: `crates/forma-rust-dsl/src/app.rs`, `crates/forma-rust-dsl/src/mount.rs` (ensure `ModifierOp::Gesture` / `ModifierOp::Drag` register with `FrameEngine::register_gesture`, `MountedApp::tick` drains `engine.drain_gesture_outcomes()`, and `gestures_missing_a11y_fallback()` stays empty for built-in widgets)
- Modify: `crates/forma-rust-dsl/src/widgets/mod.rs` (add `pub const CORE_WIDGET_META: &[ComponentMeta]` registering `Select`, `DataTable`, `ModalDialog`, `Tabs`, `Accordion`, `Card`, and `AutoForm` with `props`, `slots`, `parts`, `probes`, and `snippet` for Wave 11E's Workbench)
- Modify (minimal call-site updates only — zero Wave 11D/11E features):
  - `crates/forma-rust-dsl/examples/{agent_host_demo,form_demo,list_page_demo,motion_demo,scene_transition_demo}.rs`
  - `crates/forma-rust-dsl/tests/spec03_widgets.rs`
  - `crates/forma-cli/src/{bench,scaffold}.rs`
  - `examples/forma-acceptance-app/{src/workbench.rs,tests/{adaptive,agent_panel,editor,headless,keyboard}.rs}`
  - `examples/forma-shell-web-demo/examples/explorer/{main.rs,cases/mod.rs}`
  - `examples/forma-workbench/{examples/wave10_gallery.rs,src/{addons,preview,preview_wave8b,preview_wave8c,preview_wave8d,ui}.rs,src/kits/*.rs,tests/spec04_workbench.rs}`
  - `tests/parity/tests/{parity,parity_high_level,parity_m4_text}.rs`

**Interfaces:**
- Consumes: Tasks 1–7 complete APIs; `ComponentMeta`, `PropMeta`, `PropKind`, `SlotMeta`, `PartMeta`, `BehaviorProbeMeta` (`crates/forma-design/src/meta.rs`); `FrameEngine::{register_gesture, drain_gesture_outcomes, gestures_missing_a11y_fallback}`
- Produces:
  - `pub const CORE_WIDGET_META: &[ComponentMeta]` (`7` entries: `"select"`, `"data-table"`, `"modal-dialog"`, `"tabs"`, `"accordion"`, `"card"`, `"auto-form"`, ready for Wave 11E Workbench)
  - Full workspace compiling and passing on macOS + Linux Podman

- [ ] **Step 1: Write failing tests in `crates/forma-rust-dsl/src/widgets/mod.rs` and `app.rs`**

- `core_widget_meta_covers_compound_widgets_and_auto_form`: assert `CORE_WIDGET_META` contains all 7 IDs with matching `Role`s (`ComboBox`, `Grid`, `Dialog`, `TabList`, `Button`/`Region`, `Region`, `Form`), non-empty `summary`/`snippet`, and non-empty `probes`.
- `mounted_app_dispatches_gesture_outcomes_and_keeps_ei08_fallbacks`: mount a node with `Gesture::DoubleTap` + `GestureA11yFallback` and a `SplitPane` drag handle; verify `engine.gestures_missing_a11y_fallback().is_empty()`, double-tap fires callback, and `active_drag_for_action` still reports drag delta during active drag.

- [ ] **Step 2: Run tests to verify failure**

Run: `cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && cargo test -p forma-rust-dsl -- core_widget_meta_covers_compound_widgets_and_auto_form mounted_app_dispatches_gesture_outcomes_and_keeps_ei08_fallbacks`
Expected: FAIL.

- [ ] **Step 3: Add `CORE_WIDGET_META`, complete `GestureArena` wiring, and migrate workspace call sites**

Update only breaking DSL v2 imports/signatures across the consumer files listed above (replacing `Scope<'g>` → `ViewContext`, `mount_with_style`/`update_with_style` → `Environment`/`mount`/`update`, removed `ModalDialog::open_on` → `.overlay(...)`/`sync_overlays`, and `Tabs::new(..., &state)` → `.default_index(...)`/`.selected(...)`). Do **not** touch `crates/forma-runtime/src/ir.rs`, `forma-runtime-ts`, `bindings/forma-uniffi`, `forma-ax` Live/A2UI, or `forma-cli` new commands.

- [ ] **Step 4: Run full Wave 11C Exit Gate (macOS + Linux Podman + static gates)**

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
wc -l crates/forma-rust-dsl/src/widgets/*.rs crates/forma-rust-dsl/examples/counter_demo.rs
```
And Linux Podman gate:
```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign && \
podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie env CARGO_BUILD_JOBS=1 cargo test --workspace -- --test-threads=2
```
Expected: ALL commands exit `0`; `arch-lint` passes with 11 core crates, zero new ext deps, zero `forma-runtime -> forma-design` edge; `widgets/` has `17` files (`16` + `auto_form.rs`) with `<= 5,900` total LOC.

- [ ] **Step 5: Commit**

```bash
cd /Users/rs/Desktop/project/ui-framework/.forma/worktrees/dx-v2-redesign
git add -A crates/forma-rust-dsl crates/forma-cli/src/bench.rs crates/forma-cli/src/scaffold.rs examples/forma-acceptance-app examples/forma-shell-web-demo/examples/explorer examples/forma-workbench tests/parity
git commit -m "feat(rust-dsl,workspace): register CORE_WIDGET_META, wire GestureArena outcomes, and migrate DSL v2 call sites"
```

---

## Self-Review

1. **Spec coverage**:
   - DSL v2 core (`ViewContext`, `SignalHandle<T>`, `Binding<T>`, `MemoHandle<T>`, zero `<'a>`, `Modifier`, `ViewModifier`, `counter_demo.rs <= 16 LOC`, `MountedApp`/`TestApp` reconciliation) → Tasks 2 & 3.
   - Compound widgets (`Controllable<T>`, `Slot`, `PartOverride`, `CompoundWidget`, `PortalSpec`, `PaintHook`, `Icon`, 25 filled `IconId`s replacing all 12 ASCII sites + `checkmark_item`, `DefaultPack`/`fallback_resolved_tokens` zeroed, `26 → 16` + `auto_form.rs` = `17` files) → Tasks 4, 5, 6.
   - Four runtime islands (`overlay_stack`, `GestureArena`, persistent `VirtualWindowState`, persistent `IncrementalHighlighter`) → Tasks 5, 6, 8.
   - Wave 11B adjacent cleanups (`engine.rs` `last_scene` + `set_reduced_motion`, `android/{damage,surface}.rs` doc comments; `BitmapGlyph<'a>` & `geometry.rs:_scale` explicitly deferred) → Task 1.
   - Unified `FormState` + `FormController` + 13-variant `AutoForm` + `ComputePool` async validation + `AxRelation::{ErrorMessage, DescribedBy}` + `EI-07` → Tasks 1 & 7.
   - `ComponentMeta` registrations + workspace consumer hygiene + full exit gate → Task 8.
   - Wave 11D (`ir.rs` v1, `forma-runtime-ts`, `wasm32` IR v2, `bindings/forma-uniffi`) & Wave 11E (`forma-ax` Live/A2UI, `forma-cli` 12 cmds, `recipes/`, Live Workbench) untouched.
2. **Step scan**: Every task follows failing test → run to fail → minimal implementation with exact live-verified signatures → run to pass → commit. No "TBD" or "handle edge cases"; no redundant full-function transcripts.
3. **Type consistency**: Verified `ShadowLevel` (not `ShadowToken`), `AxRelation` forwarded via `FrameEngine::{set_ax_relation, ax_relation}`, `UiCommandExecutorV2::{command_id_of, root_command_id}`, `Binding<T> = SignalHandle<T>`, `ENV_DENSITY` / `ENV_RESOLVED_TOKENS` (from `forma-kernel/src/env.rs`), `PresentTarget::present_frame` / `present_rows`, and all 13 `FieldKind` variants from `forma-design/src/schema.rs:268-355`.
4. **Review Focus**: All 5 uncovered failure modes are listed once in `Review Focus` and pinned to explicit failing tests in Tasks 1, 3, 5, 6, and 7.
5. **Proportion**: Plan focuses strictly on decisions, file map, verified discrepancies, exact signatures, test assertions, and exit gates — far shorter than the combined `SPEC-V2-02/03/04` specs and implementation code it directs.
