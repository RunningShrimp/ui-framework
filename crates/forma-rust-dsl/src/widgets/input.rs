//! 输入类控件(合并 `input_advanced` + `media_input`, `SPEC-V2-03-AC7`):
//! `Slider`、`SeekBar`、`SearchInput`、`ColorPicker`、`Rating`、
//! `FilterBar`/`TagInput`、`FileUploadDropzone`、`ShortcutRecorder`。

use std::sync::Arc;

use forma_design::{
    ControlKind, ControlStyleDelegate, ControlVisualState, DefaultStyleDelegate, SliderState,
    TriggerIntent,
};
use forma_kernel::{AxStates, ColorRole, NodeId, Paint, Path, Rect, Role, SceneItem, Stroke};
use forma_runtime::{
    CustomPaint, Gesture, GestureA11yFallback, GestureAxis, GestureBinding, GestureOutcome,
    GesturePhase,
};

use crate::context::Binding;
use crate::view::{Align, Button, Direction, Element, Justify, Text};
use crate::widgets::Controllable;
use crate::widgets::charts::{solid_rect, solid_rrect};
use crate::widgets::display::{Badge, BadgeTone, Chip};

/// 共享水平拖拽轨道辅助(`Gesture::Drag` + `EI-08` 无障碍退路,供 `Slider`/`SeekBar`/`RangeSlider` 复用)。
pub(crate) struct DragTrack {
    action_name: String,
}

impl DragTrack {
    /// 创建带稳定无障碍退路动作名的拖拽轨道。
    pub(crate) fn new(action_name: impl Into<String>) -> Self {
        Self {
            action_name: action_name.into(),
        }
    }

    /// 生成绑定 `Gesture::Drag(Horizontal)` + `GestureA11yFallback` 的 [`GestureBinding`]。
    pub(crate) fn binding(&self) -> GestureBinding {
        GestureBinding {
            gesture: Gesture::Drag {
                axis: GestureAxis::Horizontal,
                threshold_dp: None,
            },
            fallback: Some(GestureA11yFallback {
                action_name: self.action_name.clone(),
                shortcut_hint: Some(String::from("ArrowLeft/ArrowRight")),
            }),
        }
    }

    /// 解析**累计**拖拽位移(`GestureArena` 产出 `last - start`):
    /// 在 `Began` 捕获 `origin`(缺失时惰性捕获),`Changed`/`Ended` 计算 `origin + delta.x / width`,
    /// `Cancelled` 回退至 `origin` 并清空状态。
    pub(crate) fn resolve_cumulative(
        origin: &mut Option<f32>,
        outcome: &GestureOutcome,
        target: NodeId,
        base_ratio: f32,
        track_width: f32,
    ) -> Option<(GesturePhase, f32)> {
        match *outcome {
            GestureOutcome::Drag { node, phase, delta } if node == target => match phase {
                GesturePhase::Began | GesturePhase::Changed => {
                    if !track_width.is_finite() || track_width <= 0.0 || !delta.x.is_finite() {
                        return None;
                    }
                    let start = *origin.get_or_insert(base_ratio.clamp(0.0, 1.0));
                    Some((phase, (start + delta.x / track_width).clamp(0.0, 1.0)))
                }
                GesturePhase::Ended => {
                    let start = origin.take().unwrap_or(base_ratio).clamp(0.0, 1.0);
                    if !track_width.is_finite() || track_width <= 0.0 || !delta.x.is_finite() {
                        return Some((phase, start));
                    }
                    Some((phase, (start + delta.x / track_width).clamp(0.0, 1.0)))
                }
                GesturePhase::Cancelled => {
                    let start = origin.take().unwrap_or(base_ratio).clamp(0.0, 1.0);
                    Some((phase, start))
                }
            },
            _ => None,
        }
    }
}

pub(crate) fn step_button(
    symbol: &str,
    label: String,
    size: f32,
    action: Option<String>,
) -> Element {
    let mut btn = Element::new(Role::Button, label)
        .width(size)
        .height(size)
        .align(Align::Center)
        .justify(Justify::Center)
        .radii([6.0; 4])
        .border_role(1.0, ColorRole::Border)
        .fill_role(ColorRole::Surface)
        .push(Text::caption(symbol).color_role(ColorRole::Text));
    if let Some(act) = action {
        btn = btn.action(act);
    }
    btn
}

/// 数值滑杆(`Role::Slider`,绑定 [`SliderState`] / [`Controllable<f64>`],接入 `DragTrack`)。
#[derive(Clone, Debug)]
pub struct Slider {
    /// 列表键。
    pub key: Option<String>,
    /// 无障碍名。
    pub name: String,
    /// 归一化进度 `[0.0, 1.0]`。
    pub ratio: f32,
    /// 宽度(dp)。
    pub width: f32,
    /// 禁用态。
    pub disabled: bool,
    /// 微调步进按钮行动前缀(`"{p}:dec"` / `"{p}:inc"` / `"{p}:drag"`)。
    pub action_prefix: Option<String>,
    value: Controllable<f64>,
    drag_origin: Option<f32>,
    preview_ratio: Option<f32>,
}

impl Slider {
    /// 新建滑杆(从 [`SliderState`] 初始化)。
    #[must_use]
    pub fn from_state(name: impl Into<String>, state: &SliderState) -> Self {
        Self::new(name, state.ratio() as f32)
    }
    /// 新建滑杆(指定归一化比例)。
    #[must_use]
    pub fn new(name: impl Into<String>, ratio: f32) -> Self {
        let clamped = ratio.clamp(0.0, 1.0);
        Self {
            key: None,
            name: name.into(),
            ratio: clamped,
            width: 160.0,
            disabled: false,
            action_prefix: None,
            value: Controllable::default_value(f64::from(clamped)),
            drag_origin: None,
            preview_ratio: None,
        }
    }
    /// 绑定受控响应式句柄(`Controllable::Controlled`)。
    #[must_use]
    pub fn binding(mut self, binding: Binding<f64>) -> Self {
        self.ratio = (binding.get().unwrap_or(f64::from(self.ratio)) as f32).clamp(0.0, 1.0);
        self.value = Controllable::bound(binding);
        self
    }
    /// 设置宽度(dp)。
    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }
    /// 设置禁用态。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// 设置微调按钮行动前缀。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }
    /// 按拖拽水平位移增量更新滑杆比例(钳制于 `[0.0, 1.0]`,禁用态忽略)。
    pub fn apply_drag_delta(&mut self, dx: f32, track_width: f32) {
        if self.disabled || !dx.is_finite() || !track_width.is_finite() || track_width <= 0.0 {
            return;
        }
        self.ratio = (self.ratio + dx / track_width).clamp(0.0, 1.0);
    }
    /// 应用手势竞技场累计拖拽结果:
    /// `Began`/`Changed` 写入可见预览(`preview_ratio`)而不提交受控绑定,
    /// `Ended` 清空预览并提交,`Cancelled` 回退至拖拽起点;禁用态忽略。
    pub fn apply_drag_outcome(
        &mut self,
        outcome: &GestureOutcome,
        target: NodeId,
    ) -> Option<(GesturePhase, f32)> {
        if self.disabled {
            return None;
        }
        let base = (self.value.resolve_with(|| f64::from(self.ratio)) as f32).clamp(0.0, 1.0);
        let (phase, next) = DragTrack::resolve_cumulative(
            &mut self.drag_origin,
            outcome,
            target,
            base,
            self.width,
        )?;
        match phase {
            GesturePhase::Began | GesturePhase::Changed => {
                self.preview_ratio = Some(next);
                self.ratio = next;
            }
            GesturePhase::Ended => {
                self.preview_ratio = None;
                self.ratio = next;
                if let Controllable::Controlled { ref binding } = self.value {
                    binding.set(f64::from(next));
                }
            }
            GesturePhase::Cancelled => {
                self.preview_ratio = None;
                self.ratio = next;
            }
        }
        Some((phase, next))
    }
    /// 展开为 `Role::Slider` 元素(含 `DragTrack` 与主题响应 `CustomPaint::Dynamic`)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let ratio = self
            .preview_ratio
            .unwrap_or_else(|| self.value.resolve_with(|| f64::from(self.ratio)) as f32)
            .clamp(0.0, 1.0);
        let kind = ControlKind::Slider { ratio };
        let state = if self.disabled {
            ControlVisualState::disabled()
        } else {
            ControlVisualState::rest()
        };
        let fallback = self
            .action_prefix
            .as_deref()
            .map_or_else(|| format!("{}:drag", self.name), |p| format!("{p}:drag"));
        let mut track = Element::new(Role::Slider, self.name.clone())
            .width(self.width)
            .height(24.0)
            .control_style(kind, state)
            .gesture(DragTrack::new(fallback.clone()).binding(), None, None)
            .custom_paint_v2(CustomPaint::Dynamic(Arc::new(move |rect, tokens| {
                DefaultStyleDelegate::default().paint_control(kind, state, tokens, rect)
            })));
        if let Some(ref key) = self.key {
            track = track.key(key.clone());
        }
        if let Some(ref prefix) = self.action_prefix {
            track = track.action(fallback);
            Element::row(6.0)
                .align(Align::Center)
                .push(step_button(
                    "−",
                    format!("Decrease {}", self.name),
                    24.0,
                    Some(format!("{prefix}:dec")),
                ))
                .push(track)
                .push(step_button(
                    "+",
                    format!("Increase {}", self.name),
                    24.0,
                    Some(format!("{prefix}:inc")),
                ))
        } else {
            track
        }
    }
}

/// 格式化秒数为 `MM:SS`。
fn format_mm_ss(seconds: f32) -> String {
    let total = if seconds.is_finite() && seconds > 0.0 {
        seconds.round() as u32
    } else {
        0
    };
    format!("{:02}:{:02}", total / 60, total % 60)
}

/// 三层轨道媒体进度寻址条(`SeekBar`: 接入 `DragTrack` + `CustomPaint::Dynamic`)。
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
    /// 可选行动前缀(`"{prefix}:back"` / `"{prefix}:fwd"` / `"{prefix}:drag"`)。
    pub action_prefix: Option<String>,
    drag_origin: Option<f32>,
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
            drag_origin: None,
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
    /// 绑定快退/快进及拖拽退路行动前缀。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }
    /// 应用手势累计拖拽结果:`Began`/`Changed` 预览、`Ended` 提交、`Cancelled` 回退至起点。
    pub fn apply_drag_outcome(
        &mut self,
        outcome: &GestureOutcome,
        target: NodeId,
    ) -> Option<(GesturePhase, f32)> {
        let base = (self.current_secs / self.duration_secs).clamp(0.0, 1.0);
        let (phase, next_ratio) = DragTrack::resolve_cumulative(
            &mut self.drag_origin,
            outcome,
            target,
            base,
            self.width,
        )?;
        let secs = next_ratio * self.duration_secs;
        self.current_secs = secs;
        Some((phase, secs))
    }
    /// 展开为动态三层矢量轨道 + 时间标签 + 可选快退/快进按钮。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let played_ratio = (self.current_secs / self.duration_secs).clamp(0.0, 1.0);
        let buf_ratio = (self.buffered_secs / self.duration_secs).clamp(played_ratio, 1.0);
        let (w, chapters) = (self.width, self.chapters.clone());
        let (cur_label, dur_label) = (
            format_mm_ss(self.current_secs),
            format_mm_ss(self.duration_secs),
        );
        let fallback = self
            .action_prefix
            .as_deref()
            .map_or_else(|| format!("{}:drag", self.name), |p| format!("{p}:drag"));
        let mut slider = Element::new(
            Role::Slider,
            format!("{}: {cur_label} / {dur_label}", self.name),
        )
        .width(w)
        .height(20.0)
        .gesture(DragTrack::new(fallback.clone()).binding(), None, None)
        .custom_paint_v2(CustomPaint::Dynamic(Arc::new(move |_rect, resolved| {
            let (track_h, canvas_h, thumb_r) = (6.0_f32, 20.0_f32, 6.5_f32);
            let track_y = (canvas_h - track_h) * 0.5;
            let thumb_x = (w * played_ratio).clamp(thumb_r, (w - thumb_r).max(thumb_r));
            let mut items = vec![
                solid_rrect(
                    0.0,
                    track_y,
                    w,
                    track_h,
                    [3.0; 4],
                    resolved.get(ColorRole::Border),
                ),
                solid_rrect(
                    0.0,
                    track_y,
                    (w * buf_ratio).max(track_h),
                    track_h,
                    [3.0; 4],
                    resolved.get(ColorRole::TextMuted),
                ),
                solid_rrect(
                    0.0,
                    track_y,
                    (w * played_ratio).max(0.0),
                    track_h,
                    [3.0; 4],
                    resolved.get(ColorRole::Accent),
                ),
            ];
            for &ch in &chapters {
                items.push(solid_rect(
                    (w * ch).clamp(1.0, (w - 2.0).max(1.0)),
                    track_y - 2.0,
                    2.0,
                    track_h + 4.0,
                    resolved.get(ColorRole::Background),
                ));
            }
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
            items
        })));
        let mut bar_row = Element::row(8.0).align(Align::Center);
        if let Some(ref prefix) = self.action_prefix {
            slider = slider.action(fallback);
            bar_row = bar_row.push(step_button(
                "-10",
                format!("Seek back {}", self.name),
                26.0,
                Some(format!("{prefix}:back")),
            ));
        }
        bar_row = bar_row.push(slider);
        if let Some(ref prefix) = self.action_prefix {
            bar_row = bar_row.push(step_button(
                "+10",
                format!("Seek forward {}", self.name),
                26.0,
                Some(format!("{prefix}:fwd")),
            ));
        }
        let times = Element::row(8.0)
            .width(w)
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

/// 搜索输入框(带边框与占位文本)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchInput {
    /// 无障碍名。
    pub name: String,
    /// 当前查询文本。
    pub query: String,
    /// 占位提示。
    pub placeholder: String,
}

impl SearchInput {
    /// 新搜索框。
    #[must_use]
    pub fn new(name: impl Into<String>, query: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            query: query.into(),
            placeholder: String::from("Search…"),
        }
    }
    /// 自定义占位文本。
    #[must_use]
    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = text.into();
        self
    }
    /// 展开为带边框和占位文本的 `Role::TextInput` 容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let (display, role) = if self.query.is_empty() {
            (self.placeholder.clone(), ColorRole::TextMuted)
        } else {
            (self.query.clone(), ColorRole::Text)
        };
        Element::new(Role::TextInput, self.name.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .padding(8.0)
            .width(220.0)
            .height(34.0)
            .radii([6.0; 4])
            .border_role(1.0, ColorRole::Border)
            .control_style(
                ControlKind::TextInput {
                    focused: false,
                    has_value: !self.query.is_empty(),
                },
                ControlVisualState::rest(),
            )
            .push(Text::new(display).color_role(role))
    }
}

/// 颜色选择器(色板预览块 + HEX 文本读数)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ColorPicker {
    /// 无障碍名。
    pub name: String,
    /// 当前选中颜色。
    pub selected: [u8; 4],
    /// 预设色板。
    pub palette: Vec<[u8; 4]>,
}

impl ColorPicker {
    /// 新建颜色选择器。
    #[must_use]
    pub fn new(name: impl Into<String>, selected: [u8; 4], palette: Vec<[u8; 4]>) -> Self {
        Self {
            name: name.into(),
            selected,
            palette,
        }
    }
    /// 展开为色块行 + HEX 文本。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let hex = format!(
            "#{:02X}{:02X}{:02X}",
            self.selected[0], self.selected[1], self.selected[2]
        );
        let swatches =
            self.palette
                .iter()
                .enumerate()
                .fold(Element::row(6.0), |row, (i, &rgba)| {
                    let active = rgba == self.selected;
                    row.push(
                        Element::new(Role::Button, format!("{} swatch {}", self.name, i + 1))
                            .width(24.0)
                            .height(24.0)
                            .radii([12.0; 4])
                            .fill(rgba)
                            .border_role(
                                if active { 2.0 } else { 1.0 },
                                if active {
                                    ColorRole::FocusRing
                                } else {
                                    ColorRole::Border
                                },
                            ),
                    )
                });
        Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Column)
            .with_gap(6.0)
            .push(swatches)
            .push(Text::caption(hex).color_role(ColorRole::TextMuted))
    }
}

/// 星级评分控件(`Rating`: `CustomPaint::Dynamic` 五角星 + 可点击行动 `"{prefix}:{1..=max}"`)。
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
    /// 设置点击星级行动前缀。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }
    /// 展开为横排星级按钮组(实时主题响应)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut row = Element::new(
            Role::Generic,
            format!("{}: {}/{}", self.name, self.value, self.max),
        )
        .direction(Direction::Row)
        .align(Align::Center)
        .with_gap(4.0);
        for star in 1..=self.max {
            let active = star <= self.value;
            let icon = Element::new(Role::Generic, "")
                .width(18.0)
                .height(18.0)
                .custom_paint_v2(CustomPaint::Dynamic(Arc::new(move |_rect, resolved| {
                    let rgba = if active {
                        resolved.get(ColorRole::Warning)
                    } else {
                        let m = resolved.get(ColorRole::TextMuted);
                        [m[0], m[1], m[2], 76]
                    };
                    vec![SceneItem::Path {
                        path: star_polygon(18.0),
                        rgba,
                        clip: None,
                    }]
                })));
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

fn star_polygon(size: f32) -> Path {
    let (cx, cy, outer_r) = (size * 0.5, size * 0.5, size * 0.45);
    let inner_r = outer_r * 0.42;
    let mut path = Path::new();
    for i in 0..10 {
        let a = -core::f32::consts::FRAC_PI_2 + (i as f32) * core::f32::consts::PI / 5.0;
        let r = if i % 2 == 0 { outer_r } else { inner_r };
        if i == 0 {
            path.move_to(cx + a.cos() * r, cy + a.sin() * r);
        } else {
            path.line_to(cx + a.cos() * r, cy + a.sin() * r);
        }
    }
    path.close();
    path
}

/// 可移除标签筛选条(`FilterBar` / `TagInput`)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FilterBar {
    /// 无障碍名。
    pub name: String,
    /// 当前激活标签列表。
    pub tags: Vec<String>,
    /// 搜索/添加输入框占位文案。
    pub placeholder: String,
    /// 移除标签行动前缀。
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
        let mut bar = Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Row)
            .flex_wrap(true)
            .align(Align::Center)
            .with_gap(6.0)
            .padding(6.0)
            .radii([8.0; 4])
            .border_role(1.0, ColorRole::Border)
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
            .border_role(1.0, ColorRole::Border)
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
        let mut cta = Button::new(self.cta_label.clone()).variant(TriggerIntent::Secondary);
        if let Some(ref action) = self.upload_action {
            cta = cta.action(action.clone());
        }
        let mut card = Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Column)
            .align(Align::Center)
            .with_gap(8.0)
            .padding(16.0)
            .radii([10.0; 4])
            .border_role(1.5, ColorRole::Accent)
            .fill_role(ColorRole::Surface)
            .push(Text::new(self.name.clone()).color_role(ColorRole::Text))
            .push(Text::caption(self.hint.clone()).color_role(ColorRole::TextMuted))
            .push(cta);
        if !self.files.is_empty() {
            let list = self.files.iter().fold(
                Element::row(6.0).flex_wrap(true).justify(Justify::Center),
                |r, f| r.push(Badge::new(f.clone()).tone(BadgeTone::Neutral)),
            );
            card = card.push(list);
        }
        card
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
        let (badge_label, badge_tone) = if self.recording {
            (String::from("Press keys…"), BadgeTone::Warning)
        } else if self.combo.is_empty() {
            (String::from("Unbound"), BadgeTone::Neutral)
        } else {
            (self.combo.clone(), BadgeTone::Accent)
        };
        let action_btn =
            |lbl: &str, name: String, bg: ColorRole, fg: ColorRole, act: &Option<String>| {
                let mut b = Element::new(Role::Button, name)
                    .padding_xy(8.0, 4.0)
                    .radii([6.0; 4])
                    .fill_role(bg)
                    .push(Text::caption(lbl).color_role(fg));
                if let Some(a) = act {
                    b = b.action(a.clone());
                }
                b
            };
        Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Row)
            .flex_wrap(true)
            .align(Align::Center)
            .with_gap(6.0)
            .push(Badge::new(badge_label).tone(badge_tone))
            .push(action_btn(
                if self.recording { "Stop" } else { "Record" },
                format!("Record {}", self.name),
                ColorRole::Surface,
                ColorRole::Text,
                &self.record_action,
            ))
            .push(action_btn(
                "Clear",
                format!("Clear {}", self.name),
                ColorRole::Background,
                ColorRole::TextMuted,
                &self.clear_action,
            ))
    }
}

impl_view_from!(
    Slider,
    SeekBar,
    SearchInput,
    ColorPicker,
    Rating,
    FilterBar,
    FileUploadDropzone,
    ShortcutRecorder
);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::View;
    use crate::mount::{mount, sync_semantics};
    use forma_layout::Size;
    use forma_runtime::FrameEngine;

    #[test]
    fn rating_filter_dropzone_shortcut_and_seekbar_register_actions() {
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
            .push(
                SeekBar::new("Playback", 75.0, 140.0, 210.0)
                    .width(240.0)
                    .chapters([0.2, 0.55])
                    .action_prefix("seek"),
            )
            .into();
        let mut engine = FrameEngine::new(Size {
            width: 600.0,
            height: 600.0,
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
            "seek:back",
            "seek:fwd",
        ] {
            assert!(names.contains(&expected), "missing {expected} in {names:?}");
        }
    }

    #[test]
    fn seekbar_clamps_invalid_durations_and_chapters() {
        let seek = SeekBar::new("Safe", f32::NAN, 999.0, 0.0).chapters([f32::NAN, 1.5, -0.2]);
        assert_eq!((seek.current_secs, seek.duration_secs), (0.0, 1.0));
        assert_eq!(seek.chapters, vec![1.0, 0.0]);
    }
}
