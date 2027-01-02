//! 真实交互组件库(`SPEC-03-R4` / ADR-021 Tier 2 / `ADR-024`):15 模块核心控件目录。
//!
//! 微图表(`recipes/charts`)与 Markdown(`recipes/markdown`)已外提为可弹射配方;
//! 所有剩余公有符号均在本模块统一重导出。

use std::sync::Arc;

use forma_design::{
    BehaviorProbeMeta, ComponentMeta, IconId, IconRegistry, MenuState, OverlayState, PartMeta,
    PropKind, PropMeta, SlotMeta, TabsState, VirtualWindowState,
};
use forma_kernel::{ColorRole, NodeStateKey, Paint, Rect, Role, SceneItem};
use forma_runtime::{CustomPaint, Modifier};

use crate::context::Binding;
use crate::view::{Align, Element, Justify, View};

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
/// 虚拟化滚动列表已同步的变高数组缓存键(内容未变化时跳过重放 `FenwickHeights`)。
pub(crate) static VIRTUAL_LIST_HEIGHTS_KEY: NodeStateKey<Arc<[f32]>> =
    NodeStateKey::new("forma.widget.virtual_window.heights");
/// 虚拟化滚动列表钳制后的粘滞表头 Y 偏移键(`VirtualWindowState::sticky_header_y`)。
pub static VIRTUAL_STICKY_HEADER_Y_KEY: NodeStateKey<f32> =
    NodeStateKey::new("forma.widget.virtual_window.sticky_header_y");
/// 虚拟化滚动列表粘滞表头目标元数据键 `(header_height, header_node, divider_node)`。
pub(crate) static VIRTUAL_STICKY_HEADER_TARGET_KEY: NodeStateKey<(
    f32,
    Option<forma_kernel::NodeId>,
    Option<forma_kernel::NodeId>,
)> = NodeStateKey::new("forma.widget.virtual_window.sticky_header_target");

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

/// 生成单色矩形场景项(供 `SeekBar` 等内建控件复用)。
#[inline]
pub(crate) fn solid_rect(x: f32, y: f32, width: f32, height: f32, rgba: [u8; 4]) -> SceneItem {
    SceneItem::Rect {
        rect: Rect {
            x,
            y,
            width,
            height,
        },
        rgba,
        clip: None,
    }
}

/// 生成单色圆角矩形场景项(供 `SeekBar` 等内建控件复用)。
#[inline]
pub(crate) fn solid_rrect(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radii: [f32; 4],
    rgba: [u8; 4],
) -> SceneItem {
    SceneItem::RoundedRect {
        rect: Rect {
            x,
            y,
            width,
            height,
        },
        radii,
        fill: Paint::Solid(rgba),
        border: None,
        clip: None,
    }
}

/// 生成主题响应矢量图标的 [`CustomPaint::Dynamic`] 载荷。
#[must_use]
pub(crate) fn icon_paint(id: IconId, color_role: ColorRole) -> CustomPaint {
    CustomPaint::Dynamic(Arc::new(move |rect, _theme, tokens| {
        let rgba = tokens.get(color_role);
        IconRegistry::builtins()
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
            .custom_paint(icon_paint(self.id, self.color_role))
            .modifier(self.modifier.clone())
    }
}

impl_view_from!(Icon);

pub mod auto_form;
pub mod bars;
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
pub use data::{DataTable, TreeNode, TreeView};
pub use display::{
    Avatar, AvatarGroup, Badge, BadgeTone, Card, Chip, Divider, EmptyState, Skeleton, StatusDot,
    perf_hud,
};
pub use feedback::{AlertBanner, ProgressBar, ToastStack};
pub use forms::{Combobox, FormField, NumberInput, OtpInput};
pub use input::{
    FileUploadDropzone, FilterBar, Rating, SearchInput, SeekBar, ShortcutRecorder, Slider,
};
pub use layout::{
    Accordion, AdaptiveShell, ContainerQueryBox, FocusScope, ResponsiveGrid, SplitPane,
};
pub use log_viewer::{LogEntry, LogLevel, LogViewer};
pub use menus::{CommandItem, CommandPalette, MenuBar};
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
pub use text_code::{CodeView, InlineEditableText};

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
}
