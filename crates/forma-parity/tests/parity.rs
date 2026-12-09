//! 双前端对拍清单(白板下一步②):Forma-TS(JS 声明)与 Forma-Rust(DSL 声明)
//! 在**声明 → 补丁 → 渲染**三个语义面上的一致性。
//!
//! 对拍口径:
//! - 语义面:无障碍树里「有名字的节点」序列 `(Role, Name)`,按 NodeId 升序;
//! - 渲染面:同一树在同一调色板/字体下,CPU 光栅输出**逐字节相等**;
//! - 差异只在两端排版常量(TS 走 `Tokens.type_scale` 的 140% 行高,Rust DSL 走
//!   `TextKind::style()` 的整数行高),因此像素对拍限定在矩形与 Title 文本。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_design::dlp::{DefaultPack, DesignLanguagePack};
use forma_engine::FrameEngine;
use forma_kernel::{NodeId, PixelBuffer, ReactiveGraph, Role};
use forma_layout::Size;
use forma_render::CpuBackend;
use forma_runtime_ts::TsRuntime;
use forma_rust_dsl::prelude::*;

/// 从根按**文档序**(先序遍历)收集命名节点语义 `(Role, Name)`。
fn named_preorder(engine: &FrameEngine, root: NodeId) -> Vec<(Role, String)> {
    fn walk(engine: &FrameEngine, node: NodeId, out: &mut Vec<(Role, String)>) {
        if let (Ok(role), Ok(name)) = (engine.ax.role(node), engine.ax.name(node))
            && !name.is_empty()
        {
            out.push((role, name));
        }
        if let Ok(children) = engine.tree.children(node) {
            for child in children {
                walk(engine, child, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(engine, root, &mut out);
    out
}

/// TS 侧命名节点语义序列(文档序)。
fn ts_named(runtime: &TsRuntime, root: NodeId) -> Vec<(Role, String)> {
    let engine = runtime.engine();
    named_preorder(&engine, root)
}

/// Rust 侧命名节点语义序列(文档序)。
fn rust_named(engine: &FrameEngine, root: NodeId) -> Vec<(Role, String)> {
    named_preorder(engine, root)
}

/// 两缓冲首个差异字节位置。
fn first_diff(a: &PixelBuffer, b: &PixelBuffer) -> Option<usize> {
    a.rgba.iter().zip(&b.rgba).position(|(x, y)| x != y)
}

/// 把 `mount`/`update` 收集的语义注册进无障碍树(P7 之前的宿主侧接线面)。
fn sync_semantics(engine: &mut FrameEngine, semantics: &[Semantic]) -> Result<(), FormaError> {
    for s in semantics {
        engine.ax.register(s.node, s.role, &s.name)?;
    }
    Ok(())
}

#[test]
fn declare_produces_same_named_semantics_on_both_frontends() {
    let runtime = TsRuntime::new(480, 320);
    runtime
        .eval(
            r#"
            const root = forma.createNode("view", '{"padding":20,"gap":12}');
            const title = forma.createNode("text", '{"role":"title","color":3}');
            forma.setText(title, "Parity");
            const body = forma.createNode("text", '{"role":"body","color":3}');
            forma.setText(body, "same tree");
            const btn = forma.createNode("button", '{"width":120,"height":40}');
            const label = forma.createNode("text", '{"role":"body","color":6}');
            forma.setText(label, "Add one");
            forma.appendChild(btn, label);
            forma.setAccessible(btn, "button", "Add one");
            forma.appendChild(root, title);
            forma.appendChild(root, body);
            forma.appendChild(root, btn);
            if (forma.finish(root) < 0) throw new Error(forma.lastError());
        "#,
        )
        .unwrap();
    runtime.render().unwrap();

    let tokens = DefaultPack.tokens();
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 320.0,
    });
    let view = Element::column(12.0)
        .padding(20.0)
        .push(Text::title("Parity").color(tokens.colors.text))
        .push(Text::new("same tree").color(tokens.colors.text))
        .push(Button::new("Add one"));
    let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();

    let ts_root = runtime.root_node().unwrap();
    assert_eq!(
        ts_named(&runtime, ts_root),
        rust_named(&engine, mounted.root)
    );
}

#[test]
fn keyed_reorder_keeps_semantic_order_on_both_frontends() {
    let runtime = TsRuntime::new(480, 320);
    runtime
        .eval(
            r#"
            const root = forma.createNode("view", '{"direction":"row","gap":8}');
            const a = forma.createNode("text", '{"role":"body"}');
            forma.setText(a, "alpha");
            const b = forma.createNode("text", '{"role":"body"}');
            forma.setText(b, "beta");
            const c = forma.createNode("text", '{"role":"body"}');
            forma.setText(c, "gamma");
            forma.appendChild(root, a);
            forma.appendChild(root, b);
            forma.appendChild(root, c);
            if (forma.finish(root) < 0) throw new Error(forma.lastError());
            // 重排:gamma 移到最前(删除 + 插入,与 keyed patch 同一语义面)。
            forma.removeNode(c);
            const c2 = forma.createNode("text", '{"role":"body"}');
            forma.setText(c2, "gamma");
            forma.insertBefore(root, c2, 0);
            if (forma.finish(root) < 0) throw new Error(forma.lastError());
        "#,
        )
        .unwrap();
    runtime.render().unwrap();

    let tokens = DefaultPack.tokens();
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 320.0,
    });
    let initial = Element::row(8.0)
        .push(Text::new("alpha").color(tokens.colors.text))
        .push(Text::new("beta").color(tokens.colors.text))
        .push(Text::new("gamma").color(tokens.colors.text));
    let mut mounted = mount(&mut engine, None, &View::Element(initial)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();

    let reordered = Element::row(8.0)
        .push(Text::new("gamma").color(tokens.colors.text))
        .push(Text::new("alpha").color(tokens.colors.text))
        .push(Text::new("beta").color(tokens.colors.text));
    update(&mut engine, &mut mounted, &View::Element(reordered)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();

    let ts_root = runtime.root_node().unwrap();
    assert_eq!(
        ts_named(&runtime, ts_root),
        rust_named(&engine, mounted.root)
    );
}

#[test]
fn in_place_text_patch_keeps_named_nodes_on_both_frontends() {
    let runtime = TsRuntime::new(200, 120);
    runtime
        .eval(
            r#"
            const root = forma.createNode("view", '{"padding":10}');
            const t = forma.createNode("text", '{"role":"title"}');
            forma.setText(t, "Parity");
            forma.appendChild(root, t);
            globalThis.__parity_title = t;
            if (forma.finish(root) < 0) throw new Error(forma.lastError());
        "#,
        )
        .unwrap();
    runtime.render().unwrap();
    let before = {
        let ts_root = runtime.root_node().unwrap();
        ts_named(&runtime, ts_root)
    };
    runtime
        .eval(
            r#"
            // 复用同一节点就地改文本(不重建)。
            forma.setText(globalThis.__parity_title, "Parity v2");
        "#,
        )
        .unwrap();
    runtime.render().unwrap();
    let ts_root = runtime.root_node().unwrap();
    let after = ts_named(&runtime, ts_root);

    assert_eq!(before.len(), after.len(), "就地补丁不应增删命名节点");
    assert_ne!(before, after, "文本补丁应更新语义名");

    let tokens = DefaultPack.tokens();
    let mut engine = FrameEngine::new(Size {
        width: 200.0,
        height: 120.0,
    });
    let initial = Element::column(0.0)
        .padding(10.0)
        .push(Text::title("Parity").color(tokens.colors.text));
    let mut mounted = mount(&mut engine, None, &View::Element(initial)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    let rust_before = rust_named(&engine, mounted.root);

    let patched = Element::column(0.0)
        .padding(10.0)
        .push(Text::title("Parity v2").color(tokens.colors.text));
    update(&mut engine, &mut mounted, &View::Element(patched)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    let rust_after = rust_named(&engine, mounted.root);

    assert_eq!(rust_before.len(), rust_after.len());
    assert_eq!(after, rust_after, "两侧补丁后的语义序列应一致");
}

#[test]
fn accent_rect_and_title_pixels_match_byte_for_byte() {
    let runtime = TsRuntime::new(160, 100);
    runtime
        .eval(
            r#"
            const root = forma.createNode("view", '{"width":160,"height":100,"background":5}');
            const title = forma.createNode("text", '{"role":"title","color":6}');
            forma.setText(title, "Hi");
            const box = forma.createNode("view", '{"width":80,"height":40,"background":3}');
            forma.appendChild(root, title);
            forma.appendChild(root, box);
            if (forma.finish(root) < 0) throw new Error(forma.lastError());
        "#,
        )
        .unwrap();
    let ts = runtime.render().unwrap();

    let tokens = DefaultPack.tokens();
    let mut engine = FrameEngine::new(Size {
        width: 160.0,
        height: 100.0,
    });
    engine.backend = Box::new(CpuBackend::new(160, 100));
    let view = Element::column(0.0)
        .width(160.0)
        .height(100.0)
        .fill(tokens.colors.accent)
        .push(Text::title("Hi").color(tokens.colors.on_accent))
        .push(
            Element::new(Role::Generic, "")
                .width(80.0)
                .height(40.0)
                .fill(tokens.colors.text),
        );
    let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    let rs = engine.capture_rgba().unwrap();

    assert_eq!(ts.rgba.len(), rs.rgba.len(), "像素缓冲尺寸应一致");
    assert!(
        first_diff(&ts, &rs).is_none(),
        "像素应在首差异位置处一致,got {:?}",
        first_diff(&ts, &rs)
    );
}
