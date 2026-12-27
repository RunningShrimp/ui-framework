//! State container for the {{SLICE}} CRUD table recipe.

use std::collections::BTreeSet;

use forma_design::PaginationState;
use forma_kernel::{ApprovalRequestId, FormaError, HitlApprovalProof, HitlLedger, InputSource};

/// Single table record owned by the CRUD slice.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CrudRow {
    /// Stable record identifier.
    pub id: String,
    /// Display columns aligned with the table header.
    pub cells: Vec<String>,
}

impl CrudRow {
    /// Create a new table record.
    #[must_use]
    pub fn new(id: impl Into<String>, cells: Vec<String>) -> Self {
        Self {
            id: id.into(),
            cells,
        }
    }
}

/// Filter, selection, pagination, and pending HITL delete state for the CRUD slice.
#[derive(Clone, Debug)]
pub struct CrudTableState {
    /// Column headings rendered in the `DataTable` header.
    pub columns: Vec<String>,
    /// All backing records before filtering and pagination.
    pub rows: Vec<CrudRow>,
    /// Active filter tags shown in `FilterBar`.
    pub filters: Vec<String>,
    /// Multi-selected row indices relative to the current filtered view.
    pub selected_rows: BTreeSet<usize>,
    /// Current sort column index and ascending flag.
    pub sort_col: Option<(usize, bool)>,
    /// Pagination state machine.
    pub pagination: PaginationState,
    /// Pending HITL approval request ID for destructive row deletion (`EI-07`).
    pub pending_delete: Option<ApprovalRequestId>,
}

impl CrudTableState {
    /// Create a new CRUD table state with the given columns, rows, and page size.
    #[must_use]
    pub fn new(columns: Vec<String>, rows: Vec<CrudRow>, page_size: usize) -> Self {
        let count = rows.len();
        Self {
            columns,
            rows,
            filters: Vec::new(),
            selected_rows: BTreeSet::new(),
            sort_col: None,
            pagination: PaginationState::new(count, page_size),
            pending_delete: None,
        }
    }

    /// Add a filter tag and reset pagination to page 1.
    pub fn add_filter(&mut self, tag: impl Into<String>) {
        let tag = tag.into();
        if !tag.is_empty() && !self.filters.contains(&tag) {
            self.filters.push(tag);
            self.sync_pagination();
            self.pagination.go_to(1);
        }
    }

    /// Remove a filter tag by index and re-clamp pagination.
    pub fn remove_filter(&mut self, index: usize) {
        if index < self.filters.len() {
            self.filters.remove(index);
            self.sync_pagination();
        }
    }

    /// Toggle multi-selection on a row index.
    pub fn toggle_select(&mut self, row_index: usize) {
        if !self.selected_rows.remove(&row_index) {
            self.selected_rows.insert(row_index);
        }
    }

    /// Return rows matching all active case-insensitive substring filters.
    #[must_use]
    pub fn filtered_rows(&self) -> Vec<CrudRow> {
        if self.filters.is_empty() {
            return self.rows.clone();
        }
        self.rows
            .iter()
            .filter(|row| {
                self.filters.iter().all(|f| {
                    let needle = f.to_ascii_lowercase();
                    row.cells
                        .iter()
                        .any(|c| c.to_ascii_lowercase().contains(&needle))
                })
            })
            .cloned()
            .collect()
    }

    /// Return the visible slice of cell vectors for the current page.
    #[must_use]
    pub fn page_cells(&self) -> Vec<Vec<String>> {
        let filtered = self.filtered_rows();
        let (start, end) = self.pagination.slice_range();
        let safe_end = end.min(filtered.len());
        let safe_start = start.min(safe_end);
        filtered[safe_start..safe_end]
            .iter()
            .map(|r| r.cells.clone())
            .collect()
    }

    /// Request human-in-the-loop approval before deleting selected rows (`EI-07`).
    ///
    /// # Errors
    /// Returns [`FormaError`] if the ledger rejects the approval request.
    pub fn request_delete_selected(
        &mut self,
        ledger: &mut HitlLedger,
    ) -> Result<ApprovalRequestId, FormaError> {
        let req_id = ledger.request_approval("crud.row.delete")?;
        self.pending_delete = Some(req_id);
        Ok(req_id)
    }

    /// Confirm and execute deletion of selected rows strictly from [`InputSource::Human`].
    ///
    /// # Errors
    /// Returns [`FormaError::HitlApprovalRequired`] if no pending request exists or
    /// `source != InputSource::Human`.
    pub fn confirm_delete_selected(
        &mut self,
        ledger: &mut HitlLedger,
        source: InputSource,
    ) -> Result<HitlApprovalProof, FormaError> {
        let Some(req_id) = self.pending_delete else {
            return Err(FormaError::HitlApprovalRequired {
                tool: String::from("crud.row.delete"),
            });
        };
        let proof = ledger.confirm(req_id, source)?;
        ledger.redeem(&proof)?;
        let selected_ids: BTreeSet<String> = self
            .filtered_rows()
            .into_iter()
            .enumerate()
            .filter_map(|(idx, row)| self.selected_rows.contains(&idx).then_some(row.id))
            .collect();
        self.rows.retain(|row| !selected_ids.contains(&row.id));
        self.selected_rows.clear();
        self.pending_delete = None;
        self.sync_pagination();
        Ok(proof)
    }

    fn sync_pagination(&mut self) {
        let filtered_len = self.filtered_rows().len();
        self.pagination.set_total_items(filtered_len);
    }
}
