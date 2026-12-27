//! 媒体进度寻址控件(`ADR-021` Tier 2 / Wave 8D):`SeekBar`。

use forma_design::dlp::DefaultPack;
use forma_design::tokens_to_resolved;
use forma_kernel::{ColorRole, Paint, Rect, Role, SceneItem, Stroke};

use crate::view::{Align, Direction, Element, Justify, Text, View};

/// 格式化秒数为 `MM:SS`。
#[must_use]
fn format_mm_ss(seconds: f32) -> String {
    let total = if seconds.is_finite() && seconds > 0.0 {
        seconds.round() as u32
    } else {
        0
    };
    let mins = total / 60;
    let secs = total % 60;
    format!("{mins:02}:{secs:02}")
}

/// 三层轨道媒体进度寻址条(`SeekBar`: 底轨 / 缓冲轨 / 已播轨 + 拇指 + 章节刻度 + 时长标签)。
#[derive(Clone, Debug)]
pub struct SeekBar {
    /// 无障碍名。
    pub name: String,
    /// 当前播放位置(秒)。
    pub current_secs: f32,
    /// 已缓冲位置(秒)。
    pub buffered_secs: f32,
    /// 总时长(秒)。
    pub duration_secs: f32,
    /// 轨道宽度(dp)。
    pub width: f32,
    /// 章节标记归一化位置集合 `[0.0, 1.0]`。
    pub chapters: Vec<f32>,
    /// 可选行动前缀(`"{prefix}:back"` / `"{prefix}:fwd"` / `"{prefix}:chapter:{idx}"`)。
    pub action_prefix: Option<String>,
}

impl SeekBar {
    /// 新建媒体进度条。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        current_secs: f32,
        buffered_secs: f32,
        duration_secs: f32,
    ) -> Self {
        let dur = if duration_secs.is_finite() && duration_secs > 0.0 {
            duration_secs
        } else {
            1.0
        };
        Self {
            name: name.into(),
            current_secs: if current_secs.is_finite() {
                current_secs.clamp(0.0, dur)
            } else {
                0.0
            },
            buffered_secs: if buffered_secs.is_finite() {
                buffered_secs.clamp(0.0, dur)
            } else {
                0.0
            },
            duration_secs: dur,
            width: 280.0,
            chapters: Vec::new(),
            action_prefix: None,
        }
    }

    /// 设置轨道宽度(dp)。
    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = width.max(60.0);
        self
    }

    /// 设置章节刻度位置 `[0.0, 1.0]`。
    #[must_use]
    pub fn chapters(mut self, chapters: impl IntoIterator<Item = f32>) -> Self {
        self.chapters = chapters
            .into_iter()
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 1.0))
            .collect();
        self
    }

    /// 绑定快退/快进及章节跳转行动前缀。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }

    /// 展开为三层矢量轨道 + 时间标签 + 可选快退/快进按钮。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let resolved = tokens_to_resolved(&tokens);
        let played_ratio = (self.current_secs / self.duration_secs).clamp(0.0, 1.0);
        let buf_ratio = (self.buffered_secs / self.duration_secs).clamp(played_ratio, 1.0);

        let track_h = 6.0_f32;
        let canvas_h = 20.0_f32;
        let track_y = (canvas_h - track_h) * 0.5;
        let thumb_r = 6.5_f32;
        let thumb_x =
            (self.width * played_ratio).clamp(thumb_r, (self.width - thumb_r).max(thumb_r));

        let mut items = vec![
            // Base track.
            SceneItem::RoundedRect {
                rect: Rect {
                    x: 0.0,
                    y: track_y,
                    width: self.width,
                    height: track_h,
                },
                radii: [3.0; 4],
                fill: Paint::Solid(resolved.get(ColorRole::Border)),
                border: None,
                clip: None,
            },
            // Buffered layer.
            SceneItem::RoundedRect {
                rect: Rect {
                    x: 0.0,
                    y: track_y,
                    width: (self.width * buf_ratio).max(track_h),
                    height: track_h,
                },
                radii: [3.0; 4],
                fill: Paint::Solid(resolved.get(ColorRole::TextMuted)),
                border: None,
                clip: None,
            },
            // Played layer.
            SceneItem::RoundedRect {
                rect: Rect {
                    x: 0.0,
                    y: track_y,
                    width: (self.width * played_ratio).max(0.0),
                    height: track_h,
                },
                radii: [3.0; 4],
                fill: Paint::Solid(resolved.get(ColorRole::Accent)),
                border: None,
                clip: None,
            },
        ];

        // Chapter marker ticks.
        for &ch in &self.chapters {
            let x = (self.width * ch).clamp(1.0, (self.width - 2.0).max(1.0));
            items.push(SceneItem::Rect {
                rect: Rect {
                    x,
                    y: track_y - 2.0,
                    width: 2.0,
                    height: track_h + 4.0,
                },
                rgba: resolved.get(ColorRole::Background),
                clip: None,
            });
        }

        // Thumb circle.
        items.push(SceneItem::RoundedRect {
            rect: Rect {
                x: thumb_x - thumb_r,
                y: canvas_h * 0.5 - thumb_r,
                width: thumb_r * 2.0,
                height: thumb_r * 2.0,
            },
            radii: [thumb_r; 4],
            fill: Paint::Solid(resolved.get(ColorRole::OnAccent)),
            border: Some(Stroke {
                width: 2.0,
                color: resolved.get(ColorRole::Accent),
            }),
            clip: None,
        });

        let cur_label = format_mm_ss(self.current_secs);
        let dur_label = format_mm_ss(self.duration_secs);
        let slider = Element::new(
            Role::Slider,
            format!("{}: {cur_label} / {dur_label}", self.name),
        )
        .width(self.width)
        .height(canvas_h)
        .custom_paint(items);

        let mut bar_row = Element::row(8.0).align(Align::Center);
        if let Some(ref prefix) = self.action_prefix {
            bar_row = bar_row.push(
                Element::new(Role::Button, format!("Seek back {}", self.name))
                    .width(28.0)
                    .height(24.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .radii([6.0; 4])
                    .fill_role(ColorRole::Elevated)
                    .border(Stroke {
                        width: 1.0,
                        color: tokens.colors.border,
                    })
                    .action(format!("{prefix}:back"))
                    .push(Text::caption("-10").color_role(ColorRole::Text)),
            );
        }
        bar_row = bar_row.push(slider);
        if let Some(ref prefix) = self.action_prefix {
            bar_row = bar_row.push(
                Element::new(Role::Button, format!("Seek forward {}", self.name))
                    .width(28.0)
                    .height(24.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .radii([6.0; 4])
                    .fill_role(ColorRole::Elevated)
                    .border(Stroke {
                        width: 1.0,
                        color: tokens.colors.border,
                    })
                    .action(format!("{prefix}:fwd"))
                    .push(Text::caption("+10").color_role(ColorRole::Text)),
            );
        }

        let times = Element::row(8.0)
            .width(self.width)
            .justify(Justify::SpaceBetween)
            .push(Text::caption(cur_label).color_role(ColorRole::TextMuted))
            .push(Text::caption(dur_label).color_role(ColorRole::TextMuted));

        Element::new(Role::Generic, format!("{} SeekBar", self.name))
            .direction(Direction::Column)
            .align(Align::Center)
            .with_gap(4.0)
            .push(bar_row)
            .push(times)
    }
}

impl From<SeekBar> for View {
    fn from(value: SeekBar) -> Self {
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
    fn seekbar_mounts_with_chapters_and_step_actions() {
        let mut engine = FrameEngine::new(Size {
            width: 500.0,
            height: 200.0,
        });
        let seek = SeekBar::new("Playback", 75.0, 140.0, 210.0)
            .width(240.0)
            .chapters([0.2, 0.55, 0.85])
            .action_prefix("seek");
        let mounted = mount(&mut engine, None, &seek.into()).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();

        let actions: Vec<&str> = mounted.actions.iter().map(|a| a.name.as_str()).collect();
        assert!(actions.contains(&"seek:back"));
        assert!(actions.contains(&"seek:fwd"));
        assert!(
            mounted
                .semantics
                .iter()
                .any(|s| s.role == Role::Slider && s.name.contains("01:15 / 03:30"))
        );
    }

    #[test]
    fn seekbar_clamps_invalid_durations_and_chapters() {
        let seek = SeekBar::new("Safe", f32::NAN, 999.0, 0.0).chapters([f32::NAN, 1.5, -0.2]);
        assert_eq!(seek.current_secs, 0.0);
        assert_eq!(seek.duration_secs, 1.0);
        assert_eq!(seek.chapters, vec![1.0, 0.0]);
    }
}
