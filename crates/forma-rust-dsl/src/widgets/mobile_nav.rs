//! 移动端导航控件(`ADR-021` Tier 2 / Wave 8D):`NavigationHeader`、`BottomNavItem`、`BottomNavigationBar`。

use forma_design::SafeAreaInsets;
use forma_design::dlp::DefaultPack;
use forma_kernel::{AxStates, ColorRole, Role, Stroke};

use crate::view::{Align, Direction, EdgeInsets, Element, Justify, Text, View};
use crate::widgets::display::{Badge, BadgeTone};

/// 顶部导航栏(`AppBar`: 可选返回动作、标题、尾随操作槽,遵循 `SafeAreaInsets`)。
#[derive(Clone, Debug)]
pub struct NavigationHeader {
    /// 标题文本(同时作为无障碍名)。
    pub title: String,
    /// 可选副标题。
    pub subtitle: Option<String>,
    /// 可选返回按钮行动名。
    pub back_action: Option<String>,
    /// 返回按钮无障碍标签。
    pub back_label: String,
    /// 右侧操作槽列表。
    pub trailing: Vec<View>,
    /// 安全区避让内边距。
    pub safe_area: SafeAreaInsets,
}

impl NavigationHeader {
    /// 新建顶部导航栏。
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            back_action: None,
            back_label: String::from("Back"),
            trailing: Vec::new(),
            safe_area: SafeAreaInsets::default(),
        }
    }

    /// 设置可选副标题。
    #[must_use]
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// 绑定返回按钮行动名。
    #[must_use]
    pub fn back_action(mut self, action: impl Into<String>) -> Self {
        self.back_action = Some(action.into());
        self
    }

    /// 设置返回按钮无障碍名称。
    #[must_use]
    pub fn back_label(mut self, label: impl Into<String>) -> Self {
        self.back_label = label.into();
        self
    }

    /// 追加右侧尾随操作控件。
    #[must_use]
    pub fn trailing(mut self, view: impl Into<View>) -> Self {
        self.trailing.push(view.into());
        self
    }

    /// 应用平台安全区避让(`top`/`left`/`right`)。
    #[must_use]
    pub fn safe_area(mut self, insets: SafeAreaInsets) -> Self {
        self.safe_area = insets;
        self
    }

    /// 展开为 `Role::Navigation` 顶栏容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let pad = EdgeInsets::only(
            self.safe_area.top + 10.0,
            self.safe_area.right + 12.0,
            10.0,
            self.safe_area.left + 12.0,
        );
        let mut bar = Element::new(Role::Navigation, self.title.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .with_gap(8.0)
            .padding_insets(pad)
            .fill_role(ColorRole::Elevated)
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            });

        let mut leading = Element::row(8.0).align(Align::Center);
        if let Some(ref action) = self.back_action {
            let back = Element::new(Role::Button, self.back_label.clone())
                .width(36.0)
                .height(36.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .radii([8.0; 4])
                .fill_role(ColorRole::Surface)
                .border(Stroke {
                    width: 1.0,
                    color: tokens.colors.border,
                })
                .action(action.clone())
                .push(Text::new("<").color_role(ColorRole::Text));
            leading = leading.push(back);
        }

        let mut titles = Element::column(1.0);
        titles = titles.push(Text::title(self.title.clone()).color_role(ColorRole::Text));
        if let Some(ref sub) = self.subtitle {
            titles = titles.push(Text::caption(sub.clone()).color_role(ColorRole::TextMuted));
        }
        leading = leading.push(titles);
        bar = bar.push(leading);

        if !self.trailing.is_empty() {
            let mut actions = Element::row(6.0).align(Align::Center);
            for item in &self.trailing {
                actions = actions.push(item.clone());
            }
            bar = bar.push(actions);
        }
        bar
    }
}

impl From<NavigationHeader> for View {
    fn from(value: NavigationHeader) -> Self {
        View::Element(value.to_element())
    }
}

/// 底部导航栏目的地项(支持文案、未读数字徽章或小红点)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BottomNavItem {
    /// 目的地文案(同时作为页签无障碍名)。
    pub label: String,
    /// 可选未读计数徽章。
    pub badge_count: Option<u32>,
    /// 是否显示未读圆点(当 `badge_count` 为空时生效)。
    pub unread_dot: bool,
}

impl BottomNavItem {
    /// 新建底部导航项。
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            badge_count: None,
            unread_dot: false,
        }
    }

    /// 附加未读数字徽章。
    #[must_use]
    pub fn badge(mut self, count: u32) -> Self {
        self.badge_count = Some(count);
        self
    }

    /// 附加未读提示圆点。
    #[must_use]
    pub fn dot(mut self, show: bool) -> Self {
        self.unread_dot = show;
        self
    }
}

/// 移动端底部导航栏(`Role::TabList` 容器,钳制推荐 3–5 项,带角标与 `SafeAreaInsets`)。
#[derive(Clone, Debug)]
pub struct BottomNavigationBar {
    /// 无障碍名。
    pub name: String,
    /// 导航目的地列表。
    pub items: Vec<BottomNavItem>,
    /// 当前选中项索引。
    pub active: usize,
    /// 行动前缀(`"{prefix}:{idx}"`)。
    pub action_prefix: Option<String>,
    /// 安全区避让内边距(避让底部 Home Indicator)。
    pub safe_area: SafeAreaInsets,
}

impl BottomNavigationBar {
    /// 新建底部导航栏。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        items: impl IntoIterator<Item = BottomNavItem>,
        active: usize,
    ) -> Self {
        let collected: Vec<BottomNavItem> = items.into_iter().take(5).collect();
        let clamped_active = if collected.is_empty() {
            0
        } else {
            active.min(collected.len() - 1)
        };
        Self {
            name: name.into(),
            items: collected,
            active: clamped_active,
            action_prefix: None,
            safe_area: SafeAreaInsets::default(),
        }
    }

    /// 设置页签切换行动前缀(`"{prefix}:{idx}"`)。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }

    /// 应用安全区避让(`bottom`/`left`/`right`)。
    #[must_use]
    pub fn safe_area(mut self, insets: SafeAreaInsets) -> Self {
        self.safe_area = insets;
        self
    }

    /// 展开为 `Role::TabList` 底部导航容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let pad = EdgeInsets::only(
            6.0,
            self.safe_area.right + 8.0,
            self.safe_area.bottom + 8.0,
            self.safe_area.left + 8.0,
        );
        let mut bar = Element::new(Role::TabList, self.name.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .justify(Justify::SpaceAround)
            .with_gap(4.0)
            .padding_insets(pad)
            .fill_role(ColorRole::Elevated)
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            });

        for (idx, item) in self.items.iter().enumerate() {
            let is_active = idx == self.active;
            let label_role = if is_active {
                ColorRole::Accent
            } else {
                ColorRole::TextMuted
            };
            let tab_name = match item.badge_count {
                Some(n) if n > 0 => format!("{} ({n} unread)", item.label),
                _ if item.unread_dot => format!("{} (unread)", item.label),
                _ => item.label.clone(),
            };
            let mut tab = Element::new(Role::Tab, tab_name)
                .direction(Direction::Column)
                .align(Align::Center)
                .justify(Justify::Center)
                .with_gap(3.0)
                .padding_xy(8.0, 6.0)
                .flex_grow(1.0)
                .radii([10.0; 4])
                .fill_role(if is_active {
                    ColorRole::Surface
                } else {
                    ColorRole::Elevated
                });
            if is_active {
                tab = tab.states(AxStates::SELECTED);
            }
            if let Some(ref prefix) = self.action_prefix {
                tab = tab.action(format!("{prefix}:{idx}"));
            }

            let mut indicator_row = Element::row(4.0).align(Align::Center);
            let pill = Element::new(Role::Generic, "")
                .width(if is_active { 18.0 } else { 6.0 })
                .height(4.0)
                .radii([999.0; 4])
                .fill_role(label_role);
            indicator_row = indicator_row.push(pill);

            if let Some(count) = item.badge_count
                && count > 0
            {
                let text = if count > 99 {
                    String::from("99+")
                } else {
                    count.to_string()
                };
                indicator_row = indicator_row.push(Badge::new(text).tone(BadgeTone::Danger));
            } else if item.unread_dot {
                indicator_row = indicator_row.push(
                    Element::new(Role::Generic, "Unread indicator")
                        .width(7.0)
                        .height(7.0)
                        .radii([999.0; 4])
                        .fill_role(ColorRole::Danger),
                );
            }

            tab = tab
                .push(indicator_row)
                .push(Text::caption(item.label.clone()).color_role(label_role));
            bar = bar.push(tab);
        }
        bar
    }
}

impl From<BottomNavigationBar> for View {
    fn from(value: BottomNavigationBar) -> Self {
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
    fn navigation_header_and_bottom_bar_mount_with_ax_and_badges() {
        let mut engine = FrameEngine::new(Size {
            width: 402.0,
            height: 874.0,
        });
        let safe = SafeAreaInsets {
            top: 44.0,
            right: 0.0,
            bottom: 34.0,
            left: 0.0,
        };
        let header = NavigationHeader::new("Feed")
            .subtitle("Following")
            .back_action("nav:back")
            .safe_area(safe)
            .trailing(Badge::new("Live").tone(BadgeTone::Success));
        let bar = BottomNavigationBar::new(
            "Main Tabs",
            [
                BottomNavItem::new("Home"),
                BottomNavItem::new("Discover").dot(true),
                BottomNavItem::new("Inbox").badge(12),
                BottomNavItem::new("Profile"),
            ],
            2,
        )
        .action_prefix("tab")
        .safe_area(safe);

        let view: View = Element::column(8.0).push(header).push(bar).into();
        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();

        let actions: Vec<&str> = mounted.actions.iter().map(|a| a.name.as_str()).collect();
        assert!(actions.contains(&"nav:back"));
        assert!(actions.contains(&"tab:0"));
        assert!(actions.contains(&"tab:3"));
        assert!(mounted.semantics.iter().any(|s| s.role == Role::TabList));
        assert!(
            mounted
                .semantics
                .iter()
                .any(|s| s.role == Role::Tab && s.name.contains("12 unread"))
        );
        assert!(
            mounted
                .semantics
                .iter()
                .filter(|s| s.role.is_interactive())
                .all(|s| !s.name.trim().is_empty())
        );
    }

    #[test]
    fn bottom_nav_clamps_items_to_five_and_active_index() {
        let bar = BottomNavigationBar::new(
            "Overflow",
            (0..8).map(|i| BottomNavItem::new(format!("T{i}"))),
            99,
        );
        assert_eq!(bar.items.len(), 5);
        assert_eq!(bar.active, 4);
    }
}
