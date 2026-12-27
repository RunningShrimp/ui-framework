//! 导航类控件:`Tabs`、`SegmentedControl`、`Breadcrumb`、`Pagination`、`Stepper`。
//!
//! `Tabs` 支持 [`Controllable<usize>`]、插槽、`PartOverride` 与 `NodeStateStore` 持久化,
//! 并经 `CustomPaint::Dynamic` 实时响应 Light/Dark/HighContrast 主题切换。

use std::collections::BTreeMap;
use std::sync::Arc;

use forma_design::{
    ControlKind, ControlStyleDelegate, ControlVisualState, DefaultStyleDelegate, IconId,
    PaginationState, PartId, TabsState, TriggerIntent,
};
use forma_kernel::{AxStates, ColorRole, Role};
use forma_runtime::{CustomPaint, Modifier};

use crate::context::Binding;
use crate::view::{Align, Direction, Element, Justify, LocalStateSpec, Text, View};
use crate::widgets::display::pill;
use crate::widgets::{
    Controllable, Icon, PartOverride, Slot, apply_agent_and_modifier, merge_default_part,
};

/// 自定义页签渲染闭包(`(index, label, selected) -> View`)。
pub type TabRenderer = Arc<dyn Fn(usize, &str, bool) -> View + Send + Sync>;

/// `Tabs` 与 `SegmentedControl` 共用的横排单选容器原语。
pub(crate) fn selectable_bar(name: impl Into<String>, role: Role, gap: f32) -> Element {
    Element::new(role, name)
        .direction(Direction::Row)
        .with_gap(gap)
}

/// 复合水平页签组件(连接 [`TabsState`] / [`Controllable<usize>`], 实时动态指示条)。
#[derive(Clone)]
pub struct Tabs {
    /// 无障碍名。
    pub name: String,
    /// 页签标签。
    pub labels: Vec<String>,
    /// 当前选中下标(快照或非受控默认值)。
    pub selected: usize,
    /// 点击页签时发射的行动前缀(`"{prefix}:{index}"`)。
    pub action_prefix: Option<String>,
    selection: Controllable<usize>,
    persist_local: bool,
    leading_slot: Option<Slot>,
    trailing_slot: Option<Slot>,
    panel_slot: Option<Slot>,
    renderer: Option<TabRenderer>,
    parts: BTreeMap<PartId, PartOverride>,
    agent_action_id: Option<String>,
    extra_modifier: Modifier,
}

impl std::fmt::Debug for Tabs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tabs")
            .field("name", &self.name)
            .field("labels", &self.labels)
            .field("selected", &self.selected)
            .field("selection", &self.selection)
            .finish()
    }
}

impl PartialEq for Tabs {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.labels == other.labels
            && self.selected == other.selected
            && self.action_prefix == other.action_prefix
    }
}

impl Tabs {
    fn with_state(
        name: impl Into<String>,
        labels: impl IntoIterator<Item = impl Into<String>>,
        selected: usize,
        selection: Controllable<usize>,
        persist_local: bool,
    ) -> Self {
        let labels: Vec<String> = labels.into_iter().map(Into::into).collect();
        let selected = selected.min(labels.len().saturating_sub(1));
        Self {
            name: name.into(),
            labels,
            selected,
            action_prefix: None,
            selection,
            persist_local,
            leading_slot: None,
            trailing_slot: None,
            panel_slot: None,
            renderer: None,
            parts: BTreeMap::new(),
            agent_action_id: None,
            extra_modifier: Modifier::new(),
        }
    }

    /// 新建页签组(兼容既有 `&TabsState` 快照构造)。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        labels: impl IntoIterator<Item = impl Into<String>>,
        state: &TabsState,
    ) -> Self {
        let sel = state.selected();
        Self::with_state(name, labels, sel, Controllable::default_value(sel), false)
    }
    /// 新建非受控页签组(在 `NodeStateStore` 中按 `NodeId` 持久化 [`TabsState`])。
    #[must_use]
    pub fn uncontrolled(
        name: impl Into<String>,
        labels: impl IntoIterator<Item = impl Into<String>>,
        default_selected: usize,
    ) -> Self {
        Self::with_state(
            name,
            labels,
            default_selected,
            Controllable::default_value(default_selected),
            true,
        )
    }
    /// 新建受控页签组(绑定外部 [`Binding<usize>`])。
    #[must_use]
    pub fn controlled(
        name: impl Into<String>,
        labels: impl IntoIterator<Item = impl Into<String>>,
        binding: Binding<usize>,
    ) -> Self {
        let sel = binding.get().unwrap_or(0);
        Self::with_state(name, labels, sel, Controllable::bound(binding), false)
    }
    /// 设置页签点击行动前缀(各页签发射 `"{prefix}:{index}"`)。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }
    /// 设置双态选中状态。
    #[must_use]
    pub fn selected_controllable(mut self, state: Controllable<usize>) -> Self {
        self.persist_local = !state.is_controlled();
        self.selected = state
            .resolve_with(|| self.selected)
            .min(self.labels.len().saturating_sub(1));
        self.selection = state;
        self
    }
    /// 设置页签栏前导插槽。
    #[must_use]
    pub fn leading(mut self, slot: Slot) -> Self {
        self.leading_slot = Some(slot);
        self
    }
    /// 设置页签栏尾随插槽。
    #[must_use]
    pub fn trailing(mut self, slot: Slot) -> Self {
        self.trailing_slot = Some(slot);
        self
    }
    /// 设置当前激活页签内容面板插槽。
    #[must_use]
    pub fn panel(mut self, slot: Slot) -> Self {
        self.panel_slot = Some(slot);
        self
    }
    /// 设置自定义页签项渲染器。
    #[must_use]
    pub fn tab_renderer(mut self, renderer: TabRenderer) -> Self {
        self.renderer = Some(renderer);
        self
    }

    /// 展开为 `Role::TabList` 横排页签条(若含 `panel` 插槽则包于纵排容器内)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let control = ControlKind::Button(TriggerIntent::Secondary);
        let state = ControlVisualState::rest();
        let selected = self
            .selection
            .resolve_with(|| self.selected)
            .min(self.labels.len().saturating_sub(1));
        let custom_paint = matches!(
            self.parts.get(&PartId::Tab),
            Some(PartOverride::Delegate(_))
        );
        let custom_renderer = self.renderer.is_some();

        let mut bar = merge_default_part(
            selectable_bar(self.name.clone(), Role::TabList, 4.0),
            control,
            PartId::TabList,
            state,
            self.parts.get(&PartId::TabList),
        );
        if self.persist_local {
            bar.local_state = Some(LocalStateSpec::Tabs {
                count: self.labels.len(),
                default_index: selected,
                custom_paint,
                custom_renderer,
            });
        }
        if let Some(ref slot) = self.leading_slot {
            bar = bar.push(slot.clone().into_view());
        }
        for (i, label) in self.labels.iter().enumerate() {
            let active = i == selected;
            let kind = ControlKind::Tab { selected: active };
            let paint = CustomPaint::Dynamic(Arc::new(move |rect, resolved| {
                DefaultStyleDelegate::default().paint_control(kind, state, resolved, rect)
            }));
            let content = match &self.renderer {
                Some(r) => r(i, label, active),
                None => Text::new(label.clone())
                    .color_role(if active {
                        ColorRole::Accent
                    } else {
                        ColorRole::Text
                    })
                    .into(),
            };
            let mut tab = Element::new(Role::Tab, label.clone())
                .key(format!("tab-{i}"))
                .align(Align::Center)
                .justify(Justify::Center)
                .padding(6.0)
                .height(32.0)
                .states(if active {
                    AxStates::SELECTED
                } else {
                    AxStates::default()
                })
                .control_style(kind, state)
                .custom_paint_v2(paint)
                .push(content);
            if let Some(ref prefix) = self.action_prefix {
                tab = tab.action(format!("{prefix}:{i}"));
            }
            bar = bar.push(merge_default_part(
                tab,
                kind,
                PartId::Tab,
                state,
                self.parts.get(&PartId::Tab),
            ));
        }
        if let Some(ref slot) = self.trailing_slot {
            bar = bar.push(slot.clone().into_view());
        }
        let root = match &self.panel_slot {
            Some(panel) => Element::column(8.0)
                .push(bar)
                .push(panel.clone().into_view()),
            None => bar,
        };
        apply_agent_and_modifier(
            root,
            self.agent_action_id.as_deref(),
            &self.name,
            &self.extra_modifier,
        )
    }
}

/// 分段选择器(各段为 `Role::Tab`,发射 `"{prefix}:{index}"`)。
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
        let mut group = selectable_bar(self.name.clone(), Role::TabList, 2.0)
            .padding(2.0)
            .radii([8.0; 4])
            .border_role(1.0, ColorRole::Border)
            .fill_role(ColorRole::Background);
        for (i, option) in self.options.iter().enumerate() {
            let active = i == self.selected;
            let mut seg = Element::new(Role::Tab, option.clone())
                .key(format!("seg-{i}"))
                .align(Align::Center)
                .justify(Justify::Center)
                .padding_xy(10.0, 4.0)
                .radii([6.0; 4])
                .states(if active {
                    AxStates::SELECTED
                } else {
                    AxStates::default()
                })
                .push(Text::caption(option.clone()).color_role(if active {
                    ColorRole::OnAccent
                } else {
                    ColorRole::Text
                }));
            if active {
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
    fn nav_btn(&self, label: String, icon: IconId, disabled: bool, suffix: &str) -> Element {
        let mut btn = Element::new(Role::Button, label)
            .padding_xy(8.0, 4.0)
            .radii([6.0; 4])
            .border_role(1.0, ColorRole::Border)
            .fill_role(ColorRole::Surface)
            .states(if disabled {
                AxStates::DISABLED
            } else {
                AxStates::default()
            })
            .push(Icon::new(icon).size(12.0).color_role(ColorRole::Text));
        if !disabled && let Some(ref prefix) = self.action_prefix {
            btn = btn.action(format!("{prefix}:{suffix}"));
        }
        btn
    }
    /// 展开为 `Role::Navigation` 分页条。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut bar = Element::new(Role::Navigation, self.name.clone())
            .direction(Direction::Row)
            .flex_wrap(true)
            .align(Align::Center)
            .with_gap(6.0)
            .push(self.nav_btn(
                format!("{} Previous page", self.name),
                IconId::ChevronLeft,
                self.current_page <= 1,
                "prev",
            ));
        let start = self.current_page.saturating_sub(2).max(1);
        for page in start..=(start + 4).min(self.total_pages) {
            let active = page == self.current_page;
            let (bg, fg, border, st) = if active {
                (
                    ColorRole::Accent,
                    ColorRole::OnAccent,
                    ColorRole::Accent,
                    AxStates::SELECTED,
                )
            } else {
                (
                    ColorRole::Surface,
                    ColorRole::Text,
                    ColorRole::Border,
                    AxStates::default(),
                )
            };
            let mut btn = Element::new(Role::Button, format!("Page {page}"))
                .key(format!("page-{page}"))
                .padding_xy(8.0, 4.0)
                .radii([6.0; 4])
                .border_role(1.0, border)
                .fill_role(bg)
                .states(st)
                .push(Text::caption(page.to_string()).color_role(fg));
            if let Some(ref prefix) = self.action_prefix {
                btn = btn.action(format!("{prefix}:{page}"));
            }
            bar = bar.push(btn);
        }
        bar.push(self.nav_btn(
            format!("{} Next page", self.name),
            IconId::ChevronRight,
            self.current_page >= self.total_pages,
            "next",
        ))
        .push(pill(
            Role::Generic,
            format!("{} items", self.total_items),
            8.0,
            2.0,
            ColorRole::Surface,
            ColorRole::TextMuted,
            Some(ColorRole::Border),
        ))
    }
}

/// 步骤条(`Role::Navigation`: 已完成渲染 [`IconId::Check`])。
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
            let done = idx < self.current;
            let active = idx == self.current;
            let (bg, fg) = if done {
                (ColorRole::Success, ColorRole::OnAccent)
            } else if active {
                (ColorRole::Accent, ColorRole::OnAccent)
            } else {
                (ColorRole::Border, ColorRole::TextMuted)
            };
            let badge: View = if done {
                Icon::new(IconId::Check).size(12.0).color_role(fg).into()
            } else {
                Text::caption((idx + 1).to_string()).color_role(fg).into()
            };
            let dot = Element::new(Role::Generic, "")
                .width(22.0)
                .height(22.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .radii([11.0; 4])
                .fill_role(bg)
                .push(badge);
            let mut step = Element::new(Role::Button, format!("Step {}: {label}", idx + 1))
                .key(format!("step-{idx}"))
                .direction(Direction::Row)
                .align(Align::Center)
                .with_gap(6.0)
                .states(if active {
                    AxStates::SELECTED
                } else {
                    AxStates::default()
                })
                .push(dot)
                .push(Text::caption(label.clone()).color_role(if active {
                    ColorRole::Text
                } else {
                    ColorRole::TextMuted
                }));
            if let Some(ref prefix) = self.action_prefix {
                step = step.action(format!("{prefix}:{idx}"));
            }
            row = row.push(step);
            if idx + 1 < self.steps.len() {
                row = row.push(
                    Element::new(Role::Generic, "")
                        .width(16.0)
                        .height(2.0)
                        .fill_role(if done {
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

impl_compound_widget!(Tabs);
impl_view_from!(Tabs, SegmentedControl, Breadcrumb, Pagination, Stepper);
