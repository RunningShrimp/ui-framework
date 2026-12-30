//! 平台事件 → 壳层/引擎事件的安全翻译(ADR-008 §3)。
//!
//! 平台后端只负责把 Cocoa/Windows 事件转成 [`NativeEvent`];本模块完成纯安全的
//! 语义映射:窗口生命周期 → [`ShellEvent`],指针/键/滚轮 → [`EngineInput`]。
//! 窗口句柄由壳层在 `open` 时分配,`Open` 事件只携带规格。

use crate::{EngineInput, ExtendedEngineInput};
use forma_kernel::{
    EventType, InputSource, Key, Modifiers, MouseButton, PointerKind, PointerSample, ScrollDelta,
    ScrollPhase,
};
use forma_layout::Point;

use crate::{ShellEvent, WindowId, WindowSpec};

/// 平台键盘键位(与内核 [`Key`] 一一对应;M7.1 覆盖焦点遍历与激活所需键)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NativeKey {
    /// Tab(焦点下一项;Shift 组合反向)。
    Tab,
    /// Enter(激活焦点)。
    Enter,
    /// Space(激活焦点)。
    Space,
    /// Escape(预留:取消/关闭浮层)。
    Escape,
    /// ↑。
    ArrowUp,
    /// ↓。
    ArrowDown,
    /// ←。
    ArrowLeft,
    /// →。
    ArrowRight,
    /// Backspace(向前删除)。
    Backspace,
    /// Delete(向后删除)。
    Delete,
    /// Home(行首)。
    Home,
    /// End(行尾)。
    End,
}

impl NativeKey {
    /// 映射到内核键位(core-engine §2.2-4)。
    #[must_use]
    pub fn to_kernel(self) -> Key {
        match self {
            Self::Tab => Key::Tab,
            Self::Enter => Key::Enter,
            Self::Space => Key::Space,
            Self::Escape => Key::Escape,
            Self::ArrowUp => Key::ArrowUp,
            Self::ArrowDown => Key::ArrowDown,
            Self::ArrowLeft => Key::ArrowLeft,
            Self::ArrowRight => Key::ArrowRight,
            Self::Backspace => Key::Backspace,
            Self::Delete => Key::Delete,
            Self::Home => Key::Home,
            Self::End => Key::End,
        }
    }
}

/// 平台事件(后端输出的统一形状,与平台 API 解耦)。
#[derive(Clone, Debug, PartialEq)]
pub enum NativeEvent {
    /// 打开窗口(壳层分配句柄)。
    Open {
        /// 窗口标题。
        title: String,
        /// 逻辑宽(px)。
        width: u32,
        /// 逻辑高(px)。
        height: u32,
        /// 缩放因子。
        scale_factor: f32,
    },
    /// 窗口尺寸变化。
    Resize {
        /// 窗口句柄。
        id: WindowId,
        /// 逻辑宽(px)。
        width: u32,
        /// 逻辑高(px)。
        height: u32,
        /// 缩放因子。
        scale_factor: f32,
    },
    /// 缩放因子变化(高 DPI 屏迁移)。
    Scale {
        /// 窗口句柄。
        id: WindowId,
        /// 缩放因子。
        scale_factor: f32,
    },
    /// 焦点获得/失去。
    Focus {
        /// 窗口句柄。
        id: WindowId,
        /// 是否获得焦点。
        focused: bool,
    },
    /// 重绘请求。
    Redraw {
        /// 窗口句柄。
        id: WindowId,
    },
    /// 用户关闭窗口。
    Close {
        /// 窗口句柄。
        id: WindowId,
    },
    /// 指针按下。
    PointerPressed {
        /// 窗口句柄。
        id: WindowId,
        /// 视口 x(逻辑 px)。
        x: f32,
        /// 视口 y(逻辑 px)。
        y: f32,
    },
    /// 指针抬起。
    PointerReleased {
        /// 窗口句柄。
        id: WindowId,
        /// 视口 x(逻辑 px)。
        x: f32,
        /// 视口 y(逻辑 px)。
        y: f32,
    },
    /// 指针移动。
    PointerMoved {
        /// 窗口句柄。
        id: WindowId,
        /// 视口 x(逻辑 px)。
        x: f32,
        /// 视口 y(逻辑 px)。
        y: f32,
    },
    /// 滚轮(垂直增量)。
    Wheel {
        /// 窗口句柄。
        id: WindowId,
        /// 视口 x(逻辑 px)。
        x: f32,
        /// 视口 y(逻辑 px)。
        y: f32,
        /// 垂直增量(px,ADR-007)。
        delta_y: f32,
    },
    /// 键盘按下。
    KeyPressed {
        /// 窗口句柄。
        id: WindowId,
        /// 键位。
        key: NativeKey,
        /// Shift 组合(Shift+Tab 反向遍历焦点,M6)。
        shift: bool,
    },
    /// 键盘抬起。
    KeyReleased {
        /// 窗口句柄。
        id: WindowId,
        /// 键位。
        key: NativeKey,
        /// Shift 组合。
        shift: bool,
    },
    /// 无损多模态指针/触控/手写笔事件（`SPEC-V4-04-R1`）。
    Pointer {
        /// 窗口句柄。
        id: WindowId,
        /// 指针事件类型（`PointerDown`/`PointerMove`/`PointerUp`）。
        event_type: EventType,
        /// 完整指针采样。
        sample: PointerSample,
        /// 4 位结构化修饰键快照。
        modifiers: Modifiers,
    },
    /// 系统取消指定指针跟踪（不合成 `PointerUp`/`Click`）。
    PointerCancel {
        /// 窗口句柄。
        id: WindowId,
        /// 被取消的指针 ID。
        pointer_id: u32,
    },
    /// 无损双轴滚动/动量阶段事件（`+dx` 向右、`+dy` 向下）。
    Scroll {
        /// 窗口句柄。
        id: WindowId,
        /// 视口 x(逻辑 px)。
        x: f32,
        /// 视口 y(逻辑 px)。
        y: f32,
        /// 双轴增量与阶段。
        delta: ScrollDelta,
        /// 4 位结构化修饰键快照。
        modifiers: Modifiers,
    },
    /// 无损 4 修饰键键盘事件。
    Key {
        /// 窗口句柄。
        id: WindowId,
        /// 键位。
        key: NativeKey,
        /// `true` 为按下，`false` 为抬起。
        pressed: bool,
        /// 4 位结构化修饰键快照。
        modifiers: Modifiers,
    },
}

/// 事件携带的窗口句柄(`Open` 无句柄)。
#[must_use]
pub fn event_id(event: &NativeEvent) -> Option<WindowId> {
    match *event {
        NativeEvent::Open { .. } => None,
        NativeEvent::Resize { id, .. }
        | NativeEvent::Scale { id, .. }
        | NativeEvent::Focus { id, .. }
        | NativeEvent::Redraw { id }
        | NativeEvent::Close { id }
        | NativeEvent::PointerPressed { id, .. }
        | NativeEvent::PointerReleased { id, .. }
        | NativeEvent::PointerMoved { id, .. }
        | NativeEvent::Wheel { id, .. }
        | NativeEvent::KeyPressed { id, .. }
        | NativeEvent::KeyReleased { id, .. }
        | NativeEvent::Pointer { id, .. }
        | NativeEvent::PointerCancel { id, .. }
        | NativeEvent::Scroll { id, .. }
        | NativeEvent::Key { id, .. } => Some(id),
    }
}

/// 打开窗口的规格(仅 `Open` 生效)。
#[must_use]
pub fn window_spec(event: &NativeEvent) -> Option<WindowSpec> {
    match *event {
        NativeEvent::Open {
            ref title,
            width,
            height,
            scale_factor,
        } => {
            let mut spec = WindowSpec::new(title.clone(), width, height);
            spec.scale_factor = scale_factor;
            Some(spec)
        }
        _ => None,
    }
}

/// 翻译为壳层事件;指针/键/滚轮是引擎输入,不属于壳层事件。
#[must_use]
pub fn shell_event(event: &NativeEvent) -> Option<ShellEvent> {
    match *event {
        NativeEvent::Resize {
            id,
            width,
            height,
            scale_factor,
        } => Some(ShellEvent::Resized {
            id,
            width,
            height,
            scale_factor,
        }),
        NativeEvent::Scale { id, scale_factor } => {
            Some(ShellEvent::ScaleChanged { id, scale_factor })
        }
        NativeEvent::Focus { id, focused } => Some(ShellEvent::FocusChanged { id, focused }),
        NativeEvent::Redraw { id } => Some(ShellEvent::RedrawRequested { id }),
        NativeEvent::Close { id } => Some(ShellEvent::CloseRequested { id }),
        NativeEvent::Open { .. }
        | NativeEvent::PointerPressed { .. }
        | NativeEvent::PointerReleased { .. }
        | NativeEvent::PointerMoved { .. }
        | NativeEvent::Wheel { .. }
        | NativeEvent::KeyPressed { .. }
        | NativeEvent::KeyReleased { .. }
        | NativeEvent::Pointer { .. }
        | NativeEvent::PointerCancel { .. }
        | NativeEvent::Scroll { .. }
        | NativeEvent::Key { .. } => None,
    }
}

/// 翻译为引擎输入;壳层生命周期事件与取消事件返回 `None`。
#[must_use]
pub fn input_event(event: &NativeEvent) -> Option<EngineInput> {
    fn make(event_type: EventType, at: Point<f32>) -> EngineInput {
        EngineInput {
            event_type,
            source: InputSource::Human,
            at,
            delta: 0.0,
            key: None,
            shift: false,
        }
    }
    match *event {
        NativeEvent::PointerPressed { x, y, .. } => {
            Some(make(EventType::PointerDown, Point { x, y }))
        }
        NativeEvent::PointerReleased { x, y, .. } => {
            Some(make(EventType::PointerUp, Point { x, y }))
        }
        NativeEvent::PointerMoved { x, y, .. } => {
            Some(make(EventType::PointerMove, Point { x, y }))
        }
        NativeEvent::Wheel { x, y, delta_y, .. } => Some(EngineInput {
            delta: delta_y,
            ..make(EventType::Wheel, Point { x, y })
        }),
        NativeEvent::KeyPressed { key, shift, .. } => Some(EngineInput {
            key: Some(key.to_kernel()),
            shift,
            ..make(EventType::KeyDown, Point { x: 0.0, y: 0.0 })
        }),
        NativeEvent::KeyReleased { key, shift, .. } => Some(EngineInput {
            key: Some(key.to_kernel()),
            shift,
            ..make(EventType::KeyUp, Point { x: 0.0, y: 0.0 })
        }),
        NativeEvent::Pointer {
            event_type,
            sample,
            modifiers,
            ..
        } => Some(EngineInput {
            shift: modifiers.shift,
            ..make(
                event_type,
                Point {
                    x: sample.x,
                    y: sample.y,
                },
            )
        }),
        NativeEvent::Scroll {
            x,
            y,
            delta,
            modifiers,
            ..
        } => Some(EngineInput {
            delta: delta.dy,
            shift: modifiers.shift,
            ..make(EventType::Wheel, Point { x, y })
        }),
        NativeEvent::Key {
            key,
            pressed,
            modifiers,
            ..
        } => Some(EngineInput {
            key: Some(key.to_kernel()),
            shift: modifiers.shift,
            ..make(
                if pressed {
                    EventType::KeyDown
                } else {
                    EventType::KeyUp
                },
                Point { x: 0.0, y: 0.0 },
            )
        }),
        NativeEvent::PointerCancel { .. }
        | NativeEvent::Open { .. }
        | NativeEvent::Resize { .. }
        | NativeEvent::Scale { .. }
        | NativeEvent::Focus { .. }
        | NativeEvent::Redraw { .. }
        | NativeEvent::Close { .. } => None,
    }
}

/// 翻译为无损扩展引擎输入；壳层生命周期事件返回 `None`（`SPEC-V4-04-R1`）。
#[must_use]
pub fn extended_input_event(event: &NativeEvent) -> Option<ExtendedEngineInput> {
    match *event {
        NativeEvent::Pointer {
            event_type,
            sample,
            modifiers,
            ..
        } => Some(ExtendedEngineInput::PointerEvent {
            event_type,
            sample: sample.sanitized(),
            modifiers,
            source: InputSource::Human,
        }),
        NativeEvent::PointerCancel { pointer_id, .. } => {
            Some(ExtendedEngineInput::CancelPointer { pointer_id })
        }
        NativeEvent::Scroll {
            x,
            y,
            delta,
            modifiers,
            ..
        } => Some(ExtendedEngineInput::Scroll {
            at: Point { x, y },
            delta,
            modifiers,
            source: InputSource::Human,
        }),
        NativeEvent::Key {
            key,
            pressed,
            modifiers,
            ..
        } => Some(ExtendedEngineInput::Key {
            key: Some(key.to_kernel()),
            key_name: None,
            modifiers: modifiers.into(),
            pressed,
            source: InputSource::Human,
        }),
        NativeEvent::PointerPressed { x, y, .. } => Some(ExtendedEngineInput::PointerEvent {
            event_type: EventType::PointerDown,
            sample: PointerSample {
                pointer_id: 0,
                kind: PointerKind::Mouse,
                button: Some(MouseButton::Primary),
                buttons_mask: 0x01,
                x,
                y,
                pressure: 1.0,
                tilt_x: 0.0,
                tilt_y: 0.0,
                twist: 0.0,
            },
            modifiers: Modifiers::NONE,
            source: InputSource::Human,
        }),
        NativeEvent::PointerReleased { x, y, .. } => Some(ExtendedEngineInput::PointerEvent {
            event_type: EventType::PointerUp,
            sample: PointerSample {
                pointer_id: 0,
                kind: PointerKind::Mouse,
                button: Some(MouseButton::Primary),
                buttons_mask: 0,
                x,
                y,
                pressure: 0.0,
                tilt_x: 0.0,
                tilt_y: 0.0,
                twist: 0.0,
            },
            modifiers: Modifiers::NONE,
            source: InputSource::Human,
        }),
        NativeEvent::PointerMoved { x, y, .. } => Some(ExtendedEngineInput::PointerEvent {
            event_type: EventType::PointerMove,
            sample: PointerSample {
                pointer_id: 0,
                kind: PointerKind::Mouse,
                button: None,
                buttons_mask: 0,
                x,
                y,
                pressure: 0.0,
                tilt_x: 0.0,
                tilt_y: 0.0,
                twist: 0.0,
            },
            modifiers: Modifiers::NONE,
            source: InputSource::Human,
        }),
        NativeEvent::Wheel { x, y, delta_y, .. } => Some(ExtendedEngineInput::Scroll {
            at: Point { x, y },
            delta: ScrollDelta {
                dx: 0.0,
                dy: delta_y,
                phase: ScrollPhase::Update,
            },
            modifiers: Modifiers::NONE,
            source: InputSource::Human,
        }),
        NativeEvent::KeyPressed { key, shift, .. } => Some(ExtendedEngineInput::Key {
            key: Some(key.to_kernel()),
            key_name: None,
            modifiers: Modifiers {
                shift,
                ..Modifiers::NONE
            }
            .into(),
            pressed: true,
            source: InputSource::Human,
        }),
        NativeEvent::KeyReleased { key, shift, .. } => Some(ExtendedEngineInput::Key {
            key: Some(key.to_kernel()),
            key_name: None,
            modifiers: Modifiers {
                shift,
                ..Modifiers::NONE
            }
            .into(),
            pressed: false,
            source: InputSource::Human,
        }),
        NativeEvent::Open { .. }
        | NativeEvent::Resize { .. }
        | NativeEvent::Scale { .. }
        | NativeEvent::Focus { .. }
        | NativeEvent::Redraw { .. }
        | NativeEvent::Close { .. } => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn resize_translates_to_shell_event_with_scale() {
        let event = NativeEvent::Resize {
            id: WindowId(1),
            width: 300,
            height: 200,
            scale_factor: 2.0,
        };
        assert_eq!(
            shell_event(&event),
            Some(ShellEvent::Resized {
                id: WindowId(1),
                width: 300,
                height: 200,
                scale_factor: 2.0
            })
        );
    }

    // M7.2b:Shift+Tab(焦点反向遍历)必须把 Shift 带进引擎输入。
    #[test]
    fn shift_tab_propagates_shift_flag() {
        let input = input_event(&NativeEvent::KeyPressed {
            id: WindowId(1),
            key: NativeKey::Tab,
            shift: true,
        })
        .expect("键事件应翻译");
        assert_eq!(input.key, Some(Key::Tab));
        assert!(input.shift, "Shift+Tab 必须携带 shift");
    }

    #[test]
    fn pointer_press_translates_to_pointer_down_at_position() {
        let event = NativeEvent::PointerPressed {
            id: WindowId(1),
            x: 12.0,
            y: 34.0,
        };
        let input = input_event(&event).expect("指针事件应翻译为输入");
        assert_eq!(input.event_type, EventType::PointerDown);
        assert_eq!(input.at, Point { x: 12.0, y: 34.0 });
        assert_eq!(input.source, InputSource::Human);
    }

    #[test]
    fn wheel_translates_delta_and_tab_translates_key() {
        let wheel = input_event(&NativeEvent::Wheel {
            id: WindowId(1),
            x: 5.0,
            y: 6.0,
            delta_y: 40.0,
        })
        .expect("滚轮应翻译");
        assert_eq!(wheel.event_type, EventType::Wheel);
        assert_eq!(wheel.delta, 40.0);

        let tab = input_event(&NativeEvent::KeyPressed {
            id: WindowId(1),
            key: NativeKey::Tab,
            shift: false,
        })
        .expect("键事件应翻译");
        assert_eq!(tab.event_type, EventType::KeyDown);
        assert_eq!(tab.key, Some(Key::Tab));
        assert!(!tab.shift, "普通 Tab 不应带 Shift");
    }

    #[test]
    fn all_native_keys_map_to_kernel_and_engine_input() {
        let pairs = [
            (NativeKey::Tab, Key::Tab),
            (NativeKey::Enter, Key::Enter),
            (NativeKey::Space, Key::Space),
            (NativeKey::Escape, Key::Escape),
            (NativeKey::ArrowUp, Key::ArrowUp),
            (NativeKey::ArrowDown, Key::ArrowDown),
            (NativeKey::ArrowLeft, Key::ArrowLeft),
            (NativeKey::ArrowRight, Key::ArrowRight),
            (NativeKey::Backspace, Key::Backspace),
            (NativeKey::Delete, Key::Delete),
            (NativeKey::Home, Key::Home),
            (NativeKey::End, Key::End),
        ];
        for (native, expected) in pairs {
            assert_eq!(native.to_kernel(), expected);
            let input = input_event(&NativeEvent::KeyPressed {
                id: WindowId(1),
                key: native,
                shift: false,
            })
            .expect("键事件应翻译");
            assert_eq!(input.key, Some(expected));
        }
    }

    #[test]
    fn open_yields_spec_and_no_shell_event() {
        let event = NativeEvent::Open {
            title: "窗口".to_owned(),
            width: 480,
            height: 320,
            scale_factor: 1.5,
        };
        let spec = window_spec(&event).expect("Open 应产出规格");
        assert_eq!(spec.title, "窗口");
        assert_eq!((spec.width, spec.height), (480, 320));
        assert!((spec.scale_factor - 1.5).abs() < f32::EPSILON);
        assert_eq!(shell_event(&event), None);
    }

    #[test]
    fn native_event_preserves_multimodal_fields() {
        use std::cell::RefCell;
        use std::rc::Rc;

        use forma_kernel::{
            EventPhase, InsertPos, Modifiers, MouseButton, PointerKind, PointerSample,
            ReactiveGraph, Role, ScrollDelta, ScrollPhase,
        };
        use forma_layout::{Dimension, Size, Style};

        use crate::engine::{ExtendedEngineInput, FrameEngine};

        let all_mods = Modifiers {
            shift: true,
            ctrl: true,
            alt: true,
            meta: true,
        };
        let sample1 = PointerSample {
            pointer_id: 1,
            kind: PointerKind::Touch,
            button: Some(MouseButton::Primary),
            buttons_mask: 0x01,
            x: 40.0,
            y: 40.0,
            pressure: 0.5,
            tilt_x: 0.0,
            tilt_y: 0.0,
            twist: 0.0,
        };
        let sample2 = PointerSample {
            pointer_id: 2,
            kind: PointerKind::Pen,
            button: Some(MouseButton::Secondary),
            buttons_mask: 0x03,
            x: 42.0,
            y: 44.0,
            pressure: 0.73,
            tilt_x: -18.0,
            tilt_y: 24.5,
            twist: 90.0,
        };
        let scroll = ScrollDelta {
            dx: -12.5,
            dy: 3.25,
            phase: ScrollPhase::Momentum,
        };

        let ev_down1 = NativeEvent::Pointer {
            id: WindowId(7),
            event_type: EventType::PointerDown,
            sample: sample1,
            modifiers: all_mods,
        };
        let ev_move2 = NativeEvent::Pointer {
            id: WindowId(7),
            event_type: EventType::PointerMove,
            sample: sample2,
            modifiers: all_mods,
        };
        let ev_cancel2 = NativeEvent::PointerCancel {
            id: WindowId(7),
            pointer_id: 2,
        };
        let ev_scroll = NativeEvent::Scroll {
            id: WindowId(7),
            x: 40.0,
            y: 40.0,
            delta: scroll,
            modifiers: all_mods,
        };
        let ev_key = NativeEvent::Key {
            id: WindowId(7),
            key: NativeKey::Tab,
            pressed: true,
            modifiers: all_mods,
        };

        assert_eq!(event_id(&ev_down1), Some(WindowId(7)));
        assert_eq!(event_id(&ev_cancel2), Some(WindowId(7)));
        assert_eq!(event_id(&ev_scroll), Some(WindowId(7)));
        assert_eq!(event_id(&ev_key), Some(WindowId(7)));
        assert_eq!(shell_event(&ev_scroll), None);
        assert!(input_event(&ev_cancel2).is_none());
        assert_eq!(
            input_event(&ev_scroll).expect("scroll projection").delta,
            3.25
        );
        assert!(input_event(&ev_key).expect("key projection").shift);

        let ext = [
            extended_input_event(&ev_down1).expect("down1"),
            extended_input_event(&ev_move2).expect("move2"),
            extended_input_event(&ev_scroll).expect("scroll"),
            extended_input_event(&ev_key).expect("key"),
        ];
        assert!(matches!(
            extended_input_event(&ev_cancel2),
            Some(ExtendedEngineInput::CancelPointer { pointer_id: 2 })
        ));

        let mut engine = FrameEngine::new(Size {
            width: 200.0,
            height: 200.0,
        });
        let graph = ReactiveGraph::new();
        let root = engine.create_node();
        let hit = engine.create_node();
        engine.insert_child(root, hit, InsertPos::Append).unwrap();
        engine.register_ax(root, Role::Generic, "root").unwrap();
        engine.register_ax(hit, Role::Button, "canvas").unwrap();
        for node in [root, hit] {
            engine
                .set_style(
                    node,
                    Style {
                        size: Size {
                            width: Dimension::length(120.0),
                            height: Dimension::length(120.0),
                        },
                        ..Style::default()
                    },
                )
                .unwrap();
        }
        engine.tick(&graph, root).unwrap();

        let seen_samples = Rc::new(RefCell::new(Vec::new()));
        let seen_scroll = Rc::new(RefCell::new(None));
        let ss = Rc::clone(&seen_samples);
        engine
            .add_listener(hit, EventType::PointerDown, EventPhase::Target, move |ev| {
                ss.borrow_mut()
                    .push((ev.pointer_id(), ev.pointer_sample(), ev.modifiers()));
            })
            .unwrap();
        let ss2 = Rc::clone(&seen_samples);
        engine
            .add_listener(hit, EventType::PointerMove, EventPhase::Target, move |ev| {
                ss2.borrow_mut()
                    .push((ev.pointer_id(), ev.pointer_sample(), ev.modifiers()));
            })
            .unwrap();
        let sc = Rc::clone(&seen_scroll);
        engine
            .add_listener(hit, EventType::Wheel, EventPhase::Target, move |ev| {
                *sc.borrow_mut() = Some((ev.scroll_delta(), ev.modifiers()));
            })
            .unwrap();
        let clicks = Rc::new(RefCell::new(0u32));
        let clicks_cb = Rc::clone(&clicks);
        engine
            .add_listener(hit, EventType::Click, EventPhase::Target, move |_| {
                *clicks_cb.borrow_mut() += 1;
            })
            .unwrap();

        engine
            .tick_with_extended_inputs(&graph, root, &[], &ext)
            .unwrap();
        let samples = seen_samples.borrow();
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[0], (1, Some(sample1), all_mods));
        assert_eq!(samples[1], (2, Some(sample2), all_mods));
        assert_eq!(*seen_scroll.borrow(), Some((Some(scroll), all_mods)));
        assert_eq!(engine.last_pointer_sample(), Some(sample2));
        assert_eq!(engine.last_scroll_delta(), Some(scroll));

        let cancel = [extended_input_event(&ev_cancel2).expect("cancel2")];
        engine
            .tick_with_extended_inputs(&graph, root, &[], &cancel)
            .unwrap();
        assert_eq!(
            *clicks.borrow(),
            0,
            "PointerCancel must not synthesize Click"
        );
    }
}
