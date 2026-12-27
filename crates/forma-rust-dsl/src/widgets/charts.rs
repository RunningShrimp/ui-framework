//! 零外依纯矢量微图表(合并 `charts_extra`, ADR-021 Tier 2 / Wave 8D / `SPEC-V2-03-AC2`):
//! `Sparkline`、`RealtimeSparkline`、`BarChart`、`LineSeries`、`LineChart`、
//! `DonutSegment`、`DonutChart`、`Gauge`、`LevelMeter`、`WaveformView`。
//!
//! 全部图表通过 [`ChartFrame`] + [`adapt_paint_hook`] 生成 [`CustomPaint::Dynamic`],
//! 每次 P5 记录阶段均从实时 `&ResolvedTokenSet` 解析颜色,切换主题无需重建控件。

use core::f32::consts::PI;
use std::sync::Arc;

use forma_design::{
    Anatomy, ButtonOrder, ControlVisualState, CornerRadii, FocusKind, FocusStyle, MaterialTier,
    PaintTokens, PrimaryModifier, ScrollPhysics, ShadowScale, SpacingScale, TypeScale,
};
use forma_kernel::{ColorRole, Paint, Path, Rect, ResolvedTokenSet, Role, SceneItem};

use crate::view::{Align, Direction, Element, Justify, Text};
use crate::widgets::{PaintHook, adapt_paint_hook};

const CHART_BASE_TOKENS: PaintTokens = PaintTokens {
    tokens: ResolvedTokenSet::from_colors([[0; 4]; forma_kernel::COLOR_ROLE_COUNT]),
    radii: CornerRadii {
        sm: 4.0,
        md: 8.0,
        lg: 12.0,
        pill: 999.0,
    },
    shadows: ShadowScale::standard([0; 4]),
    focus_style: FocusStyle {
        kind: FocusKind::Ring,
        width: 2,
        offset: 2,
        color: [0; 4],
    },
    type_scale: TypeScale {
        display: 32,
        headline: 24,
        title: 20,
        body: 14,
        label: 13,
        caption: 12,
        mono: 13,
        line_height_pct: 140,
    },
    spacing: SpacingScale {
        xs: 4,
        sm: 8,
        md: 12,
        lg: 20,
    },
    anatomy: Anatomy {
        button_order: ButtonOrder::PrimaryTrailing,
        primary_modifier: PrimaryModifier::Ctrl,
        scroll_physics: ScrollPhysics::Clamp,
    },
    material_tier: MaterialTier::Solid,
    forced_high_contrast: false,
    min_hit_target_dp: 24.0,
};

/// 共享图表画布容器(经 [`adapt_paint_hook`] 绑定实时主题令牌)。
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

    fn build(self, hook: PaintHook) -> Element {
        Element::new(Role::Image, self.name)
            .width(self.width)
            .height(self.height)
            .custom_paint_v2(adapt_paint_hook(
                hook,
                CHART_BASE_TOKENS,
                ControlVisualState::rest(),
            ))
    }
}

/// 生成单色矩形场景项(减少矢量图表中 `SceneItem::Rect` 样板)。
#[inline]
pub(crate) fn solid_rect(x: f32, y: f32, width: f32, height: f32, rgba: [u8; 4]) -> SceneItem {
    SceneItem::Rect {
        rect: Rect {
            x,
            y,
            width,
            height,
        },
        rgba,
        clip: None,
    }
}

/// 生成单色圆角矩形场景项(`charts` 与 `SeekBar` 共用)。
#[inline]
pub(crate) fn solid_rrect(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radii: [f32; 4],
    rgba: [u8; 4],
) -> SceneItem {
    SceneItem::RoundedRect {
        rect: Rect {
            x,
            y,
            width,
            height,
        },
        radii,
        fill: Paint::Solid(rgba),
        border: None,
        clip: None,
    }
}

/// 过滤非有限浮点数(`NaN`/`Inf`)。
#[inline]
pub(crate) fn sanitize_value(v: f32) -> Option<f32> {
    v.is_finite().then_some(v)
}

/// 生成两点间的闭环矩形线段多边形(适配后端 `fill_path` 填充约定)。
#[must_use]
pub(crate) fn segment_ribbon(x0: f32, y0: f32, x1: f32, y1: f32, thickness: f32) -> Path {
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
    /// 展开为动态主题响应纯矢量元素。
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
        ChartFrame::new(self.name.clone(), w, h).build(Arc::new(move |pt, _rect, _st, items| {
            let Some((min_v, max_v, clean)) = data_bounds(&data) else {
                return;
            };
            let line_rgba = pt.tokens.get(role);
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
        }))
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
        let (values, w, h, role) = (
            self.bars.iter().map(|(_, v)| *v).collect::<Vec<_>>(),
            self.width,
            self.height,
            self.color_role,
        );
        let canvas =
            ChartFrame::new(self.name.clone(), w, h).build(Arc::new(move |pt, _r, _s, items| {
                let bar_rgba = pt.tokens.get(role);
                let grid_rgba = pt.tokens.get(ColorRole::Border);
                for frac in [0.25_f32, 0.5, 0.75, 1.0] {
                    items.push(solid_rect(0.0, h * frac, w, 1.0, grid_rgba));
                }
                if values.is_empty() {
                    return;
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
            }));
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
        let (series, w, h) = (self.series.clone(), self.width, self.height);
        let canvas = ChartFrame::new(self.name.clone(), w, h)
            .build(Arc::new(move |pt, _r, _s, items| {
                let grid_rgba = pt.tokens.get(ColorRole::Border);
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
                    return;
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
                    let rgba = pt.tokens.get(s.color_role);
                    for pair in project_points(&clean, lo, hi, pad, iw, ih).windows(2) {
                        items.push(SceneItem::Path {
                            path: segment_ribbon(pair[0].0, pair[0].1, pair[1].0, pair[1].1, 2.0),
                            rgba,
                            clip: None,
                        });
                    }
                }
            }))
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
        let total: f32 = self
            .segments
            .iter()
            .filter_map(|s| sanitize_value(s.value).map(|v| v.max(0.0)))
            .sum();
        let (segs, sz, thick) = (self.segments.clone(), self.size, self.thickness);
        let ring = ChartFrame::new(self.name.clone(), sz, sz)
            .build(Arc::new(move |pt, _r, _s, items| {
                let (cx, cy) = (sz * 0.5, sz * 0.5);
                let outer_r = (sz * 0.5 - 4.0).max(8.0);
                let inner_r = (outer_r - thick).max(2.0);
                if total <= 1e-4 {
                    items.push(SceneItem::Path {
                        path: arc_ribbon(cx, cy, inner_r, outer_r, 0.0, PI * 2.0, 28),
                        rgba: pt.tokens.get(ColorRole::Border),
                        clip: None,
                    });
                    return;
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
                        rgba: pt.tokens.get(seg.color_role),
                        clip: None,
                    });
                    angle += sweep;
                }
            }))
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
        let (w, h) = (self.width, self.width * 0.62);
        let ratio = ((self.value - self.min) / (self.max - self.min)).clamp(0.0, 1.0);
        let readout = format!("{:.0}{}", self.value, self.unit);
        let meter = ChartFrame::new(format!("{}: {readout}", self.name), w, h).build(Arc::new(
            move |pt, _r, _s, items| {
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
                        rgba: pt.tokens.get(role),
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
                let text_rgba = pt.tokens.get(ColorRole::Text);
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
            },
        ));
        Element::column(2.0)
            .align(Align::Center)
            .push(meter)
            .push(Text::title(readout).color_role(ColorRole::Text))
            .push(Text::caption(self.name.clone()).color_role(ColorRole::TextMuted))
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
        let (peaks, progress, w, h) = (self.peaks.clone(), self.progress, self.width, self.height);
        ChartFrame::new(
            format!("{}: {:.0}% played", self.name, progress * 100.0),
            w,
            h,
        )
        .build(Arc::new(move |pt, _r, _s, items| {
            if peaks.is_empty() {
                return;
            }
            let (played_rgba, unplayed_rgba) = (
                pt.tokens.get(ColorRole::Accent),
                pt.tokens.get(ColorRole::Border),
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
        }))
    }
}

impl_view_from!(
    Sparkline,
    RealtimeSparkline,
    BarChart,
    LineChart,
    DonutChart,
    Gauge,
    LevelMeter,
    WaveformView
);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn eval_paint(el: &Element) -> Vec<SceneItem> {
        let mut colors = [[120u8, 120, 120, 255]; forma_kernel::COLOR_ROLE_COUNT];
        colors[ColorRole::Accent.index()] = [37, 99, 235, 255];
        let tokens = ResolvedTokenSet::from_colors(colors);
        match el.custom_paint.as_ref().unwrap() {
            forma_runtime::CustomPaint::Dynamic(cb) => cb(
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 160.0,
                    height: 60.0,
                },
                &tokens,
            ),
            forma_runtime::CustomPaint::Static(items) => items.clone(),
        }
    }

    #[test]
    fn sparkline_handles_empty_single_and_nan_without_panic() {
        let empty = Sparkline::new("Empty", &[]).to_element();
        assert_eq!(empty.role, Role::Image);
        assert!(eval_paint(&empty).is_empty());
        assert!(!eval_paint(&Sparkline::new("Single", &[42.0]).to_element()).is_empty());
        assert!(
            eval_paint(
                &Sparkline::new("Mixed", &[1.0, f32::NAN, f32::INFINITY, 3.0, 2.0]).to_element()
            )
            .len()
                >= 3
        );
    }

    #[test]
    fn realtime_sparkline_caps_window_length() {
        let samples: Vec<f32> = (0..50).map(|i| i as f32).collect();
        let rt = RealtimeSparkline::new("CPU", &samples, 10);
        assert_eq!(rt.inner.data.len(), 10);
        assert_eq!(rt.inner.data[0], 40.0);
    }

    #[test]
    fn bar_line_donut_gauge_meter_and_waveform_render_safely() {
        assert_eq!(
            BarChart::new("EmptyBars", Vec::<(&str, f32)>::new())
                .to_element()
                .children
                .len(),
            2
        );
        let chart = LineChart::new(
            "Traffic",
            vec![
                LineSeries::new("RPS", &[10.0, f32::NAN, 18.0], ColorRole::Accent),
                LineSeries::new("Err", &[5.0], ColorRole::Danger),
            ],
        )
        .to_element();
        assert_eq!(chart.children.len(), 2);
        assert_eq!(
            DonutChart::new("Zero", vec![DonutSegment::new("A", 0.0, ColorRole::Accent)])
                .center_label("0%")
                .to_element()
                .children
                .len(),
            2
        );
        assert_eq!(
            Gauge::new("Temp", f32::NAN, 0.0, 100.0)
                .unit("C")
                .to_element()
                .children
                .len(),
            3
        );
        let meter = LevelMeter::new("Signal", 0.75)
            .peak(0.9)
            .vertical(true)
            .to_element();
        assert_eq!((meter.role, meter.children.len()), (Role::Image, 12));
        let wave = WaveformView::new("Audio", &[0.2, 0.8, f32::NAN, 0.5], 0.5).to_element();
        assert_eq!((wave.role, eval_paint(&wave).len()), (Role::Image, 4));
    }
}
