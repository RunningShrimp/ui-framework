//! 移动端布局与导航控件(合并 `mobile_layout` + `mobile_nav`, ADR-021 Wave 8D):
//! `ListTile`、`Carousel`、`FloatingActionButton`、`SwipeActionRow`、`PullToRefresh`、
//! `NavigationHeader`、`BottomNavItem`、`BottomNavigationBar`。

use forma_design::{BoxShadowSpec, IconId, SafeAreaInsets};
use forma_kernel::{AxStates, ColorRole, Role};

use crate::view::{Align, Direction, EdgeInsets, Element, Justify, Text, View};
use crate::widgets::display::{Badge, BadgeTone};
use crate::widgets::icon_button;

/// 标准列表行(`ListTile`: 前导槽 + 标题/副标题 + 尾随槽 + 可选整行点击动作)。
#[derive(Clone, Debug)]
pub struct ListTile {
    /// 行标题(同时作为无障碍名)。
    pub title: String,
    /// 可选副标题。
    pub subtitle: Option<String>,
    /// 可选前导控件。
    pub leading: Option<View>,
    /// 可选尾随控件。
    pub trailing: Option<View>,
    /// 可选点击行动名。
    pub action: Option<String>,
}

impl ListTile {
    /// 新建标准列表行。
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            leading: None,
            trailing: None,
            action: None,
        }
    }
    /// 设置副标题。
    #[must_use]
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }
    /// 设置前导槽内容。
    #[must_use]
    pub fn leading(mut self, view: impl Into<View>) -> Self {
        self.leading = Some(view.into());
        self
    }
    /// 设置尾随槽内容。
    #[must_use]
    pub fn trailing(mut self, view: impl Into<View>) -> Self {
        self.trailing = Some(view.into());
        self
    }
    /// 绑定整行点击行动名(启用后角色升级为 `Role::Button`)。
    #[must_use]
    pub fn action(mut self, action: impl Into<String>) -> Self {
        self.action = Some(action.into());
        self
    }
    /// 展开为横排列表行元素。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut row = Element::new(
            if self.action.is_some() {
                Role::Button
            } else {
                Role::ListItem
            },
            self.title.clone(),
        )
        .direction(Direction::Row)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .with_gap(10.0)
        .padding_xy(12.0, 10.0)
        .radii([10.0; 4])
        .fill_role(ColorRole::Surface)
        .border_role(1.0, ColorRole::Border);
        if let Some(ref a) = self.action {
            row = row.action(a.clone());
        }
        let mut left = Element::row(10.0).align(Align::Center).flex_grow(1.0);
        if let Some(ref lead) = self.leading {
            left = left.push(lead.clone());
        }
        let mut text_col = Element::column(2.0)
            .flex_grow(1.0)
            .push(Text::new(self.title.clone()).color_role(ColorRole::Text));
        if let Some(ref sub) = self.subtitle {
            text_col = text_col.push(Text::caption(sub.clone()).color_role(ColorRole::TextMuted));
        }
        row = row.push(left.push(text_col));
        if let Some(ref trail) = self.trailing {
            row = row.push(trail.clone());
        }
        row
    }
}

/// 横向分页轮播容器(`Carousel`: 当前页内容 + `IconId::{ChevronLeft, ChevronRight}` + 圆点指示器)。
#[derive(Clone, Debug)]
pub struct Carousel {
    /// 无障碍名。
    pub name: String,
    /// 分页视图项列表。
    pub items: Vec<View>,
    /// 当前页索引。
    pub active: usize,
    /// 可选行动前缀(`"{prefix}:prev"` / `"{prefix}:next"` / `"{prefix}:dot:{idx}"`)。
    pub action_prefix: Option<String>,
}

impl Carousel {
    /// 新建分页轮播容器。
    #[must_use]
    pub fn new(name: impl Into<String>, items: Vec<View>, active: usize) -> Self {
        let clamped = if items.is_empty() {
            0
        } else {
            active.min(items.len() - 1)
        };
        Self {
            name: name.into(),
            items,
            active: clamped,
            action_prefix: None,
        }
    }
    /// 设置分页控制行动前缀。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }
    /// 展开为带指示器与翻页控件的容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut root = Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Column)
            .with_gap(8.0)
            .padding(10.0)
            .radii([12.0; 4])
            .fill_role(ColorRole::Surface)
            .border_role(1.0, ColorRole::Border);
        root = if let Some(cur) = self.items.get(self.active) {
            root.push(cur.clone())
        } else {
            root.push(Text::caption("No slides").color_role(ColorRole::TextMuted))
        };
        if self.items.len() > 1 {
            let mut controls = Element::row(8.0)
                .align(Align::Center)
                .justify(Justify::SpaceBetween);
            if let Some(ref prefix) = self.action_prefix {
                controls = controls.push(
                    icon_button(
                        IconId::ChevronLeft,
                        format!("Previous {}", self.name),
                        14.0,
                        ColorRole::Text,
                        Some(&format!("{prefix}:prev")),
                    )
                    .fill_role(ColorRole::Elevated)
                    .border_role(1.0, ColorRole::Border),
                );
            }
            let dots =
                (0..self.items.len()).fold(Element::row(6.0).align(Align::Center), |row, idx| {
                    let sel = idx == self.active;
                    let mut dot = Element::new(
                        if self.action_prefix.is_some() {
                            Role::Button
                        } else {
                            Role::Generic
                        },
                        format!("{} slide {}", self.name, idx + 1),
                    )
                    .width(if sel { 18.0 } else { 8.0 })
                    .height(8.0)
                    .radii([999.0; 4])
                    .fill_role(if sel {
                        ColorRole::Accent
                    } else {
                        ColorRole::Border
                    });
                    if sel {
                        dot = dot.states(AxStates::SELECTED);
                    }
                    if let Some(ref prefix) = self.action_prefix {
                        dot = dot.action(format!("{prefix}:dot:{idx}"));
                    }
                    row.push(dot)
                });
            controls = controls.push(dots);
            if let Some(ref prefix) = self.action_prefix {
                controls = controls.push(
                    icon_button(
                        IconId::ChevronRight,
                        format!("Next {}", self.name),
                        14.0,
                        ColorRole::Text,
                        Some(&format!("{prefix}:next")),
                    )
                    .fill_role(ColorRole::Elevated)
                    .border_role(1.0, ColorRole::Border),
                );
            }
            root = root.push(controls);
        }
        root
    }
}

/// 悬浮主操作按钮(`FloatingActionButton`: `Role::Button`,圆角投影强调胶囊)。
#[derive(Clone, Debug)]
pub struct FloatingActionButton {
    /// 显示标签/符号。
    pub label: String,
    /// 无障碍名称。
    pub accessible_name: String,
    /// 是否为扩展胶囊形态。
    pub extended: bool,
    /// 可选点击行动名。
    pub action: Option<String>,
}

impl FloatingActionButton {
    /// 新建圆形悬浮按钮。
    #[must_use]
    pub fn new(label: impl Into<String>, accessible_name: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            accessible_name: accessible_name.into(),
            extended: false,
            action: None,
        }
    }
    /// 切换为扩展胶囊形态。
    #[must_use]
    pub fn extended(mut self, extended: bool) -> Self {
        self.extended = extended;
        self
    }
    /// 绑定点击行动名。
    #[must_use]
    pub fn action(mut self, action: impl Into<String>) -> Self {
        self.action = Some(action.into());
        self
    }
    /// 展开为带投影的强调色按钮。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut btn = Element::new(Role::Button, self.accessible_name.clone())
            .align(Align::Center)
            .justify(Justify::Center)
            .radii([999.0; 4])
            .fill_role(ColorRole::Accent)
            .shadow(BoxShadowSpec {
                color: [0, 0, 0, 56],
                blur: 14.0,
                spread: 0.0,
                offset: (0.0, 4.0),
            })
            .push(Text::new(self.label.clone()).color_role(ColorRole::OnAccent));
        btn = if self.extended {
            btn.height(44.0).padding_xy(16.0, 10.0)
        } else {
            btn.width(48.0).height(48.0)
        };
        if let Some(ref a) = self.action {
            btn = btn.action(a.clone());
        }
        btn
    }
}

/// 滑动露出尾随动作行(`SwipeActionRow`: 主卡片 + `swipe_open` 时可见的语义动作胶囊)。
#[derive(Clone, Debug)]
pub struct SwipeActionRow {
    /// 行无障碍名。
    pub name: String,
    /// 主内容视图。
    pub content: View,
    /// 尾随动作列表 `(label, tone, action_name)`。
    pub actions: Vec<(String, BadgeTone, String)>,
    /// 是否处于滑开露出动作态。
    pub swipe_open: bool,
}

impl SwipeActionRow {
    /// 新建可滑动露出动作的行容器。
    #[must_use]
    pub fn new(name: impl Into<String>, content: impl Into<View>, swipe_open: bool) -> Self {
        Self {
            name: name.into(),
            content: content.into(),
            actions: Vec::new(),
            swipe_open,
        }
    }
    /// 追加一个尾随操作胶囊。
    #[must_use]
    pub fn action_item(
        mut self,
        label: impl Into<String>,
        tone: BadgeTone,
        action: impl Into<String>,
    ) -> Self {
        self.actions.push((label.into(), tone, action.into()));
        self
    }
    /// 展开为横排行 + 条件尾随动作按钮条。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut row = Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(6.0)
            .push(
                Element::new(Role::Generic, "")
                    .flex_grow(1.0)
                    .push(self.content.clone()),
            );
        if self.swipe_open {
            for (label, tone, action) in &self.actions {
                let (bg, fg) = tone.color_roles();
                let mut pill = Element::new(Role::Button, format!("{label} {}", self.name))
                    .height(36.0)
                    .padding_xy(12.0, 6.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .radii([8.0; 4])
                    .fill_role(bg)
                    .action(action.clone())
                    .push(Text::caption(label.clone()).color_role(fg));
                if *tone == BadgeTone::Danger {
                    pill = pill.destructive();
                }
                row = row.push(pill);
            }
        }
        row
    }
}

/// 下拉刷新包装容器(`PullToRefresh`: 根据 `refreshing` / `pull_ratio` 呈现顶部紧凑刷新指示条)。
#[derive(Clone, Debug)]
pub struct PullToRefresh {
    /// 无障碍名。
    pub name: String,
    /// 是否正在刷新。
    pub refreshing: bool,
    /// 下拉进度比例 `[0.0, 1.0]`。
    pub pull_ratio: f32,
    /// 被包裹的内容视图。
    pub child: View,
}

impl PullToRefresh {
    /// 新建下拉刷新包装容器。
    #[must_use]
    pub fn new(name: impl Into<String>, child: impl Into<View>) -> Self {
        Self {
            name: name.into(),
            refreshing: false,
            pull_ratio: 0.0,
            child: child.into(),
        }
    }
    /// 设置是否处于刷新中。
    #[must_use]
    pub fn refreshing(mut self, refreshing: bool) -> Self {
        self.refreshing = refreshing;
        self
    }
    /// 设置下拉阻尼比例 `[0.0, 1.0]`。
    #[must_use]
    pub fn pull_ratio(mut self, ratio: f32) -> Self {
        self.pull_ratio = if ratio.is_finite() {
            ratio.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self
    }
    /// 展开为条件刷新头部 + 子内容容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut root = Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Column)
            .with_gap(8.0);
        if self.refreshing || self.pull_ratio > 0.01 {
            let pct = (self.pull_ratio * 100.0).round() as u32;
            let text = if self.refreshing {
                String::from("Refreshing feed...")
            } else if pct >= 100 {
                String::from("Release to refresh")
            } else {
                format!("Pull to refresh ({pct}%)")
            };
            root = root.push(
                Element::new(Role::Status, text.clone())
                    .direction(Direction::Row)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .with_gap(8.0)
                    .padding_xy(12.0, 6.0)
                    .radii([999.0; 4])
                    .fill_role(ColorRole::Surface)
                    .push(
                        Element::new(Role::Generic, "")
                            .width(8.0)
                            .height(8.0)
                            .radii([999.0; 4])
                            .fill_role(if self.refreshing {
                                ColorRole::Accent
                            } else {
                                ColorRole::TextMuted
                            }),
                    )
                    .push(Text::caption(text).color_role(ColorRole::TextMuted)),
            );
        }
        root.push(self.child.clone())
    }
}

/// 顶部导航栏(`NavigationHeader`: 可选返回动作、标题、尾随操作槽,遵循 `SafeAreaInsets`)。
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
    /// 应用平台安全区避让。
    #[must_use]
    pub fn safe_area(mut self, insets: SafeAreaInsets) -> Self {
        self.safe_area = insets;
        self
    }
    /// 展开为 `Role::Navigation` 顶栏容器(`IconId::ChevronLeft`)。
    #[must_use]
    pub fn to_element(&self) -> Element {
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
            .border_role(1.0, ColorRole::Border);
        let mut leading = Element::row(8.0).align(Align::Center);
        if let Some(ref action) = self.back_action {
            leading = leading.push(
                icon_button(
                    IconId::ChevronLeft,
                    self.back_label.clone(),
                    16.0,
                    ColorRole::Text,
                    Some(action),
                )
                .width(36.0)
                .height(36.0)
                .fill_role(ColorRole::Surface)
                .border_role(1.0, ColorRole::Border),
            );
        }
        let mut titles =
            Element::column(1.0).push(Text::title(self.title.clone()).color_role(ColorRole::Text));
        if let Some(ref sub) = self.subtitle {
            titles = titles.push(Text::caption(sub.clone()).color_role(ColorRole::TextMuted));
        }
        bar = bar.push(leading.push(titles));
        if !self.trailing.is_empty() {
            bar = bar.push(
                self.trailing
                    .iter()
                    .fold(Element::row(6.0).align(Align::Center), |r, v| {
                        r.push(v.clone())
                    }),
            );
        }
        bar
    }
}

/// 底部导航栏目的地项(支持文案、未读数字徽章或小红点)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BottomNavItem {
    /// 目的地文案(同时作为页签无障碍名)。
    pub label: String,
    /// 可选未读计数徽章。
    pub badge_count: Option<u32>,
    /// 是否显示未读圆点。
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
    /// 安全区避让内边距。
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
        let clamped = if collected.is_empty() {
            0
        } else {
            active.min(collected.len() - 1)
        };
        Self {
            name: name.into(),
            items: collected,
            active: clamped,
            action_prefix: None,
            safe_area: SafeAreaInsets::default(),
        }
    }
    /// 设置页签切换行动前缀。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }
    /// 应用安全区避让。
    #[must_use]
    pub fn safe_area(mut self, insets: SafeAreaInsets) -> Self {
        self.safe_area = insets;
        self
    }
    /// 展开为 `Role::TabList` 底部导航容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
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
            .border_role(1.0, ColorRole::Border);
        for (idx, item) in self.items.iter().enumerate() {
            let active = idx == self.active;
            let fg = if active {
                ColorRole::Accent
            } else {
                ColorRole::TextMuted
            };
            let tab_name = match item.badge_count {
                Some(n) if n > 0 => format!("{} ({n} unread)", item.label),
                _ if item.unread_dot => format!("{} (unread)", item.label),
                _ => item.label.clone(),
            };
            let mut ind = Element::row(4.0).align(Align::Center).push(
                Element::new(Role::Generic, "")
                    .width(if active { 18.0 } else { 6.0 })
                    .height(4.0)
                    .radii([999.0; 4])
                    .fill_role(fg),
            );
            if let Some(n) = item.badge_count
                && n > 0
            {
                ind = ind.push(
                    Badge::new(if n > 99 {
                        String::from("99+")
                    } else {
                        n.to_string()
                    })
                    .tone(BadgeTone::Danger),
                );
            } else if item.unread_dot {
                ind = ind.push(
                    Element::new(Role::Generic, "Unread indicator")
                        .width(7.0)
                        .height(7.0)
                        .radii([999.0; 4])
                        .fill_role(ColorRole::Danger),
                );
            }
            let mut tab = Element::new(Role::Tab, tab_name)
                .direction(Direction::Column)
                .align(Align::Center)
                .justify(Justify::Center)
                .with_gap(3.0)
                .padding_xy(8.0, 6.0)
                .flex_grow(1.0)
                .radii([10.0; 4])
                .fill_role(if active {
                    ColorRole::Surface
                } else {
                    ColorRole::Elevated
                })
                .push(ind)
                .push(Text::caption(item.label.clone()).color_role(fg));
            if active {
                tab = tab.states(AxStates::SELECTED);
            }
            if let Some(ref prefix) = self.action_prefix {
                tab = tab.action(format!("{prefix}:{idx}"));
            }
            bar = bar.push(tab);
        }
        bar
    }
}

impl_view_from!(
    ListTile,
    Carousel,
    FloatingActionButton,
    SwipeActionRow,
    PullToRefresh,
    NavigationHeader,
    BottomNavigationBar
);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::mount::{mount, sync_semantics};
    use forma_layout::Size;
    use forma_runtime::FrameEngine;

    #[test]
    fn mobile_layout_and_nav_widgets_mount_cleanly() {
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
        let view: View = Element::column(8.0)
            .push(
                NavigationHeader::new("Feed")
                    .subtitle("Following")
                    .back_action("nav:back")
                    .safe_area(safe)
                    .trailing(Badge::new("Live").tone(BadgeTone::Success)),
            )
            .push(
                PullToRefresh::new(
                    "Feed Refresh",
                    Carousel::new(
                        "Featured",
                        vec![Text::new("S1").into(), Text::new("S2").into()],
                        0,
                    )
                    .action_prefix("car"),
                )
                .refreshing(true),
            )
            .push(
                SwipeActionRow::new(
                    "Draft",
                    ListTile::new("Notes")
                        .subtitle("2m ago")
                        .action("tile:open"),
                    true,
                )
                .action_item("Archive", BadgeTone::Info, "row:archive")
                .action_item("Delete", BadgeTone::Danger, "row:delete"),
            )
            .push(
                FloatingActionButton::new("+ New", "Create post")
                    .extended(true)
                    .action("fab:new"),
            )
            .push(
                BottomNavigationBar::new(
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
                .safe_area(safe),
            )
            .into();
        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        let actions: Vec<&str> = mounted.actions.iter().map(|a| a.name.as_str()).collect();
        for expected in [
            "nav:back",
            "car:prev",
            "car:next",
            "car:dot:0",
            "tile:open",
            "row:archive",
            "row:delete",
            "fab:new",
            "tab:0",
            "tab:3",
        ] {
            assert!(actions.contains(&expected), "missing action {expected}");
        }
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
        assert_eq!(
            BottomNavigationBar::new(
                "Overflow",
                (0..8).map(|i| BottomNavItem::new(format!("T{i}"))),
                99
            )
            .active,
            4
        );
        assert_eq!(
            SwipeActionRow::new("Item", Text::new("Body"), false)
                .action_item("Del", BadgeTone::Danger, "del")
                .to_element()
                .children
                .len(),
            1
        );
        assert_eq!(
            PullToRefresh::new("Ptr", Text::new("ok"))
                .pull_ratio(f32::NAN)
                .pull_ratio,
            0.0
        );
    }
}
