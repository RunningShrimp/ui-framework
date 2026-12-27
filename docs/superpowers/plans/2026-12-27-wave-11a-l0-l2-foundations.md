# Wave 11A: L0 Kernel Pure Foundations, L1 CustomLayout & L2 Design Upgrades Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Land the complete Wave 11A foundation layer across `forma-kernel` (L0), `forma-layout` (L1), and `forma-design` (L2) so Wave 11B–11E can build the unified host loop, IR v2, compound widgets, forms, and live AX with zero duplicate contracts and zero new external dependencies.

**Architecture:** Push shared pure-data primitives (`NodeTable<T>`, `NodeStateKey<T>`, `EnvironmentScope`, `CommandRegistry`, canonical `SpringSpec`/`Springs`/`MotionPhysicsTable`, `AxRelation`, `pointer_id`) down into L0 `forma-kernel` (`no_std + alloc`, 0 ext deps). Add pure P3-safe `CustomLayout` and migrate `StyleTable`/`LayoutCacheTable` onto `NodeTable<T>` in L1 `forma-layout` (updating downstream callers atomically). Complete L2 `forma-design` (`no_std + alloc`, 0 ext deps) with DTCG 2025.10 color/composite parsing, `ExtendedColors.info`, `IconRegistry`, 7-tier `TextRole`, `PartId`/`PartStyle`/`PaintTokens`, `ComponentMeta`, and `FormSchema`/`export_json_schema`.

**Tech Stack:** Rust 2024 workspace (11 core crates), `core` + `alloc` (`no_std` for `forma-kernel` & `forma-design`), `taffy 0.9` (`no_std` in `forma-layout`), `cargo fmt`, `cargo clippy`, `cargo test`, `forma-cli arch-lint`.

**Spec:**
- `docs/adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md`
- `docs/sdd/v2/README.md`
- `docs/sdd/v2/IMPLEMENTATION-ROADMAP.md`
- `docs/sdd/v2/SPEC-V2-01-KERNEL-ENVIRONMENT-AND-UNIFIED-HOST.md` (Tasks 1–3)
- `docs/sdd/v2/SPEC-V2-03-COMPOUND-WIDGETS-SLOTS-AND-DTCG.md` (Tasks 6–7)
- `docs/sdd/v2/SPEC-V2-04-FORMS-MOTION-AND-ESCAPE-HATCHES.md` (Tasks 4, 5, 8)
- `docs/sdd/v2/SPEC-V2-05-CLI-RECIPES-WORKBENCH-AND-LIVE-AX.md` (Task 7 `meta.rs`)

## Global Constraints

- **Worktree baseline**: `.forma/worktrees/dx-v2-redesign` (`fab9c7f`, rebased on Wave 10 `6d089c4`).
- **11 core crates locked (`ADR-018`)**: L0 `forma-kernel` (0 sibling deps); L1 `forma-layout`/`forma-text`/`forma-render` (kernel only, no cross-deps); L2 `forma-design` (kernel only); L3 `forma-runtime`/`forma-platform`/`forma-rust-dsl`/`forma-runtime-ts`; L4 `forma-ax`/`forma-cli`.
- **Zero new external deps workspace-wide**: `forma-kernel` and `forma-design` remain **0 external deps** and compile cleanly with `--no-default-features` (`core + alloc`).
- **No `unsafe` / no panics**: `unsafe_code = deny` workspace-wide (only existing ADR-008/011/018 FFI points untouched); library code forbids `unwrap`/`expect`; all errors use `forma_kernel::FormaError`.
- **Flat Rust API**: public APIs MUST NOT return borrowed lifetimes or `<'a>` iterators; `NodeId` is `Copy` generational handle; reactive handles (`Signal`, `Memo`, `Effect`, `Owner`, `EnvironmentScope`) are `Clone` non-`Copy` (`ADR-013`).
- **Immutable frame-loop constants**: `MAX_REACTIVE_DEPTH = 64`, `MAX_LAYOUT_PASSES = 4`, `LAYOUT_HYSTERESIS_DP = 4.0`, `DirtyFlags`; P3–P7 forbid Signal writes and node add/remove; interactive nodes require `Role` + non-empty `AccessibleName`; `EI-01..08` unbypassable.
- **Wave 11A exit verification**:
  - `cargo build -p forma-kernel --no-default-features`
  - `cargo build -p forma-design --no-default-features`
  - `cargo fmt --all --check`
  - `cargo clippy --workspace --all-targets --all-features -- -D warnings`
  - `cargo test --workspace`
  - `cargo run -q -p forma-cli -- arch-lint`

## Review Focus

1. **Stale `NodeId` generation reuse & `NodeTable::retain` cleanup (Task 1)**: Inserting into a reused slot with a newer generation must keep `len()` accurate without ghost counts; `get`/`get_mut`/`remove` with the old generation must return `None` without touching the new occupant; `retain` dropping entries must decrement `len()` exactly once per removed entry.
2. **`EnvironmentScope` walk after middle-parent `Owner::dispose()` & value-based `EnvKeyId` matching (Task 2)**: Disposing a middle `Owner` cascades to descendants and clears `env_slots`, so reads on either disposed scope return `Err(FormaError::Disposed)` instead of silently falling back to `default_value()`; two separately constructed `EnvKey` values with equal `(TypeId, &'static str)` contents (non-merged pointers) must resolve to the same slot.
3. **`CommandRegistry` `Destructive` HITL guard & dynamic `enabled: Memo<bool>` (Task 3)**: `CommandRegistry::invoke` (keeping `SPEC-V2-01` §3.3.1 & `SPEC-V2-05` `commands.invoke` name) with `InputSource::Agent` calling a `RiskTier::Destructive` command without a valid tool-bound `HitlApprovalProof` returns `Err(FormaError::HitlApprovalRequired { tool })` — checked **before** `enabled`; flipping the backing `Signal<bool>` mid-session updates `is_enabled`, `invoke`, `project_menu_tree`, and `project_palette` immediately.
4. **`CustomLayout` non-finite/negative clamping & `StyleTable` migration parity (Task 5)**: `measure` returning `NaN`, `+INFINITY`, `-INFINITY`, or negative values clamps to finite `0.0` (never propagates `NaN` into Taffy); migrating `StyleTable` and `LayoutCacheTable` onto `NodeTable<T>` preserves all `forma-runtime` `unmount_subtree` baseline parity and updates every `.styles()` / `StyleTable` caller across `forma-runtime`, `forma-runtime-ts`, `forma-rust-dsl`, and `bindings/forma-uniffi`.
5. **`oklch`/`display-p3` out-of-gamut `no_std` color math & deterministic `export_json_schema` / exhaustive `TextRole` (Tasks 6–8)**: Pure `no_std` `color.rs` (adding `cbrt_f32`/`atan2_f32` in `crate::math`) maps extreme chroma `oklch` and wide-gamut `display-p3` into finite in-gamut `[u8; 4]` preserving lightness/hue; `export_json_schema` emits byte-identical sorted-key JSON while safely skipping `SyncRule::Custom` and `CrossFieldRule` closures; every `TypeScale { ... }` literal and `TextRole` match across the workspace compiles cleanly.

---

## File Structure Map

| Action | File | Responsibility |
| --- | --- | --- |
| Create | `crates/forma-kernel/src/table.rs` | `NodeTable<T>` dense generational O(1) table (zero `<'a>` iterators) + `NodeStateKey<T>` |
| Create | `crates/forma-kernel/src/env.rs` | `EnvKey<T>`, `EnvKeyId`, `Density`, `EnvironmentScope`, `ENV_RESOLVED_TOKENS`/`ENV_DISABLED`/`ENV_LOCALE`/`ENV_DENSITY` |
| Create | `crates/forma-kernel/src/command.rs` | `CommandId(u64)`, `KeyChord`, `CommandSpec`, `CommandContext`, `CommandOutcome`, `CommandSummary`, `CommandHandler`, `CommandRegistry` |
| Modify | `crates/forma-kernel/src/reactive.rs` | Add `parent: Option<Weak<OwnerCell>>` + `env_slots` to `OwnerCell`; clear on `dispose()`; expose `Owner::env()` |
| Modify | `crates/forma-kernel/src/extension.rs` | Replace 1-field `MotionPhysicsTable` stub with canonical `SpringSpec`, `Springs`, `MotionPhysicsTable` (presets, `validate`, `effective`, `Default`); keep `CommandTree`/`CommandItem` as read-only DTOs |
| Modify | `crates/forma-kernel/src/accesskit.rs` | Add `AxRelation::{DescribedBy, ErrorMessage}`, relation table, `set_relation`/`relation`, prune-on-`unregister` |
| Modify | `crates/forma-kernel/src/events.rs` | Add `pointer_id: u32` (default `0`) + `with_pointer_id`/`pointer_id` accessors on `UiEvent` |
| Modify | `crates/forma-kernel/src/lib.rs` | Declare & re-export `table`, `env`, `command`, `SpringSpec`, `Springs`, `AxRelation` |
| Create | `crates/forma-layout/src/custom.rs` | Pure P3-safe `CustomLayout`, `ChildPlacement`, `sanitize_size` |
| Modify | `crates/forma-layout/src/{lib.rs,world.rs,cache.rs}` | Export `custom`; migrate `StyleTable` and `LayoutCacheTable` maps to `NodeTable<T>` |
| Modify | `crates/forma-runtime/src/{scene.rs,geometry.rs,engine.rs,ir.rs}` | Update `StyleTable` call sites from `BTreeMap` API to `NodeTable` API (`geometry.rs:127`) |
| Modify | `crates/forma-runtime-ts/src/bridge.rs:2300` | Update `engine.styles().get(&marker)` → `engine.styles().get(marker)` |
| Modify | `crates/forma-rust-dsl/src/mount.rs:1213,1435,1523,1529,1727,1730` | Update `engine.styles().get(&...)` → `engine.styles().get(...)` |
| Modify | `bindings/forma-uniffi/src/layout.rs:171` | Build `StyleTable` via `NodeTable::insert` instead of `.collect()` |
| Create | `crates/forma-design/src/color.rs` | `oklch`/`oklab`/`display-p3`/`srgb-linear`/`srgb` → sRGB `[u8; 4]` with CSS Color 4 gamut mapping |
| Create | `crates/forma-design/src/icons.rs` | `IconId` (`#[non_exhaustive]`, 25 built-ins + `Custom(u32)`), `IconCmd`, `IconPath`, `IconRegistry` |
| Create | `crates/forma-design/src/meta.rs` | `ComponentMeta`, `PropMeta`, `PropKind`, `SlotMeta`, `PartMeta`, `BehaviorProbeMeta` |
| Create | `crates/forma-design/src/schema.rs` | `FormValue`, `FieldKind`, `BoolWidgetStyle`, `SelectOption`, `SyncRule`, `TextFormat`, `FieldSchema`, `CrossFieldRule`, `FormSchema`, `export_json_schema` |
| Modify | `crates/forma-design/src/math.rs` | Add pure `no_std` `cbrt_f32` and `atan2_f32` |
| Modify | `crates/forma-design/src/motion.rs` | Re-export kernel `SpringSpec`/`Springs`/`MotionPhysicsTable`; keep `sample`/`duration_ms`/`omega`/`spring_spec` free helpers (orphan-rule safe) |
| Modify | `crates/forma-design/src/dlp.rs` | Add `ExtendedColors.info`; expand `TypeScale` to 7 tiers; update `PackSpec::motion_table` + built-in macro `motion_table` + all 7 `TypeScale { ... }` literals |
| Modify | `crates/forma-design/src/resolution.rs` | Delete `INFO_LIGHT`/`INFO_DARK`; read `ext.info` directly |
| Modify | `crates/forma-design/src/dtcg.rs` | Upgrade `JsonVal::Arr(Vec<JsonVal>)`; structured colors + composite `typography`/`shadow`/`border` + `color.info` |
| Modify | `crates/forma-design/src/typography.rs` | Expand `TextRole` 3 → 7 (`Display`, `Headline`, `Title`, `Body`, `Label`, `Caption`, `Mono`) + `is_monospace` + 7-tier `TypeScale` metrics |
| Modify | `crates/forma-design/src/style.rs` | Add `BrandOverlay::{success, warning, info}` (applied in `resolve_with_brand`); add `PartId`, `PartStyle`, `PartStyleDelegate`, `PaintTokens`; delete duplicate `checkmark_polygon`; replace 3 `.standard_duration_ms` reads |
| Modify | `crates/forma-design/src/lib.rs` | Declare & re-export `color`, `icons`, `meta`, `schema`, `PartId`, `PartStyle`, `PartStyleDelegate`, `PaintTokens`, `sample`, `duration_ms` |
| Modify | `crates/forma-rust-dsl/tests/spec03_widgets.rs:185` | Update `CyberpunkStyle::motion_table` to return canonical `MotionPhysicsTable` |
| Modify | `examples/forma-workbench/src/addons.rs:635,670` | Update `CyberpunkWorkbenchStyle::motion_table` and add `info` to `ExtendedColors { ... }` literal |

---

### Task 1: `forma-kernel::table` (`NodeTable<T>` & `NodeStateKey<T>`)

**Files:**
- Create: `crates/forma-kernel/src/table.rs`
- Modify: `crates/forma-kernel/src/lib.rs`

**Interfaces:**
- Consumes: `crate::id::NodeId` (`Copy`, `{ index: u32, generation: u32 }`).
- Produces:
  - `pub struct NodeTable<T>` (manual `impl<T> Default for NodeTable<T>` — do **not** `#[derive(Default)]`, so no `T: Default` bound is added; `new() -> Self`, `with_capacity(cap: usize) -> Self`, `len(&self) -> usize`, `is_empty(&self) -> bool`, `get(&self, id: NodeId) -> Option<&T>`, `get_mut(&mut self, id: NodeId) -> Option<&mut T>`, `insert(&mut self, id: NodeId, value: T) -> Option<T>`, `remove(&mut self, id: NodeId) -> Option<T>`, `clear(&mut self)`, `retain(&mut self, f: impl FnMut(NodeId, &mut T) -> bool)`, `for_each(&self, f: impl FnMut(NodeId, &T))`, `for_each_mut(&mut self, f: impl FnMut(NodeId, &mut T))`, `keys(&self) -> alloc::vec::Vec<NodeId>`).
  - `for_each`, `for_each_mut`, `retain`, and `keys` iterate slots in ascending `index` order, reconstructing `NodeId { index, generation }` for each occupied slot.
  - `pub struct NodeStateKey<T: 'static>` (`const fn new(name: &'static str) -> Self`, `const fn name(&self) -> &'static str`).

- [ ] **Step 1: Write failing tests in `crates/forma-kernel/src/table.rs` (`#[cfg(test)] mod tests`)**

```rust
#[test]
fn node_table_rejects_stale_generation_on_get_and_remove() {
    let mut table = NodeTable::new();
    let v0 = NodeId { index: 2, generation: 0 };
    let v1 = NodeId { index: 2, generation: 1 };
    assert_eq!(table.insert(v0, 10), None);
    assert_eq!(table.len(), 1);
    assert_eq!(table.get(v1), None);
    assert_eq!(table.remove(v1), None);
    assert_eq!(table.len(), 1);
    // Replacing stale slot with newer generation keeps len accurate and returns None.
    assert_eq!(table.insert(v1, 20), None);
    assert_eq!(table.len(), 1);
    assert_eq!(table.get(v0), None);
    assert_eq!(table.get(v1), Some(&20));
    assert_eq!(table.remove(v0), None);
    assert_eq!(table.get(v1), Some(&20));
    assert_eq!(table.remove(v1), Some(20));
    assert!(table.is_empty());
}

#[test]
fn node_table_retain_and_for_each_drop_entries_without_ghost_counts() {
    let mut table = NodeTable::new();
    let a = NodeId { index: 0, generation: 1 };
    let b = NodeId { index: 3, generation: 2 };
    let c = NodeId { index: 5, generation: 0 };
    table.insert(a, 1);
    table.insert(b, 2);
    table.insert(c, 3);
    table.retain(|id, val| {
        *val *= 10;
        id != b
    });
    assert_eq!(table.len(), 2);
    assert_eq!(table.get(b), None);
    let mut seen = alloc::vec::Vec::new();
    table.for_each(|id, &val| seen.push((id, val)));
    assert_eq!(seen, alloc::vec![(a, 10), (c, 30)]);
    assert_eq!(table.keys(), alloc::vec![a, c]);
}

#[test]
fn node_state_key_is_const_and_exposes_name() {
    const KEY: NodeStateKey<u32> = NodeStateKey::new("test.state");
    assert_eq!(KEY.name(), "test.state");
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p forma-kernel table::tests`
Expected: FAIL (module `table` not declared / types missing).

- [ ] **Step 3: Implement `crates/forma-kernel/src/table.rs` and re-export in `crates/forma-kernel/src/lib.rs`**

Use `slots: Vec<Option<(u32, T)>>` and `len: usize` (`no_std + alloc`, zero `<'a>` iterators). Implement `impl<T> Default for NodeTable<T>` manually calling `Self::new()` (no `T: Default` bound). Iterate slots in ascending `index` order for `for_each`/`for_each_mut`/`retain`/`keys`, reconstructing `NodeId { index, generation }`. In `insert(id, value)`: resize with `None` if needed; if occupied with same `generation`, replace and return `Some(old)` without changing `len`; if occupied with different `generation`, overwrite slot and return `None` without changing `len`; if `None`, store `Some((id.generation, value))`, increment `len`, return `None`. In `remove(id)`: clear slot and decrement `len` only when `generation` matches. Add `pub mod table;` and `pub use table::{NodeStateKey, NodeTable};` in `lib.rs`.

- [ ] **Step 4: Run tests and `no_std` check**

Run: `cargo test -p forma-kernel table::tests && cargo build -p forma-kernel --no-default-features`
Expected: PASS and zero errors.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-kernel/src/table.rs crates/forma-kernel/src/lib.rs
git commit -m "feat(kernel): add NodeTable<T> and NodeStateKey<T>"
```

---

### Task 2: `forma-kernel::env` & `OwnerCell` Parent Chain

**Files:**
- Create: `crates/forma-kernel/src/env.rs`
- Modify: `crates/forma-kernel/src/reactive.rs:585-610,844-882,998-1025`
- Modify: `crates/forma-kernel/src/lib.rs`

**Interfaces:**
- Consumes: `Owner`, `ReactiveContext`, `Signal<T>`, `Memo<T>`, `ResolvedTokenSet`, `COLOR_ROLE_COUNT`, `FormaError`.
- Produces:
  - `pub struct EnvKey<T: Clone + PartialEq + 'static>` (`const fn new(name: &'static str, default_fn: fn() -> T) -> Self`, `const fn name(&self) -> &'static str`, `fn default_value(&self) -> T`, `fn type_id(&self) -> TypeId`, `fn id(&self) -> EnvKeyId`).
  - `pub struct EnvKeyId` (`Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash` comparing `(TypeId, &'static str)` by value).
  - `pub enum Density { Compact, Comfortable, Spacious }` (`Copy, Clone, Debug, Eq, PartialEq, Default` = `Comfortable`).
  - `pub struct EnvironmentScope` (`Clone`, non-`Copy`: `provide`, `provide_derived`, `get`, `lookup_signal`, `child`).
  - `Owner::env(&self) -> EnvironmentScope`.
  - Built-in keys: `ENV_RESOLVED_TOKENS: EnvKey<ResolvedTokenSet>`, `ENV_DISABLED: EnvKey<bool>`, `ENV_LOCALE: EnvKey<alloc::string::String>` (default `"en-US"`), `ENV_DENSITY: EnvKey<Density>`.

- [ ] **Step 1: Write failing tests in `crates/forma-kernel/src/env.rs` (`#[cfg(test)] mod tests`)**

```rust
#[test]
fn env_scope_propagates_reactively_and_middle_dispose_returns_disposed() {
    let g = ReactiveGraph::new();
    let root = g.owner();
    let mid = root.child().unwrap();
    let leaf = mid.child().unwrap();
    let density = root.env().provide(&ENV_DENSITY, Density::Comfortable).unwrap();
    let _mid_disabled = mid.env().provide(&ENV_DISABLED, true).unwrap();
    let observed = root.memo({
        let leaf_env = leaf.env();
        move |ctx| leaf_env.get(ctx, &ENV_DENSITY)
    }).unwrap();
    assert_eq!(observed.get(&g.context()).unwrap(), Density::Comfortable);
    assert!(leaf.env().get(&g.context(), &ENV_DISABLED).unwrap());
    density.set(Density::Compact).unwrap();
    assert_eq!(observed.get(&g.context()).unwrap(), Density::Compact);
    mid.dispose().unwrap();
    assert_eq!(mid.env().get(&g.context(), &ENV_DISABLED), Err(FormaError::Disposed));
    assert_eq!(leaf.env().get(&g.context(), &ENV_DENSITY), Err(FormaError::Disposed));
}

#[test]
fn env_key_id_matches_by_string_value_across_distinct_literals() {
    let k1: EnvKey<u32> = EnvKey::new("app.tenant", || 0);
    let leaked: &'static str = alloc::boxed::Box::leak(alloc::string::String::from("app.tenant").into_boxed_str());
    let k2: EnvKey<u32> = EnvKey::new(leaked, || 99);
    assert_ne!(k1.name().as_ptr(), k2.name().as_ptr());
    assert_eq!(k1.id(), k2.id());
    let g = ReactiveGraph::new();
    let env = g.owner().env();
    env.provide(&k1, 42).unwrap();
    assert_eq!(env.get(&g.context(), &k2).unwrap(), 42);
}

#[test]
fn env_scope_provide_derived_and_lookup_signal_work() {
    let g = ReactiveGraph::new();
    let env = g.owner().env();
    let base = env.provide(&ENV_DENSITY, Density::Compact).unwrap();
    let disabled_memo = env.provide_derived(&ENV_DISABLED, {
        let env = env.clone();
        move |ctx| Ok(env.get(ctx, &ENV_DENSITY)? == Density::Compact)
    }).unwrap();
    assert!(disabled_memo.get(&g.context()).unwrap());
    assert!(env.lookup_signal(&ENV_DENSITY).is_some());
    assert!(env.lookup_signal(&ENV_DISABLED).is_none());
    base.set(Density::Spacious).unwrap();
    assert!(!env.get(&g.context(), &ENV_DISABLED).unwrap());
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p forma-kernel env::tests`
Expected: FAIL (`env` module not declared).

- [ ] **Step 3: Extend `OwnerCell` in `reactive.rs` and implement `env.rs`**

In `reactive.rs`:
- Add `pub(crate) parent: Option<alloc::rc::Weak<OwnerCell>>` and `pub(crate) env_slots: RefCell<BTreeMap<crate::env::EnvKeyId, crate::env::EnvSlot>>` to `OwnerCell` (set `parent: None` in `ReactiveGraph::owner()`, `Some(Rc::downgrade(&self.core))` in `Owner::child()`).
- Make `OwnerCell` and `Owner::core` `pub(crate)` so `env.rs` walks `parent` without exposing internals.
- In `Owner::dispose()`: clear `self.core.env_slots.borrow_mut().clear()` after disposing children and nodes.
- Add `pub fn env(&self) -> crate::env::EnvironmentScope`.

In `env.rs`:
- Define `pub(crate) enum EnvSlot { Signal(alloc::boxed::Box<dyn core::any::Any>), Memo(alloc::boxed::Box<dyn core::any::Any>) }`.
- `provide` inserts `EnvSlot::Signal(Box::new(sig))`; returns `Err(FormaError::InvalidOperation { .. })` if the key already exists in *this* scope; returns `Err(FormaError::Disposed)` if disposed.
- `provide_derived` creates a `Memo<T>` on `self.owner` and stores `EnvSlot::Memo(Box::new(memo))`.
- `get` checks `self.owner.is_disposed()` first, then walks `current` → `parent.upgrade()`: if any visited ancestor is disposed or a `Some(weak)` fails to upgrade, return `Err(FormaError::Disposed)`. When slot is found, downcast and call `sig.get(ctx)` / `memo.get(ctx)`. If root reached with no slot, return `Ok(key.default_value())`.
- `child` returns `Ok(self.owner.child()?.env())`.
- Define `ENV_RESOLVED_TOKENS` (default `ResolvedTokenSet::from_colors([[0, 0, 0, 255]; COLOR_ROLE_COUNT])`), `ENV_DISABLED`, `ENV_LOCALE`, `ENV_DENSITY`.
- Re-export in `crates/forma-kernel/src/lib.rs`.

- [ ] **Step 4: Run tests and `no_std` check**

Run: `cargo test -p forma-kernel env::tests reactive::tests && cargo build -p forma-kernel --no-default-features`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-kernel/src/env.rs crates/forma-kernel/src/reactive.rs crates/forma-kernel/src/lib.rs
git commit -m "feat(kernel): add EnvironmentScope and Owner parent chain"
```

---

### Task 3: `forma-kernel::command` (`CommandRegistry`)

**Files:**
- Create: `crates/forma-kernel/src/command.rs`
- Modify: `crates/forma-kernel/src/lib.rs`

**Interfaces:**
- Consumes: `Key`, `InputSource`, `NodeId`, `Memo<bool>`, `Memo<Option<String>>`, `ReactiveContext`, `RiskTier`, `HitlApprovalProof`, `PayloadValue`, `AgentToolSpec`, `CommandTree`, `CommandItem`, `require_hitl_approval`, `FormaError`.
- Produces:
  - `pub struct CommandId(pub u64)` (`const fn from_name(&str) -> Self` FNV-1a 64-bit, `const fn raw(self) -> u64`).
  - `pub struct KeyChord { pub primary: bool, pub shift: bool, pub alt: bool, pub key: Key }`.
  - `pub struct CommandSpec { pub id: CommandId, pub name: String, pub title: String, pub description: String, pub input_schema: Option<String>, pub category: Option<String>, pub shortcut: Option<KeyChord>, pub risk_tier: RiskTier, pub enabled: Option<Memo<bool>>, pub disabled_reason: Option<Memo<Option<String>>>, pub supports_undo: bool }`.
  - `pub struct CommandContext { pub source: InputSource, pub approval: Option<HitlApprovalProof>, pub payload: PayloadValue, pub target_node: Option<NodeId> }`.
  - `pub enum CommandOutcome { Done(PayloadValue), DoneUndoable(PayloadValue) }`.
  - `pub struct CommandSummary { pub id: CommandId, pub name: String, pub title: String, pub category: Option<String>, pub shortcut: Option<KeyChord>, pub enabled: bool, pub disabled_reason: Option<String>, pub risk_tier: RiskTier }`.
  - `pub trait CommandHandler: 'static`:
    - `fn execute(&mut self, ctx: &CommandContext) -> Result<CommandOutcome, FormaError>;`
    - `fn undo(&mut self) -> Result<(), FormaError>` (default `Err(FormaError::InvalidOperation { reason: "undo not supported".into() })`)
    - `fn redo(&mut self) -> Result<(), FormaError>` (default `Err(FormaError::InvalidOperation { reason: "redo not supported".into() })`)
  - `pub struct CommandRegistry` (manual `impl Default` calling `Self::new()`):
    - `pub fn new() -> Self`
    - `pub fn register(&mut self, spec: CommandSpec, handler: impl CommandHandler) -> Result<(), FormaError>`
    - `pub fn unregister(&mut self, id: &CommandId) -> bool`
    - `pub fn is_enabled(&self, id: &CommandId, ctx: &ReactiveContext) -> Result<bool, FormaError>`
    - `pub fn invoke(&mut self, id: &CommandId, rctx: &ReactiveContext, cmd_ctx: CommandContext) -> Result<PayloadValue, FormaError>`
    - `pub fn undo(&mut self) -> Result<bool, FormaError>`
    - `pub fn redo(&mut self) -> Result<bool, FormaError>`
    - `pub fn match_shortcut(&self, chord: KeyChord) -> alloc::vec::Vec<CommandId>`
    - `pub fn project_menu_tree(&self, root_label: &str, ctx: &ReactiveContext) -> CommandTree`
    - `pub fn project_palette(&self, query: &str, ctx: &ReactiveContext) -> alloc::vec::Vec<CommandSummary>`
    - `pub fn project_agent_tools(&self) -> alloc::vec::Vec<AgentToolSpec>`
  - Note: Keep `CommandTree`/`CommandItem` in `extension.rs` as read-only DTOs produced by `project_menu_tree`. Uses `invoke` to match `SPEC-V2-01` §3.3.1 and `SPEC-V2-05` `commands.invoke` directly.

- [ ] **Step 1: Write failing tests in `crates/forma-kernel/src/command.rs` (`#[cfg(test)] mod tests`)**

Test assertions to write:
1. `command_id_from_name_is_deterministic_fnv1a`: `CommandId::from_name("file.save").raw() == CommandId::from_name("file.save").raw()`, differs from `"file.open"`.
2. `command_registry_projects_single_source_and_tracks_enabled_memo`: register a `ReversibleMutation` command with `enabled: Some(memo)` backed by `Signal<bool>(true)`; verify `project_menu_tree`, `project_palette("")`, and `project_agent_tools` share matching `name`/`title`/`risk_tier`; flip signal to `false` mid-session and assert `is_enabled == Ok(false)`, `invoke` returns `Err(FormaError::InvalidOperation { .. })`, and both `project_menu_tree` & `project_palette` report `enabled == false`.
3. `command_registry_blocks_destructive_agent_without_hitl_proof`: register a `RiskTier::Destructive` command `"workspace.delete"` (including one with `enabled` evaluating to `false`); calling `invoke` with `InputSource::Agent` and `approval: None` returns `Err(FormaError::HitlApprovalRequired { tool: "workspace.delete".into() })` (HITL check runs **before** `enabled`); issuing a valid proof via `HitlLedger` succeeds when enabled.
4. `command_registry_supports_undo_redo_and_unregister`: calling `invoke` on a `CommandOutcome::DoneUndoable` handler enables `undo()` → `Ok(true)` and `redo()` → `Ok(true)`; `unregister(&id)` returns `true` and clears it from projections.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p forma-kernel command::tests`
Expected: FAIL (`command` module not declared).

- [ ] **Step 3: Implement `crates/forma-kernel/src/command.rs` and re-export in `lib.rs`**

In `CommandRegistry::invoke`: look up entry (else `InvalidOperation`), enforce `require_hitl_approval(entry.spec.risk_tier, &entry.spec.name, cmd_ctx.approval.as_ref())?` unconditionally for `Destructive` **before** checking `enabled` (so unapproved agent calls never leak disabled status), then pull `enabled` memo (return `InvalidOperation` with `disabled_reason` when `false`), and call `handler.execute(&cmd_ctx)?`; on `DoneUndoable(v)` push `id` onto `undo_stack` and clear `redo_stack`. `project_menu_tree` formats `KeyChord` as `"Primary+[Shift+][Alt+]{Key:?}"` into `CommandItem.shortcut` (grouping by `category` when `Some`). `project_palette` filters case-insensitively on `title`, `name`, or `category`. Re-export all public types in `lib.rs`.

- [ ] **Step 4: Run tests and `no_std` check**

Run: `cargo test -p forma-kernel command::tests && cargo build -p forma-kernel --no-default-features`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-kernel/src/command.rs crates/forma-kernel/src/lib.rs
git commit -m "feat(kernel): add unified CommandRegistry with HITL gating"
```

---

### Task 4: Canonical Kernel Springs, `AxRelation` & `UiEvent::pointer_id`

**Files:**
- Modify: `crates/forma-kernel/src/extension.rs:965-1000`
- Modify: `crates/forma-kernel/src/accesskit.rs:395-465`
- Modify: `crates/forma-kernel/src/events.rs:140-200`
- Modify: `crates/forma-kernel/src/lib.rs`
- Modify: `crates/forma-design/src/motion.rs`
- Modify: `crates/forma-design/src/dlp.rs:573-582,1426`
- Modify: `crates/forma-design/src/style.rs:1002,1014,1026`
- Modify: `crates/forma-rust-dsl/tests/spec03_widgets.rs:185`
- Modify: `examples/forma-workbench/src/addons.rs:635`

**Interfaces:**
- Consumes: `FormaError`, `NodeId`, `AccessibilityTree`, `UiEvent`.
- Produces:
  - `forma_kernel::{SpringSpec, Springs, MotionPhysicsTable}`:
    - `SpringSpec { pub damping_milli: u16, pub stiffness: u16 }` with `const fn from_milli(u16, u16) -> Self`, `fn damping_ratio(&self) -> f32`, `const fn is_critically_damped(&self) -> bool`.
    - `Springs { pub fast: SpringSpec, pub default: SpringSpec, pub slow: SpringSpec }`.
    - `MotionPhysicsTable { pub spatial: Springs, pub effects: Springs }` with `const fn liquid_glass() -> Self`, `material3_expressive() -> Self`, `fluent() -> Self`, `web() -> Self`, `validate(&self) -> Result<(), FormaError>`, `effective(&self, spatial: bool, reduced_motion: bool) -> Option<SpringSpec>`, and `Default` returning `Self::web()`.
  - `forma_design::motion` re-exports `SpringSpec`, `Springs`, `MotionPhysicsTable` and exposes free helpers (respecting Rust's orphan rule): `spring_spec(damping_ratio: f32, stiffness: f32) -> SpringSpec`, `omega(spec: SpringSpec) -> f32`, `sample(spec: SpringSpec, t_seconds: f32) -> f32`, `duration_ms(spec: SpringSpec) -> u16`.
  - `#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)] pub enum AxRelation { DescribedBy, ErrorMessage }` (requires `Ord`/`PartialOrd` for `BTreeMap<(NodeId, AxRelation), NodeId>` key) + `AccessibilityTree::set_relation(&mut self, node: NodeId, rel: AxRelation, target: Option<NodeId>) -> Result<(), FormaError>` + `relation(&self, node: NodeId, rel: AxRelation) -> Option<NodeId>`.
  - `UiEvent::with_pointer_id(mut self, pointer_id: u32) -> Self` and `const fn pointer_id(&self) -> u32` (default `0`).

- [ ] **Step 1: Write failing tests**

Add:
- In `forma-kernel/src/extension.rs` tests: `motion_physics_presets_validate_and_reject_subcritical_effects` (all 4 presets pass `validate()`; setting `effects.default = SpringSpec::from_milli(950, 400)` returns `Err(FormaError::InvalidOperation { .. })`; `reduced_motion == true` returns `None` for spatial and `Some(effects.fast)` for effects).
- In `forma-kernel/src/accesskit.rs` tests: `ax_relation_links_error_and_prunes_both_directions_on_unregister` (`set_relation(input, ErrorMessage, Some(err_node))`; `relation` returns `Some(err_node)`; unregistering `err_node` prunes the incoming relation so `relation(input, ErrorMessage)` returns `None`; referencing an unregistered node returns `Err(FormaError::StaleNode)`).
- In `forma-kernel/src/events.rs` tests: `ui_event_pointer_id_defaults_to_zero_and_roundtrips`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-kernel extension::tests accesskit::tests events::tests`
Expected: FAIL (new items missing).

- [ ] **Step 3: Move canonical spring structs to `forma-kernel`, update all 4 `fn motion_table` sites, add `AxRelation` and `pointer_id`**

1. Delete the 1-field `MotionPhysicsTable { standard_duration_ms: u32 }` stub in `forma-kernel/src/extension.rs:970` and replace with canonical `SpringSpec`, `Springs`, `MotionPhysicsTable` (with exact preset values copied from `forma-design/src/motion.rs:135-196`).
2. Re-export `SpringSpec`, `Springs`, `AxRelation` in `forma-kernel/src/lib.rs`.
3. Update `forma-design/src/motion.rs` to `pub use forma_kernel::{MotionPhysicsTable, SpringSpec, Springs};` and turn `new`/`omega`/`sample`/`duration_ms` into free functions using `crate::math` (keep tests updated to call free helpers).
4. Update the 3 `.standard_duration_ms` reads in `forma-design/src/style.rs:1002,1014,1026` via a private `motion_ms_for(table, env.reduced_motion)` helper returning `0` when `reduced_motion` else `u32::from(crate::motion::duration_ms(table.spatial.default))`.
5. Update all 4 `fn motion_table` sites: `crates/forma-design/src/dlp.rs:573` (rename unused `env` → `_env` for `clippy -D warnings`, return `self.light.physics`), `dlp.rs:1426` (already delegates), `crates/forma-rust-dsl/tests/spec03_widgets.rs:185` (already delegates), and `examples/forma-workbench/src/addons.rs:635` (rename unused `env` → `_env`, return `MotionPhysicsTable::web()`).
6. Add `AxRelation` + `relations: BTreeMap<(NodeId, AxRelation), NodeId>` to `AccessibilityTree`; prune matching `(src, _)` and entries whose value equals `node` inside `unregister`.
7. Add `pointer_id: u32` (default `0`) to `UiEvent` with `with_pointer_id` and `pointer_id()`.

- [ ] **Step 4: Run verification**

Run: `cargo test -p forma-kernel -p forma-design && cargo test -p forma-rust-dsl --test spec03_widgets && cargo check -p forma-workbench && cargo build -p forma-kernel --no-default-features`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-kernel/src/{extension.rs,accesskit.rs,events.rs,lib.rs} crates/forma-design/src/{motion.rs,dlp.rs,style.rs} crates/forma-rust-dsl/tests/spec03_widgets.rs examples/forma-workbench/src/addons.rs
git commit -m "feat(kernel): unify MotionPhysicsTable springs, add AxRelation and pointer_id"
```

---

### Task 5: `forma-layout::custom` & `NodeTable<T>` Migration

**Files:**
- Create: `crates/forma-layout/src/custom.rs`
- Modify: `crates/forma-layout/src/{lib.rs,world.rs,cache.rs}`
- Modify: `crates/forma-runtime/src/{scene.rs,geometry.rs,engine.rs,ir.rs}`
- Modify: `crates/forma-runtime-ts/src/bridge.rs:2300`
- Modify: `crates/forma-rust-dsl/src/mount.rs:1213,1435,1523,1529,1727,1730`
- Modify: `bindings/forma-uniffi/src/layout.rs:171`

**Interfaces:**
- Consumes: `forma_kernel::{NodeTable, NodeId, Rect}`, `taffy::{AvailableSpace, Size, Style, Layout}`.
- Produces:
  - `pub struct ChildPlacement { pub index: usize, pub rect: Rect }` (`Copy, Clone, Debug, PartialEq`).
  - `pub trait CustomLayout: Send + Sync { fn measure(&self, available: Size<AvailableSpace>, child_count: usize) -> Size<f32>; fn arrange(&self, bounds: Size<f32>, child_sizes: &[Size<f32>]) -> Vec<ChildPlacement>; }`.
  - `pub fn sanitize_size(size: Size<f32>) -> (Size<f32>, bool)` (clamps `NaN`/`INFINITY`/`-INFINITY`/negative to `0.0`; returns `true` when clamped).
  - `pub type StyleTable = forma_kernel::NodeTable<Style>;`
  - `LayoutCacheTable` internals migrated to `NodeTable<Layout>` / `NodeTable<NodeMeasure>` (keeping public method signatures unchanged).

- [ ] **Step 1: Write failing tests**

- In `crates/forma-layout/src/custom.rs` (`#[cfg(test)] mod tests`): `custom_layout_clamps_nan_inf_and_negative_sizes` (assert `sanitize_size` converts `NAN`, `INFINITY`, `NEG_INFINITY`, and `-5.0` to `0.0` with `clamped == true`, and passes finite non-negative sizes through with `clamped == false`; exercise a concrete `CustomLayout` impl returning `ChildPlacement`s).
- In `crates/forma-layout/src/cache.rs` (`#[cfg(test)] mod tests`): `layout_cache_table_rejects_stale_generation_handles` (store layout under `generation = 0`, verify `final_layout(gen_1)` is `None`, `remove_node(gen_1)` does not evict `gen_0`, `remove_node(gen_0)` clears all 3 tables).

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-layout`
Expected: FAIL (`custom` missing, `LayoutCacheTable` uses `BTreeMap`).

- [ ] **Step 3: Implement `custom.rs`, migrate `StyleTable` & `LayoutCacheTable`, update downstream callers**

1. Create `crates/forma-layout/src/custom.rs` (`no_std + alloc`, `forbid(unsafe_code)`); export `pub mod custom;` and `pub use custom::{ChildPlacement, CustomLayout, sanitize_size};` in `lib.rs`.
2. Change `world.rs:22` to `pub type StyleTable = forma_kernel::NodeTable<Style>;` and replace `.get(&id)` with `.get(id)` at `world.rs:63,153`.
3. Change `cache.rs:20-22` fields to `NodeTable<Layout>` / `NodeTable<NodeMeasure>`; drop `&` at `final_layout` (L37), `unrounded_layout` (L43), `remove_node` (L97–99), `measure_get` (L117–118), and `measure_clear` (L146); update `for_each_final_layout` to delegate to `self.final_layout.for_each(|id, &layout| f(id, layout))` and `measure_store` to use `get_mut` / `insert`.
4. Update downstream `.styles` / `StyleTable` callers:
   - `forma-runtime/src/scene.rs:92,105,117` (`.remove(*node)`, `.insert(node, style)`, `get_mut` or insert default for `set_style_mut`).
   - `forma-runtime/src/geometry.rs:127` (`styles.get(node)`).
   - `forma-runtime/src/engine.rs:769,978,1128` (`.get(node)`, `.len()`, `.remove(node)`).
   - `forma-runtime/src/ir.rs:642` (`engine.styles().get(node)`).
   - `forma-runtime-ts/src/bridge.rs:2300` (`state.engine.styles().get(marker)`).
   - `forma-rust-dsl/src/mount.rs:1213,1435,1523,1529,1727,1730` (`engine.styles().get(...)`).
   - `bindings/forma-uniffi/src/layout.rs:171` (build `let mut style_table = StyleTable::new(); for (&id, s) in &self.styles { style_table.insert(id, s.to_taffy_style()); }`).

- [ ] **Step 4: Run tests including `forma-runtime` `unmount_subtree` baseline parity**

Run: `cargo test -p forma-layout -p forma-runtime -p forma-rust-dsl -p forma-runtime-ts && cargo check -p forma-uniffi`
Expected: PASS (`unmount_subtree` table counts all return `0`).

- [ ] **Step 5: Commit**

```bash
git add crates/forma-layout/src/{lib.rs,custom.rs,world.rs,cache.rs} crates/forma-runtime/src/{scene.rs,geometry.rs,engine.rs,ir.rs} crates/forma-runtime-ts/src/bridge.rs crates/forma-rust-dsl/src/mount.rs bindings/forma-uniffi/src/layout.rs
git commit -m "feat(layout): add CustomLayout and migrate StyleTable/LayoutCacheTable to NodeTable"
```

---

### Task 6: `forma-design` DTCG 2025.10, `color.rs`, `icons.rs`, `ExtendedColors.info` & `BrandOverlay`

**Files:**
- Create: `crates/forma-design/src/color.rs`
- Create: `crates/forma-design/src/icons.rs`
- Modify: `crates/forma-design/src/math.rs`
- Modify: `crates/forma-design/src/dlp.rs` (`ExtendedColors` lines 56-98)
- Modify: `crates/forma-design/src/resolution.rs:19-40,372`
- Modify: `crates/forma-design/src/style.rs:815-844,970-1045`
- Modify: `crates/forma-design/src/dtcg.rs`
- Modify: `crates/forma-design/src/lib.rs`
- Modify: `examples/forma-workbench/src/addons.rs:670`

**Interfaces:**
- Consumes: `forma_kernel::{FormaError, Path, Rect, SceneItem}`.
- Produces:
  - `color.rs`: `pub fn parse_dtcg_color_space(color_space: &str, components: &[f32], alpha: f32) -> Result<[u8; 4], FormaError>` supporting `"srgb"`, `"srgb-linear"`, `"display-p3"`, `"oklab"`, `"oklch"` with CSS Color 4 binary-search chroma reduction gamut mapping (pure `no_std`, reusing `crate::math`).
  - `icons.rs`: `#[non_exhaustive] pub enum IconId` (25 built-ins: `Check`, `Minus`, `Plus`, `Close`, `ChevronUp`, `ChevronDown`, `ChevronLeft`, `ChevronRight`, `ArrowUp`, `ArrowDown`, `Search`, `MoreHorizontal`, `MoreVertical`, `Info`, `Warning`, `Error`, `Success`, `Calendar`, `Folder`, `FolderOpen`, `File`, `Copy`, `Trash`, `Settings`, `Globe`, plus `Custom(u32)`), `IconCmd`, `IconPath`, `IconRegistry::{with_builtins, register, get, to_scene_item}`. All 25 built-in geometries are **closed filled outlines** (`filled: true`, because `forma-render` executes fill-only `fill_path` on `SceneItem::Path`), with `IconId::Check` matching `checkmark_polygon`'s contour normalized to `24×24`. For custom icons registered with `filled: false`, `to_scene_item` expands `LineTo` segments into closed stroke-outline quads of width `stroke_width` (rather than emitting an invisible open stroke).
  - `ExtendedColors { ..., pub info: [u8; 4] }` (`light_default`: `[2, 132, 199, 255]`, `dark_default`: `[56, 189, 248, 255]`).
  - `BrandOverlay { ..., pub success: Option<[u8; 4]>, pub warning: Option<[u8; 4]>, pub info: Option<[u8; 4]> }`.

- [ ] **Step 1: Write failing tests**

- `color.rs`: `oklch_out_of_gamut_and_display_p3_map_to_finite_srgb` (out-of-gamut `oklch(0.62, 0.40, 255.0)` preserves blue dominance and produces valid finite `[u8; 4]` with alpha `255`; `display-p3 [1.0, 0.0, 0.0]` clamps cleanly to in-gamut red; unknown colorSpace returns `Err(FormaError::InvalidOperation { .. })`).
- `icons.rs`: `icon_registry_builtins_and_custom_project_to_scene_item` (every builtin has `filled == true`, resolves to `Some(IconPath)`, and `to_scene_item` emits `SceneItem::Path` scaled to target `Rect`; a custom `filled: false` line icon expands to a closed quad outline of positive area; `register(7, custom)` resolves `IconId::Custom(7)`).
- `dtcg.rs`: `dtcg_2025_10_parses_structured_colors_composites_and_info` (JSON with `oklch` accent, `display-p3` surface, `typography` composite object, `shadow` object & array, `border` object, `color.info`/`color.dark.info`, and a circular alias check returning `Err(FormaError::InvalidOperation { .. })`).
- `resolution.rs`: `tokens_to_resolved_with_ext_uses_ext_info` (custom `ext.info = [10, 20, 30, 255]` flows into `ColorRole::Info`).

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-design color::tests icons::tests dtcg::tests resolution::tests`
Expected: FAIL.

- [ ] **Step 3: Implement `math.rs` helpers, `color.rs`, `icons.rs`, `ExtendedColors.info`, `BrandOverlay`, and `dtcg.rs` upgrades**

1. Add pure `no_std` `cbrt_f32` (Newton iteration) and `atan2_f32` (polynomial quadrant-reduced) to `crates/forma-design/src/math.rs`.
2. Implement `color.rs` with `srgb`/`srgb-linear`/`display-p3`/`oklab`/`oklch` transforms and CSS Color 4 binary-search chroma reduction (`epsilon = 0.001`, `JND = 0.02`), gamma-encoding to `[u8; 4]`.
3. Implement `icons.rs` with `const &'static [IconCmd]` closed filled 24×24 viewBox outlines (`filled: true`) for all 25 built-ins (`IconId::Check` matching `checkmark_polygon`'s normalized contour); `to_scene_item` maps filled paths directly onto `forma_kernel::Path::{move_to, line_to, quad_to, cubic_to, close}` and expands `filled: false` custom `LineTo` segments into closed stroke-outline quads of width `stroke_width`.
4. Add `pub info: [u8; 4]` to `ExtendedColors` in `dlp.rs`; delete `INFO_LIGHT`/`INFO_DARK` in `resolution.rs:19-21` and use `ext.info` directly (update assertion `INFO_LIGHT` → `ExtendedColors::light_default().info` in `resolution.rs:372`, and add `info` to `ExtendedColors { ... }` in `examples/forma-workbench/src/addons.rs:670`).
5. Add `success`/`warning`/`info` to `BrandOverlay` in `style.rs:815`; in `resolve_with_brand` (`style.rs:1000-1035`), update **all 3 arms**: `NativeFirst` passes `host_base.extended_colors(env.color_scheme)` to `tokens_to_resolved_with_ext`, `BrandAdaptive` applies `overlay.{success, warning, info}` onto `host_base.extended_colors(env.color_scheme)` before calling `tokens_to_resolved_with_ext`, and `CustomStyle` passes `custom.extended_colors(env.color_scheme)` to `tokens_to_resolved_with_ext`.
6. In `dtcg.rs`: add `use alloc::vec::Vec;` and change `JsonVal::Arr` → `JsonVal::Arr(Vec<JsonVal>)`; parse structured color objects (`colorSpace`, `components`, `alpha`, optional `hex` fallback) in `lookup_color`; parse `color.info` / `color.light.info` / `color.dark.info` in `extract_ext_colors`; parse composite tokens by exact key:
   - `typography.{display,headline,title,body,label,caption,mono}` → reads `fontSize` into the corresponding `TypeScale` field (and `lineHeight` ratio if present on `body` into `line_height_pct`; `fontFamily`, `fontWeight`, `letterSpacing` are validated as strings/numbers if present and otherwise ignored on `TypeScale` with no failure).
   - `shadow.{sm,md,lg}` (single object or array; top/first layer) → projects `color`, `offsetX`, `offsetY`, `blur`, `spread` onto `ShadowScale.{sm,md,lg}`.
   - `border.default` → projects `width` onto `border_width` and `color` onto `colors.border` (`border.style` ignored if present).
7. Re-export `color`, `icons`, `IconCmd`, `IconId`, `IconPath`, `IconRegistry` in `crates/forma-design/src/lib.rs`.

- [ ] **Step 4: Run tests and `no_std` check**

Run: `cargo test -p forma-design && cargo build -p forma-design --no-default-features && cargo check -p forma-workbench`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-design/src/{math.rs,color.rs,icons.rs,dlp.rs,resolution.rs,style.rs,dtcg.rs,lib.rs} examples/forma-workbench/src/addons.rs
git commit -m "feat(design): add DTCG 2025.10 color/composites, IconRegistry, ExtendedColors.info"
```

---

### Task 7: 7-Tier `TextRole`, `PartId`/`PartStyle`/`PaintTokens` & `ComponentMeta`

**Files:**
- Create: `crates/forma-design/src/meta.rs`
- Modify: `crates/forma-design/src/typography.rs`
- Modify: `crates/forma-design/src/dlp.rs:221,732,810,837,869,898,1008,1280`
- Modify: `crates/forma-design/src/dtcg.rs:575`
- Modify: `crates/forma-design/src/style.rs:170-260,501`
- Modify: `crates/forma-design/src/lib.rs`

**Interfaces:**
- Consumes: `forma_kernel::{ColorRole, Rect, Role, ResolvedTokenSet, SceneItem}`, `crate::icons::{IconId, IconRegistry}`, `crate::dlp::{Anatomy, CornerRadii, FocusStyle, ShadowLevel, ShadowScale, SpacingScale, TypeScale}`, `crate::primitives::MaterialTier`, `crate::style::{ControlKind, ControlStyleDelegate, ControlVisualState}`.
- Produces:
  - `TextRole`: `Display`, `Headline`, `Title`, `Body`, `Label`, `Caption`, `Mono` + `pub const fn is_monospace(self) -> bool` (`true` only for `Mono`).
  - `role_weight`: `Display=700`, `Headline=600`, `Title=600`, `Body=400`, `Label=500`, `Caption=400`, `Mono=400`.
  - `TypeScale`: `{ pub display: u16, pub headline: u16, pub title: u16, pub body: u16, pub label: u16, pub caption: u16, pub mono: u16, pub line_height_pct: u16 }`. `TypeScale::line_height_px` continues using the single `line_height_pct` field (`font_size * line_height_pct / 100.0`).
  - Existing `title`, `body`, `caption`, `line_height_pct` values remain unchanged across all 7 packs, with the 4 new fields derived deterministically as `display = title + 12`, `headline = title + 4`, `label = (caption + 1).min(body)`, `mono = label`:
    - `DEFAULT_TYPE` (`dlp.rs:732`): `32 / 24 / 20 / 14 / 13 / 12 / 13 / 140%`
    - `high-contrast` (`dlp.rs:810`): `36 / 28 / 24 / 16 / 15 / 14 / 15 / 150%`
    - `cjk` (`dlp.rs:837`): `34 / 26 / 22 / 15 / 14 / 13 / 14 / 160%`
    - `android-m3-expressive` (`dlp.rs:869`): `34 / 26 / 22 / 14 / 13 / 12 / 13 / 140%`
    - `apple-hig-ios` (`dlp.rs:898`): `34 / 26 / 22 / 15 / 13 / 12 / 13 / 140%`
    - `web-adaptive` (`dlp.rs:1008`): `32 / 24 / 20 / 16 / 13 / 12 / 13 / 150%`
    - `embedded-hmi` (`dlp.rs:1280`): `32 / 24 / 20 / 14 / 13 / 12 / 13 / 140%`
  - `#[non_exhaustive] pub enum PartId` (32 variants from `SPEC-V2-03` §4.3: `Root`..`Separator`).
  - `pub struct PartStyle { pub fill: Option<ColorRole>, pub foreground: Option<ColorRole>, pub border_role: Option<ColorRole>, pub border_width: Option<f32>, pub radius: Option<f32>, pub padding_x: Option<f32>, pub padding_y: Option<f32>, pub shadow: Option<ShadowLevel> }`. (Use `ShadowLevel` from `dlp.rs` since `ShadowToken` is not yet defined in `forma-design`; note this alignment explicitly.)
  - `pub trait PartStyleDelegate: ControlStyleDelegate` (`fn resolve_part(...) -> Option<PartStyle>` defaulting to `None`).
  - `pub struct PaintTokens` (`Copy, Clone, Debug`, fields from `SPEC-V2-03` §4.1).
  - `meta` module re-exported in `forma-design/src/lib.rs`: `ComponentMeta`, `PropMeta`, `PropKind`, `SlotMeta`, `PartMeta`, `BehaviorProbeMeta` (`Copy, Clone, Debug, Eq, PartialEq`, `&'static` slices only, `no_std + alloc`, 0 ext deps).
  - `forma-design/src/lib.rs` re-exports: `pub mod meta; pub use meta::{BehaviorProbeMeta, ComponentMeta, PartMeta, PropKind, PropMeta, SlotMeta};` alongside `PartId`, `PartStyle`, `PartStyleDelegate`, `PaintTokens`, `sample`, `duration_ms`.

- [ ] **Step 1: Write failing tests**

- `typography.rs`: `text_role_seven_tiers_are_monotonic_and_mono_flagged` (assert `Display > Headline > Title > Body >= Label >= Caption`, `TextRole::Mono.is_monospace()`, all other 6 return `false`, and `text_metrics` returns exact `(size, weight, line_height)` for all 7 roles).
- `style.rs`: `part_style_delegate_default_returns_none_and_checkbox_uses_icon_registry` (verify `DefaultStyleDelegate` implements `PartStyleDelegate` returning `None`, and checkbox painting matches `IconId::Check` path geometry from `IconRegistry`).
- `meta.rs`: `component_meta_is_const_copy_and_no_alloc` (construct a `const META: ComponentMeta` with props/slots/parts/probes; verify `Copy` and field values).

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-design typography::tests style::tests meta::tests`
Expected: FAIL.

- [ ] **Step 3: Expand `TextRole`/`TypeScale`, add `PartId`/`PartStyle`/`PaintTokens`, delete `checkmark_polygon`, create `meta.rs`**

1. Expand `TextRole` and `TypeScale` in `typography.rs` and `dlp.rs`; update all `TypeScale { ... }` literals (verified by grep: `dlp.rs:732,810,837,869,898,1008,1280`, `dtcg.rs:575`, `typography.rs:67,92,119`). Verify `forma-rust-dsl/src/view.rs:563`, `forma-runtime-ts/src/bridge.rs:915,1138,1337`, `forma-ax/src/typography.rs`, and `shell_lockstep_demo.rs:194` compile cleanly (they match `TextKind`/strings/equality rather than exhaustive `TextRole`).
2. Add `PartId`, `PartStyle`, `PartStyleDelegate` (plus blank/default impl for `DefaultStyleDelegate`), and `PaintTokens` in `style.rs`.
3. Delete `checkmark_polygon` at `style.rs:236` and replace its single call at `style.rs:501` with `IconRegistry::with_builtins().to_scene_item(IconId::Check, rect, ...)` (pushing the `SceneItem` directly). Leave `crates/forma-rust-dsl/src/widgets/mod.rs:9` (`checkmark_item`) untouched until Wave 11C.
4. Create `crates/forma-design/src/meta.rs` matching `SPEC-V2-05` §3.3.1 verbatim (`use forma_kernel::Role;`, zero `std`).
5. Re-export in `crates/forma-design/src/lib.rs`.

- [ ] **Step 4: Run tests and `no_std` check**

Run: `cargo test -p forma-design -p forma-ax -p forma-rust-dsl -p forma-runtime-ts && cargo build -p forma-design --no-default-features`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-design/src/{meta.rs,typography.rs,dlp.rs,dtcg.rs,style.rs,lib.rs}
git commit -m "feat(design): add 7-tier TextRole, PartId/PaintTokens, ComponentMeta; dedupe checkmark"
```

---

### Task 8: `forma-design::schema` & Wave 11A Full Exit Gate

**Files:**
- Create: `crates/forma-design/src/schema.rs`
- Modify: `crates/forma-design/src/lib.rs`

**Interfaces:**
- Consumes: `alloc::*` (`BTreeMap`, `Box`, `String`, `Vec`, `Arc`), `forma_kernel::ActionIntent`.
- Produces:
  - `pub enum FormValue { Null, Bool(bool), Int(i64), Float(f64), Text(String), List(Vec<FormValue>), Object(BTreeMap<String, FormValue>) }`.
  - `pub enum BoolWidgetStyle { Checkbox, Switch }`.
  - `pub struct SelectOption { pub value: String, pub label: String, pub disabled: bool }`.
  - `pub enum TextFormat { Email, Url, Slug, DigitsOnly, IsoDate }` (plus linear zero-regex `pub fn validate_text_format(format: TextFormat, value: &str) -> bool`).
  - `pub enum SyncRule { Required, MinLen(usize), MaxLen(usize), Min(f64), Max(f64), Format(TextFormat), OneOf(Vec<String>), MatchesField { other: String, message: String }, Custom { code: &'static str, message: String, check: Arc<dyn Fn(&FormValue, &FormValue) -> bool + Send + Sync> } }` (manual `PartialEq` comparing `code` for `Custom`, manual `Debug` formatting `code` for `Custom`).
  - `pub struct FieldSchema` (fields from `SPEC-V2-04` §3.1.1 + `FieldSchema::text(path, label)` convenience constructor).
  - `pub enum FieldKind` (all 12 variants from `SPEC-V2-04` §3.1.1 including `Nested(FormSchema)` and `Array { item: Box<FieldSchema>, min_items: Option<usize>, max_items: Option<usize> }`).
  - `pub struct CrossFieldRule` (fields from `SPEC-V2-04` §3.1.1, manual `Debug`).
  - `pub struct FormSchema` (fields from `SPEC-V2-04` §3.1.1).
  - `pub fn export_json_schema(schema: &FormSchema) -> String` (Draft 2020-12 subset, canonical sorted `BTreeMap` keys, escapes JSON strings, skips `SyncRule::Custom` & `CrossFieldRule` closures, recursively emits `"items": {...}` for `FieldKind::Array`, emits `"format":"email"` for both `FieldKind::Email` and `SyncRule::Format(TextFormat::Email)`, and emits `x-forma-rule` where applicable).

- [ ] **Step 1: Write failing tests in `crates/forma-design/src/schema.rs` (`#[cfg(test)] mod tests`)**

```rust
#[test]
fn export_json_schema_is_deterministic_sorted_and_skips_custom_and_cross_rules() {
    let schema = FormSchema {
        id: "user".into(),
        title: Some("User".into()),
        fields: alloc::vec![
            FieldSchema {
                path: "email".into(),
                label: "Email".into(),
                helper: None,
                kind: FieldKind::Email,
                default_value: FormValue::Text(String::new()),
                rules: alloc::vec![
                    SyncRule::Required,
                    SyncRule::Format(TextFormat::Email),
                    SyncRule::Custom {
                        code: "no_disposable",
                        message: "blocked".into(),
                        check: Arc::new(|_, _| true),
                    },
                ],
                async_check_id: None,
            },
            FieldSchema {
                path: "age".into(),
                label: "Age".into(),
                helper: None,
                kind: FieldKind::Number { min: Some(0.0), max: Some(120.0), step: 1.0, precision: 0, prefix: None, suffix: None },
                default_value: FormValue::Int(18),
                rules: alloc::vec![SyncRule::Min(0.0), SyncRule::Max(120.0)],
                async_check_id: None,
            },
            FieldSchema {
                path: "tags".into(),
                label: "Tags".into(),
                helper: None,
                kind: FieldKind::Array { item: Box::new(FieldSchema::text("tag", "Tag")), min_items: Some(1), max_items: Some(5) },
                default_value: FormValue::List(alloc::vec![]),
                rules: alloc::vec![],
                async_check_id: None,
            },
        ],
        cross_rules: alloc::vec![CrossFieldRule {
            code: "dummy_cross",
            target_path: "email".into(),
            message: "msg".into(),
            check: Arc::new(|_| true),
        }],
        submit_intent: forma_kernel::ActionIntent::Primary,
        submit_label: "Save".into(),
        require_confirm_phrase: None,
    };
    let a = export_json_schema(&schema);
    let b = export_json_schema(&schema);
    assert_eq!(a, b);
    assert!(a.contains("\"type\":\"object\""));
    assert!(a.contains("\"format\":\"email\""));
    assert!(a.contains("\"minimum\":0"));
    assert!(a.contains("\"maximum\":120"));
    assert!(a.contains("\"items\":{\"type\":\"string\"}"));
    assert!(a.contains("\"minItems\":1"));
    assert!(a.contains("\"required\":[\"email\"]"));
    assert!(!a.contains("no_disposable"));
    assert!(!a.contains("dummy_cross"));
    // Keys must appear sorted alphabetically: "age" before "email" before "tags".
    assert!(a.find("\"age\"").unwrap() < a.find("\"email\"").unwrap());
    assert!(a.find("\"email\"").unwrap() < a.find("\"tags\"").unwrap());
}

#[test]
fn text_format_linear_validators_match_expected_inputs() {
    assert!(validate_text_format(TextFormat::Email, "a@b.co"));
    assert!(!validate_text_format(TextFormat::Email, "bad"));
    assert!(validate_text_format(TextFormat::Url, "https://example.com"));
    assert!(!validate_text_format(TextFormat::Url, "ftp://example.com"));
    assert!(validate_text_format(TextFormat::Slug, "acme-prod-1"));
    assert!(!validate_text_format(TextFormat::Slug, "Acme_Prod"));
    assert!(validate_text_format(TextFormat::DigitsOnly, "123456"));
    assert!(!validate_text_format(TextFormat::DigitsOnly, "12a"));
    assert!(validate_text_format(TextFormat::IsoDate, "2026-12-27"));
    assert!(!validate_text_format(TextFormat::IsoDate, "2026-13-40"));
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p forma-design schema::tests`
Expected: FAIL (`schema` module not declared).

- [ ] **Step 3: Implement `crates/forma-design/src/schema.rs` and re-export in `lib.rs`**

Use explicit `alloc::*` imports (`no_std + alloc`, zero `serde_json` dependency). Serialize JSON objects by inserting keys into `BTreeMap<&'static str, String>` or `BTreeMap<String, String>` so every emitted object is guaranteed sorted. Implement `PartialEq` manually on `SyncRule` (comparing `code` for `Custom`). Re-export all schema types and `export_json_schema` / `validate_text_format` in `crates/forma-design/src/lib.rs`.

- [ ] **Step 4: Run `schema` tests**

Run: `cargo test -p forma-design schema::tests`
Expected: PASS.

- [ ] **Step 5: Run Full Wave 11A Exit Gate**

Run:
```bash
cargo build -p forma-kernel --no-default-features \
  && cargo build -p forma-design --no-default-features \
  && cargo fmt --all --check \
  && cargo clippy --workspace --all-targets --all-features -- -D warnings \
  && cargo test --workspace \
  && cargo run -q -p forma-cli -- arch-lint
```
Expected: All 6 commands exit `0` with zero warnings, 11 core crates, 0 new external dependencies, 0 DAG violations.

- [ ] **Step 6: Commit**

```bash
git add crates/forma-design/src/schema.rs crates/forma-design/src/lib.rs
git commit -m "feat(design): add FormSchema and deterministic export_json_schema"
```

---

## Self-Review Checklist

1. **Spec coverage**: `SPEC-V2-01` Tasks 1–3 (`table`, `env`, `command`), `SPEC-V2-04` Tasks 4/5/8 (canonical springs, `AxRelation`, `pointer_id`, `CustomLayout`, `schema`), `SPEC-V2-03` Tasks 6–7 (`color`, `icons`, `ExtendedColors.info`, `BrandOverlay`, DTCG 2025.10, 7-tier `TextRole`, `PartId`/`PartStyle`/`PaintTokens`, deduped checkmark), and `SPEC-V2-05` Task 7 (`meta.rs`) are all mapped 1:1.
2. **Step scan**: Every task specifies exact file paths, line numbers verified against `fab9c7f`, signatures, failing test assertions, verification commands, and commit steps. No TBDs; caught Rust orphan rule for `SpringSpec` helpers in `forma-design/src/motion.rs`, `JsonVal::Arr` payload loss in `dtcg.rs`, `math.rs` missing `cbrt_f32`/`atan2_f32`, `style.rs` 3 `.standard_duration_ms` readers, `style.rs` `resolve_with_brand` dropping `ext.{success,warning,info}`, and all 4 extra `.styles()` / `StyleTable` callers outside `forma-runtime`.
3. **Type consistency**: `NodeTable<T>` / `NodeStateKey<T>` (Task 1), `EnvironmentScope` / `EnvKeyId` (Task 2), `CommandRegistry::invoke` (Task 3), `SpringSpec`/`Springs`/`MotionPhysicsTable` & `AxRelation` & `pointer_id` (Task 4), `CustomLayout`/`StyleTable` (Task 5), `ExtendedColors.info`/`IconRegistry`/`BrandOverlay` (Task 6), `TextRole`/`PartId`/`PartStyle` using `ShadowLevel`/`PaintTokens`/`ComponentMeta` (Task 7), and `FormSchema`/`export_json_schema` (Task 8) align cleanly.
4. **Review Focus**: All 5 failure modes in `## Review Focus` are pinned directly to concrete tests in Tasks 1, 2, 3, 5, 6, 7, and 8.
5. **Proportion**: Compact architectural plan with exact contracts and assertions rather than full implementation transcripts.
