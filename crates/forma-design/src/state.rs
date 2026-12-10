//! 交互原语的无头行为状态机(platform-dlp §3.2:Headless State Machine)。
//!
//! 状态机不触碰渲染与布局,只把输入事件转换为可观察状态变化与 AX 状态位;
//! 宿主(引擎/测试)负责把 `StateChange` 写回节点并触发重绘。

use crate::dlp::Tokens;
use crate::primitives::{SelectionMode, TriggerIntent};
use forma_kernel::{AxStates, EventType};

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

/// ActionTrigger 的视觉相位。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum ActionPhase {
    /// 静止。
    Idle,
    /// 指针悬停。
    Hovered,
    /// 按下(未抬起)。
    Pressed,
}

/// `ActionTrigger` 无头状态机(§3.2 第三族)。
#[derive(Clone, Debug)]
pub struct ActionTriggerState {
    intent: TriggerIntent,
    phase: ActionPhase,
    enabled: bool,
}

impl ActionTriggerState {
    /// 新触发器;`enabled=false` 时所有输入被忽略。
    #[must_use]
    pub fn new(intent: TriggerIntent) -> Self {
        Self {
            intent,
            phase: ActionPhase::Idle,
            enabled: true,
        }
    }

    /// 动作意图(皮肤层据此选强调色;本层只承载语义)。
    #[must_use]
    pub fn intent(&self) -> TriggerIntent {
        self.intent
    }

    /// 当前相位。
    #[must_use]
    pub fn phase(&self) -> ActionPhase {
        self.phase
    }

    /// 是否可交互。
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// 启用/禁用;禁用时强制回到静止相位。
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.phase = ActionPhase::Idle;
        }
    }

    /// 输入驱动:按下→Pressed;抬起/合成点击且处于 Pressed→Idle 并触发激活。
    /// 禁用时返回 `None`(EI-07:禁用控件不得经任何来源激活)。
    pub fn on_event(&mut self, event: EventType) -> Option<StateChange> {
        if !self.enabled {
            return None;
        }
        match event {
            EventType::PointerDown => {
                self.phase = ActionPhase::Pressed;
                Some(StateChange::PhaseChanged)
            }
            EventType::PointerUp | EventType::Click => {
                if self.phase == ActionPhase::Pressed {
                    self.phase = ActionPhase::Idle;
                    Some(StateChange::Activated)
                } else {
                    None
                }
            }
            EventType::KeyDown => {
                self.phase = ActionPhase::Idle;
                Some(StateChange::Activated)
            }
            _ => None,
        }
    }

    /// AX 状态位。
    #[must_use]
    pub fn ax_states(&self) -> AxStates {
        if self.enabled {
            AxStates::default()
        } else {
            AxStates::DISABLED
        }
    }
}

/// 选择控件(Checkbox / Radio)视觉标记的边长(px)——两个前端展开选择控件时共用。
pub const SELECTION_MARKER_PX: f32 = 16.0;

/// 选择控件禁用态标记色;设计令牌里没有对应的弱化色,故为固定值。
const DISABLED_MARKER: [u8; 4] = [200, 200, 200, 255];

/// 选择控件(Checkbox / Radio)视觉标记的取色规则——两个前端展开选择控件时的
/// 唯一定义:禁用最优先,其次已选取强调色,否则取表面色。
#[must_use]
pub fn selection_marker_rgba(tokens: &Tokens, checked: bool, disabled: bool) -> [u8; 4] {
    if disabled {
        DISABLED_MARKER
    } else if checked {
        tokens.colors.accent
    } else {
        tokens.colors.surface
    }
}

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

/// `SelectionControl` 无头状态机(布尔/单选/多选)。
#[derive(Clone, Debug)]
pub struct SelectionControlState {
    mode: SelectionMode,
    selected: alloc::collections::BTreeSet<u32>,
}

impl SelectionControlState {
    /// 新选择控件。
    #[must_use]
    pub fn new(mode: SelectionMode) -> Self {
        Self {
            mode,
            selected: alloc::collections::BTreeSet::new(),
        }
    }

    /// 选择模式。
    #[must_use]
    pub fn mode(&self) -> SelectionMode {
        self.mode
    }

    /// 切换第 `index` 项;返回是否发生变化。
    /// 单选模式下点击已选项不取消(M3 语义:单选必须保持一项)。
    pub fn toggle(&mut self, index: u32) -> bool {
        match self.mode {
            SelectionMode::Single => {
                if self.selected.contains(&index) {
                    return false;
                }
                self.selected.clear();
                self.selected.insert(index);
                true
            }
            SelectionMode::Multiple => {
                if self.selected.remove(&index) {
                    true
                } else {
                    self.selected.insert(index);
                    true
                }
            }
        }
    }

    /// 是否选中。
    #[must_use]
    pub fn is_selected(&self, index: u32) -> bool {
        self.selected.contains(&index)
    }

    /// 选中集合(有序)。
    #[must_use]
    pub fn selected(&self) -> alloc::vec::Vec<u32> {
        self.selected.iter().copied().collect()
    }

    /// 第 `index` 项的 AX 状态位(选中→CHECKED)。
    #[must_use]
    pub fn item_ax_states(&self, index: u32) -> AxStates {
        if self.is_selected(index) {
            AxStates::CHECKED
        } else {
            AxStates::default()
        }
    }
}

/// `SegmentedSelection` 无头状态机(单选组,循环导航)。
#[derive(Clone, Debug)]
pub struct SegmentedSelectionState {
    count: usize,
    selected: usize,
}

impl SegmentedSelectionState {
    /// 新建;`count==0` 时任何选择都无效。
    #[must_use]
    pub fn new(count: usize) -> Self {
        Self { count, selected: 0 }
    }

    /// 选中项(空集合恒 0)。
    #[must_use]
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// 直接选择;越界饱和到末尾,空集合返回 `None`。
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

    /// 循环到下一段。
    pub fn next_segment(&mut self) -> Option<usize> {
        if self.count == 0 {
            return None;
        }
        self.selected = (self.selected + 1) % self.count;
        Some(self.selected)
    }

    /// 循环到上一段。
    pub fn prev_segment(&mut self) -> Option<usize> {
        if self.count == 0 {
            return None;
        }
        self.selected = (self.selected + self.count - 1) % self.count;
        Some(self.selected)
    }
}

/// `TextField` 无头状态机(插入/退格/光标;IME 提交后的文本经 `insert` 进入)。
#[derive(Clone, Debug)]
pub struct TextFieldState {
    value: String,
    caret: usize,
    max_len: usize,
}

impl TextFieldState {
    /// 新建输入框;`max_len` 为字符上限(0 表示不限制)。
    #[must_use]
    pub fn new(max_len: usize) -> Self {
        Self {
            value: String::new(),
            caret: 0,
            max_len,
        }
    }

    /// 当前文本。
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }

    /// 光标字节偏移(始终落在字符边界上)。
    #[must_use]
    pub fn caret(&self) -> usize {
        self.caret
    }

    /// 字符数。
    #[must_use]
    pub fn char_count(&self) -> usize {
        self.value.chars().count()
    }

    /// 在光标处插入文本;超出上限截断;返回是否变化。
    pub fn insert(&mut self, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        let room = if self.max_len == 0 {
            usize::MAX
        } else {
            self.max_len.saturating_sub(self.char_count())
        };
        let take = text.chars().take(room).collect::<String>();
        if take.is_empty() {
            return false;
        }
        self.value.insert_str(self.caret, &take);
        self.caret += take.len();
        true
    }

    /// 删除光标前一个字符;返回是否变化。
    pub fn backspace(&mut self) -> bool {
        let Some(prev) = self.value[..self.caret].char_indices().next_back() else {
            return false;
        };
        self.value.replace_range(prev.0..self.caret, "");
        self.caret = prev.0;
        true
    }

    /// 移动光标到字节偏移(饱和到 [0, len] 且回退到字符边界)。
    pub fn set_caret(&mut self, byte_index: usize) {
        let mut index = byte_index.min(self.value.len());
        while index > 0 && !self.value.is_char_boundary(index) {
            index -= 1;
        }
        self.caret = index;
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
        let stepped = self.min + ((clamped - self.min) / self.step).round() * self.step;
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

/// `TransientFeedback` 轻状态(3s 计时由宿主负责,M1 只承载状态)。
#[derive(Clone, Debug)]
pub struct TransientFeedbackState {
    visible: bool,
    undo_available: bool,
}

impl TransientFeedbackState {
    /// 新建(隐藏)。
    #[must_use]
    pub fn new() -> Self {
        Self {
            visible: false,
            undo_available: false,
        }
    }

    /// 展示;`undo` 表示附带 Undo 动作。
    pub fn show(&mut self, undo: bool) -> bool {
        let changed = !self.visible || self.undo_available != undo;
        self.visible = true;
        self.undo_available = undo;
        changed
    }

    /// 收起;返回是否变化。
    pub fn dismiss(&mut self) -> bool {
        if !self.visible {
            return false;
        }
        self.visible = false;
        self.undo_available = false;
        true
    }

    /// 是否可见。
    #[must_use]
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// 是否提供 Undo。
    #[must_use]
    pub fn has_undo(&self) -> bool {
        self.undo_available
    }
}

impl Default for TransientFeedbackState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::dlp::{DefaultPack, DesignLanguagePack};

    #[test]
    fn enabled_action_fires_once_from_press_to_release() {
        let mut s = ActionTriggerState::new(TriggerIntent::Primary);
        assert_eq!(
            s.on_event(EventType::PointerDown),
            Some(StateChange::PhaseChanged)
        );
        assert_eq!(s.phase(), ActionPhase::Pressed);
        assert_eq!(
            s.on_event(EventType::PointerUp),
            Some(StateChange::Activated)
        );
        assert_eq!(s.phase(), ActionPhase::Idle);
        assert_eq!(s.on_event(EventType::PointerUp), None);
    }

    #[test]
    fn disabled_action_ignores_every_input_source() {
        let mut s = ActionTriggerState::new(TriggerIntent::Primary);
        s.set_enabled(false);
        assert_eq!(s.on_event(EventType::PointerDown), None);
        assert_eq!(s.on_event(EventType::Click), None);
        assert_eq!(s.on_event(EventType::KeyDown), None);
        assert!(s.ax_states().intersects(AxStates::DISABLED));
    }

    #[test]
    fn single_selection_keeps_one_item_and_never_deselects() {
        let mut s = SelectionControlState::new(SelectionMode::Single);
        assert!(s.toggle(1));
        assert!(!s.toggle(1));
        assert!(s.is_selected(1));
        assert!(s.toggle(2));
        assert!(!s.is_selected(1));
        assert!(s.is_selected(2));
    }

    #[test]
    fn multiple_selection_toggles_items_independently() {
        let mut s = SelectionControlState::new(SelectionMode::Multiple);
        assert!(s.toggle(3));
        assert!(s.toggle(5));
        assert_eq!(s.selected(), vec![3, 5]);
        assert!(s.toggle(3));
        assert_eq!(s.selected(), vec![5]);
        assert!(s.item_ax_states(5).intersects(AxStates::CHECKED));
    }

    #[test]
    fn segmented_selection_saturates_and_cycles() {
        let mut s = SegmentedSelectionState::new(3);
        assert_eq!(s.select(99), Some(2));
        assert_eq!(s.next_segment(), Some(0));
        assert_eq!(s.prev_segment(), Some(2));
        assert_eq!(SegmentedSelectionState::new(0).next_segment(), None);
    }

    #[test]
    fn text_field_truncates_at_char_limit_and_keeps_boundaries() {
        let mut s = TextFieldState::new(4);
        assert!(s.insert("ab"));
        assert!(s.insert("éééé"));
        assert_eq!(s.char_count(), 4);
        assert_eq!(s.value(), "abéé");
        assert!(s.backspace());
        assert_eq!(s.value(), "abé");
        s.set_caret(2);
        assert_eq!(s.caret(), 2);
    }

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
    fn transient_feedback_undo_stays_until_dismiss() {
        let mut s = TransientFeedbackState::new();
        assert!(s.show(true));
        assert!(s.has_undo());
        assert!(!s.show(true));
        assert!(s.dismiss());
        assert!(!s.has_undo());
    }

    #[test]
    fn selection_marker_prefers_disabled_then_checked() {
        let tokens = DefaultPack.tokens();
        assert_eq!(
            selection_marker_rgba(&tokens, false, false),
            tokens.colors.surface
        );
        assert_eq!(
            selection_marker_rgba(&tokens, true, false),
            tokens.colors.accent
        );
        assert_eq!(
            selection_marker_rgba(&tokens, true, true),
            [200, 200, 200, 255]
        );
        assert_eq!(
            selection_marker_rgba(&tokens, false, true),
            [200, 200, 200, 255]
        );
        assert_eq!(SELECTION_MARKER_PX, 16.0);
        assert_eq!(selection_label_rgba(&tokens, false), tokens.colors.text);
        assert_eq!(
            selection_label_rgba(&tokens, true),
            tokens.colors.text_muted
        );
    }
}
