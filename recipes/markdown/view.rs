//! Markdown block/inline parser and semantic view builder for the {{SLICE}} recipe.
//!
//! Fenced code blocks preserve their raw fence language tag (`String`) so hosts
//! can highlight lines externally via `packages/forma-syntax` and
//! `CodeView::highlighted_lines`.

use forma_kernel::{ColorRole, Role};
use forma_rust_dsl::prelude::{BadgeTone, CodeView, Direction, Element, RichSpan, Text, View};

/// Parsed inline Markdown result (plain text + UTF-8 byte-offset `RichSpan`s + links).
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedInline {
    /// Plain text with inline markers stripped.
    pub plain: String,
    /// Inline style spans whose byte offsets align with `plain`.
    pub spans: Vec<RichSpan>,
    /// Extracted `(label, url)` hyperlinks.
    pub links: Vec<(String, String)>,
}

/// Parse inline Markdown (`**bold**`, `*italic*`, `` `code` ``, `[label](url)`).
///
/// Unclosed delimiters remain literal text and slicing always respects UTF-8 boundaries.
#[must_use]
pub fn parse_inline_markdown(source: &str, base_size: f32) -> ParsedInline {
    let (mut plain, mut spans, mut links, mut pos) = (
        String::with_capacity(source.len()),
        Vec::new(),
        Vec::new(),
        0_usize,
    );
    while pos < source.len() {
        let rest = &source[pos..];
        let mut push_span = |content: &str,
                             weight: u16,
                             color: Option<[u8; 4]>,
                             italic: bool,
                             underline: bool,
                             background: Option<[u8; 4]>| {
            let start = plain.len() as u32;
            plain.push_str(content);
            spans.push(RichSpan {
                start,
                end: plain.len() as u32,
                weight,
                size: base_size,
                color,
                italic,
                underline,
                background,
            });
        };
        if let Some(a) = rest.strip_prefix("**")
            && let Some(e) = a.find("**")
            && e > 0
        {
            push_span(&a[..e], 700, None, false, false, None);
            pos += e + 4;
        } else if let Some(a) = rest.strip_prefix('*')
            && !a.starts_with('*')
            && let Some(e) = a.find('*')
            && e > 0
        {
            push_span(&a[..e], 400, None, true, false, None);
            pos += e + 2;
        } else if let Some(a) = rest.strip_prefix('`')
            && let Some(e) = a.find('`')
            && e > 0
        {
            push_span(&a[..e], 500, None, false, false, Some([229, 231, 235, 255]));
            pos += e + 2;
        } else if let Some(a) = rest.strip_prefix('[')
            && let Some(m) = a.find("](")
            && m > 0
            && let Some(c) = a[m + 2..].find(')')
        {
            let (label, url) = (&a[..m], &a[m + 2..m + 2 + c]);
            push_span(label, 400, Some([29, 78, 216, 255]), false, true, None);
            links.push((label.to_owned(), url.to_owned()));
            pos += m + c + 4;
        } else if let Some(ch) = rest.chars().next() {
            plain.push(ch);
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    ParsedInline {
        plain,
        spans,
        links,
    }
}

fn inline_text(source: &str, base_size: f32, caption: bool, color_role: ColorRole) -> Text {
    let parsed = parse_inline_markdown(source, base_size);
    let node = if caption {
        Text::caption(parsed.plain)
    } else {
        Text::new(parsed.plain)
    }
    .color_role(color_role);
    if parsed.spans.is_empty() {
        node
    } else {
        node.spans(parsed.spans)
    }
}

/// Parsed block-level Markdown node.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MarkdownBlock {
    /// Heading (`#` / `##` / `###`, level `1..=3`).
    Heading {
        /// Heading level.
        level: u8,
        /// Heading text.
        text: String,
    },
    /// Unordered list item.
    ListItem(String),
    /// Blockquote line.
    Blockquote(String),
    /// GitHub-style alert callout (`[!NOTE]` / `[!WARNING]` / `[!IMPORTANT]`).
    Callout {
        /// Callout kind label.
        kind: String,
        /// Semantic tone.
        tone: BadgeTone,
        /// Body text.
        body: String,
    },
    /// Fenced code block preserving the raw fence language tag for external highlighters.
    CodeBlock {
        /// Trimmed fence tag (e.g. `"rust"`, `"ts"`, or `""`).
        language: String,
        /// Raw code content.
        code: String,
    },
    /// Paragraph line.
    Paragraph(String),
}

/// Parse block-level Markdown into [`MarkdownBlock`] entries without external dependencies.
#[must_use]
pub fn parse_markdown_blocks(source: &str) -> Vec<MarkdownBlock> {
    let mut blocks = Vec::new();
    let mut lines = source.lines().peekable();
    while let Some(line) = lines.next() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Some(rest) = t.strip_prefix("```") {
            let mut code_lines = Vec::new();
            for next in lines.by_ref() {
                if next.trim_start().starts_with("```") {
                    break;
                }
                code_lines.push(next);
            }
            blocks.push(MarkdownBlock::CodeBlock {
                language: rest.trim().to_owned(),
                code: code_lines.join("\n"),
            });
        } else if let Some(h) = t.strip_prefix("### ") {
            blocks.push(MarkdownBlock::Heading {
                level: 3,
                text: h.to_owned(),
            });
        } else if let Some(h) = t.strip_prefix("## ") {
            blocks.push(MarkdownBlock::Heading {
                level: 2,
                text: h.to_owned(),
            });
        } else if let Some(h) = t.strip_prefix("# ") {
            blocks.push(MarkdownBlock::Heading {
                level: 1,
                text: h.to_owned(),
            });
        } else if let Some(item) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            blocks.push(MarkdownBlock::ListItem(item.to_owned()));
        } else if let Some(q) = t.strip_prefix('>').map(str::trim) {
            let marker = match q {
                "[!NOTE]" => Some(("NOTE", BadgeTone::Info)),
                "[!WARNING]" => Some(("WARNING", BadgeTone::Warning)),
                "[!IMPORTANT]" => Some(("IMPORTANT", BadgeTone::Accent)),
                _ => None,
            };
            if let Some((kind, tone)) = marker {
                let mut body = Vec::new();
                while let Some(nq) = lines.peek().and_then(|p| p.trim().strip_prefix('>')) {
                    body.push(nq.trim().to_owned());
                    lines.next();
                }
                blocks.push(MarkdownBlock::Callout {
                    kind: kind.to_owned(),
                    tone,
                    body: body.join(" "),
                });
            } else {
                blocks.push(MarkdownBlock::Blockquote(q.to_owned()));
            }
        } else {
            blocks.push(MarkdownBlock::Paragraph(t.to_owned()));
        }
    }
    blocks
}

/// Semantic Markdown document view (headings, lists, blockquotes, callouts, fenced code).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MarkdownView {
    /// Accessible name.
    pub name: String,
    /// Raw Markdown source text.
    pub source: String,
    /// Whether fenced code blocks show line numbers.
    pub code_line_numbers: bool,
}

impl MarkdownView {
    /// Create a Markdown document view.
    #[must_use]
    pub fn new(name: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            source: source.into(),
            code_line_numbers: true,
        }
    }

    /// Toggle line numbers on rendered fenced code blocks.
    #[must_use]
    pub fn code_line_numbers(mut self, enabled: bool) -> Self {
        self.code_line_numbers = enabled;
        self
    }

    /// Expand into a vertical semantic [`Element`] document tree.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut root = Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Column)
            .with_gap(8.0);
        let mut list_buf: Vec<String> = Vec::new();
        let flush = |root: &mut Element, items: &mut Vec<String>| {
            if items.is_empty() {
                return;
            }
            let list = items.drain(..).fold(
                Element::new(Role::List, "Markdown List")
                    .direction(Direction::Column)
                    .with_gap(3.0)
                    .padding_xy(8.0, 2.0),
                |l, item| {
                    l.push(Element::new(Role::ListItem, item.clone()).push(inline_text(
                        &format!("- {item}"),
                        14.0,
                        false,
                        ColorRole::Text,
                    )))
                },
            );
            *root = root.clone().push(list);
        };
        for block in parse_markdown_blocks(&self.source) {
            if !matches!(block, MarkdownBlock::ListItem(_)) {
                flush(&mut root, &mut list_buf);
            }
            match block {
                MarkdownBlock::Heading { level, text } => {
                    let tn = if level <= 1 {
                        Text::title(text.clone())
                    } else {
                        Text::new(text.clone())
                    };
                    root = root.push(
                        Element::new(Role::Heading, text).push(tn.color_role(ColorRole::Text)),
                    );
                }
                MarkdownBlock::ListItem(item) => list_buf.push(item),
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
                            .push(inline_text(&text, 12.0, true, ColorRole::TextMuted)),
                    );
                }
                MarkdownBlock::Callout { kind, tone, body } => {
                    let sr = tone.stripe_role();
                    root = root.push(
                        Element::new(Role::Alert, format!("{kind} Callout"))
                            .direction(Direction::Row)
                            .with_gap(8.0)
                            .padding(10.0)
                            .radii([6.0; 4])
                            .fill_role(ColorRole::Surface)
                            .border_role(1.0, ColorRole::Border)
                            .push(Element::new(Role::Generic, "").width(4.0).fill_role(sr))
                            .push(
                                Element::column(2.0)
                                    .push(Text::caption(kind).color_role(sr))
                                    .push(inline_text(&body, 12.0, true, ColorRole::Text)),
                            ),
                    );
                }
                MarkdownBlock::CodeBlock { language: _, code } => {
                    root = root.push(
                        CodeView::new("Code Block", code)
                            .line_numbers(self.code_line_numbers)
                            .to_element(),
                    );
                }
                MarkdownBlock::Paragraph(text) => {
                    root = root.push(inline_text(&text, 14.0, false, ColorRole::Text))
                }
            }
        }
        flush(&mut root, &mut list_buf);
        root
    }
}

impl From<MarkdownView> for View {
    fn from(view: MarkdownView) -> Self {
        Self::Element(view.to_element())
    }
}
