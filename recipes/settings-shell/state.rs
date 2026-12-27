//! State container for the {{SLICE}} settings & onboarding shell recipe.

/// Tracks active wizard step and responsive row stacking for settings views.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SettingsShellState {
    /// Total number of steps in the onboarding wizard.
    pub step_count: usize,
    /// Current 0-indexed wizard step.
    pub current_step: usize,
    /// Whether rows should stack vertically for narrow viewports.
    pub stacked: bool,
}

impl Default for SettingsShellState {
    fn default() -> Self {
        Self::new(3)
    }
}

impl SettingsShellState {
    /// Create settings shell state with at least one wizard step.
    #[must_use]
    pub fn new(step_count: usize) -> Self {
        Self {
            step_count: step_count.max(1),
            current_step: 0,
            stacked: false,
        }
    }

    /// Advance to the next wizard step (clamped to the last step).
    pub fn next_step(&mut self) {
        self.current_step = (self.current_step + 1).min(self.step_count.saturating_sub(1));
    }

    /// Return to the previous wizard step (clamped to `0`).
    pub fn prev_step(&mut self) {
        self.current_step = self.current_step.saturating_sub(1);
    }

    /// Toggle vertical stacking for compact viewports.
    pub fn set_stacked(&mut self, stacked: bool) {
        self.stacked = stacked;
    }
}
