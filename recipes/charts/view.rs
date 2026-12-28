//! Zero-dependency pure-vector micro-chart views for the {{SLICE}} recipe.
//!
//! Every dynamic chart binds directly to `CustomPaint::Dynamic` receiving the
//! live `(&Theme, &ResolvedTokenSet)` pair during P5 scene recording so theme
//! switches take effect without rebuilding views.

use core::f32::consts::PI;
use std::sync::Arc;

use forma_kernel::{ColorRole, Path, Role, SceneItem};
use forma_runtime::CustomPaint;
use forma_rust_dsl::prelude::{Direction, Element, Text, View};
use forma_rust_dsl::{Align, Justify};

use super::{solid_rect, solid_rrect};

/// Shared chart canvas wrapper attaching a live `CustomPaint::Dynamic` closure.
struct ChartFrame {
    name: String,
    width: f32,
    height: f32,
}

impl ChartFrame {
    fn new(name: impl Into<String>, width: f32, height: f32) -> Self {
        Self {
            name: name.into(),
            width,
            height,
        }
    }

    fn build(self, paint: CustomPaint) -> Element {
        Element::new(Role::Image, self.name)
            .width(self.width)
            .height(self.height)
            .custom_paint(paint)
    }
}

#[inline]
fn sanitize_value(v: f32) -> Option<f32> {
    v.is_finite().then_some(v)
}

/// Build a closed ribbon polygon joining `(x0, y0)` and `(x1, y1)` for `fill_path` backends.
#[must_use]
fn segment_ribbon(x0: f32, y0: f32, x1: f32, y1: f32, thickness: f32) -> Path {
    let (dx, dy) = (x1 - x0, y1 - y0);
    let len = (dx * dx + dy * dy).sqrt();
    let half = (thickness * 0.5).max(0.5);
    let mut path = Path::new();
    if len <= 1e-4 {
        path.move_to(x0 - half, y0 - half);
        path.line_to(x0 + half, y0 - half);
        path.line_to(x0 + half, y0 + half);
        path.line_to(x0 - half, y0 + half);
    } else {
        let (nx, ny) = (-dy / len * half, dx / len * half);
        path.move_to(x0 + nx, y0 + ny);
        path.line_to(x1 + nx, y1 + ny);
        path.line_to(x1 - nx, y1 - ny);
        path.line_to(x0 - nx, y0 - ny);
    }
    path.close();
    path
}

fn arc_ribbon(
    cx: f32,
    cy: f32,
    inner_r: f32,
    outer_r: f32,
    a0: f32,
    a1: f32,
    steps: usize,
) -> Path {
    let segs = steps.max(4);
    let mut path = Path::new();
    for i in 0..=segs {
        let a = a0 + (a1 - a0) * (i as f32 / segs as f32);
        let (x, y) = (cx + a.cos() * outer_r, cy + a.sin() * outer_r);
        if i == 0 {
            path.move_to(x, y);
        } else {
            path.line_to(x, y);
        }
    }
    for i in (0..=segs).rev() {
        let a = a0 + (a1 - a0) * (i as f32 / segs as f32);
        path.line_to(cx + a.cos() * inner_r, cy + a.sin() * inner_r);
    }
    path.close();
    path
}

fn project_points(
    clean: &[f32],
    min_v: f32,
    max_v: f32,
    pad: f32,
    w: f32,
    h: f32,
) -> Vec<(f32, f32)> {
    let span = (max_v - min_v).max(1e-4);
    let flat = (max_v - min_v).abs() <= 1e-4;
    if clean.len() == 1 {
        let norm = if flat { 0.5 } else { (clean[0] - min_v) / span };
        let y = pad + h * (1.0 - norm);
        return vec![(pad, y), (pad + w, y)];
    }
    let step = w / (clean.len() - 1) as f32;
    clean
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            (
                pad + i as f32 * step,
                pad + h * (1.0 - if flat { 0.5 } else { (v - min_v) / span }),
            )
        })
        .collect()
}

fn data_bounds(values: &[f32]) -> Option<(f32, f32, Vec<f32>)> {
    let clean: Vec<f32> = values.iter().copied().filter_map(sanitize_value).collect();
    let first = *clean.first()?;
    let (lo, hi) = clean[1..]
        .iter()
        .fold((first, first), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    Some((lo, hi, clean))
}

fn swatch_row(label: String, role: ColorRole, w: f32, h: f32, r: f32) -> Element {
    Element::row(5.0)
        .align(Align::Center)
        .push(
            Element::new(Role::Generic, "")
                .width(w)
                .height(h)
                .radii([r; 4])
                .fill_role(role),
        )
        .push(Text::caption(label).color_role(ColorRole::TextMuted))
}

/// Compact line/area sparkline safe for empty, single-point, constant, and NaN/Inf inputs.
#[derive(Clone, Debug)]
pub struct Sparkline {
    /// Accessible name.
    pub name: String,
    /// Data point sequence.
    pub data: Vec<f32>,
    /// Chart width (dp).
    pub width: f32,
    /// Chart height (dp).
    pub height: f32,
    /// Semantic color role for the line and area fill.
    pub color_role: ColorRole,
    /// Whether to paint a translucent area fill under the line.
    pub area_fill: bool,
    /// Stroke ribbon thickness (dp).
    pub line_width: f32,
}

impl Sparkline {
    /// Create a sparkline view.
    #[must_use]
    pub fn new(name: impl Into<String>, data: &[f32]) -> Self {
        Self {
            name: name.into(),
            data: data.to_vec(),
            width: 160.0,
            height: 44.0,
            color_role: ColorRole::Accent,
            area_fill: true,
            line_width: 2.0,
        }
    }

    /// Set chart dimensions (dp).
    #[must_use]
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = width.max(8.0);
        self.height = height.max(8.0);
        self
    }

    /// Set semantic color role.
    #[must_use]
    pub fn color_role(mut self, role: ColorRole) -> Self {
        self.color_role = role;
        self
    }

    /// Toggle translucent fill beneath the line.
    #[must_use]
    pub fn area_fill(mut self, enabled: bool) -> Self {
        self.area_fill = enabled;
        self
    }

    /// Set line thickness (dp).
    #[must_use]
    pub fn line_width(mut self, width: f32) -> Self {
        self.line_width = width.max(1.0);
        self
    }

    /// Expand into a theme-reactive vector element.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let (data, w, h, role, area_fill, lw) = (
            self.data.clone(),
            self.width,
            self.height,
            self.color_role,
            self.area_fill,
            self.line_width,
        );
        ChartFrame::new(self.name.clone(), w, h).build(CustomPaint::Dynamic(Arc::new(
            move |_rect, _theme, resolved| {
                let mut items = Vec::new();
                let Some((min_v, max_v, clean)) = data_bounds(&data) else {
                    return items;
                };
                let line_rgba = resolved.get(role);
                let pad = 3.0_f32;
                let pts = project_points(
                    &clean,
                    min_v,
                    max_v,
                    pad,
                    (w - pad * 2.0).max(1.0),
                    (h - pad * 2.0).max(1.0),
                );
                if area_fill && pts.len() >= 2 {
                    let mut area = Path::new();
                    area.move_to(pts[0].0, h - pad);
                    for &(x, y) in &pts {
                        area.line_to(x, y);
                    }
                    area.line_to(pts[pts.len() - 1].0, h - pad);
                    area.close();
                    items.push(SceneItem::Path {
                        path: area,
                        rgba: [line_rgba[0], line_rgba[1], line_rgba[2], 46],
                        clip: None,
                    });
                }
                for pair in pts.windows(2) {
                    items.push(SceneItem::Path {
                        path: segment_ribbon(pair[0].0, pair[0].1, pair[1].0, pair[1].1, lw),
                        rgba: line_rgba,
                        clip: None,
                    });
                }
                if let Some(&(lx, ly)) = pts.last() {
                    items.push(solid_rrect(
                        lx - 3.0,
                        ly - 3.0,
                        6.0,
                        6.0,
                        [3.0; 4],
                        line_rgba,
                    ));
                }
                items
            },
        )))
    }
}

/// Rolling-window sparkline retaining only the last `capacity` samples.
#[derive(Clone, Debug)]
pub struct RealtimeSparkline {
    /// Underlying sparkline configuration.
    pub inner: Sparkline,
    /// Maximum sample count retained.
    pub capacity: usize,
}

impl RealtimeSparkline {
    /// Create a rolling-window sparkline.
    #[must_use]
    pub fn new(name: impl Into<String>, samples: &[f32], capacity: usize) -> Self {
        let cap = capacity.max(2);
        let start = samples.len().saturating_sub(cap);
        Self {
            inner: Sparkline::new(name, &samples[start..]).area_fill(true),
            capacity: cap,
        }
    }

    /// Set chart dimensions (dp).
    #[must_use]
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.inner = self.inner.size(width, height);
        self
    }

    /// Set semantic color role.
    #[must_use]
    pub fn color_role(mut self, role: ColorRole) -> Self {
        self.inner = self.inner.color_role(role);
        self
    }

    /// Expand into the inner sparkline element.
    #[must_use]
    pub fn to_element(&self) -> Element {
        self.inner.to_element()
    }
}

/// Normalized rounded bar chart with category labels.
#[derive(Clone, Debug)]
pub struct BarChart {
    /// Accessible name.
    pub name: String,
    /// `(label, value)` bars.
    pub bars: Vec<(String, f32)>,
    /// Chart width (dp).
    pub width: f32,
    /// Plot area height (dp).
    pub height: f32,
    /// Semantic color role for bars.
    pub color_role: ColorRole,
}

impl BarChart {
    /// Create a bar chart.
    #[must_use]
    pub fn new<S: Into<String>>(
        name: impl Into<String>,
        bars: impl IntoIterator<Item = (S, f32)>,
    ) -> Self {
        Self {
            name: name.into(),
            bars: bars.into_iter().map(|(l, v)| (l.into(), v)).collect(),
            width: 280.0,
            height: 110.0,
            color_role: ColorRole::Accent,
        }
    }

    /// Set chart dimensions (dp).
    #[must_use]
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = width.max(24.0);
        self.height = height.max(24.0);
        self
    }

    /// Set semantic bar color role.
    #[must_use]
    pub fn color_role(mut self, role: ColorRole) -> Self {
        self.color_role = role;
        self
    }

    /// Expand into a bar canvas plus caption label row.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let (values, w, h, role) = (
            self.bars.iter().map(|(_, v)| *v).collect::<Vec<_>>(),
            self.width,
            self.height,
            self.color_role,
        );
        let canvas = ChartFrame::new(self.name.clone(), w, h).build(CustomPaint::Dynamic(
            Arc::new(move |_rect, _theme, resolved| {
                let mut items = Vec::new();
                let bar_rgba = resolved.get(role);
                let grid_rgba = resolved.get(ColorRole::Border);
                for frac in [0.25_f32, 0.5, 0.75, 1.0] {
                    items.push(solid_rect(0.0, h * frac, w, 1.0, grid_rgba));
                }
                if values.is_empty() {
                    return items;
                }
                let max_v = values
                    .iter()
                    .filter_map(|&v| sanitize_value(v).map(|x| x.max(0.0)))
                    .fold(0.0_f32, f32::max)
                    .max(1e-4);
                let gap = 8.0_f32;
                let n = values.len() as f32;
                let bar_w = ((w - gap * (n + 1.0)) / n).max(4.0);
                for (i, &raw) in values.iter().enumerate() {
                    let bh = ((sanitize_value(raw).unwrap_or(0.0).max(0.0) / max_v)
                        .clamp(0.0, 1.0)
                        * (h - 8.0))
                        .max(2.0);
                    items.push(solid_rrect(
                        gap + i as f32 * (bar_w + gap),
                        h - bh,
                        bar_w,
                        bh,
                        [4.0, 4.0, 0.0, 0.0],
                        bar_rgba,
                    ));
                }
                items
            }),
        ));
        let labels = self.bars.iter().fold(
            Element::row(4.0).width(w).justify(Justify::SpaceAround),
            |r, (lbl, _)| r.push(Text::caption(lbl.clone()).color_role(ColorRole::TextMuted)),
        );
        Element::column(4.0)
            .align(Align::Center)
            .push(canvas)
            .push(labels)
    }
}

/// Data series inside a [`LineChart`].
#[derive(Clone, Debug)]
pub struct LineSeries {
    /// Legend label.
    pub label: String,
    /// Sample sequence.
    pub values: Vec<f32>,
    /// Semantic color role.
    pub color_role: ColorRole,
}

impl LineSeries {
    /// Create a line chart series.
    #[must_use]
    pub fn new(label: impl Into<String>, values: &[f32], color_role: ColorRole) -> Self {
        Self {
            label: label.into(),
            values: values.to_vec(),
            color_role,
        }
    }
}

/// Multi-series vector line chart with horizontal grid lines and legend.
#[derive(Clone, Debug)]
pub struct LineChart {
    /// Accessible name.
    pub name: String,
    /// Series collection.
    pub series: Vec<LineSeries>,
    /// Chart width (dp).
    pub width: f32,
    /// Chart height (dp).
    pub height: f32,
}

impl LineChart {
    /// Create a multi-series line chart.
    #[must_use]
    pub fn new(name: impl Into<String>, series: Vec<LineSeries>) -> Self {
        Self {
            name: name.into(),
            series,
            width: 320.0,
            height: 120.0,
        }
    }

    /// Set chart dimensions (dp).
    #[must_use]
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = width.max(24.0);
        self.height = height.max(24.0);
        self
    }

    /// Expand into grid canvas plus legend row.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let (series, w, h) = (self.series.clone(), self.width, self.height);
        let canvas = ChartFrame::new(self.name.clone(), w, h)
            .build(CustomPaint::Dynamic(Arc::new(
                move |_rect, _theme, resolved| {
                    let mut items = Vec::new();
                    let grid_rgba = resolved.get(ColorRole::Border);
                    let pad = 6.0_f32;
                    let (iw, ih) = ((w - pad * 2.0).max(1.0), (h - pad * 2.0).max(1.0));
                    for i in 0..=3 {
                        items.push(solid_rect(
                            pad,
                            pad + ih * (i as f32 / 3.0),
                            iw,
                            1.0,
                            grid_rgba,
                        ));
                    }
                    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
                    for s in &series {
                        for v in s.values.iter().copied().filter_map(sanitize_value) {
                            lo = lo.min(v);
                            hi = hi.max(v);
                        }
                    }
                    if !lo.is_finite() || !hi.is_finite() {
                        return items;
                    }
                    for s in &series {
                        let clean: Vec<f32> = s
                            .values
                            .iter()
                            .copied()
                            .filter_map(sanitize_value)
                            .collect();
                        if clean.is_empty() {
                            continue;
                        }
                        let rgba = resolved.get(s.color_role);
                        for pair in project_points(&clean, lo, hi, pad, iw, ih).windows(2) {
                            items.push(SceneItem::Path {
                                path: segment_ribbon(
                                    pair[0].0, pair[0].1, pair[1].0, pair[1].1, 2.0,
                                ),
                                rgba,
                                clip: None,
                            });
                        }
                    }
                    items
                },
            )))
            .border_role(1.0, ColorRole::Border)
            .radii([8.0; 4]);
        let legend = self.series.iter().fold(
            Element::row(10.0).align(Align::Center).flex_wrap(true),
            |r, s| r.push(swatch_row(s.label.clone(), s.color_role, 10.0, 4.0, 2.0)),
        );
        Element::column(6.0)
            .direction(Direction::Column)
            .push(canvas)
            .push(legend)
    }
}

/// Slice inside a [`DonutChart`].
#[derive(Clone, Debug)]
pub struct DonutSegment {
    /// Legend label.
    pub label: String,
    /// Non-negative weight value.
    pub value: f32,
    /// Semantic color role.
    pub color_role: ColorRole,
}

impl DonutSegment {
    /// Create a donut slice.
    #[must_use]
    pub fn new(label: impl Into<String>, value: f32, color_role: ColorRole) -> Self {
        Self {
            label: label.into(),
            value,
            color_role,
        }
    }
}

/// Vector ring chart with centered label and percentage legend.
#[derive(Clone, Debug)]
pub struct DonutChart {
    /// Accessible name.
    pub name: String,
    /// Ring slices.
    pub segments: Vec<DonutSegment>,
    /// Outer diameter (dp).
    pub size: f32,
    /// Ring thickness (dp).
    pub thickness: f32,
    /// Center summary text.
    pub center_label: String,
}

impl DonutChart {
    /// Create a donut chart.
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

    /// Set outer diameter (dp).
    #[must_use]
    pub fn size(mut self, size: f32) -> Self {
        self.size = size.max(36.0);
        self
    }

    /// Set center label text.
    #[must_use]
    pub fn center_label(mut self, label: impl Into<String>) -> Self {
        self.center_label = label.into();
        self
    }

    /// Expand into ring canvas plus percentage legend.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let total: f32 = self
            .segments
            .iter()
            .filter_map(|s| sanitize_value(s.value).map(|v| v.max(0.0)))
            .sum();
        let (segs, sz, thick) = (self.segments.clone(), self.size, self.thickness);
        let ring = ChartFrame::new(self.name.clone(), sz, sz)
            .build(CustomPaint::Dynamic(Arc::new(
                move |_rect, _theme, resolved| {
                    let mut items = Vec::new();
                    let (cx, cy) = (sz * 0.5, sz * 0.5);
                    let outer_r = (sz * 0.5 - 4.0).max(8.0);
                    let inner_r = (outer_r - thick).max(2.0);
                    if total <= 1e-4 {
                        items.push(SceneItem::Path {
                            path: arc_ribbon(cx, cy, inner_r, outer_r, 0.0, PI * 2.0, 28),
                            rgba: resolved.get(ColorRole::Border),
                            clip: None,
                        });
                        return items;
                    }
                    let (mut angle, gap) = (-PI * 0.5, if segs.len() > 1 { 0.04 } else { 0.0 });
                    for seg in &segs {
                        let sweep =
                            (sanitize_value(seg.value).unwrap_or(0.0).max(0.0) / total) * PI * 2.0;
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
                    items
                },
            )))
            .align(Align::Center)
            .justify(Justify::Center)
            .push(Text::caption(self.center_label.clone()).color_role(ColorRole::Text));
        let legend = self.segments.iter().fold(Element::column(4.0), |col, seg| {
            let v = sanitize_value(seg.value).unwrap_or(0.0).max(0.0);
            let pct = if total > 1e-4 {
                (v / total * 100.0).round() as u32
            } else {
                0
            };
            col.push(swatch_row(
                format!("{} {pct}%", seg.label),
                seg.color_role,
                8.0,
                8.0,
                4.0,
            ))
        });
        Element::row(12.0)
            .align(Align::Center)
            .push(ring)
            .push(legend)
    }
}

/// Semi-circular threshold gauge with needle and numeric readout.
#[derive(Clone, Debug)]
pub struct Gauge {
    /// Accessible name.
    pub name: String,
    /// Current value.
    pub value: f32,
    /// Range lower bound.
    pub min: f32,
    /// Range upper bound.
    pub max: f32,
    /// Optional unit suffix (e.g. `"°C"`, `"%"`, `"PSI"`).
    pub unit: String,
    /// Gauge width (dp).
    pub width: f32,
}

impl Gauge {
    /// Create a semi-circular gauge.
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

    /// Set display unit suffix.
    #[must_use]
    pub fn unit(mut self, unit: impl Into<String>) -> Self {
        self.unit = unit.into();
        self
    }

    /// Set gauge width (dp).
    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = width.max(72.0);
        self
    }

    /// Expand into threshold arc canvas plus readout label.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let (w, h) = (self.width, self.width * 0.62);
        let ratio = ((self.value - self.min) / (self.max - self.min)).clamp(0.0, 1.0);
        let readout = format!("{:.0}{}", self.value, self.unit);
        let meter = ChartFrame::new(format!("{}: {readout}", self.name), w, h).build(
            CustomPaint::Dynamic(Arc::new(move |_rect, _theme, resolved| {
                let mut items = Vec::new();
                let (cx, cy) = (w * 0.5, h - 10.0);
                let outer_r = (w * 0.44).max(16.0);
                let inner_r = (outer_r - 12.0).max(6.0);
                for (a0, a1, role) in [
                    (0.0_f32, 0.6_f32, ColorRole::Success),
                    (0.6, 0.85, ColorRole::Warning),
                    (0.85, 1.0, ColorRole::Danger),
                ] {
                    items.push(SceneItem::Path {
                        path: arc_ribbon(
                            cx,
                            cy,
                            inner_r,
                            outer_r,
                            PI + a0 * PI + 0.02,
                            PI + a1 * PI - 0.02,
                            14,
                        ),
                        rgba: resolved.get(role),
                        clip: None,
                    });
                }
                let angle = PI + ratio * PI;
                let (len, px, py) = (inner_r - 3.0, -angle.sin() * 3.5, angle.cos() * 3.5);
                let mut needle = Path::new();
                needle.move_to(cx + angle.cos() * len, cy + angle.sin() * len);
                needle.line_to(cx + px, cy + py);
                needle.line_to(cx - px, cy - py);
                needle.close();
                let text_rgba = resolved.get(ColorRole::Text);
                items.push(SceneItem::Path {
                    path: needle,
                    rgba: text_rgba,
                    clip: None,
                });
                items.push(solid_rrect(
                    cx - 5.0,
                    cy - 5.0,
                    10.0,
                    10.0,
                    [5.0; 4],
                    text_rgba,
                ));
                items
            })),
        );
        Element::column(2.0)
            .align(Align::Center)
            .push(meter)
            .push(Text::title(readout).color_role(ColorRole::Text))
            .push(Text::caption(self.name.clone()).color_role(ColorRole::TextMuted))
    }
}

/// Segmented horizontal or vertical level meter with optional peak hold indicator.
#[derive(Clone, Debug)]
pub struct LevelMeter {
    /// Accessible name.
    pub name: String,
    /// Normalized level `[0.0, 1.0]`.
    pub level: f32,
    /// Optional peak hold position `[0.0, 1.0]`.
    pub peak: Option<f32>,
    /// Number of discrete segments.
    pub segments: usize,
    /// Whether to stack segments vertically.
    pub vertical: bool,
}

impl LevelMeter {
    /// Create a segmented level meter.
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

    /// Set peak hold position `[0.0, 1.0]`.
    #[must_use]
    pub fn peak(mut self, peak: f32) -> Self {
        self.peak = sanitize_value(peak).map(|v| v.clamp(0.0, 1.0));
        self
    }

    /// Set segment count (clamped to `4..=32`).
    #[must_use]
    pub fn segments(mut self, count: usize) -> Self {
        self.segments = count.clamp(4, 32);
        self
    }

    /// Switch vertical (`true`) or horizontal (`false`) orientation.
    #[must_use]
    pub fn vertical(mut self, vertical: bool) -> Self {
        self.vertical = vertical;
        self
    }

    /// Expand into semantic threshold segments.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let active = (self.level * self.segments as f32).round() as usize;
        let peak_idx = self
            .peak
            .map(|p| ((p * self.segments as f32).round() as usize).saturating_sub(1));
        let (dir, (w, h)) = if self.vertical {
            (Direction::Column, (18.0, 6.0))
        } else {
            (Direction::Row, (8.0, 18.0))
        };
        let mut el = Element::new(
            Role::Image,
            format!("{}: {:.0}%", self.name, self.level * 100.0),
        )
        .direction(dir)
        .with_gap(3.0)
        .align(Align::Center);
        let indices: Box<dyn Iterator<Item = usize>> = if self.vertical {
            Box::new((0..self.segments).rev())
        } else {
            Box::new(0..self.segments)
        };
        for idx in indices {
            let frac = (idx + 1) as f32 / self.segments as f32;
            let role = if idx < active || peak_idx == Some(idx) {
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
            el = el.push(
                Element::new(Role::Generic, "")
                    .width(w)
                    .height(h)
                    .radii([2.0; 4])
                    .fill_role(role),
            );
        }
        el
    }
}

/// Audio amplitude bar waveform colored by playback progress `[0.0, 1.0]`.
#[derive(Clone, Debug)]
pub struct WaveformView {
    /// Accessible name.
    pub name: String,
    /// Normalized amplitude peaks `[0.0, 1.0]`.
    pub peaks: Vec<f32>,
    /// Played progress ratio `[0.0, 1.0]`.
    pub progress: f32,
    /// Width (dp).
    pub width: f32,
    /// Height (dp).
    pub height: f32,
}

impl WaveformView {
    /// Create a waveform view.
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

    /// Set chart dimensions (dp).
    #[must_use]
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = width.max(24.0);
        self.height = height.max(16.0);
        self
    }

    /// Expand into dual-tone amplitude bar canvas.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let (peaks, progress, w, h) = (self.peaks.clone(), self.progress, self.width, self.height);
        ChartFrame::new(
            format!("{}: {:.0}% played", self.name, progress * 100.0),
            w,
            h,
        )
        .build(CustomPaint::Dynamic(Arc::new(
            move |_rect, _theme, resolved| {
                let mut items = Vec::new();
                if peaks.is_empty() {
                    return items;
                }
                let (played_rgba, unplayed_rgba) = (
                    resolved.get(ColorRole::Accent),
                    resolved.get(ColorRole::Border),
                );
                let n = peaks.len() as f32;
                let bar_w = ((w - 2.0 * (n - 1.0)) / n).max(2.0);
                let played = (progress * n).round() as usize;
                for (i, raw) in peaks.iter().enumerate() {
                    let bh =
                        (sanitize_value(*raw).unwrap_or(0.0).clamp(0.05, 1.0) * (h - 4.0)).max(3.0);
                    items.push(solid_rrect(
                        i as f32 * (bar_w + 2.0),
                        (h - bh) * 0.5,
                        bar_w,
                        bh,
                        [bar_w * 0.5; 4],
                        if i < played {
                            played_rgba
                        } else {
                            unplayed_rgba
                        },
                    ));
                }
                items
            },
        )))
    }
}

macro_rules! impl_chart_view_from {
    ($($ty:ty),+ $(,)?) => {
        $(impl From<$ty> for View {
            fn from(v: $ty) -> Self {
                Self::Element(v.to_element())
            }
        })+
    };
}

impl_chart_view_from!(
    Sparkline,
    RealtimeSparkline,
    BarChart,
    LineChart,
    DonutChart,
    Gauge,
    LevelMeter,
    WaveformView
);
