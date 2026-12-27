//! 菜单控件(ADR-021 Wave 8C):`MenuBar`、`MenuEntry`、`ContextMenu`。

use forma_design::dlp::DefaultPack;
use forma_design::primitives::SurfaceRole;
use forma_kernel::{AxStates, BoxShadowSpec, ColorRole, Role, Stroke};

use crate::view::{Align, Direction, Element, Justify, Text, View};
use crate::widgets::display::Divider;

/// 顶部菜单栏(`Role::Navigation` 容器 + `Role::MenuItem` 子项)。
///
/// 注:内核 `Role` 闭集含 `Menu`/`MenuItem`(不含 `MenuBar`),故外层容器精确使用
/// `Role::Navigation`,命令项使用 `Role::MenuItem`。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MenuBar {
    /// 无障碍名。
    pub name: String,
    /// 菜单项标签。
    pub items: Vec<String>,
    /// 当前激活/展开菜单下标。
    pub active: Option<usize>,
    /// 点击行动前缀(`"{prefix}:{index}"`)。
    pub action_prefix: Option<String>,
}

impl MenuBar {
    /// 新建菜单栏。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        items: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            name: name.into(),
            items: items.into_iter().map(Into::into).collect(),
            active: None,
            action_prefix: None,
        }
    }

    /// 设置当前激活菜单项下标。
    #[must_use]
    pub fn active(mut self, index: Option<usize>) -> Self {
        self.active = index;
        self
    }

    /// 设置菜单项点击行动前缀(发射 `"{prefix}:{index}"`)。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }

    /// 展开为 `Role::Navigation` 横排菜单栏。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let mut bar = Element::new(Role::Navigation, self.name.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(4.0)
            .padding_xy(8.0, 4.0)
            .fill_role(ColorRole::Surface)
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            });
        for (i, label) in self.items.iter().enumerate() {
            let is_active = self.active == Some(i);
            let mut item = Element::new(Role::MenuItem, label.clone())
                .key(format!("menubar-{i}"))
                .padding_xy(8.0, 4.0)
                .radii([4.0; 4])
                .states(if is_active {
                    AxStates::EXPANDED.union(AxStates::HAS_POPUP)
                } else {
                    AxStates::HAS_POPUP
                })
                .push(Text::caption(label.clone()).color_role(if is_active {
                    ColorRole::Accent
                } else {
                    ColorRole::Text
                }));
            if is_active {
                item = item.fill_role(ColorRole::Elevated);
            }
            if let Some(ref prefix) = self.action_prefix {
                item = item.action(format!("{prefix}:{i}"));
            }
            bar = bar.push(item);
        }
        bar
    }
}

impl From<MenuBar> for View {
    fn from(value: MenuBar) -> Self {
        View::Element(value.to_element())
    }
}

/// 上下文菜单条目(命令项或分隔线)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MenuEntry {
    /// 条目稳定 ID。
    pub id: String,
    /// 显示标签(分隔线时可为空)。
    pub label: String,
    /// 可选快捷键提示(如 `"Cmd+K"`)。
    pub shortcut: Option<String>,
    /// 是否禁用。
    pub disabled: bool,
    /// 是否为水平分隔线。
    pub separator: bool,
}

impl MenuEntry {
    /// 新建普通菜单命令项。
    #[must_use]
    pub fn item(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            shortcut: None,
            disabled: false,
            separator: false,
        }
    }

    /// 新建菜单分隔线。
    #[must_use]
    pub fn separator() -> Self {
        Self {
            id: String::from("sep"),
            label: String::new(),
            shortcut: None,
            disabled: false,
            separator: true,
        }
    }

    /// 附加快捷键提示。
    #[must_use]
    pub fn shortcut(mut self, hint: impl Into<String>) -> Self {
        self.shortcut = Some(hint.into());
        self
    }

    /// 设置禁用态。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// 弹出上下文菜单(`Role::Menu`, `SurfaceRole::Transient`, `AxStates::HAS_POPUP`)。
#[derive(Clone, Debug, PartialEq)]
pub struct ContextMenu {
    /// 无障碍名。
    pub name: String,
    /// 菜单项列表。
    pub entries: Vec<MenuEntry>,
    /// 行动前缀(`"{prefix}:{id}"`)。
    pub action_prefix: Option<String>,
    /// 最小宽度(dp)。
    pub width: f32,
}

impl ContextMenu {
    /// 新建上下文菜单。
    #[must_use]
    pub fn new(name: impl Into<String>, entries: Vec<MenuEntry>) -> Self {
        Self {
            name: name.into(),
            entries,
            action_prefix: None,
            width: 220.0,
        }
    }

    /// 设置菜单项行动前缀(发射 `"{prefix}:{id}"`)。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }

    /// 设置菜单宽度(dp)。
    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = width.max(120.0);
        self
    }

    /// 展开为 `Role::Menu` 瞬态浮层容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let mut menu = Element::new(Role::Menu, self.name.clone())
            .direction(Direction::Column)
            .with_gap(2.0)
            .padding(6.0)
            .width(self.width)
            .radii([8.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .shadow(BoxShadowSpec {
                color: [0, 0, 0, 44],
                blur: 14.0,
                spread: 0.0,
                offset: (0.0, 6.0),
            })
            .surface(SurfaceRole::Transient)
            .states(AxStates::HAS_POPUP);
        for (i, entry) in self.entries.iter().enumerate() {
            if entry.separator {
                menu = menu.push(Divider::horizontal());
                continue;
            }
            let text_role = if entry.disabled {
                ColorRole::TextMuted
            } else {
                ColorRole::Text
            };
            let mut row = Element::new(Role::MenuItem, entry.label.clone())
                .key(format!("ctx-{i}-{}", entry.id))
                .direction(Direction::Row)
                .align(Align::Center)
                .justify(Justify::SpaceBetween)
                .padding_xy(8.0, 6.0)
                .radii([4.0; 4])
                .states(if entry.disabled {
                    AxStates::DISABLED
                } else {
                    AxStates::default()
                })
                .push(Text::caption(entry.label.clone()).color_role(text_role));
            if let Some(ref hint) = entry.shortcut {
                row = row.push(Text::caption(hint.clone()).color_role(ColorRole::TextMuted));
            }
            if !entry.disabled
                && let Some(ref prefix) = self.action_prefix
            {
                row = row.action(format!("{prefix}:{}", entry.id));
            }
            menu = menu.push(row);
        }
        menu
    }
}

impl From<ContextMenu> for View {
    fn from(value: ContextMenu) -> Self {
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
    fn menus_expose_exact_roles_and_skip_disabled_actions() {
        let view: View = Element::column(6.0)
            .push(
                MenuBar::new("IDE Menu", ["File", "Edit", "View"])
                    .active(Some(0))
                    .action_prefix("mb"),
            )
            .push(
                ContextMenu::new(
                    "Editor Context",
                    vec![
                        MenuEntry::item("copy", "Copy").shortcut("Cmd+C"),
                        MenuEntry::separator(),
                        MenuEntry::item("paste", "Paste").disabled(true),
                    ],
                )
                .action_prefix("ctx"),
            )
            .into();

        let mut engine = FrameEngine::new(Size {
            width: 800.0,
            height: 600.0,
        });
        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();

        let roles: Vec<Role> = mounted.semantics.iter().map(|s| s.role).collect();
        for expected in [Role::Navigation, Role::Menu, Role::MenuItem] {
            assert!(roles.contains(&expected), "missing role {expected:?}");
        }
        let actions: Vec<&str> = mounted.actions.iter().map(|a| a.name.as_str()).collect();
        for expected in ["mb:0", "mb:1", "ctx:copy"] {
            assert!(actions.contains(&expected), "missing action {expected}");
        }
        assert!(!actions.contains(&"ctx:paste"));
    }
}
