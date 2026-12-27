//! CRUD DataTable domain recipe (`FilterBar` + `DataTable` + `Pagination` + HITL delete).
//!
//! Feature slice: {{SLICE}}

pub mod state;
pub mod view;

pub use state::{CrudRow, CrudTableState};
pub use view::CrudTableView;
