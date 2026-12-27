//! 复杂表单与区间输入无头状态机(ADR-021 Tier 1):
//! `DateRangeState`、`NumberInputState`、`RangeSliderState`、`ComboboxState`。

use alloc::string::String;
use alloc::vec::Vec;

/// 日期范围选择无头状态机(使用可比较的整数日键 `YYYYMMDD`,零外部时间库依赖)。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DateRangeState {
    start: Option<u32>,
    end: Option<u32>,
}

impl DateRangeState {
    /// 新建空日期区间。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 起始日键。
    #[must_use]
    pub fn start(&self) -> Option<u32> {
        self.start
    }

    /// 结束日键。
    #[must_use]
    pub fn end(&self) -> Option<u32> {
        self.end
    }

    /// 点击选择某日:首击设起点,次击设终点(逆序自动交换),已有完整区间时重置为新起点。
    pub fn pick(&mut self, day_key: u32) {
        match (self.start, self.end) {
            (None, _) | (Some(_), Some(_)) => {
                self.start = Some(day_key);
                self.end = None;
            }
            (Some(s), None) => {
                if day_key < s {
                    self.start = Some(day_key);
                    self.end = Some(s);
                } else {
                    self.end = Some(day_key);
                }
            }
        }
    }

    /// 某日是否处于选中区间内(闭区间)。
    #[must_use]
    pub fn contains(&self, day_key: u32) -> bool {
        match (self.start, self.end) {
            (Some(s), Some(e)) => (s..=e).contains(&day_key),
            (Some(s), None) => day_key == s,
            _ => false,
        }
    }

    /// 清空已选区间。
    pub fn clear(&mut self) {
        self.start = None;
        self.end = None;
    }
}

/// 数值步进输入无头状态机(钳制/步长/精度舍入,拒绝 NaN 与无穷)。
#[derive(Clone, Debug)]
pub struct NumberInputState {
    value: f64,
    min: f64,
    max: f64,
    step: f64,
    precision: u32,
}

impl NumberInputState {
    /// 新建数值输入状态(`min > max` 自动交换;`step <= 0` 回退为 `1.0`)。
    #[must_use]
    pub fn new(initial: f64, min: f64, max: f64, step: f64, precision: u32) -> Self {
        let (min, max) = if min <= max { (min, max) } else { (max, min) };
        let step = if step.is_finite() && step > 0.0 {
            step
        } else {
            1.0
        };
        let mut s = Self {
            value: min,
            min,
            max,
            step,
            precision,
        };
        let _ = s.set_value(initial);
        s
    }

    /// 当前数值。
    #[must_use]
    pub fn value(&self) -> f64 {
        self.value
    }

    /// 设定数值(拒绝非有限数,自动夹取并按 `precision` 舍入)。
    pub fn set_value(&mut self, value: f64) -> Option<f64> {
        if !value.is_finite() {
            return None;
        }
        let clamped = value.clamp(self.min, self.max);
        let factor = crate::math::powi_f64(10_f64, self.precision as i32);
        let rounded = crate::math::round_f64(clamped * factor) / factor;
        let final_val = rounded.clamp(self.min, self.max);
        if (final_val - self.value).abs() < f64::EPSILON {
            return None;
        }
        self.value = final_val;
        Some(self.value)
    }

    /// 按文本解析并更新(去除首尾空白);解析失败返回 `None`。
    pub fn parse_and_set(&mut self, text: &str) -> Option<f64> {
        let parsed: f64 = text.trim().parse().ok()?;
        self.set_value(parsed)
    }

    /// 增加一个步长。
    pub fn increment(&mut self) -> Option<f64> {
        self.set_value(self.value + self.step)
    }

    /// 减少一个步长。
    pub fn decrement(&mut self) -> Option<f64> {
        self.set_value(self.value - self.step)
    }
}

/// 双滑块区间选择无头状态机(防双拇指穿越 + 步长量化 + 最小间隔)。
#[derive(Clone, Debug)]
pub struct RangeSliderState {
    low: f64,
    high: f64,
    min: f64,
    max: f64,
    step: f64,
    min_gap: f64,
}

impl RangeSliderState {
    /// 新建区间滑杆状态机。
    #[must_use]
    pub fn new(min: f64, max: f64, step: f64, min_gap: f64) -> Self {
        let (min, max) = if min <= max { (min, max) } else { (max, min) };
        let step = if step.is_finite() && step > 0.0 {
            step
        } else {
            (max - min).max(1.0)
        };
        let min_gap = min_gap.max(0.0).min(max - min);
        Self {
            low: min,
            high: max,
            min,
            max,
            step,
            min_gap,
        }
    }

    /// 左拇指值。
    #[must_use]
    pub fn low(&self) -> f64 {
        self.low
    }

    /// 右拇指值。
    #[must_use]
    pub fn high(&self) -> f64 {
        self.high
    }

    /// 归一化区间比例 `(low_ratio, high_ratio)`。
    #[must_use]
    pub fn ratios(&self) -> (f64, f64) {
        let span = self.max - self.min;
        if span <= 0.0 {
            return (0.0, 0.0);
        }
        ((self.low - self.min) / span, (self.high - self.min) / span)
    }

    fn quantize(&self, value: f64) -> f64 {
        let clamped = value.clamp(self.min, self.max);
        let stepped =
            self.min + crate::math::round_f64((clamped - self.min) / self.step) * self.step;
        stepped.clamp(self.min, self.max)
    }

    /// 设置左拇指(禁止穿越 `high - min_gap`)。
    pub fn set_low(&mut self, value: f64) -> Option<f64> {
        if !value.is_finite() {
            return None;
        }
        let max_low = (self.high - self.min_gap).max(self.min);
        let q = self.quantize(value).min(max_low);
        if (q - self.low).abs() < f64::EPSILON {
            return None;
        }
        self.low = q;
        Some(self.low)
    }

    /// 设置右拇指(禁止穿越 `low + min_gap`)。
    pub fn set_high(&mut self, value: f64) -> Option<f64> {
        if !value.is_finite() {
            return None;
        }
        let min_high = (self.low + self.min_gap).min(self.max);
        let q = self.quantize(value).max(min_high);
        if (q - self.high).abs() < f64::EPSILON {
            return None;
        }
        self.high = q;
        Some(self.high)
    }
}

/// 可搜索下拉组合框无头状态机(关键词大小写不敏感过滤 + 高亮游标 + 选中值)。
#[derive(Clone, Debug)]
pub struct ComboboxState {
    options: Vec<String>,
    query: String,
    open: bool,
    highlighted: usize,
    selected: Option<usize>,
}

impl ComboboxState {
    /// 新建组合框状态机。
    #[must_use]
    pub fn new(options: Vec<String>) -> Self {
        Self {
            options,
            query: String::new(),
            open: false,
            highlighted: 0,
            selected: None,
        }
    }

    /// 当前查询串。
    #[must_use]
    pub fn query(&self) -> &str {
        &self.query
    }

    /// 下拉是否展开。
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// 当前高亮在过滤结果中的序号。
    #[must_use]
    pub fn highlighted(&self) -> usize {
        self.highlighted
    }

    /// 当前选中项在原始 `options` 中的下标。
    #[must_use]
    pub fn selected_index(&self) -> Option<usize> {
        self.selected
    }

    /// 过滤后的原始下标列表(保持原序)。
    #[must_use]
    pub fn filtered_indices(&self) -> Vec<usize> {
        let needle = self.query.to_ascii_lowercase();
        self.options
            .iter()
            .enumerate()
            .filter(|(_, opt)| needle.is_empty() || opt.to_ascii_lowercase().contains(&needle))
            .map(|(i, _)| i)
            .collect()
    }

    /// 展开下拉。
    pub fn open(&mut self) {
        self.open = true;
    }

    /// 关闭下拉。
    pub fn close(&mut self) {
        self.open = false;
    }

    /// 更新搜索词并重置高亮到首项。
    pub fn set_query(&mut self, query: impl Into<String>) {
        self.query = query.into();
        self.highlighted = 0;
        self.open = true;
    }

    /// 高亮下移一项(循环)。
    pub fn highlight_next(&mut self) {
        let len = self.filtered_indices().len();
        if len > 0 {
            self.highlighted = (self.highlighted + 1) % len;
        }
    }

    /// 高亮上移一项(循环)。
    pub fn highlight_prev(&mut self) {
        let len = self.filtered_indices().len();
        if len > 0 {
            self.highlighted = (self.highlighted + len - 1) % len;
        }
    }

    /// 提交当前高亮项并收起下拉;无匹配项返回 `None`。
    pub fn commit_highlighted(&mut self) -> Option<usize> {
        let filtered = self.filtered_indices();
        let &origin = filtered.get(self.highlighted)?;
        self.selected = Some(origin);
        self.query = self.options.get(origin).cloned().unwrap_or_default();
        self.open = false;
        Some(origin)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use alloc::vec;

    #[test]
    fn date_range_auto_swaps_and_resets_on_third_pick() {
        let mut r = DateRangeState::new();
        r.pick(20261220);
        r.pick(20261210);
        assert_eq!(r.start(), Some(20261210));
        assert_eq!(r.end(), Some(20261220));
        assert!(r.contains(20261215));
        assert!(!r.contains(20261225));
        r.pick(20261225);
        assert_eq!(r.start(), Some(20261225));
        assert_eq!(r.end(), None);
    }

    #[test]
    fn number_input_parses_rounds_and_clamps() {
        let mut n = NumberInputState::new(10.0, 0.0, 20.0, 0.5, 1);
        assert_eq!(n.parse_and_set(" 12.34 "), Some(12.3));
        assert_eq!(n.parse_and_set("bad"), None);
        assert_eq!(n.set_value(f64::INFINITY), None);
        assert_eq!(n.increment(), Some(12.8));
        assert_eq!(n.set_value(99.0), Some(20.0));
        assert_eq!(n.decrement(), Some(19.5));
    }

    #[test]
    fn range_slider_prevents_thumb_crossover() {
        let mut rs = RangeSliderState::new(0.0, 100.0, 5.0, 10.0);
        assert_eq!(rs.set_low(40.0), Some(40.0));
        assert_eq!(rs.set_high(60.0), Some(60.0));
        assert_eq!(rs.set_low(58.0), Some(50.0));
        assert_eq!(rs.set_high(45.0), None);
        assert_eq!(rs.high(), 60.0);
        assert_eq!(rs.ratios(), (0.5, 0.6));
    }

    #[test]
    fn combobox_filters_navigates_and_commits() {
        let mut cb = ComboboxState::new(vec![
            String::from("Alpha"),
            String::from("Beta"),
            String::from("Gamma"),
        ]);
        cb.set_query("a");
        assert_eq!(cb.filtered_indices(), vec![0, 1, 2]);
        cb.set_query("ma");
        assert_eq!(cb.filtered_indices(), vec![2]);
        assert_eq!(cb.commit_highlighted(), Some(2));
        assert_eq!(cb.selected_index(), Some(2));
        assert!(!cb.is_open());
    }
}
