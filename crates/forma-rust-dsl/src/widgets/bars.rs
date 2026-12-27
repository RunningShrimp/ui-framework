//! 工具栏、状态栏与可关闭页签控件(ADR-021 Wave 8C):
//! `ToolBarItem`、`ToolBar`、`StatusBar`、`DockTab`、`DockTabs`。

use forma_design::IconId;
use forma_kernel::{AxStates, ColorRole, Role};

use crate::view::{Align, Direction, EdgeInsets, Element, Justify, Text, View};
use crate::widgets::display::Divider;
use crate::widgets::{Icon, icon_button};

/// 工具栏按钮项。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolBarItem {
    /// 稳定 ID。
    pub id: String,
    /// 可读标签(同时作为无障碍名)。
    pub label: String,
    /// 可选图标符号。
    pub icon: Option<String>,
    /// 是否禁用。
    pub disabled: bool,
    /// 可选点击行动名。
    pub action: Option<String>,
}

impl ToolBarItem {
    /// 新建工具栏按钮项。
    #[must_use]
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            disabled: false,
            action: None,
        }
    }
    /// 设置图标字符/短标。
    #[must_use]
    pub fn icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }
    /// 设置禁用态。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// 绑定点击行动名。
    #[must_use]
    pub fn action(mut self, action: impl Into<String>) -> Self {
        self.action = Some(action.into());
        self
    }
}

/// 紧凑动作工具栏(`ToolBar`: 分组动作 + 垂直分隔线 + 可选溢出指示)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolBar {
    /// 无障碍名。
    pub name: String,
    /// 动作分组(组间绘制垂直分隔线)。
    pub groups: Vec<Vec<ToolBarItem>>,
    /// 可选溢出菜单触发行动名(`IconId::MoreHorizontal`)。
    pub overflow_action: Option<String>,
}

impl ToolBar {
    /// 新建工具栏。
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            groups: Vec::new(),
            overflow_action: None,
        }
    }
    /// 追加一组工具按钮。
    #[must_use]
    pub fn group(mut self, items: Vec<ToolBarItem>) -> Self {
        self.groups.push(items);
        self
    }
    /// 设置溢出指示按钮(`IconId::MoreHorizontal`)行动名。
    #[must_use]
    pub fn overflow_action(mut self, action: impl Into<String>) -> Self {
        self.overflow_action = Some(action.into());
        self
    }
    /// 展开为紧凑横向 `Role::Navigation` 工具栏。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut bar = Element::new(Role::Navigation, self.name.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .flex_wrap(true)
            .with_gap(6.0)
            .padding_xy(8.0, 4.0)
            .fill_role(ColorRole::Surface)
            .radii([6.0; 4])
            .border_role(1.0, ColorRole::Border);
        for (gi, group) in self.groups.iter().enumerate() {
            if gi > 0 {
                bar = bar.push(Divider::vertical());
            }
            for item in group {
                let text = match &item.icon {
                    Some(icon) if !icon.is_empty() => format!("{icon} {}", item.label),
                    _ => item.label.clone(),
                };
                let (fg, st) = if item.disabled {
                    (ColorRole::TextMuted, AxStates::DISABLED)
                } else {
                    (ColorRole::Text, AxStates::default())
                };
                let mut btn = Element::new(Role::Button, item.label.clone())
                    .key(format!("tb-{gi}-{}", item.id))
                    .padding_xy(8.0, 4.0)
                    .radii([4.0; 4])
                    .fill_role(ColorRole::Background)
                    .states(st)
                    .push(Text::caption(text).color_role(fg));
                if !item.disabled
                    && let Some(ref action) = item.action
                {
                    btn = btn.action(action.clone());
                }
                bar = bar.push(btn);
            }
        }
        if let Some(ref action) = self.overflow_action {
            bar = bar.push(
                Element::new(Role::Button, format!("{} More Actions", self.name))
                    .padding_xy(6.0, 4.0)
                    .radii([4.0; 4])
                    .states(AxStates::HAS_POPUP)
                    .action(action.clone())
                    .push(
                        Icon::new(IconId::MoreHorizontal)
                            .size(14.0)
                            .color_role(ColorRole::TextMuted),
                    ),
            );
        }
        bar
    }
}

/// 底部状态栏(`Role::Status`: 左侧/右侧诊断信息槽)。
#[derive(Clone, Debug)]
pub struct StatusBar {
    /// 无障碍名。
    pub name: String,
    /// 前导(左侧)诊断项。
    pub leading: Vec<View>,
    /// 尾随(右侧)诊断项。
    pub trailing: Vec<View>,
}

impl StatusBar {
    /// 新建状态栏。
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            leading: Vec::new(),
            trailing: Vec::new(),
        }
    }
    /// 追加左侧诊断项。
    #[must_use]
    pub fn leading(mut self, item: impl Into<View>) -> Self {
        self.leading.push(item.into());
        self
    }
    /// 追加右侧诊断项。
    #[must_use]
    pub fn trailing(mut self, item: impl Into<View>) -> Self {
        self.trailing.push(item.into());
        self
    }
    /// 展开为 `Role::Status` 底部状态条。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let slot = |items: &[View]| {
            items
                .iter()
                .fold(Element::row(10.0).align(Align::Center), |r, v| {
                    r.push(v.clone())
                })
        };
        Element::new(Role::Status, self.name.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .flex_wrap(true)
            .padding_insets(EdgeInsets::symmetric(10.0, 4.0))
            .fill_role(ColorRole::Surface)
            .border_role(1.0, ColorRole::Border)
            .push(slot(&self.leading))
            .push(slot(&self.trailing))
    }
}

/// 可关闭页签条目。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DockTab {
    /// 页签稳定 ID。
    pub id: String,
    /// 页签标签。
    pub label: String,
    /// 是否可关闭。
    pub closeable: bool,
}

impl DockTab {
    /// 新建可关闭页签条目。
    #[must_use]
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            closeable: true,
        }
    }
    /// 设置是否显示关闭按钮。
    #[must_use]
    pub fn closeable(mut self, closeable: bool) -> Self {
        self.closeable = closeable;
        self
    }
}

/// 可关闭停靠页签条(`Role::TabList`: 选中高亮 + `select_prefix:id` + `close_prefix:id`)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DockTabs {
    /// 无障碍名。
    pub name: String,
    /// 页签列表。
    pub tabs: Vec<DockTab>,
    /// 当前选中页签 ID。
    pub active_id: String,
    /// 选中行动前缀(`"{prefix}:{id}"`)。
    pub action_prefix: Option<String>,
    /// 关闭按钮行动前缀(`"{prefix}:{id}"`)。
    pub close_prefix: Option<String>,
}

impl DockTabs {
    /// 新建停靠页签条。
    #[must_use]
    pub fn new(name: impl Into<String>, tabs: Vec<DockTab>, active_id: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            tabs,
            active_id: active_id.into(),
            action_prefix: None,
            close_prefix: None,
        }
    }
    /// 设置选中页签行动前缀。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }
    /// 设置关闭按钮行动前缀。
    #[must_use]
    pub fn close_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.close_prefix = Some(prefix.into());
        self
    }
    /// 展开为 `Role::TabList` 页签条。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut bar = Element::new(Role::TabList, self.name.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .flex_wrap(true)
            .with_gap(4.0)
            .padding_xy(6.0, 4.0)
            .fill_role(ColorRole::Surface)
            .border_role(1.0, ColorRole::Border);
        for tab in &self.tabs {
            let active = tab.id == self.active_id;
            let (fg, bg, border, st) = if active {
                (
                    ColorRole::Accent,
                    ColorRole::Elevated,
                    ColorRole::Accent,
                    AxStates::SELECTED,
                )
            } else {
                (
                    ColorRole::TextMuted,
                    ColorRole::Background,
                    ColorRole::Border,
                    AxStates::default(),
                )
            };
            let mut label_btn = Element::new(Role::Tab, tab.label.clone())
                .padding_xy(6.0, 2.0)
                .states(st)
                .push(Text::caption(tab.label.clone()).color_role(fg));
            if let Some(ref prefix) = self.action_prefix {
                label_btn = label_btn.action(format!("{prefix}:{}", tab.id));
            }
            let mut pill = Element::row(2.0)
                .key(format!("docktab-{}", tab.id))
                .align(Align::Center)
                .padding_xy(4.0, 2.0)
                .radii([6.0; 4])
                .fill_role(bg)
                .border_role(1.0, border)
                .push(label_btn);
            if tab.closeable {
                let act = self
                    .close_prefix
                    .as_ref()
                    .map(|p| format!("{p}:{}", tab.id));
                pill = pill.push(icon_button(
                    IconId::Close,
                    format!("Close {}", tab.label),
                    12.0,
                    ColorRole::TextMuted,
                    act.as_deref(),
                ));
            }
            bar = bar.push(pill);
        }
        bar
    }
}

impl_view_from!(ToolBar, StatusBar, DockTabs);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::mount::{mount, sync_semantics};
    use forma_layout::Size;
    use forma_runtime::FrameEngine;

    #[test]
    fn toolbar_statusbar_and_docktabs_expose_exact_roles_and_actions() {
        let view: View = Element::column(6.0)
            .push(
                ToolBar::new("Main Tools")
                    .group(vec![ToolBarItem::new("run", "Run").action("tb:run")])
                    .group(vec![ToolBarItem::new("fmt", "Format").action("tb:fmt")])
                    .overflow_action("tb:more"),
            )
            .push(
                DockTabs::new(
                    "Open Files",
                    vec![
                        DockTab::new("main", "main.rs"),
                        DockTab::new("lib", "lib.rs"),
                    ],
                    "main",
                )
                .action_prefix("dt_sel")
                .close_prefix("dt_cls"),
            )
            .push(
                StatusBar::new("IDE Status")
                    .leading(Text::caption("main*"))
                    .trailing(Text::caption("Ln 12, Col 4")),
            )
            .into();
        let mut engine = FrameEngine::new(Size {
            width: 800.0,
            height: 600.0,
        });
        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        let roles: Vec<Role> = mounted.semantics.iter().map(|s| s.role).collect();
        for expected in [Role::Navigation, Role::TabList, Role::Tab, Role::Status] {
            assert!(roles.contains(&expected), "missing role {expected:?}");
        }
        let actions: Vec<&str> = mounted.actions.iter().map(|a| a.name.as_str()).collect();
        for expected in ["tb:run", "tb:fmt", "tb:more", "dt_sel:main", "dt_cls:main"] {
            assert!(actions.contains(&expected), "missing action {expected}");
        }
    }
}
