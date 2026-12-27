//! 文本与代码视图控件:`SyntaxLang`、`CodeView`、`InlineEditableText`(ADR-021 Wave 8C)。

use forma_design::dlp::DefaultPack;
use forma_kernel::{ColorRole, Role, Stroke};

use crate::view::{Align, Direction, Element, Input, Text, View};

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
    /// JSON 键值/字符串/布尔/数字着色。
    Json,
}

impl SyntaxLang {
    /// 由围栏代码块语言标识解析枚举。
    #[must_use]
    pub fn from_fence(tag: &str) -> Self {
        match tag.trim().to_ascii_lowercase().as_str() {
            "rs" | "rust" => Self::Rust,
            "ts" | "tsx" | "js" | "jsx" | "typescript" | "javascript" => Self::TypeScript,
            "json" | "jsonc" => Self::Json,
            _ => Self::Plain,
        }
    }
}

/// 等宽代码/令牌视图(`CodeView`: 支持行号槽与零外依语法着色)。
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

    /// 返回某行在当前语言下对应的语义颜色角色(零硬编码 RGB)。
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
            SyntaxLang::TypeScript => {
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
                        "interface ",
                        "type ",
                        "return ",
                        "class ",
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

    /// 展开为带边框、语义底色、可选行号槽与语义着色行的代码容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let lines: Vec<&str> = self.code.lines().collect();
        let gutter_width = lines.len().max(1).to_string().len();
        let mut box_el = Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Column)
            .with_gap(2.0)
            .padding(10.0)
            .radii([6.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .fill_role(ColorRole::Background);
        for (idx, line) in lines.iter().enumerate() {
            let role = self.line_color_role(line);
            if self.line_numbers {
                let num = format!("{:>width$}", idx + 1, width = gutter_width);
                box_el = box_el.push(
                    Element::row(10.0)
                        .align(Align::Center)
                        .push(Text::caption(num).color_role(ColorRole::TextMuted))
                        .push(Text::caption((*line).to_owned()).color_role(role)),
                );
            } else {
                box_el = box_el.push(Text::caption((*line).to_owned()).color_role(role));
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
}
