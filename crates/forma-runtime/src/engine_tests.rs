#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use forma_kernel::{
    COLOR_ROLE_COUNT, ContrastMode, FOCUS_RING_MIN_CONTRAST, InsertPos, SCRIM_ALPHA, contrast_ratio,
};
use forma_layout::Dimension;
use std::cell::RefCell;
use std::rc::Rc;

fn viewport() -> Size<f32> {
    Size {
        width: 200.0,
        height: 200.0,
    }
}

// M-8:复合上限 = MAX_LAYOUT_PASSES × (1 + MAX_TEXT_SETTLE_ROUNDS),
// 与 core-engine §4.1 登记值一致(登记见 PHASE-8-FRAMELOOP-GUARDS-M1)。
#[test]
fn composite_layout_cap_equals_registered_bound() {
    assert_eq!(composite_layout_cap(), 8);
}

// SPEC-02-R1.3:失败 Effect 错误不得在 flush 内被吞掉,由 tick 原样上抛并记入图错误队列。
#[test]
fn tick_drains_reactive_errors_into_report() {
    let mut engine = FrameEngine::new(viewport());
    let (root, _button) = small_button_tree(&mut engine, false);
    let graph = ReactiveGraph::new();
    let owner = graph.owner();
    owner
        .effect(|_ctx| -> Result<(), FormaError> { Err(FormaError::Disposed) })
        .unwrap();
    let err = engine.tick(&graph, root).unwrap_err();
    assert_eq!(err, FormaError::Disposed, "Effect 错误必须从 tick 原样上抛");
    assert_eq!(
        engine.last_reactive_errors(),
        &[FormaError::Disposed],
        "错误详情须保留在引擎诊断面上"
    );
    assert!(graph.drain_errors().is_empty(), "drain 后不得残留");
}

// root(固定 100×100) 下挂两个固定尺寸盒,构最小可布局树。
fn sample_tree(engine: &mut FrameEngine) -> NodeId {
    let root = engine.create_node();
    let a = engine.create_node();
    let b = engine.create_node();
    engine.insert_child(root, a, InsertPos::Append).unwrap();
    engine.insert_child(root, b, InsertPos::Append).unwrap();
    for (id, w, h) in [(root, 100.0, 100.0), (a, 50.0, 50.0), (b, 50.0, 50.0)] {
        engine
            .set_style(
                id,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(w),
                        height: forma_layout::Dimension::length(h),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
    }
    root
}

// M6:root 下三个 50×30 按钮(P2 注册交互角色),供焦点遍历测试。
fn three_button_tree(engine: &mut FrameEngine) -> (NodeId, [NodeId; 3]) {
    let root = engine.create_node();
    let mut buttons = [root; 3];
    engine
        .set_style(
            root,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(160.0),
                    height: forma_layout::Dimension::length(120.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    for (index, button) in buttons.iter_mut().enumerate() {
        let b = engine.create_node();
        engine.insert_child(root, b, InsertPos::Append).unwrap();
        engine
            .set_style(
                b,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(50.0),
                        height: forma_layout::Dimension::length(30.0),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
        engine
            .register_ax(b, Role::Button, format!("按钮{}", index + 1))
            .unwrap();
        *button = b;
    }
    (root, buttons)
}

// E-M10:100×100 根 + 单个 20×20 按钮(Fine 阈值 24,热区外扩 2px)。
// E-M10b:根(200×60,row)+两个定宽高、已注册 Button 角色的兄弟。
fn two_buttons_tree(engine: &mut FrameEngine, sizes: [(f32, f32); 2]) -> (NodeId, [NodeId; 2]) {
    let r = engine.create_node();
    engine
        .set_style(
            r,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(200.0),
                    height: forma_layout::Dimension::length(60.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    let mut bs = Vec::new();
    for (index, (w, h)) in sizes.into_iter().enumerate() {
        let b = engine.create_node();
        engine.insert_child(r, b, InsertPos::Append).unwrap();
        engine
            .set_style(
                b,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(w),
                        height: forma_layout::Dimension::length(h),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
        engine
            .register_ax(b, Role::Button, format!("按钮{}", index + 1))
            .unwrap();
        bs.push(b);
    }
    (r, [bs[0], bs[1]])
}

fn small_button_tree(engine: &mut FrameEngine, register: bool) -> (NodeId, NodeId) {
    let root = engine.create_node();
    let b = engine.create_node();
    engine.insert_child(root, b, InsertPos::Append).unwrap();
    for (id, w, h) in [(root, 100.0, 100.0), (b, 20.0, 20.0)] {
        engine
            .set_style(
                id,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(w),
                        height: forma_layout::Dimension::length(h),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
    }
    if register {
        engine.register_ax(b, Role::Button, "小按钮").unwrap();
    }
    (root, b)
}

// E-M10:HitSlop 让视觉盒外 2px 内的点击仍命中 20×20 交互按钮。
#[test]
fn slop_extends_hit_for_small_interactive_node() {
    let mut engine = FrameEngine::new(viewport());
    engine.set_locale("en-US");
    let (root, b) = small_button_tree(&mut engine, true);
    let hits = Rc::new(RefCell::new(0u32));
    let sink = hits.clone();
    engine
        .add_listener(
            b,
            EventType::Click,
            forma_kernel::EventPhase::Target,
            move |_ev| {
                *sink.borrow_mut() += 1;
            },
        )
        .unwrap();
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    engine
        .tick_with_inputs(
            &graph,
            root,
            &[EngineInput {
                event_type: EventType::Click,
                source: InputSource::Human,
                // 视觉盒 0..20;x=21 落在 2px 热区内(Fine,扩到 24)。
                at: Point { x: 21.0, y: 10.0 },
                delta: 0.0,
                key: None,
                shift: false,
            }],
        )
        .unwrap();
    assert_eq!(*hits.borrow(), 1, "热区外 1px 的点击应命中按钮");
}

// E-M10:非交互节点没有热区,视觉盒外的点击落回父容器。
#[test]
fn non_interactive_node_has_no_slop() {
    let mut engine = FrameEngine::new(viewport());
    let (root, b) = small_button_tree(&mut engine, false);
    let hits = Rc::new(RefCell::new(0u32));
    let sink = hits.clone();
    engine
        .add_listener(
            b,
            EventType::Click,
            forma_kernel::EventPhase::Target,
            move |_ev| {
                *sink.borrow_mut() += 1;
            },
        )
        .unwrap();
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    engine
        .tick_with_inputs(
            &graph,
            root,
            &[EngineInput {
                event_type: EventType::Click,
                source: InputSource::Human,
                at: Point { x: 21.0, y: 10.0 },
                delta: 0.0,
                key: None,
                shift: false,
            }],
        )
        .unwrap();
    assert_eq!(*hits.borrow(), 0, "非交互节点不享受热区扩展");
}

// E-M10:Coarse(48)下热区矩形扩到 48×48,非交互为 None。
#[test]
fn slop_rect_matches_pointer_precision() {
    let mut engine = FrameEngine::new(viewport());
    engine.set_locale("en-US");
    let (root, b) = small_button_tree(&mut engine, true);
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    // Fine 默认:20×20 扩到 24×24。
    let fine = engine.slop_rect(b).unwrap();
    assert_eq!((fine.width, fine.height), (24.0, 24.0));
    assert_eq!(engine.slop_rect(root), None, "非交互根无热区");
    let env = forma_kernel::AdaptiveEnvironment {
        primary_pointer: forma_kernel::PointerPrecision::Coarse,
        ..forma_kernel::AdaptiveEnvironment::default()
    };
    engine.set_adaptive_environment(env).unwrap();
    let coarse = engine.slop_rect(b).unwrap();
    assert_eq!((coarse.width, coarse.height), (48.0, 48.0));
    assert_eq!((coarse.x, coarse.y), (-14.0, -14.0), "中心对齐外扩 14px");
}

// E-M10:20×20 相邻兄弟热区重叠被检出;达标尺寸(30×30)不报。
#[test]
fn slop_overlaps_reports_colliding_brother_pair() {
    let mut engine = FrameEngine::new(viewport());
    let (root, buttons) = {
        let r = engine.create_node();
        engine
            .set_style(
                r,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(200.0),
                        height: forma_layout::Dimension::length(60.0),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
        let mut bs = Vec::new();
        for (index, (w, h)) in [(20.0, 20.0), (20.0, 20.0)].into_iter().enumerate() {
            let b = engine.create_node();
            engine.insert_child(r, b, InsertPos::Append).unwrap();
            engine
                .set_style(
                    b,
                    forma_layout::Style {
                        size: forma_layout::Size {
                            width: forma_layout::Dimension::length(w),
                            height: forma_layout::Dimension::length(h),
                        },
                        ..forma_layout::Style::default()
                    },
                )
                .unwrap();
            engine
                .register_ax(b, Role::Button, format!("按钮{}", index + 1))
                .unwrap();
            bs.push(b);
        }
        (r, bs)
    };
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    assert_eq!(
        engine.hit_slop_overlaps(root).unwrap(),
        vec![[buttons[0], buttons[1]]],
        "相邻 20×20 按钮热区应重叠"
    );
}

// E-M10b:竖排两 20×20 按钮(Fine,热区 24×24)行距 10 → oy=14、ox=24,
// 沿较薄轴(y)各推 ±7;根目录方向默认 row,这里改用两按钮不同宽制造 x 轴
// 薄重叠(40+20 相邻:ox=2),左者 -1、右者 +1。
#[test]
fn slop_collision_pushes_brothers_apart_on_thinner_axis() {
    let mut engine = FrameEngine::new(viewport());
    engine.set_locale("en-US");
    let (root, buttons) = two_buttons_tree(&mut engine, [(40.0, 20.0), (20.0, 20.0)]);
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let pushes = engine.slop_push_offsets(root).unwrap();
    assert_eq!(
        pushes.get(&buttons[0]),
        Some(&[-1.0, 0.0]),
        "左侧热区负向推 1px"
    );
    assert_eq!(
        pushes.get(&buttons[1]),
        Some(&[1.0, 0.0]),
        "右侧热区正向推 1px"
    );
}

// E-M10b:推挤后两热区不再相交。
#[test]
fn pushed_slop_zones_no_longer_overlap() {
    let mut engine = FrameEngine::new(viewport());
    let (root, buttons) = two_buttons_tree(&mut engine, [(20.0, 20.0), (20.0, 20.0)]);
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let ra = engine.slop_rect_pushed(buttons[0], root).unwrap();
    let rb = engine.slop_rect_pushed(buttons[1], root).unwrap();
    let overlaps = ra.x < rb.x + rb.width
        && rb.x < ra.x + ra.width
        && ra.y < rb.y + rb.height
        && rb.y < ra.y + ra.height;
    assert!(!overlaps, "推挤后热区应分离:ra={ra:?} rb={rb:?}");
}

// E-M10b:原重叠区内的点位,推挤后改归属被推开的另一按钮。
#[test]
fn hit_in_pushed_zone_routes_to_pushed_node() {
    let mut engine = FrameEngine::new(viewport());
    engine.set_locale("en-US");
    let (root, buttons) = two_buttons_tree(&mut engine, [(40.0, 20.0), (20.0, 20.0)]);
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    // x=40.5:未推挤时落在按钮 A 的热区(右缘 42);推挤后 A 右缘 39、
    // B 左缘 39,该点只属于 B。
    let hit = engine
        .hit_test_scrolled(root, Point { x: 40.5, y: 10.0 })
        .unwrap();
    assert_eq!(hit, Some(buttons[1]), "推挤后应命中 B 而非先序 A");
}

// E-M10b:达标尺寸(30×30)兄弟无碰撞,推挤表为空。
#[test]
fn healthy_spacing_yields_zero_offsets() {
    let mut engine = FrameEngine::new(viewport());
    let (root, _) = two_buttons_tree(&mut engine, [(30.0, 30.0), (30.0, 30.0)]);
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    assert!(
        engine.slop_push_offsets(root).unwrap().is_empty(),
        "无碰撞不应产生推挤偏移"
    );
}

#[test]
fn slop_overlaps_empty_when_targets_meet_threshold() {
    let mut engine = FrameEngine::new(viewport());
    let (root, buttons) = {
        let r = engine.create_node();
        engine
            .set_style(
                r,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(200.0),
                        height: forma_layout::Dimension::length(60.0),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
        let mut bs = Vec::new();
        for (index, (w, h)) in [(30.0, 30.0), (30.0, 30.0)].into_iter().enumerate() {
            let b = engine.create_node();
            engine.insert_child(r, b, InsertPos::Append).unwrap();
            engine
                .set_style(
                    b,
                    forma_layout::Style {
                        size: forma_layout::Size {
                            width: forma_layout::Dimension::length(w),
                            height: forma_layout::Dimension::length(h),
                        },
                        ..forma_layout::Style::default()
                    },
                )
                .unwrap();
            engine
                .register_ax(b, Role::Button, format!("按钮{}", index + 1))
                .unwrap();
            bs.push(b);
        }
        (r, bs)
    };
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let _ = buttons;
    assert!(
        engine.hit_slop_overlaps(root).unwrap().is_empty(),
        "达标热区紧邻但不相交,不报重叠"
    );
}

fn key_input(key: Key, shift: bool) -> EngineInput {
    EngineInput {
        event_type: EventType::KeyDown,
        source: InputSource::Human,
        at: forma_layout::Point { x: 0.0, y: 0.0 },
        delta: 0.0,
        key: Some(key),
        shift,
    }
}

// M6 §2.2-4:Tab 按文档序前进,末个回绕到首个;Shift+Tab 反向。
#[test]
fn tab_traverses_focusables_in_document_order_and_wraps() {
    let mut engine = FrameEngine::new(viewport());
    let (root, buttons) = three_button_tree(&mut engine);
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();

    engine
        .tick_with_inputs(&graph, root, &[key_input(Key::Tab, false)])
        .unwrap();
    assert_eq!(engine.focus(), Some(buttons[0]), "首个焦点为文档序第一个");
    engine
        .tick_with_inputs(&graph, root, &[key_input(Key::Tab, false)])
        .unwrap();
    engine
        .tick_with_inputs(&graph, root, &[key_input(Key::Tab, false)])
        .unwrap();
    assert_eq!(engine.focus(), Some(buttons[2]));
    engine
        .tick_with_inputs(&graph, root, &[key_input(Key::Tab, false)])
        .unwrap();
    assert_eq!(engine.focus(), Some(buttons[0]), "末尾回绕到首个");
    engine
        .tick_with_inputs(&graph, root, &[key_input(Key::Tab, true)])
        .unwrap();
    assert_eq!(engine.focus(), Some(buttons[2]), "Shift+Tab 反向回绕");
}

// M6:Enter 对焦点节点派发 Click(键盘激活),监听器恰触发一次。
#[test]
fn enter_dispatches_click_to_focused_node() {
    let mut engine = FrameEngine::new(viewport());
    let (root, buttons) = three_button_tree(&mut engine);
    engine.set_focus(Some(buttons[1])).unwrap();
    let hits = Rc::new(RefCell::new(0u32));
    let sink = hits.clone();
    engine
        .add_listener(
            buttons[1],
            EventType::Click,
            forma_kernel::EventPhase::Target,
            move |_ev| {
                *sink.borrow_mut() += 1;
            },
        )
        .unwrap();
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    engine
        .tick_with_inputs(&graph, root, &[key_input(Key::Enter, false)])
        .unwrap();
    assert_eq!(*hits.borrow(), 1);
}

// M6:P5 对焦点交互节点绘制 2px 聚焦环(四边条,颜色 focus_ring_color)。
#[test]
fn focus_ring_drawn_for_focused_interactive_node() {
    let mut engine = FrameEngine::new(viewport());
    let (root, buttons) = three_button_tree(&mut engine);
    engine.set_focus(Some(buttons[0])).unwrap();
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let scene = engine.record_scene(root).unwrap();
    let ring = engine.focus_ring_color();
    let bars: Vec<_> = scene
        .items
        .iter()
        .filter_map(|item| match item {
            SceneItem::Rect { rect, rgba, .. } if *rgba == ring => Some(*rect),
            _ => None,
        })
        .collect();
    assert_eq!(bars.len(), 4, "四边各一条聚焦环");
    for bar in bars {
        assert!(
            (bar.width - 2.0).abs() < f32::EPSILON || (bar.height - 2.0).abs() < f32::EPSILON,
            "环条 2px: {bar:?}"
        );
    }
}

// 文本 M4b:选区覆盖在字形之后绘制,颜色独立于焦点环。
#[test]
fn text_selection_draws_overlay_after_glyphs() {
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 320.0,
    });
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    let text = engine.create_node();
    engine
        .insert_child(root, text, forma_kernel::InsertPos::Append)
        .unwrap();
    engine
        .set_style(
            root,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(480.0),
                    height: Dimension::length(320.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            text,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::auto(),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine.set_leaf_text(text, "selected text", 14.0, 400, None);
    engine.set_color(text, [24, 24, 27, 255]);
    engine.set_text_selection(text, 0, 8);
    engine.tick(&graph, root).unwrap();
    let scene = engine.record_scene(root).unwrap();
    let glyph_pos = scene
        .items
        .iter()
        .position(|item| matches!(item, SceneItem::GlyphRun { .. }))
        .expect("字形运行批次存在");
    let overlay_pos = scene
            .items
            .iter()
            .position(|item| {
                matches!(item, SceneItem::Rect { rgba, .. } if *rgba == engine.selection_color())
            })
            .expect("选区覆盖存在");
    assert!(
        overlay_pos > glyph_pos,
        "选区覆盖必须在字形之后绘制: glyph={glyph_pos} overlay={overlay_pos}"
    );
}

// 文本 M4c:光标矩形绘制在字形之后,颜色取 caret_color(默认墨色)。
#[test]
fn text_caret_draws_after_glyphs() {
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 320.0,
    });
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    let text = engine.create_node();
    engine
        .insert_child(root, text, forma_kernel::InsertPos::Append)
        .unwrap();
    engine
        .set_style(
            root,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(480.0),
                    height: Dimension::length(320.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            text,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::auto(),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine.set_leaf_text(text, "caret text", 14.0, 400, None);
    engine.set_color(text, [24, 24, 27, 255]);
    engine.set_text_caret(text, 3);
    engine.tick(&graph, root).unwrap();
    let scene = engine.record_scene(root).unwrap();
    let glyph_pos = scene
        .items
        .iter()
        .position(|item| matches!(item, SceneItem::GlyphRun { .. }))
        .expect("字形运行批次存在");
    let caret_pos = scene
        .items
        .iter()
        .position(
            |item| matches!(item, SceneItem::Rect { rgba, .. } if *rgba == engine.caret_color()),
        )
        .expect("光标矩形存在");
    assert!(
        caret_pos > glyph_pos,
        "光标必须在字形之后绘制: glyph={glyph_pos} caret={caret_pos}"
    );
}

// 详设 §7-1/2:tick 走完主链产出报告;固定树首轮即收敛(轮数 ≥1 且 ≤4)。
// §4.4 两遍测量:row 内长文本按 MinContent 收缩,最终宽度下折行高度被重测,
// 不再以单行高度占位(否则与下一行重叠 / 撑破容器)。
#[test]
fn long_text_in_row_shrinks_and_wraps_instead_of_overflowing() {
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 320.0,
    });
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    let text = engine.create_node();
    let button = engine.create_node();
    engine
        .insert_child(root, text, forma_kernel::InsertPos::Append)
        .unwrap();
    engine
        .insert_child(root, button, forma_kernel::InsertPos::Append)
        .unwrap();
    engine
        .set_style(
            root,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(300.0),
                    height: Dimension::auto(),
                },
                flex_direction: forma_layout::FlexDirection::Row,
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            text,
            forma_layout::Style {
                flex_shrink: 1.0,
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            button,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(90.0),
                    height: Dimension::length(32.0),
                },
                flex_shrink: 0.0,
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine.set_leaf_text(
        text,
        "这是一段很长的中文说明文字用来验证行内收缩后换行高度是否被重新测量而不是按单行占位",
        14.0,
        400,
        None,
    );
    engine.tick(&graph, root).unwrap();
    let text_layout = engine.cache().final_layout(text).unwrap();
    let root_layout = engine.cache().final_layout(root).unwrap();
    assert!(
        text_layout.size.width <= 210.5,
        "文本必须收缩到按钮之外的空间,实际 {}",
        text_layout.size.width
    );
    assert!(
        text_layout.size.height > 40.0,
        "多行文本高度必须重测,实际 {}",
        text_layout.size.height
    );
    assert!(
        text_layout.location.x + text_layout.size.width <= root_layout.size.width + 0.5,
        "文本右缘不得溢出 row"
    );
}

// 定宽 column 内长文本:布局高度 = 折行后高度(多行),而非单行。
#[test]
fn long_text_in_fixed_width_column_gets_wrapped_height() {
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 320.0,
    });
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    let text = engine.create_node();
    engine
        .insert_child(root, text, forma_kernel::InsertPos::Append)
        .unwrap();
    engine
        .set_style(
            root,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::auto(),
                },
                flex_direction: forma_layout::FlexDirection::Column,
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine.set_leaf_text(
        text,
        "这是一段很长的中文说明文字用来验证定宽列内文本按折行高度占位而不是按单行高度",
        14.0,
        400,
        None,
    );
    engine.tick(&graph, root).unwrap();
    let text_layout = engine.cache().final_layout(text).unwrap();
    let root_layout = engine.cache().final_layout(root).unwrap();
    assert!(
        text_layout.size.height > 40.0,
        "定宽列内文本应为多行高度,实际 {}",
        text_layout.size.height
    );
    assert!(
        (root_layout.size.height - text_layout.size.height).abs() < 1.0,
        "列高度应包住文本折行高度"
    );
}

#[test]
fn tick_drives_phases_and_converges_within_cap() {
    let mut engine = FrameEngine::new(viewport());
    let root = sample_tree(&mut engine);
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();

    let r1 = engine.tick(&graph, root).unwrap();
    assert_eq!(r1.frame, 0);
    assert!(
        (1..=4).contains(&r1.layout_passes),
        "首轮轮数 {}",
        r1.layout_passes
    );
    assert!(r1.compact_diff.is_none(), "常规 tick 不无条件构建 Diff");

    let r2 = engine.tick(&graph, root).unwrap();
    assert_eq!(r2.frame, 1);
    assert!(r2.compact_diff.is_none(), "稳态 tick 不无条件构建 Diff");
}

// M-10(PHASE-8-INCREMENTAL-PAINT-M3 §3):干净帧跳过全树录制,复用上一帧场景。
#[test]
fn clean_tree_reuses_previous_scene_without_rerecording() {
    let mut engine = FrameEngine::new(viewport());
    let root = sample_tree(&mut engine);
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    let r1 = engine.tick(&graph, root).unwrap();
    assert!(!r1.scene_reused, "首帧必须全量录制");
    let r2 = engine.tick(&graph, root).unwrap();
    assert!(r2.scene_reused, "干净帧应复用上一帧场景");
    assert_eq!(r2.scene_items, r1.scene_items, "复用帧场景项数不变");
}

#[test]
fn dirty_mark_forces_full_scene_rerecord() {
    let mut engine = FrameEngine::new(viewport());
    let root = sample_tree(&mut engine);
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    engine
        .mark_node_dirty(root, forma_kernel::DirtyFlags::PAINT)
        .unwrap();
    let r2 = engine.tick(&graph, root).unwrap();
    assert!(!r2.scene_reused, "脏标记必须触发全量重录");
}

#[test]
fn viewport_resize_forces_full_scene_rerecord() {
    let mut engine = FrameEngine::new(viewport());
    let root = sample_tree(&mut engine);
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    engine
        .set_viewport(Size {
            width: 320.0,
            height: 240.0,
        })
        .unwrap();
    let r2 = engine.tick(&graph, root).unwrap();
    assert!(!r2.scene_reused, "视口变化必须触发全量重录");
}

#[test]
fn resizing_or_restoring_the_viewport_repaints_fixed_content_once() {
    let mut engine = FrameEngine::new(viewport());
    let root = sample_tree(&mut engine);
    engine.set_color(root, [0, 255, 0, 255]);
    let graph = ReactiveGraph::new();
    engine.tick(&graph, root).unwrap();

    for width in [320.0, viewport().width] {
        let size = Size {
            width,
            ..viewport()
        };
        engine.set_viewport(size).unwrap();
        engine.backend.on_resize(width as u16, size.height as u16);
        let resized = engine.tick(&graph, root).unwrap();
        assert_eq!(resized.scene_changed, 0);
        assert!(engine.last_frame_stats().is_some());
        assert_eq!(
            resized.damage,
            [Rect {
                x: 0.0,
                y: 0.0,
                width,
                height: size.height
            }]
        );

        let idle = engine.tick(&graph, root).unwrap();
        assert!(idle.damage.is_empty());
        assert!(engine.last_frame_stats().is_none());
    }
}

#[test]
fn reused_scene_equals_fully_recorded_scene() {
    let mut engine = FrameEngine::new(viewport());
    let root = sample_tree(&mut engine);
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let r2 = engine.tick(&graph, root).unwrap();
    assert!(r2.scene_reused);
    let golden = engine.record_scene(root).unwrap();
    assert_eq!(
        r2.scene_items as usize,
        golden.items.len(),
        "复用帧与全量录制逐项等价(项数口径)"
    );
}
// AX-M12:稳态 tick 惰性跳过 YAML;矩形仍只属于布局后节点。
#[test]
fn p7_publishes_semantic_container_anchor_without_rect() {
    let mut engine = FrameEngine::new(viewport());
    engine.set_locale("en-US");
    let (root, buttons) = three_button_tree(&mut engine);
    engine.register_ax(root, Role::List, "按钮列表").unwrap();
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    let report = engine.tick(&graph, root).unwrap();
    assert_eq!(engine.ax().role(root), Ok(Role::List));
    assert_eq!(engine.hit_rect(buttons[0]), Some([0, 0, 50, 30]));
    assert!(
        report.compact_rendered.is_empty(),
        "稳态 tick 惰性跳过 YAML"
    );
}

// E-M12u:P7 布局矩形自动发布——语义条目携带与 hit_rect 同源的取整矩形。
#[test]
fn p7_publishes_layout_rect_to_semantic_entry() {
    let mut engine = FrameEngine::new(viewport());
    let (root, buttons) = three_button_tree(&mut engine);
    let graph = forma_kernel::ReactiveGraph::new();
    let _ = graph.owner();
    engine.tick(&graph, root).unwrap();
    let entry = engine
        .ax
        .entries()
        .find(|(node, _)| *node == buttons[0])
        .unwrap()
        .1;
    let layout = engine.cache().final_layout(buttons[0]).unwrap();
    let expected = forma_kernel::Rect {
        x: layout.location.x.round(),
        y: layout.location.y.round(),
        width: layout.size.width.round(),
        height: layout.size.height.round(),
    };
    assert_eq!(entry.rect, Some(expected));
}

// E-M12u:布局稳定的下一帧不产生几何增量(不洪泛 AccessKit 重推)。
#[test]
fn p7_stable_geometry_produces_no_increment() {
    let mut engine = FrameEngine::new(viewport());
    let (root, _) = three_button_tree(&mut engine);
    let graph = forma_kernel::ReactiveGraph::new();
    let _ = graph.owner();
    engine.tick(&graph, root).unwrap();
    // 首帧几何发布后清空增量;第二帧布局未变,不应再产生变更。
    let _ = engine.take_ax_tree_update();
    engine.tick(&graph, root).unwrap();
    assert!(
        engine.take_ax_tree_update().is_none(),
        "布局未变不应产生语义增量"
    );
}

// AX-M11 §4:帧末快照的 hit_rect 等于取整后布局盒,且 P7 发布与投影函数同源。
#[test]
fn p7_hit_rect_matches_final_layout() {
    let mut engine = FrameEngine::new(viewport());
    engine.set_locale("en-US");
    let (root, buttons) = three_button_tree(&mut engine);
    let graph = forma_kernel::ReactiveGraph::new();
    let _ = graph.owner();
    let _report = engine.tick(&graph, root).unwrap();
    let layout = engine.cache().final_layout(buttons[0]).unwrap();
    let expected = [
        layout.location.x.round() as i32,
        layout.location.y.round() as i32,
        layout.size.width.round() as i32,
        layout.size.height.round() as i32,
    ];
    assert_eq!(expected, [0, 0, 50, 30]);
    assert_eq!(engine.hit_rect(buttons[0]), Some(expected));
    assert_eq!(engine.hit_rect(root), Some([0, 0, 160, 120]));
    assert_eq!(engine.hit_rect(buttons[2]), Some([100, 0, 50, 30]));
    let orphan = engine.create_node();
    assert_eq!(engine.hit_rect(orphan), None, "未布局节点无矩形");
}

#[test]
fn p7_publishes_container_count_and_selection() {
    let mut engine = FrameEngine::new(viewport());
    let (root, buttons) = three_button_tree(&mut engine);
    engine.register_ax(root, Role::List, "按钮列表").unwrap();
    engine
        .set_ax_states(buttons[1], forma_kernel::AxStates::SELECTED)
        .unwrap();
    let graph = forma_kernel::ReactiveGraph::new();
    let _ = graph.owner();
    let _report = engine.tick(&graph, root).unwrap();
    assert_eq!(engine.selection_items(root).unwrap().len(), 3);
    assert_eq!(engine.selection(root).unwrap(), vec![buttons[1]]);
}

// AX-M11 §4:锚点位移(行首插入占位块)后,矩形随布局更新。
#[test]
fn layout_shift_marks_anchor_changed() {
    let mut engine = FrameEngine::new(viewport());
    engine.set_locale("en-US");
    let (root, buttons) = three_button_tree(&mut engine);
    let graph = forma_kernel::ReactiveGraph::new();
    let _ = graph.owner();
    engine.tick(&graph, root).unwrap();
    assert_eq!(engine.hit_rect(buttons[2]), Some([100, 0, 50, 30]));

    let spacer = engine.create_node();
    engine.insert_child(root, spacer, InsertPos::At(0)).unwrap();
    engine
        .set_style(
            spacer,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: Dimension::length(10.0),
                    height: Dimension::length(30.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    let _report = engine.tick(&graph, root).unwrap();
    assert_eq!(engine.hit_rect(buttons[2]), Some([110, 0, 50, 30]));
}

// 详设 §7-5:P2 登记交互节点后,连续两帧无变化 → 快照一致且 Diff 无差异行。
#[test]
fn compact_diff_stable_between_identical_frames() {
    let mut engine = FrameEngine::new(viewport());
    let root = sample_tree(&mut engine);
    engine.register_ax(root, Role::Button, "OK").unwrap();

    let graph = forma_kernel::ReactiveGraph::new();
    let _ = graph.owner();
    let r1 = engine.tick(&graph, root).unwrap();
    let r2 = engine.tick(&graph, root).unwrap();
    assert_eq!(r2.compact_rendered, r1.compact_rendered);
    let d = r2.compact_diff.unwrap_or_default();
    assert!(!d.contains('+'), "无变化 Diff 不含新增行: {d}");
}

// 详设 §7-4:帧末写守卫已解除(§4.1 禁写窗口 P3..=帧末)。
#[test]
fn tick_clears_write_guard_at_frame_end() {
    let mut engine = FrameEngine::new(viewport());
    let root = sample_tree(&mut engine);
    let graph = forma_kernel::ReactiveGraph::new();
    let owner = graph.owner();
    let signal = owner.signal(1u32).unwrap();

    engine.tick(&graph, root).unwrap();
    // 帧外(P0 前)写业务 Signal 合法。
    signal.set(2).unwrap();
}

#[test]
fn failed_layout_releases_writes_and_allows_the_next_frame() {
    let mut engine = FrameEngine::new(viewport());
    let graph = ReactiveGraph::new();
    let owner = graph.owner();
    let signal = owner.signal(0).unwrap();
    let stale = engine.create_node();
    engine.unmount_subtree(stale).unwrap();
    let root = sample_tree(&mut engine);

    assert_eq!(
        engine.tick(&graph, stale).unwrap_err(),
        FormaError::StaleNode
    );
    assert_eq!(signal.set(1), Ok(true));
    assert_eq!(engine.tick(&graph, root).unwrap().frame, 0);
}

#[test]
fn stale_root_cannot_reuse_another_roots_layout() {
    let mut engine = FrameEngine::new(viewport());
    let graph = ReactiveGraph::new();
    let stale = engine.create_node();
    engine.unmount_subtree(stale).unwrap();
    let root = sample_tree(&mut engine);
    engine.tick(&graph, root).unwrap();

    assert_eq!(
        engine.tick(&graph, stale).unwrap_err(),
        FormaError::StaleNode
    );
}

// 详设 §8/E-M2:P0 指针输入经 hit_test 定目标,目标段监听器恰触发一次。
#[test]
fn pointer_input_hits_child_and_dispatches_target_listener() {
    let mut engine = FrameEngine::new(viewport());
    engine.set_locale("en-US");
    let root = sample_tree(&mut engine);
    let b = engine.tree().children(root).unwrap()[1];
    let hits = Rc::new(RefCell::new(0u32));
    let sink = hits.clone();
    engine
        .add_listener(
            b,
            EventType::Click,
            forma_kernel::EventPhase::Target,
            move |_ev| {
                *sink.borrow_mut() += 1;
            },
        )
        .unwrap();

    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    // P0 派发基于上一帧布局(用户所见画面):预热一帧建立布局缓存。
    engine.tick(&graph, root).unwrap();
    *hits.borrow_mut() = 0;
    // taffy 0.9 默认子流:a 左 (0..50),b 右 (50..100)。
    let report = engine
        .tick_with_inputs(
            &graph,
            root,
            &[EngineInput {
                event_type: EventType::Click,
                source: InputSource::Human,
                at: Point { x: 60.0, y: 10.0 },
                delta: 0.0,
                key: None,
                shift: false,
            }],
        )
        .unwrap();
    assert_eq!(report.frame, 1, "预热帧后本帧 frame=1");
    // R-M3:输入帧不改布局输入,重排被跳过(命中用上一帧布局缓存)。
    assert_eq!(report.layout_passes, 0);
    assert_eq!(*hits.borrow(), 1, "P0 派发恰触发一次目标段监听器");
}

// EI-07:破坏性意图节点上默认 Enter 被内核拦截,不计点击、计数出报告。
#[test]
fn destructive_intent_blocks_default_enter_and_counts() {
    let mut engine = FrameEngine::new(viewport());
    let (root, buttons) = three_button_tree(&mut engine);
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    engine.set_focus(Some(buttons[0])).unwrap();
    engine
        .set_action_intent(buttons[0], Some(ActionIntent::Destructive))
        .unwrap();
    let hits = Rc::new(RefCell::new(0u32));
    let sink = hits.clone();
    engine
        .add_listener(
            buttons[0],
            EventType::Click,
            forma_kernel::EventPhase::Bubble,
            move |_ev| {
                *sink.borrow_mut() += 1;
            },
        )
        .unwrap();
    let report = engine
        .tick_with_inputs(&graph, root, &[key_input(Key::Enter, false)])
        .unwrap();
    assert_eq!(*hits.borrow(), 0, "破坏性意图禁止默认 Enter 提交");
    assert_eq!(report.blocked_actions, 1, "拦截计数入报告");
    // Space 同样被拦。
    let report = engine
        .tick_with_inputs(&graph, root, &[key_input(Key::Space, false)])
        .unwrap();
    assert_eq!(*hits.borrow(), 0);
    assert_eq!(report.blocked_actions, 1);
}

// 带内联文本标签的按钮树:标签叶挂在第一个按钮下(对拍 M6 的真实表单形态)。
fn tree_with_labeled_button(engine: &mut FrameEngine) -> (NodeId, NodeId, NodeId) {
    let (root, buttons) = three_button_tree(engine);
    let label = engine.create_node();
    engine
        .insert_child(buttons[0], label, InsertPos::Append)
        .unwrap();
    engine
        .set_style(
            label,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(40.0),
                    height: forma_layout::Dimension::length(20.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine.set_leaf_text(label, "删除", 14.0, 400, Some(20.0));
    (root, buttons[0], label)
}

// 对拍 M6 暴露的缺陷:带内联标签的按钮上,空格是激活而非往标签里输入。
#[test]
fn space_on_labeled_button_activates_and_keeps_label() {
    let mut engine = FrameEngine::new(viewport());
    let (root, button, label) = tree_with_labeled_button(&mut engine);
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    engine.set_focus(Some(button)).unwrap();
    let hits = Rc::new(RefCell::new(0u32));
    let sink = hits.clone();
    engine
        .add_listener(
            button,
            EventType::Click,
            forma_kernel::EventPhase::Bubble,
            move |_ev| {
                *sink.borrow_mut() += 1;
            },
        )
        .unwrap();
    let report = engine
        .tick_with_inputs(&graph, root, &[key_input(Key::Space, false)])
        .unwrap();
    assert_eq!(*hits.borrow(), 1, "空格激活带内联标签的按钮");
    assert_eq!(report.blocked_actions, 0);
    assert_eq!(
        engine.leaf_text(label).unwrap().content,
        "删除",
        "按钮标签不是编辑目标"
    );
}

// EI-07 在带内联标签的按钮上同样生效:空格被拦,标签保持原样。
#[test]
fn destructive_intent_blocks_space_on_labeled_button() {
    let mut engine = FrameEngine::new(viewport());
    let (root, button, label) = tree_with_labeled_button(&mut engine);
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    engine.set_focus(Some(button)).unwrap();
    engine
        .set_action_intent(button, Some(ActionIntent::Destructive))
        .unwrap();
    let report = engine
        .tick_with_inputs(&graph, root, &[key_input(Key::Space, false)])
        .unwrap();
    assert_eq!(report.blocked_actions, 1, "破坏性意图禁止默认 Space 提交");
    assert_eq!(engine.leaf_text(label).unwrap().content, "删除");
}

// P7 意图镜像:帧末与引擎意图表一致,非默认值进入 @eN 快照,缺省复位为 Primary。
#[test]
fn p7_publishes_intent_mirror_and_resets_default() {
    let mut engine = FrameEngine::new(viewport());
    let (root, buttons) = three_button_tree(&mut engine);
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    assert_eq!(
        engine.ax().action_intent(buttons[0]),
        Ok(ActionIntent::Primary),
        "未声明意图时镜像为默认"
    );
    engine
        .set_action_intent(buttons[0], Some(ActionIntent::Destructive))
        .unwrap();
    let _report = engine.tick(&graph, root).unwrap();
    assert_eq!(
        engine.ax().action_intent(buttons[0]),
        Ok(ActionIntent::Destructive)
    );
    engine.scene.action_intents.clear();
    engine.tick(&graph, root).unwrap();
    assert_eq!(
        engine.ax().action_intent(buttons[0]),
        Ok(ActionIntent::Primary),
        "意图表清空后镜像复位默认"
    );
}

// EI-07 对照:Primary 意图的默认 Enter 激活不受影响。
#[test]
fn primary_intent_keeps_default_enter_activation() {
    let mut engine = FrameEngine::new(viewport());
    let (root, buttons) = three_button_tree(&mut engine);
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    engine.set_focus(Some(buttons[1])).unwrap();
    engine
        .set_action_intent(buttons[1], Some(ActionIntent::Primary))
        .unwrap();
    let hits = Rc::new(RefCell::new(0u32));
    let sink = hits.clone();
    engine
        .add_listener(
            buttons[1],
            EventType::Click,
            forma_kernel::EventPhase::Bubble,
            move |_ev| {
                *sink.borrow_mut() += 1;
            },
        )
        .unwrap();
    let report = engine
        .tick_with_inputs(&graph, root, &[key_input(Key::Enter, false)])
        .unwrap();
    assert_eq!(*hits.borrow(), 1, "主操作 Enter 正常激活");
    assert_eq!(report.blocked_actions, 0);
}

// EI-07:拦截只针对默认键盘提交;显式指针点击仍可到达监听器(进入确认流程)。
#[test]
fn pointer_click_on_destructive_intent_still_reaches_listener() {
    let mut engine = FrameEngine::new(viewport());
    engine.set_locale("en-US");
    let (root, buttons) = three_button_tree(&mut engine);
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    engine
        .set_action_intent(buttons[0], Some(ActionIntent::Destructive))
        .unwrap();
    let hits = Rc::new(RefCell::new(0u32));
    let sink = hits.clone();
    engine
        .add_listener(
            buttons[0],
            EventType::Click,
            forma_kernel::EventPhase::Target,
            move |_ev| {
                *sink.borrow_mut() += 1;
            },
        )
        .unwrap();
    let at = forma_layout::Point { x: 25.0, y: 15.0 };
    let report = engine
        .tick_with_inputs(
            &graph,
            root,
            &[
                EngineInput {
                    event_type: EventType::PointerDown,
                    source: InputSource::Human,
                    at,
                    delta: 0.0,
                    key: None,
                    shift: false,
                },
                EngineInput {
                    event_type: EventType::PointerUp,
                    source: InputSource::Human,
                    at,
                    delta: 0.0,
                    key: None,
                    shift: false,
                },
            ],
        )
        .unwrap();
    assert_eq!(*hits.borrow(), 1, "显式点击不受默认提交拦截");
    assert_eq!(report.blocked_actions, 0);
}

#[test]
fn pointer_up_outside_the_tree_does_not_activate_the_focused_button() {
    let mut engine = FrameEngine::new(viewport());
    let (root, buttons) = three_button_tree(&mut engine);
    let graph = ReactiveGraph::new();
    engine.set_focus(Some(buttons[0])).unwrap();
    engine.tick(&graph, root).unwrap();
    let clicks = Rc::new(RefCell::new(0));
    let sink = clicks.clone();
    engine
        .add_listener(
            buttons[0],
            EventType::Click,
            forma_kernel::EventPhase::Target,
            move |_| *sink.borrow_mut() += 1,
        )
        .unwrap();

    let release = EngineInput {
        event_type: EventType::PointerUp,
        source: InputSource::Human,
        at: Point { x: 500.0, y: 300.0 },
        delta: 0.0,
        key: None,
        shift: false,
    };
    engine.tick_with_inputs(&graph, root, &[release]).unwrap();
    assert_eq!(*clicks.borrow(), 0);
}

// 平台惯例:pointerup 后引擎补派 click(浏览器同目标 click 语义)。
#[test]
fn pointer_up_synthesizes_click_on_same_target() {
    let mut engine = FrameEngine::new(viewport());
    engine.set_locale("en-US");
    let root = sample_tree(&mut engine);
    let b = engine.tree().children(root).unwrap()[1];
    let clicks = Rc::new(RefCell::new(0u32));
    let sink = clicks.clone();
    engine
        .add_listener(
            b,
            EventType::Click,
            forma_kernel::EventPhase::Target,
            move |_ev| {
                *sink.borrow_mut() += 1;
            },
        )
        .unwrap();

    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    *clicks.borrow_mut() = 0;
    engine
        .tick_with_inputs(
            &graph,
            root,
            &[
                EngineInput {
                    event_type: EventType::PointerDown,
                    source: InputSource::Human,
                    at: Point { x: 60.0, y: 10.0 },
                    delta: 0.0,
                    key: None,
                    shift: false,
                },
                EngineInput {
                    event_type: EventType::PointerUp,
                    source: InputSource::Human,
                    at: Point { x: 60.0, y: 10.0 },
                    delta: 0.0,
                    key: None,
                    shift: false,
                },
            ],
        )
        .unwrap();
    assert_eq!(*clicks.borrow(), 1, "pointerup 合成 click 触发一次监听器");
}

// 详设 §8/EI-07:审批盾保护节点拒绝 Agent 合成输入,帧被熔断。
#[test]
fn agent_click_on_protected_node_is_blocked() {
    let mut engine = FrameEngine::new(viewport());
    engine.set_locale("en-US");
    let root = sample_tree(&mut engine);
    let b = engine.tree().children(root).unwrap()[1];
    engine.arm_approval_shield([b]);

    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    // 预热一帧建立布局缓存(P0 hit_test 依赖上一帧布局)。
    engine.tick(&graph, root).unwrap();
    let result = engine.tick_with_inputs(
        &graph,
        root,
        &[EngineInput {
            event_type: EventType::Click,
            source: InputSource::Agent,
            at: Point { x: 60.0, y: 10.0 },
            delta: 0.0,
            key: None,
            shift: false,
        }],
    );
    assert!(result.is_err(), "Agent 对受保护节点的合成输入应被拒");
}
// ADR-007:溢出裁剪沿祖先求交,滚动偏移只平移子树。
#[test]
fn scroll_offset_translates_and_clips_subtree() {
    let mut engine = FrameEngine::new(viewport());
    let root = engine.create_node();
    let container = engine.create_node();
    let child_a = engine.create_node();
    let child_b = engine.create_node();
    engine
        .insert_child(root, container, InsertPos::Append)
        .unwrap();
    engine
        .insert_child(container, child_a, InsertPos::Append)
        .unwrap();
    engine
        .insert_child(container, child_b, InsertPos::Append)
        .unwrap();
    for id in [root, container] {
        engine
            .set_style(
                id,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(200.0),
                        height: forma_layout::Dimension::length(if id == root {
                            200.0
                        } else {
                            100.0
                        }),
                    },
                    flex_direction: forma_layout::FlexDirection::Column,
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
    }
    for id in [child_a, child_b] {
        engine
            .set_style(
                id,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(200.0),
                        height: forma_layout::Dimension::length(80.0),
                    },
                    flex_shrink: 0.0,
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
    }
    // 容器定高 100 并裁剪;内容总高 160 溢出。
    engine
        .set_style(
            container,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(200.0),
                    height: forma_layout::Dimension::length(100.0),
                },
                flex_direction: forma_layout::FlexDirection::Column,
                overflow: forma_layout::Point {
                    x: Overflow::Visible,
                    y: Overflow::Hidden,
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine.set_color(container, [200, 200, 200, 255]);
    engine.set_color(child_a, [255, 0, 0, 255]);
    engine.set_color(child_b, [0, 255, 0, 255]);
    engine.set_scroll_offset(container, 40.0).unwrap();
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();

    let items = engine.record_scene(root).unwrap().items;

    // 容器自身不裁剪(其 clip 来自祖先,无)。
    let container_items: Vec<_> = items
            .iter()
            .filter(|i| matches!(i, SceneItem::Rect { rect, .. } if rect.width == 200.0 && rect.height == 100.0))
            .collect();
    assert!(
        container_items
            .iter()
            .all(|i| matches!(i, SceneItem::Rect { clip: None, .. }))
    );
    // 子项被平移 40 且裁剪到容器盒(200x100 @0,0)。
    let clipped: Vec<_> = items
        .iter()
        .filter_map(|i| match i {
            SceneItem::Rect {
                rect,
                clip: Some(c),
                ..
            } if rect.height == 80.0 => Some((*rect, *c)),
            _ => None,
        })
        .collect();
    assert_eq!(clipped.len(), 2, "两个子项都应带裁剪: {items:?}");
    assert_eq!(clipped[0].0.y, -40.0);
    assert_eq!(clipped[1].0.y, 40.0);
    assert_eq!(clipped[0].1.height, 100.0);
    assert_eq!(clipped[1].1.y, 0.0);
}
// 构造可滚动列表:root 200x200,list 200x100 裁剪,两行 200x80 不收缩(内容 160)。
fn scrollable_list(engine: &mut FrameEngine) -> (NodeId, NodeId, NodeId, NodeId) {
    let root = engine.create_node();
    let list = engine.create_node();
    let row_a = engine.create_node();
    let row_b = engine.create_node();
    engine.insert_child(root, list, InsertPos::Append).unwrap();
    engine.insert_child(list, row_a, InsertPos::Append).unwrap();
    engine.insert_child(list, row_b, InsertPos::Append).unwrap();
    for id in [root, list] {
        engine
            .set_style(
                id,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(200.0),
                        height: forma_layout::Dimension::length(if id == root {
                            200.0
                        } else {
                            100.0
                        }),
                    },
                    flex_direction: forma_layout::FlexDirection::Column,
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
    }
    engine
        .set_style(
            list,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(200.0),
                    height: forma_layout::Dimension::length(100.0),
                },
                flex_direction: forma_layout::FlexDirection::Column,
                overflow: forma_layout::Point {
                    x: Overflow::Visible,
                    y: Overflow::Hidden,
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    for id in [row_a, row_b] {
        engine
            .set_style(
                id,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(200.0),
                        height: forma_layout::Dimension::length(80.0),
                    },
                    flex_shrink: 0.0,
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
    }
    (root, list, row_a, row_b)
}

// ADR-007:字形路径按绝对坐标烘焙,滚动偏移必须在 refresh_glyphs 扣减,
// 否则滚动只移动矩形、文字留在原地。
#[test]
fn scroll_offset_translates_glyph_paths() {
    let mut engine = FrameEngine::new(Size {
        width: 200.0,
        height: 200.0,
    });
    let (root, list, row_a, _) = scrollable_list(&mut engine);
    engine.set_leaf_text(row_a, "滚动文字", 14.0, 400, None);
    let graph = forma_kernel::ReactiveGraph::new();
    engine.tick(&graph, root).unwrap();

    let first_y = |engine: &FrameEngine| -> f32 {
        engine
            .editor
            .glyph_runs
            .get(row_a)
            .and_then(|runs| runs.first())
            .and_then(|r| r.run.glyphs.first())
            .map(|g| g.y)
            .expect("row_a 应有字形运行批次")
    };
    let before = first_y(&engine);

    engine.set_scroll_offset(list, 40.0).unwrap();
    engine.tick(&graph, root).unwrap();
    let after = first_y(&engine);
    assert!(
        (before - after - 40.0).abs() < 0.01,
        "滚动 40px 后字形应上移 40px:before={before} after={after}"
    );
}

// ADR-007 滚动步进:命中容器内任意点 → 最近可滚动祖先;钳制到 [0, 内容高-视口高]。
#[test]
fn wheel_scrolls_container_and_clamps_to_extent() {
    let mut engine = FrameEngine::new(Size {
        width: 200.0,
        height: 200.0,
    });
    let (root, list, _, _) = scrollable_list(&mut engine);
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let at = Point { x: 50.0, y: 50.0 };
    assert!(engine.scroll_wheel(root, at, 100.0).unwrap());
    assert_eq!(engine.motion.scroll.get(list).copied(), Some(60.0));
    assert!(!engine.scroll_wheel(root, at, 100.0).unwrap(), "已到边界");
    assert!(engine.scroll_wheel(root, at, -100.0).unwrap());
    assert_eq!(engine.motion.scroll.get(list).copied(), Some(0.0));
}

// ADR-007 命中平移:滚动后命中按屏幕坐标映射;裁剪区外不命中子树。
#[test]
fn hit_test_translates_through_scroll_offsets() {
    let mut engine = FrameEngine::new(Size {
        width: 200.0,
        height: 200.0,
    });
    let (root, list, row_a, row_b) = scrollable_list(&mut engine);
    engine.set_scroll_offset(list, 40.0).unwrap();
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    // 滚动 40:row_a 屏幕 y=-40..40,row_b 40..120(裁到 100)。
    assert_eq!(
        engine
            .hit_test_scrolled(root, Point { x: 50.0, y: 10.0 })
            .unwrap(),
        Some(row_a)
    );
    assert_eq!(
        engine
            .hit_test_scrolled(root, Point { x: 50.0, y: 50.0 })
            .unwrap(),
        Some(row_b)
    );
    // 容器裁剪区外(y=150)→ 不命中列表子树,落回根。
    assert_eq!(
        engine
            .hit_test_scrolled(root, Point { x: 50.0, y: 150.0 })
            .unwrap(),
        Some(root)
    );
}

// P0 集成:Wheel 事件走 tick_with_inputs → 目标派发后步进容器偏移。
#[test]
fn tick_with_inputs_wheel_scrolls_container() {
    let mut engine = FrameEngine::new(Size {
        width: 200.0,
        height: 200.0,
    });
    let (root, list, _, _) = scrollable_list(&mut engine);
    let graph = forma_kernel::ReactiveGraph::new();
    let _owner = graph.owner();
    // 首帧完成布局(命中依赖上一帧布局,P0 先于 P3)。
    engine.tick(&graph, root).unwrap();
    engine
        .tick_with_inputs(
            &graph,
            root,
            &[EngineInput {
                event_type: EventType::Wheel,
                source: InputSource::Human,
                at: Point { x: 50.0, y: 50.0 },
                delta: 100.0,
                key: None,
                shift: false,
            }],
        )
        .unwrap();
    assert_eq!(engine.motion.scroll.get(list).copied(), Some(60.0));
    engine
        .tick_with_inputs(
            &graph,
            root,
            &[EngineInput {
                event_type: EventType::Wheel,
                source: InputSource::Human,
                at: Point { x: 50.0, y: 50.0 },
                delta: -100.0,
                key: None,
                shift: false,
            }],
        )
        .unwrap();
    assert_eq!(engine.motion.scroll.get(list).copied(), Some(0.0));
}

// 文本 M8.2:可编辑文本叶子(注册为 TextInput 并聚焦),供编辑按键测试。
fn editable_text(engine: &mut FrameEngine) -> (NodeId, NodeId) {
    let root = engine.create_node();
    engine
        .set_style(
            root,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(200.0),
                    height: forma_layout::Dimension::length(60.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    let text = engine.create_node();
    engine.insert_child(root, text, InsertPos::Append).unwrap();
    engine
        .set_style(
            text,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(200.0),
                    height: forma_layout::Dimension::length(20.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine.set_leaf_text(text, "ab中c", 14.0, 400, Some(20.0));
    engine.register_ax(text, Role::TextInput, "昵称").unwrap();
    engine.set_focus(Some(text)).unwrap();
    (root, text)
}

// 文本 M8.3b:指定初始内容的可编辑叶子。
fn text_with(engine: &mut FrameEngine, content: &str) -> NodeId {
    let root = engine.create_node();
    let text = engine.create_node();
    engine.insert_child(root, text, InsertPos::Append).unwrap();
    engine
        .set_style(
            text,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(200.0),
                    height: forma_layout::Dimension::length(20.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine.set_leaf_text(text, content, 14.0, 400, Some(20.0));
    engine.register_ax(text, Role::TextInput, "输入").unwrap();
    engine.set_focus(Some(text)).unwrap();
    text
}

#[test]
fn text_edit_arrow_keys_move_caret_by_char_boundaries() {
    let mut engine = FrameEngine::new(viewport());
    let (_root, text) = editable_text(&mut engine);
    engine.set_text_caret(text, 1);
    assert!(engine.apply_text_key(text, Key::ArrowRight, false));
    assert_eq!(engine.caret(text), Some(2));
    engine.apply_text_key(text, Key::ArrowRight, false);
    assert_eq!(engine.caret(text), Some(5));
    engine.apply_text_key(text, Key::ArrowLeft, false);
    assert_eq!(engine.caret(text), Some(2));
}

#[test]
fn shift_arrow_extends_selection_from_anchor() {
    let mut engine = FrameEngine::new(viewport());
    let (_root, text) = editable_text(&mut engine);
    engine.set_text_caret(text, 1);
    engine.apply_text_key(text, Key::ArrowRight, true);
    assert_eq!(engine.caret(text), Some(2));
    assert_eq!(engine.text_selection(text), Some((1, 2)));
    engine.apply_text_key(text, Key::ArrowRight, true);
    assert_eq!(engine.text_selection(text), Some((1, 5)));
    engine.apply_text_key(text, Key::ArrowRight, false);
    assert_eq!(engine.caret(text), Some(6));
    assert_eq!(engine.text_selection(text), None);
}

#[test]
fn home_and_end_jump_to_text_bounds() {
    let mut engine = FrameEngine::new(viewport());
    let (_root, text) = editable_text(&mut engine);
    engine.apply_text_key(text, Key::End, false);
    assert_eq!(engine.caret(text), Some(6));
    engine.apply_text_key(text, Key::Home, false);
    assert_eq!(engine.caret(text), Some(0));
}

#[test]
fn replacing_text_keeps_the_caret_on_a_utf8_boundary() {
    let mut engine = FrameEngine::new(viewport());
    let node = text_with(&mut engine, "abc");
    engine.set_text_caret(node, 1);
    engine.set_leaf_text(node, "中", 14.0, 400, None);

    assert!(engine.insert_text(node, "x"));
    assert_eq!(engine.scene.leaf_texts.get(node).unwrap().content, "x中");
}

#[test]
fn replacing_rich_text_keeps_selection_on_utf8_boundaries() {
    let mut engine = FrameEngine::new(viewport());
    let node = text_with(&mut engine, "abcdef");
    engine.set_text_selection(node, 1, 4);
    engine.set_leaf_rich_text(node, "中文", 14.0, 400, None, Vec::new());

    assert!(engine.backspace(node));
    assert_eq!(engine.scene.leaf_texts.get(node).unwrap().content, "文");
}

#[test]
fn replacing_text_discards_the_old_preedit_range() {
    let mut engine = FrameEngine::new(viewport());
    let node = text_with(&mut engine, "abc");
    engine.set_text_caret(node, 1);
    engine.begin_composition(node);
    engine.set_leaf_text(node, "中", 14.0, 400, None);

    assert!(!engine.commit_composition(node, "x"));
    assert_eq!(engine.scene.leaf_texts.get(node).unwrap().content, "中");
}

#[test]
fn explicit_edit_offsets_snap_to_previous_utf8_boundaries() {
    let mut engine = FrameEngine::new(viewport());
    let node = text_with(&mut engine, "中文");
    engine.set_text_caret(node, 4);
    engine.set_text_selection(node, 1, 4);

    assert_eq!(engine.caret(node), Some(3));
    assert_eq!(engine.text_selection(node), Some((0, 3)));
}

#[test]
fn insert_text_replaces_selection_and_advances_caret() {
    let mut engine = FrameEngine::new(viewport());
    let (_root, text) = editable_text(&mut engine);
    engine.set_text_caret(text, 0);
    engine.editor.selection.insert(text, (0, 2));
    assert!(engine.insert_text(text, "X"));
    assert_eq!(engine.leaf_text(text).unwrap().content, "X中c");
    assert_eq!(engine.caret(text), Some(1));
    assert_eq!(engine.text_selection(text), None);
}

#[test]
fn backspace_deletes_previous_char_at_caret() {
    let mut engine = FrameEngine::new(viewport());
    let (_root, text) = editable_text(&mut engine);
    engine.set_text_caret(text, 5);
    assert!(engine.backspace(text));
    assert_eq!(engine.leaf_text(text).unwrap().content, "abc");
    assert_eq!(engine.caret(text), Some(2));
}

// 文本 M8.4:多行文本 Enter 插入硬换行(独立撤销步)。
#[test]
fn enter_inserts_newline_in_multiline_text() {
    let mut engine = FrameEngine::new(viewport());
    let root = engine.create_node();
    let text = engine.create_node();
    engine.insert_child(root, text, InsertPos::Append).unwrap();
    engine
        .set_style(
            text,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(200.0),
                    height: forma_layout::Dimension::length(60.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine.set_leaf_text(text, "ab", 14.0, 400, Some(20.0));
    engine.set_leaf_multiline(text, true);
    engine.register_ax(text, Role::TextInput, "留言").unwrap();
    engine.set_focus(Some(text)).unwrap();
    engine.set_text_caret(text, 2);
    engine
        .tick_with_inputs(&ReactiveGraph::new(), root, &[key_input(Key::Enter, false)])
        .unwrap();
    assert_eq!(engine.leaf_text(text).unwrap().content, "ab\n");
    assert!(engine.undo_text(text), "换行应可单独撤销");
    assert_eq!(engine.leaf_text(text).unwrap().content, "ab");
}

// 文本 M8.4:文本节点上空格是输入字符,不再触发激活。
#[test]
fn space_inserts_space_in_text_node() {
    let mut engine = FrameEngine::new(viewport());
    let node = text_with(&mut engine, "ab");
    engine.set_text_caret(node, 2);
    engine
        .tick_with_inputs(&ReactiveGraph::new(), node, &[key_input(Key::Space, false)])
        .unwrap();
    assert_eq!(engine.leaf_text(node).unwrap().content, "ab ");
}

// 文本 M8.4:组合提交整体作为单个撤销步。
#[test]
fn composition_commit_pushes_single_history_entry() {
    let mut engine = FrameEngine::new(viewport());
    let node = text_with(&mut engine, "ab");
    engine.set_text_caret(node, 2);
    assert!(engine.begin_composition(node));
    assert!(engine.update_composition(node, "ni"));
    assert_eq!(engine.leaf_text(node).unwrap().content, "abni");
    assert!(engine.update_composition(node, "你好"));
    assert_eq!(engine.leaf_text(node).unwrap().content, "ab你好");
    assert!(engine.commit_composition(node, "你好"));
    assert_eq!(engine.leaf_text(node).unwrap().content, "ab你好");
    assert_eq!(engine.caret(node), Some(2 + "你好".len()));
    assert!(engine.undo_text(node), "组合应整体可撤销");
    assert_eq!(engine.leaf_text(node).unwrap().content, "ab");
}

// 文本 M8.4:取消组合还原内容且不产生历史。
#[test]
fn composition_cancel_restores_content_without_history() {
    let mut engine = FrameEngine::new(viewport());
    let node = text_with(&mut engine, "ab");
    engine.set_text_caret(node, 2);
    assert!(engine.begin_composition(node));
    assert!(engine.update_composition(node, "预编辑"));
    assert!(engine.cancel_composition(node));
    assert_eq!(engine.leaf_text(node).unwrap().content, "ab");
    assert_eq!(engine.caret(node), Some(2));
    assert!(!engine.can_undo_text(node), "取消不应产生撤销步");
}

// 文本 M8.4b:焦点在 input 容器上时,组合输入必须下沉到文本叶子。
#[test]
fn composition_commits_into_focused_container_leaf() {
    let mut engine = FrameEngine::new(viewport());
    let leaf = text_with(&mut engine, "ab");
    let input = engine.create_node();
    engine.insert_child(input, leaf, InsertPos::Append).unwrap();
    engine.register_ax(input, Role::TextInput, "昵称").unwrap();
    engine.set_focus(Some(input)).expect("焦点可设");
    engine.set_text_caret(leaf, 2);
    assert!(engine.begin_composition_to_focus());
    assert!(engine.update_composition_to_focus("ni"));
    assert_eq!(engine.leaf_text(leaf).unwrap().content, "abni");
    assert!(engine.commit_composition_to_focus("你"));
    assert_eq!(engine.leaf_text(leaf).unwrap().content, "ab你");
}

// 文本 M8.4b:undo/redo/backspace *_to_focus 在容器焦点下同样下沉到叶,
// 与同族 begin/update/commit/insert/apply_text_key 解析口径一致(E9-M2 R2)。
#[test]
fn undo_text_to_focus_resolves_container_focus_to_leaf() {
    let mut engine = FrameEngine::new(viewport());
    let leaf = text_with(&mut engine, "ab");
    let input = engine.create_node();
    engine.insert_child(input, leaf, InsertPos::Append).unwrap();
    engine.register_ax(input, Role::TextInput, "昵称").unwrap();
    engine.set_focus(Some(input)).expect("焦点可设");
    engine.set_text_caret(leaf, 2);
    assert!(engine.insert_text_to_focus("你"));
    assert_eq!(engine.leaf_text(leaf).unwrap().content, "ab你");
    assert!(engine.undo_text_to_focus(), "undo 必须经容器焦点解析到叶");
    assert_eq!(engine.leaf_text(leaf).unwrap().content, "ab");
    assert!(engine.redo_text_to_focus(), "redo 必须经容器焦点解析到叶");
    assert_eq!(engine.leaf_text(leaf).unwrap().content, "ab你");
    assert!(
        engine.backspace_to_focus(),
        "backspace 必须经容器焦点解析到叶"
    );
    assert_eq!(engine.leaf_text(leaf).unwrap().content, "ab");
}

// 文本 M8.4b:容器焦点下空格同样下沉到文本叶子。
#[test]
fn space_inserts_into_focused_container_leaf() {
    let mut engine = FrameEngine::new(viewport());
    let leaf = text_with(&mut engine, "ab");
    let input = engine.create_node();
    engine.insert_child(input, leaf, InsertPos::Append).unwrap();
    engine.register_ax(input, Role::TextInput, "昵称").unwrap();
    engine.set_focus(Some(input)).expect("焦点可设");
    engine.set_text_caret(leaf, 2);
    engine
        .tick_with_inputs(
            &ReactiveGraph::new(),
            input,
            &[key_input(Key::Space, false)],
        )
        .unwrap();
    assert_eq!(engine.leaf_text(leaf).unwrap().content, "ab ");
}

// 文本 M8.4:更新预编辑时原位替换,不累积。
#[test]
fn composition_update_replaces_preedit_in_place() {
    let mut engine = FrameEngine::new(viewport());
    let node = text_with(&mut engine, "ab");
    engine.set_text_caret(node, 2);
    assert!(engine.begin_composition(node));
    assert!(engine.update_composition(node, "ni"));
    assert_eq!(engine.leaf_text(node).unwrap().content, "abni");
    assert!(engine.update_composition(node, "n"));
    assert_eq!(engine.leaf_text(node).unwrap().content, "abn");
    assert!(engine.commit_composition(node, "你"));
    assert_eq!(engine.leaf_text(node).unwrap().content, "ab你");
}

#[test]
fn redo_restores_undone_edit() {
    let mut engine = FrameEngine::new(Size {
        width: 100.0,
        height: 50.0,
    });
    let node = text_with(&mut engine, "abc");
    engine.set_text_caret(node, 3);
    assert!(engine.insert_text(node, "d"));
    assert!(engine.undo_text(node), "撤销应成功");
    assert_eq!(engine.leaf_text(node).unwrap().content, "abc");
    assert!(engine.redo_text(node), "重做应成功");
    assert_eq!(engine.leaf_text(node).unwrap().content, "abcd");
}

#[test]
fn consecutive_insert_edits_form_single_undo_step() {
    let mut engine = FrameEngine::new(Size {
        width: 100.0,
        height: 50.0,
    });
    let node = text_with(&mut engine, "");
    assert!(engine.insert_text(node, "a"));
    assert!(engine.insert_text(node, "b"));
    assert!(engine.insert_text(node, "c"));
    assert_eq!(engine.leaf_text(node).unwrap().content, "abc");
    assert!(engine.undo_text(node), "一次撤销应回到空白");
    assert_eq!(engine.leaf_text(node).unwrap().content, "");
    assert!(!engine.can_undo_text(node), "合并后不应再有第二层撤销");
}

#[test]
fn consecutive_backspaces_merge_into_single_undo_step() {
    let mut engine = FrameEngine::new(Size {
        width: 100.0,
        height: 50.0,
    });
    let node = text_with(&mut engine, "abc");
    engine.set_text_caret(node, 3);
    assert!(engine.backspace(node));
    assert!(engine.backspace(node));
    assert_eq!(engine.leaf_text(node).unwrap().content, "a");
    assert!(engine.undo_text(node), "连续退格应合并为一步");
    assert_eq!(engine.leaf_text(node).unwrap().content, "abc");
}

#[test]
fn new_edit_clears_redo_stack() {
    let mut engine = FrameEngine::new(Size {
        width: 100.0,
        height: 50.0,
    });
    let node = text_with(&mut engine, "a");
    engine.set_text_caret(node, 1);
    assert!(engine.insert_text(node, "b"));
    assert!(engine.undo_text(node));
    assert!(engine.can_redo_text(node));
    assert!(engine.insert_text(node, "c"), "新编辑应清空重做栈");
    assert!(!engine.can_redo_text(node));
}

#[test]
fn caret_move_splits_edit_history() {
    let mut engine = FrameEngine::new(Size {
        width: 100.0,
        height: 50.0,
    });
    let node = text_with(&mut engine, "a");
    engine.set_text_caret(node, 1);
    assert!(engine.insert_text(node, "b"), "首步: a→ab");
    engine.set_text_caret(node, 0);
    assert!(engine.insert_text(node, "c"), "第二步: 在开头插入 c");
    assert_eq!(engine.leaf_text(node).unwrap().content, "cab");
    assert!(engine.undo_text(node), "第一次撤销回到 ab");
    assert_eq!(engine.leaf_text(node).unwrap().content, "ab");
}

#[test]
fn undo_restores_previous_content_and_caret() {
    let mut engine = FrameEngine::new(viewport());
    let (_root, text) = editable_text(&mut engine);
    engine.set_text_caret(text, 0);
    engine.insert_text(text, "X");
    assert_eq!(engine.leaf_text(text).unwrap().content, "Xab中c");
    assert!(engine.undo_text(text));
    assert_eq!(engine.leaf_text(text).unwrap().content, "ab中c");
    assert_eq!(engine.caret(text), Some(0));
}

// 文本 M8.5:带富文本 span 的可编辑叶子。
fn rich_editable(
    engine: &mut FrameEngine,
    content: &str,
    spans: Vec<forma_layout::LeafSpan>,
) -> NodeId {
    let root = engine.create_node();
    let text = engine.create_node();
    engine.insert_child(root, text, InsertPos::Append).unwrap();
    engine
        .set_style(
            text,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(200.0),
                    height: forma_layout::Dimension::length(20.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine.set_leaf_rich_text(text, content, 14.0, 400, None, spans);
    engine.register_ax(text, Role::TextInput, "样式").unwrap();
    engine.set_focus(Some(text)).unwrap();
    text
}

fn span(start: u32, end: u32) -> forma_layout::LeafSpan {
    forma_layout::LeafSpan::plain(start, end, 700, 14.0)
}

#[test]
fn insert_before_span_shifts_offsets() {
    let mut engine = FrameEngine::new(viewport());
    let node = rich_editable(&mut engine, "hello world", vec![span(6, 11)]);
    engine.set_text_caret(node, 0);
    assert!(engine.insert_text(node, "X"));
    let leaf = engine.leaf_text(node).unwrap();
    assert_eq!(leaf.content, "Xhello world");
    assert_eq!(leaf.spans.len(), 1);
    assert_eq!((leaf.spans[0].start, leaf.spans[0].end), (7, 12));
}

#[test]
fn rich_span_emits_background_colored_glyphs_and_underline_in_order() {
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 200.0,
    });
    let root = engine.create_node();
    let text = engine.create_node();
    engine.insert_child(root, text, InsertPos::Append).unwrap();
    engine.set_color(text, [20, 20, 20, 255]);
    let fg = [86, 156, 214, 255];
    let bg = [234, 179, 8, 96];
    let spans = vec![forma_layout::LeafSpan::styled(
        0,
        2,
        700,
        14.0,
        Some(fg),
        false,
        true,
        Some(bg),
    )];
    engine.set_leaf_rich_text(text, "fn main", 14.0, 400, None, spans);
    engine.tick(&ReactiveGraph::new(), root).unwrap();
    let frame = engine.record_scene(root).unwrap();
    let bg_pos = frame
        .items
        .iter()
        .position(|it| matches!(it, SceneItem::Rect { rgba, .. } if rgba == &bg))
        .expect("background highlight rect emitted");
    let fg_pos = frame
        .items
        .iter()
        .position(|it| matches!(it, SceneItem::GlyphRun { run, .. } if run.rgba == fg))
        .expect("colored glyph run emitted");
    let ul_pos = frame
        .items
        .iter()
        .rposition(|it| matches!(it, SceneItem::Rect { rect, rgba, .. } if rgba == &fg && (rect.height - 1.25).abs() < 0.01))
        .expect("underline rect emitted");
    assert!(
        bg_pos < fg_pos && fg_pos < ul_pos,
        "draw order: bg -> glyphs -> underline"
    );
    engine.unmount_subtree(text).unwrap();
    assert!(engine.editor.text_backgrounds.get(text).is_none());
    assert!(engine.editor.text_underlines.get(text).is_none());
}

#[test]
fn insert_inside_span_extends_span() {
    let mut engine = FrameEngine::new(viewport());
    let node = rich_editable(&mut engine, "hello world", vec![span(6, 11)]);
    engine.set_text_caret(node, 8);
    assert!(engine.insert_text(node, "AB"));
    let leaf = engine.leaf_text(node).unwrap();
    assert_eq!(leaf.content, "hello woABrld");
    assert_eq!((leaf.spans[0].start, leaf.spans[0].end), (6, 13));
}

#[test]
fn backspace_before_span_shifts_offsets() {
    let mut engine = FrameEngine::new(viewport());
    let node = rich_editable(&mut engine, "hello world", vec![span(6, 11)]);
    engine.set_text_caret(node, 5);
    assert!(engine.backspace(node));
    let leaf = engine.leaf_text(node).unwrap();
    assert_eq!(leaf.content, "hell world");
    assert_eq!((leaf.spans[0].start, leaf.spans[0].end), (5, 10));
}

#[test]
fn deleting_selection_inside_span_drops_span() {
    let mut engine = FrameEngine::new(viewport());
    let node = rich_editable(&mut engine, "abcdef", vec![span(2, 4)]);
    engine.set_text_selection(node, 2, 4);
    assert!(engine.backspace(node));
    let leaf = engine.leaf_text(node).unwrap();
    assert_eq!(leaf.content, "abef");
    assert!(leaf.spans.is_empty(), "整段样式随被删文本一起消失");
}

#[test]
fn undo_restores_spans_and_redo_reapplies() {
    let mut engine = FrameEngine::new(viewport());
    let node = rich_editable(&mut engine, "hello world", vec![span(6, 11)]);
    engine.set_text_caret(node, 0);
    assert!(engine.insert_text(node, "X"));
    assert!(engine.undo_text(node));
    let leaf = engine.leaf_text(node).unwrap();
    assert_eq!((leaf.spans[0].start, leaf.spans[0].end), (6, 11));
    assert!(engine.redo_text(node));
    let leaf = engine.leaf_text(node).unwrap();
    assert_eq!((leaf.spans[0].start, leaf.spans[0].end), (7, 12));
}

#[test]
fn composition_commit_migrates_spans() {
    let mut engine = FrameEngine::new(viewport());
    let node = rich_editable(&mut engine, "ab", vec![span(0, 2)]);
    engine.set_text_caret(node, 1);
    assert!(engine.begin_composition(node));
    assert!(engine.update_composition(node, "n"));
    assert!(engine.commit_composition(node, "你"));
    let leaf = engine.leaf_text(node).unwrap();
    assert_eq!(leaf.content, "a你b");
    assert_eq!(leaf.spans.len(), 1);
    assert_eq!(leaf.spans[0].start, 0);
    assert_eq!(leaf.spans[0].end as usize, leaf.content.len());
}

#[test]
fn p0_arrow_key_updates_caret_on_focused_text_leaf() {
    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(viewport());
    let (root, text) = editable_text(&mut engine);
    engine
        .tick_with_inputs(&graph, root, &[key_input(Key::ArrowRight, false)])
        .unwrap();
    assert_eq!(engine.caret(text), Some(1));
}
// MOTION-M5:入场过渡淡入 + 上移,静止后自动清理,子项继承透明度。
// motion_active 跟随两张动效表:起过渡/起惯性后为真,步进到静止后为假。
#[test]
fn motion_active_reflects_fades_and_inertia() {
    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(viewport());
    let root = sample_tree(&mut engine);
    engine.tick(&graph, root).unwrap();
    let child = engine.tree().children(root).unwrap()[0];
    assert!(!engine.motion_active());

    engine.begin_enter_transition(child);
    assert!(engine.motion_active());
    for _ in 0..600 {
        engine.step_motion(1.0 / 60.0);
        if !engine.motion_active() {
            break;
        }
    }
    assert!(!engine.motion_active());

    engine.begin_scroll_fling(child, 600.0);
    assert!(engine.motion_active());
    for _ in 0..600 {
        engine.step_motion(1.0 / 60.0);
        if !engine.motion_active() {
            break;
        }
    }
    assert!(!engine.motion_active());
}

#[test]
fn enter_transition_fades_in_and_settles() {
    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(viewport());
    let root = sample_tree(&mut engine);
    engine.set_color(root, [200, 100, 50, 255]);
    engine.tick(&graph, root).unwrap();
    let child = engine.tree().children(root).unwrap()[0];
    engine.set_color(child, [255, 0, 0, 255]);
    engine.begin_enter_transition(child);
    engine.step_motion(1.0 / 60.0);
    engine.tick(&graph, root).unwrap();

    let items = engine.record_scene(root).unwrap().items;
    let faded = items
            .iter()
            .find(|i| matches!(i, SceneItem::Rect { rect, .. } if rect.width == 50.0 && rect.height == 50.0))
            .unwrap();
    match faded {
        SceneItem::Rect { rgba, rect, .. } => {
            assert!(
                rgba[3] > 0 && rgba[3] < 200,
                "首帧应半透明,实际 alpha={}",
                rgba[3]
            );
            let y_initial = rect.y;
            for _ in 0..120 {
                engine.step_motion(1.0 / 60.0);
            }
            engine.tick(&graph, root).unwrap();
            assert!(!engine.motion.is_active(), "静止后过渡应清理");
            let settled = engine.record_scene(root).unwrap().items;
            let settled_rect = settled
                    .iter()
                    .find(|i| matches!(i, SceneItem::Rect { rect, .. } if rect.width == 50.0 && rect.height == 50.0))
                    .unwrap();
            match settled_rect {
                SceneItem::Rect { rgba, rect, .. } => {
                    assert_eq!(rgba[3], 255, "静止后不透明");
                    assert!(y_initial > rect.y, "初始下移应在过渡后回到原位");
                }
                _ => unreachable!(),
            }
        }
        _ => unreachable!(),
    }
}

#[test]
fn with_alpha_scales_alpha_channel_only() {
    assert_eq!(with_alpha([10, 20, 30, 255], 0.5), [10, 20, 30, 128]);
    assert_eq!(with_alpha([10, 20, 30, 255], 1.0), [10, 20, 30, 255]);
    assert_eq!(with_alpha([10, 20, 30, 0], 0.9), [10, 20, 30, 0]);
}

/// R-M3:干净帧不重排、不重提交(场景与上一帧逐项相等)。
#[test]
fn static_frame_skips_relayout_and_backend_submit() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct CountingBackend {
        submits: Arc<AtomicU64>,
    }
    impl forma_kernel::RenderBackend for CountingBackend {
        fn backend_kind(&self) -> forma_kernel::BackendKind {
            forma_kernel::BackendKind::Custom
        }
        fn capabilities(&self) -> forma_kernel::RenderCapabilities {
            forma_kernel::RenderCapabilities {
                supports_readback: false,
                max_layers: 0,
            }
        }
        fn submit_frame(
            &mut self,
            _frame: &RecordedSceneFrame,
        ) -> Result<forma_kernel::FrameStats, FormaError> {
            self.submits.fetch_add(1, Ordering::Relaxed);
            Ok(forma_kernel::FrameStats {
                raster_time_ns: 0,
                draw_calls: 0,
                gpu_time_ns: 0,
            })
        }
        fn readback_rgba(&mut self, _region: Option<Rect>) -> Result<PixelBuffer, FormaError> {
            Err(FormaError::CapabilityDenied {
                extension: "render".into(),
                reason: "test backend".into(),
            })
        }
        fn sample_luminance_stats(&self, _region: Rect) -> Option<forma_kernel::LuminanceStats> {
            None
        }
    }

    let submits = Arc::new(AtomicU64::new(0));
    let mut engine = FrameEngine::new(Size {
        width: 300.0,
        height: 200.0,
    });
    engine.set_backend(Box::new(CountingBackend {
        submits: submits.clone(),
    }));
    let graph = ReactiveGraph::new();
    let root = sample_tree(&mut engine);
    engine.set_color(root, [59, 130, 246, 255]);
    let first = engine.tick(&graph, root).unwrap();
    assert!(first.layout_passes > 0, "首帧必须布局");
    assert_eq!(submits.load(Ordering::Relaxed), 1);
    let second = engine.tick(&graph, root).unwrap();
    assert_eq!(second.layout_passes, 0, "干净帧不得重排(R-M3)");
    assert_eq!(second.scene_changed, 0, "场景未变化");
    assert_eq!(submits.load(Ordering::Relaxed), 1, "场景全等时后端提交跳过");
}

/// R-M5:脏矩形交给后端——首帧整视口,变化帧非空且落在视口内。
#[test]
fn damaged_submit_receives_change_region() {
    use std::sync::{Arc, Mutex};

    struct DamageSpy {
        calls: Arc<Mutex<Vec<Vec<Rect>>>>,
        full: Arc<Mutex<u32>>,
    }
    impl forma_kernel::RenderBackend for DamageSpy {
        fn backend_kind(&self) -> forma_kernel::BackendKind {
            forma_kernel::BackendKind::Custom
        }
        fn capabilities(&self) -> forma_kernel::RenderCapabilities {
            forma_kernel::RenderCapabilities {
                supports_readback: false,
                max_layers: 0,
            }
        }
        fn submit_frame(
            &mut self,
            _frame: &RecordedSceneFrame,
        ) -> Result<forma_kernel::FrameStats, FormaError> {
            *self.full.lock().unwrap() += 1;
            Ok(forma_kernel::FrameStats {
                raster_time_ns: 0,
                draw_calls: 0,
                gpu_time_ns: 0,
            })
        }
        fn submit_frame_damaged(
            &mut self,
            _frame: &RecordedSceneFrame,
            damage: &[Rect],
        ) -> Result<forma_kernel::FrameStats, FormaError> {
            self.calls.lock().unwrap().push(damage.to_vec());
            Ok(forma_kernel::FrameStats {
                raster_time_ns: 0,
                draw_calls: 0,
                gpu_time_ns: 0,
            })
        }
        fn readback_rgba(&mut self, _region: Option<Rect>) -> Result<PixelBuffer, FormaError> {
            Err(FormaError::CapabilityDenied {
                extension: "render".into(),
                reason: "test backend".into(),
            })
        }
        fn sample_luminance_stats(&self, _region: Rect) -> Option<forma_kernel::LuminanceStats> {
            None
        }
    }

    let calls = Arc::new(Mutex::new(Vec::new()));
    let full = Arc::new(Mutex::new(0));
    let mut engine = FrameEngine::new(Size {
        width: 300.0,
        height: 200.0,
    });
    engine.set_backend(Box::new(DamageSpy {
        calls: calls.clone(),
        full: full.clone(),
    }));
    let graph = ReactiveGraph::new();
    let root = sample_tree(&mut engine);
    engine.set_color(root, [59, 130, 246, 255]);
    engine.tick(&graph, root).unwrap();
    {
        // 首帧一律整帧提交(像素缓冲为透明底,局部绘制会留空洞)。
        assert_eq!(*full.lock().unwrap(), 1, "首帧整帧提交一次");
        assert!(calls.lock().unwrap().is_empty(), "首帧不走脏区路径");
    }

    // 干净帧不提交。
    engine.tick(&graph, root).unwrap();
    assert_eq!(*full.lock().unwrap(), 1, "场景全等时跳过提交");

    // 改色后变化帧应带非空脏区,且不超出视口。
    engine.set_color(root, [10, 200, 10, 255]);
    let report = engine.tick(&graph, root).unwrap();
    assert!(report.scene_changed > 0);
    let recorded = calls.lock().unwrap();
    assert_eq!(recorded.len(), 1, "变化帧走脏区提交一次");
    let damage = &recorded[0];
    assert!(!damage.is_empty(), "变化帧必须给出脏区");
    for r in damage {
        assert!(r.x >= 0.0 && r.y >= 0.0, "脏区不得越出视口左上");
        assert!(
            r.x + r.width <= 300.0 + f32::EPSILON && r.y + r.height <= 200.0 + f32::EPSILON,
            "脏区不得越出视口右下"
        );
    }
}

/// R-M3:过渡帧只重绘、不重排(alpha/位移变化不触发 P3)。
#[test]
fn transition_frames_skip_relayout_but_repaint() {
    let mut engine = FrameEngine::new(Size {
        width: 300.0,
        height: 200.0,
    });
    let graph = ReactiveGraph::new();
    let root = sample_tree(&mut engine);
    engine.set_color(root, [59, 130, 246, 255]);
    engine.tick(&graph, root).unwrap();
    engine.begin_enter_transition(root);
    for _ in 0..5 {
        engine.step_motion(1.0 / 60.0);
        let report = engine.tick(&graph, root).unwrap();
        assert_eq!(report.layout_passes, 0, "过渡帧不得重排");
        assert!(report.scene_changed > 0, "过渡帧应重绘");
    }
}

/// R-M3:文本内容变化必须触发重排(指纹检测)。
#[test]
fn text_edit_triggers_relayout() {
    let mut engine = FrameEngine::new(Size {
        width: 300.0,
        height: 200.0,
    });
    let graph = ReactiveGraph::new();
    let root = sample_tree(&mut engine);
    engine.set_leaf_text(root, "标题", 14.0, 400, None);
    engine.tick(&graph, root).unwrap();
    engine.set_leaf_text(root, "标题变了", 14.0, 400, None);
    let report = engine.tick(&graph, root).unwrap();
    assert!(report.layout_passes > 0, "文本变化须重排(R-M3 指纹)");
}

// ---- R-M4 脏矩形 ----

/// 帧间无变化:脏矩形为空,后端提交被跳过(R-M4)。
#[test]
fn damage_empty_for_identical_frames() {
    let mut engine = FrameEngine::new(Size {
        width: 300.0,
        height: 200.0,
    });
    let graph = ReactiveGraph::new();
    let root = sample_tree(&mut engine);
    engine.tick(&graph, root).unwrap();
    let report = engine.tick(&graph, root).unwrap();
    assert_eq!(report.scene_changed, 0);
    assert!(report.damage.is_empty(), "无变化帧不得产生脏矩形");
}

/// 滚动平移子树时:脏矩形同时覆盖旧位置与新位置(R-M4)。
#[test]
fn damage_covers_old_and_new_bounds_on_scroll() {
    let mut engine = FrameEngine::new(Size {
        width: 300.0,
        height: 200.0,
    });
    let graph = ReactiveGraph::new();
    let root = sample_tree(&mut engine);
    for node in engine.tree().children(root).unwrap() {
        engine.set_color(node, [200, 200, 200, 255]);
    }
    engine.tick(&graph, root).unwrap();
    let b = engine.tree().children(root).unwrap()[1];
    let before = layout_rect(&mut engine, b);
    engine.set_scroll_offset(root, 10.0).unwrap();
    let report = engine.tick(&graph, root).unwrap();
    assert!(report.scene_changed > 0, "滚动帧应检测到场景变化");
    // 脏矩形按视口裁剪:新位置 -10..40 被裁到 0..40。
    let shifted_clipped = Rect {
        y: 0.0,
        height: before.height - 10.0,
        ..before
    };
    assert!(
        contains_rect(&report.damage, before),
        "脏矩形须覆盖旧位置 {before:?},实际 {damage:?}",
        damage = report.damage
    );
    assert!(
        contains_rect(&report.damage, shifted_clipped),
        "脏矩形须覆盖新位置(视口裁剪后){shifted_clipped:?}"
    );
}

/// 删除尾子节点:脏矩形覆盖腾空的原位置(R-M4)。
///
/// 注意:前序节点被删时,后续兄弟会平移补位,原地可视结果可能不变——
/// 这正是脏矩形存在的意义(只重绘真正变化的区域)。
#[test]
fn damage_covers_vacated_area_when_child_removed() {
    let mut engine = FrameEngine::new(Size {
        width: 300.0,
        height: 200.0,
    });
    let graph = ReactiveGraph::new();
    let root = sample_tree(&mut engine);
    for node in engine.tree().children(root).unwrap() {
        engine.set_color(node, [200, 200, 200, 255]);
    }
    engine.tick(&graph, root).unwrap();
    let b = engine.tree().children(root).unwrap()[1];
    let vacated = layout_rect(&mut engine, b);
    engine.detach_node(b).unwrap();
    engine.invalidate_layout();
    let report = engine.tick(&graph, root).unwrap();
    assert!(
        contains_rect(&report.damage, vacated),
        "被删节点腾空区域必须进入脏矩形"
    );
}

/// 重叠脏矩形合并为一块(R-M4)。
#[test]
fn damage_rects_merge_when_overlapping() {
    let viewport = Rect {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 100.0,
    };
    let prev = vec![SceneItem::Rect {
        rect: Rect {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 20.0,
        },
        rgba: [255, 0, 0, 255],
        clip: None,
    }];
    let next = vec![
        SceneItem::Rect {
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 20.0,
                height: 20.0,
            },
            rgba: [0, 255, 0, 255],
            clip: None,
        },
        SceneItem::Rect {
            rect: Rect {
                x: 10.0,
                y: 10.0,
                width: 20.0,
                height: 20.0,
            },
            rgba: [0, 0, 255, 255],
            clip: None,
        },
    ];
    let damage = damage_between(&prev, &next, viewport);
    assert_eq!(damage.len(), 1, "重叠脏矩形应合并为一块");
    assert!(damage[0].width >= 30.0 && damage[0].height >= 30.0);
}

/// 脏矩形按视口裁剪;视口外变化不产生重绘(R-M4)。
#[test]
fn damage_is_clipped_to_viewport() {
    let viewport = Rect {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 100.0,
    };
    let off_screen = vec![SceneItem::Rect {
        rect: Rect {
            x: 500.0,
            y: 500.0,
            width: 20.0,
            height: 20.0,
        },
        rgba: [255, 0, 0, 255],
        clip: None,
    }];
    assert!(damage_between(&[], &off_screen, viewport).is_empty());
    let partially = vec![SceneItem::Rect {
        rect: Rect {
            x: -5.0,
            y: -5.0,
            width: 20.0,
            height: 20.0,
        },
        rgba: [255, 0, 0, 255],
        clip: None,
    }];
    let damage = damage_between(&[], &partially, viewport);
    assert_eq!(damage.len(), 1);
    assert!((damage[0].x - 0.0).abs() < 0.5 && (damage[0].width - 15.0).abs() < 0.5);
}

/// 布局矩形(round 后)辅助。
fn layout_rect(engine: &mut FrameEngine, node: NodeId) -> Rect {
    let l = engine.cache().final_layout(node).unwrap();
    Rect {
        x: l.location.x,
        y: l.location.y,
        width: l.size.width,
        height: l.size.height,
    }
}

/// 表面材质夹具:200×100 view 节点,可选绑定角色与材质。
fn surface_fixture(
    role: Option<SurfaceRole>,
    material: Option<ResolvedMaterial>,
) -> (FrameEngine, NodeId, NodeId) {
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 320.0,
    });
    let root = engine.create_node();
    let view = engine.create_node();
    engine.insert_child(root, view, InsertPos::Append).unwrap();
    for node in [root, view] {
        engine
            .set_style(
                node,
                forma_layout::Style {
                    size: Size {
                        width: Dimension::length(200.0),
                        height: Dimension::length(100.0),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
    }
    engine.bind_surface_role(view, role);
    engine.bind_surface_material(view, material);
    engine.tick(&ReactiveGraph::new(), root).unwrap();
    (engine, root, view)
}

/// 期望底色的场景项(0.5px 容差命中节点中心)。
fn rect_at(frame: &RecordedSceneFrame, x: f32, y: f32) -> Option<[u8; 4]> {
    frame.items.iter().find_map(|item| match item {
        SceneItem::Rect { rect, rgba, .. }
            if x >= rect.x
                && x < rect.x + rect.width
                && y >= rect.y
                && y < rect.y + rect.height =>
        {
            Some(*rgba)
        }
        _ => None,
    })
}

#[test]
fn scrim_material_uses_fixed_mask_alpha() {
    let env = AdaptiveEnvironment {
        glass_opacity: 1.0,
        ..AdaptiveEnvironment::default()
    };
    let (mut engine, root, _view) = surface_fixture(
        Some(SurfaceRole::Scrim),
        Some(ResolvedMaterial {
            color: [255, 255, 255, 255],
            border: None,
        }),
    );
    engine.set_adaptive_environment(env).unwrap();
    engine.tick(&ReactiveGraph::new(), root).unwrap();
    let frame = engine.record_scene(root).unwrap();
    let rgba = rect_at(&frame, 100.0, 50.0).expect("Scrim 表面应有底色矩形");
    let expect = (255.0_f32 * SCRIM_ALPHA).round() as u8;
    assert_eq!(rgba[3], expect, "Scrim 遮罩恒为 32% 不透明,不随玻璃滑块走");
}

#[test]
fn chrome_material_alpha_follows_glass_opacity() {
    let (mut engine, root, _view) = surface_fixture(
        Some(SurfaceRole::Chrome),
        Some(ResolvedMaterial {
            color: [10, 20, 30, 255],
            border: None,
        }),
    );
    let full = AdaptiveEnvironment {
        glass_opacity: 1.0,
        ..AdaptiveEnvironment::default()
    };
    engine.set_adaptive_environment(full).unwrap();
    engine.tick(&ReactiveGraph::new(), root).unwrap();
    let frame = engine.record_scene(root).unwrap();
    let rgba = rect_at(&frame, 100.0, 50.0).expect("Chrome 表面应有底色矩形");
    assert_eq!(rgba, [10, 20, 30, 255], "glass_opacity=1 时全不透明染色");
    let half = AdaptiveEnvironment {
        glass_opacity: 0.5,
        ..AdaptiveEnvironment::default()
    };
    engine.set_adaptive_environment(half).unwrap();
    engine.tick(&ReactiveGraph::new(), root).unwrap();
    let frame = engine.record_scene(root).unwrap();
    let rgba = rect_at(&frame, 100.0, 50.0).unwrap();
    assert_eq!(
        rgba[3],
        (255.0_f32 * 0.5).round() as u8,
        "Chrome 染色随玻璃滑块减半"
    );
}

#[test]
fn material_border_paints_edge_bars_on_high_contrast() {
    let env = AdaptiveEnvironment {
        contrast_mode: forma_kernel::ContrastMode::High,
        ..AdaptiveEnvironment::default()
    };
    let (mut engine, root, _view) = surface_fixture(
        Some(SurfaceRole::Elevated),
        Some(ResolvedMaterial {
            color: [255, 255, 255, 255],
            border: Some([0, 0, 0, 255]),
        }),
    );
    engine.set_adaptive_environment(env).unwrap();
    let mut tokens = hc_tokens();
    tokens.surface_border_width = 2;
    engine.set_resolved_tokens(tokens);
    engine.tick(&ReactiveGraph::new(), root).unwrap();
    let frame = engine.record_scene(root).unwrap();
    let border_items = frame
        .items
        .iter()
        .filter(|item| match item {
            SceneItem::Rect { rgba, rect, .. } => {
                *rgba == [0, 0, 0, 255] && rect.width.min(rect.height) <= 2.0
            }
            _ => false,
        })
        .count();
    assert!(
        border_items >= 4,
        "高对比材质描边应沿四边出实线条目,实际 {border_items} 条"
    );
    // 材质底色替代令牌角色推断:中心仍是材质色。
    let rgba = rect_at(&frame, 100.0, 50.0).unwrap();
    assert_eq!(rgba, [255, 255, 255, 255]);
}

#[test]
fn nodes_without_surface_binding_keep_token_fill() {
    let (engine, root, _view) = surface_fixture(None, None);
    let frame = engine.record_scene(root).unwrap();
    let before = engine.node_color(root);
    let rgba = rect_at(&frame, 100.0, 50.0);
    assert_eq!(
        rgba.map(|r| r[3]),
        before.map(|c| c[3]),
        "未声明 Surface 的节点填充行为不变"
    );
}

#[test]
fn surface_role_reports_bound_binding() {
    let (engine, _root, view) = surface_fixture(Some(SurfaceRole::Transient), None);
    assert_eq!(engine.surface_role(view), Some(SurfaceRole::Transient));
    // 默认环境 glass_opacity = 0.6:Transient 染色即 0.6。
    assert!((engine.surface_fill_alpha(view) - 0.6).abs() < 1e-6);
}

/// 脏矩形是否完整覆盖目标矩形(0.5px 容差)。
fn contains_rect(damage: &[Rect], target: Rect) -> bool {
    damage.iter().any(|d| {
        d.x <= target.x + 0.5
            && d.y <= target.y + 0.5
            && d.x + d.width >= target.x + target.width - 0.5
            && d.y + d.height >= target.y + target.height - 0.5
    })
}
// ---- 声明行高(L-M4 `line_height_px`)必须在布局、字形、光标三处同时生效 ----

/// 定宽 200 列 + 35 个 14px 汉字(折成 3 行)的夹具。
fn line_height_fixture(line_height: Option<f32>) -> (FrameEngine, NodeId, NodeId) {
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 320.0,
    });
    let root = engine.create_node();
    let text = engine.create_node();
    engine.insert_child(root, text, InsertPos::Append).unwrap();
    engine
        .set_style(
            root,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::auto(),
                },
                flex_direction: forma_layout::FlexDirection::Column,
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine.set_leaf_text(
        text,
        "这是一段很长的中文说明文字用来验证定宽列内文本按折行高度占位而不是按单行高度",
        14.0,
        400,
        line_height,
    );
    engine.tick(&ReactiveGraph::new(), root).unwrap();
    (engine, root, text)
}

/// 每个字形运行的顶边,按行聚类(同一行内字形顶差 < 0.5px)后的行顶序列。
fn glyph_line_tops(engine: &FrameEngine, text: NodeId) -> Vec<f32> {
    let mut tops: Vec<f32> = Vec::new();
    if let Some(runs) = engine.editor.glyph_runs.get(text) {
        for entry in runs {
            tops.push(entry.bounds.y);
        }
    }
    tops.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut lines: Vec<f32> = Vec::new();
    for top in tops {
        if lines.last().is_none_or(|last| top - *last >= 0.5) {
            lines.push(top);
        }
    }
    lines
}

#[test]
fn declared_line_height_sets_wrapped_layout_height() {
    let (engine, _root, text) = line_height_fixture(Some(30.0));
    let height = engine.cache().final_layout(text).unwrap().size.height;
    assert!(
        (height - 90.0).abs() < 1.0,
        "3 行 × 声明行高 30 应为 90,实际 {height}"
    );
}

#[test]
fn declared_line_height_spaces_glyph_lines() {
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 320.0,
    });
    let root = engine.create_node();
    let text = engine.create_node();
    engine.insert_child(root, text, InsertPos::Append).unwrap();
    engine
        .set_style(
            root,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::auto(),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            text,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(60.0),
                    height: Dimension::auto(),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    // 60px 宽放不下两组 HHHH(约 90px):折成 4 行,每行 4 个同高字形。
    engine.set_leaf_text(text, "HHHH HHHH HHHH HHHH", 14.0, 400, Some(30.0));
    engine.tick(&ReactiveGraph::new(), root).unwrap();
    let lines = glyph_line_tops(&engine, text);
    assert_eq!(lines.len(), 4, "应折成 4 行,行顶 {lines:?}");
    for pair in lines.windows(2) {
        assert!(
            ((pair[1] - pair[0]) - 30.0).abs() < 0.6,
            "字形行距应为声明行高 30,行顶 {lines:?}"
        );
    }
}

#[test]
fn focused_caret_rect_returns_focused_text_caret() {
    let (mut engine, root, text) = line_height_fixture(Some(30.0));
    engine.register_ax(text, Role::TextInput, "输入").unwrap();
    engine.set_focus(Some(text)).unwrap();
    engine.set_text_caret(text, 0);
    engine.tick(&ReactiveGraph::new(), root).unwrap();
    let expected = engine.editor.caret_rects.get(text).unwrap();
    let (node, rect) = engine.focused_caret_rect().unwrap();
    assert_eq!(node, text);
    assert_eq!(rect, *expected);
}

#[test]
fn focused_caret_rect_is_none_without_text_focus() {
    let (mut engine, root, text) = line_height_fixture(Some(30.0));
    engine.register_ax(text, Role::TextInput, "输入").unwrap();
    // 不设焦点。
    engine.set_text_caret(text, 0);
    engine.tick(&ReactiveGraph::new(), root).unwrap();
    assert!(engine.editor.caret_rects.get(text).is_some());
    assert!(engine.focused_caret_rect().is_none());

    // 焦点落在非文本域节点上同样返回 None。
    let button = engine.create_node();
    engine
        .insert_child(root, button, InsertPos::Append)
        .unwrap();
    engine.register_ax(button, Role::Button, "按钮").unwrap();
    engine.set_focus(Some(button)).unwrap();
    engine.tick(&ReactiveGraph::new(), root).unwrap();
    assert!(engine.focused_caret_rect().is_none());
}

#[test]
fn focused_caret_rect_is_none_when_role_is_not_text_input() {
    let (mut engine, root, text) = line_height_fixture(Some(30.0));
    // 文本叶子但语义角色是 Text(标签),不应被当作输入法目标。
    engine.register_ax(text, Role::Text, "标签").unwrap();
    engine.set_focus(Some(text)).unwrap();
    engine.set_text_caret(text, 0);
    engine.tick(&ReactiveGraph::new(), root).unwrap();
    assert!(engine.focused_caret_rect().is_none());
}

#[test]
fn declared_line_height_spaces_caret_lines() {
    let (mut engine, root, text) = line_height_fixture(Some(30.0));
    engine.set_text_caret(text, 0);
    engine.tick(&ReactiveGraph::new(), root).unwrap();
    let first = engine.editor.caret_rects.get(text).unwrap().y;
    // 第 2 行行首:14 个汉字 × 3 字节。
    engine.set_text_caret(text, 42);
    engine.tick(&ReactiveGraph::new(), root).unwrap();
    let second = engine.editor.caret_rects.get(text).unwrap().y;
    assert!(
        ((second - first) - 30.0).abs() < 0.6,
        "光标换行应下移声明行高 30,实际 {}",
        second - first
    );
}

#[test]
fn default_line_height_is_kept_when_none_is_declared() {
    let (engine, _root, text) = line_height_fixture(None);
    let height = engine.cache().final_layout(text).unwrap().size.height;
    assert!(
        height > 40.0 && height < 90.0,
        "默认行高应保持原行为,实际 {height}"
    );
}

// E-M7 §2.3:文本与字号不变、只改行高,也必须重排。
#[test]
fn line_height_only_change_triggers_relayout() {
    let (mut engine, root, text) = line_height_fixture(Some(30.0));
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    let before = engine.cache().final_layout(text).unwrap().size.height;
    engine.set_leaf_text(
        text,
        "这是一段很长的中文说明文字用来验证定宽列内文本按折行高度占位而不是按单行高度",
        14.0,
        400,
        Some(40.0),
    );
    engine.tick(&graph, root).unwrap();
    let after = engine.cache().final_layout(text).unwrap().size.height;
    assert!((before - 90.0).abs() < 1.0, "声明行高 30 时高 {before}");
    assert!((after - 120.0).abs() < 1.0, "行高改 40 后高 {after}");
}

// ---- 富文本叶子的声明行高(E-M7 §2.6):与普通叶子同一条路径 ----

/// 首组 `HHHH` 的粗体 span(字节区间 [0, 4))。
fn rich_span() -> forma_layout::LeafSpan {
    forma_layout::LeafSpan::plain(0, 4, 700, 14.0)
}

/// 60px 宽的富文本叶子:`HHHH HHHH HHHH HHHH` 折成 4 行,首组为粗体 span。
fn rich_leaf_fixture(line_height: Option<f32>) -> (FrameEngine, NodeId, NodeId) {
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 320.0,
    });
    let root = engine.create_node();
    let text = engine.create_node();
    engine.insert_child(root, text, InsertPos::Append).unwrap();
    engine
        .set_style(
            root,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::auto(),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            text,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(60.0),
                    height: Dimension::auto(),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine.set_leaf_rich_text(
        text,
        "HHHH HHHH HHHH HHHH",
        14.0,
        400,
        line_height,
        vec![rich_span()],
    );
    engine.tick(&ReactiveGraph::new(), root).unwrap();
    (engine, root, text)
}

#[test]
fn declared_line_height_applies_to_rich_text_leaf() {
    let (engine, _root, text) = rich_leaf_fixture(Some(30.0));
    let height = engine.cache().final_layout(text).unwrap().size.height;
    assert!(
        (height - 120.0).abs() < 1.0,
        "4 行 × 声明行高 30 应为 120,实际 {height}"
    );
    let lines = glyph_line_tops(&engine, text);
    assert_eq!(lines.len(), 4, "应折成 4 行,行顶 {lines:?}");
    for pair in lines.windows(2) {
        assert!(
            ((pair[1] - pair[0]) - 30.0).abs() < 0.6,
            "字形行距应为声明行高 30,行顶 {lines:?}"
        );
    }
}

#[test]
fn rich_text_line_height_change_triggers_relayout() {
    let (mut engine, root, text) = rich_leaf_fixture(Some(30.0));
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    let before = engine.cache().final_layout(text).unwrap().size.height;
    engine.set_leaf_rich_text(
        text,
        "HHHH HHHH HHHH HHHH",
        14.0,
        400,
        Some(40.0),
        vec![rich_span()],
    );
    engine.tick(&graph, root).unwrap();
    let after = engine.cache().final_layout(text).unwrap().size.height;
    assert!((before - 120.0).abs() < 1.0, "声明行高 30 时高 {before}");
    assert!((after - 160.0).abs() < 1.0, "行高改 40 后高 {after}");
}

#[test]
fn rich_text_default_line_height_is_kept_when_none_is_declared() {
    let (engine, _root, text) = rich_leaf_fixture(None);
    let height = engine.cache().final_layout(text).unwrap().size.height;
    assert!(
        height > 60.0 && height < 120.0,
        "未声明行高时应保持字体度量默认(4 行约 80),实际 {height}"
    );
}

// ---- 自适应环境(AX-M17):倍率进布局与字形、越界拒绝、减少动效 ----

/// 光标逐字符位置的首两个不同行顶(跨行步进 = 两者之差)。
fn first_caret_line_tops(engine: &mut FrameEngine, root: NodeId, text: NodeId) -> Vec<f32> {
    let content = engine.leaf_text(text).unwrap().content.clone();
    let mut tops: Vec<f32> = Vec::new();
    for (index, ch) in content.char_indices() {
        engine.set_text_caret(text, index + ch.len_utf8());
        engine.tick(&ReactiveGraph::new(), root).unwrap();
        if let Some(r) = engine.editor.caret_rects.get(text)
            && !tops.iter().any(|t| (t - r.y).abs() < 0.5)
        {
            tops.push(r.y);
        }
        if tops.len() == 2 {
            break;
        }
    }
    tops
}

#[test]
fn text_scale_relayouts_wrapped_text() {
    let (mut engine, root, text) = line_height_fixture(Some(20.0));
    let _inputs = ();
    let base = glyph_line_tops(&engine, text);
    assert!(base.len() >= 2, "夹具应至少折成两行,实际行顶 {base:?}");
    let base_height = engine.cache().final_layout(text).unwrap().size.height;
    engine
        .set_adaptive_environment(AdaptiveEnvironment {
            text_scale: 2.0,
            ..AdaptiveEnvironment::default()
        })
        .unwrap();
    assert_eq!(engine.adaptive_environment().text_scale, 2.0);
    assert!(engine.scene.full_layout_dirty, "倍率变化必须让布局失效");
    engine.tick(&ReactiveGraph::new(), root).unwrap();
    let scaled = glyph_line_tops(&engine, text);
    let scaled_height = engine.cache().final_layout(text).unwrap().size.height;
    assert!(
        scaled.len() > base.len() && scaled_height > base_height,
        "倍率放大后同宽列应折出更多行、叶子更高:{} 行 {base_height}px → {} 行 {scaled_height}px",
        base.len(),
        scaled.len()
    );
    let base_gap = base[1] - base[0];
    let scaled_gap = scaled[1] - scaled[0];
    assert!(
        (scaled_gap - 2.0 * base_gap).abs() < 0.5,
        "行距应随倍率翻倍:{base_gap} → {scaled_gap}"
    );
}

#[test]
fn text_scale_scales_caret_line_step() {
    let (mut engine, root, text) = line_height_fixture(Some(20.0));
    let base = first_caret_line_tops(&mut engine, root, text);
    assert_eq!(base.len(), 2, "光标应跨到第二行,实际行顶 {base:?}");
    engine
        .set_adaptive_environment(AdaptiveEnvironment {
            text_scale: 2.0,
            ..AdaptiveEnvironment::default()
        })
        .unwrap();
    let scaled = first_caret_line_tops(&mut engine, root, text);
    assert_eq!(
        scaled.len(),
        2,
        "放大后光标仍应跨到第二行,实际行顶 {scaled:?}"
    );
    let (base_step, scaled_step) = (base[1] - base[0], scaled[1] - scaled[0]);
    assert!(
        (scaled_step - 2.0 * base_step).abs() < 0.5,
        "光标跨行步进应随倍率翻倍:{base_step} → {scaled_step}"
    );
}

#[test]
fn environment_without_text_scale_change_keeps_layout_fingerprint() {
    let (mut engine, _root, _text) = line_height_fixture(None);
    let _inputs = ();
    engine
        .set_adaptive_environment(AdaptiveEnvironment {
            reduced_motion: true,
            ..AdaptiveEnvironment::default()
        })
        .unwrap();
    assert!(
        !engine.scene.full_layout_dirty,
        "与排版无关的轴不应触发重排"
    );
}

#[test]
fn reduced_motion_skips_enter_and_fling() {
    let (mut engine, root, text) = line_height_fixture(None);
    engine.begin_enter_transition(root);
    engine.begin_scroll_fling(text, 600.0);
    assert!(engine.motion_active(), "默认环境下两个动效都应登记");
    engine
        .set_adaptive_environment(AdaptiveEnvironment {
            reduced_motion: true,
            ..AdaptiveEnvironment::default()
        })
        .unwrap();
    assert!(
        !engine.motion_active(),
        "切到减少动效时在途动效应立即清空(EI-05 空间位移归零)"
    );
    engine.begin_enter_transition(root);
    engine.begin_scroll_fling(text, 600.0);
    assert!(!engine.motion_active(), "减少动效下两个动效入口都不登记");
    engine
        .set_adaptive_environment(AdaptiveEnvironment::default())
        .unwrap();
    engine.begin_enter_transition(root);
    engine.begin_scroll_fling(text, 600.0);
    assert!(engine.motion_active(), "恢复默认环境后应重新登记");
}

#[test]
fn set_viewport_rejects_non_positive() {
    let (mut engine, _root, _text) = line_height_fixture(None);
    let (width, height) = (engine.viewport().width, engine.viewport().height);
    for bad in [
        Size {
            width: 0.0,
            height: 100.0,
        },
        Size {
            width: -1.0,
            height: 100.0,
        },
        Size {
            width: f32::NAN,
            height: 100.0,
        },
        Size {
            width: 100.0,
            height: f32::INFINITY,
        },
    ] {
        assert!(engine.set_viewport(bad).is_err(), "{bad:?} 必须被拒");
    }
    assert_eq!(
        (engine.viewport().width, engine.viewport().height),
        (width, height)
    );
    let window = Size {
        width: 120.0,
        height: 320.0,
    };
    let _inputs = ();
    engine.set_viewport(window).unwrap();
    assert_eq!(engine.viewport().width, 120.0);
    assert!(engine.scene.full_layout_dirty, "视口变化必须让布局失效");
}

#[test]
fn set_adaptive_environment_rejects_invalid_values() {
    let (mut engine, _root, _text) = line_height_fixture(None);
    for env in [
        AdaptiveEnvironment {
            text_scale: 5.0,
            ..AdaptiveEnvironment::default()
        },
        AdaptiveEnvironment {
            text_scale: f32::NAN,
            ..AdaptiveEnvironment::default()
        },
        AdaptiveEnvironment {
            glass_opacity: -0.1,
            ..AdaptiveEnvironment::default()
        },
        AdaptiveEnvironment {
            glass_opacity: 1.1,
            ..AdaptiveEnvironment::default()
        },
    ] {
        assert!(engine.set_adaptive_environment(env).is_err());
    }
    assert_eq!(
        engine.adaptive_environment(),
        AdaptiveEnvironment::default()
    );
}

fn stepped_clock() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NOW: AtomicU64 = AtomicU64::new(0);
    NOW.fetch_add(250_000, Ordering::Relaxed)
}

/// AX-M18:注入时钟下 8 个相位各记一个步长,整帧为 8 段之和。
#[test]
fn telemetry_records_eight_phases_with_injected_clock() {
    let mut engine = FrameEngine::new(viewport());
    let (root, _buttons) = three_button_tree(&mut engine);
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.set_telemetry_clock(stepped_clock);
    engine.tick(&graph, root).unwrap();
    let telemetry = engine.telemetry();
    assert_eq!(telemetry.frames(), 1);
    for phase in FramePhase::all() {
        assert_eq!(telemetry.last_ns(phase), 250_000, "{phase:?}");
    }
    assert_eq!(telemetry.frame_last_ns(), 2_000_000);
    engine.tick(&graph, root).unwrap();
    assert_eq!(engine.telemetry().frames(), 2);
}

/// AX-M18:观测时钟回退时该段记 0,不 panic、不回绕。
#[test]
fn telemetry_ignores_clock_that_goes_backwards() {
    use std::sync::atomic::{AtomicU64, Ordering};
    fn backwards() -> u64 {
        static NOW: AtomicU64 = AtomicU64::new(1_000_000);
        NOW.fetch_sub(1, Ordering::Relaxed)
    }
    let mut engine = FrameEngine::new(viewport());
    let root = sample_tree(&mut engine);
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.set_telemetry_clock(backwards);
    engine.tick(&graph, root).unwrap();
    let telemetry = engine.telemetry();
    assert_eq!(telemetry.frames(), 1);
    assert_eq!(telemetry.last_ns(FramePhase::InputEnvIngestion), 0);
    assert_eq!(telemetry.frame_last_ns(), 0);
}

/// AX-M18:后端提交(离屏光栅)的耗时记在 P6,不记在 P5。
#[test]
fn raster_cost_lands_in_p6_not_p5() {
    use std::sync::atomic::{AtomicU64, Ordering};
    static WALL: AtomicU64 = AtomicU64::new(0);
    struct CostlyBackend;
    impl forma_kernel::RenderBackend for CostlyBackend {
        fn backend_kind(&self) -> forma_kernel::BackendKind {
            forma_kernel::BackendKind::Custom
        }
        fn capabilities(&self) -> forma_kernel::RenderCapabilities {
            forma_kernel::RenderCapabilities {
                supports_readback: false,
                max_layers: 0,
            }
        }
        fn submit_frame(
            &mut self,
            _frame: &RecordedSceneFrame,
        ) -> Result<forma_kernel::FrameStats, FormaError> {
            WALL.fetch_add(5_000_000, Ordering::Relaxed);
            Ok(forma_kernel::FrameStats {
                raster_time_ns: 5_000_000,
                draw_calls: 1,
                gpu_time_ns: 0,
            })
        }
        fn readback_rgba(&mut self, _region: Option<Rect>) -> Result<PixelBuffer, FormaError> {
            Err(FormaError::CapabilityDenied {
                extension: "render".into(),
                reason: "test backend".into(),
            })
        }
        fn sample_luminance_stats(&self, _region: Rect) -> Option<forma_kernel::LuminanceStats> {
            None
        }
    }
    let mut engine = FrameEngine::new(viewport());
    engine.set_backend(Box::new(CostlyBackend));
    let root = sample_tree(&mut engine);
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.set_telemetry_clock(|| WALL.load(Ordering::Relaxed));
    engine.tick(&graph, root).unwrap();
    let telemetry = engine.telemetry();
    assert_eq!(
        telemetry.last_ns(FramePhase::IncrementalPaintScene),
        0,
        "P5 只做录制与增量比较"
    );
    assert_eq!(
        telemetry.last_ns(FramePhase::GpuSubmitHeadless),
        5_000_000,
        "P6 含后端提交"
    );
    assert_eq!(
        engine.memory_watermark().backend,
        forma_kernel::BackendKind::Custom
    );
}

// E-M8:语义角色绑定 + 解析令牌集(PHASE-2-ENGINE-M8-ENV-TOKEN-RESOLUTION §3)。
fn box_tree(engine: &mut FrameEngine) -> (NodeId, NodeId) {
    let root = engine.create_node();
    let child = engine.create_node();
    engine.insert_child(root, child, InsertPos::Append).unwrap();
    for (id, w, h) in [(root, 100.0, 100.0), (child, 50.0, 50.0)] {
        engine
            .set_style(
                id,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: Dimension::length(w),
                        height: Dimension::length(h),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
    }
    (root, child)
}

fn hc_tokens() -> ResolvedTokenSet {
    ResolvedTokenSet::from_colors([
        [0, 0, 0, 255],
        [0, 0, 0, 255],
        [32, 32, 32, 255],
        [255, 255, 255, 255],
        [200, 200, 200, 255],
        [255, 212, 0, 255],
        [0, 0, 0, 255],
        [255, 0, 0, 255],
        [255, 255, 255, 255],
        [0, 255, 255, 255],
        [0, 255, 0, 255],
        [255, 165, 0, 255],
        [0, 180, 255, 255],
    ])
}

fn scene_rects(scene: &RecordedSceneFrame, rgba: [u8; 4]) -> Vec<Rect> {
    scene
        .items
        .iter()
        .filter_map(|item| match item {
            SceneItem::Rect { rect, rgba: r, .. } if *r == rgba => Some(*rect),
            _ => None,
        })
        .collect()
}

#[test]
fn bound_role_follows_tokens_without_restyle() {
    let mut engine = FrameEngine::new(viewport());
    let node = engine.create_node();
    engine.set_color(node, [200, 0, 0, 255]);
    engine.bind_color_role(node, Some(ColorRole::Text));
    // 尚未注入令牌集:仍取字面色。
    assert_eq!(engine.node_color(node), Some([200, 0, 0, 255]));
    assert_eq!(engine.color_role(node), Some(ColorRole::Text));
    let mut colors = [[0, 0, 0, 0]; COLOR_ROLE_COUNT];
    colors[ColorRole::Text.index()] = [9, 9, 9, 255];
    let tokens = ResolvedTokenSet::from_colors(colors);
    engine.set_resolved_tokens(tokens);
    assert_eq!(engine.node_color(node), Some([9, 9, 9, 255]));
    // 字面色从未被改写。
    assert_eq!(engine.color(node), Some([200, 0, 0, 255]));
}

#[test]
fn rebinding_only_the_color_role_submits_the_new_color() {
    let mut engine = FrameEngine::new(viewport());
    let graph = ReactiveGraph::new();
    let root = sample_tree(&mut engine);
    let tokens = hc_tokens();
    engine.set_resolved_tokens(tokens);
    engine.bind_color_role(root, Some(ColorRole::Accent));
    engine.tick(&graph, root).unwrap();

    engine.bind_color_role(root, Some(ColorRole::Danger));
    let report = engine.tick(&graph, root).unwrap();
    assert_eq!(report.layout_passes, 0);
    assert!(engine.last_frame_stats().is_some());
    assert!(matches!(
        engine.last_recorded_scene().as_deref().map(|s| s.items.as_slice()),
        Some([SceneItem::Rect { rgba, .. }]) if *rgba == tokens.get(ColorRole::Danger)
    ));
}

#[test]
fn literal_color_ignores_token_changes() {
    let mut engine = FrameEngine::new(viewport());
    let node = engine.create_node();
    engine.set_color(node, [200, 0, 0, 255]);
    engine.set_resolved_tokens(hc_tokens());
    assert_eq!(engine.node_color(node), Some([200, 0, 0, 255]));
    assert_eq!(engine.color_role(node), None);
}

#[test]
fn unbinding_role_falls_back_to_literal() {
    let mut engine = FrameEngine::new(viewport());
    let node = engine.create_node();
    engine.set_color(node, [200, 0, 0, 255]);
    engine.bind_color_role(node, Some(ColorRole::Text));
    let tokens = hc_tokens();
    engine.set_resolved_tokens(tokens);
    assert_eq!(engine.node_color(node), Some(tokens.get(ColorRole::Text)));
    engine.bind_color_role(node, None);
    assert_eq!(engine.color_role(node), None);
    assert_eq!(engine.node_color(node), Some([200, 0, 0, 255]));
}

#[test]
fn resolved_tokens_drive_ring_caret_and_selection() {
    let mut engine = FrameEngine::new(viewport());
    assert_eq!(engine.resolved_tokens(), None);
    // 硬编码默认选区色 = 强调色预乘 @120(与注入后的规则同一结果)。
    assert_eq!(engine.selection_color(), [28, 61, 116, 120]);
    let mut colors = [[0, 0, 0, 0]; COLOR_ROLE_COUNT];
    colors[ColorRole::Text.index()] = [4, 5, 6, 255];
    colors[ColorRole::Accent.index()] = [59, 130, 246, 255];
    colors[ColorRole::FocusRing.index()] = [1, 2, 3, 255];
    let tokens = ResolvedTokenSet::from_colors(colors);
    engine.set_resolved_tokens(tokens);
    assert_eq!(engine.resolved_tokens(), Some(tokens));
    assert_eq!(engine.focus_ring_color(), [1, 2, 3, 255]);
    assert_eq!(engine.caret_color(), [4, 5, 6, 255]);
    assert_eq!(engine.selection_color(), [28, 61, 116, 120]);
}

#[test]
fn high_contrast_tokens_draw_border_on_elevated_role() {
    let mut engine = FrameEngine::new(viewport());
    let (root, card) = box_tree(&mut engine);
    engine.set_color(card, [255, 255, 255, 255]);
    engine.bind_color_role(card, Some(ColorRole::Elevated));
    let mut tokens = hc_tokens();
    tokens.surface_border_width = 2;
    engine.set_resolved_tokens(tokens);
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let scene = engine.record_scene(root).unwrap();
    let white = scene_rects(&scene, [255, 255, 255, 255]);
    assert_eq!(white.len(), 4, "浮层四边各一条白色描边");
    for bar in &white {
        assert!(
            (bar.width - 2.0).abs() < f32::EPSILON || (bar.height - 2.0).abs() < f32::EPSILON,
            "描边 2px: {bar:?}"
        );
    }
    // 底色改取令牌的浮层色:字面纯白填充不再出现。
    let elevated = scene_rects(&scene, tokens.get(ColorRole::Elevated));
    assert_eq!(elevated.len(), 1, "浮层底色一块");
    assert_eq!(elevated[0].width, 50.0);
    assert_eq!(elevated[0].height, 50.0);
    assert_eq!(engine.color(card), Some([255, 255, 255, 255]));
}

#[test]
fn token_change_repaints_without_relayout() {
    let mut engine = FrameEngine::new(viewport());
    let (root, card) = box_tree(&mut engine);
    engine.set_color(card, [255, 255, 255, 255]);
    engine.bind_color_role(card, Some(ColorRole::Elevated));
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.set_resolved_tokens(ResolvedTokenSet::from_colors(
        [[255, 255, 255, 255]; COLOR_ROLE_COUNT],
    ));
    // 首帧建立比较基准;随后的稳定帧必须无变化。
    engine.tick(&graph, root).unwrap();
    engine.tick(&graph, root).unwrap();
    let warm_changes = engine.last_report().map_or(0, |r| r.scene_changed);
    assert_eq!(warm_changes, 0, "稳定帧无变化");
    let warm_frame = engine.last_report().map_or(0, |r| r.frame);
    engine.set_resolved_tokens(hc_tokens());
    engine.tick(&graph, root).unwrap();
    let report = engine.last_report().unwrap();
    assert_eq!(report.frame, warm_frame + 1);
    assert_eq!(report.layout_passes, 0, "换令牌集不触发布局");
    assert!(report.scene_changed > 0, "场景按新令牌重录");
}

// E-M8:注入令牌集后焦点环按 EI-04 取色(规范 ai-native §5.2)。
#[test]
fn focus_ring_contrasts_with_accent_fill() {
    let mut engine = FrameEngine::new(viewport());
    let (root, button) = box_tree(&mut engine);
    engine.register_ax(button, Role::Button, "运行").unwrap();
    let mut colors = [[0, 0, 0, 0]; COLOR_ROLE_COUNT];
    colors[ColorRole::Background.index()] = [250, 250, 250, 255];
    colors[ColorRole::Text.index()] = [24, 24, 27, 255];
    colors[ColorRole::Accent.index()] = [59, 130, 246, 255];
    colors[ColorRole::OnAccent.index()] = [255, 255, 255, 255];
    colors[ColorRole::FocusRing.index()] = [59, 130, 246, 255];
    let tokens = ResolvedTokenSet::from_colors(colors);
    engine.bind_color_role(button, Some(ColorRole::Accent));
    engine.set_focus(Some(button)).unwrap();
    // 没有令牌集:保持引擎默认环色。
    assert_eq!(
        engine.focus_ring_color_for(button),
        engine.focus_ring_color()
    );
    engine.set_resolved_tokens(tokens);
    // 环令牌与按钮底色同为强调色:回退到 on_accent,且对比度达标。
    assert_eq!(
        engine.focus_ring_color_for(button),
        tokens.get(ColorRole::OnAccent)
    );
    let ratio = contrast_ratio(
        engine.focus_ring_color_for(button),
        tokens.get(ColorRole::Accent),
    );
    assert!(ratio >= FOCUS_RING_MIN_CONTRAST, "{ratio}");
    // 透明节点:背景取自身字面色(没有则取最近的有色祖先)。
    assert_eq!(
        engine.focus_backdrop(button),
        Some(tokens.get(ColorRole::Accent))
    );
    engine.set_color(root, tokens.get(ColorRole::Background));
    assert_eq!(
        engine.focus_backdrop(root),
        Some(tokens.get(ColorRole::Background))
    );
    assert_eq!(
        engine.focus_ring_color_for(root),
        tokens.get(ColorRole::FocusRing)
    );
    // 场景里画出的就是回退后的环色,而不是与底色同色的环令牌。
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let scene = engine.record_scene(root).unwrap();
    assert!(!scene_rects(&scene, tokens.get(ColorRole::OnAccent)).is_empty());
    let mut ring_like_fills = scene_rects(&scene, tokens.get(ColorRole::FocusRing)).into_iter();
    // 按钮底色块与环令牌同色,只应出现底色这一块,不再有四条环。
    assert!(ring_like_fills.all(|rect| rect.width == 50.0 && rect.height == 50.0));
}

// AX-M19:列表容器下三个列表项,项外套一层匿名包装(未登记,对语义透明)。
fn list_tree(engine: &mut FrameEngine, multiselectable: bool) -> (NodeId, NodeId, Vec<NodeId>) {
    let root = engine.create_node();
    let list = engine.create_node();
    engine.insert_child(root, list, InsertPos::Append).unwrap();
    engine.register_ax(list, Role::List, "项目列表").unwrap();
    if multiselectable {
        engine
            .set_ax_states(list, AxStates::MULTISELECTABLE)
            .unwrap();
    }
    let mut items = Vec::new();
    for name in ["甲", "乙", "丙"] {
        let wrap = engine.create_node();
        engine.insert_child(list, wrap, InsertPos::Append).unwrap();
        let item = engine.create_node();
        engine.insert_child(wrap, item, InsertPos::Append).unwrap();
        engine.register_ax(item, Role::ListItem, name).unwrap();
        items.push(item);
    }
    (root, list, items)
}

#[test]
fn set_selection_is_exclusive_in_single_select_lists() {
    let mut engine = FrameEngine::new(viewport());
    let (_root, list, items) = list_tree(&mut engine, false);
    engine.set_selection(items[0], true).unwrap();
    engine.set_selection(items[1], true).unwrap();
    assert_eq!(engine.selection(list).unwrap(), vec![items[1]]);
}

#[test]
fn set_selection_accumulates_in_multiselectable_lists() {
    let mut engine = FrameEngine::new(viewport());
    let (_root, list, items) = list_tree(&mut engine, true);
    assert_eq!(engine.selection_container(items[0]).unwrap(), Some(list));
    engine.set_selection(items[0], true).unwrap();
    engine.set_selection(items[2], true).unwrap();
    assert_eq!(engine.selection(list).unwrap(), vec![items[0], items[2]]);
}

#[test]
fn set_selection_without_list_ancestor_writes_the_raw_bit() {
    let mut engine = FrameEngine::new(viewport());
    let root = sample_tree(&mut engine);
    let a = engine.create_node();
    let b = engine.create_node();
    for node in [a, b] {
        engine.insert_child(root, node, InsertPos::Append).unwrap();
    }
    engine.register_ax(a, Role::Tab, "甲").unwrap();
    engine.register_ax(b, Role::Tab, "乙").unwrap();
    assert_eq!(engine.selection_container(a).unwrap(), None);
    engine.set_selection(a, true).unwrap();
    engine.set_selection(b, true).unwrap();
    assert!(
        engine
            .ax()
            .states(a)
            .unwrap()
            .intersects(AxStates::SELECTED)
    );
    assert!(
        engine
            .ax()
            .states(b)
            .unwrap()
            .intersects(AxStates::SELECTED)
    );
}

#[test]
fn replace_selection_validates_items_and_mode() {
    let mut engine = FrameEngine::new(viewport());
    let (root, list, items) = list_tree(&mut engine, false);
    let err = engine
        .replace_selection(list, &[items[0], items[1]])
        .unwrap_err();
    assert!(matches!(err, FormaError::InvalidOperation { .. }), "{err}");
    assert!(
        engine.replace_selection(list, &[root]).is_err(),
        "容器外节点必须拒绝"
    );
    engine.replace_selection(list, &[items[2]]).unwrap();
    assert_eq!(engine.selection(list).unwrap(), vec![items[2]]);
}

#[test]
fn set_multiselectable_refuses_while_multiple_items_are_selected() {
    let mut engine = FrameEngine::new(viewport());
    let (_root, list, items) = list_tree(&mut engine, true);
    engine.set_selection(items[0], true).unwrap();
    engine.set_selection(items[1], true).unwrap();
    assert!(matches!(
        engine.set_multiselectable(list, false),
        Err(FormaError::InvalidOperation { .. })
    ));
    assert!(engine.is_multiselectable(list).unwrap());
    engine.set_selection(items[0], false).unwrap();
    engine.set_multiselectable(list, false).unwrap();
    assert!(!engine.is_multiselectable(list).unwrap());
    assert_eq!(engine.selection(list).unwrap(), vec![items[1]]);
}

#[test]
fn selection_lists_items_in_document_order() {
    let mut engine = FrameEngine::new(viewport());
    let (_root, list, items) = list_tree(&mut engine, true);
    engine
        .replace_selection(list, &[items[2], items[0]])
        .unwrap();
    assert_eq!(engine.selection_items(list).unwrap(), items);
    assert_eq!(engine.selection(list).unwrap(), vec![items[0], items[2]]);
}

#[test]
fn normalize_selection_keeps_the_first_item() {
    let mut engine = FrameEngine::new(viewport());
    let (_root, list, items) = list_tree(&mut engine, false);
    for item in &items {
        engine.set_ax_states(*item, AxStates::SELECTED).unwrap();
    }
    assert_eq!(engine.normalize_selections().unwrap(), 2);
    assert_eq!(engine.selection(list).unwrap(), vec![items[0]]);
    assert_eq!(engine.normalize_selection(list).unwrap(), 0);
}
#[test]
fn environment_signal_updates_adaptive_environment() {
    let mut engine = FrameEngine::new(Size {
        width: 400.0,
        height: 300.0,
    });
    engine
        .apply_environment_signal(EnvironmentSignal::TextScaleChanged(1.5))
        .unwrap();
    assert_eq!(engine.adaptive_environment().text_scale, 1.5);
    engine
        .apply_environment_signal(EnvironmentSignal::ContrastModeChanged(
            ContrastMode::ForcedColors,
        ))
        .unwrap();
    assert_eq!(
        engine.adaptive_environment().contrast_mode,
        ContrastMode::ForcedColors
    );
    // 越界信号保持原状。
    assert!(
        engine
            .apply_environment_signal(EnvironmentSignal::GlassOpacityChanged(2.0))
            .is_err()
    );
    assert_eq!(engine.adaptive_environment().glass_opacity, 0.6);
}

// -----------------------------------------------------------------------
// Stage 2B Acceptance Tests (SPEC-02-AC1/AC3/AC4/AC5/AC6 & SPEC-02-R2.5)
// -----------------------------------------------------------------------

// SPEC-02-AC1: 1,000 轮 mount/tick/unmount 后所有内部表精确回到基线,旧 NodeId 查询失败。
#[test]
fn unmount_subtree_returns_all_tables_to_baseline() {
    let mut engine = FrameEngine::new(viewport());
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    engine
        .set_style(
            root,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::length(200.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine.tick(&graph, root).unwrap();
    let baseline = engine.table_counts();
    let mut stale_ids = Vec::new();

    for _ in 0..1000 {
        let panel = engine.create_node();
        let btn = engine.create_node();
        let label = engine.create_node();
        engine.insert_child(root, panel, InsertPos::Append).unwrap();
        engine.insert_child(panel, btn, InsertPos::Append).unwrap();
        engine.insert_child(btn, label, InsertPos::Append).unwrap();
        engine
            .set_style(
                btn,
                forma_layout::Style {
                    size: Size {
                        width: Dimension::length(60.0),
                        height: Dimension::length(30.0),
                    },
                    overflow: forma_layout::Point {
                        x: Overflow::Hidden,
                        y: Overflow::Scroll,
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
        engine.set_color(btn, [10, 20, 30, 255]);
        engine.bind_color_role(btn, Some(ColorRole::Accent));
        engine.bind_surface_role(btn, Some(SurfaceRole::Elevated));
        engine.bind_surface_material(
            btn,
            Some(ResolvedMaterial {
                color: [10, 20, 30, 255],
                border: None,
            }),
        );
        engine
            .set_action_intent(btn, Some(ActionIntent::Destructive))
            .unwrap();
        engine.register_ax(btn, Role::Button, "临时按钮").unwrap();
        engine.set_focus(Some(btn)).unwrap();
        engine.set_scroll_offset(btn, 5.0).unwrap();
        engine.begin_enter_transition(btn);
        engine.begin_scroll_fling(btn, 100.0);
        engine.set_leaf_text(label, "Hi", 14.0, 400, None);
        engine.set_text_caret(label, 1);
        engine.set_text_selection(label, 0, 1);
        engine.insert_text(label, "!");
        engine.begin_composition(label);
        engine.update_composition(label, "x");
        engine
            .add_listener(
                btn,
                EventType::Click,
                forma_kernel::EventPhase::Target,
                |_| {},
            )
            .unwrap();
        engine.arm_approval_shield([btn]);

        engine.tick(&graph, root).unwrap();
        let removed = engine.unmount_subtree(panel).unwrap();
        assert_eq!(removed, 3);
        assert_eq!(engine.focus(), None, "卸载含焦点子树必须清除焦点");
        assert!(!engine.is_protected(btn));
        stale_ids.push(btn);
        stale_ids.push(label);
        engine.tick(&graph, root).unwrap();
    }

    let after = engine.table_counts();
    assert_eq!(after, baseline, "1000 轮卸载后全部表计数必须精确回到基线");
    for stale in stale_ids.into_iter().take(10) {
        assert!(engine.tree().flags(stale).is_err());
        assert!(engine.world_rect(stale).is_none());
        assert!(engine.hit_rect(stale).is_none());
        assert!(engine.ax().role(stale).is_err());
    }
}

// SPEC-02-AC3: 嵌套按钮全局 x=60, y=40 时,绘制、hit_rect、AccessKit v3、slop_rect 与命中测试统一。
#[test]
fn geometry_index_unifies_paint_hit_ax_and_slop() {
    let mut engine = FrameEngine::new(Size {
        width: 300.0,
        height: 200.0,
    });
    engine.set_locale("en-US");
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    let parent = engine.create_node();
    let btn = engine.create_node();
    engine
        .insert_child(root, parent, InsertPos::Append)
        .unwrap();
    engine.insert_child(parent, btn, InsertPos::Append).unwrap();
    engine
        .set_style(
            root,
            forma_layout::Style {
                display: forma_layout::Display::Block,
                size: Size {
                    width: Dimension::length(300.0),
                    height: Dimension::length(200.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            parent,
            forma_layout::Style {
                display: forma_layout::Display::Block,
                position: forma_layout::Position::Absolute,
                inset: forma_layout::Rect {
                    left: forma_layout::LengthPercentageAuto::length(20.0),
                    top: forma_layout::LengthPercentageAuto::length(10.0),
                    ..forma_layout::Rect::auto()
                },
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::length(120.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            btn,
            forma_layout::Style {
                position: forma_layout::Position::Absolute,
                inset: forma_layout::Rect {
                    left: forma_layout::LengthPercentageAuto::length(40.0),
                    top: forma_layout::LengthPercentageAuto::length(30.0),
                    ..forma_layout::Rect::auto()
                },
                size: Size {
                    width: Dimension::length(80.0),
                    height: Dimension::length(40.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine.set_color(btn, [12, 34, 56, 255]);
    engine.register_ax(btn, Role::Button, "确认").unwrap();
    engine.tick(&graph, root).unwrap();

    let world = engine.world_rect(btn).unwrap();
    assert!((world.x - 60.0).abs() <= 0.01 && (world.y - 40.0).abs() <= 0.01);

    // 1. Paint scene rect
    let scene = engine.record_scene(root).unwrap();
    let paint_rect = scene
        .items
        .iter()
        .find_map(|item| match item {
            SceneItem::Rect { rect, rgba, .. } if *rgba == [12, 34, 56, 255] => Some(*rect),
            _ => None,
        })
        .unwrap();
    assert!((paint_rect.x - 60.0).abs() <= 0.01 && (paint_rect.y - 40.0).abs() <= 0.01);

    // 2. hit_rect
    assert_eq!(engine.hit_rect(btn), Some([60, 40, 80, 40]));

    // 3. AccessKit v3 update rect
    let update = engine.take_ax_tree_update().unwrap();
    assert!(update.changed.contains(&btn));
    let ax_entry = engine
        .ax()
        .entries()
        .find_map(|(id, entry)| (id == btn).then_some(entry))
        .unwrap();
    let ax_rect = ax_entry.rect.unwrap();
    assert!((ax_rect.x - 60.0).abs() <= 0.01 && (ax_rect.y - 40.0).abs() <= 0.01);

    // 4. slop_rect (80x40 already >= min_hit 24, so matches world_rect exactly)
    let slop = engine.slop_rect(btn).unwrap();
    assert!((slop.x - 60.0).abs() <= 0.01 && (slop.y - 40.0).abs() <= 0.01);

    // 5. hit_test_scrolled
    let hit = engine
        .hit_test_scrolled(root, Point { x: 65.0, y: 45.0 })
        .unwrap();
    assert_eq!(hit, Some(btn));
}

// SPEC-02-AC4: 后绘制的兄弟节点重叠覆盖前者时,点击重叠区命中后者(顶层)。
#[test]
fn overlapping_siblings_hit_top_painted_node() {
    let mut engine = FrameEngine::new(viewport());
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    let bottom = engine.create_node();
    let top = engine.create_node();
    engine
        .insert_child(root, bottom, InsertPos::Append)
        .unwrap();
    engine.insert_child(root, top, InsertPos::Append).unwrap();
    for (id, w, h) in [
        (root, 120.0, 120.0),
        (bottom, 80.0, 80.0),
        (top, 80.0, 80.0),
    ] {
        engine
            .set_style(
                id,
                forma_layout::Style {
                    position: if id == root {
                        forma_layout::Position::Relative
                    } else {
                        forma_layout::Position::Absolute
                    },
                    inset: if id == root {
                        forma_layout::Rect::auto()
                    } else {
                        forma_layout::Rect {
                            left: forma_layout::LengthPercentageAuto::length(10.0),
                            top: forma_layout::LengthPercentageAuto::length(10.0),
                            ..forma_layout::Rect::auto()
                        }
                    },
                    size: Size {
                        width: Dimension::length(w),
                        height: Dimension::length(h),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
    }
    engine.tick(&graph, root).unwrap();
    assert!(engine.paint_order(top).unwrap() > engine.paint_order(bottom).unwrap());
    let hit = engine
        .hit_test_scrolled(root, Point { x: 30.0, y: 30.0 })
        .unwrap();
    assert_eq!(hit, Some(top), "重叠区必须命中后绘制的顶层兄弟");
}

// SPEC-02-AC5: 自写信号 0→64 熔断后返回 ReactiveCycleDetected,值回滚为 0,下一帧正常。
#[test]
fn reactive_cycle_rolls_back_frame_state_and_reports_error() {
    let mut engine = FrameEngine::new(viewport());
    let root = sample_tree(&mut engine);
    let graph = ReactiveGraph::new();
    let owner = graph.owner();
    let counter = owner.signal(0_i32).unwrap();
    let counter_for_eff = counter.clone();
    let cycle_on = owner.signal(true).unwrap();
    let cycle_on_for_eff = cycle_on.clone();
    owner
        .effect(move |ctx| {
            let on = cycle_on_for_eff.get(ctx)?;
            let v = counter_for_eff.get(ctx)?;
            if on {
                let _ = counter_for_eff.set(v + 1)?;
            }
            Ok(())
        })
        .unwrap();

    let err = engine.tick(&graph, root).unwrap_err();
    assert!(
        matches!(err, FormaError::ReactiveCycleDetected { .. }),
        "expected ReactiveCycleDetected, got {err:?}"
    );
    assert!(
        engine
            .last_reactive_errors()
            .iter()
            .any(|e| matches!(e, FormaError::ReactiveCycleDetected { .. }))
    );
    assert_eq!(
        counter.get(&graph.context()).unwrap(),
        0,
        "熔断后业务 Signal 必须回滚至 0"
    );

    // 解除闭环后下一合法帧正常运行。
    cycle_on.set(false).unwrap();
    let report = engine.tick(&graph, root).unwrap();
    assert_eq!(report.reactive_errors, 0);
    assert_eq!(counter.get(&graph.context()).unwrap(), 0);
}

// SPEC-02-AC6: 单叶文本变更命中兄弟子树 Taffy 缓存;尺寸变动 > 4dp 确切执行 2 轮。
#[test]
fn taffy_cache_hit_and_multipass_convergence() {
    let mut engine = FrameEngine::new(Size {
        width: 300.0,
        height: 400.0,
    });
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    let sibling_box = engine.create_node();
    let sibling_child = engine.create_node();
    let edited_leaf = engine.create_node();
    engine
        .insert_child(root, sibling_box, InsertPos::Append)
        .unwrap();
    engine
        .insert_child(sibling_box, sibling_child, InsertPos::Append)
        .unwrap();
    engine
        .insert_child(root, edited_leaf, InsertPos::Append)
        .unwrap();
    engine
        .set_style(
            root,
            forma_layout::Style {
                flex_direction: forma_layout::FlexDirection::Column,
                size: Size {
                    width: Dimension::length(120.0),
                    height: Dimension::auto(),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            sibling_box,
            forma_layout::Style {
                flex_direction: forma_layout::FlexDirection::Column,
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            sibling_child,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(80.0),
                    height: Dimension::length(40.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine.set_leaf_text(edited_leaf, "hi", 16.0, 400, None);
    engine.tick(&graph, root).unwrap();

    // 仅修改单一叶子文本(让高度变化 > 4dp),观察 sibling_box 的 Taffy 缓存命中与 pass_count == 2。
    engine.cache.reset_stats();
    engine.set_leaf_text(
        edited_leaf,
        "a long sentence that wraps onto multiple lines inside a narrow 120px column",
        16.0,
        400,
        None,
    );
    let report = engine.tick(&graph, root).unwrap();
    assert!(
        engine.cache().cache_hits() > 0,
        "单叶编辑必须命中未受影响兄弟子树的 Taffy 缓存, hits={}",
        engine.cache().cache_hits()
    );
    assert_eq!(
        report.layout_passes, 2,
        "尺寸变更 > LAYOUT_HYSTERESIS_DP 时确切执行 2 轮收敛"
    );
}

// SPEC-02-R2.5: set_leaf_rich_text 保留既有 multiline;text_edit_target 返回文档序首个叶子。
#[test]
fn set_leaf_rich_text_preserves_multiline_and_text_edit_target_is_first_leaf() {
    let mut engine = FrameEngine::new(viewport());
    let container = engine.create_node();
    let first = engine.create_node();
    let second = engine.create_node();
    engine
        .insert_child(container, first, InsertPos::Append)
        .unwrap();
    engine
        .insert_child(container, second, InsertPos::Append)
        .unwrap();
    engine
        .register_ax(container, Role::TextInput, "编辑器")
        .unwrap();
    engine.set_leaf_text(first, "one", 14.0, 400, None);
    engine.set_leaf_text(second, "two", 14.0, 400, None);
    engine.set_leaf_multiline(first, true);
    engine.set_leaf_rich_text(first, "one updated", 14.0, 400, None, Vec::new());
    assert!(
        engine.leaf_text(first).unwrap().multiline,
        "set_leaf_rich_text 必须保留既有 multiline 标志"
    );

    engine.set_focus(Some(container)).unwrap();
    assert!(engine.insert_text_to_focus("!"));
    assert_eq!(
        engine.leaf_text(first).unwrap().content,
        "!one updated",
        "text_edit_target 必须命中文档序首个文本叶子"
    );
    assert_eq!(engine.leaf_text(second).unwrap().content, "two");
}

#[test]
fn scroll_by_clamps_and_targets_nearest_nested_container() {
    let mut engine = FrameEngine::new(Size {
        width: 240.0,
        height: 200.0,
    });
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    let outer = engine.create_node();
    let inner = engine.create_node();
    let inner_child = engine.create_node();
    let outer_child = engine.create_node();
    engine.insert_child(root, outer, InsertPos::Append).unwrap();
    engine
        .insert_child(outer, inner, InsertPos::Append)
        .unwrap();
    engine
        .insert_child(outer, outer_child, InsertPos::Append)
        .unwrap();
    engine
        .insert_child(inner, inner_child, InsertPos::Append)
        .unwrap();

    let box_style = |h: f32, hidden: bool| forma_layout::Style {
        display: forma_layout::Display::Flex,
        flex_direction: forma_layout::FlexDirection::Column,
        flex_shrink: 0.0,
        size: Size {
            width: Dimension::length(200.0),
            height: Dimension::length(h),
        },
        overflow: if hidden {
            Point {
                x: forma_layout::Overflow::Hidden,
                y: forma_layout::Overflow::Hidden,
            }
        } else {
            Point::default()
        },
        ..forma_layout::Style::default()
    };
    engine.set_style(root, box_style(200.0, false)).unwrap();
    engine.set_style(outer, box_style(120.0, true)).unwrap();
    engine.set_style(inner, box_style(60.0, true)).unwrap();
    engine
        .set_style(inner_child, box_style(140.0, false))
        .unwrap();
    engine
        .set_style(outer_child, box_style(160.0, false))
        .unwrap();

    engine.tick(&graph, root).unwrap();

    // Outside any scrollable container returns false.
    assert!(!engine.scroll_by(Point { x: 220.0, y: 10.0 }, 20.0));

    // Inside inner scrolls inner first and clamps to 140 - 60 = 80.
    assert!(engine.scroll_by(Point { x: 10.0, y: 10.0 }, 50.0));
    assert_eq!(engine.scroll_offset(inner), 50.0);
    assert_eq!(engine.scroll_offset(outer), 0.0);
    assert!(engine.scroll_by(Point { x: 10.0, y: 10.0 }, 100.0));
    assert_eq!(engine.scroll_offset(inner), 80.0);
    assert!(!engine.scroll_by(Point { x: 10.0, y: 10.0 }, 10.0));
    assert!(engine.scroll_by(Point { x: 10.0, y: 10.0 }, -200.0));
    assert_eq!(engine.scroll_offset(inner), 0.0);

    // Tiny delta within epsilon is ignored.
    assert!(!engine.scroll_by(Point { x: 10.0, y: 10.0 }, 0.005));

    // Over outer (below inner) scrolls outer and clamps to (60 + 160) - 120 = 100.
    assert!(engine.scroll_by(Point { x: 10.0, y: 80.0 }, 200.0));
    assert_eq!(engine.scroll_offset(outer), 100.0);
}

fn test_pointer_input(event_type: EventType, x: f32, y: f32) -> EngineInput {
    EngineInput {
        event_type,
        source: InputSource::Human,
        at: Point { x, y },
        delta: 0.0,
        key: None,
        shift: false,
    }
}

fn test_key_input(key: Key, shift: bool) -> EngineInput {
    EngineInput {
        event_type: EventType::KeyDown,
        source: InputSource::Human,
        at: Point { x: 0.0, y: 0.0 },
        delta: 0.0,
        key: Some(key),
        shift,
    }
}

#[test]
fn overlay_portal_renders_unclipped_blocks_click_through_restores_focus_and_cleans_on_unmount() {
    use crate::{OverlayEntry, OverlayKind};
    use forma_kernel::EventPhase;
    use std::cell::Cell;
    use std::rc::Rc;

    let mut engine = FrameEngine::new(viewport());
    engine.set_locale("en-US");
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    let clip_parent = engine.create_node();
    let bg_btn = engine.create_node();
    let overlay_box = engine.create_node();
    let modal_btn = engine.create_node();

    engine
        .insert_child(root, clip_parent, InsertPos::Append)
        .unwrap();
    engine
        .insert_child(root, bg_btn, InsertPos::Append)
        .unwrap();
    engine
        .insert_child(clip_parent, overlay_box, InsertPos::Append)
        .unwrap();
    engine
        .insert_child(overlay_box, modal_btn, InsertPos::Append)
        .unwrap();

    let style_abs = |x, y, w, h, clip| forma_layout::Style {
        position: forma_layout::Position::Absolute,
        inset: forma_layout::Rect {
            left: forma_layout::LengthPercentageAuto::length(x),
            top: forma_layout::LengthPercentageAuto::length(y),
            ..forma_layout::Rect::auto()
        },
        size: Size {
            width: Dimension::length(w),
            height: Dimension::length(h),
        },
        overflow: if clip {
            Point {
                x: forma_layout::Overflow::Hidden,
                y: forma_layout::Overflow::Hidden,
            }
        } else {
            Point::default()
        },
        ..forma_layout::Style::default()
    };

    engine
        .set_style(root, style_abs(0.0, 0.0, 300.0, 200.0, false))
        .unwrap();
    engine
        .set_style(clip_parent, style_abs(0.0, 0.0, 50.0, 50.0, true))
        .unwrap();
    engine
        .set_style(bg_btn, style_abs(100.0, 100.0, 80.0, 40.0, false))
        .unwrap();
    engine
        .set_style(overlay_box, style_abs(80.0, 80.0, 120.0, 80.0, false))
        .unwrap();
    engine
        .set_style(modal_btn, style_abs(10.0, 10.0, 60.0, 30.0, false))
        .unwrap();

    engine.set_color(bg_btn, [10, 20, 30, 255]);
    engine.set_color(overlay_box, [240, 240, 240, 255]);
    engine
        .register_ax(bg_btn, Role::Button, "背景按钮")
        .unwrap();
    engine
        .register_ax(overlay_box, Role::Dialog, "模态框")
        .unwrap();
    engine
        .register_ax(modal_btn, Role::Button, "弹窗确认")
        .unwrap();

    let bg_clicks = Rc::new(Cell::new(0u32));
    let bg_clicks_c = Rc::clone(&bg_clicks);
    engine
        .add_listener(
            bg_btn,
            EventType::PointerDown,
            EventPhase::Target,
            move |_| {
                bg_clicks_c.set(bg_clicks_c.get() + 1);
            },
        )
        .unwrap();

    engine.set_focus(Some(bg_btn)).unwrap();
    engine.tick(&graph, root).unwrap();

    // Push modal overlay with scrim & outside dismiss.
    engine
        .push_overlay(OverlayEntry {
            node: overlay_box,
            kind: OverlayKind::Modal,
            anchor: None,
            dismiss_on_outside: true,
            modal_scrim: true,
        })
        .unwrap();
    assert_eq!(engine.overlay_count(), 1);
    assert_eq!(engine.focus(), Some(modal_btn));

    // Scene renders overlay unclipped after main tree with scrim.
    let frame = engine.record_scene(root).unwrap();
    let scrim_alpha = (SCRIM_ALPHA * 255.0).round() as u8;
    let scrim_idx = frame
        .items
        .iter()
        .position(
            |item| matches!(item, SceneItem::Rect { rgba, .. } if *rgba == [0, 0, 0, scrim_alpha]),
        )
        .expect("modal scrim must be rendered");
    let overlay_idx = frame
        .items
        .iter()
        .position(|item| matches!(item, SceneItem::Rect { rgba, clip: None, .. } if *rgba == [240, 240, 240, 255]))
        .expect("overlay must render unclipped");
    assert!(overlay_idx > scrim_idx);

    // Top-down hit test sees modal_btn inside overlay despite parent clip_parent (50x50).
    let hit = engine
        .hit_test_scrolled(root, Point { x: 100.0, y: 100.0 })
        .unwrap();
    assert_eq!(hit, Some(modal_btn));

    // Clicking outside dismisses overlay without clicking through to background.
    engine
        .tick_with_inputs(
            &graph,
            root,
            &[test_pointer_input(EventType::PointerDown, 250.0, 150.0)],
        )
        .unwrap();
    assert_eq!(engine.overlay_count(), 0);
    assert_eq!(engine.focus(), Some(bg_btn));
    assert_eq!(bg_clicks.get(), 0);

    // Esc pops overlay and restores focus.
    engine
        .push_overlay(OverlayEntry {
            node: overlay_box,
            kind: OverlayKind::Modal,
            anchor: None,
            dismiss_on_outside: true,
            modal_scrim: false,
        })
        .unwrap();
    assert_eq!(engine.focus(), Some(modal_btn));
    engine
        .tick_with_inputs(&graph, root, &[test_key_input(Key::Escape, false)])
        .unwrap();
    assert_eq!(engine.overlay_count(), 0);
    assert_eq!(engine.focus(), Some(bg_btn));

    // Unmounting an overlay subtree cleans up overlay_stack.
    engine
        .push_overlay(OverlayEntry {
            node: overlay_box,
            kind: OverlayKind::Popover,
            anchor: Some(bg_btn),
            dismiss_on_outside: true,
            modal_scrim: false,
        })
        .unwrap();
    assert_eq!(engine.overlay_count(), 1);
    engine.unmount_subtree(clip_parent).unwrap();
    assert_eq!(engine.overlay_count(), 0);
}

#[test]
fn pointer_drag_capture_locks_move_past_threshold_suppresses_click_and_clears_on_unmount() {
    use forma_kernel::EventPhase;
    use std::cell::Cell;
    use std::rc::Rc;

    let mut engine = FrameEngine::new(viewport());
    engine.set_locale("en-US");
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    let handle = engine.create_node();
    engine
        .insert_child(root, handle, InsertPos::Append)
        .unwrap();
    engine
        .set_style(
            root,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(300.0),
                    height: Dimension::length(200.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            handle,
            forma_layout::Style {
                position: forma_layout::Position::Absolute,
                inset: forma_layout::Rect {
                    left: forma_layout::LengthPercentageAuto::length(20.0),
                    top: forma_layout::LengthPercentageAuto::length(20.0),
                    ..forma_layout::Rect::auto()
                },
                size: Size {
                    width: Dimension::length(30.0),
                    height: Dimension::length(30.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine
        .register_ax(handle, Role::Slider, "拖动滑块")
        .unwrap();

    let moves = Rc::new(Cell::new(0u32));
    let moves_c = Rc::clone(&moves);
    let clicks = Rc::new(Cell::new(0u32));
    let clicks_c = Rc::clone(&clicks);
    engine
        .add_listener(
            handle,
            EventType::PointerMove,
            EventPhase::Target,
            move |_| {
                moves_c.set(moves_c.get() + 1);
            },
        )
        .unwrap();
    engine
        .add_listener(handle, EventType::Click, EventPhase::Target, move |_| {
            clicks_c.set(clicks_c.get() + 1);
        })
        .unwrap();

    engine.tick(&graph, root).unwrap();

    // Small move under Fine threshold (4dp) does not activate drag.
    engine
        .tick_with_inputs(
            &graph,
            root,
            &[
                test_pointer_input(EventType::PointerDown, 30.0, 30.0),
                test_pointer_input(EventType::PointerMove, 32.0, 30.0),
            ],
        )
        .unwrap();
    assert!(!engine.is_dragging(handle));

    // Move well outside handle bounds activates drag and locks target.
    engine
        .tick_with_inputs(
            &graph,
            root,
            &[test_pointer_input(EventType::PointerMove, 130.0, 80.0)],
        )
        .unwrap();
    assert!(engine.is_dragging(handle));
    assert_eq!(
        engine.active_drag_delta(),
        Some((handle, Point { x: 100.0, y: 50.0 }))
    );
    assert_eq!(moves.get(), 2);

    // Release after drag does NOT synthesize Click.
    engine
        .tick_with_inputs(
            &graph,
            root,
            &[test_pointer_input(EventType::PointerUp, 30.0, 30.0)],
        )
        .unwrap();
    assert!(!engine.is_dragging(handle));
    assert_eq!(clicks.get(), 0);

    // Unmounting mid-drag clears active drag safely.
    engine
        .tick_with_inputs(
            &graph,
            root,
            &[
                test_pointer_input(EventType::PointerDown, 30.0, 30.0),
                test_pointer_input(EventType::PointerMove, 90.0, 30.0),
            ],
        )
        .unwrap();
    assert!(engine.is_dragging(handle));
    engine.unmount_subtree(handle).unwrap();
    assert_eq!(engine.active_drag_delta(), None);
}

#[test]
fn backspace_and_delete_keys_remove_full_uax29_grapheme_clusters() {
    let mut engine = FrameEngine::new(viewport());
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    let text = engine.create_node();
    engine.insert_child(root, text, InsertPos::Append).unwrap();
    engine.set_leaf_text(text, "a👨‍👩‍👧‍👦🇨🇳b", 14.0, 400, None);
    engine.register_ax(text, Role::TextInput, "输入").unwrap();
    engine.set_focus(Some(text)).unwrap();
    engine.set_text_caret(text, "a👨‍👩‍👧‍👦🇨🇳b".len());
    engine.tick(&graph, root).unwrap();

    // Backspace removes 'b', then whole flag 🇨🇳, then whole family emoji 👨‍👩‍👧‍👦.
    engine
        .tick_with_inputs(
            &graph,
            root,
            &[
                test_key_input(Key::Backspace, false),
                test_key_input(Key::Backspace, false),
            ],
        )
        .unwrap();
    assert_eq!(engine.leaf_text(text).unwrap().content, "a👨‍👩‍👧‍👦");

    // Home then ArrowRight moves past 'a', Delete removes whole family emoji 👨‍👩‍👧‍👦.
    engine
        .tick_with_inputs(
            &graph,
            root,
            &[
                test_key_input(Key::Home, false),
                test_key_input(Key::ArrowRight, false),
                test_key_input(Key::Delete, false),
            ],
        )
        .unwrap();
    assert_eq!(engine.leaf_text(text).unwrap().content, "a");
}

#[test]
fn node_table_rejects_stale_generation_and_unmount_clears_all() {
    use forma_kernel::NodeStateKey;

    let mut engine = FrameEngine::new(Size {
        width: 200.0,
        height: 100.0,
    });
    let baseline = engine.table_counts();
    let root = engine.create_node();
    let child = engine.create_node();
    engine.insert_child(root, child, InsertPos::Append).unwrap();
    engine.set_corner_radii(child, Some([6.0; 4]));
    engine.set_border(
        child,
        Some(Stroke {
            width: 1.0,
            color: [0, 0, 0, 255],
        }),
    );
    engine.bind_border_role(child, Some(ColorRole::Border));
    engine.set_shadow(
        child,
        Some(BoxShadowSpec {
            color: [0, 0, 0, 40],
            blur: 4.0,
            spread: 0.0,
            offset: (0.0, 2.0),
        }),
    );
    engine.set_custom_paint(child, Some(CustomPaint::Static(vec![])));
    static STATE_KEY: NodeStateKey<u64> = NodeStateKey::new("test.state");
    *engine
        .state_store_mut()
        .get_or_insert_with(child, &STATE_KEY, || 0)
        .unwrap() = 99;
    let counts = engine.table_counts();
    assert_eq!(
        (
            counts.corner_radii,
            counts.borders,
            counts.border_roles,
            counts.shadows,
            counts.custom_paint,
            counts.text_backgrounds,
            counts.text_underlines,
            counts.state_store_entries,
        ),
        (1, 1, 1, 1, 1, 0, 0, 1)
    );
    engine.unmount_subtree(child).unwrap();
    let after = engine.table_counts();
    assert_eq!(
        (
            after.corner_radii,
            after.borders,
            after.border_roles,
            after.shadows,
            after.custom_paint,
            after.text_backgrounds,
            after.text_underlines,
            after.state_store_entries,
        ),
        (0, 0, 0, 0, 0, 0, 0, 0)
    );
    let reused = engine.create_node();
    assert_eq!(reused.index, child.index);
    assert!(reused.generation > child.generation);
    assert!(engine.state_store().get(child, &STATE_KEY).is_none());
    *engine
        .state_store_mut()
        .get_or_insert_with(reused, &STATE_KEY, || 123)
        .unwrap() = 123;
    assert!(matches!(
        engine
            .state_store_mut()
            .get_or_insert_with(child, &STATE_KEY, || 1),
        Err(FormaError::StaleNode)
    ));
    assert_eq!(engine.state_store().get(reused, &STATE_KEY), Some(&123));
    engine.unmount_subtree(reused).unwrap();
    let _ = engine.unmount_subtree(root);
    assert_eq!(engine.table_counts(), baseline);
}

#[test]
fn custom_paint_dynamic_receives_resolved_rect_and_tokens() {
    use std::sync::Arc;

    let mut engine = FrameEngine::new(Size {
        width: 200.0,
        height: 100.0,
    });
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    let child = engine.create_node();
    let style = Style {
        size: Size {
            width: Dimension::length(80.0),
            height: Dimension::length(40.0),
        },
        ..Style::default()
    };
    engine.set_style(child, style).unwrap();
    engine.insert_child(root, child, InsertPos::Append).unwrap();
    engine.set_custom_paint(
        child,
        Some(CustomPaint::Dynamic(Arc::new(|rect, _theme, tokens| {
            vec![SceneItem::Rect {
                rect,
                rgba: tokens.get(ColorRole::Accent),
                clip: None,
            }]
        }))),
    );
    let mut colors = [[0, 0, 0, 255]; COLOR_ROLE_COUNT];
    colors[ColorRole::Accent.index()] = [10, 200, 30, 255];
    engine.set_resolved_tokens(ResolvedTokenSet::from_colors(colors));
    engine.tick(&graph, root).unwrap();
    let frame = engine.record_scene(root).unwrap();
    let found = frame.items.iter().find_map(|item| match item {
        SceneItem::Rect { rect, rgba, .. }
            if *rgba == [10, 200, 30, 255] && rect.width == 80.0 && rect.height == 40.0 =>
        {
            Some((*rect, *rgba))
        }
        _ => None,
    });
    assert!(
        found.is_some(),
        "expected SceneItem::Rect 80x40 with Accent color, got {:?}",
        frame.items
    );
}

#[test]
fn refresh_glyphs_reuses_untouched_nodes_across_single_leaf_edit() {
    let mut engine = FrameEngine::new(viewport());
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    engine
        .set_style(
            root,
            Style {
                display: forma_layout::Display::Flex,
                flex_direction: forma_layout::FlexDirection::Column,
                size: Size {
                    width: forma_layout::Dimension::length(320.0),
                    height: forma_layout::Dimension::auto(),
                },
                ..Style::default()
            },
        )
        .unwrap();
    let mut leaves = Vec::new();
    for i in 0..20 {
        let node = engine.create_node();
        engine.insert_child(root, node, InsertPos::Append).unwrap();
        engine.set_leaf_text(node, format!("row-{i:02}"), 14.0, 400, None);
        leaves.push(node);
    }
    engine.tick(&graph, root).unwrap();
    let (hits1, misses1) = engine.glyph_outline_stats();
    assert_eq!(hits1, 0);
    assert_eq!(misses1, 20);

    // Mutate only leaf 5 with same-width text so sibling positions stay identical.
    engine.set_leaf_text(leaves[5], "row-99", 14.0, 400, None);
    engine.tick(&graph, root).unwrap();
    let (hits2, misses2) = engine.glyph_outline_stats();
    assert_eq!(hits2 - hits1, 19);
    assert_eq!(misses2 - misses1, 1);
}

#[test]
fn row_align_items_baseline_aligns_large_and_small_text_leaves() {
    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(Size {
        width: 400.0,
        height: 200.0,
    });
    let root = engine.create_node();
    engine
        .set_style(
            root,
            Style {
                display: forma_layout::Display::Flex,
                flex_direction: forma_layout::FlexDirection::Row,
                align_items: Some(forma_layout::AlignItems::Baseline),
                size: Size {
                    width: forma_layout::Dimension::length(400.0),
                    height: forma_layout::Dimension::length(100.0),
                },
                ..Style::default()
            },
        )
        .unwrap();
    let big = engine.create_node();
    let small = engine.create_node();
    engine.insert_child(root, big, InsertPos::Append).unwrap();
    engine.insert_child(root, small, InsertPos::Append).unwrap();
    engine.set_leaf_text(big, "Hg", 28.0, 400, None);
    engine.set_leaf_text(small, "Hg", 12.0, 400, None);

    engine.tick(&graph, root).unwrap();
    let big_rect = engine.world_rect(big).unwrap();
    let small_rect = engine.world_rect(small).unwrap();
    assert!(
        small_rect.y > big_rect.y + 4.0,
        "smaller text must shift down to align baselines: big={big_rect:?}, small={small_rect:?}"
    );
}

#[test]
fn set_backend_and_resize_clear_last_recorded_scene() {
    let mut engine = FrameEngine::new(viewport());
    let graph = ReactiveGraph::new();
    let root = sample_tree(&mut engine);
    engine.tick(&graph, root).unwrap();
    assert!(engine.last_recorded_scene().is_some());

    engine.on_backend_resize(320, 240);
    assert!(engine.last_recorded_scene().is_none());

    engine.tick(&graph, root).unwrap();
    assert!(engine.last_recorded_scene().is_some());

    engine.set_backend(Box::new(NullBackend::default()));
    assert!(engine.last_recorded_scene().is_none());
}

#[test]
fn reduced_motion_toggle_true_then_false_resyncs_transition_runtime() {
    let (mut engine, root, _text) = line_height_fixture(None);
    engine.begin_enter_transition(root);
    assert!(engine.motion_active());

    engine
        .set_adaptive_environment(AdaptiveEnvironment {
            reduced_motion: true,
            ..AdaptiveEnvironment::default()
        })
        .unwrap();
    assert!(!engine.motion_active());
    engine.begin_enter_transition(root);
    assert!(!engine.motion_active());

    engine
        .apply_environment_signal(EnvironmentSignal::ReducedMotionChanged(false))
        .unwrap();
    engine.begin_enter_transition(root);
    assert!(engine.motion_active());
}

#[test]
fn frame_engine_forwards_ax_relation_and_clear_gestures() {
    let mut engine = FrameEngine::new(viewport());
    let node = engine.create_node();
    let err_node = engine.create_node();
    engine.register_ax(node, Role::Button, "Submit").unwrap();
    engine
        .register_ax(err_node, Role::Text, "Required")
        .unwrap();

    assert_eq!(
        engine.ax_relation(node, forma_kernel::AxRelation::ErrorMessage),
        None
    );
    engine
        .set_ax_relation(node, forma_kernel::AxRelation::ErrorMessage, Some(err_node))
        .unwrap();
    assert_eq!(
        engine.ax_relation(node, forma_kernel::AxRelation::ErrorMessage),
        Some(err_node)
    );
    engine
        .set_ax_relation(node, forma_kernel::AxRelation::ErrorMessage, None)
        .unwrap();
    assert_eq!(
        engine.ax_relation(node, forma_kernel::AxRelation::ErrorMessage),
        None
    );

    engine.register_gesture(
        node,
        GestureBinding {
            gesture: crate::input::Gesture::Tap,
            fallback: None,
        },
    );
    assert!(engine.gestures_missing_a11y_fallback().contains(&node));
    engine.clear_gestures(node);
    assert!(!engine.gestures_missing_a11y_fallback().contains(&node));
}

#[test]
fn resolve_gesture_target_respects_interactive_children_and_overlay_boundary() {
    use crate::input::{Gesture, GestureA11yFallback, GestureAxis, GestureBinding};
    use crate::{OverlayEntry, OverlayKind};
    use forma_kernel::EventPhase;
    use forma_layout::{Dimension, Size, Style};
    use std::cell::Cell;
    use std::rc::Rc;

    let fixed_style = |w: f32, h: f32| Style {
        size: Size {
            width: Dimension::length(w),
            height: Dimension::length(h),
        },
        ..Style::default()
    };

    let mut engine = FrameEngine::new(Size {
        width: 400.0,
        height: 300.0,
    });
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    engine.set_style(root, fixed_style(400.0, 300.0)).unwrap();
    engine
        .register_ax(root, Role::Generic, "GestureRoot")
        .unwrap();
    engine.register_gesture(
        root,
        GestureBinding {
            gesture: Gesture::Drag {
                axis: GestureAxis::Free,
                threshold_dp: None,
            },
            fallback: Some(GestureA11yFallback {
                action_name: "move_root".into(),
                shortcut_hint: None,
            }),
        },
    );

    // (a) Interactive child Button (and its label leaf) must NOT climb to gesture-bound root.
    let child_btn = engine.create_node();
    engine
        .set_style(child_btn, fixed_style(120.0, 40.0))
        .unwrap();
    engine
        .insert_child(root, child_btn, InsertPos::Append)
        .unwrap();
    engine
        .register_ax(child_btn, Role::Button, "ChildBtn")
        .unwrap();
    let btn_label = engine.create_node();
    engine
        .set_style(btn_label, fixed_style(80.0, 20.0))
        .unwrap();
    engine
        .insert_child(child_btn, btn_label, InsertPos::Append)
        .unwrap();
    engine.register_ax(btn_label, Role::Text, "Label").unwrap();

    let clicks = Rc::new(Cell::new(0u32));
    let clicks_in = Rc::clone(&clicks);
    engine
        .add_listener(child_btn, EventType::Click, EventPhase::Bubble, move |_| {
            clicks_in.set(clicks_in.get() + 1)
        })
        .unwrap();

    assert_eq!(
        engine.resolve_gesture_target(Some(child_btn)),
        Some(child_btn)
    );
    assert_eq!(
        engine.resolve_gesture_target(Some(btn_label)),
        Some(btn_label)
    );

    // Normal click (with tiny jitter < fine drag threshold) on the child button's label must
    // fire the child button's click listener and never start a drag on the gesture-bound root.
    engine.tick(&graph, root).unwrap();
    let btn_rect = engine.world_rect(btn_label).unwrap();
    let p0 = Point {
        x: btn_rect.x + btn_rect.width * 0.5,
        y: btn_rect.y + btn_rect.height * 0.5,
    };
    let p_jitter = Point {
        x: p0.x + 2.0,
        y: p0.y,
    };
    engine
        .tick_with_inputs(
            &graph,
            root,
            &[
                EngineInput {
                    event_type: EventType::PointerDown,
                    source: InputSource::Human,
                    at: p0,
                    delta: 0.0,
                    key: None,
                    shift: false,
                },
                EngineInput {
                    event_type: EventType::PointerMove,
                    source: InputSource::Human,
                    at: p_jitter,
                    delta: 0.0,
                    key: None,
                    shift: false,
                },
                EngineInput {
                    event_type: EventType::PointerUp,
                    source: InputSource::Human,
                    at: p_jitter,
                    delta: 0.0,
                    key: None,
                    shift: false,
                },
            ],
        )
        .unwrap();
    assert_eq!(engine.active_drag_delta(), None);
    assert_eq!(clicks.get(), 1);
    assert!(engine.drain_gesture_outcomes().is_empty());

    // Even dragging past threshold on the child button must not lock onto the gesture-bound root.
    let p_drag = Point {
        x: p0.x + 12.0,
        y: p0.y,
    };
    engine
        .tick_with_inputs(
            &graph,
            root,
            &[
                EngineInput {
                    event_type: EventType::PointerDown,
                    source: InputSource::Human,
                    at: p0,
                    delta: 0.0,
                    key: None,
                    shift: false,
                },
                EngineInput {
                    event_type: EventType::PointerMove,
                    source: InputSource::Human,
                    at: p_drag,
                    delta: 0.0,
                    key: None,
                    shift: false,
                },
            ],
        )
        .unwrap();
    assert_ne!(engine.active_drag_delta().map(|(n, _)| n), Some(root));
    engine
        .tick_with_inputs(
            &graph,
            root,
            &[EngineInput {
                event_type: EventType::PointerUp,
                source: InputSource::Human,
                at: p_drag,
                delta: 0.0,
                key: None,
                shift: false,
            }],
        )
        .unwrap();
    assert!(
        engine.drain_gesture_outcomes().iter().all(
            |o| !matches!(o, crate::input::GestureOutcome::Drag { node, .. } if *node == root)
        )
    );

    // (c) Non-interactive grip inside a gesture-bound interactive sash resolves to the sash.
    let sash = engine.create_node();
    engine.set_style(sash, fixed_style(20.0, 100.0)).unwrap();
    engine.insert_child(root, sash, InsertPos::Append).unwrap();
    engine.register_ax(sash, Role::Button, "Resize").unwrap();
    engine.register_gesture(
        sash,
        GestureBinding {
            gesture: Gesture::Drag {
                axis: GestureAxis::Horizontal,
                threshold_dp: None,
            },
            fallback: Some(GestureA11yFallback {
                action_name: "resize".into(),
                shortcut_hint: None,
            }),
        },
    );
    let grip = engine.create_node();
    engine.set_style(grip, fixed_style(4.0, 28.0)).unwrap();
    engine.insert_child(sash, grip, InsertPos::Append).unwrap();
    engine.register_ax(grip, Role::Generic, "Grip").unwrap();
    assert_eq!(engine.resolve_gesture_target(Some(grip)), Some(sash));

    // (b) Overlay mounted under gesture-bound root stops climbing at the overlay root.
    let overlay_root = engine.create_node();
    engine
        .set_style(overlay_root, fixed_style(200.0, 120.0))
        .unwrap();
    engine
        .insert_child(root, overlay_root, InsertPos::Append)
        .unwrap();
    engine
        .register_ax(overlay_root, Role::Dialog, "Modal")
        .unwrap();
    let overlay_body = engine.create_node();
    engine
        .set_style(overlay_body, fixed_style(160.0, 60.0))
        .unwrap();
    engine
        .insert_child(overlay_root, overlay_body, InsertPos::Append)
        .unwrap();
    engine
        .register_ax(overlay_body, Role::Generic, "Body")
        .unwrap();
    engine
        .push_overlay(OverlayEntry {
            node: overlay_root,
            kind: OverlayKind::Modal,
            anchor: None,
            dismiss_on_outside: true,
            modal_scrim: true,
        })
        .unwrap();

    assert_eq!(
        engine.resolve_gesture_target(Some(overlay_body)),
        Some(overlay_body)
    );
    assert_eq!(
        engine.resolve_gesture_target(Some(overlay_root)),
        Some(overlay_root)
    );

    // A binding ON the overlay root itself still resolves from its non-interactive child.
    engine.register_gesture(
        overlay_root,
        GestureBinding {
            gesture: Gesture::Tap,
            fallback: Some(GestureA11yFallback {
                action_name: "tap_modal".into(),
                shortcut_hint: None,
            }),
        },
    );
    assert_eq!(
        engine.resolve_gesture_target(Some(overlay_body)),
        Some(overlay_root)
    );

    // A non-top stacked overlay root also blocks climbing into base-tree gesture bindings.
    engine.clear_gestures(overlay_root);
    let top_toast = engine.create_node();
    engine
        .set_style(top_toast, fixed_style(120.0, 40.0))
        .unwrap();
    engine
        .insert_child(root, top_toast, InsertPos::Append)
        .unwrap();
    engine
        .register_ax(top_toast, Role::Status, "Toast")
        .unwrap();
    engine
        .push_overlay(OverlayEntry {
            node: top_toast,
            kind: OverlayKind::Toast,
            anchor: None,
            dismiss_on_outside: false,
            modal_scrim: false,
        })
        .unwrap();
    assert_eq!(
        engine.resolve_gesture_target(Some(overlay_body)),
        Some(overlay_body)
    );
}

#[test]
fn tick_panic_releases_frame_and_write_guards() {
    let fixed_style = |w: f32, h: f32| Style {
        size: Size {
            width: Dimension::length(w),
            height: Dimension::length(h),
        },
        ..Style::default()
    };
    let graph = ReactiveGraph::new();
    let owner = graph.owner();
    let sig = owner.signal(0u32).unwrap();
    let mut engine = FrameEngine::new(Size {
        width: 200.0,
        height: 100.0,
    });
    let root = engine.create_node();
    engine.set_style(root, fixed_style(100.0, 40.0)).unwrap();
    let panic_once = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let flag = std::sync::Arc::clone(&panic_once);
    engine.set_custom_paint(
        root,
        Some(crate::CustomPaint::Dynamic(std::sync::Arc::new(
            move |_rect, _theme, _tokens| {
                if flag.swap(false, std::sync::atomic::Ordering::SeqCst) {
                    panic!("simulated dynamic paint panic");
                }
                Vec::new()
            },
        ))),
    );

    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = engine.tick(&graph, root);
    }));
    assert!(caught.is_err(), "panic should propagate to caller");

    assert!(
        sig.set(1).is_ok(),
        "write guard must be cleared even when tick panics"
    );
    assert!(
        engine.tick(&graph, root).is_ok(),
        "scheduler frame guard must be released so subsequent ticks succeed"
    );
}

#[test]
fn tree_mutation_methods_are_blocked_during_layout_phase() {
    let fixed_style = |w: f32, h: f32| Style {
        size: Size {
            width: Dimension::length(w),
            height: Dimension::length(h),
        },
        ..Style::default()
    };
    let mut engine = FrameEngine::new(Size {
        width: 200.0,
        height: 100.0,
    });
    let root = engine.create_node();
    let child = engine.create_node();
    engine.insert_child(root, child, InsertPos::Append).unwrap();

    engine.begin_frame_guard().unwrap();
    engine
        .advance_phase_guard(FramePhase::ReactiveFlush)
        .unwrap();
    engine
        .advance_phase_guard(FramePhase::TreeAdaptiveResolve)
        .unwrap();
    engine
        .advance_phase_guard(FramePhase::LayoutTextCoPass)
        .unwrap();

    assert!(matches!(
        engine.insert_child(root, child, InsertPos::Append),
        Err(FormaError::GuardViolation(FramePhase::LayoutTextCoPass))
    ));
    assert!(matches!(
        engine.detach_node(child),
        Err(FormaError::GuardViolation(FramePhase::LayoutTextCoPass))
    ));
    assert!(matches!(
        engine.unmount_subtree(child),
        Err(FormaError::GuardViolation(FramePhase::LayoutTextCoPass))
    ));
    assert!(matches!(
        engine.set_style(child, fixed_style(10.0, 10.0)),
        Err(FormaError::GuardViolation(FramePhase::LayoutTextCoPass))
    ));
    assert!(matches!(
        engine.set_style_mut(child, |s| s.size.width = Dimension::length(12.0)),
        Err(FormaError::GuardViolation(FramePhase::LayoutTextCoPass))
    ));
    assert!(matches!(
        engine.register_ax(child, Role::Button, "x"),
        Err(FormaError::GuardViolation(FramePhase::LayoutTextCoPass))
    ));
    assert!(matches!(
        engine.unregister_ax(child),
        Err(FormaError::GuardViolation(FramePhase::LayoutTextCoPass))
    ));
    assert!(matches!(
        engine.set_ax_name(child, "y"),
        Err(FormaError::GuardViolation(FramePhase::LayoutTextCoPass))
    ));
    assert!(matches!(
        engine.set_ax_states(child, AxStates::SELECTED),
        Err(FormaError::GuardViolation(FramePhase::LayoutTextCoPass))
    ));
    assert!(matches!(
        engine.set_ax_relation(child, AxRelation::ErrorMessage, Some(root)),
        Err(FormaError::GuardViolation(FramePhase::LayoutTextCoPass))
    ));

    engine.end_frame_guard();
    assert!(engine.set_style(child, fixed_style(10.0, 10.0)).is_ok());
    assert!(engine.register_ax(child, Role::Button, "x").is_ok());
    assert!(engine.detach_node(child).is_ok());
    assert!(engine.insert_child(root, child, InsertPos::Append).is_ok());
    assert!(engine.unmount_subtree(child).is_ok());
}

#[test]
fn modal_scrim_blocks_pointer_move_wheel_and_click_behind_active_scrim() {
    let fixed_style = |w: f32, h: f32| Style {
        size: Size {
            width: Dimension::length(w),
            height: Dimension::length(h),
        },
        ..Style::default()
    };
    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(Size {
        width: 300.0,
        height: 200.0,
    });
    engine.set_locale("en-US");
    let root = engine.create_node();
    let scroll_box = engine.create_node();
    let bg_btn = engine.create_node();
    let modal = engine.create_node();
    let modal_btn = engine.create_node();
    engine
        .insert_child(root, scroll_box, InsertPos::Append)
        .unwrap();
    engine
        .insert_child(scroll_box, bg_btn, InsertPos::Append)
        .unwrap();
    engine.insert_child(root, modal, InsertPos::Append).unwrap();
    engine
        .insert_child(modal, modal_btn, InsertPos::Append)
        .unwrap();

    engine.set_style(root, fixed_style(300.0, 200.0)).unwrap();
    engine
        .set_style(
            scroll_box,
            Style {
                size: Size {
                    width: Dimension::length(120.0),
                    height: Dimension::length(100.0),
                },
                overflow: Point {
                    x: Overflow::Hidden,
                    y: Overflow::Hidden,
                },
                ..Style::default()
            },
        )
        .unwrap();
    engine.set_style(bg_btn, fixed_style(120.0, 240.0)).unwrap();
    engine
        .set_style(
            modal,
            Style {
                position: forma_layout::Position::Absolute,
                inset: forma_layout::Rect {
                    left: forma_layout::LengthPercentageAuto::length(180.0),
                    top: forma_layout::LengthPercentageAuto::length(20.0),
                    right: forma_layout::LengthPercentageAuto::auto(),
                    bottom: forma_layout::LengthPercentageAuto::auto(),
                },
                size: Size {
                    width: Dimension::length(100.0),
                    height: Dimension::length(80.0),
                },
                ..Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(modal_btn, fixed_style(100.0, 80.0))
        .unwrap();
    engine.register_ax(bg_btn, Role::Button, "bg").unwrap();
    engine
        .register_ax(modal_btn, Role::Button, "modal")
        .unwrap();

    let bg_moves = Rc::new(RefCell::new(0u32));
    let bg_wheels = Rc::new(RefCell::new(0u32));
    let bg_clicks = Rc::new(RefCell::new(0u32));
    let modal_clicks = Rc::new(RefCell::new(0u32));
    {
        let c = Rc::clone(&bg_moves);
        engine
            .add_listener(
                bg_btn,
                EventType::PointerMove,
                forma_kernel::EventPhase::Target,
                move |_| *c.borrow_mut() += 1,
            )
            .unwrap();
    }
    {
        let c = Rc::clone(&bg_wheels);
        engine
            .add_listener(
                bg_btn,
                EventType::Wheel,
                forma_kernel::EventPhase::Target,
                move |_| *c.borrow_mut() += 1,
            )
            .unwrap();
    }
    {
        let c = Rc::clone(&bg_clicks);
        engine
            .add_listener(
                bg_btn,
                EventType::Click,
                forma_kernel::EventPhase::Target,
                move |_| *c.borrow_mut() += 1,
            )
            .unwrap();
    }
    {
        let c = Rc::clone(&modal_clicks);
        engine
            .add_listener(
                modal_btn,
                EventType::Click,
                forma_kernel::EventPhase::Target,
                move |_| *c.borrow_mut() += 1,
            )
            .unwrap();
    }

    engine
        .push_overlay(OverlayEntry {
            node: modal,
            kind: OverlayKind::Modal,
            anchor: None,
            dismiss_on_outside: false,
            modal_scrim: true,
        })
        .unwrap();
    engine.tick(&graph, root).unwrap();

    // PointerMove, Wheel, and Click behind active scrim must be dropped.
    let bg_inputs = [
        test_pointer_input(EventType::PointerMove, 20.0, 20.0),
        EngineInput {
            event_type: EventType::Wheel,
            source: InputSource::Human,
            at: Point { x: 20.0, y: 20.0 },
            delta: 40.0,
            key: None,
            shift: false,
        },
        test_pointer_input(EventType::Click, 20.0, 20.0),
    ];
    engine.tick_with_inputs(&graph, root, &bg_inputs).unwrap();
    assert_eq!(*bg_moves.borrow(), 0, "PointerMove leaked behind scrim");
    assert_eq!(*bg_wheels.borrow(), 0, "Wheel leaked behind scrim");
    assert_eq!(
        engine.scroll_offset(scroll_box),
        0.0,
        "background container scrolled behind scrim"
    );
    assert_eq!(*bg_clicks.borrow(), 0, "Click leaked behind scrim");
    assert!(
        !engine
            .scroll_wheel(root, Point { x: 20.0, y: 20.0 }, 40.0)
            .unwrap()
    );
    assert!(!engine.scroll_by(Point { x: 20.0, y: 20.0 }, 40.0));

    // Events inside the modal still deliver normally.
    let modal_rect = engine.world_rect(modal_btn).unwrap();
    let inside = [
        test_pointer_input(
            EventType::PointerDown,
            modal_rect.x + 10.0,
            modal_rect.y + 10.0,
        ),
        test_pointer_input(
            EventType::PointerUp,
            modal_rect.x + 10.0,
            modal_rect.y + 10.0,
        ),
    ];
    engine.tick_with_inputs(&graph, root, &inside).unwrap();
    assert_eq!(*modal_clicks.borrow(), 1);
}

#[test]
fn pointer_up_after_sub_threshold_move_over_scrim_does_not_leak_to_background() {
    let fixed_style = |w: f32, h: f32| Style {
        size: Size {
            width: Dimension::length(w),
            height: Dimension::length(h),
        },
        ..Style::default()
    };
    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(Size {
        width: 300.0,
        height: 200.0,
    });
    let root = engine.create_node();
    let bg_btn = engine.create_node();
    let modal = engine.create_node();
    let modal_btn = engine.create_node();
    engine
        .insert_child(root, bg_btn, InsertPos::Append)
        .unwrap();
    engine.insert_child(root, modal, InsertPos::Append).unwrap();
    engine
        .insert_child(modal, modal_btn, InsertPos::Append)
        .unwrap();
    engine.set_style(root, fixed_style(300.0, 200.0)).unwrap();
    engine.set_style(bg_btn, fixed_style(120.0, 120.0)).unwrap();
    engine
        .set_style(
            modal,
            Style {
                position: forma_layout::Position::Absolute,
                inset: forma_layout::Rect {
                    left: forma_layout::LengthPercentageAuto::length(120.0),
                    top: forma_layout::LengthPercentageAuto::length(0.0),
                    right: forma_layout::LengthPercentageAuto::auto(),
                    bottom: forma_layout::LengthPercentageAuto::auto(),
                },
                size: Size {
                    width: Dimension::length(100.0),
                    height: Dimension::length(120.0),
                },
                ..Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(modal_btn, fixed_style(100.0, 120.0))
        .unwrap();
    engine.register_ax(bg_btn, Role::Button, "bg").unwrap();
    engine
        .register_ax(modal_btn, Role::Button, "modal")
        .unwrap();

    let bg_ups = Rc::new(RefCell::new(0u32));
    let bg_clicks = Rc::new(RefCell::new(0u32));
    {
        let c = Rc::clone(&bg_ups);
        engine
            .add_listener(
                bg_btn,
                EventType::PointerUp,
                forma_kernel::EventPhase::Target,
                move |_| *c.borrow_mut() += 1,
            )
            .unwrap();
    }
    {
        let c = Rc::clone(&bg_clicks);
        engine
            .add_listener(
                bg_btn,
                EventType::Click,
                forma_kernel::EventPhase::Target,
                move |_| *c.borrow_mut() += 1,
            )
            .unwrap();
    }

    engine
        .push_overlay(OverlayEntry {
            node: modal,
            kind: OverlayKind::Modal,
            anchor: None,
            dismiss_on_outside: false,
            modal_scrim: true,
        })
        .unwrap();
    engine.tick(&graph, root).unwrap();

    // Press just inside modal left edge (x=121), move 2dp left (< 4dp fine threshold) onto bg_btn (x=119), release.
    let seq = [
        test_pointer_input(EventType::PointerDown, 121.0, 20.0),
        test_pointer_input(EventType::PointerMove, 119.0, 20.0),
        test_pointer_input(EventType::PointerUp, 119.0, 20.0),
    ];
    engine.tick_with_inputs(&graph, root, &seq).unwrap();
    assert_eq!(*bg_ups.borrow(), 0, "PointerUp leaked behind scrim");
    assert_eq!(*bg_clicks.borrow(), 0, "Click leaked behind scrim");
    assert!(engine.input.captured(0).is_none());
}

#[test]
fn escape_dispatches_key_down_exactly_once_on_overlay() {
    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(viewport());
    let root = engine.create_node();
    let modal = engine.create_node();
    engine.insert_child(root, modal, InsertPos::Append).unwrap();
    engine.register_ax(root, Role::Generic, "root").unwrap();
    engine.register_ax(modal, Role::Dialog, "modal").unwrap();

    let count = Rc::new(RefCell::new(0u32));
    {
        let c = Rc::clone(&count);
        engine
            .add_listener(
                modal,
                EventType::KeyDown,
                forma_kernel::EventPhase::Target,
                move |_| *c.borrow_mut() += 1,
            )
            .unwrap();
    }
    engine
        .push_overlay(OverlayEntry {
            node: modal,
            kind: OverlayKind::Modal,
            anchor: None,
            dismiss_on_outside: false,
            modal_scrim: true,
        })
        .unwrap();
    engine.tick(&graph, root).unwrap();

    let esc = [EngineInput {
        event_type: EventType::KeyDown,
        source: InputSource::Human,
        at: Point { x: 0.0, y: 0.0 },
        delta: 0.0,
        key: Some(Key::Escape),
        shift: false,
    }];
    engine.tick_with_inputs(&graph, root, &esc).unwrap();
    assert_eq!(*count.borrow(), 1);
    assert_eq!(engine.overlay_count(), 0);
}

#[test]
fn unmount_subtree_clears_stale_pending_gesture_outcomes() {
    let mut engine = FrameEngine::new(viewport());
    let root = engine.create_node();
    let doomed = engine.create_node();
    let survivor = engine.create_node();
    engine
        .insert_child(root, doomed, InsertPos::Append)
        .unwrap();
    engine
        .insert_child(root, survivor, InsertPos::Append)
        .unwrap();

    for node in [doomed, survivor] {
        engine.register_gesture(
            node,
            crate::input::GestureBinding {
                gesture: crate::input::Gesture::Tap,
                fallback: None,
            },
        );
        engine.feed_targeted_pointer_event(
            0,
            EventType::PointerDown,
            Some(node),
            Point { x: 5.0, y: 5.0 },
            1_000_000,
        );
        engine.feed_targeted_pointer_event(
            0,
            EventType::PointerUp,
            Some(node),
            Point { x: 5.0, y: 5.0 },
            2_000_000,
        );
    }

    assert_eq!(engine.pending_gesture_outcomes.len(), 2);
    engine.unmount_subtree(doomed).unwrap();
    let remaining = engine.drain_gesture_outcomes();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].node(), survivor);
}

#[test]
fn set_resolved_tokens_syncs_focus_ring_spec_color() {
    let mut engine = FrameEngine::new(viewport());
    engine.set_focus_ring_spec(FocusRingSpec {
        kind: FocusKind::DoubleRing,
        color: [1, 2, 3, 255],
        width: 3.0,
        offset: 2.0,
    });
    assert_eq!(engine.focus_ring_spec().color, [1, 2, 3, 255]);

    let mut colors = [[0, 0, 0, 255]; COLOR_ROLE_COUNT];
    colors[ColorRole::FocusRing as usize] = [200, 10, 50, 255];
    engine.set_resolved_tokens(ResolvedTokenSet::from_colors(colors));

    let spec = engine.focus_ring_spec();
    assert_eq!(engine.focus_ring_color(), [200, 10, 50, 255]);
    assert_eq!(spec.color, [200, 10, 50, 255]);
    assert_eq!(spec.kind, FocusKind::DoubleRing);
    assert_eq!(spec.width, 3.0);
    assert_eq!(spec.offset, 2.0);
}

#[test]
fn geometry_index_applies_motion_scale_around_node_center() {
    let fixed_style = |w: f32, h: f32| Style {
        size: Size {
            width: Dimension::length(w),
            height: Dimension::length(h),
        },
        ..Style::default()
    };
    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(viewport());
    let root = engine.create_node();
    let child = engine.create_node();
    let grandchild = engine.create_node();
    engine.insert_child(root, child, InsertPos::Append).unwrap();
    engine
        .insert_child(child, grandchild, InsertPos::Append)
        .unwrap();
    engine.set_style(root, fixed_style(200.0, 200.0)).unwrap();
    engine.set_style(child, fixed_style(100.0, 50.0)).unwrap();
    engine
        .set_style(grandchild, fixed_style(50.0, 20.0))
        .unwrap();

    engine.tick(&graph, root).unwrap();
    let base = engine.world_rect(child).unwrap();
    let base_gc = engine.world_rect(grandchild).unwrap();
    assert_eq!((base.width, base.height), (100.0, 50.0));
    assert_eq!((base_gc.width, base_gc.height), (50.0, 20.0));

    engine.motion.begin_enter(
        child,
        crate::motion::TransitionSpec::pop(),
        crate::motion::DEFAULT_PHYSICS,
        false,
    );
    engine.scene.mark_geometry_dirty();
    engine.tick(&graph, root).unwrap();

    let scaled = engine.world_rect(child).unwrap();
    let expected_w = base.width * 0.92;
    let expected_h = base.height * 0.92;
    assert!((scaled.width - expected_w).abs() < 0.01);
    assert!((scaled.height - expected_h).abs() < 0.01);
    let base_cx = base.x + base.width * 0.5;
    let base_cy = base.y + base.height * 0.5;
    let scaled_cx = scaled.x + scaled.width * 0.5;
    let scaled_cy = scaled.y + scaled.height * 0.5;
    assert!((scaled_cx - base_cx).abs() < 0.01);
    assert!((scaled_cy - base_cy).abs() < 0.01);

    let scaled_gc = engine.world_rect(grandchild).unwrap();
    assert!((scaled_gc.width - base_gc.width * 0.92).abs() < 0.01);
    assert!((scaled_gc.height - base_gc.height * 0.92).abs() < 0.01);
    assert!(
        scaled_gc.x + scaled_gc.width <= scaled.x + scaled.width + 0.01
            && scaled_gc.y + scaled_gc.height <= scaled.y + scaled.height + 0.01
    );

    for _ in 0..180 {
        engine.step_motion(1.0 / 60.0);
    }
    engine.tick(&graph, root).unwrap();
    let settled = engine.world_rect(child).unwrap();
    let settled_gc = engine.world_rect(grandchild).unwrap();
    assert!((settled.width - base.width).abs() < 0.01);
    assert!((settled.height - base.height).abs() < 0.01);
    assert!((settled_gc.width - base_gc.width).abs() < 0.01);
    assert!((settled_gc.height - base_gc.height).abs() < 0.01);
}

#[test]
fn set_theme_updates_tokens_focus_ring_physics_and_custom_paint_theme() {
    use forma_design::{Platform, Theme};
    use forma_kernel::{ColorScheme, ContrastMode};
    use std::sync::{Arc, Mutex};

    let mut engine = FrameEngine::new(Size {
        width: 240.0,
        height: 120.0,
    });
    assert_eq!(engine.theme().id, "default");
    assert!(
        engine.resolved_tokens().is_none(),
        "unconfigured FrameEngine keeps resolved_tokens = None for pixel parity"
    );

    let custom_theme = Arc::new(
        Theme::for_platform(Platform::Windows, ColorScheme::Dark, ContrastMode::Standard)
            .with_id("custom-win-dark")
            .with_accent([255, 64, 128, 255]),
    );
    let expected_tokens = custom_theme.resolved_tokens();
    let mut expected_focus = custom_theme.focus_ring_spec();
    expected_focus.color = expected_tokens.get(ColorRole::FocusRing);
    let expected_physics = custom_theme.tokens.physics;

    engine.set_theme(Arc::clone(&custom_theme));
    assert!(Arc::ptr_eq(engine.theme(), &custom_theme));
    assert_eq!(engine.resolved_tokens(), Some(expected_tokens));
    assert_eq!(engine.focus_ring_spec(), expected_focus);
    assert_eq!(engine.focus_ring_color(), expected_focus.color);
    assert_eq!(engine.motion_physics, expected_physics);

    let seen_id = Arc::new(Mutex::new(String::new()));
    let seen_id_cb = Arc::clone(&seen_id);
    let root = engine.create_node();
    engine
        .set_style(
            root,
            Style {
                size: Size {
                    width: Dimension::length(100.0),
                    height: Dimension::length(40.0),
                },
                ..Style::default()
            },
        )
        .unwrap();
    engine.set_custom_paint(
        root,
        Some(CustomPaint::Dynamic(Arc::new(
            move |rect, theme, tokens| {
                *seen_id_cb.lock().unwrap() = theme.id.clone();
                vec![SceneItem::Rect {
                    rect,
                    rgba: tokens.get(ColorRole::Accent),
                    clip: None,
                }]
            },
        ))),
    );
    let graph = ReactiveGraph::new();
    engine.tick(&graph, root).unwrap();
    assert_eq!(*seen_id.lock().unwrap(), "custom-win-dark");
    let frame = engine.record_scene(root).unwrap();
    assert!(frame.items.iter().any(|item| matches!(
        item,
        SceneItem::Rect { rgba, .. } if *rgba == [255, 64, 128, 255]
    )));

    // Ensure resolved-token focus ring color wins over raw translucent theme.focus_style.color.
    let mut hc = Theme::for_platform(Platform::Windows, ColorScheme::Dark, ContrastMode::High);
    hc.focus_style.color = [1, 2, 3, 128];
    let hc = Arc::new(hc);
    let hc_expected = hc.resolved_tokens().get(ColorRole::FocusRing);
    engine.set_theme(hc);
    assert_eq!(engine.focus_ring_spec().color, hc_expected);
    assert_eq!(engine.focus_ring_color(), hc_expected);
}

#[test]
fn check_write_guard_tracks_frame_scheduler_phase() {
    let mut engine = FrameEngine::new(Size {
        width: 100.0,
        height: 100.0,
    });
    assert_eq!(engine.check_write_guard(), Ok(()));
    engine.begin_frame_guard().unwrap();
    assert_eq!(engine.check_write_guard(), Ok(()));
    engine
        .advance_phase_guard(FramePhase::ReactiveFlush)
        .unwrap();
    assert_eq!(engine.check_write_guard(), Ok(()));
    engine
        .advance_phase_guard(FramePhase::TreeAdaptiveResolve)
        .unwrap();
    assert_eq!(engine.check_write_guard(), Ok(()));
    engine
        .advance_phase_guard(FramePhase::LayoutTextCoPass)
        .unwrap();
    assert_eq!(
        engine.check_write_guard(),
        Err(FormaError::GuardViolation(FramePhase::LayoutTextCoPass))
    );
    engine.end_frame_guard();
    assert_eq!(engine.check_write_guard(), Ok(()));
}

#[test]
fn record_node_items_emits_glyph_run_for_200_char_cjk_latin() {
    let mut engine = FrameEngine::new(Size {
        width: 640.0,
        height: 480.0,
    });
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    let text = engine.create_node();
    engine.insert_child(root, text, InsertPos::Append).unwrap();
    engine
        .set_style(
            root,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(640.0),
                    height: Dimension::length(480.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            text,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(560.0),
                    height: Dimension::auto(),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    let sample = "中文混排EnglishText渲染性能验证GlyphRun批处理".repeat(7);
    assert!(sample.chars().count() >= 200);
    engine.set_leaf_text(text, sample, 14.0, 400, None);
    engine.tick(&graph, root).unwrap();
    let scene = engine.record_scene(root).unwrap();
    let glyph_runs = scene
        .items
        .iter()
        .filter(|it| matches!(it, SceneItem::GlyphRun { .. }))
        .count();
    let text_paths = scene
        .items
        .iter()
        .filter(|it| matches!(it, SceneItem::Path { .. }))
        .count();
    assert!(glyph_runs >= 1, "expected GlyphRun items, got 0");
    assert_eq!(text_paths, 0, "expected 0 Path items for text node");
}

#[test]
fn p7_auto_syncs_accesskit_v3_bounds_on_node_move() {
    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(Size {
        width: 400.0,
        height: 200.0,
    });
    engine.set_locale("en-US");
    let root = engine.create_node();
    let btn = engine.create_node();
    engine.insert_child(root, btn, InsertPos::Append).unwrap();
    engine
        .set_style(
            root,
            Style {
                size: Size {
                    width: Dimension::length(400.0),
                    height: Dimension::length(200.0),
                },
                ..Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            btn,
            Style {
                size: Size {
                    width: Dimension::length(80.0),
                    height: Dimension::length(32.0),
                },
                margin: forma_layout::Rect {
                    left: forma_layout::LengthPercentageAuto::length(10.0),
                    top: forma_layout::LengthPercentageAuto::length(10.0),
                    right: forma_layout::LengthPercentageAuto::length(0.0),
                    bottom: forma_layout::LengthPercentageAuto::length(0.0),
                },
                ..Style::default()
            },
        )
        .unwrap();
    engine.register_ax(btn, Role::Button, "Save").unwrap();
    engine.tick(&graph, root).unwrap();
    let before = engine.ax().entry(btn).unwrap().rect.unwrap();

    engine
        .set_style_mut(btn, |s| {
            s.margin.left = forma_layout::LengthPercentageAuto::length(60.0);
        })
        .unwrap();
    engine.tick(&graph, root).unwrap();
    let after = engine.ax().entry(btn).unwrap().rect.unwrap();
    assert!(
        ((after.x - before.x) - 50.0).abs() < 0.5,
        "expected bounds.x +50.0, got {} -> {}",
        before.x,
        after.x
    );
    let encoded = engine.take_encoded_ax_update().unwrap();
    assert_eq!(encoded[0], 4);
}

#[test]
fn p7_emits_ime_cursor_rect_within_1px() {
    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(Size {
        width: 400.0,
        height: 200.0,
    });
    let root = engine.create_node();
    let input = engine.create_node();
    engine.insert_child(root, input, InsertPos::Append).unwrap();
    engine
        .set_style(
            root,
            Style {
                size: Size {
                    width: Dimension::length(400.0),
                    height: Dimension::length(200.0),
                },
                ..Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            input,
            Style {
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::length(32.0),
                },
                ..Style::default()
            },
        )
        .unwrap();
    engine.register_ax(input, Role::TextInput, "Query").unwrap();
    engine.set_leaf_text(input, "hello", 14.0, 400, None);
    engine.set_text_caret(input, 5);
    engine.set_focus(Some(input)).unwrap();
    engine.tick(&graph, root).unwrap();

    let (_, expected) = engine.focused_caret_rect().expect("caret rect");
    let emitted = engine.ime_cursor_rect().expect("emitted ime cursor rect");
    assert!((emitted.x - expected.x).abs() <= 1.0);
    assert!((emitted.y - expected.y).abs() <= 1.0);
    assert!((emitted.height - expected.height).abs() <= 1.0);
}

#[test]
fn semantic_action_press_dispatches_and_ignores_stale_node_id() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(Size {
        width: 200.0,
        height: 100.0,
    });
    let root = engine.create_node();
    let btn = engine.create_node();
    engine.insert_child(root, btn, InsertPos::Append).unwrap();
    engine.register_ax(btn, Role::Button, "Run").unwrap();
    let clicks = Arc::new(AtomicU32::new(0));
    let clicks_cb = Arc::clone(&clicks);
    engine
        .add_listener(
            btn,
            EventType::Click,
            forma_kernel::EventPhase::Target,
            move |_| {
                clicks_cb.fetch_add(1, Ordering::Relaxed);
            },
        )
        .unwrap();

    let stale = NodeId {
        index: 999,
        generation: 42,
    };
    assert!(
        !engine
            .apply_semantic_action(root, stale, AxAction::Press)
            .unwrap()
    );
    assert_eq!(clicks.load(Ordering::Relaxed), 0);

    engine
        .tick_with_extended_inputs(
            &graph,
            root,
            &[],
            &[ExtendedEngineInput::SemanticAction {
                node_id: btn,
                action: AxAction::Press,
            }],
        )
        .unwrap();
    assert_eq!(clicks.load(Ordering::Relaxed), 1);
}

#[test]
fn extended_inputs_route_modifiers_secondary_button_touch_and_ime_sequence() {
    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(Size {
        width: 320.0,
        height: 160.0,
    });
    let root = engine.create_node();
    let input = engine.create_node();
    engine.insert_child(root, input, InsertPos::Append).unwrap();
    engine.register_ax(input, Role::TextInput, "CJK").unwrap();
    engine.set_leaf_text(input, "", 14.0, 400, None);
    engine.set_focus(Some(input)).unwrap();

    let cmd_k = CommandId::from_name("palette.open");
    let ctrl_shift = KeyModifiers::from_bits(KeyModifiers::CTRL | KeyModifiers::SHIFT);
    engine.register_shortcut("k", ctrl_shift, cmd_k);

    let mut raw_touches = Vec::new();
    for id in 0..12u32 {
        raw_touches.push(forma_kernel::TouchPoint {
            id,
            x: id as f32,
            y: 1.0,
            pressure: 1.0,
        });
    }
    let touches = forma_kernel::TouchBatch::from_slice(&raw_touches);

    engine
        .tick_with_extended_inputs(
            &graph,
            root,
            &[],
            &[
                ExtendedEngineInput::Key {
                    key: None,
                    key_name: Some("K".into()),
                    modifiers: ctrl_shift,
                    pressed: true,
                    source: InputSource::Human,
                },
                ExtendedEngineInput::Pointer {
                    event_type: EventType::PointerDown,
                    button: PointerButton::Secondary,
                    at: Point { x: 10.0, y: 10.0 },
                    source: InputSource::Human,
                },
                ExtendedEngineInput::Touch(touches),
                ExtendedEngineInput::ImePreedit {
                    text: "zhong".into(),
                    cursor_utf16: 5,
                },
                ExtendedEngineInput::ImePreedit {
                    text: "中".into(),
                    cursor_utf16: 1,
                },
                ExtendedEngineInput::ImeCommit { text: "中".into() },
                ExtendedEngineInput::ImePreedit {
                    text: "ni".into(),
                    cursor_utf16: 2,
                },
                ExtendedEngineInput::ImePreedit {
                    text: String::new(),
                    cursor_utf16: 0,
                },
            ],
        )
        .unwrap();

    assert_eq!(engine.drain_triggered_shortcuts(), vec![cmd_k]);
    assert_eq!(engine.last_key_modifiers(), ctrl_shift);
    assert_eq!(engine.last_pointer_button(), Some(PointerButton::Secondary));
    let ptr_events = engine.drain_pointer_button_events();
    assert_eq!(ptr_events.len(), 1);
    assert_eq!(ptr_events[0].1, PointerButton::Secondary);
    assert_eq!(ptr_events[0].2, EventType::PointerDown);
    assert_eq!(engine.active_touches().len(), 10);
    assert_eq!(engine.leaf_text(input).unwrap().content, "中");
    assert!(engine.undo_text(input));
    assert_eq!(engine.leaf_text(input).unwrap().content, "");

    // Re-registering the same chord replaces the previous command instead of shadowing it.
    let cmd_k_new = CommandId::from_name("palette.open_v2");
    engine.register_shortcut("k", ctrl_shift, cmd_k_new);
    assert_eq!(
        engine.dispatch_key_modifiers("K", ctrl_shift, true, InputSource::Human),
        Some(cmd_k_new)
    );
    assert_eq!(
        engine.dispatch_key_modifiers("K", ctrl_shift, true, InputSource::Agent),
        None
    );
    assert_eq!(
        engine.dispatch_key_modifiers("K", ctrl_shift, true, InputSource::System),
        None
    );
    // Horizontal ScrollBy explicitly returns InvalidOperation instead of silent no-op.
    assert!(matches!(
        engine.apply_semantic_action(root, input, AxAction::ScrollBy { dx: 12.0, dy: 0.0 }),
        Err(FormaError::InvalidOperation { .. })
    ));
}

#[test]
fn unmount_subtree_cleans_pointer_buttons_and_overlay_anchors() {
    let mut engine = FrameEngine::new(viewport());
    let root = engine.create_node();
    let anchor = engine.create_node();
    let other = engine.create_node();
    let overlay = engine.create_node();
    engine
        .insert_child(root, anchor, InsertPos::Append)
        .unwrap();
    engine.insert_child(root, other, InsertPos::Append).unwrap();
    engine
        .insert_child(root, overlay, InsertPos::Append)
        .unwrap();

    engine.pending_pointer_buttons.push((
        Some(anchor),
        PointerButton::Secondary,
        EventType::PointerDown,
        Point { x: 1.0, y: 1.0 },
    ));
    engine.pending_pointer_buttons.push((
        Some(other),
        PointerButton::Secondary,
        EventType::PointerDown,
        Point { x: 2.0, y: 2.0 },
    ));
    engine
        .push_overlay(OverlayEntry {
            node: overlay,
            kind: OverlayKind::Popover,
            anchor: Some(anchor),
            dismiss_on_outside: true,
            modal_scrim: false,
        })
        .unwrap();

    engine.unmount_subtree(anchor).unwrap();
    let remaining_buttons = engine.drain_pointer_button_events();
    assert_eq!(remaining_buttons.len(), 1);
    assert_eq!(remaining_buttons[0].0, Some(other));
    assert_eq!(engine.overlays().len(), 1);
    assert_eq!(engine.overlays()[0].anchor, None);

    engine.unmount_subtree(overlay).unwrap();
    assert!(engine.overlays().is_empty());
}

#[test]
fn focused_text_geometry_and_closest_byte_index_use_world_offset() {
    let mut engine = FrameEngine::new(viewport());
    engine.set_locale("en-US");
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    let container = engine.create_node();
    let label = engine.create_node();
    engine
        .insert_child(root, container, InsertPos::Append)
        .unwrap();
    engine
        .insert_child(container, label, InsertPos::Append)
        .unwrap();

    engine
        .set_style(
            root,
            Style {
                size: Size {
                    width: Dimension::length(320.0),
                    height: Dimension::length(200.0),
                },
                padding: forma_layout::Rect {
                    left: forma_layout::LengthPercentage::length(20.0),
                    top: forma_layout::LengthPercentage::length(30.0),
                    right: forma_layout::LengthPercentage::length(0.0),
                    bottom: forma_layout::LengthPercentage::length(0.0),
                },
                ..Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            container,
            Style {
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::length(40.0),
                },
                padding: forma_layout::Rect {
                    left: forma_layout::LengthPercentage::length(6.0),
                    top: forma_layout::LengthPercentage::length(4.0),
                    right: forma_layout::LengthPercentage::length(0.0),
                    bottom: forma_layout::LengthPercentage::length(0.0),
                },
                ..Style::default()
            },
        )
        .unwrap();
    engine
        .register_ax(container, Role::TextInput, "Name")
        .unwrap();
    engine.set_leaf_text(label, "Hello world", 16.0, 400, None);
    engine
        .set_adaptive_environment(AdaptiveEnvironment {
            text_scale: 1.25,
            ..AdaptiveEnvironment::default()
        })
        .unwrap();

    // Without focus, focused_text_geometry returns None.
    engine.tick(&graph, root).unwrap();
    assert_eq!(engine.focused_text_geometry(), None);

    // Focus the Role::TextInput container (text lives on descendant leaf `label`).
    engine.set_focus(Some(container)).unwrap();
    engine.set_text_caret(label, 5);
    engine.set_text_selection(label, 0, 5);
    engine.tick(&graph, root).unwrap();

    let geom = engine
        .focused_text_geometry()
        .expect("focused text geometry snapshot");
    assert_eq!(geom.node, label);
    assert_eq!(geom.text, "Hello world");
    assert_eq!(geom.caret_byte, Some(5));
    let caret_rect = geom.caret_rect.expect("caret rect");
    assert!(caret_rect.width > 0.0 && caret_rect.height > 0.0);
    assert!(
        caret_rect.x > 26.0,
        "expected world-offset caret x > 26, got {}",
        caret_rect.x
    );
    assert!(
        caret_rect.y >= 34.0,
        "expected world-offset caret y >= 34, got {}",
        caret_rect.y
    );
    assert_eq!(geom.selection, Some((0, 5)));
    assert!(!geom.selection_rects.is_empty());
    assert_eq!(engine.selection_rects(label), geom.selection_rects);

    // Container resolution via text_edit_target matches direct leaf hit-testing.
    let by_leaf = engine.closest_text_byte_index(label, caret_rect.x + 0.5, caret_rect.y + 4.0);
    let by_container =
        engine.closest_text_byte_index(container, caret_rect.x + 0.5, caret_rect.y + 4.0);
    assert_eq!(by_leaf, Some(5));
    assert_eq!(by_container, Some(5));
    assert_eq!(engine.closest_text_byte_index(label, f32::NAN, 34.0), None);

    // Empty text falls back to non-zero caret rect at world origin + inset.
    engine.set_leaf_text(label, "", 16.0, 400, None);
    engine.clear_text_caret(label);
    engine.clear_text_selection(label);
    engine.tick(&graph, root).unwrap();

    let empty_geom = engine
        .focused_text_geometry()
        .expect("empty focused text geometry");
    assert_eq!(empty_geom.text, "");
    let empty_caret = empty_geom.caret_rect.expect("empty caret fallback rect");
    assert!(empty_caret.width > 0.0 && empty_caret.height > 0.0);
    assert!((empty_caret.x - 26.0).abs() < 0.5, "got {}", empty_caret.x);
    assert!((empty_caret.y - 34.0).abs() < 0.5, "got {}", empty_caret.y);
    assert_eq!(engine.closest_text_byte_index(label, 26.0, 34.0), None);
}

#[test]
fn extended_touch_batch_tracks_real_pointer_ids_and_preserves_drag_on_second_lift() {
    use crate::input::{Gesture, GestureAxis, GestureBinding};
    use forma_kernel::{EventPhase, TouchPoint};

    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(viewport());
    let root = engine.create_node();
    let target = engine.create_node();
    engine
        .insert_child(root, target, InsertPos::Append)
        .unwrap();
    engine.register_ax(root, Role::Generic, "root").unwrap();
    engine
        .register_ax(target, Role::Button, "drag-pad")
        .unwrap();
    for node in [root, target] {
        engine
            .set_style(
                node,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: Dimension::length(160.0),
                        height: Dimension::length(160.0),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
    }
    engine.register_gesture(
        target,
        GestureBinding {
            gesture: Gesture::Drag {
                axis: GestureAxis::Free,
                threshold_dp: Some(4.0),
            },
            fallback: None,
        },
    );
    engine.tick(&graph, root).unwrap();

    let clicks = Rc::new(RefCell::new(0u32));
    let clicks_cb = Rc::clone(&clicks);
    engine
        .add_listener(target, EventType::Click, EventPhase::Target, move |_| {
            *clicks_cb.borrow_mut() += 1;
        })
        .unwrap();

    let p1 = TouchPoint {
        id: 1,
        x: 20.0,
        y: 20.0,
        pressure: 0.6,
    };
    let p2 = TouchPoint {
        id: 2,
        x: 80.0,
        y: 80.0,
        pressure: 0.4,
    };
    let p1_moved = TouchPoint { x: 48.0, ..p1 };
    let p2_moved = TouchPoint { x: 90.0, ..p2 };
    let p1_far = TouchPoint { x: 64.0, ..p1 };

    engine
        .tick_with_extended_inputs(
            &graph,
            root,
            &[],
            &[
                ExtendedEngineInput::Touch(TouchBatch::from_slice(&[p1, p2])),
                ExtendedEngineInput::Touch(TouchBatch::from_slice(&[p1_moved, p2_moved])),
                ExtendedEngineInput::Touch(TouchBatch::from_slice(&[p1_far])),
            ],
        )
        .unwrap();
    assert!(
        engine.is_dragging(target),
        "lifting pointer 2 must preserve pointer 1 active drag"
    );
    let (drag_node, delta) = engine.active_drag_delta().expect("pointer 1 drag delta");
    assert_eq!(drag_node, target);
    assert!((delta.x - 44.0).abs() < f32::EPSILON);

    // Canceling pointer 2 must not clear pointer 1 capture or synthesize Click.
    engine
        .tick_with_extended_inputs(
            &graph,
            root,
            &[],
            &[ExtendedEngineInput::CancelPointer { pointer_id: 2 }],
        )
        .unwrap();
    assert!(engine.is_dragging(target));
    assert_eq!(*clicks.borrow(), 0);
}

#[test]
fn non_primary_pointer_event_records_button_and_skips_click() {
    use forma_kernel::{EventPhase, Modifiers, PointerKind, PointerSample};

    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(viewport());
    let root = engine.create_node();
    let btn = engine.create_node();
    engine.insert_child(root, btn, InsertPos::Append).unwrap();
    engine.register_ax(root, Role::Generic, "root").unwrap();
    engine.register_ax(btn, Role::Button, "ctx-target").unwrap();
    for node in [root, btn] {
        engine
            .set_style(
                node,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: Dimension::length(120.0),
                        height: Dimension::length(120.0),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
    }
    engine.tick(&graph, root).unwrap();

    let clicks = Rc::new(RefCell::new(0u32));
    let clicks_cb = Rc::clone(&clicks);
    engine
        .add_listener(btn, EventType::Click, EventPhase::Target, move |_| {
            *clicks_cb.borrow_mut() += 1;
        })
        .unwrap();

    let down = PointerSample {
        pointer_id: 1,
        kind: PointerKind::Mouse,
        button: Some(PointerButton::Secondary),
        buttons_mask: 0x02,
        x: 20.0,
        y: 20.0,
        pressure: 1.0,
        tilt_x: 0.0,
        tilt_y: 0.0,
        twist: 0.0,
    };
    let up = PointerSample {
        buttons_mask: 0,
        pressure: 0.0,
        ..down
    };
    engine
        .tick_with_extended_inputs(
            &graph,
            root,
            &[],
            &[
                ExtendedEngineInput::PointerEvent {
                    event_type: EventType::PointerDown,
                    sample: down,
                    modifiers: Modifiers::NONE,
                    source: InputSource::Human,
                },
                ExtendedEngineInput::PointerEvent {
                    event_type: EventType::PointerUp,
                    sample: up,
                    modifiers: Modifiers::NONE,
                    source: InputSource::Human,
                },
            ],
        )
        .unwrap();

    assert_eq!(
        *clicks.borrow(),
        0,
        "Secondary PointerUp must not synthesize primary Click"
    );
    let recorded = engine.drain_pointer_button_events();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].0, Some(btn));
    assert_eq!(recorded[0].1, PointerButton::Secondary);
    assert_eq!(recorded[0].2, EventType::PointerDown);
    assert_eq!(recorded[1].1, PointerButton::Secondary);
    assert_eq!(recorded[1].2, EventType::PointerUp);
}

#[test]
fn pointer_move_keeps_locked_cursor_and_hides_cursor_behind_scrim() {
    use forma_kernel::{CursorIcon, Modifiers, PointerKind, PointerSample};

    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(Size {
        width: 240.0,
        height: 120.0,
    });
    engine.set_locale("en-US");
    let root = engine.create_node();
    let grab_box = engine.create_node();
    let text_box = engine.create_node();
    let modal = engine.create_node();
    engine
        .insert_child(root, grab_box, InsertPos::Append)
        .unwrap();
    engine
        .insert_child(root, text_box, InsertPos::Append)
        .unwrap();
    engine.insert_child(root, modal, InsertPos::Append).unwrap();
    engine
        .set_style(
            root,
            forma_layout::Style {
                display: forma_layout::Display::Flex,
                flex_direction: forma_layout::FlexDirection::Row,
                size: Size {
                    width: Dimension::length(240.0),
                    height: Dimension::length(120.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    for node in [grab_box, text_box] {
        engine
            .set_style(
                node,
                forma_layout::Style {
                    size: Size {
                        width: Dimension::length(80.0),
                        height: Dimension::length(80.0),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
    }
    engine
        .set_style(
            modal,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(60.0),
                    height: Dimension::length(60.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine.register_ax(root, Role::Generic, "root").unwrap();
    engine.register_ax(grab_box, Role::Button, "grab").unwrap();
    engine
        .register_ax(text_box, Role::TextInput, "text")
        .unwrap();
    engine.register_ax(modal, Role::Dialog, "modal").unwrap();
    engine.set_cursor(grab_box, Some(CursorIcon::Grab));
    engine.set_cursor(text_box, Some(CursorIcon::Text));
    engine.tick(&graph, root).unwrap();

    let pt = |id: u32, x: f32, y: f32| PointerSample {
        pointer_id: id,
        kind: PointerKind::Mouse,
        button: Some(PointerButton::Primary),
        buttons_mask: 0x01,
        x,
        y,
        pressure: 1.0,
        tilt_x: 0.0,
        tilt_y: 0.0,
        twist: 0.0,
    };

    // Capture grab_box, drag over text_box: active_cursor must stay Grab.
    engine
        .tick_with_extended_inputs(
            &graph,
            root,
            &[],
            &[
                ExtendedEngineInput::PointerEvent {
                    event_type: EventType::PointerDown,
                    sample: pt(1, 20.0, 20.0),
                    modifiers: Modifiers::NONE,
                    source: InputSource::Human,
                },
                ExtendedEngineInput::PointerEvent {
                    event_type: EventType::PointerMove,
                    sample: pt(1, 100.0, 20.0),
                    modifiers: Modifiers::NONE,
                    source: InputSource::Human,
                },
            ],
        )
        .unwrap();
    assert_eq!(engine.active_cursor(), CursorIcon::Grab);

    // Release and open a modal scrim; hovering text_box behind the scrim must show Default cursor.
    engine
        .tick_with_extended_inputs(
            &graph,
            root,
            &[],
            &[ExtendedEngineInput::PointerEvent {
                event_type: EventType::PointerUp,
                sample: pt(1, 100.0, 20.0),
                modifiers: Modifiers::NONE,
                source: InputSource::Human,
            }],
        )
        .unwrap();
    engine
        .push_overlay(OverlayEntry {
            node: modal,
            kind: OverlayKind::Modal,
            anchor: None,
            dismiss_on_outside: false,
            modal_scrim: true,
        })
        .unwrap();
    engine
        .tick_with_extended_inputs(
            &graph,
            root,
            &[],
            &[ExtendedEngineInput::PointerEvent {
                event_type: EventType::PointerMove,
                sample: pt(1, 100.0, 20.0),
                modifiers: Modifiers::NONE,
                source: InputSource::Human,
            }],
        )
        .unwrap();
    assert_eq!(engine.active_cursor(), CursorIcon::Default);
}

#[test]
fn touch_batch_dismisses_outside_overlay_and_keeps_active_touches_on_stale_root() {
    use forma_kernel::TouchPoint;

    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(Size {
        width: 240.0,
        height: 120.0,
    });
    let root = engine.create_node();
    let overlay = engine.create_node();
    engine
        .insert_child(root, overlay, InsertPos::Append)
        .unwrap();
    for (node, w, h) in [(root, 240.0, 120.0), (overlay, 80.0, 60.0)] {
        engine
            .set_style(
                node,
                forma_layout::Style {
                    size: Size {
                        width: Dimension::length(w),
                        height: Dimension::length(h),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
    }
    engine.register_ax(root, Role::Generic, "root").unwrap();
    engine.register_ax(overlay, Role::Dialog, "menu").unwrap();
    engine
        .push_overlay(OverlayEntry {
            node: overlay,
            kind: OverlayKind::Popover,
            anchor: None,
            dismiss_on_outside: true,
            modal_scrim: false,
        })
        .unwrap();
    engine.tick(&graph, root).unwrap();

    // Tapping outside overlay via TouchBatch must dismiss it without capturing pointer 1.
    let outside = TouchPoint {
        id: 1,
        x: 200.0,
        y: 100.0,
        pressure: 0.8,
    };
    engine
        .tick_with_extended_inputs(
            &graph,
            root,
            &[],
            &[ExtendedEngineInput::Touch(TouchBatch::from_slice(&[
                outside,
            ]))],
        )
        .unwrap();
    assert!(
        engine.overlays().is_empty(),
        "outside touch must dismiss overlay"
    );
    assert!(engine.input.captured(1).is_none());

    // Error during hit_test_scrolled for a newly added touch must leave prior active_touches intact.
    let stale_root = NodeId {
        index: 9999,
        generation: 99,
    };
    let next = TouchPoint {
        id: 2,
        x: 10.0,
        y: 10.0,
        pressure: 0.5,
    };
    let err = engine.tick_with_extended_inputs(
        &graph,
        stale_root,
        &[],
        &[ExtendedEngineInput::Touch(TouchBatch::from_slice(&[next]))],
    );
    assert!(err.is_err());
    assert_eq!(
        engine.active_touches(),
        TouchBatch::from_slice(&[outside]),
        "failed TouchBatch must not mutate active_touches"
    );
}

#[test]
fn text_editor_shortcuts_and_incremental_undo_roundtrip() {
    use forma_kernel::{ClipboardPayload, KeyModifiers, MAX_CLIPBOARD_BYTES};

    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(Size {
        width: 400.0,
        height: 240.0,
    });
    engine.set_locale("en-US");
    let root = engine.create_node();
    let input = engine.create_node();
    engine.insert_child(root, input, InsertPos::Append).unwrap();
    engine
        .set_style(
            root,
            Style {
                size: Size {
                    width: Dimension::length(400.0),
                    height: Dimension::length(240.0),
                },
                ..Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            input,
            Style {
                size: Size {
                    width: Dimension::length(320.0),
                    height: Dimension::length(120.0),
                },
                ..Style::default()
            },
        )
        .unwrap();
    engine
        .register_ax(input, Role::TextInput, "Editor")
        .unwrap();
    engine.set_leaf_rich_text(
        input,
        "Hello <world>",
        16.0,
        400,
        None,
        vec![forma_layout::LeafSpan::styled(
            0,
            5,
            700,
            16.0,
            Some([220, 40, 40, 255]),
            false,
            false,
            None,
        )],
    );
    engine.set_leaf_multiline(input, true);
    engine.set_focus(Some(input)).unwrap();
    engine.tick(&graph, root).unwrap();

    let ctrl = KeyModifiers::from_bits(KeyModifiers::CTRL);
    let ctrl_shift = KeyModifiers::from_bits(KeyModifiers::CTRL | KeyModifiers::SHIFT);
    let send_key = |eng: &mut FrameEngine,
                    key_name: &str,
                    key: Option<Key>,
                    mods: KeyModifiers,
                    source: InputSource| {
        eng.tick_with_extended_inputs(
            &graph,
            root,
            &[],
            &[ExtendedEngineInput::Key {
                key,
                key_name: Some(key_name.to_owned()),
                modifiers: mods,
                pressed: true,
                source,
            }],
        )
        .unwrap();
    };

    // Ctrl+A -> Ctrl+C -> End -> Ctrl+V -> Ctrl+Z -> Ctrl+Y -> Ctrl+Z -> Ctrl+Shift+Z
    send_key(&mut engine, "a", None, ctrl, InputSource::Human);
    assert_eq!(engine.editor.selection.get(input).copied(), Some((0, 13)));
    send_key(&mut engine, "c", None, ctrl, InputSource::Human);
    let copied = engine
        .drain_pending_clipboard_write()
        .expect("clipboard payload");
    assert_eq!(copied.plain_text.as_deref(), Some("Hello <world>"));
    let html = copied.html.as_deref().expect("rich html on styled copy");
    assert!(
        html.contains("&lt;world&gt;"),
        "HTML must escape angle brackets: {html}"
    );

    // End moves to end and collapses selection, then Ctrl+V appends clipboard text.
    send_key(
        &mut engine,
        "End",
        Some(Key::End),
        KeyModifiers::default(),
        InputSource::Human,
    );
    send_key(&mut engine, "v", None, ctrl, InputSource::Human);
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("Hello <world>Hello <world>")
    );

    // Ctrl+Z restores original text AND bold/red span on 0..5.
    send_key(&mut engine, "z", None, ctrl, InputSource::Human);
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("Hello <world>")
    );
    assert_eq!(
        engine.scene.leaf_texts.get(input).unwrap().spans[0].start,
        0
    );
    assert_eq!(engine.scene.leaf_texts.get(input).unwrap().spans[0].end, 5);
    assert_eq!(
        engine.scene.leaf_texts.get(input).unwrap().spans[0].weight,
        700
    );

    // Ctrl+Y and Ctrl+Shift+Z redo parity.
    send_key(&mut engine, "y", None, ctrl, InputSource::Human);
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("Hello <world>Hello <world>")
    );
    send_key(&mut engine, "z", None, ctrl, InputSource::Human);
    send_key(&mut engine, "z", None, ctrl_shift, InputSource::Human);
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("Hello <world>Hello <world>")
    );

    // Ctrl+A -> Ctrl+X cuts selection in a single undoable step.
    send_key(&mut engine, "a", None, ctrl, InputSource::Human);
    send_key(&mut engine, "x", None, ctrl, InputSource::Human);
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("")
    );
    assert!(engine.drain_pending_clipboard_write().is_some());
    send_key(&mut engine, "z", None, ctrl, InputSource::Human);
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("Hello <world>Hello <world>")
    );

    // EI-07: Agent source must not trigger clipboard shortcuts or undo.
    engine.set_text_clipboard(ClipboardPayload::from_plain_text("AGENT"));
    send_key(&mut engine, "v", None, ctrl, InputSource::Agent);
    send_key(&mut engine, "z", None, ctrl, InputSource::Agent);
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("Hello <world>Hello <world>")
    );

    // Oversized ClipboardPayload is rejected by paste_text_payload.
    let huge = ClipboardPayload::from_plain_text("x".repeat(MAX_CLIPBOARD_BYTES + 1));
    assert!(!engine.paste_text_payload(input, &huge));
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("Hello <world>Hello <world>")
    );

    // Host register_shortcut takes precedence over built-in Ctrl+A.
    engine.set_text_selection(input, 1, 3);
    engine.register_shortcut("a", ctrl, forma_kernel::CommandId(9001));
    send_key(&mut engine, "a", None, ctrl, InputSource::Human);
    assert_eq!(
        engine.drain_triggered_shortcuts(),
        vec![forma_kernel::CommandId(9001)]
    );
    assert_eq!(engine.editor.selection.get(input).copied(), Some((1, 3)));

    // Word jump (Ctrl+ArrowRight / Ctrl+ArrowLeft).
    engine.set_leaf_text(input, "alpha beta gamma", 16.0, 400, None);
    engine.set_text_caret(input, 0);
    send_key(
        &mut engine,
        "ArrowRight",
        Some(Key::ArrowRight),
        ctrl,
        InputSource::Human,
    );
    assert_eq!(engine.editor.caret.get(input).copied(), Some(5));
    send_key(
        &mut engine,
        "ArrowLeft",
        Some(Key::ArrowLeft),
        ctrl,
        InputSource::Human,
    );
    assert_eq!(engine.editor.caret.get(input).copied(), Some(0));

    // Composition replacing non-empty selection uses immutable orig_end ("cdef" -> "Z", not "Zdef").
    engine.set_leaf_text(input, "cdef", 16.0, 400, None);
    engine.set_text_selection(input, 0, 4);
    assert!(engine.begin_composition(input));
    assert!(engine.update_composition(input, "a"));
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("a")
    );
    assert!(engine.update_composition(input, "ab"));
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("ab")
    );
    assert!(engine.commit_composition(input, "Z"));
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("Z")
    );
    assert!(engine.undo_text(input));
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("cdef")
    );

    // Coalesced backspace across a span boundary restores exact original spans on single undo.
    let orig_spans = vec![forma_layout::LeafSpan::plain(0, 3, 700, 16.0)];
    engine.set_leaf_rich_text(input, "abcd", 16.0, 400, None, orig_spans.clone());
    engine.clear_text_selection(input);
    engine.set_text_caret(input, 4);
    assert!(engine.backspace(input));
    assert!(engine.backspace(input));
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("ab")
    );
    assert!(engine.undo_text(input));
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("abcd")
    );
    assert_eq!(
        engine.scene.leaf_texts.get(input).unwrap().spans,
        orig_spans
    );

    // External spans-only replacement invalidates history/redo/composition safely.
    engine.set_leaf_rich_text(
        input,
        "abcd",
        16.0,
        400,
        None,
        vec![forma_layout::LeafSpan::plain(1, 2, 600, 14.0)],
    );
    assert!(!engine.can_undo_text(input));

    // Empty/missing-geometry ArrowUp/ArrowDown return false cleanly.
    engine.set_leaf_text(input, "", 16.0, 400, None);
    assert!(!engine.apply_text_key(input, Key::ArrowDown, false));
    assert!(!engine.apply_text_key(input, Key::ArrowUp, false));

    // Multiline ArrowDown/ArrowUp preserve preferred_caret_x.
    engine.set_leaf_text(input, "abcdefghij\nx\nabcdefghij", 16.0, 400, None);
    engine.tick(&graph, root).unwrap();
    engine.set_text_caret(input, 8);
    assert!(engine.apply_text_key(input, Key::ArrowDown, false));
    let line2_caret = engine.editor.caret.get(input).copied().unwrap();
    assert!((11..=12).contains(&line2_caret), "caret={line2_caret}");
    assert!(engine.apply_text_key(input, Key::ArrowDown, false));
    let line3_caret = engine.editor.caret.get(input).copied().unwrap();
    assert!(
        line3_caret >= 18,
        "preferred_caret_x should restore right column on line 3, got {line3_caret}"
    );
    assert!(engine.apply_text_key(input, Key::ArrowUp, false));
    assert!(engine.apply_text_key(input, Key::ArrowUp, false));
    assert_eq!(engine.editor.caret.get(input).copied(), Some(8));

    // Pointer drag selection suppresses Click when dragged.
    use std::sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    };
    let clicks = Arc::new(AtomicU32::new(0));
    let clicks_cb = Arc::clone(&clicks);
    engine
        .add_listener(
            input,
            EventType::Click,
            forma_kernel::EventPhase::Bubble,
            move |_| {
                clicks_cb.fetch_add(1, Ordering::Relaxed);
            },
        )
        .unwrap();
    engine.tick(&graph, root).unwrap();
    let down = EngineInput {
        event_type: EventType::PointerDown,
        source: InputSource::Human,
        at: Point { x: 4.0, y: 8.0 },
        delta: 0.0,
        key: None,
        shift: false,
    };
    let mov = EngineInput {
        event_type: EventType::PointerMove,
        at: Point { x: 80.0, y: 8.0 },
        ..down
    };
    let up = EngineInput {
        event_type: EventType::PointerUp,
        at: Point { x: 80.0, y: 8.0 },
        ..down
    };
    engine
        .tick_with_inputs(&graph, root, &[down, mov, up])
        .unwrap();
    assert!(
        engine
            .editor
            .selection
            .get(input)
            .is_some_and(|(s, e)| e > s)
    );
    assert_eq!(
        clicks.load(Ordering::Relaxed),
        0,
        "drag selection must suppress Click"
    );
}

#[test]
fn text_editor_word_delete_shortcuts_support_undo_and_redo() {
    use forma_kernel::KeyModifiers;

    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(Size {
        width: 400.0,
        height: 160.0,
    });
    let root = engine.create_node();
    let input = engine.create_node();
    engine.insert_child(root, input, InsertPos::Append).unwrap();
    engine
        .set_style(
            root,
            Style {
                size: Size {
                    width: Dimension::length(400.0),
                    height: Dimension::length(160.0),
                },
                ..Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            input,
            Style {
                size: Size {
                    width: Dimension::length(320.0),
                    height: Dimension::length(80.0),
                },
                ..Style::default()
            },
        )
        .unwrap();
    engine
        .register_ax(input, Role::TextInput, "Editor")
        .unwrap();
    engine.set_leaf_text(input, "alpha beta gamma", 16.0, 400, None);
    engine.set_focus(Some(input)).unwrap();
    engine.tick(&graph, root).unwrap();

    let alt = KeyModifiers::from_bits(KeyModifiers::ALT);
    let ctrl = KeyModifiers::from_bits(KeyModifiers::CTRL);
    let send = |eng: &mut FrameEngine, key: Key, mods: KeyModifiers| {
        eng.tick_with_extended_inputs(
            &graph,
            root,
            &[],
            &[ExtendedEngineInput::Key {
                key: Some(key),
                key_name: None,
                modifiers: mods,
                pressed: true,
                source: InputSource::Human,
            }],
        )
        .unwrap();
    };

    // Alt+Backspace (macOS deleteWordBackward:) deletes whole word and undoes cleanly.
    engine.set_text_caret(input, "alpha beta gamma".len());
    send(&mut engine, Key::Backspace, alt);
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("alpha beta ")
    );
    assert!(engine.undo_text(input));
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("alpha beta gamma")
    );
    assert!(engine.redo_text(input));
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("alpha beta ")
    );

    // Ctrl+Backspace deletes another word as a separate undo step (not coalesced across redo).
    send(&mut engine, Key::Backspace, ctrl);
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("alpha ")
    );
    assert!(engine.undo_text(input));
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("alpha beta ")
    );

    // Alt+Delete (macOS deleteWordForward:) and Ctrl+Delete delete forward word and undo.
    engine.set_text_caret(input, 0);
    send(&mut engine, Key::Delete, alt);
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some(" beta ")
    );
    assert!(engine.undo_text(input));
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("alpha beta ")
    );
    send(&mut engine, Key::Delete, ctrl);
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some(" beta ")
    );
    assert!(engine.undo_text(input));
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("alpha beta ")
    );

    // Sequential plain Backspace followed by Alt+Backspace remain separate undo steps.
    engine.set_leaf_text(input, "one two", 16.0, 400, None);
    engine.set_text_caret(input, 7);
    assert!(engine.backspace(input));
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("one tw")
    );
    send(&mut engine, Key::Backspace, alt);
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("one ")
    );
    assert!(engine.undo_text(input));
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("one tw")
    );
    assert!(engine.undo_text(input));
    assert_eq!(
        engine.leaf_text(input).map(|l| l.content.as_str()),
        Some("one two")
    );
}

#[test]
fn chrome_drag_region_yields_to_interactive_button() {
    use forma_kernel::{BackdropKind, ChromeHitZone, Rect, ResizeEdge, Role, WindowChromeSpec};
    use forma_layout::{Dimension, Display, LengthPercentageAuto, Overflow, Position};

    let abs = |left: f32, top: f32, width: f32, height: f32| forma_layout::Style {
        position: Position::Absolute,
        inset: forma_layout::Rect {
            left: LengthPercentageAuto::length(left),
            top: LengthPercentageAuto::length(top),
            ..forma_layout::Rect::auto()
        },
        size: Size {
            width: Dimension::length(width),
            height: Dimension::length(height),
        },
        ..forma_layout::Style::default()
    };

    let mut engine = FrameEngine::new(Size {
        width: 800.0,
        height: 600.0,
    });
    engine.set_locale("en-US");
    let root = engine.create_node();
    engine
        .set_style(
            root,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(800.0),
                    height: Dimension::length(600.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();

    // Interactive button overlapping drag region (20..100, 6..34) with a non-interactive Text child.
    let btn = engine.create_node();
    engine.insert_child(root, btn, InsertPos::Append).unwrap();
    engine.set_style(btn, abs(20.0, 6.0, 80.0, 28.0)).unwrap();
    engine.register_ax(btn, Role::Button, "Close").unwrap();

    let label = engine.create_node();
    engine.insert_child(btn, label, InsertPos::Append).unwrap();
    engine.set_style(label, abs(8.0, 6.0, 40.0, 16.0)).unwrap();
    engine.register_ax(label, Role::Text, "Close").unwrap();

    // Invisible (opacity=0) and Display::None non-interactive shields positioned ABOVE the visible
    // Close button must NOT mask the interactive button beneath them.
    let shield_hidden = engine.create_node();
    engine
        .insert_child(root, shield_hidden, InsertPos::Append)
        .unwrap();
    let mut hidden_shield_style = abs(15.0, 4.0, 90.0, 32.0);
    hidden_shield_style.display = Display::None;
    engine
        .set_style(shield_hidden, hidden_shield_style)
        .unwrap();
    let shield_alpha0 = engine.create_node();
    engine
        .insert_child(root, shield_alpha0, InsertPos::Append)
        .unwrap();
    engine
        .set_style(shield_alpha0, abs(15.0, 4.0, 90.0, 32.0))
        .unwrap();
    engine.set_opacity(shield_alpha0, 0.0);

    // Display::None button over drag region MUST NOT block dragging.
    let hidden_btn = engine.create_node();
    engine
        .insert_child(root, hidden_btn, InsertPos::Append)
        .unwrap();
    let mut hidden_btn_style = abs(150.0, 6.0, 80.0, 28.0);
    hidden_btn_style.display = Display::None;
    engine.set_style(hidden_btn, hidden_btn_style).unwrap();
    engine
        .register_ax(hidden_btn, Role::Button, "Hidden")
        .unwrap();

    // Zero-opacity button over drag region MUST NOT block dragging.
    let transparent_btn = engine.create_node();
    engine
        .insert_child(root, transparent_btn, InsertPos::Append)
        .unwrap();
    engine
        .set_style(transparent_btn, abs(240.0, 6.0, 80.0, 28.0))
        .unwrap();
    engine.set_opacity(transparent_btn, 0.0);
    engine
        .register_ax(transparent_btn, Role::Button, "Transparent")
        .unwrap();

    // Button clipped outside overflow: Hidden parent over drag region MUST NOT block dragging.
    let clip_parent = engine.create_node();
    engine
        .insert_child(root, clip_parent, InsertPos::Append)
        .unwrap();
    let mut clip_style = abs(400.0, 6.0, 30.0, 28.0);
    clip_style.overflow = Point {
        x: Overflow::Hidden,
        y: Overflow::Hidden,
    };
    engine.set_style(clip_parent, clip_style).unwrap();
    let clipped_btn = engine.create_node();
    engine
        .insert_child(clip_parent, clipped_btn, InsertPos::Append)
        .unwrap();
    engine
        .set_style(clipped_btn, abs(80.0, 0.0, 60.0, 28.0))
        .unwrap();
    engine
        .register_ax(clipped_btn, Role::Button, "Clipped")
        .unwrap();

    // Active overlay over drag region MUST yield Client.
    let overlay = engine.create_node();
    engine
        .insert_child(root, overlay, InsertPos::Append)
        .unwrap();
    engine
        .set_style(overlay, abs(580.0, 4.0, 100.0, 32.0))
        .unwrap();
    engine
        .push_overlay(OverlayEntry {
            node: overlay,
            kind: OverlayKind::Popover,
            anchor: None,
            dismiss_on_outside: true,
            modal_scrim: false,
        })
        .unwrap();

    // Small 16x16 button to verify Coarse hit slop expands hit rect.
    let tiny_btn = engine.create_node();
    engine
        .insert_child(root, tiny_btn, InsertPos::Append)
        .unwrap();
    engine
        .set_style(tiny_btn, abs(700.0, 12.0, 16.0, 16.0))
        .unwrap();
    engine.register_ax(tiny_btn, Role::Button, "Tiny").unwrap();

    let graph = ReactiveGraph::new();
    let _ = engine.tick(&graph, root).unwrap();

    let spec = WindowChromeSpec {
        title: "Frameless".to_owned(),
        decorations: false,
        transparent_titlebar: true,
        drag_regions: vec![Rect {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 40.0,
        }],
        resize_border_px: 6.0,
        backdrop: BackdropKind::Mica,
    };

    assert_eq!(
        engine
            .resolve_chrome_hit(root, &spec, Point { x: 50.0, y: 20.0 })
            .unwrap(),
        ChromeHitZone::Client
    );
    assert_eq!(
        engine
            .resolve_chrome_hit(root, &spec, Point { x: 35.0, y: 18.0 })
            .unwrap(),
        ChromeHitZone::Client
    );
    assert_eq!(
        engine
            .resolve_chrome_hit(root, &spec, Point { x: 350.0, y: 20.0 })
            .unwrap(),
        ChromeHitZone::Drag
    );
    assert_eq!(
        engine
            .resolve_chrome_hit(root, &spec, Point { x: 2.0, y: 2.0 })
            .unwrap(),
        ChromeHitZone::Resize(ResizeEdge::TopLeft)
    );
    // Hidden, zero-opacity, and clipped buttons must NOT block drag.
    assert_eq!(
        engine
            .resolve_chrome_hit(root, &spec, Point { x: 180.0, y: 20.0 })
            .unwrap(),
        ChromeHitZone::Drag
    );
    assert_eq!(
        engine
            .resolve_chrome_hit(root, &spec, Point { x: 270.0, y: 20.0 })
            .unwrap(),
        ChromeHitZone::Drag
    );
    assert_eq!(
        engine
            .resolve_chrome_hit(root, &spec, Point { x: 500.0, y: 20.0 })
            .unwrap(),
        ChromeHitZone::Drag
    );
    // Active overlay must return Client.
    assert_eq!(
        engine
            .resolve_chrome_hit(root, &spec, Point { x: 610.0, y: 20.0 })
            .unwrap(),
        ChromeHitZone::Client
    );
    // NaN point and native-decorated spec return Client.
    assert_eq!(
        engine
            .resolve_chrome_hit(
                root,
                &spec,
                Point {
                    x: f32::NAN,
                    y: 10.0,
                }
            )
            .unwrap(),
        ChromeHitZone::Client
    );
    let native_spec = WindowChromeSpec::with_title("Native");
    assert_eq!(
        engine
            .resolve_chrome_hit(root, &native_spec, Point { x: 350.0, y: 20.0 })
            .unwrap(),
        ChromeHitZone::Client
    );

    // Verify Coarse hit slop expands the 16x16 button rect (center 708, 20; 44dp slop reaches x=690).
    let mut env = engine.adaptive_environment();
    env.primary_pointer = forma_kernel::PointerPrecision::Coarse;
    engine.set_adaptive_environment(env).unwrap();
    let rects = engine.interactive_hit_rects(root).unwrap();
    assert!(
        rects
            .iter()
            .any(|r| forma_kernel::rect_contains_point(*r, 690.0, 20.0)),
        "coarse hit slop rect should cover (690, 20): {rects:?}"
    );
    assert_eq!(
        engine
            .resolve_chrome_hit(root, &spec, Point { x: 690.0, y: 20.0 })
            .unwrap(),
        ChromeHitZone::Client
    );
}

#[test]
fn root_layout_applies_live_safe_area_and_keyboard_insets() {
    let mut engine = FrameEngine::new(Size {
        width: 390.0,
        height: 844.0,
    });
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    let child = engine.create_node();
    engine.insert_child(root, child, InsertPos::Append).unwrap();
    engine
        .set_style(
            root,
            Style {
                display: forma_layout::Display::Flex,
                flex_direction: forma_layout::FlexDirection::Column,
                size: Size {
                    width: Dimension::length(390.0),
                    height: Dimension::length(844.0),
                },
                ..Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            child,
            Style {
                flex_grow: 1.0,
                size: Size {
                    width: Dimension::percent(1.0),
                    height: Dimension::auto(),
                },
                ..Style::default()
            },
        )
        .unwrap();

    let insets = forma_design::SafeAreaInsets {
        top: 44.0,
        right: 8.0,
        bottom: 300.0,
        left: 12.0,
    };
    engine.set_safe_area(insets).unwrap();
    assert_eq!(engine.safe_area(), insets);
    let _ = engine.tick(&graph, root).unwrap();

    let root_layout = engine.cache().final_layout(root).unwrap();
    assert!((root_layout.size.width - 390.0).abs() <= 1.0);
    assert!((root_layout.size.height - 844.0).abs() <= 1.0);
    assert!((root_layout.padding.top - 44.0).abs() <= 1.0);
    assert!((root_layout.padding.right - 8.0).abs() <= 1.0);
    assert!((root_layout.padding.bottom - 300.0).abs() <= 1.0);
    assert!((root_layout.padding.left - 12.0).abs() <= 1.0);
    assert_eq!(engine.content_inset(root), Some((12.0, 44.0)));

    let child_rect = engine.world_rect(child).unwrap();
    assert!((child_rect.x - 12.0).abs() <= 1.0);
    assert!((child_rect.y - 44.0).abs() <= 1.0);
    assert!((child_rect.width - 370.0).abs() <= 1.0);
    assert!((child_rect.height - 500.0).abs() <= 1.0);

    // Re-applying identical values (including -0.0) keeps scene_reused == true.
    let mut engine_same = FrameEngine::new(Size {
        width: 390.0,
        height: 844.0,
    });
    let root2 = engine_same.create_node();
    engine_same
        .set_safe_area(forma_design::SafeAreaInsets {
            top: -0.0,
            right: 0.0,
            bottom: 0.0,
            left: -0.0,
        })
        .unwrap();
    let _ = engine_same.tick(&graph, root2).unwrap();
    engine_same
        .set_safe_area(forma_design::SafeAreaInsets::zero())
        .unwrap();
    let report = engine_same.tick(&graph, root2).unwrap();
    assert!(report.scene_reused);

    // Reject negative and NaN without overwriting prior valid state.
    assert!(matches!(
        engine.set_safe_area(forma_design::SafeAreaInsets {
            bottom: -5.0,
            ..insets
        }),
        Err(FormaError::InvalidOperation { .. })
    ));
    assert!(matches!(
        engine.set_safe_area(forma_design::SafeAreaInsets {
            top: f32::NAN,
            ..insets
        }),
        Err(FormaError::InvalidOperation { .. })
    ));
    assert_eq!(engine.safe_area(), insets);

    // Authored root style remains untouched across ephemeral overlay.
    assert_eq!(
        engine.style(root).unwrap().padding.top,
        forma_layout::LengthPercentage::length(0.0)
    );
}

#[test]
fn fold_posture_zero_hinge_rect_matches_none() {
    let build_scene = |posture: forma_kernel::FoldPosture, safe: forma_design::SafeAreaInsets| {
        let mut engine = FrameEngine::new(Size {
            width: 800.0,
            height: 800.0,
        });
        let graph = ReactiveGraph::new();
        let root = engine.create_node();
        let child = engine.create_node();
        engine.insert_child(root, child, InsertPos::Append).unwrap();
        engine
            .set_style(
                root,
                Style {
                    display: forma_layout::Display::Flex,
                    flex_direction: forma_layout::FlexDirection::Column,
                    size: Size {
                        width: Dimension::length(800.0),
                        height: Dimension::length(800.0),
                    },
                    ..Style::default()
                },
            )
            .unwrap();
        engine
            .set_style(
                child,
                Style {
                    flex_grow: 1.0,
                    size: Size {
                        width: Dimension::percent(1.0),
                        height: Dimension::auto(),
                    },
                    ..Style::default()
                },
            )
            .unwrap();
        engine.set_safe_area(safe).unwrap();
        engine.set_fold_posture(posture).unwrap();
        let _ = engine.tick(&graph, root).unwrap();
        (
            engine.effective_hinge_rect(),
            engine.effective_root_insets(),
            engine.cache().final_layout(root).unwrap(),
            engine.world_rect(child).unwrap(),
            engine.content_inset(root),
            engine,
            root,
        )
    };

    let none_posture = forma_kernel::FoldPosture {
        is_foldable: true,
        state: forma_kernel::FoldState::HalfOpened,
        hinge_rect: None,
    };
    let zero_w = forma_kernel::FoldPosture {
        hinge_rect: Some(Rect {
            x: 400.0,
            y: 0.0,
            width: 0.0,
            height: 800.0,
        }),
        ..none_posture
    };
    let zero_all = forma_kernel::FoldPosture {
        hinge_rect: Some(Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        }),
        ..none_posture
    };
    let base = build_scene(none_posture, forma_design::SafeAreaInsets::zero());
    for z in [zero_w, zero_all] {
        let got = build_scene(z, forma_design::SafeAreaInsets::zero());
        assert_eq!(got.0, None);
        assert_eq!(got.1, base.1);
        assert_eq!(got.2, base.2);
        assert_eq!(got.3, base.3);
        assert_eq!(got.4, base.4);
    }

    // Interior vertical hinge with asymmetric safe_area subtracts safe_area before choosing pane:
    // left_usable = 390 - 100 = 290; right_usable = (800 - 0) - 410 = 390 -> keep right pane!
    let v_hinge = forma_kernel::FoldPosture {
        is_foldable: true,
        state: forma_kernel::FoldState::HalfOpened,
        hinge_rect: Some(Rect {
            x: 390.0,
            y: 0.0,
            width: 20.0,
            height: 800.0,
        }),
    };
    let asym_safe = forma_design::SafeAreaInsets {
        left: 100.0,
        ..forma_design::SafeAreaInsets::zero()
    };
    let v_res = build_scene(v_hinge, asym_safe);
    assert_eq!(v_res.1.left, 410.0);
    assert_eq!(v_res.1.right, 0.0);
    assert!((v_res.3.x - 410.0).abs() <= 1.0);
    assert!((v_res.3.width - 390.0).abs() <= 1.0);

    // Interior horizontal hinge tie-break favors top pane; asymmetric top safe_area flips to bottom.
    let h_hinge = forma_kernel::FoldPosture {
        is_foldable: true,
        state: forma_kernel::FoldState::HalfOpened,
        hinge_rect: Some(Rect {
            x: 0.0,
            y: 390.0,
            width: 800.0,
            height: 20.0,
        }),
    };
    let h_tie = build_scene(h_hinge, forma_design::SafeAreaInsets::zero());
    assert_eq!(h_tie.1.bottom, 410.0);
    assert_eq!(h_tie.1.top, 0.0);
    let h_asym = build_scene(
        h_hinge,
        forma_design::SafeAreaInsets {
            top: 80.0,
            ..forma_design::SafeAreaInsets::zero()
        },
    );
    assert_eq!(h_asym.1.top, 410.0);
    assert_eq!(h_asym.1.bottom, 0.0);

    // Closed, !is_foldable, and near-full (0, 0, 800, 799.6) yield None and match base.
    for ignored in [
        forma_kernel::FoldPosture {
            state: forma_kernel::FoldState::Closed,
            ..v_hinge
        },
        forma_kernel::FoldPosture {
            is_foldable: false,
            ..v_hinge
        },
        forma_kernel::FoldPosture {
            hinge_rect: Some(Rect {
                x: 0.0,
                y: 0.0,
                width: 800.0,
                height: 799.6,
            }),
            ..v_hinge
        },
    ] {
        let got = build_scene(ignored, forma_design::SafeAreaInsets::zero());
        assert_eq!(got.0, None);
        assert_eq!(got.3, base.3);
    }

    // Extreme safe_area + hinge >= viewport clamps content box cleanly to 0 without NaN/panic.
    let extreme = build_scene(
        v_hinge,
        forma_design::SafeAreaInsets {
            left: 500.0,
            right: 500.0,
            ..forma_design::SafeAreaInsets::zero()
        },
    );
    assert!(extreme.3.width.is_finite() && extreme.3.width == 0.0);
    assert!(extreme.2.size.width.is_finite());

    // Negative-width hinge rejected without overwriting prior valid state.
    let mut engine = v_res.5;
    assert!(matches!(
        engine.set_fold_posture(forma_kernel::FoldPosture {
            hinge_rect: Some(Rect {
                x: 390.0,
                y: 0.0,
                width: -4.0,
                height: 800.0,
            }),
            ..v_hinge
        }),
        Err(FormaError::InvalidOperation { .. })
    ));
    assert_eq!(engine.fold_posture(), v_hinge);
}

#[test]
fn profiler_snapshot_tracks_reactive_evals_batches_and_reused_draw_calls() {
    struct CountingBackend {
        draws: u32,
    }
    impl RenderBackend for CountingBackend {
        fn backend_kind(&self) -> BackendKind {
            BackendKind::VelloCpuHeadless
        }
        fn capabilities(&self) -> forma_kernel::RenderCapabilities {
            forma_kernel::RenderCapabilities {
                supports_readback: false,
                max_layers: 8,
            }
        }
        fn submit_frame(&mut self, frame: &RecordedSceneFrame) -> Result<FrameStats, FormaError> {
            self.draws = frame.items.len() as u32;
            Ok(FrameStats {
                raster_time_ns: 0,
                draw_calls: self.draws,
                gpu_time_ns: 0,
            })
        }
        fn submit_frame_damaged(
            &mut self,
            frame: &RecordedSceneFrame,
            _damage: &[Rect],
        ) -> Result<FrameStats, FormaError> {
            self.submit_frame(frame)
        }
        fn readback_rgba(
            &mut self,
            _region: Option<Rect>,
        ) -> Result<forma_kernel::PixelBuffer, FormaError> {
            Err(FormaError::InvalidOperation {
                reason: String::from("unused"),
            })
        }
        fn sample_luminance_stats(&self, _region: Rect) -> Option<forma_kernel::LuminanceStats> {
            None
        }
    }

    let mut engine = FrameEngine::new(viewport());
    engine.set_backend(Box::new(CountingBackend { draws: 0 }));
    let root = sample_tree(&mut engine);
    for child in engine.tree().children(root).unwrap() {
        engine.set_color(child, [10, 20, 30, 255]);
    }
    let graph = ReactiveGraph::new();
    let owner = graph.owner();
    let sig = owner.signal(1i32).unwrap();
    let s1 = sig.clone();
    let memo = owner.memo(move |c| Ok(s1.get(c)? + 10)).unwrap();
    let m1 = memo.clone();
    let _eff = owner
        .effect(move |c| {
            let _ = m1.get(c)?;
            Ok(())
        })
        .unwrap();

    engine.tick(&graph, root).unwrap();
    let first: ProfilerSnapshot = engine.profiler_snapshot();
    assert_eq!(first.reactive_eval_count, 2);
    assert!(first.render_batches > 0);
    assert!(first.draw_calls > 0);
    assert_eq!(
        engine.memory_watermark().backend,
        BackendKind::VelloCpuHeadless
    );
    assert_eq!(engine.memory_watermark().gpu_bytes, None);

    // Unchanged frame reuses scene -> draw_calls is 0 while render_batches is preserved.
    engine.tick(&graph, root).unwrap();
    let reused = engine.profiler_snapshot();
    assert_eq!(reused.reactive_eval_count, 0);
    assert_eq!(reused.render_batches, first.render_batches);
    assert_eq!(reused.draw_calls, 0);
}

#[test]
fn native_view_occluding_hit_test_and_clipped_off_view() {
    use forma_kernel::{
        EventPhase, NativeViewId, NativeViewSlot, PointerKind, PointerSample, ScrollDelta,
        ScrollPhase,
    };

    let mut engine = FrameEngine::new(Size {
        width: 300.0,
        height: 300.0,
    });
    engine.set_locale("en-US");
    let root = engine.create_node();
    let focused = engine.create_node();
    let btn = engine.create_node();
    let popup = engine.create_node();
    engine
        .insert_child(root, focused, InsertPos::Append)
        .unwrap();
    engine.insert_child(root, btn, InsertPos::Append).unwrap();
    engine.insert_child(root, popup, InsertPos::Append).unwrap();

    for (node, w, h, pos, left, top) in [
        (
            root,
            300.0,
            300.0,
            forma_layout::Position::Relative,
            0.0,
            0.0,
        ),
        (
            focused,
            40.0,
            40.0,
            forma_layout::Position::Absolute,
            0.0,
            0.0,
        ),
        (
            btn,
            60.0,
            40.0,
            forma_layout::Position::Absolute,
            80.0,
            80.0,
        ),
        (
            popup,
            80.0,
            60.0,
            forma_layout::Position::Absolute,
            180.0,
            20.0,
        ),
    ] {
        engine
            .set_style(
                node,
                forma_layout::Style {
                    position: pos,
                    inset: forma_layout::Rect {
                        left: forma_layout::LengthPercentageAuto::length(left),
                        top: forma_layout::LengthPercentageAuto::length(top),
                        right: forma_layout::LengthPercentageAuto::auto(),
                        bottom: forma_layout::LengthPercentageAuto::auto(),
                    },
                    size: forma_layout::Size {
                        width: Dimension::length(w),
                        height: Dimension::length(h),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
    }
    engine
        .register_ax(focused, Role::Button, "Focused".to_string())
        .unwrap();
    engine
        .register_ax(btn, Role::Button, "OverlayBtn".to_string())
        .unwrap();
    engine
        .register_ax(popup, Role::Dialog, "Popup".to_string())
        .unwrap();
    engine.set_focus(Some(focused)).unwrap();

    let root_hits = Rc::new(RefCell::new(0u32));
    let focused_hits = Rc::new(RefCell::new(0u32));
    let move_hits = Rc::new(RefCell::new(0u32));
    let wheel_hits = Rc::new(RefCell::new(0u32));
    for (node, evt, counter) in [
        (root, EventType::PointerDown, Rc::clone(&root_hits)),
        (focused, EventType::PointerDown, Rc::clone(&focused_hits)),
        (root, EventType::PointerMove, Rc::clone(&move_hits)),
        (focused, EventType::PointerMove, Rc::clone(&move_hits)),
        (root, EventType::Wheel, Rc::clone(&wheel_hits)),
        (focused, EventType::Wheel, Rc::clone(&wheel_hits)),
    ] {
        let c_bubble = Rc::clone(&counter);
        engine
            .bus
            .add_listener(node, evt, EventPhase::Target, move |_ev| {
                *counter.borrow_mut() += 1;
            })
            .unwrap();
        engine
            .bus
            .add_listener(node, evt, EventPhase::Bubble, move |_ev| {
                *c_bubble.borrow_mut() += 1;
            })
            .unwrap();
    }

    let graph = ReactiveGraph::new();
    engine.tick(&graph, root).unwrap();

    let nv_id = NativeViewId {
        index: 3,
        generation: 1,
    };
    engine
        .set_native_view_slots(vec![NativeViewSlot {
            view_id: nv_id,
            rect: Rect {
                x: 40.0,
                y: 40.0,
                width: 140.0,
                height: 140.0,
            },
            clip_radius: 8.0,
            clip_rect: Some(Rect {
                x: 40.0,
                y: 40.0,
                width: 140.0,
                height: 140.0,
            }),
            z_order: 1,
            occluding_rects: vec![Rect {
                x: 80.0,
                y: 80.0,
                width: 60.0,
                height: 40.0,
            }],
        }])
        .unwrap();

    // 1. Click inside occluding_rects hits UI button.
    assert_eq!(
        engine
            .hit_test_with_native_views(root, Point { x: 100.0, y: 100.0 })
            .unwrap(),
        Some(PointerHitTarget::UiNode(btn))
    );
    assert_eq!(
        engine
            .hit_test_scrolled(root, Point { x: 100.0, y: 100.0 })
            .unwrap(),
        Some(btn)
    );

    // 2. Click outside occluding_rects hits native view & dispatches zero UI events.
    let native_pt = Point { x: 55.0, y: 55.0 };
    assert_eq!(
        engine.hit_test_with_native_views(root, native_pt).unwrap(),
        Some(PointerHitTarget::NativeView(nv_id))
    );
    assert_eq!(engine.hit_test_scrolled(root, native_pt).unwrap(), None);

    let sample = |x: f32, y: f32| PointerSample {
        pointer_id: 7,
        kind: PointerKind::Mouse,
        x,
        y,
        button: Some(PointerButton::Primary),
        buttons_mask: 1,
        pressure: 1.0,
        tilt_x: 0.0,
        tilt_y: 0.0,
        twist: 0.0,
    };
    engine
        .tick_with_extended_inputs(
            &graph,
            root,
            &[],
            &[
                ExtendedEngineInput::PointerEvent {
                    event_type: EventType::PointerDown,
                    sample: sample(native_pt.x, native_pt.y),
                    modifiers: Modifiers::default(),
                    source: InputSource::Human,
                },
                ExtendedEngineInput::PointerEvent {
                    event_type: EventType::PointerMove,
                    sample: sample(native_pt.x + 2.0, native_pt.y + 2.0),
                    modifiers: Modifiers::default(),
                    source: InputSource::Human,
                },
                ExtendedEngineInput::Scroll {
                    at: native_pt,
                    delta: ScrollDelta {
                        dx: 0.0,
                        dy: 24.0,
                        phase: ScrollPhase::Update,
                    },
                    modifiers: Modifiers::default(),
                    source: InputSource::Human,
                },
            ],
        )
        .unwrap();
    assert_eq!(*root_hits.borrow(), 0);
    assert_eq!(*focused_hits.borrow(), 0);
    assert_eq!(*move_hits.borrow(), 0);
    assert_eq!(*wheel_hits.borrow(), 0);
    assert!(!engine.scroll_by(native_pt, 24.0));

    // 3. Clicking native view outside dismiss_on_outside overlay still dismisses overlay.
    engine
        .push_overlay(OverlayEntry {
            node: popup,
            kind: OverlayKind::Popover,
            anchor: None,
            dismiss_on_outside: true,
            modal_scrim: false,
        })
        .unwrap();
    assert_eq!(engine.overlay_count(), 1);
    engine
        .tick_with_extended_inputs(
            &graph,
            root,
            &[],
            &[ExtendedEngineInput::PointerEvent {
                event_type: EventType::PointerDown,
                sample: sample(native_pt.x, native_pt.y),
                modifiers: Modifiers::default(),
                source: InputSource::Human,
            }],
        )
        .unwrap();
    assert_eq!(engine.overlay_count(), 0);

    // 4. Captured pointer drag continues delivering PointerMove over native view.
    engine
        .tick_with_extended_inputs(
            &graph,
            root,
            &[],
            &[
                ExtendedEngineInput::PointerEvent {
                    event_type: EventType::PointerDown,
                    sample: sample(100.0, 100.0),
                    modifiers: Modifiers::default(),
                    source: InputSource::Human,
                },
                ExtendedEngineInput::PointerEvent {
                    event_type: EventType::PointerMove,
                    sample: sample(native_pt.x, native_pt.y),
                    modifiers: Modifiers::default(),
                    source: InputSource::Human,
                },
            ],
        )
        .unwrap();
    assert_eq!(*move_hits.borrow(), 1);

    // 5. Fully scrolled-off native view yields zero ghost interception (falls through to root).
    engine
        .set_native_view_slots(vec![NativeViewSlot {
            view_id: nv_id,
            rect: Rect {
                x: 40.0,
                y: 40.0,
                width: 140.0,
                height: 140.0,
            },
            clip_radius: 8.0,
            clip_rect: Some(Rect {
                x: 40.0,
                y: 250.0,
                width: 140.0,
                height: 40.0,
            }),
            z_order: 1,
            occluding_rects: Vec::new(),
        }])
        .unwrap();
    assert_eq!(
        engine.hit_test_with_native_views(root, native_pt).unwrap(),
        Some(PointerHitTarget::UiNode(root))
    );
}

#[test]
fn frame_engine_ltr_matches_baseline_and_rtl_mirrors_without_flipping_physical_insets() {
    let vp = Size {
        width: 400.0,
        height: 200.0,
    };
    let mut engine = FrameEngine::new(vp);
    engine.set_locale("en-US");
    assert_eq!(
        engine.layout_direction(),
        forma_layout::LayoutDirection::Ltr
    );
    assert_eq!(engine.scale_factor(), 1.0);

    let root = engine.create_node();
    let a = engine.create_node();
    let b = engine.create_node();
    engine.insert_child(root, a, InsertPos::Append).unwrap();
    engine.insert_child(root, b, InsertPos::Append).unwrap();
    engine
        .set_style(
            root,
            forma_layout::Style {
                display: forma_layout::Display::Flex,
                flex_direction: forma_layout::FlexDirection::Row,
                size: forma_layout::Size {
                    width: Dimension::length(400.0),
                    height: Dimension::length(200.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    for (node, w) in [(a, 100.0), (b, 50.0)] {
        engine
            .set_style(
                node,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: Dimension::length(w),
                        height: Dimension::length(40.0),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
    }

    let graph = ReactiveGraph::new();
    engine.tick(&graph, root).unwrap();

    // Baseline direct call to `run_layout_with_text` must produce identical LTR coordinates.
    let mut base_cache = LayoutCacheTable::new();
    run_layout_with_text(
        &engine.scene.tree,
        root,
        vp,
        &engine.scene.styles,
        &mut base_cache,
        None,
        None,
    )
    .unwrap();
    let base_a = base_cache.final_layout(a).unwrap();
    let base_b = base_cache.final_layout(b).unwrap();
    let ltr_a = engine.world_rect(a).unwrap();
    let ltr_b = engine.world_rect(b).unwrap();
    assert_eq!(ltr_a.x, base_a.location.x);
    assert_eq!(ltr_a.width, base_a.size.width);
    assert_eq!(ltr_b.x, base_b.location.x);
    assert_eq!(ltr_b.width, base_b.size.width);
    assert_eq!(ltr_a.x, 0.0);
    assert_eq!(ltr_b.x, 100.0);

    // Switch to RTL with asymmetric physical safe-area insets: physical left=24, right=8 must NOT flip.
    engine
        .set_safe_area(SafeAreaInsets {
            top: 0.0,
            right: 8.0,
            bottom: 0.0,
            left: 24.0,
        })
        .unwrap();
    engine.set_locale("ar-SA");
    assert_eq!(
        engine.layout_direction(),
        forma_layout::LayoutDirection::Rtl
    );
    engine.tick(&graph, root).unwrap();

    let rtl_root = engine.cache.final_layout(root).unwrap();
    assert_eq!(
        rtl_root.padding.left, 24.0,
        "physical left inset must stay 24dp under RTL"
    );
    assert_eq!(
        rtl_root.padding.right, 8.0,
        "physical right inset must stay 8dp under RTL"
    );
    let rtl_a = engine.world_rect(a).unwrap();
    let rtl_b = engine.world_rect(b).unwrap();
    assert!(
        rtl_a.x > rtl_b.x,
        "expected RTL sibling a ({}) to sit to the right of b ({})",
        rtl_a.x,
        rtl_b.x
    );
    assert!(
        (rtl_a.x + rtl_a.width - (400.0 - 8.0)).abs() <= 1e-3,
        "expected RTL sibling a right edge at 392dp, got {}",
        rtl_a.x + rtl_a.width
    );

    // Invalid DPR inputs are rejected without mutating existing scale_factor.
    assert!(engine.set_scale_factor(0.0).is_err());
    assert!(engine.set_scale_factor(-1.0).is_err());
    assert!(engine.set_scale_factor(f32::NAN).is_err());
    assert!(engine.set_scale_factor(f32::INFINITY).is_err());
    assert_eq!(engine.scale_factor(), 1.0);

    // Valid DPR 2.0 snaps odd fractional widths to the 0.5dp physical-pixel grid.
    engine.set_locale("en-US");
    engine.set_safe_area(SafeAreaInsets::zero()).unwrap();
    let c = engine.create_node();
    engine.insert_child(root, c, InsertPos::Append).unwrap();
    engine
        .set_style(
            a,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: Dimension::length(10.25),
                    height: Dimension::length(40.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            c,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: Dimension::length(10.0),
                    height: Dimension::length(40.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine.set_scale_factor(2.0).unwrap();
    assert_eq!(engine.scale_factor(), 2.0);
    engine.tick(&graph, root).unwrap();
    let snapped_a = engine.world_rect(a).unwrap();
    assert!(
        (snapped_a.width - 10.5).abs() <= 1e-3,
        "expected 10.25dp at DPR 2.0 to snap to 10.5dp, got {}",
        snapped_a.width
    );
}

#[test]
fn frame_engine_locale_sets_layout_direction_and_query_system_locale_is_valid() {
    let tag = query_system_locale();
    assert!(!tag.is_empty());
    assert!(tag.is_ascii());
    assert!(!tag.eq_ignore_ascii_case("C"));
    assert!(!tag.eq_ignore_ascii_case("POSIX"));
    assert!(!tag.contains('.'));
    assert!(!tag.contains('@'));

    // POSIX normalization parity with `forma-platform/src/common/locale.rs`.
    assert_eq!(
        normalize_posix_locale("zh_CN.UTF-8").as_deref(),
        Some("zh-CN")
    );
    assert_eq!(
        normalize_posix_locale("ar_SA.UTF-8").as_deref(),
        Some("ar-SA")
    );
    assert_eq!(normalize_posix_locale("C.UTF-8"), None);
    assert_eq!(normalize_posix_locale("POSIX.UTF-8"), None);
    assert_eq!(normalize_posix_locale("C@euro"), None);
    assert_eq!(normalize_posix_locale("POSIX"), None);
    assert_eq!(normalize_posix_locale(""), None);

    let mut engine = FrameEngine::new(viewport());
    engine.set_locale("ar-SA");
    assert_eq!(engine.locale(), "ar-SA");
    assert_eq!(
        engine.layout_direction(),
        forma_layout::LayoutDirection::Rtl
    );

    engine.set_locale("en-US");
    assert_eq!(engine.locale(), "en-US");
    assert_eq!(
        engine.layout_direction(),
        forma_layout::LayoutDirection::Ltr
    );

    engine.set_locale("   ");
    assert_eq!(engine.locale(), "en-US");
    assert_eq!(
        engine.layout_direction(),
        forma_layout::LayoutDirection::Ltr
    );
}

#[test]
fn apply_text_key_arrow_left_right_uses_visual_bidi_order() {
    let mut engine = FrameEngine::new(Size {
        width: 600.0,
        height: 120.0,
    });
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    let node = engine.create_node();
    engine.insert_child(root, node, InsertPos::Append).unwrap();
    engine.set_leaf_text(node, "ab مرحبا 👨‍👩‍👧‍👦 cd", 16.0, 400, None);
    engine
        .register_ax(node, Role::TextInput, "bidi-input")
        .unwrap();
    let mut s = Style::default();
    s.size.width = Dimension::length(560.0);
    s.size.height = Dimension::length(40.0);
    engine.set_style(node, s).unwrap();
    let _ = engine.tick_with_inputs(&graph, root, &[]).unwrap();

    // Pure RTL check: pressing ArrowRight from visual left edge (byte len) must decrease offset.
    let rtl = "مرحبا";
    engine.set_leaf_text(node, rtl, 16.0, 400, None);
    let _ = engine.tick_with_inputs(&graph, root, &[]).unwrap();
    engine.set_text_caret(node, rtl.len());
    assert!(engine.apply_text_key(node, Key::ArrowRight, false));
    assert!(
        engine.caret(node).unwrap() < rtl.len(),
        "ArrowRight on pure RTL must move visually right (decreasing byte offset), got {:?}",
        engine.caret(node)
    );
    assert!(engine.apply_text_key(node, Key::ArrowLeft, false));
    assert_eq!(engine.caret(node), Some(rtl.len()));

    // Mixed BiDi + ZWJ check: stepping right from 0 must visit every visual stop without looping.
    let mixed = "ab مرحبا 👨‍👩‍👧‍👦 cd";
    engine.set_leaf_text(node, mixed, 16.0, 400, None);
    let _ = engine.tick_with_inputs(&graph, root, &[]).unwrap();
    engine.set_text_caret(node, 0);
    let mut seen = vec![0usize];
    for _ in 0..40 {
        let before = engine.caret(node).unwrap();
        assert!(engine.apply_text_key(node, Key::ArrowRight, false));
        let after = engine.caret(node).unwrap();
        if after == before {
            break;
        }
        seen.push(after);
    }
    assert_eq!(
        seen.last().copied(),
        Some(mixed.len()),
        "repeated ArrowRight must reach visual end without oscillating: {seen:?}"
    );
    // Walk back left all the way to byte 0.
    for _ in 0..40 {
        let before = engine.caret(node).unwrap();
        assert!(engine.apply_text_key(node, Key::ArrowLeft, false));
        let after = engine.caret(node).unwrap();
        if after == before {
            break;
        }
    }
    assert_eq!(engine.caret(node), Some(0));
}

#[test]
fn style_table_no_full_clone() {
    let mut engine = FrameEngine::new(Size {
        width: 300.0,
        height: 400.0,
    });
    engine
        .set_safe_area(SafeAreaInsets {
            top: 24.0,
            right: 8.0,
            bottom: 16.0,
            left: 12.0,
        })
        .unwrap();
    let root = engine.create_node();
    engine
        .set_style(
            root,
            forma_layout::Style {
                display: forma_layout::Display::Flex,
                flex_direction: forma_layout::FlexDirection::Column,
                size: Size {
                    width: Dimension::length(300.0),
                    height: Dimension::length(400.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    let mut children = Vec::new();
    for i in 0..8 {
        let child = engine.create_node();
        engine.insert_child(root, child, InsertPos::Append).unwrap();
        engine
            .set_style(
                child,
                forma_layout::Style {
                    size: Size {
                        width: Dimension::length(120.0),
                        height: Dimension::length(24.0),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
        if i == 0 {
            engine.set_leaf_text(child, "clamped content", 16.0, 400, None);
            engine.set_content_clamp_ch(child, Some(6));
        }
        children.push(child);
    }
    let graph = ReactiveGraph::new();
    engine.tick(&graph, root).unwrap();

    // Verify both root inset and content clamp still take effect.
    let root_layout = engine.cache.final_layout(root).unwrap();
    assert_eq!(root_layout.padding.top, 24.0);
    assert_eq!(root_layout.padding.bottom, 16.0);
    let clamped_layout = engine.cache.final_layout(children[0]).unwrap();
    assert!(
        clamped_layout.size.width <= 6.0 * 16.0 * CH_WIDTH_EM + 1.0,
        "clamped child width should honor content_clamp_ch, got {}",
        clamped_layout.size.width
    );
    assert_eq!(
        engine.style_table_clones, 0,
        "run_layout_phase must not clone the full StyleTable when root inset or content clamps are active"
    );
}

#[test]
fn text_resettle_partial_invalidation() {
    let mut engine = FrameEngine::new(Size {
        width: 240.0,
        height: 400.0,
    });
    let root = engine.create_node();
    engine
        .set_style(
            root,
            forma_layout::Style {
                display: forma_layout::Display::Flex,
                flex_direction: forma_layout::FlexDirection::Column,
                size: Size {
                    width: Dimension::length(240.0),
                    height: Dimension::auto(),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();

    let sibling = engine.create_node();
    let sibling_leaf = engine.create_node();
    engine
        .insert_child(root, sibling, InsertPos::Append)
        .unwrap();
    engine
        .insert_child(sibling, sibling_leaf, InsertPos::Append)
        .unwrap();
    engine
        .set_style(
            sibling,
            forma_layout::Style {
                display: forma_layout::Display::Flex,
                size: Size {
                    width: Dimension::length(240.0),
                    height: Dimension::length(40.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine
        .set_style(
            sibling_leaf,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(80.0),
                    height: Dimension::length(20.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();

    let wrap_row = engine.create_node();
    engine
        .insert_child(root, wrap_row, InsertPos::Append)
        .unwrap();
    engine
        .set_style(
            wrap_row,
            forma_layout::Style {
                display: forma_layout::Display::Flex,
                flex_direction: forma_layout::FlexDirection::Row,
                size: Size {
                    width: Dimension::length(240.0),
                    height: Dimension::auto(),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();

    let spacer = engine.create_node();
    engine
        .insert_child(wrap_row, spacer, InsertPos::Append)
        .unwrap();
    engine
        .set_style(
            spacer,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(160.0),
                    height: Dimension::length(20.0),
                },
                flex_shrink: 0.0,
                ..forma_layout::Style::default()
            },
        )
        .unwrap();

    let text_leaf = engine.create_node();
    engine
        .insert_child(wrap_row, text_leaf, InsertPos::Append)
        .unwrap();
    engine
        .set_style(
            text_leaf,
            forma_layout::Style {
                flex_shrink: 1.0,
                padding: forma_layout::Rect {
                    top: forma_layout::LengthPercentage::length(8.0),
                    bottom: forma_layout::LengthPercentage::length(8.0),
                    left: forma_layout::LengthPercentage::length(0.0),
                    right: forma_layout::LengthPercentage::length(0.0),
                },
                min_size: Size {
                    width: Dimension::length(0.0),
                    height: Dimension::auto(),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    engine.set_leaf_text(
        text_leaf,
        "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron",
        16.0,
        400,
        None,
    );

    let graph = ReactiveGraph::new();
    let report = engine.tick(&graph, root).unwrap();
    assert!(
        report.layout_passes > 1,
        "expected wrapping text leaf to trigger a text resettle pass, got {} pass(es)",
        report.layout_passes
    );
    assert!(
        engine.last_resettle_retained_nodes.contains(&sibling),
        "sibling container must stay cached during text resettle, retained={:?}",
        engine.last_resettle_retained_nodes
    );
    assert!(
        engine.last_resettle_retained_nodes.contains(&sibling_leaf),
        "sibling leaf must stay cached during text resettle, retained={:?}",
        engine.last_resettle_retained_nodes
    );
    assert!(
        !engine.last_resettle_retained_nodes.contains(&text_leaf),
        "changed text leaf must be invalidated during text resettle"
    );
    assert!(
        !engine.last_resettle_retained_nodes.contains(&wrap_row),
        "changed text leaf parent must be invalidated during text resettle"
    );
    assert!(
        !engine.last_resettle_retained_nodes.contains(&root),
        "root ancestor must be invalidated during text resettle"
    );
    assert!(engine.cache.final_layout(sibling).is_some());
    assert!(engine.cache.final_layout(sibling_leaf).is_some());
}

#[test]
fn glyph_cache_invalidates_on_bidi_and_locale() {
    let mut engine = FrameEngine::new(viewport());
    engine.set_locale("zh-CN");
    let graph = ReactiveGraph::new();
    let root = engine.create_node();
    engine
        .set_style(
            root,
            Style {
                display: forma_layout::Display::Flex,
                flex_direction: forma_layout::FlexDirection::Column,
                size: Size {
                    width: Dimension::length(240.0),
                    height: Dimension::auto(),
                },
                ..Style::default()
            },
        )
        .unwrap();
    let node = engine.create_node();
    engine.insert_child(root, node, InsertPos::Append).unwrap();
    engine.set_leaf_text(node, "中 Hello مرحبا", 16.0, 400, None);
    engine.set_leaf_text_bidi(
        node,
        forma_layout::LeafTextDirection::Ltr,
        Some(String::from("zh-CN")),
    );

    engine.tick(&graph, root).unwrap();
    let (h1, m1) = engine.glyph_outline_stats();
    assert_eq!((h1, m1), (0, 1));

    // Identical bidi + locale hits the glyph cache.
    engine.scene.mark_geometry_dirty();
    engine.tick(&graph, root).unwrap();
    let (h2, m2) = engine.glyph_outline_stats();
    assert_eq!((h2 - h1, m2 - m1), (1, 0), "unchanged bidi/locale must hit");

    // Switching LTR -> RTL invalidates the cache.
    assert!(engine.set_leaf_text_bidi(
        node,
        forma_layout::LeafTextDirection::Rtl,
        Some(String::from("zh-CN")),
    ));
    engine.tick(&graph, root).unwrap();
    let (h3, m3) = engine.glyph_outline_stats();
    assert_eq!(
        (h3 - h2, m3 - m2),
        (0, 1),
        "direction LTR->RTL must invalidate glyph cache"
    );

    // Switching RTL -> LTR invalidates again.
    assert!(engine.set_leaf_text_bidi(
        node,
        forma_layout::LeafTextDirection::Ltr,
        Some(String::from("zh-CN")),
    ));
    engine.tick(&graph, root).unwrap();
    let (h4, m4) = engine.glyph_outline_stats();
    assert_eq!(
        (h4 - h3, m4 - m3),
        (0, 1),
        "direction RTL->LTR must invalidate glyph cache"
    );

    // Switching leaf locale zh-CN -> ja-JP invalidates the cache.
    assert!(engine.set_leaf_text_bidi(
        node,
        forma_layout::LeafTextDirection::Ltr,
        Some(String::from("ja-JP")),
    ));
    engine.tick(&graph, root).unwrap();
    let (h5, m5) = engine.glyph_outline_stats();
    assert_eq!(
        (h5 - h4, m5 - m4),
        (0, 1),
        "locale zh-CN->ja-JP must invalidate glyph cache"
    );

    // Unnormalized equivalent locale ("ja_jp") normalizes to "ja-JP" and hits.
    assert!(engine.set_leaf_text_bidi(
        node,
        forma_layout::LeafTextDirection::Ltr,
        Some(String::from("ja_jp")),
    ));
    engine.tick(&graph, root).unwrap();
    let (h6, m6) = engine.glyph_outline_stats();
    assert_eq!(
        (h6 - h5, m6 - m5),
        (1, 0),
        "equivalent locale tag must normalize and hit glyph cache"
    );

    // Clearing leaf locale falls back to engine locale ("zh-CN"), invalidating "ja-JP".
    assert!(engine.set_leaf_text_bidi(node, forma_layout::LeafTextDirection::Ltr, None));
    engine.tick(&graph, root).unwrap();
    let (h7, m7) = engine.glyph_outline_stats();
    assert_eq!(
        (h7 - h6, m7 - m6),
        (0, 1),
        "falling back to engine locale zh-CN must invalidate ja-JP"
    );

    // Changing engine locale while leaf.locale is None invalidates the cache and updates TextSpec.locale.
    engine.set_locale("ja-JP");
    engine.tick(&graph, root).unwrap();
    let (h8, m8) = engine.glyph_outline_stats();
    assert_eq!(
        (h8 - h7, m8 - m7),
        (0, 1),
        "engine locale change must invalidate inherited glyph cache"
    );
    assert_eq!(
        engine
            .editor
            .glyph_keys
            .get(node)
            .map(|k| k.locale.as_str()),
        Some("ja-JP")
    );

    // Unnormalizable leaf.locale ("C") resolves identically to engine locale for both TextSpec and GlyphCacheKey.
    engine.set_locale("zh-CN");
    engine.set_leaf_text_bidi(
        node,
        forma_layout::LeafTextDirection::Ltr,
        Some(String::from("zh-CN")),
    );
    engine.tick(&graph, root).unwrap();
    let (h9, m9) = engine.glyph_outline_stats();
    assert_eq!((h9 - h8, m9 - m8), (0, 1));
    assert_eq!(
        engine
            .editor
            .glyph_keys
            .get(node)
            .map(|k| k.locale.as_str()),
        Some("zh-CN")
    );
    let leaf = engine.scene.leaf_texts.get(node).unwrap();
    assert_eq!(
        crate::bridge::text_spec_at_scale(leaf, 1.0, &engine.locale())
            .locale
            .as_deref(),
        Some("zh-CN")
    );
    engine.set_leaf_text_bidi(
        node,
        forma_layout::LeafTextDirection::Ltr,
        Some(String::from("C")),
    );
    engine.tick(&graph, root).unwrap();
    let (h10, m10) = engine.glyph_outline_stats();
    assert_eq!(
        (h10 - h9, m10 - m9),
        (1, 0),
        "Some(\"C\") falls back to engine locale zh-CN identically in TextSpec and GlyphCacheKey"
    );
    let leaf_c = engine.scene.leaf_texts.get(node).unwrap();
    assert_eq!(
        crate::bridge::text_spec_at_scale(leaf_c, 1.0, &engine.locale())
            .locale
            .as_deref(),
        Some("zh-CN")
    );
}
