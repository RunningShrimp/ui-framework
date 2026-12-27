//! 反馈类控件:`ProgressBar`、`AlertBanner`、`ToastStack`。
//!
//! 关闭按钮统一使用 [`IconId::Close`] 矢量图标,`ToastStack` 接入 `OverlayKind::Toast`。

use forma_design::ToastQueueState;
use forma_kernel::{ColorRole, Role};
use forma_runtime::OverlayKind;

use crate::view::{Align, Direction, Element, Text, View};
use crate::widgets::close_icon_button;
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
                    .width((self.width * clamped).round())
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
    fn from(v: ProgressBar) -> Self {
        View::Element(v.to_element())
    }
}

/// 提示横幅(`Role::Alert`: 前导语义色条 + 标题/正文 + 可选 `IconId::Close` 关闭按钮)。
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
        let mut root = Element::new(Role::Alert, format!("{}: {}", self.title, self.message))
            .direction(Direction::Row)
            .align(Align::Stretch)
            .radii([8.0; 4])
            .border_role(1.0, ColorRole::Border)
            .fill_role(ColorRole::Surface)
            .clip()
            .push(
                Element::new(Role::Generic, "")
                    .width(4.0)
                    .fill_role(self.tone.stripe_role()),
            )
            .push(
                Element::column(2.0)
                    .flex_grow(1.0)
                    .padding_xy(10.0, 8.0)
                    .push(Text::new(self.title.clone()).color_role(ColorRole::Text))
                    .push(Text::caption(self.message.clone()).color_role(ColorRole::TextMuted)),
            );
        if self.dismiss_action.is_some() {
            root = root.push(close_icon_button(
                format!("Dismiss {}", self.title),
                self.dismiss_action.as_deref(),
            ));
        }
        root
    }
}

impl From<AlertBanner> for View {
    fn from(v: AlertBanner) -> Self {
        View::Element(v.to_element())
    }
}

/// 瞬态通知堆栈(`Role::Status`, `OverlayKind::Toast` Portal, 绑定 [`ToastQueueState`])。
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

    /// 展开为 `Role::Status` 垂直堆栈(`OverlayKind::Toast` Portal)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut stack = Element::new(Role::Status, self.name.clone())
            .direction(Direction::Column)
            .with_gap(6.0)
            .overlay(OverlayKind::Toast, false, false);
        for entry in &self.entries {
            let mut card = Element::new(Role::Alert, entry.message.clone())
                .key(format!("toast-{}", entry.id))
                .direction(Direction::Row)
                .align(Align::Center)
                .with_gap(8.0)
                .radii([8.0; 4])
                .border_role(1.0, ColorRole::Border)
                .fill_role(ColorRole::Elevated)
                .clip()
                .push(
                    Element::new(Role::Generic, "")
                        .width(4.0)
                        .fill_role(self.tone.stripe_role()),
                )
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
                let act = format!("{prefix}:{}", entry.id);
                card = card.push(close_icon_button(
                    format!("Dismiss {}", entry.message),
                    Some(&act),
                ));
            }
            stack = stack.push(card);
        }
        stack
    }
}

impl From<ToastStack> for View {
    fn from(v: ToastStack) -> Self {
        View::Element(v.to_element())
    }
}
