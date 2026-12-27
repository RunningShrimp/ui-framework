# SPEC-V2-04: Schema-First Forms, Declarative Motion, Gesture Algebra & 5-Level Escape Hatch Ladder

| Field | Value |
| --- | --- |
| **Spec ID** | `SPEC-V2-04` |
| **Status** | Draft (FormaUI v2 aggressive breaking refactor) |
| **Baseline** | Commit `00dd255` + Wave 10 `ADR-023` (`ComputePool`, `ComputeBridge`, `Reactor`, `ViewportMetrics`) |
| **Crate Ownership** | `forma-kernel` (L0: canonical `SpringSpec`/`Springs`/`MotionPhysicsTable` value types, `AxRelation` error/description links), `forma-design` (L2: `FieldSchema`, `FormSchema`, `Validator`, `JsonSchemaExporter`, motion presets, 17 FSMs), `forma-runtime` (L3: `TransitionRuntime`, `GestureArena`, `Gesture`, `GestureCombinator`, `CustomPaint` draw hook, `CustomLayout` contract), `forma-rust-dsl` (L3: `FormController`, `AutoForm`, `CustomPaint` modifier, `TransitionSpec` modifier, `Gesture` modifier), `forma-runtime-ts` (L3: JS/TS mirror `defineForm`, `AutoForm`, `transition`, `gesture`, `customPaint`) |
| **Layer Check** | Preserves ADR-018 11 core crates, L0–L4 DAG, **0 new core crates**, **0 new external deps**, **0 new `unsafe`**, **0 `unwrap`/`expect`** in library code |
| **Related Specs** | `SPEC-V2-01` (Core Shell/Scaffold/Slot/Modifier/Environment/Binding), `SPEC-V2-02` (Tier-2 Widgets & DTCG/BrandOverlay), `SPEC-V2-03` (Reactive/Resource/CommandRegistry/MCP `@action`), `SPEC-V2-05` (Harness/Testing/`VirtualClock`/`audit_ergonomics`) |
| **Governing ADRs** | `ADR-002`, `ADR-003`, `ADR-007`, `ADR-011`, `ADR-013`, `ADR-017`, `ADR-018`, `ADR-020`, `ADR-021`, `ADR-022`, `ADR-023` |

---

## 1. Grounded Current-State Audit

Every design decision in this spec is grounded in the exact codebase at baseline `00dd255` plus Wave 10 (`ADR-023`).

### 1.1 Forms & Input Widgets (Manual Wiring, Hardcoded Theme, No Schema)

| File (LOC) | Key Symbols | Observed Gaps |
| --- | --- | --- |
| `crates/forma-rust-dsl/src/widgets/forms.rs` (549) | `FormField` (L15), `NumberInput` (L95), `OtpInput` (L214), `Combobox` (L290); re-exports `DatePicker`, `RangeSlider` | `FormField::to_element` (L59) sets `AxStates::REQUIRED` / `AxStates::INVALID`, but **no AX node-ID link** (`error_message` / `described_by`) connects the inner input to the rendered error `Text`. No validation, dirty/touched state, submit gate, or schema export exists. All widgets call `DefaultPack.tokens()` directly instead of reading scoped `Environment` / resolved theme. |
| `crates/forma-rust-dsl/src/widgets/input_advanced.rs` (458) | `Rating` (L12), `FilterBar` / `TagInput` (L114/L127), `FileUploadDropzone` (L213), `ShortcutRecorder` (L302) | Purely stringly-typed `action_prefix` callbacks (e.g., `"{prefix}:{star}"`). No unified `FieldValue` / `FormController` binding. `Rating` uses raw `Element::custom_paint(vec![SceneItem::Path { .. }])` with hardcoded `DefaultPack.tokens()`. |
| `crates/forma-rust-dsl/src/widgets/pickers.rs` (283) | `DatePicker` (L11), `RangeSlider` (L139) | Hardcoded `DefaultPack.tokens()`, stringly-typed `action_prefix` (`low_dec`/`low_inc`/`high_dec`/`high_inc`, `YYYYMMDD`). No schema-driven rendering or validation integration. |
| `crates/forma-kernel/src/accesskit.rs` (1,106) | `Role` (27 variants), `AxStates` (u16, 14 bits used: `REQUIRED = 1 << 5`, `INVALID = 1 << 8`, `BUSY = 1 << 9`, `HAS_POPUP = 1 << 12`, `MODAL = 1 << 13`) | No relation map (`error_message` / `described_by`) linking an interactive field node to its helper/error node. Bits 14–15 of `AxStates` remain unused. |
| `crates/forma-design/src/state/*.rs` (1,799) | **17 headless FSMs**: `core.rs` (8: `ActionTriggerState`, `SelectionControlState`, `SegmentedSelectionState`, `TextFieldState`, `SliderState`, `TabsState`, `OverlayState`, `TransientFeedbackState`), `collections.rs` (3: `PaginationState`, `VirtualWindowState`, `DragDropState`), `inputs.rs` (4: `DateRangeState`, `NumberInputState`, `RangeSliderState`, `ComboboxState`), `overlays.rs` (2: `MenuState`, `ToastQueueState`) | Solid zero-dependency foundation (L2, `forma-kernel` only), but not composed into any `FormController` or formal escape-hatch tier. |

### 1.2 Motion (Duplicated Spring Structs, Single Hardcoded `EnterFade`)

| File (LOC) | Key Symbols | Observed Gaps |
| --- | --- | --- |
| `crates/forma-kernel/src/extension.rs` (1,454) | `MotionPhysicsTable` (L965): `{ pub standard_duration_ms: u32 }` | **1-field stub** that strips away `spatial`/`effects` spring physics at the `DesignLanguagePack::motion_table` trait boundary! |
| `crates/forma-design/src/motion.rs` (308) | `SpringSpec` (L15), `Springs` (L114), `MotionPhysicsTable` (L124: `{ spatial: Springs, effects: Springs }`), presets (`liquid_glass`, `material3_expressive`, `fluent`, `web`), `validate()` (EI-05 critical damping check), `effective(spatial, reduced_motion)` | Analytical step response exists, presets are solid, and `validate()` enforces `ζ >= 1.0` on `effects`. However, `PackSpec::motion_table` (`crates/forma-design/src/dlp.rs:573`) collapses it down to the kernel stub. |
| `crates/forma-runtime/src/motion.rs` (314) | `Spring` (L10: `{ damping_milli: u16, stiffness: u16 }`), `SpringSolver` (L39), `ScrollInertia` (L97), `EnterFade` (L234), `MotionRuntime` (L281) | **Duplicates** `SpringSpec` as `Spring` because `forma-runtime` does not depend on `forma-design`. `MotionRuntime` only supports scroll inertia and a single hardcoded `EnterFade` (`alpha` + `offset_y` with fixed `Spring::new(840, 520), 8.0`). No exit transition, layout/move transition, presence transition, or shared-element morph exists. |
| `crates/forma-runtime/src/engine.rs` (3,270) | `begin_scroll_fling` (L1820), `step_motion` (L1844), `begin_enter_transition` (L1882), `EI-07` Enter/Space destructive block (L2378–2416) | `begin_enter_transition` ignores DLP presets and always inserts `EnterFade::default()`. `reduced_motion` removes scroll inertia and skips new fades, but lacks a declarative transition policy distinguishing spatial collapse from fast effect crossfade. |
| `crates/forma-ax/src/use_cases/mutate.rs` | `advance_clock` (`until="springs_settled"`, L476–522) | Already steps 16 ms frames until `motion_active()` returns `false` (capped). Extending `MotionRuntime` cleanly preserves this contract automatically. |

### 1.3 Input, Gestures & Hit Testing (Ad-Hoc Single `DragSession`)

| File (LOC) | Key Symbols | Observed Gaps |
| --- | --- | --- |
| `crates/forma-kernel/src/events.rs` | `EventType` (L50: `Click`, `PointerDown`, `PointerUp`, `PointerMove`, `KeyDown`, `KeyUp`, `Input`, `Wheel`) | No semantic gesture outcomes (`DoubleTap`, `LongPress`, `Pinch`, `Pan`, `EdgeSwipe`) and no multi-pointer event payload (`pointer_id`, pinch scale/centroid) for gesture recognition. |
| `crates/forma-runtime/src/input.rs` (307) | `DragSession` (L34), `InputRouter` (L79), `hit_test` (L109), `expand_hit_slop` (L21), `focus_step` (L275) | Only one global `Option<DragSession>` exists. No gesture recognizer trait, no combinators (`Exclusive`, `Simultaneous`, `Sequence`), no conflict arena, no `DoubleTap`/`LongPress`/`Pinch`/`Pan`/`EdgeSwipe`, and no `EI-08` keyboard/AX fallback verification. |
| `crates/forma-runtime/src/engine.rs` | `drag_threshold` (L2946–2949: `Coarse => 8.0`, `Fine | None => 4.0`), `DragSession` wiring (L2979–2987) | Threshold is hardcoded inline in `tick_with_inputs` rather than exposed as a shared constant/contract consumed by gesture recognizers. |

### 1.4 Rendering, CustomPaint & Extension Boundaries

| File (LOC) | Key Symbols | Observed Gaps |
| --- | --- | --- |
| `crates/forma-rust-dsl/src/view.rs` | `Element.custom_paint: Option<Vec<SceneItem>>` (L237), `Element::custom_paint(self, items)` (L458) | **Static snapshot only**: cannot react to the node's final resolved `Rect` or scoped `ResolvedTokenSet` at paint time (as documented by the workaround comment in `crates/forma-rust-dsl/src/mount.rs:635`). |
| `crates/forma-runtime/src/engine.rs` | `set_custom_paint` (L1372), paint emission (L2532–2552) | Directly translates static `Vec<SceneItem>` by `(node_rect.x, node_rect.y)`. No `GlyphRun` or zero-copy image handle compatibility yet. |
| `crates/forma-runtime/src/scene.rs` (232) | `SceneGraph` (L12), `set_style` (L99), `set_action_intent` (L121), `mark_layout_node_dirty` (L175) | Clean dirty tracking; no custom leaf/container layout contract exposed for L4 users. |
| `crates/forma-render/src/lib.rs` (1,949) | `CpuBackend` (L164), `ImageSourceCache` (`IMAGE_CACHE_CAP = 16`), `paint_item` (L256), `draw` (L468), `draw_damaged` (L542) | `SceneItem::Image` currently carries owned `Vec<u8>` (`ImageBuffer`) hashed on every lookup (L66). Spec must ensure `CustomPaint` stays forward-compatible with future `GlyphRun` and handle-based zero-copy images (ADR-020/022). |
| `crates/forma-design/src/style.rs` (1,125) | `ControlStyleDelegate` (L170), `DefaultStyleDelegate` (L190), `StylePackage` (L772), `BrandOverlay` (L814), `BrandStrategy` (L845), `ResolvedBrand` (L876), `resolve_with_brand` (L975), `apca_lc` (L45), `enforce_hit_target` (L902), `allows_default_submit` (L908) | Strong L2/L5 foundation; `EI-01`, `EI-02`, `EI-05`, `EI-07` guardrails already implemented inside `resolve_with_brand`. |
| `crates/forma-kernel/src/extension.rs` (1,454) | `RenderBackend` (L313), `OsShellBridge` (L497), `DesignLanguagePack` (L980), `AgentToolProvider` (L1097), `PayloadValue`, `RiskTier`, `HitlApprovalProof` | `ADR-018` L44 explicitly **deleted** `ExtensionRegistry`, `ServicePlugin`, and `CustomElement`. L5 must remain stable compile-time traits — no dynamic plugin VM. |
| `crates/forma-runtime/src/compute.rs` (Wave 10, 682) | `ComputePool` (L180), `ComputeBridge<T>` (L317), `TaskPriority`, `CancellationToken`, `JobHandle`, `CommitReport`, `drain_budgeted` (L407) | Ready for async form field validation! Workers run pure checks; `ComputeBridge::drain_budgeted` commits validation results strictly on UI thread in P0/P1 with stale-`epoch` drop. |

### 1.5 Current Crate DAG Constraint (Verified from `Cargo.toml`)

- `forma-kernel` (L0, 7,001 LOC): 0 deps (`no_std + alloc`).
- `forma-layout` (L1): `forma-kernel`, `taffy`.
- `forma-text` (L1): `forma-kernel`, `parley`, `ttf-parser`.
- `forma-render` (L1): `forma-kernel`, optional `vello_cpu`/`png`/`wgpu`/`vello`/`pollster`.
- `forma-design` (L2): `forma-kernel` only (`no_std + alloc`).
- `forma-runtime` (L3): `forma-kernel`, `forma-layout`, `forma-text` (**does NOT depend on `forma-design`**).
- `forma-rust-dsl` (L3): `forma-design`, `forma-runtime`, `forma-kernel`, `forma-layout`.
- `forma-runtime-ts` (L3): `forma-design`, `forma-runtime`, `forma-kernel`, `forma-layout`, `forma-render`, `rquickjs`, `serde`, `serde_json`.
- `forma-ax` (L4): `forma-render`, `serde_json`, `forma-kernel`, `forma-layout`, `forma-runtime`, `forma-design`, `forma-text`.
- `forma-cli` (L4): `forma-ax`, `forma-design`, `forma-runtime`, `forma-kernel`, `forma-layout`, `forma-render`, `forma-rust-dsl`, `serde`, `serde_json`.

---

## 2. Breaking Changes & Deletions Table

| Current Item (File) | Action | Replacement | ADR-017 Justification |
| --- | --- | --- | --- |
| `forma_kernel::extension::MotionPhysicsTable { standard_duration_ms: u32 }` (`extension.rs:965`) | **Delete & Replace** | Canonical `forma_kernel::{SpringSpec, Springs, MotionPhysicsTable}` (`spatial: Springs, effects: Springs`) | Eliminates the 1-field stub that loses physics data across `DesignLanguagePack::motion_table`. |
| `forma_runtime::motion::Spring` (`motion.rs:10`) | **Delete** | Reuse `forma_kernel::SpringSpec` directly | Eliminates verbatim duplicate struct without forcing `forma-runtime → forma-design`. |
| `forma_runtime::motion::EnterFade` (`motion.rs:234`) & `MotionRuntime.fades` | **Delete & Replace** | `TransitionSpec`, `PresenceTransition`, `LayoutTransition`, `SharedElementKey`, `TransitionRuntime` | Replaces hardcoded alpha+8px fade with unified enter/exit/move/morph spring engine honoring `EI-05`. |
| `forma_runtime::input::DragSession` standalone field on `InputRouter` (`input.rs:34, 83`) | **Absorb & Replace** | `GestureArena` + `Gesture` (`Tap`/`DoubleTap`/`LongPress`/`Drag`/`Pinch`/`Pan`/`EdgeSwipe`) + `GestureCombinator` (`Exclusive`/`Simultaneous`/`Sequence`) | Replaces one-off single-drag state with composable algebra while keeping exact `4.0dp`/`8.0dp` thresholds and pointer-up click suppression. |
| Hardcoded `DefaultPack.tokens()` calls in `forms.rs`, `input_advanced.rs`, `pickers.rs` | **Delete** | Read active theme from scoped `Environment` / `ResolvedBrand` (via `SPEC-V2-01` / `SPEC-V2-02`) | Fixes broken theming & `EI-02` high-contrast overrides on all form/input widgets. |
| Stringly-typed `action_prefix` constructors on form/picker widgets as primary API | **Deprecate / Replace** | `FormController` typed `FieldBinding<T>` + `AutoForm` (keep `action_prefix` only inside low-level L3 headless adapters where `forma-ax` needs deterministic action names) | Eliminates boilerplate string concatenation and silent typo bugs. |
| `Element.custom_paint: Option<Vec<SceneItem>>` (`view.rs:237`) | **Replace** | `Element.custom_paint: Option<CustomPaint>` (`Static(Vec<SceneItem>) \| Dynamic(Arc<dyn Fn(Rect, &ResolvedTokenSet) -> Vec<SceneItem> + Send + Sync>)`) | Enables rect- and token-aware custom vector drawing while staying backward-easy for static icon polygons. |
| Re-introducing `ExtensionRegistry` / `ServicePlugin` / `CustomElement` / dynamic plugin VM | **Explicitly Forbidden** | Keep L5 as stable compile-time traits (`DesignLanguagePack`, `StylePackage`, `RenderBackend`, `OsShellBridge`) | Preserves `ADR-018` L44 deletion and `ADR-017` minimal surface. |

---

## 3. Core Architecture & Exact APIs

### 3.1 Schema-First Forms (`FieldSchema` + `FormController` + `AutoForm`)

A **single compact schema value** (`FormSchema`) — built with plain Rust builder functions (zero proc-macro gymnastics, per ADR-017) or a Zod-like JSON/TS shape in Forma-TS — drives **four outputs from one source of truth**:

```mermaid
flowchart LR
    S["FormSchema (forma-design, L2, no_std)"]
    S --> O1["1. AutoForm (Tier-2 inputs + FormField)"]
    S --> O2["2. Validation + Dirty/Touched + AX INVALID/error_message"]
    S --> O3["3. Deterministic JSON Schema (CommandRegistry / MCP @action)"]
    S --> O4["4. Headless FormController (typed FieldBinding for custom layouts)"]
    CP["ComputePool / ComputeBridge (Wave 10)"] --> O2
```

#### 3.1.1 Schema & Validation Value Types (`forma-design`, L2, `no_std + alloc`, 0 ext deps)

```rust
// crates/forma-design/src/schema.rs

/// Form value subset isomorphic to `forma_kernel::PayloadValue` (zero serde in L2).
#[derive(Clone, Debug, PartialEq)]
pub enum FormValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    List(Vec<FormValue>),
    Object(BTreeMap<String, FormValue>),
}

/// Canonical field kind driving both AutoForm widget selection and JSON Schema type.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldKind {
    Text { multiline: bool, secret: bool, placeholder: Option<String> },
    Email,
    Number { min: Option<f64>, max: Option<f64>, step: f64, precision: u32, prefix: Option<String>, suffix: Option<String> },
    Range { min: f64, max: f64, step: f64, min_gap: f64 },
    Bool { style: BoolWidgetStyle }, // Checkbox | Switch
    Select { options: Vec<SelectOption>, searchable: bool },
    DateRange,
    Otp { digits: u8 },
    Rating { max: u8 },
    Tags { placeholder: Option<String> },
    Files { accept: Vec<String>, max_bytes: Option<u64>, multiple: bool },
    /// Nested object schema (rendered as grouped section / JSON Schema `"type": "object"`).
    Nested(FormSchema),
    /// Repeatable array of a child schema (JSON Schema `"type": "array"`).
    Array { item: Box<FieldSchema>, min_items: Option<usize>, max_items: Option<usize> },
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum BoolWidgetStyle { Checkbox, Switch }

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SelectOption {
    pub value: String,
    pub label: String,
    pub disabled: bool,
}

/// Declarative sync validator rules (`no_std + alloc`; explicit `alloc::*` paths).
/// Implements `PartialEq` manually comparing `code` for `Custom` closures.
#[derive(Clone, Debug)]
pub enum SyncRule {
    Required,
    MinLen(usize),
    MaxLen(usize),
    Min(f64),
    Max(f64),
    /// Safe non-backtracking built-in pattern classes (no regex engine dep in L2).
    Format(TextFormat),
    OneOf(alloc::vec::Vec<alloc::string::String>),
    /// Cross-field rule referencing another field path inside the same FormSchema.
    MatchesField { other: alloc::string::String, message: alloc::string::String },
    /// Custom pure predicate (skipped in JSON Schema export; always runs in FormController).
    Custom { code: &'static str, message: alloc::string::String, check: alloc::sync::Arc<dyn Fn(&FormValue, &FormValue) -> bool + Send + Sync> },
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum TextFormat { Email, Url, Slug, DigitsOnly, IsoDate }

/// Single field descriptor.
#[derive(Clone, Debug)]
pub struct FieldSchema {
    pub path: alloc::string::String,   // e.g. "email", "address.zip", "members[].role"
    pub label: alloc::string::String,  // Mandatory non-empty AccessibleName (EI-08)
    pub helper: Option<alloc::string::String>,
    pub kind: FieldKind,
    pub default_value: FormValue,
    pub rules: alloc::vec::Vec<SyncRule>,
    pub async_check_id: Option<alloc::string::String>, // Resolved by FormController's registered async checker
}

/// Top-level form schema (single source of truth for UI, validation, AX, and MCP).
#[derive(Clone, Debug)]
pub struct FormSchema {
    pub id: alloc::string::String,
    pub title: Option<alloc::string::String>,
    pub fields: alloc::vec::Vec<FieldSchema>,
    /// Cross-field invariants evaluated against the full root `FormValue::Object`.
    pub cross_rules: alloc::vec::Vec<CrossFieldRule>,
    /// Submit intent (`ActionIntent::Destructive` enforces EI-07 confirmation & blocks Enter/Space).
    pub submit_intent: forma_kernel::ActionIntent,
    pub submit_label: alloc::string::String,
    pub require_confirm_phrase: Option<alloc::string::String>, // Optional EI-07 typed confirmation
}

#[derive(Clone, Debug)]
pub struct CrossFieldRule {
    pub code: &'static str,
    pub target_path: alloc::string::String, // Field path where error attaches for AX & inline display
    pub message: alloc::string::String,
    pub check: alloc::sync::Arc<dyn Fn(&alloc::collections::BTreeMap<alloc::string::String, FormValue>) -> bool + Send + Sync>,
}

/// Deterministic JSON Schema (Draft 2020-12 subset) exporter for CommandRegistry / MCP `@action`.
pub fn export_json_schema(schema: &FormSchema) -> String;
```

**Design note (ADR-017 / zero extra deps):** `TextFormat` uses pure linear Rust validators (no `regex` crate). `export_json_schema` produces canonical key-sorted JSON (`BTreeMap` order) with zero `serde_json` dependency in `forma-design`, directly feeding `AgentToolSpec.input_schema` and `SPEC-V2-03`'s `CommandRegistry`.

#### 3.1.2 Headless `FormController` & `FieldBinding<T>` (`forma-rust-dsl`, L3)

```rust
// crates/forma-rust-dsl/src/form.rs

/// Validation outcome for a single field path.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FieldValidation {
    Valid,
    Pending, // Async check in flight via ComputePool (sets AxStates::BUSY)
    Invalid { code: String, message: String },
}

/// Snapshot of form lifecycle flags (owned, zero borrowed lifetimes).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FormMeta {
    pub dirty: bool,
    pub touched: bool,
    pub pristine: bool, // !dirty && !touched
    pub valid: bool,
    pub validating: bool, // true while any async field check is pending
    pub submitting: bool,
    pub submit_allowed: bool, // valid && !validating && !submitting && (!destructive || confirmed)
    pub confirmed_destructive: bool,
}

/// Owned typed handle returned by `FormController::field` for 100% custom layouts.
#[derive(Clone, Debug)]
pub struct FieldBinding {
    pub path: String,
    pub label: String,
    pub helper: Option<String>,
    pub required: bool,
    pub value: FormValue,
    pub dirty: bool,
    pub touched: bool,
    pub validation: FieldValidation,
}

impl FieldBinding {
    /// Error text suitable for `FormField::error(...)` and AX `error_message` linking.
    #[must_use]
    pub fn error_text(&self) -> Option<String>;

    /// Computed `AxStates` bits (`REQUIRED`, `INVALID`, `BUSY`) synced onto the input node.
    #[must_use]
    pub fn ax_states(&self) -> AxStates;
}

/// Async validator callback executed on Wave 10 `ComputePool` worker threads (pure Send).
pub type AsyncFieldValidator = Arc<
    dyn Fn(&FormValue, &BTreeMap<String, FormValue>, &CancellationToken) -> Option<String>
        + Send
        + Sync,
>;

/// Headless controller owning schema, values, dirty/touched/pristine, sync+async validation,
/// submit gating, and EI-07 destructive submit protection.
pub struct FormController { /* internal Signals (ADR-013 Clone non-Copy) + ComputeBridge */ }

impl FormController {
    #[must_use]
    pub fn new(schema: FormSchema) -> Result<Self, FormaError>;

    /// Attach a pure async validator executed on `ComputePool` worker threads.
    pub fn register_async_validator(
        &mut self,
        check_id: impl Into<String>,
        validator: AsyncFieldValidator,
    );

    /// Read current field binding (owned snapshot; safe in reactive views & custom layouts).
    #[must_use]
    pub fn field(&self, path: &str) -> Result<FieldBinding, FormaError>;

    /// Read form-wide lifecycle metadata.
    #[must_use]
    pub fn meta(&self) -> FormMeta;

    /// Update field value, mark dirty, run sync rules immediately, schedule async check if present.
    /// Rejects writes during P3–P7 frame phases (`FormaError::InvalidOperation`).
    pub fn set_value(
        &mut self,
        path: &str,
        value: FormValue,
        pool: Option<&ComputePool>,
    ) -> Result<(), FormaError>;

    /// Mark field touched (typically on blur) and run deferred rules.
    pub fn mark_touched(&mut self, path: &str) -> Result<(), FormaError>;

    /// Array helpers for `FieldKind::Array`.
    pub fn push_array_item(&mut self, path: &str) -> Result<(), FormaError>;
    pub fn remove_array_item(&mut self, path: &str, index: usize) -> Result<(), FormaError>;

    /// Drain completed async checks on UI thread in P0/P1 via `ComputeBridge::drain_budgeted`.
    /// Stale epochs are dropped automatically; never blocks the frame loop.
    pub fn poll_async(&mut self, budget_ns: u64) -> CommitReport;

    /// Validate all fields synchronously and return the submitted object if allowed.
    /// For `ActionIntent::Destructive`, rejects unless explicit human confirmation is set (EI-07)
    /// and `require_confirm_phrase` (if configured) matches exactly.
    pub fn try_submit(&mut self, source: InputSource) -> Result<BTreeMap<String, FormValue>, FormaError>;

    /// Explicit human confirmation toggle for EI-07 destructive forms.
    pub fn set_destructive_confirmed(&mut self, confirmed: bool, source: InputSource) -> Result<(), FormaError>;

    /// Reset all values to schema defaults and clear dirty/touched/error flags; advances async epoch.
    pub fn reset(&mut self);

    /// Export deterministic JSON Schema for `CommandRegistry` / MCP `@action`.
    #[must_use]
    pub fn json_schema(&self) -> String;

    /// Bind this form as a validated `Command` / MCP tool payload parser.
    pub fn validate_payload(&self, payload: &PayloadValue) -> Result<BTreeMap<String, FormValue>, FormaError>;
}
```

#### 3.1.3 Zero-Boilerplate `AutoForm` (`forma-rust-dsl`, L3)

```rust
// crates/forma-rust-dsl/src/widgets/auto_form.rs

pub struct AutoForm {
    controller: FormController,
    /// Optional custom field renderer overrides keyed by field path (L2/L3 partial takeover).
    overrides: BTreeMap<String, Arc<dyn Fn(&FieldBinding) -> View + Send + Sync>>,
    /// Layout gap in dp (default 12.0).
    gap: f32,
}

impl AutoForm {
    #[must_use]
    pub fn new(controller: FormController) -> Self;
    #[must_use]
    pub fn override_field(
        mut self,
        path: impl Into<String>,
        render: impl Fn(&FieldBinding) -> View + Send + Sync + 'static,
    ) -> Self;
    #[must_use]
    pub fn gap(mut self, gap: f32) -> Self;
    /// Renders Tier-2 inputs wrapped in `FormField`, sets `AxStates::{REQUIRED, INVALID, BUSY}`,
    /// wires `AxRelation::ErrorMessage` between input NodeId and error Text NodeId, and attaches
    /// submit button respecting `ActionIntent` (EI-07: destructive disables Enter/Space submit).
    #[must_use]
    pub fn to_element(&self) -> Element;
}
```

#### 3.1.4 AX Error-Message Linking (`forma-kernel/src/accesskit.rs`, L0)

Add a minimal, zero-dep relation table on `AccessibilityTree` (~30 LOC):

```rust
/// Cross-node semantic relations (subset of WAI-ARIA / AccessKit relations).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum AxRelation {
    /// Target node describes this node (helper text, hint).
    DescribedBy,
    /// Target node holds the active validation error message (paired with `AxStates::INVALID`).
    ErrorMessage,
}

// Methods on AccessibilityTree:
pub fn set_relation(&mut self, node: NodeId, rel: AxRelation, target: Option<NodeId>) -> Result<(), FormaError>;
pub fn relation(&self, node: NodeId, rel: AxRelation) -> Option<NodeId>;
```

When `node` is removed, its incoming/outgoing relations are pruned atomically (matching existing `AccessibilityTree::remove` cleanup).

#### 3.1.5 End-to-End Example: One `FormSchema` → 4 Outputs (Rust & Forma-TS)

**Rust (`forma-rust-dsl`)**:

```rust
let schema = FormSchema {
    id: "delete_workspace".into(),
    title: Some("Delete Workspace".into()),
    fields: vec![
        FieldSchema {
            path: "slug".into(),
            label: "Workspace slug".into(),
            helper: Some("Lowercase letters, numbers, and hyphens".into()),
            kind: FieldKind::Text { multiline: false, secret: false, placeholder: Some("acme-prod".into()) },
            default_value: FormValue::Text(String::new()),
            rules: vec![SyncRule::Required, SyncRule::Format(TextFormat::Slug)],
            async_check_id: Some("slug_exists".into()),
        },
        FieldSchema {
            path: "tags".into(),
            label: "Audit tags".into(),
            helper: None,
            kind: FieldKind::Array {
                item: Box::new(FieldSchema::text("tag", "Tag")),
                min_items: Some(1),
                max_items: Some(5),
            },
            default_value: FormValue::List(vec![]),
            rules: vec![],
            async_check_id: None,
        },
        FieldSchema {
            path: "confirm_slug".into(),
            label: "Repeat slug to confirm".into(),
            helper: None,
            kind: FieldKind::Text { multiline: false, secret: false, placeholder: None },
            default_value: FormValue::Text(String::new()),
            rules: vec![
                SyncRule::Required,
                SyncRule::MatchesField { other: "slug".into(), message: "Must match workspace slug".into() },
            ],
            async_check_id: None,
        },
    ],
    cross_rules: vec![],
    submit_intent: ActionIntent::Destructive, // EI-07: blocks Enter/Space default submit
    submit_label: "Delete permanently".into(),
    require_confirm_phrase: Some("DELETE".into()),
};

let mut ctrl = FormController::new(schema)?;
ctrl.register_async_validator("slug_exists", Arc::new(|val, _, cancel| {
    if cancel.is_cancelled() { return None; }
    match val {
        FormValue::Text(s) if s == "missing" => Some("Workspace not found".into()),
        _ => None,
    }
}));

// Output 1: Zero-boilerplate AutoForm
let auto_view: View = AutoForm::new(ctrl.clone()).into();

// Output 2 & 4: Headless FormController driving a 100% custom layout
let slug = ctrl.field("slug")?;
let custom_view: View = Element::row(12.0)
    .push(
        FormField::new(slug.label.clone(), Input::new(&slug.label, slug.value.as_text()))
            .required(slug.required)
            .error(slug.error_text()),
    )
    .into();

// Output 3: Deterministic JSON Schema for CommandRegistry / MCP @action
let mcp_input_schema: String = ctrl.json_schema();
```

**Forma-TS (`forma-runtime-ts`)**:

```ts
const deleteSchema = FormaTS.formSchema({
  id: "delete_workspace",
  submitIntent: "destructive", // EI-07
  submitLabel: "Delete permanently",
  fields: {
    slug: FormaTS.field.text({ label: "Workspace slug", required: true, format: "slug", asyncCheck: "slug_exists" }),
    confirmSlug: FormaTS.field.text({ label: "Repeat slug to confirm", required: true, matches: "slug" }),
  },
});

const form = FormaTS.useForm(deleteSchema, {
  asyncValidators: {
    slug_exists: async (val, _all, signal) => (val === "missing" ? "Workspace not found" : null),
  },
});

// AutoForm OR custom layout OR MCP JSON Schema from the exact same definition:
const view = FormaTS.AutoForm({ form });
const jsonSchema = form.jsonSchema();
```

---

### 3.2 Declarative Motion & Composable Gesture Algebra

#### 3.2.1 Canonical Spring Types (`forma-kernel`, L0, `no_std`) & Presets (`forma-design`, L2)

Move the pure data definitions (~45 LOC) into `forma-kernel/src/extension.rs`, deleting the 1-field stub and `forma_runtime::motion::Spring`:

```rust
// crates/forma-kernel/src/extension.rs (replaces stub MotionPhysicsTable)

/// Spring parameters (mass m = 1, stored as milli-ratio for `Eq + Hash + const`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct SpringSpec {
    pub damping_milli: u16, // 840 = ζ 0.84; effects MUST satisfy >= 1000 (EI-05)
    pub stiffness: u16,     // k (ω₀ = √k)
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Springs {
    pub fast: SpringSpec,
    pub default: SpringSpec,
    pub slow: SpringSpec,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct MotionPhysicsTable {
    pub spatial: Springs, // Position/size/scale/rotation/radii (may overshoot)
    pub effects: Springs, // Color/opacity/shadow (MUST be critically damped ζ >= 1.0)
}
```

`forma_design::motion` re-exports these types and retains `sample()`, `duration_ms()`, `validate()`, `effective()`, and the 4 DLP presets (`liquid_glass`, `material3_expressive`, `fluent`, `web`).

#### 3.2.2 Declarative Transition Specs (`forma-runtime/src/motion.rs`, L3)

```rust
/// Speed tier selector into the active DLP's `MotionPhysicsTable`.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum SpringTier { Fast, #[default] Default, Slow }

/// Semantic transition descriptor covering enter, exit, layout move, and shared-element morph.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TransitionSpec {
    pub spatial: SpringTier,
    pub effects: SpringTier,
    pub offset_dp: (f32, f32),     // Initial/exit spatial offset
    pub scale_from: f32,           // 1.0 = no scale
    pub fade: bool,                // Include opacity crossfade
    pub shared_key: Option<u64>,   // FNV-1a key hash for SharedElement morph (no borrowed &'a str)
}

impl TransitionSpec {
    /// Preset: subtle vertical rise + fade (replaces hardcoded EnterFade default).
    pub const fn fade_rise() -> Self;
    /// Preset: sheet/drawer slide along edge vector.
    pub const fn slide_in(dx: f32, dy: f32) -> Self;
    /// Preset: dialog pop (scale 0.96 -> 1.0 + fade).
    pub const fn pop() -> Self;
    /// Preset: opacity-only crossfade (safe baseline).
    pub const fn crossfade() -> Self;
    /// Preset: zero-duration instant snap.
    pub const fn instant() -> Self;
}

/// Mount/unmount presence lifecycle transition.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PresenceTransition {
    pub enter: TransitionSpec,
    pub exit: TransitionSpec,
}

/// Layout geometry change transition (FLIP-style delta spring on rect origin & size).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct LayoutTransition {
    pub tier: SpringTier,
    pub animate_position: bool,
    pub animate_size: bool,
}

/// Shared-element key registered on source & destination nodes (owned hash + optional debug label).
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct SharedElementKey {
    pub id: u64,
    pub label: String,
}
```

**Unbypassable `EI-05` `reduced_motion` Policy** (enforced centrally in `TransitionRuntime::resolve`):
- When `adaptive_env.reduced_motion == true`:
  - All spatial axes (`offset_dp`, `scale_from`, `LayoutTransition` position/size, `SharedElementKey` geometric morph) **collapse immediately to target (`None` / instant snap)**.
  - Opacity/effect axes **never overshoot** and degrade to `physics.effects.fast` (critically damped `ζ >= 1.0`), preserving state-change clarity without vestibular triggers.
  - Scroll inertia is cleared immediately.
- **Interruptibility**: Every active `SpringSolver` preserves position and velocity on `retarget()`.
- **Determinism**: `TransitionRuntime::step(dt_seconds)` clamps `dt <= MAX_STEP_SECONDS (0.05)` and advances strictly on `VirtualClock` ticks. Existing `forma-ax` `advance_clock({ until: "springs_settled" })` automatically waits for enter, exit, layout move, shared-element morph, and scroll inertia to settle (within its existing frame cap).

#### 3.2.3 Composable Gesture Algebra (`forma-runtime/src/input.rs`, L3)

Constants promoted out of `engine.rs:2946`:

```rust
/// Pointer-precision drag activation thresholds (dp; matches existing engine.rs:2946).
pub const DRAG_THRESHOLD_FINE_DP: f32 = 4.0;
pub const DRAG_THRESHOLD_COARSE_DP: f32 = 8.0;
/// Default gesture timing constants (ns; evaluated on `VirtualClock`).
pub const DOUBLE_TAP_WINDOW_NS: u64 = 300_000_000;
pub const LONG_PRESS_DURATION_NS: u64 = 500_000_000;
pub const EDGE_SWIPE_ZONE_DP: f32 = 24.0;
```

Algebraic recognizer model:

```rust
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum Edge { Leading, Trailing, Top, Bottom }

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum GestureAxis { Horizontal, Vertical, Free }

/// Atomic gesture recognizers.
#[derive(Clone, Debug, PartialEq)]
pub enum Gesture {
    Tap,
    DoubleTap { max_gap_ns: u64 },
    LongPress { min_duration_ns: u64 },
    Drag { axis: GestureAxis, threshold_dp: Option<f32> }, // None => PointerPrecision default (4.0 / 8.0)
    Pan { min_pointers: u8 },
    Pinch { min_scale_delta: f32 },
    EdgeSwipe { edge: Edge, zone_dp: f32 },
    /// Algebraic combinators (zero trait-object sprawl).
    Combinator(GestureCombinator),
}

#[derive(Clone, Debug, PartialEq)]
pub enum GestureCombinator {
    /// First recognizer to win (`Recognized` / `Began`) cancels siblings in the arena.
    Exclusive(Vec<Gesture>),
    /// All matching recognizers receive pointer updates concurrently without cancelling each other.
    Simultaneous(Vec<Gesture>),
    /// Stage `i+1` only activates after stage `i` completes (`Recognized` / `Ended`).
    Sequence(Vec<Gesture>),
}

/// Standardized recognizer lifecycle.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum GesturePhase { Possible, Began, Changed, Ended, Cancelled, Failed }

/// Concrete outcome emitted to the event bus / node action handler.
#[derive(Clone, Debug, PartialEq)]
pub enum GestureOutcome {
    Tap { target: NodeId, at: Point<f32> },
    DoubleTap { target: NodeId, at: Point<f32> },
    LongPress { target: NodeId, at: Point<f32> },
    Drag { target: NodeId, phase: GesturePhase, start: Point<f32>, current: Point<f32>, delta: Point<f32> },
    Pan { target: NodeId, phase: GesturePhase, translation: Point<f32> },
    Pinch { target: NodeId, phase: GesturePhase, scale: f32, center: Point<f32> },
    EdgeSwipe { target: NodeId, edge: Edge, phase: GesturePhase, progress: f32 },
}

/// Mandatory keyboard/AX fallback binding for every non-trivial gesture (EI-08).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GestureA11yFallback {
    pub action_name: String,        // Exposed in AccessKit & MCP semantic tree
    pub shortcut_hint: Option<String>, // e.g. "Enter", "Ctrl+Plus", "Shift+F10"
}

/// Gesture binding attached to a node.
#[derive(Clone, Debug, PartialEq)]
pub struct GestureBinding {
    pub gesture: Gesture,
    pub fallback: Option<GestureA11yFallback>, // Core interactions MUST provide Some(...) (EI-08)
}
```

**Arena & Conflict Resolution Rules (`GestureArena` inside `InputRouter`)**:
1. On `PointerDown`, collect all registered `GestureBinding`s along the hit-test bubble path (`target → root`).
2. `Exclusive`: the first branch to transition from `Possible` → `Began`/`Ended` wins; all sibling branches receive `Cancelled`. Ties resolve by **innermost node first**, then **declaration order**.
3. `Simultaneous`: branches evolve independently; none cancels another.
4. `Sequence`: branch `i` must reach `Ended` before branch `i+1` moves to `Possible`; failure of branch `i` fails the entire sequence.
5. **Drag/Click arbitration** (preserving existing `engine.rs:3025`): `PointerUp` synthesizes `Click` only if no `Drag`/`Pan`/`EdgeSwipe`/`LongPress` won the arena during that pointer sequence.
6. **Multi-pointer compatibility**: `PointerEvent` in `forma-kernel/src/events.rs` gains optional `pointer_id: u32` (default `0`). `Pinch` / 2-finger `Pan` activate only when `active_pointers.len() >= 2`; single-pointer environments gracefully stay `Possible`/`Failed` while the `EI-08` keyboard/AX fallback stays fully operable.
7. **`EI-08` No-Gesture-Only / No-Hover-Only Enforcement**: `forma-audit` / `audit_ergonomics` flags any `DoubleTap`, `LongPress`, `Drag`, `Pinch`, `Pan`, or `EdgeSwipe` binding where `fallback.is_none()` on a node whose `Role::is_interactive()` or carries an app action. Hover-only core actions are likewise forbidden.

**Gesture Combinator Example (Rust & Forma-TS)**:

```rust
// Long-press to arm reorder, then drag along vertical axis; OR double-tap to inspect;
// pinch can run simultaneously on canvas. Keyboard/AX fallback guaranteed (EI-08).
let card_gesture = GestureBinding {
    gesture: Gesture::Combinator(GestureCombinator::Exclusive(vec![
        Gesture::Combinator(GestureCombinator::Sequence(vec![
            Gesture::LongPress { min_duration_ns: LONG_PRESS_DURATION_NS },
            Gesture::Drag { axis: GestureAxis::Vertical, threshold_dp: None }, // 4dp Fine / 8dp Coarse
        ])),
        Gesture::DoubleTap { max_gap_ns: DOUBLE_TAP_WINDOW_NS },
    ])),
    fallback: Some(GestureA11yFallback {
        action_name: "card:reorder_or_open".into(),
        shortcut_hint: Some("Alt+Up/Down or Enter".into()),
    }),
};
```

```ts
const cardGesture = FormaTS.gesture.exclusive(
  FormaTS.gesture.sequence(
    FormaTS.gesture.longPress({ ms: 500 }),
    FormaTS.gesture.drag({ axis: "vertical" }),
  ),
  FormaTS.gesture.doubleTap({ ms: 300 }),
).withFallback({ action: "card:reorder_or_open", shortcut: "Alt+Up/Down or Enter" });
```

---

### 3.3 Formal 5-Level Escape Hatch Ladder (L1 → L5)

Every escape hatch smoothly trades convenience for control **without** requiring a rewrite or abandoning the frame loop.

| Level | Name | Primary APIs & Modules | Typical Use Case |
| --- | --- | --- | --- |
| **L1** | **Default** | `AppScaffold`, uncontrolled Tier-2 widgets, `Command`, `forma add` recipes, `AutoForm` | Standard apps, CRUD screens, AI-generated UI |
| **L2** | **Style / Slot / Modifier / Environment** | `BrandOverlay` (DTCG 2025.10), `Modifier` chain, named `Slot`, `PartId` overrides, scoped `Environment` | Brand theming, layout tweaks, custom headers/footers |
| **L3** | **Headless Behavior Takeover** | 17 FSMs in `forma-design::state`, `FormController` + `FieldBinding`, controlled `Binding<T>`, custom `Element` tree | Custom visual layouts preserving exact FSM/validation/AX semantics |
| **L4** | **Vector / Custom Paint / Custom Layout** | `CustomPaint` (`Static` / `Dynamic`), `SceneItem` (future `GlyphRun` + zero-copy image handle), `SpringSpec` / `TransitionSpec`, `Gesture` combinators, `CustomLayout` | Charts, canvases, custom gauges, bespoke gesture widgets, specialized layout containers |
| **L5** | **Engine / Backend / Shell Extension** | `DesignLanguagePack`, `StylePackage`, `RenderBackend`, `OsShellBridge` (compile-time Rust traits; **no dynamic plugin VM, no `ExtensionRegistry`**) | New OS shell, custom embedded GPU/CPU rasterizer, full custom design language |

#### 3.3.1 L4 `CustomPaint` Contract (Forward-Compatible with `GlyphRun` & Zero-Copy Images)

```rust
// crates/forma-runtime/src/paint.rs (re-exported via forma-rust-dsl)

/// L4 vector/custom paint payload.
/// `Static` keeps zero-alloc overhead for icon polygons (e.g., Rating stars).
/// `Dynamic` receives the final resolved node `Rect` and `ResolvedTokenSet` at P5 record time.
#[derive(Clone)]
pub enum CustomPaint {
    Static(Vec<SceneItem>),
    Dynamic(Arc<dyn Fn(Rect, &ResolvedTokenSet) -> Vec<SceneItem> + Send + Sync>),
}
```

**Forward Compatibility with ADR-020 / ADR-022**:
- `CustomPaint` emits `Vec<SceneItem>`, which is the single closed render IR consumed by `CpuBackend`, `GpuBackend`, and `embedded` strip rasterizer.
- When `SceneItem::GlyphRun { .. }` and handle-based zero-copy `SceneItem::ImageRef(ImageHandle)` are added in the render performance wave, L4 `CustomPaint` implementations automatically gain them **with zero signature break**.
- In `Dynamic` callbacks, coordinates are **node-local** (`0..rect.width`, `0..rect.height`), translated by `(rect.x, rect.y)` and clipped by the ancestor `clip_rect` during P5 recording (`engine.rs:2548`).

**L4 `CustomPaint` Example**:

```rust
let sparkline = Element::new(Role::Image, "CPU load last 60s")
    .height(48.0)
    .fill_width()
    .custom_paint(CustomPaint::Dynamic(Arc::new(move |rect, tokens| {
        let mut path = Path::new();
        let step_x = if samples.len() > 1 {
            rect.width / (samples.len() - 1) as f32
        } else {
            rect.width
        };
        for (i, &v) in samples.iter().enumerate() {
            let x = i as f32 * step_x;
            let y = rect.height * (1.0 - v.clamp(0.0, 1.0));
            if i == 0 { path.move_to(x, y); } else { path.line_to(x, y); }
        }
        vec![
            SceneItem::RoundedRect {
                rect: Rect { x: 0.0, y: 0.0, width: rect.width, height: rect.height },
                radii: [6.0; 4],
                fill: Paint::Solid(tokens.get(ColorRole::Surface)),
                border: Some(Stroke { width: 1.0, color: tokens.get(ColorRole::Border) }),
                clip: None,
            },
            SceneItem::Path { path, rgba: tokens.get(ColorRole::Accent), clip: None },
        ]
    })));
```

#### 3.3.2 L4 `CustomLayout` Contract (P3-Safe, Reusing `forma-layout`)

```rust
// crates/forma-layout/src/custom.rs (L1: depends only on forma-kernel + taffy)

/// Child placement emitted by a custom container layout algorithm.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ChildPlacement {
    pub index: usize,
    pub rect: Rect,
}

/// Pure, read-only L4 layout contract (NO Signal writes, NO node add/remove during P3).
pub trait CustomLayout: Send + Sync {
    /// Compute intrinsic size for a leaf or container given parent constraints.
    fn measure(
        &self,
        available: Size<AvailableSpace>,
        child_count: usize,
    ) -> Size<f32>;

    /// Arrange children inside the assigned box (called only for containers).
    fn arrange(
        &self,
        bounds: Size<f32>,
        child_sizes: &[Size<f32>],
    ) -> Vec<ChildPlacement>;
}
```

**P3 Invariant Guard**: `CustomLayout` takes only immutable geometry slices and returns owned `Size<f32>` / `Vec<ChildPlacement>`. It has zero reference to `Signal`, `NodeArena`, or `FrameEngine`, making P3 mutation structurally impossible. Any `NaN`/infinite output is clamped to `0.0` and reported in frame diagnostics; layout oscillation remains bounded by `MAX_LAYOUT_PASSES = 4` and `LAYOUT_HYSTERESIS_DP = 4.0`.

#### 3.3.3 Exact `EI-01..EI-08` Enforcement Matrix Across L1–L5

Legend:
- **AUTO**: Enforced automatically by kernel/design/runtime at compile or frame time (unbypassable).
- **AUDIT**: Cannot be structurally guaranteed inside opaque user code/pixels; verified via `forma audit` / MCP `audit_ergonomics` + emits structured warning/error (`EXIT_GATE = 1`).
- **GATE**: Requires explicit trait contract / validation call; rejected if contract violated.

| Invariant | L1 Default | L2 Style/Slot/Mod/Env | L3 Headless Takeover | L4 CustomPaint / CustomLayout / Gesture | L5 Backend / DLP / Shell Trait |
| --- | --- | --- | --- | --- | --- |
| **EI-01** Hit target (`Coarse ≥ 48dp`, `Fine ≥ 24px`) | **AUTO** (`enforce_hit_target` + HitSlop) | **AUTO** (modifier cannot shrink HitSlop floor) | **AUTO** (interactive `Role` still gets HitSlop) | **AUTO** for node HitSlop; **AUDIT** for internal drawn sub-targets inside a single canvas | **GATE** (`PointerPrecision::min_hit_px()` immutable kernel constant) |
| **EI-02** Contrast (`APCA \|Lc\| ≥ 75`, `ForcedColors` zero-alpha) | **AUTO** (`resolve_with_brand` + `enforce_apca_body_contrast`) | **AUTO** (`BrandOverlay` re-validated through `resolve_with_brand`) | **AUTO** for token colors; **AUDIT** for hardcoded raw RGBA literals | **AUDIT** (pixel readback via `CpuBackend` / `sample_luminance_stats` checks contrast) | **GATE** (`StylePackage` output passed through `resolve_with_brand`; `RenderBackend::sample_luminance_stats`) |
| **EI-03** Reflow / line length / `text_scale` 200–300% | **AUTO** (`ContentClamp`, flexible height) | **AUTO** (scoped `Environment` inherits `text_scale`) | **AUDIT** (custom `Element` tree checked for clipping/overflow under 200% matrix) | **AUDIT** (`CustomLayout` re-run at `text_scale = 2.0/3.0`; `CustomPaint` checked for hard-clipped text) | **GATE** (`AdaptiveEnvironment::validate` rejects out-of-range `text_scale`) |
| **EI-04** Focus visibility, trap, restoration, keyboard nav | **AUTO** (`FocusRingSpec`, `focus_step`, overlay trap/restore) | **AUTO** (`BrandAdaptive` locks host focus ring style) | **AUTO** if using `Role` + `AxStates`; **AUDIT** for custom roving tabindex | **AUDIT** (`CustomPaint` must not obscure ring; `Gesture` requires focusable target) | **GATE** (`OsShellBridge::update_ime_caret_rect` & AccessKit sync) |
| **EI-05** Motion safety (`effects ζ ≥ 1.0`, `reduced_motion`, `< 3 Hz`) | **AUTO** (`TransitionRuntime` + `SpringSpec`) | **AUTO** (inherits resolved DLP `MotionPhysicsTable`) | **AUTO** (all FSM transitions go through `TransitionRuntime`) | **AUTO** for `TransitionSpec`; **AUDIT** for manual frame-by-frame flicker inside `CustomPaint` | **GATE** (`MotionPhysicsTable::validate()` rejects `effects damping_milli < 1000`) |
| **EI-06** Concentric radii & SafeArea insets | **AUTO** (`AppScaffold` + concentric corner solver) | **AUTO** (`CornerRadii::min_border_safe` in HC) | **AUTO** when nested inside `AppScaffold`; **AUDIT** for manual offsets | **AUDIT** (`CustomLayout` placements verified against `SafeInsets` / `HingeRect`) | **GATE** (`OsShellBridge` supplies `SafeInsets` / `HingeRect`) |
| **EI-07** Destructive isolation & HITL | **AUTO** (`AutoForm` + `ActionIntent::Destructive` blocks Enter/Space) | **AUTO** (style/slot cannot strip `ActionIntent`) | **AUTO** (`FormController::try_submit` + kernel P0 block) | **AUTO** on node action dispatch; **AUDIT** if `CustomPaint` fakes a safe primary button style | **GATE** (`require_hitl_approval` + private `HitlApprovalProof`) |
| **EI-08** Semantic parity, zero hover/gesture-only | **AUTO** (`FormSchema` non-empty `label`, `AxRelation::ErrorMessage`) | **AUTO** (`Slot`/`PartId` keep `Role` + `AccessibleName`) | **AUTO** (P2 rejects empty `AccessibleName` on interactive roles) | **AUDIT** (requires `GestureA11yFallback` on non-trivial gestures; `CustomPaint` requires `Role` + non-empty name) | **GATE** (no dynamic plugin VM; AccessKit + MCP share single `AccessibilityTree`) |

**Anti-Footgun Guardrails**:
1. L4 `CustomPaint::Dynamic` **MUST** receive `&ResolvedTokenSet` so developers naturally pull semantic colors instead of hardcoded RGBA literals.
2. L4 `CustomLayout` **MUST NOT** hold `FrameEngine` or `Signal` handles (compile-time P3 safety).
3. L5 traits **MUST NOT** introduce a global runtime `ExtensionRegistry` or dynamic scripting/plugin VM; alternate backends/DLPs are injected explicitly at host assembly time.
4. Any `AUDIT`-level violation in `forma test --matrix-dlp` / `forma audit` exits with code `1` (`EXIT_GATE`), matching `crates/forma-cli/src/lib.rs`.

---

## 4. Normative Requirements (RFC 2119)

- **SPEC-V2-04-R1 (Single-Source Form Schema)**: `FormSchema` in `forma-design` **MUST** remain `no_std + alloc` with zero external dependencies and **MUST** deterministically produce: (1) `AutoForm` rendering, (2) validation/lifecycle state, (3) JSON Schema export, and (4) `FormController` headless bindings without proc-macro requirements.
- **SPEC-V2-04-R2 (AX Error Linking)**: Whenever a form field is in `FieldValidation::Invalid`, `AutoForm` and `FormField` **MUST** set `AxStates::INVALID` on the input node and link it to its error message node via `AxRelation::ErrorMessage`. While an async check is in flight, `AxStates::BUSY` **MUST** be set.
- **SPEC-V2-04-R3 (UI/Compute Async Validation)**: Async field validators **MUST** execute on `ComputePool` worker threads with a `CancellationToken` and monotonic `epoch`. Results **MUST** be committed strictly on the UI thread in P0/P1 via `ComputeBridge::drain_budgeted`; stale-epoch results **MUST** be dropped silently.
- **SPEC-V2-04-R4 (EI-07 Destructive Form Submit)**: A `FormSchema` with `submit_intent == ActionIntent::Destructive` **MUST NOT** submit via default `Enter`/`Space` keys, **MUST** require explicit human confirmation (`InputSource::Human`), and **MUST** verify `require_confirm_phrase` verbatim when configured.
- **SPEC-V2-04-R5 (Canonical JSON Schema Export)**: `export_json_schema(&FormSchema)` **MUST** emit byte-identical output across platforms and runs (sorted `BTreeMap` keys), faithfully encoding `required`, `minLength`/`maxLength`, `minimum`/`maximum`, `enum`, nested `object`, and `array` constraints for `CommandRegistry` / MCP `@action`.
- **SPEC-V2-04-R6 (Single Spring Representation)**: `forma-kernel` **MUST** be the sole owner of `SpringSpec`, `Springs`, and `MotionPhysicsTable`; the 1-field kernel stub and `forma_runtime::motion::Spring` **MUST** be removed.
- **SPEC-V2-04-R7 (EI-05 Critical Damping & Reduced Motion)**: `MotionPhysicsTable::validate()` **MUST** reject any `effects` spring with `damping_milli < 1000`. Under `reduced_motion == true`, `TransitionRuntime` **MUST** collapse all spatial axes (position, scale, shared-element morph, scroll inertia) to instant completion while fading effects via `effects.fast`.
- **SPEC-V2-04-R8 (VirtualClock Motion Determinism)**: `TransitionRuntime::step(dt)` **MUST** clamp `dt <= MAX_STEP_SECONDS (0.05)` and advance solely on `VirtualClock`; `forma-ax` `advance_clock({ until: "springs_settled" })` **MUST** terminate with all enter, exit, layout, shared-element, and scroll-inertia animations settled (or report `capped: true` at the frame limit).
- **SPEC-V2-04-R9 (Gesture Algebra & Arena)**: `InputRouter` **MUST** arbitrate `Tap`, `DoubleTap`, `LongPress`, `Drag`, `Pinch`, `Pan`, and `EdgeSwipe` combined via `Exclusive`, `Simultaneous`, and `Sequence` using `DRAG_THRESHOLD_FINE_DP = 4.0` and `DRAG_THRESHOLD_COARSE_DP = 8.0`. A winning continuous gesture **MUST** suppress synthetic `Click` on `PointerUp`.
- **SPEC-V2-04-R10 (EI-08 Gesture & Hover Fallback)**: Every core interaction using `DoubleTap`, `LongPress`, `Drag`, `Pinch`, `Pan`, or `EdgeSwipe` **MUST** declare a `GestureA11yFallback` exposing a reachable keyboard/AX action. Hover-only core interactions **MUST NOT** pass `forma audit`.
- **SPEC-V2-04-R11 (No Hardcoded Form Theme)**: Tier-2 form, picker, and advanced input widgets **MUST** resolve colors, borders, and focus rings from the scoped `Environment` / `ResolvedBrand`, never directly calling `DefaultPack.tokens()`.
- **SPEC-V2-04-R12 (Flat Rust API & No Panics)**: All public types/methods in this spec **MUST NOT** return borrowed lifetimes (`<'a>` iterators), **MUST NOT** use `unwrap`/`expect` in library code, **MUST** report failures via `forma_kernel::FormaError`, and **MUST** maintain `unsafe_code = deny`.
- **SPEC-V2-04-R13 (L4 `CustomPaint` & `CustomLayout` Safety)**: `CustomPaint::Dynamic` **MUST** execute in node-local coordinates and emit `SceneItem`s compatible with future `GlyphRun` and handle-based zero-copy images. `CustomLayout` **MUST** be pure and read-only (no `Signal` writes, no node add/remove during P3).
- **SPEC-V2-04-R14 (L5 No Dynamic Plugin VM)**: L5 extensibility **MUST** remain compile-time Rust traits (`DesignLanguagePack`, `StylePackage`, `RenderBackend`, `OsShellBridge`). Reviving `ExtensionRegistry` or embedding a dynamic plugin VM **MUST** be rejected per `ADR-018`.

---

## 5. Falsifiable Acceptance Criteria

| AC ID | Concrete Test Name | Input / Action | Expected Output |
| --- | --- | --- | --- |
| **AC1** | `form_schema_drives_auto_form_and_ax_error_link` | Build `FormSchema` with required email + invalid `"bad"`, mount `AutoForm`, sync semantics | Input node has `AxStates::REQUIRED \| AxStates::INVALID`; `ax.relation(input, AxRelation::ErrorMessage)` points to the `Text` node containing the error message. |
| **AC2** | `form_controller_custom_layout_shares_validation_state` | Same `FormSchema`, render custom `Element` via `controller.field("email")`, set `"ok@example.com"` | `meta().dirty == true`, `meta().valid == true`, `field.error_text().is_none()`, `ax_states()` lacks `INVALID`. |
| **AC3** | `form_schema_json_export_is_deterministic_and_complete` | Export `FormSchema` with nested object, array (`min_items=1`), number (`min=0, max=10`), `Format::Email` twice | Byte-identical JSON strings; contains `"type":"object"`, `"type":"array"`, `"minItems":1`, `"minimum":0`, `"maximum":10`, `"format":"email"`, `"required":[...]`. |
| **AC4** | `form_async_validator_drops_stale_epoch_and_sets_busy` | Register slow async validator on `ComputePool`; write `"a"` (epoch 1), immediately write `"b"` (epoch 2), deliver epoch 1 completion first, then epoch 2 | While pending, `AxStates::BUSY` is set; epoch 1 result is discarded (`report.dropped_stale == 1`); only epoch 2 result updates `FieldValidation`. |
| **AC5** | `form_destructive_submit_blocks_enter_and_requires_phrase` | `FormSchema` with `submit_intent = Destructive`, `require_confirm_phrase = Some("DELETE")`; dispatch `Key::Enter` and `try_submit(InputSource::Agent)` | Enter increments `blocked_actions` without submitting; Agent call returns `Err(FormaError::HitlApprovalRequired { .. })`; human confirmation with `"DELETE"` succeeds. |
| **AC6** | `form_widgets_respect_high_contrast_environment` | Mount `AutoForm` containing `NumberInput`, `Combobox`, `DatePicker`, `RangeSlider` under `ContrastMode::ForcedColors` | Zero hardcoded `DefaultPack` colors leak; borders `>= 2.0px`, body `\|APCA Lc\| >= 75.0`. |
| **AC7** | `transition_reduced_motion_snaps_spatial_and_fades_effects` | Start `TransitionSpec::slide_in(0.0, 24.0)` with `reduced_motion = true` | At `t = 0` after 1 tick, `offset_y == 0.0` (instant spatial snap), `scale == 1.0`, opacity advances on `effects.fast` without overshoot (`<= 1.0`). |
| **AC8** | `effects_spring_subcritical_damping_is_rejected` | Construct `MotionPhysicsTable` with `effects.default = SpringSpec::from_milli(950, 400)` | `validate()` returns `Err(FormaError::InvalidOperation { .. })`. |
| **AC9** | `virtual_clock_until_springs_settled_covers_all_transitions` | Trigger enter + layout move + shared-element morph + scroll fling; invoke `advance_clock({ until: "springs_settled" })` | Returns `capped: false`, `motion_active() == false`, all active solvers settled within tolerance. |
| **AC10** | `gesture_exclusive_long_press_drag_beats_double_tap_and_suppresses_click` | Attach `Exclusive([Sequence([LongPress(500ms), Drag]), DoubleTap(300ms)])`; advance `VirtualClock` 550ms while pointer held, move 10dp, release | `LongPress` + `Drag` emit `Began`/`Changed`/`Ended`; `DoubleTap` emits `Cancelled`; **zero** synthetic `Click` is dispatched on `PointerUp`. |
| **AC11** | `gesture_drag_thresholds_match_pointer_precision` | Move pointer `5.0dp` from down point under `Fine` vs `Coarse` | `Fine` (`4.0dp`) activates `Drag`; `Coarse` (`8.0dp`) remains `Possible` and still allows `Tap`/`Click` on release. |
| **AC12** | `gesture_without_fallback_fails_ei08_audit` | Bind `Gesture::Pinch` on an interactive node with `fallback: None`; run `audit_ergonomics` | Reports `EI-08` violation identifying the exact `NodeId` and exits with code `1` (`EXIT_GATE`) in `forma audit`. |
| **AC13** | `custom_paint_dynamic_receives_resolved_rect_and_tokens` | Mount `CustomPaint::Dynamic` node at `120×48` under light and dark `ColorScheme`; read back `CpuBackend` pixels | Emitted geometry scales to `120×48`; accent pixel matches dark theme token under dark mode and light theme token under light mode. |
| **AC14** | `custom_layout_rejects_nan_and_preserves_p3_invariants` | Return `Size { width: f32::NAN, height: 40.0 }` from `CustomLayout::measure` | Runtime clamps to finite `0.0`, records diagnostic, completes in `<= MAX_LAYOUT_PASSES (4)` with zero Signal writes. |

---

## 6. L0–L4 Layering & Dependency Verification Table

| Crate | Layer | Added / Modified Modules | Sibling Deps After Change | New External Deps | `unsafe` | `no_std` |
| --- | --- | --- | --- | --- | --- | --- |
| `forma-kernel` | L0 | `extension.rs` (canonical `SpringSpec`/`Springs`/`MotionPhysicsTable`), `events.rs` (optional `pointer_id: u32`), `accesskit.rs` (`AxRelation`) | None | 0 | deny | yes |
| `forma-layout` | L1 | `custom.rs` (`CustomLayout`, `ChildPlacement`) | `forma-kernel` only | 0 | deny | yes |
| `forma-text` | L1 | No change | `forma-kernel` only | 0 | deny | no |
| `forma-render` | L1 | No breaking change (consumes `SceneItem`; ready for future `GlyphRun` / `ImageRef`) | `forma-kernel` only | 0 | deny | optional |
| `forma-design` | L2 | `schema.rs` (`FormSchema`, `FieldSchema`, `FieldKind`, `SyncRule`, `export_json_schema`), `motion.rs` (re-export kernel types + keep presets/math) | `forma-kernel` only | 0 | deny | yes |
| `forma-runtime` | L3 | `motion.rs` (`TransitionSpec`, `PresenceTransition`, `LayoutTransition`, `SharedElementKey`, `TransitionRuntime`), `input.rs` (`Gesture`, `GestureCombinator`, `GestureArena`, `GestureA11yFallback`, thresholds) | `forma-kernel`, `forma-layout`, `forma-text` | 0 | deny | no |
| `forma-platform` | L3 | Forward `pointer_id` when multi-touch present (default `0`) | Unchanged | 0 | existing FFI only | no |
| `forma-rust-dsl` | L3 | `form.rs` (`FormController`, `FieldBinding`, `FormMeta`), `widgets/auto_form.rs` (`AutoForm`), `view.rs` (`CustomPaint`), remove hardcoded `DefaultPack.tokens()` in `forms.rs`/`input_advanced.rs`/`pickers.rs` | Unchanged | 0 | deny | no |
| `forma-runtime-ts` | L3 | JS/TS mirror (`FormaTS.formSchema`, `useForm`, `AutoForm`, `gesture`, `transition`, `customPaint`) | Unchanged | 0 | deny | no |
| `forma-ax` | L4 | Export `AxRelation::ErrorMessage`/`DescribedBy`; enforce `EI-08` gesture-fallback check in `audit_ergonomics`; `advance_clock` reuses `motion_active()` | Unchanged | 0 | deny | no |
| `forma-cli` | L4 | No new crate; `forma audit` surfaces `EI-08` gesture fallback & L4 `AUDIT` violations | Unchanged | 0 | deny | no |

---

## 7. Cross-Spec Interface Contracts

### 7.1 Exported by `SPEC-V2-04`

| Type / Function | Owning Crate | Consumers |
| --- | --- | --- |
| `SpringSpec`, `Springs`, `MotionPhysicsTable` | `forma-kernel` (L0) | `forma-design`, `forma-runtime`, `forma-rust-dsl`, `forma-runtime-ts`, `forma-ax` |
| `AxRelation` (`DescribedBy`, `ErrorMessage`) | `forma-kernel` (L0) | `forma-rust-dsl`, `forma-ax`, `forma-platform` (AccessKit export) |
| `CustomLayout`, `ChildPlacement` | `forma-layout` (L1) | `forma-runtime`, `forma-rust-dsl` |
| `FormValue`, `FieldKind`, `BoolWidgetStyle`, `SelectOption`, `SyncRule`, `TextFormat`, `FieldSchema`, `CrossFieldRule`, `FormSchema`, `export_json_schema` | `forma-design` (L2) | `forma-rust-dsl`, `forma-runtime-ts`, `forma-ax` (`CommandRegistry`/MCP schema) |
| `SpringTier`, `TransitionSpec`, `PresenceTransition`, `LayoutTransition`, `SharedElementKey`, `TransitionRuntime` | `forma-runtime` (L3) | `forma-rust-dsl`, `forma-runtime-ts`, `forma-ax` (`until="springs_settled"`) |
| `Gesture`, `GestureAxis`, `Edge`, `GestureCombinator`, `GesturePhase`, `GestureOutcome`, `GestureA11yFallback`, `GestureBinding`, `GestureArena`, `DRAG_THRESHOLD_FINE_DP`, `DRAG_THRESHOLD_COARSE_DP`, `DOUBLE_TAP_WINDOW_NS`, `LONG_PRESS_DURATION_NS`, `EDGE_SWIPE_ZONE_DP` | `forma-runtime` (L3) | `forma-rust-dsl`, `forma-runtime-ts`, `forma-ax` (`EI-08` audit) |
| `CustomPaint` (`Static` / `Dynamic`) | `forma-runtime` (L3, re-exported in `forma-rust-dsl` & mirrored in `forma-runtime-ts`) | `forma-rust-dsl`, `forma-runtime-ts` |
| `FieldValidation`, `FormMeta`, `FieldBinding`, `AsyncFieldValidator`, `FormController`, `AutoForm` | `forma-rust-dsl` (L3) | Application code, `forma-cli` recipes |
| L1–L5 Enforcement Matrix (`EI-01..08` × `AUTO`/`AUDIT`/`GATE`) | `SPEC-V2-04` §3.3.3 | `SPEC-V2-01`, `SPEC-V2-05` (`forma audit`) |

### 7.2 Consumed from Sibling Specs & Wave 10

| Type / Contract | Source | Usage in `SPEC-V2-04` |
| --- | --- | --- |
| `ComputePool`, `ComputeBridge<T>`, `TaskPriority`, `CancellationToken`, `CommitReport` | Wave 10 `ADR-023` (`forma-runtime/src/compute.rs`) | Off-thread async form validation, P0/P1 budgeted UI commit, stale-epoch drop |
| `EnvironmentScope`, `EnvKey<T>`, `CommandRegistry`, `Resource<T>`, `UnifiedHostLoop` | `SPEC-V2-01` | Scoped theme resolution, `@action` command projection, async validation/resource lifecycle |
| `Modifier`, `UiCommandV2`, `PaintLayer`, `ViewContext`, `SignalHandle<T>` | `SPEC-V2-02` | L2 orthogonal modifiers, zero-lifetime DSL, `PaintLayer` compatibility with `CustomPaint` |
| `Controllable<T>`, `Slot`, `PartId`, `CompoundWidget`, DTCG 2025.10 `BrandOverlay`, `IconRegistry` | `SPEC-V2-03` | L1/L2/L3 ladder, `AutoForm` Tier-2 widgets, theme replacement for hardcoded `DefaultPack.tokens()` |
| `VirtualClock`, `audit_ergonomics`, `advance_clock({ until: "springs_settled" })` | `SPEC-V2-05` / `forma-ax` | Deterministic gesture/motion timing & `AUDIT` matrix enforcement |

### 7.3 Resolved Cross-Spec Decisions (SSOT)

1. **`CommandRegistry` schema shape (`SPEC-V2-01`)**: **Resolved** — `export_json_schema` emits JSON Schema Draft 2020-12 subset with `x-forma-rule` annotations, consumed directly by `forma-kernel::CommandRegistry` and `forma-ax` MCP `@action` input validation.
2. **`CustomPaint` crate placement (`SPEC-V2-01` / `02`)**: **Resolved** — `CustomPaint::{Static, Dynamic}` lives in `forma-runtime` (L3) and is re-exported by `forma-rust-dsl` / mirrored by `forma-runtime-ts` to avoid duplicating the hook signature.
3. **Theme resolution in `mount()` vs `to_element()` (`SPEC-V2-02` / `03`)**: **Resolved** — widgets emit semantic roles and resolve concrete RGBA/metrics strictly during `mount()` / `UiCommandExecutorV2` / frame paint from `EnvironmentScope`, never threading `&ResolvedBrand` through every widget call.
4. **`Binding<T>` interop (`SPEC-V2-01` / `02`)**: **Resolved** — `FormController::field(path)` exposes both the owned `FieldBinding` snapshot and a reactive `SignalHandle<FormValue>` / `Binding<FormValue>` (`Clone`, non-`Copy`, zero `<'a>`) for two-way L3 custom form layouts.
5. **Render IR forward compatibility (`ADR-020` / `ADR-022`)**: Future `SceneItem::GlyphRun` and `ImageHandle` stay flat and `no_std`-compatible so L4 `CustomPaint` remains source-compatible.

---

## 8. Before / After LOC & Complexity Estimate

Measured baseline lines (`wc -l`) vs estimated v2 delta (production code, excluding new unit tests):

| Area / File | Before (LOC) | After (LOC est.) | Delta | Notes |
| --- | ---: | ---: | ---: | --- |
| `forma-kernel/src/extension.rs` (motion types) | ~12 | ~55 | +43 | Replaces 1-field stub with canonical `SpringSpec`/`Springs`/`MotionPhysicsTable` |
| `forma-kernel/src/accesskit.rs` (`AxRelation`) | 0 | ~40 | +40 | `DescribedBy` / `ErrorMessage` node-ID map + prune on remove |
| `forma-kernel/src/events.rs` (`pointer_id`) | 0 | ~15 | +15 | Optional `pointer_id: u32` default `0` for multi-pointer gestures |
| `forma-layout/src/custom.rs` (`CustomLayout`) | 0 | ~90 | +90 | Pure P3-safe `measure`/`arrange` trait + NaN clamping |
| `forma-design/src/schema.rs` (new) | 0 | ~360 | +360 | `FormSchema`, `FieldSchema`, `FieldKind`, `SyncRule`, `export_json_schema` |
| `forma-design/src/motion.rs` (deduped) | 308 | ~220 | -88 | Re-exports kernel structs, keeps presets/math/validation |
| `forma-runtime/src/motion.rs` | 314 | ~430 | +116 | Deletes duplicate `Spring` & `EnterFade`; adds `TransitionSpec`/`PresenceTransition`/`LayoutTransition`/`SharedElementKey`/`TransitionRuntime` |
| `forma-runtime/src/input.rs` | 307 | ~520 | +213 | Absorbs `DragSession`; adds `Gesture`/`GestureCombinator`/`GestureArena`/`GestureA11yFallback` |
| `forma-rust-dsl/src/form.rs` + `widgets/auto_form.rs` | 0 | ~440 | +440 | `FormController`, `FieldBinding`, `FormMeta`, `AutoForm` |
| `forma-rust-dsl/src/widgets/{forms,input_advanced,pickers}.rs` | 1,290 | ~1,140 | -150 | Drops hardcoded `DefaultPack.tokens()` blocks & redundant boilerplate |
| `forma-runtime-ts` (JS/TS mirrors) | 0 | ~180 | +180 | Thin bindings forwarding to Rust `FormController`/`GestureArena`/`TransitionRuntime` |
| `forma-ax` (`AxRelation` + `EI-08` gesture audit) | 0 | ~95 | +95 | Exports error links + flags missing `GestureA11yFallback` |
| **Total net delta** | **~2,231 (touched)** | **~3,585** | **~+1,354** | **Replaces manual per-app form glue (saves ~80–150 LOC/form), removes 3 duplicate/stub definitions, 0 new crates/deps/unsafe** |

*(Complexity wins: 1 schema replaces 4 manual artifacts per form; 1 canonical spring struct replaces 3 divergent definitions; 1 gesture arena replaces ad-hoc drag + click hacks; 0 proc-macros, 0 plugin VMs, 0 new dependencies.)*
