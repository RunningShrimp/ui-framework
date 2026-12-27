//! State container for the {{SLICE}} AI chat streaming recipe.

/// Tracks draft prompt text, streaming state, and reasoning disclosure visibility.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ChatStreamState {
    /// Current draft message inside the prompt composer.
    pub draft: String,
    /// Whether assistant tokens are currently streaming.
    pub streaming: bool,
    /// Whether the reasoning trace accordion is expanded.
    pub show_thinking: bool,
}

impl ChatStreamState {
    /// Create a fresh idle chat stream state.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Begin streaming an assistant response.
    pub fn begin_stream(&mut self) {
        self.streaming = true;
    }

    /// Finish streaming an assistant response.
    pub fn finish_stream(&mut self) {
        self.streaming = false;
    }

    /// Toggle visibility of the reasoning disclosure.
    pub fn toggle_thinking(&mut self) {
        self.show_thinking = !self.show_thinking;
    }
}
