//! 平台事件 → 引擎输入的纯映射(壳层 M5)。
//!
//! 平台无关:DOM 事件的字段(相对画布的 CSS px、滚轮增量)由平台后端解包后
//! 交给本模块构造 [`EngineInput`],便于宿主侧单测与跨平台复用。
//!
//! 规范锚点:core-engine §4.1 P0(输入源)、EI-07(输入来源 HITL 分流)。

use forma_kernel::{EventType, InputSource, Key};
use forma_layout::Point;
use forma_runtime::EngineInput;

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
}
