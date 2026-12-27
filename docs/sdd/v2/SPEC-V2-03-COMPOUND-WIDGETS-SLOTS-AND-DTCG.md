# SPEC-V2-03: Compound Widgets, Named Slots, Headless Control & W3C DTCG 2025.10

| Field | Value |
| --- | --- |
| **Status** | Draft (Architecture & API Specification — Implementation Pending) |
| **Date** | 2026-12-27 |
| **Baseline** | Worktree `dx-v2-redesign` (`HEAD` `00dd255`) + Main repo Wave 10 uncommitted context (`ADR-023`) |
| **Crate Ownership** | `forma-design` (L2, `no_std + alloc`, 0 ext deps), `forma-rust-dsl` (L3, `widgets/` + `view.rs`/`mount.rs` hooks) |
| **Layer Check** | Preserves `ADR-018` L0–L4 DAG & 11 core crates; zero new external dependencies; `unsafe_code = deny` |
| **Related ADRs** | `ADR-013` (Reactive handles), `ADR-017` (Code is a Liability), `ADR-018` (L0–L4 DAG), `ADR-019` (Unified multi-lang API), `ADR-021` (Tier-1 FSMs / Tier-2 widgets), `ADR-023` (Wave 10 responsive / incremental highlighter) |
| **Sibling Specs** | Consumes `SPEC-V2-01` (Reactive `Binding<T>`, `Owner`, `NodeStateStore`, `Environment`/`EnvKey`) & `SPEC-V2-02` (`Modifier`, `overlay_stack` portal mount, `DragSession` public API); Exports to `SPEC-V2-04` (Forma-TS / UniFFI parity schema) & `SPEC-V2-05` (CLI / Inspect / HMI-Twin dogfooding) |

---

## 1. Purpose & Design Thesis

FormaUI v1 already built a strong zero-dependency semantic foundation in `forma-design` (17 headless FSMs, 11+1 DLP packs, APCA Lc gate, W3C DTCG loader) and 60+ widgets across 25 files in `forma-rust-dsl/src/widgets/`. However, **widgets are currently flat, theme-frozen, stateless snapshots disconnected from the runtime primitives** that already exist in `forma-runtime`.

`SPEC-V2-03` executes a breaking v2 redesign around five principles:

1. **Zero Hardcoded Themes**: Eliminate every `DefaultPack.tokens()` call in `widgets/` (53 in `00dd255`, 54 in Wave 10 main) by resolving colors, borders, shadows, radii, and typography lazily at mount/paint time from `Environment`'s active `ResolvedBrand` (`ResolvedTokenSet` + `BrandOverlay`).
2. **Progressive Disclosure via `Controllable<T>`**: Every interactive widget works in **1 line** uncontrolled (auto-allocating its `forma-design::state` FSM in `NodeStateStore` keyed by `NodeId`/key) and transitions seamlessly to controlled mode via `.selected(binding)` / `.value(binding)` / `.open(binding)`.
3. **Compound Components + Named Slots + `PartId` Overrides**: Every Tier-2 widget offers L1 shorthand construction, L2 semantic named slots (`leading`, `trailing`, `header`, `footer`, `empty`, `item_renderer`, etc.) and per-part anatomy overrides (`PartId` → `Modifier` or `ControlStyleDelegate`), and L3 direct headless FSM takeover — while keeping `Role`, `AccessibleName`, focus rules, and `EI-01..08` unbypassable.
4. **Close the 4 Broken Widget Islands**: Wire `overlay_stack` portals, `DragSession` continuous pointer capture, persistent `VirtualWindowState` (including variable heights & `BottomSticky`), and persistent `IncrementalHighlighter` to real runtime state.
5. **Complete `forma-design` (0 ext deps, `no_std + alloc`)**: Upgrade W3C DTCG 2025.10 (`oklch`/`display-p3` + sRGB gamut fallback, composite `typography`/`shadow`/`border` tokens, `ExtendedColors.info`), expand `TextRole` from 3 tiers to 7, and add a zero-dep vector `IconRegistry` replacing all ASCII placeholders (`"v"`, `">"`, `"^"`, `"×"`).

---

## 2. Grounded Current-State Audit

### 2.1 Hardcoded `DefaultPack.tokens()` Calls

Exact grep audit on baseline worktree (`00dd255`) vs. main repo Wave 10 uncommitted files:

| File (`crates/forma-rust-dsl/src/widgets/...`) | `DefaultPack.tokens()` calls (WT `00dd255`) | Total `DefaultPack` refs (incl. `use`) | Primary Reason Hardcoded Today |
| --- | ---: | ---: | --- |
| `bars.rs` | 3 | 4 | `tokens.colors.border` on bar strokes |
| `calendar.rs` | 1 | 2 | `tokens.colors.border` |
| `charts.rs` | 3 | 4 | `tokens_to_resolved(&DefaultPack.tokens())` in custom paint |
| `charts_extra.rs` | 3 | 4 | `tokens_to_resolved(&DefaultPack.tokens())` in custom paint |
| `command_palette.rs` | 1 | 2 | `tokens.colors.border` |
| `data.rs` | 1 | 2 | `tokens.colors.border` + `OnAccent` checkmark |
| `display.rs` | 5 | 6 | `BadgeTone::palette()` + `Chip`/`Card` borders |
| `display_extra.rs` | 1 | 2 | `tokens.colors.border` |
| `feedback.rs` | 2 | 3 | `tokens.colors.border` |
| `forms.rs` | 3 | 4 | `tokens.colors.border` |
| `input.rs` | 3 | 4 | `DefaultStyleDelegate` paint + borders |
| `input_advanced.rs` | 3 | 4 | `tokens_to_resolved` + borders |
| `layout.rs` | 1 | 2 | `Accordion` border (`line 179`) |
| `log_viewer.rs` | 1 | 2 | Header/container border (`line 170`) |
| `markdown.rs` | 1 | 2 | `tokens.colors.border` |
| `media_input.rs` | 1 | 2 | `SeekBar` custom paint + step buttons (`line 102`) |
| `menus.rs` | 2 | 3 | `MenuBar` / `ContextMenu` borders |
| `mobile_layout.rs` | 2 | 3 | `tokens.colors.border` |
| `mobile_nav.rs` | 2 | 3 | `tokens.colors.border` |
| `navigation.rs` | 4 | 5 | `Tabs` custom paint + `SegmentedControl` + `Stepper` checkmark |
| `overlay.rs` | 5 | 6 | `Select`, `ModalDialog`, `Popover`, `Tooltip`, `ConfirmPopover` borders |
| `pickers.rs` | 2 | 3 | `DatePicker`, `RangeSlider` borders |
| `sheets.rs` | 2 | 3 | `Drawer`, `BottomSheet` borders |
| `text_code.rs` | 1 | 2 | `CodeView` border (`line 145`) |
| `mod.rs` | 0 | 0 | Re-exports + `checkmark_item()` |
| **WT `widgets/` Subtotal (25 files)** | **53** | **77** | **24/25 files hardcode light `DefaultPack`** |
| *Main repo Wave 10 delta: `widgets/responsive.rs`* | *+1* | *+2* | *`responsive.rs:291` (`DefaultPack.tokens()`)* |
| **Main repo Wave 10 `widgets/` Total** | **54** | **79** | **Matches roadmap diagnostic count** |
| Outside `widgets/` (`primitives.rs`: 4, `view.rs`: 5, `mount.rs`: 1) | 10 | 16 | Tracked jointly with `SPEC-V2-02` |
| **Entire `forma-rust-dsl/src/` (WT)** | **63** | **93** | **Root cause: `Element` lacks `border_role: Option<ColorRole>` and lazy paint callback** |

**Consequence**: Even when a host calls `mount_with_style(&mut engine, None, &view, &dark_pack)` or loads a DTCG JSON theme, every border, badge palette, chart stroke, `Slider` paint, and `Tabs` indicator silently stays locked to light-mode `DefaultPack`.

### 2.2 The 4 Broken Widget Islands

| Island | Existing Primitive (Already Built) | Exact Gap in Current Code |
| --- | --- | --- |
| **1. Overlay Portals** | `forma-runtime/src/engine.rs:43-69, 1624-1659`: `OverlayKind::{Modal, Popover, Sheet, Tooltip, Toast}`, `OverlayEntry { node, kind, anchor, dismiss_on_outside, modal_scrim }`, `push_overlay`, `pop_overlay`, `close_top_overlay` | **0 callers** in `forma-rust-dsl`. `Select` (`overlay.rs:56-114`), `Popover` (`overlay.rs:254-273`), `Tooltip` (`overlay.rs:311-334`), `Drawer` (`sheets.rs:80-127`), `BottomSheet` (`sheets.rs:208-262`), and `CommandPalette` (`command_palette.rs:134-219`) all render inline inside parent flex flow. Only `ModalDialog::open_on` (`overlay.rs:204-224`) manually calls `engine.push_focus_trap`, bypassing `overlay_stack` entirely. |
| **2. Continuous Drag Capture** | `forma-runtime/src/input.rs:34-76`: `DragSession { target, start, last, active, threshold_dp }`, `engine.rs:1663`: `active_drag_delta()` | `DragSession` is `pub(crate)` in `forma-runtime` and has **0 widget callers**. `Slider` (`input.rs:106-126`), `RangeSlider` (`pickers.rs:229-262`), `SeekBar` (`media_input.rs:193-224`), and `SplitPane` (`layout.rs:94-96`) degrade to discrete `"-"`/`"+"` click buttons or inert `"split:drag"` actions. |
| **3. Persistent Virtual Scrolling** | `forma-design/src/state/collections.rs:118-341`: `VirtualWindowState` with `measured: BTreeMap<usize, f32>`, `VirtualAnchor::{Top, BottomSticky}`, `scroll_to_bottom()`, `window()` | `LogViewer::to_element()` (`log_viewer.rs:176-180`) constructs a brand-new `VirtualWindowState::new(...)` every call, discarding measured heights, `scroll_offset`, and sticky-bottom unstick state, and omits `top_spacer`/`bottom_spacer` nodes. `DataTable` (`data.rs:274-279`) requires callers to hold `VirtualWindowState` externally and pass a `&VirtualWindow` snapshot every frame. |
| **4. Persistent Incremental Syntax Highlighting** | Main repo Wave 10 `forma-text` / `forma-runtime::IncrementalHighlighter` (O(1) state-matching stop) | Main repo `widgets/text_code.rs:283-284` calls `IncrementalHighlighter::new(...)` and full-document `hl.set_document(...)` on **every** `to_element()` call, destroying line-state cache on every frame. |

### 2.3 `forma-design` Gaps (0 External Deps, `no_std + alloc`)

| Area | Current State (WT `00dd255`) | Gap |
| --- | --- | --- |
| **17 Headless FSMs** (`src/state/`) | `core.rs` (8): `ActionTriggerState`, `SelectionControlState`, `SegmentedSelectionState`, `TextFieldState`, `SliderState`, `TabsState`, `OverlayState`, `TransientFeedbackState`; `collections.rs` (3): `PaginationState`, `VirtualWindowState`, `DragDropState`; `inputs.rs` (4): `DateRangeState`, `NumberInputState`, `RangeSliderState`, `ComboboxState`; `overlays.rs` (2): `MenuState`, `ToastQueueState`. | Solid, zero-dep, well-tested — **but unconnected to widgets**. Callers manually create FSMs, pass `&state` into widgets, and wire string `action_prefix` dispatchers. |
| **W3C DTCG 2025.10** (`src/dtcg.rs`) | Parses `$value`/`$type` flat strings, `#RGB`/`#RGBA`/`#RRGGBB`/`#RRGGBBAA` hex only (`parse_hex_color`, line 326), `Npx`/`Ndp`/`Npt` dims, `{alias}` with `MAX_ALIAS_DEPTH = 16`. | Rejects DTCG 2025.10 structured color objects (`colorSpace: "oklch" | "display-p3" | "srgb"`, `components`, `alpha`, `hex`). Ignores composite `$type: "typography"`, `"shadow"`, and `"border"` tokens. Does not parse `color.info`. |
| **`ExtendedColors` & `ColorRole::Info`** (`src/dlp.rs:58-72`, `src/resolution.rs:19-51`) | `forma_kernel::ColorRole` already has all **13 roles** (`COLOR_ROLE_COUNT = 13`, including `Success`, `Warning`, `Info`). However, `ExtendedColors` omits `info` — `resolution.rs:19-21` hardcodes `INFO_LIGHT = [2, 132, 199, 255]` and `INFO_DARK = [56, 189, 248, 255]`. | Custom packs and DTCG JSON cannot override `ColorRole::Info`, and `BrandOverlay` (`style.rs:815-844`) cannot override `success`, `warning`, or `info`. |
| **`TextRole`** (`src/typography.rs:11-18`) | Only 3 variants: `Title`, `Body`, `Caption`. `TypeScale` holds 4 `u16` fields (`body`, `title`, `caption`, `line_height_pct`). | Missing `Display`, `Headline`, `Label`, `Mono` needed for dashboards, `CodeView`, `LogViewer`, and `DataTable`. |
| **Vector Icon System** | None. `checkmark_item()` in `widgets/mod.rs:10` duplicates `checkmark_polygon()` in `forma-design/src/style.rs:243`. ASCII placeholders appear in `overlay.rs:74` (`"v"`), `layout.rs:180` (`"v"`/`">"`), `data.rs:115-117` (`"v "`/`"> "`), `forms.rs:412` (`"^"`/`"v"`), `sheets.rs:94, 233` (`"×"`), `calendar.rs:129` (`">"`), `mobile_layout.rs:237` (`">"`). | Causes missing-glyph tofu across Linux/Web/Embedded and visual inconsistency. |
| **Style/Anatomy Extensibility** (`src/dlp.rs:332-357`, `src/style.rs:175-194`) | `Anatomy` stores only platform culture rules (`button_order`, `primary_modifier`, `scroll_physics`). `ControlStyleDelegate` covers 8 flat `ControlKind` variants with no `PartId` concept. | Cannot override a single sub-part (e.g., `Select`'s chevron, `Card`'s header, `DataTable`'s active row) without reimplementing the entire widget. |

### 2.4 `forma-rust-dsl/src/widgets/` Current Size

- **WT (`00dd255`)**: **9,878 total LOC** (8,648 prod + 1,230 test) across 25 files.
- **Main repo Wave 10**: Adds `widgets/responsive.rs` (544 LOC) and expands `widgets/text_code.rs` (+241 LOC, 340 → 581 LOC) = **10,663 total LOC**.
- **Target (`ADR-017`)**: Reduce `widgets/` by **−40% to −50%** (down to **`~5,490` LOC** on WT baseline, **−44.4%**; **`~5,710` LOC** including slim responsive helpers vs. Wave 10, **−46.5%**).

---

## 3. Breaking Changes & Deletions (`ADR-017`)

Because v2 prioritizes one-stop ergonomic DX and minimal code surface over v1 source compatibility, the following are **deleted or replaced outright** (no deprecated shims kept past migration):

| Removed / Replaced | Old Location | Replacement | ADR-017 Rationale |
| --- | --- | --- | --- |
| All 53 (54 in Wave 10) `DefaultPack.tokens()` calls inside `widgets/` | 24 files in `widgets/` | `ColorRole` / `border_role` / `shadow_level` + lazy `ResolvedBrand` paint closure | Eliminates theme-freeze bug; removes ~110 lines of boilerplate imports & manual `Stroke` construction. |
| `checkmark_item()` & `checkmark_polygon()` duplicates | `widgets/mod.rs:10`, `forma-design/src/style.rs:243` | `IconId::Check` in `forma-design::icons::IconRegistry` | Single source of truth for geometric icons; eliminates 2 duplicate path builders. |
| ASCII chevron/close placeholders (`"v"`, `">"`, `"^"`, `"×"`, `"..."`) | `overlay.rs`, `layout.rs`, `data.rs`, `forms.rs`, `sheets.rs`, `calendar.rs`, `mobile_layout.rs` | `IconId::{ChevronDown, ChevronRight, ChevronUp, Close, MoreHorizontal}` | Eliminates platform tofu and unifies sizing/tint with `ColorRole`. |
| Stringly-typed `.action_prefix("tab")` / `.sort_action_prefix("sort")` / `.row_action_prefix("row")` | `Tabs`, `SegmentedControl`, `DataTable`, `TreeView`, `Slider`, `RangeSlider`, `SeekBar`, `SplitPane`, `Accordion`, `MenuBar`, `ContextMenu`, `CommandPalette`, `DatePicker`, `Pagination` | Typed callbacks (`.on_change`, `.on_select`, `.on_sort`, `.on_toggle`) + `Controllable<T>` (with optional `.agent_action("id")` for MCP naming) | Kills fragile string parsing in user code; enables compile-time type safety & automatic controlled/uncontrolled mode. |
| Separate `Slider::from_state` / `Tabs::new(..., &TabsState)` / `DataTable::virtual_window(&VirtualWindow)` / `DatePicker::new(..., &DateRangeState)` snapshot-only constructors | `input.rs`, `navigation.rs`, `data.rs`, `pickers.rs`, `forms.rs` | Unified `Controllable<T>` (`.default_*` uncontrolled / `.selected(binding)` controlled) + `.with_state(fsm)` L3 escape hatch | Eliminates dual constructor proliferation and manual per-frame state echoing. |
| `Element::border: Option<Stroke>` literal-only default in widgets | `view.rs` & 24 widget files | `Modifier::border_role(width, ColorRole)` + `Element::border_role: Option<(f32, ColorRole)>` (literal `border` retained only for explicit custom overrides) | Borders automatically react to Dark / HighContrast / ForcedColors / DTCG themes. |
| `widgets/bars.rs`, `calendar.rs`, `charts_extra.rs`, `command_palette.rs`, `display_extra.rs`, `input_advanced.rs`, `markdown.rs`, `media_input.rs`, `mobile_layout.rs`, `mobile_nav.rs`, `sheets.rs` as fragmented standalone files | 25 files in `widgets/` | Consolidated into **14 cohesive modules** sharing `FieldShell`, `SelectableBar`, `DragTrack`, `PortalOverlay`, `Pill`, `VirtualList`, and `ChartFrame` helpers | Cuts ~4,388 LOC of repeated container/border/padding/action boilerplate. |
| `ModalDialog::open_on()` bypassing `overlay_stack` | `overlay.rs:204-224` | Declarative `.portal(OverlayKind::Modal)` driven by `FrameEngine::push_overlay` / `pop_overlay` | Single portal stack guarantees top-layer rendering, outside-click dismiss, and `Esc` focus return. |
| `BadgeTone::palette()` returning hardcoded `[u8; 4]` from `DefaultPack` | `display.rs:29-43` | `BadgeTone::color_roles(self) -> (ColorRole, ColorRole)` | Pure role mapping; resolved at paint time against active `ResolvedBrand`. |
| Hardcoded `INFO_LIGHT` / `INFO_DARK` unreachable from DTCG/Brand | `forma-design/src/resolution.rs:19-21` | `ExtendedColors::info: [u8; 4]` + DTCG `color.info` + `BrandOverlay::{success, warning, info}` | Enables full 13-role theming including polarity-aware light/dark defaults. |

> **Compatibility note**: Existing `forma-design::state::*` headless FSMs are **preserved and enhanced** (not removed) as the L3 engine backing `Controllable<T>`. Public `PackSpec` / `ExtendedColors` / `TypeScale` / `TextRole` gain fields/variants cleanly as part of the v2 breaking cut.

---

## 4. Core Architecture & Exact API Signatures

### 4.1 Live Theme Token Resolution (Zero `DefaultPack.tokens()`)

Widgets never call `DefaultPack.tokens()`. Instead, they emit **semantic descriptors**:

- Color fills/text/borders use `ColorRole` (`fill_role`, `color_role`, `border_role`).
- Elevation uses `ShadowLevel` / `ShadowToken` (`shadow_level(ShadowToken::Md)`), resolved from `ResolvedBrand.shadows`.
- Custom-painted widgets (`Slider`, `SeekBar`, `Tabs` indicator, charts) attach a **lazy paint closure** `PaintFn` (or `ControlKind` + `PartId`) that receives `&PaintContext<'_>` **during mount/paint** — never during widget construction:

```rust
// Owned by: forma-design (L2, no_std + alloc)
/// Context supplied strictly at paint/resolve time from Environment's active ResolvedBrand.
#[derive(Copy, Clone, Debug)]
pub struct PaintTokens {
    pub tokens: ResolvedTokenSet,
    pub radii: CornerRadii,
    pub shadows: ShadowScale,
    pub focus_style: FocusStyle,
    pub type_scale: TypeScale,
    pub spacing: SpacingScale,
    pub anatomy: Anatomy,
    pub material_tier: MaterialTier,
    pub forced_high_contrast: bool,
    pub min_hit_target_dp: f32,
}

// Owned by: forma-rust-dsl (L3)
/// Deferred, theme-reactive paint callback attached to Element/Modifier.
/// Executed whenever Environment's ResolvedBrand revision changes.
pub type PaintHook = alloc::sync::Arc<
    dyn Fn(&PaintTokens, Rect, ControlVisualState, &mut Vec<SceneItem>) + Send + Sync,
>;
```

`Environment` (from `SPEC-V2-01`) carries `EnvKey<ResolvedBrand>` (and `EnvKey<Arc<IconRegistry>>`, `EnvKey<Arc<dyn ControlStyleDelegate>>`). When the host switches `ColorScheme::Light → Dark`, `ContrastMode::High`, loads a DTCG JSON pack, or applies a `BrandOverlay`, `mount` re-resolves only `border_role` / `fill_role` / `shadow_level` / `PaintHook` nodes — zero widget reconstruction required.

*(Note: `PaintContext` uses no borrowed lifetimes in any public return type; `PaintHook` takes temporary references only as inputs during internal callback execution, preserving the Flat Rust API rule.)*

---

### 4.2 Controlled / Uncontrolled Dual Mode (`Controllable<T>`)

Every interactive widget state property uses `Controllable<T>` (owned by `forma-rust-dsl`, backed by `SPEC-V2-01`'s `Binding<T>` and `NodeStateStore`):

```rust
// Owned by: forma-rust-dsl (L3)
/// Dual-mode state binding: works 1-line uncontrolled or externally controlled.
#[derive(Clone)]
pub enum Controllable<T: Clone + PartialEq + 'static> {
    /// Uncontrolled: widget owns an instance in NodeStateStore keyed by NodeId/key.
    Uncontrolled {
        default: T,
    },
    /// Controlled: external reactive Signal/Binding is the single source of truth.
    Controlled {
        binding: Binding<T>,
    },
}

impl<T: Clone + PartialEq + 'static> Controllable<T> {
    /// Create an uncontrolled state with an initial default value.
    #[must_use]
    pub fn default_value(default: T) -> Self {
        Self::Uncontrolled { default }
    }

    /// Create a controlled state synchronized with an external Binding<T>.
    #[must_use]
    pub fn bound(binding: Binding<T>) -> Self {
        Self::Controlled { binding }
    }

    /// Whether state mutations update an external reactive source.
    #[must_use]
    pub const fn is_controlled(&self) -> bool {
        matches!(self, Self::Controlled { .. })
    }
}
```

#### Automatic FSM Persistence Protocol (No Signal Writes in P3+)

1. During **P0/P1** (never P3–P7): input events dispatch into the widget's persistent headless FSM stored in `NodeStateStore` (`key = stable NodeId` or explicit `.key(...)`).
2. **Uncontrolled mode**: On mount, if `NodeStateStore` has no entry for the widget's `NodeId`, the runtime initializes the corresponding `forma-design::state::*` FSM with `default` (e.g., `TabsState::new(count)` selected to `default_index`, `OverlayState::new()`, `VirtualWindowState::new(...)`, `SliderState::new(...)`). Subsequent frames reuse the persisted FSM instance across rebuilds until the node unmounts.
3. **Controlled mode**: The FSM remains the event-validation & AX-projection layer (quantization, bounds clamping, keyboard cycling, `focus_return_pending`), while `binding.get()` supplies the authoritative value and changes call `binding.set(next)` (emitting `on_change` in P0/P1).
4. **Cleanup**: Unmounting a node evicts its `NodeStateStore` entry deterministically, preventing leaked FSMs, drag sessions, highlighters, or virtual scroll caches.

| Widget Group | Backing Headless FSM (`forma-design::state`) | Uncontrolled Default Method | Controlled Binding Method |
| --- | --- | --- | --- |
| `Tabs` | `TabsState` | `.default_index(usize)` | `.selected(Binding<usize>)` |
| `SegmentedControl` | `SegmentedSelectionState` | `.default_index(usize)` | `.selected(Binding<usize>)` |
| `Select` / `Combobox` | `ComboboxState` + `OverlayState` | `.default_selected(Option<usize>)`, `.default_open(bool)` | `.selected(Binding<Option<usize>>)`, `.open(Binding<bool>)` |
| `ModalDialog` / `Drawer` / `BottomSheet` / `Popover` / `Tooltip` / `CommandPalette` | `OverlayState` | `.default_open(bool)` | `.open(Binding<bool>)` |
| `Accordion` | `OverlayState` | `.default_expanded(bool)` | `.expanded(Binding<bool>)` |
| `Slider` / `SeekBar` | `SliderState` | `.default_value(f64)` | `.value(Binding<f64>)` |
| `RangeSlider` | `RangeSliderState` | `.default_range(f64, f64)` | `.range(Binding<(f64, f64)>)` |
| `NumberInput` | `NumberInputState` | `.default_value(f64)` | `.value(Binding<f64>)` |
| `DatePicker` | `DateRangeState` | `.default_range(Option<u32>, Option<u32>)` | `.range(Binding<(Option<u32>, Option<u32>)>)` |
| `DataTable` / `LogViewer` | `VirtualWindowState` + `SelectionControlState` | `.default_scroll(VirtualAnchor)` | `.selected_rows(Binding<BTreeSet<usize>>)` |
| `Pagination` | `PaginationState` | `.default_page(usize)` | `.page(Binding<usize>)` |
| `ContextMenu` / `MenuBar` | `MenuState` | `.default_open(bool)` | `.open(Binding<bool>)` |
| `ToastStack` | `ToastQueueState` | Owned queue in `NodeStateStore` | `.controller(ToastHandle)` |
| `TextInput` / `SearchInput` / `InlineEditableText` | `TextFieldState` | `.default_value(String)` | `.value(Binding<String>)` |
| `Checkbox` / `Radio` / `Chip` | `SelectionControlState` | `.default_checked(bool)` | `.checked(Binding<bool>)` |
| `List` reorder / Kanban | `DragDropState` | Managed via `NodeStateStore` | `.on_reorder(Fn)` |

---

### 4.3 Compound Components, Named Slots & `PartId` Anatomy Overrides

#### Extending `Anatomy` & `SlotDirective` in `forma-design` (L2, `no_std + alloc`)

```rust
// Owned by: forma-design::style (L2, no_std + alloc)
/// Canonical sub-part identifier for compound widgets (Copy, hashable, flat).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
#[non_exhaustive]
pub enum PartId {
    Root,
    Header,
    Title,
    Subtitle,
    Body,
    Footer,
    Leading,
    Trailing,
    Trigger,
    Indicator,
    CloseButton,
    Popup,
    Scrim,
    Item,
    ItemActive,
    Empty,
    Track,
    BufferTrack,
    FillTrack,
    Thumb,
    Handle,
    Row,
    RowSelected,
    Cell,
    HeaderCell,
    Gutter,
    TabList,
    Tab,
    TabPanel,
    Chevron,
    SearchInput,
    Separator,
}

/// Pure-data per-part style override directive (extends existing SlotDirective).
/// No borrowed lifetimes; applied during mount after ResolvedBrand + EI guardrails.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct PartStyle {
    pub fill: Option<ColorRole>,
    pub foreground: Option<ColorRole>,
    pub border_role: Option<ColorRole>,
    pub border_width: Option<f32>,
    pub radius: Option<f32>,
    pub padding_x: Option<f32>,
    pub padding_y: Option<f32>,
    pub shadow: Option<ShadowToken>,
}

/// Extension on ControlStyleDelegate: widgets query part styling before fallback.
pub trait PartStyleDelegate: ControlStyleDelegate {
    /// Resolve optional style overrides for a specific widget sub-part.
    fn resolve_part(
        &self,
        control: ControlKind,
        part: PartId,
        state: ControlVisualState,
        tokens: &ResolvedTokenSet,
    ) -> Option<PartStyle> {
        let _ = (control, part, state, tokens);
        None
    }
}
```

#### Named `Slot` & `PartOverride` in `forma-rust-dsl` (L3)

```rust
// Owned by: forma-rust-dsl (L3)
/// Single-view named slot that preserves parent semantics & layout invariants.
#[derive(Clone, Debug)]
pub struct Slot {
    view: View,
}

impl Slot {
    #[must_use]
    pub fn new(view: impl Into<View>) -> Self {
        Self { view: view.into() }
    }

    #[must_use]
    pub fn into_view(self) -> View {
        self.view
    }
}

/// Per-part customization attached to any compound widget.
#[derive(Clone)]
pub enum PartOverride {
    /// Declarative Modifier merged onto the part node (SPEC-V2-02).
    Modifier(Modifier),
    /// Theme-aware pure token override.
    Style(PartStyle),
    /// Full ControlStyleDelegate takeover for this part.
    Delegate(Arc<dyn ControlStyleDelegate>),
}

/// Trait implemented by all Tier-2 compound widgets for uniform customization.
pub trait CompoundWidget: Sized {
    /// Apply a Modifier or style override to a semantic sub-part.
    #[must_use]
    fn part(self, id: PartId, override_spec: impl Into<PartOverride>) -> Self;

    /// Attach a stable MCP/AI action identifier (separate from Rust callback).
    #[must_use]
    fn agent_action(self, id: impl Into<String>) -> Self;

    /// Attach an outer layout Modifier to PartId::Root.
    #[must_use]
    fn modifier(self, m: Modifier) -> Self;
}
```

> **Invariant Enforcement**: When a caller replaces a slot (e.g., `leading(custom_view)` or `item_renderer(|item, ctx| ...)`), the widget wrapper **still owns** the `Role`, non-empty `AccessibleName`, keyboard handler, `AxStates` (`SELECTED`, `EXPANDED`, `MODAL`, `CHECKED`), focus trap, and `EI-01` minimum hit target (`Coarse ≥ 48dp`, `Fine ≥ 24px`). Slot content cannot strip or bypass these invariants.

#### Concrete Compound Specifications for the 6 Core Tier-2 Widgets

| Widget | L1 Shorthand Constructor | Semantic Named Slots | Exposed `PartId` Anatomy | Backing FSM & Runtime Island |
| --- | --- | --- | --- | --- |
| **`Select<T>`** | `Select::new("Country", ["CN", "US", "JP"])` | `.leading(v)`, `.trailing(v)`, `.placeholder(s)`, `.empty(v)`, `.item_renderer(fn(item, ItemCtx) -> View)`, `.header(v)`, `.footer(v)` | `Root`, `Trigger`, `Title`, `Leading`, `Trailing`, `Chevron`, `Popup`, `Item`, `ItemActive`, `Empty` | `ComboboxState` + `OverlayState` → **`overlay_stack` (`OverlayKind::Popover`)** |
| **`DataTable<R>`** | `DataTable::new("Users", ["Name", "Role"], rows)` | `.header(v)`, `.footer(v)`, `.toolbar(v)`, `.empty(v)`, `.loading(v)`, `.cell_renderer(fn(row, col) -> View)`, `.row_detail(fn(row) -> View)` | `Root`, `Header`, `HeaderCell`, `Body`, `Row`, `RowSelected`, `Cell`, `Indicator`, `Empty`, `Footer`, `Gutter` | `VirtualWindowState` + `SelectionControlState` → **Persistent `VirtualWindowState` (`Top`)** |
| **`ModalDialog` (`Dialog`)** | `ModalDialog::new("Confirm", "Delete file?")` | `.header(v)`, `.leading(v)`, `.body(v)`, `.footer(v)`, `.actions(impl IntoIterator<Item = Button>)`, `.close_icon(IconId)` | `Root`, `Scrim`, `Header`, `Title`, `CloseButton`, `Body`, `Footer` | `OverlayState` → **`overlay_stack` (`OverlayKind::Modal`)** + focus trap + `Esc` focus return |
| **`Tabs`** | `Tabs::new("View", ["Overview", "Logs", "Settings"])` | `.leading(v)`, `.trailing(v)`, `.tab_renderer(fn(idx, label, bool) -> View)`, `.panel(idx, v)`, `.panels(iter)` | `Root`, `TabList`, `Tab`, `Indicator`, `Leading`, `Trailing`, `TabPanel` | `TabsState` → Automatic `AxStates::SELECTED` + `ArrowLeft`/`ArrowRight`/`Home`/`End` |
| **`Accordion`** | `Accordion::new("Details")` (single) / `AccordionGroup::new(...)` | `.leading(v)`, `.trailing(v)`, `.header(v)`, `.body(v)`, `.chevron(IconId)` | `Root`, `Header`, `Title`, `Leading`, `Trailing`, `Chevron`, `Body`, `Separator` | `OverlayState` (per item) → `AxStates::EXPANDED` + `IconId::ChevronRight`/`ChevronDown` |
| **`Card`** | `Card::new("Metrics")` | `.leading(v)`, `.header(v)`, `.trailing(v)`, `.media(v)`, `.body(v)`, `.footer(v)` | `Root`, `Header`, `Title`, `Subtitle`, `Leading`, `Trailing`, `Body`, `Footer`, `Separator` | `ActionTriggerState` (when clickable: promotes to `Role::Button` + EI-01 hit floor) |

#### Progressive Disclosure Code Examples (L1 → L2 → L3)

```rust
// L1 — 1-line ergonomic default (uncontrolled, theme-reactive, portal-backed, vector icon)
let select = Select::new("Country", ["CN", "US", "JP"]).default_selected(Some(0));

// L2 — Compound slots + PartId Modifier override (keeps ComboBox AX, Esc, Arrow keys, EI-01)
let custom_select = Select::new("Country", countries)
    .selected(country_binding)
    .open(open_binding)
    .leading(Icon::new(IconId::Globe))
    .empty(EmptyState::new("No matching region").icon(IconId::Search))
    .item_renderer(|country, ctx| {
        Element::row(8.0)
            .push(Text::label(country.code))
            .push(Text::body(country.name).color_role(if ctx.active {
                ColorRole::Accent
            } else {
                ColorRole::Text
            }))
    })
    .part(PartId::Popup, Modifier::new().radius(12.0).shadow_level(ShadowToken::Lg))
    .part(PartId::Trigger, Modifier::new().min_height(40.0))
    .on_select(|c| log_pick(c));

// L3 — Direct headless FSM takeover (custom state rules / deterministic testing)
let mut fsm = ComboboxState::new(vec!["CN".into(), "US".into(), "JP".into()]);
fsm.set_query("c");
let raw_select = Select::with_state("Country", &mut fsm)
    .part(PartId::Trigger, PartOverride::Delegate(Arc::new(MyBrandDelegate)));
```

#### Matching Forma-TS API Surface (Aligned with `SPEC-V2-04`)

Rust stays the single source of truth; `Forma-TS` exposes identical semantic props, slot names, and `PartId` keys (generated via schema for `SPEC-V2-04` — zero duplicated FSM logic in JS):

```ts
// L1 — 1-line uncontrolled
<Select name="Country" options={["CN", "US", "JP"]} defaultSelected={0} />

// L2 — Compound slots + part overrides + controlled binding
<Select
  name="Country"
  options={countries}
  selected={countrySignal}
  open={openSignal}
  leading={<Icon id="globe" />}
  empty={<EmptyState title="No matching region" icon="search" />}
  renderItem={(c, ctx) => (
    <Row gap={8}>
      <Text role="label">{c.code}</Text>
      <Text role="body" colorRole={ctx.active ? "accent" : "text"}>{c.name}</Text>
    </Row>
  )}
  parts={{
    popup: { radius: 12, shadow: "lg" },
    trigger: { minHeight: 40 },
  }}
  onSelect={(c) => logPick(c)}
/>
```

---

### 4.4 Wiring the 4 Broken Widget Islands

#### Island 1: `overlay_stack` Portals

`Element` gains `portal: Option<PortalSpec>` (consumed by `SPEC-V2-02`'s `mount`):

```rust
// Owned by: forma-rust-dsl (L3) -> maps directly onto forma-runtime::OverlayEntry
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct PortalSpec {
    pub kind: OverlayKind,          // Modal | Popover | Sheet | Tooltip | Toast
    pub anchor: Option<NodeId>,     // auto-filled with trigger node if None
    pub dismiss_on_outside: bool,   // true for Select/Popover/Drawer/CommandPalette
    pub modal_scrim: bool,          // true for ModalDialog/Drawer/CommandPalette
    pub trap_focus: bool,           // true for ModalDialog/CommandPalette/Modal Drawer
}
```

| Widget | `OverlayKind` | `dismiss_on_outside` | `modal_scrim` | `trap_focus` | `Esc` Behavior |
| --- | --- | --- | --- | --- | --- |
| `Select` / `Combobox` | `Popover` | `true` | `false` | `false` | Dismisses popup, returns focus to `Trigger` |
| `Popover` / `ConfirmPopover` | `Popover` | `true` | `false` | `modal` flag | Dismisses, returns focus to anchor |
| `Tooltip` | `Tooltip` | `false` | `false` | `false` | Dismisses on `Esc` or blur/pointer-leave |
| `ModalDialog` | `Modal` | configurable (`true` default) | `true` | `true` | Dismisses, pops focus trap, restores pre-open focus |
| `CommandPalette` | `Modal` | `true` | `true` | `true` | Dismisses, clears transient query if configured, restores focus |
| `Drawer` / `BottomSheet` | `Sheet` | `true` | `modal` flag | `modal` flag | Dismisses, restores pre-open focus |
| `ToastStack` | `Toast` | `false` | `false` | `false` | Non-modal; auto-expires via `ToastQueueState::tick` |

**Lifecycle rule**: When `open` resolves to `true`, `mount` mounts the subtree into the root overlay layer and calls `engine.push_overlay(OverlayEntry { .. })`. When `open` becomes `false` or outside-click/`Esc` fires, the runtime invokes `OverlayState::dismiss()`, pops the entry via `engine.pop_overlay()`, restores focus using `take_focus_return()`, and notifies controlled bindings in P0/P1.

#### Island 2: `DragSession` Continuous Pointer Capture

Requires `SPEC-V2-02` to promote `forma-runtime`'s `DragSession` (currently `pub(crate)` in `input.rs:34`) into a minimal public snapshot API (`DragEvent { phase: Start | Move | End | Cancel, target: NodeId, start: Point<f32>, current: Point<f32>, delta: Point<f32>, active: bool }`):

- **`Slider`**: Binds `PointerDown` on `PartId::Track` / `PartId::Thumb` to capture `DragSession`; continuous `DragMove` projects `(current.x - track.x) / track.width` into `SliderState::set_value`, quantized by `step`. Keyboard `ArrowLeft`/`ArrowRight`/`Home`/`End` still work identically. Step `−`/`+` buttons become optional (`.show_steppers(true)`).
- **`RangeSlider`**: Captures the nearest thumb (`low` vs `high`) at `PointerDown`; delegates to `RangeSliderState::set_low` / `set_high`, guaranteeing `min_gap` and zero thumb crossover.
- **`SeekBar`**: Continuous scrubbing updates `preview_secs` during `DragMove` and commits `on_seek(secs)` on `DragEnd` (with optional `.live_scrub(true)`), keeping buffered/chapter vector layers intact.
- **`SplitPane`**: `PartId::Handle` captures `DragSession`; `DragMove` updates `split_px` or `ratio` clamped to `[min_px, max_px]` / `[0.1, 0.9]`. Double-click resets to default ratio.

#### Island 3: Persistent `VirtualWindowState`

Shared `VirtualList` kernel in `forma-rust-dsl/src/widgets/data.rs` persists one `VirtualWindowState` per widget `NodeId` inside `NodeStateStore`:

- **`LogViewer`**: Defaults to `VirtualAnchor::BottomSticky`. Calling `set_item_count(filtered.len())` preserves `scroll_offset`, `measured` row heights, and `sticky_to_bottom` across frames. When the user scrolls up > 1 dp from bottom, auto-tail pauses and renders a clickable `"Jump to latest"` pill calling `scroll_to_bottom()`. Emits real `top_spacer` and `bottom_spacer` nodes so scrollbar thumb height matches `total_height`.
- **`DataTable`**: Owns its `VirtualWindowState` (`VirtualAnchor::Top`) by default; variable-height rows report measured heights back in P4→P0 post-frame hook (never mutating Signals in P3+).
- **`CollectionView`**: Unified generic virtualized list/grid wrapper replacing ad-hoc per-widget slicing.

#### Island 4: Persistent `IncrementalHighlighter` (`CodeView`)

`CodeView` stores its `IncrementalHighlighter` instance in `NodeStateStore` keyed by `NodeId` (instead of constructing a new highlighter inside `to_element()` as in main repo `text_code.rs:283-284`):

- First mount (or `language` change): initializes highlighter and calls `set_document` once.
- Subsequent edits: applies `edit_lines(start_line, old_count, new_lines)` diff against the cached highlighter so unchanged lines hit O(1) state-matching stop.
- Only lines in `[scroll_line, scroll_line + viewport_lines)` request `line_spans(...)`.

---

### 4.5 `forma-design` Upgrades (L2, `no_std + alloc`, 0 External Deps)

#### A. Complete W3C DTCG 2025.10 Support (`src/dtcg.rs`, `src/color.rs`, `src/dlp.rs`)

1. **Structured Color Objects & Gamut Mapping** (new zero-dep `forma-design/src/color.rs`, reusing `crate::math`):
   - Accepts both legacy hex strings (`#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA`) and DTCG 2025.10 structured objects:
     ```json
     {
       "$type": "color",
       "$value": {
         "colorSpace": "oklch",
         "components": [0.62, 0.21, 255.0],
         "alpha": 1.0,
         "hex": "#3b82f6"
       }
     }
     ```
   - Supported `colorSpace` values: `"srgb"`, `"srgb-linear"`, `"display-p3"`, `"oklch"`, `"oklab"`.
   - Implements `oklch → oklab → linear sRGB` and `display-p3 → linear sRGB` matrix transforms + **CSS Color 4 binary-search chroma reduction gamut mapping** (preserving lightness `L` and hue `h` inside sRGB before gamma-encoding to `[u8; 4]`).
   - Preserves optional `alpha` (default `1.0`), rejecting `"none"` components only with explicit `FormaError::InvalidOperation` unless a `hex` fallback is provided.
2. **Composite Tokens**:
   - `$type: "typography"`: `{ fontFamily, fontSize, fontWeight, letterSpacing, lineHeight }` → populates `TypographyToken` slots on `TypeScale`.
   - `$type: "shadow"`: `{ color, offsetX, offsetY, blur, spread }` (or array of layers; top layer projected to `ShadowLevel`, preserving full metadata on `PackSpec`).
   - `$type: "border"`: `{ color, width, style }` → maps to `BorderToken { color, width }`.
3. **`ExtendedColors.info` + Polarity Mapping**:
   - Add `pub info: [u8; 4]` to `ExtendedColors` (`light_default`: `[2, 132, 199, 255]`, `dark_default`: `[56, 189, 248, 255]`).
   - Add `pub success: Option<[u8; 4]>`, `pub warning: Option<[u8; 4]>`, `pub info: Option<[u8; 4]>` to `BrandOverlay`.
   - Remove hardcoded `INFO_LIGHT`/`INFO_DARK` constants from `resolution.rs:19-21`; `tokens_to_resolved_with_ext` reads `ext.info` directly and selects `light_ext`/`dark_ext` by background luminance polarity when deriving a missing scheme.
   - `dtcg.rs` parses `color.info`, `color.light.info`, and `color.dark.info` with alias resolution.

#### B. 7-Tier `TextRole` (`src/typography.rs`)

Expand `TextRole` from 3 to 7 semantic roles, keeping `text_metrics(scale, role) -> (f32, u16, f32)` as the single source of truth shared by Rust and Forma-TS:

| `TextRole` | Default Size (dp) | Weight | Line Height (%) | Monospace? | Primary Usage |
| --- | ---: | ---: | ---: | :---: | --- |
| `Display` | 32 | 700 | 120 | No | Hero numerals, HMI primary readouts |
| `Headline` | 24 | 600 | 125 | No | Page / modal titles |
| `Title` | 18 | 600 | 135 | No | Card / section / panel headers |
| `Body` | 14 | 400 | 145 | No | Default prose, dialog text |
| `Label` | 13 | 500 | 130 | No | Buttons, tabs, form labels, chips |
| `Caption` | 12 | 400 | 140 | No | Helper text, timestamps, badges |
| `Mono` | 13 | 400 | 145 | Yes | `CodeView`, `LogViewer`, hex readouts, shortcuts |

`TypeScale` expands to hold all 7 `u16` sizes plus `line_height_pct: u16` (and optional per-role overrides via `TypographyToken`). `TextRole::is_monospace(self) -> bool` returns `true` for `TextRole::Mono`.

#### C. Zero-Dep Vector Icon Registry (`src/icons.rs`)

```rust
// Owned by: forma-design::icons (L2, no_std + alloc, 0 ext deps)
/// Canonical built-in geometric icon identifiers (24x24 viewBox).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
#[non_exhaustive]
pub enum IconId {
    Check,
    Minus,
    Plus,
    Close,
    ChevronUp,
    ChevronDown,
    ChevronLeft,
    ChevronRight,
    ArrowUp,
    ArrowDown,
    Search,
    MoreHorizontal,
    MoreVertical,
    Info,
    Warning,
    Error,
    Success,
    Calendar,
    Folder,
    FolderOpen,
    File,
    Copy,
    Trash,
    Settings,
    Globe,
    Custom(u32),
}

/// Compact vector path command stream (zero heap for builtins via static slices).
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum IconCmd {
    MoveTo(f32, f32),
    LineTo(f32, f32),
    QuadTo(f32, f32, f32, f32),
    CubicTo(f32, f32, f32, f32, f32, f32),
    Close,
}

/// Static or owned icon geometry normalized to a 24x24 dp viewBox.
#[derive(Clone, Debug, PartialEq)]
pub struct IconPath {
    pub commands: alloc::borrow::Cow<'static, [IconCmd]>,
    pub filled: bool,
    pub stroke_width: f32,
}

/// Runtime vector icon registry stored in Environment (EnvKey<Arc<IconRegistry>>).
#[derive(Clone, Debug, Default)]
pub struct IconRegistry {
    custom: alloc::collections::BTreeMap<u32, IconPath>,
}

impl IconRegistry {
    #[must_use]
    pub fn with_builtins() -> Self { Self::default() }

    pub fn register(&mut self, id: u32, path: IconPath) {
        self.custom.insert(id, path);
    }

    #[must_use]
    pub fn get(&self, id: IconId) -> Option<IconPath> { /* builtin match or custom lookup */ }

    /// Project an IconId into a scaled SceneItem::Path positioned in `rect`.
    #[must_use]
    pub fn to_scene_item(&self, id: IconId, rect: Rect, color: [u8; 4]) -> Option<SceneItem> { /* ... */ }
}
```

- All built-in icons are pure geometric `24×24` polygons/strokes stored as `const &'static [IconCmd]` — zero font dependency, zero tofu on Linux/Web/Embedded, crisp at any DPR.
- Every `Icon` widget with an interactive parent or standalone label carries a required `AccessibleName` (or `decorative()` when purely supplementary inside a labeled button).

---

## 5. Normative Requirements (RFC 2119)

- **SPEC-V2-03-R1 (Zero `DefaultPack` in widgets)**: Modules under `crates/forma-rust-dsl/src/widgets/` MUST NOT import or invoke `DefaultPack` or `DefaultPack.tokens()`. All theme colors, borders, radii, shadows, and typography MUST resolve from the active `ResolvedBrand` supplied via `Environment` / `PaintTokens`.
- **SPEC-V2-03-R2 (Dynamic theme reactivity)**: Changing `ColorScheme` (`Light`/`Dark`), `ContrastMode` (`High`/`ForcedColors`), active `PackSpec`, DTCG JSON pack, or `BrandOverlay` MUST update widget fills, text, borders, shadows, charts, and custom-painted tracks on the next mount/frame without requiring caller widget reconstruction.
- **SPEC-V2-03-R3 (`Controllable<T>` dual mode)**: Every stateful interactive widget listed in §4.2 MUST support both uncontrolled mode (persisting its `forma-design::state::*` FSM in `NodeStateStore` keyed by `NodeId`/key) and controlled mode (reading and updating an external `Binding<T>`).
- **SPEC-V2-03-R4 (No Signal writes in P3+)**: Uncontrolled FSM transitions and controlled `Binding<T>::set` calls MUST execute strictly within P0/P1 (or post-frame commit hooks), NEVER inside P3 layout or P4–P7 paint/AX phases.
- **SPEC-V2-03-R5 (Compound slots & invariant preservation)**: Compound widgets (`Select`, `DataTable`, `ModalDialog`, `Tabs`, `Accordion`, `Card`, and siblings) MUST expose documented named slots and `PartId` overrides while preserving parent `Role`, non-empty `AccessibleName`, `AxStates`, keyboard navigation, focus traps, and `EI-01..08` guardrails. Slot content MUST NOT strip these invariants.
- **SPEC-V2-03-R6 (EI-01 / EI-02 / EI-07 enforcement)**: All `PartStyle` / `Modifier` / `ControlStyleDelegate` overrides MUST pass through `enforce_hit_target` (`Coarse ≥ 48dp`, `Fine ≥ 24px`), `enforce_apca_body_contrast` (`|Lc| ≥ 75`), `ForcedColors` solid opaque borders (`≥ 2px`), and `allows_default_submit` (destructive actions NEVER default-submit on `Enter`/`Space`).
- **SPEC-V2-03-R7 (Portal isolation)**: `Select`, `Combobox`, `Popover`, `ConfirmPopover`, `Tooltip`, `ModalDialog`, `CommandPalette`, `Drawer`, `BottomSheet`, and `ToastStack` MUST render via `FrameEngine::overlay_stack` (`push_overlay` / `pop_overlay`) and MUST NOT render inline in parent flex flow when open.
- **SPEC-V2-03-R8 (Outside-click & `Esc` focus return)**: Overlays with `dismiss_on_outside = true` MUST swallow outside pointer hits without leaking clicks to underlying controls. Dismissing any overlay via `Esc`, close button, or outside click MUST invoke `OverlayState::take_focus_return()` and restore focus to the pre-open trigger node.
- **SPEC-V2-03-R9 (Continuous drag capture)**: `Slider`, `RangeSlider`, `SeekBar`, and `SplitPane` MUST capture continuous pointer movement through `DragSession` with threshold activation (`Fine = 4dp`, `Coarse = 8dp`) and clean cancel/unmount release. Step buttons SHOULD remain available as optional accessibility/precision affordances.
- **SPEC-V2-03-R10 (Persistent virtual scrolling)**: `LogViewer`, `DataTable`, and `CollectionView` MUST persist `VirtualWindowState` in `NodeStateStore` per `NodeId`, support variable-height caching (`record_height`), emit `top_spacer`/`bottom_spacer` nodes reflecting `total_height`, and honor `VirtualAnchor::BottomSticky` pause/resume semantics.
- **SPEC-V2-03-R11 (Persistent incremental highlighting)**: `CodeView` MUST persist its `IncrementalHighlighter` in `NodeStateStore` per `NodeId`, apply line diffs rather than full-document `set_document` on edits, and compute `RichSpan`s only for the visible viewport line slice.
- **SPEC-V2-03-R12 (W3C DTCG 2025.10 conformance)**: `forma_design::dtcg::load_dtcg_json` MUST parse structured `color` objects (`srgb`, `srgb-linear`, `display-p3`, `oklch`, `oklab`) with CSS Color 4 gamut mapping to sRGB `[u8; 4]`, composite `typography`/`shadow`/`border` tokens, and `color.info` (light & dark), while remaining 100% `no_std + alloc` with zero external dependencies. Alias cycles beyond `MAX_ALIAS_DEPTH = 16` MUST return `Err(FormaError::InvalidOperation { .. })`.
- **SPEC-V2-03-R13 (`ExtendedColors.info` polarity)**: `ExtendedColors` MUST store `info: [u8; 4]`, `BrandOverlay` MUST support `success`/`warning`/`info`, and `resolution.rs` MUST eliminate hardcoded `INFO_LIGHT`/`INFO_DARK` constants.
- **SPEC-V2-03-R14 (7-tier `TextRole`)**: `TextRole` MUST provide `Display`, `Headline`, `Title`, `Body`, `Label`, `Caption`, and `Mono` with `text_metrics(TypeScale, TextRole) -> (f32, u16, f32)` and `is_monospace()`.
- **SPEC-V2-03-R15 (Zero-dep `IconRegistry`)**: Built-in UI chrome MUST render vector paths from `forma_design::icons::IconRegistry` (`IconId`), MUST NOT use ASCII glyph placeholders (`"v"`, `">"`, `"^"`, `"×"`), and MUST NOT duplicate checkmark geometry outside `IconId::Check`.
- **SPEC-V2-03-R16 (Flat Rust API & `no_std`)**: Public APIs in `forma-design` and `forma-rust-dsl` MUST NOT return borrowed lifetimes / `<'a>` iterators. `forma-design` MUST compile cleanly with `--no-default-features` (`no_std + alloc`), zero `unsafe`, and zero `unwrap`/`expect` in library code.

---

## 6. Falsifiable Acceptance Criteria

| ID | Verification Test / Check | Input / Setup | Expected Output / Assertion |
| --- | --- | --- | --- |
| **AC1** | `rg -n "DefaultPack" crates/forma-rust-dsl/src/widgets/` | Worktree after migration | **0 matches** (exit code 1). |
| **AC2** | `widgets_react_to_dark_high_contrast_and_dtcg_themes` | Mount `Card`, `Select`, `DataTable`, `Tabs`, `Slider`, `Badge`, `CodeView` under `Light`, `Dark`, `HighContrast`, and custom DTCG JSON | Every border, badge fill, slider track, and active tab indicator matches the active `ResolvedTokenSet` (`Light != Dark`, `HighContrast` opaque with `border_width >= 2.0`, `|APCA Lc| >= 75` for body text). |
| **AC3** | `uncontrolled_tabs_and_select_persist_fsm_across_rebuilds` | Mount `Tabs::new(...).default_index(0)`, dispatch click on tab 2, re-render same view tree | `NodeStateStore` retains `TabsState::selected() == 2`; tab 2 carries `AxStates::SELECTED`; unmounting evicts the state entry. |
| **AC4** | `controlled_slider_syncs_with_external_binding` | Bind `Slider` to `Binding<f64>` initialized to `0.25`; drag to `0.75` and externally set binding to `0.5` | External binding receives quantized `0.75`; subsequent frame renders thumb ratio `0.5` without internal divergence. |
| **AC5** | `compound_slots_preserve_ax_and_ei_invariants` | Mount `Select` with custom `leading`, `empty`, `item_renderer`, and `PartId::Trigger` height `10.0` under `PointerPrecision::Coarse` | Root stays `Role::ComboBox` with non-empty `AccessibleName`; trigger hit target enforced to `>= 48.0dp` (EI-01); custom slot items remain keyboard navigable. |
| **AC6** | `overlay_widgets_use_portal_stack_and_restore_focus` | Open `Select`, `Popover`, `Tooltip`, `ModalDialog`, `CommandPalette`, and `Drawer` sequentially | `engine.overlay_count()` increments by 1 per open; outside click on `Select`/`ModalDialog` does NOT fire underlying button; `Esc` pops top overlay and restores focus to trigger `NodeId`. |
| **AC7** | `drag_session_drives_slider_range_seekbar_and_splitpane` | Dispatch `PointerDown` → `PointerMove` (> threshold) → `PointerUp` on `Slider`, `RangeSlider` (attempting crossover), `SeekBar`, and `SplitPane` handle | `Slider` tracks continuous ratio; `RangeSlider` clamps to `min_gap` with zero crossover; `SeekBar` emits preview then final commit; `SplitPane` ratio updates smoothly within `[0.1, 0.9]`. |
| **AC8** | `log_viewer_persists_virtual_scroll_and_bottom_sticky` | Mount 10,000 log lines with `BottomSticky`; append 50 lines (stays pinned); scroll up 200dp (`is_stuck_to_bottom() == false`); append 50 more lines; click jump-to-latest | Renders `< 25` row nodes with accurate `top_spacer`/`bottom_spacer`; stays unpinned after user scroll; re-pins on jump-to-latest. |
| **AC9** | `code_view_reuses_incremental_highlighter_across_edits` | Mount 500-line Rust file; edit line 250 only | Highlighter telemetry confirms `set_document` called **once**, `edit_lines` called **once**, and lines `0..249` are not re-tokenized. |
| **AC10** | `dtcg_2025_10_parses_oklch_p3_and_composite_tokens` | Load JSON with `oklch` out-of-gamut accent, `display-p3` surface, `typography` object, `shadow` object, `border` object, `color.info`, and a circular alias | Valid tokens parse to finite in-gamut `[u8; 4]` with preserved hue; `ResolvedTokenSet::get(ColorRole::Info)` matches JSON; circular alias returns `Err(FormaError::InvalidOperation { .. })`. |
| **AC11** | `text_role_seven_tiers_resolve_consistently` | Query `text_metrics` for all 7 `TextRole` variants | Returns distinct, monotonic sizes `Display > Headline > Title > Body >= Label >= Caption`; `TextRole::Mono.is_monospace() == true`. |
| **AC12** | `icons_replace_ascii_placeholders_and_dedupe_checkmark` | Grep widgets for `"v"`/`">"`/`"^"`/`"×"` icon literals and check `IconRegistry::with_builtins().to_scene_item(IconId::Check, ...)` | 0 ASCII icon placeholders in widget chrome; single `IconId::Check` path shared by `DataTable`, `Stepper`, and `DefaultStyleDelegate::Checkbox`. |
| **AC13** | `forma_design_builds_no_std_zero_deps` | `cargo build -p forma-design --no-default-features` + `cargo run -q -p forma-cli -- arch-lint` | Succeeds with 0 external dependencies and 0 DAG violations. |
| **AC14** | `widgets_loc_reduction_meets_target` | `find crates/forma-rust-dsl/src/widgets -name '*.rs' \| xargs wc -l` | Total `widgets/` LOC `<= 5,900` (**≥ 40% reduction** vs. WT `9,878` and **≥ 44% reduction** vs. Wave 10 `10,663`). |

---

## 7. L0–L4 Layering & Dependency Verification Table

| Crate | Layer | Dependencies | External Deps | `no_std + alloc` | Changes in `SPEC-V2-03` |
| --- | :---: | --- | :---: | :---: | --- |
| `forma-kernel` | L0 | None | **0** | Yes | None required (`ColorRole` already has all 13 roles; `SceneItem::Path` already exists). |
| `forma-design` | L2 | `forma-kernel` only | **0** | Yes | Add `color.rs` (OKLCH/P3 + gamut map), `icons.rs` (`IconId`/`IconRegistry`), `ExtendedColors.info`, 7-tier `TextRole`, `PartId`/`PartStyle`/`PartStyleDelegate`, `PaintTokens`, DTCG 2025.10 composite tokens. |
| `forma-runtime` | L3 | L0–L2 (unchanged) | Unchanged | `std` | Expose `DragSession` snapshot (`DragEvent`) and overlay dismiss/focus-return hook (co-owned with `SPEC-V2-02`). No widget types leak here. |
| `forma-rust-dsl` | L3 | `forma-kernel`, `forma-layout`, `forma-design`, `forma-runtime` | **0 new** | `std` | Add `Controllable<T>`, `Slot`, `PartOverride`, `CompoundWidget`, `PortalSpec`, `PaintHook`, `border_role`; wire 4 islands; consolidate 25 widget files → 14. |
| `forma-ax` | L4 | L0–L3 (unchanged) | Unchanged | `std` | Reads resulting `Role`, `AccessibleName`, `AxStates`, and `agent_action` automatically; zero new coupling. |
| `forma-cli` | L4 | L0–L3 (unchanged) | Unchanged | `std` | `arch-lint` verifies `forma-design` zero ext deps & DAG unchanged. |

---

## 8. Cross-Spec Interface Contracts

### Consumed from Sibling Specs

| Source Spec | Exact Symbol / API | Purpose in `SPEC-V2-03` |
| --- | --- | --- |
| **`SPEC-V2-02`** | `Binding<T>` (alias `pub type Binding<T> = SignalHandle<T>;`, Clone non-Copy per `ADR-013`) | Powers `Controllable::Controlled { binding }` for all stateful widgets. |
| **`SPEC-V2-01`** | `Owner` / `NodeStateStore` (`get_or_init::<S>(node_id, init)` + unmount eviction) | Persists uncontrolled headless FSMs (17 types), `VirtualWindowState`, and `IncrementalHighlighter` across frames. |
| **`SPEC-V2-01`** | `Environment` / `EnvKey<T>` | Supplies active `ResolvedBrand`, `Arc<IconRegistry>`, and `Arc<dyn ControlStyleDelegate>` down the view tree. |
| **`SPEC-V2-02`** | `Modifier` (layout, radius, border, shadow, min/max size, hit target) | Reused for all `PartOverride::Modifier` and root widget customization, eliminating duplicated builder methods across widgets. |
| **`SPEC-V2-02`** | `mount` portal handling (`OverlayEntry` / `push_overlay` / `pop_overlay`) | Connects `PortalSpec` on `Element` directly to `FrameEngine::overlay_stack`. |
| **`SPEC-V2-04`** | `GestureArena` / `GestureOutcome::Drag` (replacing standalone `DragSession`) | Drives continuous pointer capture for `Slider`, `RangeSlider`, `SeekBar`, and `SplitPane`. |

### Exported to Sibling Specs

| Target Spec | Exact Exported Symbol | Owning Crate |
| --- | --- | --- |
| **`SPEC-V2-02`** (TS / UniFFI parity & `ir_schema.rs`) | `PartId`, `PartStyle`, `IconId`, `IconRegistry`, `TextRole` (7 tiers), `ExtendedColors` (with `info`), `DTCG 2025.10` schema | `forma-design` |
| **`SPEC-V2-02`** (TS / UniFFI parity & `ir_schema.rs`) | `Controllable<T>`, `Slot`, `CompoundWidget` contract, canonical compound widget catalog (`Select`, `DataTable`, `ModalDialog`, `Tabs`, `Accordion`, `Card`) | `forma-rust-dsl` |
| **`SPEC-V2-05`** (CLI / Recipes / Workbench / Live AX) | Live-themed `LogViewer`, `CodeView`, `DataTable`, `CommandPalette`, `Select`, `SplitPane`, `Drawer`, `IconRegistry`, `agent_action` identifiers | `forma-rust-dsl` + `forma-design` |

---

## 9. Before / After LOC & Complexity Estimate

### 9.1 `crates/forma-rust-dsl/src/widgets/` Consolidation Plan

| v1 Module(s) (WT `00dd255`) | v1 Total LOC | v2 Target Module | v2 Est. LOC | Delta | Key Deletion / Reuse Mechanism |
| --- | ---: | --- | ---: | ---: | --- |
| `bars.rs` | 432 | `bars.rs` | 240 | −192 | Drop border token boilerplate; reuse `SelectableBar` + `Modifier`. |
| `calendar.rs` + `pickers.rs` | 547 | `pickers.rs` | 300 | −247 | Merge duplicate 7-col month grid; wire `RangeSlider` to shared `DragTrack`. |
| `charts.rs` + `charts_extra.rs` | 1,162 | `charts.rs` | 680 | −482 | Extract shared `ChartFrame` + `PaintHook` palette helper; drop 6 `DefaultPack` lookups. |
| `command_palette.rs` + `menus.rs` | 582 | `menus.rs` | 320 | −262 | Share `MenuPopup` + `PortalSpec` + `MenuState` across `MenuBar`/`ContextMenu`/`CommandPalette`. |
| `data.rs` | 552 | `data.rs` | 380 | −172 | Compound `DataTable` + persistent `VirtualList` kernel + `IconId` chevrons/checkmarks. |
| `display.rs` + `display_extra.rs` | 815 | `display.rs` | 420 | −395 | Unified `Pill` (`Badge`/`Chip`/`StatusDot`); compound `Card`; `Icon`-backed `EmptyState`/`Avatar`. |
| `feedback.rs` | 312 | `feedback.rs` | 180 | −132 | Role-only `BadgeTone` + `ToastStack` backed by `overlay_stack` & `ToastQueueState`. |
| `forms.rs` + `input.rs` + `input_advanced.rs` + `media_input.rs` | 1,578 | `forms.rs` (430) + `input.rs` (380) | 810 | −768 | Shared `FieldShell` + `DragTrack` (`Slider`/`RangeSlider`/`SeekBar`) + `Controllable<T>`. |
| `layout.rs` | 264 | `layout.rs` | 180 | −84 | Compound `Accordion` + `DragSession`-wired `SplitPane` + `IconId` chevrons. |
| `log_viewer.rs` | 316 | `log_viewer.rs` | 190 | −126 | Reuse `VirtualList` kernel from `data.rs`; persistent `BottomSticky` state. |
| `markdown.rs` + `text_code.rs` | 665 | `text_code.rs` | 360 | −305 | Persistent `IncrementalHighlighter`; slim markdown block renderer reusing `TextRole`. |
| `mobile_layout.rs` + `mobile_nav.rs` | 976 | `mobile.rs` | 460 | −516 | Drop duplicated bar/list chrome; reuse `Card`, `IconId`, `Modifier`, `SelectableBar`. |
| `mod.rs` | 259 | `mod.rs` | 220 | −39 | Delete `checkmark_item`; add compact `Controllable`/`Slot`/`PartOverride` helpers & re-exports. |
| `navigation.rs` | 575 | `navigation.rs` | 330 | −245 | Compound `Tabs` + shared `SelectableBar` for `SegmentedControl`/`Breadcrumb`/`Pagination`/`Stepper`. |
| `overlay.rs` + `sheets.rs` | 843 | `overlay.rs` | 420 | −423 | Unified `PortalOverlay` helper for `Select`/`Popover`/`ConfirmPopover`/`Tooltip`/`ModalDialog`/`Drawer`/`BottomSheet`. |
| **WT Total (25 → 16 files)** | **9,878** | **16 files** *(+`auto_form.rs` from `V2-04` = 17)* | **5,490** | **−4,388 (−44.4%)** | **Hits −40% to −50% target.** |
| *Main repo Wave 10 delta (`responsive.rs` 544 + `text_code.rs` +241)* | *+785 (10,663 total)* | *`responsive.rs` slimmed (~220) or moved to `Modifier`* | *5,710* | *−4,953 (−46.5%)* | *Beats target even with Wave 10 included.* |

*(Note: Industry-specific widgets such as `WaveformView`, `DonutChart`, or `Rating` may optionally graduate to copyable `kits/` in a follow-up wave per `FUTURE-DIRECTION-AND-ROADMAP.md` §4.4, yielding further reductions without changing `SPEC-V2-03` contracts.)*

### 9.2 `crates/forma-design/` Net LOC Estimate

| Module | WT `00dd255` LOC | v2 Est. LOC | Delta | Notes |
| --- | ---: | ---: | ---: | --- |
| `color.rs` (new) | 0 | ~220 | +220 | `oklch`/`oklab`/`display-p3` → linear sRGB + CSS Color 4 gamut map (`no_std`). |
| `icons.rs` (new) | 0 | ~260 | +260 | `IconId`, `IconCmd`, `IconPath`, `IconRegistry`, 24×24 canonical built-ins. |
| `dtcg.rs` | 715 | ~820 | +105 | Structured colors + composite `typography`/`shadow`/`border` + `color.info`. |
| `typography.rs` | 129 | ~195 | +66 | Expand `TextRole` 3 → 7 tiers + `TypographyToken`. |
| `style.rs` | 1,125 | ~1,190 | +65 | Add `PartId`, `PartStyle`, `PartStyleDelegate`, `PaintTokens`; delete duplicate `checkmark_polygon`. |
| `dlp.rs` / `resolution.rs` | 2,446 | ~2,455 | +9 | Add `ExtendedColors.info`; remove hardcoded `INFO_LIGHT`/`INFO_DARK`. |
| Other modules (unchanged) | 4,078 | 4,078 | 0 | 17 FSMs, `environment`, `motion`, `platform`, `primitives`, `registry`, `scroll`, `math`. |
| **Total `forma-design`** | **8,493** | **~9,218** | **+725 (+8.5%)** | Zero ext deps; fully `no_std + alloc`; enables **−4,388 LOC** in `widgets/`. |

**Net across `forma-design` + `forma-rust-dsl/widgets/`**: **`−3,663 LOC`** (before Wave 10) / **`−4,228 LOC`** (vs. Wave 10 main), while eliminating every hardcoded theme, wiring all 4 runtime islands, and upgrading DTCG 2025.10 + icons + typography.

---

## 10. Resolved Cross-Spec Alignment Decisions (SSOT)

1. **`NodeStateStore` Keying & `NodeStateKey<T>` (`SPEC-V2-01`)**: **Resolved** — `NodeStateKey<T>` (~20 LOC) lives in `forma-kernel::table` (L0) so `forma-design` (L2) can declare static keys; `NodeStateStore` lives in `forma-runtime` (L3) and keys by `NodeId` directly. Keyed list reorders preserve the existing `NodeId` during reconciliation in `UiCommandExecutorV2`.
2. **`DragSession` & `PortalSpec` (`SPEC-V2-02` / `04`)**: **Resolved** — `DragEvent`/`DragPhase` generalize into `GestureArena` (`SPEC-V2-04`); `mount` auto-resolves `PortalSpec::anchor = None` to the sibling trigger `NodeId` when present.
3. **`Modifier` vs. `PartStyle` (`SPEC-V2-02`)**: **Resolved** — deterministic merge order is `PartStyleDelegate::resolve_part` (base L2 `PartStyle`) → `PartOverride::Style` → `PartOverride::Modifier` (outer L3 overrides), always clamped by `EI-01..08` floors last.
4. **Wire Discriminants (`SPEC-V2-02` `ir_schema.rs`)**: **Resolved** — `PartId`, `IconId`, and 7-tier `TextRole` remain `#[non_exhaustive]` in Rust while `forma-runtime::ir_schema` assigns explicit append-only `u16` wire discriminants for `FUIC` v2 and `UniFFI`.
5. **Wave 10 `widgets/responsive.rs` (`SPEC-V2-02`)**: **Resolved** — `widgets/responsive.rs` folds into `Modifier::responsive(...)` plus a slim ~180 LOC layout helper reading `Environment` tokens (zero `DefaultPack.tokens()`).
6. **Chart & Specialized Widget Boundary (`SPEC-V2-05`)**: Keeping `charts.rs` (680 LOC) inside `crates/forma-rust-dsl` meets the −44.4% target; niche charts (`DonutChart`, `WaveformView`, `LevelMeter`) remain candidates to graduate to copyable `recipes/` in Wave 12.
