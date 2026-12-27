//! 移动端与列表布局控件(`ADR-021` Tier 2 / Wave 8D):
//! `ListTile`、`Carousel`、`FloatingActionButton`、`SwipeActionRow`、`PullToRefresh`。

use forma_design::dlp::DefaultPack;
use forma_kernel::{AxStates, BoxShadowSpec, ColorRole, Role, Stroke};

use crate::view::{Align, Direction, Element, Justify, Text, View};
use crate::widgets::display::BadgeTone;

/// 标准列表行(`ListTile`: 前导槽 + 标题/副标题 + 尾随槽 + 可选整行点击动作)。
#[derive(Clone, Debug)]
pub struct ListTile {
    /// 行标题(同时作为无障碍名)。
    pub title: String,
    /// 可选副标题。
    pub subtitle: Option<String>,
    /// 可选前导控件(如 `Avatar`/`Badge`/`StatusDot`)。
    pub leading: Option<View>,
    /// 可选尾随控件(如操作按钮/角标/箭头)。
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
        let tokens = DefaultPack.tokens();
        let role = if self.action.is_some() {
            Role::Button
        } else {
            Role::ListItem
        };
        let mut row = Element::new(role, self.title.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .with_gap(10.0)
            .padding_xy(12.0, 10.0)
            .radii([10.0; 4])
            .fill_role(ColorRole::Surface)
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            });
        if let Some(ref action) = self.action {
            row = row.action(action.clone());
        }

        let mut left = Element::row(10.0).align(Align::Center).flex_grow(1.0);
        if let Some(ref lead) = self.leading {
            left = left.push(lead.clone());
        }
        let mut text_col = Element::column(2.0).flex_grow(1.0);
        text_col = text_col.push(Text::new(self.title.clone()).color_role(ColorRole::Text));
        if let Some(ref sub) = self.subtitle {
            text_col = text_col.push(Text::caption(sub.clone()).color_role(ColorRole::TextMuted));
        }
        left = left.push(text_col);
        row = row.push(left);

        if let Some(ref trail) = self.trailing {
            row = row.push(trail.clone());
        }
        row
    }
}

impl From<ListTile> for View {
    fn from(value: ListTile) -> Self {
        View::Element(value.to_element())
    }
}

/// 横向分页轮播容器(`Carousel`: 当前页内容 + 上/下页按钮 + 圆点指示器)。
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
        let tokens = DefaultPack.tokens();
        let mut root = Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Column)
            .with_gap(8.0)
            .padding(10.0)
            .radii([12.0; 4])
            .fill_role(ColorRole::Surface)
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            });

        if let Some(current) = self.items.get(self.active) {
            root = root.push(current.clone());
        } else {
            root = root.push(Text::caption("No slides").color_role(ColorRole::TextMuted));
        }

        if self.items.len() > 1 {
            let mut controls = Element::row(8.0)
                .align(Align::Center)
                .justify(Justify::SpaceBetween);
            if let Some(ref prefix) = self.action_prefix {
                let prev = Element::new(Role::Button, format!("Previous {}", self.name))
                    .width(28.0)
                    .height(24.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .radii([6.0; 4])
                    .fill_role(ColorRole::Elevated)
                    .border(Stroke {
                        width: 1.0,
                        color: tokens.colors.border,
                    })
                    .action(format!("{prefix}:prev"))
                    .push(Text::caption("<").color_role(ColorRole::Text));
                controls = controls.push(prev);
            }

            let mut dots = Element::row(6.0).align(Align::Center);
            for idx in 0..self.items.len() {
                let selected = idx == self.active;
                let mut dot = Element::new(
                    if self.action_prefix.is_some() {
                        Role::Button
                    } else {
                        Role::Generic
                    },
                    format!("{} slide {}", self.name, idx + 1),
                )
                .width(if selected { 18.0 } else { 8.0 })
                .height(8.0)
                .radii([999.0; 4])
                .fill_role(if selected {
                    ColorRole::Accent
                } else {
                    ColorRole::Border
                });
                if selected {
                    dot = dot.states(AxStates::SELECTED);
                }
                if let Some(ref prefix) = self.action_prefix {
                    dot = dot.action(format!("{prefix}:dot:{idx}"));
                }
                dots = dots.push(dot);
            }
            controls = controls.push(dots);

            if let Some(ref prefix) = self.action_prefix {
                let next = Element::new(Role::Button, format!("Next {}", self.name))
                    .width(28.0)
                    .height(24.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .radii([6.0; 4])
                    .fill_role(ColorRole::Elevated)
                    .border(Stroke {
                        width: 1.0,
                        color: tokens.colors.border,
                    })
                    .action(format!("{prefix}:next"))
                    .push(Text::caption(">").color_role(ColorRole::Text));
                controls = controls.push(next);
            }
            root = root.push(controls);
        }
        root
    }
}

impl From<Carousel> for View {
    fn from(value: Carousel) -> Self {
        View::Element(value.to_element())
    }
}

/// 悬浮主操作按钮(`FloatingActionButton`: `Role::Button`,圆角投影强调胶囊)。
#[derive(Clone, Debug)]
pub struct FloatingActionButton {
    /// 显示标签/符号(如 `"+"` 或 `"+ New Post"`)。
    pub label: String,
    /// 无障碍名称。
    pub accessible_name: String,
    /// 是否为扩展胶囊形态(`true`: 带文案宽胶囊,`false`: 48dp 圆形按钮)。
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
        if let Some(ref action) = self.action {
            btn = btn.action(action.clone());
        }
        btn
    }
}

impl From<FloatingActionButton> for View {
    fn from(value: FloatingActionButton) -> Self {
        View::Element(value.to_element())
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
            .with_gap(6.0);
        row = row.push(
            Element::new(Role::Generic, "")
                .flex_grow(1.0)
                .push(self.content.clone()),
        );
        if self.swipe_open {
            for (label, tone, action) in &self.actions {
                let (bg, fg, bg_role, fg_role) = tone.palette();
                let mut pill = Element::new(Role::Button, format!("{label} {}", self.name))
                    .height(36.0)
                    .padding_xy(12.0, 6.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .radii([8.0; 4])
                    .fill(bg)
                    .fill_role(bg_role)
                    .action(action.clone())
                    .push(Text::caption(label.clone()).color(fg).color_role(fg_role));
                if *tone == BadgeTone::Danger {
                    pill = pill.destructive();
                }
                row = row.push(pill);
            }
        }
        row
    }
}

impl From<SwipeActionRow> for View {
    fn from(value: SwipeActionRow) -> Self {
        View::Element(value.to_element())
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
            let header = Element::new(Role::Status, text.clone())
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
                .push(Text::caption(text).color_role(ColorRole::TextMuted));
            root = root.push(header);
        }
        root.push(self.child.clone())
    }
}

impl From<PullToRefresh> for View {
    fn from(value: PullToRefresh) -> Self {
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
    fn mobile_layout_widgets_mount_cleanly() {
        let mut engine = FrameEngine::new(Size {
            width: 402.0,
            height: 874.0,
        });
        let view: View = Element::column(8.0)
            .push(
                PullToRefresh::new(
                    "Feed Refresh",
                    Carousel::new(
                        "Featured",
                        vec![Text::new("Slide 1").into(), Text::new("Slide 2").into()],
                        0,
                    )
                    .action_prefix("car"),
                )
                .refreshing(true),
            )
            .push(
                SwipeActionRow::new(
                    "Draft Item",
                    ListTile::new("Weekly Notes")
                        .subtitle("Updated 2m ago")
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
            .into();

        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();

        let actions: Vec<&str> = mounted.actions.iter().map(|a| a.name.as_str()).collect();
        for expected in [
            "car:prev",
            "car:next",
            "car:dot:0",
            "car:dot:1",
            "tile:open",
            "row:archive",
            "row:delete",
            "fab:new",
        ] {
            assert!(actions.contains(&expected), "missing action {expected}");
        }
        assert!(mounted.semantics.iter().any(|s| s.role == Role::Status));
        assert!(
            mounted
                .semantics
                .iter()
                .filter(|s| s.role.is_interactive())
                .all(|s| !s.name.trim().is_empty())
        );
    }

    #[test]
    fn swipe_action_row_hides_actions_when_closed() {
        let closed = SwipeActionRow::new("Item", Text::new("Body"), false)
            .action_item("Delete", BadgeTone::Danger, "del")
            .to_element();
        assert_eq!(closed.children.len(), 1);
    }

    #[test]
    fn pull_to_refresh_clamps_nan_ratio() {
        let ptr = PullToRefresh::new("Ptr", Text::new("ok")).pull_ratio(f32::NAN);
        assert_eq!(ptr.pull_ratio, 0.0);
    }
}
