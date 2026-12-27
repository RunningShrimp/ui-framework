//! 菜单与命令面板控件:`MenuBar`、`MenuEntry`、`ContextMenu`、`CommandItem`、`CommandPalette`。
//!
//! 共用 `menu_popup` + [`PortalSpec`],并在 `NodeStateStore` 中持久化 [`MenuState`]。

use forma_design::MenuState;
use forma_design::primitives::SurfaceRole;
use forma_kernel::{AxStates, BoxShadowSpec, ColorRole, FormaError, NodeId, Role};
use forma_runtime::{FrameEngine, OverlayKind};

use crate::view::{Align, Direction, Element, Justify, LocalStateSpec, Text, View};
use crate::widgets::display::Badge;
use crate::widgets::display::Divider;
use crate::widgets::input::SearchInput;
use crate::widgets::{MENU_STATE_KEY, PortalSpec, close_icon_button};

/// 共享菜单浮层原语(挂 `SurfaceRole::Transient` + [`PortalSpec`] 到 `overlay_stack`)。
pub(crate) fn menu_popup(
    name: impl Into<String>,
    role: Role,
    portal: PortalSpec,
    width: f32,
) -> Element {
    let blur = if portal.kind == OverlayKind::Modal {
        20.0
    } else {
        14.0
    };
    Element::new(role, name)
        .direction(Direction::Column)
        .with_gap(2.0)
        .padding(6.0)
        .width(width)
        .radii([8.0; 4])
        .border_role(1.0, ColorRole::Border)
        .shadow(BoxShadowSpec {
            color: [
                0,
                0,
                0,
                if portal.kind == OverlayKind::Modal {
                    64
                } else {
                    44
                },
            ],
            blur,
            spread: 0.0,
            offset: (0.0, 6.0),
        })
        .surface(SurfaceRole::Transient)
        .overlay(portal.kind, portal.dismiss_on_outside, portal.modal_scrim)
}

/// 在 `NodeStateStore` 中初始化或读取指定菜单节点的 [`MenuState`]。
///
/// # Errors
/// 节点过期时返回 [`FormaError::StaleNode`]。
pub fn ensure_menu_state(
    engine: &mut FrameEngine,
    node: NodeId,
    item_count: usize,
) -> Result<MenuState, FormaError> {
    Ok(engine
        .state_store_mut()
        .get_or_insert_with(node, &MENU_STATE_KEY, || MenuState::new(item_count))?
        .clone())
}

/// 顶部菜单栏(`Role::Navigation` 容器 + `Role::MenuItem` 子项)。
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

    /// 展开为 `Role::Navigation` 横排菜单栏(激活菜单时附带 `OverlayKind::Popover` Portal 规格)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut bar = Element::new(Role::Navigation, self.name.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(4.0)
            .padding_xy(8.0, 4.0)
            .fill_role(ColorRole::Surface)
            .border_role(1.0, ColorRole::Border);
        bar.local_state = Some(LocalStateSpec::Menu {
            count: self.items.len(),
            default_open: self.active.is_some(),
        });
        if self.active.is_some() {
            bar = bar.overlay(OverlayKind::Popover, true, false);
        }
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
    fn from(v: MenuBar) -> Self {
        View::Element(v.to_element())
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

/// 弹出上下文菜单(`Role::Menu`, `OverlayKind::Popover` Portal 浮层)。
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
        let portal = PortalSpec {
            kind: OverlayKind::Popover,
            anchor: None,
            dismiss_on_outside: true,
            modal_scrim: false,
            trap_focus: false,
        };
        let mut menu = menu_popup(self.name.clone(), Role::Menu, portal, self.width)
            .states(AxStates::HAS_POPUP);
        menu.local_state = Some(LocalStateSpec::Menu {
            count: self.entries.iter().filter(|e| !e.separator).count(),
            default_open: true,
        });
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
    fn from(v: ContextMenu) -> Self {
        View::Element(v.to_element())
    }
}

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

/// 居中浮层命令面板(`Role::Dialog` + `AxStates::MODAL` + `OverlayKind::Modal` Portal)。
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

    /// 展开为居中模态命令面板(`Role::Dialog` + `AxStates::MODAL` + `OverlayKind::Modal`)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let filtered = self.filtered_items();
        let header = Element::row(8.0)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .push(SearchInput::new(
                format!("{} Search", self.name),
                self.query.clone(),
            ))
            .push(close_icon_button(
                format!("Close {}", self.name),
                self.close_action.as_deref(),
            ));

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

        let portal = PortalSpec {
            kind: OverlayKind::Modal,
            anchor: None,
            dismiss_on_outside: true,
            modal_scrim: true,
            trap_focus: true,
        };
        let mut dlg = menu_popup(self.name.clone(), Role::Dialog, portal, self.width)
            .with_gap(8.0)
            .padding(12.0)
            .max_width(self.width)
            .radii([12.0; 4])
            .states(AxStates::MODAL)
            .push(header)
            .push(list);
        dlg.local_state = Some(LocalStateSpec::Menu {
            count: filtered.len(),
            default_open: true,
        });
        dlg
    }
}

impl From<CommandPalette> for View {
    fn from(v: CommandPalette) -> Self {
        View::Element(v.to_element())
    }
}
