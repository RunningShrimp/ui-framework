//! 文本与代码视图控件:`SyntaxLang`、`CodeView`、`InlineEditableText`(ADR-021 Wave 8C)。

use forma_design::dlp::DefaultPack;
use forma_kernel::{ColorRole, Role, Stroke};
use forma_runtime::{
    DiagnosticRange, DiagnosticSeverity, HighlightLang, IncrementalHighlighter, SyntaxTheme,
    find_matching_bracket_for_lang,
};

use crate::view::{Align, Direction, Element, Input, RichSpan, Text, TextKind, View};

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

    /// 由文件扩展名(可带或不带前导 `.`)解析枚举。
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

/// 等宽代码/令牌视图(`CodeView`: 增量多 Span 语法高亮、虚拟化窗口、诊断与括号匹配)。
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
    /// 诊断信息列表(下划线 + 行号槽状态点)。
    pub diagnostics: Vec<DiagnosticRange>,
    /// 搜索命中高亮查询词。
    pub search_query: String,
    /// 光标位置 `(line_idx, byte_col)`(用于匹配括号高亮)。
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

    /// 设置虚拟化可见行数上限(`None` 渲染全部行)。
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

    /// 设置行内诊断下划线与行号槽状态点。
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

    /// 设置光标位置 `(line_idx, byte_col)` 以启用匹配括号高亮。
    #[must_use]
    pub fn cursor(mut self, line_idx: usize, byte_col: usize) -> Self {
        self.cursor = Some((line_idx, byte_col));
        self
    }

    /// 返回某行在当前语言下对应的语义颜色角色(向后兼容查询)。
    #[must_use]
    pub fn line_color_role(&self, line: &str) -> ColorRole {
        let trimmed = line.trim_start();
        match self.language {
            SyntaxLang::Plain => ColorRole::Text,
            SyntaxLang::Rust => {
                if trimmed.starts_with("//") {
                    ColorRole::TextMuted
                } else if trimmed.starts_with("#[") || trimmed.starts_with("#!") {
                    ColorRole::Warning
                } else if has_leading_keyword(
                    trimmed,
                    &[
                        "fn ", "pub ", "let ", "struct ", "enum ", "impl ", "use ", "match ",
                        "return ", "const ", "mod ", "if ", "else", "for ", "while ",
                    ],
                ) {
                    ColorRole::Accent
                } else if trimmed.contains('"') {
                    ColorRole::Success
                } else {
                    ColorRole::Text
                }
            }
            SyntaxLang::TypeScript | SyntaxLang::Cpp | SyntaxLang::Go => {
                if trimmed.starts_with("//") || trimmed.starts_with("/*") {
                    ColorRole::TextMuted
                } else if has_leading_keyword(
                    trimmed,
                    &[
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
                    ],
                ) {
                    ColorRole::Accent
                } else if trimmed.contains('"') || trimmed.contains('\'') || trimmed.contains('`') {
                    ColorRole::Success
                } else {
                    ColorRole::Text
                }
            }
            SyntaxLang::Python | SyntaxLang::Toml => {
                if trimmed.starts_with('#') {
                    ColorRole::TextMuted
                } else if trimmed.starts_with('[') || trimmed.starts_with('@') {
                    ColorRole::Warning
                } else if has_leading_keyword(
                    trimmed,
                    &[
                        "def ", "class ", "import ", "from ", "return ", "if ", "for ", "while ",
                    ],
                ) {
                    ColorRole::Accent
                } else if trimmed.contains('"') || trimmed.contains('\'') {
                    ColorRole::Success
                } else {
                    ColorRole::Text
                }
            }
            SyntaxLang::Json => {
                if trimmed.contains(':') && trimmed.starts_with('"') {
                    ColorRole::Accent
                } else if trimmed.starts_with('"') {
                    ColorRole::Success
                } else if trimmed.starts_with("true")
                    || trimmed.starts_with("false")
                    || trimmed.starts_with("null")
                    || trimmed.chars().next().is_some_and(|c| c.is_ascii_digit())
                {
                    ColorRole::Warning
                } else {
                    ColorRole::Text
                }
            }
        }
    }

    /// 展开为每可见行 1 个多 Span 富文本节点的虚拟化代码编辑器容器(内部构造临时缓存)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut cache = IncrementalHighlighter::new(self.language.to_highlight_lang());
        self.to_element_with_cache(&mut cache)
    }

    /// 复用持久 [`IncrementalHighlighter`] 缓存展开代码视图:
    /// 语言与行数未变时仅对变更行调用 `update_line`(O(1) 退出状态匹配早停),
    /// 返回的 [`Element`] 与全量扫描结果逐字节一致。
    #[must_use]
    pub fn to_element_with_cache(&self, cache: &mut IncrementalHighlighter) -> Element {
        let tokens = DefaultPack.tokens();
        let all_lines: Vec<String> = self.code.lines().map(ToOwned::to_owned).collect();
        let total_lines = all_lines.len();
        let gutter_width = total_lines.max(1).to_string().len();
        let (caption_size, _, _) = TextKind::Caption.style();
        let default_fg = self.theme.style_for(forma_runtime::TokenKind::Plain).color;
        let target_lang = self.language.to_highlight_lang();

        if cache.lang() == target_lang && cache.line_count() == total_lines {
            for (idx, line) in all_lines.iter().enumerate() {
                if cache.line_text(idx) != Some(line.as_str()) {
                    cache.update_line(idx, line.clone());
                }
            }
        } else {
            cache.set_document(target_lang, all_lines.clone());
        }
        let hl = &*cache;
        let bracket_pair = self.cursor.and_then(|(line_idx, byte_col)| {
            find_matching_bracket_for_lang(target_lang, &all_lines, line_idx, byte_col)
        });

        let start = self.scroll_line.min(total_lines);
        let end = match self.viewport_lines {
            Some(count) => start.saturating_add(count).min(total_lines),
            None => total_lines,
        };

        let mut box_el = Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Column)
            .with_gap(2.0)
            .padding(10.0)
            .radii([6.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .fill(self.theme.editor_bg());

        for (idx, line_text) in all_lines.iter().enumerate().take(end).skip(start) {
            let spans: Vec<RichSpan> = hl
                .line_spans(
                    idx,
                    caption_size,
                    self.theme,
                    &self.diagnostics,
                    &self.search_query,
                    bracket_pair,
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
            let code_node = Text::caption(line_text.clone())
                .color(default_fg)
                .spans(spans);
            let is_active = self.active_line == Some(idx);

            if self.line_numbers || is_active {
                let mut row = Element::row(8.0).align(Align::Center);
                if is_active {
                    row = row.fill(self.theme.active_line_bg()).radii([3.0; 4]);
                }
                if self.line_numbers {
                    let max_sev = self
                        .diagnostics
                        .iter()
                        .filter(|d| d.line == idx)
                        .map(|d| d.severity)
                        .max();
                    if let Some(sev) = max_sev {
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
                    let num = format!("{:>width$}", idx + 1, width = gutter_width);
                    row = row.push(Text::caption(num).color(self.theme.gutter_fg()));
                }
                box_el = box_el.push(row.push(code_node));
            } else {
                box_el = box_el.push(code_node);
            }
        }
        box_el
    }
}

fn has_leading_keyword(trimmed: &str, keywords: &[&str]) -> bool {
    keywords.iter().any(|kw| trimmed.starts_with(kw))
}

impl From<CodeView> for View {
    fn from(value: CodeView) -> Self {
        View::Element(value.to_element())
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
            if let Some(ref action) = self.save_action {
                save = save.action(action.clone());
            }
            let mut cancel = Element::new(Role::Button, format!("Cancel {}", self.name))
                .padding_xy(8.0, 4.0)
                .radii([6.0; 4])
                .fill_role(ColorRole::Surface)
                .push(Text::caption("Cancel").color_role(ColorRole::Text));
            if let Some(ref action) = self.cancel_action {
                cancel = cancel.action(action.clone());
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
            if let Some(ref action) = self.edit_action {
                row = row.action(action.clone());
            }
            row
        }
    }
}

impl From<InlineEditableText> for View {
    fn from(value: InlineEditableText) -> Self {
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
    fn code_view_supports_line_numbers_and_zero_dep_syntax_colors() {
        let code = CodeView::new("Snippet", "// comment\nfn main() {\n    let s = \"ok\";\n}")
            .line_numbers(true)
            .language(SyntaxLang::Rust);
        assert_eq!(code.line_color_role("// comment"), ColorRole::TextMuted);
        assert_eq!(code.line_color_role("fn main() {"), ColorRole::Accent);
        assert_eq!(code.line_color_role("let s = \"ok\";"), ColorRole::Accent);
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
        let code = CodeView::new("IDE", "line 0\nfn demo() {\n    let foo = 1;\n}\nline 4")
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
            }]);
        let el = code.to_element();
        assert_eq!(el.children.len(), 3, "viewport_lines=3 renders only 3 rows");
        let View::Element(active_row) = &el.children[1] else {
            panic!("expected active line row");
        };
        assert_eq!(
            active_row.fill,
            Some(SyntaxTheme::LightPlus.active_line_bg())
        );
        assert!(active_row.children.iter().any(|c| matches!(
            c,
            View::Text(t) if t.content == "    let foo = 1;"
                && t.spans.iter().any(|s| s.underline)
                && t.spans.iter().any(|s| s.background == Some(SyntaxTheme::LightPlus.search_match_bg()))
        )));
        let mut engine = FrameEngine::new(Size {
            width: 640.0,
            height: 300.0,
        });
        let mounted = mount(&mut engine, None, &View::Element(el)).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        assert!(
            mounted
                .semantics
                .iter()
                .any(|s| s.name == "Line 3 diagnostic")
        );
    }

    #[test]
    fn inline_editable_text_toggles_between_display_and_editor() {
        let view_mode = InlineEditableText::new("Doc Title", "Roadmap", false)
            .edit_action("title:edit")
            .to_element();
        assert_eq!(view_mode.role, Role::Button);
        assert_eq!(view_mode.action.as_deref(), Some("title:edit"));

        let edit_mode = InlineEditableText::new("Doc Title", "Roadmap", true)
            .save_action("title:save")
            .cancel_action("title:cancel")
            .to_element();
        let mut engine = FrameEngine::new(Size {
            width: 640.0,
            height: 200.0,
        });
        let mounted = mount(&mut engine, None, &View::Element(edit_mode)).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        assert!(mounted.semantics.iter().any(|s| s.role == Role::TextInput));
        assert!(mounted.actions.iter().any(|a| a.name == "title:save"));
        assert!(mounted.actions.iter().any(|a| a.name == "title:cancel"));
    }

    #[test]
    fn code_view_to_element_with_cache_matches_fresh_highlight_after_single_line_edit() {
        let v1 = "fn alpha() {\n    let x = 1;\n    let y = 2;\n}";
        let v2 = "fn alpha() {\n    let x = 42;\n    let y = 2;\n}";

        let mut cache = IncrementalHighlighter::new(SyntaxLang::Rust.to_highlight_lang());
        let first = CodeView::new("Cache", v1)
            .language(SyntaxLang::Rust)
            .to_element_with_cache(&mut cache);
        assert_eq!(first.children.len(), 4);

        let cached_el = CodeView::new("Cache", v2)
            .language(SyntaxLang::Rust)
            .to_element_with_cache(&mut cache);
        let fresh_el = CodeView::new("Cache", v2)
            .language(SyntaxLang::Rust)
            .to_element();

        assert_eq!(cached_el.children.len(), fresh_el.children.len());
        for (a, b) in cached_el.children.iter().zip(fresh_el.children.iter()) {
            match (a, b) {
                (View::Text(ta), View::Text(tb)) => {
                    assert_eq!(ta.content, tb.content);
                    assert_eq!(ta.spans, tb.spans);
                }
                (View::Element(ra), View::Element(rb)) => {
                    assert_eq!(ra.children.len(), rb.children.len());
                    if let (Some(View::Text(ta)), Some(View::Text(tb))) =
                        (ra.children.last(), rb.children.last())
                    {
                        assert_eq!(ta.content, tb.content);
                        assert_eq!(ta.spans, tb.spans);
                    } else {
                        panic!("expected code text node");
                    }
                }
                _ => panic!("mismatched line node variant"),
            }
        }
    }
}
