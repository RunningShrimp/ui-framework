//! 零外依纯矢量微图表扩展(`ADR-021` Tier 2 / Wave 8D):
//! `DonutSegment`、`DonutChart`、`Gauge`、`LevelMeter`、`WaveformView`。

use core::f32::consts::PI;

use forma_design::dlp::DefaultPack;
use forma_design::tokens_to_resolved;
use forma_kernel::{ColorRole, Paint, Path, Rect, Role, SceneItem};

use crate::view::{Align, Direction, Element, Justify, Text, View};
use crate::widgets::charts::sanitize_value;

/// 生成环形扇区闭合多边形(纯 `MoveTo`/`LineTo`/`Close`,CPU/GPU 双后端确定性填充)。
#[must_use]
fn arc_ribbon(
    cx: f32,
    cy: f32,
    inner_r: f32,
    outer_r: f32,
    start_rad: f32,
    end_rad: f32,
    steps: usize,
) -> Path {
    let segs = steps.max(4);
    let mut path = Path::new();
    for i in 0..=segs {
        let t = i as f32 / segs as f32;
        let a = start_rad + (end_rad - start_rad) * t;
        let x = cx + a.cos() * outer_r;
        let y = cy + a.sin() * outer_r;
        if i == 0 {
            path.move_to(x, y);
        } else {
            path.line_to(x, y);
        }
    }
    for i in (0..=segs).rev() {
        let t = i as f32 / segs as f32;
        let a = start_rad + (end_rad - start_rad) * t;
        let x = cx + a.cos() * inner_r;
        let y = cy + a.sin() * inner_r;
        path.line_to(x, y);
    }
    path.close();
    path
}

/// 环图分片数据。
#[derive(Clone, Debug)]
pub struct DonutSegment {
    /// 图例标签。
    pub label: String,
    /// 非负数值。
    pub value: f32,
    /// 语义色角色。
    pub color_role: ColorRole,
}

impl DonutSegment {
    /// 新建环图分片。
    #[must_use]
    pub fn new(label: impl Into<String>, value: f32, color_role: ColorRole) -> Self {
        Self {
            label: label.into(),
            value,
            color_role,
        }
    }
}

/// 环形比例图(`DonutChart`: 矢量环弧分片 + 中心文案 + 图例)。
#[derive(Clone, Debug)]
pub struct DonutChart {
    /// 无障碍名。
    pub name: String,
    /// 分片集合。
    pub segments: Vec<DonutSegment>,
    /// 外径尺寸(dp)。
    pub size: f32,
    /// 环宽(dp)。
    pub thickness: f32,
    /// 中心摘要文本。
    pub center_label: String,
}

impl DonutChart {
    /// 新建环图。
    #[must_use]
    pub fn new(name: impl Into<String>, segments: Vec<DonutSegment>) -> Self {
        Self {
            name: name.into(),
            segments,
            size: 120.0,
            thickness: 16.0,
            center_label: String::new(),
        }
    }

    /// 设置外径尺寸(dp)。
    #[must_use]
    pub fn size(mut self, size: f32) -> Self {
        self.size = size.max(36.0);
        self
    }

    /// 设置中心标签文案。
    #[must_use]
    pub fn center_label(mut self, label: impl Into<String>) -> Self {
        self.center_label = label.into();
        self
    }

    /// 展开为环图画布与摘要图例。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let resolved = tokens_to_resolved(&DefaultPack.tokens());
        let cx = self.size * 0.5;
        let cy = self.size * 0.5;
        let outer_r = (self.size * 0.5 - 4.0).max(8.0);
        let inner_r = (outer_r - self.thickness).max(2.0);
        let total: f32 = self
            .segments
            .iter()
            .filter_map(|s| sanitize_value(s.value).map(|v| v.max(0.0)))
            .sum();

        let mut items = Vec::new();
        if total <= 1e-4 {
            items.push(SceneItem::Path {
                path: arc_ribbon(cx, cy, inner_r, outer_r, 0.0, PI * 2.0, 28),
                rgba: resolved.get(ColorRole::Border),
                clip: None,
            });
        } else {
            let mut angle = -PI * 0.5;
            let gap = if self.segments.len() > 1 { 0.04 } else { 0.0 };
            for seg in &self.segments {
                let v = sanitize_value(seg.value).unwrap_or(0.0).max(0.0);
                let sweep = (v / total) * PI * 2.0;
                if sweep <= 0.01 {
                    continue;
                }
                let start = angle + gap * 0.5;
                let end = (angle + sweep - gap * 0.5).max(start + 0.01);
                let steps = ((sweep / (PI * 2.0)) * 32.0).ceil() as usize;
                items.push(SceneItem::Path {
                    path: arc_ribbon(cx, cy, inner_r, outer_r, start, end, steps),
                    rgba: resolved.get(seg.color_role),
                    clip: None,
                });
                angle += sweep;
            }
        }

        let ring = Element::new(Role::Image, self.name.clone())
            .width(self.size)
            .height(self.size)
            .align(Align::Center)
            .justify(Justify::Center)
            .custom_paint(items)
            .push(Text::caption(self.center_label.clone()).color_role(ColorRole::Text));

        let mut legend = Element::column(4.0);
        for seg in &self.segments {
            let v = sanitize_value(seg.value).unwrap_or(0.0).max(0.0);
            let pct = if total > 1e-4 {
                (v / total * 100.0).round() as u32
            } else {
                0
            };
            legend = legend.push(
                Element::row(6.0)
                    .align(Align::Center)
                    .push(
                        Element::new(Role::Generic, "")
                            .width(8.0)
                            .height(8.0)
                            .radii([4.0; 4])
                            .fill_role(seg.color_role),
                    )
                    .push(
                        Text::caption(format!("{} {pct}%", seg.label))
                            .color_role(ColorRole::TextMuted),
                    ),
            );
        }

        Element::row(12.0)
            .align(Align::Center)
            .push(ring)
            .push(legend)
    }
}

impl From<DonutChart> for View {
    fn from(value: DonutChart) -> Self {
        View::Element(value.to_element())
    }
}

/// 半圆仪表盘(`Gauge`: `Success`/`Warning`/`Danger` 三色阈值弧 + 矢量指针 + 中心读数)。
#[derive(Clone, Debug)]
pub struct Gauge {
    /// 无障碍名。
    pub name: String,
    /// 当前读数。
    pub value: f32,
    /// 量程下限。
    pub min: f32,
    /// 量程上限。
    pub max: f32,
    /// 显示单位(如 `"°C"` / `"%"` / `"PSI"`)。
    pub unit: String,
    /// 宽度(dp)。
    pub width: f32,
}

impl Gauge {
    /// 新建半圆仪表盘。
    #[must_use]
    pub fn new(name: impl Into<String>, value: f32, min: f32, max: f32) -> Self {
        let lo = if min.is_finite() { min } else { 0.0 };
        let hi = if max.is_finite() && max > lo {
            max
        } else {
            lo + 100.0
        };
        Self {
            name: name.into(),
            value: if value.is_finite() { value } else { lo },
            min: lo,
            max: hi,
            unit: String::new(),
            width: 164.0,
        }
    }

    /// 设置单位后缀。
    #[must_use]
    pub fn unit(mut self, unit: impl Into<String>) -> Self {
        self.unit = unit.into();
        self
    }

    /// 设置仪表盘宽度(dp)。
    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = width.max(72.0);
        self
    }

    /// 展开为阈值弧仪表盘 + 数值读数。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let resolved = tokens_to_resolved(&DefaultPack.tokens());
        let height = self.width * 0.62;
        let cx = self.width * 0.5;
        let cy = height - 10.0;
        let outer_r = (self.width * 0.44).max(16.0);
        let inner_r = (outer_r - 12.0).max(6.0);

        let ratio = ((self.value - self.min) / (self.max - self.min)).clamp(0.0, 1.0);
        let mut items = Vec::with_capacity(5);

        // Threshold zone arcs using semantic feedback ColorRoles (zero RGB literals).
        let zones = [
            (0.0_f32, 0.6_f32, ColorRole::Success),
            (0.6_f32, 0.85_f32, ColorRole::Warning),
            (0.85_f32, 1.0_f32, ColorRole::Danger),
        ];
        for (a0, a1, role) in zones {
            let start = PI + a0 * PI + 0.02;
            let end = PI + a1 * PI - 0.02;
            items.push(SceneItem::Path {
                path: arc_ribbon(cx, cy, inner_r, outer_r, start, end, 14),
                rgba: resolved.get(role),
                clip: None,
            });
        }

        // Needle triangle vector.
        let angle = PI + ratio * PI;
        let needle_len = inner_r - 3.0;
        let tip_x = cx + angle.cos() * needle_len;
        let tip_y = cy + angle.sin() * needle_len;
        let perp_x = -angle.sin() * 3.5;
        let perp_y = angle.cos() * 3.5;
        let mut needle = Path::new();
        needle.move_to(tip_x, tip_y);
        needle.line_to(cx + perp_x, cy + perp_y);
        needle.line_to(cx - perp_x, cy - perp_y);
        needle.close();
        items.push(SceneItem::Path {
            path: needle,
            rgba: resolved.get(ColorRole::Text),
            clip: None,
        });

        items.push(SceneItem::RoundedRect {
            rect: Rect {
                x: cx - 5.0,
                y: cy - 5.0,
                width: 10.0,
                height: 10.0,
            },
            radii: [5.0; 4],
            fill: Paint::Solid(resolved.get(ColorRole::Text)),
            border: None,
            clip: None,
        });

        let readout = format!("{:.0}{}", self.value, self.unit);
        let meter = Element::new(Role::Image, format!("{}: {readout}", self.name))
            .width(self.width)
            .height(height)
            .custom_paint(items);
        Element::column(2.0)
            .align(Align::Center)
            .push(meter)
            .push(Text::title(readout).color_role(ColorRole::Text))
            .push(Text::caption(self.name.clone()).color_role(ColorRole::TextMuted))
    }
}

impl From<Gauge> for View {
    fn from(value: Gauge) -> Self {
        View::Element(value.to_element())
    }
}

/// 分段电平表(`LevelMeter`: 支持横/纵向,按阈值着 `Success`/`Warning`/`Danger` + 峰值指示)。
#[derive(Clone, Debug)]
pub struct LevelMeter {
    /// 无障碍名。
    pub name: String,
    /// 当前归一化电平 `[0.0, 1.0]`。
    pub level: f32,
    /// 可选峰值保持位置 `[0.0, 1.0]`。
    pub peak: Option<f32>,
    /// 分段数量。
    pub segments: usize,
    /// 是否纵向排列。
    pub vertical: bool,
}

impl LevelMeter {
    /// 新建分段电平表。
    #[must_use]
    pub fn new(name: impl Into<String>, level: f32) -> Self {
        Self {
            name: name.into(),
            level: sanitize_value(level).unwrap_or(0.0).clamp(0.0, 1.0),
            peak: None,
            segments: 12,
            vertical: false,
        }
    }

    /// 设置峰值保持位置 `[0.0, 1.0]`。
    #[must_use]
    pub fn peak(mut self, peak: f32) -> Self {
        self.peak = sanitize_value(peak).map(|v| v.clamp(0.0, 1.0));
        self
    }

    /// 设置分段数量。
    #[must_use]
    pub fn segments(mut self, count: usize) -> Self {
        self.segments = count.clamp(4, 32);
        self
    }

    /// 切换纵向(`true`)或横向(`false`)排列。
    #[must_use]
    pub fn vertical(mut self, vertical: bool) -> Self {
        self.vertical = vertical;
        self
    }

    /// 展开为语义分段条。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let active_count = (self.level * self.segments as f32).round() as usize;
        let peak_idx = self
            .peak
            .map(|p| ((p * self.segments as f32).round() as usize).saturating_sub(1));

        let mut container = Element::new(
            Role::Image,
            format!("{}: {:.0}%", self.name, self.level * 100.0),
        )
        .direction(if self.vertical {
            Direction::Column
        } else {
            Direction::Row
        })
        .with_gap(3.0)
        .align(Align::Center);

        let indices: Vec<usize> = if self.vertical {
            (0..self.segments).rev().collect()
        } else {
            (0..self.segments).collect()
        };

        for idx in indices {
            let frac = (idx + 1) as f32 / self.segments as f32;
            let lit = idx < active_count;
            let is_peak = peak_idx == Some(idx);
            let role = if lit || is_peak {
                if frac > 0.85 {
                    ColorRole::Danger
                } else if frac > 0.65 {
                    ColorRole::Warning
                } else {
                    ColorRole::Success
                }
            } else {
                ColorRole::Border
            };
            let (w, h) = if self.vertical {
                (18.0, 6.0)
            } else {
                (8.0, 18.0)
            };
            container = container.push(
                Element::new(Role::Generic, "")
                    .width(w)
                    .height(h)
                    .radii([2.0; 4])
                    .fill_role(role),
            );
        }
        container
    }
}

impl From<LevelMeter> for View {
    fn from(value: LevelMeter) -> Self {
        View::Element(value.to_element())
    }
}

/// 音频振幅波形图(`WaveformView`: 柱状波形按播放进度 `[0.0, 1.0]` 双色着色)。
#[derive(Clone, Debug)]
pub struct WaveformView {
    /// 无障碍名。
    pub name: String,
    /// 归一化振幅样本 `[0.0, 1.0]`。
    pub peaks: Vec<f32>,
    /// 已播放进度比例 `[0.0, 1.0]`。
    pub progress: f32,
    /// 宽度(dp)。
    pub width: f32,
    /// 高度(dp)。
    pub height: f32,
}

impl WaveformView {
    /// 新建音频波形图。
    #[must_use]
    pub fn new(name: impl Into<String>, peaks: &[f32], progress: f32) -> Self {
        Self {
            name: name.into(),
            peaks: peaks.to_vec(),
            progress: sanitize_value(progress).unwrap_or(0.0).clamp(0.0, 1.0),
            width: 280.0,
            height: 48.0,
        }
    }

    /// 设置尺寸(dp)。
    #[must_use]
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = width.max(24.0);
        self.height = height.max(16.0);
        self
    }

    /// 展开为双色振幅柱矢量画布。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let resolved = tokens_to_resolved(&DefaultPack.tokens());
        let played_rgba = resolved.get(ColorRole::Accent);
        let unplayed_rgba = resolved.get(ColorRole::Border);
        let mut items = Vec::with_capacity(self.peaks.len());
        if !self.peaks.is_empty() {
            let n = self.peaks.len() as f32;
            let gap = 2.0_f32;
            let bar_w = ((self.width - gap * (n - 1.0)) / n).max(2.0);
            let played_count = (self.progress * n).round() as usize;
            for (i, raw) in self.peaks.iter().enumerate() {
                let amp = sanitize_value(*raw).unwrap_or(0.0).clamp(0.05, 1.0);
                let bh = (amp * (self.height - 4.0)).max(3.0);
                let x = i as f32 * (bar_w + gap);
                let y = (self.height - bh) * 0.5;
                items.push(SceneItem::RoundedRect {
                    rect: Rect {
                        x,
                        y,
                        width: bar_w,
                        height: bh,
                    },
                    radii: [bar_w * 0.5; 4],
                    fill: Paint::Solid(if i < played_count {
                        played_rgba
                    } else {
                        unplayed_rgba
                    }),
                    border: None,
                    clip: None,
                });
            }
        }
        Element::new(
            Role::Image,
            format!("{}: {:.0}% played", self.name, self.progress * 100.0),
        )
        .width(self.width)
        .height(self.height)
        .custom_paint(items)
    }
}

impl From<WaveformView> for View {
    fn from(value: WaveformView) -> Self {
        View::Element(value.to_element())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn donut_and_gauge_handle_zero_and_nan_inputs() {
        let zero_donut =
            DonutChart::new("Zero", vec![DonutSegment::new("A", 0.0, ColorRole::Accent)])
                .center_label("0%")
                .to_element();
        assert_eq!(zero_donut.children.len(), 2);

        let gauge = Gauge::new("Temp", f32::NAN, 0.0, 100.0)
            .unit("C")
            .to_element();
        assert_eq!(gauge.children.len(), 3);
    }

    #[test]
    fn level_meter_and_waveform_produce_valid_elements() {
        let meter = LevelMeter::new("Signal", 0.75)
            .peak(0.9)
            .vertical(true)
            .to_element();
        assert_eq!(meter.role, Role::Image);
        assert_eq!(meter.children.len(), 12);

        let wave = WaveformView::new("Audio", &[0.2, 0.8, f32::NAN, 0.5], 0.5).to_element();
        assert_eq!(wave.role, Role::Image);
        assert!(
            wave.custom_paint
                .as_ref()
                .is_some_and(|items| items.len() == 4)
        );
    }
}
