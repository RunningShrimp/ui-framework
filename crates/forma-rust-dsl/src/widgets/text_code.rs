//! 文本与代码视图控件(`SPEC-V2-03-AC9`):
//! `CodeView` 与 `InlineEditableText`。
//!
//! 语法高亮与 Markdown 解析已分别外提至 `packages/forma-syntax` 与 `recipes/markdown`。

use forma_kernel::{ColorRole, Role};

use crate::view::{Align, Direction, Element, Input, RichSpan, Text};

fn diagnostic_priority(role: ColorRole) -> u8 {
    match role {
        ColorRole::Danger => 3,
        ColorRole::Warning => 2,
        ColorRole::Info | ColorRole::Accent => 1,
        _ => 0,
    }
}

/// 等宽代码/令牌视图(`CodeView`: 虚拟化窗口、行号槽、诊断标记与外部预高亮 `RichSpan`)。
///
/// 与词法高亮器完全解耦: 默认以 [`ColorRole::Text`] 渲染;
/// 宿主通过 `packages/forma-syntax` 生成的 span 经 [`Self::highlighted_lines`] 传入。
#[derive(Clone, Debug, PartialEq)]
pub struct CodeView {
    /// 无障碍名。
    pub name: String,
    /// 代码文本。
    pub code: String,
    /// 是否显示右对齐行号槽。
    pub line_numbers: bool,
    /// 虚拟化起始行(0-indexed)。
    pub scroll_line: usize,
    /// 虚拟化可见行数(`None` = 全量渲染)。
    pub viewport_lines: Option<usize>,
    /// 当前活动行(0-indexed)。
    pub active_line: Option<usize>,
    /// 可选的外部预高亮行 span 列表(按 0-based 行号索引)。
    pub highlighted_lines: Vec<Vec<RichSpan>>,
    /// 可选的行级诊断圆点标记 `(line_idx, color_role)`。
    pub line_diagnostics: Vec<(usize, ColorRole)>,
    /// 可选容器背景色覆盖(`None` 时使用 `ColorRole::Surface`)。
    pub background: Option<[u8; 4]>,
    /// 可选活动行背景色覆盖(`None` 时使用 `ColorRole::Elevated`)。
    pub active_line_bg: Option<[u8; 4]>,
    /// 可选行号前景色覆盖(`None` 时使用 `ColorRole::TextMuted`)。
    pub gutter_color: Option<[u8; 4]>,
    /// 可选默认代码前景色覆盖(`None` 时使用 `ColorRole::Text`)。
    pub text_color: Option<[u8; 4]>,
}

impl CodeView {
    /// 新建代码视图。
    #[must_use]
    pub fn new(name: impl Into<String>, code: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            code: code.into(),
            line_numbers: false,
            scroll_line: 0,
            viewport_lines: None,
            active_line: None,
            highlighted_lines: Vec::new(),
            line_diagnostics: Vec::new(),
            background: None,
            active_line_bg: None,
            gutter_color: None,
            text_color: None,
        }
    }
    /// 是否显示右对齐行号槽。
    #[must_use]
    pub fn line_numbers(mut self, enabled: bool) -> Self {
        self.line_numbers = enabled;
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
    /// 设置外部预高亮行 span(按 0-based 行索引对齐 `code.lines()`)。
    #[must_use]
    pub fn highlighted_lines(mut self, lines: Vec<Vec<RichSpan>>) -> Self {
        self.highlighted_lines = lines;
        self
    }
    /// 设置行号槽诊断圆点标记 `(line_idx, color_role)`。
    #[must_use]
    pub fn line_diagnostics(mut self, diagnostics: Vec<(usize, ColorRole)>) -> Self {
        self.line_diagnostics = diagnostics;
        self
    }
    /// 覆盖代码容器背景色(配合外部主题调色板使用)。
    #[must_use]
    pub fn background(mut self, rgba: [u8; 4]) -> Self {
        self.background = Some(rgba);
        self
    }
    /// 覆盖活动行背景色。
    #[must_use]
    pub fn active_line_bg(mut self, rgba: [u8; 4]) -> Self {
        self.active_line_bg = Some(rgba);
        self
    }
    /// 覆盖行号槽前景色。
    #[must_use]
    pub fn gutter_color(mut self, rgba: [u8; 4]) -> Self {
        self.gutter_color = Some(rgba);
        self
    }
    /// 覆盖代码默认前景色。
    #[must_use]
    pub fn text_color(mut self, rgba: [u8; 4]) -> Self {
        self.text_color = Some(rgba);
        self
    }

    /// 展开为每可见行 1 个语义或预高亮富文本节点的虚拟化代码容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let all_lines: Vec<&str> = self.code.lines().collect();
        let total = all_lines.len();
        let gutter_w = total.max(1).to_string().len();
        let start = self.scroll_line.min(total);
        let end = self
            .viewport_lines
            .map_or(total, |c| start.saturating_add(c).min(total));
        let mut box_el = Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Column)
            .with_gap(2.0)
            .padding(10.0)
            .radii([6.0; 4])
            .border_role(1.0, ColorRole::Border);
        box_el = match self.background {
            Some(bg) => box_el.fill(bg),
            None => box_el.fill_role(ColorRole::Surface),
        };
        for (idx, line_text) in all_lines.iter().copied().enumerate().take(end).skip(start) {
            let mut code_node = Text::caption(line_text);
            code_node = match self.text_color {
                Some(fg) => code_node.color(fg),
                None => code_node.color_role(ColorRole::Text),
            };
            if let Some(spans) = self.highlighted_lines.get(idx)
                && !spans.is_empty()
            {
                code_node = code_node.spans(spans.clone());
            }
            let is_active = self.active_line == Some(idx);
            if self.line_numbers || is_active {
                let mut row = Element::row(8.0).align(Align::Center);
                if is_active {
                    row = match self.active_line_bg {
                        Some(bg) => row.fill(bg),
                        None => row.fill_role(ColorRole::Elevated),
                    }
                    .radii([3.0; 4]);
                }
                if self.line_numbers {
                    if let Some((_, dot_role)) = self
                        .line_diagnostics
                        .iter()
                        .filter(|(line, _)| *line == idx)
                        .max_by_key(|(_, role)| diagnostic_priority(*role))
                    {
                        row = row.push(
                            Element::new(Role::Generic, format!("Line {} diagnostic", idx + 1))
                                .width(6.0)
                                .height(6.0)
                                .radii([3.0; 4])
                                .fill_role(*dot_role),
                        );
                    }
                    let gutter = Text::caption(format!("{:>width$}", idx + 1, width = gutter_w));
                    let gutter = match self.gutter_color {
                        Some(fg) => gutter.color(fg),
                        None => gutter.color_role(ColorRole::TextMuted),
                    };
                    row = row.push(gutter);
                }
                box_el = box_el.push(row.push(code_node));
            } else {
                box_el = box_el.push(code_node);
            }
        }
        box_el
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

impl_view_from!(CodeView, InlineEditableText);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::mount::{mount, sync_semantics, unmount};
    use crate::view::View;
    use forma_layout::Size;
    use forma_runtime::FrameEngine;

    #[test]
    fn code_view_supports_line_numbers_and_mounts_semantics() {
        let code = CodeView::new("Snippet", "// comment\nfn main() {\n    let s = \"ok\";\n}")
            .line_numbers(true);
        let mut engine = FrameEngine::new(Size {
            width: 640.0,
            height: 400.0,
        });
        let mounted = mount(&mut engine, None, &View::from(code)).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        assert!(mounted.semantics.iter().any(|s| s.name == "Snippet"));
    }

    #[test]
    fn code_view_virtualizes_and_renders_prehighlighted_spans_and_diagnostics() {
        let search_bg = [100, 80, 20, 180];
        let active_bg = [40, 44, 52, 255];
        let prehighlighted = vec![
            Vec::new(),
            Vec::new(),
            vec![RichSpan {
                start: 8,
                end: 11,
                weight: 700,
                size: 12.0,
                color: Some([220, 220, 170, 255]),
                italic: false,
                underline: true,
                background: Some(search_bg),
            }],
        ];
        let el = CodeView::new("IDE", "line 0\nfn demo() {\n    let foo = 1;\n}\nline 4")
            .line_numbers(true)
            .scroll_line(1)
            .viewport_lines(Some(3))
            .active_line(Some(2))
            .active_line_bg(active_bg)
            .highlighted_lines(prehighlighted)
            .line_diagnostics(vec![(2, ColorRole::Warning), (2, ColorRole::Danger)])
            .to_element();
        assert_eq!(el.children.len(), 3);
        let View::Element(active_row) = &el.children[1] else {
            panic!("expected active row")
        };
        assert_eq!(active_row.fill, Some(active_bg));
        assert!(active_row.children.iter().any(|c| matches!(
            c,
            View::Element(dot) if dot.name == "Line 3 diagnostic" && dot.fill_role == Some(ColorRole::Danger)
        )));
        assert!(active_row.children.iter().any(|c| matches!(
            c,
            View::Text(t) if t.spans.iter().any(|s| s.underline) && t.spans.iter().any(|s| s.background == Some(search_bg))
        )));
        // Line index 3 is outside `highlighted_lines`, so it falls back cleanly without panicking.
        let View::Element(fallback_row) = &el.children[2] else {
            panic!("expected fallback row")
        };
        assert!(fallback_row.children.iter().any(|c| matches!(
            c,
            View::Text(t) if t.content == "}" && t.color_role == Some(ColorRole::Text) && t.spans.is_empty()
        )));
    }

    #[test]
    fn code_view_does_not_allocate_state_store_entries() {
        let mut engine = FrameEngine::new(Size {
            width: 800.0,
            height: 600.0,
        });
        let lines: Vec<String> = (0..500).map(|i| format!("let v{i} = {i};")).collect();
        let cv = CodeView::new("BigFile", lines.join("\n")).viewport_lines(Some(20));
        let mounted = mount(&mut engine, None, &View::from(cv)).unwrap();
        assert_eq!(engine.table_counts().state_store_entries, 0);
        unmount(&mut engine, mounted).unwrap();
        assert_eq!(engine.table_counts().state_store_entries, 0);

        // Verify combined CodeView + LogViewer + Tabs eviction returns NodeStateStore to 0.
        let combo: View = Element::column(8.0)
            .push(CodeView::new("ComboCode", "fn a() {}\nfn b() {}"))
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
        assert!(engine.table_counts().state_store_entries >= 2);
        unmount(&mut engine, combo_mounted).unwrap();
        assert_eq!(
            engine.table_counts().state_store_entries,
            0,
            "unmounting CodeView, LogViewer, and Tabs must evict every state_store entry"
        );
    }

    #[test]
    fn inline_editable_text_exposes_edit_action_in_view_mode() {
        let view_mode = InlineEditableText::new("Doc Title", "Roadmap", false)
            .edit_action("title:edit")
            .to_element();
        assert_eq!(
            (view_mode.role, view_mode.action.as_deref()),
            (Role::Button, Some("title:edit"))
        );
    }
}
