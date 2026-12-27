//! 日期、月历与区间选择控件(合并 `calendar`, ADR-021 Wave 8B/8C / `SPEC-V2-03-AC7`):
//! `CalendarEvent`、`CalendarView`、`DatePicker`、`RangeSlider`。

use forma_design::{DateRangeState, IconId, RangeSliderState};
use forma_kernel::{AxStates, ColorRole, NodeId, Role};
use forma_runtime::{GestureOutcome, GesturePhase};

use crate::view::{Align, Direction, Element, Justify, Text};
use crate::widgets::display::BadgeTone;
use crate::widgets::icon_button;
use crate::widgets::input::{DragTrack, step_button};

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        2 => {
            let leap =
                (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
            if leap { 29 } else { 28 }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn calendar_grid_shell(
    name: String,
    header: Element,
    weekdays: [&str; 7],
    cell_w: f32,
    bg: ColorRole,
) -> Element {
    let wd_row = weekdays.into_iter().fold(Element::row(4.0), |row, wd| {
        row.push(
            Element::new(Role::Generic, wd)
                .width(cell_w)
                .align(Align::Center)
                .justify(Justify::Center)
                .push(Text::caption(wd).color_role(ColorRole::TextMuted)),
        )
    });
    Element::new(Role::Grid, name)
        .direction(Direction::Column)
        .with_gap(4.0)
        .padding(10.0)
        .radii([10.0; 4])
        .border_role(1.0, ColorRole::Border)
        .fill_role(bg)
        .push(header)
        .push(wd_row)
}

/// 月历事件标记。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CalendarEvent {
    /// 当月日期(`1..=31`)。
    pub day: u32,
    /// 事件简称。
    pub title: String,
    /// 语义色调(映射 `ColorRole`)。
    pub tone: BadgeTone,
}

impl CalendarEvent {
    /// 新建月历事件。
    #[must_use]
    pub fn new(day: u32, title: impl Into<String>, tone: BadgeTone) -> Self {
        Self {
            day: day.clamp(1, 31),
            title: title.into(),
            tone,
        }
    }
}

/// 月历网格视图(`CalendarView`: 月头 + 7 列日期网格 + 事件圆点标记 + 点击行动)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CalendarView {
    /// 无障碍名。
    pub name: String,
    /// 年份。
    pub year: i32,
    /// 月份(`1..=12`)。
    pub month: u32,
    /// 当前选中日(`1..=31`)。
    pub selected_day: Option<u32>,
    /// 当月事件列表。
    pub events: Vec<CalendarEvent>,
    /// 日期点击行动前缀(`"{prefix}:{day}"`)。
    pub day_action_prefix: Option<String>,
    /// 上一月行动名。
    pub prev_action: Option<String>,
    /// 下一月行动名。
    pub next_action: Option<String>,
}

impl CalendarView {
    /// 新建月历视图。
    #[must_use]
    pub fn new(name: impl Into<String>, year: i32, month: u32) -> Self {
        Self {
            name: name.into(),
            year,
            month: month.clamp(1, 12),
            selected_day: None,
            events: Vec::new(),
            day_action_prefix: None,
            prev_action: None,
            next_action: None,
        }
    }
    /// 设置当前选中日期。
    #[must_use]
    pub fn selected_day(mut self, day: Option<u32>) -> Self {
        self.selected_day = day;
        self
    }
    /// 设置当月事件标记列表。
    #[must_use]
    pub fn events(mut self, events: Vec<CalendarEvent>) -> Self {
        self.events = events;
        self
    }
    /// 设置日期点击行动前缀(发射 `"{prefix}:{day}"`)。
    #[must_use]
    pub fn day_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.day_action_prefix = Some(prefix.into());
        self
    }
    /// 设置上/下月导航行动名。
    #[must_use]
    pub fn nav_actions(mut self, prev: impl Into<String>, next: impl Into<String>) -> Self {
        self.prev_action = Some(prev.into());
        self.next_action = Some(next.into());
        self
    }
    /// 计算当月天数(含闰年判定)。
    #[must_use]
    pub fn days_in_month(&self) -> u32 {
        days_in_month(self.year.unsigned_abs(), self.month)
    }
    /// 展开为 `Role::Grid` 月历面板(`IconId::ChevronLeft` / `IconId::ChevronRight`)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let prev = icon_button(
            IconId::ChevronLeft,
            format!("{} Previous Month", self.name),
            14.0,
            ColorRole::Text,
            self.prev_action.as_deref(),
        )
        .fill_role(ColorRole::Surface);
        let next = icon_button(
            IconId::ChevronRight,
            format!("{} Next Month", self.name),
            14.0,
            ColorRole::Text,
            self.next_action.as_deref(),
        )
        .fill_role(ColorRole::Surface);
        let header = Element::row(8.0)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .push(prev)
            .push(Text::new(format!("{}-{:02}", self.year, self.month)).color_role(ColorRole::Text))
            .push(next);
        let mut grid = calendar_grid_shell(
            self.name.clone(),
            header,
            ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"],
            40.0,
            ColorRole::Background,
        );
        let total = self.days_in_month();
        let mut day = 1u32;
        while day <= total {
            let mut week = Element::row(4.0);
            for _ in 0..7 {
                if day > total {
                    break;
                }
                let is_sel = self.selected_day == Some(day);
                let mut cell = Element::new(Role::Button, format!("{} day {day}", self.name))
                    .key(format!("cal-day-{day}"))
                    .direction(Direction::Column)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .width(40.0)
                    .height(34.0)
                    .radii([6.0; 4])
                    .fill_role(if is_sel {
                        ColorRole::Accent
                    } else {
                        ColorRole::Surface
                    })
                    .states(if is_sel {
                        AxStates::SELECTED
                    } else {
                        AxStates::default()
                    })
                    .push(Text::caption(day.to_string()).color_role(if is_sel {
                        ColorRole::OnAccent
                    } else {
                        ColorRole::Text
                    }));
                let day_events: Vec<&CalendarEvent> = self
                    .events
                    .iter()
                    .filter(|e| e.day == day)
                    .take(3)
                    .collect();
                if !day_events.is_empty() {
                    let dots = day_events.into_iter().fold(
                        Element::row(2.0).align(Align::Center),
                        |r, ev| {
                            r.push(
                                Element::new(Role::Generic, ev.title.clone())
                                    .width(6.0)
                                    .height(6.0)
                                    .radii([999.0; 4])
                                    .fill_role(ev.tone.stripe_role()),
                            )
                        },
                    );
                    cell = cell.push(dots);
                }
                if let Some(ref prefix) = self.day_action_prefix {
                    cell = cell.action(format!("{prefix}:{day}"));
                }
                week = week.push(cell);
                day += 1;
            }
            grid = grid.push(week);
        }
        grid
    }
}

/// 日期区间选择器(绑定 [`DateRangeState`],7 列月历网格高亮起止与区间)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DatePicker {
    /// 无障碍名。
    pub name: String,
    /// 年份。
    pub year: u32,
    /// 月份(1..=12)。
    pub month: u32,
    /// 选中区间状态快照。
    pub range: DateRangeState,
    /// 日期格点击行动前缀(`"{prefix}:{YYYYMMDD}"`)。
    pub action_prefix: Option<String>,
}

impl DatePicker {
    /// 新建月历日期区间选择器。
    #[must_use]
    pub fn new(name: impl Into<String>, year: u32, month: u32, range: &DateRangeState) -> Self {
        Self {
            name: name.into(),
            year,
            month: month.clamp(1, 12),
            range: range.clone(),
            action_prefix: None,
        }
    }
    /// 设置点击日期行动前缀。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }
    /// 展开为标题 + 星期头 + 7 列日期网格。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let header = Element::row(8.0)
            .justify(Justify::SpaceBetween)
            .push(
                Text::new(format!("{:04}-{:02}", self.year, self.month))
                    .color_role(ColorRole::Text),
            )
            .push(Text::caption("Range").color_role(ColorRole::TextMuted));
        let mut cal = calendar_grid_shell(
            self.name.clone(),
            header,
            ["M", "T", "W", "T", "F", "S", "S"],
            28.0,
            ColorRole::Surface,
        );
        let total = days_in_month(self.year, self.month);
        let mut day = 1u32;
        while day <= total {
            let mut week = Element::row(4.0);
            for _ in 0..7 {
                if day > total {
                    week = week.push(Element::new(Role::Generic, "").width(28.0).height(26.0));
                    continue;
                }
                let key = self.year * 10000 + self.month * 100 + day;
                let is_ep = self.range.start() == Some(key) || self.range.end() == Some(key);
                let in_r = self.range.contains(key);
                let mut cell = Element::new(
                    Role::Button,
                    format!("{:04}-{:02}-{day:02}", self.year, self.month),
                )
                .key(format!("d-{key}"))
                .width(28.0)
                .height(26.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .radii([6.0; 4])
                .fill_role(if is_ep {
                    ColorRole::Accent
                } else if in_r {
                    ColorRole::Info
                } else {
                    ColorRole::Background
                })
                .states(if is_ep || in_r {
                    AxStates::SELECTED
                } else {
                    AxStates::default()
                })
                .push(Text::caption(day.to_string()).color_role(if is_ep || in_r {
                    ColorRole::OnAccent
                } else {
                    ColorRole::Text
                }));
                if let Some(ref prefix) = self.action_prefix {
                    cell = cell.action(format!("{prefix}:{key}"));
                }
                week = week.push(cell);
                day += 1;
            }
            cal = cal.push(week);
        }
        cal
    }
}

/// 双滑块区间选择器(绑定 [`RangeSliderState`],接入 `DragTrack` 并钳制 `min_gap` 防止交叉)。
#[derive(Clone, Debug)]
pub struct RangeSlider {
    /// 无障碍名。
    pub name: String,
    /// 左值。
    pub low: f64,
    /// 右值。
    pub high: f64,
    /// 归一化 `(low_ratio, high_ratio)`。
    pub ratios: (f32, f32),
    /// 轨道宽(dp)。
    pub width: f32,
    /// 可选步进按钮行动前缀(`low_dec`/`low_inc`/`high_dec`/`high_inc`/`drag`)。
    pub action_prefix: Option<String>,
    state: RangeSliderState,
    drag_origin: Option<f32>,
    drag_origin_val: Option<f64>,
}

impl RangeSlider {
    /// 从 [`RangeSliderState`] 构造双滑块。
    #[must_use]
    pub fn from_state(name: impl Into<String>, state: &RangeSliderState) -> Self {
        let (l, h) = state.ratios();
        Self {
            name: name.into(),
            low: state.low(),
            high: state.high(),
            ratios: (l.clamp(0.0, 1.0) as f32, h.clamp(0.0, 1.0) as f32),
            width: 180.0,
            action_prefix: None,
            state: state.clone(),
            drag_origin: None,
            drag_origin_val: None,
        }
    }
    /// 设置轨道宽度(dp)。
    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = width.max(60.0);
        self
    }
    /// 设置微调按钮行动前缀。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }
    /// 应用累计手势拖拽至左(`is_low = true`)或右拇指,严格钳制 `min_gap` 禁止交叉,
    /// `Cancelled` 回退至拖拽起点值。
    pub fn apply_thumb_drag(
        &mut self,
        is_low: bool,
        outcome: &GestureOutcome,
        target: NodeId,
    ) -> Option<(GesturePhase, f64)> {
        let (base, cur_val) = if is_low {
            (self.ratios.0, self.state.low())
        } else {
            (self.ratios.1, self.state.high())
        };
        let (phase, next_ratio) = DragTrack::resolve_cumulative(
            &mut self.drag_origin,
            outcome,
            target,
            base,
            self.width,
        )?;
        let origin_val = match phase {
            GesturePhase::Began | GesturePhase::Changed => {
                *self.drag_origin_val.get_or_insert(cur_val)
            }
            GesturePhase::Ended | GesturePhase::Cancelled => {
                self.drag_origin_val.take().unwrap_or(cur_val)
            }
        };
        let target_val = if phase == GesturePhase::Cancelled {
            origin_val
        } else {
            let (l0, h0) = self.state.ratios();
            let span_ratio = (h0 - l0).abs();
            let (min, max) = if span_ratio > 1e-9 {
                let span = (self.state.high() - self.state.low()).abs() / span_ratio;
                let min = self.state.low() - l0 * span;
                (min, min + span)
            } else {
                (self.state.low(), self.state.high())
            };
            min + f64::from(next_ratio) * (max - min)
        };
        if is_low {
            let _ = self.state.set_low(target_val);
        } else {
            let _ = self.state.set_high(target_val);
        }
        self.low = self.state.low();
        self.high = self.state.high();
        let (l, h) = self.state.ratios();
        self.ratios = (l.clamp(0.0, 1.0) as f32, h.clamp(0.0, 1.0) as f32);
        Some((phase, if is_low { self.low } else { self.high }))
    }
    /// 展开为读数 + 双端高亮拖拽轨道(`DragTrack` + `EI-08`) + 可选步进按钮。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let left_pad = (self.width * self.ratios.0).round();
        let span_w = ((self.width * (self.ratios.1 - self.ratios.0)).round()).max(8.0);
        let right_pad = (self.width - left_pad - span_w).max(0.0);
        let fallback = self
            .action_prefix
            .as_deref()
            .map_or_else(|| format!("{}:drag", self.name), |p| format!("{p}:drag"));
        let mut track = Element::new(
            Role::Slider,
            format!("{} {:.0} to {:.0}", self.name, self.low, self.high),
        )
        .direction(Direction::Row)
        .align(Align::Center)
        .width(self.width)
        .height(12.0)
        .radii([6.0; 4])
        .fill_role(ColorRole::Border)
        .clip()
        .gesture(DragTrack::new(fallback.clone()).binding(), None, None)
        .push(Element::new(Role::Generic, "").width(left_pad).height(12.0))
        .push(
            Element::new(Role::Generic, "Selected range")
                .width(span_w)
                .height(12.0)
                .radii([6.0; 4])
                .fill_role(ColorRole::Accent),
        )
        .push(
            Element::new(Role::Generic, "")
                .width(right_pad)
                .height(12.0),
        );
        let mut header = Element::row(8.0)
            .justify(Justify::SpaceBetween)
            .push(Text::caption(self.name.clone()).color_role(ColorRole::Text))
            .push(
                Text::caption(format!("{:.0} – {:.0}", self.low, self.high))
                    .color_role(ColorRole::TextMuted),
            );
        if let Some(ref prefix) = self.action_prefix {
            track = track.action(fallback);
            header = header.push(
                Element::row(4.0)
                    .push(step_button(
                        "−",
                        format!("Decrease {} min", self.name),
                        22.0,
                        Some(format!("{prefix}:low_dec")),
                    ))
                    .push(step_button(
                        "+",
                        format!("Increase {} min", self.name),
                        22.0,
                        Some(format!("{prefix}:low_inc")),
                    ))
                    .push(step_button(
                        "−",
                        format!("Decrease {} max", self.name),
                        22.0,
                        Some(format!("{prefix}:high_dec")),
                    ))
                    .push(step_button(
                        "+",
                        format!("Increase {} max", self.name),
                        22.0,
                        Some(format!("{prefix}:high_inc")),
                    )),
            );
        }
        Element::column(6.0).push(header).push(track)
    }
}

impl_view_from!(CalendarView, DatePicker, RangeSlider);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::View;
    use crate::mount::{mount, sync_semantics};
    use forma_layout::Size;
    use forma_runtime::FrameEngine;

    #[test]
    fn calendar_view_renders_grid_events_and_day_actions() {
        let cal = CalendarView::new("Release Calendar", 2026, 12)
            .selected_day(Some(15))
            .events(vec![
                CalendarEvent::new(15, "Beta Freeze", BadgeTone::Warning),
                CalendarEvent::new(27, "Launch", BadgeTone::Success),
            ])
            .day_action_prefix("cal:day")
            .nav_actions("cal:prev", "cal:next");
        assert_eq!(cal.days_in_month(), 31);
        assert_eq!(CalendarView::new("Feb", 2024, 2).days_in_month(), 29);
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 400.0,
        });
        let mounted = mount(&mut engine, None, &View::from(cal)).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        assert!(mounted.semantics.iter().any(|s| s.role == Role::Grid));
        for act in ["cal:day:15", "cal:prev", "cal:next"] {
            assert!(mounted.actions.iter().any(|a| a.name == act));
        }
    }
}
