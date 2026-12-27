//! Responsive master-detail recipe (`SplitPane` collapsing to a stack at `Compact`).
//!
//! Feature slice: {{SLICE}}

pub mod state;
pub mod view;

pub use state::{MasterDetailItem, MasterDetailState};
pub use view::MasterDetailView;
