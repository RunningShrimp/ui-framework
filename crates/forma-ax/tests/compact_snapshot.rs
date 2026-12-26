//! Integration tests for `@eN` compact snapshot projection evicted to `forma-ax`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_ax::compact::{render_compact_from, render_diff};
use forma_kernel::{ActionIntent, AxStates, InsertPos, NodeId, ReactiveGraph, Role};
use forma_layout::{Dimension, Size, Style};
use forma_runtime::FrameEngine;

fn three_button_tree(engine: &mut FrameEngine) -> (NodeId, [NodeId; 3]) {
    let root = engine.create_node();
    let mut buttons = [root; 3];
    for (idx, slot) in buttons.iter_mut().enumerate() {
        let btn = engine.create_node();
        engine.insert_child(root, btn, InsertPos::Append).unwrap();
        engine
            .set_style(
                btn,
                Style {
                    size: Size {
                        width: Dimension::length(50.0),
                        height: Dimension::length(30.0),
                    },
                    ..Style::default()
                },
            )
            .unwrap();
        engine
            .register_ax(btn, Role::Button, format!("按钮{}", idx + 1))
            .unwrap();
        *slot = btn;
    }
    (root, buttons)
}

#[test]
fn compact_snapshot_publishes_containers_rects_selection_and_intents() {
    let mut engine = FrameEngine::new(Size {
        width: 160.0,
        height: 120.0,
    });
    let (root, buttons) = three_button_tree(&mut engine);
    engine.register_ax(root, Role::List, "按钮列表").unwrap();
    engine
        .set_ax_states(buttons[1], AxStates::SELECTED)
        .unwrap();
    engine
        .set_action_intent(buttons[0], Some(ActionIntent::Destructive))
        .unwrap();
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    let report = engine.tick(&graph, root).unwrap();
    assert!(report.compact_rendered.is_empty());

    let snapshot = render_compact_from(engine.tree(), engine.ax(), None, |n| engine.hit_rect(n));
    assert_eq!(snapshot.selected, 4);
    assert_eq!(snapshot.nodes[0].hit_rect, None);
    assert!(!snapshot.nodes[0].focusable);
    let rendered = snapshot.render();
    assert!(
        rendered.contains(
            "\"@e1\": { role: listbox, name: \"按钮列表\", count: 3, selected: \"@e3\" }"
        ),
        "{rendered}"
    );
    assert!(rendered.contains("intent: destructive"), "{rendered}");
    assert!(
        rendered.contains("hit_rect: [100, 0, 50, 30]"),
        "{rendered}"
    );

    let scoped = render_compact_from(engine.tree(), engine.ax(), Some(root), |_| None).render();
    assert!(
        scoped.starts_with("nodes: # 仅输出交互与语义锚点(共 4/4 节点;root=\"@e1\")"),
        "{scoped}"
    );
    assert!(scoped.contains("count: 3, selected: \"@e3\""), "{scoped}");
}

#[test]
fn compact_diff_tracks_layout_shift() {
    let mut engine = FrameEngine::new(Size {
        width: 160.0,
        height: 120.0,
    });
    let (root, _buttons) = three_button_tree(&mut engine);
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();

    let before = render_compact_from(engine.tree(), engine.ax(), None, |n| engine.hit_rect(n));
    let spacer = engine.create_node();
    engine.insert_child(root, spacer, InsertPos::At(0)).unwrap();
    engine
        .set_style(
            spacer,
            Style {
                size: Size {
                    width: Dimension::length(10.0),
                    height: Dimension::length(30.0),
                },
                ..Style::default()
            },
        )
        .unwrap();
    engine.tick(&graph, root).unwrap();
    let after = render_compact_from(engine.tree(), engine.ax(), None, |n| engine.hit_rect(n));
    let diff = render_diff(&before, &after).render();
    assert!(
        diff.contains(
            "~ \"@e3\": { role: button, name: \"按钮3\", hit_rect: [110, 0, 50, 30], focusable: true }"
        ),
        "{diff}"
    );
}
