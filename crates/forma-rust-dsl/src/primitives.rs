//! E5 组件层快捷件:M1 原语全集的可实例化形态 + CollectionView 虚拟化。
//!
//! 设计:`docs/design/PHASE-9-COMPONENTS-E5-M1.md`。展开式快捷件——每件
//! `to_element()` 后经 `impl From<T> for View` 在 `Element::push` 处展开,
//! 复用既有 Element/键控差量(M5)基础设施;不为新件加 View 变体。
//! `catalog` 对拍 `PrimitiveKind` 全部变体可实例化(K6),
//! `CollectionView` 按 scroll_offset/row_height 窗口化行(强制虚拟化回收)。

use crate::view::{Align, Button, Checkbox, Direction, Element, Input, Justify, Text, View};
use forma_design::dlp::DefaultPack;
use forma_design::primitives::{PrimitiveKind, SurfaceRole};
use forma_design::{
    ControlKind, ControlStyleDelegate, ControlVisualState, DefaultStyleDelegate, VisualState,
    tokens_to_resolved,
};
use forma_kernel::{AxStates, BoxShadowSpec, ColorRole, Rect, Role, Stroke};

/// 顶栏/标题 + 内容槽的顶级结构容器(`PrimitiveKind::AppScaffold`)。
#[derive(Clone, Debug)]
pub struct AppScaffold {
    /// 列表键。
    pub key: Option<String>,
    /// 无障碍名。
    pub name: String,
    /// 顶栏标题。
    pub title: String,
    /// 内容子项(调用方 push)。
    pub children: Vec<View>,
}

impl AppScaffold {
    /// 新脚手架(名字 + 顶栏标题)。
    #[must_use]
    pub fn new(name: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            key: None,
            name: name.into(),
            title: title.into(),
            children: Vec::new(),
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 追加内容子项。
    #[must_use]
    pub fn push(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }

    /// 展开为纵排容器元素。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut element = Element::new(Role::Generic, self.name.clone())
            .key_opt(self.key.clone())
            .direction(Direction::Column)
            .with_gap(8.0)
            .push(Text::title(self.title.clone()));
        for child in &self.children {
            element = element.push(child.clone());
        }
        element
    }
}

impl From<AppScaffold> for View {
    fn from(value: AppScaffold) -> Self {
        View::Element(value.to_element())
    }
}

/// 主从分栏拓扑容器(`PrimitiveKind::SplitNavigation`)。
#[derive(Clone, Debug)]
pub struct SplitNavigation {
    /// 列表键。
    pub key: Option<String>,
    /// 无障碍名。
    pub name: String,
    /// 主栏子项。
    pub primary: Vec<View>,
    /// 从栏(详情)子项。
    pub detail: Vec<View>,
}

impl SplitNavigation {
    /// 新分栏(名字)。
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            key: None,
            name: name.into(),
            primary: Vec::new(),
            detail: Vec::new(),
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 追加主栏子项。
    #[must_use]
    pub fn push_primary(mut self, child: impl Into<View>) -> Self {
        self.primary.push(child.into());
        self
    }

    /// 追加从栏子项。
    #[must_use]
    pub fn push_detail(mut self, child: impl Into<View>) -> Self {
        self.detail.push(child.into());
        self
    }

    /// 展开为「横排容器 + 主/从两个槽」。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut primary = Element::new(Role::Generic, format!("{} 主栏", self.name));
        for child in &self.primary {
            primary = primary.push(child.clone());
        }
        let mut detail = Element::new(Role::Generic, format!("{} 详情", self.name));
        for child in &self.detail {
            detail = detail.push(child.clone());
        }
        Element::new(Role::Generic, self.name.clone())
            .key_opt(self.key.clone())
            .direction(Direction::Row)
            .with_gap(8.0)
            .push(primary)
            .push(detail)
    }
}

impl From<SplitNavigation> for View {
    fn from(value: SplitNavigation) -> Self {
        View::Element(value.to_element())
    }
}
/// 一级目的地集合(`PrimitiveKind::DestinationSet`):Navigation 容器,
/// 子项为 Tab;超过 8 项静默截断(§3.2 的 8 项上界钳制；3 项下界由调用方保证)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DestinationSet {
    /// 列表键。
    pub key: Option<String>,
    /// 无障碍名。
    pub name: String,
    /// 目的地标签(最多取 8 个)。
    pub items: Vec<String>,
    /// 当前选中的目的地下标。
    pub selected: Option<usize>,
}

impl DestinationSet {
    /// 目的地项数上限。
    pub const MAX_ITEMS: usize = 8;

    /// 新目的地集合(名字 + 标签)。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        items: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            key: None,
            name: name.into(),
            items: items.into_iter().map(Into::into).collect(),
            selected: None,
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 设置选中下标。
    #[must_use]
    pub fn selected(mut self, index: usize) -> Self {
        self.selected = Some(index);
        self
    }

    /// 展开为 Navigation 容器(子项 Tab,含可见标签与选中指示器,超 8 截断)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let resolved = tokens_to_resolved(&tokens);
        let delegate = DefaultStyleDelegate::default();
        let mut element = Element::new(Role::Navigation, self.name.clone())
            .key_opt(self.key.clone())
            .direction(Direction::Column)
            .with_gap(4.0);
        for (index, item) in self.items.iter().take(Self::MAX_ITEMS).enumerate() {
            let is_selected = self.selected == Some(index);
            let states = if is_selected {
                AxStates::SELECTED
            } else {
                AxStates::default()
            };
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
                    width: 120.0,
                    height: 28.0,
                },
            );
            element = element.push(
                Element::new(Role::Tab, item.clone())
                    .key(format!("destination-{index}"))
                    .align(Align::Center)
                    .padding(6.0)
                    .height(28.0)
                    .states(states)
                    .control_style(kind, state)
                    .custom_paint(custom)
                    .push(Text::new(item.clone()).color_role(if is_selected {
                        ColorRole::Accent
                    } else {
                        ColorRole::Text
                    })),
            );
        }
        element
    }
}

impl From<DestinationSet> for View {
    fn from(value: DestinationSet) -> Self {
        View::Element(value.to_element())
    }
}

/// 顶层命令集容器(`PrimitiveKind::CommandSurface`)。
#[derive(Clone, Debug)]
pub struct CommandSurface {
    /// 列表键。
    pub key: Option<String>,
    /// 无障碍名。
    pub name: String,
    /// 命令子项。
    pub children: Vec<View>,
}

impl CommandSurface {
    /// 新命令面板(名字)。
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            key: None,
            name: name.into(),
            children: Vec::new(),
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 追加命令子项。
    #[must_use]
    pub fn push(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }

    /// 展开为 Navigation 纵排容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut element = Element::new(Role::Navigation, self.name.clone())
            .key_opt(self.key.clone())
            .direction(Direction::Column)
            .with_gap(4.0)
            .clip();
        for child in &self.children {
            element = element.push(child.clone());
        }
        element
    }
}

impl From<CommandSurface> for View {
    fn from(value: CommandSurface) -> Self {
        View::Element(value.to_element())
    }
}

/// 阻断式任务容器(`PrimitiveKind::ModalPresentation`):Dialog 角色,
/// 表面角色为抬升面(`SurfaceRole::Elevated`)。
#[derive(Clone, Debug)]
pub struct ModalPresentation {
    /// 列表键。
    pub key: Option<String>,
    /// 无障碍名。
    pub name: String,
    /// 标题。
    pub title: String,
    /// 内容子项。
    pub children: Vec<View>,
}

impl ModalPresentation {
    /// 新模态(名字 + 标题)。
    #[must_use]
    pub fn new(name: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            key: None,
            name: name.into(),
            title: title.into(),
            children: Vec::new(),
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 追加内容子项。
    #[must_use]
    pub fn push(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }

    /// 展开为 Dialog 纵排容器(抬升面 + 圆角 + 描边 + 阴影 + 标题)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let mut element = Element::new(Role::Dialog, self.name.clone())
            .key_opt(self.key.clone())
            .direction(Direction::Column)
            .with_gap(8.0)
            .padding(16.0)
            .radii([12.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .shadow(BoxShadowSpec {
                color: [0, 0, 0, 48],
                blur: 24.0,
                spread: 0.0,
                offset: (0.0, 12.0),
            })
            .surface(SurfaceRole::Elevated)
            .push(Text::title(self.title.clone()));
        for child in &self.children {
            element = element.push(child.clone());
        }
        element
    }
}

impl From<ModalPresentation> for View {
    fn from(value: ModalPresentation) -> Self {
        View::Element(value.to_element())
    }
}

/// 锚定浮层容器(`PrimitiveKind::AnchoredOverlay`):浮层表面 + 裁剪。
#[derive(Clone, Debug)]
pub struct AnchoredOverlay {
    /// 列表键。
    pub key: Option<String>,
    /// 无障碍名。
    pub name: String,
    /// 浮层内容子项。
    pub children: Vec<View>,
}

impl AnchoredOverlay {
    /// 新锚定浮层(名字)。
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            key: None,
            name: name.into(),
            children: Vec::new(),
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 追加浮层子项。
    #[must_use]
    pub fn push(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }

    /// 展开为浮层容器(Transient 面 + 裁剪)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut element = Element::new(Role::Generic, self.name.clone())
            .key_opt(self.key.clone())
            .direction(Direction::Column)
            .with_gap(4.0)
            .surface(SurfaceRole::Transient)
            .clip();
        for child in &self.children {
            element = element.push(child.clone());
        }
        element
    }
}

impl From<AnchoredOverlay> for View {
    fn from(value: AnchoredOverlay) -> Self {
        View::Element(value.to_element())
    }
}

/// 非阻断即时反馈(`PrimitiveKind::TransientFeedback`)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransientFeedback {
    /// 列表键。
    pub key: Option<String>,
    /// 无障碍名。
    pub name: String,
    /// 反馈文本。
    pub message: String,
}

impl TransientFeedback {
    /// 新反馈(名字 + 文本)。
    #[must_use]
    pub fn new(name: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            key: None,
            name: name.into(),
            message: message.into(),
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 展开为浮层面容器 + 文本。
    #[must_use]
    pub fn to_element(&self) -> Element {
        Element::new(Role::Generic, self.name.clone())
            .key_opt(self.key.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .padding(10.0)
            .surface(SurfaceRole::Transient)
            .push(Text::new(self.message.clone()))
    }
}

impl From<TransientFeedback> for View {
    fn from(value: TransientFeedback) -> Self {
        View::Element(value.to_element())
    }
}

/// 关联动作组容器(`PrimitiveKind::ActionBar`):横排,子项放动作按钮。
#[derive(Clone, Debug)]
pub struct ActionBar {
    /// 列表键。
    pub key: Option<String>,
    /// 无障碍名。
    pub name: String,
    /// 动作子项(调用方 push Button)。
    pub children: Vec<View>,
}

impl ActionBar {
    /// 新动作条(名字)。
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            key: None,
            name: name.into(),
            children: Vec::new(),
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 追加动作子项。
    #[must_use]
    pub fn push(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }

    /// 展开为横排容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut element = Element::new(Role::Generic, self.name.clone())
            .key_opt(self.key.clone())
            .direction(Direction::Row)
            .with_gap(8.0);
        for child in &self.children {
            element = element.push(child.clone());
        }
        element
    }
}

impl From<ActionBar> for View {
    fn from(value: ActionBar) -> Self {
        View::Element(value.to_element())
    }
}

/// 主动作 + 下拉扩展(`PrimitiveKind::SplitAction`)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SplitAction {
    /// 列表键。
    pub key: Option<String>,
    /// 无障碍名。
    pub name: String,
    /// 主动作标签。
    pub primary: String,
    /// 下拉动作标签。
    pub menu: String,
}

impl SplitAction {
    /// 下拉箭头前缀。
    pub const MENU_MARK: &str = "\u{25be} ";

    /// 新分割动作(名字 + 主动作 + 下拉动作)。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        primary: impl Into<String>,
        menu: impl Into<String>,
    ) -> Self {
        Self {
            key: None,
            name: name.into(),
            primary: primary.into(),
            menu: menu.into(),
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 展开为横排:主动作按钮 + 下拉按钮。
    #[must_use]
    pub fn to_element(&self) -> Element {
        Element::new(Role::Generic, self.name.clone())
            .key_opt(self.key.clone())
            .direction(Direction::Row)
            .with_gap(4.0)
            .push(Button::new(self.primary.clone()))
            .push(Button::new(format!("{}{}", Self::MENU_MARK, self.menu)))
    }
}

impl From<SplitAction> for View {
    fn from(value: SplitAction) -> Self {
        View::Element(value.to_element())
    }
}
/// 二态开关(`PrimitiveKind::SelectionControl` 的布尔形态):Switch 角色。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Toggle {
    /// 列表键。
    pub key: Option<String>,
    /// 标签(同时作为无障碍名)。
    pub label: String,
    /// 开启态。
    pub checked: bool,
    /// 禁用态。
    pub disabled: bool,
}

impl Toggle {
    /// 新开关(标签 + 初始态)。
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

    /// 设置开启态。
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

    /// 展开为「行容器 + 36×20 胶囊滑轨/圆滑块 + 标签」(Switch 角色)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let resolved = tokens_to_resolved(&tokens);
        let mut states = AxStates::default();
        if self.checked {
            states = states.union(AxStates::CHECKED);
        }
        if self.disabled {
            states = states.union(AxStates::DISABLED);
        }
        let kind = ControlKind::Switch {
            checked: self.checked,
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
        let delegate = DefaultStyleDelegate::default();
        let (mw, mh) = delegate.suggested_size(kind);
        let custom = delegate.paint_control(
            kind,
            state,
            &resolved,
            Rect {
                x: 0.0,
                y: 0.0,
                width: mw,
                height: mh,
            },
        );
        let track = Element::new(Role::Generic, "")
            .width(mw)
            .height(mh)
            .control_style(kind, state)
            .custom_paint(custom);
        Element::new(Role::Switch, self.label.clone())
            .key_opt(self.key.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(8.0)
            .height(24.0)
            .states(states)
            .push(track)
            .push(Text::new(self.label.clone()).color_role(if self.disabled {
                ColorRole::TextMuted
            } else {
                ColorRole::Text
            }))
    }
}

impl From<Toggle> for View {
    fn from(value: Toggle) -> Self {
        View::Element(value.to_element())
    }
}

/// 分段单选(`PrimitiveKind::SegmentedSelection`):横排段元,
/// 每段为 Radio 角色,选中段带 SELECTED 状态位。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SegmentedSelection {
    /// 列表键。
    pub key: Option<String>,
    /// 无障碍名。
    pub name: String,
    /// 段元标签。
    pub segments: Vec<String>,
    /// 选中段下标(展开时饱和钳制)。
    pub selected: usize,
}

impl SegmentedSelection {
    /// 新分段选择(名字 + 段元标签)。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        segments: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            key: None,
            name: name.into(),
            segments: segments.into_iter().map(Into::into).collect(),
            selected: 0,
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 设置选中段。
    #[must_use]
    pub fn selected(mut self, index: usize) -> Self {
        self.selected = index;
        self
    }

    /// 展开为横排分段容器(选中段带可见高亮指示器)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let resolved = tokens_to_resolved(&tokens);
        let delegate = DefaultStyleDelegate::default();
        let last = self.segments.len().saturating_sub(1);
        let selected = self.selected.min(last);
        let mut element = Element::new(Role::Generic, self.name.clone())
            .key_opt(self.key.clone())
            .direction(Direction::Row)
            .with_gap(4.0);
        for (index, segment) in self.segments.iter().enumerate() {
            let is_selected = index == selected;
            let states = if is_selected {
                AxStates::SELECTED
            } else {
                AxStates::default()
            };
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
                    width: 64.0,
                    height: 28.0,
                },
            );
            element = element.push(
                Element::new(Role::Radio, segment.clone())
                    .key(format!("segment-{index}"))
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .padding(6.0)
                    .height(28.0)
                    .states(states)
                    .control_style(kind, state)
                    .custom_paint(custom)
                    .push(Text::new(segment.clone()).color_role(if is_selected {
                        ColorRole::Accent
                    } else {
                        ColorRole::Text
                    })),
            );
        }
        element
    }
}

impl From<SegmentedSelection> for View {
    fn from(value: SegmentedSelection) -> Self {
        View::Element(value.to_element())
    }
}

/// 多行富文本输入(`PrimitiveKind::RichEditor`):TextInput 多行形态。
#[derive(Clone, Debug, PartialEq)]
pub struct RichEditor {
    /// 列表键。
    pub key: Option<String>,
    /// 无障碍名。
    pub name: String,
    /// 当前文本。
    pub value: String,
    /// 视口高度(px,默认 96)。
    pub height: f32,
}

impl RichEditor {
    /// 默认视口高度。
    pub const DEFAULT_HEIGHT: f32 = 96.0;

    /// 新富文本输入(名字 + 初始文本)。
    #[must_use]
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: None,
            name: name.into(),
            value: value.into(),
            height: Self::DEFAULT_HEIGHT,
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 设置视口高度。
    #[must_use]
    pub fn height(mut self, px: f32) -> Self {
        self.height = px;
        self
    }

    /// 展开为多行输入容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        Element::new(Role::TextInput, self.name.clone())
            .key_opt(self.key.clone())
            .direction(Direction::Column)
            .with_gap(4.0)
            .padding(8.0)
            .height(self.height)
            .clip()
            .push(Text::new(self.value.clone()).color(Input::TEXT))
    }
}

impl From<RichEditor> for View {
    fn from(value: RichEditor) -> Self {
        View::Element(value.to_element())
    }
}
/// 可选键构建器补丁(快捷件共享;键为 `None` 时不设键)。
trait KeyOpt {
    /// 按可选值设置列表键。
    fn key_opt(self, key: Option<String>) -> Self;
}

impl KeyOpt for Element {
    fn key_opt(mut self, key: Option<String>) -> Self {
        if let Some(key) = key {
            self = self.key(key);
        }
        self
    }
}

/// 虚拟化列表(`PrimitiveKind::CollectionView`)。
///
/// 行由闭包按需生成;`to_element()` 只实例化滚动窗口内的行(行高 + 视口 +
/// overscan),窗外用上下 spacer 占位保持滚动几何(core-engine「强制虚拟化
/// 回收」)。滚动 = 改 `scroll_offset` 后重展开,键控差量(`row-{index}`)
/// 负责回收旧窗口节点。
pub struct CollectionView {
    /// 列表键。
    pub key: Option<String>,
    /// 无障碍名。
    pub name: String,
    /// 总行数。
    pub total: usize,
    /// 视口高度(px)。
    pub viewport_height: f32,
    /// 行高(px)。
    pub row_height: f32,
    /// 滚动偏移(px;负值按 0 处理)。
    pub scroll_offset: f32,
    /// 视口外多渲染的行数(缓冲)。
    pub overscan: usize,
    /// 行构建闭包(下标 → 行视图)。
    pub row: RowBuilder,
}

/// 行构建闭包类型。
pub type RowBuilder = Box<dyn Fn(usize) -> View>;

impl CollectionView {
    /// 默认视口高度。
    pub const DEFAULT_HEIGHT: f32 = 320.0;
    /// 默认行高。
    pub const DEFAULT_ROW_HEIGHT: f32 = 40.0;
    /// 默认视口外缓冲行数。
    pub const DEFAULT_OVERSCAN: usize = 2;

    /// 新虚拟化列表(名字 + 总行数 + 行闭包)。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        total: usize,
        row: impl Fn(usize) -> View + 'static,
    ) -> Self {
        Self {
            key: None,
            name: name.into(),
            total,
            viewport_height: Self::DEFAULT_HEIGHT,
            row_height: Self::DEFAULT_ROW_HEIGHT,
            scroll_offset: 0.0,
            overscan: Self::DEFAULT_OVERSCAN,
            row: Box::new(row),
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 设置视口高度。
    #[must_use]
    pub fn height(mut self, px: f32) -> Self {
        self.viewport_height = px;
        self
    }

    /// 设置行高。
    #[must_use]
    pub fn row_height(mut self, px: f32) -> Self {
        self.row_height = px;
        self
    }

    /// 设置滚动偏移。
    #[must_use]
    pub fn scroll_offset(mut self, px: f32) -> Self {
        self.scroll_offset = px;
        self
    }

    /// 设置视口外缓冲行数。
    #[must_use]
    pub fn overscan(mut self, rows: usize) -> Self {
        self.overscan = rows;
        self
    }

    /// 当前实例化窗口 `(首行, 末行)`(左闭右开,钳制到 `[0, total]`)。
    #[must_use]
    pub fn window(&self) -> (usize, usize) {
        if self.total == 0 || self.row_height <= 0.0 {
            return (0, 0);
        }
        let first = (self.scroll_offset.max(0.0) / self.row_height).floor() as usize;
        let first = first.min(self.total);
        let visible = (self.viewport_height / self.row_height).ceil() as usize;
        let end = (first + visible + self.overscan).min(self.total);
        (first, end)
    }

    /// 展开为「List 容器 + 窗口内键控行 + 稳定键上下 spacer」。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let (first, end) = self.window();
        let mut element = Element::new(Role::List, self.name.clone())
            .key_opt(self.key.clone())
            .direction(Direction::Column)
            .height(self.viewport_height)
            .scroll_offset(self.scroll_offset.max(0.0))
            .clip();
        if first > 0 {
            element = element.push(spacer(first as f32 * self.row_height).key("__spacer_top"));
        }
        for index in first..end {
            element = element.push(
                Element::new(Role::ListItem, format!("{} 行 {}", self.name, index + 1))
                    .key(format!("row-{index}"))
                    .height(self.row_height)
                    .no_shrink()
                    .push((self.row)(index)),
            );
        }
        if end < self.total {
            element = element
                .push(spacer((self.total - end) as f32 * self.row_height).key("__spacer_bottom"));
        }
        element
    }
}

/// 手写 Debug:行闭包不可打印,只输出窗口参数。
impl std::fmt::Debug for CollectionView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CollectionView")
            .field("name", &self.name)
            .field("total", &self.total)
            .field("viewport_height", &self.viewport_height)
            .field("row_height", &self.row_height)
            .field("scroll_offset", &self.scroll_offset)
            .field("overscan", &self.overscan)
            .field("window", &self.window())
            .finish()
    }
}

impl From<CollectionView> for View {
    fn from(value: CollectionView) -> Self {
        View::Element(value.to_element())
    }
}

/// 窗外占位 spacer(无语义纯容器,禁压缩防 flex 挤扁行高)。
fn spacer(height: f32) -> Element {
    Element::new(Role::Generic, "").height(height).no_shrink()
}

/// `PrimitiveKind` 全部变体的示例实例化(K6「可实例化」对拍入口)。
/// 每个变体映射到本模块或 M8 既有快捷件;期望角色见 [`catalog_role`]。
#[must_use]
pub fn catalog(kind: PrimitiveKind) -> View {
    match kind {
        PrimitiveKind::AppScaffold => AppScaffold::new("脚手架", "标题").into(),
        PrimitiveKind::SplitNavigation => SplitNavigation::new("分栏导航").into(),
        PrimitiveKind::DestinationSet => {
            DestinationSet::new("目的地", ["首页", "发现", "我的"]).into()
        }
        PrimitiveKind::CommandSurface => CommandSurface::new("命令面板").into(),
        PrimitiveKind::ModalPresentation => ModalPresentation::new("对话框", "确认").into(),
        PrimitiveKind::AnchoredOverlay => AnchoredOverlay::new("锚定浮层").into(),
        PrimitiveKind::TransientFeedback => TransientFeedback::new("提示", "已保存").into(),
        PrimitiveKind::ActionTrigger => Button::new("动作").into(),
        PrimitiveKind::ActionBar => ActionBar::new("动作条").into(),
        PrimitiveKind::SplitAction => SplitAction::new("分割动作", "主要", "更多").into(),
        PrimitiveKind::SelectionControl(_) => Checkbox::new("选项").into(),
        PrimitiveKind::SegmentedSelection => {
            SegmentedSelection::new("分段", ["日", "周", "月"]).into()
        }
        PrimitiveKind::TextField => Input::new("文本", "").into(),
        PrimitiveKind::RichEditor => RichEditor::new("富文本", "").into(),
        PrimitiveKind::CollectionView => CollectionView::new("列表", 100, |index| {
            Text::new(format!("行 {index}")).into()
        })
        .into(),
        PrimitiveKind::Surface(role) => Element::new(Role::Generic, "表面").surface(role).into(),
    }
}

/// 目录项的期望 AX 角色(与 M1 详设的角色映射一致)。
#[must_use]
pub fn catalog_role(kind: PrimitiveKind) -> Role {
    match kind {
        PrimitiveKind::ActionTrigger => Role::Button,
        PrimitiveKind::TextField | PrimitiveKind::RichEditor => Role::TextInput,
        PrimitiveKind::SelectionControl(_) => Role::Checkbox,
        PrimitiveKind::ModalPresentation => Role::Dialog,
        PrimitiveKind::DestinationSet | PrimitiveKind::CommandSurface => Role::Navigation,
        PrimitiveKind::CollectionView => Role::List,
        _ => Role::Generic,
    }
}
#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::mount::{mount, update};
    use forma_kernel::NodeId;
    use forma_layout::Size;
    use forma_runtime::FrameEngine;

    fn engine() -> FrameEngine {
        FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        })
    }

    fn node_count(engine: &FrameEngine, node: NodeId) -> usize {
        let mut total = 1;
        if let Ok(children) = engine.tree().children(node) {
            for child in children {
                total += node_count(engine, child);
            }
        }
        total
    }

    fn make_list(offset: f32) -> View {
        collection(offset).into()
    }

    fn collection(offset: f32) -> CollectionView {
        CollectionView::new("长列表", 10_000, |index| {
            Text::new(format!("行 {index}")).into()
        })
        .height(320.0)
        .row_height(40.0)
        .scroll_offset(offset)
    }

    #[test]
    fn catalog_covers_every_primitive_kind() {
        for kind in PrimitiveKind::ALL {
            let view = catalog(kind);
            // 直配快捷件落在专属 View 变体(Button/Input/Checkbox),
            // 其余展开为容器元素——两种形态都算「可实例化」。
            match (&view, kind) {
                (View::Button(button), PrimitiveKind::ActionTrigger) => {
                    assert!(!button.label.is_empty());
                }
                (View::Input(input), PrimitiveKind::TextField) => {
                    assert!(!input.name.is_empty());
                }
                (View::Checkbox(checkbox), PrimitiveKind::SelectionControl(_)) => {
                    assert!(!checkbox.label.is_empty());
                }
                (View::Element(element), _) => {
                    assert_eq!(element.role, catalog_role(kind));
                    assert!(!element.name.is_empty());
                }
                _ => panic!("目录项形态与预期不符: {kind:?}"),
            }
        }
    }

    #[test]
    fn collection_view_windows_by_scroll() {
        assert_eq!(collection(0.0).window(), (0, 10));

        let element = collection(4000.0).to_element();
        assert_eq!(element.children.len(), 12);
        let View::Element(top_spacer) = &element.children[0] else {
            panic!("首子项应为顶部 spacer");
        };
        assert_eq!(top_spacer.height, Some(4000.0));
        let View::Element(first_row) = &element.children[1] else {
            panic!("第二子项应为窗口首行");
        };
        assert_eq!(first_row.key.as_deref(), Some("row-100"));
        assert_eq!(first_row.role, Role::ListItem);
    }

    #[test]
    fn collection_view_recycles_between_scrolls() {
        let mut engine = engine();
        let root = engine.create_node();
        let mut mounted = mount(&mut engine, Some(root), &make_list(0.0)).unwrap();
        let initial = node_count(&engine, root);
        update(&mut engine, &mut mounted, &make_list(4000.0)).unwrap();
        let scrolled = node_count(&engine, root);
        update(&mut engine, &mut mounted, &make_list(8000.0)).unwrap();
        let again = node_count(&engine, root);
        assert!(initial < 40, "虚拟化后节点数应有界: {initial}");
        assert_eq!(scrolled, again, "两次滚动后节点数应相等(回收)");
        assert!(scrolled < 40, "滚动窗口节点数应有界: {scrolled}");
    }

    /// `SPEC-02-AC2`:10,000 行 × 40dp 高 × 360×320 视口下,
    /// 在偏移 `0.0`、`20.0`(半行)、`396_000.0`(末尾)三处校验:
    /// 首末可见逻辑行 ID、每行精确高度 `40.0`、精确世界坐标 `y`、以及 spacer 与数据行绝不复用 `NodeId`。
    #[test]
    fn collection_view_10k_rows_geometry_exact() {
        use crate::{Mounted, sync_semantics};
        use forma_kernel::ReactiveGraph;
        use std::collections::BTreeMap;

        let mut engine = FrameEngine::new(Size {
            width: 360.0,
            height: 320.0,
        });
        let graph = ReactiveGraph::new();
        let make = |offset: f32| -> View {
            CollectionView::new("万行列表", 10_000, |index| {
                Text::new(format!("row-{index}")).into()
            })
            .height(320.0)
            .row_height(40.0)
            .scroll_offset(offset)
            .into()
        };

        let mut mounted = mount(&mut engine, None, &make(0.0)).unwrap();
        let mut seen_spacer_ids = std::collections::BTreeSet::new();
        let mut seen_row_ids = std::collections::BTreeSet::new();

        let check =
            |engine: &mut FrameEngine,
             mounted: &Mounted,
             offset: f32,
             expected_first_visible: usize,
             expected_last_visible: usize,
             seen_spacer_ids: &mut std::collections::BTreeSet<forma_kernel::NodeId>,
             seen_row_ids: &mut std::collections::BTreeSet<forma_kernel::NodeId>| {
                sync_semantics(engine, &mounted.semantics).unwrap();
                engine.tick(&graph, mounted.root).unwrap();
                assert!((engine.scroll_offset(mounted.root) - offset).abs() < 1e-4);

                let children = engine.tree().children(mounted.root).unwrap();
                let mut rows_by_idx = BTreeMap::new();
                for child in children {
                    let key = mounted.key_of_node(child).unwrap_or_default().to_owned();
                    if key == "__spacer_top" || key == "__spacer_bottom" {
                        assert!(
                            !seen_row_ids.contains(&child),
                            "spacer `{key}` must never reuse a data row NodeId"
                        );
                        seen_spacer_ids.insert(child);
                    } else {
                        assert!(
                            !seen_spacer_ids.contains(&child),
                            "data row `{key}` must never reuse a spacer NodeId"
                        );
                        seen_row_ids.insert(child);
                        let idx: usize = key
                            .strip_prefix("row-")
                            .expect("row key prefix")
                            .parse()
                            .expect("row index");
                        let world = engine.world_rect(child).expect("row world_rect");
                        assert!(
                            (world.height - 40.0).abs() < 0.01,
                            "row {idx} height must be exact 40.0 at offset {offset}, got {}",
                            world.height
                        );
                        let expected_y = idx as f32 * 40.0 - offset;
                        assert!(
                            (world.y - expected_y).abs() < 0.01,
                            "row {idx} world y at offset {offset}: expected {expected_y}, got {}",
                            world.y
                        );
                        rows_by_idx.insert(idx, world);
                    }
                }

                let visible: Vec<usize> = rows_by_idx
                    .iter()
                    .filter_map(|(&idx, r)| (r.y + r.height > 0.0 && r.y < 320.0).then_some(idx))
                    .collect();
                assert_eq!(
                    visible.first().copied(),
                    Some(expected_first_visible),
                    "first visible logical row mismatch at offset {offset}"
                );
                assert_eq!(
                    visible.last().copied(),
                    Some(expected_last_visible),
                    "last visible logical row mismatch at offset {offset}"
                );
            };

        // 偏移 0.0:可见行 0..=7,行 0 y=0.0, 行 7 y=280.0
        check(
            &mut engine,
            &mounted,
            0.0,
            0,
            7,
            &mut seen_spacer_ids,
            &mut seen_row_ids,
        );

        // 偏移 20.0(半行):可见行 0..=8,行 0 y=-20.0, 行 8 y=300.0
        update(&mut engine, &mut mounted, &make(20.0)).unwrap();
        check(
            &mut engine,
            &mounted,
            20.0,
            0,
            8,
            &mut seen_spacer_ids,
            &mut seen_row_ids,
        );

        // 偏移 396_000.0(近末尾):row-9900..=row-9907,行 9900 y=0.0, 行 9907 y=280.0
        update(&mut engine, &mut mounted, &make(396_000.0)).unwrap();
        check(
            &mut engine,
            &mounted,
            396_000.0,
            9900,
            9907,
            &mut seen_spacer_ids,
            &mut seen_row_ids,
        );
    }

    #[test]
    fn segmented_selection_marks_exactly_one_segment() {
        let element = SegmentedSelection::new("分段", ["日", "周", "月"])
            .selected(1)
            .to_element();
        let View::Element(first) = &element.children[0] else {
            panic!("首段应为 Radio 元素");
        };
        let View::Element(second) = &element.children[1] else {
            panic!("第二段应为 Radio 元素");
        };
        assert_eq!(first.role, Role::Radio);
        assert_eq!(first.states, AxStates::default());
        assert_eq!(second.states, AxStates::SELECTED);
    }

    #[test]
    fn toggle_uses_switch_role_and_pill_track_shape() {
        let element = Toggle::new("深色模式").checked(true).to_element();
        assert_eq!(element.role, Role::Switch);
        assert_eq!(element.states, AxStates::CHECKED);
        let View::Element(track) = &element.children[0] else {
            panic!("首子项应为滑轨元素");
        };
        assert_eq!((track.width, track.height), (Some(36.0), Some(20.0)));
        assert!(matches!(
            track.control_kind,
            Some(ControlKind::Switch { checked: true })
        ));
    }

    #[test]
    fn modal_and_overlay_declare_surface_roles() {
        let modal = ModalPresentation::new("对话框", "确认").to_element();
        assert_eq!(modal.role, Role::Dialog);
        assert_eq!(modal.surface, Some(SurfaceRole::Elevated));
        let overlay = AnchoredOverlay::new("锚定浮层").to_element();
        assert_eq!(overlay.surface, Some(SurfaceRole::Transient));
    }

    #[test]
    fn destination_set_truncates_beyond_eight_tabs() {
        let element = DestinationSet::new(
            "目的地",
            [
                "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12",
            ],
        )
        .selected(7)
        .to_element();
        assert_eq!(element.children.len(), DestinationSet::MAX_ITEMS);
        let View::Element(last) = &element.children[7] else {
            panic!("末位应为第 8 个 Tab");
        };
        assert_eq!(last.states, AxStates::SELECTED);
    }

    #[test]
    fn split_action_pairs_primary_and_menu_buttons() {
        let element = SplitAction::new("分享", "发送", "更多").to_element();
        assert_eq!(element.children.len(), 2);
        let View::Button(primary) = &element.children[0] else {
            panic!("首子项应为主动作按钮");
        };
        assert_eq!(primary.label, "发送");
        let View::Button(menu) = &element.children[1] else {
            panic!("次子项应为下拉按钮");
        };
        assert!(menu.label.starts_with(SplitAction::MENU_MARK));
    }
}
