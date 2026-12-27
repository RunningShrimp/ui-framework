//! 扩展交互输入控件(ADR-021 Wave 8B):
//! `Rating`、`FilterBar`、`TagInput`、`FileUploadDropzone`、`ShortcutRecorder`。

use forma_design::dlp::DefaultPack;
use forma_design::tokens_to_resolved;
use forma_kernel::{AxStates, ColorRole, Path, Role, SceneItem, Stroke};

use crate::view::{Align, Button, Direction, Element, Justify, Text, View};
use crate::widgets::display::{Badge, BadgeTone, Chip};

/// 星级评分控件(`Rating`: N 颗星可点击按钮 `"{prefix}:{1..=max}"`)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Rating {
    /// 无障碍名。
    pub name: String,
    /// 当前分值(`0..=max`)。
    pub value: usize,
    /// 总星数(默认 5)。
    pub max: usize,
    /// 可选点击行动前缀。
    pub action_prefix: Option<String>,
}

impl Rating {
    /// 新建星级评分控件。
    #[must_use]
    pub fn new(name: impl Into<String>, value: usize, max: usize) -> Self {
        let max = max.max(1);
        Self {
            name: name.into(),
            value: value.min(max),
            max,
            action_prefix: None,
        }
    }

    /// 设置点击星级行动前缀(`"{prefix}:{1..=max}"`)。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }

    /// 展开为横排星级按钮组。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut row = Element::new(
            Role::Generic,
            format!("{}: {}/{}", self.name, self.value, self.max),
        )
        .direction(Direction::Row)
        .align(Align::Center)
        .with_gap(4.0);
        let resolved = tokens_to_resolved(&DefaultPack.tokens());
        let active_rgba = resolved.get(ColorRole::Warning);
        let muted = resolved.get(ColorRole::TextMuted);
        let inactive_rgba = [muted[0], muted[1], muted[2], 76];
        for star in 1..=self.max {
            let active = star <= self.value;
            let icon = Element::new(Role::Generic, "")
                .width(18.0)
                .height(18.0)
                .custom_paint(vec![SceneItem::Path {
                    path: star_polygon(18.0),
                    rgba: if active { active_rgba } else { inactive_rgba },
                    clip: None,
                }]);
            let mut btn = Element::new(Role::Button, format!("{} {} stars", self.name, star))
                .key(format!("star-{star}"))
                .width(24.0)
                .height(24.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .states(if star == self.value {
                    AxStates::SELECTED
                } else {
                    AxStates::default()
                })
                .push(icon);
            if let Some(ref prefix) = self.action_prefix {
                btn = btn.action(format!("{prefix}:{star}"));
            }
            row = row.push(btn);
        }
        row
    }
}

impl From<Rating> for View {
    fn from(value: Rating) -> Self {
        View::Element(value.to_element())
    }
}

/// 生成居中对齐的五角星闭合多边形(避免缺失字形豆腐块)。
fn star_polygon(size: f32) -> Path {
    let cx = size * 0.5;
    let cy = size * 0.5;
    let outer_r = size * 0.45;
    let inner_r = outer_r * 0.42;
    let mut path = Path::new();
    for i in 0..10 {
        let angle = -core::f32::consts::FRAC_PI_2 + (i as f32) * core::f32::consts::PI / 5.0;
        let r = if i % 2 == 0 { outer_r } else { inner_r };
        let x = cx + angle.cos() * r;
        let y = cy + angle.sin() * r;
        if i == 0 {
            path.move_to(x, y);
        } else {
            path.line_to(x, y);
        }
    }
    path.close();
    path
}

/// 可移除标签筛选条(`FilterBar` / `TagInput`: `Chip` 行 + 搜索/添加提示 + 动作)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FilterBar {
    /// 无障碍名。
    pub name: String,
    /// 当前激活标签列表。
    pub tags: Vec<String>,
    /// 搜索/添加输入框占位文案。
    pub placeholder: String,
    /// 移除标签行动前缀(`"{prefix}:{idx}"`)。
    pub remove_action_prefix: Option<String>,
    /// 可选添加标签行动名。
    pub add_action: Option<String>,
}

/// 标签输入条别名(语义与 [`FilterBar`] 共享)。
pub type TagInput = FilterBar;

impl FilterBar {
    /// 新建筛选/标签条。
    #[must_use]
    pub fn new(name: impl Into<String>, tags: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            name: name.into(),
            tags: tags.into_iter().map(Into::into).collect(),
            placeholder: String::from("Add filter…"),
            remove_action_prefix: None,
            add_action: None,
        }
    }

    /// 设置输入占位提示。
    #[must_use]
    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = text.into();
        self
    }

    /// 设置标签移除行动前缀。
    #[must_use]
    pub fn remove_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.remove_action_prefix = Some(prefix.into());
        self
    }

    /// 设置添加按钮行动名。
    #[must_use]
    pub fn add_action(mut self, action: impl Into<String>) -> Self {
        self.add_action = Some(action.into());
        self
    }

    /// 展开为可换行的筛选标签行。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let mut bar = Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Row)
            .flex_wrap(true)
            .align(Align::Center)
            .with_gap(6.0)
            .padding(6.0)
            .radii([8.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .fill_role(ColorRole::Surface);
        for (idx, tag) in self.tags.iter().enumerate() {
            let mut chip = Chip::new(format!("{tag} ×"))
                .selected(true)
                .tone(BadgeTone::Info);
            if let Some(ref prefix) = self.remove_action_prefix {
                chip = chip.action(format!("{prefix}:{idx}"));
            }
            bar = bar.push(chip);
        }
        let mut add_slot = Element::new(Role::Button, format!("Add to {}", self.name))
            .padding_xy(8.0, 4.0)
            .radii([6.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .fill_role(ColorRole::Background)
            .push(
                Text::caption(format!("+ {}", self.placeholder)).color_role(ColorRole::TextMuted),
            );
        if let Some(ref action) = self.add_action {
            add_slot = add_slot.action(action.clone());
        }
        bar.push(add_slot)
    }
}

impl From<FilterBar> for View {
    fn from(value: FilterBar) -> Self {
        View::Element(value.to_element())
    }
}

/// 文件上传拖放区(`FileUploadDropzone`: 边框拖放卡 + 上传 CTA + 已选文件摘要)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileUploadDropzone {
    /// 无障碍名。
    pub name: String,
    /// 提示文案。
    pub hint: String,
    /// 上传 CTA 文案。
    pub cta_label: String,
    /// 已添加文件列表。
    pub files: Vec<String>,
    /// 可选点击上传行动名。
    pub upload_action: Option<String>,
}

impl FileUploadDropzone {
    /// 新建文件上传拖放区。
    #[must_use]
    pub fn new(name: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            hint: hint.into(),
            cta_label: String::from("Browse files"),
            files: Vec::new(),
            upload_action: None,
        }
    }

    /// 设置按钮文案。
    #[must_use]
    pub fn cta_label(mut self, label: impl Into<String>) -> Self {
        self.cta_label = label.into();
        self
    }

    /// 设置已选文件列表。
    #[must_use]
    pub fn files(mut self, files: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.files = files.into_iter().map(Into::into).collect();
        self
    }

    /// 设置上传按钮行动名。
    #[must_use]
    pub fn upload_action(mut self, action: impl Into<String>) -> Self {
        self.upload_action = Some(action.into());
        self
    }

    /// 展开为拖放卡片 + 文件列表。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let mut cta =
            Button::new(self.cta_label.clone()).variant(forma_design::TriggerIntent::Secondary);
        if let Some(ref action) = self.upload_action {
            cta = cta.action(action.clone());
        }
        let mut card = Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Column)
            .align(Align::Center)
            .with_gap(8.0)
            .padding(16.0)
            .radii([10.0; 4])
            .border(Stroke {
                width: 1.5,
                color: tokens.colors.accent,
            })
            .fill_role(ColorRole::Surface)
            .push(Text::new(self.name.clone()).color_role(ColorRole::Text))
            .push(Text::caption(self.hint.clone()).color_role(ColorRole::TextMuted))
            .push(cta);
        if !self.files.is_empty() {
            let mut list = Element::row(6.0).flex_wrap(true).justify(Justify::Center);
            for file in &self.files {
                list = list.push(Badge::new(file.clone()).tone(BadgeTone::Neutral));
            }
            card = card.push(list);
        }
        card
    }
}

impl From<FileUploadDropzone> for View {
    fn from(value: FileUploadDropzone) -> Self {
        View::Element(value.to_element())
    }
}

/// 快捷键录制器(`ShortcutRecorder`: 组合键徽章 + Record/Clear 按钮)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShortcutRecorder {
    /// 无障碍名。
    pub name: String,
    /// 当前快捷键组合文案(为空表示未绑定)。
    pub combo: String,
    /// 是否处于录制态。
    pub recording: bool,
    /// 录制按钮行动名。
    pub record_action: Option<String>,
    /// 清除按钮行动名。
    pub clear_action: Option<String>,
}

impl ShortcutRecorder {
    /// 新建快捷键录制器。
    #[must_use]
    pub fn new(name: impl Into<String>, combo: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            combo: combo.into(),
            recording: false,
            record_action: None,
            clear_action: None,
        }
    }

    /// 设置录制态。
    #[must_use]
    pub fn recording(mut self, recording: bool) -> Self {
        self.recording = recording;
        self
    }

    /// 设置录制行动名。
    #[must_use]
    pub fn record_action(mut self, action: impl Into<String>) -> Self {
        self.record_action = Some(action.into());
        self
    }

    /// 设置清除行动名。
    #[must_use]
    pub fn clear_action(mut self, action: impl Into<String>) -> Self {
        self.clear_action = Some(action.into());
        self
    }

    /// 展开为快捷键徽章 + Record/Clear 按钮行。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let badge_label = if self.recording {
            String::from("Press keys…")
        } else if self.combo.is_empty() {
            String::from("Unbound")
        } else {
            self.combo.clone()
        };
        let badge_tone = if self.recording {
            BadgeTone::Warning
        } else if self.combo.is_empty() {
            BadgeTone::Neutral
        } else {
            BadgeTone::Accent
        };
        let mut rec_btn = Element::new(Role::Button, format!("Record {}", self.name))
            .padding_xy(8.0, 4.0)
            .radii([6.0; 4])
            .fill_role(ColorRole::Surface)
            .push(
                Text::caption(if self.recording { "Stop" } else { "Record" })
                    .color_role(ColorRole::Text),
            );
        if let Some(ref action) = self.record_action {
            rec_btn = rec_btn.action(action.clone());
        }
        let mut clr_btn = Element::new(Role::Button, format!("Clear {}", self.name))
            .padding_xy(8.0, 4.0)
            .radii([6.0; 4])
            .fill_role(ColorRole::Background)
            .push(Text::caption("Clear").color_role(ColorRole::TextMuted));
        if let Some(ref action) = self.clear_action {
            clr_btn = clr_btn.action(action.clone());
        }
        Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Row)
            .flex_wrap(true)
            .align(Align::Center)
            .with_gap(6.0)
            .push(Badge::new(badge_label).tone(badge_tone))
            .push(rec_btn)
            .push(clr_btn)
    }
}

impl From<ShortcutRecorder> for View {
    fn from(value: ShortcutRecorder) -> Self {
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
    fn rating_filter_dropzone_and_shortcut_register_actions() {
        let view: View = Element::column(8.0)
            .push(Rating::new("Score", 4, 5).action_prefix("rate"))
            .push(
                FilterBar::new("Filters", ["Active", "US"])
                    .remove_action_prefix("rm")
                    .add_action("filter:add"),
            )
            .push(
                FileUploadDropzone::new("Invoice", "PDF up to 10MB")
                    .files(["receipt.pdf"])
                    .upload_action("upload:pick"),
            )
            .push(
                ShortcutRecorder::new("Palette", "Cmd+K")
                    .record_action("sc:rec")
                    .clear_action("sc:clr"),
            )
            .into();
        let mut engine = FrameEngine::new(Size {
            width: 600.0,
            height: 500.0,
        });
        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        let names: Vec<&str> = mounted.actions.iter().map(|a| a.name.as_str()).collect();
        for expected in [
            "rate:1",
            "rate:5",
            "rm:0",
            "rm:1",
            "filter:add",
            "upload:pick",
            "sc:rec",
            "sc:clr",
        ] {
            assert!(names.contains(&expected), "missing {expected} in {names:?}");
        }
    }
}
