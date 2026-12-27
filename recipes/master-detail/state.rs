//! State container for the {{SLICE}} responsive master-detail recipe.

use forma_design::environment::WindowSizeClass;

/// Single selectable record in the master list pane.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MasterDetailItem {
    /// Stable record identifier.
    pub id: String,
    /// Primary list label.
    pub title: String,
    /// Short secondary summary line.
    pub summary: String,
    /// Detail body copy shown in the detail pane.
    pub body: String,
}

impl MasterDetailItem {
    /// Create a new master-detail item.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        summary: impl Into<String>,
        body: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            summary: summary.into(),
            body: body.into(),
        }
    }
}

/// Selection and compact-stack navigation state for the master-detail workspace.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MasterDetailState {
    /// Ordered list of items.
    pub items: Vec<MasterDetailItem>,
    /// Currently selected item index.
    pub selected: Option<usize>,
    /// Whether the detail pane is pushed on top in `Compact` stacked mode.
    pub detail_open_compact: bool,
    /// Normalized split ratio for wide `SplitPane` layouts (`0.1..=0.9`).
    pub split_ratio_pct: u8,
}

impl MasterDetailState {
    /// Create a master-detail state from an item collection.
    #[must_use]
    pub fn new(items: Vec<MasterDetailItem>) -> Self {
        let selected = (!items.is_empty()).then_some(0);
        Self {
            items,
            selected,
            detail_open_compact: false,
            split_ratio_pct: 36,
        }
    }

    /// Select an item by index and push the detail view when in `Compact` mode.
    pub fn select(&mut self, index: usize) {
        if index < self.items.len() {
            self.selected = Some(index);
            self.detail_open_compact = true;
        }
    }

    /// Pop back to the master list when in `Compact` stacked mode.
    pub fn back_to_list(&mut self) {
        self.detail_open_compact = false;
    }

    /// Returns `true` when the viewport collapses `SplitPane` into a single-column stack.
    #[must_use]
    pub fn is_stacked(size_class: WindowSizeClass) -> bool {
        matches!(size_class, WindowSizeClass::Compact)
    }

    /// Return the currently selected item, if any.
    #[must_use]
    pub fn active_item(&self) -> Option<&MasterDetailItem> {
        self.selected.and_then(|idx| self.items.get(idx))
    }
}
