//! Behavior tests for the {{SLICE}} CRUD table recipe.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_kernel::{FormaError, HitlLedger, InputSource};

use super::state::{CrudRow, CrudTableState};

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
    state.toggle_select(0);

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
}
