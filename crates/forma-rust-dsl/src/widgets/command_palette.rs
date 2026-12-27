//! 浮层命令面板(`CommandPalette`, ADR-021 Wave 8C)。

use forma_design::dlp::DefaultPack;
use forma_design::primitives::SurfaceRole;
use forma_kernel::{AxStates, BoxShadowSpec, ColorRole, Role, Stroke};

use crate::view::{Align, Direction, Element, Justify, Text, View};
use crate::widgets::display::Badge;
use crate::widgets::input::SearchInput;

/// 命令面板条目。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandItem {
    /// 命令稳定 ID。
    pub id: String,
    /// 显示名称。
    pub label: String,
    /// 可选快捷键提示。
    pub shortcut: Option<String>,
    /// 可选分组/类别标签。
    pub category: Option<String>,
}

impl CommandItem {
    /// 新建命令条目。
    #[must_use]
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            shortcut: None,
            category: None,
        }
    }

    /// 附加快捷键提示。
    #[must_use]
    pub fn shortcut(mut self, hint: impl Into<String>) -> Self {
        self.shortcut = Some(hint.into());
        self
    }

    /// 附加类别标签。
    #[must_use]
    pub fn category(mut self, category: impl Into<String>) -> Self {
        self.category = Some(category.into());
        self
    }
}

/// 居中浮层命令面板(Portal 就绪: `Role::Dialog` + `AxStates::MODAL` + `SurfaceRole::Transient`)。
#[derive(Clone, Debug, PartialEq)]
pub struct CommandPalette {
    /// 无障碍名。
    pub name: String,
    /// 当前搜索词(用于实时过滤命令条目)。
    pub query: String,
    /// 全部候选命令。
    pub items: Vec<CommandItem>,
    /// 当前高亮下标(相对于过滤结果)。
    pub active_index: usize,
    /// 面板最大宽度(dp)。
    pub width: f32,
    /// 关闭行动名。
    pub close_action: Option<String>,
    /// 选择命令行动前缀(`"{prefix}:{id}"`)。
    pub select_action_prefix: Option<String>,
}

impl CommandPalette {
    /// 新建命令面板。
    #[must_use]
    pub fn new(name: impl Into<String>, query: impl Into<String>, items: Vec<CommandItem>) -> Self {
        Self {
            name: name.into(),
            query: query.into(),
            items,
            active_index: 0,
            width: 480.0,
            close_action: None,
            select_action_prefix: None,
        }
    }

    /// 设置当前高亮项下标。
    #[must_use]
    pub fn active_index(mut self, index: usize) -> Self {
        self.active_index = index;
        self
    }

    /// 设置面板宽度(dp)。
    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = width.max(240.0);
        self
    }

    /// 设置关闭按钮行动名。
    #[must_use]
    pub fn close_action(mut self, action: impl Into<String>) -> Self {
        self.close_action = Some(action.into());
        self
    }

    /// 设置命令选中行动前缀(发射 `"{prefix}:{id}"`)。
    #[must_use]
    pub fn select_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.select_action_prefix = Some(prefix.into());
        self
    }

    /// 返回按当前 `query`(大小写不敏感子串)过滤后的命令切片。
    #[must_use]
    pub fn filtered_items(&self) -> Vec<&CommandItem> {
        let needle = self.query.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return self.items.iter().collect();
        }
        self.items
            .iter()
            .filter(|item| {
                item.label.to_ascii_lowercase().contains(&needle)
                    || item
                        .category
                        .as_deref()
                        .is_some_and(|c| c.to_ascii_lowercase().contains(&needle))
            })
            .collect()
    }

    /// 展开为居中模态命令面板(`Role::Dialog` + `AxStates::MODAL`)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let filtered = self.filtered_items();
        let mut header = Element::row(8.0)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .push(SearchInput::new(
                format!("{} Search", self.name),
                self.query.clone(),
            ));
        let mut close_btn = Element::new(Role::Button, format!("Close {}", self.name))
            .padding_xy(8.0, 6.0)
            .radii([6.0; 4])
            .fill_role(ColorRole::Surface)
            .push(Text::caption("Esc").color_role(ColorRole::TextMuted));
        if let Some(ref action) = self.close_action {
            close_btn = close_btn.action(action.clone());
        }
        header = header.push(close_btn);

        let mut list = Element::new(Role::Menu, format!("{} Results", self.name))
            .direction(Direction::Column)
            .with_gap(2.0);
        if filtered.is_empty() {
            list = list.push(
                Element::row(4.0)
                    .padding(10.0)
                    .push(Text::caption("No matching commands").color_role(ColorRole::TextMuted)),
            );
        } else {
            for (i, item) in filtered.iter().enumerate() {
                let is_active = i == self.active_index;
                let mut left = Element::row(6.0).align(Align::Center).push(
                    Text::caption(item.label.clone()).color_role(if is_active {
                        ColorRole::Accent
                    } else {
                        ColorRole::Text
                    }),
                );
                if let Some(ref cat) = item.category {
                    left = left.push(Badge::new(cat.clone()));
                }
                let mut row = Element::new(Role::MenuItem, item.label.clone())
                    .key(format!("cmd-{}", item.id))
                    .direction(Direction::Row)
                    .align(Align::Center)
                    .justify(Justify::SpaceBetween)
                    .padding_xy(8.0, 6.0)
                    .radii([6.0; 4])
                    .states(if is_active {
                        AxStates::SELECTED
                    } else {
                        AxStates::default()
                    })
                    .push(left);
                if is_active {
                    row = row.fill_role(ColorRole::Surface);
                }
                if let Some(ref hint) = item.shortcut {
                    row = row.push(Text::caption(hint.clone()).color_role(ColorRole::TextMuted));
                }
                if let Some(ref prefix) = self.select_action_prefix {
                    row = row.action(format!("{prefix}:{}", item.id));
                }
                list = list.push(row);
            }
        }

        Element::new(Role::Dialog, self.name.clone())
            .direction(Direction::Column)
            .with_gap(8.0)
            .padding(12.0)
            .width(self.width)
            .max_width(self.width)
            .radii([12.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .shadow(BoxShadowSpec {
                color: [0, 0, 0, 64],
                blur: 20.0,
                spread: 0.0,
                offset: (0.0, 8.0),
            })
            .surface(SurfaceRole::Transient)
            .states(AxStates::MODAL)
            .push(header)
            .push(list)
    }
}

impl From<CommandPalette> for View {
    fn from(value: CommandPalette) -> Self {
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
    fn command_palette_filters_and_exposes_modal_dialog_ax() {
        let palette = CommandPalette::new(
            "Command Palette",
            "git",
            vec![
                CommandItem::new("open", "Open File").shortcut("Cmd+P"),
                CommandItem::new("commit", "Git Commit")
                    .category("Source Control")
                    .shortcut("Cmd+Enter"),
                CommandItem::new("status", "Git Status"),
            ],
        )
        .close_action("cmd:close")
        .select_action_prefix("cmd:run");

        let filtered = palette.filtered_items();
        assert_eq!(filtered.len(), 2);
        let el = palette.to_element();
        assert_eq!(el.role, Role::Dialog);
        assert!(el.states.intersects(AxStates::MODAL));

        let mut engine = FrameEngine::new(Size {
            width: 800.0,
            height: 600.0,
        });
        let mounted = mount(&mut engine, None, &View::Element(el)).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        assert!(mounted.actions.iter().any(|a| a.name == "cmd:close"));
        assert!(mounted.actions.iter().any(|a| a.name == "cmd:run:commit"));
        assert!(!mounted.actions.iter().any(|a| a.name == "cmd:run:open"));
    }
}
