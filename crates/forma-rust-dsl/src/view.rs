//! 声明式视图树 M1(§7.2 示例 B 的构建器子集)。
//!
//! 视图形状是纯数据(无回调、无借用生命周期):构建期零 IO,挂载期一次性
//! 写入 `NodeArena`;事件与动态差量由引擎 M2 承接。

use std::sync::Arc;

use forma_design::dlp::{ShadowLevel, TypeScale};
use forma_design::typography::{TextRole, text_metrics};
use forma_design::{
    BoxShadowSpec, ControlKind, ControlVisualState, ScrollOrientation, ScrollViewProps, Theme,
    TriggerIntent, VisualState,
};
use forma_kernel::{
    ActionIntent, AxRelation, AxStates, ColorRole, CommandId, RiskTier, Role, Stroke,
};
use forma_runtime::{
    CallbackEvent, CallbackId, ColorSpec, CustomPaint, GestureBinding, GridAutoFlowMode, GridSpec,
    GridTrack, Insets, Modifier, OverlayKind, RadiusSpec, SizeSpec,
};

use crate::context::ViewContext;

/// 声明式 DSL v2 对外来 [`Modifier`] 的人体工学扩展 trait(`SPEC-V2-02` §4.2)。
pub trait ModifierExt: Sized {
    /// 绑定当前帧渲染期临时点击回调(重渲染前由 [`ViewContext::clear_render_callbacks`] 清空)。
    #[must_use]
    fn on_click(self, cx: &ViewContext, cb: impl FnMut() + 'static) -> Self;
    /// 绑定当前帧渲染期临时输入回调。
    #[must_use]
    fn on_input(self, cx: &ViewContext, cb: impl FnMut() + 'static) -> Self;
    /// 绑定持久点击回调(跨重渲染保留直至 [`ViewContext::dispose`])。
    #[must_use]
    fn on_click_persistent(self, cx: &ViewContext, cb: impl FnMut() + 'static) -> Self;
    /// 设置四边等值内边距(dp)。
    #[must_use]
    fn padding_all(self, dp: f32) -> Self;
    /// 设置固定宽高(dp)。
    #[must_use]
    fn size_fixed(self, w: f32, h: f32) -> Self;
    /// 设置语义颜色角色背景。
    #[must_use]
    fn background_role(self, role: ColorRole) -> Self;
    /// 设置四角等值圆角半径(dp)。
    #[must_use]
    fn radius_all(self, r: f32) -> Self;
}

impl ModifierExt for Modifier {
    fn on_click(self, cx: &ViewContext, cb: impl FnMut() + 'static) -> Self {
        let id = cx.register_render_callback(cb);
        self.bind_callback(CallbackEvent::Click, id)
    }

    fn on_input(self, cx: &ViewContext, cb: impl FnMut() + 'static) -> Self {
        let id = cx.register_render_callback(cb);
        self.bind_callback(CallbackEvent::Input, id)
    }

    fn on_click_persistent(self, cx: &ViewContext, cb: impl FnMut() + 'static) -> Self {
        let id = cx.register_persistent_callback(cb);
        self.bind_callback(CallbackEvent::Click, id)
    }

    fn padding_all(self, dp: f32) -> Self {
        self.padding(Insets::all(dp))
    }

    fn size_fixed(self, w: f32, h: f32) -> Self {
        self.width(SizeSpec::Fixed(w)).height(SizeSpec::Fixed(h))
    }

    fn background_role(self, role: ColorRole) -> Self {
        self.background(ColorSpec::Role {
            role,
            fallback: None,
        })
    }

    fn radius_all(self, r: f32) -> Self {
        self.corner_radius(RadiusSpec::Explicit([r; 4]))
    }
}

/// 将单视图、视图集合或元组展开为有序子视图列表(`SPEC-V2-02`)。
pub trait IntoViews {
    /// 转换为子视图 `Vec<View>`。
    fn into_views(self) -> Vec<View>;
}

impl IntoViews for () {
    fn into_views(self) -> Vec<View> {
        Vec::new()
    }
}

impl IntoViews for Vec<View> {
    fn into_views(self) -> Vec<View> {
        self
    }
}

impl<const N: usize> IntoViews for [View; N] {
    fn into_views(self) -> Vec<View> {
        self.into_iter().collect()
    }
}

impl IntoViews for View {
    fn into_views(self) -> Vec<View> {
        vec![self]
    }
}

macro_rules! impl_into_views_for_view_type {
    ($($t:ty),+ $(,)?) => {
        $(
            impl IntoViews for $t {
                fn into_views(self) -> Vec<View> {
                    vec![self.into()]
                }
            }
        )+
    };
}

impl_into_views_for_view_type!(Element, Text, Button, ScrollView, Input, Checkbox, Radio);

macro_rules! impl_into_views_tuple {
    ($($name:ident),+ $(,)?) => {
        impl<$($name: Into<View>),+> IntoViews for ($($name,)+) {
            #[allow(non_snake_case)]
            fn into_views(self) -> Vec<View> {
                let ($($name,)+) = self;
                vec![$($name.into()),+]
            }
        }
    };
}

impl_into_views_tuple!(A, B);
impl_into_views_tuple!(A, B, C);
impl_into_views_tuple!(A, B, C, D);
impl_into_views_tuple!(A, B, C, D, E);
impl_into_views_tuple!(A, B, C, D, E, F);

/// 自由构造函数:纵排容器(`View::Element`)。
#[must_use]
pub fn column(gap: f32, children: impl IntoViews) -> View {
    let mut el = Element::column(gap);
    el.children = children.into_views();
    View::Element(el)
}

/// 自由构造函数:横排容器(`View::Element`)。
#[must_use]
pub fn row(gap: f32, children: impl IntoViews) -> View {
    let mut el = Element::row(gap);
    el.children = children.into_views();
    View::Element(el)
}

/// 自由构造函数:堆叠容器(`View::Element`)。
#[must_use]
pub fn stack(children: impl IntoViews) -> View {
    let mut el = Element::new(Role::Generic, "");
    el.children = children.into_views();
    View::Element(el)
}

/// 自由构造函数:CSS Grid 容器(`Display::Grid`, `SPEC-V5-04-R3`, `IC-01`)。
#[must_use]
pub fn grid(
    columns: impl IntoIterator<Item = GridTrack>,
    gap: f32,
    children: impl IntoViews,
) -> View {
    let mut el = Element::new(Role::Generic, "")
        .grid_columns(columns)
        .with_gap(gap.max(0.0));
    el.children = children.into_views();
    View::Element(el)
}

/// 自由构造函数:垂直滚动容器(`View::Element`)。
#[must_use]
pub fn scroll(name: impl Into<String>, height: f32, children: impl IntoViews) -> View {
    let props = ScrollViewProps::new(ScrollOrientation::Vertical).with_name(name);
    let mut sv = ScrollView::new(props, height);
    sv.children = children.into_views();
    sv.into()
}

/// 自由构造函数:正文文本(`View::Text`)。
#[must_use]
pub fn text(content: impl Into<String>) -> View {
    View::Text(Text::new(content))
}

/// 自由构造函数:标题文本(`View::Text`)。
#[must_use]
pub fn title(content: impl Into<String>) -> View {
    View::Text(Text::title(content))
}

/// 自由构造函数:说明文本(`View::Text`)。
#[must_use]
pub fn caption(content: impl Into<String>) -> View {
    View::Text(Text::caption(content))
}

/// 自由构造函数:带正交 [`Modifier`] 的按钮(`View::Element`)。
#[must_use]
pub fn button(label: impl Into<String>, modifier: Modifier) -> View {
    View::Element(Button::new(label).to_element().modifier(modifier))
}

/// 自由构造函数:带正交 [`Modifier`] 的输入框(`View::Element`)。
#[must_use]
pub fn input(name: impl Into<String>, value: impl Into<String>, modifier: Modifier) -> View {
    View::Element(Input::new(name, value).to_element().modifier(modifier))
}

/// 自由构造函数:带正交 [`Modifier`] 的复选框(`View::Element`)。
#[must_use]
pub fn checkbox(label: impl Into<String>, checked: bool, modifier: Modifier) -> View {
    View::Element(
        Checkbox::new(label)
            .checked(checked)
            .to_element()
            .modifier(modifier),
    )
}

/// 自由构造函数:带正交 [`Modifier`] 的单选框(`View::Element`)。
#[must_use]
pub fn radio(label: impl Into<String>, checked: bool, modifier: Modifier) -> View {
    View::Element(
        Radio::new(label)
            .checked(checked)
            .to_element()
            .modifier(modifier),
    )
}

/// 声明式非受控复合控件的 `NodeStateStore` 持久化元数据。
#[derive(Clone, Debug)]
pub(crate) enum LocalStateSpec {
    /// 非受控 `Tabs`: 持久化 [`forma_design::TabsState`]。
    Tabs {
        count: usize,
        default_index: usize,
        custom_paint: bool,
        custom_renderer: bool,
    },
    /// 非受控 `Accordion`: 持久化 [`forma_design::OverlayState`] 与延迟展开体。
    Accordion { default_open: bool, body: Vec<View> },
    /// 非受控菜单: 持久化 [`forma_design::MenuState`]。
    Menu { count: usize, default_open: bool },
    /// 虚拟化滚动列表: 持久化 [`forma_design::VirtualWindowState`]。
    VirtualList {
        item_count: usize,
        row_height: f32,
        viewport_height: f32,
        anchor: forma_design::VirtualAnchor,
        overscan: usize,
        initial_scroll_offset: f32,
        row_heights: Arc<[f32]>,
        sticky_header_height: Option<f32>,
    },
}

/// 声明式浮层挂载规格(映射到 `FrameEngine::push_overlay_with_trap`)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct OverlaySpec {
    /// 浮层类别(`Modal` 默认联动焦点陷阱)。
    pub kind: OverlayKind,
    /// 点击浮层外部是否自动关闭。
    pub dismiss_on_outside: bool,
    /// 是否显示阻断式模态遮罩。
    pub modal_scrim: bool,
    /// 打开时是否捕获键盘焦点陷阱(`Esc` 恢复打开前焦点)。
    pub trap_focus: bool,
}

/// 交叉轴对齐(子项在容器交叉轴上的落位;对拍 M11)。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum Align {
    /// 拉伸填满交叉轴(布局默认)。
    #[default]
    Stretch,
    /// 对齐交叉轴起点。
    Start,
    /// 在交叉轴上居中(控件内标签的落位)。
    Center,
    /// 对齐交叉轴终点。
    End,
}

/// 四边独立内边距(dp; 顺序与 CSS 一致: top/right/bottom/left)。
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct EdgeInsets {
    /// 上内边距(dp)。
    pub top: f32,
    /// 右内边距(dp)。
    pub right: f32,
    /// 下内边距(dp)。
    pub bottom: f32,
    /// 左内边距(dp)。
    pub left: f32,
}

impl EdgeInsets {
    /// 全零内边距。
    #[must_use]
    pub const fn zero() -> Self {
        Self {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }
    }

    /// 四边等值内边距。
    #[must_use]
    pub const fn all(v: f32) -> Self {
        Self {
            top: v,
            right: v,
            bottom: v,
            left: v,
        }
    }

    /// 水平/垂直对称内边距。
    #[must_use]
    pub const fn symmetric(horizontal: f32, vertical: f32) -> Self {
        Self {
            top: vertical,
            right: horizontal,
            bottom: vertical,
            left: horizontal,
        }
    }

    /// 指定四边独立内边距。
    #[must_use]
    pub const fn only(top: f32, right: f32, bottom: f32, left: f32) -> Self {
        Self {
            top,
            right,
            bottom,
            left,
        }
    }

    /// 转为 `[top, right, bottom, left]` 数组。
    #[must_use]
    pub const fn to_array(self) -> [f32; 4] {
        [self.top, self.right, self.bottom, self.left]
    }
}

/// 主轴对齐(子项沿容器主轴的分布;对拍 M11)。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum Justify {
    /// 从主轴起点依次排布(布局默认)。
    #[default]
    Start,
    /// 在主轴上居中。
    Center,
    /// 靠主轴终点。
    End,
    /// 两端对齐。
    SpaceBetween,
    /// 环绕均分对齐。
    SpaceAround,
}

/// 主轴方向(容器子项排列)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Direction {
    /// 横排。
    Row,
    /// 纵排。
    Column,
}

/// 视图形状(唯一容器变体 [`View::Element`] 与文本叶子 [`View::Text`])。
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum View {
    /// 容器元素(布局 + 语义 + 控件/交互元数据 + 可选底色)。
    Element(Element),
    /// 文本叶子。
    Text(Text),
}

impl From<Element> for View {
    fn from(element: Element) -> Self {
        Self::Element(element)
    }
}

impl From<Text> for View {
    fn from(text: Text) -> Self {
        Self::Text(text)
    }
}

impl From<Button> for View {
    fn from(button: Button) -> Self {
        Self::Element(button.to_element())
    }
}

impl From<Input> for View {
    fn from(input: Input) -> Self {
        Self::Element(input.to_element())
    }
}

impl From<Checkbox> for View {
    fn from(checkbox: Checkbox) -> Self {
        Self::Element(checkbox.to_element())
    }
}

impl From<Radio> for View {
    fn from(radio: Radio) -> Self {
        Self::Element(radio.to_element())
    }
}

impl From<ScrollView> for View {
    fn from(scroll: ScrollView) -> Self {
        Self::Element(scroll.to_element())
    }
}

impl View {
    /// 读取列表键(M5 键控差量)。
    #[must_use]
    pub fn key_ref(&self) -> Option<&str> {
        match self {
            View::Element(element) => element.key.as_deref(),
            View::Text(text) => text.key.as_deref(),
        }
    }

    /// 转为容器元素以便挂接容器级修饰;对 `View::Text` 会将其包入无语义 `Role::Generic`
    /// 容器并上提原有 `key` 以保留键控差量语义。
    fn into_element(self) -> Element {
        match self {
            Self::Element(el) => el,
            Self::Text(mut text) => {
                let key = text.key.take();
                let mut el = Element::new(Role::Generic, "");
                el.key = key;
                el.push(text)
            }
        }
    }

    /// 设置列表键(M5 键控差量;直接写入 `Element` 或 `Text`)。
    #[must_use]
    pub fn key(self, key: impl Into<String>) -> Self {
        match self {
            Self::Element(el) => Self::Element(el.key(key)),
            Self::Text(text) => Self::Text(text.key(key)),
        }
    }

    /// 追加正交 [`Modifier`] 操作链(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn modifier(self, modifier: Modifier) -> Self {
        Self::Element(self.into_element().modifier(modifier))
    }

    /// 设置四边等值内边距(dp;`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn padding(self, padding: f32) -> Self {
        Self::Element(self.into_element().padding(padding))
    }

    /// 设置四边独立内边距(dp;`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn padding_insets(self, insets: EdgeInsets) -> Self {
        Self::Element(self.into_element().padding_insets(insets))
    }

    /// 设置水平/垂直对称内边距(dp;`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn padding_xy(self, horizontal: f32, vertical: f32) -> Self {
        Self::Element(self.into_element().padding_xy(horizontal, vertical))
    }

    /// 设置固定宽度(px;`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn width(self, px: f32) -> Self {
        Self::Element(self.into_element().width(px))
    }

    /// 设置固定高度(px;`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn height(self, px: f32) -> Self {
        Self::Element(self.into_element().height(px))
    }

    /// 设置最小宽度(px;`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn min_width(self, px: f32) -> Self {
        Self::Element(self.into_element().min_width(px))
    }

    /// 设置最大宽度(px;`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn max_width(self, px: f32) -> Self {
        Self::Element(self.into_element().max_width(px))
    }

    /// 设置最大高度(px;`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn max_height(self, px: f32) -> Self {
        Self::Element(self.into_element().max_height(px))
    }

    /// 设置 flex 拉伸系数(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn flex_grow(self, factor: f32) -> Self {
        Self::Element(self.into_element().flex_grow(factor))
    }

    /// 设置 flex 收缩系数(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn flex_shrink(self, factor: f32) -> Self {
        Self::Element(self.into_element().flex_shrink(factor))
    }

    /// 禁止 flex 压缩(等价于 `.flex_shrink(0.0)`)。
    #[must_use]
    pub fn no_shrink(self) -> Self {
        Self::Element(self.into_element().no_shrink())
    }

    /// 设置底色 RGBA8(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn fill(self, rgba: [u8; 4]) -> Self {
        Self::Element(self.into_element().fill(rgba))
    }

    /// 显式绑定底色语义角色(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn fill_role(self, role: ColorRole) -> Self {
        Self::Element(self.into_element().fill_role(role))
    }

    /// 设置四角圆角(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn radii(self, radii: [f32; 4]) -> Self {
        Self::Element(self.into_element().radii(radii))
    }

    /// 设置描边(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn border(self, border: Stroke) -> Self {
        Self::Element(self.into_element().border(border))
    }

    /// 绑定语义描边颜色角色(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn border_role(self, width: f32, role: ColorRole) -> Self {
        Self::Element(self.into_element().border_role(width, role))
    }

    /// 设置盒阴影(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn shadow(self, shadow: BoxShadowSpec) -> Self {
        Self::Element(self.into_element().shadow(shadow))
    }

    /// 设置语义阴影阶梯(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn shadow_level(self, level: ShadowLevel) -> Self {
        Self::Element(self.into_element().shadow_level(level))
    }

    /// 声明表面角色(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn surface(self, role: forma_design::SurfaceRole) -> Self {
        Self::Element(self.into_element().surface(role))
    }

    /// 裁剪溢出内容(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn clip(self) -> Self {
        Self::Element(self.into_element().clip())
    }

    /// 设置交叉轴对齐(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn align(self, align: Align) -> Self {
        Self::Element(self.into_element().align(align))
    }

    /// 设置主轴对齐(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn justify(self, justify: Justify) -> Self {
        Self::Element(self.into_element().justify(justify))
    }

    /// 设置子项间距(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn with_gap(self, gap: f32) -> Self {
        Self::Element(self.into_element().with_gap(gap))
    }

    /// 绑定点击行动名(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn action(self, name: impl Into<String>) -> Self {
        Self::Element(self.into_element().action(name))
    }

    /// 设置无障碍状态位(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn states(self, states: AxStates) -> Self {
        Self::Element(self.into_element().states(states))
    }

    /// 声明动作意图(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn intent(self, intent: ActionIntent) -> Self {
        Self::Element(self.into_element().intent(intent))
    }

    /// 标记为破坏性操作(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn destructive(self) -> Self {
        Self::Element(self.into_element().destructive())
    }

    /// 绑定手势识别器(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn gesture(
        self,
        binding: GestureBinding,
        command: Option<CommandId>,
        callback: Option<CallbackId>,
    ) -> Self {
        Self::Element(self.into_element().gesture(binding, command, callback))
    }

    /// 设置节点局部坐标自定义绘制载荷(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn custom_paint(self, paint: CustomPaint) -> Self {
        Self::Element(self.into_element().custom_paint(paint))
    }

    /// 设置前景色 RGBA8:对 `View::Text` 写入文本色,对 `View::Element` 追加
    /// `Modifier::foreground(ColorSpec::Literal(...))` 以避免覆写深层子文本。
    #[must_use]
    pub fn color(self, rgba: [u8; 4]) -> Self {
        match self {
            Self::Text(text) => Self::Text(text.color(rgba)),
            Self::Element(el) => {
                Self::Element(el.modifier(Modifier::new().foreground(ColorSpec::Literal(rgba))))
            }
        }
    }

    /// 绑定前景语义颜色角色:对 `View::Text` 写入 `color_role`,对 `View::Element`
    /// 追加 `Modifier::foreground(ColorSpec::Role { .. })` 以避免覆写深层子文本。
    #[must_use]
    pub fn color_role(self, role: ColorRole) -> Self {
        match self {
            Self::Text(text) => Self::Text(text.color_role(role)),
            Self::Element(el) => {
                Self::Element(el.modifier(Modifier::new().foreground(ColorSpec::Role {
                    role,
                    fallback: None,
                })))
            }
        }
    }

    /// 追加子视图(`View::Text` 自动包入无语义容器)。
    #[must_use]
    pub fn push(self, child: impl Into<View>) -> Self {
        Self::Element(self.into_element().push(child))
    }

    /// 启用 CSS `Display::Grid` 并指定完整 [`GridSpec`]。
    #[must_use]
    pub fn grid(self, spec: GridSpec) -> Self {
        Self::Element(self.into_element().grid(spec))
    }

    /// 启用 CSS `Display::Grid` 并设置列轨道列表。
    #[must_use]
    pub fn grid_columns(self, columns: impl IntoIterator<Item = GridTrack>) -> Self {
        Self::Element(self.into_element().grid_columns(columns))
    }

    /// 启用 CSS `Display::Grid` 并设置行轨道列表。
    #[must_use]
    pub fn grid_rows(self, rows: impl IntoIterator<Item = GridTrack>) -> Self {
        Self::Element(self.into_element().grid_rows(rows))
    }

    /// 启用 CSS `Display::Grid` 并设置自动流方向。
    #[must_use]
    pub fn grid_auto_flow(self, flow: GridAutoFlowMode) -> Self {
        Self::Element(self.into_element().grid_auto_flow(flow))
    }
}

/// 容器元素:方向/间距/内边距/尺寸/底色 + 语义角色 + 可选列键。
#[derive(Clone, Debug)]
pub struct Element {
    /// 列表键(M5 键控差量;同一父级内须唯一)。
    pub key: Option<String>,
    /// 无障碍角色(P2 校验:交互角色必须有非空名)。
    pub role: Role,
    /// 无障碍名(可空;空名不登记)。
    pub name: String,
    /// 无障碍状态位掩码(选中/禁用等;M8 表单元数据)。
    pub states: AxStates,
    /// 动作意图(EI-07:`Destructive` 的默认 Enter/Space 提交被内核拦截)。
    pub intent: ActionIntent,
    /// 主轴方向。
    pub direction: Direction,
    /// 可选 CSS Grid 布局规格(`Display::Grid`, `SPEC-V5-04-R3`)。
    pub grid: Option<GridSpec>,
    /// 交叉轴对齐(默认 [`Align::Stretch`])。
    pub align: Align,
    /// 主轴对齐(默认 [`Justify::Start`])。
    pub justify: Justify,
    /// 子项间距(px)。
    pub gap: f32,
    /// 内边距(px,四边等值)。
    pub padding: f32,
    /// 四边独立内边距(px; 优先于等值 `padding`)。
    pub padding_insets: Option<EdgeInsets>,
    /// 底色(非预乘 RGBA8;`None` 不绘制)。
    pub fill: Option<[u8; 4]>,
    /// 显式语义颜色角色(优先于字面色反查,`SPEC-03-R3.6`)。
    pub fill_role: Option<ColorRole>,
    /// 圆角半径(顺时针:左上/右上/右下/左下)。
    pub corner_radii: Option<[f32; 4]>,
    /// 描边样式。
    pub border: Option<Stroke>,
    /// 显式描边语义颜色角色(随 DLP / 暗色 / 高对比度主题自动重解析)。
    pub border_role: Option<ColorRole>,
    /// 盒阴影规格。
    pub shadow: Option<BoxShadowSpec>,
    /// 语义阴影阶梯(由挂载层对照活跃 `PaintTokens::shadows` 解析为 `engine.set_shadow`)。
    pub shadow_level: Option<ShadowLevel>,
    /// 控件绘制分发种类(供 `Theme::paint_control_with_tokens` 按主题皮肤渲染,`SPEC-03-R3.5`)。
    pub control_kind: Option<ControlKind>,
    /// 控件外观代理交互态。
    pub control_state: ControlVisualState,
    /// 直接附加的局部坐标绘制指令(静态指令或按实时令牌求值的动态闭包)。
    pub custom_paint: Option<CustomPaint>,
    /// 正交值语义修饰链(由 `mount` 经 `UiCommandExecutor` / `fold_modifiers` 折算)。
    pub modifier: Modifier,
    /// 直接注册的手势绑定(完整保留 `Option<GestureA11yFallback>`)。
    pub gestures: Vec<(GestureBinding, Option<CommandId>, Option<CallbackId>)>,
    /// 基于唯一 `Element.key` 的无障碍语义关系列表(后置解析,缺键/重键报错)。
    pub ax_relations: Vec<(AxRelation, String)>,
    /// 固定宽度(px;`None` 由布局决定)。
    pub width: Option<f32>,
    /// 固定高度(px;`None` 由布局决定)。
    pub height: Option<f32>,
    /// 最小宽度(px;`None` 为 `auto`)。
    pub min_width: Option<f32>,
    /// 最大宽度(px;`None` 为 `auto`)。
    pub max_width: Option<f32>,
    /// 最大高度(px;`None` 为 `auto`)。
    pub max_height: Option<f32>,
    /// Flex 拉伸系数(`None` 默认 0.0)。
    pub flex_grow: Option<f32>,
    /// Flex 收缩系数(`None` 默认 1.0;`Some(0.0)` 防压缩)。
    pub flex_shrink: Option<f32>,
    /// Flex 换行开关(`None` 默认 `false` / `NoWrap`)。
    pub flex_wrap: Option<bool>,
    /// 垂直滚动偏移(px;`None` 保持当前偏移)。
    pub scroll_offset: Option<f32>,
    /// 是否裁剪溢出内容(滚动容器与浮层用;ADR-007)。
    pub overflow_hidden: bool,
    /// 表面角色(E-M9:声明后按当前环境解析材质绑定,像素上优先于 `fill`)。
    pub surface: Option<forma_design::SurfaceRole>,
    /// 声明式浮层规格(挂载/更新后由 `sync_overlays` 同步至 `FrameEngine::overlay_stack`)。
    pub overlay: Option<OverlaySpec>,
    /// 非受控复合控件的 `NodeStateStore` 持久化规格。
    pub(crate) local_state: Option<LocalStateSpec>,
    /// 行动名(可点击容器注册 `ActionRef`,子文本点击经冒泡到达)。
    pub action: Option<String>,
    /// UI-as-API 行动声明(供 `Button::to_element` 无损保留至挂载管线)。
    pub agent: Option<AgentActionTool>,
    /// 是否将直属子项 `flex_shrink` 钳制为 `0.0`(供 `ScrollView::to_element` 无损保留)。
    pub(crate) pin_children: bool,
    /// 子视图。
    pub children: Vec<View>,
}

impl Element {
    /// 新容器(带语义角色与名字;默认纵排、零间距)。
    #[must_use]
    pub fn new(role: Role, name: impl Into<String>) -> Self {
        Self {
            key: None,
            role,
            name: name.into(),
            states: AxStates::default(),
            intent: ActionIntent::Primary,
            direction: Direction::Column,
            grid: None,
            align: Align::Stretch,
            justify: Justify::Start,
            gap: 0.0,
            padding: 0.0,
            padding_insets: None,
            fill: None,
            fill_role: None,
            corner_radii: None,
            border: None,
            border_role: None,
            shadow: None,
            shadow_level: None,
            control_kind: None,
            control_state: ControlVisualState::rest(),
            custom_paint: None,
            modifier: Modifier::new(),
            gestures: Vec::new(),
            ax_relations: Vec::new(),
            width: None,
            height: None,
            min_width: None,
            max_width: None,
            max_height: None,
            flex_grow: None,
            flex_shrink: None,
            flex_wrap: None,
            scroll_offset: None,
            overflow_hidden: false,
            surface: None,
            overlay: None,
            local_state: None,
            action: None,
            agent: None,
            pin_children: false,
            children: Vec::new(),
        }
    }

    /// 声明表面角色(E-M9;材质档位随 `AdaptiveEnvironment` 解析)。
    #[must_use]
    pub fn surface(mut self, role: forma_design::SurfaceRole) -> Self {
        self.surface = Some(role);
        self
    }

    /// 声明浮层挂载规格(由 `sync_overlays` / `sync_mounted` 同步至引擎 Portal 栈)。
    #[must_use]
    pub fn overlay(
        mut self,
        kind: OverlayKind,
        dismiss_on_outside: bool,
        modal_scrim: bool,
    ) -> Self {
        self.overlay = Some(OverlaySpec {
            kind,
            dismiss_on_outside,
            modal_scrim,
            trap_focus: kind == OverlayKind::Modal,
        });
        self
    }

    /// 以完整 [`OverlaySpec`](含 `trap_focus`) 声明浮层挂载规格。
    #[must_use]
    pub fn overlay_spec(mut self, spec: OverlaySpec) -> Self {
        self.overlay = Some(spec);
        self
    }

    /// 声明动作意图(EI-07;默认 [`ActionIntent::Primary`])。
    #[must_use]
    pub fn intent(mut self, intent: ActionIntent) -> Self {
        self.intent = intent;
        self
    }

    /// 标记为破坏性操作:内核拦截默认 Enter/Space 提交,仅显式点击可达(EI-07)。
    #[must_use]
    pub fn destructive(self) -> Self {
        self.intent(ActionIntent::Destructive)
    }

    /// 纵排容器(纯布局,无语义名)。
    #[must_use]
    pub fn column(gap: f32) -> Self {
        let mut element = Self::new(Role::Generic, "");
        element.direction = Direction::Column;
        element.gap = gap;
        element
    }

    /// 横排容器(纯布局,无语义名)。
    #[must_use]
    pub fn row(gap: f32) -> Self {
        let mut element = Self::new(Role::Generic, "");
        element.direction = Direction::Row;
        element.gap = gap;
        element
    }

    /// 设置主轴方向。
    #[must_use]
    pub fn direction(mut self, direction: Direction) -> Self {
        self.direction = direction;
        self
    }

    /// 启用 CSS `Display::Grid` 并指定完整 [`GridSpec`]。
    #[must_use]
    pub fn grid(mut self, spec: GridSpec) -> Self {
        self.grid = Some(spec);
        self
    }

    /// 启用 CSS `Display::Grid` 并设置列轨道列表。
    #[must_use]
    pub fn grid_columns(mut self, columns: impl IntoIterator<Item = GridTrack>) -> Self {
        let spec = self.grid.get_or_insert_with(GridSpec::default);
        spec.columns = columns.into_iter().collect();
        self
    }

    /// 启用 CSS `Display::Grid` 并设置行轨道列表。
    #[must_use]
    pub fn grid_rows(mut self, rows: impl IntoIterator<Item = GridTrack>) -> Self {
        let spec = self.grid.get_or_insert_with(GridSpec::default);
        spec.rows = rows.into_iter().collect();
        self
    }

    /// 启用 CSS `Display::Grid` 并设置自动流方向。
    #[must_use]
    pub fn grid_auto_flow(mut self, flow: GridAutoFlowMode) -> Self {
        let spec = self.grid.get_or_insert_with(GridSpec::default);
        spec.auto_flow = flow;
        self
    }

    /// 设置交叉轴对齐(对拍 M11:控件内标签与 Forma-TS 同源居中)。
    #[must_use]
    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    /// 设置主轴对齐。
    #[must_use]
    pub fn justify(mut self, justify: Justify) -> Self {
        self.justify = justify;
        self
    }

    /// 设置列表键(M5 键控差量)。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 设置子项间距。
    #[must_use]
    pub fn with_gap(mut self, gap: f32) -> Self {
        self.gap = gap;
        self
    }

    /// 设置内边距。
    #[must_use]
    pub fn padding(mut self, padding: f32) -> Self {
        self.padding = padding;
        self
    }

    /// 设置四边独立内边距(优先于等值 `padding`)。
    #[must_use]
    pub fn padding_insets(mut self, insets: EdgeInsets) -> Self {
        self.padding_insets = Some(insets);
        self
    }

    /// 设置水平/垂直对称内边距。
    #[must_use]
    pub fn padding_xy(self, horizontal: f32, vertical: f32) -> Self {
        self.padding_insets(EdgeInsets::symmetric(horizontal, vertical))
    }

    /// 绑定点击行动名(容器与子文本点击均经冒泡派发)。
    #[must_use]
    pub fn action(mut self, name: impl Into<String>) -> Self {
        self.action = Some(name.into());
        self
    }

    /// 挂 UI-as-API 声明(与 [`Self::action`] 独立)。
    #[must_use]
    pub fn agent_action(mut self, tool: AgentActionTool) -> Self {
        self.agent = Some(tool);
        self
    }

    /// 设置无障碍状态位(选中/禁用等;M8 表单元数据)。
    #[must_use]
    pub fn states(mut self, states: AxStates) -> Self {
        self.states = states;
        self
    }

    /// 设置底色。
    #[must_use]
    pub fn fill(mut self, rgba: [u8; 4]) -> Self {
        self.fill = Some(rgba);
        self
    }

    /// 显式绑定底色语义角色(`SPEC-03-R3.6`:避免 RGBA 反查)。
    #[must_use]
    pub fn fill_role(mut self, role: ColorRole) -> Self {
        self.fill_role = Some(role);
        self
    }

    /// 设置四角圆角。
    #[must_use]
    pub fn radii(mut self, radii: [f32; 4]) -> Self {
        self.corner_radii = Some(radii);
        self
    }

    /// 设置描边。
    #[must_use]
    pub fn border(mut self, border: Stroke) -> Self {
        self.border = Some(border);
        self.border_role = None;
        self
    }

    /// 绑定语义描边颜色角色(随 DLP / 暗色 / 高对比度主题自动重解析)。
    #[must_use]
    pub fn border_role(mut self, width: f32, role: ColorRole) -> Self {
        self.border = Some(Stroke {
            width,
            color: [0, 0, 0, 0],
        });
        self.border_role = Some(role);
        self
    }

    /// 设置盒阴影。
    #[must_use]
    pub fn shadow(mut self, shadow: BoxShadowSpec) -> Self {
        self.shadow = Some(shadow);
        self
    }

    /// 设置语义阴影阶梯(优先由挂载层按活跃 `PaintTokens::shadows` 解析)。
    #[must_use]
    pub fn shadow_level(mut self, level: ShadowLevel) -> Self {
        self.shadow_level = Some(level);
        self
    }

    /// 绑定控件外观代理种类与交互态(`SPEC-03-R3.5`)。
    #[must_use]
    pub fn control_style(mut self, kind: ControlKind, state: ControlVisualState) -> Self {
        self.control_kind = Some(kind);
        self.control_state = state;
        self
    }

    /// 设置节点局部坐标自定义绘制载荷(支持 [`CustomPaint::Static`] 与 [`CustomPaint::Dynamic`])。
    #[must_use]
    pub fn custom_paint(mut self, paint: CustomPaint) -> Self {
        self.custom_paint = Some(paint);
        self
    }

    /// 追加正交 [`Modifier`] 操作链。
    #[must_use]
    pub fn modifier(mut self, modifier: Modifier) -> Self {
        self.modifier = self.modifier.then(modifier);
        self
    }

    /// 绑定手势识别器及可选命令/回调(保留无障碍退路 `GestureA11yFallback`)。
    #[must_use]
    pub fn gesture(
        mut self,
        binding: GestureBinding,
        command: Option<CommandId>,
        callback: Option<CallbackId>,
    ) -> Self {
        self.gestures.push((binding, command, callback));
        self
    }

    /// 声明指向唯一 `Element.key` 的无障碍语义关系。
    #[must_use]
    pub fn ax_relation(mut self, relation: AxRelation, target_key: impl Into<String>) -> Self {
        self.ax_relations.push((relation, target_key.into()));
        self
    }

    /// 设置固定宽度。
    #[must_use]
    pub fn width(mut self, px: f32) -> Self {
        self.width = Some(px);
        self
    }

    /// 设置固定高度。
    #[must_use]
    pub fn height(mut self, px: f32) -> Self {
        self.height = Some(px);
        self
    }

    /// 设置最小宽度。
    #[must_use]
    pub fn min_width(mut self, px: f32) -> Self {
        self.min_width = Some(px);
        self
    }

    /// 设置最大宽度。
    #[must_use]
    pub fn max_width(mut self, px: f32) -> Self {
        self.max_width = Some(px);
        self
    }

    /// 设置最大高度。
    #[must_use]
    pub fn max_height(mut self, px: f32) -> Self {
        self.max_height = Some(px);
        self
    }

    /// 设置 flex 拉伸系数。
    #[must_use]
    pub fn flex_grow(mut self, factor: f32) -> Self {
        self.flex_grow = Some(factor);
        self
    }

    /// 设置 flex 换行开关。
    #[must_use]
    pub fn flex_wrap(mut self, wrap: bool) -> Self {
        self.flex_wrap = Some(wrap);
        self
    }

    /// 设置 flex 收缩系数(`0.0` 防压缩)。
    #[must_use]
    pub fn flex_shrink(mut self, factor: f32) -> Self {
        self.flex_shrink = Some(factor);
        self
    }

    /// 禁止 flex 压缩(等价于 `.flex_shrink(0.0)`)。
    #[must_use]
    pub fn no_shrink(self) -> Self {
        self.flex_shrink(0.0)
    }

    /// 设置垂直滚动偏移(px;单次应用于 `GeometryIndex`,不双重偏移)。
    #[must_use]
    pub fn scroll_offset(mut self, px: f32) -> Self {
        self.scroll_offset = Some(px);
        self
    }

    /// 裁剪溢出内容(滚动容器/浮层;`Overflow::Hidden`)。
    #[must_use]
    pub fn clip(mut self) -> Self {
        self.overflow_hidden = true;
        self
    }

    /// 追加子视图。
    #[must_use]
    pub fn push(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }
}

/// 文本语义档(platform-dlp §3.3 字号阶梯;数值取默认 DLP 的排版令牌)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum TextKind {
    /// 标题:字号表 title 档,semibold。
    Title,
    /// 正文:字号表 body 档,regular。
    Body,
    /// 说明:字号表 caption 档,regular。
    Caption,
}

impl TextKind {
    /// 对应的排版语义角色。
    #[must_use]
    pub const fn role(self) -> TextRole {
        match self {
            TextKind::Title => TextRole::Title,
            TextKind::Body => TextRole::Body,
            TextKind::Caption => TextRole::Caption,
        }
    }

    /// 字号、字重与行高(px):取基线排版阶梯,与 Forma-TS 同源(对拍 M11)。
    #[must_use]
    pub fn style(self) -> (f32, u16, f32) {
        self.style_with_scale(Theme::default().tokens.type_scale)
    }

    /// 使用给定主题的 [`TypeScale`] 计算字号、字重与行高(px)。
    #[must_use]
    pub fn style_with_scale(self, type_scale: TypeScale) -> (f32, u16, f32) {
        text_metrics(type_scale, self.role())
    }
}

/// 富文本 Span 覆盖(字节闭开区间,支持字重/字号/前景色/斜体/下划线/背景高亮)。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RichSpan {
    /// 起点字节偏移。
    pub start: u32,
    /// 终点字节偏移(不含)。
    pub end: u32,
    /// 覆盖字重(100–900)。
    pub weight: u16,
    /// 覆盖字号(px)。
    pub size: f32,
    /// 可选前景色(RGBA8)。
    pub color: Option<[u8; 4]>,
    /// 是否斜体。
    pub italic: bool,
    /// 是否下划线。
    pub underline: bool,
    /// 可选背景高亮色(RGBA8)。
    pub background: Option<[u8; 4]>,
}

/// 文本叶子。
#[derive(Clone, Debug)]
pub struct Text {
    /// 列表键(M5 键控差量;同一父级内须唯一)。
    pub key: Option<String>,
    /// 语义档。
    pub kind: TextKind,
    /// 内容。
    pub content: String,
    /// 文字色(非预乘 RGBA8;`None` 沿用默认)。
    pub color: Option<[u8; 4]>,
    /// 显式语义文字色角色(`SPEC-03-R3.6`)。
    pub color_role: Option<ColorRole>,
    /// 可选富文本 Span 列表(空 = 单一基础样式)。
    pub spans: Vec<RichSpan>,
    /// 多行编辑(Enter 插入硬换行而非触发激活)。
    pub multiline: bool,
    /// 段落基础书写方向(`SPEC-V4-05-R1`)。
    pub direction: forma_runtime::LeafTextDirection,
    /// 可选 BCP 47 塑形语言标签(`SPEC-V4-05-R1`)。
    pub locale: Option<String>,
}

impl Text {
    /// 正文文本。
    #[must_use]
    pub fn new(content: impl Into<String>) -> Self {
        Self {
            key: None,
            kind: TextKind::Body,
            content: content.into(),
            color: None,
            color_role: None,
            spans: Vec::new(),
            multiline: false,
            direction: forma_runtime::LeafTextDirection::Auto,
            locale: None,
        }
    }

    /// 标题文本。
    #[must_use]
    pub fn title(content: impl Into<String>) -> Self {
        Self {
            kind: TextKind::Title,
            ..Self::new(content)
        }
    }

    /// 说明文本。
    #[must_use]
    pub fn caption(content: impl Into<String>) -> Self {
        Self {
            kind: TextKind::Caption,
            ..Self::new(content)
        }
    }

    /// 设置文字色。
    #[must_use]
    pub fn color(mut self, rgba: [u8; 4]) -> Self {
        self.color = Some(rgba);
        self
    }

    /// 显式绑定文字色语义角色(`SPEC-03-R3.6`)。
    #[must_use]
    pub fn color_role(mut self, role: ColorRole) -> Self {
        self.color_role = Some(role);
        self
    }

    /// 设置富文本 Span 覆盖列表(用于语法高亮、搜索高亮、诊断下划线等)。
    #[must_use]
    pub fn spans(mut self, spans: Vec<RichSpan>) -> Self {
        self.spans = spans;
        self
    }

    /// 设置列表键(M5 键控差量)。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 设置多行编辑语义(Enter 插入硬换行)。
    #[must_use]
    pub fn multiline(mut self, multiline: bool) -> Self {
        self.multiline = multiline;
        self
    }

    /// 设置段落基础书写方向(`SPEC-V4-05-R1`)。
    #[must_use]
    pub fn direction(mut self, direction: forma_runtime::LeafTextDirection) -> Self {
        self.direction = direction;
        self
    }

    /// 设置可选 BCP 47 塑形语言标签(`SPEC-V4-05-R1`)。
    #[must_use]
    pub fn locale(mut self, locale: impl Into<String>) -> Self {
        self.locale = Some(locale.into());
        self
    }
}

/// 按钮的 UI-as-API 声明:同一交互同时暴露给人类点击与 AI Agent 工具调用。
///
/// 规范锚点:core-engine §7.2 `agentAction(...)`,ai-native §2.3 族 2
/// `forma/invoke_agent_action`(`Destructive` 必挂 HITL 审批盾)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentActionTool {
    /// 行动名(全局唯一,宿主映射为 MCP 工具名)。
    pub name: String,
    /// 一句可读描述(AI 选工具依据,不得为空)。
    pub description: String,
    /// 风险分级(ReadOnly/ReversibleMutation/Destructive)。
    pub risk: RiskTier,
}

impl AgentActionTool {
    /// 新建声明(名字 + 风险分级;描述随后用 [`Self::description`] 补)。
    #[must_use]
    pub fn new(name: impl Into<String>, risk: RiskTier) -> Self {
        Self {
            name: name.into(),
            description: String::new(),
            risk,
        }
    }

    /// 补描述。
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }
}

/// 按钮快捷件(`Primary`/`Secondary`/`Subtle`/`Ghost`/`Destructive` + 图标槽 + 外观代理)。
#[derive(Clone, Debug)]
pub struct Button {
    /// 列表键(M5 键控差量;同一父级内须唯一)。
    pub key: Option<String>,
    /// 标签(同时作为无障碍名)。
    pub label: String,
    /// 可选前导图标字符/符号槽。
    pub icon: Option<String>,
    /// 底色。
    pub fill: [u8; 4],
    /// 显式底色语义角色。
    pub fill_role: Option<ColorRole>,
    /// 文字色。
    pub label_color: [u8; 4],
    /// 视觉意图(`Primary`/`Secondary`/`Subtle`/`Ghost`/`Destructive`)。
    pub variant: TriggerIntent,
    /// 禁用态。
    pub disabled: bool,
    /// 行动名(宿主/`bind` 据此把闭包挂到点击上;`None` 表示无行为)。
    pub action: Option<String>,
    /// UI-as-API 声明(可同时暴露给 AI Agent;`None` 表示仅人类可点)。
    pub agent: Option<AgentActionTool>,
    /// 动作意图(EI-07;`Destructive` 拦截默认键盘提交)。
    pub intent: ActionIntent,
}

impl Button {
    /// 默认强调色按钮。
    pub const ACCENT: [u8; 4] = [29, 78, 216, 255];
    /// 强调色上的前景色。
    pub const ON_ACCENT: [u8; 4] = [255, 255, 255, 255];

    /// 新按钮(默认强调色)。
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            key: None,
            label: label.into(),
            icon: None,
            fill: Self::ACCENT,
            fill_role: Some(ColorRole::Accent),
            label_color: Self::ON_ACCENT,
            variant: TriggerIntent::Primary,
            disabled: false,
            action: None,
            agent: None,
            intent: ActionIntent::Primary,
        }
    }

    /// 设置按钮视觉变体(`Primary`/`Secondary`/`Subtle`/`Ghost`/`Destructive`)。
    #[must_use]
    pub fn variant(mut self, variant: TriggerIntent) -> Self {
        self.variant = variant;
        self.fill_role = match variant {
            TriggerIntent::Primary => Some(ColorRole::Accent),
            TriggerIntent::Destructive => {
                self.intent = ActionIntent::Destructive;
                Some(ColorRole::Danger)
            }
            TriggerIntent::Secondary => Some(ColorRole::Surface),
            TriggerIntent::Subtle => Some(ColorRole::Background),
            TriggerIntent::Ghost => None,
        };
        self
    }

    /// 设置前导图标槽文本。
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

    /// 设置列表键(M5 键控差量)。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 自定义底色(清除语义角色绑定)。
    #[must_use]
    pub fn fill(mut self, rgba: [u8; 4]) -> Self {
        self.fill = rgba;
        self.fill_role = None;
        self
    }

    /// 给按钮挂行动名(点击行为由 `mount`/`bind` 绑定)。
    #[must_use]
    pub fn action(mut self, name: impl Into<String>) -> Self {
        self.action = Some(name.into());
        self
    }

    /// 挂 UI-as-API 声明(与 [`Self::action`] 独立:前者给 Agent,后者给 `bind`)。
    #[must_use]
    pub fn agent_action(mut self, tool: AgentActionTool) -> Self {
        self.agent = Some(tool);
        self
    }

    /// 标记为破坏性操作(删除/清空等):内核拦截默认 Enter/Space 提交(EI-07)。
    #[must_use]
    pub fn destructive(mut self) -> Self {
        self.intent = ActionIntent::Destructive;
        self.variant = TriggerIntent::Destructive;
        self.fill_role = Some(ColorRole::Danger);
        self
    }

    /// 展开为容器元素(容器角色为 `Button`,携带 `ControlKind::Button` 代理元数据)。
    pub fn to_element(&self) -> Element {
        let mut states = AxStates::default();
        if self.disabled {
            states = states.union(AxStates::DISABLED);
        }
        let ctrl_state = if self.disabled {
            ControlVisualState::disabled()
        } else {
            ControlVisualState::rest()
        };
        let label_text = match &self.icon {
            Some(icon) if !icon.is_empty() => format!("{icon} {}", self.label),
            _ => self.label.clone(),
        };
        let text_role = match self.variant {
            TriggerIntent::Primary | TriggerIntent::Destructive => ColorRole::OnAccent,
            TriggerIntent::Secondary | TriggerIntent::Subtle | TriggerIntent::Ghost => {
                ColorRole::Text
            }
        };
        let mut el = Element::new(Role::Button, self.label.clone())
            .key_opt_view(self.key.clone())
            .intent(self.intent)
            .states(states)
            .align(Align::Center)
            .justify(Justify::Center)
            .padding(10.0)
            .fill(self.fill)
            .radii([8.0; 4])
            .control_style(ControlKind::Button(self.variant), ctrl_state)
            .push(
                Text::new(label_text)
                    .color(self.label_color)
                    .color_role(text_role),
            );
        el.fill_role = self.fill_role;
        el.action = self.action.clone();
        el.agent = self.agent.clone();
        el
    }
}

impl Element {
    fn key_opt_view(mut self, key: Option<String>) -> Self {
        if let Some(k) = key {
            self = self.key(k);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_design::{ColorScheme, ContrastMode, Platform, Theme, tokens_to_resolved};
    use forma_kernel::SceneItem;

    use super::*;

    #[test]
    fn selection_markers_are_distinct_delegate_shapes() {
        let cb_el = Checkbox::new("a").checked(true).to_element();
        let View::Element(cb_marker) = cb_el.children.first().unwrap() else {
            panic!("首子项应为标记元素")
        };
        assert_eq!(
            (cb_marker.width, cb_marker.height),
            (Some(16.0), Some(16.0))
        );
        assert!(matches!(
            cb_marker.control_kind,
            Some(ControlKind::Checkbox { checked: true, .. })
        ));
        let theme = Theme::for_platform(Platform::Web, ColorScheme::Light, ContrastMode::Standard);
        let resolved = tokens_to_resolved(&Theme::default().tokens);
        let cb_items = match cb_marker.custom_paint.as_ref().unwrap() {
            CustomPaint::Static(items) => items.clone(),
            CustomPaint::Dynamic(cb) => cb(
                forma_kernel::Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 16.0,
                    height: 16.0,
                },
                &theme,
                &resolved,
            ),
        };
        assert!(
            cb_items.iter().any(|i| matches!(i, SceneItem::Path { .. })),
            "checked Checkbox must include checkmark Path"
        );

        let rd_el = Radio::new("r").checked(true).to_element();
        let View::Element(rd_marker) = rd_el.children.first().unwrap() else {
            panic!("首子项应为标记元素")
        };
        assert_eq!(
            (rd_marker.width, rd_marker.height),
            (Some(16.0), Some(16.0))
        );
        assert!(matches!(
            rd_marker.control_kind,
            Some(ControlKind::Radio { selected: true })
        ));
        let rd_items = match rd_marker.custom_paint.as_ref().unwrap() {
            CustomPaint::Static(items) => items.clone(),
            CustomPaint::Dynamic(cb) => cb(
                forma_kernel::Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 16.0,
                    height: 16.0,
                },
                &theme,
                &resolved,
            ),
        };
        assert!(
            rd_items
                .iter()
                .filter(|i| matches!(i, SceneItem::RoundedRect { .. }))
                .count()
                >= 2,
            "selected Radio must include outer ring + inner dot"
        );
    }

    #[test]
    fn selection_label_uses_semantic_color_role() {
        let label_role = |element: &Element| match element.children.last() {
            Some(View::Text(text)) => text.color_role,
            _ => panic!("末子项应为标签文本"),
        };
        assert_eq!(
            label_role(&Checkbox::new("a").to_element()),
            Some(ColorRole::Text)
        );
        assert_eq!(
            label_role(&Checkbox::new("a").disabled(true).to_element()),
            Some(ColorRole::TextMuted)
        );
        assert_eq!(
            label_role(&Radio::new("r").disabled(true).to_element()),
            Some(ColorRole::TextMuted)
        );
    }

    #[test]
    fn column_builder_keeps_order_and_gap() {
        let element = Element::column(8.0)
            .padding(12.0)
            .push(Text::title("标题"))
            .push(Text::new("正文"));
        assert_eq!(element.direction, Direction::Column);
        assert_eq!(element.gap, 8.0);
        assert_eq!(element.padding, 12.0);
        assert_eq!(element.children.len(), 2);
    }

    #[test]
    fn button_expands_to_container_with_label_text() {
        let element = Button::new("运行").to_element();
        assert_eq!(element.role, Role::Button);
        assert_eq!(element.name, "运行");
        assert_eq!(element.fill, Some(Button::ACCENT));
        assert_eq!(element.children.len(), 1);
        let View::Text(text) = &element.children[0] else {
            panic!("按钮子项应为文本");
        };
        assert_eq!(text.content, "运行");
        assert_eq!(text.color, Some(Button::ON_ACCENT));
    }

    // 对拍 M11:三档的字号/字重/行高等于 DLP 令牌折算值(与 Forma-TS 同源)。
    #[test]
    fn text_kinds_carry_distinct_type_scale() {
        let scale = Theme::default().tokens.type_scale;
        assert_eq!(
            TextKind::Title.style(),
            text_metrics(scale, TextRole::Title)
        );
        assert_eq!(TextKind::Body.style(), text_metrics(scale, TextRole::Body));
        assert_eq!(
            TextKind::Caption.style(),
            text_metrics(scale, TextRole::Caption)
        );
        assert_eq!(TextKind::Body.style().0, f32::from(scale.body));
        assert_eq!(TextKind::Title.style().1, 600);
    }

    /// 对拍 M11(§2.4):控件展开后的标签对齐与 Forma-TS 桥同源——
    /// 按钮主轴 + 交叉轴都居中,输入框/复选/单选只有交叉轴居中。
    #[test]
    fn controls_center_their_label_like_forma_ts() {
        let button = Button::new("保存").to_element();
        assert_eq!(button.align, Align::Center);
        assert_eq!(button.justify, Justify::Center);

        let input = Input::new("姓名", "张三").to_element();
        assert_eq!(input.align, Align::Center);
        assert_eq!(input.justify, Justify::Start);

        let checkbox = Checkbox::new("接收通知").to_element();
        assert_eq!(checkbox.align, Align::Center);
        assert_eq!(checkbox.justify, Justify::Start);

        let radio = Radio::new("标准版").to_element();
        assert_eq!(radio.align, Align::Center);
        assert_eq!(radio.justify, Justify::Start);
    }

    /// 对拍 M11(§2.4):普通容器默认不对齐(交叉轴拉伸、主轴起点),
    /// 构建器可以显式改写。
    #[test]
    fn plain_containers_default_to_stretch_and_start() {
        let plain = Element::column(8.0);
        assert_eq!(plain.align, Align::Stretch);
        assert_eq!(plain.justify, Justify::Start);
        let aligned = Element::column(8.0).align(Align::End).justify(Justify::End);
        assert_eq!(aligned.align, Align::End);
        assert_eq!(aligned.justify, Justify::End);
    }

    #[test]
    fn public_dsl_api_has_zero_borrowed_lifetimes() {
        fn assert_static<T: 'static>() {}
        assert_static::<View>();
        assert_static::<Element>();
        assert_static::<forma_runtime::Modifier>();
        assert_static::<crate::context::ViewContext>();
        assert_static::<crate::context::SignalHandle<u32>>();
        assert_static::<crate::context::MemoHandle<u32>>();
        assert_static::<crate::app::MountedApp>();
    }

    #[test]
    fn view_chainable_methods_forward_cleanly() {
        let chained = column(6.0, text("hello"))
            .padding(8.0)
            .fill_role(ColorRole::Surface)
            .key("card-1")
            .color_role(ColorRole::Text);
        let View::Element(el) = chained else {
            panic!("expected View::Element");
        };
        assert_eq!(el.gap, 6.0);
        assert_eq!(el.padding, 8.0);
        assert_eq!(el.fill_role, Some(ColorRole::Surface));
        assert_eq!(el.key.as_deref(), Some("card-1"));
        assert!(!el.modifier.ops.is_empty());

        let wrapped = text("hi").key("row-key").padding(4.0);
        let View::Element(w) = wrapped else {
            panic!("expected View::Text to wrap into View::Element");
        };
        assert_eq!(w.key.as_deref(), Some("row-key"));
        assert_eq!(w.padding, 4.0);
        assert!(matches!(&w.children[0], View::Text(t) if t.key.is_none() && t.content == "hi"));

        let tinted = text("note").color_role(ColorRole::TextMuted);
        assert!(matches!(tinted, View::Text(t) if t.color_role == Some(ColorRole::TextMuted)));
    }

    #[test]
    fn button_to_element_preserves_action_and_agent() {
        let tool = AgentActionTool::new("deploy", RiskTier::Destructive).description("Deploy app");
        let btn = Button::new("Deploy")
            .action("do_deploy")
            .agent_action(tool.clone())
            .key("deploy-btn");
        let el = btn.to_element();
        assert_eq!(el.action.as_deref(), Some("do_deploy"));
        assert_eq!(el.agent, Some(tool.clone()));
        assert_eq!(el.key.as_deref(), Some("deploy-btn"));

        let view: View = btn.into();
        let View::Element(from_view) = view else {
            panic!("Button must convert into View::Element");
        };
        assert_eq!(from_view.action.as_deref(), Some("do_deploy"));
        assert_eq!(from_view.agent, Some(tool));
        assert_eq!(from_view.key.as_deref(), Some("deploy-btn"));
    }
}

/// 滚动容器快捷件:按 [`ScrollViewProps`] 契约展开为「裁剪容器 + 内容子项」。
///
/// 挂载期对直属子项清零 `flex-shrink`(内容保持自然尺寸,溢出由裁剪 +
/// 引擎滚动偏移处理,ADR-007);偏移量为宿主/引擎状态,不属于视图数据。
#[derive(Clone, Debug)]
pub struct ScrollView {
    /// 组件契约(方向/间距/步进/AX 角色与名称)。
    pub props: ScrollViewProps,
    /// 视口高度(px;内容超出时滚动)。
    pub height: f32,
    /// 内容子项。
    pub children: Vec<View>,
}

impl ScrollView {
    /// 新建滚动容器(视口高度 `height` px)。
    #[must_use]
    pub fn new(props: ScrollViewProps, height: f32) -> Self {
        Self {
            props,
            height,
            children: Vec::new(),
        }
    }

    /// 追加内容子项。
    #[must_use]
    pub fn push(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }

    /// 展开为裁剪容器元素(语义角色与名字来自契约)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let direction = match self.props.orientation {
            ScrollOrientation::Horizontal => Direction::Row,
            ScrollOrientation::Vertical => Direction::Column,
        };
        let mut element = Element::new(self.props.ax_role(), self.props.name.clone())
            .direction(direction)
            .with_gap(self.props.gap_dp)
            .padding(self.props.padding_dp)
            .height(self.height)
            .clip();
        element.pin_children = true;
        element.children = self.children.clone();
        element
    }
}

/// 文本输入框快捷件(展开为带圆角描边、占位符与代理元数据的行容器;`Role::TextInput`)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Input {
    /// 列表键。
    pub key: Option<String>,
    /// 无障碍名(交互角色必填,如「邮箱」)。
    pub name: String,
    /// 当前值。
    pub value: String,
    /// 占位提示文本。
    pub placeholder: Option<String>,
    /// 禁用态。
    pub disabled: bool,
    /// 底色(`None` 不绘制)。
    pub fill: Option<[u8; 4]>,
    /// 值文字色。
    pub text_color: [u8; 4],
}

impl Input {
    /// 默认前景色。
    pub const TEXT: [u8; 4] = [24, 24, 27, 255];

    /// 新输入框(名字 + 初始值)。
    #[must_use]
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: None,
            name: name.into(),
            value: value.into(),
            placeholder: None,
            disabled: false,
            fill: None,
            text_color: Self::TEXT,
        }
    }

    /// 设置占位符文本。
    #[must_use]
    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = Some(placeholder.into());
        self
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 设置禁用态。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 设置底色。
    #[must_use]
    pub fn fill(mut self, rgba: [u8; 4]) -> Self {
        self.fill = Some(rgba);
        self
    }

    /// 展开为容器元素(带圆角描边与 `ControlKind::TextInput` 代理元数据)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let states = if self.disabled {
            AxStates::DISABLED
        } else {
            AxStates::default()
        };
        let display_text = if self.value.is_empty() {
            self.placeholder.clone().unwrap_or_default()
        } else {
            self.value.clone()
        };
        let text_role = if self.value.is_empty() && self.placeholder.is_some() {
            ColorRole::TextMuted
        } else {
            ColorRole::Text
        };
        let mut element = Element::new(Role::TextInput, self.name.clone())
            .key_opt_view(self.key.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(6.0)
            .padding(8.0)
            .width(200.0)
            .height(32.0)
            .radii([4.0; 4])
            .border_role(1.0, ColorRole::Border)
            .control_style(
                ControlKind::TextInput {
                    focused: false,
                    has_value: !self.value.is_empty(),
                },
                if self.disabled {
                    ControlVisualState::disabled()
                } else {
                    ControlVisualState::rest()
                },
            )
            .states(states)
            .push(
                Text::new(display_text)
                    .color(self.text_color)
                    .color_role(text_role),
            );
        if let Some(fill) = self.fill {
            element = element.fill(fill);
        }
        element
    }
}

/// 复选快捷件(`Role::Checkbox`:圆角方框 + 可见描边 + 勾选对勾/不确定横杠)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Checkbox {
    /// 列表键。
    pub key: Option<String>,
    /// 标签(同时作为无障碍名)。
    pub label: String,
    /// 选中态。
    pub checked: bool,
    /// 半选/不确定态。
    pub indeterminate: bool,
    /// 禁用态。
    pub disabled: bool,
}

impl Checkbox {
    /// 新复选(标签 + 初始选中态)。
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            key: None,
            label: label.into(),
            checked: false,
            indeterminate: false,
            disabled: false,
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 设置选中态。
    #[must_use]
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// 设置不确定(半选)态。
    #[must_use]
    pub fn indeterminate(mut self, indeterminate: bool) -> Self {
        self.indeterminate = indeterminate;
        self
    }

    /// 设置禁用态。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 展开为容器元素(方框 + 描边 + 对勾路径,通过 `Theme::paint_control_with_tokens` 渲染)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut states = AxStates::default();
        if self.checked {
            states = states.union(AxStates::CHECKED);
        }
        if self.disabled {
            states = states.union(AxStates::DISABLED);
        }
        let kind = ControlKind::Checkbox {
            checked: self.checked,
            indeterminate: self.indeterminate,
        };
        let state = ControlVisualState {
            visual: if self.disabled {
                VisualState::Disabled
            } else {
                VisualState::Rest
            },
            focused: false,
            error: false,
        };
        let paint = CustomPaint::Dynamic(Arc::new(move |rect, theme, resolved| {
            theme.paint_control_with_tokens(kind, state, rect, resolved)
        }));
        let marker = Element::new(Role::Generic, "")
            .width(16.0)
            .height(16.0)
            .control_style(kind, state)
            .custom_paint(paint);
        Element::new(Role::Checkbox, self.label.clone())
            .key_opt_view(self.key.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(8.0)
            .height(24.0)
            .states(states)
            .push(marker)
            .push(Text::new(self.label.clone()).color_role(if self.disabled {
                ColorRole::TextMuted
            } else {
                ColorRole::Text
            }))
    }
}

/// 单选快捷件(`Role::Radio`:圆形外框 + 可见描边 + 内部实心圆点)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Radio {
    /// 列表键。
    pub key: Option<String>,
    /// 标签(同时作为无障碍名)。
    pub label: String,
    /// 选中态。
    pub checked: bool,
    /// 禁用态。
    pub disabled: bool,
}

impl Radio {
    /// 新单选(标签 + 初始选中态)。
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            key: None,
            label: label.into(),
            checked: false,
            disabled: false,
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 设置选中态。
    #[must_use]
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// 设置禁用态。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 展开为容器元素(圆形描边 + 实心内点,通过 `Theme::paint_control_with_tokens` 渲染)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut states = AxStates::default();
        if self.checked {
            states = states.union(AxStates::CHECKED);
        }
        if self.disabled {
            states = states.union(AxStates::DISABLED);
        }
        let kind = ControlKind::Radio {
            selected: self.checked,
        };
        let state = ControlVisualState {
            visual: if self.disabled {
                VisualState::Disabled
            } else {
                VisualState::Rest
            },
            focused: false,
            error: false,
        };
        let paint = CustomPaint::Dynamic(Arc::new(move |rect, theme, resolved| {
            theme.paint_control_with_tokens(kind, state, rect, resolved)
        }));
        let marker = Element::new(Role::Generic, "")
            .width(16.0)
            .height(16.0)
            .control_style(kind, state)
            .custom_paint(paint);
        Element::new(Role::Radio, self.label.clone())
            .key_opt_view(self.key.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(8.0)
            .height(24.0)
            .states(states)
            .push(marker)
            .push(Text::new(self.label.clone()).color_role(if self.disabled {
                ColorRole::TextMuted
            } else {
                ColorRole::Text
            }))
    }
}
