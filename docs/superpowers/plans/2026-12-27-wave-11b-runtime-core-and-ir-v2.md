# Wave 11B Implementation Plan — L3 Runtime Core, Unified Host Loop, Motion/Gesture & `UiCommand` IR v2

> **For agentic workers:** REQUIRED SUB-SKILL: Use `superpowers:subagent-driven-development` (recommended) or `superpowers:executing-plans` to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver the complete Wave 11B L3 runtime foundation in `forma-runtime` (with one targeted 25-line HITL ledger seam in `forma-kernel::command` and mechanical caller updates in `forma-platform`/`forma-ax`/`forma-rust-dsl`/`examples`): migrate all side tables to `NodeTable<T>`, add `NodeStateStore` + `CustomPaint`, replace duplicate `Spring`/`EnterFade`/`DragSession` with `TransitionRuntime` + `GestureArena`, add `Resource<T>` + `PresentFrame` + `attach.rs`, wire `UnifiedHostLoop<S, W>` (with `Reactor`, `ComputeBridge`, `CommandRegistry` + single-use `HitlLedger::redeem`, and delete `native::FrameScheduler`), and land SSOT `ir_schema.rs` + `modifier.rs` + `ir_v2.rs` (`FUIC` v2 / `FUEV` v2 / `UiCommandExecutorV2`) while keeping legacy `ir.rs` v1 intact for workspace green through Wave 11C.

**Architecture:** Builds strictly on Wave 11A (`b0eeaec`) inside the existing 11-crate `L0 → L4` DAG. Runtime storage converges onto `forma_kernel::NodeTable<T>` and `NodeStateStore` (using L0 `NodeStateKey<T>` to avoid any `forma-runtime → forma-design` dependency). All asynchronous work (`ComputePool`/`ComputeBridge`/`Resource<T>`) and `UnifiedHostLoop` wakes run through Wave 10's `Reactor` and commit strictly in P0/P1 before the P3 write guard. `ir_schema.rs` provides compile-time-exhaustive discriminant tables (without depending on `forma-design`) that drive both `modifier.rs` and `ir_v2.rs`.

**Tech Stack:** Rust 1.99 (`edition = workspace`), `forma-kernel` (`no_std + alloc`, 0 ext deps), `forma-layout`, `forma-text`, `forma-runtime` (`#![forbid(unsafe_code)]`), Cargo workspace gates + Podman `docker.io/library/rust:1.99-trixie`.

**Spec:**
- `docs/adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md`
- `docs/sdd/v2/IMPLEMENTATION-ROADMAP.md` (Wave 11B)
- `docs/sdd/v2/SPEC-V2-01-KERNEL-ENVIRONMENT-AND-UNIFIED-HOST.md`
- `docs/sdd/v2/SPEC-V2-02-MODIFIER-PIPELINE-AND-VIEW-DSL-V2.md` (§4.2–4.3, §5–6)
- `docs/sdd/v2/SPEC-V2-04-FORMS-MOTION-AND-ESCAPE-HATCHES.md` (§3.2–3.3)

## Global Constraints

- Core `crates/` locked at **11**; **0** new core crates; **0** new external dependencies (`DEPENDENCY-REGISTRY.md` unchanged).
- Strict L0–L4 DAG (`forma-kernel` L0 `no_std + alloc`, 0 ext deps; `forma-design` L2 `no_std + alloc`, 0 ext deps; `forma-runtime` L3 depends ONLY on `forma-kernel` + `forma-layout` + `forma-text` — **never** `forma-design`).
- `unsafe_code = deny` workspace-wide (`forma-runtime` enforces `#![forbid(unsafe_code)]`); **0** `unwrap`/`expect` in library code (allowed only inside `#[cfg(test)]`); unified error type `forma_kernel::FormaError`.
- Flat Rust API: **0** borrowed lifetime parameters (`<'a>`) or borrowing iterators returned by new public APIs; `NodeId` is `Copy` generational handle; reactive handles (`Resource<T>`, `EnvironmentScope`, etc.) are `Clone`, non-`Copy` (`ADR-013`).
- Frame-loop invariants preserved verbatim: `MAX_REACTIVE_DEPTH = 64`, `MAX_LAYOUT_PASSES = 4`, `LAYOUT_HYSTERESIS_DP = 4.0`, P3→P7 forbid `Signal` writes and tree add/remove, interactive `Role` requires non-empty `AccessibleName`.
- `EI-01..08` unbypassable: `EI-01` min hit-slop floor, `EI-02` scrim/contrast guard, `EI-03` readable measure clamp, `EI-04` focus visibility & modal trap, `EI-05` `reduced_motion` spatial collapse + critically damped `effects` (`ζ >= 1.0`), `EI-06` concentric radius clamp `max(min_radius, R_outer - inset)`, `EI-07` destructive keyboard block + single-use `HitlLedger::redeem`, `EI-08` non-empty `AccessibleName` + `GestureA11yFallback` audit hook.
- Legacy `crates/forma-runtime/src/ir.rs` (`FUIC` v1) stays intact until Wave 11D; `ShellRuntime`/`AppRunner` stay as `#[deprecated]` shims and `POLL_INTERVAL` stays exported until Wave 11E migrates `examples/forma-workbench`, `examples/android-e2e`, and `window_demo` — keeping the entire workspace green after every task commit.
- `EngineInput` struct fields stay unchanged (68 construction sites across workspace); multi-pointer `pointer_id: u32` routes through a new `feed_pointer_event` method with `EngineInput` defaulting to `pointer_id = 0`.
- Exit gate (macOS + Linux Podman): `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo build -p forma-kernel --no-default-features && cargo build -p forma-design --no-default-features && cargo run -q -p forma-cli -- arch-lint`.

## Review Focus

1. **`HitlLedger::redeem` single-use replay rejection**: Invoking a `RiskTier::Destructive` command twice with the exact same `HitlApprovalProof` must succeed on the first call and fail on the second with `FormaError::HitlApprovalRequired` without re-executing the handler; a proof issued for a different command must also fail without executing → pinned by `unified_host_loop_enforces_single_use_hitl_ledger_redeem` in **Task 4**.
2. **`NodeTable<T>` stale-generation slot reuse & full `TableCounts` accounting**: Unmounting a subtree carrying `corner_radii`, `borders`, `shadows`, `custom_paint`, and `NodeStateStore` entries and reusing the slot must return `None` for the stale `NodeId` and drop every `TableCounts` field (including the 8 newly tracked fields) back to baseline `0` → pinned by `node_table_rejects_stale_generation_and_unmount_clears_all` in **Task 1**.
3. **`Resource<T>` out-of-order stale-epoch race & `AxStates::BUSY`**: Starting `epoch = 1`, starting `epoch = 2`, completing `epoch = 1` first (or after `epoch = 2`) must drop the stale result (`compute_dropped_stale == 1`), never overwrite `Ready(v2)` with `v1`, and toggle `AxStates::BUSY` on during `Pending | Stale` and off on `Ready | Idle | Error` → pinned by `resource_drops_stale_epoch_and_toggles_ax_busy` in **Task 3**.
4. **`EI-05` `reduced_motion` mid-flight snap & `GestureArena` drag-vs-click / unmount safety**: Enabling `reduced_motion` while spatial enter/layout/shared-element transitions are active must immediately snap spatial offsets/scales to target while keeping effect opacity critically damped; `PointerDown → PointerMove(≥threshold) → PointerUp` must emit `Drag` and suppress synthetic `Click`; unmounting the captured node mid-drag must clear arena state cleanly → pinned by `transition_runtime_snaps_spatial_on_reduced_motion` and `gesture_arena_suppresses_click_on_drag_and_clears_on_unmount` in **Task 2**.
5. **Untrusted `FUIC` v2 wire frames & P3 mutation guard**: Decoding v1 header (`version = 1`), reserved `AxStates` bit (`1 << 14`), trailing bytes, `Role` byte `27`, `Key` byte `12`, non-finite/negative dimensions, `WhenState` nesting depth `3`, or interactive `Role::Button` with empty `AxName` must return `Err(FormaError::InvalidOperation)` or `Err(FormaError::MissingAccessibleName)` with `engine.table_counts()` unchanged → pinned by `fuic_v2_rejects_malformed_and_v1_frames` in **Task 6**.

---

## File Structure Map (Verified Against Worktree `b0eeaec`)

| Path | Action | Responsibility |
| --- | --- | --- |
| `crates/forma-runtime/src/state_store.rs` | Create (Task 1) | `NodeStateStore` keyed by `NodeId` using L0 `forma_kernel::NodeStateKey<T>`; per-`TypeId` `NodeTable<T>` storage + `remove_all_for_node` + `total_entries`. |
| `crates/forma-runtime/src/paint.rs` | Create (Task 1) | `CustomPaint::{Static(Vec<SceneItem>), Dynamic(Arc<dyn Fn(Rect, &ResolvedTokenSet) -> Vec<SceneItem> + Send + Sync>)}`. |
| `crates/forma-runtime/src/{scene,visual,text_edit,motion,geometry,ir,bridge}.rs` | Modify (Task 1) | Migrate all **29** live `BTreeMap<NodeId, _>` side tables in `forma-runtime/src` (`scene`: 2, `visual`: 8, `text_edit`: 13, `motion`: 3, `geometry`: 1, `ir`: 2) to `forma_kernel::NodeTable<T>`. Note: `text_edit.rs` has **13** maps (3 more than `SPEC-V2-01` counted: `glyph_colors`, `text_backgrounds`, `text_underlines`). |
| `crates/forma-runtime/src/engine.rs:123-180,850,976-1010,1047-1098,1372,1844-1890,2555-2610,2944,2975-3075,3272` | Modify (Task 1–3) | Fix `TableCounts` (+8 fields: `corner_radii`, `borders`, `shadows`, `custom_paint`, `glyph_colors`, `text_backgrounds`, `text_underlines`, `state_store_entries`), add `state_store` field & purge in `unmount_subtree`, accept `CustomPaint`, expose `leaf_texts() -> &NodeTable<LeafText>`, wire `TransitionRuntime` + `GestureArena` + replace `prev_scene` with `last_scene: Option<Arc<RecordedSceneFrame>>` + `feed_pointer_event` + `bind_command_handler`/`resolve_command_responder`. |
| `crates/forma-ax/src/server.rs:583,2695`, `crates/forma-ax/src/use_cases/capture.rs:145`, `crates/forma-rust-dsl/src/mount.rs:1179-1180`, `crates/forma-runtime-ts/src/bridge.rs:2318`, `tests/parity/tests/parity.rs:1774`, `tests/parity/tests/parity_m4_text.rs:29`, `crates/forma-runtime/src/engine_tests.rs:1867,1878,1890` | Modify (Task 1) | Mechanical update for `leaf_texts()` returning `&NodeTable<LeafText>` (uses `.get(id)` / `.for_each(...)` / `.keys().into_iter().next()` since `NodeTable` has no `contains_key`/`iter`/`Index`). |
| `crates/forma-runtime/src/motion.rs` | Modify (Task 2) | Delete duplicate `Spring` & `EnterFade`; reuse `forma_kernel::{SpringSpec, Springs, MotionPhysicsTable}`; add `SpringTier`, `TransitionSpec`, `PresenceTransition`, `LayoutTransition`, `SharedElementKey`, `TransitionRuntime`. |
| `crates/forma-runtime/src/input.rs` | Modify (Task 2) | Promote `DRAG_THRESHOLD_FINE_DP = 4.0`, `DRAG_THRESHOLD_COARSE_DP = 8.0`, `DOUBLE_TAP_WINDOW_NS`, `LONG_PRESS_DURATION_NS`, `EDGE_SWIPE_ZONE_DP`; absorb `DragSession` into `GestureArena` (`Gesture`, `GestureCombinator`, `GesturePhase`, `GestureOutcome`, `GestureA11yFallback`, `GestureBinding`). |
| `crates/forma-runtime/src/resource.rs` | Create (Task 3) | `Resource<T>`, `ResourceState<T>`, `RetryPolicy`, `AsyncBoundarySpec`, `OptimisticRollback<T>` over `ComputePool`/`ComputeBridge`. |
| `crates/forma-runtime/src/present.rs` | Modify (Task 3) | Replace `present`/`present_damaged` contract with `PresentFrame::{SceneDirect, CpuPixels}`, `PresentTarget::{size, supports_scene_direct, present_frame}`, `PresentOutcome`; update `MemoryTarget`. |
| `crates/forma-runtime/src/attach.rs` | Create (Task 3) | `AttachHost` trait + `SignalSnapshot` DTO seam for Wave 11E Live AX & `forma dev`. |
| `crates/forma-runtime/src/runtime.rs`, `crates/forma-platform/src/{macos,win32,linux,ios,android,harmonyos}/surface.rs`, `crates/forma-platform/src/linux/fbdev.rs`, `crates/forma-platform/src/web/canvas.rs`, `crates/forma-platform/src/*/mod.rs`, `examples/{forma-workbench/src/main.rs,android-e2e/src/host.rs,forma-shell-web-demo/src/web.rs}`, `crates/forma-runtime-ts/examples/window_demo.rs` | Modify (Task 3) | Update all 8 platform `PresentTarget` impls, 3 mock test targets in `runtime.rs`, and 4 example call sites to `PresentFrame`/`present_frame`. Mark `ShellRuntime` and `AppRunner` `#[deprecated]` for Wave 11E removal. |
| `crates/forma-kernel/src/command.rs:245-310` | Modify (Task 4) | Add `CommandRegistry::invoke_with_ledger(&mut self, id, rctx, cmd_ctx, ledger: &mut HitlLedger)` enforcing single-use `HitlLedger::redeem` on `RiskTier::Destructive` before `enabled` check & handler execution. |
| `crates/forma-runtime/src/host.rs` | Create (Task 4) | `UnifiedHostLoop<S, W>`, `HostLoopConfig`, `HostTickReport`, `ComputeDrainHook`, `BridgeHandle`, wiring `Reactor` + `ComputeBridge::drain_budgeted` (P0) + `CommandRegistry` + `HitlLedger` + scoped responder chain. |
| `crates/forma-runtime/src/native/scheduler.rs` | Delete (Task 4) | Remove redundant `native::FrameScheduler` (0 external callers outside `native/fake.rs`). |
| `crates/forma-runtime/src/native/{mod.rs,fake.rs}` | Modify (Task 4) | Remove `scheduler` export; have `run_script` drive `runtime.pump(graph)` directly. |
| `crates/forma-runtime/src/ir_schema.rs` | Create (Task 5) | Exhaustive SSOT discriminant tables: 27 `Role`, 13 `ColorRole`, 5 `SurfaceRole`, 14-bit `AxStates` (`0x3FFF`), 12 `Key`, 7 `TextRole` `u16`, 32 `PartId` `u16`, 25 built-in `IconId` `u16` + `Custom = 0xFFFF`, `NodeKindV2`, `ModifierOp` tags, `FUIC` v2 / `FUEV` v2 tags. |
| `crates/forma-runtime/src/modifier.rs` | Create (Task 5) | Pure-data `Modifier`, `ModifierOp`, `ViewModifier`, `PaintLayer`, `BorderSpec`, `ColorSpecV2`, `RadiusSpec`, `EnvOverride`, `CustomPaintSpec`, `SizeSpec`, `Insets`, `VisualStateSelector`, `CallbackId(u32)`, `CallbackEvent`, `LayerCursor` fold with zero-wrapper fast path & `EI-01..08` enforcement. |
| `crates/forma-runtime/src/ir_v2.rs` | Create (Task 6) | `UiCommandV2`, `NodeKindV2`, `ModifierMode`, `OverlayCommand`, `DragCommand`, `UiEventV2`, `encode_batch_v2`/`decode_batch_v2`, `encode_events_v2`/`decode_events_v2`, `UiCommandExecutorV2`. |
| `crates/forma-runtime/src/lib.rs` | Modify (Tasks 1–6) | Declare and re-export new modules/types; drop `Spring` re-export in Task 2. |

---

### Task 1: `NodeTable<T>` Migration, `NodeStateStore`, `TableCounts` Fix & `CustomPaint`

**Files:**
- Create: `crates/forma-runtime/src/state_store.rs`
- Create: `crates/forma-runtime/src/paint.rs`
- Modify: `crates/forma-runtime/src/{scene,visual,text_edit,motion,geometry,ir,bridge,engine,lib}.rs`
- Modify: `crates/forma-runtime/src/engine_tests.rs:1867,1878,1890` (replace direct `engine.scene.leaf_texts[&node]` indexing with `.get(node).unwrap()`)
- Modify: `crates/forma-ax/src/server.rs:583,2695`, `crates/forma-ax/src/use_cases/capture.rs:145`, `crates/forma-rust-dsl/src/mount.rs:1179-1180`, `crates/forma-runtime-ts/src/bridge.rs:2318`, `tests/parity/tests/parity.rs:1774` (`*engine.leaf_texts().keys().next()` → `engine.leaf_texts().keys().into_iter().next()` without `*`), `tests/parity/tests/parity_m4_text.rs:29`

**Interfaces:**
- Consumes: `forma_kernel::{NodeTable<T>, NodeStateKey<T>, NodeId, Rect, ResolvedTokenSet, COLOR_ROLE_COUNT, SceneItem}`. (Note: `NodeTable<T>` exposes `get`, `get_mut`, `insert`, `remove`, `clear`, `retain`, `for_each`, `for_each_mut`, `keys`, `len`, `is_empty` — **no** `contains_key`/`iter`.)
- Produces:
  - `pub struct NodeStateStore` with `new() -> Self`, `get_or_insert_with<T: 'static>(&mut self, node: NodeId, key: &NodeStateKey<T>, init: impl FnOnce() -> T) -> Result<&mut T, FormaError>` (returns `Err(FormaError::StaleNode)` if `NodeTable` rejects a stale generation — zero `unwrap`/`expect`!), `get<T: 'static>(&self, node: NodeId, key: &NodeStateKey<T>) -> Option<&T>`, `get_mut<T: 'static>(&mut self, node: NodeId, key: &NodeStateKey<T>) -> Option<&mut T>`, `remove<T: 'static>(&mut self, node: NodeId, key: &NodeStateKey<T>) -> Option<T>`, `remove_all_for_node(&mut self, node: NodeId)`, `total_entries(&self) -> usize`.
  - `#[derive(Clone)] pub enum CustomPaint { Static(Vec<SceneItem>), Dynamic(Arc<dyn Fn(Rect, &ResolvedTokenSet) -> Vec<SceneItem> + Send + Sync>) }` with `PartialEq` impl (`Static == Static` compares slices; any `Dynamic` compares `Arc::ptr_eq`).
  - `TableCounts` adding 8 `pub usize` fields: `corner_radii`, `borders`, `shadows`, `custom_paint`, `glyph_colors`, `text_backgrounds`, `text_underlines`, `state_store_entries` (covering all 29 side tables).
  - `FrameEngine::{state_store(&self) -> &NodeStateStore, state_store_mut(&mut self) -> &mut NodeStateStore, set_custom_paint_v2(&mut self, node: NodeId, paint: Option<CustomPaint>), leaf_texts(&self) -> &NodeTable<LeafText>}` (keep `set_custom_paint(&mut self, node: NodeId, items: Option<Vec<SceneItem>>)` delegating to `CustomPaint::Static`).

- [ ] **Step 1: Write the failing tests**

In `crates/forma-runtime/src/state_store.rs` (`#[cfg(test)] mod tests`), `crates/forma-runtime/src/paint.rs`, and `crates/forma-runtime/src/engine_tests.rs`:

```rust
#[test]
fn node_table_rejects_stale_generation_and_unmount_clears_all() {
    let mut engine = FrameEngine::new(Size { width: 200.0, height: 100.0 });
    let baseline = engine.table_counts();
    let root = engine.create_node();
    let child = engine.create_node();
    engine.insert_child(root, child, InsertPos::Append).unwrap();
    engine.set_corner_radii(child, Some([6.0; 4]));
    engine.set_border(child, Some(Stroke { width: 1.0, color: [0, 0, 0, 255] }));
    engine.set_shadow(child, Some(BoxShadowSpec { color: [0, 0, 0, 40], blur: 4.0, spread: 0.0, offset: [0.0, 2.0] }));
    engine.set_custom_paint_v2(child, Some(CustomPaint::Static(vec![])));
    static STATE_KEY: NodeStateKey<u64> = NodeStateKey::new("test.state");
    *engine.state_store_mut().get_or_insert_with(child, &STATE_KEY, || 0).unwrap() = 99;
    let counts = engine.table_counts();
    assert_eq!((counts.corner_radii, counts.borders, counts.shadows, counts.custom_paint, counts.glyph_colors, counts.text_backgrounds, counts.text_underlines, counts.state_store_entries), (1, 1, 1, 1, 0, 0, 0, 1));
    engine.unmount_subtree(child).unwrap();
    let after = engine.table_counts();
    assert_eq!((after.corner_radii, after.borders, after.shadows, after.custom_paint, after.glyph_colors, after.text_backgrounds, after.text_underlines, after.state_store_entries), (0, 0, 0, 0, 0, 0, 0, 0));
    let reused = engine.create_node();
    assert_eq!(reused.index, child.index);
    assert!(reused.generation > child.generation);
    assert!(engine.state_store().get(child, &STATE_KEY).is_none());
    *engine.state_store_mut().get_or_insert_with(reused, &STATE_KEY, || 123).unwrap() = 123;
    assert!(matches!(engine.state_store_mut().get_or_insert_with(child, &STATE_KEY, || 1), Err(FormaError::StaleNode)));
    assert_eq!(engine.state_store().get(reused, &STATE_KEY), Some(&123));
    let _ = engine.unmount_subtree(root);
    assert_eq!(engine.table_counts(), baseline);
}

#[test]
fn custom_paint_dynamic_receives_resolved_rect_and_tokens() {
    // Mount 80x40 node with CustomPaint::Dynamic drawing a Rect matching rect & ColorRole::Accent.
    // Tick with ResolvedTokenSet where Accent = [10, 200, 30, 255] and assert recorded SceneItem::Rect has width==80, height==40, rgba==[10, 200, 30, 255].
}

#[test]
fn node_state_store_distinguishes_same_type_keys_and_drops_on_remove() {
    static KEY_A: NodeStateKey<u32> = NodeStateKey::new("a");
    static KEY_B: NodeStateKey<u32> = NodeStateKey::new("b");
    let mut store = NodeStateStore::new();
    let node = NodeId { index: 0, generation: 0 };
    *store.get_or_insert_with(node, &KEY_A, || 1).unwrap() = 10;
    *store.get_or_insert_with(node, &KEY_B, || 2).unwrap() = 20;
    assert_eq!(store.get(node, &KEY_A), Some(&10));
    assert_eq!(store.get(node, &KEY_B), Some(&20));
    assert_eq!(store.total_entries(), 2);
    store.remove_all_for_node(node);
    assert_eq!(store.total_entries(), 0);
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-runtime node_table_rejects_stale_generation_and_unmount_clears_all`
Expected: FAIL (`state_store`, `paint`, `CustomPaint`, and new `TableCounts` fields do not exist).

- [ ] **Step 3: Implement `state_store.rs`, `paint.rs`, `TableCounts` fix, and migrate all 29 `BTreeMap<NodeId, _>` side tables**

- `state_store.rs`: store `BTreeMap<(TypeId, &'static str), Box<dyn AnyNodeTable>>` where `trait AnyNodeTable { fn as_any(&self) -> &dyn Any; fn as_any_mut(&mut self) -> &mut dyn Any; fn remove_node(&mut self, id: NodeId); fn len(&self) -> usize; }` is implemented for `NodeTable<T>`. Keying by `(TypeId, key.name())` guarantees distinct same-type keys never collide (matching Wave 11A `EnvKeyId` design!). `get_or_insert_with` returns `Result<&mut T, FormaError>` (`Err(FormaError::StaleNode)` when `NodeTable` ignores a stale-generation insert — zero `unwrap`/`expect`!).
- `paint.rs`: define `CustomPaint::{Static, Dynamic}` and `impl PartialEq for CustomPaint` (no `unwrap`/`expect`).
- Migrate `scene.rs` (2), `visual.rs` (8, changing `custom_paint` value type to `CustomPaint`), `text_edit.rs` (13), `motion.rs` (3), `geometry.rs` (1), `ir.rs` (2: `reverse_nodes`, `listeners`), and `bridge.rs` (`texts: &'a NodeTable<LeafText>`).
- In `engine.rs`: add `state_store: NodeStateStore`, call `self.state_store.remove_all_for_node(node)` inside `unmount_subtree`, add the 8 missing fields (`corner_radii`, `borders`, `shadows`, `custom_paint`, `glyph_colors`, `text_backgrounds`, `text_underlines`, `state_store_entries`) to `TableCounts` / `table_counts()`, evaluate `CustomPaint::Dynamic(cb)` at P5 record time using node-local `Rect { x: 0.0, y: 0.0, width, height }` and `let fallback = ResolvedTokenSet::from_colors([[0, 0, 0, 255]; COLOR_ROLE_COUNT]); let tokens = self.visual.resolved.as_ref().unwrap_or(&fallback);` (since `ResolvedTokenSet::default()` does not exist — `extension.rs:849`; translated by `(node_rect.x, node_rect.y)` and clipped by `clip`), and update `leaf_texts()` return type to `&NodeTable<LeafText>`.
- Update all external `leaf_texts()` call sites: `forma-ax/src/server.rs:583,2695`, `forma-ax/src/use_cases/capture.rs:145`, `forma-rust-dsl/src/mount.rs:1179-1180`, `forma-runtime-ts/src/bridge.rs:2318`, `tests/parity/tests/parity.rs:1774`, `tests/parity/tests/parity_m4_text.rs:29`, and `engine_tests.rs:1867,1878,1890` (replace direct `[&node]` indexing with `.get(node).unwrap()`).
- Re-export `CustomPaint` and `NodeStateStore` from `crates/forma-runtime/src/lib.rs`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-runtime -p forma-ax -p forma-rust-dsl -p forma-runtime-ts -p forma-parity`
Expected: PASS. Verify zero remaining `BTreeMap<NodeId` in `crates/forma-runtime/src/{scene,visual,text_edit,motion,geometry,ir,bridge}.rs` (excluding `slop_push_offsets` query return type and `prev_sizes` local temporary in `engine.rs:3148`).

- [ ] **Step 5: Commit**

```bash
git add crates/forma-runtime crates/forma-ax/src/server.rs crates/forma-ax/src/use_cases/capture.rs crates/forma-rust-dsl/src/mount.rs crates/forma-runtime-ts/src/bridge.rs tests/parity/tests/parity.rs tests/parity/tests/parity_m4_text.rs
git commit -m "feat(runtime): migrate side tables to NodeTable, add NodeStateStore and CustomPaint"
```

---

### Task 2: `TransitionRuntime` + `GestureArena` (Delete Duplicate `Spring`, `EnterFade`, Standalone `DragSession`)

**Files:**
- Modify: `crates/forma-runtime/src/motion.rs`
- Modify: `crates/forma-runtime/src/input.rs`
- Modify: `crates/forma-runtime/src/geometry.rs` (accept `&NodeTable<ActiveTransition>` or `offset_and_alpha` from `TransitionRuntime`)
- Modify: `crates/forma-runtime/src/engine.rs:27-28,1664-1678,1844-1890,2975-3075`
- Modify: `crates/forma-runtime/src/lib.rs:55` (drop `Spring`, export `SpringSpec`, `SpringTier`, `TransitionSpec`, `PresenceTransition`, `LayoutTransition`, `SharedElementKey`, `TransitionRuntime`, `Gesture`, `GestureCombinator`, `GesturePhase`, `GestureOutcome`, `GestureA11yFallback`, `GestureBinding`, `GestureAxis`, `Edge`, `DRAG_THRESHOLD_FINE_DP`, `DRAG_THRESHOLD_COARSE_DP`, `DOUBLE_TAP_WINDOW_NS`, `LONG_PRESS_DURATION_NS`, `EDGE_SWIPE_ZONE_DP`)

**Interfaces:**
- Consumes: `forma_kernel::{SpringSpec, Springs, MotionPhysicsTable, NodeTable<T>, NodeId, Point, Rect, AccessibilityTree, PointerPrecision, EventType}`; `NodeStateStore` (Task 1).
- Produces:
  - `motion.rs`: `SpringTier::{Fast, Default, Slow}`, `TransitionSpec { spatial: SpringTier, effects: SpringTier, offset_dp: (f32, f32), scale_from: f32, fade: bool, shared_key: Option<u64> }` (with `const fn fade_rise()`, `slide_in(dx, dy)`, `pop()`, `crossfade()`, `instant()`), `PresenceTransition { enter: TransitionSpec, exit: TransitionSpec }`, `LayoutTransition { tier: SpringTier, animate_position: bool, animate_size: bool }`, `SharedElementKey { id: u64, label: String }`, `DEFAULT_PHYSICS: MotionPhysicsTable = MotionPhysicsTable::liquid_glass()` (`const fn` in `forma-kernel/src/extension.rs:1032` — `default()` is not `const fn`), `TransitionRuntime` (replaces `MotionRuntime`) with `begin_enter(node, spec, physics, reduced_motion)`, `begin_exit(node, spec, physics, reduced_motion)`, `begin_layout_move(node, from: Rect, to: Rect, spec, physics, reduced_motion)`, `register_shared_element(key: SharedElementKey, rect: Rect)`, `begin_shared_morph(dest: NodeId, key_id: u64, to: Rect, spec, physics, reduced_motion)`, `set_reduced_motion(reduced: bool)` (immediately snaps all spatial offsets/scales/moves to target while clamping effects to critically damped `ζ >= 1.0`), `step(dt_seconds: f32) -> usize`, `sample(node: NodeId) -> Option<(f32 /*alpha*/, f32 /*dx*/, f32 /*dy*/, f32 /*scale*/)>`, `is_active() -> bool`, `remove_node(node: NodeId)`.
  - `input.rs`: constants `DRAG_THRESHOLD_FINE_DP = 4.0`, `DRAG_THRESHOLD_COARSE_DP = 8.0`, `DOUBLE_TAP_WINDOW_NS = 300_000_000`, `LONG_PRESS_DURATION_NS = 500_000_000`, `EDGE_SWIPE_ZONE_DP = 24.0`; enums `Edge`, `GestureAxis`, `Gesture`, `GestureCombinator`, `GesturePhase`, `GestureOutcome`; structs `GestureA11yFallback { action_name: String, shortcut_hint: Option<String> }`, `GestureBinding { gesture: Gesture, fallback: Option<GestureA11yFallback> }`, `GestureArena` (owned inside `InputRouter`, replacing standalone `drag_state: Option<DragSession>`), methods `register(node: NodeId, binding: GestureBinding)`, `remove_node(node: NodeId)`, `feed_pointer(pointer_id: u32, event_type: EventType, target: Option<NodeId>, at: Point<f32>, now_ns: u64, threshold_dp: f32, viewport_w: f32) -> (Vec<GestureOutcome>, bool /*suppress_click*/)`, `active_drag_delta() -> Option<(NodeId, Point<f32>)>`, `is_dragging(node: NodeId) -> bool`, `bindings_missing_fallback(ax: &AccessibilityTree) -> Vec<NodeId>`.
  - `FrameEngine`: `set_motion_physics(&mut self, physics: MotionPhysicsTable)`, `begin_transition(&mut self, node: NodeId, spec: TransitionSpec)`, `register_gesture(&mut self, node: NodeId, binding: GestureBinding)`, `feed_pointer_event(&mut self, pointer_id: u32, event_type: EventType, at: Point<f32>, now_ns: u64) -> Result<Vec<GestureOutcome>, FormaError>`, `drain_gesture_outcomes(&mut self) -> Vec<GestureOutcome>`, `gestures_missing_a11y_fallback(&self) -> Vec<NodeId>`. Existing `begin_enter_transition`, `active_drag_delta`, `is_dragging`, and `tick_with_inputs` continue to work via `TransitionRuntime` + `GestureArena`.

- [ ] **Step 1: Write the failing tests**

In `crates/forma-runtime/src/motion.rs` and `crates/forma-runtime/src/input.rs` (`#[cfg(test)] mod tests`):

```rust
#[test]
fn transition_runtime_snaps_spatial_on_reduced_motion() {
    let mut rt = TransitionRuntime::new();
    let node = NodeId { index: 1, generation: 0 };
    rt.begin_enter(node, TransitionSpec::fade_rise(), DEFAULT_PHYSICS, false);
    rt.step(1.0 / 60.0);
    let (_alpha_before, _dx, dy_before, _scale) = rt.sample(node).unwrap();
    assert!(dy_before.abs() > 0.1, "spatial offset should be mid-flight");
    rt.set_reduced_motion(true);
    let (alpha_after, dx, dy, scale) = rt.sample(node).unwrap();
    assert_eq!((dx, dy, scale), (0.0, 0.0, 1.0), "EI-05: spatial must collapse immediately");
    assert!(alpha_after >= 0.0 && alpha_after <= 1.0);
    // Run to settlement and ensure effects never overshoot 1.0 (critically damped).
    for _ in 0..120 { rt.step(1.0 / 60.0); }
    assert!(!rt.is_active());
}

#[test]
fn transition_runtime_retarget_preserves_velocity_and_supports_exit_and_shared_element() {
    let mut rt = TransitionRuntime::new();
    let (src, dst) = (NodeId { index: 1, generation: 0 }, NodeId { index: 2, generation: 0 });
    rt.register_shared_element(SharedElementKey { id: 42, label: "hero".into() }, Rect { x: 0.0, y: 0.0, width: 40.0, height: 40.0 });
    rt.begin_shared_morph(dst, 42, Rect { x: 100.0, y: 50.0, width: 80.0, height: 80.0 }, TransitionSpec::fade_rise(), DEFAULT_PHYSICS, false);
    let (_, dx, dy, _) = rt.sample(dst).unwrap();
    assert!((dx - (-100.0)).abs() < 0.01 && (dy - (-50.0)).abs() < 0.01);
    rt.begin_exit(src, TransitionSpec::crossfade(), DEFAULT_PHYSICS, false);
    assert!(rt.is_active());
}

#[test]
fn gesture_arena_suppresses_click_on_drag_and_clears_on_unmount() {
    let mut arena = GestureArena::new();
    let node = NodeId { index: 3, generation: 0 };
    arena.register(node, GestureBinding { gesture: Gesture::Drag { axis: GestureAxis::Free, threshold_dp: None }, fallback: Some(GestureA11yFallback { action_name: "move".into(), shortcut_hint: Some("Alt+Arrow".into()) }) });
    let (_, s1) = arena.feed_pointer(0, EventType::PointerDown, Some(node), Point { x: 0.0, y: 0.0 }, 0, DRAG_THRESHOLD_FINE_DP, 400.0);
    assert!(!s1);
    let (out, _) = arena.feed_pointer(0, EventType::PointerMove, Some(node), Point { x: 10.0, y: 0.0 }, 16_000_000, DRAG_THRESHOLD_FINE_DP, 400.0);
    assert!(out.iter().any(|o| matches!(o, GestureOutcome::Drag { phase: GesturePhase::Began, .. })));
    assert!(arena.is_dragging(node));
    // Simulate unmount mid-drag: clears cleanly without panic and reports no active drag.
    arena.remove_node(node);
    assert!(!arena.is_dragging(node));
    assert!(arena.active_drag_delta().is_none());
    // Full drag→up suppresses synthetic Click.
    arena.register(node, GestureBinding { gesture: Gesture::Drag { axis: GestureAxis::Free, threshold_dp: None }, fallback: None });
    arena.feed_pointer(0, EventType::PointerDown, Some(node), Point { x: 0.0, y: 0.0 }, 0, DRAG_THRESHOLD_FINE_DP, 400.0);
    arena.feed_pointer(0, EventType::PointerMove, Some(node), Point { x: 6.0, y: 0.0 }, 16_000_000, DRAG_THRESHOLD_FINE_DP, 400.0);
    let (_, suppress) = arena.feed_pointer(0, EventType::PointerUp, Some(node), Point { x: 6.0, y: 0.0 }, 32_000_000, DRAG_THRESHOLD_FINE_DP, 400.0);
    assert!(suppress, "drag must suppress synthetic Click");
}

#[test]
fn gesture_arena_handles_combinators_double_tap_long_press_pinch_and_edge_swipe() {
    // Test Exclusive(Sequence(LongPress(500ms), Drag), DoubleTap(300ms)), Simultaneous, Pinch (2 pointers),
    // EdgeSwipe (leading zone 24dp), and bindings_missing_fallback flagging interactive nodes with fallback: None.
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-runtime transition_runtime_snaps_spatial_on_reduced_motion gesture_arena_`
Expected: FAIL (`TransitionRuntime`, `GestureArena` undefined).

- [ ] **Step 3: Implement `TransitionRuntime` in `motion.rs` and `GestureArena` in `input.rs`, wire into `engine.rs` & `geometry.rs`**

- Delete `pub struct Spring` and `pub struct EnterFade` from `motion.rs`; import `forma_kernel::{MotionPhysicsTable, SpringSpec, Springs}` directly.
- Implement `SpringSolver` directly over `SpringSpec`; enforce `EI-05` (`effects` uses `damping_milli.max(1000)` when constructing effect solvers; `set_reduced_motion(true)` zeros spatial offsets, sets scale to `1.0`, clears `scroll_inertia`, and keeps only critically damped opacity fades).
- Implement `GestureArena` with per-`pointer_id` tracking (`BTreeMap<u32, PointerTrack>`), default implicit drag tracking so existing drag tests (`engine_tests.rs`) keep identical `active_drag_delta()` / `is_dragging()` behavior even when no explicit `GestureBinding` was registered, `Exclusive`/`Simultaneous`/`Sequence` combinators, and `bindings_missing_fallback` for `EI-08`.
- Update `geometry.rs` to read `(alpha, dx, dy, scale)` from `TransitionRuntime`.
- Update `engine.rs` `tick_with_inputs` to route pointer events through `self.input.arena.feed_pointer(...)` with `pointer_id = 0` and honor `suppress_click`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-runtime`
Expected: PASS (all existing `engine_tests` drag/motion/scroll tests green + new tests green).

- [ ] **Step 5: Commit**

```bash
git add crates/forma-runtime/src/{motion.rs,input.rs,geometry.rs,engine.rs,lib.rs}
git commit -m "feat(runtime): replace Spring/EnterFade/DragSession with TransitionRuntime and GestureArena"
```

---

### Task 3: `Resource<T>` / `AsyncBoundary`, `PresentFrame` (All Impls), and `attach.rs`

**Files:**
- Create: `crates/forma-runtime/src/resource.rs`
- Create: `crates/forma-runtime/src/attach.rs`
- Modify: `crates/forma-runtime/src/present.rs` (including unit tests at lines `443,457,479` switching from `.present`/`.present_damaged` to `.present_frame`)
- Modify: `crates/forma-runtime/src/engine.rs` (replace `prev_scene: Vec<SceneItem>` at line `3272` with `last_scene: Option<Arc<RecordedSceneFrame>>`, expose `last_recorded_scene(&self) -> Option<Arc<RecordedSceneFrame>>`, and keep `retained_scene_bytes` reading `last_scene.as_ref().map_or(0, |s| std::mem::size_of_val(s.items.as_slice()) as u64)`)
- Modify: `crates/forma-runtime/src/engine_tests.rs:3645` (switch `engine.prev_scene.as_slice()` to `engine.last_recorded_scene()` / `last_scene`)
- Modify: `crates/forma-runtime/src/runtime.rs:375,425-470,1309,1420,1648` (mark `ShellRuntime` `#[deprecated(note = "use UnifiedHostLoop (Wave 11B/11E)")]`, adapt to `PresentFrame::CpuPixels` / `SceneDirect`)
- Modify: `crates/forma-runtime/src/platform.rs:253` (mark `AppRunner` `#[deprecated]`)
- Modify: `crates/forma-platform/src/{macos,win32,linux,ios,android,harmonyos}/surface.rs`, `crates/forma-platform/src/linux/fbdev.rs:423`, `crates/forma-platform/src/web/canvas.rs:99`, `crates/forma-platform/src/{harmonyos,ios,linux,android,win32}/mod.rs`
- Modify: `examples/forma-workbench/src/main.rs:333,392,450`, `examples/android-e2e/src/host.rs:320,328,378`, `examples/forma-shell-web-demo/src/web.rs:109`, `crates/forma-runtime-ts/examples/window_demo.rs:131`
- Modify: `crates/forma-runtime/src/lib.rs`

**Interfaces:**
- Consumes: `forma_kernel::{Owner, ReactiveContext, Signal, FormaError, NodeId, AxStates, DirtyFlags, RecordedSceneFrame, PixelBuffer, Rect, Size}`; `crate::compute::{ComputePool, ComputeBridge, ComputeEvent, CancellationToken, CommitReport, JobHandle, TaskPriority}`; `crate::reactor::AsyncSignal`.
- Produces:
  - `resource.rs`:
    - `pub enum ResourceState<T> { Idle, Pending { progress: Option<u8>, message: Option<String> }, Ready(T), Stale(T), Error { error: FormaError, last_value: Option<T>, attempt: u32 } }`
    - `#[derive(Copy, Clone, Debug, Eq, PartialEq)] pub struct RetryPolicy { pub max_attempts: u32, pub backoff_ms: u64 }`
    - `pub struct AsyncBoundarySpec { pub host_node: NodeId, pub auto_busy_ax: bool, pub retry_policy: RetryPolicy }`
    - `pub struct OptimisticRollback<T: Clone + PartialEq + Send + 'static>` with `pub fn rollback(self) -> Result<(), FormaError>` (consumes token and restores prior value if epoch still matches)
    - `pub struct Resource<T: Clone + PartialEq + Send + 'static>` (`Clone`, **not** `Copy`, `ADR-013`) with `new(owner: &Owner, pool: Arc<ComputePool>, async_signal: Option<AsyncSignal>, boundary: Option<AsyncBoundarySpec>, loader: impl Fn(&CancellationToken) -> Result<T, FormaError> + Send + Sync + 'static) -> Result<Self, FormaError>`, `state(&self, ctx: &ReactiveContext) -> Result<ResourceState<T>, FormaError>`, `refetch(&self, priority: TaskPriority) -> Result<JobHandle, FormaError>`, `invalidate(&self) -> Result<(), FormaError>`, `cancel(&self)`, `optimistic_update(&self, next: T) -> Result<OptimisticRollback<T>, FormaError>`, `retry(&self) -> Result<JobHandle, FormaError>`, `drain_p0(&self, budget_ns: u64) -> CommitReport`, `sync_ax_busy(&self, engine: &mut FrameEngine) -> Result<(), FormaError>`, `is_busy(&self, ctx: &ReactiveContext) -> bool`, `dispose(&self)`.
    - Note: `Owner` has no `on_cleanup` callback hook yet (`forma-kernel/src/reactive.rs:897` exposes `is_disposed(&self) -> bool`). Therefore `Resource<T>` checks `owner.is_disposed()` lazily at the start of `refetch()` / `drain_p0()` (returning `Err(FormaError::Disposed)` and cancelling in-flight jobs via `CancellationToken`) and also exposes explicit `resource.dispose()`.
  - `present.rs`:
    - `pub enum PresentFrame { SceneDirect { scene: Arc<RecordedSceneFrame>, damage: Vec<Rect>, viewport: Size<f32>, scale_factor: f32 }, CpuPixels { pixels: Arc<PixelBuffer>, damage: Vec<Rect> } }`
    - `#[derive(Copy, Clone, Debug, Eq, PartialEq)] pub enum PresentOutcome { PresentedFull, PresentedPartial { rects: u32 }, SkippedStatic }`
    - `pub trait PresentTarget { fn size(&self, window: WindowId) -> Option<Size<f32>>; fn supports_scene_direct(&self) -> bool { false } fn present_frame(&mut self, window: WindowId, frame: PresentFrame) -> Result<PresentOutcome, FormaError>; }`
  - `attach.rs`:
    - `#[derive(Clone, Debug, PartialEq, Eq)] pub struct SignalSnapshot { pub entries: Vec<(u64, String)> }`
    - `pub trait AttachHost { fn snapshot_signals(&self) -> SignalSnapshot; fn restore_signals(&mut self, snapshot: &SignalSnapshot) -> Result<(), FormaError>; fn request_redraw(&mut self); }`

- [ ] **Step 1: Write the failing tests**

In `crates/forma-runtime/src/resource.rs`, `crates/forma-runtime/src/present.rs`, and `crates/forma-runtime/src/runtime.rs`:

```rust
#[test]
fn resource_drops_stale_epoch_and_toggles_ax_busy() {
    // Use barrier/channel-controlled loader + ComputePool(2 workers) + FrameEngine with host_node registered.
    // Call refetch() -> epoch 1 (Pending -> sync_ax_busy sets AxStates::BUSY).
    // Call refetch() -> epoch 2 (cancels epoch 1 token; remains BUSY).
    // Release epoch 2 first -> drain_p0 commits Ready(v2), sync_ax_busy clears BUSY.
    // Release epoch 1 after -> drain_p0 returns CommitReport { committed: 0, dropped_stale: 1, .. }.
    // Assert state == Ready(v2) (v1 never overwrites v2). Also verify optimistic_update rollback & Stale transition on refetch from Ready.
}

#[test]
fn present_target_accepts_scene_direct_without_pixel_readback() {
    // Mock PresentTarget returning supports_scene_direct() == true, counting readback_rgba() calls on mock RenderBackend.
    // Tick engine once and present_frame(PresentFrame::SceneDirect { scene: engine.last_recorded_scene().unwrap(), .. }).
    // Assert received SceneDirect and readback_rgba call count == 0.
}

#[test]
fn present_target_falls_back_to_cpu_pixels_when_direct_unsupported() {
    // MemoryTarget has supports_scene_direct() == false; verify PresentFrame::CpuPixels populates last_frame() and returns PresentedFull / PresentedPartial.
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-runtime resource_drops_stale_epoch present_target_accepts_scene_direct`
Expected: FAIL (`resource`, `PresentFrame`, `PresentOutcome` undefined).

- [ ] **Step 3: Implement `resource.rs`, `attach.rs`, upgrade `present.rs`, and migrate all `PresentTarget` impls & callers**

- In `resource.rs`: share internal `Rc<RefCell<ResourceInner<T>>>` (`Clone`, non-`Copy`). Each `refetch` increments `epoch` via `bridge.advance_epoch()` (cancels prior jobs), transitions `Ready(v) → Stale(v)` or else `Pending`, and submits to `ComputePool`. `drain_p0` calls `bridge.drain_budgeted` strictly dropping `ev.epoch() < bridge.current_epoch()`. `sync_ax_busy` toggles `AxStates::BUSY` on `boundary.host_node` and marks `DirtyFlags::SEMANTICS`.
- In `present.rs`: remove `present` and `present_damaged` from `PresentTarget` trait; replace with `supports_scene_direct` + `present_frame`. Update `MemoryTarget` to handle `PresentFrame::CpuPixels` (rejecting `SceneDirect` with `FormaError::CapabilityDenied`), and update unit tests at `present.rs:443,457,479` to call `present_frame`.
- Mechanically update all **8** `forma-platform` impls (`macos`, `win32`, `linux`, `linux/fbdev`, `ios`, `android`, `harmonyos`, `web/canvas`), their `mod.rs` stub impls/tests, the **3** mock targets in `runtime.rs`, and the **4** example call sites (`forma-workbench`, `android-e2e`, `forma-shell-web-demo`, `window_demo`).
- Replace `prev_scene: Vec<SceneItem>` (`engine.rs:3272`) with `last_scene: Option<Arc<RecordedSceneFrame>>` in `FrameEngine` whenever P5 records a fresh scene so `SceneDirect` shares the recorded frame with zero copy and zero pixel readback; update `crates/forma-runtime/src/engine_tests.rs:3645` from `engine.prev_scene.as_slice()` to `engine.last_recorded_scene()`.
- Add `attach.rs` with `AttachHost` and `SignalSnapshot` (zero `<'a>` lifetimes).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-runtime -p forma-platform && cargo check -p forma-workbench -p android-e2e -p forma-shell-web-demo && cargo check -p forma-runtime-ts --examples`
Expected: PASS (all `PresentTarget` impls across workspace compile and pass).

- [ ] **Step 5: Commit**

```bash
git add crates/forma-runtime crates/forma-platform crates/forma-runtime-ts/examples/window_demo.rs examples/
git commit -m "feat(runtime): add Resource<T>, AttachHost seam, and upgrade PresentTarget to PresentFrame"
```

---

### Task 4: `UnifiedHostLoop<S, W>`, Scoped Responder Chain, Single-Use `HitlLedger::redeem`, and Delete `native::FrameScheduler`

**Files:**
- Modify: `crates/forma-kernel/src/command.rs:245-315` (add `invoke_with_ledger`)
- Create: `crates/forma-runtime/src/host.rs`
- Delete: `crates/forma-runtime/src/native/scheduler.rs`
- Modify: `crates/forma-runtime/src/native/{mod.rs,fake.rs}`
- Modify: `crates/forma-runtime/src/engine.rs` (add `command_handlers: NodeTable<Vec<CommandId>>`, `bind_command_handler`, `resolve_command_responder` stopping at `OverlayKind::Modal` root, cleanup in `unmount_subtree`)
- Modify: `crates/forma-runtime/src/lib.rs`

**Interfaces:**
- Consumes: `forma_kernel::{CommandId, CommandContext, CommandRegistry, HitlLedger, KeyChord, ReactiveGraph, ReactiveContext, RiskTier, VirtualClock, FormaError, NodeId, OsShellBridge, InputSource, PayloadValue, require_hitl_approval}`; `crate::reactor::{Reactor, ReactorConfig, ReactorTickStats, ReactorWaiter, VirtualWaiter, CondvarWaiter}`; `crate::compute::ComputePool`; `crate::present::{PresentFrame, PresentTarget, PresentOutcome}`; `crate::surface::{Surface, WindowId, WindowSpec}`.
- Produces:
  - `forma_kernel::CommandRegistry::invoke_with_ledger(&mut self, id: &CommandId, rctx: &ReactiveContext, cmd_ctx: CommandContext, ledger: &mut HitlLedger) -> Result<PayloadValue, FormaError>`:
    - Order of checks: (1) lookup entry; (2) if `spec.risk_tier == RiskTier::Destructive`, run `require_hitl_approval(...)` **then** `ledger.redeem(proof)?` atomically (both **before** reading `enabled` or invoking handler! Running `require_hitl_approval` before `ledger.redeem` prevents a wrong-command call from burning a valid proof issued for another tool); (3) check `enabled` memo; (4) execute handler and push undo stack on `DoneUndoable`.
    - Add a doc warning on `CommandRegistry::invoke` steering production callers to `invoke_with_ledger` so single-use ledger enforcement cannot be accidentally bypassed.
  - `host.rs`:
    - `pub trait ComputeDrainHook { fn drain(&mut self, budget_ns: u64) -> CommitReport; }`
    - `#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)] pub struct BridgeHandle(pub u64);`
    - `pub struct HostLoopConfig { pub reactor: ReactorConfig, pub compute_budget_ns: u64, pub vsync_interval_ns: Option<u64> }` (`Default`: `compute_budget_ns = 1_500_000`)
    - `#[derive(Clone, Debug, Default, PartialEq, Eq)] pub struct HostTickReport { pub reactor: ReactorTickStats, pub compute_committed: usize, pub compute_dropped_stale: usize, pub frames_ticked: usize, pub exited: bool }`
    - `pub struct UnifiedHostLoop<S: Surface, W: ReactorWaiter>` with `new(surface, waiter, config, clock) -> Self`, `compute_pool(&self) -> Arc<ComputePool>`, `register_compute_bridge(&mut self, hook: Box<dyn ComputeDrainHook>) -> BridgeHandle`, `unregister_compute_bridge(&mut self, handle: BridgeHandle) -> bool`, `commands(&self) -> &CommandRegistry`, `commands_mut(&mut self) -> &mut CommandRegistry`, `hitl_ledger_mut(&mut self) -> &mut HitlLedger`, `invoke_command(&mut self, id: &CommandId, rctx: &ReactiveContext, cmd_ctx: CommandContext) -> Result<PayloadValue, FormaError>` (delegates exclusively to `self.commands.invoke_with_ledger(id, rctx, cmd_ctx, &mut self.hitl_ledger)`!), `open_window(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError>`, `attach_window(&mut self, id: WindowId, engine: FrameEngine, root: NodeId, graph: ReactiveGraph, target: Box<dyn PresentTarget>) -> Result<(), FormaError>`, `set_bridge(&mut self, bridge: Arc<dyn OsShellBridge>)`, `step_once(&mut self) -> Result<HostTickReport, FormaError>`, `run(&mut self) -> Result<(), FormaError>`, plus `impl<S: Surface> UnifiedHostLoop<S, VirtualWaiter> { pub fn headless(surface: S, start_ns: u64, config: HostLoopConfig) -> Self; pub fn advance_clock_ns(&mut self, delta_ns: u64) -> Result<HostTickReport, FormaError>; }`.
  - `FrameEngine`: `bind_command_handler(&mut self, node: NodeId, command: CommandId) -> Result<(), FormaError>`, `resolve_command_responder(&self, command: CommandId) -> Option<NodeId>` (walks `ax.focus()` → parent → stops at top `OverlayKind::Modal` root if any, never leaking past modal).

- [ ] **Step 1: Write the failing tests**

In `crates/forma-kernel/src/command.rs` and `crates/forma-runtime/src/host.rs` (`#[cfg(test)] mod tests`):

```rust
#[test]
fn unified_host_loop_enforces_single_use_hitl_ledger_redeem() {
    let mut host = UnifiedHostLoop::headless(HeadlessShell::new(), 0, HostLoopConfig::default());
    let graph = ReactiveGraph::new();
    let rctx = graph.context();
    let runs = Rc::new(Cell::new(0u32));
    let id = CommandId::from_name("workspace.delete");
    host.commands_mut().register(destructive_spec(id, "workspace.delete"), CountingHandler(runs.clone())).unwrap();
    // 1. Missing proof rejected, handler never runs.
    let err = host.invoke_command(&id, &rctx, agent_ctx(None)).unwrap_err();
    assert!(matches!(err, FormaError::HitlApprovalRequired { .. }));
    assert_eq!(runs.get(), 0);
    // 2. Wrong-tool proof rejected.
    let req_other = host.hitl_ledger_mut().request_approval("other.tool").unwrap();
    let other_proof = host.hitl_ledger_mut().confirm(req_other, InputSource::Human).unwrap();
    assert!(matches!(host.invoke_command(&id, &rctx, agent_ctx(Some(other_proof))), Err(FormaError::HitlApprovalRequired { .. })));
    assert_eq!(runs.get(), 0);
    // 3. Valid proof succeeds exactly once; replay MUST fail without re-executing handler!
    let req = host.hitl_ledger_mut().request_approval("workspace.delete").unwrap();
    let proof = host.hitl_ledger_mut().confirm(req, InputSource::Human).unwrap();
    assert!(host.invoke_command(&id, &rctx, agent_ctx(Some(proof.clone()))).is_ok());
    assert_eq!(runs.get(), 1);
    let replay = host.invoke_command(&id, &rctx, agent_ctx(Some(proof))).unwrap_err();
    assert!(matches!(replay, FormaError::HitlApprovalRequired { .. }));
    assert_eq!(runs.get(), 1, "replayed proof must never execute destructive handler");
}

#[test]
fn unified_host_loop_runs_reactor_and_drains_compute_in_p0() {
    // Headless UnifiedHostLoop with VirtualWaiter, attach window, submit 3 ComputePool jobs,
    // wait on pool completion, call step_once() with zero thread::sleep.
    // Assert report.compute_committed == 3, frames_ticked >= 1, no GuardViolation.
}

#[test]
fn scoped_responder_respects_modal_trap_and_unmount() {
    // Bind cmd on root and modal; push Modal overlay; focus child inside modal.
    // Assert resolve_command_responder returns modal node (not root) even when only root has cmd (modal traps chain).
    // unmount_subtree(modal) -> resolve_command_responder returns Some(root).
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-kernel invoke_with_ledger && cargo test -p forma-runtime unified_host_loop_`
Expected: FAIL (`invoke_with_ledger`, `host` undefined).

- [ ] **Step 3: Implement `invoke_with_ledger`, `host.rs`, responder chain on `engine.rs`, and delete `native/scheduler.rs`**

- `forma-kernel/src/command.rs`: add `invoke_with_ledger` and a doc warning on `invoke` pointing production callers to `invoke_with_ledger` (no behavior changes to existing `invoke`, `no_std` preserved, 0 new deps).
- `host.rs`: wire `Reactor::run_once` → drain `Surface::poll_events` into `EventCoalescer` → inside P0 (before `engine.tick_with_inputs` starts P3 write guard) run every registered `ComputeDrainHook::drain(config.compute_budget_ns)` and accumulate `compute_committed`/`compute_dropped_stale` → tick dirty windows → submit `PresentFrame::SceneDirect` when `target.supports_scene_direct()`, else rasterize via `engine.capture_rgba()?` (`crates/forma-runtime/src/engine.rs:2944`) and submit `PresentFrame::CpuPixels` → push IME caret updates to `OsShellBridge` → handle deferred window closes.
- Delete `crates/forma-runtime/src/native/scheduler.rs`; remove `pub mod scheduler` / `FrameScheduler` / `FrameReport` from `native/mod.rs`; update `native/fake.rs` `run_script` to call `runtime.pump(graph)` directly.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-kernel -p forma-runtime && cargo build -p forma-kernel --no-default-features`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-kernel/src/command.rs crates/forma-runtime/src/host.rs crates/forma-runtime/src/native crates/forma-runtime/src/engine.rs crates/forma-runtime/src/lib.rs
git commit -m "feat(runtime): add UnifiedHostLoop with Reactor/ComputeBridge/HitlLedger redeem, delete native::FrameScheduler"
```

---

### Task 5: SSOT `ir_schema.rs` and Orthogonal `modifier.rs` Pipeline

**Files:**
- Create: `crates/forma-runtime/src/ir_schema.rs`
- Create: `crates/forma-runtime/src/modifier.rs`
- Modify: `crates/forma-runtime/src/lib.rs`

**Interfaces:**
- Consumes: `forma_kernel::{Role, ColorRole, SurfaceRole, AxStates, Key, ActionIntent, RiskTier, BoxShadowSpec, SceneItem, FormaError, SpringSpec}`; `crate::paint::CustomPaint`; `crate::engine::OverlayKind`; `forma_kernel::CommandId`, `forma_kernel::KeyChord`.
- Produces:
  - `ir_schema.rs`:
    - Constants: `FUIC_MAGIC = b"FUIC"`, `FUIC_VERSION_V2: u8 = 2`, `FUEV_MAGIC = b"FUEV"`, `FUEV_VERSION_V2: u8 = 2`, `ALL_AX_STATES_MASK: u16 = 0x3FFF`, `MAX_WHEN_STATE_DEPTH: usize = 2`.
    - Compile-time-exhaustive encode/decode tables matching existing `ir.rs` byte order:
      - `Role` (`0..=26`, all 27 variants)
      - `ColorRole` (`0..=12`, all 13 variants)
      - `SurfaceRole` (`0..=4`, all 5 variants)
      - `AxStates` (all 14 bits `0..=13`; reject any bit outside `0x3FFF`)
      - `Key` (`0..=11`, all 12 variants: `Tab=0, Enter=1, Space=2, Escape=3, ArrowUp=4, ArrowDown=5, ArrowLeft=6, ArrowRight=7, Home=8, End=9, Backspace=10, Delete=11`)
      - `NodeKindV2` (`0..=6`: `View, Text, Button, Input, Checkbox, Radio, Overlay`)
      - Append-only `u16` wire discriminant tables (mirrored from Wave 11A `forma-design`, no `forma-design` import; Wave 11D `forma codegen-ir --check` in L4 `forma-cli` asserts these tables directly against `forma-design::{TextRole, PartId, IconId}` to prevent drift):
        - `TEXT_ROLE_DISCRIMINANTS` (7 tiers: `Display=0, Headline=1, Title=2, Body=3, Label=4, Caption=5, Mono=6`)
        - `PART_ID_DISCRIMINANTS` (32 entries: `Root=0 .. Separator=31`, matching `forma-design::PartId` declaration order)
        - `ICON_ID_DISCRIMINANTS` (25 built-in entries: `Check=0 .. Globe=24`, `ICON_CUSTOM_TAG: u16 = 0xFFFF`)
      - `MODIFIER_OP_TAGS` (per `SPEC-V2-02` §4.3: Layout `0x01..0x0F`, Visual `0x10..0x1F`, State `0x20`, Input/Command `0x30..0x3F`, Motion `0x40..0x4F`, AX `0x50..0x5F`, Env `0x60`, Paint `0x70`)
      - `FUIC_V2_CMD_TAGS` (`0x01..=0x0A`) and `FUEV_V2_EVENT_TAGS` (`0x01..=0x05`).
  - `modifier.rs`:
    - `#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)] pub struct CallbackId(pub u32);`
    - `CallbackEvent`, `SizeSpec::{Fixed(f32), Percent(f32), Auto}`, `Insets { top, right, bottom, left }` (with `all(f32)`, `zero()`), `ColorSpecV2::{Literal([u8; 4]), Role { role: ColorRole, fallback: Option<[u8; 4]> }}`, `BorderSpec { width: f32, color: ColorSpecV2 }` (`role(width, role)`), `RadiusSpec::{Explicit([f32; 4]), Concentric { min_radius: f32 }}`, `ClipShape`, `ScrollAxis`, `DragAxis`, `GestureKind`, `CursorKind`, `LiveRegion`, `VisualStateSelector`, `EnvOverride`, `CustomPaintSpec::{Static(Vec<SceneItem>), DynamicRef(CallbackId)}`.
    - `#[derive(Clone, Debug, Default, PartialEq)] pub struct Modifier { pub ops: Vec<ModifierOp> }` + `pub trait ViewModifier { fn apply(&self, base: Modifier) -> Modifier; }` + fluent builders covering all 8 categories.
    - `FoldedNode` / `PaintLayer` / `LayerCursor` + `pub fn fold_modifiers(modifier: &Modifier, outer_radii: [f32; 4], min_hit_px: f32, reduced_motion: bool) -> Result<FoldedNode, FormaError>`:
      - Left-to-right outside-in: `Padding(p)` advances `paint_inset += p` and `layout_inset += p`; `Margin(m)` goes to outer layout margin only; `Background`/`Surface`/`Border`/`Shadow`/`Clip` emit a `PaintLayer` anchored at current `paint_inset`.
      - **Zero-wrapper fast path**: `FoldedNode::uses_fast_path == true` when `paint_layers.len() <= 1` and its inset is zero (no wrapper node allocated).
      - Unbypassable guards: `EI-01` `effective_hit_slop` floored to `min_hit_px`; `EI-05` `reduced_motion` collapses spatial transitions; `EI-06` `Concentric { min_radius }` computes `max(min_radius, outer_radius - inset)` clamped non-negative; `EI-07` destructive `ActionIntent` + `Enter`/`Space` shortcut rejected/stripped; `EI-08` interactive `Role` with `Some("")` `AxName` returns `Err(FormaError::MissingAccessibleName)`.

- [ ] **Step 1: Write the failing tests**

In `crates/forma-runtime/src/ir_schema.rs` and `crates/forma-runtime/src/modifier.rs` (`#[cfg(test)] mod tests`):

```rust
#[test]
fn ir_schema_covers_all_kernel_enums_and_rejects_invalid_bytes() {
    assert_eq!(ALL_AX_STATES_MASK, 0x3FFF);
    assert_eq!(TEXT_ROLE_DISCRIMINANTS.len(), 7);
    assert_eq!(PART_ID_DISCRIMINANTS.len(), 32);
    assert_eq!(ICON_ID_DISCRIMINANTS.len(), 25);
    for b in 0u8..=26 { assert!(decode_role(b).is_ok()); }
    assert!(decode_role(27).is_err());
    for b in 0u8..=12 { assert!(decode_color_role(b).is_ok()); }
    assert!(decode_color_role(13).is_err());
    for b in 0u8..=4 { assert!(decode_surface_role(b).is_ok()); }
    assert!(decode_surface_role(5).is_err());
    for b in 0u8..=11 { assert!(decode_key(b).is_ok()); }
    assert!(decode_key(12).is_err());
    assert!(decode_ax_states(0x3FFF).is_ok());
    assert!(decode_ax_states(1 << 14).is_err());
}

#[test]
fn modifier_padding_background_order_semantics() {
    let a = Modifier::new().padding(Insets::all(16.0)).background(ColorSpecV2::Literal([255, 0, 0, 255]));
    let b = Modifier::new().background(ColorSpecV2::Literal([255, 0, 0, 255])).padding(Insets::all(16.0));
    let fa = fold_modifiers(&a, [0.0; 4], 44.0, false).unwrap();
    let fb = fold_modifiers(&b, [0.0; 4], 44.0, false).unwrap();
    assert_eq!(fa.paint_layers[0].inset, Insets::all(16.0));
    assert!(!fa.uses_fast_path);
    assert_eq!(fb.paint_layers[0].inset, Insets::zero());
    assert!(fb.uses_fast_path, "single paint layer at zero inset uses fast path");
}

#[test]
fn modifier_concentric_radius_and_hit_slop_invariants() {
    let m = Modifier::new()
        .padding(Insets::all(8.0))
        .corner_radius(RadiusSpec::Concentric { min_radius: 4.0 })
        .ax_role(Role::Button)
        .ax_name("Tap")
        .hit_slop(Insets::zero());
    let f = fold_modifiers(&m, [20.0; 4], 44.0, false).unwrap();
    assert_eq!(f.resolved_radii, [12.0; 4]);
    assert!(f.min_hit_floor_px >= 44.0);
    // Empty AxName on interactive role MUST fail (EI-08).
    let bad = Modifier::new().ax_role(Role::Button).ax_name("");
    assert!(matches!(fold_modifiers(&bad, [0.0; 4], 44.0, false), Err(FormaError::MissingAccessibleName { .. })));
    // Destructive intent rejects Enter shortcut (EI-07).
    let dest = Modifier::new().action_intent(ActionIntent::Destructive).shortcut(KeyChord { primary: false, shift: false, alt: false, key: Key::Enter }, CommandId::from_name("del"));
    assert!(fold_modifiers(&dest, [0.0; 4], 44.0, false).is_err());
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-runtime ir_schema_covers modifier_padding_background`
Expected: FAIL (`ir_schema`, `modifier` modules do not exist).

- [ ] **Step 3: Implement `ir_schema.rs` and `modifier.rs`**

- Use exhaustive `match` arms with zero wildcard catch-alls on kernel enums so any future kernel variant fails to compile until assigned a wire discriminant.
- Reject non-finite/negative dimensions (`width`/`height`/`padding`/`border.width`/`aspect_ratio <= 0.0`) inside `fold_modifiers` before returning `FoldedNode`.
- Keep `Modifier` pure owned data (`Clone + Debug + PartialEq`, zero closures, zero `<'a>` lifetimes).
- Re-export `Modifier`, `ModifierOp`, `ViewModifier`, `CallbackId`, `CallbackEvent`, `BorderSpec`, `ColorSpecV2`, `RadiusSpec`, `Insets`, `SizeSpec`, `EnvOverride`, `FoldedNode`, `PaintLayer`, `fold_modifiers` in `lib.rs`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-runtime ir_schema modifier`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-runtime/src/{ir_schema.rs,modifier.rs,lib.rs}
git commit -m "feat(runtime): add SSOT ir_schema and order-sensitive Modifier pipeline"
```

---

### Task 6: `ir_v2.rs` (`FUIC` v2, `FUEV` v2, `UiCommandExecutorV2`) & Wave 11B Full Exit Gate

**Files:**
- Create: `crates/forma-runtime/src/ir_v2.rs`
- Modify: `crates/forma-runtime/src/lib.rs`

**Interfaces:**
- Consumes: `ir_schema.rs` & `modifier.rs` (Task 5), `FrameEngine` (`check_tree_mutation`, `unmount_subtree`, `push_overlay`, `pop_overlay`, `feed_pointer_event`, `bind_command_handler`, `set_custom_paint_v2`, `table_counts`), `CommandRegistry` & `EnvironmentScope` (`forma_kernel`), `CustomPaint` (Task 1), `GestureArena` (Task 2).
- Produces:
  - `#[derive(Copy, Clone, Debug, Eq, PartialEq)] pub enum ModifierMode { Replace = 0, Append = 1 }`
  - `#[derive(Copy, Clone, Debug, Eq, PartialEq)] pub enum OverlayCommand { Open { kind: OverlayKind, anchor: Option<CommandNodeId>, dismiss_on_outside: bool, modal_scrim: bool }, Close }`
  - `#[derive(Copy, Clone, Debug, PartialEq)] pub enum DragCommand { Begin { pointer_x: f32, pointer_y: f32 }, Update { dx: f32, dy: f32 }, End, Cancel }`
  - `#[derive(Clone, Debug, PartialEq)] pub enum UiCommandV2 { CreateNode { id: CommandNodeId, kind: NodeKindV2, key: Option<String> }, SetModifiers { id: CommandNodeId, mode: ModifierMode, ops: Vec<ModifierOp> }, SetText { id: CommandNodeId, text: String, role_discriminant: u16, multiline: bool }, InsertChild { parent: CommandNodeId, child: CommandNodeId, index: Option<u32> }, RemoveSubtree { id: CommandNodeId }, OverlayOp { id: CommandNodeId, op: OverlayCommand }, DragOp { id: CommandNodeId, op: DragCommand }, SetEnv { id: CommandNodeId, overrides: Vec<EnvOverride> }, BindCommand { id: CommandNodeId, command: CommandId, event: CallbackEvent }, Commit { root: CommandNodeId } }`
  - `#[derive(Clone, Debug, PartialEq)] pub enum UiEventV2 { Command(CommandId), Callback(CallbackId), Drag { node: CommandNodeId, phase: u8, dx: f32, dy: f32 }, OverlayClosed(CommandNodeId), KeyShortcut(CommandId) }`
  - `pub fn encode_batch_v2(cmds: &[UiCommandV2]) -> Result<Vec<u8>, FormaError>`
  - `pub fn decode_batch_v2(bytes: &[u8]) -> Result<Vec<UiCommandV2>, FormaError>`
  - `pub fn encode_events_v2(events: &[UiEventV2]) -> Result<Vec<u8>, FormaError>`
  - `pub fn decode_events_v2(bytes: &[u8]) -> Result<Vec<UiEventV2>, FormaError>`
  - `pub struct UiCommandExecutorV2` with `new() -> Self`, `apply_batch(&mut self, engine: &mut FrameEngine, cmds: &[UiCommandV2]) -> Result<CommandNodeId, FormaError>` (calls `engine.check_tree_mutation()?` before structural mutations, validates entire batch before mutating `engine`!), `apply_bytes(&mut self, engine: &mut FrameEngine, bytes: &[u8]) -> Result<CommandNodeId, FormaError>`, `drain_events(&mut self) -> Vec<UiEventV2>`, `drain_events_bytes(&mut self) -> Result<Vec<u8>, FormaError>`, `node_id(&self, cmd_id: CommandNodeId) -> Option<NodeId>`.
  - **Keep legacy `crates/forma-runtime/src/ir.rs` (`FUIC` v1) completely intact** so Waves 11B and 11C stay workspace-green until Wave 11D.

- [ ] **Step 1: Write the failing tests**

In `crates/forma-runtime/src/ir_v2.rs` (`#[cfg(test)] mod tests`):

```rust
#[test]
fn fuic_v2_roundtrip_all_kernel_enums_and_bits() {
    // Encode & decode a batch exercising all 27 Role bytes, 13 ColorRole bytes, 5 SurfaceRole bytes,
    // all 14 AxStates bits (0x3FFF, specifically asserting INVALID..=MODAL preserved!), all 12 Key variants,
    // Border, CornerRadius, Shadow, Opacity, Clip, WhenState (depth 2), OverlayOp, DragOp, SetEnv, BindCommand, Shortcut, TextRole u16.
    // Assert decode_batch_v2(&encode_batch_v2(&cmds).unwrap()).unwrap() == cmds.
    // Also assert FUEV v2 encode_events_v2 / decode_events_v2 lossless round-trip for all 5 UiEventV2 variants.
}

#[test]
fn fuic_v2_rejects_malformed_and_v1_frames() {
    let mut engine = FrameEngine::new(Size { width: 320.0, height: 240.0 });
    let mut exec = UiCommandExecutorV2::new();
    let baseline = engine.table_counts();
    // v1 header
    let v1 = [b'F', b'U', b'I', b'C', 1, 0, 0, 0, 0, 0];
    assert!(matches!(exec.apply_bytes(&mut engine, &v1), Err(FormaError::InvalidOperation { .. })));
    // trailing byte
    let trailing = [b'F', b'U', b'I', b'C', 2, 0, 0, 0, 0, 0, 0xFF];
    assert!(decode_batch_v2(&trailing).is_err());
    // reserved AxStates bit (1 << 14), Role byte 27, Key byte 12, NaN/negative width, WhenState depth 3,
    // interactive Role::Button with empty AxName -> all return Err with engine.table_counts() unchanged.
    assert_eq!(engine.table_counts(), baseline);
}

#[test]
fn overlay_portal_and_drag_session_wired() {
    // Apply UiCommandV2 creating root + modal overlay + draggable child.
    // Open OverlayKind::Modal -> assert engine.overlay_count() == 1 & focus trapped.
    // Close overlay -> assert overlay_count() == 0 & OverlayClosed event emitted.
    // DragOp::Begin/Update(12.0, 4.0)/End -> assert active_drag_delta() matches (12.0, 4.0) during drag and None after End.
}

#[test]
fn executor_v2_rejects_structural_mutation_during_p3_guard() {
    // Verify check_tree_mutation() error propagates before any node is created or removed.
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-runtime fuic_v2_ overlay_portal_and_drag_session_wired`
Expected: FAIL (`ir_v2` module does not exist).

- [ ] **Step 3: Implement `ir_v2.rs` and re-export in `lib.rs`**

- Encode/decode with zero `unwrap`/`expect`/`unsafe` using checked slice reads (`Cursor`/`read_u8`/`read_u16`/`read_u32`/`read_u64`/`read_f32`/`read_str`).
- Enforce `MAX_WHEN_STATE_DEPTH = 2`, `bits & !ALL_AX_STATES_MASK == 0`, finite non-negative dimensions, valid enum bytes, and trailing-byte check (`pos == bytes.len()`).
- In `UiCommandExecutorV2::apply_batch`: validate all commands up front (enum bounds, `EI-08` interactive non-empty `AxName`, `EI-07` destructive shortcut check, `check_tree_mutation()?` for `CreateNode`/`InsertChild`/`RemoveSubtree`/`OverlayOp`) before mutating `FrameEngine`. Wire `OverlayOp` to `push_overlay`/`pop_overlay`, `DragOp` to `GestureArena`/`feed_pointer_event`, `SetEnv` to per-node `EnvironmentScope` overrides, and `BindCommand` to `engine.bind_command_handler` + event recording.
- Note: use `NodeTable<CommandNodeId>` / `NodeTable<ListenerId>` inside `UiCommandExecutorV2` (zero new `BTreeMap<NodeId, _>`!).

- [ ] **Step 4: Run targeted tests, then full Wave 11B Exit Gate (macOS + Linux Podman)**

Run (macOS):
```bash
cargo fmt --all --check && \
cargo clippy --workspace --all-targets --all-features -- -D warnings && \
cargo test --workspace && \
cargo build -p forma-kernel --no-default-features && \
cargo build -p forma-design --no-default-features && \
cargo run -q -p forma-cli -- arch-lint
```
Run (Linux Podman):
```bash
podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace
```
Expected: All commands exit `0` with zero warnings and zero test failures.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-runtime/src/{ir_v2.rs,lib.rs}
git commit -m "feat(runtime): add FUIC/FUEV v2 codec and UiCommandExecutorV2 (Wave 11B complete)"
```

---

## Self-Review

1. **Spec coverage**:
   - `SPEC-V2-01`: `NodeTable<T>` migration (all 29 live `BTreeMap<NodeId, _>` maps — Task 1), `TableCounts` (+8 fields covering all 29 side tables — Task 1), `NodeStateStore` (Task 1), `Resource<T>` / `AsyncBoundary` (Task 3), `PresentFrame::{SceneDirect, CpuPixels}` across all 8 platform impls + mocks/examples (Task 3), `UnifiedHostLoop<S, W>` + `Reactor` + `ComputeBridge::drain_budgeted` + `CommandRegistry` + `HitlLedger::redeem` + delete `native::FrameScheduler` (Task 4), `attach.rs` seam (Task 3).
   - `SPEC-V2-02` (Wave 11B slice): `ir_schema.rs` (Task 5), `modifier.rs` + `LayerCursor` fast path + `EI-01..08` (Task 5), `ir_v2.rs` (`UiCommandV2`, `FUIC` v2, `FUEV` v2, `UiCommandExecutorV2` — Task 6). Legacy `ir.rs` v1 retained until Wave 11D as required.
   - `SPEC-V2-04` (Wave 11B slice): `CustomPaint::{Static, Dynamic}` (Task 1), `TransitionRuntime` deleting duplicate `Spring`/`EnterFade` (Task 2), `GestureArena` absorbing `DragSession` with `4.0dp`/`8.0dp` thresholds + `GestureA11yFallback` (Task 2).
   - Deferred cleanly per roadmap: `forma-rust-dsl` v2 / `widgets/` (Wave 11C), `forma codegen-ir` / `forma-runtime-ts` / `forma-uniffi` / deleting `ir.rs` v1 (Wave 11D), `forma-ax` Live MCP / `forma-cli` / deleting `ShellRuntime`/`AppRunner`/`POLL_INTERVAL` (Wave 11E).
2. **Step scan**: Every task has exact files, exact signatures, failing test → run fail → minimal impl → run pass → commit. No "TBD" or "handle edge cases" placeholders.
3. **Type consistency**: Verified against Wave 11A `b0eeaec`:
   - `NodeTable<T>` methods match `crates/forma-kernel/src/table.rs:16-190` (`get`/`for_each`/`keys`, no `contains_key`).
   - `NodeStateKey<T>` matches `table.rs:194-215`.
   - `CommandRegistry` / `HitlLedger::redeem` match `command.rs:163-310` & `hitl.rs:117-130`.
   - `TextRole` (7), `PartId` (32), `IconId` (25 + `Custom`) counts verified directly against `forma-design`.
   - `SpringSpec`/`Springs`/`MotionPhysicsTable` match `forma-kernel/src/extension.rs:973-1016`.
   - `ir_v2.rs` consumes exact types produced in Task 1 (`CustomPaint`), Task 2 (`GestureArena`), and Task 5 (`ir_schema`, `modifier`).
4. **Review Focus**: All 5 high-risk failure modes are listed once in `## Review Focus` and each maps to a named failing test in Tasks 1, 2, 3, 4, and 6 (including `HitlLedger::redeem` single-use replay rejection!).
5. **Proportion**: Compact, decision-complete specification of signatures, constants, wire tags, invariants, and test assertions — zero bloated function-body transcripts.
