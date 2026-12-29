# {{SLICE}} (`crud-table`)

Ejectable Tier-3 CRUD table recipe installed via `forma add crud-table`.

## Exports

- `CrudRow`, `CrudTableState`: filtering, stable-ID multi-selection (`selected_ids` mapped to local page indices via `page_selected_indices`), `PaginationState`, and snapshot-bound HITL delete ledger flow.
- `CrudTableView`: composes `FilterBar`, copy/delete toolbar (`IconId::Copy`), `DataTable`, and `Pagination`.

## Security Invariant (`EI-07`)

Destructive deletion rejects empty selections, snapshots the approved row IDs into `pending_delete` at request time (preventing TOCTOU target swaps across selection/filter changes), and executes strictly via `HitlLedger::confirm` with `InputSource::Human`.

## Running Behavior Tests After Ejection

`forma add` ejects `behavior_test.rs` to `tests/{{SLICE}}_behavior.rs`. Replace `#[path = "mod.rs"]` with `#[path = "../src/features/{{SLICE}}/mod.rs"]` (or replace `mod recipe;` with `use <your_crate>::features::{{SLICE}} as recipe;`) so the standalone integration test resolves your ejected module.
