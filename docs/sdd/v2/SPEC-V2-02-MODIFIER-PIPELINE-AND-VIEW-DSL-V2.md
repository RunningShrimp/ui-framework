# SPEC-V2-02: Orthogonal Modifier Pipeline, View DSL v2, and Zero-Drift `UiCommand` IR v2

| Field | Value |
| :--- | :--- |
| **Spec ID** | `SPEC-V2-02` |
| **Status** | Draft (Breaking v2 Design) |
| **Date** | 2026-12-27 |
| **Baseline** | `HEAD` `00dd255` + Wave 10 `ADR-023` (uncommitted in main repo, read-only reference) |
| **Primary Crate Ownership** | `forma-runtime` (L3: `UiCommandV2`, `ModifierOp`, `FUIC` v2 codec, executor), `forma-rust-dsl` (L3: `View`, `ViewContext`, `Modifier`, `ViewModifier`), `forma-runtime-ts` (L3: QuickJS/Web-native `FUIC` v2 host bridge), `bindings/forma-uniffi` (peripheral: incremental diff + callbacks) |
| **Supporting Contracts** | `forma-kernel` (L0: `NodeId`, `Role`, `ColorRole`, `SurfaceRole`, `AxStates`, `Key`, `ActionIntent`, `RiskTier`, `FormaError`), `forma-design` (L2: `ResolvedTokenSet`, `ControlKind`, `StylePackage`, `Springs`) |
| **Layer Check (ADR-018)** | PASS — 11 core crates unchanged, L0–L4 DAG strictly acyclic, 0 new external dependencies, `no_std + alloc` preserved on L0 & L2 |
| **Governing ADRs** | `ADR-013`, `ADR-017`, `ADR-018`, `ADR-019`, `ADR-021`, `ADR-023` |
| **Sibling Specs** | `SPEC-V2-01` (kernel/runtime frame & reactive core), `SPEC-V2-03` (design tokens/state/style), `SPEC-V2-04` (render/motion/GPU), `SPEC-V2-05` (AX/MCP/platform/CLI) |

---

## 1. Executive Summary & Design Goals

FormaUI v1 (`00dd255`) carries two parallel structural burdens across its frontend stack:

1. **Bloated, lifetime-free-but-ceremonial DSL**: `forma-rust-dsl` separates `Scope<'g>` from `View` and from stringly-typed `action("inc")` / `bind(&mut engine, &action, ...)` callbacks, forcing a minimal counter example (`crates/forma-rust-dsl/examples/counter_demo.rs`) to **102 LOC** of manual setup, layout lookup, and full tree reconstruction. Meanwhile `Element`, `Button`, `Input`, `Checkbox`, and `Radio` duplicate layout, color, role, state, and key fields across every struct, and `widgets/` makes **53** calls to `DefaultPack.tokens()` (77 `DefaultPack` references total) while leaving `FrameEngine::push_overlay` and `DragSession` at **0** call sites.
2. **Severe cross-frontend drift**: `forma-rust-dsl`, `forma-runtime/src/ir.rs`, `forma-runtime-ts` + `packages/forma-ts`, and `bindings/forma-uniffi` each maintain hand-synchronized enums, bitmasks, and partial encoders. `ir.rs` silently drops 6 of 14 `AxStates` bits and never serializes `corner_radii`, `border`, `shadow`, `custom_paint`, or `surface_material`; `forma.js` only knows 17 of 27 `Role`s, wraps colors modulo 8 of 13 `ColorRole`s, ignores `BIT_EXT` layout fields, and embeds no `Key` table; `bindings/forma-uniffi` exposes 10 of 13 `ColorRole`s, lacks callbacks, and executes a full `unmount` + remount on every `mount_view_tree` call.

`SPEC-V2-02` replaces those piecemeal layers with one compact, breaking v2 stack:

- **Unified `Forma-Rust` DSL v2**: merges `Scope` + `View` + typed `CommandId`/closure callbacks into a flat, zero-borrowed-lifetime (`<'a>`-free) API where a reactive counter fits in **≤15 LOC**.
- **Orthogonal Value-Based `Modifier` Pipeline**: one order-sensitive `Modifier` chain covering layout, surface/visuals, state overrides, input/gestures/shortcuts, motion, AX, `Environment` overrides, and user-defined composite `ViewModifier`s—deleting dozens of duplicated fields from view structs and enforcing `EI-01..08` during resolution.
- **`UiCommand` IR v2 & `FUIC` v2 Wire Format**: a single-source schema generating Rust, JS/TS, `.d.ts`, and UniFFI tables with zero drift across all 27 `Role`s, 13 `ColorRole`s, 14 `AxStates` bits, and 12 `Key` variants, plus `ModifierOp` streams, `Environment` overrides, `CommandId` dispatch, `Overlay` portals, and `Drag` sessions.
- **Incremental `Forma-UniFFI` v2 & Web-Native `Forma-TS` Host Mode**: eliminates full tree remounts in UniFFI and eliminates embedded QuickJS in WASM by executing `FUIC` v2 batches directly from browser JS.

---

## 2. Grounded Current-State Audit

### 2.1 Audited Files & LOC Baseline

| File / Directory | LOC | Current Responsibility & Verified Defects |
| :--- | ---: | :--- |
| `crates/forma-rust-dsl/src/lib.rs` | 84 | Re-exports `Scope`, `View`, 6 builder types, `mount`/`update`/`unmount`/`bind`, and 26 widget modules. |
| `crates/forma-rust-dsl/src/scope.rs` | 180 | `Scope<'g>` holds `&'g ReactiveGraph` (`line 9`), forcing a borrowed lifetime detached from `View` and `FrameEngine`. |
| `crates/forma-rust-dsl/src/view.rs` | 1,386 | `View` enum (`lines 125-140`, 7 variants); `Element` carries 32 public fields (`lines 204-282`); `Button`, `Input`, `Checkbox`, `Radio` duplicate `key`, `fill`, `fill_role`, `disabled`, `intent`, and `DefaultPack.tokens()` calls (`Input:1164`, `Checkbox:1244`, `Radio:1330`). |
| `crates/forma-rust-dsl/src/mount.rs` | 1,820 | `Mounted`, `mount`, `mount_with_style`, `update`, `update_with_style`, `unmount`, `bind`; emits `UiCommand` v1 via `MountDraft<'a>`. `ActionRef` uses stringly-typed `name: String` (`lines 54-59`). |
| `crates/forma-rust-dsl/src/primitives.rs` | 1,393 | 12+ semantic primitive builders duplicating layout/surface/AX wiring instead of composing modifiers. |
| `crates/forma-rust-dsl/src/widgets/*.rs` | ~9,878 (WT) | 25 files (WT `00dd255`; Wave 10: 26 files / 10,663 LOC); **53** `DefaultPack.tokens()` calls (77 `DefaultPack` refs) hardcode Light/Default borders/fills; **0** references to `push_overlay` or `GestureArena`/`DragSession`. |
| `crates/forma-rust-dsl/examples/counter_demo.rs` | 102 | Manual `FrameEngine` + `ReactiveGraph` + `Scope` + `mount` + `actions[0].clone()` + `bind` + `tick` + manual `final_layout` hit-test + duplicate `View` rebuild + `update` + `tick`. |
| `crates/forma-runtime/src/ir.rs` | 2,062 | `UiCommand` v1 (`7` variants), `NodePropPatch` (`33` `Option` fields), `FUIC` v1 codec (`BATCH_VERSION = 1`). See drift table below. |
| `crates/forma-runtime/src/engine.rs` | 3,270 | Already implements `OverlayKind` (`lines 43-54`), `OverlayEntry` (`lines 58-69`), `push_overlay`/`pop_overlay`/`close_top_overlay` (`lines 1624-1650`), `active_drag_delta`/`is_dragging` (`lines 1664-1675`), `adaptive_environment`/`set_adaptive_environment` (`lines 1278, 1458`), and `SpringSolver`/`EnterFade` in `motion.rs` — **none** reachable from `ir.rs` or `forma-rust-dsl`. |
| `crates/forma-runtime-ts/src/lib.rs` | 645 | `TsRuntime` test suite and public re-exports. |
| `crates/forma-runtime-ts/src/bridge.rs` | 2,663 | Embeds `rquickjs 0.9.0`; duplicates a full `ReactiveBridge` topology scheduler (`lines 98-580`) because `rquickjs` borrows `RefCell<RawRuntime>` non-reentrantly; retains legacy JSON `Props` (`lines 40-62`) and `pollActions()` (`line 769`). |
| `packages/forma-ts/src/forma.js` | 935 | Hand-coded `FUIC` v1 encoder (`lines 14-279`, stale comment at `line 16` referencing `crates/forma-engine/src/ir.rs`); `ReactiveBridge` JS trampoline; `h`/`mount`/`defineView`. |
| `packages/forma-ts/types/forma-ts.d.ts` | 173 | Hand-maintained TS types; `VNodeProps.role?: string` untyped; `background`/`color` documented as palette `0..7`; retains legacy `createNode`/`updateNode`/`pollActions`. |
| `bindings/forma-uniffi/src/types.rs` | 555 | `FfiViewNodeKind` (`6` variants), `FfiViewNode` (`role: Option<String>`), `FfiResolvedTokens` (`10/13` `ColorRole`s). |
| `bindings/forma-uniffi/src/session.rs` | 913 | Single-thread Actor `FormaSession`; `mount_view_tree` (`lines 321-345`) calls `unmount(&mut self.engine, old)?` on every update and polls `fired_actions: Vec<String>` only in `tick()`. |

### 2.2 Cross-Frontend & IR Drift Inventory (Verified)

| Surface / Contract | Kernel SSOT (`forma-kernel`) | `UiCommand` IR v1 (`ir.rs`) | `Forma-Rust` (`forma-rust-dsl`) | `Forma-TS` (`forma.js` + `.d.ts`) | `Forma-UniFFI` (`types.rs` + `session.rs`) |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **View / Node Kinds** | N/A (node arena) | 6 (`View`, `Text`, `Button`, `Input`, `Checkbox`, `Radio`) | 7 (adds `ScrollView`) | 6 (no `ScrollView`, 0 Tier-2, 0 FSM) | 6 (`FfiViewNodeKind`, no `ScrollView`, 0 Tier-2, 0 FSM) |
| **`Role` variants** | **27** (`accesskit.rs:31-85`) | 27/27 encoded (`ir.rs:1665-1725`) | 27/27 via `forma_kernel::Role` | **17/27** (`forma.js:35-53`, missing bytes `17..=26`) | Untyped `Option<String>` (`types.rs:424`) |
| **`ColorRole` variants** | **13** (`extension.rs:754-780`) | 13/13 encoded (`ir.rs:1605-1640`) | 13/13 via `ColorRole` (but widgets hardcode `DefaultPack.tokens()` 53×) | **8/13** (`forma.js:246` wraps `% 8`, drops `Border`, `FocusRing`, `Success`, `Warning`, `Info`) | **10/13** (`FfiResolvedTokens` drops `Success`, `Warning`, `Info`) |
| **`AxStates(u16)` bits** | **14** (`accesskit.rs:177-203`, bits `0..=13`) | **8/14** (`ax_states_from_bits` `ir.rs:1585-1603` drops bits `8..=13`: `INVALID`, `BUSY`, `PRESSED`, `INDETERMINATE`, `HAS_POPUP`, `MODAL`) | 14/14 via `AxStates` | Raw untyped `number` (`forma-ts.d.ts` has no bit constants) | Only 3 booleans (`disabled`, `checked`, `selected`) |
| **`Key` variants** | **12** (`events.rs:96-121`) | **0** key/shortcut ops | **0** key/shortcut DSL bindings | **0** `Key` constants | String `dispatch_key(key_name, shift)` only |
| **`Justify` variants** | Taffy 5+ | 5 (`Start`..`SpaceAround`) | 5 | **4/5** (`forma.js:32` omits `space_around`) | 5 |
| **Extended layout patch (`BIT_EXT`)** | Taffy `Style` | `padding_insets`, `flex_grow`, `flex_wrap`, `min_width`, `max_width`, `max_height` | Partial (no `margin`, `aspect_ratio`, `flex_basis`, `position`) | **0/6** (`forma.js` never emits `BIT_EXT`) | Has `margin`, `padding`, `min/max`, `flex_grow/shrink/wrap`, no `aspect_ratio` |
| **Visual props on wire** | `Stroke`, `BoxShadowSpec`, `SceneItem`, `ResolvedMaterial` | Present in `NodePropPatch` struct (`ir.rs:219-227`) but **NOT serialized** in `write_patch`/`read_patch` | Local `Element` fields only | **0** (no border, radius, shadow, opacity, clip-radius) | **0** (only `background`/`foreground`) |
| **Overlay / Portal ops** | `OverlayKind` / `OverlayEntry` (in `forma-runtime`) | **0** ops | **0** call sites | **0** ops | **0** ops |
| **Drag / Gesture ops** | `DragSession` (in `forma-runtime`) | **0** ops | **0** call sites | **0** ops | **0** ops |
| **Environment overrides** | `AdaptiveEnvironment` | **0** ops (global only) | **0** subtree overrides | **0** ops | Session-global only |
| **Event / Command dispatch** | `EventType`, `ActionIntent`, `RiskTier` | `BindAction(ActionId)` Click-only; `drain_fired_actions()` | String `action("name")` + `bind()` | `onTrigger` -> `ActionId` | String `action_name` polled in `tick()` |
| **Incremental tree update** | `NodeArena` | `UiCommandExecutor` supports incremental ops | `update()` diffs `View` | `emitPatchNode` diffs VNode | **NONE** — `mount_view_tree` unmounts & remounts entire tree |
| **Web JS execution** | N/A | `decode_batch` | N/A | Disabled on WASM (expects `rquickjs`) | N/A |

> **Critical bug found during audit**: `ax_states_from_bits` in `crates/forma-runtime/src/ir.rs:1585-1603` silently clears `INVALID`, `BUSY`, `PRESSED`, `INDETERMINATE`, `HAS_POPUP`, and `MODAL` during binary round-trip. Likewise, `write_patch` / `read_patch` silently omits `corner_radii`, `border`, `shadow`, `custom_paint`, and `surface_material` even though those fields exist on `NodePropPatch`.

---

## 3. Breaking Changes & Deletions Table

Per `ADR-017` (*every line of code is a liability*), v2 removes legacy compatibility layers rather than stacking adapters beside them.

| Item Deleted / Replaced | Location | Replacement | ADR-017 Justification |
| :--- | :--- | :--- | :--- |
| `Scope<'g>` borrowed wrapper | `crates/forma-rust-dsl/src/scope.rs` | `ViewContext` (`Clone`, `'static`, zero `<'g>`) | Eliminates detached lifetime plumbing; unifies reactive ownership with view mounting and callbacks. |
| Stringly-typed `Element.action`, `Button.action`, `ActionRef`, `bind()` | `view.rs`, `mount.rs` | Typed `CommandId(u64)` + `.on_click(cb)` / `.command(id)` / `CommandDispatcher` | Eliminates string matching, stale action-name lookup, and 20+ LOC per-view callback wiring. |
| 32 flat styling/layout/AX fields duplicated on `Element`, `Button`, `Input`, `Checkbox`, `Radio`, `ScrollView` | `crates/forma-rust-dsl/src/view.rs` | Single `modifier: Modifier` + `semantics: Option<Semantics>` + minimal intrinsic fields | Removes ~550 LOC of duplicate builders and setter drift across 6 types. |
| Hardcoded `DefaultPack.tokens()` calls (53 sites) | `crates/forma-rust-dsl/src/widgets/*.rs` | Semantic `ColorRole` / `SurfaceRole` / `BorderRole` ops resolved at frame-time from active `ResolvedTokenSet` | Fixes Dark/HighContrast/DTCG theme bugs while deleting ~250 LOC of repeated token lookups. |
| `mount_with_style` / `update_with_style` split | `crates/forma-rust-dsl/src/mount.rs` | `Modifier::env(EnvKey::StylePackage(_), ...)` + `App::mount` / `MountedView::update` | Style package becomes a normal scoped `Environment` override instead of a parallel mount path. |
| Legacy `FUIC` v1 codec (`BATCH_VERSION = 1`), `NodePropPatch` (33 `Option` fields), `BIT_EXT` | `crates/forma-runtime/src/ir.rs` | `FUIC` v2 (`BATCH_VERSION = 2`), `UiCommandV2`, compact `ModifierOp` stream | Deletes ~900 LOC of redundant bitmask boilerplate and closes all 6 silent drop bugs. |
| Legacy JSON bridge (`createNode`, `updateNode`, `setText`, `setAccessible`, `appendChild`, `removeNode`, `insertBefore`, `pollActions`, `struct Props`) | `crates/forma-runtime-ts/src/bridge.rs`, `packages/forma-ts/src/forma.js`, `forma-ts.d.ts` | Single `forma.submitBatch(ArrayBuffer)` + `forma.drainEvents()` over `FUIC` v2 | Removes ~1,100 LOC of duplicated JSON parsing and insecure/slow per-node calls. |
| Hand-maintained enum/bit tables in `forma.js` & `forma-ts.d.ts` | `packages/forma-ts/` | Generated from single Rust schema (`crates/forma-runtime/src/ir_schema.rs` → `forma-cli codegen-ir`) | Guarantees zero drift across Rust, JS, TS `.d.ts`, and UniFFI. |
| `FormaSession::mount_view_tree` full unmount/remount path & `tick()`-only action polling | `bindings/forma-uniffi/src/session.rs` | `sync_tree` (keyed `UiCommandV2` diff) + `FfiActionHandler` callback + `apply_fuic_v2` | Eliminates per-update tree teardown, preserves focus/scroll/input state, enables push callbacks. |
| Embedded `rquickjs` dependency on WASM target | `crates/forma-runtime-ts` | `web-host` mode: browser JS emits `FUIC` v2 directly into WASM `submit_fuic_v2` | Eliminates multi-MB JS engine bloat inside browser WASM where a JS VM already exists. |

---

## 4. Core Architecture, Exact Signatures & Code Examples

### 4.1 Unified `Forma-Rust` DSL v2 (`forma-rust-dsl`)

#### Key Structural Rules
- **Flat, zero-borrowed-lifetime public API**: `View`, `Modifier`, `ModifierOp`, `ViewContext`, `Signal<T>`, `Memo<T>`, `CommandId`, `NodeId`, and `MountedApp` carry **no** borrowed lifetime parameters (`<'a>`). `ReactiveGraph` is shared internally via `Rc<ReactiveGraph>` inside `ViewContext` (`Clone`, non-`Copy` per `ADR-013`).
- **Node identity & handles**: Scene/render handles remain `Copy` generational `NodeId` (`forma_kernel::NodeId`). `CommandId(u64)` and `CallbackId(u32)` are `Copy` value handles.
- **No `unwrap`/`expect` in library code**: Reactive reads inside DSL render closures expose infallible ergonomic defaults *only* via typed state-holder methods, or return `Result<T, FormaError>` on fallible APIs (`try_get` / `try_set`). **Never** panic silently on a disposed signal; `ViewContext::try_mount` returns `Result<MountedApp, FormaError>`.

#### Core Types (`crates/forma-rust-dsl/src/lib.rs`, `context.rs`, `view.rs`)

```rust
use forma_kernel::{
    ActionIntent, AxStates, ColorRole, FormaError, Key, NodeId,
    ReactiveGraph, RiskTier, Role, SurfaceRole,
};
use forma_runtime::{CommandId, ModifierOp, UiCommandV2};

/// Owned, cloneable reactive + command context (replaces `Scope<'g>`).
/// Carries zero borrowed lifetimes (`<'a>`).
#[derive(Clone)]
pub struct ViewContext {
    // Internally wraps Rc<ReactiveGraph>, Owner, ReactiveContext,
    // and callback/command registries. Never exposes &'a references.
}

impl ViewContext {
    pub fn new(graph: ReactiveGraph) -> Self;
    pub fn signal<T: PartialEq + Clone + 'static>(&self, initial: T) -> SignalHandle<T>;
    pub fn memo<T: PartialEq + Clone + 'static>(
        &self,
        compute: impl Fn() -> Result<T, FormaError> + 'static,
    ) -> MemoHandle<T>;
    pub fn effect(&self, run: impl Fn() -> Result<(), FormaError> + 'static) -> Result<(), FormaError>;
    pub fn on_command(&self, id: CommandId, handler: impl Fn() + 'static);
    pub fn register_agent_action(
        &self,
        spec: AgentActionSpec,
        handler: impl Fn() + 'static,
    );
    pub fn flush(&self) -> Result<(), FormaError>;
    /// Dispose the owned reactive subtree atomically.
    pub fn dispose(self) -> Result<(), FormaError>;
}

/// Clone (non-Copy, ADR-013) ergonomic signal handle.
pub struct SignalHandle<T> { /* Signal<T> + ReactiveContext */ }
impl<T: Clone + 'static> Clone for SignalHandle<T> { /* ... */ }
impl<T: PartialEq + Clone + 'static> SignalHandle<T> {
    pub fn get(&self) -> Result<T, FormaError>;
    pub fn try_set(&self, value: T) -> Result<bool, FormaError>;
    pub fn update(&self, f: impl FnOnce(&mut T)) -> Result<bool, FormaError>;
    /// Convenience for infallible UI event closures: records error on context
    /// instead of panicking (library code has zero unwrap/expect).
    pub fn set(&self, value: T);
}

/// Flat, lifetime-free declarative view value.
#[derive(Clone, Debug)]
pub enum View {
    /// Generic layout container (row/column/stack/grid/scroll determined by `Modifier`).
    Container {
        key: Option<String>,
        modifier: Modifier,
        children: Vec<View>,
    },
    /// Text leaf (style, truncation, wrapping via `Modifier`).
    Text {
        key: Option<String>,
        content: String,
        text_role: TextRole,
        modifier: Modifier,
    },
    /// Interactive trigger primitive (always carries `Role::Button` + non-empty name).
    Button {
        key: Option<String>,
        label: String,
        variant: TriggerIntent,
        modifier: Modifier,
    },
    /// Text input primitive (`Role::TextInput`).
    Input {
        key: Option<String>,
        name: String,
        value: String,
        placeholder: String,
        modifier: Modifier,
    },
    /// Selection primitive (`Role::Checkbox` or `Role::Radio` or `Role::Switch`).
    Toggle {
        key: Option<String>,
        kind: ToggleKind,
        label: String,
        checked: bool,
        indeterminate: bool,
        modifier: Modifier,
    },
    /// Portal overlay anchored to the owning node (wired to `FrameEngine::push_overlay`).
    Overlay {
        key: Option<String>,
        kind: OverlayKind,
        open: bool,
        dismiss_on_outside: bool,
        modal_scrim: bool,
        modifier: Modifier,
        content: Box<View>,
    },
}

/// Ergonomic free constructors (replace verbose `View::Element(Element::column(...))`).
pub fn column(children: impl IntoViews) -> View;
pub fn row(children: impl IntoViews) -> View;
pub fn stack(children: impl IntoViews) -> View;
pub fn scroll(children: impl IntoViews) -> View;
pub fn text(content: impl Into<String>) -> View;
pub fn title(content: impl Into<String>) -> View;
pub fn caption(content: impl Into<String>) -> View;
pub fn button(label: impl Into<String>) -> View;
pub fn input(name: impl Into<String>, value: impl Into<String>) -> View;
pub fn checkbox(label: impl Into<String>, checked: bool) -> View;
pub fn radio(label: impl Into<String>, selected: bool) -> View;

/// Owned runner binding a `FrameEngine`, `ViewContext`, and mounted tree.
pub struct MountedApp { /* FrameEngine + ViewContext + UiCommandExecutorV2 + root NodeId */ }
impl MountedApp {
    pub fn mount(
        engine: FrameEngine,
        cx: ViewContext,
        build: impl Fn(&ViewContext) -> Result<View, FormaError> + 'static,
    ) -> Result<Self, FormaError>;
    pub fn tick(&mut self) -> Result<TickReport, FormaError>;
    pub fn tick_with_inputs(&mut self, inputs: &[EngineInput]) -> Result<TickReport, FormaError>;
    pub fn root(&self) -> NodeId;
    pub fn into_parts(self) -> (FrameEngine, ViewContext);
}
```

> **Note on closures in `Modifier`**: `View` itself stays `Clone + Debug` and serializable to `UiCommandV2`! Event handlers attached via `.on_click(cx, move || ...)` allocate a `CallbackId(u32)` inside `ViewContext` and store only `ModifierOp::BindCallback { event: CallbackEvent::Click, id: CallbackId }` inside `Modifier`. This cleanly separates **pure data IR** from **host closures**, preserving deterministic snapshot/diffing, `FUIC` v2 wire portability, and zero-lifetime `View` values.

#### Before vs. After: Reactive Counter (`Forma-Rust`)

**Before** (`crates/forma-rust-dsl/examples/counter_demo.rs`, **102 LOC**, excerpted key ceremony):
- Creates `FrameEngine`, `CpuBackend`, `ReactiveGraph`, `Scope::new(&graph)`.
- Calls `cx.signal(0u32)?`.
- Builds `View::Element(Element::column(12.0).padding(20.0).push(...).push(Button::new("加一").action("inc").agent_action(...)))`.
- Manually calls `let root = engine.create_node(); let mut mounted = mount(&mut engine, Some(root), &view)?;`.
- Extracts `let action = mounted.actions[0].clone();` (fragile positional index + string `"inc"`).
- Manually calls `bind(&mut engine, &action, move || { let _ = count_in.set(count_in.get().unwrap_or(0) + 1); })?;`.
- Runs `engine.tick`, manually fetches `engine.cache().final_layout(action.node)` to compute `click_at`, runs `tick_with_inputs`.
- Duplicates the entire `View` construction to call `update(&mut engine, &mut mounted, &updated)?` and ticks again.

**After** (`Forma-Rust` DSL v2, **14 LOC** for the full reactive counter view + mount — setup runs once, reactive builder closure runs on signal changes):

```rust
use forma_rust_dsl::prelude::*;

pub fn counter_app(cx: ViewContext) -> Result<impl Fn() -> Result<View, FormaError>, FormaError> {
    let count = cx.signal(0u32)?; // Setup runs ONCE — never resets on rebuild
    let inc = count.clone();
    Ok(move || {
        let inc = inc.clone();
        Ok(column([
            title("FormaUI Counter"),
            text(format!("Count: {}", count.get()?)),
            button("Increment").with(
                Modifier::new()
                    .on_click(&cx, move || { let _ = inc.update(|n| *n += 1); })
                    .agent_action("increment", RiskTier::ReversibleMutation, "Increment counter"),
            ),
        ]).with(Modifier::new().gap(12.0).padding(20.0)))
    })
}
// Mount: let mut app = MountedApp::mount(engine, cx, counter_app)?;
```

- **Lines**: **15 LOC** view/setup + **1 LOC** mount (down from 102 LOC, **−84% LOC**), with **zero signal-reset bugs**.
- **Reactive updates**: `counter_app` returns a render closure whose tracked `count.get()` edges live in `ReactiveGraph`; `MountedApp::tick()` flushes dirty signals (P1), re-invokes only the returned render closure, diffs `View` into minimal `UiCommandV2` ops, and preserves focus/scroll/node identity.
- **No stringly-typed `action("inc")`, no `actions[0]`, no manual `update()` rebuild**.

---

### 4.2 Orthogonal Value-Based `Modifier` Pipeline

#### Design Principles
- **Value type, copy-cheap ops**: `Modifier` wraps `Vec<ModifierOp>` (empty `Modifier::new()` performs zero heap allocation). Chaining `.then(other)` or `.padding(12.0)` appends operations **in declared order** — order is semantically meaningful, not flattened into an unordered bag.
- **Single source of truth across layers**: `ModifierOp` lives in `forma-runtime` (L3) using only `forma-kernel` value types (`ColorRole`, `SurfaceRole`, `Stroke`, `BoxShadowSpec`, `Role`, `AxStates`, `Key`, `ActionIntent`, `RiskTier`), so `forma-rust-dsl`, `forma-runtime-ts`, and `forma-uniffi` all emit the exact same `ModifierOp` stream.
- **Composable user modifiers**: `trait ViewModifier` allows reusable, domain-named modifier bundles without macro magic or widget inheritance.

#### All 8 Orthogonal `ModifierOp` Categories (`crates/forma-runtime/src/modifier.rs`)

```rust
/// Ordered, value-based modifier chain (zero lifetimes, wire-encodable in FUIC v2).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Modifier {
    pub ops: Vec<ModifierOp>,
}

/// Extensibility trait for user-defined composite modifiers.
pub trait ViewModifier {
    fn apply(&self, base: Modifier) -> Modifier;
}

impl Modifier {
    pub const fn new() -> Self { Self { ops: Vec::new() } }
    pub fn push(mut self, op: ModifierOp) -> Self { self.ops.push(op); self }
    pub fn then(mut self, other: Modifier) -> Self { self.ops.extend(other.ops); self }
    pub fn apply(self, custom: impl ViewModifier) -> Self { custom.apply(self) }
    // Ergonomic typed builders for all 8 categories below...
}

#[derive(Clone, Debug, PartialEq)]
pub enum ModifierOp {
    // ── 1. Layout / Sizing / Box Model (order-sensitive layer ops) ───────────
    Width(SizeSpec),                // Fixed(f32) | Percent(f32) | Auto
    Height(SizeSpec),
    MinSize { width: SizeSpec, height: SizeSpec },
    MaxSize { width: SizeSpec, height: SizeSpec },
    AspectRatio(f32),               // width / height (> 0.0, finite)
    Padding(Insets),                // [top, right, bottom, left] dp
    Margin(Insets),                 // [top, right, bottom, left] dp
    Gap(f32),
    Direction(LayoutDirection),     // Row | Column
    Flex { grow: Option<f32>, shrink: Option<f32>, basis: Option<SizeSpec>, wrap: Option<bool> },
    Align { items: Option<LayoutAlign>, justify: Option<LayoutJustify>, align_self: Option<LayoutAlign> },
    Scroll { axis: ScrollAxis, offset: Option<f32> },
    ZIndex(i16),
    ContentClamp { max_ch: u16 },   // EI-03 line-length guard (45–75ch / 25–40 CJK)

    // ── 2. Surface / Visuals (painted sequentially in order) ─────────────────
    Background(ColorSpecV2),        // Literal([u8;4]) | Role { role, fallback }
    Foreground(ColorSpecV2),
    Surface(SurfaceRole),           // Canvas | Elevated | Chrome | Transient | Scrim
    Border(BorderSpec),             // width, ColorSpecV2 (fixes 53× DefaultPack hardcode!)
    CornerRadius(RadiusSpec),       // Explicit([f32;4]) | Concentric { min_radius: f32 } (EI-06)
    Shadow(BoxShadowSpec),
    Opacity(f32),                   // 0.0..=1.0
    Clip(ClipShape),                // None | Rect | RoundedRect | Circle

    // ── 3. Visual State Overrides ────────────────────────────────────────────
    /// Applies nested ops only while the node satisfies `state` (active state mask).
    WhenState { state: VisualStateSelector, ops: Vec<ModifierOp> },
    // VisualStateSelector: Hovered | Pressed | Focused | Disabled | Error | Selected | Checked

    // ── 4. Pointer / Drag / Gesture / Keyboard / Shortcut Bindings ───────────
    Command(CommandId),
    BindCallback { event: CallbackEvent, id: CallbackId },
    Drag { axis: DragAxis, threshold_dp: f32, command: Option<CommandId>, callback: Option<CallbackId> },
    Gesture { kind: GestureKind, callback: CallbackId },
    Shortcut { chord: KeyChord, command: CommandId }, // uses all 12 kernel Key variants + Modifiers
    ActionIntent(ActionIntent),     // Primary | Secondary | Destructive (EI-07)
    AgentAction { name: String, description: String, risk: RiskTier },
    Cursor(CursorKind),
    HitSlop(Insets),                // Additive floor; cannot shrink below EI-01 minimum

    // ── 5. Declarative Transitions / Motion Specs ────────────────────────────
    Transition(TransitionSpec),     // property mask + SpringParams { stiffness, damping, mass } | LinearMs(u16)

    // ── 6. Accessibility Annotations ─────────────────────────────────────────
    AxRole(Role),                   // All 27 kernel variants
    AxName(String),
    AxStates { set: AxStates, clear: AxStates }, // All 14 kernel bits (0..=13)
    AxLive(LiveRegion),             // Off | Polite | Assertive
    FocusOrder(i16),
    Focusable(bool),
    FocusTrap(bool),

    // ── 7. Subtree Environment Overrides ─────────────────────────────────────
    EnvOverride(EnvOverride),       // ColorScheme | ContrastMode | Density | StylePackageId | TextScale | Locale | Custom { key, value }

    // ── 8. Escape Hatch (delegated paint; wire carries Static only, in-memory supports Dynamic) ─
    CustomPaint(CustomPaintSpec), // Static(Vec<SceneItem>) on wire; Dynamic hook registered in host via CallbackId
}
```

#### Exact Fold / Order Semantics

Modifiers execute as a **left-to-right outside-in box pipeline** (identical mental model to Compose `Modifier` and explicit unlike CSS bag merging):

1. **Box-Model Layering (`padding` vs. `background` vs. `border`)**:
   - **`Modifier::new().padding(16.0).background(Surface)`** → outer **margin/padding frame** first shrinks the content box by 16 dp on each side; **then** `background(Surface)` paints **only inside** the padded inner box (creating a 16 dp transparent inset around the colored surface).
   - **`Modifier::new().background(Surface).padding(16.0)`** → `background(Surface)` paints the **outer box** at full size; **then** `padding(16.0)` insets child layout by 16 dp inside the colored surface.
   - **Rule**: At fold time, the executor tracks a `LayerCursor { paint_inset: Insets, layout_inset: Insets, active_radii: [f32; 4] }`:
     - `Padding(p)` advances `paint_inset += p` and `layout_inset += p`.
     - `Background(c)` / `Surface(r)` / `Border(b)` / `Shadow(s)` / `Clip(shape)` attach a `PaintLayer` anchored at the current `paint_inset` rectangle.
     - `Margin(m)` applies exclusively to the node's outer Taffy `Style::margin` regardless of position (outer space is not paintable).
     - `CornerRadius(Concentric { min_radius })` reads the nearest ancestor's effective radius minus accumulated `paint_inset` (`EI-06`: `R_inner = max(min_radius, R_outer - inset)`).
     - `WhenState { state, ops }` evaluates against the node's resolved runtime interaction state at P4/P5, overriding only the properties present in `ops` (never deleting unrelated base ops).
     - **Fast path**: When a node has `<= 1` `PaintLayer` and zero inset between `Background`/`Border` and outer box (the ~90% common case), the executor folds directly onto the existing `FrameEngine` `NodeId` with **zero wrapper nodes**! Only when `padding` precedes `background` (or multiple distinct `PaintLayer` insets exist) does the executor emit an internal paint-box entry in the node's ordered layer list — never allocating extra `NodeArena` nodes or polluting the AX tree.

```text
Example A: .padding(16).background(Accent)     Example B: .background(Accent).padding(16)
+----------------------------------------+     +----------------------------------------+
|  (transparent 16dp)                    |     |  [Accent fill covers full outer box]   |
|  +----------------------------------+  |     |  +----------------------------------+  |
|  | [Accent fill]                    |  |     |  |  child content (inset 16dp)      |  |
|  |  child content                   |  |     |  |                                  |  |
|  +----------------------------------+  |     |  +----------------------------------+  |
+----------------------------------------+     +----------------------------------------+
```

2. **Conflict Resolution & `EI-01..08` Enforcement Matrix**:

| Invariant | Potential Modifier Conflict | Mandatory Resolution (Unbypassable) |
| :--- | :--- | :--- |
| **EI-01** (Min hit target) | Interactive node sets `.size(16, 16)` or `.hit_slop(0)` | `HitSlop` is **floored** to `adaptive_env.primary_pointer.min_hit_px()`; layout box stays 16×16 while P4 geometry expands hit rect. Explicit smaller `HitSlop` never shrinks below the floor. |
| **EI-02** (Contrast guard) | Translucent `Background` or `Opacity` drops APCA Lc below threshold | Resolved at P5/P6 via adaptive scrim/luminance guard; `Opacity` cannot disable scrim protection on `SurfaceRole::Transient`/`Chrome` text layers. |
| **EI-03** (Readable measure) | Text sets `.max_width(2000)` with no clamp | `ContentClamp` remains opt-out only for code/table roles; body text defaults to `45–75 ch` (`25–40` CJK chars). |
| **EI-04** (Keyboard & focus) | `.focusable(false)` on interactive `Role` or missing focus ring | Rejected or flagged by `audit_ergonomics`; `FocusOrder` never traps Tab outside `FocusTrap(true)` modals (`OverlayKind::Modal`). |
| **EI-05** (Motion safety) | `Transition` specifies spatial spring when `ReducedMotion` is active | `MotionRuntime` forces spatial displacement deltas to zero and switches to instant/fade settling; animations remain velocity-preserving & interruptible. |
| **EI-06** (Concentric radii & safe area) | Explicit inner radius `> outer - inset` or node overlaps safe area | `Concentric` auto-computes `max(min_radius, R_outer - inset)`; `AppScaffold` applies `SafeInsets` after user `Margin`. |
| **EI-07** (Destructive guard) | `.action_intent(Destructive)` + `.shortcut(Enter)` | Kernel/executor **rejects or suppresses** default Enter/Space activation; `AgentAction { risk: Destructive }` always routes through `HitlLedger`. |
| **EI-08** (Semantics & non-hover-only) | Interactive `Role` with empty `AxName`, or `WhenState(Hovered)` exposing exclusive `BindCallback` | Empty `AxName` on interactive role returns `Err(FormaError::MissingAccessibleName { node })` before mutation; hover-only actions fail `audit_ergonomics`. |

3. **Custom Composite `Modifier` Example**:

```rust
/// Reusable app-defined surface card modifier (zero allocations when composed).
pub struct CardSurface {
    pub padding: f32,
    pub selected: bool,
}

impl ViewModifier for CardSurface {
    fn apply(&self, base: Modifier) -> Modifier {
        let border_role = if self.selected { ColorRole::Accent } else { ColorRole::Border };
        base.surface(SurfaceRole::Elevated)
            .corner_radius(RadiusSpec::Concentric { min_radius: 4.0 })
            .border(BorderSpec::role(if self.selected { 2.0 } else { 1.0 }, border_role))
            .padding(self.padding)
            .when_state(VisualStateSelector::Hovered, |m| {
                m.border(BorderSpec::role(1.5, ColorRole::Accent))
            })
            .transition(TransitionSpec::spring(Springs::SNAPPY))
    }
}

// Usage:
let card = column([title("Status"), text("All systems nominal")])
    .with(Modifier::new().apply(CardSurface { padding: 16.0, selected: false }));
```

4. **Widget Struct Deduplication**:
   - All 26 widget modules in `crates/forma-rust-dsl/src/widgets/` drop duplicated `fill`/`border`/`padding`/`width`/`height`/`key` fields and all 53 `DefaultPack.tokens()` calls, keeping only widget-specific domain state + `pub modifier: Modifier`, and resolving borders/fills via `ColorRole` / `SurfaceRole` at frame time.

---

### 4.3 `UiCommand` IR v2 & `FUIC` v2 Binary Wire Format

#### Single-Source-of-Truth Schema (Zero Drift)
A single declarative schema file (`crates/forma-runtime/src/ir_schema.rs` using `const` tables, zero proc-macro or external build dep) defines:
- `NODE_KINDS` (`0..=6`: `View`, `Text`, `Button`, `Input`, `Checkbox`, `Radio`, `Overlay`)
- `AX_ROLES` (**all 27** `forma_kernel::Role` variants, bytes `0..=26`, compile-time exhaustiveness check via `match`)
- `COLOR_ROLES` (**all 13** `forma_kernel::ColorRole` variants, bytes `0..=12`, compile-time exhaustive)
- `SURFACE_ROLES` (**all 5** `forma_kernel::SurfaceRole` variants, bytes `0..=4`)
- `AX_STATE_BITS` (**all 14** `AxStates` bits, `0..=13`, compile-time mask assertion `ALL_AX_STATES_MASK == 0x3FFF`)
- `KEYS` (**all 12** `forma_kernel::Key` variants, bytes `0..=11`, compile-time exhaustive)
- `MODIFIER_OP_TAGS` (compact `u8` discriminant per `ModifierOp`)

A new subcommand in `forma-cli` (`forma codegen-ir --check`) emits:
1. `packages/forma-ts/src/generated_ir.js` (constants + `FUIC` v2 encoder)
2. `packages/forma-ts/types/generated_ir.d.ts` (strict union types for all 27 roles, 13 color roles, 14 `AxStates`, 12 keys)
3. UniFFI enum parity test vectors in `bindings/forma-uniffi/tests/`

CI fails if generated artifacts drift from `ir_schema.rs`.

#### `UiCommandV2` Rust Definition (`crates/forma-runtime/src/ir.rs`)

```rust
pub const FUIC_MAGIC: &[u8; 4] = b"FUIC";
pub const FUIC_VERSION_V2: u8 = 2;

#[derive(Clone, Debug, PartialEq)]
pub enum UiCommandV2 {
    CreateNode { id: CommandNodeId, kind: NodeKindV2, key: Option<String> },
    /// Replaces or appends the node's ordered `ModifierOp` stream.
    /// `mode`: Replace (default on patch) | Append (incremental composition).
    SetModifiers { id: CommandNodeId, mode: ModifierMode, ops: Vec<ModifierOp> },
    SetText { id: CommandNodeId, text: String, role: TextRole, multiline: bool },
    InsertChild { parent: CommandNodeId, child: CommandNodeId, index: Option<u32> },
    RemoveSubtree { id: CommandNodeId },
    /// Portal overlay lifecycle (maps directly to `FrameEngine::push_overlay` / `pop_overlay`).
    OverlayOp { id: CommandNodeId, op: OverlayCommand },
    /// Programmatic drag session control (maps to `FrameEngine` `DragSession`).
    DragOp { id: CommandNodeId, op: DragCommand },
    /// Subtree `Environment` override (resolved dynamically during P2/P3/P5).
    SetEnv { id: CommandNodeId, overrides: Vec<EnvOverride> },
    /// Dispatches or binds a typed `CommandId` (symmetric with shortcuts & agent actions).
    BindCommand { id: CommandNodeId, command: CommandId, event: CallbackEvent },
    Commit { root: CommandNodeId },
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum NodeKindV2 {
    View = 0,
    Text = 1,
    Button = 2,
    Input = 3,
    Checkbox = 4,
    Radio = 5,
    Overlay = 6,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum OverlayCommand {
    Open { kind: OverlayKind, anchor: Option<CommandNodeId>, dismiss_on_outside: bool, modal_scrim: bool },
    Close,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum DragCommand {
    Begin { pointer_x: f32, pointer_y: f32 },
    Update { dx: f32, dy: f32 },
    End,
    Cancel,
}
```

#### `FUIC` v2 Binary Wire Table (Little-Endian, Deterministic)

Header (10 bytes):

| Offset | Size | Field | Value / Notes |
| ---: | ---: | :--- | :--- |
| `0` | 4 | `magic` | `b"FUIC"` (`0x46 0x55 0x49 0x43`) |
| `4` | 1 | `version` | `2` (`decode_batch_v2` rejects version `!= 2` with `FormaError::InvalidOperation`) |
| `5` | 1 | `flags` | Reserved (`0x00`; bit `0` reserved for future string-intern table) |
| `6` | 4 | `count` | `u32` LE number of commands in batch |

Command Frame Tags (`u8` tag followed by payload):

| Tag | Variant | Binary Payload (all integers/floats LE) |
| ---: | :--- | :--- |
| `0x01` | `CreateNode` | `id: u32`, `kind: u8 (0..=6)`, `key: OptStr` |
| `0x02` | `SetModifiers` | `id: u32`, `mode: u8 (0=Replace, 1=Append)`, `op_count: u16`, `ops: [ModifierOpFrame; op_count]` |
| `0x03` | `SetText` | `id: u32`, `role: u16` (explicit append-only `TextRole` discriminant), `multiline: u8 (0\|1)`, `text: Str` |
| `0x04` | `InsertChild` | `parent: u32`, `child: u32`, `index: OptU32` |
| `0x05` | `RemoveSubtree` | `id: u32` |
| `0x06` | `OverlayOp` | `id: u32`, `op: u8 (0=Close, 1=Open)`, if `Open`: `kind: u8 (0..=4)`, `anchor: OptU32`, `flags: u8 (bit0=dismiss_on_outside, bit1=modal_scrim)` |
| `0x07` | `DragOp` | `id: u32`, `op: u8 (0=Begin, 1=Update, 2=End, 3=Cancel)`, if `Begin/Update`: `x: f32, y: f32` *(routes into `SPEC-V2-04` `GestureArena` / `Gesture::Drag`)* |
| `0x08` | `SetEnv` | `id: u32`, `count: u16`, `entries: [EnvOverrideFrame; count]` |
| `0x09` | `BindCommand` | `id: u32`, `event: u8`, `command_id: u64` |
| `0x0A` | `Commit` | `root: u32` |

`ModifierOpFrame`: `op_tag: u8` + compact typed payload (exhaustive table generated from `ir_schema.rs`, with explicit `u16` wire discriminants for `TextRole`, `PartId`, and `IconId`):

- Layout (`0x01..0x0F`): `Width(0x01, Dim)`, `Height(0x02, Dim)`, `MinWidth(0x03, Dim)`, `MaxWidth(0x04, Dim)`, `MinHeight(0x05, Dim)`, `Padding(0x06, [f32;4])`, `Margin(0x07, [f32;4])`, `Gap(0x08, f32)`, `FlexGrow(0x09, f32)`, `FlexShrink(0x0A, f32)`, `Align(0x0B, u8)`, `Justify(0x0C, u8)`, `FlexWrap(0x0D, u8)`, `AspectRatio(0x0E, f32)`, `Overflow(0x0F, u8)`.
- Visual (`0x10..0x1F`): `Background(0x10, ColorSpecV2)`, `Foreground(0x11, ColorSpecV2)`, `Surface(0x12, u8)`, `Border(0x13, BorderSpecV2)`, `CornerRadius(0x14, [f32;4])`, `Shadow(0x15, ShadowSpecV2)`, `Opacity(0x16, f32)`, `Clip(0x17, u8)`.
- State (`0x20`): `WhenState(0x20, selector: u8, sub_count: u16, sub_ops: [ModifierOpFrame])` (max depth `<= 2`).
- Input/Command (`0x30..0x3F`): `OnClick(0x30, u32)`, `OnInput(0x31, u32)`, `Gesture(0x32, u8 kind, u8 axis, u32 cb_id)`, `BindCommand(0x33, u8 event, u64 cmd_id)`, `Shortcut(0x34, u8 mods, u8 key_0..11, u64 cmd_id)`, `AgentAction(0x35, u64 cmd_id, u8 risk)`.
- Motion (`0x40..0x4F`): `Transition(0x40, u8 tier, u16 duration_ms)`.
- AX (`0x50..0x5F`): `AxRole(0x50, u8 0..26)`, `AxName(0x51, Str)`, `AxStates(0x52, set: u16, clear: u16)` (all 14 bits `0x3FFF`), `AxLive(0x53, u8)`, `FocusOrder(0x54, i16)`, `Focusable(0x55, u8)`, `FocusTrap(0x56, u8)`.
- Env (`0x60`): `EnvOverride(0x60, EnvOverrideFrame { key_tag: u8, value_bytes })`.
- Paint (`0x70`): `CustomPaintStatic(0x70, scene_item_count: u16, items)`.

`FUEV` v2 return frame: header `[b"FUEV", ver=2u8, flags=0u8, count: u32 LE]`, followed by event frames `Command(0x01, u64)`, `Callback(0x02, u32)`, `Drag(0x03, node: u32, phase: u8, dx: f32, dy: f32)`, `OverlayClosed(0x04, node: u32)`, `KeyShortcut(0x05, u64)`.
- **Validation invariant**: Before mutating `FrameEngine`, `UiCommandExecutorV2` validates finite positive dimensions, valid enum bytes, `Role::is_interactive() => !ax_name.is_empty()`, `AxStates` unknown bits rejected (`bits & !0x3FFF == 0`), `Key` bytes `0..=11`, and maximum `WhenState` nesting depth `<= 2`.
- **Event Return Stream (`FUEV` v2)**: After `tick()`, `executor.drain_events()` returns typed `UiEventV2` items (`Command(CommandId)`, `Callback(CallbackId)`, `Drag { id, phase, dx, dy }`, `OverlayClosed(CommandNodeId)`, `KeyShortcut(CommandId)`), encoded compactly for JS and UniFFI hosts without JSON stringification.

---

### 4.4 `Forma-TS` v2 & Web-Native Host Mode

Per the project's strategic direction (*one Rust microkernel + consistent multi-language API*), `Forma-TS` v2 eliminates duplicate runtime logic and runs identically on **both** native QuickJS hosts and **Web browsers (0 KB embedded JS engine)**:

```text
  Native (macOS / Linux / OHOS / Mobile):        Web Browser (wasm32-unknown-unknown):
  [Forma-TS App] -> generated_ir.js              [Forma-TS App] -> generated_ir.js
        | (rquickjs)                                   | (direct browser JS engine!)
        v  FUIC v2 Uint8Array                          v  FUIC v2 Uint8Array
  [forma-runtime-ts Bridge]                      [wasm-bindgen submit_fuic_v2(bytes)]
        \                                              /
         +------------> [UiCommandExecutorV2] <-------+
                               |
                        [FrameEngine (Rust)]
```

- **Host-mode API contract** (`forma-runtime/src/ir.rs` & `forma-platform/src/web/`):
  - `submit_fuic_v2(bytes: &[u8]) -> Result<CommandNodeId, FormaError>`
  - `drain_events_v2() -> Vec<UiEventV2>`
  - In `wasm32`, `forma-platform` exposes those two functions via `wasm_bindgen`, removing any requirement to compile `rquickjs` into WASM.
- **Typed `Forma-TS` v2 Counter (12 LOC, zero drift, generated types)**:

```ts
import { column, title, text, button, Modifier, signal } from "forma/ui";

export function counterApp() {
  const count = signal(0);
  return column(
    title("FormaUI Counter"),
    text(() => `Count: ${count.get()}`),
    button("Increment").with(
      Modifier.new().onClick(() => count.set(count.get() + 1))
        .agentAction("increment", "reversible", "Increment counter")
    ),
  ).with(Modifier.new().gap(12).padding(20));
}
```

- **Note on reactivity**: JS `signal`/`computed`/`effect` stays a thin handle over `forma-kernel::ReactiveGraph` (exact semantics & `MAX_REACTIVE_DEPTH = 64`). Follow-up alignment with `SPEC-V2-01` determines whether `ReactiveBridge` can be further shrunk by exposing flat kernel node IDs for memos/effects.

---

### 4.5 Incremental `Forma-UniFFI` v2 Tree Diffing & Callbacks

`bindings/forma-uniffi` eliminates full `unmount` + remount and enables push callbacks across Swift, Kotlin, and Python:

```rust
/// Host-implemented push callback interface (replaces tick-only string polling).
#[uniffi::export(callback_interface)]
pub trait FfiActionHandler: Send + Sync {
    fn on_command(&self, command_id: u64);
    fn on_callback(&self, callback_id: u32);
    fn on_drag(&self, node_id: u64, phase: FfiDragPhase, dx: f32, dy: f32);
    fn on_overlay_closed(&self, node_id: u64);
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiTreeDiffReport {
    pub root_node_id: u64,
    pub created: u32,
    pub updated: u32,
    pub moved: u32,
    pub removed: u32,
}

#[uniffi::export]
impl FormaSession {
    /// Incremental keyed tree synchronization (replaces full-remount `mount_view_tree`).
    pub fn sync_tree(&self, root: FfiViewNodeV2) -> Result<FfiTreeDiffReport, FormaFfiError>;
    /// Direct zero-drift FUIC v2 submission (shared with JS/Python codegen clients).
    pub fn apply_fuic_v2(&self, bytes: Vec<u8>) -> Result<u64, FormaFfiError>;
    /// Register push handler invoked on P0 dispatch (optional; events also drained in `tick`).
    pub fn set_action_handler(&self, handler: Box<dyn FfiActionHandler>);
    /// Full 13-role token snapshot (adds `success`, `warning`, `info`).
    pub fn resolve_tokens_v2(&self) -> Result<FfiResolvedTokensV2, FormaFfiError>;
}
```

**Diff Algorithm Contract (`sync_tree`)**:
1. Compare previous `FfiViewNodeV2` snapshot against new `FfiViewNodeV2` using the **same** keyed-then-indexed reconciliation rule as `forma-rust-dsl` and `forma-ts` (all children have unique `Some(key)` → keyed reuse/move/remove; otherwise positional index diff when `kind` matches).
2. Emit minimal `UiCommandV2` commands (`CreateNode`, `SetModifiers`, `SetText`, `InsertChild`, `RemoveSubtree`, `OverlayOp`, `BindCommand`, `Commit`) into the session's `UiCommandExecutorV2`.
3. **Guarantee**: Unchanged subtrees retain their exact generational `NodeId`, preserving keyboard focus, scroll offset, IME state, and active `SpringSolver` animations across updates.
4. `FfiViewNodeV2` replaces untyped `role: Option<String>` with strongly typed `role: FfiAxRole` (all 27 variants), `ax_states: u16` (all 14 bits), `modifiers: Vec<FfiModifierOp>`, and `command_id: Option<u64>`.

---

## 5. Normative Requirements (RFC 2119)

- **`SPEC-V2-02-R1` (Zero Borrowed Lifetimes)**: Public types and constructors exported by `forma-rust-dsl` (`View`, `Modifier`, `ViewContext`, `SignalHandle<T>`, `MemoHandle<T>`, `MountedApp`) **MUST NOT** carry borrowed lifetime parameters (`<'a>`). `SignalHandle<T>` and `MemoHandle<T>` **MUST** implement `Clone` and **MUST NOT** implement `Copy` (`ADR-013`).
- **`SPEC-V2-02-R2` (Pure Data View / IR Separation)**: `View`, `Modifier`, `ModifierOp`, and `UiCommandV2` **MUST** remain pure owned data (`Clone + Debug + PartialEq`, no closures, no trait objects). Host closures **MUST** live solely inside `ViewContext` (Rust), `callbackMap` (TS), or `FfiActionHandler` (UniFFI), referenced by `CallbackId(u32)` or `CommandId(u64)`.
- **`SPEC-V2-02-R3` (Order-Sensitive Modifier Folding)**: `Modifier::ops` **MUST** be evaluated strictly left-to-right (outside-in). `Padding(p).Background(c)` **MUST** inset the painted background by `p`; `Background(c).Padding(p)` **MUST** paint the outer box and inset only children by `p`. When a node has `<= 1` `PaintLayer` at zero inset, the executor **MUST** fold onto the existing `NodeId` without allocating wrapper nodes.
- **`SPEC-V2-02-R4` (Unbypassable `EI-01..08`)**: `Modifier` resolution **MUST NOT** allow user ops to disable `EI-01` minimum hit-slop floor, `EI-05` `ReducedMotion` spatial suppression, `EI-06` concentric radius clamping / safe-area avoidance, `EI-07` destructive keyboard/HITL guards, or `EI-08` non-empty `AccessibleName` for interactive `Role`s.
- **`SPEC-V2-02-R5` (No Hardcoded `DefaultPack` in Widgets)**: Production widget builders under `crates/forma-rust-dsl/src/widgets/` **MUST NOT** call `DefaultPack.tokens()` directly; they **MUST** emit semantic `ColorRole` / `SurfaceRole` / `BorderSpec::role` ops resolved from the active `ResolvedTokenSet` at frame time.
- **`SPEC-V2-02-R6` (Full Kernel Enum & Bit Parity)**: `ir_schema.rs`, `UiCommandV2`, `FUIC` v2, generated `Forma-TS` (`generated_ir.js` + `.d.ts`), and `FfiViewNodeV2` **MUST** support all **27** `Role` variants (`0..=26`), all **13** `ColorRole` variants (`0..=12`), all **5** `SurfaceRole` variants (`0..=4`), all **14** `AxStates` bits (`0x3FFF`), and all **12** `Key` variants (`0..=11`). Unknown enum bytes or reserved `AxStates` bits (`bits & !0x3FFF != 0`) **MUST** be rejected with `FormaError::InvalidOperation` before mutating engine state.
- **`SPEC-V2-02-R7` (Complete Wire Round-Trip)**: Every field representable in `UiCommandV2` and `ModifierOp` (including borders, corner radii, shadows, opacity, clip, `WhenState`, `DragOp`, `OverlayOp`, `SetEnv`, `BindCommand`, and `Shortcut`) **MUST** round-trip losslessly through `encode_batch_v2` / `decode_batch_v2`.
- **`SPEC-V2-02-R8` (Wire Versioning & Bounds)**: `decode_batch_v2` **MUST** require magic `b"FUIC"` and `version == 2`, reject trailing bytes, reject non-finite/negative dimensions, cap `WhenState` nesting at `<= 2`, and enforce zero `unwrap`/`expect`/`unsafe` on untrusted byte inputs.
- **`SPEC-V2-02-R9` (Single-Source Codegen)**: `Forma-TS` IR constants, encoders, and `.d.ts` union types **MUST** be generated from `crates/forma-runtime/src/ir_schema.rs` via `forma codegen-ir` and **MUST NOT** be hand-edited.
- **`SPEC-V2-02-R10` (Web-Native `Forma-TS` Host)**: On `wasm32-unknown-unknown`, `Forma-TS` **MUST** execute in the browser's native JS engine submitting `FUIC` v2 `Uint8Array` batches to `submit_fuic_v2`, and **MUST NOT** embed `rquickjs` into the WASM binary.
- **`SPEC-V2-02-R11` (Incremental UniFFI Diff)**: `FormaSession::sync_tree` **MUST** perform keyed-then-indexed diffing against the prior tree and emit only changed `UiCommandV2` operations, preserving unchanged `NodeId`s, focus, scroll offsets, and active animations.
- **`SPEC-V2-02-R12` (Overlay & Drag Wiring)**: `Overlay` views and `ModifierOp::Drag` **MUST** wire directly to `FrameEngine::push_overlay` / `pop_overlay` and `DragSession`; `Modal` overlays **MUST** engage focus trap and restore focus on close.
- **`SPEC-V2-02-R13` (Frame-Loop Safety)**: `UiCommandExecutorV2` **MUST** call `engine.check_tree_mutation()?` on structural mutations (`InsertChild`, `RemoveSubtree`, `OverlayOp`), ensuring zero node add/remove or Signal writes from P3 through frame end.
- **`SPEC-V2-02-R14` (No New Core Crates / Ext Deps / Unsafe)**: Implementing this spec **MUST NOT** add any crate to `crates/`, **MUST NOT** add any external dependency to `Cargo.toml` (outside existing workspace deps), and **MUST** keep `unsafe_code = deny` across all touched crates.

---

## 6. Falsifiable Acceptance Criteria

| ID | Verification Test Name | Input / Action | Expected Output (Pass Condition) |
| :--- | :--- | :--- | :--- |
| **`SPEC-V2-02-AC1`** | `counter_dsl_v2_line_count_and_increment` | Mount `counter_app` (`<= 15` LOC view + mount), synthesize click on `"Increment"` | `count` becomes `1`, displayed text node updates to `"Count: 1"`, button `NodeId` unchanged across tick. |
| **`SPEC-V2-02-AC2`** | `public_dsl_api_has_zero_borrowed_lifetimes` | Compile-time assertion / `rustdoc` check on `forma-rust-dsl` public items | Zero `<'a>` lifetime params on `View`, `Modifier`, `ViewContext`, `SignalHandle`, `MemoHandle`, `MountedApp`; `SignalHandle` fails `assert_copy` check. |
| **`SPEC-V2-02-AC3`** | `modifier_padding_background_order_semantics` | Render node A with `.padding(16.0).background(Accent)` and node B with `.background(Accent).padding(16.0)` in `HeadlessShell` | Pixel at `(4, 4)` inside A is transparent/parent-bg; pixel at `(4, 4)` inside B is `Accent`. Both allocate exactly 1 `NodeId` in `NodeArena`. |
| **`SPEC-V2-02-AC4`** | `modifier_concentric_radius_and_hit_slop_invariants` | Outer radius `20.0`, padding `8.0`, inner `CornerRadius::Concentric { min_radius: 4.0 }`; interactive button sized `16x16` with `HitSlop::zero()` on touch pointer (`44px` min) | Inner resolved radius equals `12.0`; `engine.slop_rect(btn)` width/height `>= 44.0`. |
| **`SPEC-V2-02-AC5`** | `fuic_v2_roundtrip_all_kernel_enums_and_bits` | Encode & decode batch covering all 27 `Role`s, 13 `ColorRole`s, 5 `SurfaceRole`s, all 14 `AxStates` bits (`0x3FFF`), all 12 `Key` variants, `Border`, `CornerRadius`, `Shadow`, `WhenState`, `OverlayOp`, `DragOp`, `SetEnv`, `BindCommand` | `decode_batch_v2(&encode_batch_v2(&cmds)) == Ok(cmds)`; zero dropped bits (`INVALID..=MODAL` preserved). |
| **`SPEC-V2-02-AC6`** | `fuic_v2_rejects_malformed_and_v1_frames` | Decode version `1` frame, reserved `AxStates` bit `1 << 14`, trailing byte, `WhenState` depth `3`, `Role` byte `27`, interactive `Role::Button` with empty `AxName` | Every case returns `Err(FormaError::InvalidOperation)` or `Err(FormaError::MissingAccessibleName)` with `engine.table_counts()` unchanged. |
| **`SPEC-V2-02-AC7`** | `ir_schema_codegen_is_up_to_date` | Run `cargo run -q -p forma-cli -- codegen-ir --check` | Exit code `0`; zero diff between `ir_schema.rs` and `packages/forma-ts/src/generated_ir.js` + `types/generated_ir.d.ts`. |
| **`SPEC-V2-02-AC8`** | `widgets_have_zero_default_pack_hardcodes` | `grep -rn "DefaultPack" crates/forma-rust-dsl/src/widgets/` + switch active theme Light → Dark → HighContrast | Zero `DefaultPack.tokens()` hits; widget border and surface pixels update across all 3 theme modes. |
| **`SPEC-V2-02-AC9`** | `destructive_shortcut_and_agent_action_blocked` | Button with `ActionIntent::Destructive` + `Shortcut(Enter)` + `AgentAction(Destructive)` | Enter keydown increments `blocked_actions` without firing callback; Agent call requires `HitlLedger` approval. |
| **`SPEC-V2-02-AC10`** | `overlay_portal_and_drag_session_wired` | Open `OverlayKind::Modal` via `OverlayOp::Open`; trigger `DragOp::Begin/Update/End` | `engine.overlay_count() == 1`, focus trapped inside modal, closing restores prior focus; `engine.active_drag_delta()` matches `(dx, dy)` during drag and `None` after `End`. |
| **`SPEC-V2-02-AC11`** | `uniffi_sync_tree_preserves_node_identity` | Call `FormaSession::sync_tree` twice changing only 1 keyed text label in a 5-node tree | `FfiTreeDiffReport { created: 0, updated: 1, moved: 0, removed: 0 }`; root & sibling `NodeId`s identical; `FfiActionHandler::on_command` fires on click. |
| **`SPEC-V2-02-AC12`** | `web_build_excludes_quickjs` | `cargo build -p forma-platform --target wasm32-unknown-unknown` + check web build dep graph | Build succeeds; `forma-runtime-ts` / `rquickjs` absent from wasm32 web dep graph; JS test submits `FUIC` v2 `Uint8Array` to `submit_fuic_v2`. |

---

## 7. L0–L4 Layering & Dependency Verification Table

| Crate | Layer | Dependencies Used by `SPEC-V2-02` | New Ext Deps? | `no_std` Impact | ADR-018 Check |
| :--- | :---: | :--- | :---: | :--- | :---: |
| `forma-kernel` | L0 | Unchanged (`NodeId`, `Role`, `ColorRole`, `SurfaceRole`, `AxStates`, `Key`, `ActionIntent`, `RiskTier`, `FormaError`, `ReactiveGraph`, `Stroke`, `BoxShadowSpec`, `SceneItem`) | None | Unchanged (`no_std + alloc`, 0 ext deps) | PASS |
| `forma-layout` | L1 | Unchanged (`Style`, `Rect`, `Size`, `Point`, `Dimension`) | None | Unchanged | PASS |
| `forma-text` | L1 | Unchanged (`TextRole`) | None | Unchanged | PASS |
| `forma-render` | L1 | Unchanged (consumes folded `PaintLayer`s; see `SPEC-V2-04`) | None | Unchanged | PASS |
| `forma-design` | L2 | Unchanged (`ResolvedTokenSet`, `ControlKind`, `StylePackage`, `Springs`) | None | Unchanged (`no_std + alloc`, 0 ext deps) | PASS |
| `forma-runtime` | L3 | `forma-kernel`, `forma-layout`, `forma-text` (adds `ir_schema.rs`, `modifier.rs`, `UiCommandV2`, `FUIC` v2 codec, `UiCommandExecutorV2`) | None | `std` (existing) | PASS |
| `forma-rust-dsl` | L3 | `forma-kernel`, `forma-layout`, `forma-design`, `forma-runtime` (replaces `scope.rs`, simplifies `view.rs`/`mount.rs`/`widgets/`) | None | `std` (existing) | PASS |
| `forma-runtime-ts` | L3 | `forma-kernel`, `forma-layout`, `forma-design`, `forma-runtime`, `forma-render` + existing `rquickjs` (native only) | None | Native hosts only | PASS |
| `forma-platform` | L3 | Existing `wasm-bindgen`/`js-sys` exposes `submit_fuic_v2`/`drain_events_v2` on `wasm32` | None | `wasm32` skips `rquickjs` | PASS |
| `forma-ax` | L4 | Consumes `Role`/`AxStates`/`ActionIntent`/`AgentAction` metadata from kernel/runtime unchanged | None | `std` (existing) | PASS |
| `forma-cli` | L4 | Adds `codegen-ir [--check]` using `forma-runtime::ir_schema` | None | `std` (existing) | PASS |
| `bindings/forma-uniffi` | Peripheral | Adds `sync_tree`, `apply_fuic_v2`, `FfiActionHandler`, `FfiViewNodeV2`, `FfiResolvedTokensV2` | None | `std` (existing) | PASS |

---

## 8. Cross-Spec Interface Contracts

### 8.1 Exported & Consumed Types

| Type / Contract | Owning Crate | Layer | Exported To / Consumed By | Notes |
| :--- | :--- | :---: | :--- | :--- |
| `CommandId(u64)`, `KeyChord` | `forma-kernel::command` (L0) | `forma-runtime`, `forma-rust-dsl`, `forma-runtime-ts`, `forma-ax`, `forma-uniffi` | **Resolved**: single canonical L0 type shared with `SPEC-V2-01` `CommandRegistry`. |
| `CallbackId(u32)`, `CallbackEvent` | `forma-runtime` | L3 | `forma-rust-dsl`, `forma-runtime-ts`, `forma-uniffi` | Host-local callback key; pure data on wire. |
| `Modifier`, `ModifierOp`, `ViewModifier` | `forma-runtime` (`ViewModifier` re-exported in `forma-rust-dsl`) | L3 | `forma-rust-dsl`, `forma-runtime-ts`, `forma-uniffi`, `SPEC-V2-03` | Covers all 8 orthogonal categories. |
| `UiCommandV2`, `NodeKindV2`, `UiCommandExecutorV2` | `forma-runtime` | L3 | `forma-rust-dsl`, `forma-runtime-ts`, `forma-platform` (web), `forma-uniffi` | Replaces `UiCommand` v1 & `NodePropPatch`. |
| `UiEventV2` + `FUEV` v2 codec | `forma-runtime` | L3 | `forma-runtime-ts`, `forma-platform` (web), `forma-uniffi` | Typed return event stream. |
| `ir_schema` constant tables | `forma-runtime` | L3 | `forma-cli codegen-ir`, `forma-uniffi` tests | SSOT for Rust/JS/TS/UniFFI parity; includes explicit `u16` discriminants for 7-tier `TextRole`, `PartId`, and `IconId`. |
| `View`, `ViewContext`, `SignalHandle<T>`, `MemoHandle<T>`, `MountedApp` | `forma-rust-dsl` | L3 | Applications, `forma-cli` | Zero `<'a>` lifetimes; `Clone` non-`Copy` signals. |
| `PaintLayer` (folded from `Modifier`) | `forma-runtime` | L3 | `SPEC-V2-04` (`forma-render`) | Ordered inset-aware background/border/shadow/clip layers; damage rects stay bounded by node bounds. |
| `BorderRole` / `BorderSpec::role` | `forma-runtime` (referencing `ColorRole`) | L3 | `SPEC-V2-03` (DTCG/tokens), `forma-rust-dsl` widgets | Eliminates all `DefaultPack.tokens()` hardcodes. |
| `EnvOverride` | `forma-runtime` | L3 | `SPEC-V2-03` (`StylePackage`, `AdaptiveEnvironment`), `SPEC-V2-05` (`audit_ergonomics`) | Subtree-scoped theme/contrast/density/locale overrides backed by `SPEC-V2-01` `EnvironmentScope`. |
| `FfiViewNodeV2`, `FfiTreeDiffReport`, `FfiActionHandler`, `FfiResolvedTokensV2` | `bindings/forma-uniffi` | Periph. | Swift, Kotlin, Python hosts | Keyed incremental sync + push callbacks. |

### 8.2 Resolved Cross-Spec Decisions (SSOT)

1. **`CommandId` & `KeyChord` (`SPEC-V2-01`)**: **Resolved** — live in `forma-kernel::command` (L0). `forma-runtime::ir` reuses those exact types with zero duplication.
2. **`PaintLayer` vs. Damage Rects (`SPEC-V2-04`)**: **Resolved** — ordered per-node `PaintLayer` list is recorded strictly inside the node's layout/visual bounds so `ADR-020` damage-rect culling remains sound; `BackdropBlur` continues to obey `ADR-020` full/expanded-region invalidation.
3. **`TextRole`, `PartId`, `IconId` Wire Stability (`SPEC-V2-03`)**: **Resolved** — `ir_schema.rs` assigns explicit append-only `u16` discriminants for all 7 `TextRole` tiers (`Display`..`Mono`), `PartId`, and `IconId` prior to freezing `FUIC` v2.
4. **Live `AgentAction` & A2UI 1.0 (`SPEC-V2-05`)**: **Resolved** — `A2uiCompiler::compile_line` emits `UiCommandV2` directly; `ViewContext::register_agent_action` registers into `SPEC-V2-01`'s `CommandRegistry`, exposed live by `forma-ax`.
5. **`ReactiveBridge` Scope (`SPEC-V2-01`)**: **Resolved** — native QuickJS (`forma-runtime-ts`) keeps a slimmed poll-driven `ReactiveBridge`; Web-native `Forma-TS` bypasses `rquickjs` entirely and emits `FUIC` v2 `Uint8Array` batches directly to `submit_fuic_v2`.

---

## 9. Before / After LOC & Complexity Estimate

| Component | Before (Verified Baseline) | After (v2 Estimate) | Delta | Key Reason |
| :--- | ---: | ---: | ---: | :--- |
| `crates/forma-rust-dsl/src/scope.rs` | 180 | 140 (`context.rs`) | **−40** | Unified owned `ViewContext`, no lifetime plumbing |
| `crates/forma-rust-dsl/src/view.rs` | 1,386 | ~620 | **−766** | 32 duplicated fields replaced by `Modifier` + free ctors |
| `crates/forma-rust-dsl/src/mount.rs` | 1,820 | ~1,050 | **−770** | Single `MountedApp` + `UiCommandV2`, drops `mount_with_style` split |
| `crates/forma-rust-dsl/src/primitives.rs` | 1,393 | ~900 | **−493** | Composes `Modifier` bundles instead of duplicating builders |
| `crates/forma-rust-dsl/src/widgets/*.rs` *(total incl. tests; WT `00dd255`: 25 files / 9,878 LOC; Wave 10: 26 files / 10,663 LOC)* | ~9,878 (WT) | ~5,490 (consolidated per `SPEC-V2-03`) | **−4,388** | Drops duplicated layout/style fields & 53 `DefaultPack.tokens()` sites |
| `crates/forma-runtime/src/ir.rs` (+ `ir_schema.rs`, `modifier.rs`) | 2,062 | ~1,550 | **−512** | Drops 33-field `NodePropPatch` + `BIT_EXT` boilerplate; gains full IR v2 |
| `crates/forma-runtime-ts/src/bridge.rs` | 2,663 | ~1,450 | **−1,213** | Deletes legacy JSON `Props`, per-node calls, `pollActions` |
| `packages/forma-ts/src/forma.js` (+ generated) | 935 | ~420 hand + ~250 gen | **−265** | Generated encoder/constants; drops legacy JSON path |
| `bindings/forma-uniffi/src/{types,session}.rs` | 1,468 | ~1,380 | **−88** | Replaces full remount path with shared diff + `FfiActionHandler` |
| `examples/counter_demo.rs` (canonical DX sample) | 102 | **14** | **−88 (−86%)** | One-stop ergonomic counter |
| **Total Audited Surface** | **~22,500 LOC** | **~16,174 LOC** | **≈ −6,326 LOC (−28%)** | **Substantial net deletion per `ADR-017` while closing 100% of drift** |

> **Complexity Summary**: Hand-synchronized enum/bitmask tables drop from **4** copies to **1** (`ir_schema.rs`). Public `Forma-Rust` DSL lifetime parameters drop from **2** (`Scope<'g>`, `MountDraft<'a>`) to **0**. Silent wire-drop bugs drop from **4** verified sites (`AxStates` bits 8..13, `NodePropPatch` visual fields, `forma.js` 17/27 roles & `% 8` color wrap, UniFFI 10/13 colors) to **0**.
