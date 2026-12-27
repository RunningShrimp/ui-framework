//! 轻量零外依 Markdown 块级渲染控件(`MarkdownView`, ADR-021 Wave 8C)。

use forma_design::dlp::DefaultPack;
use forma_kernel::{ColorRole, Role, Stroke};

use crate::view::{Direction, Element, Text, View};
use crate::widgets::display::BadgeTone;
use crate::widgets::text_code::{CodeView, SyntaxLang};

/// 解析后的 Markdown 块级节点。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MarkdownBlock {
    /// 标题(`#`/`##`/`###`,级别 `1..=3`)。
    Heading {
        /// 标题级别。
        level: u8,
        /// 标题文本。
        text: String,
    },
    /// 无序列表项。
    ListItem(String),
    /// 引用块。
    Blockquote(String),
    /// GitHub 风格提示横幅(`[!NOTE]`/`[!WARNING]`/`[!IMPORTANT]`)。
    Callout {
        /// 提示类型标签。
        kind: String,
        /// 语义色调。
        tone: BadgeTone,
        /// 正文内容。
        body: String,
    },
    /// 围栏代码块。
    CodeBlock {
        /// 语法高亮语言。
        language: SyntaxLang,
        /// 代码内容。
        code: String,
    },
    /// 普通段落。
    Paragraph(String),
}

/// 轻量零外依 Markdown 块解析器。
#[must_use]
pub fn parse_markdown_blocks(source: &str) -> Vec<MarkdownBlock> {
    let mut blocks = Vec::new();
    let mut lines = source.lines().peekable();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("```") {
            let language = SyntaxLang::from_fence(rest);
            let mut code_lines = Vec::new();
            for next in lines.by_ref() {
                if next.trim_start().starts_with("```") {
                    break;
                }
                code_lines.push(next);
            }
            blocks.push(MarkdownBlock::CodeBlock {
                language,
                code: code_lines.join("\n"),
            });
            continue;
        }
        if let Some(h3) = trimmed.strip_prefix("### ") {
            blocks.push(MarkdownBlock::Heading {
                level: 3,
                text: h3.to_owned(),
            });
            continue;
        }
        if let Some(h2) = trimmed.strip_prefix("## ") {
            blocks.push(MarkdownBlock::Heading {
                level: 2,
                text: h2.to_owned(),
            });
            continue;
        }
        if let Some(h1) = trimmed.strip_prefix("# ") {
            blocks.push(MarkdownBlock::Heading {
                level: 1,
                text: h1.to_owned(),
            });
            continue;
        }
        if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            blocks.push(MarkdownBlock::ListItem(item.to_owned()));
            continue;
        }
        if let Some(quote) = trimmed.strip_prefix('>') {
            let q = quote.trim();
            if let Some((kind, tone)) = parse_callout_marker(q) {
                let mut body_parts = Vec::new();
                while let Some(peek) = lines.peek() {
                    if let Some(next_q) = peek.trim().strip_prefix('>') {
                        body_parts.push(next_q.trim().to_owned());
                        lines.next();
                    } else {
                        break;
                    }
                }
                blocks.push(MarkdownBlock::Callout {
                    kind: kind.to_owned(),
                    tone,
                    body: body_parts.join(" "),
                });
            } else {
                blocks.push(MarkdownBlock::Blockquote(q.to_owned()));
            }
            continue;
        }
        blocks.push(MarkdownBlock::Paragraph(trimmed.to_owned()));
    }
    blocks
}

fn parse_callout_marker(text: &str) -> Option<(&'static str, BadgeTone)> {
    match text {
        "[!NOTE]" => Some(("NOTE", BadgeTone::Info)),
        "[!WARNING]" => Some(("WARNING", BadgeTone::Warning)),
        "[!IMPORTANT]" => Some(("IMPORTANT", BadgeTone::Accent)),
        _ => None,
    }
}

/// Markdown 语义文档渲染组件(`MarkdownView`: 支持标题/列表/引用/Callout/围栏代码块)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MarkdownView {
    /// 无障碍名。
    pub name: String,
    /// Markdown 原文。
    pub source: String,
    /// 代码块是否显示行号。
    pub code_line_numbers: bool,
}

impl MarkdownView {
    /// 新建 Markdown 视图。
    #[must_use]
    pub fn new(name: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            source: source.into(),
            code_line_numbers: true,
        }
    }

    /// 设置围栏代码块是否显示行号。
    #[must_use]
    pub fn code_line_numbers(mut self, enabled: bool) -> Self {
        self.code_line_numbers = enabled;
        self
    }

    /// 展开为语义化 `Element` 纵排文档树(零硬编码反馈 RGB)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let blocks = parse_markdown_blocks(&self.source);
        let mut root = Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Column)
            .with_gap(8.0);
        let mut list_buf: Vec<String> = Vec::new();
        let flush_list = |root: &mut Element, items: &mut Vec<String>| {
            if items.is_empty() {
                return;
            }
            let mut list = Element::new(Role::List, "Markdown List")
                .direction(Direction::Column)
                .with_gap(3.0)
                .padding_xy(8.0, 2.0);
            for item in items.drain(..) {
                list = list.push(
                    Element::new(Role::ListItem, item.clone())
                        .push(Text::new(format!("- {item}")).color_role(ColorRole::Text)),
                );
            }
            *root = root.clone().push(list);
        };

        for block in blocks {
            if !matches!(block, MarkdownBlock::ListItem(_)) {
                flush_list(&mut root, &mut list_buf);
            }
            match block {
                MarkdownBlock::Heading { level, text } => {
                    let text_node = if level <= 1 {
                        Text::title(text.clone())
                    } else {
                        Text::new(text.clone())
                    };
                    root = root.push(
                        Element::new(Role::Heading, text)
                            .push(text_node.color_role(ColorRole::Text)),
                    );
                }
                MarkdownBlock::ListItem(item) => {
                    list_buf.push(item);
                }
                MarkdownBlock::Blockquote(text) => {
                    root = root.push(
                        Element::new(Role::Generic, "Blockquote")
                            .direction(Direction::Row)
                            .with_gap(8.0)
                            .padding_xy(10.0, 6.0)
                            .fill_role(ColorRole::Surface)
                            .push(
                                Element::new(Role::Generic, "")
                                    .width(3.0)
                                    .fill_role(ColorRole::Border),
                            )
                            .push(Text::caption(text).color_role(ColorRole::TextMuted)),
                    );
                }
                MarkdownBlock::Callout { kind, tone, body } => {
                    let stripe_role = tone.stripe_role();
                    root = root.push(
                        Element::new(Role::Alert, format!("{kind} Callout"))
                            .direction(Direction::Row)
                            .with_gap(8.0)
                            .padding(10.0)
                            .radii([6.0; 4])
                            .fill_role(ColorRole::Surface)
                            .border(Stroke {
                                width: 1.0,
                                color: tokens.colors.border,
                            })
                            .push(
                                Element::new(Role::Generic, "")
                                    .width(4.0)
                                    .fill_role(stripe_role),
                            )
                            .push(
                                Element::column(2.0)
                                    .push(Text::caption(kind).color_role(stripe_role))
                                    .push(Text::caption(body).color_role(ColorRole::Text)),
                            ),
                    );
                }
                MarkdownBlock::CodeBlock { language, code } => {
                    root = root.push(
                        CodeView::new("Code Block", code)
                            .line_numbers(self.code_line_numbers)
                            .language(language),
                    );
                }
                MarkdownBlock::Paragraph(text) => {
                    root = root.push(Text::new(text).color_role(ColorRole::Text));
                }
            }
        }
        flush_list(&mut root, &mut list_buf);
        root
    }
}

impl From<MarkdownView> for View {
    fn from(value: MarkdownView) -> Self {
        View::Element(value.to_element())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::mount::{mount, sync_semantics};
    use forma_layout::Size;
    use forma_runtime::FrameEngine;

    #[test]
    fn markdown_view_parses_headings_lists_quotes_callouts_and_fenced_code() {
        let src = "\
# FormaUI Spec
- Fast kernel
- Zero deps
> Plain quote
> [!NOTE]
> Uses semantic ColorRole tokens.
```rust
fn run() {}
```";
        let blocks = parse_markdown_blocks(src);
        assert_eq!(blocks.len(), 6);
        assert!(matches!(blocks[0], MarkdownBlock::Heading { level: 1, .. }));
        assert!(matches!(blocks[1], MarkdownBlock::ListItem(_)));
        assert!(matches!(blocks[2], MarkdownBlock::ListItem(_)));
        assert!(matches!(blocks[3], MarkdownBlock::Blockquote(_)));
        assert!(matches!(
            blocks[4],
            MarkdownBlock::Callout {
                tone: BadgeTone::Info,
                ..
            }
        ));
        assert!(matches!(
            blocks[5],
            MarkdownBlock::CodeBlock {
                language: SyntaxLang::Rust,
                ..
            }
        ));

        let md = MarkdownView::new("Spec Doc", src);
        let mut engine = FrameEngine::new(Size {
            width: 720.0,
            height: 600.0,
        });
        let mounted = mount(&mut engine, None, &View::from(md)).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        let roles: Vec<Role> = mounted.semantics.iter().map(|s| s.role).collect();
        assert!(roles.contains(&Role::Heading));
        assert!(roles.contains(&Role::List));
        assert!(roles.contains(&Role::ListItem));
        assert!(roles.contains(&Role::Alert));
    }
}
