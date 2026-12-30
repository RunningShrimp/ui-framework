#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use forma_kernel::{
    ActionIntent, AxStates, EventPhase, EventType, FormaError, InsertPos, NodeId, PixelBuffer,
    ReactiveGraph, Role,
};
use forma_render::CpuBackend;
use forma_runtime::{FrameEngine, HitlLedger, PayloadValue};

use super::UI_STATE_BOUNDARY;
use super::capture::{CAPTURE_SUMMARY_MAX_ITEMS, CaptureRequest, CapturedPixels, capture_pixels};
use super::node_for_eid;
use super::query::escalate_to_human;
#[cfg(target_os = "linux")]
use super::query::parse_rss_bytes;
use super::snapshot_of;
use crate::server::AxServer;
use crate::{
    AgentActionDispatcher, AgentActionSpec, AxContext, TOOL_CAPTURE_FRAME, TOOL_DISPATCH_INPUT,
    TOOL_INSPECT_NODE, TOOL_INSPECT_TREE, TOOL_PATCH_NODES, TOOL_QUERY_TELEMETRY,
};

fn viewport() -> forma_layout::Size<f32> {
    forma_layout::Size {
        width: 200.0,
        height: 200.0,
    }
}

fn sample_tree(engine: &mut FrameEngine) -> (NodeId, NodeId) {
    let root = engine.create_node();
    let a = engine.create_node();
    let b = engine.create_node();
    engine.insert_child(root, a, InsertPos::Append).unwrap();
    engine.insert_child(root, b, InsertPos::Append).unwrap();
    for (id, w, h) in [(root, 100.0, 100.0), (a, 50.0, 50.0), (b, 50.0, 50.0)] {
        let _ = engine.set_style(
            id,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(w),
                    height: forma_layout::Dimension::length(h),
                },
                ..forma_layout::Style::default()
            },
        );
    }
    (root, b)
}

fn map(pairs: &[(&str, PayloadValue)]) -> PayloadValue {
    PayloadValue::Map(
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.clone()))
            .collect(),
    )
}

struct NullActions;

impl AgentActionDispatcher for NullActions {
    fn describe(&self, _: &str) -> Option<AgentActionSpec> {
        None
    }

    fn invoke(&mut self, _: &str, _: &PayloadValue) -> Result<PayloadValue, FormaError> {
        Ok(PayloadValue::Null)
    }
}

#[test]
fn patch_nodes_applies_text_and_state_in_one_call() {
    let mut engine = FrameEngine::new(viewport());
    let (root, b) = sample_tree(&mut engine);
    engine.register_ax(b, Role::Checkbox, "接收通知").unwrap();
    let eid = snapshot_of(&engine)
        .nodes
        .iter()
        .find(|e| e.node == b)
        .map(|e| e.eid)
        .unwrap();
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    let mut hitl = HitlLedger::new();
    let mut actions = NullActions;
    let mut server = AxServer::new();
    let mut ctx = AxContext {
        graph: &graph,
        engine: &mut engine,
        root,
        hitl: &mut hitl,
        actions: &mut actions,
    };
    let item = |pairs: &[(&str, PayloadValue)]| map(pairs);
    let payload = map(&[(
        "patches",
        PayloadValue::List(vec![
            item(&[
                ("target", PayloadValue::Str(format!("@e{eid}"))),
                ("text", PayloadValue::Str("已勾选".into())),
            ]),
            item(&[
                ("target", PayloadValue::Str(format!("@e{eid}"))),
                ("state", PayloadValue::Str("checked".into())),
            ]),
        ]),
    )]);
    let out = server.call(&mut ctx, TOOL_PATCH_NODES, &payload).unwrap();
    assert!(matches!(out, PayloadValue::Map(_)));
    let leaf = ctx.engine.leaf_text(b).unwrap();
    assert_eq!(leaf.content, "已勾选");
    assert_eq!(ctx.engine.ax().states(b).unwrap(), AxStates::CHECKED);
}

#[test]
fn patch_nodes_sets_and_clears_selection_and_expansion_bits() {
    let mut engine = FrameEngine::new(viewport());
    let (root, b) = sample_tree(&mut engine);
    engine.register_ax(b, Role::Tab, "第一项").unwrap();
    let eid = snapshot_of(&engine)
        .nodes
        .iter()
        .find(|e| e.node == b)
        .map(|e| e.eid)
        .unwrap();
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    let mut hitl = HitlLedger::new();
    let mut actions = NullActions;
    let mut server = AxServer::new();
    let mut ctx = AxContext {
        graph: &graph,
        engine: &mut engine,
        root,
        hitl: &mut hitl,
        actions: &mut actions,
    };
    let state_patch = |state: &str| {
        map(&[(
            "patches",
            PayloadValue::List(vec![map(&[
                ("target", PayloadValue::Str(format!("@e{eid}"))),
                ("state", PayloadValue::Str(state.into())),
            ])]),
        )])
    };
    server
        .call(&mut ctx, TOOL_PATCH_NODES, &state_patch("selected"))
        .unwrap();
    server
        .call(&mut ctx, TOOL_PATCH_NODES, &state_patch("expanded"))
        .unwrap();
    let states = ctx.engine.ax().states(b).unwrap();
    assert!(states.intersects(AxStates::SELECTED));
    assert!(states.intersects(AxStates::EXPANDED));
    server
        .call(&mut ctx, TOOL_PATCH_NODES, &state_patch("unselected"))
        .unwrap();
    server
        .call(&mut ctx, TOOL_PATCH_NODES, &state_patch("collapsed"))
        .unwrap();
    assert!(ctx.engine.ax().states(b).unwrap().is_empty());
}

#[test]
fn patch_nodes_rejects_whole_batch_when_any_item_invalid() {
    let mut engine = FrameEngine::new(viewport());
    let (root, b) = sample_tree(&mut engine);
    engine.register_ax(b, Role::Checkbox, "接收通知").unwrap();
    let eid = snapshot_of(&engine)
        .nodes
        .iter()
        .find(|e| e.node == b)
        .map(|e| e.eid)
        .unwrap();
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    let mut hitl = HitlLedger::new();
    let mut actions = NullActions;
    let mut server = AxServer::new();
    let mut ctx = AxContext {
        graph: &graph,
        engine: &mut engine,
        root,
        hitl: &mut hitl,
        actions: &mut actions,
    };
    let item = |pairs: &[(&str, PayloadValue)]| map(pairs);
    let payload = map(&[(
        "patches",
        PayloadValue::List(vec![
            item(&[
                ("target", PayloadValue::Str(format!("@e{eid}"))),
                ("text", PayloadValue::Str("不应生效".into())),
            ]),
            item(&[
                ("target", PayloadValue::Str("@e9999".into())),
                ("state", PayloadValue::Str("checked".into())),
            ]),
        ]),
    )]);
    assert!(server.call(&mut ctx, TOOL_PATCH_NODES, &payload).is_err());
    assert!(
        ctx.engine.leaf_texts().get(b).is_none(),
        "整批拒绝,首条不得半生效"
    );
    assert!(ctx.engine.ax().states(b).unwrap().is_empty());
}

// AX-M11 §4:@eN 反查与帧末发布共用同一投影(矩形改变截断点时编号空间一致)。
#[test]
fn eid_lookup_shares_frame_projection() {
    let mut engine = FrameEngine::new(viewport());
    let (root, b) = sample_tree(&mut engine);
    engine.register_ax(b, Role::Button, "OK").unwrap();
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    let report = engine.tick(&graph, root).unwrap();
    let mut hitl = HitlLedger::new();
    let mut actions = NullActions;
    let mut server = AxServer::new();
    let snapshot = snapshot_of(&engine);
    assert!(
        report.compact_rendered.is_empty(),
        "常规 tick 惰性跳过 YAML 序列化"
    );
    assert_eq!(
        snapshot.render(),
        snapshot_of(&engine).render(),
        "MCP 投影与按需渲染同源"
    );
    let mut ctx = AxContext {
        graph: &graph,
        engine: &mut engine,
        root,
        hitl: &mut hitl,
        actions: &mut actions,
    };
    assert_eq!(snapshot.nodes.len(), 1, "仅交互锚点入快照");
    for entry in &snapshot.nodes {
        assert_eq!(node_for_eid(ctx.engine, entry.eid), Ok(entry.node));
        assert_eq!(entry.hit_rect, Some([50, 0, 50, 50]));
    }
    assert!(node_for_eid(ctx.engine, snapshot.selected + 1).is_err());
    let _ = server.call(&mut ctx, TOOL_INSPECT_TREE, &map(&[]));
}

#[test]
fn inspect_tree_wraps_compact_output_in_untrusted_text() {
    let mut engine = FrameEngine::new(viewport());
    let (root, _b) = sample_tree(&mut engine);
    engine.register_ax(root, Role::Button, "OK").unwrap();
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    let mut hitl = HitlLedger::new();
    let mut actions = NullActions;
    let mut server = AxServer::new();
    let mut ctx = AxContext {
        graph: &graph,
        engine: &mut engine,
        root,
        hitl: &mut hitl,
        actions: &mut actions,
    };
    let out = server.call(&mut ctx, TOOL_INSPECT_TREE, &map(&[])).unwrap();
    let PayloadValue::Map(m) = out else {
        panic!("object expected");
    };
    let text = match m.get("untrusted_text") {
        Some(PayloadValue::Str(s)) => s.clone(),
        other => panic!("untrusted_text missing: {other:?}"),
    };
    assert!(text.contains("@e1"), "compact anchors: {text}");
    assert!(text.contains("OK"), "accessible name: {text}");
    assert!(matches!(
        m.get("boundary"),
        Some(PayloadValue::Str(b)) if b == UI_STATE_BOUNDARY
    ));
}

// AX-M12:语义容器进快照后 @eN 可解析到容器本身(供 `root="@eN"` 下钻),几何走 inspect_node 的 bounds。
#[test]
fn inspect_tree_includes_semantic_containers() {
    let mut engine = FrameEngine::new(viewport());
    let (root, b) = sample_tree(&mut engine);
    engine.register_ax(root, Role::List, "卡片列表").unwrap();
    engine.register_ax(b, Role::ListItem, "卡片 B").unwrap();
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let mut hitl = HitlLedger::new();
    let mut actions = NullActions;
    let mut server = AxServer::new();
    let mut ctx = AxContext {
        graph: &graph,
        engine: &mut engine,
        root,
        hitl: &mut hitl,
        actions: &mut actions,
    };
    let out = server.call(&mut ctx, TOOL_INSPECT_TREE, &map(&[])).unwrap();
    let PayloadValue::Map(tree) = out else {
        panic!("object expected");
    };
    match tree.get("untrusted_text") {
        Some(PayloadValue::Str(text)) => {
            // AX-M13 起列表容器另带语义子项数;AX-M20a 角色串对齐 §7.3 样例(listbox/option)。
            assert!(
                text.contains("\"@e1\": { role: listbox, name: \"卡片列表\", count: 1 }"),
                "{text}"
            );
            assert!(
                text.contains("\"@e2\": { role: option, name: \"卡片 B\" }"),
                "{text}"
            );
            assert!(text.contains("共 2/2 节点"), "{text}");
        }
        other => panic!("untrusted_text missing: {other:?}"),
    }
    assert_eq!(node_for_eid(ctx.engine, 1), Ok(root));
    assert_eq!(node_for_eid(ctx.engine, 2), Ok(b));
    assert!(node_for_eid(ctx.engine, 3).is_err(), "未注册节点不是锚点");
    let out = server
        .call(
            &mut ctx,
            TOOL_INSPECT_NODE,
            &map(&[("target", PayloadValue::Str("@e1".into()))]),
        )
        .unwrap();
    let PayloadValue::Map(node) = out else {
        panic!("object expected");
    };
    let Some(PayloadValue::Map(bounds)) = node.get("bounds") else {
        panic!("bounds missing: {node:?}");
    };
    assert!(matches!(bounds.get("width"), Some(PayloadValue::Num(w)) if *w == 100.0));
    assert!(matches!(bounds.get("height"), Some(PayloadValue::Num(h)) if *h == 100.0));
}

#[test]
fn escalate_to_human_returns_pending_brief() {
    let out = escalate_to_human(&map(&[
        ("question", PayloadValue::Str("继续吗?".into())),
        (
            "options",
            PayloadValue::List(vec![
                PayloadValue::Str("继续".into()),
                PayloadValue::Str("取消".into()),
            ]),
        ),
    ]))
    .unwrap();
    let PayloadValue::Map(m) = out else {
        panic!("object expected");
    };
    assert!(matches!(
        m.get("status"),
        Some(PayloadValue::Str(s)) if s == "pending_human"
    ));
    assert!(matches!(
        m.get("options"),
        Some(PayloadValue::List(items)) if items.len() == 2
    ));
}

#[test]
#[cfg(target_os = "linux")]
fn parse_rss_bytes_reads_rollup_format() {
    let text = "Rss:  18920 kB\nPss:  12000 kB\n";
    assert_eq!(parse_rss_bytes(text), Some(18920 * 1024));
    assert_eq!(parse_rss_bytes("no rss line"), None);
    assert_eq!(parse_rss_bytes("Rss: abc kB"), None);
    // 真实文件可读且能解析(Linux 冒烟;数值不再做跨读断言)。
    if let Ok(text) = std::fs::read_to_string("/proc/self/smaps_rollup") {
        assert!(parse_rss_bytes(&text).is_some());
    }
}

#[test]
fn capture_pixels_paint_recorded_color() {
    let mut engine = FrameEngine::new(viewport());
    // 引擎默认 NullBackend 无光栅面:像素断言需显式装入 CPU 后端。
    engine.set_backend(Box::new(CpuBackend::new(200, 200)));
    let (root, _b) = sample_tree(&mut engine);
    engine.set_color(root, [255, 0, 0, 255]);
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let buffer = engine.capture_rgba().unwrap();
    assert_eq!((buffer.width, buffer.height), (200, 200));
    // 根节点 100x100 红块覆盖 (0..100,0..100):中心像素必须是纯红不透明。
    let idx = (50 * 200 + 50) as usize * 4;
    assert_eq!(&buffer.rgba[idx..idx + 4], &[255, 0, 0, 255]);
    // 视口右下角未被任何节点覆盖:Pixmap 初始为零(全透明)。
    let corner = (199 * 200 + 199) as usize * 4;
    assert_eq!(buffer.rgba[corner + 3], 0);
}

// ---- AX-M14:capture_frame 的 region 裁剪、overlay 诊断层与摘要 ----

fn sized(id: NodeId, w: f32, h: f32) -> (NodeId, forma_layout::Style) {
    (
        id,
        forma_layout::Style {
            size: forma_layout::Size {
                width: forma_layout::Dimension::length(w),
                height: forma_layout::Dimension::length(h),
            },
            ..forma_layout::Style::default()
        },
    )
}

/// 带一个文本叶子的夹具:`(engine, root, leaf)`;根为白底并注册为按钮锚点,
/// 叶子 `80×20` 位于 `(0,0)`、文字色 `text_color`。
fn text_tree(text_color: [u8; 4], font_size: f32) -> (FrameEngine, NodeId, NodeId) {
    let mut engine = FrameEngine::new(viewport());
    let root = engine.create_node();
    let leaf = engine.create_node();
    engine.insert_child(root, leaf, InsertPos::Append).unwrap();
    for (id, style) in [sized(root, 100.0, 40.0), sized(leaf, 80.0, 20.0)] {
        let _ = engine.set_style(id, style);
    }
    engine.set_color(root, [255, 255, 255, 255]);
    engine.set_color(leaf, text_color);
    engine.register_ax(root, Role::Button, "面板").unwrap();
    engine.set_leaf_text(leaf, "警告标签", font_size, 400, Some(font_size * 1.5));
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    (engine, root, leaf)
}

fn call_capture(
    server: &mut AxServer,
    engine: &mut FrameEngine,
    graph: &ReactiveGraph,
    root: NodeId,
    pairs: &[(&str, PayloadValue)],
) -> Result<PayloadValue, FormaError> {
    let mut hitl = HitlLedger::new();
    let mut actions = NullActions;
    let mut ctx = AxContext {
        graph,
        engine,
        root,
        hitl: &mut hitl,
        actions: &mut actions,
    };
    server.call(&mut ctx, TOOL_CAPTURE_FRAME, &map(pairs))
}

/// 直接取叠加后的像素(不经 PNG 编码),供像素断言。
fn capture_buffer(
    engine: &mut FrameEngine,
    graph: &ReactiveGraph,
    root: NodeId,
    pairs: &[(&str, PayloadValue)],
) -> CapturedPixels {
    let payload = map(pairs);
    let PayloadValue::Map(request) = &payload else {
        panic!("object expected");
    };
    let request = CaptureRequest::parse(request).unwrap();
    let mut hitl = HitlLedger::new();
    let mut actions = NullActions;
    let ctx = AxContext {
        graph,
        engine,
        root,
        hitl: &mut hitl,
        actions: &mut actions,
    };
    capture_pixels(ctx.engine, ctx.root, &request).unwrap()
}

fn px(buffer: &PixelBuffer, x: i32, y: i32) -> [u8; 4] {
    let index = (y as usize * buffer.width as usize + x as usize) * 4;
    buffer.rgba[index..index + 4].try_into().unwrap()
}

fn num(map: &BTreeMap<String, PayloadValue>, key: &str) -> f64 {
    match map.get(key) {
        Some(PayloadValue::Num(n)) => *n,
        other => panic!("`{key}` should be a number, got {other:?}"),
    }
}

fn str<'a>(map: &'a BTreeMap<String, PayloadValue>, key: &str) -> &'a str {
    match map.get(key) {
        Some(PayloadValue::Str(s)) => s,
        other => panic!("`{key}` should be a string, got {other:?}"),
    }
}

#[test]
fn capture_frame_region_crops_with_padding() {
    let mut engine = FrameEngine::new(viewport());
    let (root, b) = sample_tree(&mut engine);
    let a = engine.tree().children(root).unwrap()[0];
    engine.register_ax(root, Role::Button, "OK").unwrap();
    engine.register_ax(a, Role::Button, "A").unwrap();
    engine.register_ax(b, Role::Button, "B").unwrap();
    engine.set_color(b, [0, 0, 255, 255]);
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    // b 位于 [50,0,50,50]:四周外扩 8 得 [42,-8,66,66],上边被视口夹住。
    let pixels = capture_buffer(
        &mut engine,
        &graph,
        root,
        &[("region", PayloadValue::Str("@e3".into()))],
    );
    assert_eq!((pixels.buffer.width, pixels.buffer.height), (66, 58));
    assert_eq!(pixels.buffer.rgba.len(), 66 * 58 * 4);
    // 裁剪区原点是视口 (42,0):a 与 b 的交界(b 左缘 x=50)落在裁剪坐标 x=8,
    // 左侧仍是未上色的 a;右下角 (107,57) 已出 b。
    assert_eq!(px(&pixels.buffer, 0, 0), [0, 0, 0, 0]);
    assert_eq!(px(&pixels.buffer, 8, 0), [0, 0, 255, 255]);
    assert_eq!(px(&pixels.buffer, 65, 57)[3], 0);
    let mut server = AxServer::new();
    let PayloadValue::Map(out) = call_capture(
        &mut server,
        &mut engine,
        &graph,
        root,
        &[("region", PayloadValue::Str("@e3".into()))],
    )
    .unwrap() else {
        panic!("object expected");
    };
    assert_eq!(str(&out, "region"), "@e3");
    assert_eq!(num(&out, "width"), 66.0);
    assert_eq!(num(&out, "height"), 58.0);
    // 根节点贴视口左上:外扩后被视口夹住,取 [0,0,108,108]。
    let pixels = capture_buffer(
        &mut engine,
        &graph,
        root,
        &[("region", PayloadValue::Str("@e1".into()))],
    );
    assert_eq!((pixels.buffer.width, pixels.buffer.height), (108, 108));
    // 四周都不贴边时外扩不被裁:根放大到 140 并加 20 内边距后 a 位于 [20,20,50,50]。
    let _ = engine.set_style(
        root,
        forma_layout::Style {
            padding: forma_layout::Rect {
                left: forma_layout::LengthPercentage::length(20.0),
                right: forma_layout::LengthPercentage::length(20.0),
                top: forma_layout::LengthPercentage::length(20.0),
                bottom: forma_layout::LengthPercentage::length(20.0),
            },
            ..sized(root, 140.0, 140.0).1
        },
    );
    engine.invalidate_layout();
    engine.tick(&graph, root).unwrap();
    let pixels = capture_buffer(
        &mut engine,
        &graph,
        root,
        &[("region", PayloadValue::Str("@e2".into()))],
    );
    // 50×50 四周各外扩 8:50 + 16 = 66,四个方向都没被视口夹住。
    assert_eq!((pixels.buffer.width, pixels.buffer.height), (66, 66));
    assert_eq!(
        num(
            &match call_capture(
                &mut server,
                &mut engine,
                &graph,
                root,
                &[("region", PayloadValue::Str("@e2".into()))],
            )
            .unwrap()
            {
                PayloadValue::Map(out) => out,
                other => panic!("object expected, got {other:?}"),
            },
            "width"
        ),
        66.0
    );
}

#[test]
fn capture_frame_overlay_hit_rects_paints_red_outline() {
    let mut engine = FrameEngine::new(viewport());
    let (root, _b) = sample_tree(&mut engine);
    engine.register_ax(root, Role::Button, "OK").unwrap();
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let plain = capture_buffer(&mut engine, &graph, root, &[]);
    let marked = capture_buffer(
        &mut engine,
        &graph,
        root,
        &[("overlay", PayloadValue::Str("hit_rects".into()))],
    );
    // 命中盒 [0,0,100,100] 的四角与边为红色;盒内像素不变。
    for (x, y) in [(0, 0), (99, 0), (0, 99), (99, 99), (50, 0), (0, 50)] {
        assert_eq!(px(&marked.buffer, x, y), [255, 0, 0, 255], "edge ({x},{y})");
    }
    assert_eq!(px(&marked.buffer, 50, 50), px(&plain.buffer, 50, 50));
    assert_ne!(marked.buffer.rgba, plain.buffer.rgba);
    let mut server = AxServer::new();
    let PayloadValue::Map(out) = call_capture(
        &mut server,
        &mut engine,
        &graph,
        root,
        &[("overlay", PayloadValue::Str("hit_rects".into()))],
    )
    .unwrap() else {
        panic!("object expected");
    };
    assert_eq!(str(&out, "overlay"), "hit_rects");
    assert_eq!(num(&out, "hit_rects"), 1.0);
    assert!(!out.contains_key("apca") && !out.contains_key("apca_truncated"));
}

#[test]
fn capture_frame_overlay_apca_marks_text_and_summarizes() {
    // #767676 于白底:WCAG 4.54 达标、Lc 约 71.6 不足 → 品红描边 + Lc 标签。
    let (mut engine, root, _leaf) = text_tree([118, 118, 118, 255], 14.0);
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    let plain = capture_buffer(&mut engine, &graph, root, &[]);
    let marked = capture_buffer(
        &mut engine,
        &graph,
        root,
        &[("overlay", PayloadValue::Str("apca".into()))],
    );
    // 叶子 [0,0,80,20]:失败档品红描边;左上角内侧的标签画出黑色数字笔画。
    assert_eq!(px(&marked.buffer, 0, 0), [255, 0, 255, 255]);
    assert_eq!(px(&marked.buffer, 79, 19), [255, 0, 255, 255]);
    assert_eq!(px(&marked.buffer, 2, 2), [0, 0, 0, 255]);
    assert_ne!(px(&plain.buffer, 2, 2), [0, 0, 0, 255]);
    let mut server = AxServer::new();
    let PayloadValue::Map(out) = call_capture(
        &mut server,
        &mut engine,
        &graph,
        root,
        &[("overlay", PayloadValue::Str("apca".into()))],
    )
    .unwrap() else {
        panic!("object expected");
    };
    let items: serde_json::Value =
        serde_json::from_str(str(&out, "apca")).expect("apca 摘要应为 JSON 数组");
    assert_eq!(
        items,
        serde_json::json!([{ "anchor": "@e1", "text": "警告标签", "lc": 71.6, "min": 75.0, "pass": false }])
    );
    assert!(!out.contains_key("apca_truncated"));
    assert_eq!(num(&out, "width"), 200.0);
}

#[test]
fn capture_frame_summary_caps_apca_entries() {
    let mut engine = FrameEngine::new(viewport());
    let root = engine.create_node();
    let _ = engine.set_style(root, sized(root, 100.0, 100.0).1);
    engine.set_color(root, [255, 255, 255, 255]);
    engine.register_ax(root, Role::Button, "列表").unwrap();
    for n in 0..9 {
        let leaf = engine.create_node();
        engine.insert_child(root, leaf, InsertPos::Append).unwrap();
        let style = sized(leaf, 10.0, 10.0).1;
        let _ = engine.set_style(leaf, style);
        engine.set_color(leaf, [118, 118, 118, 255]);
        engine.set_leaf_text(leaf, format!("项{n}"), 14.0, 400, Some(20.0));
    }
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let mut server = AxServer::new();
    let PayloadValue::Map(out) = call_capture(
        &mut server,
        &mut engine,
        &graph,
        root,
        &[("overlay", PayloadValue::Str("apca".into()))],
    )
    .unwrap() else {
        panic!("object expected");
    };
    let items: serde_json::Value =
        serde_json::from_str(str(&out, "apca")).expect("apca 摘要应为 JSON 数组");
    assert_eq!(items.as_array().unwrap().len(), CAPTURE_SUMMARY_MAX_ITEMS);
    assert_eq!(num(&out, "apca_truncated"), 1.0);
}

/// 单次工具调用:每次自建上下文,测试可在两次调用之间直接读写引擎。
fn call_tool(
    graph: &ReactiveGraph,
    engine: &mut FrameEngine,
    root: NodeId,
    tool: &str,
    payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    let mut hitl = HitlLedger::new();
    let mut actions = NullActions;
    let mut server = AxServer::new();
    let mut ctx = AxContext {
        graph,
        engine,
        root,
        hitl: &mut hitl,
        actions: &mut actions,
    };
    server.call(&mut ctx, tool, payload)
}

/// 两个已注册为按钮的兄弟节点:`(root, 第一个, 第二个)`。
fn two_buttons(engine: &mut FrameEngine) -> (NodeId, NodeId, NodeId) {
    let (root, b) = sample_tree(engine);
    let first = engine.tree().children(root).unwrap()[0];
    engine.register_ax(first, Role::Button, "保存").unwrap();
    engine.register_ax(b, Role::Button, "删除").unwrap();
    (root, first, b)
}

/// 节点在当前紧凑快照里的 `@eN`(不假定编号顺序)。
fn eid_of(engine: &FrameEngine, node: NodeId) -> String {
    let eid = snapshot_of(engine)
        .nodes
        .iter()
        .find(|entry| entry.node == node)
        .unwrap()
        .eid;
    format!("@e{eid}")
}

fn str_field<'a>(out: &'a PayloadValue, key: &str) -> &'a str {
    match out {
        PayloadValue::Map(values) => match values.get(key) {
            Some(PayloadValue::Str(text)) => text,
            other => panic!("`{key}` is not a string: {other:?}"),
        },
        other => panic!("object expected, got {other:?}"),
    }
}

fn num_of(out: &PayloadValue, key: &str) -> f64 {
    match out {
        PayloadValue::Map(values) => match values.get(key) {
            Some(PayloadValue::Num(n)) => *n,
            other => panic!("`{key}` is not a number: {other:?}"),
        },
        other => panic!("object expected, got {other:?}"),
    }
}

fn intent_patch(target: &str, intent: &str) -> PayloadValue {
    let item = map(&[
        ("target", PayloadValue::Str(target.into())),
        ("intent", PayloadValue::Str(intent.into())),
    ]);
    map(&[("patches", PayloadValue::List(vec![item]))])
}

fn key_event(kind: &str, key: &str, shift: bool) -> PayloadValue {
    map(&[
        ("kind", PayloadValue::Str(kind.into())),
        ("key", PayloadValue::Str(key.into())),
        ("shift", PayloadValue::Bool(shift)),
    ])
}

fn inspect_intent(
    graph: &ReactiveGraph,
    engine: &mut FrameEngine,
    root: NodeId,
    target: &str,
) -> String {
    let payload = map(&[("target", PayloadValue::Str(target.into()))]);
    let out = call_tool(graph, engine, root, TOOL_INSPECT_NODE, &payload).unwrap();
    str_field(&out, "intent").to_string()
}

// AX-M15:意图补丁写入意图表,随后的 Enter 激活被 EI-07 拦截并如实回报。
#[test]
fn patch_nodes_sets_destructive_intent_and_enter_is_blocked() {
    let mut engine = FrameEngine::new(viewport());
    let (root, _first, b) = two_buttons(&mut engine);
    let hits = Rc::new(Cell::new(0u32));
    let sink = hits.clone();
    engine
        .add_listener(b, EventType::Click, EventPhase::Target, move |_ev| {
            sink.set(sink.get() + 1);
        })
        .unwrap();
    engine.set_focus(Some(b)).unwrap();
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let target = eid_of(&engine, b);
    call_tool(
        &graph,
        &mut engine,
        root,
        TOOL_PATCH_NODES,
        &intent_patch(&target, "destructive"),
    )
    .unwrap();
    assert_eq!(engine.action_intent(b), Some(ActionIntent::Destructive));
    let out = call_tool(
        &graph,
        &mut engine,
        root,
        TOOL_DISPATCH_INPUT,
        &key_event("key_down", "Enter", false),
    )
    .unwrap();
    assert_eq!(hits.get(), 0);
    assert_eq!(num_of(&out, "blocked_actions"), 1.0);
}

// AX-M15 §3.1:Primary 等价于「表中无条目」,与两个前端的写法一致。
#[test]
fn patch_nodes_secondary_then_primary_removes_the_entry() {
    let mut engine = FrameEngine::new(viewport());
    let (root, first, _b) = two_buttons(&mut engine);
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let target = eid_of(&engine, first);
    call_tool(
        &graph,
        &mut engine,
        root,
        TOOL_PATCH_NODES,
        &intent_patch(&target, "secondary"),
    )
    .unwrap();
    assert_eq!(engine.action_intent(first), Some(ActionIntent::Secondary));
    call_tool(
        &graph,
        &mut engine,
        root,
        TOOL_PATCH_NODES,
        &intent_patch(&target, "primary"),
    )
    .unwrap();
    assert!(engine.action_intent(first).is_none());
}

// AX-M15 §3.3:破坏性意图不能经补丁面降级;同批里的合法写入也不生效。
#[test]
fn patch_nodes_refuses_to_downgrade_destructive_intent() {
    let mut engine = FrameEngine::new(viewport());
    let (root, _first, b) = two_buttons(&mut engine);
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let target = eid_of(&engine, b);
    call_tool(
        &graph,
        &mut engine,
        root,
        TOOL_PATCH_NODES,
        &intent_patch(&target, "destructive"),
    )
    .unwrap();
    let item = map(&[
        ("target", PayloadValue::Str(target.clone())),
        ("text", PayloadValue::Str("无害".into())),
        ("intent", PayloadValue::Str("primary".into())),
    ]);
    let payload = map(&[("patches", PayloadValue::List(vec![item]))]);
    let err = call_tool(&graph, &mut engine, root, TOOL_PATCH_NODES, &payload).unwrap_err();
    assert!(
        matches!(err, FormaError::CapabilityDenied { .. }),
        "{err:?}"
    );
    assert_eq!(engine.action_intent(b), Some(ActionIntent::Destructive));
    assert!(engine.leaf_texts().get(b).is_none());
}

// AX-M15 §3.5:未知意图整批拒绝,排在前面的合法补丁也不落盘。
#[test]
fn patch_nodes_rejects_unknown_intent_for_whole_batch() {
    let mut engine = FrameEngine::new(viewport());
    let (root, first, b) = two_buttons(&mut engine);
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let items = vec![
        map(&[
            ("target", PayloadValue::Str(eid_of(&engine, first))),
            ("intent", PayloadValue::Str("secondary".into())),
        ]),
        map(&[
            ("target", PayloadValue::Str(eid_of(&engine, b))),
            ("intent", PayloadValue::Str("subtle".into())),
        ]),
    ];
    let payload = map(&[("patches", PayloadValue::List(items))]);
    let err = call_tool(&graph, &mut engine, root, TOOL_PATCH_NODES, &payload).unwrap_err();
    assert!(
        matches!(err, FormaError::CapabilityDenied { .. }),
        "{err:?}"
    );
    assert!(engine.action_intent_entries().is_empty());
}

// AX-M15 §3.2:文本输入的 Enter/Space 是编辑行为,不接受动作意图。
#[test]
fn patch_nodes_rejects_intent_on_text_input() {
    let mut engine = FrameEngine::new(viewport());
    let (root, b) = sample_tree(&mut engine);
    engine.register_ax(b, Role::TextInput, "搜索").unwrap();
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let target = eid_of(&engine, b);
    let err = call_tool(
        &graph,
        &mut engine,
        root,
        TOOL_PATCH_NODES,
        &intent_patch(&target, "destructive"),
    )
    .unwrap_err();
    assert!(
        matches!(err, FormaError::CapabilityDenied { .. }),
        "{err:?}"
    );
    assert!(engine.action_intent_entries().is_empty());
}

// AX-M15 §3.4:意图镜像是 P7 发布的——补丁之后、下一帧之前读到的是上一帧的值。
#[test]
fn patch_nodes_intent_publishes_on_next_frame() {
    let mut engine = FrameEngine::new(viewport());
    let (root, _first, b) = two_buttons(&mut engine);
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let target = eid_of(&engine, b);
    call_tool(
        &graph,
        &mut engine,
        root,
        TOOL_PATCH_NODES,
        &intent_patch(&target, "destructive"),
    )
    .unwrap();
    assert_eq!(
        inspect_intent(&graph, &mut engine, root, &target),
        "primary"
    );
    engine.tick(&graph, root).unwrap();
    assert_eq!(
        inspect_intent(&graph, &mut engine, root, &target),
        "destructive"
    );
}

// AX-M15 §2.1:同一条补丁可以同时写文本、状态与意图,各计一步。
#[test]
fn patch_nodes_mixes_text_state_and_intent() {
    let mut engine = FrameEngine::new(viewport());
    let (root, _first, b) = two_buttons(&mut engine);
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let item = map(&[
        ("target", PayloadValue::Str(eid_of(&engine, b))),
        ("text", PayloadValue::Str("存为草稿".into())),
        ("state", PayloadValue::Str("disabled".into())),
        ("intent", PayloadValue::Str("secondary".into())),
    ]);
    let payload = map(&[("patches", PayloadValue::List(vec![item]))]);
    let out = call_tool(&graph, &mut engine, root, TOOL_PATCH_NODES, &payload).unwrap();
    assert_eq!(num_of(&out, "applied"), 3.0);
    assert_eq!(engine.leaf_text(b).unwrap().content, "存为草稿");
    assert!(
        engine
            .ax()
            .states(b)
            .unwrap()
            .intersects(AxStates::DISABLED)
    );
    assert_eq!(engine.action_intent(b), Some(ActionIntent::Secondary));
}

#[test]
fn query_telemetry_stays_within_token_budget() {
    let mut engine = FrameEngine::new(viewport());
    let (root, _b) = sample_tree(&mut engine);
    engine.register_ax(root, Role::Button, "OK").unwrap();
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();
    let out = call_tool(&graph, &mut engine, root, TOOL_QUERY_TELEMETRY, &map(&[])).unwrap();

    let encoded = serde_json::to_string(&crate::governance::payload_to_json(&out)).unwrap();
    let tokens = encoded.chars().count().div_ceil(4);
    assert!(tokens <= 600, "遥测输出超出规范 600 token 预算:{tokens}");
}

#[test]
fn capture_request_parses_all_five_overlay_layers() {
    let payload = BTreeMap::from([(
        "overlay".to_string(),
        PayloadValue::Str("hit_rects,voronoi,apca,focus_order,ax_tags".into()),
    )]);
    let req = CaptureRequest::parse(&payload).unwrap();
    assert!(req.hit_rects);
    assert!(req.voronoi);
    assert!(req.apca);
    assert!(req.focus_order);
    assert!(req.ax_tags);

    let bad = BTreeMap::from([("overlay".to_string(), PayloadValue::Str("blur".into()))]);
    let err = CaptureRequest::parse(&bad).unwrap_err();
    assert!(
        matches!(err, FormaError::CapabilityDenied { .. }),
        "expected CapabilityDenied, got {err:?}"
    );
}

#[test]
fn inspect_tree_interactive_only_updates_selected_count_and_diff() {
    let mut engine = FrameEngine::new(viewport());
    let (root, btn) = sample_tree(&mut engine);
    engine.register_ax(root, Role::Heading, "Title").unwrap();
    engine.register_ax(btn, Role::Button, "Action").unwrap();
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    let mut hitl = HitlLedger::new();
    let mut actions = NullActions;
    let mut server = AxServer::new();
    let mut ctx = AxContext {
        graph: &graph,
        engine: &mut engine,
        root,
        hitl: &mut hitl,
        actions: &mut actions,
    };
    let payload = map(&[("interactive_only", PayloadValue::Bool(true))]);
    let out = server.call(&mut ctx, TOOL_INSPECT_TREE, &payload).unwrap();
    assert_eq!(num_of(&out, "node_count"), 1.0);
    let text = str_field(&out, "untrusted_text");
    assert!(
        text.contains("共 1/2 节点"),
        "selected count must match filtered interactive nodes: {text}"
    );
    assert!(text.contains("Action"), "{text}");
    assert!(!text.contains("Title"), "{text}");

    // Changing only the heading should produce no diff lines when interactive_only is set.
    ctx.engine
        .register_ax(root, Role::Heading, "Updated Title")
        .unwrap();
    let diff_payload = map(&[
        ("interactive_only", PayloadValue::Bool(true)),
        ("diff", PayloadValue::Bool(true)),
    ]);
    let out2 = server
        .call(&mut ctx, TOOL_INSPECT_TREE, &diff_payload)
        .unwrap();
    let PayloadValue::Map(m2) = out2 else {
        panic!("object expected");
    };
    assert_eq!(m2.get("diff"), Some(&PayloadValue::Bool(false)));
    let text2 = str(&m2, "untrusted_text");
    assert!(text2.contains("共 1/2 节点"), "{text2}");
    assert!(!text2.contains("Updated Title"), "{text2}");
}

#[test]
fn inspect_tree_since_gen_handles_removals_history_eviction_and_validation() {
    let mut engine = FrameEngine::new(viewport());
    let (root, b) = sample_tree(&mut engine);
    engine.register_ax(root, Role::Heading, "Header").unwrap();
    engine.register_ax(b, Role::Button, "Action").unwrap();
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, root).unwrap();

    let mut server = AxServer::with_initialized_session();
    let mut hitl = HitlLedger::default();
    let mut actions = NullActions;

    // Baseline since_gen = 0 returns full snapshot with no `+ ` delta prefix.
    {
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let p0 = map(&[("since_gen", PayloadValue::Num(0.0))]);
        let r0 = server.call(&mut ctx, TOOL_INSPECT_TREE, &p0).unwrap();
        let PayloadValue::Map(m0) = r0 else {
            panic!("map expected");
        };
        assert_eq!(m0.get("current_gen"), Some(&PayloadValue::Num(1.0)));
        assert_eq!(m0.get("since_gen"), Some(&PayloadValue::Num(0.0)));
        assert_eq!(m0.get("reset_required"), Some(&PayloadValue::Bool(false)));
        assert_eq!(m0.get("removed_count"), Some(&PayloadValue::Num(0.0)));
        assert!(!str(&m0, "untrusted_text").starts_with("+ "));
    }

    // Rename interactive button; interactive_only delta returns it, omitting heading.
    engine.register_ax(b, Role::Button, "Action 2").unwrap();
    {
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let p1 = map(&[
            ("since_gen", PayloadValue::Num(1.0)),
            ("interactive_only", PayloadValue::Bool(true)),
        ]);
        let r1 = server.call(&mut ctx, TOOL_INSPECT_TREE, &p1).unwrap();
        let PayloadValue::Map(m1) = r1 else {
            panic!("map expected");
        };
        assert_eq!(m1.get("current_gen"), Some(&PayloadValue::Num(2.0)));
        assert_eq!(m1.get("reset_required"), Some(&PayloadValue::Bool(false)));
        let t1 = str(&m1, "untrusted_text");
        assert!(t1.contains("+ ") && t1.contains("Action 2"), "{t1}");
        assert!(!t1.contains("Header"), "{t1}");
    }

    // Invalid since_gen values and combining with root must fail closed.
    {
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        assert!(
            server
                .call(
                    &mut ctx,
                    TOOL_INSPECT_TREE,
                    &map(&[("since_gen", PayloadValue::Num(-1.0))]),
                )
                .is_err()
        );
        assert!(
            server
                .call(
                    &mut ctx,
                    TOOL_INSPECT_TREE,
                    &map(&[("since_gen", PayloadValue::Num(1.5))]),
                )
                .is_err()
        );
        assert!(
            server
                .call(
                    &mut ctx,
                    TOOL_INSPECT_TREE,
                    &map(&[
                        ("since_gen", PayloadValue::Num(1.0)),
                        ("root", PayloadValue::Str("@e1".into())),
                    ]),
                )
                .is_err()
        );
    }

    // Non-evicted wire removals + interactive_only filtering + since_gen=0 with diff=true.
    let btn_rm = engine.create_node();
    let hdr_rm = engine.create_node();
    engine
        .insert_child(root, btn_rm, InsertPos::Append)
        .unwrap();
    engine
        .insert_child(root, hdr_rm, InsertPos::Append)
        .unwrap();
    engine.register_ax(btn_rm, Role::Button, "TempBtn").unwrap();
    engine
        .register_ax(hdr_rm, Role::Heading, "TempHdr")
        .unwrap();
    let g_before_rm = {
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let r = server.call(&mut ctx, TOOL_INSPECT_TREE, &map(&[])).unwrap();
        let PayloadValue::Map(m) = r else {
            panic!("map expected");
        };
        num(&m, "current_gen")
    };
    engine.unmount_subtree(btn_rm).unwrap();
    engine.unmount_subtree(hdr_rm).unwrap();
    {
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        // interactive_only delta drops removed heading and keeps removed button.
        let r_inter = server
            .call(
                &mut ctx,
                TOOL_INSPECT_TREE,
                &map(&[
                    ("since_gen", PayloadValue::Num(g_before_rm)),
                    ("interactive_only", PayloadValue::Bool(true)),
                ]),
            )
            .unwrap();
        let PayloadValue::Map(m_inter) = r_inter else {
            panic!("map expected");
        };
        assert_eq!(m_inter.get("removed_count"), Some(&PayloadValue::Num(1.0)));
        assert_eq!(
            m_inter.get("reset_required"),
            Some(&PayloadValue::Bool(false))
        );
        let t_inter = str(&m_inter, "untrusted_text");
        assert!(
            t_inter.contains("- ") && t_inter.contains("TempBtn"),
            "{t_inter}"
        );
        assert!(!t_inter.contains("TempHdr"), "{t_inter}");

        // Full delta from same generation reports both removals (idempotent).
        let r_all = server
            .call(
                &mut ctx,
                TOOL_INSPECT_TREE,
                &map(&[("since_gen", PayloadValue::Num(g_before_rm))]),
            )
            .unwrap();
        let PayloadValue::Map(m_all) = r_all else {
            panic!("map expected");
        };
        assert_eq!(m_all.get("removed_count"), Some(&PayloadValue::Num(2.0)));
        let t_all = str(&m_all, "untrusted_text");
        assert!(
            t_all.contains("- ") && t_all.contains("TempBtn") && t_all.contains("TempHdr"),
            "{t_all}"
        );

        // since_gen=0 combined with diff=true must return full snapshot, never a delta.
        let r_zero_diff = server
            .call(
                &mut ctx,
                TOOL_INSPECT_TREE,
                &map(&[
                    ("since_gen", PayloadValue::Num(0.0)),
                    ("diff", PayloadValue::Bool(true)),
                ]),
            )
            .unwrap();
        let PayloadValue::Map(m_zd) = r_zero_diff else {
            panic!("map expected");
        };
        assert_eq!(m_zd.get("diff"), Some(&PayloadValue::Bool(false)));
        assert_eq!(m_zd.get("since_gen"), Some(&PayloadValue::Num(0.0)));
        assert_eq!(m_zd.get("removed_count"), Some(&PayloadValue::Num(0.0)));
        assert_eq!(m_zd.get("reset_required"), Some(&PayloadValue::Bool(false)));
        let t_zd = str(&m_zd, "untrusted_text");
        assert!(!t_zd.starts_with("+ ") && !t_zd.starts_with("- "), "{t_zd}");
        assert!(t_zd.contains("Action 2"), "{t_zd}");
    }

    // Verify `truncated: true` propagates on a `since_gen > 0` delta when > MAX_COMPACT_NODES exist.
    {
        let mut big_engine = FrameEngine::new(viewport());
        let big_root = big_engine.create_node();
        let mut last_btn = big_root;
        for i in 0..(crate::compact::MAX_COMPACT_NODES + 2) {
            let n = big_engine.create_node();
            big_engine
                .insert_child(big_root, n, InsertPos::Append)
                .unwrap();
            big_engine
                .register_ax(n, Role::Button, format!("Btn {i}"))
                .unwrap();
            last_btn = n;
        }
        big_engine.tick(&graph, big_root).unwrap();
        let mut big_server = AxServer::with_initialized_session();
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut big_engine,
            root: big_root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let base = big_server
            .call(&mut ctx, TOOL_INSPECT_TREE, &map(&[]))
            .unwrap();
        let PayloadValue::Map(m_base) = base else {
            panic!("map expected");
        };
        assert_eq!(m_base.get("truncated"), Some(&PayloadValue::Bool(true)));
        let g_full = num(&m_base, "current_gen");
        ctx.engine
            .register_ax(last_btn, Role::Button, "Btn Renamed")
            .unwrap();
        let delta = big_server
            .call(
                &mut ctx,
                TOOL_INSPECT_TREE,
                &map(&[("since_gen", PayloadValue::Num(g_full))]),
            )
            .unwrap();
        let PayloadValue::Map(m_delta) = delta else {
            panic!("map expected");
        };
        assert_eq!(m_delta.get("truncated"), Some(&PayloadValue::Bool(true)));
        assert_eq!(
            m_delta.get("reset_required"),
            Some(&PayloadValue::Bool(false))
        );
    }

    // Verify > MAX_REMOVED_GEN_HISTORY eviction triggers reset_required = true for old gen.
    let mut projector = crate::compact::CompactProjector::default();
    let mut nodes = Vec::new();
    for i in 0..=(crate::compact::MAX_REMOVED_GEN_HISTORY + 5) {
        let n = engine.create_node();
        engine.insert_child(root, n, InsertPos::Append).unwrap();
        engine
            .register_ax(n, Role::Button, format!("Temp {i}"))
            .unwrap();
        let _ = projector.snapshot_from(engine.tree(), engine.ax(), None, |id| engine.hit_rect(id));
        engine.unmount_subtree(n).unwrap();
        let _ = projector.snapshot_from(engine.tree(), engine.ax(), None, |id| engine.hit_rect(id));
        nodes.push(i);
    }
    let evicted = projector.delta_since(1);
    assert!(
        evicted.reset_required,
        "evicted generation 1 must trigger reset_required"
    );
    assert!(evicted.nodes.is_empty() && evicted.removed.is_empty());

    // Overflowing u64::MAX as f64 clamps safely and triggers reset_required.
    {
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let huge = server
            .call(
                &mut ctx,
                TOOL_INSPECT_TREE,
                &map(&[("since_gen", PayloadValue::Num(1e30))]),
            )
            .unwrap();
        let PayloadValue::Map(mh) = huge else {
            panic!("map expected");
        };
        assert_eq!(mh.get("reset_required"), Some(&PayloadValue::Bool(true)));
    }
}
