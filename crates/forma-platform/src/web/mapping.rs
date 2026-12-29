//! 平台事件 → 引擎输入的纯映射(壳层 M5)。
//!
//! 平台无关:DOM 事件的字段(相对画布的 CSS px、滚轮增量)由平台后端解包后
//! 交给本模块构造 [`EngineInput`],便于宿主侧单测与跨平台复用。
//!
//! 规范锚点:core-engine §4.1 P0(输入源)、EI-07(输入来源 HITL 分流)。

use forma_kernel::{
    EventType, InputSource, Key, KeyModifiers, PointerButton, TouchBatch, TouchPoint,
};
use forma_runtime::{EngineInput, Point};

/// 将 DOM `MouseEvent.button` 编号映射为跨端 [`PointerButton`]。
#[must_use]
pub const fn pointer_button(button: i16) -> PointerButton {
    match button {
        1 => PointerButton::Middle,
        2 => PointerButton::Secondary,
        3 => PointerButton::Back,
        4 => PointerButton::Forward,
        _ => PointerButton::Primary,
    }
}

/// 将 DOM 修饰键布尔组映射为跨端 [`KeyModifiers`]。
#[must_use]
pub const fn key_modifiers(shift: bool, ctrl: bool, alt: bool, meta: bool) -> KeyModifiers {
    let mut bits = KeyModifiers::NONE;
    if shift {
        bits |= KeyModifiers::SHIFT;
    }
    if ctrl {
        bits |= KeyModifiers::CTRL;
    }
    if alt {
        bits |= KeyModifiers::ALT;
    }
    if meta {
        bits |= KeyModifiers::META;
    }
    KeyModifiers::from_bits(bits)
}

/// 将多指触控切片封装为有界 [`TouchBatch`]（最多 10 点）。
#[must_use]
pub fn touch_batch(points: &[TouchPoint]) -> TouchBatch {
    TouchBatch::from_slice(points)
}

/// 指针/点击类输入(坐标取事件相对画布的 CSS px;逻辑 px 与布局单位一致)。
#[must_use]
pub fn pointer(event_type: EventType, x: f64, y: f64) -> EngineInput {
    EngineInput {
        event_type,
        source: InputSource::Human,
        at: Point {
            x: x as f32,
            y: y as f32,
        },
        delta: 0.0,
        key: None,
        shift: false,
    }
}

/// 滚轮输入(垂直增量 px,符号沿用 DOM:`deltaY` 为正表示向下滚动)。
#[must_use]
pub fn wheel(x: f64, y: f64, delta_y: f64) -> EngineInput {
    EngineInput {
        event_type: EventType::Wheel,
        source: InputSource::Human,
        at: Point {
            x: x as f32,
            y: y as f32,
        },
        delta: delta_y as f32,
        key: None,
        shift: false,
    }
}

/// 键盘输入(无坐标;焦点路由在 P0,键盘类事件落焦点或根)。
///
/// `key` 为平台键位映射(`None` 表示未映射键,引擎只做焦点回退);
/// `shift` 参与 Tab 反向遍历(§2.2-4)。
#[must_use]
pub fn key(event_type: EventType, key: Option<Key>, shift: bool) -> EngineInput {
    EngineInput {
        event_type,
        source: InputSource::Human,
        at: Point { x: 0.0, y: 0.0 },
        delta: 0.0,
        key,
        shift,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn pointer_maps_coordinates_and_marks_human_source() {
        let input = pointer(EventType::PointerDown, 12.5, 40.25);
        assert_eq!(input.event_type, EventType::PointerDown);
        assert_eq!(input.source, InputSource::Human);
        assert_eq!(input.at.x, 12.5);
        assert_eq!(input.at.y, 40.25);
        assert_eq!(input.delta, 0.0);
    }

    #[test]
    fn wheel_carries_delta_and_position() {
        let input = wheel(30.0, 60.0, -48.0);
        assert_eq!(input.event_type, EventType::Wheel);
        assert_eq!(input.at.x, 30.0);
        assert_eq!(input.at.y, 60.0);
        assert_eq!(input.delta, -48.0);
    }

    #[test]
    fn key_lands_at_origin_without_delta() {
        let input = key(EventType::KeyDown, Some(Key::Tab), true);
        assert_eq!(input.key, Some(Key::Tab));
        assert!(input.shift);
        assert_eq!(input.event_type, EventType::KeyDown);
        assert_eq!(input.at.x, 0.0);
        assert_eq!(input.at.y, 0.0);
        assert_eq!(input.delta, 0.0);
    }

    #[test]
    fn dom_pointer_button_modifiers_and_touch_batch_map_cleanly() {
        assert_eq!(pointer_button(0), PointerButton::Primary);
        assert_eq!(pointer_button(2), PointerButton::Secondary);
        assert_eq!(pointer_button(1), PointerButton::Middle);
        assert_eq!(
            key_modifiers(true, true, false, true).bits(),
            KeyModifiers::SHIFT | KeyModifiers::CTRL | KeyModifiers::META
        );
        let pts: Vec<TouchPoint> = (0..12)
            .map(|id| TouchPoint {
                id,
                x: id as f32,
                y: 0.0,
                pressure: 1.0,
            })
            .collect();
        assert_eq!(touch_batch(&pts).len(), 10);
    }
}
