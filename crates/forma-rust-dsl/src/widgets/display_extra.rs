//! 占位、空态、状态点与头像展示控件(ADR-021 Wave 8B):
//! `SkeletonShape`、`Skeleton`、`EmptyState`、`StatusDot`、`Avatar`、`AvatarGroup`。

use forma_design::dlp::DefaultPack;
use forma_kernel::{ColorRole, Role, Stroke};

use crate::view::{Align, Button, Direction, Element, Justify, Text, View};
use crate::widgets::display::{Badge, BadgeTone};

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

    /// 快捷构建横条骨架占位。
    #[must_use]
    pub fn bar(width: f32, height: f32) -> Self {
        Self::new("Loading", SkeletonShape::Bar, width, height)
    }

    /// 快捷构建圆形骨架占位。
    #[must_use]
    pub fn circle(size: f32) -> Self {
        Self::new("Loading avatar", SkeletonShape::Circle, size, size)
    }

    /// 快捷构建卡片骨架占位。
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
    fn from(value: Skeleton) -> Self {
        View::Element(value.to_element())
    }
}

/// 空态提示块(`EmptyState`: 居中标题、说明文案与可选 CTA 按钮)。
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
        let tokens = DefaultPack.tokens();
        let mut box_el = Element::new(Role::Generic, self.title.clone())
            .direction(Direction::Column)
            .align(Align::Center)
            .justify(Justify::Center)
            .with_gap(8.0)
            .padding(20.0)
            .radii([12.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .fill_role(ColorRole::Surface)
            .push(Text::title(self.title.clone()).color_role(ColorRole::Text))
            .push(Text::caption(self.description.clone()).color_role(ColorRole::TextMuted));
        if let Some(ref btn) = self.cta {
            box_el = box_el.push(btn.clone());
        }
        box_el
    }
}

impl From<EmptyState> for View {
    fn from(value: EmptyState) -> Self {
        View::Element(value.to_element())
    }
}

/// 语义状态指示点(`StatusDot`: 颜色映射至 `BadgeTone` 对应的 `ColorRole` + 可选标签)。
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
        if let Some(ref text) = self.label {
            Element::new(Role::Status, name)
                .direction(Direction::Row)
                .align(Align::Center)
                .with_gap(6.0)
                .push(dot)
                .push(Text::caption(text.clone()).color_role(ColorRole::Text))
        } else {
            dot
        }
    }
}

impl From<StatusDot> for View {
    fn from(value: StatusDot) -> Self {
        View::Element(value.to_element())
    }
}

/// 圆形头像(`Avatar`: 首字母兜底 + 可选在线 `StatusDot`)。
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

    /// 附带状态圆点(如 `BadgeTone::Success` 表示在线)。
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
        if let Some(tone) = self.status {
            Element::row(2.0)
                .align(Align::End)
                .push(circle)
                .push(StatusDot::new(tone).size(8.0))
        } else {
            circle
        }
    }
}

impl From<Avatar> for View {
    fn from(value: Avatar) -> Self {
        View::Element(value.to_element())
    }
}

/// 头像组(`AvatarGroup`: 最多显示 `max_visible` 个头像,超出渲染 `+N` 徽章)。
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
    fn from(value: AvatarGroup) -> Self {
        View::Element(value.to_element())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::mount::{mount, sync_semantics};
    use forma_layout::Size;
    use forma_runtime::FrameEngine;

    #[test]
    fn skeleton_empty_status_and_avatars_mount_cleanly() {
        let group = AvatarGroup::new(
            "Team",
            vec![
                Avatar::new("Ada Lovelace").status(BadgeTone::Success),
                Avatar::new("Grace Hopper"),
                Avatar::new("Linus Torvalds"),
            ],
            2,
        );
        let view: View = Element::column(8.0)
            .push(Skeleton::bar(120.0, 12.0))
            .push(Skeleton::circle(32.0))
            .push(
                EmptyState::new("No rows", "Adjust filters")
                    .cta(Button::new("Reset").action("empty:reset")),
            )
            .push(StatusDot::new(BadgeTone::Warning).label("Degraded"))
            .push(group)
            .into();
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 400.0,
        });
        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        assert!(mounted.semantics.iter().any(|s| s.role == Role::Status));
        assert!(
            mounted
                .semantics
                .iter()
                .any(|s| s.role == Role::Image && s.name == "Ada Lovelace")
        );
        assert!(mounted.actions.iter().any(|a| a.name == "empty:reset"));
    }
}
