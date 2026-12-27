//! 反馈类控件:`ProgressBar`、`AlertBanner`(ADR-021 升级为 `Role::ProgressBar` / `Role::Alert`)。

use forma_design::ToastQueueState;
use forma_design::dlp::DefaultPack;
use forma_kernel::{ColorRole, Role, Stroke};

use crate::view::{Align, Direction, Element, Justify, Text, View};
use crate::widgets::display::BadgeTone;

/// 进度条(`Role::ProgressBar`: 圆角轨道 + 填充条 + 可选百分比标签)。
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

    /// 展开为 `Role::ProgressBar` 轨道容器 + 填充条(+ 可选百分比文本)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let clamped = self.ratio.clamp(0.0, 1.0);
        let pct = (clamped * 100.0).round() as u32;
        let fill_w = (self.width * clamped).round();
        let radius = self.height * 0.5;
        let track = Element::new(Role::ProgressBar, format!("{}: {pct}%", self.name))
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

/// 提示横幅(`Role::Alert`: 前导语义色条 + 标题/正文 + 可选关闭按钮)。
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

    /// 展开为带前导色条的 `Role::Alert` 横幅容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let stripe = Element::new(Role::Generic, "")
            .width(4.0)
            .fill_role(self.tone.stripe_role());
        let body = Element::column(2.0)
            .flex_grow(1.0)
            .padding_xy(10.0, 8.0)
            .push(Text::new(self.title.clone()).color_role(ColorRole::Text))
            .push(Text::caption(self.message.clone()).color_role(ColorRole::TextMuted));
        let mut root = Element::new(Role::Alert, format!("{}: {}", self.title, self.message))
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

/// 瞬态通知堆栈(`Role::Status`,绑定 [`ToastQueueState`])。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToastStack {
    /// 无障碍名。
    pub name: String,
    /// 当前可见通知条目快照。
    pub entries: Vec<forma_design::ToastEntry>,
    /// 默认色调。
    pub tone: BadgeTone,
    /// 撤销按钮行动前缀(`"{prefix}:{id}"`)。
    pub undo_action_prefix: Option<String>,
    /// 关闭按钮行动前缀(`"{prefix}:{id}"`)。
    pub dismiss_action_prefix: Option<String>,
}

impl ToastStack {
    /// 从 [`ToastQueueState`] 构造通知堆栈。
    #[must_use]
    pub fn from_queue(name: impl Into<String>, queue: &ToastQueueState) -> Self {
        Self {
            name: name.into(),
            entries: queue.entries(),
            tone: BadgeTone::Info,
            undo_action_prefix: None,
            dismiss_action_prefix: None,
        }
    }

    /// 设置语义色调。
    #[must_use]
    pub fn tone(mut self, tone: BadgeTone) -> Self {
        self.tone = tone;
        self
    }

    /// 设置撤销按钮行动前缀。
    #[must_use]
    pub fn undo_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.undo_action_prefix = Some(prefix.into());
        self
    }

    /// 设置关闭按钮行动前缀。
    #[must_use]
    pub fn dismiss_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.dismiss_action_prefix = Some(prefix.into());
        self
    }

    /// 展开为 `Role::Status` 垂直堆栈。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let mut stack = Element::new(Role::Status, self.name.clone())
            .direction(Direction::Column)
            .with_gap(6.0);
        for entry in &self.entries {
            let stripe = Element::new(Role::Generic, "")
                .width(4.0)
                .fill_role(self.tone.stripe_role());
            let mut card = Element::new(Role::Alert, entry.message.clone())
                .key(format!("toast-{}", entry.id))
                .direction(Direction::Row)
                .align(Align::Center)
                .with_gap(8.0)
                .radii([8.0; 4])
                .border(Stroke {
                    width: 1.0,
                    color: tokens.colors.border,
                })
                .fill_role(ColorRole::Elevated)
                .clip()
                .push(stripe)
                .push(
                    Element::column(2.0)
                        .flex_grow(1.0)
                        .padding_xy(8.0, 6.0)
                        .push(Text::caption(entry.message.clone()).color_role(ColorRole::Text)),
                );
            if entry.has_undo
                && let Some(ref prefix) = self.undo_action_prefix
            {
                card = card.push(
                    Element::new(Role::Button, format!("Undo {}", entry.message))
                        .padding_xy(8.0, 4.0)
                        .action(format!("{prefix}:{}", entry.id))
                        .push(Text::caption("Undo").color_role(ColorRole::Accent)),
                );
            }
            if let Some(ref prefix) = self.dismiss_action_prefix {
                card = card.push(
                    Element::new(Role::Button, format!("Dismiss {}", entry.message))
                        .padding_xy(8.0, 4.0)
                        .action(format!("{prefix}:{}", entry.id))
                        .push(Text::caption("×").color_role(ColorRole::TextMuted)),
                );
            }
            stack = stack.push(card);
        }
        stack
    }
}

impl From<ToastStack> for View {
    fn from(value: ToastStack) -> Self {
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
    fn toast_stack_exposes_status_role_and_actions() {
        let mut queue = ToastQueueState::new(3);
        let id1 = queue.push("Saved draft", 3000, true);
        let id2 = queue.push("Synced", 2000, false);
        let view: View = ToastStack::from_queue("Notifications", &queue)
            .tone(BadgeTone::Success)
            .undo_action_prefix("toast_undo")
            .dismiss_action_prefix("toast_dismiss")
            .into();
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 300.0,
        });
        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        assert!(mounted.semantics.iter().any(|s| s.role == Role::Status));
        let names: Vec<&str> = mounted.actions.iter().map(|a| a.name.as_str()).collect();
        assert!(names.contains(&format!("toast_undo:{id1}").as_str()));
        assert!(names.contains(&format!("toast_dismiss:{id1}").as_str()));
        assert!(names.contains(&format!("toast_dismiss:{id2}").as_str()));
    }
}
