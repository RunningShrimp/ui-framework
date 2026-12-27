//! 展示型基础控件:`BadgeTone`、`Badge`、`Chip`、`Divider`、`Card`、
//! `SkeletonShape`、`Skeleton`、`EmptyState`、`StatusDot`、`Avatar`、`AvatarGroup`。
//!
//! 全部配色与描边均绑定实时 [`ColorRole`],随 Light/Dark/HighContrast 主题动态解析。

use std::collections::BTreeMap;

use forma_design::{ControlKind, PartId, TriggerIntent};
use forma_kernel::{AxStates, BoxShadowSpec, ColorRole, Role, Stroke};
use forma_runtime::{Modifier, ModifierOp};

use crate::view::{Align, Button, Direction, EdgeInsets, Element, Justify, Text, View};
use crate::widgets::{CompoundWidget, PartOverride, merge_default_part};

/// 徽章/标签/横幅的语义色调(映射至 [`ColorRole`],零硬编码反馈 RGB)。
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
    /// 信息色调。
    Info,
    /// 危险/错误色调。
    Danger,
}

impl BadgeTone {
    /// 返回色调对应的 `(背景角色, 文本角色)`。
    #[must_use]
    pub const fn color_roles(self) -> (ColorRole, ColorRole) {
        match self {
            Self::Neutral => (ColorRole::Surface, ColorRole::TextMuted),
            Self::Accent => (ColorRole::Accent, ColorRole::OnAccent),
            Self::Success => (ColorRole::Success, ColorRole::OnAccent),
            Self::Warning => (ColorRole::Warning, ColorRole::OnAccent),
            Self::Info => (ColorRole::Info, ColorRole::OnAccent),
            Self::Danger => (ColorRole::Danger, ColorRole::OnAccent),
        }
    }

    /// 返回色调对应的前导强调角色。
    #[must_use]
    pub const fn stripe_role(self) -> ColorRole {
        self.color_roles().0
    }
}

/// `Badge`、`Chip` 与 `Pagination` 计数共用胶囊原语。
pub(crate) fn pill(
    role: Role,
    label: impl Into<String>,
    px: f32,
    py: f32,
    bg: ColorRole,
    fg: ColorRole,
    border: Option<ColorRole>,
) -> Element {
    let text = label.into();
    let mut el = Element::new(role, text.clone())
        .align(Align::Center)
        .justify(Justify::Center)
        .padding_xy(px, py)
        .radii([999.0; 4])
        .fill_role(bg)
        .push(Text::caption(text).color_role(fg));
    if let Some(b) = border {
        el = el.border_role(1.0, b);
    }
    el
}

/// 紧凑状态徽章(胶囊外观 + 语义色调)。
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
        let (bg, fg) = self.tone.color_roles();
        let border = (self.tone == BadgeTone::Neutral).then_some(ColorRole::Border);
        pill(Role::Generic, self.label.clone(), 8.0, 2.0, bg, fg, border)
    }
}

impl From<Badge> for View {
    fn from(v: Badge) -> Self {
        View::Element(v.to_element())
    }
}

/// 可选胶囊标签(`Role::Button`,选中时带 `AxStates::SELECTED`)。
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
        let (bg, fg, border, states) = if self.selected {
            let (b, f) = self.tone.color_roles();
            (b, f, b, AxStates::SELECTED)
        } else {
            (
                ColorRole::Surface,
                ColorRole::Text,
                ColorRole::Border,
                AxStates::default(),
            )
        };
        let mut el = pill(
            Role::Button,
            self.label.clone(),
            10.0,
            4.0,
            bg,
            fg,
            Some(border),
        )
        .states(states);
        if let Some(ref action) = self.action {
            el = el.action(action.clone());
        }
        el
    }
}

impl From<Chip> for View {
    fn from(v: Chip) -> Self {
        View::Element(v.to_element())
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
    fn from(v: Divider) -> Self {
        View::Element(v.to_element())
    }
}

/// 现代复合卡片容器(支持 `CompoundWidget`、实时 `border_role` 与可选点击行动)。
#[derive(Clone, Debug)]
pub struct Card {
    /// 无障碍名。
    pub name: String,
    /// 四边内边距。
    pub padding_insets: EdgeInsets,
    /// 字面描边覆盖。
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
    parts: BTreeMap<PartId, PartOverride>,
    agent_action_id: Option<String>,
    extra_modifier: Modifier,
}

impl Card {
    /// 新建卡片(默认 `Surface` 背景、`Border` 描边、`12dp` 圆角、`16dp` 内边距)。
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            padding_insets: EdgeInsets::all(16.0),
            border: None,
            accent_border: false,
            radii: [12.0; 4],
            shadow: None,
            fill_role: ColorRole::Surface,
            action: None,
            children: Vec::new(),
            parts: BTreeMap::new(),
            agent_action_id: None,
            extra_modifier: Modifier::new(),
        }
    }

    /// 设置四边独立内边距。
    #[must_use]
    pub fn padding_insets(mut self, insets: EdgeInsets) -> Self {
        self.padding_insets = insets;
        self
    }

    /// 设置字面描边(禁用默认 `border_role`)。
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

    /// 绑定点击行动名(同时设为 `Role::Button`)。
    #[must_use]
    pub fn action(mut self, action: impl Into<String>) -> Self {
        self.action = Some(action.into());
        self
    }

    /// 展开为卡片容器元素。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let role = if self.action.is_some() {
            Role::Button
        } else {
            Role::Generic
        };
        let mut base = Element::new(role, self.name.clone())
            .direction(Direction::Column)
            .with_gap(8.0)
            .padding_insets(self.padding_insets)
            .radii(self.radii)
            .fill_role(self.fill_role);
        if self.accent_border {
            base = base.border_role(1.5, ColorRole::Accent);
        } else if let Some(stroke) = self.border {
            base = base.border(stroke);
        } else {
            base = base.border_role(1.0, ColorRole::Border);
        }
        if let Some(shadow) = self.shadow {
            base = base.shadow(shadow);
        }
        if let Some(ref action) = self.action {
            base = base.action(action.clone());
        }
        let mut el = merge_default_part(
            base,
            ControlKind::Button(TriggerIntent::Secondary),
            PartId::Root,
            forma_design::ControlVisualState::rest(),
            self.parts.get(&PartId::Root),
        );
        if let Some(ref id) = self.agent_action_id {
            el = el.modifier(Modifier {
                ops: vec![ModifierOp::AgentAction {
                    name: id.clone(),
                    description: self.name.clone(),
                    risk: forma_kernel::RiskTier::ReadOnly,
                }],
            });
        }
        el = el.modifier(self.extra_modifier.clone());
        for child in &self.children {
            el = el.push(child.clone());
        }
        el
    }
}

impl CompoundWidget for Card {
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

impl From<Card> for View {
    fn from(v: Card) -> Self {
        View::Element(v.to_element())
    }
}

/// 骨架屏形状预设。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum SkeletonShape {
    /// 圆角横条占位。
    #[default]
    Bar,
    /// 圆形头像占位。
    Circle,
    /// 卡片块占位。
    Card,
}

/// 骨架屏加载占位(`Role::Generic`,静音表面填充,非空无障碍名)。
#[derive(Clone, Debug, PartialEq)]
pub struct Skeleton {
    /// 无障碍名。
    pub name: String,
    /// 形状预设。
    pub shape: SkeletonShape,
    /// 宽度(dp)。
    pub width: f32,
    /// 高度(dp)。
    pub height: f32,
}

impl Skeleton {
    /// 新建骨架屏占位块。
    #[must_use]
    pub fn new(name: impl Into<String>, shape: SkeletonShape, width: f32, height: f32) -> Self {
        Self {
            name: name.into(),
            shape,
            width: width.max(4.0),
            height: height.max(4.0),
        }
    }

    /// 横条骨架占位。
    #[must_use]
    pub fn bar(width: f32, height: f32) -> Self {
        Self::new("Loading", SkeletonShape::Bar, width, height)
    }

    /// 圆形骨架占位。
    #[must_use]
    pub fn circle(size: f32) -> Self {
        Self::new("Loading avatar", SkeletonShape::Circle, size, size)
    }

    /// 卡片骨架占位。
    #[must_use]
    pub fn card(width: f32, height: f32) -> Self {
        Self::new("Loading card", SkeletonShape::Card, width, height)
    }

    /// 展开为静音表面占位元素。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let radius = match self.shape {
            SkeletonShape::Bar => self.height * 0.5,
            SkeletonShape::Circle => self.width.min(self.height) * 0.5,
            SkeletonShape::Card => 10.0,
        };
        Element::new(Role::Generic, self.name.clone())
            .width(self.width)
            .height(self.height)
            .radii([radius; 4])
            .fill_role(ColorRole::Border)
    }
}

impl From<Skeleton> for View {
    fn from(v: Skeleton) -> Self {
        View::Element(v.to_element())
    }
}

/// 空态提示块(居中标题、说明文案与可选 CTA 按钮)。
#[derive(Clone, Debug)]
pub struct EmptyState {
    /// 标题。
    pub title: String,
    /// 描述说明。
    pub description: String,
    /// 可选主操作按钮。
    pub cta: Option<Button>,
}

impl EmptyState {
    /// 新建空态提示块。
    #[must_use]
    pub fn new(title: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            description: description.into(),
            cta: None,
        }
    }

    /// 设置可选行动按钮。
    #[must_use]
    pub fn cta(mut self, button: Button) -> Self {
        self.cta = Some(button);
        self
    }

    /// 展开为居中空态容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut el = Element::new(Role::Generic, self.title.clone())
            .direction(Direction::Column)
            .align(Align::Center)
            .justify(Justify::Center)
            .with_gap(8.0)
            .padding(20.0)
            .radii([12.0; 4])
            .border_role(1.0, ColorRole::Border)
            .fill_role(ColorRole::Surface)
            .push(Text::title(self.title.clone()).color_role(ColorRole::Text))
            .push(Text::caption(self.description.clone()).color_role(ColorRole::TextMuted));
        if let Some(ref btn) = self.cta {
            el = el.push(btn.clone());
        }
        el
    }
}

impl From<EmptyState> for View {
    fn from(v: EmptyState) -> Self {
        View::Element(v.to_element())
    }
}

/// 语义状态指示点(颜色映射至 [`BadgeTone`] 对应的 [`ColorRole`] + 可选标签)。
#[derive(Clone, Debug, PartialEq)]
pub struct StatusDot {
    /// 语义色调。
    pub tone: BadgeTone,
    /// 可选标签文本。
    pub label: Option<String>,
    /// 圆点直径(dp)。
    pub size: f32,
}

impl StatusDot {
    /// 新建状态圆点。
    #[must_use]
    pub fn new(tone: BadgeTone) -> Self {
        Self {
            tone,
            label: None,
            size: 8.0,
        }
    }

    /// 附带状态标签。
    #[must_use]
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// 设置圆点直径(dp)。
    #[must_use]
    pub fn size(mut self, size: f32) -> Self {
        self.size = size.max(4.0);
        self
    }

    /// 展开为语义圆点(+ 可选标签)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let name = self
            .label
            .clone()
            .unwrap_or_else(|| format!("{:?} status", self.tone));
        let dot = Element::new(Role::Generic, name.clone())
            .width(self.size)
            .height(self.size)
            .radii([self.size * 0.5; 4])
            .fill_role(self.tone.stripe_role());
        match &self.label {
            Some(text) => Element::new(Role::Status, name)
                .direction(Direction::Row)
                .align(Align::Center)
                .with_gap(6.0)
                .push(dot)
                .push(Text::caption(text.clone()).color_role(ColorRole::Text)),
            None => dot,
        }
    }
}

impl From<StatusDot> for View {
    fn from(v: StatusDot) -> Self {
        View::Element(v.to_element())
    }
}

/// 圆形头像(首字母兜底 + 可选在线 [`StatusDot`])。
#[derive(Clone, Debug, PartialEq)]
pub struct Avatar {
    /// 用户/实体名称(同时作为无障碍名)。
    pub name: String,
    /// 显示的首字母缩写。
    pub initials: String,
    /// 直径(dp)。
    pub size: f32,
    /// 可选在线状态色调。
    pub status: Option<BadgeTone>,
}

impl Avatar {
    /// 新建头像(自动从名称推导 1–2 个大写首字母)。
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        let name = name.into();
        let initials: String = name
            .split_whitespace()
            .filter_map(|w| w.chars().next())
            .take(2)
            .flat_map(char::to_uppercase)
            .collect();
        let initials = if initials.is_empty() {
            String::from("?")
        } else {
            initials
        };
        Self {
            name,
            initials,
            size: 32.0,
            status: None,
        }
    }

    /// 显式指定缩写文本。
    #[must_use]
    pub fn initials(mut self, initials: impl Into<String>) -> Self {
        self.initials = initials.into();
        self
    }

    /// 设置头像直径(dp)。
    #[must_use]
    pub fn size(mut self, size: f32) -> Self {
        self.size = size.max(16.0);
        self
    }

    /// 附带状态圆点。
    #[must_use]
    pub fn status(mut self, tone: BadgeTone) -> Self {
        self.status = Some(tone);
        self
    }

    /// 展开为圆形头像(+ 可选状态点)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let circle = Element::new(Role::Image, self.name.clone())
            .width(self.size)
            .height(self.size)
            .align(Align::Center)
            .justify(Justify::Center)
            .radii([self.size * 0.5; 4])
            .fill_role(ColorRole::Accent)
            .push(Text::caption(self.initials.clone()).color_role(ColorRole::OnAccent));
        match self.status {
            Some(tone) => Element::row(2.0)
                .align(Align::End)
                .push(circle)
                .push(StatusDot::new(tone).size(8.0)),
            None => circle,
        }
    }
}

impl From<Avatar> for View {
    fn from(v: Avatar) -> Self {
        View::Element(v.to_element())
    }
}

/// 头像组(最多显示 `max_visible` 个头像,超出渲染 `+N` 徽章)。
#[derive(Clone, Debug, PartialEq)]
pub struct AvatarGroup {
    /// 无障碍名。
    pub name: String,
    /// 头像列表。
    pub avatars: Vec<Avatar>,
    /// 最大直显数量。
    pub max_visible: usize,
}

impl AvatarGroup {
    /// 新建头像组。
    #[must_use]
    pub fn new(name: impl Into<String>, avatars: Vec<Avatar>, max_visible: usize) -> Self {
        Self {
            name: name.into(),
            avatars,
            max_visible: max_visible.max(1),
        }
    }

    /// 展开为横向头像行 + 溢出 `+N` 徽章。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut row = Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(4.0);
        for avatar in self.avatars.iter().take(self.max_visible) {
            row = row.push(avatar.clone());
        }
        let overflow = self.avatars.len().saturating_sub(self.max_visible);
        if overflow > 0 {
            row = row.push(Badge::new(format!("+{overflow}")).tone(BadgeTone::Neutral));
        }
        row
    }
}

impl From<AvatarGroup> for View {
    fn from(v: AvatarGroup) -> Self {
        View::Element(v.to_element())
    }
}
