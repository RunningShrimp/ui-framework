//! 日期与区间选择控件(ADR-021 Wave 8B):`DatePicker`、`RangeSlider`。

use forma_design::dlp::DefaultPack;
use forma_design::{DateRangeState, RangeSliderState};
use forma_kernel::{AxStates, ColorRole, Role, Stroke};

use crate::view::{Align, Direction, Element, Justify, Text, View};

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

    fn days_in_month(&self) -> u32 {
        match self.month {
            2 => {
                let leap = (self.year.is_multiple_of(4) && !self.year.is_multiple_of(100))
                    || self.year.is_multiple_of(400);
                if leap { 29 } else { 28 }
            }
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        }
    }

    /// 展开为标题 + 星期头 + 7 列日期网格。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let mut cal = Element::new(Role::Grid, self.name.clone())
            .direction(Direction::Column)
            .with_gap(4.0)
            .padding(10.0)
            .radii([10.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .fill_role(ColorRole::Surface)
            .push(
                Element::row(8.0)
                    .justify(Justify::SpaceBetween)
                    .push(
                        Text::new(format!("{:04}-{:02}", self.year, self.month))
                            .color_role(ColorRole::Text),
                    )
                    .push(Text::caption("Range").color_role(ColorRole::TextMuted)),
            );
        let mut wd_row = Element::row(4.0);
        for d in ["M", "T", "W", "T", "F", "S", "S"] {
            wd_row = wd_row.push(
                Element::new(Role::Generic, "")
                    .width(28.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .push(Text::caption(d).color_role(ColorRole::TextMuted)),
            );
        }
        cal = cal.push(wd_row);

        let total = self.days_in_month();
        let mut day = 1u32;
        while day <= total {
            let mut week = Element::row(4.0);
            for _ in 0..7 {
                if day > total {
                    week = week.push(Element::new(Role::Generic, "").width(28.0).height(26.0));
                    continue;
                }
                let key = self.year * 10000 + self.month * 100 + day;
                let is_endpoint = self.range.start() == Some(key) || self.range.end() == Some(key);
                let in_range = self.range.contains(key);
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
                .fill_role(if is_endpoint {
                    ColorRole::Accent
                } else if in_range {
                    ColorRole::Info
                } else {
                    ColorRole::Background
                })
                .states(if is_endpoint || in_range {
                    AxStates::SELECTED
                } else {
                    AxStates::default()
                })
                .push(
                    Text::caption(day.to_string()).color_role(if is_endpoint || in_range {
                        ColorRole::OnAccent
                    } else {
                        ColorRole::Text
                    }),
                );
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

impl From<DatePicker> for View {
    fn from(value: DatePicker) -> Self {
        View::Element(value.to_element())
    }
}

/// 双滑块区间选择器(绑定 [`RangeSliderState`],防止左右拇指穿越)。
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
    /// 可选步进按钮行动前缀(`low_dec`/`low_inc`/`high_dec`/`high_inc`)。
    pub action_prefix: Option<String>,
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

    /// 展开为读数 + 双端高亮轨道 + 可选步进按钮。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let left_pad = (self.width * self.ratios.0).round();
        let span_w = ((self.width * (self.ratios.1 - self.ratios.0)).round()).max(8.0);
        let right_pad = (self.width - left_pad - span_w).max(0.0);
        let track = Element::new(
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
            let step_btn = |sym: &str, label: String, suffix: &str| {
                Element::new(Role::Button, label)
                    .width(22.0)
                    .height(22.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .radii([4.0; 4])
                    .border(Stroke {
                        width: 1.0,
                        color: tokens.colors.border,
                    })
                    .fill_role(ColorRole::Surface)
                    .action(format!("{prefix}:{suffix}"))
                    .push(Text::caption(sym).color_role(ColorRole::Text))
            };
            header = header.push(
                Element::row(4.0)
                    .push(step_btn(
                        "−",
                        format!("Decrease {} min", self.name),
                        "low_dec",
                    ))
                    .push(step_btn(
                        "+",
                        format!("Increase {} min", self.name),
                        "low_inc",
                    ))
                    .push(step_btn(
                        "−",
                        format!("Decrease {} max", self.name),
                        "high_dec",
                    ))
                    .push(step_btn(
                        "+",
                        format!("Increase {} max", self.name),
                        "high_inc",
                    )),
            );
        }
        Element::column(6.0).push(header).push(track)
    }
}

impl From<RangeSlider> for View {
    fn from(value: RangeSlider) -> Self {
        View::Element(value.to_element())
    }
}
