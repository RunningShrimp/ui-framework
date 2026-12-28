//! 双前端对拍 M4(文本编辑行为面):Forma-TS 的 input 与 Forma-Rust 的 `Input`
//! 在同一编辑序列下,内容 / 光标 / 选区锚点一致。
//!
//! 序列:光标到行尾 → 插入「中」→ 退格 → 左移 → Shift+右移(建选区)→ 用字符替换选区。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_kernel::{Key, NodeId, ReactiveGraph, Role};
use forma_layout::Size;
use forma_render::CpuBackend;
use forma_runtime::FrameEngine;
use forma_runtime_ts::TsRuntime;
use forma_rust_dsl::prelude::*;

fn ts_runtime(width: u16, height: u16) -> TsRuntime {
    TsRuntime::with_backend(width, height, Box::new(CpuBackend::new(width, height)))
}

fn find_role(engine: &FrameEngine, node: NodeId, want: Role) -> Option<NodeId> {
    if engine.ax().role(node).ok() == Some(want) {
        return Some(node);
    }
    if let Ok(children) = engine.tree().children(node) {
        for child in children {
            if let Some(found) = find_role(engine, child, want) {
                return Some(found);
            }
        }
    }
    None
}

fn find_leaf(engine: &FrameEngine, node: NodeId) -> Option<NodeId> {
    if engine.leaf_texts().get(node).is_some() {
        return Some(node);
    }
    if let Ok(children) = engine.tree().children(node) {
        for child in children {
            if let Some(found) = find_leaf(engine, child) {
                return Some(found);
            }
        }
    }
    None
}

fn content_of(engine: &FrameEngine, node: NodeId) -> String {
    engine
        .leaf_text(node)
        .map(|leaf| leaf.content.clone())
        .unwrap_or_default()
}

fn caret_of(engine: &FrameEngine, node: NodeId) -> Option<usize> {
    engine.caret(node)
}

fn anchor_of(engine: &FrameEngine, node: NodeId) -> Option<usize> {
    engine.text_edit_anchor(node)
}

#[test]
fn text_editing_state_matches_on_both_frontends() {
    // TS:声明树并完成首帧。
    let runtime = ts_runtime(300, 220);
    runtime
        .eval(
            r#"
            const mounted = FormaTS.mount(FormaTS.h(
                "view",
                { width: 300, padding: 12, gap: 8 },
                FormaTS.h("input", { name: "昵称", value: "ab" })
            ));
            if (!mounted || mounted.root < 0) throw new Error(forma.lastError());
        "#,
        )
        .unwrap();
    runtime.render().unwrap();

    // Rust:同构树 + 语义登记 + 首帧。
    let mut engine = FrameEngine::new(Size {
        width: 300.0,
        height: 220.0,
    });
    engine.set_backend(Box::new(CpuBackend::new(300, 220)));
    let view = Element::column(8.0)
        .width(300.0)
        .padding(12.0)
        .push(Input::new("昵称", "ab"));
    let mounted = mount(&mut engine, None, &View::from(view)).unwrap();
    for sem in &mounted.semantics {
        engine.register_ax(sem.node, sem.role, &sem.name).unwrap();
        if !sem.states.is_empty() {
            engine.set_ax_states(sem.node, sem.states).unwrap();
        }
    }
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();

    // 两侧定位 input 节点。
    let (_ts_input, ts_leaf) = {
        let e = runtime.engine();
        let root = runtime.root_node().unwrap();
        let input = find_role(&e, root, Role::TextInput).unwrap();
        (input, find_leaf(&e, input).unwrap())
    };
    let rs_input = find_role(&engine, mounted.root, Role::TextInput).unwrap();
    let rs_leaf = find_leaf(&engine, rs_input).unwrap();

    // 同一编辑序列(同一引擎 API,分别作用于两侧前端节点)。
    let mut apply = |edit: &mut dyn FnMut(&mut FrameEngine, NodeId)| {
        edit(&mut engine, rs_leaf);
    };
    apply(&mut |e, n| {
        e.set_text_caret(n, 2);
        e.insert_text(n, "中");
        e.backspace(n);
        e.apply_text_key(n, Key::ArrowLeft, false);
        e.apply_text_key(n, Key::ArrowRight, true);
        e.insert_text(n, "Z");
    });
    {
        let mut ts_engine = runtime.engine_mut();
        ts_engine.set_text_caret(ts_leaf, 2);
        ts_engine.insert_text(ts_leaf, "中");
        ts_engine.backspace(ts_leaf);
        ts_engine.apply_text_key(ts_leaf, Key::ArrowLeft, false);
        ts_engine.apply_text_key(ts_leaf, Key::ArrowRight, true);
        ts_engine.insert_text(ts_leaf, "Z");
    }
    runtime.tick_with_inputs(&[]).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();

    let ts = {
        let e = runtime.engine();
        (
            content_of(&e, ts_leaf),
            caret_of(&e, ts_leaf),
            anchor_of(&e, ts_leaf),
        )
    };
    let rs = (
        content_of(&engine, rs_leaf),
        caret_of(&engine, rs_leaf),
        anchor_of(&engine, rs_leaf),
    );
    assert_eq!(ts.0, "aZ", "选区(第 2 个字符)应被 Z 替换,got {:?}", ts.0);
    assert_eq!(ts, rs, "两侧内容/光标/锚点必须一致");

    // 光标几何:四个分量都逐亚像素一致。此前的「纵向允许 1px 行盒差异」
    // 口径已作废(对拍 M11):那 1px 来自 Forma-Rust 的 Input 容器缺少交叉轴
    // 居中对齐,值文本被拉伸填满;对齐同源后两侧值文本矩形相同。
    let ts_caret = runtime.engine().caret_rect(ts_leaf);
    let rs_caret = engine.caret_rect(rs_leaf);
    let (ts_caret, rs_caret) = match (ts_caret, rs_caret) {
        (Some(t), Some(r)) => (t, r),
        other => panic!("编辑后两侧都应存在光标矩形,got {other:?}"),
    };
    assert!((ts_caret.x - rs_caret.x).abs() < 0.01, "光标 x 必须一致");
    assert!(
        (ts_caret.width - rs_caret.width).abs() < 0.01,
        "光标宽度必须一致"
    );
    assert!(
        (ts_caret.height - rs_caret.height).abs() < 0.01,
        "光标高度必须一致"
    );
    assert!((ts_caret.y - rs_caret.y).abs() < 0.01, "光标 y 必须一致");
}
