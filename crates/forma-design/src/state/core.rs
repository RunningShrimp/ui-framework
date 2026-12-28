//! 核心无头交互原语状态机(platform-dlp §3.2)。

use crate::dlp::Tokens;
use forma_kernel::AxStates;

/// 状态机可观察变化。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum StateChange {
    /// 视觉相位变化(hover/press 等)。
    PhaseChanged,
    /// 原语被激活(点击/回车)。
    Activated,
    /// 值/选中项变化。
    ValueChanged,
    /// 展开/收起变化。
    OpenChanged,
}

/// 选择控件(Checkbox / Radio)视觉标记的边长(px)——两个前端展开选择控件时共用。
pub const SELECTION_MARKER_PX: f32 = 16.0;

/// 选择控件(Checkbox / Radio)标签的取色规则——两个前端展开选择控件时的
/// 唯一定义:禁用取次要文字色,否则取正文色。
#[must_use]
pub fn selection_label_rgba(tokens: &Tokens, disabled: bool) -> [u8; 4] {
    if disabled {
        tokens.colors.text_muted
    } else {
        tokens.colors.text
    }
}

/// `Slider` 无头状态机(步长量化 + 区间夹取)。
#[derive(Clone, Debug)]
pub struct SliderState {
    value: f64,
    min: f64,
    max: f64,
    step: f64,
}

impl SliderState {
    /// 新建滑杆;`step<=0` 归一化为整个区间,`min>max` 自动交换。
    #[must_use]
    pub fn new(min: f64, max: f64, step: f64) -> Self {
        let (min, max) = if min <= max { (min, max) } else { (max, min) };
        let step = if step > 0.0 { step } else { max - min };
        Self {
            value: min,
            min,
            max,
            step,
        }
    }

    /// 当前值。
    #[must_use]
    pub fn value(&self) -> f64 {
        self.value
    }

    /// 区间比例(0..=1;空区间返回 0)。
    #[must_use]
    pub fn ratio(&self) -> f64 {
        if self.max <= self.min {
            0.0
        } else {
            (self.value - self.min) / (self.max - self.min)
        }
    }

    /// 设定值:NaN 拒绝,越界夹取,按步长量化(相对 min)。
    pub fn set_value(&mut self, value: f64) -> Option<f64> {
        if value.is_nan() {
            return None;
        }
        let clamped = value.clamp(self.min, self.max);
        let stepped =
            self.min + crate::math::round_f64((clamped - self.min) / self.step) * self.step;
        let quantized = stepped.clamp(self.min, self.max);
        if (quantized - self.value).abs() < f64::EPSILON {
            return None;
        }
        self.value = quantized;
        Some(self.value)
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

/// `Tabs` / `DestinationSet` 空态头状态机(集合内单选 + SELECTED 标志)。
#[derive(Clone, Debug)]
pub struct TabsState {
    count: usize,
    selected: usize,
}

impl TabsState {
    /// 新建页签集合。
    #[must_use]
    pub fn new(count: usize) -> Self {
        Self { count, selected: 0 }
    }

    /// 当前页签。
    #[must_use]
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// 选择页签;越界饱和,空集合返回 `None`。
    pub fn select(&mut self, index: usize) -> Option<usize> {
        if self.count == 0 {
            return None;
        }
        let clamped = index.min(self.count - 1);
        if clamped == self.selected {
            return None;
        }
        self.selected = clamped;
        Some(self.selected)
    }

    /// 第 `index` 页的 AX 状态位(当前页→SELECTED)。
    #[must_use]
    pub fn item_ax_states(&self, index: usize) -> AxStates {
        if index == self.selected {
            AxStates::SELECTED
        } else {
            AxStates::default()
        }
    }
}

/// `ModalPresentation` / `AnchoredOverlay` 无头状态机(含焦点回交)。
#[derive(Clone, Debug)]
pub struct OverlayState {
    open: bool,
    focus_return_pending: bool,
}

impl OverlayState {
    /// 新建浮层(关闭态)。
    #[must_use]
    pub fn new() -> Self {
        Self {
            open: false,
            focus_return_pending: false,
        }
    }

    /// 是否展开。
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// 展开;返回是否变化。
    pub fn open(&mut self) -> bool {
        if self.open {
            return false;
        }
        self.open = true;
        true
    }

    /// 关闭并登记"焦点回交触发源"(取走后清零)。
    pub fn dismiss(&mut self) -> bool {
        if !self.open {
            return false;
        }
        self.open = false;
        self.focus_return_pending = true;
        true
    }

    /// 取走一次性焦点回交请求。
    pub fn take_focus_return(&mut self) -> bool {
        let pending = self.focus_return_pending;
        self.focus_return_pending = false;
        pending
    }
}

impl Default for OverlayState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::dlp::pack_spec;

    #[test]
    fn slider_quantizes_to_step_and_clamps() {
        let mut s = SliderState::new(0.0, 10.0, 0.5);
        assert_eq!(s.set_value(3.3), Some(3.5));
        assert_eq!(s.set_value(99.0), Some(10.0));
        assert_eq!(s.set_value(-1.0), Some(0.0));
        assert_eq!(s.set_value(f64::NAN), None);
        assert!((s.ratio() - 0.0).abs() < f64::EPSILON);
    }

    #[test]
    fn tabs_mark_selected_page_in_ax_states() {
        let mut s = TabsState::new(3);
        assert_eq!(s.select(2), Some(2));
        assert!(s.item_ax_states(2).intersects(AxStates::SELECTED));
        assert!(s.item_ax_states(0).is_empty());
        assert_eq!(TabsState::new(0).select(0), None);
    }

    #[test]
    fn overlay_focus_return_is_one_shot() {
        let mut s = OverlayState::new();
        assert!(s.open());
        assert!(!s.open());
        assert!(s.dismiss());
        assert!(s.take_focus_return());
        assert!(!s.take_focus_return());
        assert!(!s.dismiss());
    }

    #[test]
    fn selection_label_prefers_disabled_color() {
        let tokens = pack_spec("default").expect("default spec").tokens();
        assert_eq!(SELECTION_MARKER_PX, 16.0);
        assert_eq!(selection_label_rgba(&tokens, false), tokens.colors.text);
        assert_eq!(
            selection_label_rgba(&tokens, true),
            tokens.colors.text_muted
        );
    }
}
