//! Behavior tests for the {{SLICE}} responsive master-detail recipe.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_design::environment::WindowSizeClass;

// When ejected to `tests/{{SLICE}}_behavior.rs`, replace `#[path = "mod.rs"]`
// with `#[path = "../src/features/{{SLICE}}/mod.rs"]` (or replace `mod recipe;`
// with `use <your_crate>::features::{{SLICE}} as recipe;`).
#[allow(dead_code, unused_imports)]
#[path = "mod.rs"]
mod recipe;
use recipe::state::{MasterDetailItem, MasterDetailState};

#[test]
fn master_detail_collapses_only_at_compact_and_tracks_navigation() {
    assert!(MasterDetailState::is_stacked(WindowSizeClass::Compact));
    assert!(!MasterDetailState::is_stacked(WindowSizeClass::Medium));
    assert!(!MasterDetailState::is_stacked(WindowSizeClass::Expanded));

    let items = vec![
        MasterDetailItem::new("a1", "Alpha", "First record", "Alpha details"),
        MasterDetailItem::new("b2", "Beta", "Second record", "Beta details"),
    ];
    let mut state = MasterDetailState::new(items);
    assert_eq!(state.selected, Some(0));
    assert!(!state.detail_open_compact);

    state.select(1);
    assert_eq!(state.selected, Some(1));
    assert!(state.detail_open_compact);
    state.back_to_list();
    assert!(!state.detail_open_compact);
}
