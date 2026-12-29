//! Behavior tests for the {{SLICE}} CRUD table recipe.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;

use forma_kernel::{FormaError, InputSource};
use forma_runtime::HitlLedger;

// When ejected to `tests/{{SLICE}}_behavior.rs`, replace `#[path = "mod.rs"]`
// with `#[path = "../src/features/{{SLICE}}/mod.rs"]` (or replace `mod recipe;`
// with `use <your_crate>::features::{{SLICE}} as recipe;`).
#[allow(dead_code, unused_imports)]
#[path = "mod.rs"]
mod recipe;
use recipe::state::{CrudRow, CrudTableState};

#[test]
fn crud_table_filters_paginates_and_requires_human_delete() {
    let rows = vec![
        CrudRow::new("r1", vec!["Alpha".into(), "Active".into()]),
        CrudRow::new("r2", vec!["Beta".into(), "Paused".into()]),
        CrudRow::new("r3", vec!["Gamma".into(), "Active".into()]),
    ];
    let mut state = CrudTableState::new(vec!["Name".into(), "Status".into()], rows, 2);
    assert_eq!(state.page_cells().len(), 2);

    state.add_filter("Active");
    assert_eq!(state.filtered_rows().len(), 2);
    state.toggle_select_page_row(0);
    assert!(state.selected_ids.contains("r1"));

    let mut ledger = HitlLedger::new();
    let _req = state.request_delete_selected(&mut ledger).unwrap();
    let err = state
        .confirm_delete_selected(&mut ledger, InputSource::Agent)
        .unwrap_err();
    assert!(matches!(err, FormaError::HitlApprovalRequired { .. }));
    assert_eq!(state.rows.len(), 3);

    let _proof = state
        .confirm_delete_selected(&mut ledger, InputSource::Human)
        .unwrap();
    assert_eq!(state.rows.len(), 2);
    assert!(state.rows.iter().all(|row| row.id != "r1"));
}

#[test]
fn crud_table_selection_does_not_alias_across_pages_or_filters() {
    let rows = vec![
        CrudRow::new("r1", vec!["Alpha".into(), "Paused".into()]),
        CrudRow::new("r2", vec!["Beta".into(), "Paused".into()]),
        CrudRow::new("r3", vec!["Gamma".into(), "Active".into()]),
        CrudRow::new("r4", vec!["Delta".into(), "Active".into()]),
    ];
    let mut state = CrudTableState::new(vec!["Name".into(), "Status".into()], rows, 2);

    // Select r1 on page 1; moving to page 2 must NOT highlight local row 0 (r3).
    state.toggle_select_page_row(0);
    assert_eq!(state.page_selected_indices(), BTreeSet::from([0]));
    state.pagination.go_to(2);
    assert!(state.page_selected_indices().is_empty());

    // Select r3 on page 2 via local index 0; both stable IDs stay tracked independently.
    state.toggle_select_page_row(0);
    assert_eq!(state.page_selected_indices(), BTreeSet::from([0]));
    assert_eq!(
        state.selected_ids,
        BTreeSet::from([String::from("r1"), String::from("r3")])
    );

    // Filtering to "Active" prunes hidden r1 and keeps r3 mapped to local index 0.
    state.add_filter("Active");
    assert_eq!(state.selected_ids, BTreeSet::from([String::from("r3")]));
    assert_eq!(state.page_selected_indices(), BTreeSet::from([0]));
    assert_eq!(state.page_rows()[0].id, "r3");
}

#[test]
fn crud_table_hitl_delete_rejects_empty_and_binds_snapshot() {
    let rows = vec![
        CrudRow::new("r1", vec!["Alpha".into(), "Active".into()]),
        CrudRow::new("r2", vec!["Beta".into(), "Active".into()]),
        CrudRow::new("r3", vec!["Gamma".into(), "Paused".into()]),
    ];
    let mut state = CrudTableState::new(vec!["Name".into(), "Status".into()], rows, 2);
    let mut ledger = HitlLedger::new();

    // Empty selection must be rejected before creating an approval request.
    let empty_err = state.request_delete_selected(&mut ledger).unwrap_err();
    assert!(matches!(empty_err, FormaError::InvalidOperation { .. }));
    assert!(state.pending_delete.is_none());
    assert_eq!(ledger.pending_len(), 0);

    // Snapshot r1 at request time, then swap selection to r2 and filter before confirm.
    state.toggle_select_id("r1");
    let _req = state.request_delete_selected(&mut ledger).unwrap();
    state.toggle_select_id("r1");
    state.toggle_select_id("r2");
    state.add_filter("Paused");

    // Agent confirmation must fail without mutating rows or consuming pending_delete.
    let agent_err = state
        .confirm_delete_selected(&mut ledger, InputSource::Agent)
        .unwrap_err();
    assert!(matches!(agent_err, FormaError::HitlApprovalRequired { .. }));
    assert_eq!(state.rows.len(), 3);
    assert!(state.pending_delete.is_some());

    // Human confirmation deletes strictly the snapshotted r1, NOT r2.
    let _proof = state
        .confirm_delete_selected(&mut ledger, InputSource::Human)
        .unwrap();
    assert!(state.pending_delete.is_none());
    let remaining_ids: Vec<&str> = state.rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(remaining_ids, vec!["r2", "r3"]);
}
