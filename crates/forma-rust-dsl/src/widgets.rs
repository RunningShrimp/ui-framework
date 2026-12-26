//! 真实交互组件库(`SPEC-03-R4`):与 `forma-design::state` 无头状态机及
//! `ControlStyleDelegate` 联动的现代控件集合。
//!
//! 涵盖:`Slider`、`SearchInput`、`Tabs`、`Select`、`TreeView`/`TreeNode`、
//! `SplitPane`、`ModalDialog`、`Popover`/`Tooltip`、`ColorPicker`、`CodeView`。

use std::collections::BTreeSet;

use forma_design::dlp::DefaultPack;
use forma_design::primitives::SurfaceRole;
use forma_design::{
    ControlKind, ControlStyleDelegate, ControlVisualState, DefaultStyleDelegate, SliderState,
    TabsState, tokens_to_resolved,
};
use forma_kernel::{BoxShadowSpec, ColorRole, FormaError, NodeId, Rect, Role, Stroke};
use forma_runtime::FrameEngine;

use crate::mount::{Mounted, mount_with_style, sync_semantics};
use crate::view::{Align, Button, Direction, EdgeInsets, Element, Justify, Text, View};

/// 数值滑杆(`Role::Slider`,绑定 [`SliderState`])。
#[derive(Clone, Debug)]
pub struct Slider {
    /// 列表键。
    pub key: Option<String>,
    /// 无障碍名。
    pub name: String,
    /// 归一化进度 `[0.0, 1.0]`。
    pub ratio: f32,
    /// 宽度(dp)。
    pub width: f32,
    /// 禁用态。
    pub disabled: bool,
    /// 微调步进按钮行动前缀(`Some(p)` 时渲染 `-`/`+` 触发 `"{p}:dec"` / `"{p}:inc"`)。
    pub action_prefix: Option<String>,
}

impl Slider {
    /// 新建滑杆(从 [`SliderState`] 初始化)。
    #[must_use]
    pub fn from_state(name: impl Into<String>, state: &SliderState) -> Self {
        Self {
            key: None,
            name: name.into(),
            ratio: state.ratio() as f32,
            width: 160.0,
            disabled: false,
            action_prefix: None,
        }
    }

    /// 新建滑杆(指定归一化比例)。
    #[must_use]
    pub fn new(name: impl Into<String>, ratio: f32) -> Self {
        Self {
            key: None,
            name: name.into(),
            ratio: ratio.clamp(0.0, 1.0),
            width: 160.0,
            disabled: false,
            action_prefix: None,
        }
    }

    /// 设置宽度。
    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// 设置禁用态。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 设置微调按钮行动前缀(渲染可点击 `-`/`+`,发射 `"{prefix}:dec"` / `"{prefix}:inc"`)。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }

    /// 展开为 `Role::Slider` 元素(设 `action_prefix` 时外包横排 `-` / 轨道 / `+` 控件)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let resolved = tokens_to_resolved(&tokens);
        let kind = ControlKind::Slider {
            ratio: self.ratio.clamp(0.0, 1.0),
        };
        let state = if self.disabled {
            ControlVisualState::disabled()
        } else {
            ControlVisualState::rest()
        };
        let delegate = DefaultStyleDelegate::default();
        let custom = delegate.paint_control(
            kind,
            state,
            &resolved,
            Rect {
                x: 0.0,
                y: 0.0,
                width: self.width,
                height: 24.0,
            },
        );
        let mut track = Element::new(Role::Slider, self.name.clone())
            .width(self.width)
            .height(24.0)
            .control_style(kind, state)
            .custom_paint(custom);
        if let Some(ref key) = self.key {
            track = track.key(key.clone());
        }
        if let Some(ref prefix) = self.action_prefix {
            let step_btn = |symbol: &str, label: String, suffix: &str| {
                Element::new(Role::Button, label)
                    .width(24.0)
                    .height(24.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .radii([6.0; 4])
                    .border(Stroke {
                        width: 1.0,
                        color: tokens.colors.border,
                    })
                    .fill_role(ColorRole::Surface)
                    .action(format!("{prefix}:{suffix}"))
                    .push(Text::caption(symbol).color_role(ColorRole::Text))
            };
            Element::row(6.0)
                .align(Align::Center)
                .push(step_btn("−", format!("Decrease {}", self.name), "dec"))
                .push(track)
                .push(step_btn("+", format!("Increase {}", self.name), "inc"))
        } else {
            track
        }
    }
}

impl From<Slider> for View {
    fn from(value: Slider) -> Self {
        View::Element(value.to_element())
    }
}

/// 搜索输入框(带边框与占位文本)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchInput {
    /// 无障碍名。
    pub name: String,
    /// 当前查询文本。
    pub query: String,
    /// 占位提示。
    pub placeholder: String,
}

impl SearchInput {
    /// 新搜索框。
    #[must_use]
    pub fn new(name: impl Into<String>, query: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            query: query.into(),
            placeholder: String::from("Search…"),
        }
    }

    /// 自定义占位文本。
    #[must_use]
    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = text.into();
        self
    }

    /// 展开为带边框和占位文本的 `Role::TextInput` 容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let display = if self.query.is_empty() {
            self.placeholder.clone()
        } else {
            self.query.clone()
        };
        let role = if self.query.is_empty() {
            ColorRole::TextMuted
        } else {
            ColorRole::Text
        };
        Element::new(Role::TextInput, self.name.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .padding(8.0)
            .width(220.0)
            .height(34.0)
            .radii([6.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .control_style(
                ControlKind::TextInput {
                    focused: false,
                    has_value: !self.query.is_empty(),
                },
                ControlVisualState::rest(),
            )
            .push(Text::new(display).color_role(role))
    }
}

impl From<SearchInput> for View {
    fn from(value: SearchInput) -> Self {
        View::Element(value.to_element())
    }
}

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

    /// 展开为横排页签条。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let resolved = tokens_to_resolved(&tokens);
        let delegate = DefaultStyleDelegate::default();
        let mut bar = Element::new(Role::Navigation, self.name.clone())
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
                    forma_kernel::AxStates::SELECTED
                } else {
                    forma_kernel::AxStates::default()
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

/// 下拉选择框(`Select` / `Dropdown`,含展开 Overlay 列表)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Select {
    /// 无障碍名。
    pub name: String,
    /// 可选项。
    pub options: Vec<String>,
    /// 当前选中下标。
    pub selected: usize,
    /// 是否展开下拉浮层。
    pub open: bool,
}

impl Select {
    /// 新建下拉框。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        options: impl IntoIterator<Item = impl Into<String>>,
        selected: usize,
    ) -> Self {
        Self {
            name: name.into(),
            options: options.into_iter().map(Into::into).collect(),
            selected,
            open: false,
        }
    }

    /// 设置展开态。
    #[must_use]
    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// 展开为触发按钮 + 可选浮层菜单。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let current = self.options.get(self.selected).cloned().unwrap_or_default();
        let mut root = Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Column)
            .with_gap(4.0)
            .push(
                Element::new(Role::Button, format!("{} {}", self.name, current))
                    .direction(Direction::Row)
                    .align(Align::Center)
                    .padding(8.0)
                    .width(200.0)
                    .height(34.0)
                    .radii([6.0; 4])
                    .border(Stroke {
                        width: 1.0,
                        color: tokens.colors.border,
                    })
                    .fill_role(ColorRole::Surface)
                    .push(Text::new(current).color_role(ColorRole::Text))
                    .push(Text::new("v").color_role(ColorRole::TextMuted)),
            );
        if self.open {
            let mut popup = Element::new(Role::List, format!("{} options", self.name))
                .direction(Direction::Column)
                .padding(4.0)
                .radii([8.0; 4])
                .border(Stroke {
                    width: 1.0,
                    color: tokens.colors.border,
                })
                .shadow(BoxShadowSpec {
                    color: [0, 0, 0, 40],
                    blur: 12.0,
                    spread: 0.0,
                    offset: (0.0, 4.0),
                })
                .surface(SurfaceRole::Transient);
            for (i, opt) in self.options.iter().enumerate() {
                let is_sel = i == self.selected;
                let mut item = Element::new(Role::ListItem, opt.clone())
                    .key(format!("opt-{i}"))
                    .padding(6.0)
                    .states(if is_sel {
                        forma_kernel::AxStates::SELECTED
                    } else {
                        forma_kernel::AxStates::default()
                    })
                    .push(Text::new(opt.clone()).color_role(if is_sel {
                        ColorRole::Accent
                    } else {
                        ColorRole::Text
                    }));
                if is_sel {
                    item = item.fill_role(ColorRole::Background);
                }
                popup = popup.push(item);
            }
            root = root.push(popup);
        }
        root
    }
}

impl From<Select> for View {
    fn from(value: Select) -> Self {
        View::Element(value.to_element())
    }
}

/// 树视图节点。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreeNode {
    /// 节点稳定 ID。
    pub id: String,
    /// 显示标签。
    pub label: String,
    /// 子节点。
    pub children: Vec<TreeNode>,
}

impl TreeNode {
    /// 构造树节点。
    #[must_use]
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            children: Vec::new(),
        }
    }

    /// 追加子节点。
    #[must_use]
    pub fn push(mut self, child: TreeNode) -> Self {
        self.children.push(child);
        self
    }
}

/// 层级树视图(`TreeView`:支持展开/折叠与选中高亮)。
#[derive(Clone, Debug)]
pub struct TreeView {
    /// 无障碍名。
    pub name: String,
    /// 根节点列表。
    pub roots: Vec<TreeNode>,
    /// 已展开节点 ID 集合。
    pub expanded: BTreeSet<String>,
    /// 当前选中节点 ID。
    pub selected: Option<String>,
    /// 节点选中行动前缀(`"{prefix}:{node_id}"`)。
    pub select_action_prefix: Option<String>,
    /// 节点展开/折叠指示器行动前缀(`"{prefix}:{node_id}"`)。
    pub toggle_action_prefix: Option<String>,
}

impl TreeView {
    /// 新树视图。
    #[must_use]
    pub fn new(name: impl Into<String>, roots: Vec<TreeNode>) -> Self {
        Self {
            name: name.into(),
            roots,
            expanded: BTreeSet::new(),
            selected: None,
            select_action_prefix: None,
            toggle_action_prefix: None,
        }
    }

    /// 设置节点选中行动前缀(发射 `"{prefix}:{node_id}"`)。
    #[must_use]
    pub fn select_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.select_action_prefix = Some(prefix.into());
        self
    }

    /// 设置展开/折叠指示器行动前缀(发射 `"{prefix}:{node_id}"`)。
    #[must_use]
    pub fn toggle_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.toggle_action_prefix = Some(prefix.into());
        self
    }

    /// 展开/折叠节点。
    pub fn toggle_expanded(&mut self, id: &str) {
        if !self.expanded.remove(id) {
            self.expanded.insert(id.to_owned());
        }
    }

    /// 展开为扁平缩进的 `Role::List` 元素。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut list = Element::new(Role::List, self.name.clone())
            .direction(Direction::Column)
            .with_gap(2.0);
        for node in &self.roots {
            self.emit_node(&mut list, node, 0);
        }
        list
    }

    fn emit_node(&self, list: &mut Element, node: &TreeNode, depth: usize) {
        let is_expanded = self.expanded.contains(&node.id);
        let is_selected = self.selected.as_deref() == Some(node.id.as_str());
        let has_children = !node.children.is_empty();
        let chevron = if !has_children {
            "  "
        } else if is_expanded {
            "v "
        } else {
            "> "
        };
        let indent = "  ".repeat(depth);
        let mut states = forma_kernel::AxStates::default();
        if is_selected {
            states = states.union(forma_kernel::AxStates::SELECTED);
        }
        if is_expanded {
            states = states.union(forma_kernel::AxStates::EXPANDED);
        }
        let label_color = if is_selected {
            ColorRole::Accent
        } else {
            ColorRole::Text
        };
        let mut row = Element::new(Role::ListItem, node.label.clone())
            .key(format!("tree-{}", node.id))
            .direction(Direction::Row)
            .align(Align::Center)
            .padding(4.0)
            .states(states);
        if let Some(ref toggle_prefix) = self.toggle_action_prefix
            && has_children
        {
            let toggle_btn = Element::new(Role::Button, format!("Toggle {}", node.label))
                .align(Align::Center)
                .justify(Justify::Center)
                .action(format!("{toggle_prefix}:{}", node.id))
                .push(Text::new(format!("{indent}{chevron}")).color_role(ColorRole::TextMuted));
            let mut label_el = Element::row(0.0)
                .align(Align::Center)
                .flex_grow(1.0)
                .push(Text::new(node.label.clone()).color_role(label_color));
            if let Some(ref select_prefix) = self.select_action_prefix {
                label_el = label_el.action(format!("{select_prefix}:{}", node.id));
            }
            row = row.push(toggle_btn).push(label_el);
        } else {
            row = row.push(
                Text::new(format!("{indent}{chevron}{}", node.label)).color_role(label_color),
            );
            if let Some(ref select_prefix) = self.select_action_prefix {
                row = row.action(format!("{select_prefix}:{}", node.id));
            }
        }
        if is_selected {
            row = row.fill_role(ColorRole::Background);
        }
        list.children.push(row.into());
        if is_expanded {
            for child in &node.children {
                self.emit_node(list, child, depth + 1);
            }
        }
    }
}

impl From<TreeView> for View {
    fn from(value: TreeView) -> Self {
        View::Element(value.to_element())
    }
}

/// 可调整宽度的分栏容器(`SplitPane`)。
#[derive(Clone, Debug)]
pub struct SplitPane {
    /// 无障碍名。
    pub name: String,
    /// 左侧宽度(dp)。
    pub split_px: f32,
    /// 左侧最小宽度。
    pub min_px: f32,
    /// 左侧最大宽度。
    pub max_px: f32,
    /// 左面板内容。
    pub leading: View,
    /// 右面板内容。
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
            leading: leading.into(),
            trailing: trailing.into(),
        }
    }

    /// 按约束调整分栏位置。
    pub fn set_split(&mut self, px: f32) {
        self.split_px = px.clamp(self.min_px, self.max_px);
    }

    /// 展开为「左栏 + 分隔条 + 右栏」横排容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let clamped = self.split_px.clamp(self.min_px, self.max_px);
        let divider = Element::new(Role::Generic, "SplitDivider")
            .width(2.0)
            .fill_role(ColorRole::Border);
        Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Row)
            .push(
                Element::new(Role::Generic, "")
                    .width(clamped)
                    .push(self.leading.clone()),
            )
            .push(divider)
            .push(self.trailing.clone())
    }
}

impl From<SplitPane> for View {
    fn from(value: SplitPane) -> Self {
        View::Element(value.to_element())
    }
}

/// 真实模态对话框(Overlay 层 + Scrim 遮罩 + 焦点陷阱 + Esc 恢复打开前焦点,`SPEC-03-AC8`)。
#[derive(Clone, Debug)]
pub struct ModalDialog {
    /// 无障碍名。
    pub name: String,
    /// 标题。
    pub title: String,
    /// 对话框内容。
    pub children: Vec<View>,
    /// 操作按钮(默认位于弹窗内部,参与 Tab 焦点陷阱循环)。
    pub actions: Vec<Button>,
}

impl ModalDialog {
    /// 新模态对话框。
    #[must_use]
    pub fn new(name: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
            children: Vec::new(),
            actions: Vec::new(),
        }
    }

    /// 追加内容子项。
    #[must_use]
    pub fn push(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }

    /// 追加操作按钮。
    #[must_use]
    pub fn action(mut self, button: Button) -> Self {
        self.actions.push(button);
        self
    }

    /// 展开为「全屏 Scrim 遮罩 + 居中抬升 Dialog 面板」。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let mut dialog = Element::new(Role::Dialog, self.name.clone())
            .direction(Direction::Column)
            .with_gap(12.0)
            .padding(20.0)
            .width(360.0)
            .radii([12.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .shadow(BoxShadowSpec {
                color: [0, 0, 0, 64],
                blur: 28.0,
                spread: 0.0,
                offset: (0.0, 12.0),
            })
            .surface(SurfaceRole::Elevated)
            .push(Text::title(self.title.clone()));
        for child in &self.children {
            dialog = dialog.push(child.clone());
        }
        if !self.actions.is_empty() {
            let mut bar = Element::row(8.0).justify(Justify::End);
            for btn in &self.actions {
                bar = bar.push(btn.clone());
            }
            dialog = dialog.push(bar);
        }
        Element::new(Role::Generic, format!("{} Scrim", self.name))
            .direction(Direction::Column)
            .align(Align::Center)
            .justify(Justify::Center)
            .surface(SurfaceRole::Scrim)
            .push(dialog)
    }

    /// 挂载模态对话框并立即激活焦点陷阱(打开前焦点会在 `Esc` 或 `close_modal` 时精确恢复)。
    pub fn open_on(
        &self,
        engine: &mut FrameEngine,
        parent: Option<NodeId>,
        style: Option<&dyn forma_design::StylePackage>,
    ) -> Result<Mounted, FormaError> {
        let view = View::Element(self.to_element());
        let mounted = match style {
            Some(pkg) => mount_with_style(engine, parent, &view, pkg)?,
            None => crate::mount::mount(engine, parent, &view)?,
        };
        sync_semantics(engine, &mounted.semantics)?;
        let dialog_root = mounted
            .semantics
            .iter()
            .find(|s| s.role == Role::Dialog)
            .map_or(mounted.root, |s| s.node);
        engine.push_focus_trap(dialog_root)?;
        Ok(mounted)
    }
}

impl From<ModalDialog> for View {
    fn from(value: ModalDialog) -> Self {
        View::Element(value.to_element())
    }
}

/// 锚定气泡提示(`Popover` / `Tooltip`,Transient 表面 + 描边 + 阴影)。
#[derive(Clone, Debug)]
pub struct Popover {
    /// 无障碍名。
    pub name: String,
    /// 提示文本。
    pub content: String,
}

impl Popover {
    /// 新建气泡提示。
    #[must_use]
    pub fn new(name: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            content: content.into(),
        }
    }

    /// 展开为浮层容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        Element::new(Role::Generic, self.name.clone())
            .padding(8.0)
            .radii([8.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .shadow(BoxShadowSpec {
                color: [0, 0, 0, 36],
                blur: 10.0,
                spread: 0.0,
                offset: (0.0, 4.0),
            })
            .surface(SurfaceRole::Transient)
            .push(Text::caption(self.content.clone()).color_role(ColorRole::Text))
    }
}

impl From<Popover> for View {
    fn from(value: Popover) -> Self {
        View::Element(value.to_element())
    }
}

/// 颜色选择器(色板预览块 + HEX 文本读数)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ColorPicker {
    /// 无障碍名。
    pub name: String,
    /// 当前选中颜色。
    pub selected: [u8; 4],
    /// 预设色板。
    pub palette: Vec<[u8; 4]>,
}

impl ColorPicker {
    /// 新建颜色选择器。
    #[must_use]
    pub fn new(name: impl Into<String>, selected: [u8; 4], palette: Vec<[u8; 4]>) -> Self {
        Self {
            name: name.into(),
            selected,
            palette,
        }
    }

    /// 展开为色块行 + HEX 文本。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let hex = format!(
            "#{:02X}{:02X}{:02X}",
            self.selected[0], self.selected[1], self.selected[2]
        );
        let mut swatches = Element::row(6.0);
        for (i, &rgba) in self.palette.iter().enumerate() {
            let active = rgba == self.selected;
            swatches = swatches.push(
                Element::new(Role::Button, format!("{} swatch {}", self.name, i + 1))
                    .width(24.0)
                    .height(24.0)
                    .radii([12.0; 4])
                    .fill(rgba)
                    .border(Stroke {
                        width: if active { 2.0 } else { 1.0 },
                        color: if active {
                            tokens.colors.focus_ring
                        } else {
                            tokens.colors.border
                        },
                    }),
            );
        }
        Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Column)
            .with_gap(6.0)
            .push(swatches)
            .push(Text::caption(hex).color_role(ColorRole::TextMuted))
    }
}

impl From<ColorPicker> for View {
    fn from(value: ColorPicker) -> Self {
        View::Element(value.to_element())
    }
}

/// 等宽代码/令牌视图(`CodeView`)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CodeView {
    /// 无障碍名。
    pub name: String,
    /// 代码文本。
    pub code: String,
}

impl CodeView {
    /// 新建代码视图。
    #[must_use]
    pub fn new(name: impl Into<String>, code: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            code: code.into(),
        }
    }

    /// 展开为带边框和抬升底色的代码容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let mut box_el = Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Column)
            .with_gap(2.0)
            .padding(10.0)
            .radii([6.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .surface(SurfaceRole::Elevated);
        for line in self.code.lines() {
            box_el = box_el.push(Text::caption(line.to_owned()).color_role(ColorRole::Text));
        }
        box_el
    }
}

impl From<CodeView> for View {
    fn from(value: CodeView) -> Self {
        View::Element(value.to_element())
    }
}

// ---------------------------------------------------------------------------
// Stage 6A: Modern Production Widgets
// ---------------------------------------------------------------------------

/// 徽章/标签/横幅的语义色调。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum BadgeTone {
    /// 中性色调。
    #[default]
    Neutral,
    /// 强调色调。
    Accent,
    /// 成功色调。
    Success,
    /// 警告色调。
    Warning,
    /// 危险/错误色调。
    Danger,
}

impl BadgeTone {
    /// 返回色调对应的 `(背景填充, 文本色, 语义填充角色, 语义文本角色)`。
    fn palette(self) -> ([u8; 4], [u8; 4], Option<ColorRole>, Option<ColorRole>) {
        let tokens = DefaultPack.tokens();
        match self {
            Self::Neutral => (
                tokens.colors.surface,
                tokens.colors.text_muted,
                Some(ColorRole::Surface),
                Some(ColorRole::TextMuted),
            ),
            Self::Accent => (
                tokens.colors.accent,
                tokens.colors.on_accent,
                Some(ColorRole::Accent),
                Some(ColorRole::OnAccent),
            ),
            Self::Success => ([22, 163, 74, 255], [255, 255, 255, 255], None, None),
            Self::Warning => ([217, 119, 6, 255], [255, 255, 255, 255], None, None),
            Self::Danger => (
                tokens.colors.danger,
                tokens.colors.on_accent,
                Some(ColorRole::Danger),
                Some(ColorRole::OnAccent),
            ),
        }
    }

    /// 返回色调对应的前导强调色。
    fn stripe_color(self) -> [u8; 4] {
        self.palette().0
    }
}

/// 紧凑状态徽章(`Badge`,胶囊外观 + 语义色调)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Badge {
    /// 文本内容(同时作为无障碍名)。
    pub label: String,
    /// 语义色调。
    pub tone: BadgeTone,
}

impl Badge {
    /// 新建徽章(默认 [`BadgeTone::Neutral`])。
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            tone: BadgeTone::Neutral,
        }
    }

    /// 设置语义色调。
    #[must_use]
    pub fn tone(mut self, tone: BadgeTone) -> Self {
        self.tone = tone;
        self
    }

    /// 展开为胶囊容器元素。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let (bg, fg, bg_role, fg_role) = self.tone.palette();
        let mut text = Text::caption(self.label.clone()).color(fg);
        if let Some(role) = fg_role {
            text = text.color_role(role);
        }
        let mut el = Element::new(Role::Generic, self.label.clone())
            .align(Align::Center)
            .justify(Justify::Center)
            .padding_xy(8.0, 2.0)
            .radii([999.0; 4])
            .fill(bg)
            .push(text);
        if let Some(role) = bg_role {
            el = el.fill_role(role);
        }
        if self.tone == BadgeTone::Neutral {
            el = el.border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            });
        }
        el
    }
}

impl From<Badge> for View {
    fn from(value: Badge) -> Self {
        View::Element(value.to_element())
    }
}

/// 可选胶囊标签(`Chip`: `Role::Button`,选中时带 `AxStates::SELECTED`)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Chip {
    /// 标签文本(同时作为无障碍名)。
    pub label: String,
    /// 是否选中。
    pub selected: bool,
    /// 语义色调。
    pub tone: BadgeTone,
    /// 可选点击行动名。
    pub action: Option<String>,
}

impl Chip {
    /// 新建标签(默认未选中、[`BadgeTone::Accent`])。
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            selected: false,
            tone: BadgeTone::Accent,
            action: None,
        }
    }

    /// 设置选中态。
    #[must_use]
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// 设置语义色调。
    #[must_use]
    pub fn tone(mut self, tone: BadgeTone) -> Self {
        self.tone = tone;
        self
    }

    /// 绑定点击行动名。
    #[must_use]
    pub fn action(mut self, action: impl Into<String>) -> Self {
        self.action = Some(action.into());
        self
    }

    /// 展开为 `Role::Button` 胶囊元素。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let (bg, fg, bg_role, fg_role) = if self.selected {
            self.tone.palette()
        } else {
            (
                tokens.colors.surface,
                tokens.colors.text,
                Some(ColorRole::Surface),
                Some(ColorRole::Text),
            )
        };
        let mut text = Text::caption(self.label.clone()).color(fg);
        if let Some(role) = fg_role {
            text = text.color_role(role);
        }
        let mut el = Element::new(Role::Button, self.label.clone())
            .align(Align::Center)
            .justify(Justify::Center)
            .padding_xy(10.0, 4.0)
            .radii([999.0; 4])
            .fill(bg)
            .border(Stroke {
                width: 1.0,
                color: if self.selected {
                    bg
                } else {
                    tokens.colors.border
                },
            })
            .states(if self.selected {
                forma_kernel::AxStates::SELECTED
            } else {
                forma_kernel::AxStates::default()
            })
            .push(text);
        if let Some(role) = bg_role {
            el = el.fill_role(role);
        }
        if let Some(ref action) = self.action {
            el = el.action(action.clone());
        }
        el
    }
}

impl From<Chip> for View {
    fn from(value: Chip) -> Self {
        View::Element(value.to_element())
    }
}

/// 语义分隔线(`1dp` 水平或垂直)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Divider {
    /// 是否垂直方向。
    pub vertical: bool,
    /// 字面颜色覆盖。
    pub color: Option<[u8; 4]>,
    /// 语义颜色角色覆盖。
    pub color_role: Option<ColorRole>,
}

impl Divider {
    /// 水平分隔线(`1dp` 高)。
    #[must_use]
    pub fn horizontal() -> Self {
        Self {
            vertical: false,
            color: None,
            color_role: Some(ColorRole::Border),
        }
    }

    /// 垂直分隔线(`1dp` 宽)。
    #[must_use]
    pub fn vertical() -> Self {
        Self {
            vertical: true,
            color: None,
            color_role: Some(ColorRole::Border),
        }
    }

    /// 设置字面分隔线颜色(清除角色绑定)。
    #[must_use]
    pub fn color(mut self, rgba: [u8; 4]) -> Self {
        self.color = Some(rgba);
        self.color_role = None;
        self
    }

    /// 设置分隔线语义颜色角色。
    #[must_use]
    pub fn color_role(mut self, role: ColorRole) -> Self {
        self.color_role = Some(role);
        self
    }

    /// 展开为 `1dp` 分隔元素。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut el = if self.vertical {
            Element::new(Role::Generic, "VerticalDivider").width(1.0)
        } else {
            Element::new(Role::Generic, "HorizontalDivider").height(1.0)
        };
        if let Some(rgba) = self.color {
            el = el.fill(rgba);
        }
        if let Some(role) = self.color_role {
            el = el.fill_role(role);
        }
        el
    }
}

impl From<Divider> for View {
    fn from(value: Divider) -> Self {
        View::Element(value.to_element())
    }
}

/// 现代卡片容器(`Card`: 圆角/描边/阴影/独立内边距/可选点击行动)。
#[derive(Clone, Debug)]
pub struct Card {
    /// 无障碍名。
    pub name: String,
    /// 四边内边距。
    pub padding_insets: EdgeInsets,
    /// 描边样式。
    pub border: Option<Stroke>,
    /// 是否使用强调色描边。
    pub accent_border: bool,
    /// 四角圆角。
    pub radii: [f32; 4],
    /// 可选阴影。
    pub shadow: Option<BoxShadowSpec>,
    /// 背景语义颜色角色。
    pub fill_role: ColorRole,
    /// 可选点击行动名。
    pub action: Option<String>,
    /// 子视图。
    pub children: Vec<View>,
}

impl Card {
    /// 新建卡片(默认 `Surface` 背景、`12dp` 圆角、`16dp` 内边距)。
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        let tokens = DefaultPack.tokens();
        Self {
            name: name.into(),
            padding_insets: EdgeInsets::all(16.0),
            border: Some(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            }),
            accent_border: false,
            radii: [12.0; 4],
            shadow: None,
            fill_role: ColorRole::Surface,
            action: None,
            children: Vec::new(),
        }
    }

    /// 设置四边独立内边距。
    #[must_use]
    pub fn padding_insets(mut self, insets: EdgeInsets) -> Self {
        self.padding_insets = insets;
        self
    }

    /// 设置描边。
    #[must_use]
    pub fn border(mut self, stroke: Stroke) -> Self {
        self.border = Some(stroke);
        self.accent_border = false;
        self
    }

    /// 切换强调色描边。
    #[must_use]
    pub fn accent_border(mut self, enabled: bool) -> Self {
        self.accent_border = enabled;
        self
    }

    /// 设置四角圆角。
    #[must_use]
    pub fn radii(mut self, radii: [f32; 4]) -> Self {
        self.radii = radii;
        self
    }

    /// 设置盒阴影。
    #[must_use]
    pub fn shadow(mut self, shadow: BoxShadowSpec) -> Self {
        self.shadow = Some(shadow);
        self
    }

    /// 设置背景语义颜色角色。
    #[must_use]
    pub fn fill_role(mut self, role: ColorRole) -> Self {
        self.fill_role = role;
        self
    }

    /// 追加子视图。
    #[must_use]
    pub fn push(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }

    /// 绑定点击行动名(同时将角色设为 `Role::Button` 以满足交互语义)。
    #[must_use]
    pub fn action(mut self, action: impl Into<String>) -> Self {
        self.action = Some(action.into());
        self
    }

    /// 展开为卡片容器元素。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let role = if self.action.is_some() {
            Role::Button
        } else {
            Role::Generic
        };
        let mut el = Element::new(role, self.name.clone())
            .direction(Direction::Column)
            .with_gap(8.0)
            .padding_insets(self.padding_insets)
            .radii(self.radii)
            .fill_role(self.fill_role);
        if self.accent_border {
            el = el.border(Stroke {
                width: 1.5,
                color: tokens.colors.accent,
            });
        } else if let Some(stroke) = self.border {
            el = el.border(stroke);
        }
        if let Some(shadow) = self.shadow {
            el = el.shadow(shadow);
        }
        if let Some(ref action) = self.action {
            el = el.action(action.clone());
        }
        for child in &self.children {
            el = el.push(child.clone());
        }
        el
    }
}

impl From<Card> for View {
    fn from(value: Card) -> Self {
        View::Element(value.to_element())
    }
}

/// 进度条(`ProgressBar`: 圆角轨道 + 填充条 + 可选百分比标签)。
///
/// 注: 内核 `forma_kernel::Role` 暂未包含 `ProgressBar`, 当前以 `Role::Generic`
/// 附带 `"{name}: {pct}%"` 非空无障碍名表达只读进度语义。
#[derive(Clone, Debug)]
pub struct ProgressBar {
    /// 无障碍名。
    pub name: String,
    /// 归一化进度 `[0.0, 1.0]`。
    pub ratio: f32,
    /// 轨道宽度(dp)。
    pub width: f32,
    /// 轨道高度(dp)。
    pub height: f32,
    /// 是否显示百分比文本。
    pub show_label: bool,
}

impl ProgressBar {
    /// 新建进度条(比例自动夹取到 `0.0..=1.0`)。
    #[must_use]
    pub fn new(name: impl Into<String>, ratio: f32) -> Self {
        Self {
            name: name.into(),
            ratio: ratio.clamp(0.0, 1.0),
            width: 200.0,
            height: 8.0,
            show_label: false,
        }
    }

    /// 设置轨道宽度(dp)。
    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = width.max(0.0);
        self
    }

    /// 设置轨道高度(dp)。
    #[must_use]
    pub fn height(mut self, height: f32) -> Self {
        self.height = height.max(1.0);
        self
    }

    /// 是否显示百分比文本标签。
    #[must_use]
    pub fn show_label(mut self, show: bool) -> Self {
        self.show_label = show;
        self
    }

    /// 展开为轨道容器 + 填充条(+ 可选百分比文本)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let clamped = self.ratio.clamp(0.0, 1.0);
        let pct = (clamped * 100.0).round() as u32;
        let fill_w = (self.width * clamped).round();
        let radius = self.height * 0.5;
        let track = Element::new(Role::Generic, format!("{}: {pct}%", self.name))
            .direction(Direction::Row)
            .width(self.width)
            .height(self.height)
            .radii([radius; 4])
            .fill_role(ColorRole::Border)
            .clip()
            .push(
                Element::new(Role::Generic, "")
                    .width(fill_w)
                    .height(self.height)
                    .radii([radius; 4])
                    .fill_role(ColorRole::Accent),
            );
        if self.show_label {
            Element::row(8.0)
                .align(Align::Center)
                .push(track)
                .push(Text::caption(format!("{pct}%")).color_role(ColorRole::TextMuted))
        } else {
            track
        }
    }
}

impl From<ProgressBar> for View {
    fn from(value: ProgressBar) -> Self {
        View::Element(value.to_element())
    }
}

/// 提示横幅(`AlertBanner`: 前导色条 + 标题/正文 + 可选关闭按钮)。
///
/// 注: 内核 `forma_kernel::Role` 暂未包含 `Alert`, 当前以 `Role::Generic`
/// 附带 `"{title}: {message}"` 非空无障碍名表达。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AlertBanner {
    /// 语义色调。
    pub tone: BadgeTone,
    /// 标题。
    pub title: String,
    /// 正文消息。
    pub message: String,
    /// 可选关闭按钮行动名。
    pub dismiss_action: Option<String>,
}

impl AlertBanner {
    /// 新建提示横幅。
    #[must_use]
    pub fn new(tone: BadgeTone, title: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            tone,
            title: title.into(),
            message: message.into(),
            dismiss_action: None,
        }
    }

    /// 设置关闭按钮行动名。
    #[must_use]
    pub fn dismiss_action(mut self, action: impl Into<String>) -> Self {
        self.dismiss_action = Some(action.into());
        self
    }

    /// 展开为带前导色条的横幅容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let stripe = Element::new(Role::Generic, "")
            .width(4.0)
            .fill(self.tone.stripe_color());
        let body = Element::column(2.0)
            .flex_grow(1.0)
            .padding_xy(10.0, 8.0)
            .push(Text::new(self.title.clone()).color_role(ColorRole::Text))
            .push(Text::caption(self.message.clone()).color_role(ColorRole::TextMuted));
        let mut root = Element::new(Role::Generic, format!("{}: {}", self.title, self.message))
            .direction(Direction::Row)
            .align(Align::Stretch)
            .radii([8.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .fill_role(ColorRole::Surface)
            .clip()
            .push(stripe)
            .push(body);
        if let Some(ref dismiss) = self.dismiss_action {
            let btn = Element::new(Role::Button, format!("Dismiss {}", self.title))
                .align(Align::Center)
                .justify(Justify::Center)
                .padding_xy(10.0, 4.0)
                .action(dismiss.clone())
                .push(Text::caption("×").color_role(ColorRole::TextMuted));
            root = root.push(btn);
        }
        root
    }
}

impl From<AlertBanner> for View {
    fn from(value: AlertBanner) -> Self {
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
        let mut group = Element::new(Role::Navigation, self.name.clone())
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
                    forma_kernel::AxStates::SELECTED
                } else {
                    forma_kernel::AxStates::default()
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

/// 数据表格(`DataTable`: 可排序表头、斑马纹、紧凑/舒适行高与可选行点击行动)。
///
/// 注: 内核 `forma_kernel::Role` 暂未包含 `Grid`, 当前以 `Role::List` / `Role::ListItem`
/// 搭配 `Role::Button` 表头表达语义。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DataTable {
    /// 无障碍名。
    pub name: String,
    /// 列标题。
    pub columns: Vec<String>,
    /// 行数据。
    pub rows: Vec<Vec<String>>,
    /// 排序列及方向 `(col_index, ascending)`。
    pub sort_col: Option<(usize, bool)>,
    /// 是否紧凑模式。
    pub compact: bool,
    /// 表头排序行动前缀(`"{prefix}:{col}"`)。
    pub sort_action_prefix: Option<String>,
    /// 行点击行动前缀(`"{prefix}:{row}"`)。
    pub row_action_prefix: Option<String>,
}

impl DataTable {
    /// 新建数据表格。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        columns: impl IntoIterator<Item = impl Into<String>>,
        rows: Vec<Vec<String>>,
    ) -> Self {
        Self {
            name: name.into(),
            columns: columns.into_iter().map(Into::into).collect(),
            rows,
            sort_col: None,
            compact: false,
            sort_action_prefix: None,
            row_action_prefix: None,
        }
    }

    /// 设置当前排序列及是否升序。
    #[must_use]
    pub fn sort_col(mut self, sort: Option<(usize, bool)>) -> Self {
        self.sort_col = sort;
        self
    }

    /// 切换紧凑行高模式。
    #[must_use]
    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    /// 设置表头排序行动前缀(各列表头发射 `"{prefix}:{col}"`)。
    #[must_use]
    pub fn sort_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.sort_action_prefix = Some(prefix.into());
        self
    }

    /// 设置行点击行动前缀(各行发射 `"{prefix}:{row}"`)。
    #[must_use]
    pub fn row_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.row_action_prefix = Some(prefix.into());
        self
    }

    /// 展开为 `Role::List` 表格容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let row_h = if self.compact { 28.0 } else { 36.0 };
        let cell_py = if self.compact { 4.0 } else { 8.0 };
        let mut table = Element::new(Role::List, self.name.clone())
            .direction(Direction::Column)
            .radii([8.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .fill_role(ColorRole::Background)
            .clip();

        // Header row
        let mut header = Element::row(0.0)
            .height(row_h)
            .align(Align::Center)
            .fill_role(ColorRole::Surface);
        for (col_idx, col_name) in self.columns.iter().enumerate() {
            let indicator = match self.sort_col {
                Some((idx, true)) if idx == col_idx => " ↑",
                Some((idx, false)) if idx == col_idx => " ↓",
                _ => "",
            };
            let mut h_cell = Element::new(Role::Button, format!("Sort {col_name}"))
                .key(format!("col-{col_idx}"))
                .direction(Direction::Row)
                .align(Align::Center)
                .width(0.0)
                .min_width(0.0)
                .flex_grow(1.0)
                .padding_xy(10.0, cell_py)
                .push(Text::caption(format!("{col_name}{indicator}")).color_role(ColorRole::Text));
            if let Some(ref prefix) = self.sort_action_prefix {
                h_cell = h_cell.action(format!("{prefix}:{col_idx}"));
            }
            header = header.push(h_cell);
        }
        table = table.push(header).push(Divider::horizontal());

        // Data rows with zebra striping
        for (row_idx, cells) in self.rows.iter().enumerate() {
            let row_label = cells.join(" ");
            let row_name = if row_label.is_empty() {
                format!("{} row {}", self.name, row_idx + 1)
            } else {
                row_label
            };
            let mut row = Element::new(Role::ListItem, row_name)
                .key(format!("row-{row_idx}"))
                .direction(Direction::Row)
                .align(Align::Center)
                .height(row_h)
                .fill_role(if row_idx % 2 == 1 {
                    ColorRole::Surface
                } else {
                    ColorRole::Background
                });
            if let Some(ref prefix) = self.row_action_prefix {
                row = row.action(format!("{prefix}:{row_idx}"));
            }
            for cell_text in cells {
                row = row.push(
                    Element::row(0.0)
                        .align(Align::Center)
                        .width(0.0)
                        .min_width(0.0)
                        .flex_grow(1.0)
                        .padding_xy(10.0, cell_py)
                        .push(Text::caption(cell_text.clone()).color_role(ColorRole::Text)),
                );
            }
            table = table.push(row);
        }
        table
    }
}

impl From<DataTable> for View {
    fn from(value: DataTable) -> Self {
        View::Element(value.to_element())
    }
}

/// 可折叠手风琴面板(`Accordion`: 标题行带 `v`/`>` 指示器,展开时显示内容)。
#[derive(Clone, Debug)]
pub struct Accordion {
    /// 标题(同时作为头部按钮无障碍名)。
    pub title: String,
    /// 是否展开。
    pub expanded: bool,
    /// 头部点击行动名。
    pub action: Option<String>,
    /// 展开态子视图。
    pub children: Vec<View>,
}

impl Accordion {
    /// 新建手风琴面板。
    #[must_use]
    pub fn new(title: impl Into<String>, expanded: bool) -> Self {
        Self {
            title: title.into(),
            expanded,
            action: None,
            children: Vec::new(),
        }
    }

    /// 绑定头部展开/折叠行动名。
    #[must_use]
    pub fn action(mut self, action: impl Into<String>) -> Self {
        self.action = Some(action.into());
        self
    }

    /// 追加内容子视图(仅在 `expanded == true` 时显示)。
    #[must_use]
    pub fn push(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }

    /// 展开为标题按钮 + 可选内容容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let chevron = if self.expanded { "v" } else { ">" };
        let mut header = Element::new(Role::Button, self.title.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(6.0)
            .padding_xy(12.0, 8.0)
            .fill_role(ColorRole::Surface)
            .states(if self.expanded {
                forma_kernel::AxStates::EXPANDED
            } else {
                forma_kernel::AxStates::default()
            })
            .push(Text::caption(chevron).color_role(ColorRole::TextMuted))
            .push(Text::new(self.title.clone()).color_role(ColorRole::Text));
        if let Some(ref action) = self.action {
            header = header.action(action.clone());
        }
        let mut root = Element::new(Role::Generic, format!("{} Accordion", self.title))
            .direction(Direction::Column)
            .radii([8.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .fill_role(ColorRole::Background)
            .clip()
            .push(header);
        if self.expanded {
            let mut body = Element::column(6.0).padding_insets(EdgeInsets::all(12.0));
            for child in &self.children {
                body = body.push(child.clone());
            }
            root = root.push(Divider::horizontal()).push(body);
        }
        root
    }
}

impl From<Accordion> for View {
    fn from(value: Accordion) -> Self {
        View::Element(value.to_element())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::mount::{mount, sync_semantics};
    use forma_layout::Size;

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
}
