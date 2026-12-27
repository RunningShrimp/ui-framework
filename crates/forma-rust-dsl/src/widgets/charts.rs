//! 零外依纯矢量微图表(`ADR-021` Tier 2 / Wave 8D):
//! `Sparkline`、`RealtimeSparkline`、`BarChart`、`LineSeries`、`LineChart`。
//!
//! 全部基于闭环多边形 `SceneItem::Path`、`RoundedRect` 与 `Rect` 生成,
//! 零第三方图表依赖,确保 CPU/GPU 双后端确定性光栅一致。

use forma_kernel::{ColorRole, Paint, Path, Rect, Role, SceneItem, Stroke};

use crate::view::{Align, Direction, Element, Justify, Text, View};

/// 过滤非有限浮点数(`NaN`/`Inf`)。
#[inline]
pub(crate) fn sanitize_value(v: f32) -> Option<f32> {
    if v.is_finite() { Some(v) } else { None }
}

/// 生成两点间的闭环矩形线段多边形(适配后端 `fill_path` 填充约定)。
#[must_use]
pub(crate) fn segment_ribbon(x0: f32, y0: f32, x1: f32, y1: f32, thickness: f32) -> Path {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len = (dx * dx + dy * dy).sqrt();
    let half = (thickness * 0.5).max(0.5);
    let mut path = Path::new();
    if len <= 1e-4 {
        path.move_to(x0 - half, y0 - half);
        path.line_to(x0 + half, y0 - half);
        path.line_to(x0 + half, y0 + half);
        path.line_to(x0 - half, y0 + half);
        path.close();
        return path;
    }
    let nx = -dy / len * half;
    let ny = dx / len * half;
    path.move_to(x0 + nx, y0 + ny);
    path.line_to(x1 + nx, y1 + ny);
    path.line_to(x1 - nx, y1 - ny);
    path.line_to(x0 - nx, y0 - ny);
    path.close();
    path
}

/// Project sanitized values into `(x, y)` chart canvas coordinates.
fn project_points(
    clean: &[f32],
    min_v: f32,
    max_v: f32,
    pad: f32,
    inner_w: f32,
    inner_h: f32,
) -> Vec<(f32, f32)> {
    let span = (max_v - min_v).max(1e-4);
    let flat = (max_v - min_v).abs() <= 1e-4;
    if clean.len() == 1 {
        let norm = if flat { 0.5 } else { (clean[0] - min_v) / span };
        let y = pad + inner_h * (1.0 - norm);
        return vec![(pad, y), (pad + inner_w, y)];
    }
    let step = inner_w / (clean.len() - 1) as f32;
    clean
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let norm = if flat { 0.5 } else { (v - min_v) / span };
            (pad + i as f32 * step, pad + inner_h * (1.0 - norm))
        })
        .collect()
}

fn data_bounds(values: &[f32]) -> Option<(f32, f32, Vec<f32>)> {
    let clean: Vec<f32> = values.iter().copied().filter_map(sanitize_value).collect();
    let first = *clean.first()?;
    let (min_v, max_v) = clean[1..]
        .iter()
        .fold((first, first), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    Some((min_v, max_v, clean))
}

/// 迷你折线/面积图(`Sparkline`: 空数据/单点/常量/NaN 安全,零外依纯矢量)。
#[derive(Clone, Debug)]
pub struct Sparkline {
    /// 无障碍名。
    pub name: String,
    /// 数据点序列。
    pub data: Vec<f32>,
    /// 图表宽度(dp)。
    pub width: f32,
    /// 图表高度(dp)。
    pub height: f32,
    /// 折线语义色角色。
    pub color_role: ColorRole,
    /// 是否绘制半透明面积填充。
    pub area_fill: bool,
    /// 线宽(dp)。
    pub line_width: f32,
}

impl Sparkline {
    /// 新建折线微图。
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

    /// 设置尺寸(dp)。
    #[must_use]
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = width.max(8.0);
        self.height = height.max(8.0);
        self
    }

    /// 设置语义色角色。
    #[must_use]
    pub fn color_role(mut self, role: ColorRole) -> Self {
        self.color_role = role;
        self
    }

    /// 是否填充折线下方区域。
    #[must_use]
    pub fn area_fill(mut self, enabled: bool) -> Self {
        self.area_fill = enabled;
        self
    }

    /// 设置线宽(dp)。
    #[must_use]
    pub fn line_width(mut self, width: f32) -> Self {
        self.line_width = width.max(1.0);
        self
    }

    /// 展开为 `custom_paint` 纯矢量元素。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let resolved = crate::view::fallback_resolved_tokens();
        let line_rgba = resolved.get(self.color_role);
        let fill_rgba = [line_rgba[0], line_rgba[1], line_rgba[2], 46];
        let mut items = Vec::new();
        let pad = 3.0_f32;
        let inner_w = (self.width - pad * 2.0).max(1.0);
        let inner_h = (self.height - pad * 2.0).max(1.0);

        if let Some((min_v, max_v, clean)) = data_bounds(&self.data) {
            let baseline = self.height - pad;
            let pts = project_points(&clean, min_v, max_v, pad, inner_w, inner_h);

            if self.area_fill && pts.len() >= 2 {
                let mut area = Path::new();
                area.move_to(pts[0].0, baseline);
                for &(x, y) in &pts {
                    area.line_to(x, y);
                }
                area.line_to(pts[pts.len() - 1].0, baseline);
                area.close();
                items.push(SceneItem::Path {
                    path: area,
                    rgba: fill_rgba,
                    clip: None,
                });
            }

            for pair in pts.windows(2) {
                items.push(SceneItem::Path {
                    path: segment_ribbon(
                        pair[0].0,
                        pair[0].1,
                        pair[1].0,
                        pair[1].1,
                        self.line_width,
                    ),
                    rgba: line_rgba,
                    clip: None,
                });
            }

            if let Some(&(lx, ly)) = pts.last() {
                items.push(SceneItem::RoundedRect {
                    rect: Rect {
                        x: lx - 3.0,
                        y: ly - 3.0,
                        width: 6.0,
                        height: 6.0,
                    },
                    radii: [3.0; 4],
                    fill: Paint::Solid(line_rgba),
                    border: None,
                    clip: None,
                });
            }
        }

        Element::new(Role::Image, self.name.clone())
            .width(self.width)
            .height(self.height)
            .custom_paint(items)
    }
}

impl From<Sparkline> for View {
    fn from(value: Sparkline) -> Self {
        View::Element(value.to_element())
    }
}

/// 实时环形缓冲微折线(`RealtimeSparkline`: 自动截取最近 `capacity` 个采样点)。
#[derive(Clone, Debug)]
pub struct RealtimeSparkline {
    /// 内部折线配置。
    pub inner: Sparkline,
    /// 环形窗口最大采样点容量。
    pub capacity: usize,
}

impl RealtimeSparkline {
    /// 新建实时微折线(仅保留末尾 `capacity` 个点)。
    #[must_use]
    pub fn new(name: impl Into<String>, samples: &[f32], capacity: usize) -> Self {
        let cap = capacity.max(2);
        let start = samples.len().saturating_sub(cap);
        Self {
            inner: Sparkline::new(name, &samples[start..]).area_fill(true),
            capacity: cap,
        }
    }

    /// 设置尺寸(dp)。
    #[must_use]
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.inner = self.inner.size(width, height);
        self
    }

    /// 设置语义色角色。
    #[must_use]
    pub fn color_role(mut self, role: ColorRole) -> Self {
        self.inner = self.inner.color_role(role);
        self
    }

    /// 展开为折线元素。
    #[must_use]
    pub fn to_element(&self) -> Element {
        self.inner.to_element()
    }
}

impl From<RealtimeSparkline> for View {
    fn from(value: RealtimeSparkline) -> Self {
        View::Element(value.to_element())
    }
}

/// 柱状图(`BarChart`: 圆角柱体 + 归一化缩放 + 标签行)。
#[derive(Clone, Debug)]
pub struct BarChart {
    /// 无障碍名。
    pub name: String,
    /// 数据柱 `(label, value)` 列表。
    pub bars: Vec<(String, f32)>,
    /// 图表宽度(dp)。
    pub width: f32,
    /// 绘图区高度(dp)。
    pub height: f32,
    /// 柱体语义色角色。
    pub color_role: ColorRole,
}

impl BarChart {
    /// 新建柱状图。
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

    /// 设置图表尺寸(dp)。
    #[must_use]
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = width.max(24.0);
        self.height = height.max(24.0);
        self
    }

    /// 设置柱体语义色角色。
    #[must_use]
    pub fn color_role(mut self, role: ColorRole) -> Self {
        self.color_role = role;
        self
    }

    /// 展开为圆角柱体图与底部标签行。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let resolved = crate::view::fallback_resolved_tokens();
        let bar_rgba = resolved.get(self.color_role);
        let grid_rgba = resolved.get(ColorRole::Border);
        let mut items = Vec::new();
        let max_v = self
            .bars
            .iter()
            .filter_map(|(_, v)| sanitize_value(*v).map(|x| x.max(0.0)))
            .fold(0.0_f32, f32::max)
            .max(1e-4);

        // Subtle baseline & midpoint guides.
        for frac in [0.25_f32, 0.5, 0.75, 1.0] {
            let y = self.height * frac;
            items.push(SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y,
                    width: self.width,
                    height: 1.0,
                },
                rgba: grid_rgba,
                clip: None,
            });
        }

        if !self.bars.is_empty() {
            let gap = 8.0_f32;
            let n = self.bars.len() as f32;
            let bar_w = ((self.width - gap * (n + 1.0)) / n).max(4.0);
            for (i, (_, raw)) in self.bars.iter().enumerate() {
                let v = sanitize_value(*raw).unwrap_or(0.0).max(0.0);
                let norm = (v / max_v).clamp(0.0, 1.0);
                let bh = (norm * (self.height - 8.0)).max(2.0);
                let x = gap + i as f32 * (bar_w + gap);
                items.push(SceneItem::RoundedRect {
                    rect: Rect {
                        x,
                        y: self.height - bh,
                        width: bar_w,
                        height: bh,
                    },
                    radii: [4.0, 4.0, 0.0, 0.0],
                    fill: Paint::Solid(bar_rgba),
                    border: None,
                    clip: None,
                });
            }
        }

        let canvas = Element::new(Role::Image, self.name.clone())
            .width(self.width)
            .height(self.height)
            .custom_paint(items);
        let mut labels = Element::row(4.0)
            .width(self.width)
            .justify(Justify::SpaceAround);
        for (lbl, _) in &self.bars {
            labels = labels.push(Text::caption(lbl.clone()).color_role(ColorRole::TextMuted));
        }
        Element::column(4.0)
            .align(Align::Center)
            .push(canvas)
            .push(labels)
    }
}

impl From<BarChart> for View {
    fn from(value: BarChart) -> Self {
        View::Element(value.to_element())
    }
}

/// 多序列折线图的数据序列。
#[derive(Clone, Debug)]
pub struct LineSeries {
    /// 图例名称。
    pub label: String,
    /// 数据点序列。
    pub values: Vec<f32>,
    /// 语义色角色。
    pub color_role: ColorRole,
}

impl LineSeries {
    /// 新建折线序列。
    #[must_use]
    pub fn new(label: impl Into<String>, values: &[f32], color_role: ColorRole) -> Self {
        Self {
            label: label.into(),
            values: values.to_vec(),
            color_role,
        }
    }
}

/// 多序列折线图(`LineChart`: 水平网格线 + 多色矢量折线 + 图例徽章)。
#[derive(Clone, Debug)]
pub struct LineChart {
    /// 无障碍名。
    pub name: String,
    /// 序列集合。
    pub series: Vec<LineSeries>,
    /// 宽度(dp)。
    pub width: f32,
    /// 高度(dp)。
    pub height: f32,
}

impl LineChart {
    /// 新建多序列折线图。
    #[must_use]
    pub fn new(name: impl Into<String>, series: Vec<LineSeries>) -> Self {
        Self {
            name: name.into(),
            series,
            width: 320.0,
            height: 120.0,
        }
    }

    /// 设置图表尺寸(dp)。
    #[must_use]
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = width.max(24.0);
        self.height = height.max(24.0);
        self
    }

    /// 展开为网格折线画布 + 图例行。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let resolved = crate::view::fallback_resolved_tokens();
        let grid_rgba = resolved.get(ColorRole::Border);
        let mut items = Vec::new();
        let pad = 6.0_f32;
        let inner_w = (self.width - pad * 2.0).max(1.0);
        let inner_h = (self.height - pad * 2.0).max(1.0);

        for i in 0..=3 {
            let y = pad + inner_h * (i as f32 / 3.0);
            items.push(SceneItem::Rect {
                rect: Rect {
                    x: pad,
                    y,
                    width: inner_w,
                    height: 1.0,
                },
                rgba: grid_rgba,
                clip: None,
            });
        }

        let mut global_min = f32::INFINITY;
        let mut global_max = f32::NEG_INFINITY;
        for s in &self.series {
            for v in s.values.iter().copied().filter_map(sanitize_value) {
                if v < global_min {
                    global_min = v;
                }
                if v > global_max {
                    global_max = v;
                }
            }
        }

        if global_min.is_finite() && global_max.is_finite() {
            for s in &self.series {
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
                let pts = project_points(&clean, global_min, global_max, pad, inner_w, inner_h);
                for pair in pts.windows(2) {
                    items.push(SceneItem::Path {
                        path: segment_ribbon(pair[0].0, pair[0].1, pair[1].0, pair[1].1, 2.0),
                        rgba,
                        clip: None,
                    });
                }
            }
        }

        let mut legend = Element::row(10.0).align(Align::Center).flex_wrap(true);
        for s in &self.series {
            legend = legend.push(
                Element::row(4.0)
                    .align(Align::Center)
                    .push(
                        Element::new(Role::Generic, "")
                            .width(10.0)
                            .height(4.0)
                            .radii([2.0; 4])
                            .fill_role(s.color_role),
                    )
                    .push(Text::caption(s.label.clone()).color_role(ColorRole::TextMuted)),
            );
        }

        let canvas = Element::new(Role::Image, self.name.clone())
            .width(self.width)
            .height(self.height)
            .border(Stroke {
                width: 1.0,
                color: grid_rgba,
            })
            .radii([8.0; 4])
            .custom_paint(items);

        Element::column(6.0)
            .direction(Direction::Column)
            .push(canvas)
            .push(legend)
    }
}

impl From<LineChart> for View {
    fn from(value: LineChart) -> Self {
        View::Element(value.to_element())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn sparkline_handles_empty_single_and_nan_without_panic() {
        let empty = Sparkline::new("Empty", &[]).to_element();
        assert_eq!(empty.role, Role::Image);
        assert!(matches!(
            empty.custom_paint.as_ref(),
            Some(forma_runtime::CustomPaint::Static(items)) if items.is_empty()
        ));

        let single = Sparkline::new("Single", &[42.0]).to_element();
        assert!(matches!(
            single.custom_paint.as_ref(),
            Some(forma_runtime::CustomPaint::Static(items)) if !items.is_empty()
        ));

        let mixed = Sparkline::new("Mixed", &[1.0, f32::NAN, f32::INFINITY, 3.0, 2.0]).to_element();
        assert!(matches!(
            mixed.custom_paint.as_ref(),
            Some(forma_runtime::CustomPaint::Static(items)) if items.len() >= 3
        ));
    }

    #[test]
    fn realtime_sparkline_caps_window_length() {
        let samples: Vec<f32> = (0..50).map(|i| i as f32).collect();
        let rt = RealtimeSparkline::new("CPU", &samples, 10);
        assert_eq!(rt.inner.data.len(), 10);
        assert_eq!(rt.inner.data[0], 40.0);
    }

    #[test]
    fn bar_and_line_charts_handle_edge_values() {
        let bars = BarChart::new("EmptyBars", Vec::<(&str, f32)>::new()).to_element();
        assert_eq!(bars.children.len(), 2);

        let chart = LineChart::new(
            "Traffic",
            vec![
                LineSeries::new("RPS", &[10.0, f32::NAN, 18.0, 22.0], ColorRole::Accent),
                LineSeries::new("Err", &[5.0], ColorRole::Danger),
            ],
        )
        .to_element();
        assert_eq!(chart.children.len(), 2);
    }
}
