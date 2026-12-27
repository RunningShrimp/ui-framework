//! 多分辨率响应式布局控件:`ResponsiveGrid`、`AdaptiveShell`、`ContainerQueryBox`。
//!
//! 全部配色与描边均消费 `DefaultPack` 语义令牌(零硬编码 RGB),
//! 交互导航项均提供语义 `Role` 与非空无障碍名。

#![forbid(unsafe_code)]

use forma_design::dlp::DefaultPack;
use forma_design::responsive::{ContainerSizeClass, FluidScale, ViewportMetrics};
use forma_design::{NavigationMode, Tokens};
use forma_kernel::{AxStates, ColorRole, Role, Stroke};

use crate::view::{Align, Direction, EdgeInsets, Element, Justify, Text, View};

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

    /// 仅按容器宽度(dp)创建响应式网格(默认 `1.0` 缩放比)。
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

    /// 覆盖间距(dp,输出前对齐物理像素)。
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

    /// 展开为按行切分的 [`Element`] 树,末行不足列数时补齐空弹性占位槽。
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
    fn from(value: ResponsiveGrid) -> Self {
        View::Element(value.to_element())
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
    /// 设置当前激活的导航项索引。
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
    /// 设置可选详情分栏视图(仅 `Sidebar` 模式下挂载)。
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

    fn push_nav_items(
        &self,
        mut container: Element,
        compact: bool,
        expand: bool,
        tokens: &Tokens,
    ) -> Element {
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
            let (justify, px) = if compact {
                (Justify::Center, 6.0)
            } else {
                (Justify::Start, 12.0)
            };
            let state = if is_active {
                AxStates::SELECTED
            } else {
                AxStates::default()
            };
            let mut item = Element::new(Role::Tab, name.clone())
                .align(Align::Center)
                .justify(justify)
                .padding_xy(px, 8.0)
                .radii([f32::from(tokens.corner_radius); 4])
                .states(state);
            if is_active {
                item = item.fill_role(ColorRole::Accent);
            }
            if expand {
                item = item.flex_grow(1.0);
            }
            let role = if is_active {
                ColorRole::OnAccent
            } else {
                ColorRole::TextMuted
            };
            let txt = if compact {
                Text::caption(name)
            } else {
                Text::new(name)
            };
            item = item.push(txt.color_role(role));
            if let Some(ref prefix) = self.action_prefix {
                item = item.action(format!("{prefix}:{i}"));
            }
            container = container.push(item);
        }
        container
    }

    fn build_main_column(&self, insets: EdgeInsets) -> Element {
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
        let tokens = DefaultPack.tokens();
        let sa = self.metrics.safe_area;
        let border = Stroke {
            width: f32::from(tokens.border_width).max(1.0),
            color: tokens.colors.border,
        };
        let nav_base = |role, suffix, dir, gap, pad, compact, expand| {
            let el = Element::new(role, format!("{} {suffix}", self.name))
                .direction(dir)
                .with_gap(gap)
                .padding_insets(pad)
                .fill_role(ColorRole::Elevated)
                .border(border)
                .no_shrink();
            self.push_nav_items(el, compact, expand, &tokens)
        };
        let root = |dir| {
            Element::new(Role::Generic, self.name.clone())
                .direction(dir)
                .fill_role(ColorRole::Background)
        };
        match self.navigation_mode() {
            NavigationMode::BottomTabs | NavigationMode::Collapsed => {
                let pad = EdgeInsets::only(6.0, sa.right + 8.0, sa.bottom + 8.0, sa.left + 8.0);
                let bar = nav_base(Role::TabList, "Tabs", Direction::Row, 4.0, pad, true, true)
                    .align(Align::Center)
                    .justify(Justify::SpaceAround);
                let main = self.build_main_column(EdgeInsets::only(sa.top, sa.right, 0.0, sa.left));
                root(Direction::Column).push(main).push(bar)
            }
            NavigationMode::Rail => {
                let pad = EdgeInsets::only(sa.top + 8.0, 6.0, sa.bottom + 8.0, sa.left + 6.0);
                let rail = nav_base(
                    Role::TabList,
                    "Rail",
                    Direction::Column,
                    6.0,
                    pad,
                    true,
                    false,
                )
                .width(64.0);
                let main =
                    self.build_main_column(EdgeInsets::only(sa.top, sa.right, sa.bottom, 0.0));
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
                let sb = nav_base(
                    Role::Navigation,
                    "Sidebar",
                    Direction::Column,
                    4.0,
                    pad,
                    false,
                    false,
                )
                .width(sw);
                let main = self.build_main_column(EdgeInsets::only(sa.top, 0.0, sa.bottom, 0.0));
                let mut shell = root(Direction::Row).push(sb).push(main);
                if let Some(ref detail) = self.detail_pane {
                    shell = shell.push(
                        Element::new(Role::Generic, format!("{} Detail", self.name))
                            .width(dw)
                            .padding_insets(EdgeInsets::only(sa.top, sa.right, sa.bottom, 0.0))
                            .fill_role(ColorRole::Surface)
                            .border(border)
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
    fn from(value: AdaptiveShell) -> Self {
        View::Element(value.to_element())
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
    fn from(value: ContainerQueryBox) -> Self {
        View::Element(value.to_element())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use forma_design::SafeAreaInsets;

    fn nav() -> Vec<String> {
        vec!["Home".into(), "Search".into(), "Settings".into()]
    }

    #[test]
    fn shell_and_grid_adapt_across_viewports() {
        fn child_el(el: &Element, idx: usize) -> &Element {
            match el.children.get(idx) {
                Some(View::Element(c)) => c,
                _ => panic!("expected element child at {idx}"),
            }
        }
        let mobile = ViewportMetrics::new(390.0, 844.0, 3.0).with_safe_area(SafeAreaInsets {
            top: 54.0,
            right: 0.0,
            bottom: 34.0,
            left: 0.0,
        });
        let el = AdaptiveShell::new("App", mobile)
            .nav_items(nav())
            .active_index(1)
            .body(Text::new("Body"))
            .detail_pane(Text::new("Detail"))
            .action_prefix("nav")
            .to_element();
        let bar = child_el(&el, 1);
        assert_eq!(
            (
                el.direction,
                el.children.len(),
                bar.role,
                bar.children.len()
            ),
            (Direction::Column, 2, Role::TabList, 3)
        );
        assert!((bar.padding_insets.unwrap().bottom - 42.0).abs() < f32::EPSILON);
        let g1 = ResponsiveGrid::from_viewport("G", mobile).items([Text::new("A"), Text::new("B")]);
        assert_eq!(
            (g1.resolved_columns(), g1.to_element().children.len()),
            (1, 2)
        );

        let land = AdaptiveShell::new("App", ViewportMetrics::new(844.0, 390.0, 3.0))
            .nav_items(nav())
            .detail_pane(Text::new("D"));
        let land_el = land.to_element();
        let rail = child_el(&land_el, 0);
        assert_eq!(
            (land.navigation_mode(), rail.role, rail.width),
            (NavigationMode::Rail, Role::TabList, Some(64.0))
        );

        let tab = AdaptiveShell::new("App", ViewportMetrics::new(1024.0, 768.0, 2.0))
            .nav_items(nav())
            .to_element();
        let sb = child_el(&tab, 0);
        assert_eq!(
            (tab.direction, tab.children.len(), sb.role),
            (Direction::Row, 2, Role::Navigation)
        );
        assert!((200.0..=260.0).contains(&sb.width.unwrap()));

        let uw_vp = ViewportMetrics::new(2560.0, 1080.0, 1.5);
        let uw = AdaptiveShell::new("App", uw_vp)
            .nav_items(nav())
            .header(Text::title("H"))
            .detail_pane(Text::new("D"))
            .to_element();
        assert_eq!(
            (uw.children.len(), child_el(&uw, 2).width),
            (3, Some(360.0))
        );
        let g4 = ResponsiveGrid::new("G", uw_vp).items((0..5).map(|i| Text::new(i.to_string())));
        assert_eq!(
            (
                g4.resolved_columns(),
                child_el(&g4.to_element(), 1).children.len()
            ),
            (4, 4)
        );
    }

    #[test]
    fn container_query_dispatches_breakpoints() {
        use ContainerSizeClass as C;
        for (w, exp) in [
            (240.0, C::Xs),
            (480.0, C::Sm),
            (720.0, C::Md),
            (960.0, C::Lg),
            (1440.0, C::Xl),
        ] {
            let b = ContainerQueryBox::new("Box", w, |c, cw| {
                assert!((c == exp) && (cw - w).abs() < f32::EPSILON);
                Element::new(Role::Generic, format!("{c:?}"))
            });
            assert_eq!((b.class(), b.to_element().children.len()), (exp, 1));
        }
    }
}
