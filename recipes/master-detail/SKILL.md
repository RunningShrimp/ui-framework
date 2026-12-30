# {{SLICE}} (`master-detail`)

Ejectable Tier-3 responsive master-detail recipe installed via `forma add master-detail`.

## Exports

- `MasterDetailItem`, `MasterDetailState`: item selection, compact stack flag, and `WindowSizeClass::Compact` check.
- `MasterDetailView`: renders a `SplitPane` at `Medium`+ widths and collapses to a single-column list/detail stack at `Compact`.

## Wiring

Pass the active `WindowSizeClass` into `MasterDetailView::new`.
Bind `{prefix}:select:{idx}` to `MasterDetailState::select` and `{prefix}:back` to `MasterDetailState::back_to_list`.

## Running Behavior Tests After Ejection

`forma add` ejects `behavior_test.rs` to `tests/{{SLICE}}_behavior.rs`. Replace `#[path = "mod.rs"]` with `#[path = "../src/features/{{SLICE}}/mod.rs"]` (or replace `mod recipe;` with `use <your_crate>::features::{{SLICE}} as recipe;`) so the standalone integration test resolves your ejected module.
