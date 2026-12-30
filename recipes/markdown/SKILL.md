# {{SLICE}} (`markdown`)

Ejectable Tier-3 Markdown parser and semantic document view installed via `forma add markdown`.

## Exports

- `MarkdownView`: renders headings, unordered lists, blockquotes, alert callouts, and fenced code blocks.
- `MarkdownBlock`: parsed block AST (`CodeBlock.language` preserves the raw fence tag).
- `ParsedInline`, `parse_inline_markdown`: UTF-8-safe inline parser producing `RichSpan` offsets and extracted hyperlinks.
- `parse_markdown_blocks`: block-level Markdown parser.
- `MarkdownState`: editable Markdown source and code line-number flag.

## Wiring

Pass fenced `MarkdownBlock::CodeBlock` contents through `packages/forma-syntax` and feed the resulting `Vec<Vec<RichSpan>>` into `CodeView::highlighted_lines(...)`.

## Running Behavior Tests After Ejection

`forma add` ejects `behavior_test.rs` to `tests/{{SLICE}}_behavior.rs`. Replace `#[path = "mod.rs"]` with `#[path = "../src/features/{{SLICE}}/mod.rs"]` (or replace `mod recipe;` with `use <your_crate>::features::{{SLICE}} as recipe;`) so the standalone integration test resolves your ejected module.
