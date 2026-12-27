//! 布局与响应式容器控件:`SplitPane`、`Accordion`、
//! `ResponsiveGrid`、`AdaptiveShell`、`ContainerQueryBox`。
//!
//! `SplitPane` 接入 `Gesture::Drag` + `GestureA11yFallback`;
//! `Accordion` 采用 [`IconId::{ChevronDown, ChevronRight}`] 与 `NodeStateStore` 持久化。

use std::collections::BTreeMap;

use forma_design::responsive::{ContainerSizeClass, FluidScale, ViewportMetrics};
use forma_design::{
    ControlKind, ControlVisualState, IconId, NavigationMode, PartId, TriggerIntent,
};
use forma_kernel::{AxStates, ColorRole, NodeId, Role};
use forma_runtime::{
    Gesture, GestureA11yFallback, GestureAxis, GestureBinding, GestureOutcome, Modifier, ModifierOp,
};

use crate::context::Binding;
use crate::view::{Align, Direction, EdgeInsets, Element, Justify, LocalStateSpec, Text, View};
use crate::widgets::display::Divider;
use crate::widgets::{CompoundWidget, Controllable, Icon, PartOverride, merge_default_part};

/// 可调整宽度的分栏容器(支持水平/垂直分割、百分比比例与 `Gesture::Drag` 握把)。
#[derive(Clone, Debug)]
pub struct SplitPane {
    /// 无障碍名。
    pub name: String,
    /// 前导面板尺寸(dp; 未设置 `ratio` 时生效)。
    pub split_px: f32,
    /// 最小尺寸(dp)。
    pub min_px: f32,
    /// 最大尺寸(dp)。
    pub max_px: f32,
    /// 可选归一化分割比例(`0.1..=0.9`,设置后优先于 `split_px`)。
    pub ratio: Option<f32>,
    /// 是否垂直上下分割(`false` = 左右分栏)。
    pub vertical: bool,
    /// 可选分隔条拖拽/调整行动前缀。
    pub handle_action: Option<String>,
    /// 前导面板内容。
    pub leading: View,
    /// 尾随面板内容。
    pub trailing: View,
}

impl SplitPane {
    /// 新建左右分栏。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        split_px: f32,
        leading: impl Into<View>,
        trailing: impl Into<View>,
    ) -> Self {
        Self {
            name: name.into(),
            split_px,
            min_px: 120.0,
            max_px: 640.0,
            ratio: None,
            vertical: false,
            handle_action: None,
            leading: leading.into(),
            trailing: trailing.into(),
        }
    }

    /// 设置归一化分割比例(自动夹取到 `0.1..=0.9`)。
    #[must_use]
    pub fn ratio(mut self, ratio: f32) -> Self {
        self.ratio = Some(ratio.clamp(0.1, 0.9));
        self
    }

    /// 切换水平(`false`)或垂直(`true`)分割方向。
    #[must_use]
    pub fn vertical(mut self, vertical: bool) -> Self {
        self.vertical = vertical;
        self
    }

    /// 绑定分隔条拖拽/调整行动前缀。
    #[must_use]
    pub fn handle_action(mut self, prefix: impl Into<String>) -> Self {
        self.handle_action = Some(prefix.into());
        self
    }

    /// 按约束调整分栏位置(px)。
    pub fn set_split(&mut self, px: f32) {
        self.split_px = px.clamp(self.min_px, self.max_px);
    }

    /// 按位移增量调整分栏比例(`0.1..=0.9`)或像素宽度。
    pub fn apply_drag_delta(&mut self, delta: forma_layout::Point<f32>, total_extent: f32) {
        let axis = if self.vertical { delta.y } else { delta.x };
        if !axis.is_finite() {
            return;
        }
        if let Some(r) = self.ratio {
            if total_extent.is_finite() && total_extent > 0.0 {
                self.ratio = Some((r + axis / total_extent).clamp(0.1, 0.9));
            }
        } else {
            self.set_split(self.split_px + axis);
        }
    }

    /// 处理手势竞技场产出的 [`GestureOutcome::Drag`],匹配 `target` 时应用增量并夹取至 `[0.1, 0.9]`。
    pub fn apply_drag_outcome(
        &mut self,
        outcome: &GestureOutcome,
        target: NodeId,
        total_extent: f32,
    ) -> bool {
        if let GestureOutcome::Drag { node, delta, .. } = outcome
            && *node == target
        {
            self.apply_drag_delta(*delta, total_extent);
            return true;
        }
        false
    }

    /// 展开为「前导栏 + `Gesture::Drag` 握把分隔条 + 尾随栏」容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let axis = if self.vertical {
            GestureAxis::Vertical
        } else {
            GestureAxis::Horizontal
        };
        let fallback_action = self
            .handle_action
            .as_deref()
            .map_or_else(|| format!("{}:resize", self.name), |p| format!("{p}:drag"));
        let binding = GestureBinding {
            gesture: Gesture::Drag {
                axis,
                threshold_dp: None,
            },
            fallback: Some(GestureA11yFallback {
                action_name: fallback_action.clone(),
                shortcut_hint: Some(String::from("Arrow")),
            }),
        };
        let mut grip = Element::new(Role::Generic, format!("{} Grip", self.name))
            .radii([999.0; 4])
            .fill_role(ColorRole::TextMuted);
        let mut sash = Element::new(Role::Button, format!("Resize {}", self.name))
            .align(Align::Center)
            .justify(Justify::Center)
            .fill_role(ColorRole::Border)
            .gesture(binding, None, None);
        if self.vertical {
            grip = grip.width(28.0).height(3.0);
            sash = sash.height(8.0).direction(Direction::Row);
        } else {
            grip = grip.width(3.0).height(28.0);
            sash = sash.width(8.0).direction(Direction::Column);
        }
        sash = sash.push(grip);
        if self.handle_action.is_some() {
            sash = sash.action(fallback_action);
        }

        let mut leading = Element::new(Role::Generic, "").push(self.leading.clone());
        let mut trailing = Element::new(Role::Generic, "").push(self.trailing.clone());
        if let Some(r) = self.ratio {
            let clamped = r.clamp(0.1, 0.9);
            leading = leading.flex_grow(clamped);
            trailing = trailing.flex_grow(1.0 - clamped);
        } else {
            let clamped = self.split_px.clamp(self.min_px, self.max_px);
            leading = if self.vertical {
                leading.height(clamped)
            } else {
                leading.width(clamped)
            };
            trailing = trailing.flex_grow(1.0);
        }
        let dir = if self.vertical {
            Direction::Column
        } else {
            Direction::Row
        };
        Element::new(Role::Generic, self.name.clone())
            .direction(dir)
            .push(leading)
            .push(sash)
            .push(trailing)
    }
}

impl From<SplitPane> for View {
    fn from(v: SplitPane) -> Self {
        View::Element(v.to_element())
    }
}

/// 复合可折叠手风琴面板([`IconId::ChevronDown`]/[`IconId::ChevronRight`] 与 [`Controllable<bool>`])。
#[derive(Clone, Debug)]
pub struct Accordion {
    /// 标题(同时作为头部按钮无障碍名)。
    pub title: String,
    /// 是否展开(快照或非受控默认)。
    pub expanded: bool,
    /// 头部点击行动名。
    pub action: Option<String>,
    /// 展开态子视图。
    pub children: Vec<View>,
    open_state: Controllable<bool>,
    persist_local: bool,
    parts: BTreeMap<PartId, PartOverride>,
    agent_action_id: Option<String>,
    extra_modifier: Modifier,
}

impl Accordion {
    /// 新建手风琴面板(兼容既有快照构造)。
    #[must_use]
    pub fn new(title: impl Into<String>, expanded: bool) -> Self {
        Self {
            title: title.into(),
            expanded,
            action: None,
            children: Vec::new(),
            open_state: Controllable::default_value(expanded),
            persist_local: false,
            parts: BTreeMap::new(),
            agent_action_id: None,
            extra_modifier: Modifier::new(),
        }
    }

    /// 新建非受控手风琴面板(在 `NodeStateStore` 中按 `NodeId` 持久化 `OverlayState`)。
    #[must_use]
    pub fn uncontrolled(title: impl Into<String>, default_expanded: bool) -> Self {
        Self {
            title: title.into(),
            expanded: default_expanded,
            action: None,
            children: Vec::new(),
            open_state: Controllable::default_value(default_expanded),
            persist_local: true,
            parts: BTreeMap::new(),
            agent_action_id: None,
            extra_modifier: Modifier::new(),
        }
    }

    /// 新建受控手风琴面板(绑定外部 [`Binding<bool>`])。
    #[must_use]
    pub fn controlled(title: impl Into<String>, binding: Binding<bool>) -> Self {
        let expanded = binding.get().unwrap_or(false);
        Self {
            title: title.into(),
            expanded,
            action: None,
            children: Vec::new(),
            open_state: Controllable::bound(binding),
            persist_local: false,
            parts: BTreeMap::new(),
            agent_action_id: None,
            extra_modifier: Modifier::new(),
        }
    }

    /// 绑定头部展开/折叠行动名。
    #[must_use]
    pub fn action(mut self, action: impl Into<String>) -> Self {
        self.action = Some(action.into());
        self
    }

    /// 追加内容子视图(仅展开态显示)。
    #[must_use]
    pub fn push(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }

    /// 展开为标题按钮 + 可选内容容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let control = ControlKind::Button(TriggerIntent::Secondary);
        let state = ControlVisualState::rest();
        let expanded = self.open_state.resolve_with(|| self.expanded);
        let chevron = if expanded {
            IconId::ChevronDown
        } else {
            IconId::ChevronRight
        };
        let mut header_base = Element::new(Role::Button, self.title.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(6.0)
            .padding_xy(12.0, 8.0)
            .fill_role(ColorRole::Surface)
            .states(if expanded {
                AxStates::EXPANDED
            } else {
                AxStates::default()
            })
            .push(
                Icon::new(chevron)
                    .size(14.0)
                    .color_role(ColorRole::TextMuted),
            )
            .push(Text::new(self.title.clone()).color_role(ColorRole::Text));
        if let Some(ref action) = self.action {
            header_base = header_base.action(action.clone());
        }
        let header = merge_default_part(
            header_base,
            control,
            PartId::Header,
            state,
            self.parts.get(&PartId::Header),
        );
        let root_base = Element::new(Role::Generic, format!("{} Accordion", self.title))
            .direction(Direction::Column)
            .radii([8.0; 4])
            .border_role(1.0, ColorRole::Border)
            .fill_role(ColorRole::Background)
            .clip()
            .push(header);
        let mut root = merge_default_part(
            root_base,
            control,
            PartId::Root,
            state,
            self.parts.get(&PartId::Root),
        );
        if self.persist_local {
            root.local_state = Some(LocalStateSpec::Accordion {
                default_open: expanded,
                body: self.children.clone(),
            });
        }
        if expanded {
            let mut body = Element::column(6.0).padding_insets(EdgeInsets::all(12.0));
            for child in &self.children {
                body = body.push(child.clone());
            }
            root = root.push(Divider::horizontal()).push(body);
        }
        if let Some(ref id) = self.agent_action_id {
            root = root.modifier(Modifier {
                ops: vec![ModifierOp::AgentAction {
                    name: id.clone(),
                    description: self.title.clone(),
                    risk: forma_kernel::RiskTier::ReadOnly,
                }],
            });
        }
        root.modifier(self.extra_modifier.clone())
    }
}

impl CompoundWidget for Accordion {
    fn part(mut self, id: PartId, spec: impl Into<PartOverride>) -> Self {
        self.parts.insert(id, spec.into());
        self
    }

    fn agent_action(mut self, id: impl Into<String>) -> Self {
        self.agent_action_id = Some(id.into());
        self
    }

    fn modifier(mut self, m: Modifier) -> Self {
        self.extra_modifier = self.extra_modifier.then(m);
        self
    }
}

impl From<Accordion> for View {
    fn from(v: Accordion) -> Self {
        View::Element(v.to_element())
    }
}

/// 响应式多列网格(自动计算列数与流式间距,末行以弹性空槽补齐)。
#[derive(Clone, Debug)]
pub struct ResponsiveGrid {
    /// 容器无障碍名。
    pub name: String,
    /// 视口度量快照。
    pub metrics: ViewportMetrics,
    /// 子视图项列表。
    pub items: Vec<View>,
    /// 可选显式列数覆盖(最小 `1`)。
    pub columns_override: Option<usize>,
    /// 可选显式间距覆盖(dp)。
    pub gap_override: Option<f32>,
}

impl ResponsiveGrid {
    /// 使用视口度量创建响应式网格。
    #[must_use]
    pub fn new(name: impl Into<String>, metrics: ViewportMetrics) -> Self {
        Self {
            name: name.into(),
            metrics,
            items: Vec::new(),
            columns_override: None,
            gap_override: None,
        }
    }

    /// 从视口度量创建的语义别名。
    #[must_use]
    pub fn from_viewport(name: impl Into<String>, metrics: ViewportMetrics) -> Self {
        Self::new(name, metrics)
    }

    /// 仅按容器宽度(dp)创建响应式网格。
    #[must_use]
    pub fn for_container_width(name: impl Into<String>, width_dp: f32) -> Self {
        Self::new(name, ViewportMetrics::new(width_dp, 720.0, 1.0))
    }

    /// 追加单个子项。
    #[must_use]
    pub fn item(mut self, el: impl Into<View>) -> Self {
        self.items.push(el.into());
        self
    }

    /// 批量追加子项。
    #[must_use]
    pub fn items(mut self, iter: impl IntoIterator<Item = impl Into<View>>) -> Self {
        self.items.extend(iter.into_iter().map(Into::into));
        self
    }

    /// 覆盖列数(钳制至少 `1`)。
    #[must_use]
    pub fn columns(mut self, cols: usize) -> Self {
        self.columns_override = Some(cols.max(1));
        self
    }

    /// 覆盖间距(dp)。
    #[must_use]
    pub fn gap(mut self, gap_dp: f32) -> Self {
        self.gap_override = Some(gap_dp.max(0.0));
        self
    }

    /// 返回当前生效列数。
    #[must_use]
    pub fn resolved_columns(&self) -> usize {
        self.columns_override
            .unwrap_or_else(|| self.metrics.recommended_columns())
            .max(1)
    }

    /// 返回像素对齐后的生效间距(dp)。
    #[must_use]
    pub fn resolved_gap_dp(&self) -> f32 {
        let raw = self
            .gap_override
            .unwrap_or_else(|| self.metrics.recommended_gutter_dp());
        self.metrics.snap_dp(raw.max(0.0))
    }

    /// 展开为按行切分的 [`Element`] 树。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let (cols, gap) = (self.resolved_columns(), self.resolved_gap_dp());
        let mut grid = Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Column)
            .with_gap(gap);
        for (row_idx, chunk) in self.items.chunks(cols).enumerate() {
            let mut row = Element::new(Role::Generic, format!("{} Row {row_idx}", self.name))
                .direction(Direction::Row)
                .with_gap(gap);
            for item in chunk {
                row = row.push(
                    Element::new(Role::Generic, "")
                        .flex_grow(1.0)
                        .push(item.clone()),
                );
            }
            for _ in chunk.len()..cols {
                row = row.push(Element::new(Role::Generic, "").flex_grow(1.0));
            }
            grid = grid.push(row);
        }
        grid
    }
}

impl From<ResponsiveGrid> for View {
    fn from(v: ResponsiveGrid) -> Self {
        View::Element(v.to_element())
    }
}

/// 自适应应用外壳(按 [`ViewportMetrics::navigation_mode`] 切换底栏/导轨/侧栏与详情分栏)。
#[derive(Clone, Debug)]
pub struct AdaptiveShell {
    /// 外壳无障碍名。
    pub name: String,
    /// 视口度量快照。
    pub metrics: ViewportMetrics,
    /// 导航目的地文案列表。
    pub nav_items: Vec<String>,
    /// 当前选中导航索引。
    pub active_index: usize,
    /// 主内容区视图。
    pub body: View,
    /// 可选右侧详情分栏(仅 `Sidebar` 模式展开)。
    pub detail_pane: Option<View>,
    /// 可选顶部标题栏。
    pub header: Option<View>,
    /// 可选导航切换行动前缀(`"{prefix}:{idx}"`)。
    pub action_prefix: Option<String>,
}

impl AdaptiveShell {
    /// 创建自适应应用外壳。
    #[must_use]
    pub fn new(name: impl Into<String>, metrics: ViewportMetrics) -> Self {
        Self {
            name: name.into(),
            metrics,
            nav_items: Vec::new(),
            active_index: 0,
            body: Element::column(0.0).into(),
            detail_pane: None,
            header: None,
            action_prefix: None,
        }
    }

    /// 设置导航目的地列表。
    #[must_use]
    pub fn nav_items(mut self, items: Vec<String>) -> Self {
        self.nav_items = items;
        self
    }
    /// 设置当前激活导航索引。
    #[must_use]
    pub fn active_index(mut self, index: usize) -> Self {
        self.active_index = index;
        self
    }
    /// 设置主内容区视图。
    #[must_use]
    pub fn body(mut self, body: impl Into<View>) -> Self {
        self.body = body.into();
        self
    }
    /// 设置可选详情分栏(仅 `Sidebar` 模式下挂载)。
    #[must_use]
    pub fn detail_pane(mut self, detail: impl Into<View>) -> Self {
        self.detail_pane = Some(detail.into());
        self
    }
    /// 设置可选顶部栏视图。
    #[must_use]
    pub fn header(mut self, header: impl Into<View>) -> Self {
        self.header = Some(header.into());
        self
    }
    /// 绑定导航切换行动前缀(`"{prefix}:{idx}"`)。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }
    /// 返回当前视口解析出的导航形态。
    #[must_use]
    pub fn navigation_mode(&self) -> NavigationMode {
        self.metrics.navigation_mode()
    }

    fn nav_container(
        &self,
        role: Role,
        suffix: &str,
        dir: Direction,
        gap: f32,
        pad: EdgeInsets,
        (compact, expand): (bool, bool),
    ) -> Element {
        let mut el = Element::new(role, format!("{} {suffix}", self.name))
            .direction(dir)
            .with_gap(gap)
            .padding_insets(pad)
            .fill_role(ColorRole::Elevated)
            .border_role(1.0, ColorRole::Border)
            .no_shrink();
        let active = if self.nav_items.is_empty() {
            0
        } else {
            self.active_index.min(self.nav_items.len() - 1)
        };
        for (i, label) in self.nav_items.iter().enumerate() {
            let is_active = i == active;
            let name = if label.trim().is_empty() {
                format!("Tab {}", i + 1)
            } else {
                label.clone()
            };
            let mut item = Element::new(Role::Tab, name.clone())
                .align(Align::Center)
                .justify(if compact {
                    Justify::Center
                } else {
                    Justify::Start
                })
                .padding_xy(if compact { 6.0 } else { 12.0 }, 8.0)
                .radii([8.0; 4])
                .states(if is_active {
                    AxStates::SELECTED
                } else {
                    AxStates::default()
                });
            if is_active {
                item = item.fill_role(ColorRole::Accent);
            }
            if expand {
                item = item.flex_grow(1.0);
            }
            let fg = if is_active {
                ColorRole::OnAccent
            } else {
                ColorRole::TextMuted
            };
            let txt = if compact {
                Text::caption(name)
            } else {
                Text::new(name)
            };
            item = item.push(txt.color_role(fg));
            if let Some(ref prefix) = self.action_prefix {
                item = item.action(format!("{prefix}:{i}"));
            }
            el = el.push(item);
        }
        el
    }

    fn main_column(&self, insets: EdgeInsets) -> Element {
        let mut main = Element::new(Role::Generic, format!("{} Main", self.name))
            .direction(Direction::Column)
            .flex_grow(1.0)
            .padding_insets(insets);
        if let Some(ref header) = self.header {
            main = main.push(header.clone());
        }
        main.push(
            Element::new(Role::Generic, format!("{} Body", self.name))
                .direction(Direction::Column)
                .flex_grow(1.0)
                .push(self.body.clone()),
        )
    }

    /// 展开为对应导航形态的语义化 [`Element`] 树。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let sa = self.metrics.safe_area;
        let root = |dir| {
            Element::new(Role::Generic, self.name.clone())
                .direction(dir)
                .fill_role(ColorRole::Background)
        };
        match self.navigation_mode() {
            NavigationMode::BottomTabs | NavigationMode::Collapsed => {
                let pad = EdgeInsets::only(6.0, sa.right + 8.0, sa.bottom + 8.0, sa.left + 8.0);
                let bar = self
                    .nav_container(
                        Role::TabList,
                        "Tabs",
                        Direction::Row,
                        4.0,
                        pad,
                        (true, true),
                    )
                    .align(Align::Center)
                    .justify(Justify::SpaceAround);
                let main = self.main_column(EdgeInsets::only(sa.top, sa.right, 0.0, sa.left));
                root(Direction::Column).push(main).push(bar)
            }
            NavigationMode::Rail => {
                let pad = EdgeInsets::only(sa.top + 8.0, 6.0, sa.bottom + 8.0, sa.left + 6.0);
                let rail = self
                    .nav_container(
                        Role::TabList,
                        "Rail",
                        Direction::Column,
                        6.0,
                        pad,
                        (true, false),
                    )
                    .width(64.0);
                let main = self.main_column(EdgeInsets::only(sa.top, sa.right, sa.bottom, 0.0));
                root(Direction::Row).push(rail).push(main)
            }
            NavigationMode::Sidebar => {
                let sw = self.metrics.snap_dp(
                    FluidScale::new(200.0, 260.0, 840.0, 1920.0).eval(self.metrics.width_dp),
                );
                let dw = self.metrics.snap_dp(
                    FluidScale::new(280.0, 360.0, 840.0, 1920.0).eval(self.metrics.width_dp),
                );
                let pad = EdgeInsets::only(sa.top + 12.0, 10.0, sa.bottom + 12.0, sa.left + 10.0);
                let sb = self
                    .nav_container(
                        Role::Navigation,
                        "Sidebar",
                        Direction::Column,
                        4.0,
                        pad,
                        (false, false),
                    )
                    .width(sw);
                let main = self.main_column(EdgeInsets::only(sa.top, 0.0, sa.bottom, 0.0));
                let mut shell = root(Direction::Row).push(sb).push(main);
                if let Some(ref detail) = self.detail_pane {
                    shell = shell.push(
                        Element::new(Role::Generic, format!("{} Detail", self.name))
                            .width(dw)
                            .padding_insets(EdgeInsets::only(sa.top, sa.right, sa.bottom, 0.0))
                            .fill_role(ColorRole::Surface)
                            .border_role(1.0, ColorRole::Border)
                            .no_shrink()
                            .push(detail.clone()),
                    );
                }
                shell
            }
        }
    }
}

impl From<AdaptiveShell> for View {
    fn from(v: AdaptiveShell) -> Self {
        View::Element(v.to_element())
    }
}

/// 容器查询包装器(按自身宽度档位分发子视图构建闭包)。
#[derive(Clone, Debug)]
pub struct ContainerQueryBox {
    /// 容器无障碍名。
    pub name: String,
    /// 容器逻辑宽度(dp)。
    pub width_dp: f32,
    /// 解析出的容器档位。
    pub class: ContainerSizeClass,
    /// 由闭包生成的子元素。
    pub content: Element,
}

impl ContainerQueryBox {
    /// 按给定容器宽度(dp)分类并构建内部元素。
    #[must_use]
    pub fn new<F>(name: impl Into<String>, container_width_dp: f32, builder: F) -> Self
    where
        F: FnOnce(ContainerSizeClass, f32) -> Element,
    {
        let w = if container_width_dp.is_finite() && container_width_dp > 0.0 {
            container_width_dp
        } else {
            0.0
        };
        let class = ContainerSizeClass::from_width(w);
        Self {
            name: name.into(),
            width_dp: w,
            class,
            content: builder(class, w),
        }
    }

    /// 返回当前容器宽度档位。
    #[must_use]
    pub fn class(&self) -> ContainerSizeClass {
        self.class
    }

    /// 返回净化后的容器宽度(dp)。
    #[must_use]
    pub fn width_dp(&self) -> f32 {
        self.width_dp
    }

    /// 展开为包裹生成内容的容器元素。
    #[must_use]
    pub fn to_element(&self) -> Element {
        Element::new(Role::Generic, self.name.clone()).push(self.content.clone())
    }
}

impl From<ContainerQueryBox> for View {
    fn from(v: ContainerQueryBox) -> Self {
        View::Element(v.to_element())
    }
}
