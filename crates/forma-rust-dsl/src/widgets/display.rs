//! 展示型基础控件:`BadgeTone`、`Badge`、`Chip`、`Divider`、`Card`。

use forma_design::dlp::DefaultPack;
use forma_design::tokens_to_resolved;
use forma_kernel::{AxStates, BoxShadowSpec, ColorRole, Role, Stroke};

use crate::view::{Align, Direction, EdgeInsets, Element, Justify, Text, View};

/// 徽章/标签/横幅的语义色调(ADR-021:全部映射至 `ColorRole`,零硬编码反馈 RGB)。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum BadgeTone {
    /// 中性色调。
    #[default]
    Neutral,
    /// 强调色调。
    Accent,
    /// 成功色调(`ColorRole::Success`)。
    Success,
    /// 警告色调(`ColorRole::Warning`)。
    Warning,
    /// 信息色调(`ColorRole::Info`,ADR-021)。
    Info,
    /// 危险/错误色调(`ColorRole::Danger`)。
    Danger,
}

impl BadgeTone {
    /// 返回色调对应的 `(背景填充, 文本色, 语义填充角色, 语义文本角色)`。
    pub(crate) fn palette(self) -> ([u8; 4], [u8; 4], ColorRole, ColorRole) {
        let resolved = tokens_to_resolved(&DefaultPack.tokens());
        let (bg_role, fg_role) = match self {
            Self::Neutral => (ColorRole::Surface, ColorRole::TextMuted),
            Self::Accent => (ColorRole::Accent, ColorRole::OnAccent),
            Self::Success => (ColorRole::Success, ColorRole::OnAccent),
            Self::Warning => (ColorRole::Warning, ColorRole::OnAccent),
            Self::Info => (ColorRole::Info, ColorRole::OnAccent),
            Self::Danger => (ColorRole::Danger, ColorRole::OnAccent),
        };
        (
            resolved.get(bg_role),
            resolved.get(fg_role),
            bg_role,
            fg_role,
        )
    }

    /// 返回色调对应的前导强调角色。
    pub(crate) fn stripe_role(self) -> ColorRole {
        self.palette().2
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
        let text = Text::caption(self.label.clone())
            .color(fg)
            .color_role(fg_role);
        let mut el = Element::new(Role::Generic, self.label.clone())
            .align(Align::Center)
            .justify(Justify::Center)
            .padding_xy(8.0, 2.0)
            .radii([999.0; 4])
            .fill(bg)
            .fill_role(bg_role)
            .push(text);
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
                ColorRole::Surface,
                ColorRole::Text,
            )
        };
        let text = Text::caption(self.label.clone())
            .color(fg)
            .color_role(fg_role);
        let mut el = Element::new(Role::Button, self.label.clone())
            .align(Align::Center)
            .justify(Justify::Center)
            .padding_xy(10.0, 4.0)
            .radii([999.0; 4])
            .fill(bg)
            .fill_role(bg_role)
            .border(Stroke {
                width: 1.0,
                color: if self.selected {
                    bg
                } else {
                    tokens.colors.border
                },
            })
            .states(if self.selected {
                AxStates::SELECTED
            } else {
                AxStates::default()
            })
            .push(text);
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

pub use super::display_extra::{
    Avatar, AvatarGroup, EmptyState, Skeleton, SkeletonShape, StatusDot,
};
