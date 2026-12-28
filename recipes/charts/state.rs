//! State container for the {{SLICE}} vector micro-charts recipe.

/// Tracks rolling sample window capacity and optional focused series index.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChartsState {
    /// Maximum samples retained by [`super::RealtimeSparkline`].
    pub sample_capacity: usize,
    /// Optional highlighted series index in multi-series views.
    pub selected_series: Option<usize>,
}

impl Default for ChartsState {
    fn default() -> Self {
        Self {
            sample_capacity: 64,
            selected_series: None,
        }
    }
}

impl ChartsState {
    /// Create default chart state with a 64-sample rolling window.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Update rolling sample window capacity (clamped to at least 2).
    pub fn set_sample_capacity(&mut self, capacity: usize) {
        self.sample_capacity = capacity.max(2);
    }

    /// Select or clear the highlighted series index.
    pub fn select_series(&mut self, index: Option<usize>) {
        self.selected_series = index;
    }
}
