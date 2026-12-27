//! 真实交互组件库(`SPEC-03-R4` / ADR-021 Tier 2 / `ADR-024`):17 模块核心控件目录。
//!
//! 已合并 `display_extra`→`display`、`command_palette`→`menus`、`sheets`→`overlay`、
//! `responsive`→`layout`、`calendar`→`pickers`、`charts_extra`→`charts`、
//! `input_advanced`+`media_input`→`input`、`markdown`→`text_code`、`mobile_layout`+`mobile_nav`→`mobile`。
//! 所有既有公有符号均在本模块统一重导出,保持向后兼容。

use std::sync::Arc;

use forma_design::{
    BehaviorProbeMeta, ComponentMeta, ControlKind, ControlStyleDelegate, ControlVisualState,
    IconId, IconRegistry, MenuState, OverlayState, PaintTokens, PartId, PartMeta, PartStyle,
    PartStyleDelegate, PropKind, PropMeta, SlotMeta, TabsState, VirtualWindowState,
};
use forma_kernel::{
    ColorRole, NodeId, NodeStateKey, Rect, ResolvedTokenSet, Role, SceneItem, Stroke,
};
use forma_runtime::{
    ColorSpecV2, CustomPaint, IncrementalHighlighter, Modifier, ModifierOp, OverlayKind,
};

use crate::context::Binding;
use crate::view::{Align, EdgeInsets, Element, Justify, OverlaySpec, View};

/// 非受控 `Tabs` 在 `NodeStateStore` 中的类型化状态键(`SPEC-V2-03` §4.2)。
pub static TABS_STATE_KEY: NodeStateKey<TabsState> = NodeStateKey::new("forma.widget.tabs");
/// 非受控 `Tabs` 当前标签数量键(用于 `labels.len()` 动态增长时重建 `TabsState`)。
pub static TABS_COUNT_KEY: NodeStateKey<usize> = NodeStateKey::new("forma.widget.tabs.count");
/// 非受控 `Accordion` 在 `NodeStateStore` 中的类型化状态键(`SPEC-V2-03` §4.2)。
pub static ACCORDION_STATE_KEY: NodeStateKey<OverlayState> =
    NodeStateKey::new("forma.widget.accordion");
/// 非受控菜单在 `NodeStateStore` 中的类型化状态键(`SPEC-V2-03` §4.2)。
pub static MENU_STATE_KEY: NodeStateKey<MenuState> = NodeStateKey::new("forma.widget.menu");
/// 虚拟化滚动列表在 `NodeStateStore` 中的类型化状态键(`SPEC-V2-03-AC8`)。
pub static VIRTUAL_WINDOW_STATE_KEY: NodeStateKey<VirtualWindowState> =
    NodeStateKey::new("forma.widget.virtual_window");
/// 虚拟化滚动列表的配置元信息键(用于在 `row_height`/`anchor`/`overscan` 变更时重建窗口)。
pub(crate) static VIRTUAL_LIST_META_KEY: NodeStateKey<(f32, forma_design::VirtualAnchor, usize)> =
    NodeStateKey::new("forma.widget.virtual_window.meta");
/// 代码视图增量高亮器在 `NodeStateStore` 中的类型化状态键(`SPEC-V2-03-AC9`)。
pub static CODE_HIGHLIGHTER_KEY: NodeStateKey<IncrementalHighlighter> =
    NodeStateKey::new("forma.widget.code_highlighter");

/// 批量生成 `From<T> for View` 实现(委托至 `T::to_element`)。
macro_rules! impl_view_from {
    ($($ty:ty),+ $(,)?) => {
        $(impl From<$ty> for crate::view::View {
            fn from(v: $ty) -> Self {
                Self::Element(v.to_element())
            }
        })+
    };
}

/// 批量生成复合控件 `CompoundWidget` 实现(约定含 `parts`/`agent_action_id`/`extra_modifier`)。
macro_rules! impl_compound_widget {
    ($($ty:ty),+ $(,)?) => {
        $(impl crate::widgets::CompoundWidget for $ty {
            fn part(mut self, id: forma_design::PartId, spec: impl Into<crate::widgets::PartOverride>) -> Self {
                self.parts.insert(id, spec.into());
                self
            }
            fn agent_action(mut self, id: impl Into<String>) -> Self {
                self.agent_action_id = Some(id.into());
                self
            }
            fn modifier(mut self, m: forma_runtime::Modifier) -> Self {
                self.extra_modifier = self.extra_modifier.then(m);
                self
            }
        })+
    };
}

/// 附加可选 `AgentAction` 元数据与外层正交 [`Modifier`]。
#[must_use]
pub(crate) fn apply_agent_and_modifier(
    mut el: Element,
    agent_id: Option<&str>,
    desc: &str,
    extra: &Modifier,
) -> Element {
    if let Some(name) = agent_id {
        el = el.modifier(Modifier {
            ops: vec![ModifierOp::AgentAction {
                name: name.to_string(),
                description: desc.to_string(),
                risk: forma_kernel::RiskTier::ReadOnly,
            }],
        });
    }
    el.modifier(extra.clone())
}

/// 生成主题响应矢量图标的 [`CustomPaint::Dynamic`] 载荷。
#[must_use]
pub(crate) fn icon_paint(id: IconId, color_role: ColorRole) -> CustomPaint {
    CustomPaint::Dynamic(Arc::new(move |rect, tokens| {
        let rgba = tokens.get(color_role);
        IconRegistry::with_builtins()
            .to_scene_item(id, rect, rgba, None)
            .into_iter()
            .collect()
    }))
}

/// 共享关闭图标按钮(`IconId::Close`, 替代 Unicode `"×"` 字符避免缺失字形豆腐块)。
pub(crate) fn close_icon_button(label: impl Into<String>, action: Option<&str>) -> Element {
    icon_button(IconId::Close, label, 14.0, ColorRole::TextMuted, action)
}

/// 共享紧凑矢量图标按钮(`IconId` + `CustomPaint::Dynamic` + 可选行动名)。
pub(crate) fn icon_button(
    id: IconId,
    label: impl Into<String>,
    size: f32,
    role: ColorRole,
    action: Option<&str>,
) -> Element {
    let mut btn = Element::new(Role::Button, label)
        .align(Align::Center)
        .justify(Justify::Center)
        .padding_xy(6.0, 4.0)
        .radii([6.0; 4])
        .push(Icon::new(id).size(size).color_role(role));
    if let Some(act) = action {
        btn = btn.action(act);
    }
    btn
}

/// 双态受控/非受控状态绑定(`SPEC-V2-03` §4.2)。
#[derive(Clone)]
pub enum Controllable<T: Clone + PartialEq + 'static> {
    /// 非受控模式:组件在 `NodeStateStore` 中按 `NodeId` / key 持有默认状态机。
    Uncontrolled {
        /// 初始默认值。
        default: T,
    },
    /// 受控模式:外部响应式 [`Binding<T>`] 为唯一真相源。
    Controlled {
        /// 外部响应式绑定句柄。
        binding: Binding<T>,
    },
}

impl<T: Clone + PartialEq + std::fmt::Debug + 'static> std::fmt::Debug for Controllable<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Uncontrolled { default } => f
                .debug_struct("Uncontrolled")
                .field("default", default)
                .finish(),
            Self::Controlled { binding } => f
                .debug_struct("Controlled")
                .field("value", &binding.get().ok())
                .finish(),
        }
    }
}

impl<T: Clone + PartialEq + 'static> Controllable<T> {
    /// 创建带初始默认值的非受控状态。
    #[must_use]
    pub fn default_value(default: T) -> Self {
        Self::Uncontrolled { default }
    }

    /// 创建绑定外部 [`Binding<T>`] 的受控状态。
    #[must_use]
    pub fn bound(binding: Binding<T>) -> Self {
        Self::Controlled { binding }
    }

    /// 返回当前是否处于受控模式。
    #[must_use]
    pub const fn is_controlled(&self) -> bool {
        matches!(self, Self::Controlled { .. })
    }

    /// 解析当前生效值:受控时读取 `binding.get()`(失效时回退 `fallback`),非受控时返回 `default`。
    #[must_use]
    pub fn resolve_with(&self, fallback: impl FnOnce() -> T) -> T {
        match self {
            Self::Uncontrolled { default } => default.clone(),
            Self::Controlled { binding } => binding.get().unwrap_or_else(|_| fallback()),
        }
    }
}

/// 命名单视图插槽(保留宿主组件语义与布局不变量,`SPEC-V2-03` §4.3)。
#[derive(Clone, Debug)]
pub struct Slot {
    view: View,
}

impl Slot {
    /// 以任意可转为 [`View`] 的内容创建插槽。
    #[must_use]
    pub fn new(view: impl Into<View>) -> Self {
        Self { view: view.into() }
    }

    /// 取出插槽内部 [`View`]。
    #[must_use]
    pub fn into_view(self) -> View {
        self.view
    }
}

/// 复合控件单子部件自定义覆写(`SPEC-V2-03` §4.3)。
#[derive(Clone)]
pub enum PartOverride {
    /// 声明式正交 [`Modifier`],在 `PartStyle` 之后合并到部件节点。
    Modifier(Modifier),
    /// 主题感知的纯令牌子部件样式覆盖。
    Style(PartStyle),
    /// 由自定义 [`ControlStyleDelegate`] 完全接管该部件的外观绘制。
    Delegate(Arc<dyn ControlStyleDelegate>),
}

impl std::fmt::Debug for PartOverride {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Modifier(modifier) => f.debug_tuple("Modifier").field(modifier).finish(),
            Self::Style(style) => f.debug_tuple("Style").field(style).finish(),
            Self::Delegate(delegate) => f
                .debug_tuple("Delegate")
                .field(&Arc::as_ptr(delegate))
                .finish(),
        }
    }
}

impl From<Modifier> for PartOverride {
    fn from(modifier: Modifier) -> Self {
        Self::Modifier(modifier)
    }
}

impl From<PartStyle> for PartOverride {
    fn from(style: PartStyle) -> Self {
        Self::Style(style)
    }
}

/// 复合控件统一自定义契约(`SPEC-V2-03` §4.3)。
pub trait CompoundWidget: Sized {
    /// 对指定语义子部件应用 [`Modifier`]、[`PartStyle`] 或 [`ControlStyleDelegate`] 覆写。
    #[must_use]
    fn part(self, id: PartId, spec: impl Into<PartOverride>) -> Self;

    /// 绑定稳定的 MCP/AI 动作标识(独立于 Rust 回调)。
    #[must_use]
    fn agent_action(self, id: impl Into<String>) -> Self;

    /// 对根部件(`PartId::Root`)附加外层布局 [`Modifier`]。
    #[must_use]
    fn modifier(self, m: Modifier) -> Self;
}

/// 复合浮层 Portal 挂载规格(`SPEC-V2-03` §4.4 / `SPEC-V2-02`)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct PortalSpec {
    /// 浮层类别(`Modal` 自动联动焦点陷阱)。
    pub kind: OverlayKind,
    /// 可选锚点节点(`None` 时由宿主或 `mount` 按触发器解析)。
    pub anchor: Option<NodeId>,
    /// 点击浮层外部是否自动关闭。
    pub dismiss_on_outside: bool,
    /// 是否显示阻断式模态遮罩。
    pub modal_scrim: bool,
    /// 打开时是否捕获键盘焦点陷阱(`Esc` 返回焦点至触发器)。
    pub trap_focus: bool,
}

impl From<PortalSpec> for OverlaySpec {
    fn from(spec: PortalSpec) -> Self {
        Self {
            kind: spec.kind,
            dismiss_on_outside: spec.dismiss_on_outside,
            modal_scrim: spec.modal_scrim,
            trap_focus: spec.trap_focus,
        }
    }
}

/// 主题响应动态绘制钩子(`SPEC-V2-03` §4.1)。
///
/// 每次 P5 场景记录阶段均通过 [`adapt_paint_hook`] 接收最新 [`ResolvedTokenSet`],
/// 切换明暗/高对比度/DTCG 主题时无需重建控件。
pub type PaintHook =
    Arc<dyn Fn(&PaintTokens, Rect, ControlVisualState, &mut Vec<SceneItem>) + Send + Sync>;

/// 将 [`PaintHook`] 适配为挂载管线使用的 [`CustomPaint::Dynamic`]。
///
/// 每次 P5 记录时把实时 `resolved` 注入 `PaintTokens.tokens`,保证主题覆写即时生效。
#[must_use]
pub(crate) fn adapt_paint_hook(
    hook: PaintHook,
    tokens: PaintTokens,
    state: ControlVisualState,
) -> CustomPaint {
    CustomPaint::Dynamic(Arc::new(move |rect, resolved| {
        let mut pt = tokens;
        pt.tokens = *resolved;
        let mut items = Vec::new();
        hook(&pt, rect, state, &mut items);
        items
    }))
}

fn apply_part_style(mut el: Element, style: PartStyle) -> Element {
    if let Some(fill) = style.fill {
        el.fill_role = Some(fill);
    }
    if let Some(foreground) = style.foreground {
        el = el.modifier(Modifier::new().foreground(ColorSpecV2::Role {
            role: foreground,
            fallback: None,
        }));
    }
    match (style.border_role, style.border_width) {
        (Some(role), Some(width)) => {
            el = el.border_role(width, role);
        }
        (Some(role), None) => {
            let width = el.border.map_or(1.0, |stroke| stroke.width);
            el = el.border_role(width, role);
        }
        (None, Some(width)) => {
            if let Some(role) = el.border_role {
                el = el.border_role(width, role);
            } else if let Some(stroke) = el.border {
                el.border = Some(Stroke { width, ..stroke });
            } else {
                el = el.border_role(width, ColorRole::Border);
            }
        }
        (None, None) => {}
    }
    if let Some(radius) = style.radius {
        el = el.radii([radius; 4]);
    }
    if style.padding_x.is_some() || style.padding_y.is_some() {
        let base_insets = el
            .padding_insets
            .unwrap_or_else(|| EdgeInsets::all(el.padding));
        let left = style.padding_x.unwrap_or(base_insets.left);
        let right = style.padding_x.unwrap_or(base_insets.right);
        let top = style.padding_y.unwrap_or(base_insets.top);
        let bottom = style.padding_y.unwrap_or(base_insets.bottom);
        el = el.padding_insets(EdgeInsets::only(top, right, bottom, left));
    }
    if let Some(level) = style.shadow {
        el = el.shadow_level(level);
    }
    el
}

const NEUTRAL_TOKENS: ResolvedTokenSet =
    ResolvedTokenSet::from_colors([[0; 4]; forma_kernel::COLOR_ROLE_COUNT]);

/// 便捷包装: 使用 `DefaultStyleDelegate` 合并子部件样式覆写,保留语义 `Role` 与非空名。
#[must_use]
pub(crate) fn merge_default_part(
    base: Element,
    control: ControlKind,
    part: PartId,
    state: ControlVisualState,
    override_spec: Option<&PartOverride>,
) -> Element {
    merge_part_style(
        base,
        &forma_design::DefaultStyleDelegate::default(),
        control,
        part,
        state,
        &NEUTRAL_TOKENS,
        override_spec,
    )
}

/// 按固定顺序合并子部件外观覆写(`SPEC-V2-03` §10 item 3):
/// `delegate.resolve_part` → `PartOverride::Style` → `PartOverride::Modifier` / `Delegate`,
/// 并始终保留原有 `Role` 与非空 `AccessibleName`。
#[must_use]
pub(crate) fn merge_part_style(
    base: Element,
    delegate: &dyn PartStyleDelegate,
    control: ControlKind,
    part: PartId,
    state: ControlVisualState,
    tokens: &ResolvedTokenSet,
    override_spec: Option<&PartOverride>,
) -> Element {
    let saved_role = base.role;
    let saved_name = base.name.clone();
    let mut el = base;

    if let Some(base_style) = delegate.resolve_part(control, part, state, tokens) {
        el = apply_part_style(el, base_style);
    }

    if let Some(spec) = override_spec {
        match spec {
            PartOverride::Style(style) => {
                el = apply_part_style(el, *style);
            }
            PartOverride::Modifier(modifier) => {
                let mut filtered = Modifier::new();
                let mut overrides_shadow = false;
                for op in &modifier.ops {
                    match op {
                        // 禁止子部件 Modifier 覆盖语义 Role 或清空非空 AccessibleName。
                        ModifierOp::AxRole(_) => {}
                        ModifierOp::AxName(name) if name.is_empty() || !saved_name.is_empty() => {}
                        ModifierOp::Shadow(_) => {
                            overrides_shadow = true;
                            filtered.ops.push(op.clone());
                        }
                        other => filtered.ops.push(other.clone()),
                    }
                }
                if overrides_shadow {
                    // 清空基础 shadow/shadow_level,避免 mount.rs 在 SetModifiers 之后用 PendingElementExtras.shadow 覆盖 ModifierOp::Shadow。
                    el.shadow_level = None;
                    el.shadow = None;
                }
                el = el.modifier(filtered);
            }
            PartOverride::Delegate(custom_delegate) => {
                let delegate_arc = Arc::clone(custom_delegate);
                el = el
                    .control_style(control, state)
                    .custom_paint_v2(CustomPaint::Dynamic(Arc::new(move |rect, resolved| {
                        delegate_arc.paint_control(control, state, resolved, rect)
                    })));
            }
        }
    }

    el.role = saved_role;
    if !saved_name.is_empty() {
        el.name = saved_name;
    }
    el
}

/// 主题响应矢量图标组件(`SPEC-V2-03` §5.3 / [`IconRegistry`])。
///
/// 在 P5 场景记录阶段经 `CustomPaint::Dynamic` 使用实时 [`ResolvedTokenSet`]
/// 调用 [`IconRegistry::with_builtins`] 输出 `SceneItem::Path`,无须重建视图树即可响应主题切换。
#[derive(Clone, Debug)]
pub struct Icon {
    /// 图标语义标识。
    pub id: IconId,
    /// 图标边长(dp,默认 `16.0`)。
    pub size: f32,
    /// 染色语义颜色角色(默认 `ColorRole::Text`)。
    pub color_role: ColorRole,
    /// 可选无障碍标签(非空时登记为 `Role::Image`,空时保持纯装饰 `Role::Generic`)。
    pub label: Option<String>,
    /// 外层正交 [`Modifier`]。
    pub modifier: Modifier,
}

impl Icon {
    /// 以指定 [`IconId`] 构造图标(默认 `16.0dp`, `ColorRole::Text`)。
    #[must_use]
    pub fn new(id: IconId) -> Self {
        Self {
            id,
            size: 16.0,
            color_role: ColorRole::Text,
            label: None,
            modifier: Modifier::new(),
        }
    }

    /// 设置图标边长(dp)。
    #[must_use]
    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// 设置染色语义颜色角色。
    #[must_use]
    pub fn color_role(mut self, role: ColorRole) -> Self {
        self.color_role = role;
        self
    }

    /// 设置可选无障碍标签。
    #[must_use]
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// 追加正交 [`Modifier`]。
    #[must_use]
    pub fn modifier(mut self, modifier: Modifier) -> Self {
        self.modifier = self.modifier.then(modifier);
        self
    }

    /// 投影为 [`Element`],绘制通过 `CustomPaint::Dynamic` 绑定实时令牌。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let (role, name) = match self.label.as_deref() {
            Some(label) if !label.is_empty() => (Role::Image, label),
            _ => (Role::Generic, ""),
        };
        Element::new(role, name)
            .width(self.size)
            .height(self.size)
            .no_shrink()
            .custom_paint_v2(icon_paint(self.id, self.color_role))
            .modifier(self.modifier.clone())
    }
}

impl_view_from!(Icon);

pub mod auto_form;
pub mod bars;
pub mod charts;
pub mod data;
pub mod display;
pub mod feedback;
pub mod forms;
pub mod input;
pub mod layout;
pub mod log_viewer;
pub mod menus;
pub mod mobile;
pub mod navigation;
pub mod overlay;
pub mod pickers;
pub mod text_code;

pub use auto_form::AutoForm;
pub use bars::{DockTab, DockTabs, StatusBar, ToolBar, ToolBarItem};
pub use charts::{
    BarChart, DonutChart, DonutSegment, Gauge, LevelMeter, LineChart, LineSeries,
    RealtimeSparkline, Sparkline, WaveformView,
};
pub use data::{DataTable, TreeNode, TreeView};
pub use display::{
    Avatar, AvatarGroup, Badge, BadgeTone, Card, Chip, Divider, EmptyState, Skeleton,
    SkeletonShape, StatusDot,
};
pub use feedback::{AlertBanner, ProgressBar, ToastStack};
pub use forms::{Combobox, FormField, NumberInput, OtpInput};
pub use input::{
    ColorPicker, FileUploadDropzone, FilterBar, Rating, SearchInput, SeekBar, ShortcutRecorder,
    Slider, TagInput,
};
pub use layout::{Accordion, AdaptiveShell, ContainerQueryBox, ResponsiveGrid, SplitPane};
pub use log_viewer::{LogEntry, LogLevel, LogViewer};
pub use menus::{CommandItem, CommandPalette, ContextMenu, MenuBar, MenuEntry};
pub use mobile::{
    BottomNavItem, BottomNavigationBar, Carousel, FloatingActionButton, ListTile, NavigationHeader,
    PullToRefresh, SwipeActionRow,
};
pub use navigation::{Breadcrumb, Pagination, SegmentedControl, Stepper, Tabs};
pub use overlay::{
    BottomSheet, ConfirmPopover, Drawer, DrawerSide, ModalDialog, Popover, Select, SheetDetent,
    Tooltip,
};
pub use pickers::{CalendarEvent, CalendarView, DatePicker, RangeSlider};
pub use text_code::{
    CodeView, InlineEditableText, MarkdownBlock, MarkdownView, ParsedInline, SyntaxLang,
    parse_inline_markdown, parse_markdown_blocks,
};

/// 复合控件与 `AutoForm` 自描述元数据表(`SPEC-V2-05-R5`)。
///
/// 仅使用 `forma_kernel::Role` 现存变体(`ComboBox`/`Grid`/`Dialog`/`TabList`/`Button`/`Generic`),
/// 供 Workbench 属性面板、`llms-api.md` 与 `forma test --matrix-dlp` 共享单一真相源。
pub const CORE_WIDGET_META: &[ComponentMeta] = &[
    ComponentMeta {
        id: "select",
        tier: 2,
        category: "Inputs",
        role: Role::ComboBox,
        summary: "Theme-aware dropdown selection control with Portal popup and controllable state.",
        props: &[
            PropMeta {
                name: "open",
                kind: PropKind::Bool,
                default_repr: "false",
                summary: "Controls whether the popup list is expanded.",
            },
            PropMeta {
                name: "selected",
                kind: PropKind::Int,
                default_repr: "0",
                summary: "Currently selected option index.",
            },
        ],
        slots: &[
            SlotMeta {
                name: "leading",
                required: false,
                accepts: "Icon | View",
            },
            SlotMeta {
                name: "empty",
                required: false,
                accepts: "View",
            },
        ],
        parts: &[
            PartMeta {
                id: "trigger",
                summary: "Interactive button opening the option popup.",
            },
            PartMeta {
                id: "popup",
                summary: "Portal-hosted dropdown list container.",
            },
        ],
        probes: &[BehaviorProbeMeta {
            id: "select-open-on-click",
            trigger: "click:trigger",
            expected_state: "expanded=true",
        }],
        snippet: "Select::new(\"Country\", [\"CN\", \"US\"], 0)",
    },
    ComponentMeta {
        id: "data-table",
        tier: 2,
        category: "Data",
        role: Role::Grid,
        summary: "Structured grid table with sortable headers, row actions, and compact density.",
        props: &[PropMeta {
            name: "compact",
            kind: PropKind::Bool,
            default_repr: "false",
            summary: "Switches row padding to dense layout.",
        }],
        slots: &[SlotMeta {
            name: "empty",
            required: false,
            accepts: "View",
        }],
        parts: &[
            PartMeta {
                id: "header",
                summary: "Column header row with optional sort controls.",
            },
            PartMeta {
                id: "row",
                summary: "Data row container.",
            },
        ],
        probes: &[BehaviorProbeMeta {
            id: "table-sort-column",
            trigger: "click:sort:0",
            expected_state: "sort_col=Some((0, _))",
        }],
        snippet: "DataTable::new(\"Users\", [\"Name\", \"Role\"], rows)",
    },
    ComponentMeta {
        id: "modal-dialog",
        tier: 2,
        category: "Overlays",
        role: Role::Dialog,
        summary: "Portal modal dialog with scrim and keyboard focus trap restoring focus on Escape.",
        props: &[PropMeta {
            name: "open",
            kind: PropKind::Bool,
            default_repr: "true",
            summary: "Controls dialog visibility in the overlay stack.",
        }],
        slots: &[SlotMeta {
            name: "actions",
            required: false,
            accepts: "Button",
        }],
        parts: &[
            PartMeta {
                id: "root",
                summary: "Dialog surface with trapped focus.",
            },
            PartMeta {
                id: "header",
                summary: "Title bar with close icon button.",
            },
        ],
        probes: &[BehaviorProbeMeta {
            id: "modal-esc-restores-focus",
            trigger: "key:Escape",
            expected_state: "focus_trap=none",
        }],
        snippet: "ModalDialog::new(\"Confirm\", \"Delete item?\").action(Button::new(\"OK\"))",
    },
    ComponentMeta {
        id: "tabs",
        tier: 2,
        category: "Navigation",
        role: Role::TabList,
        summary: "Segmented tab bar supporting controlled Binding or NodeStateStore selection.",
        props: &[PropMeta {
            name: "selected",
            kind: PropKind::Int,
            default_repr: "0",
            summary: "Active tab index.",
        }],
        slots: &[],
        parts: &[PartMeta {
            id: "item",
            summary: "Individual tab trigger inside the tab list.",
        }],
        probes: &[BehaviorProbeMeta {
            id: "tabs-select-second",
            trigger: "click:tab-1",
            expected_state: "selected=1",
        }],
        snippet: "Tabs::new(\"NavTabs\", [\"Overview\", \"Settings\"], &state)",
    },
    ComponentMeta {
        id: "accordion",
        tier: 2,
        category: "Layout",
        role: Role::Button,
        summary: "Collapsible disclosure section with chevron indicator and controllable open state.",
        props: &[PropMeta {
            name: "expanded",
            kind: PropKind::Bool,
            default_repr: "false",
            summary: "Controls whether body content is revealed.",
        }],
        slots: &[SlotMeta {
            name: "body",
            required: false,
            accepts: "View",
        }],
        parts: &[
            PartMeta {
                id: "header",
                summary: "Interactive toggle button containing title and chevron icon.",
            },
            PartMeta {
                id: "body",
                summary: "Collapsible content region.",
            },
        ],
        probes: &[BehaviorProbeMeta {
            id: "accordion-toggle",
            trigger: "click:header",
            expected_state: "expanded=toggled",
        }],
        snippet: "Accordion::new(\"Details\", false).push(Text::new(\"Body\"))",
    },
    ComponentMeta {
        id: "card",
        tier: 2,
        category: "Layout",
        role: Role::Generic,
        summary: "Surface container with semantic border, radius, and optional header/footer slots.",
        props: &[PropMeta {
            name: "accent_border",
            kind: PropKind::Bool,
            default_repr: "false",
            summary: "Highlights border using ColorRole::Accent.",
        }],
        slots: &[
            SlotMeta {
                name: "header",
                required: false,
                accepts: "View",
            },
            SlotMeta {
                name: "footer",
                required: false,
                accepts: "View",
            },
        ],
        parts: &[PartMeta {
            id: "root",
            summary: "Primary elevated surface container.",
        }],
        probes: &[BehaviorProbeMeta {
            id: "card-mounts-surface",
            trigger: "mount",
            expected_state: "role=Generic",
        }],
        snippet: "Card::new(\"Summary\").push(Text::new(\"Body\"))",
    },
    ComponentMeta {
        id: "auto-form",
        tier: 2,
        category: "Forms",
        role: Role::Generic,
        summary: "Schema-driven form renderer supporting all 13 FieldKind variants and FormController.",
        props: &[PropMeta {
            name: "submit_label",
            kind: PropKind::String,
            default_repr: "\"Submit\"",
            summary: "Accessible label of the submit button.",
        }],
        slots: &[],
        parts: &[
            PartMeta {
                id: "root",
                summary: "Vertical form container binding schema fields.",
            },
            PartMeta {
                id: "footer",
                summary: "Submit action area respecting ActionIntent approval gates.",
            },
        ],
        probes: &[BehaviorProbeMeta {
            id: "auto-form-submit-validation",
            trigger: "click:submit",
            expected_state: "validated=true",
        }],
        snippet: "AutoForm::new(controller)",
    },
];

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::mount::{mount, sync_semantics};
    use crate::view::{EdgeInsets, Element, Justify, Text, View};
    use forma_design::TabsState;
    use forma_kernel::{ColorRole, Role};
    use forma_layout::Size;
    use forma_runtime::FrameEngine;

    fn test_engine() -> FrameEngine {
        FrameEngine::new(Size {
            width: 800.0,
            height: 600.0,
        })
    }

    #[test]
    fn stage6a_widgets_mount_with_valid_ax_and_actions() {
        let mut engine = test_engine();
        let mut tree = TreeView::new(
            "Files",
            vec![TreeNode::new("root", "src").push(TreeNode::new("lib", "lib.rs"))],
        )
        .select_action_prefix("tree_sel")
        .toggle_action_prefix("tree_tog");
        tree.toggle_expanded("root");

        let tabs_state = TabsState::new(2);
        let root_view: View = Element::column(8.0)
            .padding_insets(EdgeInsets::symmetric(12.0, 8.0))
            .justify(Justify::SpaceAround)
            .flex_wrap(true)
            .min_width(200.0)
            .max_width(760.0)
            .max_height(580.0)
            .push(Badge::new("NEW").tone(BadgeTone::Success))
            .push(Badge::new("TIP").tone(BadgeTone::Info))
            .push(
                Chip::new("Rust")
                    .selected(true)
                    .tone(BadgeTone::Accent)
                    .action("chip:rust"),
            )
            .push(Divider::horizontal())
            .push(Divider::vertical().color([10, 20, 30, 255]))
            .push(
                Card::new("SummaryCard")
                    .padding_insets(EdgeInsets::only(8.0, 12.0, 8.0, 12.0))
                    .accent_border(true)
                    .action("card:open")
                    .push(Text::new("Card body")),
            )
            .push(
                ProgressBar::new("Upload", 0.42)
                    .width(200.0)
                    .height(10.0)
                    .show_label(true),
            )
            .push(
                AlertBanner::new(BadgeTone::Warning, "Heads up", "Check quota")
                    .dismiss_action("alert:dismiss"),
            )
            .push(
                SegmentedControl::new("ViewMode", ["List", "Grid", "Board"], 1)
                    .action_prefix("seg"),
            )
            .push(
                DataTable::new(
                    "Users",
                    ["Name", "Role"],
                    vec![
                        vec!["Ada".into(), "Admin".into()],
                        vec!["Linus".into(), "Maintainer".into()],
                    ],
                )
                .sort_col(Some((0, true)))
                .compact(true)
                .sort_action_prefix("sort")
                .row_action_prefix("row"),
            )
            .push(
                Accordion::new("Details", true)
                    .action("acc:toggle")
                    .push(Text::caption("Expanded content")),
            )
            .push(Tabs::new("NavTabs", ["Overview", "Settings"], &tabs_state).action_prefix("tab"))
            .push(tree)
            .push(Slider::new("Volume", 0.5).action_prefix("vol"))
            .into();

        let mounted = mount(&mut engine, None, &root_view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();

        let action_names: Vec<&str> = mounted.actions.iter().map(|a| a.name.as_str()).collect();
        for expected in [
            "chip:rust",
            "card:open",
            "alert:dismiss",
            "seg:0",
            "seg:1",
            "seg:2",
            "sort:0",
            "sort:1",
            "row:0",
            "row:1",
            "acc:toggle",
            "tab:0",
            "tab:1",
            "tree_tog:root",
            "tree_sel:root",
            "tree_sel:lib",
            "vol:dec",
            "vol:inc",
        ] {
            assert!(
                action_names.contains(&expected),
                "missing expected action `{expected}` in {action_names:?}"
            );
        }

        // Verify ADR-021 upgraded semantic roles landed accurately.
        let roles: Vec<Role> = mounted.semantics.iter().map(|s| s.role).collect();
        for expected_role in [
            Role::ProgressBar,
            Role::Alert,
            Role::Grid,
            Role::Tree,
            Role::TabList,
        ] {
            assert!(
                roles.contains(&expected_role),
                "missing expected semantic role {expected_role:?} in {roles:?}"
            );
        }

        // Verify extended layout properties landed on root node style.
        let style = engine.style(mounted.root).unwrap();
        assert_eq!(
            style.justify_content,
            Some(forma_layout::JustifyContent::SpaceAround)
        );
        assert_eq!(style.flex_wrap, forma_layout::FlexWrap::Wrap);
        assert_eq!(style.min_size.width, forma_layout::Dimension::length(200.0));
        assert_eq!(style.max_size.width, forma_layout::Dimension::length(760.0));
        assert_eq!(
            style.max_size.height,
            forma_layout::Dimension::length(580.0)
        );
    }

    #[test]
    fn upgraded_select_exposes_combobox_role() {
        let select = Select::new("Country", ["CN", "US"], 0).to_element();
        assert_eq!(select.role, Role::ComboBox);
    }

    #[test]
    fn accordion_hides_body_when_collapsed() {
        let collapsed = Accordion::new("Info", false)
            .push(Text::new("Secret"))
            .to_element();
        assert_eq!(collapsed.children.len(), 1);
        let expanded = Accordion::new("Info", true)
            .push(Text::new("Secret"))
            .to_element();
        assert_eq!(expanded.children.len(), 3);
    }

    #[test]
    fn slider_without_action_prefix_keeps_plain_slider_role() {
        let plain = Slider::new("Gain", 0.3).to_element();
        assert_eq!(plain.role, Role::Slider);
        assert!(plain.children.is_empty());
    }

    #[test]
    fn border_role_follows_resolved_theme_tokens() {
        let mut engine = test_engine();
        let view = View::Element(
            Element::new(Role::Generic, "ThemedBox")
                .width(120.0)
                .height(60.0)
                .radii([6.0; 4])
                .border_role(1.0, ColorRole::Border),
        );
        let mounted = mount(&mut engine, None, &view).unwrap();
        let initial_color = engine.border(mounted.root).unwrap().color;

        let mut colors = [[0u8; 4]; forma_kernel::COLOR_ROLE_COUNT];
        colors[ColorRole::Border.index()] = [220, 40, 80, 255];
        let custom = forma_kernel::ResolvedTokenSet::from_colors(colors);
        assert_ne!(initial_color, [220, 40, 80, 255]);
        engine.set_resolved_tokens(custom);

        let graph = forma_kernel::ReactiveGraph::new();
        engine.tick(&graph, mounted.root).unwrap();
        assert_eq!(
            engine.border(mounted.root).unwrap().color,
            [220, 40, 80, 255]
        );
        let scene = engine.record_scene(mounted.root).unwrap();
        let has_themed_border = scene.items.iter().any(|item| {
            matches!(
                item,
                forma_kernel::SceneItem::RoundedRect {
                    border: Some(stroke),
                    ..
                } if stroke.color == [220, 40, 80, 255]
            )
        });
        assert!(
            has_themed_border,
            "rendered border must follow ColorRole::Border"
        );
    }

    #[test]
    fn controllable_distinguishes_uncontrolled_and_controlled_binding() {
        let graph = forma_kernel::ReactiveGraph::new();
        let cx = crate::context::ViewContext::new(graph);
        let sig = cx.signal(7usize).unwrap();

        let uncontrolled = Controllable::default_value(2usize);
        assert!(!uncontrolled.is_controlled());
        assert_eq!(uncontrolled.resolve_with(|| 99), 2);

        let controlled = Controllable::bound(sig.clone());
        assert!(controlled.is_controlled());
        assert_eq!(controlled.resolve_with(|| 99), 7);

        sig.set(11);
        assert_eq!(controlled.resolve_with(|| 99), 11);
    }

    #[test]
    fn icon_renders_vector_path_tinted_from_active_tokens() {
        let mut engine = test_engine();
        let view: View = Icon::new(IconId::Check)
            .size(16.0)
            .color_role(ColorRole::Accent)
            .into();
        let mounted = mount(&mut engine, None, &view).unwrap();

        let mut colors = [[0u8; 4]; forma_kernel::COLOR_ROLE_COUNT];
        colors[ColorRole::Accent.index()] = [32, 180, 96, 255];
        engine.set_resolved_tokens(forma_kernel::ResolvedTokenSet::from_colors(colors));

        let graph = forma_kernel::ReactiveGraph::new();
        engine.tick(&graph, mounted.root).unwrap();
        let scene = engine.record_scene(mounted.root).unwrap();
        assert!(
            scene.items.iter().any(|item| matches!(
                item,
                SceneItem::Path { rgba, .. } if *rgba == [32, 180, 96, 255]
            )),
            "expected SceneItem::Path tinted with overridden ColorRole::Accent, got {:?}",
            scene.items
        );
    }

    #[test]
    fn adapt_paint_hook_receives_live_resolved_tokens() {
        let initial_tokens = PaintTokens {
            tokens: ResolvedTokenSet::from_colors(
                [[37, 99, 235, 255]; forma_kernel::COLOR_ROLE_COUNT],
            ),
            radii: forma_design::CornerRadii::default(),
            shadows: forma_design::ShadowScale::standard([0, 0, 0, 32]),
            focus_style: forma_design::FocusStyle {
                kind: forma_design::FocusKind::Ring,
                width: 2,
                offset: 2,
                color: [37, 99, 235, 255],
            },
            type_scale: forma_design::TypeScale {
                display: 32,
                headline: 24,
                title: 20,
                body: 14,
                label: 13,
                caption: 12,
                mono: 13,
                line_height_pct: 140,
            },
            spacing: forma_design::SpacingScale {
                xs: 4,
                sm: 8,
                md: 12,
                lg: 20,
            },
            anatomy: forma_design::Anatomy {
                button_order: forma_design::ButtonOrder::PrimaryTrailing,
                primary_modifier: forma_design::PrimaryModifier::Ctrl,
                scroll_physics: forma_design::ScrollPhysics::Clamp,
            },
            material_tier: forma_design::MaterialTier::Solid,
            forced_high_contrast: false,
            min_hit_target_dp: 24.0,
        };
        let hook: PaintHook = Arc::new(|pt, rect, _state, out| {
            out.push(SceneItem::Rect {
                rect,
                rgba: pt.tokens.get(ColorRole::Accent),
                clip: None,
            });
        });
        let paint = adapt_paint_hook(hook, initial_tokens, ControlVisualState::rest());

        let mut colors = [[0u8; 4]; forma_kernel::COLOR_ROLE_COUNT];
        colors[ColorRole::Accent.index()] = [250, 90, 10, 255];
        let live_tokens = ResolvedTokenSet::from_colors(colors);
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 40.0,
            height: 20.0,
        };

        let items = match paint {
            CustomPaint::Dynamic(cb) => cb(rect, &live_tokens),
            CustomPaint::Static(_) => panic!("expected CustomPaint::Dynamic"),
        };
        assert_eq!(items.len(), 1);
        assert!(matches!(
            items[0],
            SceneItem::Rect { rgba, .. } if rgba == [250, 90, 10, 255]
        ));
    }

    #[test]
    fn merge_part_style_applies_delegate_then_style_then_modifier_and_keeps_role() {
        struct TestPartDelegate;
        impl ControlStyleDelegate for TestPartDelegate {
            fn paint_control(
                &self,
                _kind: ControlKind,
                _state: ControlVisualState,
                _tokens: &ResolvedTokenSet,
                _rect: Rect,
            ) -> Vec<SceneItem> {
                Vec::new()
            }

            fn suggested_size(&self, _kind: ControlKind) -> (f32, f32) {
                (100.0, 32.0)
            }

            fn focus_ring_spec(&self, tokens: &ResolvedTokenSet) -> forma_kernel::FocusRingSpec {
                forma_kernel::FocusRingSpec {
                    kind: forma_design::FocusKind::Ring,
                    width: 2.0,
                    offset: 2.0,
                    color: tokens.get(ColorRole::FocusRing),
                }
            }

            fn corner_radius(&self, _kind: ControlKind) -> f32 {
                6.0
            }
        }
        impl PartStyleDelegate for TestPartDelegate {
            fn resolve_part(
                &self,
                _control: ControlKind,
                part: PartId,
                _state: ControlVisualState,
                _tokens: &ResolvedTokenSet,
            ) -> Option<PartStyle> {
                (part == PartId::Popup).then_some(PartStyle {
                    fill: Some(ColorRole::Surface),
                    radius: Some(4.0),
                    ..PartStyle::default()
                })
            }
        }

        let tokens =
            ResolvedTokenSet::from_colors([[37, 99, 235, 255]; forma_kernel::COLOR_ROLE_COUNT]);
        let shadow = forma_design::ShadowLevel {
            blur: 12.0,
            spread: 2.0,
            offset_x: 0.0,
            offset_y: 4.0,
            color: [0, 0, 0, 48],
        };
        let base = Element::new(Role::ComboBox, "Country");
        let styled = merge_part_style(
            base.clone(),
            &TestPartDelegate,
            ControlKind::Button(forma_design::TriggerIntent::Secondary),
            PartId::Popup,
            ControlVisualState::rest(),
            &tokens,
            Some(&PartOverride::Style(PartStyle {
                fill: Some(ColorRole::Elevated),
                radius: Some(8.0),
                shadow: Some(shadow),
                ..PartStyle::default()
            })),
        );
        assert_eq!(styled.fill_role, Some(ColorRole::Elevated));
        assert_eq!(styled.corner_radii, Some([8.0; 4]));
        assert_eq!(styled.shadow_level, Some(shadow));
        assert_eq!(styled.role, Role::ComboBox);
        assert_eq!(styled.name, "Country");

        let mod_override = PartOverride::Modifier(
            Modifier::new()
                .corner_radius(forma_runtime::RadiusSpec::Explicit([14.0; 4]))
                .ax_role(Role::Generic)
                .ax_name(""),
        );
        let overridden = merge_part_style(
            base,
            &TestPartDelegate,
            ControlKind::Button(forma_design::TriggerIntent::Secondary),
            PartId::Popup,
            ControlVisualState::rest(),
            &tokens,
            Some(&mod_override),
        );
        assert_eq!(overridden.fill_role, Some(ColorRole::Surface));
        assert_eq!(overridden.corner_radii, Some([4.0; 4]));
        assert_eq!(overridden.role, Role::ComboBox);
        assert_eq!(overridden.name, "Country");
        assert!(overridden.modifier.ops.iter().any(|op| matches!(
            op,
            ModifierOp::CornerRadius(forma_runtime::RadiusSpec::Explicit(r))
                if *r == [14.0; 4]
        )));
        assert!(
            !overridden
                .modifier
                .ops
                .iter()
                .any(|op| matches!(op, ModifierOp::AxRole(_) | ModifierOp::AxName(_))),
            "PartOverride::Modifier must not clobber Role or clear non-empty AccessibleName"
        );
    }

    #[test]
    fn merge_part_style_modifier_shadow_clears_shadow_level_and_delegate_paints_live_tokens() {
        struct ShadowDelegate;
        impl ControlStyleDelegate for ShadowDelegate {
            fn paint_control(
                &self,
                _kind: ControlKind,
                _state: ControlVisualState,
                tokens: &ResolvedTokenSet,
                rect: Rect,
            ) -> Vec<SceneItem> {
                vec![SceneItem::Rect {
                    rect,
                    rgba: tokens.get(ColorRole::Accent),
                    clip: None,
                }]
            }

            fn suggested_size(&self, _kind: ControlKind) -> (f32, f32) {
                (100.0, 32.0)
            }

            fn focus_ring_spec(&self, tokens: &ResolvedTokenSet) -> forma_kernel::FocusRingSpec {
                forma_kernel::FocusRingSpec {
                    kind: forma_design::FocusKind::Ring,
                    width: 2.0,
                    offset: 2.0,
                    color: tokens.get(ColorRole::FocusRing),
                }
            }

            fn corner_radius(&self, _kind: ControlKind) -> f32 {
                6.0
            }
        }
        impl PartStyleDelegate for ShadowDelegate {
            fn resolve_part(
                &self,
                _control: ControlKind,
                _part: PartId,
                _state: ControlVisualState,
                _tokens: &ResolvedTokenSet,
            ) -> Option<PartStyle> {
                Some(PartStyle {
                    shadow: Some(forma_design::ShadowLevel {
                        blur: 10.0,
                        spread: 1.0,
                        offset_x: 0.0,
                        offset_y: 4.0,
                        color: [0, 0, 0, 40],
                    }),
                    ..PartStyle::default()
                })
            }
        }

        let tokens =
            ResolvedTokenSet::from_colors([[37, 99, 235, 255]; forma_kernel::COLOR_ROLE_COUNT]);
        let control = ControlKind::Button(forma_design::TriggerIntent::Secondary);
        let state = ControlVisualState::rest();
        let mod_shadow = forma_kernel::BoxShadowSpec {
            color: [10, 20, 30, 120],
            blur: 22.0,
            spread: 3.0,
            offset: (2.0, 8.0),
        };
        let base = Element::new(Role::ComboBox, "Country")
            .width(120.0)
            .height(36.0)
            .shadow(forma_kernel::BoxShadowSpec {
                color: [1, 2, 3, 4],
                blur: 1.0,
                spread: 0.0,
                offset: (0.0, 1.0),
            });
        let merged = merge_part_style(
            base.clone(),
            &ShadowDelegate,
            control,
            PartId::Popup,
            state,
            &tokens,
            Some(&PartOverride::Modifier(Modifier::new().shadow(mod_shadow))),
        );
        assert_eq!(merged.shadow_level, None);
        assert_eq!(merged.shadow, None);

        let mut engine = test_engine();
        let view = View::Element(merged);
        let mounted = mount(&mut engine, None, &view).unwrap();
        assert_eq!(engine.shadow(mounted.root), Some(mod_shadow));

        let delegated = merge_part_style(
            base,
            &ShadowDelegate,
            control,
            PartId::Trigger,
            state,
            &tokens,
            Some(&PartOverride::Delegate(Arc::new(ShadowDelegate))),
        );
        assert_eq!(delegated.control_kind, Some(control));
        assert_eq!(delegated.control_state, state);
        let mut colors = [[0u8; 4]; forma_kernel::COLOR_ROLE_COUNT];
        colors[ColorRole::Accent.index()] = [12, 200, 140, 255];
        let live_tokens = ResolvedTokenSet::from_colors(colors);
        let items = match delegated.custom_paint {
            Some(CustomPaint::Dynamic(cb)) => cb(
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 24.0,
                    height: 12.0,
                },
                &live_tokens,
            ),
            other => panic!("expected CustomPaint::Dynamic, got {other:?}"),
        };
        assert!(matches!(
            items.as_slice(),
            [SceneItem::Rect { rgba, .. }] if *rgba == [12, 200, 140, 255]
        ));
    }
}
