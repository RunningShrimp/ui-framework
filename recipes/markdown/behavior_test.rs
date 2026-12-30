//! Behavior tests for the {{SLICE}} Markdown view recipe.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_kernel::Role;
use forma_layout::Size;
use forma_runtime::FrameEngine;
use forma_rust_dsl::prelude::{View, mount, sync_semantics};

// When ejected to `tests/{{SLICE}}_behavior.rs`, replace `#[path = "mod.rs"]`
// with `#[path = "../src/features/{{SLICE}}/mod.rs"]` (or replace `mod recipe;`
// with `use <your_crate>::features::{{SLICE}} as recipe;`).
#[allow(dead_code, unused_imports)]
#[path = "mod.rs"]
mod recipe;
use recipe::{MarkdownBlock, MarkdownView, parse_inline_markdown, parse_markdown_blocks};

#[test]
fn markdown_inline_spans_preserved() {
    let src = "Use **bold**, *italic*, `code`, and [Forma](https://forma.ui).";
    let parsed = parse_inline_markdown(src, 14.0);
    assert_eq!(parsed.plain, "Use bold, italic, code, and Forma.");
    assert_eq!(parsed.spans.len(), 4);
    assert_eq!(parsed.spans[0].weight, 700);
    assert!(parsed.spans[1].italic);
    assert!(parsed.spans[2].background.is_some());
    assert!(parsed.spans[3].underline);
    assert_eq!(
        parsed.links,
        vec![("Forma".to_owned(), "https://forma.ui".to_owned())]
    );
}

#[test]
fn markdown_view_parses_blocks_utf8_inline_and_mounts_semantic_roles() {
    let src = "# FormaUI Spec\n- Fast kernel\n- Zero deps\n> Plain quote\n> [!NOTE]\n> Uses **bold** *italic* `code` [doc](https://forma.ui).\n```rust\nfn run() {}\n```";
    let blocks = parse_markdown_blocks(src);
    assert_eq!(blocks.len(), 6);
    assert!(matches!(
        &blocks[5],
        MarkdownBlock::CodeBlock { language, code } if language == "rust" && code == "fn run() {}"
    ));
    let parsed = parse_inline_markdown(
        "支持 **粗体**、*斜体*、`cargo test` 与 [文档](https://forma.ui) *未闭合",
        14.0,
    );
    assert_eq!(parsed.spans.len(), 4);
    assert_eq!(
        parsed.links,
        vec![("文档".to_owned(), "https://forma.ui".to_owned())]
    );
    let mut engine = FrameEngine::new(Size {
        width: 720.0,
        height: 600.0,
    });
    let mounted = mount(
        &mut engine,
        None,
        &View::from(MarkdownView::new("Spec", src)),
    )
    .unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    let roles: Vec<Role> = mounted.semantics.iter().map(|s| s.role).collect();
    for r in [Role::Heading, Role::List, Role::ListItem, Role::Alert] {
        assert!(roles.contains(&r), "missing {r:?}");
    }
}
