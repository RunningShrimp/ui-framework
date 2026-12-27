//! 文本、代码与 Markdown 视图控件(合并 `markdown`, ADR-021 Wave 8C / `SPEC-V2-03-AC9`):
//! `SyntaxLang`、`CodeView`、`InlineEditableText`、
//! `ParsedInline`、`MarkdownBlock`、`MarkdownView`、`parse_inline_markdown`、`parse_markdown_blocks`。

use forma_kernel::{ColorRole, NodeId, Role};
use forma_runtime::{
    DiagnosticRange, DiagnosticSeverity, FrameEngine, HighlightLang, IncrementalHighlighter,
    SyntaxTheme, find_matching_bracket_for_lang,
};

use crate::view::{
    Align, Direction, Element, Input, LocalStateSpec, RichSpan, Text, TextKind, View,
};
use crate::widgets::CODE_HIGHLIGHTER_KEY;
use crate::widgets::display::BadgeTone;

/// 轻量零外依语法高亮语言预设。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum SyntaxLang {
    /// 纯文本(无着色)。
    #[default]
    Plain,
    /// Rust 语法关键词/注释/字符串着色。
    Rust,
    /// TypeScript/JavaScript 语法着色。
    TypeScript,
    /// Python 语法着色。
    Python,
    /// C / C++ 语法着色。
    Cpp,
    /// Go 语法着色。
    Go,
    /// JSON 键值/字符串/布尔/数字着色。
    Json,
    /// TOML 配置节/键/值着色。
    Toml,
}

impl SyntaxLang {
    /// 由围栏代码块语言标识解析枚举。
    #[must_use]
    pub fn from_fence(tag: &str) -> Self {
        Self::from_highlight_lang(HighlightLang::from_fence(tag))
    }
    /// 由文件扩展名解析枚举。
    #[must_use]
    pub fn from_extension(ext: &str) -> Self {
        Self::from_highlight_lang(HighlightLang::from_extension(ext))
    }
    /// 转换为底层增量高亮语言枚举。
    #[must_use]
    pub const fn to_highlight_lang(self) -> HighlightLang {
        match self {
            Self::Plain => HighlightLang::Plain,
            Self::Rust => HighlightLang::Rust,
            Self::TypeScript => HighlightLang::TypeScript,
            Self::Python => HighlightLang::Python,
            Self::Cpp => HighlightLang::Cpp,
            Self::Go => HighlightLang::Go,
            Self::Json => HighlightLang::Json,
            Self::Toml => HighlightLang::Toml,
        }
    }
    const fn from_highlight_lang(lang: HighlightLang) -> Self {
        match lang {
            HighlightLang::Plain => Self::Plain,
            HighlightLang::Rust => Self::Rust,
            HighlightLang::TypeScript => Self::TypeScript,
            HighlightLang::Python => Self::Python,
            HighlightLang::Cpp => Self::Cpp,
            HighlightLang::Go => Self::Go,
            HighlightLang::Json => Self::Json,
            HighlightLang::Toml => Self::Toml,
        }
    }
}

/// 等宽代码/令牌视图(`CodeView`: `NodeStateStore` 持久增量高亮、虚拟化窗口、诊断与括号匹配)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CodeView {
    /// 无障碍名。
    pub name: String,
    /// 代码文本。
    pub code: String,
    /// 是否显示右对齐行号槽。
    pub line_numbers: bool,
    /// 语法高亮语言。
    pub language: SyntaxLang,
    /// 语法高亮主题预设。
    pub theme: SyntaxTheme,
    /// 虚拟化起始行(0-indexed)。
    pub scroll_line: usize,
    /// 虚拟化可见行数(`None` = 全量渲染)。
    pub viewport_lines: Option<usize>,
    /// 当前活动行(0-indexed)。
    pub active_line: Option<usize>,
    /// 诊断信息列表。
    pub diagnostics: Vec<DiagnosticRange>,
    /// 搜索命中高亮查询词。
    pub search_query: String,
    /// 光标位置 `(line_idx, byte_col)`。
    pub cursor: Option<(usize, usize)>,
}

impl CodeView {
    /// 新建代码视图。
    #[must_use]
    pub fn new(name: impl Into<String>, code: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            code: code.into(),
            line_numbers: false,
            language: SyntaxLang::Plain,
            theme: SyntaxTheme::DarkPlus,
            scroll_line: 0,
            viewport_lines: None,
            active_line: None,
            diagnostics: Vec::new(),
            search_query: String::new(),
            cursor: None,
        }
    }
    /// 是否显示右对齐行号槽。
    #[must_use]
    pub fn line_numbers(mut self, enabled: bool) -> Self {
        self.line_numbers = enabled;
        self
    }
    /// 设置轻量语法高亮语言。
    #[must_use]
    pub fn language(mut self, lang: SyntaxLang) -> Self {
        self.language = lang;
        self
    }
    /// 设置语法高亮主题预设。
    #[must_use]
    pub fn theme(mut self, theme: SyntaxTheme) -> Self {
        self.theme = theme;
        self
    }
    /// 设置虚拟化滚动起始行(0-indexed)。
    #[must_use]
    pub fn scroll_line(mut self, line: usize) -> Self {
        self.scroll_line = line;
        self
    }
    /// 设置虚拟化可见行数上限。
    #[must_use]
    pub fn viewport_lines(mut self, count: Option<usize>) -> Self {
        self.viewport_lines = count;
        self
    }
    /// 设置当前活动高亮行(0-indexed)。
    #[must_use]
    pub fn active_line(mut self, line: Option<usize>) -> Self {
        self.active_line = line;
        self
    }
    /// 设置行内诊断信息。
    #[must_use]
    pub fn diagnostics(mut self, diagnostics: Vec<DiagnosticRange>) -> Self {
        self.diagnostics = diagnostics;
        self
    }
    /// 设置搜索命中高亮词。
    #[must_use]
    pub fn search_query(mut self, query: impl Into<String>) -> Self {
        self.search_query = query.into();
        self
    }
    /// 设置光标位置以启用匹配括号高亮。
    #[must_use]
    pub fn cursor(mut self, line_idx: usize, byte_col: usize) -> Self {
        self.cursor = Some((line_idx, byte_col));
        self
    }

    /// 返回某行在当前语言下对应的语义颜色角色(向后兼容查询)。
    #[must_use]
    pub fn line_color_role(&self, line: &str) -> ColorRole {
        let t = line.trim_start();
        let has_kw = |kws: &[&str]| kws.iter().any(|k| t.starts_with(k));
        match self.language {
            SyntaxLang::Plain => ColorRole::Text,
            SyntaxLang::Rust => {
                if t.starts_with("//") {
                    ColorRole::TextMuted
                } else if t.starts_with("#[") || t.starts_with("#!") {
                    ColorRole::Warning
                } else if has_kw(&[
                    "fn ", "pub ", "let ", "struct ", "enum ", "impl ", "use ", "match ",
                    "return ", "const ", "mod ", "if ", "else", "for ", "while ",
                ]) {
                    ColorRole::Accent
                } else if t.contains('"') {
                    ColorRole::Success
                } else {
                    ColorRole::Text
                }
            }
            SyntaxLang::TypeScript | SyntaxLang::Cpp | SyntaxLang::Go => {
                if t.starts_with("//") || t.starts_with("/*") {
                    ColorRole::TextMuted
                } else if has_kw(&[
                    "export ",
                    "import ",
                    "const ",
                    "let ",
                    "function ",
                    "func ",
                    "interface ",
                    "type ",
                    "return ",
                    "class ",
                    "struct ",
                    "if ",
                ]) {
                    ColorRole::Accent
                } else if t.contains('"') || t.contains('\'') || t.contains('`') {
                    ColorRole::Success
                } else {
                    ColorRole::Text
                }
            }
            SyntaxLang::Python | SyntaxLang::Toml => {
                if t.starts_with('#') {
                    ColorRole::TextMuted
                } else if t.starts_with('[') || t.starts_with('@') {
                    ColorRole::Warning
                } else if has_kw(&[
                    "def ", "class ", "import ", "from ", "return ", "if ", "for ", "while ",
                ]) {
                    ColorRole::Accent
                } else if t.contains('"') || t.contains('\'') {
                    ColorRole::Success
                } else {
                    ColorRole::Text
                }
            }
            SyntaxLang::Json => {
                if t.contains(':') && t.starts_with('"') {
                    ColorRole::Accent
                } else if t.starts_with('"') {
                    ColorRole::Success
                } else if t.starts_with("true")
                    || t.starts_with("false")
                    || t.starts_with("null")
                    || t.chars().next().is_some_and(|c| c.is_ascii_digit())
                {
                    ColorRole::Warning
                } else {
                    ColorRole::Text
                }
            }
        }
    }

    fn sync_cache(&self, cache: &mut IncrementalHighlighter, all_lines: &[String]) {
        let target_lang = self.language.to_highlight_lang();
        if cache.lang() == target_lang && cache.line_count() == all_lines.len() {
            for (idx, line) in all_lines.iter().enumerate() {
                if cache.line_text(idx) != Some(line.as_str()) {
                    cache.update_line(idx, line.clone());
                }
            }
        } else {
            record_set_document();
            cache.set_document(target_lang, all_lines.to_vec());
        }
    }

    fn build_shell(
        &self,
        all_lines: &[String],
        hl: Option<&IncrementalHighlighter>,
        defer: bool,
    ) -> Element {
        let total = all_lines.len();
        let gutter_w = total.max(1).to_string().len();
        let (caption_size, _, _) = TextKind::Caption.style();
        let default_fg = self.theme.style_for(forma_runtime::TokenKind::Plain).color;
        let target_lang = self.language.to_highlight_lang();
        let bracket = hl.and_then(|_| {
            self.cursor
                .and_then(|(l, c)| find_matching_bracket_for_lang(target_lang, all_lines, l, c))
        });
        let start = self.scroll_line.min(total);
        let end = self
            .viewport_lines
            .map_or(total, |c| start.saturating_add(c).min(total));
        let mut box_el = Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Column)
            .with_gap(2.0)
            .padding(10.0)
            .radii([6.0; 4])
            .border_role(1.0, ColorRole::Border)
            .fill(self.theme.editor_bg());
        if defer {
            box_el.local_state = Some(LocalStateSpec::CodeView {
                code: Box::new(self.clone()),
            });
        }
        for (idx, line_text) in all_lines.iter().enumerate().take(end).skip(start) {
            let mut code_node = Text::caption(line_text.clone()).color(default_fg);
            if let Some(h) = hl {
                let spans = h
                    .line_spans(
                        idx,
                        caption_size,
                        self.theme,
                        &self.diagnostics,
                        &self.search_query,
                        bracket,
                    )
                    .into_iter()
                    .map(|s| RichSpan {
                        start: s.start,
                        end: s.end,
                        weight: s.weight,
                        size: s.size,
                        color: s.color,
                        italic: s.italic,
                        underline: s.underline,
                        background: s.background,
                    })
                    .collect();
                code_node = code_node.spans(spans);
            }
            let is_active = self.active_line == Some(idx);
            if self.line_numbers || is_active {
                let mut row = Element::row(8.0).align(Align::Center);
                if is_active {
                    row = row.fill(self.theme.active_line_bg()).radii([3.0; 4]);
                }
                if self.line_numbers {
                    if let Some(sev) = self
                        .diagnostics
                        .iter()
                        .filter(|d| d.line == idx)
                        .map(|d| d.severity)
                        .max()
                    {
                        let dot_color = match sev {
                            DiagnosticSeverity::Error => [244, 71, 71, 255],
                            DiagnosticSeverity::Warning => [234, 179, 8, 255],
                            DiagnosticSeverity::Info => [55, 148, 255, 255],
                        };
                        row = row.push(
                            Element::new(Role::Generic, format!("Line {} diagnostic", idx + 1))
                                .width(6.0)
                                .height(6.0)
                                .radii([3.0; 4])
                                .fill(dot_color),
                        );
                    }
                    row = row.push(
                        Text::caption(format!("{:>width$}", idx + 1, width = gutter_w))
                            .color(self.theme.gutter_fg()),
                    );
                }
                box_el = box_el.push(row.push(code_node));
            } else {
                box_el = box_el.push(code_node);
            }
        }
        box_el
    }

    /// 展开为每可见行 1 个多 Span 富文本节点的虚拟化代码容器(同步构造临时缓存)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut cache = IncrementalHighlighter::new(self.language.to_highlight_lang());
        self.to_element_with_cache(&mut cache)
    }

    /// 复用持久 [`IncrementalHighlighter`] 缓存展开代码视图(语言与行数未变时仅 `update_line`)。
    #[must_use]
    pub fn to_element_with_cache(&self, cache: &mut IncrementalHighlighter) -> Element {
        let all_lines: Vec<String> = self.code.lines().map(ToOwned::to_owned).collect();
        self.sync_cache(cache, &all_lines);
        self.build_shell(&all_lines, Some(cache), false)
    }

    fn to_element_deferred(&self) -> Element {
        let all_lines: Vec<String> = self.code.lines().map(ToOwned::to_owned).collect();
        self.build_shell(&all_lines, None, true)
    }

    /// 由挂载管线调用:在 `NodeStateStore` 中持久化 [`IncrementalHighlighter`] 并增量更新富文本 span。
    pub(crate) fn sync_highlighter_in_store(&self, engine: &mut FrameEngine, root: NodeId) {
        let all_lines: Vec<String> = self.code.lines().map(ToOwned::to_owned).collect();
        let target_lang = self.language.to_highlight_lang();
        let (caption_size, caption_weight, caption_lh) = TextKind::Caption.style();
        let Ok(cache) =
            engine
                .state_store_mut()
                .get_or_insert_with(root, &CODE_HIGHLIGHTER_KEY, || {
                    IncrementalHighlighter::new(target_lang)
                })
        else {
            return;
        };
        self.sync_cache(cache, &all_lines);
        let bracket = self
            .cursor
            .and_then(|(l, c)| find_matching_bracket_for_lang(target_lang, &all_lines, l, c));
        let start = self.scroll_line.min(all_lines.len());
        let end = self.viewport_lines.map_or(all_lines.len(), |c| {
            start.saturating_add(c).min(all_lines.len())
        });
        let span_batches: Vec<(String, Vec<forma_layout::LeafSpan>)> = all_lines
            .iter()
            .enumerate()
            .take(end)
            .skip(start)
            .map(|(idx, line)| {
                let spans = cache
                    .line_spans(
                        idx,
                        caption_size,
                        self.theme,
                        &self.diagnostics,
                        &self.search_query,
                        bracket,
                    )
                    .into_iter()
                    .map(|s| {
                        forma_layout::LeafSpan::styled(
                            s.start,
                            s.end,
                            s.weight,
                            s.size,
                            s.color,
                            s.italic,
                            s.underline,
                            s.background,
                        )
                    })
                    .collect();
                (line.clone(), spans)
            })
            .collect();
        let Ok(children) = engine.tree().children(root) else {
            return;
        };
        for (child, (text, spans)) in children.into_iter().zip(span_batches) {
            let target = engine
                .tree()
                .children(child)
                .ok()
                .and_then(|sub| sub.last().copied())
                .unwrap_or(child);
            engine.set_leaf_rich_text(
                target,
                text,
                caption_size,
                caption_weight,
                Some(caption_lh),
                spans,
            );
        }
    }
}

impl From<CodeView> for View {
    fn from(value: CodeView) -> Self {
        View::Element(value.to_element_deferred())
    }
}

/// 原地可编辑文本(`InlineEditableText`: 查看态点击进入编辑,编辑态显示 `Input` + Save/Cancel)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InlineEditableText {
    /// 无障碍名。
    pub name: String,
    /// 当前文本值。
    pub value: String,
    /// 是否处于编辑态。
    pub editing: bool,
    /// 进入编辑态行动名。
    pub edit_action: Option<String>,
    /// 保存行动名。
    pub save_action: Option<String>,
    /// 取消行动名。
    pub cancel_action: Option<String>,
}

impl InlineEditableText {
    /// 新建原地可编辑文本。
    #[must_use]
    pub fn new(name: impl Into<String>, value: impl Into<String>, editing: bool) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
            editing,
            edit_action: None,
            save_action: None,
            cancel_action: None,
        }
    }
    /// 设置进入编辑态的行动名。
    #[must_use]
    pub fn edit_action(mut self, action: impl Into<String>) -> Self {
        self.edit_action = Some(action.into());
        self
    }
    /// 设置保存行动名。
    #[must_use]
    pub fn save_action(mut self, action: impl Into<String>) -> Self {
        self.save_action = Some(action.into());
        self
    }
    /// 设置取消行动名。
    #[must_use]
    pub fn cancel_action(mut self, action: impl Into<String>) -> Self {
        self.cancel_action = Some(action.into());
        self
    }
    /// 展开为查看态按钮行或编辑态输入框+保存/取消行。
    #[must_use]
    pub fn to_element(&self) -> Element {
        if self.editing {
            let mut save = Element::new(Role::Button, format!("Save {}", self.name))
                .padding_xy(8.0, 4.0)
                .radii([6.0; 4])
                .fill_role(ColorRole::Accent)
                .push(Text::caption("Save").color_role(ColorRole::OnAccent));
            if let Some(ref a) = self.save_action {
                save = save.action(a.clone());
            }
            let mut cancel = Element::new(Role::Button, format!("Cancel {}", self.name))
                .padding_xy(8.0, 4.0)
                .radii([6.0; 4])
                .fill_role(ColorRole::Surface)
                .push(Text::caption("Cancel").color_role(ColorRole::Text));
            if let Some(ref a) = self.cancel_action {
                cancel = cancel.action(a.clone());
            }
            Element::new(Role::Generic, self.name.clone())
                .direction(Direction::Row)
                .align(Align::Center)
                .flex_wrap(true)
                .with_gap(6.0)
                .push(Input::new(self.name.clone(), self.value.clone()))
                .push(save)
                .push(cancel)
        } else {
            let mut row = Element::new(Role::Button, format!("Edit {}: {}", self.name, self.value))
                .direction(Direction::Row)
                .align(Align::Center)
                .with_gap(8.0)
                .padding_xy(8.0, 4.0)
                .radii([6.0; 4])
                .fill_role(ColorRole::Surface)
                .push(Text::new(self.value.clone()).color_role(ColorRole::Text))
                .push(Text::caption("Edit").color_role(ColorRole::TextMuted));
            if let Some(ref a) = self.edit_action {
                row = row.action(a.clone());
            }
            row
        }
    }
}

/// 解析后的行内 Markdown 结果(纯文本 + UTF-8 精确偏移 `RichSpan` + 超链接表)。
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedInline {
    /// 剥离行内标记后的纯文本。
    pub plain: String,
    /// 行内样式 span 列表(字节偏移对齐 `plain`)。
    pub spans: Vec<RichSpan>,
    /// 提取出的 `(label, url)` 超链接列表。
    pub links: Vec<(String, String)>,
}

/// 解析行内 Markdown(`**bold**`、`*italic*`、`` `code` ``、`[label](url)`)。
/// 未闭合分隔符按字面量保留,严禁在多字节 UTF-8 边界上越界切片。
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
                language: SyntaxLang::from_fence(rest),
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
                MarkdownBlock::CodeBlock { language, code } => {
                    root = root.push(
                        CodeView::new("Code Block", code)
                            .line_numbers(self.code_line_numbers)
                            .language(language)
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

impl_view_from!(InlineEditableText, MarkdownView);

#[cfg(not(test))]
#[inline]
fn record_set_document() {}

#[cfg(test)]
static HIGHLIGHTER_SET_DOCUMENT_COUNT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
#[inline]
fn record_set_document() {
    HIGHLIGHTER_SET_DOCUMENT_COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// 测试专用: 返回 `CodeView` 调用 `IncrementalHighlighter::set_document` 的累计次数。
#[cfg(test)]
pub(crate) fn highlighter_set_document_count() -> usize {
    HIGHLIGHTER_SET_DOCUMENT_COUNT.load(std::sync::atomic::Ordering::SeqCst)
}

/// 测试专用: 重置 `CodeView` 的 `set_document` 调用计数器。
#[cfg(test)]
pub(crate) fn reset_highlighter_set_document_count() {
    HIGHLIGHTER_SET_DOCUMENT_COUNT.store(0, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::mount::{mount, sync_semantics, unmount, update};
    use forma_layout::Size;

    static COUNTER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn code_view_supports_line_numbers_and_zero_dep_syntax_colors() {
        let _guard = COUNTER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let code = CodeView::new("Snippet", "// comment\nfn main() {\n    let s = \"ok\";\n}")
            .line_numbers(true)
            .language(SyntaxLang::Rust);
        assert_eq!(code.line_color_role("// comment"), ColorRole::TextMuted);
        assert_eq!(code.line_color_role("fn main() {"), ColorRole::Accent);
        assert_eq!(code.line_color_role("    \"ok\""), ColorRole::Success);
        let mut engine = FrameEngine::new(Size {
            width: 640.0,
            height: 400.0,
        });
        let mounted = mount(&mut engine, None, &View::from(code)).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        assert!(mounted.semantics.iter().any(|s| s.name == "Snippet"));
    }

    #[test]
    fn code_view_virtualizes_and_emits_rich_spans_with_diagnostics_and_search() {
        let _guard = COUNTER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let el = CodeView::new("IDE", "line 0\nfn demo() {\n    let foo = 1;\n}\nline 4")
            .language(SyntaxLang::Rust)
            .theme(SyntaxTheme::LightPlus)
            .line_numbers(true)
            .scroll_line(1)
            .viewport_lines(Some(3))
            .active_line(Some(2))
            .search_query("foo")
            .cursor(1, 10)
            .diagnostics(vec![DiagnosticRange {
                line: 2,
                start_col: 8,
                end_col: 11,
                severity: DiagnosticSeverity::Error,
            }])
            .to_element();
        assert_eq!(el.children.len(), 3);
        let View::Element(active_row) = &el.children[1] else {
            panic!("expected active row")
        };
        assert_eq!(
            active_row.fill,
            Some(SyntaxTheme::LightPlus.active_line_bg())
        );
        assert!(active_row.children.iter().any(|c| matches!(c, View::Text(t) if t.spans.iter().any(|s| s.underline) && t.spans.iter().any(|s| s.background == Some(SyntaxTheme::LightPlus.search_match_bg())))));
    }

    #[test]
    fn code_view_persists_incremental_highlighter_and_evicts_on_unmount() {
        let _guard = COUNTER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_highlighter_set_document_count();
        let mut engine = FrameEngine::new(Size {
            width: 800.0,
            height: 600.0,
        });
        let lines_v1: Vec<String> = (0..500).map(|i| format!("let v{i} = {i};")).collect();
        let mut lines_v2 = lines_v1.clone();
        lines_v2[250] = "let v250 = 9999;".to_string();
        let cv1 = CodeView::new("BigFile", lines_v1.join("\n"))
            .language(SyntaxLang::Rust)
            .viewport_lines(Some(20));
        let cv2 = CodeView::new("BigFile", lines_v2.join("\n"))
            .language(SyntaxLang::Rust)
            .viewport_lines(Some(20));
        let mut mounted = mount(&mut engine, None, &View::from(cv1)).unwrap();
        assert_eq!(highlighter_set_document_count(), 1);
        assert!(engine.table_counts().state_store_entries > 0);
        update(&mut engine, &mut mounted, &View::from(cv2)).unwrap();
        assert_eq!(
            highlighter_set_document_count(),
            1,
            "single-line edit must reuse cache via update_line"
        );

        // Verify edited line 250 spans on mounted node match a fresh highlight.
        let cv1_at_250 = CodeView::new("EditParity", lines_v1.join("\n"))
            .language(SyntaxLang::Rust)
            .scroll_line(250)
            .viewport_lines(Some(1));
        let cv2_at_250 = CodeView::new("EditParity", lines_v2.join("\n"))
            .language(SyntaxLang::Rust)
            .scroll_line(250)
            .viewport_lines(Some(1));
        let mut parity_mounted = mount(&mut engine, None, &View::from(cv1_at_250)).unwrap();
        assert_eq!(highlighter_set_document_count(), 2);
        update(&mut engine, &mut parity_mounted, &View::from(cv2_at_250)).unwrap();
        assert_eq!(
            highlighter_set_document_count(),
            2,
            "editing line 250 must not call set_document"
        );
        let child_250 = engine.tree().children(parity_mounted.root).unwrap()[0];
        let actual_leaf = engine.leaf_text(child_250).expect("line 250 leaf text");
        let fresh_el = CodeView::new("FreshParity", lines_v2.join("\n"))
            .language(SyntaxLang::Rust)
            .scroll_line(250)
            .viewport_lines(Some(1))
            .to_element();
        let View::Text(ref fresh_text) = fresh_el.children[0] else {
            panic!("expected fresh text node");
        };
        assert_eq!(actual_leaf.content, fresh_text.content);
        assert_eq!(actual_leaf.spans.len(), fresh_text.spans.len());
        for (a, b) in actual_leaf.spans.iter().zip(fresh_text.spans.iter()) {
            assert_eq!(
                (a.start, a.end, a.weight, a.color),
                (b.start, b.end, b.weight, b.color)
            );
        }
        unmount(&mut engine, parity_mounted).unwrap();
        unmount(&mut engine, mounted).unwrap();
        assert_eq!(engine.table_counts().state_store_entries, 0);

        // Verify combined CodeView + LogViewer + Tabs eviction returns NodeStateStore to 0.
        let combo: View = Element::column(8.0)
            .push(CodeView::new("ComboCode", "fn a() {}\nfn b() {}").language(SyntaxLang::Rust))
            .push(crate::widgets::LogViewer::new(
                "ComboLogs",
                vec![crate::widgets::LogEntry::new(
                    "00:00:01",
                    crate::widgets::LogLevel::Info,
                    "sys",
                    "ready",
                )],
            ))
            .push(crate::widgets::Tabs::uncontrolled(
                "ComboTabs",
                ["A", "B"],
                0,
            ))
            .into();
        let combo_mounted = mount(&mut engine, None, &combo).unwrap();
        assert!(engine.table_counts().state_store_entries >= 3);
        unmount(&mut engine, combo_mounted).unwrap();
        assert_eq!(
            engine.table_counts().state_store_entries,
            0,
            "unmounting CodeView, LogViewer, and Tabs must evict every state_store entry"
        );
    }

    #[test]
    fn inline_editable_text_and_markdown_view_work() {
        let _guard = COUNTER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let view_mode = InlineEditableText::new("Doc Title", "Roadmap", false)
            .edit_action("title:edit")
            .to_element();
        assert_eq!(
            (view_mode.role, view_mode.action.as_deref()),
            (Role::Button, Some("title:edit"))
        );
        let src = "# FormaUI Spec\n- Fast kernel\n- Zero deps\n> Plain quote\n> [!NOTE]\n> Uses **bold** *italic* `code` [doc](https://forma.ui).\n```rust\nfn run() {}\n```";
        assert_eq!(parse_markdown_blocks(src).len(), 6);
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
}
