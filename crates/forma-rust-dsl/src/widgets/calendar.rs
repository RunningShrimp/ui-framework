//! 月历视图控件(`CalendarEvent`、`CalendarView`, ADR-021 Wave 8C)。

use forma_design::dlp::DefaultPack;
use forma_kernel::{AxStates, ColorRole, Role, Stroke};

use crate::view::{Align, Direction, Element, Justify, Text, View};
use crate::widgets::display::BadgeTone;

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

/// 月历网格视图(`CalendarView`: 月头 + 7 列日期网格 + 事件圆点/胶囊标记 + 点击行动)。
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
        match self.month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => {
                let leap = (self.year % 4 == 0 && self.year % 100 != 0) || self.year % 400 == 0;
                if leap { 29 } else { 28 }
            }
            _ => 30,
        }
    }

    /// 展开为 `Role::Grid` 月历面板。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let month_title = format!("{}-{:02}", self.year, self.month);
        let mut prev_btn = Element::new(Role::Button, format!("{} Previous Month", self.name))
            .padding_xy(6.0, 2.0)
            .radii([4.0; 4])
            .fill_role(ColorRole::Surface)
            .push(Text::caption("<").color_role(ColorRole::Text));
        if let Some(ref action) = self.prev_action {
            prev_btn = prev_btn.action(action.clone());
        }
        let mut next_btn = Element::new(Role::Button, format!("{} Next Month", self.name))
            .padding_xy(6.0, 2.0)
            .radii([4.0; 4])
            .fill_role(ColorRole::Surface)
            .push(Text::caption(">").color_role(ColorRole::Text));
        if let Some(ref action) = self.next_action {
            next_btn = next_btn.action(action.clone());
        }
        let header = Element::row(8.0)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .push(prev_btn)
            .push(Text::new(month_title).color_role(ColorRole::Text))
            .push(next_btn);

        let weekdays = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];
        let mut weekday_row = Element::row(4.0);
        for wd in weekdays {
            weekday_row = weekday_row.push(
                Element::new(Role::Generic, wd)
                    .width(40.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .push(Text::caption(wd).color_role(ColorRole::TextMuted)),
            );
        }

        let mut grid = Element::new(Role::Grid, self.name.clone())
            .direction(Direction::Column)
            .with_gap(6.0)
            .padding(10.0)
            .radii([8.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .fill_role(ColorRole::Background)
            .push(header)
            .push(weekday_row);

        let days = self.days_in_month();
        let mut day = 1u32;
        while day <= days {
            let mut week = Element::row(4.0);
            for _ in 0..7 {
                if day > days {
                    break;
                }
                let is_sel = self.selected_day == Some(day);
                let day_events: Vec<&CalendarEvent> =
                    self.events.iter().filter(|e| e.day == day).collect();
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
                if !day_events.is_empty() {
                    let mut dots = Element::row(2.0).align(Align::Center);
                    for ev in day_events.iter().take(3) {
                        dots = dots.push(
                            Element::new(Role::Generic, ev.title.clone())
                                .width(6.0)
                                .height(6.0)
                                .radii([999.0; 4])
                                .fill_role(ev.tone.stripe_role()),
                        );
                    }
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

impl From<CalendarView> for View {
    fn from(value: CalendarView) -> Self {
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
        let feb_leap = CalendarView::new("Feb", 2024, 2);
        assert_eq!(feb_leap.days_in_month(), 29);

        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 400.0,
        });
        let mounted = mount(&mut engine, None, &View::from(cal)).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        assert!(mounted.semantics.iter().any(|s| s.role == Role::Grid));
        assert!(mounted.actions.iter().any(|a| a.name == "cal:day:15"));
        assert!(mounted.actions.iter().any(|a| a.name == "cal:prev"));
        assert!(mounted.actions.iter().any(|a| a.name == "cal:next"));
    }
}
