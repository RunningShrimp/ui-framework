//! 导航类控件:`Tabs`(ADR-021 升级为 `Role::TabList` 容器)、`SegmentedControl`。

use forma_design::PaginationState;
use forma_design::dlp::DefaultPack;
use forma_design::{
    ControlKind, ControlStyleDelegate, ControlVisualState, DefaultStyleDelegate, TabsState,
    tokens_to_resolved,
};
use forma_kernel::{AxStates, ColorRole, Rect, Role, Stroke};

use crate::view::{Align, Direction, Element, Justify, Text, View};
use crate::widgets::checkmark_item;

/// 水平页签组件(连接 [`TabsState`],含可见标签与底部激活指示条)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Tabs {
    /// 无障碍名。
    pub name: String,
    /// 页签标签。
    pub labels: Vec<String>,
    /// 当前选中下标。
    pub selected: usize,
    /// 点击页签时发射的行动前缀(`"{prefix}:{index}"`)。
    pub action_prefix: Option<String>,
}

impl Tabs {
    /// 新建页签组。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        labels: impl IntoIterator<Item = impl Into<String>>,
        state: &TabsState,
    ) -> Self {
        let labels: Vec<String> = labels.into_iter().map(Into::into).collect();
        let selected = state.selected().min(labels.len().saturating_sub(1));
        Self {
            name: name.into(),
            labels,
            selected,
            action_prefix: None,
        }
    }

    /// 设置页签点击行动前缀(各页签发射 `"{prefix}:{index}"`)。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }

    /// 展开为 `Role::TabList` 横排页签条。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let resolved = tokens_to_resolved(&tokens);
        let delegate = DefaultStyleDelegate::default();
        let mut bar = Element::new(Role::TabList, self.name.clone())
            .direction(Direction::Row)
            .with_gap(4.0);
        for (i, label) in self.labels.iter().enumerate() {
            let is_selected = i == self.selected;
            let kind = ControlKind::Tab {
                selected: is_selected,
            };
            let state = ControlVisualState::rest();
            let custom = delegate.paint_control(
                kind,
                state,
                &resolved,
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 80.0,
                    height: 32.0,
                },
            );
            let mut tab = Element::new(Role::Tab, label.clone())
                .key(format!("tab-{i}"))
                .align(Align::Center)
                .justify(Justify::Center)
                .padding(6.0)
                .height(32.0)
                .states(if is_selected {
                    AxStates::SELECTED
                } else {
                    AxStates::default()
                })
                .control_style(kind, state)
                .custom_paint(custom)
                .push(Text::new(label.clone()).color_role(if is_selected {
                    ColorRole::Accent
                } else {
                    ColorRole::Text
                }));
            if let Some(ref prefix) = self.action_prefix {
                tab = tab.action(format!("{prefix}:{i}"));
            }
            bar = bar.push(tab);
        }
        bar
    }
}

impl From<Tabs> for View {
    fn from(value: Tabs) -> Self {
        View::Element(value.to_element())
    }
}

/// 分段选择器(`SegmentedControl`: 各段为 `Role::Tab`,发射 `"{prefix}:{index}"`)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SegmentedControl {
    /// 无障碍名。
    pub name: String,
    /// 可选项标签。
    pub options: Vec<String>,
    /// 当前选中下标。
    pub selected: usize,
    /// 行动前缀。
    pub action_prefix: Option<String>,
}

impl SegmentedControl {
    /// 新建分段选择器。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        options: impl IntoIterator<Item = impl Into<String>>,
        selected: usize,
    ) -> Self {
        let options: Vec<String> = options.into_iter().map(Into::into).collect();
        let selected = selected.min(options.len().saturating_sub(1));
        Self {
            name: name.into(),
            options,
            selected,
            action_prefix: None,
        }
    }

    /// 设置点击行动前缀(各段发射 `"{prefix}:{index}"`)。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }

    /// 展开为横排分段胶囊条。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let mut group = Element::new(Role::TabList, self.name.clone())
            .direction(Direction::Row)
            .with_gap(2.0)
            .padding(2.0)
            .radii([8.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .fill_role(ColorRole::Background);
        for (i, option) in self.options.iter().enumerate() {
            let is_selected = i == self.selected;
            let mut seg = Element::new(Role::Tab, option.clone())
                .key(format!("seg-{i}"))
                .align(Align::Center)
                .justify(Justify::Center)
                .padding_xy(10.0, 4.0)
                .radii([6.0; 4])
                .states(if is_selected {
                    AxStates::SELECTED
                } else {
                    AxStates::default()
                })
                .push(Text::caption(option.clone()).color_role(if is_selected {
                    ColorRole::OnAccent
                } else {
                    ColorRole::Text
                }));
            if is_selected {
                seg = seg.fill_role(ColorRole::Accent);
            }
            if let Some(ref prefix) = self.action_prefix {
                seg = seg.action(format!("{prefix}:{i}"));
            }
            group = group.push(seg);
        }
        group
    }
}

impl From<SegmentedControl> for View {
    fn from(value: SegmentedControl) -> Self {
        View::Element(value.to_element())
    }
}

/// 面包屑层级导航(`Role::Navigation`: `/` 分隔 + 可点击祖先 `"{prefix}:{idx}"`)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Breadcrumb {
    /// 无障碍名。
    pub name: String,
    /// 层级路径段。
    pub segments: Vec<String>,
    /// 祖先段点击行动前缀。
    pub action_prefix: Option<String>,
}

impl Breadcrumb {
    /// 新建面包屑导航。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        segments: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            name: name.into(),
            segments: segments.into_iter().map(Into::into).collect(),
            action_prefix: None,
        }
    }

    /// 设置点击行动前缀(各祖先发射 `"{prefix}:{idx}"`)。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }

    /// 展开为 `Role::Navigation` 横排面包屑。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut nav = Element::new(Role::Navigation, self.name.clone())
            .direction(Direction::Row)
            .flex_wrap(true)
            .align(Align::Center)
            .with_gap(6.0);
        let last = self.segments.len().saturating_sub(1);
        for (idx, seg) in self.segments.iter().enumerate() {
            if idx > 0 {
                nav = nav.push(Text::caption("/").color_role(ColorRole::TextMuted));
            }
            if idx < last {
                let mut btn = Element::new(Role::Link, seg.clone())
                    .key(format!("crumb-{idx}"))
                    .push(Text::caption(seg.clone()).color_role(ColorRole::Accent));
                if let Some(ref prefix) = self.action_prefix {
                    btn = btn.action(format!("{prefix}:{idx}"));
                }
                nav = nav.push(btn);
            } else {
                nav = nav.push(Text::caption(seg.clone()).color_role(ColorRole::Text));
            }
        }
        nav
    }
}

impl From<Breadcrumb> for View {
    fn from(value: Breadcrumb) -> Self {
        View::Element(value.to_element())
    }
}

/// 分页导航条(`Role::Navigation`,绑定 [`PaginationState`])。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Pagination {
    /// 无障碍名。
    pub name: String,
    /// 当前页(1-indexed)。
    pub current_page: usize,
    /// 总页数。
    pub total_pages: usize,
    /// 总条数。
    pub total_items: usize,
    /// 行动前缀(`"{p}:prev"`, `"{p}:next"`, `"{p}:{page}"`)。
    pub action_prefix: Option<String>,
}

impl Pagination {
    /// 从 [`PaginationState`] 构造分页条。
    #[must_use]
    pub fn from_state(name: impl Into<String>, state: &PaginationState) -> Self {
        Self {
            name: name.into(),
            current_page: state.current_page(),
            total_pages: state.total_pages(),
            total_items: state.total_items(),
            action_prefix: None,
        }
    }

    /// 设置点击行动前缀。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }

    /// 展开为 `Role::Navigation` 分页条。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let mut bar = Element::new(Role::Navigation, self.name.clone())
            .direction(Direction::Row)
            .flex_wrap(true)
            .align(Align::Center)
            .with_gap(6.0);

        let mut prev = Element::new(Role::Button, format!("{} Previous page", self.name))
            .padding_xy(8.0, 4.0)
            .radii([6.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .fill_role(ColorRole::Surface)
            .states(if self.current_page <= 1 {
                AxStates::DISABLED
            } else {
                AxStates::default()
            })
            .push(Text::caption("‹").color_role(ColorRole::Text));
        if self.current_page > 1
            && let Some(ref prefix) = self.action_prefix
        {
            prev = prev.action(format!("{prefix}:prev"));
        }
        bar = bar.push(prev);

        let win_start = self.current_page.saturating_sub(2).max(1);
        let win_end = (win_start + 4).min(self.total_pages);
        for page in win_start..=win_end {
            let active = page == self.current_page;
            let mut btn = Element::new(Role::Button, format!("Page {page}"))
                .key(format!("page-{page}"))
                .padding_xy(8.0, 4.0)
                .radii([6.0; 4])
                .border(Stroke {
                    width: 1.0,
                    color: if active {
                        tokens.colors.accent
                    } else {
                        tokens.colors.border
                    },
                })
                .fill_role(if active {
                    ColorRole::Accent
                } else {
                    ColorRole::Surface
                })
                .states(if active {
                    AxStates::SELECTED
                } else {
                    AxStates::default()
                })
                .push(Text::caption(page.to_string()).color_role(if active {
                    ColorRole::OnAccent
                } else {
                    ColorRole::Text
                }));
            if let Some(ref prefix) = self.action_prefix {
                btn = btn.action(format!("{prefix}:{page}"));
            }
            bar = bar.push(btn);
        }

        let mut next = Element::new(Role::Button, format!("{} Next page", self.name))
            .padding_xy(8.0, 4.0)
            .radii([6.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .fill_role(ColorRole::Surface)
            .states(if self.current_page >= self.total_pages {
                AxStates::DISABLED
            } else {
                AxStates::default()
            })
            .push(Text::caption("›").color_role(ColorRole::Text));
        if self.current_page < self.total_pages
            && let Some(ref prefix) = self.action_prefix
        {
            next = next.action(format!("{prefix}:next"));
        }
        bar = bar.push(next);
        bar = bar.push(
            Element::new(Role::Generic, format!("{} total", self.total_items))
                .padding_xy(8.0, 2.0)
                .radii([999.0; 4])
                .fill_role(ColorRole::Surface)
                .border(Stroke {
                    width: 1.0,
                    color: tokens.colors.border,
                })
                .push(
                    Text::caption(format!("{} items", self.total_items))
                        .color_role(ColorRole::TextMuted),
                ),
        );
        bar
    }
}

impl From<Pagination> for View {
    fn from(value: Pagination) -> Self {
        View::Element(value.to_element())
    }
}

/// 步骤条(`Role::Navigation`: 已完成 `Success` / 当前 `Accent` / 待完成 `Border`)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Stepper {
    /// 无障碍名。
    pub name: String,
    /// 步骤标签。
    pub steps: Vec<String>,
    /// 当前激活步骤下标(0-indexed)。
    pub current: usize,
    /// 可选点击行动前缀(`"{prefix}:{idx}"`)。
    pub action_prefix: Option<String>,
}

impl Stepper {
    /// 新建步骤条。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        steps: impl IntoIterator<Item = impl Into<String>>,
        current: usize,
    ) -> Self {
        let steps: Vec<String> = steps.into_iter().map(Into::into).collect();
        let current = current.min(steps.len().saturating_sub(1));
        Self {
            name: name.into(),
            steps,
            current,
            action_prefix: None,
        }
    }

    /// 设置点击行动前缀。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }

    /// 展开为 `Role::Navigation` 横排步骤指示条。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut row = Element::new(Role::Navigation, self.name.clone())
            .direction(Direction::Row)
            .flex_wrap(true)
            .align(Align::Center)
            .with_gap(8.0);
        for (idx, label) in self.steps.iter().enumerate() {
            let (badge_role, txt_role, badge_txt) = if idx < self.current {
                (ColorRole::Success, ColorRole::OnAccent, None)
            } else if idx == self.current {
                (
                    ColorRole::Accent,
                    ColorRole::OnAccent,
                    Some((idx + 1).to_string()),
                )
            } else {
                (
                    ColorRole::Border,
                    ColorRole::TextMuted,
                    Some((idx + 1).to_string()),
                )
            };
            let mut dot = Element::new(Role::Generic, "")
                .width(22.0)
                .height(22.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .radii([11.0; 4])
                .fill_role(badge_role);
            if let Some(txt) = badge_txt {
                dot = dot.push(Text::caption(txt).color_role(txt_role));
            } else {
                let on_accent = tokens_to_resolved(&DefaultPack.tokens()).get(ColorRole::OnAccent);
                dot = dot.push(
                    Element::new(Role::Generic, "")
                        .width(12.0)
                        .height(12.0)
                        .custom_paint(vec![checkmark_item(12.0, on_accent)]),
                );
            }
            let label_role = if idx == self.current {
                ColorRole::Text
            } else {
                ColorRole::TextMuted
            };
            let mut step = Element::new(Role::Button, format!("Step {}: {label}", idx + 1))
                .key(format!("step-{idx}"))
                .direction(Direction::Row)
                .align(Align::Center)
                .with_gap(6.0)
                .states(if idx == self.current {
                    AxStates::SELECTED
                } else {
                    AxStates::default()
                })
                .push(dot)
                .push(Text::caption(label.clone()).color_role(label_role));
            if let Some(ref prefix) = self.action_prefix {
                step = step.action(format!("{prefix}:{idx}"));
            }
            row = row.push(step);
            if idx + 1 < self.steps.len() {
                row = row.push(
                    Element::new(Role::Generic, "")
                        .width(16.0)
                        .height(2.0)
                        .fill_role(if idx < self.current {
                            ColorRole::Success
                        } else {
                            ColorRole::Border
                        }),
                );
            }
        }
        row
    }
}

impl From<Stepper> for View {
    fn from(value: Stepper) -> Self {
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
    fn breadcrumb_pagination_and_stepper_emit_expected_roles_and_actions() {
        let mut pg = PaginationState::new(120, 10);
        pg.go_to(3);
        let view: View = Element::column(8.0)
            .push(Breadcrumb::new("Path", ["Home", "Admin", "Users"]).action_prefix("bc"))
            .push(Pagination::from_state("Table Pages", &pg).action_prefix("pg"))
            .push(Stepper::new("Flow", ["Cart", "Pay", "Done"], 1).action_prefix("st"))
            .into();
        let mut engine = FrameEngine::new(Size {
            width: 640.0,
            height: 400.0,
        });
        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        assert!(
            mounted
                .semantics
                .iter()
                .filter(|s| s.role == Role::Navigation)
                .count()
                == 3
        );
        let names: Vec<&str> = mounted.actions.iter().map(|a| a.name.as_str()).collect();
        for expected in ["bc:0", "bc:1", "pg:prev", "pg:next", "pg:3", "st:0", "st:2"] {
            assert!(names.contains(&expected), "missing {expected} in {names:?}");
        }
        assert!(!names.contains(&"bc:2"));
    }
}
