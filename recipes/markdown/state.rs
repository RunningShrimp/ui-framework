//! State container for the {{SLICE}} Markdown view recipe.

/// Stores editable Markdown source text and fenced code block display flags.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MarkdownState {
    /// Raw Markdown source text.
    pub source: String,
    /// Whether fenced code blocks display line numbers.
    pub code_line_numbers: bool,
}

impl Default for MarkdownState {
    fn default() -> Self {
        Self {
            source: String::new(),
            code_line_numbers: true,
        }
    }
}

impl MarkdownState {
    /// Create a Markdown state with line numbers enabled.
    #[must_use]
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            code_line_numbers: true,
        }
    }

    /// Replace the Markdown source text.
    pub fn set_source(&mut self, source: impl Into<String>) {
        self.source = source.into();
    }

    /// Toggle line numbers in rendered fenced code blocks.
    pub fn set_code_line_numbers(&mut self, enabled: bool) {
        self.code_line_numbers = enabled;
    }
}
