//! Zero-dependency Markdown parser and semantic view recipe (`ADR-021` / `ADR-024`).
//!
//! Feature slice: {{SLICE}}
//!
//! Extracts `MarkdownView`, `MarkdownBlock`, `ParsedInline`,
//! `parse_inline_markdown`, and `parse_markdown_blocks` out of `forma-rust-dsl`.

pub mod state;
pub mod view;

pub use state::MarkdownState;
pub use view::{
    MarkdownBlock, MarkdownView, ParsedInline, parse_inline_markdown, parse_markdown_blocks,
};
