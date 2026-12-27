# Wave 11D Implementation Plan: L3 Three-End Parity (`codegen-ir`, `Forma-TS` v2, Web `wasm32`, `Forma-UniFFI` v2 & `ir.rs` v1 Removal)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver zero-drift L3 three-end parity across `Forma-TS` (native QuickJS + `packages/forma-ts`), Web `wasm32` (`forma-platform`), and `Forma-UniFFI` (`bindings/forma-uniffi`) driven by `forma codegen-ir [--check]`, and delete legacy `crates/forma-runtime/src/ir.rs` v1 completely.

**Architecture:** `crates/forma-runtime/src/ir_schema.rs` + `ir_v2.rs` (Wave 11B) become the single wire-protocol source of truth. `forma-cli codegen-ir [--check]` verifies `ir_schema.rs` against `forma-design::{TextRole, PartId, IconId}` and emits `packages/forma-ts/src/generated_ir.js` and `types/generated_ir.d.ts` matching `ir_v2.rs` byte-for-byte. `packages/forma-ts`, `forma-runtime-ts` (with `hot_reload::SignalSnapshot`), `forma-platform` (`wasm32` direct `submit_fuic_v2` / `drain_events_v2` without `rquickjs`), and `bindings/forma-uniffi` (`sync_tree` keyed `UiCommandV2` diff + `FfiActionHandler` + `FfiViewNodeV2` + `FfiResolvedTokensV2`) all execute through `UiCommandExecutorV2`, allowing `crates/forma-runtime/src/ir.rs` v1 to be deleted cleanly.

**Tech Stack:** Rust 2024 (`1.92` MSRV), `forma-runtime` (`ir_schema`, `ir_v2`, `modifier`), `forma-runtime-ts` (`rquickjs 0.9.0`, `serde_json`), `forma-platform` (`wasm-bindgen 0.2`, `js-sys 0.3`, `web-sys 0.3` on `wasm32`), `bindings/forma-uniffi` (`uniffi 0.33.0`), `packages/forma-ts` (zero-dep JS + `.d.ts`).

**Spec:**
- `docs/adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md`
- `docs/sdd/v2/IMPLEMENTATION-ROADMAP.md` (Wave 11D)
- `docs/sdd/v2/SPEC-V2-02-MODIFIER-PIPELINE-AND-VIEW-DSL-V2.md` (§4.3–4.5, R6–R14, AC5–AC7, AC11–AC12)
- `docs/sdd/v2/SPEC-V2-04-FORMS-MOTION-AND-ESCAPE-HATCHES.md` (TS mirrors §3.1.5, §3.2.3)
- `docs/sdd/v2/SPEC-V2-05-CLI-RECIPES-WORKBENCH-AND-LIVE-AX.md` (`codegen-ir` & `hot_reload.rs` `SignalSnapshot` §3.2.3)

---

## Global Constraints

- **11 core crates locked (`ADR-018`)**: zero new crates under `crates/`; zero `forma-runtime -> forma-design` dependency; zero circular deps.
- **Zero new external dependencies**: no `Cargo.toml` dependency additions anywhere; `forma-kernel` and `forma-design` remain zero-dep `no_std + alloc`.
- **Safety & error contract**: `unsafe_code = deny` (`forma-runtime` / `forma-rust-dsl` forbid `unsafe`); zero `unwrap`/`expect` in library code (allowed only in `#[cfg(test)] mod tests`); unified `forma_kernel::FormaError`.
- **Flat Rust API**: zero borrowed `<'a>` lifetimes or borrowed iterators in public APIs; `NodeId` is `Copy` generational; reactive handles remain `Clone` non-`Copy` (`ADR-013`); `///` docs on all public items (`missing_docs = warn`).
- **Frame-loop invariants preserved**: `MAX_REACTIVE_DEPTH = 64`, `MAX_LAYOUT_PASSES = 4`, `LAYOUT_HYSTERESIS_DP = 4.0`, `ALL_AX_STATES_MASK = 0x3FFF`, `MAX_WHEN_STATE_DEPTH = 2`, P3-to-frame-end tree/signal write guard, interactive `Role` requires non-empty `AccessibleName`.
- **Scope guard (zero Wave 11E creep)**: do **not** implement `LiveAxBridge`, `A2uiCompiler`, `forma dev`, `forma add`, `recipes/`, `test --matrix-dlp`, `AttachProtocol` overhaul, or remove `ShellRuntime`/`AppRunner`/`POLL_INTERVAL`.
- **No regressions to `main` parity work**: preserve all 27 TS `Role`s, all 13 `ColorRole`s (`success`/`warning`/`info`), UniFFI incremental reuse & foreign push callbacks, and existing `js_reactive_*` / `js_keyed_*` / `js_destructive_*` tests.

## Review Focus

1. **Drifted or missing generated IR artifacts (`codegen-ir --check`)**: missing file, single-byte edit, or drift between `ir_schema.rs` and `forma-design::{TextRole, PartId, IconId}` must return `EXIT_GATE (1)` without modifying disk. → Pinned in **Task 2**.
2. **Hostile / malformed `FUIC` v2 & `FUEV` v2 wire frames across JS/WASM/UniFFI**: v1 header (`version == 1`), reserved `AxStates` bit (`1 << 14`), `Role` byte `27`, `Key` byte `12`, non-finite dims (`NaN`/`Infinity`), trailing bytes, or `WhenState` depth `3` must return `Err` with zero engine mutation or panic. → Pinned in **Tasks 1, 3, 5, 6**.
3. **Node budget exhaustion (`MAX_JS_NODES = 4096`) and `RemoveSubtree` reclamation**: creating node `MAX_JS_NODES + 1` must fail before allocation; removing a subtree must decrement `node_count()` and clear listeners so subsequent creates succeed. → Pinned in **Tasks 1, 4**.
4. **Hot-reload syntax/eval failure & signal `type_tag` mismatch**: failed `reload_script` must preserve the previous healthy rendered frame and signal values; mismatched `type_tag` in `SignalSnapshot` must skip that entry safely without corrupting the signal. → Pinned in **Task 4**.
5. **UniFFI `sync_tree` keyed reordering, duplicate-key fallback, handler clear, and nameless interactive rejection**: keyed reorder must keep identical `NodeId`s (`moved > 0, created: 0, removed: 0`); duplicate keys must fall back cleanly to index diff; `set_action_handler(None)` must clear callbacks safely; empty `accessible_name` on interactive `FfiAxRole` must fail before mutating the engine. → Pinned in **Task 6**.

---

## Baseline Verification (`ea67c5c`) & Spec/Code Discrepancies

### Already Landed on `ea67c5c` (Do NOT Duplicate)

- `crates/forma-runtime/src/ir_schema.rs` (784 LOC): defines `FUIC`/`FUEV` v2 constants, `ALL_AX_STATES_MASK = 0x3FFF`, `MAX_WHEN_STATE_DEPTH = 2`, 27 `Role`, 13 `ColorRole`, 5 `SurfaceRole`, 14 `AxStates`, 12 `Key`, 7 `NodeKindV2`, 5 `OverlayKind`, 7 `TextRole`, 32 `PartId`, 25 `IconId`, 10 `FUIC_V2_CMD_TAGS`, 5 `FUEV_V2_EVENT_TAGS`, 42 `MODIFIER_OP_TAGS`. Verified exact 1:1 match against `forma-design::{typography::TextRole (7), style::PartId (32), icons::IconId::BUILTINS (25)}`.
- `crates/forma-runtime/src/ir_v2.rs` (4,551 LOC) + `modifier.rs` (1,816 LOC): `UiCommandV2`, `UiEventV2`, `encode_batch_v2`, `decode_batch_v2`, `encode_events_v2`, `decode_events_v2`, `UiCommandExecutorV2` (`apply_bytes`, `apply_batch`, `drain_events`, `drain_events_bytes`, `dispatch_gesture_outcomes`, `effective_hit_rect`).
- `bindings/forma-uniffi/src/types.rs:514-563`: `FfiResolvedTokens` already exposes all **13/13** `ColorRole`s (`success`, `warning`, `info`).
- `bindings/forma-uniffi/src/session.rs:32-36, 367-379, 548-553`: `FfiActionListener` (`#[uniffi::export(with_foreign)]`) and incremental root reuse in `mount_view_tree` already exist.
- `packages/forma-ts/src/forma.js:35-84, 265`: already encodes all **27/27** `Role`s and **13/13** `ColorRole`s (`% 13`), covered by `forma_ts_supports_all_27_roles_and_13_color_roles` (`crates/forma-runtime-ts/src/bridge.rs:2659`).
- `crates/forma-cli/src/lib.rs:67-118`: already dispatches **10** commands (`mcp`, `attach`, `inspect`, `audit`, `capture`, `bench`, `arch-lint`, `size-report`, `new`, `test`). Adding `codegen-ir` brings it to **11**.
- `crates/forma-platform/Cargo.toml`: already has **zero** dependency on `forma-runtime-ts` or `rquickjs`.

### Exact `ir.rs` v1 Caller Inventory (Verified via `grep` at `ea67c5c`)

| File | Current v1 Symbols Used | Migration Task |
| --- | --- | --- |
| `crates/forma-runtime/src/ir.rs` (2,067 LOC) | Defines v1 codec/executor + `CommandNodeId`, `LayoutDirection`, `LayoutAlign`, `LayoutJustify` | **Task 1** (promote 4 shared types) → **Task 7** (delete file) |
| `crates/forma-runtime/src/lib.rs:19, 66-69` | `pub mod ir;` + v1 re-exports | **Task 1** (re-export 4 shared types from `ir_schema`) → **Task 7** (drop `ir` mod + v1 re-exports) |
| `crates/forma-runtime/src/ir_v2.rs:24` | `CommandNodeId`, `LayoutAlign`, `LayoutDirection`, `LayoutJustify` | **Task 1** (`use crate::ir_schema::...`) |
| `crates/forma-runtime/src/modifier.rs:13` | `LayoutAlign`, `LayoutDirection`, `LayoutJustify` | **Task 1** (`use crate::ir_schema::...`) |
| `crates/forma-rust-dsl/src/mount.rs:19-23` | `CommandNodeId`, `LayoutAlign`, `LayoutDirection`, `LayoutJustify` (via `forma_runtime` root) | Unchanged (keeps resolving via `lib.rs` re-export from `ir_schema`) |
| `crates/forma-runtime-ts/src/bridge.rs:21-22` | All v1 symbols (`ActionId`, `ColorSpec`, `CommandNodeId`, `Layout*`, `NodeKind`, `NodePropPatch`, `UiCommand`, `UiCommandExecutor`, `decode_batch`) | **Task 4** (migrate to `ir_v2`, delete legacy JSON/poll bridge) |
| `bindings/forma-uniffi/src/session.rs:18, 128, 159, 417` | `UiCommandExecutor`, `decode_batch` | **Task 6** (migrate to `UiCommandExecutorV2`, `decode_batch_v2`) |
| `bindings/forma-uniffi/tests/uniffi_e2e.rs:10, 372-391` | `ColorSpec`, `CommandNodeId`, `LayoutDirection`, `NodeKind`, `NodePropPatch`, `UiCommand`, `encode_batch` | **Task 6** (migrate to `ir_v2`) |
| `packages/forma-ts/src/forma.js`, `types/forma-ts.d.ts` | Hand-written `FUIC` v1 `CmdBatch`, legacy `forma.*` host decls, stale `ir.rs`/`NodePropPatch` comments | **Task 3** (rebuild on `generated_ir.js` / `FUIC` v2) |
| `crates/forma-runtime-ts/src/lib.rs`, `examples/{ts_demo,ts_host_demo,declarative_demo,window_demo}.rs`, `examples/forma-window-demo/src/main.ts` | Legacy JS `forma.createNode`/`updateNode`/`setText`/`setAccessible`/`appendChild`/`removeNode`/`insertBefore`/`pollActions` | **Task 4** (migrate to `FormaTS.h`/`mount`/`Modifier`/`drainEvents`) |
| `tests/parity/tests/{parity.rs,parity_m4_text.rs,parity_high_level.rs}` | Legacy JS `forma.createNode`/`updateNode`/... calls (`parity_high_level.rs:2,122` comments only) | **Task 4** (migrate to `FormaTS.h`/`mount`/`Modifier`) |
| `crates/forma-ax/`, `crates/forma-platform/`, `crates/forma-cli/` | **0** `ir.rs` v1 imports (`forma-ax/src/genui.rs:32` only matches `AgUiEvent`) | No `ir.rs` migration needed |

### Verified Spec-vs-Code Discrepancies (`file:line`)

1. **`FUIC` v2 wire layout mismatch (`SPEC-V2-02` §4.3 vs `crates/forma-runtime/src/ir_v2.rs` / `ir_schema.rs`)**:
   - `SetModifiers` op count: spec says `u16`; `ir_v2.rs:1853,1983` encodes `len_u32` / `u32` LE.
   - `SetText` order: spec says `(id, role: u16, multiline: u8, text: Str)`; `ir_v2.rs:1869-1872,1992-2000` encodes `(id, text: Str, role_discriminant: u16, multiline: bool)`.
   - `OverlayOp` tag & flags: spec says `0=Close, 1=Open` + packed `flags: u8`; `ir_v2.rs:1895-1912,2018-2026` encodes `0=Open, 1=Close` + two separate `bool` bytes (`dismiss_on_outside`, `modal_scrim`).
   - `SetEnv` count & `WhenState` sub-count: spec says `u16`; `ir_v2.rs:1939,2049,1487,1725` encode `len_u32` / `u32` LE.
   - `BindCommand` order: spec says `(id, event: u8, command_id: u64)`; `ir_v2.rs:1945-1948,2056-2059` encodes `(id, command: u64, event: u8)`.
   - `MODIFIER_OP_TAGS`: spec lists `OnClick(0x30)/OnInput(0x31)/Gesture(0x32)/BindCommand(0x33)/Shortcut(0x34)/AgentAction(0x35)`; actual `ir_schema.rs:274-327` and `ir_v2.rs:60-104` implement **42** tags (`0x01..=0x0E`, `0x10..=0x17`, `0x20`, `0x30..=0x38`, `0x40`, `0x50..=0x56`, `0x60`, `0x70`).
   - **Resolution**: `ir_schema.rs` + `ir_v2.rs` are authoritative (Wave 11B SSOT); `codegen-ir` emits JS/TS matching `ir_v2.rs` byte-for-byte.
2. **`ir_v2.rs` & `visual.rs` silent runtime gaps**:
   - **Critical `Background`/`Foreground` clobber**: `VisualThemeService` (`crates/forma-runtime/src/visual.rs:25-28, 285`) stores only `colors` / `color_roles` and `ink_color()` falls back to `node_color(node)`. `ModifierOp::Foreground` is encoded/decoded (`ir_v2.rs:1433,1689`) and folded into `FoldedNode.foreground` (`modifier.rs:1421`), yet `apply_folded_modifiers` (`ir_v2.rs:2880-3200`) never applies `folded.foreground`. Simply writing `folded.foreground` to `colors`/`color_roles` would clobber `Background` on the same node (and `PaintLayerKind::Background(ColorSpecV2::Literal(_))` at `ir_v2.rs:3016` also omits `engine.bind_color_role(node, None)`). Fixed in **Task 1** via dedicated `ink_colors`/`ink_color_roles` tables in `VisualThemeService`.
   - `ModifierMode::Replace` clears `bind_surface_role(node, None)` (`ir_v2.rs:2892`) but does not clear `bind_surface_material(node, None)`. Fixed in **Task 1**.
   - `UiCommandExecutorV2` (`ir_v2.rs:2249-2290`) lacks `with_max_nodes(limit)`, `node_count()`, and `listener_count()` needed to preserve `MAX_JS_NODES = 4096`. Fixed in **Task 1**.
   - `ir_v2.rs:2163` `text_role_metrics` maps `TextRole::Title` (discriminant `2`) to `(18.0, 600)`, disagreeing with `forma-design/src/typography.rs:195` (`(TextRole::Title, 20, 600)`) and `packages/forma-ts/src/forma.js:87` (`["title", [20, 600, 28]]`). Fixed in **Task 1** (`20.0`, matching `forma-design::typography` SSOT; verified in **Task 2**).
3. **`ir_schema.rs` missing 4 shared layout/ID types**: `CommandNodeId`, `LayoutDirection`, `LayoutAlign`, `LayoutJustify` still reside in `ir.rs:35,103,125,151` and are not listed in `ir_schema.rs`. Promoted in **Task 1**.
4. **UniFFI 0.33 foreign trait syntax**: `SPEC-V2-02` §4.5 writes `#[uniffi::export(callback_interface)]` + `Box<dyn FfiActionHandler>`; live repo (`uniffi 0.33.0`, `bindings/forma-uniffi/src/session.rs:32,550`) uses `#[uniffi::export(with_foreign)]` + `Option<Arc<dyn ...>>`. Follow the live `with_foreign` + `Option<Arc<dyn FfiActionHandler>>` convention.
5. **`SignalSnapshot` name collision**: `crates/forma-runtime/src/attach.rs:9` (unused `Vec<(u64, String)>`) and `crates/forma-platform/src/macos/bridge.rs:42` both define `SignalSnapshot`, distinct from `SPEC-V2-05` §3.2.3's `{ schema_version: u32, entries: Vec<SignalEntry> }`. Place the hot-reload struct in `crates/forma-runtime-ts/src/hot_reload.rs` (`forma_runtime_ts::hot_reload::SignalSnapshot`), leaving `attach.rs` and `macos/bridge.rs` untouched (Wave 11E).
6. **`forma-cli` command count**: `crates/forma-cli/src/lib.rs:1` doc comment says `7-command` while `COMMANDS` already has 10 entries; adding `codegen-ir` yields 11 (update doc comment; Wave 11E owns `dev` and `add`).
7. **`ReactiveBridge` scope**: Per `bridge.rs:66` and `SPEC-V2-02` §8.2 #5, `rquickjs` borrows `RefCell<RawRuntime>` non-reentrantly so native `forma-runtime-ts` keeps a slimmed poll-driven `ReactiveBridge` backed by `forma-kernel::ReactiveGraph`; Web `wasm32` bypasses `rquickjs` completely.

---

## File Map

| Action | File | Responsibility |
| --- | --- | --- |
| Modify | `crates/forma-runtime/src/visual.rs` | Add `ink_colors` / `ink_color_roles` `NodeTable`s (cleared in `remove_node`, consulted first in `ink_color()`) |
| Modify | `crates/forma-runtime/src/engine.rs` | Expose `set_ink_color` / `clear_ink_color` / `bind_ink_color_role` / `node_ink_color` delegating to `VisualThemeService` |
| Modify | `crates/forma-runtime/src/ir_schema.rs` | Own `CommandNodeId`, `LayoutDirection`, `LayoutAlign`, `LayoutJustify` + `LAYOUT_*_DISCRIMINANTS` + `encode/decode` helpers |
| Modify | `crates/forma-runtime/src/ir_v2.rs` | Import shared types from `ir_schema`; add `with_max_nodes`/`node_count`/`listener_count`; align `Title` metric to `20.0`; route `folded.foreground` to `ink_color*`; bind `None` role on literal `Background`; clear `surface_material` & `ink_color*` on `Replace` |
| Modify | `crates/forma-runtime/src/modifier.rs` | Import `Layout*` from `ir_schema` |
| Modify | `crates/forma-runtime/src/ir.rs` | Task 1: re-export 4 promoted types from `ir_schema` (keeps compiling) |
| Delete | `crates/forma-runtime/src/ir.rs` | Task 7: remove legacy `FUIC` v1 module completely (2,067 LOC) |
| Modify | `crates/forma-runtime/src/lib.rs` | Task 1: re-export 4 shared types from `ir_schema`; Task 7: remove `pub mod ir;` & v1 re-exports |
| Create | `crates/forma-cli/src/codegen_ir.rs` | Generate & `--check` `generated_ir.js` / `generated_ir.d.ts` + assert parity with `forma-design::{TextRole, PartId, IconId}` |
| Modify | `crates/forma-cli/src/lib.rs` | Register `codegen-ir [--check]` in `COMMANDS` |
| Create (gen) | `packages/forma-ts/src/generated_ir.js` | Generated constants, `FuicV2Batch` encoder, `decodeEventsV2` (`FUEV` v2) |
| Create (gen) | `packages/forma-ts/types/generated_ir.d.ts` | Generated strict union types, `AxStateBits`, `ModifierOpV2`, `FuicV2Batch`, `UiEventV2` |
| Modify | `packages/forma-ts/src/forma.js` | Delete hand-written tables & v1 `CmdBatch`; rebuild on `generated_ir.js` with `Modifier`, `submitBatch`, `drainEvents`, `formSchema`/`useForm`/`AutoForm`/`gesture`/`transition`/`customPaint`, `snapshotSignals`/`restoreSignals` |
| Modify | `packages/forma-ts/types/forma-ts.d.ts` | Re-export generated types; delete legacy `createNode`/`updateNode`/`pollActions` decls |
| Modify | `packages/forma-ts/package.json`, `packages/forma-ts/README.md` | Include generated files in package & update host contract docs |
| Create | `crates/forma-runtime-ts/src/hot_reload.rs` | `SignalSnapshot`, `SignalEntry`, `ReloadReport`, `snapshot`/`restore`/`reload_script` |
| Modify | `crates/forma-runtime-ts/src/bridge.rs` | Delete `struct Props` & all legacy JSON/poll bridge methods; embed `generated_ir.js` + `forma.js`; switch to `UiCommandExecutorV2::with_max_nodes(MAX_JS_NODES)` + `submitBatch`/`drainEvents` |
| Modify | `crates/forma-runtime-ts/src/lib.rs` | Export `hot_reload`; migrate legacy tests to `FormaTS.h`/`mount`/`Modifier` |
| Modify | `crates/forma-runtime-ts/examples/{ts_demo,ts_host_demo,declarative_demo,window_demo}.rs`, `examples/forma-window-demo/src/main.ts` | Migrate off legacy `forma.createNode`/`updateNode`/`pollActions` |
| Modify | `tests/parity/tests/{parity.rs,parity_m4_text.rs,parity_high_level.rs}` | Migrate JS scripts to `FormaTS.h`/`mount`/`Modifier` & update comments |
| Create | `crates/forma-platform/src/web/fuic_host.rs` | Host-testable `FuicWebHost` + `#[cfg(target_arch = "wasm32")] #[wasm_bindgen]` `submit_fuic_v2` / `drain_events_v2` / `init_fuic_web_host` |
| Modify | `crates/forma-platform/src/web/mod.rs` | Export `fuic_host` (`FuicWebHost`, and `wasm32` bindgen exports) |
| Modify | `bindings/forma-uniffi/src/types.rs` | Add `FfiAxRole` (27), `FfiColorRole` (13), `FfiSurfaceRole` (5), `FfiKey` (12), `FfiOverlayKind` (5), `FfiActionIntent` (3), `FfiRiskTier` (3), `FfiDragPhase`, `FfiCallbackEvent`, `FfiColorSpec`, `FfiModifierOp`, `FfiViewNodeKindV2` (7), `FfiViewNodeV2`, `FfiTreeDiffReport`, `FfiResolvedTokensV2` |
| Modify | `bindings/forma-uniffi/src/session.rs` | Replace `UiCommandExecutor`/`decode_batch` with `UiCommandExecutorV2`/`decode_batch_v2`; add `FfiActionHandler`, `sync_tree`, `apply_fuic_v2`, `drain_events_v2`, `set_action_handler`, `resolve_tokens_v2`; remove v1 `apply_command_batch` |
| Modify | `bindings/forma-uniffi/src/lib.rs` | Bump `forma_uniffi_version()` to `+fuic-v2`; export all v2 DTOs & `FfiActionHandler` |
| Modify | `bindings/forma-uniffi/examples/{python_e2e.py,swift_e2e.swift,kotlin_sample.kt}` | Update `+fuic-v1` → `+fuic-v2` and `applyCommandBatch` → `applyFuicV2` |
| Create | `bindings/forma-uniffi/tests/ir_parity.rs` | Assert 1:1 parity of UniFFI enums & `ALL_AX_STATES_MASK` against `forma_runtime::ir_schema` |
| Modify | `bindings/forma-uniffi/tests/uniffi_e2e.rs` | Migrate `fuic_v1` test to `fuic_v2`; add `sync_tree`, keyed reorder, duplicate-key, `FfiActionHandler`, and malformed-input tests |

---

### Task 1: Promote Shared IR Types to `ir_schema.rs` and Close `ir_v2.rs` / `visual.rs` Parity Gaps

**Files:**
- Modify: `crates/forma-runtime/src/visual.rs` (`L21-92, L160-175, L235-290`)
- Modify: `crates/forma-runtime/src/engine.rs` (near `set_color`/`bind_color_role` `L1403-1416, L1522`)
- Modify: `crates/forma-runtime/src/ir_schema.rs`
- Modify: `crates/forma-runtime/src/ir_v2.rs` (`L24`, `L636-688`, `L2159-2172`, `L2249-2295`, `L2490-2505`, `L2698-2706`, `L2887-2901`, `L3012-3028`)
- Modify: `crates/forma-runtime/src/modifier.rs` (`L13`)
- Modify: `crates/forma-runtime/src/ir.rs` (`L35-175` replaced with `pub use crate::ir_schema::{...};`)
- Modify: `crates/forma-runtime/src/lib.rs` (`L66-74`)

**Interfaces:**
- Consumes: existing `crates/forma-runtime/src/visual.rs`, `engine.rs`, `ir.rs`, `ir_schema.rs`, `ir_v2.rs`, `modifier.rs`.
- Produces:
  - `VisualThemeService`: `ink_colors: NodeTable<[u8; 4]>`, `ink_color_roles: NodeTable<ColorRole>`, `set_ink_color`, `bind_ink_color_role`, `node_ink_color` (cleared in `remove_node`, consulted first in `ink_color()` at `visual.rs:285`).
  - `FrameEngine`: `set_ink_color(node, rgba)`, `clear_ink_color(node)`, `bind_ink_color_role(node, role: Option<ColorRole>)`, `node_ink_color(node) -> Option<[u8; 4]>`.
  - `forma_runtime::ir_schema::{CommandNodeId, LayoutDirection, LayoutAlign, LayoutJustify}`
  - `forma_runtime::ir_schema::{LAYOUT_DIRECTION_DISCRIMINANTS, LAYOUT_ALIGN_DISCRIMINANTS, LAYOUT_JUSTIFY_DISCRIMINANTS}`
  - `forma_runtime::ir_schema::{encode_layout_direction, decode_layout_direction, encode_layout_align, decode_layout_align, encode_layout_justify, decode_layout_justify}`
  - `UiCommandExecutorV2::with_max_nodes(max_nodes: usize) -> Self`
  - `UiCommandExecutorV2::node_count(&self) -> usize`
  - `UiCommandExecutorV2::listener_count(&self) -> usize` (counts total `ListenerId` entries by summing `vec.len()` via `self.listeners.for_each(|_, ids| total += ids.len())`; `NodeTable` in `crates/forma-kernel/src/table.rs` exposes `len()`/`for_each()`, **not** `.iter()`)
  - Fixed `apply_folded_modifiers`: routes `folded.foreground` to `ink_colors`/`ink_color_roles` (never clobbering `colors`/`color_roles`), calls `engine.bind_color_role(node, None)` on `PaintLayerKind::Background(ColorSpecV2::Literal(_))`, clears `surface_material`, `ink_colors`, and `ink_color_roles` on `ModifierMode::Replace`.
  - Aligned `text_role_metrics` `TextRole::Title` (`2`) → `(20.0, 600)` matching `forma-design/src/typography.rs:195`.

- [ ] **Step 1: Write failing unit tests in `ir_schema.rs` and `ir_v2.rs`**

Add to `crates/forma-runtime/src/ir_schema.rs` `#[cfg(test)] mod tests`:
```rust
#[test]
fn ir_schema_layout_discriminants_roundtrip_and_reject_invalid() {
    assert_eq!(LAYOUT_DIRECTION_DISCRIMINANTS.len(), 2);
    assert_eq!(LAYOUT_ALIGN_DISCRIMINANTS.len(), 4);
    assert_eq!(LAYOUT_JUSTIFY_DISCRIMINANTS.len(), 5);
    for b in 0u8..=1 {
        assert_eq!(encode_layout_direction(decode_layout_direction(b).unwrap()), b);
    }
    assert!(decode_layout_direction(2).is_err());
    for b in 0u8..=3 {
        assert_eq!(encode_layout_align(decode_layout_align(b).unwrap()), b);
    }
    assert!(decode_layout_align(4).is_err());
    for b in 0u8..=4 {
        assert_eq!(encode_layout_justify(decode_layout_justify(b).unwrap()), b);
    }
    assert!(decode_layout_justify(5).is_err());
}
```
Add to `crates/forma-runtime/src/ir_v2.rs` `#[cfg(test)] mod tests`:
- `executor_v2_enforces_max_nodes_and_reclaims_on_remove_subtree`: create `UiCommandExecutorV2::with_max_nodes(2)`, apply 2 nodes + `Commit` (`node_count() == 2`), verify duplicate `CreateNode` for existing ID returns duplicate error *before* limit check, verify 3rd fresh `CreateNode` returns `Err(FormaError::InvalidOperation { .. })` with `node_count() == 2`, remove 1 subtree (`node_count() == 1`), verify new `CreateNode` succeeds (`node_count() == 2`).
- `executor_v2_keeps_background_and_foreground_independent_and_clears_on_replace`: on a **single** node, apply `ModifierOp::Background(ColorSpecV2::Role { role: ColorRole::Surface, fallback: None })` followed by `ModifierOp::Background(ColorSpecV2::Literal([240, 240, 245, 255]))` and `ModifierOp::Foreground(ColorSpecV2::Literal([10, 20, 30, 255]))`; assert background `engine.node_color(node)` is `[240, 240, 245, 255]` (previous `ColorRole::Surface` cleared!), `engine.node_ink_color(node)` is `Some([10, 20, 30, 255])`, and `visual.ink_color(node)` (used at `engine.rs:3097`) is `[10, 20, 30, 255]`. Bind a `surface_material`, then apply `SetModifiers { mode: ModifierMode::Replace, ops: vec![] }`; assert `engine.surface_material(node).is_none()`, `engine.node_color(node).is_none()`, `engine.node_ink_color(node).is_none()`, and `listener_count() == 0`.
- `executor_v2_title_role_matches_design_typography_20px`: apply `SetText { role_discriminant: 2, .. }` and assert `leaf.font_size == 20.0` and `leaf.weight == 600`.

- [ ] **Step 2: Run tests to confirm red baseline**

Run: `cargo test -p forma-runtime -- ir_schema_layout_discriminants executor_v2_enforces_max_nodes executor_v2_keeps_background executor_v2_title_role`
Expected: FAIL (missing `LAYOUT_*_DISCRIMINANTS`, `ink_colors`, `with_max_nodes`, `node_count`, `listener_count`, and `Title` is `18.0`).

- [ ] **Step 3: Add `ink_colors` table, promote shared types, and patch `UiCommandExecutorV2`**

- In `crates/forma-runtime/src/visual.rs`: add `pub(crate) ink_colors: NodeTable<[u8; 4]>` and `pub(crate) ink_color_roles: NodeTable<ColorRole>`; initialize in `new()`; clear both in `remove_node()`; add `set_ink_color`, `bind_ink_color_role`, and `node_ink_color` (resolving `ink_color_roles` against `self.resolved`, else `ink_colors`); update `ink_color(node)` (`visual.rs:285`) to check `self.node_ink_color(node)` first, falling back to `self.node_color(node)` → `tokens.get(ColorRole::Text)` → `[0, 0, 0, 255]`. Mirror thin setters/getter on `FrameEngine` in `engine.rs` (marking paint dirty on change).
- Move `CommandNodeId`, `LayoutDirection`, `LayoutAlign`, `LayoutJustify` into `crates/forma-runtime/src/ir_schema.rs`, add `LAYOUT_{DIRECTION,ALIGN,JUSTIFY}_DISCRIMINANTS` and `const fn encode_*` / `pub fn decode_*` helpers (matching `ir_v2.rs:636-688` bytes exactly: `Row=0, Column=1`; `Stretch=0, Start=1, Center=2, End=3`; `Start=0, Center=1, End=2, SpaceBetween=3, SpaceAround=4`).
- Re-export them from `crates/forma-runtime/src/ir.rs` (`pub use crate::ir_schema::{CommandNodeId, LayoutAlign, LayoutDirection, LayoutJustify};`) and `crates/forma-runtime/src/lib.rs` (from `ir_schema`).
- Update `ir_v2.rs:24` and `modifier.rs:13` to import from `crate::ir_schema`; replace private `encode_layout_*` / `decode_layout_*` in `ir_v2.rs:636-688` with the `ir_schema` functions; update `text_role_metrics` `2 => Ok((20.0, 600))` (`ir_v2.rs:2163`).
- On `UiCommandExecutorV2`: add `max_nodes: Option<usize>`, `pub fn with_max_nodes(max_nodes: usize) -> Self`, `pub fn node_count(&self) -> usize` (`self.id_to_node.len()`), `pub fn listener_count(&self) -> usize` (sum `ids.len()` using `self.listeners.for_each(...)`, **no** `.iter()`). In `validate_batch`, check duplicate `CommandNodeId` (`known.contains(id)`) **before** checking `if let Some(limit) = self.max_nodes && known.len() >= limit` (returning `FormaError::InvalidOperation` so duplicate IDs always report `duplicate CommandNodeId` and zero engine mutation occurs).
- In `apply_folded_modifiers`:
  - Under `ModifierMode::Replace`, clear `engine.bind_surface_material(node, None)`, `engine.clear_ink_color(node)`, and `engine.bind_ink_color_role(node, None)`.
  - On `PaintLayerKind::Background(ColorSpecV2::Literal(rgba))`, call `engine.set_color(node, *rgba); engine.bind_color_role(node, None);`.
  - After `paint_layers`, apply `folded.foreground` to `engine.set_ink_color` / `engine.bind_ink_color_role` (literal clears `ink_color_role`; role sets optional fallback and binds `Some(role)`).

- [ ] **Step 4: Run tests and verify green**

Run: `cargo test -p forma-runtime`
Expected: PASS (all existing `ir_schema`, `ir_v2`, `modifier`, and `ir` tests pass).

- [ ] **Step 5: Commit**

```bash
git add crates/forma-runtime/src/ir_schema.rs crates/forma-runtime/src/ir_v2.rs crates/forma-runtime/src/modifier.rs crates/forma-runtime/src/ir.rs crates/forma-runtime/src/lib.rs
git commit -m "refactor(runtime): promote shared IR types to ir_schema and close ir_v2 parity gaps"
```

---

### Task 2: `forma codegen-ir [--check]` + L4 `forma-design` Parity Check

**Files:**
- Create: `crates/forma-cli/src/codegen_ir.rs`
- Create (generated): `packages/forma-ts/src/generated_ir.js`
- Create (generated): `packages/forma-ts/types/generated_ir.d.ts`
- Modify: `crates/forma-cli/src/lib.rs` (doc line 1, `pub mod codegen_ir;`, `COMMANDS` entry, help test)

**Interfaces:**
- Consumes: `forma_runtime::ir_schema::*` (incl. Task 1 `LAYOUT_*_DISCRIMINANTS`), `forma_design::{TextRole, PartId, IconId}` (`IconId::BUILTINS`).
- Produces:
  - `forma_cli::codegen_ir::{JS_OUT_REL, DTS_OUT_REL, GeneratedArtifacts, verify_design_parity, render_artifacts, run_codegen_ir}`
  - CLI command: `cargo run -q -p forma-cli -- codegen-ir [--check] [--repo <dir>]` (exit `0` clean, `1` drift/missing/parity failure, `2` usage, `3` I/O)
  - Generated JS global/module export `FormaIR`: frozen constant maps (`ROLE`, `COLOR_ROLE`, `SURFACE_ROLE`, `AX_STATE`, `ALL_AX_STATES_MASK`, `MAX_WHEN_STATE_DEPTH`, `ICON_CUSTOM_TAG`, `KEY`, `NODE_KIND`, `OVERLAY_KIND`, `ACTION_INTENT`, `RISK_TIER`, `TEXT_ROLE`, `PART_ID`, `ICON_ID`, `LAYOUT_DIRECTION`, `LAYOUT_ALIGN`, `LAYOUT_JUSTIFY`, `CMD_TAG`, `EVENT_TAG`, `MODIFIER_OP`), `FuicV2Batch` encoder, and `decodeEventsV2(buffer: ArrayBuffer): UiEventV2[]`.
  - Generated TS declarations in `packages/forma-ts/types/generated_ir.d.ts`: strict union types for all 27 `AxRoleName`, 13 `ColorRoleName` (plus camelCase aliases where already used), 5 `SurfaceRoleName`, 12 `KeyName`, 7 `NodeKindV2Name`, 5 `OverlayKindName`, 3 `ActionIntentName`, 3 `RiskTierName`, 7 `TextRoleName`, 32 `PartIdName`, 25 `IconIdName`, `AxStateBits`, `ModifierOpV2`, `UiEventV2`, `FuicV2Batch`.

- [ ] **Step 1: Write failing unit tests in `crates/forma-cli/src/codegen_ir.rs` (and rename/update `help_lists_six_commands_and_unknown_exits_two` at `crates/forma-cli/src/lib.rs:431`)**

Assert:
- `design_parity_matches_ir_schema`: `verify_design_parity()` returns `Ok(())` — exhaustively matching every `TextRole` (7), `PartId` (32), and `IconId::BUILTINS` (25) variant name & index against `ir_schema::{TEXT_ROLE_DISCRIMINANTS, PART_ID_DISCRIMINANTS, ICON_ID_DISCRIMINANTS}` (compile-time exhaustive `match` guarantees new variants fail to compile until mirrored!). Also note: UniFFI parity is verified directly in Rust via `bindings/forma-uniffi/tests/ir_parity.rs` (Task 6) rather than emitted text test vectors, strictly stronger than generated vectors because it checks real compiled UniFFI enum variants.
- `codegen_ir_output_is_deterministic_and_complete`: two `render_artifacts()` calls return byte-identical `(js, dts)`; `js` contains header `// @generated by forma codegen-ir`, all 27 roles, all 13 color roles, all 14 `AX_STATE` bits (`0x3FFF`), all 12 keys, all 42 `MODIFIER_OP` tags, `FuicV2Batch`, `decodeEventsV2`; `dts` exports `AxRoleName`, `ColorRoleName`, `KeyName`, `TextRoleName`, `PartIdName`, `IconIdName`, `UiEventV2`.
- `codegen_ir_check_rejects_missing_and_drifted_files_without_writing`: inside a temp dir, `--check` returns `EXIT_GATE (1)` when missing; after writing, `--check` returns `EXIT_OK (0)`; after appending `" "` to `generated_ir.js`, `--check` returns `EXIT_GATE (1)` and leaves the modified byte intact on disk.
- Rename `help_lists_six_commands_and_unknown_exits_two` (`crates/forma-cli/src/lib.rs:431`) → `help_lists_all_commands_and_unknown_exits_two` and assert `"codegen-ir"` appears in `help_text()`.

- [ ] **Step 2: Run tests to confirm red baseline**

Run: `cargo test -p forma-cli -- codegen_ir help_lists`
Expected: FAIL (`codegen_ir` module/command does not exist).

- [ ] **Step 3: Implement `crates/forma-cli/src/codegen_ir.rs` and wire CLI command**

- Critical wire-format rule: `FuicV2Batch` and `decodeEventsV2` in generated JS **must match `crates/forma-runtime/src/ir_v2.rs` byte-for-byte** (NOT the stale prose in `SPEC-V2-02` §4.3):
  - 10-byte header: `[b"FUIC", 2, 0, count: u32 LE]` (and `b"FUEV", 2, 0, count: u32 LE`).
  - `SetModifiers`: `u8(0x02), u32(id), u8(mode), u32(op_count), ops...`.
  - `SetText`: `u8(0x03), u32(id), str(text), u16(role_discriminant), bool(multiline)`.
  - `OverlayOp`: `u8(0x06), u32(id), u8(0=Open|1=Close)` (+ if `Open`: `u8(kind), opt_u32(anchor), bool(dismiss_on_outside), bool(modal_scrim)`).
  - `SetEnv`: `u8(0x08), u32(id), u32(count), entries...`.
  - `BindCommand`: `u8(0x09), u32(id), u64(command), u8(event)`.
  - `WhenState`: `u8(0x20), u8(selector), u32(sub_count), sub_ops...` (max depth `<= MAX_WHEN_STATE_DEPTH`).
  - `CustomPaint` static: `u8(0x70), u8(0), u32(item_count), items...` (and `DynamicRef`: `u8(0x70), u8(1), u32(cb_id)`).
  - **64-bit integer portability (no unconditional `BigUint64` calls)**:
    - Encoding `u64` (`FuicV2Batch`): write split `lo/hi u32 LE`, accepting `number | bigint`.
    - Decoding `u64` (`decodeEventsV2`): read `lo = view.getUint32(pos, true)` and `hi = view.getUint32(pos + 4, true)`; if `hi === 0` or `hi * 0x100000000 + lo <= Number.MAX_SAFE_INTEGER`, return a JS `number`; otherwise return `BigInt` when `typeof BigInt === "function"` (or fallback `{ lo, hi }` error guard). Works identically in QuickJS and browsers regardless of `BigInt` support.
  - Export via UMD-style tail: attaches `globalThis.FormaIR = FormaIR;` and `if (typeof module === "object" && module.exports) module.exports = FormaIR;`.
- Wire `CommandSpec { name: "codegen-ir", summary: "codegen-ir   Generate & drift-check Forma-TS FUIC v2 artifacts (--check, --repo)", handler: cmd_codegen_ir }` into `crates/forma-cli/src/lib.rs` (update doc comment line 1 to note table-driven CLI).

- [ ] **Step 4: Generate artifacts and run verification**

Run:
```bash
cargo run -q -p forma-cli -- codegen-ir && cargo run -q -p forma-cli -- codegen-ir --check && cargo test -p forma-cli -- codegen_ir help_lists
```
Expected: Exit `0` for generation, exit `0` for `--check`, and all `codegen_ir` unit tests PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-cli/src/codegen_ir.rs crates/forma-cli/src/lib.rs packages/forma-ts/src/generated_ir.js packages/forma-ts/types/generated_ir.d.ts
git commit -m "feat(cli): add codegen-ir [--check] with forma-design parity and generated Forma-TS IR v2"
```

---

### Task 3: Upgrade `packages/forma-ts` Runtime & Types onto `FUIC` v2 / `FUEV` v2

**Files:**
- Modify: `packages/forma-ts/src/forma.js`
- Modify: `packages/forma-ts/types/forma-ts.d.ts`
- Modify: `packages/forma-ts/package.json`
- Modify: `packages/forma-ts/README.md`

**Interfaces:**
- Consumes: `globalThis.FormaIR` from `packages/forma-ts/src/generated_ir.js` (Task 2), host functions `forma.submitBatch(buf: ArrayBuffer): number`, `forma.drainEvents(): ArrayBuffer`, `forma.lastError(): string`, `forma.tick(): number`, `forma.requestApproval(name: string): number`, `forma.confirmApproval(id: number): number`, `forma.pendingApprovals(): number`, and `forma.__rx*`.
- Produces:
  - `FormaTS`: `signal`, `memo`, `computed`, `effect`, `createRoot`, `h`, `column`, `row`, `stack`, `scroll`, `text`, `title`, `caption`, `button`, `input`, `checkbox`, `radio`, `Modifier`, `mount`, `defineView`, `app`, `agentAction`, `dispatchEvents` (alias `dispatchActions` decoding `FUEV` v2 via `FormaIR.decodeEventsV2`), `formSchema`, `field`, `useForm`, `AutoForm`, `gesture`, `transition`, `customPaint`, `snapshotSignals`, `restoreSignals`.
  - Pure `forma-ts.d.ts` importing/re-exporting strict types from `./generated_ir` (zero hand-coded enum duplicates, zero legacy `createNode`/`updateNode`/`setText`/`setAccessible`/`appendChild`/`removeNode`/`insertBefore`/`pollActions`/`PollAction`).

- [ ] **Step 1: Verify JS syntax & `generated_ir.js` + `forma.js` round-trip check exists**

Confirm `node` availability or prepare to run `forma-runtime-ts` tests in Task 4 (if `node` is installed locally, run a pure-JS smoke harness against a mock `forma.submitBatch` capturing bytes; otherwise rely on Task 4 QuickJS tests).

Check with: `command -v node || echo "node absent; verified via QuickJS in Task 4"`

- [ ] **Step 2: Rewrite `packages/forma-ts/src/forma.js` on top of `globalThis.FormaIR`**

- Delete: `TAG_*`, `NODE_KIND`, `DIR_BYTE`, `ALIGN_BYTE`, `JUSTIFY_BYTE`, `SURFACE_BYTE`, `INTENT_BYTE`, `ROLE_BYTE`, `COLOR_ROLE_BYTE`, `TEXT_METRICS`, and v1 `CmdBatch`.
- Auto-load `generated_ir.js` in CommonJS environments when `!global.FormaIR && typeof require === "function"` via `require("./generated_ir.js")`; keep preloaded `globalThis.FormaIR` path for QuickJS (`bridge.rs`) and `<script>` browser load order (`generated_ir.js` before `forma.js`); throw a clear error if `global.FormaIR` is still absent.
- Implement `Modifier` value builder (`Modifier.new()`) emitting pure-data ops across all 8 categories (layout, visual, `whenState`, input/command/shortcut/drag/gesture/agentAction, transition, AX role/name/states/live/focus, `envOverride`, `customPaint`).
- Implement `emitCreateSubtree` / `emitPatchNode` emitting `FuicV2Batch` (`CreateNode`, `SetModifiers { mode: Replace }`, `SetText` with `u16` `TextRole` discriminant from `FormaIR.TEXT_ROLE`, `InsertChild`, `RemoveSubtree`, `OverlayOp`, `DragOp`, `SetEnv`, `BindCommand`, `Commit`).
  - Register `AxRole: "Text"` + `AxName: text` on `text` nodes (matching `forma-rust-dsl/src/mount.rs:1438-1439`, which registers `(id, Role::Text, text.content.clone(), AxStates::default())`; empty text remains legal because `Role::Text` is non-interactive), and always attach `AxRole` + non-empty `AxName` for interactive controls (`button`/`input`/`checkbox`/`radio`).
  - Preserve `app.mount()` / `defineView().mount()` return contract: returns `rootHandle >= 0` on success and `-1` on error (recording `forma.lastError()`), matching `examples/forma-workbench/src/catalog.rs:316`, `examples/forma-demo-ts`, and `tests/parity/tests/parity_high_level.rs:80`.
  - Support both `props.background` / `props.color` (`0..=12` role index, snake_case/camelCase `ColorRoleName`, or `[r, g, b, a]`), `props.justify: "space_around"`, `props.axStates` (14-bit mask validated against `ALL_AX_STATES_MASK`), `props.role` (all 27 roles), `props.border`, `props.cornerRadius`, `props.shadow`, `props.opacity`, `props.clip`, `props.modifier`, `props.onTrigger`.
  - Keep `Map`/`Set` keyed reconciliation (prototype-safe for `"toString"` / `"constructor"`), duplicate-key fallback to index diff, and subtree callback cleanup on `RemoveSubtree`.
- Implement `forma.dispatchEvents()` (and alias `forma.dispatchActions()`): call `forma.drainEvents()`, decode via `FormaIR.decodeEventsV2(buf)`, and dispatch `Callback(id)` / `Command(id)` / `KeyShortcut(id)` / `Drag` / `OverlayClosed` handlers.
- Add thin `SPEC-V2-04` mirrors (`formSchema`, `field`, `useForm`, `AutoForm`, `gesture`, `transition`, `customPaint`) returning pure `VNode` / `Modifier` / schema objects with zero duplicated runtime engine logic.
- Add optional signal naming + `snapshotSignals()` / `restoreSignals(snapshot)` using `{ schema_version: 1, entries: [{ scope_id, key, value_json, type_tag }] }` (skipping non-JSON-serializable values like functions/symbols safely; mismatching `type_tag` logs warning and skips entry).

- [ ] **Step 3: Update `packages/forma-ts/types/forma-ts.d.ts`, `package.json`, `README.md`**

- Replace hand-coded `ColorRoleName`, untyped `role?: string`, `justify`, and legacy `FormaHost` methods (`createNode`..`pollActions`, `PollAction`) with re-exports from `./generated_ir` and `submitBatch(buffer: ArrayBuffer): number` + `drainEvents(): ArrayBuffer`.
- Update `packages/forma-ts/package.json`: include `"src/generated_ir.js"` and `"types/generated_ir.d.ts"` in `"files"`, and add `"./ir": { "types": "./types/generated_ir.d.ts", "default": "./src/generated_ir.js" }` to `"exports"`.
- Update `packages/forma-ts/README.md` to document `generated_ir.js`, browser `<script>` load order (`generated_ir.js` before `forma.js`), `FUIC` v2, and browser `wasm32` native mode.

- [ ] **Step 4: Verify `generated_ir.js` / `forma.js` syntax (and `node` mock round-trip if present)**

Run: `cargo run -q -p forma-cli -- codegen-ir --check` (and if `node` exists, `node -e "require('./packages/forma-ts/src/generated_ir.js'); console.log(Object.keys(globalThis.FormaIR.ROLE).length)"`).
Expected: `codegen-ir --check` exits `0`; `FormaIR.ROLE` has 27 entries.

- [ ] **Step 5: Commit**

```bash
git add packages/forma-ts/src/forma.js packages/forma-ts/types/forma-ts.d.ts packages/forma-ts/package.json packages/forma-ts/README.md
git commit -m "feat(forma-ts): migrate runtime and typings to generated FUIC v2 / FUEV v2 and Modifier API"
```

---

### Task 4: `forma-runtime-ts` v2 Bridge, `hot_reload.rs` (`SignalSnapshot`), Tests & Examples

**Files:**
- Create: `crates/forma-runtime-ts/src/hot_reload.rs`
- Modify: `crates/forma-runtime-ts/src/bridge.rs`
- Modify: `crates/forma-runtime-ts/src/lib.rs`
- Modify: `crates/forma-runtime-ts/examples/{ts_demo,ts_host_demo,declarative_demo,window_demo}.rs`
- Modify: `examples/forma-window-demo/src/main.ts`
- Modify: `tests/parity/tests/{parity.rs,parity_m4_text.rs,parity_high_level.rs}`

**Interfaces:**
- Consumes: `forma_runtime::{UiCommandExecutorV2, UiCommandV2, UiEventV2, decode_batch_v2, encode_events_v2}` (Task 1), `packages/forma-ts/src/generated_ir.js` (Task 2), `packages/forma-ts/src/forma.js` (Task 3).
- Produces:
  - `forma_runtime_ts::hot_reload::{SignalEntry, SignalSnapshot, ReloadReport}` (matching `SPEC-V2-05` §3.2.3)
  - `BridgeState::submit_batch(&mut self, bytes: &[u8]) -> Result<CommandNodeId, FormaError>`
  - `BridgeState::drain_events_bytes(&mut self) -> Result<Vec<u8>, FormaError>`
  - `BridgeState::node_count(&self) -> usize`, `listener_count(&self) -> usize`
  - `TsRuntime::dispatch_events(&self) -> Result<usize, FormaError>` (plus `dispatch_actions` forwarding to it)
  - `TsRuntime::snapshot_signals(&self) -> Result<SignalSnapshot, FormaError>`
  - `TsRuntime::restore_signals(&self, snapshot: &SignalSnapshot) -> Result<usize, FormaError>`
  - `TsRuntime::reload_script(&mut self, script: &str) -> Result<ReloadReport, FormaError>` (takes `&mut self` so `self.state` and `self.ctx` swap atomically with zero `Rc` closure-aliasing splits while keeping `engine(&self) -> Ref<'_, FrameEngine>`)
  - Removed: `struct Props`, `submit_commands`, `create_node`, `update_node`, `set_text`, `set_accessible`, `append_child`, `remove_node`, `insert_before`, `finish`, `poll_actions`, `__pollActionsRaw`, `palette_role` `% 8`, `action_nodes`, all `ir.rs` v1 imports.

- [ ] **Step 1: Write failing tests for v2 bridge, `MAX_JS_NODES`, and `hot_reload::SignalSnapshot`**

In `crates/forma-runtime-ts/src/bridge.rs` / `lib.rs` tests:
- `embedded_generated_ir_matches_disk_ssot`: asserts `GENERATED_IR_JS` matches `packages/forma-ts/src/generated_ir.js` and `FORMA_JS` matches `packages/forma-ts/src/forma.js`.
- `fuic_v2_rejects_v1_header_and_reserved_ax_bits`: submitting a version `1` `FUIC` buffer or `AxStates` bit `1 << 14` via `forma.submitBatch(buf)` returns `-1` and sets `forma.lastError()`, leaving `node_count() == 0`.
- `fuic_v2_max_nodes_rejects_overflow_and_reclaims_removed`: verifies `MAX_JS_NODES` rejection and recovery after `RemoveSubtree`.
- `hot_reload_preserves_matching_signals_and_skips_type_mismatch`: set keyed signals `count = 42` (`number`) and `label = "ok"` (`string`), call `reload_script` changing static title and changing `label` type to `number` → asserts `count == 42` restored, `label` skipped (`report.skipped == 1`), rendered frame updated.
- `hot_reload_keeps_previous_healthy_frame_on_syntax_error`: render frame A, call `reload_script("throw new Error('bad');")` → returns `Err`, previous rendered RGBA pixels and signal values remain byte-identical!
- **Migrate/remove internal legacy v1 unit tests in `crates/forma-runtime-ts/src/bridge.rs:2047-2665`** (29 `#[test]` functions):
  - **Delete** tests solely covering removed legacy JSON/poll methods (`create_node_returns_monotonic_handles`, `invalid_json_returns_minus_one_with_error`, `unknown_kind_is_rejected`, `anonymous_view_is_not_registered` if covered by v2 equivalent).
  - **Migrate to `FormaTS.h`/`mount`/`Modifier`/`submitBatch`/`drainEvents`**: `embedded_runtime_matches_npm_package_ssot`, `typescript_source_runs_after_type_strip`, `set_accessible_turns_anonymous_view_into_anchor`, `surface_prop_binds_material_and_rejects_unknown_role`, `create_node_accepts_selected_prop`, `append_child_links_handles`, `set_text_applies_role_font_size` (expect `Title == 20.0`, `weight == 600`), `update_node_rewrites_text_and_role`, `update_node_style_change_relayouts`, `tick_advances_frame_after_finish`, `approval_roundtrip_is_single_use`, `unknown_approval_fails_closed`, `render_requires_finish`, `selection_controls_carry_a_marker_before_the_label`, `palette_colors_follow_resolved_tokens`, `multiselectable_requires_list_role`, `finish_keeps_first_selected_item_in_single_select_lists`, `update_node_selection_follows_list_mode`, `bridge_mutations_reject_during_write_guard`, `enter_on_focused_button_reports_action_with_handle_and_name`, `pointer_click_on_button_reports_action`, `removing_button_unregisters_action_listener`, `window_flush_loop_updates_state_and_pixels` (replacing `poll_actions()` with `dispatch_events()`/`dispatch_actions()`), `owner_dispose_blocks_signal_reads_and_writes`, `keyed_prototype_keys_do_not_collide`, `forma_ts_supports_all_27_roles_and_13_color_roles`.
- Keep and migrate `crates/forma-runtime-ts/src/lib.rs` tests (`js_reactive_*`, `js_keyed_*`, `js_duplicate_keys_*`, `js_destructive_*`, and replace legacy `createNode`/`appendChild`/`insertBefore`/`removeNode`/`updateNode` tests with `FormaTS.h`/`mount` equivalents).

- [ ] **Step 2: Run tests to confirm red baseline**

Run: `cargo test -p forma-runtime-ts -- embedded_generated_ir fuic_v2_rejects hot_reload_`
Expected: FAIL (`hot_reload`, `submit_batch`, `GENERATED_IR_JS` missing).

- [ ] **Step 3: Create `hot_reload.rs`, strip legacy bridge, and migrate callers**

- Create `crates/forma-runtime-ts/src/hot_reload.rs`: `SignalEntry { scope_id, key, value_json, type_tag }`, `SignalSnapshot { schema_version: u32, entries: Vec<SignalEntry> }`, `ReloadReport { restored: usize, skipped: usize }`. Zero `<'a>` lifetimes, `///` docs, `serde::{Serialize, Deserialize}` (already in `forma-runtime-ts/Cargo.toml`).
- In `crates/forma-runtime-ts/src/bridge.rs`:
  - Embed `const GENERATED_IR_JS: &str = include_str!("../../../packages/forma-ts/src/generated_ir.js");` and eval it immediately before `FORMA_JS` in `install()`.
  - Replace `executor: UiCommandExecutor` with `executor: UiCommandExecutorV2::with_max_nodes(MAX_JS_NODES)`.
  - Hydrate `ColorSpecV2::Role` fallbacks / `SurfaceRole` material before calling `self.executor.apply_batch(&mut self.engine, &cmds)` (using `self.engine.resolved_tokens()` when set, so dark/HC themes never leak `DefaultPack`!).
  - Replace `forma.submitCommands` + legacy `createNode`/`appendChild`/`removeNode`/`insertBefore`/`setText`/`setAccessible`/`updateNode`/`finish`/`__pollActionsRaw`/`pollActions` with `forma.submitBatch(buf)` and `forma.drainEvents() -> ArrayBuffer`.
  - Keep `ReactiveBridge` (slimmed to `__rx*` kernel-backed ops), `hitl`, `requestApproval`, `confirmApproval`, `pendingApprovals`, `lastError`, `tick`.
  - In `TsRuntime::reload_script(&mut self, script: &str) -> Result<ReloadReport, FormaError>`:
    1. Snapshot current signals via `self.snapshot_signals()?`.
    2. Build a fresh `candidate_state = BridgeState::new(w, h)` copying the prior engine's viewport `(width, height)`, `adaptive_environment()`, `resolved_tokens()`, and `focus_ring_spec()` (plus `hitl` approval state if needed).
    3. Create a fresh QuickJS `Runtime` + `Context` bound to `Rc::clone(&candidate_state)`, install `GENERATED_IR_JS` + `FORMA_JS`, eval `script`, restore compatible signals into `candidate_state`, and verify initial root/commit succeeded.
    4. **Only on `Ok`**, atomically swap `self.state = candidate_state; self.ctx = RefCell::new(Some(candidate_ctx));`. On any `Err`, drop the candidate and leave `self.state` and `self.ctx` completely untouched (zero `Rc` aliasing splits, previous healthy frame preserved byte-for-byte!).
- Migrate `crates/forma-runtime-ts/examples/{ts_demo,ts_host_demo,declarative_demo,window_demo}.rs` and `examples/forma-window-demo/src/main.ts` to `FormaTS.h` / `FormaTS.mount` / `Modifier` / `onTrigger` / `dispatchEvents`.
- Migrate `tests/parity/tests/{parity.rs,parity_m4_text.rs,parity_high_level.rs}` JS scripts off legacy `forma.createNode`/`updateNode`/... onto `FormaTS.h` / `FormaTS.mount` (reconciling `Title == 20.0` with Task 1's `forma-design::typography` SSOT alignment).

- [ ] **Step 4: Run `forma-runtime-ts`, examples check, and `forma-parity` tests**

Run: `cargo test -p forma-runtime-ts && cargo test -p forma-parity && cargo check -p forma-runtime-ts --examples`
Expected: PASS across all tests and examples.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-runtime-ts/ examples/forma-window-demo/src/main.ts tests/parity/tests/
git commit -m "refactor(runtime-ts): migrate bridge to FUIC v2/FUEV v2, add SignalSnapshot hot reload, migrate parity tests"
```

---

### Task 5: `forma-platform` `wasm32` Direct `FUIC` v2 / `FUEV` v2 Host (Zero `rquickjs`)

**Files:**
- Create: `crates/forma-platform/src/web/fuic_host.rs`
- Modify: `crates/forma-platform/src/web/mod.rs`

**Interfaces:**
- Consumes: `forma_runtime::{EngineInput, FrameEngine, UiCommandExecutorV2, decode_batch_v2, encode_events_v2}` (already a dependency of `forma-platform`).
- Produces:
  - Pure host-testable `forma_platform::web::FuicWebHost`:
    - `pub fn new(width: u16, height: u16) -> Self`
    - `pub fn submit_fuic_v2(&mut self, bytes: &[u8]) -> Result<u32, FormaError>`
    - `pub fn drain_events_v2(&mut self) -> Result<Vec<u8>, FormaError>`
    - `pub fn tick_with_inputs(&mut self, inputs: &[EngineInput]) -> Result<(), FormaError>`
    - `pub fn root(&self) -> Option<NodeId>`
  - `#[cfg(target_arch = "wasm32")]` `#[wasm_bindgen]` exports:
    - `pub fn init_fuic_web_host(width: u16, height: u16)`
    - `pub fn submit_fuic_v2(bytes: &[u8]) -> Result<u32, JsValue>`
    - `pub fn tick_fuic_web_host() -> Result<(), JsValue>` (advances one P0–P7 tick on the hosted `FrameEngine` + drains gesture outcomes into `UiCommandExecutorV2`; browser `requestAnimationFrame` callers drive `tick_fuic_web_host()` between `submit_fuic_v2` and `drain_events_v2` when not paired with `WebSurface`)
    - `pub fn drain_events_v2() -> Result<Vec<u8>, JsValue>`

- [ ] **Step 1: Write failing host unit tests in `crates/forma-platform/src/web/fuic_host.rs`**

Add `#[cfg(test)] mod tests`:
- `fuic_web_host_roundtrips_batch_and_drains_fuev_v2`: encode a `UiCommandV2` batch with root + button (`AxRole::Button`, `AxName("Go")`, `Command(CommandId(7))`) + `Commit`, call `host.submit_fuic_v2(&bytes).unwrap()`, tick with `Tab` + `Enter`, call `host.drain_events_v2().unwrap()`, assert `decode_events_v2` contains `UiEventV2::Command(CommandId(7))`.
- `fuic_web_host_rejects_v1_and_malformed_bytes`: pass `b"FUIC\x01\0\0\0\0\0"` and truncated bytes, assert `Err(FormaError::InvalidOperation { .. })` and `host.root().is_none()`.

- [ ] **Step 2: Run tests to confirm red baseline**

Run: `cargo test -p forma-platform -- fuic_web_host`
Expected: FAIL (`fuic_host` module missing).

- [ ] **Step 3: Implement `crates/forma-platform/src/web/fuic_host.rs` and export from `web/mod.rs`**

- Keep `FuicWebHost` ungated (pure `forma-kernel`/`forma-layout`/`forma-runtime`, zero `unsafe`, zero `unwrap`/`expect`, `///` docs satisfying `#![deny(missing_docs)]` in `web/mod.rs:11`!).
- Gate only the `thread_local!` + `#[wasm_bindgen]` functions (`init_fuic_web_host`, `submit_fuic_v2`, `drain_events_v2`) under `#[cfg(target_arch = "wasm32")]`, mapping `FormaError` to `JsValue::from_str(&err.to_string())`.
- Forward `self.engine.drain_gesture_outcomes()` into `self.executor.dispatch_gesture_outcomes(...)` inside `tick_with_inputs`.
- Do **not** touch `crates/forma-platform/Cargo.toml` — zero `forma-runtime-ts` or `rquickjs` dependency!

- [ ] **Step 4: Run host tests, `wasm32` build, and `cargo tree` zero-`rquickjs` check**

Run:
```bash
cargo test -p forma-platform -- fuic_web_host && cargo build -p forma-platform --target wasm32-unknown-unknown && ! cargo tree -p forma-platform --target wasm32-unknown-unknown | grep -qE "rquickjs|forma-runtime-ts"
```
Expected: All commands exit `0`; neither `rquickjs` nor `forma-runtime-ts` appears in the `wasm32` dependency tree (`SPEC-V2-02-AC12`).

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/web/fuic_host.rs crates/forma-platform/src/web/mod.rs
git commit -m "feat(platform): add native wasm32 submit_fuic_v2 and drain_events_v2 host without rquickjs"
```

---

### Task 6: Upgrade `bindings/forma-uniffi` to v2 (`sync_tree`, `apply_fuic_v2`, `FfiActionHandler`, Parity Tests)

**Files:**
- Modify: `bindings/forma-uniffi/src/types.rs`
- Modify: `bindings/forma-uniffi/src/session.rs`
- Modify: `bindings/forma-uniffi/src/lib.rs`
- Modify: `bindings/forma-uniffi/examples/python_e2e.py` (`L59`: `+fuic-v1` → `+fuic-v2`)
- Modify: `bindings/forma-uniffi/examples/swift_e2e.swift` (`L55`: `+fuic-v1` → `+fuic-v2`)
- Modify: `bindings/forma-uniffi/examples/kotlin_sample.kt` (`L91`: `applyCommandBatch` → `applyFuicV2`)
- Create: `bindings/forma-uniffi/tests/ir_parity.rs`
- Modify: `bindings/forma-uniffi/tests/uniffi_e2e.rs`

**Interfaces:**
- Consumes: `forma_runtime::{UiCommandExecutorV2, UiCommandV2, UiEventV2, ModifierOp, OverlayCommand, DragCommand, decode_batch_v2, encode_events_v2}`, `forma_runtime::ir_schema::*`, `forma_kernel::{Role, ColorRole, SurfaceRole, Key, ActionIntent, RiskTier, AxStates}`.
- Produces:
  - `FfiAxRole` (27 variants), `FfiColorRole` (13), `FfiSurfaceRole` (5), `FfiKey` (12), `FfiOverlayKind` (5), `FfiActionIntent` (3), `FfiRiskTier` (3), `FfiDragPhase` (`Began`/`Changed`/`Ended`/`Cancelled`), `FfiCallbackEvent`, `FfiViewNodeKindV2` (7 incl. `Overlay`), `FfiColorSpec`, `FfiModifierOp`, `FfiViewNodeV2`, `FfiTreeDiffReport { root_node_id, created, updated, moved, removed }`, `FfiResolvedTokensV2` (13/13 `ColorRole` + 3 radii).
  - `#[uniffi::export(with_foreign)] pub trait FfiActionHandler: Send + Sync { fn on_command(&self, command_id: u64); fn on_callback(&self, callback_id: u32); fn on_drag(&self, node_id: u64, phase: FfiDragPhase, dx: f32, dy: f32); fn on_overlay_closed(&self, node_id: u64); fn on_key_shortcut(&self, command_id: u64); }`
  - `FormaSession::sync_tree(&self, root: FfiViewNodeV2) -> Result<FfiTreeDiffReport, FormaFfiError>`
  - `FormaSession::apply_fuic_v2(&self, bytes: Vec<u8>) -> Result<u64, FormaFfiError>`
  - `FormaSession::drain_events_v2(&self) -> Result<Vec<u8>, FormaFfiError>`
  - `FormaSession::set_action_handler(&self, handler: Option<Arc<dyn FfiActionHandler>>) -> Result<(), FormaFfiError>`
  - `FormaSession::resolve_tokens_v2(&self) -> Result<FfiResolvedTokensV2, FormaFfiError>`
  - `forma_uniffi_version()` returns `format!("{}+fuic-v2", env!("CARGO_PKG_VERSION"))`.
  - Removed: v1 `apply_command_batch`, `UiCommandExecutor`, `decode_batch` imports.

- [ ] **Step 1: Write failing parity and E2E tests**

- Create `bindings/forma-uniffi/tests/ir_parity.rs`: assert every `FfiAxRole` (27), `FfiColorRole` (13), `FfiSurfaceRole` (5), `FfiKey` (12), `FfiOverlayKind` (5), `FfiViewNodeKindV2` (7), `FfiActionIntent` (3), `FfiRiskTier` (3), and `ALL_AX_STATES_MASK == 0x3FFF` round-trip 1:1 with `forma_runtime::ir_schema`.
- Update `bindings/forma-uniffi/tests/uniffi_e2e.rs`:
  - Update version check `+fuic-v1` → `+fuic-v2`.
  - Migrate `session_applies_fuic_v1_binary_command_batch` → `session_applies_fuic_v2_binary_command_batch` using `UiCommandV2` + `encode_batch_v2`.
  - Add `uniffi_sync_tree_preserves_node_identity` (`SPEC-V2-02-AC11`): 5-node keyed tree, change 1 text label → `FfiTreeDiffReport { created: 0, updated: 1, moved: 0, removed: 0 }`, root & sibling `NodeId`s identical, `FfiActionHandler::on_command` fires on click.
  - Add `uniffi_sync_tree_keyed_reorder_and_duplicate_key_fallback`: reorder keyed children asserts `moved > 0, created == 0, removed == 0` and preserved `NodeId`s; duplicate keys fall back cleanly to positional diff.
  - Add `uniffi_sync_tree_rejects_bad_ax_bits_and_nameless_button`: `ax_states: 1 << 14` and `FfiAxRole::Button` with empty `accessible_name` return `Err` without altering the previous tree; `set_action_handler(None)` clears callbacks cleanly.

- [ ] **Step 2: Run tests to confirm red baseline**

Run: `cargo test -p forma-uniffi`
Expected: FAIL (v2 types/methods missing).

- [ ] **Step 3: Implement UniFFI v2 DTOs, `sync_tree` diff, and `UiCommandExecutorV2` wiring**

- Keep existing `FfiResolvedTokens` (13/13) and `mount_view_tree` / `FfiActionListener` — do **not** break `FfiResolvedTokens` 13-role coverage! Define `pub struct FfiResolvedTokensV2` with all 13 `ColorRole` fields + `corner_radius_{sm,md,lg}` reusing a shared `from_resolved` helper to avoid drift.
- **UniFFI 0.33 recursive enum check**: verify `FfiModifierOp::WhenState` compiles and generates bindings cleanly via `cargo check -p forma-uniffi --features cli --bin uniffi-bindgen` (if `uniffi 0.33` rejects recursive enum variants directly, flatten `WhenState` sub-ops into non-recursive `Vec<FfiSimpleModifierOp>` capped at `MAX_WHEN_STATE_DEPTH`).
- **Explicit root-owner switching rules in `ActorState`**:
  - Track active root owner enum `enum RootOwner { None, DslV1, SyncTreeV2, FuicBytesV2 }`.
  - Switching between owners (e.g., `mount_view_tree` ↔ `sync_tree` ↔ `apply_fuic_v2`) **unmounts the prior root** and clears inactive owner state (`mounted = None`, `bound_listeners.clear()`, `action_nodes.clear()`, `prev_tree_v2 = None`, reset `cmd_executor_v2 = UiCommandExecutorV2::new()`, `pending_events_v2.clear()`, `self.root = None`) before installing the new root so stale nodes/listeners never linger or collide.
- **Unambiguous `tick()` vs `drain_events_v2()` event contract**:
  - Inside `ActorState::tick()`: always call `self.cmd_executor_v2.dispatch_gesture_outcomes(&self.engine.drain_gesture_outcomes())`, then call `let events = self.cmd_executor_v2.drain_events()`.
  - If `action_handler` (`FfiActionHandler`) is registered: push every event to `action_handler` immediately during `tick()` and **consume** it (so `drain_events_v2()` never double-delivers pushed events).
  - If `action_handler` is `None`: append `events` into `self.pending_events_v2: Vec<UiEventV2>`, which `drain_events_v2()` atomically drains and encodes as `FUEV` v2 bytes. Attaching a handler via `set_action_handler(Some(_))` retains any already-buffered `pending_events_v2` and flushes them in order to the handler on the next `tick()` before newly drained events, so zero events are ever silently dropped.
- Remove `cmd_executor: UiCommandExecutor`, `SessionCmd::ApplyCommandBatch`, and `forma_runtime::decode_batch` completely.
- Implement `sync_tree` reconciliation inside `ActorState` using the exact keyed-then-indexed rule shared by `forma-rust-dsl` and `forma-ts`:
  - Maintain `prev_tree_v2: Option<TreeNodeV2Snapshot>` storing `{ cmd_id: CommandNodeId, node: FfiViewNodeV2, children: Vec<TreeNodeV2Snapshot> }`.
  - All children have unique `Some(key)` → reuse by key, recurse patch, remove missing, reorder moved with `InsertChild { parent, child, index: Some(idx) }`, increment `moved`.
  - Otherwise → positional index diff when `kind` matches, replace mismatched `kind`, append extra, remove trailing.
  - Build minimal `Vec<UiCommandV2>` (`CreateNode`, `SetModifiers` with `ModifierMode::Replace`, `SetText`, `InsertChild`, `RemoveSubtree`, `BindCommand`, `Commit`), execute atomically via `cmd_executor_v2.apply_batch(&mut self.engine, &cmds)`, update `self.root` and `prev_tree_v2` **only after `apply_batch` succeeds**.
- Update `bindings/forma-uniffi/examples/python_e2e.py:59` (`+fuic-v1` → `+fuic-v2`), `bindings/forma-uniffi/examples/swift_e2e.swift:55` (`+fuic-v1` → `+fuic-v2`), and `bindings/forma-uniffi/examples/kotlin_sample.kt:91` (`applyCommandBatch` → `applyFuicV2`).
- Export all new types & `FfiActionHandler` in `bindings/forma-uniffi/src/lib.rs`, bump version to `+fuic-v2`.

- [ ] **Step 4: Run `forma-uniffi` tests and `uniffi-bindgen` smoke check**

Run: `cargo test -p forma-uniffi && cargo check -p forma-uniffi --features cli --bin uniffi-bindgen`
Expected: PASS (`ir_parity` + `uniffi_e2e`, zero v1 imports, zero `uniffi` macro/recursion errors).

- [ ] **Step 5: Commit**

```bash
git add bindings/forma-uniffi/src/lib.rs bindings/forma-uniffi/src/types.rs bindings/forma-uniffi/src/session.rs bindings/forma-uniffi/examples/python_e2e.py bindings/forma-uniffi/examples/swift_e2e.swift bindings/forma-uniffi/examples/kotlin_sample.kt bindings/forma-uniffi/tests/ir_parity.rs bindings/forma-uniffi/tests/uniffi_e2e.rs
git commit -m "feat(uniffi): upgrade to FUIC v2 sync_tree keyed diff, FfiActionHandler, and IR parity tests"
```

---

### Task 7: Delete Legacy `crates/forma-runtime/src/ir.rs` v1 & Zero-Residual Verification

**Files:**
- Delete: `crates/forma-runtime/src/ir.rs`
- Modify: `crates/forma-runtime/src/lib.rs` (remove `pub mod ir;` and v1 re-exports `ActionId`, `ColorSpec`, `NodeKind`, `NodePropPatch`, `UiCommand`, `UiCommandExecutor`, `decode_batch`, `encode_batch`; keep `CommandNodeId`, `LayoutAlign`, `LayoutDirection`, `LayoutJustify` re-exported from `ir_schema`)

**Interfaces:**
- Consumes: completed Tasks 1–6 (zero remaining `ir.rs` v1 callers anywhere in workspace).
- Produces: clean `forma-runtime` exporting only `ir_schema` + `ir_v2` + `modifier`.

- [ ] **Step 1: Verify zero remaining `ir.rs` v1 callers across repo**

Run:
```bash
grep -rnE "forma_runtime::ir\b|crate::ir\b|mod ir;|NodePropPatch|UiCommandExecutor\b|\bUiCommand\b|\bdecode_batch\b|\bencode_batch\b" crates/ bindings/ examples/ tests/ packages/ --include='*.rs' --include='*.js' --include='*.ts' --include='*.d.ts' | grep -v "crates/forma-runtime/src/ir\.rs:"
```
Expected: **0** matches (any stray match must be migrated before deleting `ir.rs`).

- [ ] **Step 2: Delete `crates/forma-runtime/src/ir.rs` and prune `crates/forma-runtime/src/lib.rs`**

Remove `crates/forma-runtime/src/ir.rs`, remove `pub mod ir;` and v1 re-exports from `crates/forma-runtime/src/lib.rs`, leaving `pub use ir_schema::{CommandNodeId, LayoutAlign, LayoutDirection, LayoutJustify};` intact.

- [ ] **Step 3: Run full Exit Gate (macOS + `no_std` + `wasm32` + `codegen-ir --check` + `arch-lint`)**

Run:
```bash
cargo build -p forma-kernel --no-default-features && \
cargo build -p forma-design --no-default-features && \
cargo build -p forma-platform --target wasm32-unknown-unknown && \
! cargo tree -p forma-platform --target wasm32-unknown-unknown | grep -qE "rquickjs|forma-runtime-ts" && \
cargo run -q -p forma-cli -- codegen-ir --check && \
cargo fmt --all --check && \
cargo clippy --workspace --all-targets --all-features -- -D warnings && \
cargo test --workspace && \
cargo run -q -p forma-cli -- arch-lint
```
Expected: Every command exits `0`.

- [ ] **Step 4: Run Linux Podman gate**

Run:
```bash
podman run --rm -v "$PWD:/work" -w /work -e CARGO_BUILD_JOBS=1 docker.io/library/rust:1.99-trixie cargo test --workspace -- --test-threads=2
```
Expected: Exit `0`, all workspace tests pass on Linux.

- [ ] **Step 5: Commit**

```bash
git rm crates/forma-runtime/src/ir.rs
git add crates/forma-runtime/src/lib.rs
git commit -m "chore(runtime): delete legacy FUIC v1 ir.rs after Wave 11D three-end parity"
```

---

## Exit Gate

All Wave 11D deliverables pass when:
- `cargo build -p forma-kernel --no-default-features` exits `0`
- `cargo build -p forma-design --no-default-features` exits `0`
- `cargo build -p forma-platform --target wasm32-unknown-unknown` exits `0` and `cargo tree -p forma-platform --target wasm32-unknown-unknown` contains zero `rquickjs` / `forma-runtime-ts`
- `cargo run -q -p forma-cli -- codegen-ir --check` exits `0`
- `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint` exits `0`
- Linux Podman: `CARGO_BUILD_JOBS=1 ... cargo test --workspace -- --test-threads=2` exits `0`
- `test ! -e crates/forma-runtime/src/ir.rs` succeeds
- Zero Wave 11E items introduced (`LiveAxBridge`, `A2uiCompiler`, `forma dev`, `forma add`, `recipes/`, `test --matrix-dlp`)

## Self-Review

1. **Spec coverage**: `codegen-ir [--check]` + L4 `forma-design` parity (**Task 2**); `packages/forma-ts` v2 + zero hand-written enum tables + `SPEC-V2-04` TS mirrors (**Task 3**); `forma-runtime-ts` v2 + `SignalSnapshot` hot reload + legacy JSON/poll removal + parity test migration (**Task 4**); `forma-platform` `wasm32` `submit_fuic_v2` / `drain_events_v2` with zero `rquickjs` (**Task 5**); `bindings/forma-uniffi` v2 `sync_tree` / `apply_fuic_v2` / `FfiActionHandler` / `FfiViewNodeV2` / `FfiResolvedTokensV2` / `ir_parity.rs` (**Task 6**); delete `crates/forma-runtime/src/ir.rs` v1 (**Task 7**); `ir_schema` / `ir_v2` prerequisite gaps (**Task 1**). All `SPEC-V2-02` §4.3–4.5, AC5–AC7, AC11–AC12 requirements covered.
2. **Step scan**: Every task follows exact Red → Verify Red → Minimal Implement → Verify Green → Commit steps with exact file paths, symbol names, wire formats verified against `ir_v2.rs`, and checkable commands. Zero `"TBD"` placeholders and zero full-body transcripts.
3. **Type consistency**: `CommandNodeId`/`LayoutDirection`/`LayoutAlign`/`LayoutJustify` promoted once in Task 1 and reused by Tasks 2, 4, 6, 7; `FormaIR` constants generated in Task 2 match `ir_v2.rs` byte-for-byte and are consumed by Task 3/4; `submitBatch`/`drainEvents` match across `forma.js`, `forma-ts.d.ts`, and `bridge.rs`; `submit_fuic_v2`/`drain_events_v2` match across `fuic_host.rs` and `wasm_bindgen`; `FfiActionHandler` consistently uses `uniffi 0.33` `with_foreign` + `Option<Arc<dyn ...>>`.
4. **Review Focus**: All 5 uncovered failure modes (drifted codegen, hostile wire frames, `MAX_JS_NODES` + reclaim, hot-reload rollback & `type_tag` mismatch, UniFFI `sync_tree` reorder/dup-key/handler-clear/nameless-interactive) are listed once and pinned to tests in Tasks 1, 2, 4, 5, and 6.
5. **Proportion**: Concise architectural plan grounded directly in `ea67c5c`, ~604 lines covering 7 bite-sized tasks (far smaller than the specs and 13k+ LOC surface it coordinates) with zero redundant prose or Wave 11E scope creep.
