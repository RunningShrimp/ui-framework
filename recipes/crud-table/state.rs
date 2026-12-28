//! State container for the {{SLICE}} CRUD table recipe.

use std::collections::BTreeSet;

use forma_design::PaginationState;
use forma_kernel::{FormaError, InputSource};
use forma_runtime::{ApprovalRequestId, HitlApprovalProof, HitlLedger};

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
    /// Multi-selected stable row IDs (never positional indices, avoiding page/filter aliasing).
    pub selected_ids: BTreeSet<String>,
    /// Current sort column index and ascending flag.
    pub sort_col: Option<(usize, bool)>,
    /// Pagination state machine.
    pub pagination: PaginationState,
    /// Pending HITL approval request paired with the immutable snapshot of row IDs approved (`EI-07`).
    pub pending_delete: Option<(ApprovalRequestId, BTreeSet<String>)>,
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
            selected_ids: BTreeSet::new(),
            sort_col: None,
            pagination: PaginationState::new(count, page_size),
            pending_delete: None,
        }
    }

    /// Add a filter tag, prune hidden selections, and reset pagination to page 1.
    pub fn add_filter(&mut self, tag: impl Into<String>) {
        let tag = tag.into();
        if !tag.is_empty() && !self.filters.contains(&tag) {
            self.filters.push(tag);
            self.prune_hidden_selections();
            self.sync_pagination();
            self.pagination.go_to(1);
        }
    }

    /// Remove a filter tag by index, prune stale selections, and re-clamp pagination.
    pub fn remove_filter(&mut self, index: usize) {
        if index < self.filters.len() {
            self.filters.remove(index);
            self.prune_hidden_selections();
            self.sync_pagination();
        }
    }

    /// Toggle multi-selection by stable row ID (ignores unknown IDs when adding).
    pub fn toggle_select_id(&mut self, id: &str) {
        if !self.selected_ids.remove(id) && self.rows.iter().any(|row| row.id == id) {
            self.selected_ids.insert(id.to_owned());
        }
    }

    /// Toggle multi-selection using a local `0..page_len` row index from the current visible page.
    pub fn toggle_select_page_row(&mut self, page_row_index: usize) {
        let id = self
            .page_rows()
            .get(page_row_index)
            .map(|row| row.id.clone());
        if let Some(id) = id {
            self.toggle_select_id(&id);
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

    /// Return the visible slice of [`CrudRow`] records for the current page.
    #[must_use]
    pub fn page_rows(&self) -> Vec<CrudRow> {
        let filtered = self.filtered_rows();
        let (start, end) = self.pagination.slice_range();
        let safe_end = end.min(filtered.len());
        let safe_start = start.min(safe_end);
        filtered[safe_start..safe_end].to_vec()
    }

    /// Return the visible slice of cell vectors for the current page.
    #[must_use]
    pub fn page_cells(&self) -> Vec<Vec<String>> {
        self.page_rows().into_iter().map(|r| r.cells).collect()
    }

    /// Map [`Self::selected_ids`] onto local `0..page_len` indices for `DataTable::selectable`.
    #[must_use]
    pub fn page_selected_indices(&self) -> BTreeSet<usize> {
        self.page_rows()
            .into_iter()
            .enumerate()
            .filter_map(|(idx, row)| self.selected_ids.contains(&row.id).then_some(idx))
            .collect()
    }

    /// Request human-in-the-loop approval for deleting the currently selected rows (`EI-07`).
    ///
    /// Snapshots [`Self::selected_ids`] at request time so later selection or filter edits
    /// cannot swap the approved deletion target.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] when no rows are selected, or forwards
    /// ledger errors from [`HitlLedger::request_approval`].
    pub fn request_delete_selected(
        &mut self,
        ledger: &mut HitlLedger,
    ) -> Result<ApprovalRequestId, FormaError> {
        if self.selected_ids.is_empty() {
            return Err(FormaError::InvalidOperation {
                reason: String::from("no rows selected for deletion"),
            });
        }
        let snapshot = self.selected_ids.clone();
        let req_id = ledger.request_approval("crud.row.delete")?;
        self.pending_delete = Some((req_id, snapshot));
        Ok(req_id)
    }

    /// Confirm and execute deletion strictly for the snapshotted row IDs bound to the
    /// pending approval request, requiring [`InputSource::Human`].
    ///
    /// # Errors
    /// Returns [`FormaError::HitlApprovalRequired`] if no pending request exists or
    /// `source != InputSource::Human`.
    pub fn confirm_delete_selected(
        &mut self,
        ledger: &mut HitlLedger,
        source: InputSource,
    ) -> Result<HitlApprovalProof, FormaError> {
        let Some((req_id, snapshot)) = self.pending_delete.clone() else {
            return Err(FormaError::HitlApprovalRequired {
                tool: String::from("crud.row.delete"),
            });
        };
        let proof = ledger.confirm(req_id, source)?;
        ledger.redeem(&proof)?;
        self.rows.retain(|row| !snapshot.contains(&row.id));
        self.selected_ids.retain(|id| !snapshot.contains(id));
        self.pending_delete = None;
        self.sync_pagination();
        Ok(proof)
    }

    fn prune_hidden_selections(&mut self) {
        let visible_ids: BTreeSet<String> =
            self.filtered_rows().into_iter().map(|r| r.id).collect();
        self.selected_ids.retain(|id| visible_ids.contains(id));
    }

    fn sync_pagination(&mut self) {
        let filtered_len = self.filtered_rows().len();
        self.pagination.set_total_items(filtered_len);
    }
}
