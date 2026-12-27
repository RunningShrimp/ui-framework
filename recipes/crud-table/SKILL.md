# {{SLICE}} (`crud-table`)

Ejectable Tier-3 CRUD table recipe installed via `forma add crud-table`.

## Exports

- `CrudRow`, `CrudTableState`: filtering, multi-selection, `PaginationState`, and HITL delete ledger flow.
- `CrudTableView`: composes `FilterBar`, copy/delete toolbar (`IconId::Copy`), `DataTable`, and `Pagination`.

## Security Invariant (`EI-07`)

Destructive deletion always goes through `HitlLedger::confirm` with `InputSource::Human`.
Never bypass `pending_delete` from automated or agent-triggered commands.
