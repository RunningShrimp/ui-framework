//! 双前端对拍清单(白板下一步②):Forma-TS(JS 声明)与 Forma-Rust(DSL 声明)
//! 在**声明 → 补丁 → 渲染**三个语义面上的一致性。
//!
//! 对拍口径:
//! - 语义面:无障碍树里「有名字的节点」序列 `(Role, Name)`,按 NodeId 升序;
//! - 渲染面:同一树在同一调色板/字体下,CPU 光栅输出**逐字节相等**;
//! - 排版常量两端同源:都取默认 DLP 的排版令牌
//!   (`forma_design::typography::text_metrics`,对拍 M11);此前「TS 走 140%
//!   行高、Rust DSL 走整数行高」的差异已消除;像素对拍已覆盖按钮面与
//!   表单控件面(对拍 M11 §4)。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_design::dlp::DefaultPack;
use forma_design::primitives::MaterialTier;
use forma_design::{material_tier, resolve_material, resolve_tokens};
use forma_kernel::{
    ActionIntent, AdaptiveEnvironment, AxStates, ColorRole, ContrastMode, EventPhase, EventType,
    InputSource, Key, NodeId, PixelBuffer, ReactiveGraph, Role,
};
use forma_layout::{Overflow, Point, Size};
use forma_render::CpuBackend;
use forma_runtime::EngineInput;
use forma_runtime::FrameEngine;
use forma_runtime_ts::TsRuntime;
use forma_rust_dsl::prelude::*;

/// 从根按**文档序**(先序遍历)收集命名节点语义 `(Role, Name)`。
fn named_preorder(engine: &FrameEngine, root: NodeId) -> Vec<(Role, String)> {
    fn walk(engine: &FrameEngine, node: NodeId, out: &mut Vec<(Role, String)>) {
        if let (Ok(role), Ok(name)) = (engine.ax().role(node), engine.ax().name(node))
            && !name.is_empty()
        {
            out.push((role, name));
        }
        if let Ok(children) = engine.tree().children(node) {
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
    engine.set_backend(Box::new(CpuBackend::new(160, 100)));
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

/// 带内联标签的按钮面像素对拍:TS 侧 `button` 以 `background`/`color` 声明外观,
/// Rust 侧用 `Button` 快捷件(强调色底 + 反色标签)。排版与对齐同源(对拍 M11)
/// 后,文本叶子参与逐字节比较——此前像素对拍只覆盖定宽色块与单行标题。
#[test]
fn labeled_buttons_pixels_match_byte_for_byte() {
    let ts = TsRuntime::new(200, 120);
    ts.eval(
        r#"
        const root = forma.createNode("view", '{"width":200,"height":120,"padding":10,"gap":8}');
        for (const name of ["保存", "删除"]) {
            const btn = forma.createNode("button", '{"width":100,"height":40,"background":5}');
            const label = forma.createNode("text", '{"role":"body","color":6}');
            forma.setText(label, name);
            forma.appendChild(btn, label);
            forma.setAccessible(btn, "button", name);
            forma.appendChild(root, btn);
        }
        if (forma.finish(root) < 0) throw new Error(forma.lastError());
    "#,
    )
    .unwrap();
    let ts = ts.render().unwrap();

    let tokens = DefaultPack.tokens();
    let mut engine = FrameEngine::new(Size {
        width: 200.0,
        height: 120.0,
    });
    engine.set_backend(Box::new(CpuBackend::new(200, 120)));
    let button = |name: &str| Button::new(name).to_element().width(100.0).height(40.0);
    let view = Element::column(8.0)
        .padding(10.0)
        .width(200.0)
        .height(120.0)
        .push(button("保存"))
        .push(button("删除"));
    let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    let rs = engine.capture_rgba().unwrap();

    assert_eq!(ts.rgba.len(), rs.rgba.len(), "像素缓冲尺寸应一致");
    assert!(
        count_pixels(&ts, tokens.colors.accent) > 0,
        "TS 侧按钮面应被绘制"
    );
    assert!(
        count_pixels(&rs, tokens.colors.accent) > 0,
        "Rust 侧按钮面应被绘制"
    );
    // 标签字形确有参与比较:反色文字像素落在按钮面之上。
    assert!(
        count_pixels(&ts, tokens.colors.on_accent) > 0,
        "TS 侧按钮标签应被绘制"
    );
    assert!(
        count_pixels(&rs, tokens.colors.on_accent) > 0,
        "Rust 侧按钮标签应被绘制"
    );
    assert!(
        first_diff(&ts, &rs).is_none(),
        "像素应在首差异位置处一致,got {:?}",
        first_diff(&ts, &rs)
    );
}

/// 表单控件面像素对拍:输入框(值文本)、未选/已选/禁用三种复选框与单选。
/// 选择控件的 16×16 视觉标记两侧同构——标记占位决定标签的横向位置。
#[test]
fn form_controls_pixels_match_byte_for_byte() {
    let ts = TsRuntime::new(200, 120);
    ts.eval(
        r#"
        const root = forma.createNode("view", '{"width":200,"height":120,"padding":8,"gap":8}');
        const field = forma.createNode("input", '{"width":160,"height":32,"value":"张三","name":"姓名"}');
        const plain = forma.createNode("checkbox", '{"name":"接收通知"}');
        const picked = forma.createNode("checkbox", '{"name":"已选","checked":true}');
        const radio = forma.createNode("radio", '{"name":"标准版","disabled":true}');
        for (const node of [field, plain, picked, radio]) {
            if (forma.appendChild(root, node) < 0) throw new Error(forma.lastError());
        }
        if (forma.finish(root) < 0) throw new Error(forma.lastError());
    "#,
    )
    .unwrap();
    let ts = ts.render().unwrap();

    let tokens = DefaultPack.tokens();
    let mut engine = FrameEngine::new(Size {
        width: 200.0,
        height: 120.0,
    });
    engine.set_backend(Box::new(CpuBackend::new(200, 120)));
    let field = Input::new("姓名", "张三")
        .to_element()
        .width(160.0)
        .height(32.0);
    let view = Element::column(8.0)
        .padding(8.0)
        .width(200.0)
        .height(120.0)
        .push(field)
        .push(Checkbox::new("接收通知"))
        .push(Checkbox::new("已选").checked(true))
        .push(Radio::new("标准版").disabled(true));
    let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    let rs = engine.capture_rgba().unwrap();

    assert_eq!(ts.rgba.len(), rs.rgba.len(), "像素缓冲尺寸应一致");
    let diff = first_diff(&ts, &rs);
    assert!(diff.is_none(), "像素应在首差异位置处一致,got {:?}", diff);
    // 已选标记确有参与比较(非空比较):两侧都画了强调色方块。
    assert!(
        count_pixels(&ts, tokens.colors.accent) > 0,
        "TS 侧已选标记应被绘制"
    );
    assert!(
        count_pixels(&rs, tokens.colors.accent) > 0,
        "Rust 侧已选标记应被绘制"
    );
}

// ---------------------------------------------------------------------------
// M2 对拍:滚动偏移 / 焦点 / 审批盾(EI-07)——三个「行为面」在同一契约下一致。
// ---------------------------------------------------------------------------

#[test]
fn wheel_scroll_shifts_content_identically_on_both_frontends() {
    let runtime = TsRuntime::new(160, 100);
    runtime
        .eval(
            r#"
            const root = forma.createNode("view", '{"width":160,"height":100,"overflow":"hidden"}');
            const content = forma.createNode("view", '{"height":200,"shrink":false}');
            const t1 = forma.createNode("text", '{"role":"body"}');
            forma.setText(t1, "row one");
            const t2 = forma.createNode("text", '{"role":"body"}');
            forma.setText(t2, "row two");
            forma.appendChild(content, t1);
            forma.appendChild(content, t2);
            forma.appendChild(root, content);
            if (forma.finish(root) < 0) throw new Error(forma.lastError());
        "#,
        )
        .unwrap();
    runtime.render().unwrap();
    let ts_root = runtime.root_node().unwrap();

    let tokens = DefaultPack.tokens();
    let mut engine = FrameEngine::new(Size {
        width: 160.0,
        height: 100.0,
    });
    let view = Element::column(0.0).width(160.0).height(100.0).push(
        Element::column(0.0)
            .height(200.0)
            .push(Text::new("row one").color(tokens.colors.text))
            .push(Text::new("row two").color(tokens.colors.text)),
    );
    let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    let rust_root = mounted.root;
    let rust_content = engine.tree().children(rust_root).unwrap()[0];
    engine
        .set_style_mut(rust_root, |s| {
            s.overflow = Point {
                x: Overflow::Hidden,
                y: Overflow::Hidden,
            };
        })
        .unwrap();
    engine
        .set_style_mut(rust_content, |s| {
            s.flex_shrink = 0.0;
        })
        .unwrap();
    engine.tick(&ReactiveGraph::new(), rust_root).unwrap();

    let wheel = EngineInput {
        event_type: EventType::Wheel,
        source: InputSource::Human,
        at: Point { x: 20.0, y: 20.0 },
        delta: 40.0,
        key: None,
        shift: false,
    };
    runtime.tick_with_inputs(&[wheel]).unwrap();
    engine
        .tick_with_inputs(&ReactiveGraph::new(), rust_root, &[wheel])
        .unwrap();

    let ts_scroll = runtime.engine().scroll_offset(ts_root);
    let rust_scroll = engine.scroll_offset(rust_root);
    assert_eq!(ts_scroll, 40.0, "TS 侧滚轮 40px 应产生 40px 偏移");
    assert_eq!(rust_scroll, 40.0, "Rust 侧滚轮 40px 应产生 40px 偏移");
    assert_eq!(ts_scroll, rust_scroll, "两侧滚动偏移应一致");
}

#[test]
fn focus_lands_on_same_semantic_node_on_both_frontends() {
    let runtime = TsRuntime::new(160, 100);
    runtime
        .eval(
            r#"
            const root = forma.createNode("view", '{"width":160,"height":100}');
            const btn = forma.createNode("button", '{"width":120,"height":40}');
            const label = forma.createNode("text", '{"role":"body","color":6}');
            forma.setText(label, "Go");
            forma.appendChild(btn, label);
            forma.setAccessible(btn, "button", "Go");
            forma.appendChild(root, btn);
            if (forma.finish(root) < 0) throw new Error(forma.lastError());
        "#,
        )
        .unwrap();
    runtime.render().unwrap();
    let ts_btn = runtime
        .engine()
        .ax()
        .entries()
        .find(|(_, entry)| entry.name == "Go")
        .expect("ts button entry")
        .0;

    let mut engine = FrameEngine::new(Size {
        width: 160.0,
        height: 100.0,
    });
    let view = Element::column(0.0)
        .width(160.0)
        .height(100.0)
        .push(Button::new("Go"));
    let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    let rust_btn = mounted
        .semantics
        .iter()
        .find(|s| s.name == "Go")
        .expect("rust button semantics")
        .node;

    runtime.set_focus(Some(ts_btn)).unwrap();
    engine.set_focus(Some(rust_btn)).unwrap();

    assert_eq!(runtime.engine().focus(), Some(ts_btn));
    assert_eq!(engine.focus(), Some(rust_btn));
    // 两侧焦点节点的语义身份一致(Role + Name)。
    let ts_role = runtime.engine().ax().role(ts_btn).unwrap();
    let ts_name = runtime.engine().ax().name(ts_btn).unwrap();
    let rs_role = engine.ax().role(rust_btn).unwrap();
    let rs_name = engine.ax().name(rust_btn).unwrap();
    assert_eq!((ts_role, ts_name), (rs_role, rs_name));
}

#[test]
fn approval_shield_blocks_agent_click_on_both_frontends() {
    let runtime = TsRuntime::new(160, 100);
    runtime
        .eval(
            r#"
            const root = forma.createNode("view", '{"width":160,"height":100}');
            const btn = forma.createNode("button", '{"width":120,"height":40}');
            forma.setAccessible(btn, "button", "Pay");
            forma.appendChild(root, btn);
            if (forma.finish(root) < 0) throw new Error(forma.lastError());
        "#,
        )
        .unwrap();
    runtime.render().unwrap();
    let ts_btn = runtime
        .engine()
        .ax()
        .entries()
        .find(|(_, entry)| entry.name == "Pay")
        .expect("ts pay entry")
        .0;

    let mut engine = FrameEngine::new(Size {
        width: 160.0,
        height: 100.0,
    });
    let view = Element::column(0.0)
        .width(160.0)
        .height(100.0)
        .push(Button::new("Pay"));
    let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    let rust_btn = mounted
        .semantics
        .iter()
        .find(|s| s.name == "Pay")
        .expect("rust pay semantics")
        .node;

    // 审批盾保护「支付」按钮(EI-07):Agent 合成点击必须被 100% 拦截。
    runtime.arm_approval_shield(&[ts_btn]);
    engine.arm_approval_shield([rust_btn]);

    let click = EngineInput {
        event_type: EventType::Click,
        source: InputSource::Agent,
        at: Point { x: 5.0, y: 5.0 },
        delta: 0.0,
        key: None,
        shift: false,
    };
    let ts_err = runtime.tick_with_inputs(&[click]).unwrap_err();
    let rust_err = engine
        .tick_with_inputs(&ReactiveGraph::new(), mounted.root, &[click])
        .unwrap_err();
    assert!(
        matches!(ts_err, FormaError::SyntheticInputBlocked { node } if node == ts_btn),
        "TS 侧应返回 SyntheticInputBlocked,got {ts_err:?}"
    );
    assert!(
        matches!(rust_err, FormaError::SyntheticInputBlocked { node } if node == rust_btn),
        "Rust 侧应返回 SyntheticInputBlocked,got {rust_err:?}"
    );
}

/// 焦点节点的名字(对拍用)。
fn rust_focus_name(engine: &FrameEngine) -> Option<String> {
    engine.focus().and_then(|n| engine.ax().name(n).ok())
}

/// 键盘对拍(M3):同一输入序列(Tab → Tab → Enter → Shift+Tab)在两侧
/// 产生相同的焦点遍历顺序与键盘激活派发。
#[test]
fn keyboard_focus_traversal_and_activation_match_on_both_frontends() {
    let runtime = TsRuntime::new(160, 120);
    runtime
        .eval(
            r#"
            const root = forma.createNode("view", '{"width":160,"height":120}');
            for (const name of ["A", "B"]) {
                const btn = forma.createNode("button", '{"width":120,"height":40}');
                const label = forma.createNode("text", '{"role":"body","color":6}');
                forma.setText(label, name);
                forma.appendChild(btn, label);
                forma.setAccessible(btn, "button", name);
                forma.appendChild(root, btn);
            }
            if (forma.finish(root) < 0) throw new Error(forma.lastError());
        "#,
        )
        .unwrap();
    runtime.render().unwrap();

    let mut engine = FrameEngine::new(Size {
        width: 160.0,
        height: 120.0,
    });
    let view = Element::column(0.0)
        .width(160.0)
        .height(120.0)
        .push(Button::new("A"))
        .push(Button::new("B"));
    let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();

    let ts_b = runtime
        .engine()
        .ax()
        .entries()
        .find(|(_, entry)| entry.name == "B")
        .expect("ts button B")
        .0;
    let rs_b = mounted
        .semantics
        .iter()
        .find(|s| s.name == "B")
        .expect("rust button B")
        .node;

    // 两侧都在 B 上挂 Click 监听:Enter 必须把 Click 派发到焦点节点。
    let ts_hits = std::rc::Rc::new(std::cell::Cell::new(0u32));
    let rs_hits = std::rc::Rc::new(std::cell::Cell::new(0u32));
    {
        let hits = ts_hits.clone();
        runtime
            .engine_mut()
            .add_listener(ts_b, EventType::Click, EventPhase::Target, move |_| {
                hits.set(hits.get() + 1);
            })
            .unwrap();
    }
    {
        let hits = rs_hits.clone();
        engine
            .add_listener(rs_b, EventType::Click, EventPhase::Target, move |_| {
                hits.set(hits.get() + 1);
            })
            .unwrap();
    }

    let key = |k: Key, shift: bool| EngineInput {
        event_type: EventType::KeyDown,
        source: InputSource::Human,
        at: Point { x: 0.0, y: 0.0 },
        delta: 0.0,
        key: Some(k),
        shift,
    };
    let ts_focus_name = || {
        runtime
            .engine()
            .focus()
            .and_then(|n| runtime.engine().ax().name(n).ok())
    };

    runtime.tick_with_inputs(&[key(Key::Tab, false)]).unwrap();
    engine
        .tick_with_inputs(&ReactiveGraph::new(), mounted.root, &[key(Key::Tab, false)])
        .unwrap();
    assert_eq!(ts_focus_name(), Some("A".to_owned()));
    assert_eq!(rust_focus_name(&engine), Some("A".to_owned()));

    runtime.tick_with_inputs(&[key(Key::Tab, false)]).unwrap();
    engine
        .tick_with_inputs(&ReactiveGraph::new(), mounted.root, &[key(Key::Tab, false)])
        .unwrap();
    assert_eq!(ts_focus_name(), Some("B".to_owned()));
    assert_eq!(rust_focus_name(&engine), Some("B".to_owned()));

    runtime.tick_with_inputs(&[key(Key::Enter, false)]).unwrap();
    engine
        .tick_with_inputs(
            &ReactiveGraph::new(),
            mounted.root,
            &[key(Key::Enter, false)],
        )
        .unwrap();
    assert_eq!(ts_hits.get(), 1, "TS 侧 Enter 应激活焦点节点一次");
    assert_eq!(rs_hits.get(), 1, "Rust 侧 Enter 应激活焦点节点一次");

    runtime.tick_with_inputs(&[key(Key::Tab, true)]).unwrap();
    engine
        .tick_with_inputs(&ReactiveGraph::new(), mounted.root, &[key(Key::Tab, true)])
        .unwrap();
    assert_eq!(ts_focus_name(), Some("A".to_owned()));
    assert_eq!(rust_focus_name(&engine), Some("A".to_owned()));
}

/// 交互节点指纹 `(Role, Name, States.bits())`,按文档序(M8 表单对拍口径)。
fn interactive_triples(engine: &FrameEngine, root: NodeId) -> Vec<(Role, String, u16)> {
    fn walk(engine: &FrameEngine, node: NodeId, out: &mut Vec<(Role, String, u16)>) {
        if let (Ok(role), Ok(name)) = (engine.ax().role(node), engine.ax().name(node))
            && role.is_interactive()
            && !name.is_empty()
        {
            let bits = engine.ax().states(node).map(|s| s.bits()).unwrap_or(0);
            out.push((role, name, bits));
        }
        if let Ok(children) = engine.tree().children(node) {
            for child in children {
                walk(engine, child, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(engine, root, &mut out);
    out
}

/// 表单对拍(M4):同一棵表单树,两侧 `(Role, Name, States)` 指纹逐项一致,
/// 且 TextInput/Checkbox/Radio 三族节点都按文档序进入无障碍树。
#[test]
fn form_controls_match_roles_names_and_states_on_both_frontends() {
    let runtime = TsRuntime::new(300, 220);
    runtime
        .eval(
            r#"
            const root = forma.createNode("view", '{"width":300,"gap":8,"padding":12}');
            const input = forma.createNode("input", '{"name":"昵称","value":"张三"}');
            forma.appendChild(root, input);
            const check = forma.createNode("checkbox", '{"name":"接收通知","checked":true}');
            forma.appendChild(root, check);
            const radio = forma.createNode("radio", '{"name":"标准版","disabled":true}');
            forma.appendChild(root, radio);
            if (forma.finish(root) < 0) throw new Error(forma.lastError());
        "#,
        )
        .unwrap();
    runtime.render().unwrap();

    let mut engine = FrameEngine::new(Size {
        width: 300.0,
        height: 220.0,
    });
    let view = Element::column(8.0)
        .width(300.0)
        .padding(12.0)
        .push(Input::new("昵称", "张三"))
        .push(Checkbox::new("接收通知").checked(true))
        .push(Radio::new("标准版").disabled(true));
    let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();

    let ts_root = runtime.root_node().unwrap();
    let ts_forms = interactive_triples(&runtime.engine(), ts_root);
    let rs_forms = interactive_triples(&engine, mounted.root);
    assert_eq!(ts_forms, rs_forms);
    assert_eq!(ts_forms.len(), 3, "三族控件都必须进入无障碍树");
    assert_eq!(ts_forms[0].0, Role::TextInput);
    assert_eq!(ts_forms[1].2, AxStates::CHECKED.bits());
    assert_eq!(ts_forms[2].2, AxStates::DISABLED.bits());
}

// ---------------------------------------------------------------------------
// M5 对拍:焦点环像素——同一焦点状态在两端的 P5 场景里画同一圈颜色。
// ---------------------------------------------------------------------------

/// 统计缓冲中与 `rgba` 完全相同的像素个数(用于证明焦点环被绘制)。
fn count_pixels(buffer: &PixelBuffer, rgba: [u8; 4]) -> usize {
    let (pixels, _) = buffer.rgba.as_chunks::<4>();
    pixels.iter().filter(|px| **px == rgba).count()
}

#[test]
fn focus_ring_pixels_match_on_both_frontends() {
    let runtime = TsRuntime::new(160, 100);
    runtime
        .eval(
            r#"
            const root = forma.createNode("view", '{"width":160,"height":100}');
            const btn = forma.createNode("view", '{"width":120,"height":40,"background":5}');
            const label = forma.createNode("text", '{"role":"body","color":6}');
            forma.setText(label, "Go");
            forma.appendChild(btn, label);
            forma.setAccessible(btn, "button", "Go");
            forma.appendChild(root, btn);
            if (forma.finish(root) < 0) throw new Error(forma.lastError());
        "#,
        )
        .unwrap();
    runtime.render().unwrap();
    let ts_btn = runtime
        .engine()
        .ax()
        .entries()
        .find(|(_, entry)| entry.name == "Go")
        .expect("ts button entry")
        .0;
    runtime.set_focus(Some(ts_btn)).unwrap();
    let ts = runtime.render().unwrap();

    let tokens = DefaultPack.tokens();
    let mut engine = FrameEngine::new(Size {
        width: 160.0,
        height: 100.0,
    });
    engine.set_backend(Box::new(CpuBackend::new(160, 100)));
    let view = Element::column(0.0).width(160.0).height(100.0).push(
        Element::new(Role::Button, "Go")
            .width(120.0)
            .height(40.0)
            .fill(tokens.colors.accent)
            .push(Text::new("Go").color(tokens.colors.on_accent)),
    );
    let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    let rust_btn = mounted
        .semantics
        .iter()
        .find(|s| s.name == "Go")
        .expect("rust button semantics")
        .node;
    engine.set_focus(Some(rust_btn)).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    let rs = engine.capture_rgba().unwrap();

    // 诊断落盘(像素对拍产物,可人工查看)。
    let dir = std::path::Path::new("target/parity-m5");
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("ts.png"), forma_render::encode_png(&ts).unwrap()).unwrap();
    std::fs::write(dir.join("rs.png"), forma_render::encode_png(&rs).unwrap()).unwrap();
    // 焦点环颜色由引擎统一提供(两端共用同一 P5 场景生成器)。
    let ring = engine.focus_ring_color();
    assert!(
        count_pixels(&ts, ring) > 0,
        "TS 侧应绘制焦点环像素 ({ring:?})"
    );
    assert_eq!(
        count_pixels(&ts, ring),
        count_pixels(&rs, ring),
        "两端焦点环像素数应一致"
    );
    assert_eq!(first_diff(&ts, &rs), None, "焦点状态下两端光栅应逐字节一致");
}

// ---- 对拍 M6(AX-M10):破坏性意图的行为面与语义面 ----

/// 同一张「保存(主操作)/ 删除(破坏性)」表单,两侧节点句柄。
struct DestructiveForm {
    ts: TsRuntime,
    ts_save: NodeId,
    ts_delete: NodeId,
    engine: FrameEngine,
    rust_root: NodeId,
    rust_save: NodeId,
    rust_delete: NodeId,
    /// Rust 侧挂载句柄(增量更新入口,对拍 M7)。
    rust_mounted: Mounted,
}

/// 两侧点击命中数(按节点分列)。
struct FormHits {
    ts_save: std::rc::Rc<std::cell::Cell<u32>>,
    ts_delete: std::rc::Rc<std::cell::Cell<u32>>,
    rust_save: std::rc::Rc<std::cell::Cell<u32>>,
    rust_delete: std::rc::Rc<std::cell::Cell<u32>>,
}

/// 与 TS 侧 `button` 节点同构的定宽按钮(100×40,标签单独成叶)。
fn form_button(name: &str) -> Element {
    Element::new(Role::Button, name)
        .width(100.0)
        .height(40.0)
        .push(Text::new(name))
}

fn destructive_form() -> DestructiveForm {
    let ts = TsRuntime::new(200, 120);
    ts.eval(
        r#"
        const root = forma.createNode("view", '{"width":200,"height":120,"padding":10,"gap":8}');
        for (const name of ["保存", "删除"]) {
            const btn = forma.createNode("button", '{"width":100,"height":40}');
            const label = forma.createNode("text", '{"role":"body","color":6}');
            forma.setText(label, name);
            forma.appendChild(btn, label);
            forma.setAccessible(btn, "button", name);
            forma.appendChild(root, btn);
        }
        if (forma.finish(root) < 0) throw new Error(forma.lastError());
    "#,
    )
    .unwrap();
    ts.render().unwrap();
    let ts_node = |name: &str| {
        ts.engine()
            .ax()
            .entries()
            .find(|(_, entry)| entry.name == name)
            .expect("ts entry")
            .0
    };
    let ts_save = ts_node("保存");
    let ts_delete = ts_node("删除");

    let mut engine = FrameEngine::new(Size {
        width: 200.0,
        height: 120.0,
    });
    // 与 TS 侧同构:定宽按钮(100×40)+ 独立标签叶,几何不依赖内容测量。
    let view = Element::column(8.0)
        .padding(10.0)
        .width(200.0)
        .height(120.0)
        .push(form_button("保存"))
        .push(form_button("删除"));
    let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    let rust_node = |name: &str| {
        mounted
            .semantics
            .iter()
            .find(|s| s.name == name)
            .expect("rust semantics")
            .node
    };
    let rust_root = mounted.root;
    let rust_save = rust_node("保存");
    let rust_delete = rust_node("删除");
    DestructiveForm {
        ts,
        ts_save,
        ts_delete,
        engine,
        rust_root,
        rust_save,
        rust_delete,
        rust_mounted: mounted,
    }
}

fn key_input(key: Key, shift: bool) -> EngineInput {
    EngineInput {
        event_type: EventType::KeyDown,
        source: InputSource::Human,
        at: Point { x: 0.0, y: 0.0 },
        delta: 0.0,
        key: Some(key),
        shift,
    }
}

fn click_at(at: Point<f32>) -> EngineInput {
    EngineInput {
        event_type: EventType::Click,
        source: InputSource::Human,
        at,
        delta: 0.0,
        key: None,
        shift: false,
    }
}

/// 节点在自身引擎布局中的中心点。
fn node_center(engine: &FrameEngine, node: NodeId) -> Point<f32> {
    let layout = engine.cache().final_layout(node).expect("node laid out");
    Point {
        x: layout.location.x + layout.size.width / 2.0,
        y: layout.location.y + layout.size.height / 2.0,
    }
}

impl DestructiveForm {
    /// 两侧同样声明「删除」为破坏性意图,并在两个按钮上挂点击计数。
    fn declare(&mut self) -> FormHits {
        self.ts
            .engine_mut()
            .set_action_intent(self.ts_delete, Some(ActionIntent::Destructive))
            .unwrap();
        self.engine
            .set_action_intent(self.rust_delete, Some(ActionIntent::Destructive))
            .unwrap();
        let hits = FormHits {
            ts_save: std::rc::Rc::new(std::cell::Cell::new(0)),
            ts_delete: std::rc::Rc::new(std::cell::Cell::new(0)),
            rust_save: std::rc::Rc::new(std::cell::Cell::new(0)),
            rust_delete: std::rc::Rc::new(std::cell::Cell::new(0)),
        };
        let sink = hits.ts_save.clone();
        self.ts
            .engine_mut()
            .add_listener(
                self.ts_save,
                EventType::Click,
                EventPhase::Bubble,
                move |_| sink.set(sink.get() + 1),
            )
            .unwrap();
        let sink = hits.ts_delete.clone();
        self.ts
            .engine_mut()
            .add_listener(
                self.ts_delete,
                EventType::Click,
                EventPhase::Bubble,
                move |_| sink.set(sink.get() + 1),
            )
            .unwrap();
        let sink = hits.rust_save.clone();
        self.engine
            .add_listener(
                self.rust_save,
                EventType::Click,
                EventPhase::Bubble,
                move |_| sink.set(sink.get() + 1),
            )
            .unwrap();
        let sink = hits.rust_delete.clone();
        self.engine
            .add_listener(
                self.rust_delete,
                EventType::Click,
                EventPhase::Bubble,
                move |_| sink.set(sink.get() + 1),
            )
            .unwrap();
        hits
    }

    fn focus(&mut self, delete: bool) {
        let ts_node = if delete { self.ts_delete } else { self.ts_save };
        let rust_node = if delete {
            self.rust_delete
        } else {
            self.rust_save
        };
        self.ts.engine_mut().set_focus(Some(ts_node)).unwrap();
        self.engine.set_focus(Some(rust_node)).unwrap();
    }

    /// 两侧以同一输入各驱动一帧,返回被拦截的默认提交计数。
    fn blocked_on_both(&mut self, input: EngineInput) -> (u32, u32) {
        self.blocked_by(input, input)
    }

    /// 两侧各以自己的输入驱动一帧(指针坐标逐侧换算),返回被拦截的默认提交计数。
    fn blocked_by(&mut self, ts_input: EngineInput, rust_input: EngineInput) -> (u32, u32) {
        let ts = self
            .ts
            .tick_with_inputs(&[ts_input])
            .unwrap()
            .blocked_actions;
        let rust = self
            .engine
            .tick_with_inputs(&ReactiveGraph::new(), self.rust_root, &[rust_input])
            .unwrap()
            .blocked_actions;
        (ts, rust)
    }
}

/// 键盘对拍(M6):破坏性意图节点的默认 Enter/Space 提交在两侧同样被拦截;
/// 主操作节点的默认提交照常激活——空格是激活,不是对按钮内联标签的文本输入。
#[test]
fn destructive_intent_blocks_default_commit_on_both_frontends() {
    let mut form = destructive_form();
    let hits = form.declare();
    form.focus(true);
    for key in [Key::Enter, Key::Space] {
        assert_eq!(
            form.blocked_on_both(key_input(key, false)),
            (1, 1),
            "默认提交在两侧都应被拦截"
        );
    }
    assert_eq!(
        (hits.ts_delete.get(), hits.rust_delete.get()),
        (0, 0),
        "被拦截的提交不派发点击"
    );
    form.focus(false);
    for key in [Key::Enter, Key::Space] {
        assert_eq!(
            form.blocked_on_both(key_input(key, false)),
            (0, 0),
            "主操作的默认提交不拦截"
        );
    }
    assert_eq!(
        (hits.ts_save.get(), hits.rust_save.get()),
        (2, 2),
        "主操作的 Enter 与 Space 在两侧各派发一次点击"
    );
}

/// 指针对拍(M6):显式指针点击破坏性按钮在两侧同样放行(EI-07 只拦默认提交)。
#[test]
fn pointer_click_reaches_destructive_button_on_both_frontends() {
    let mut form = destructive_form();
    let hits = form.declare();
    let ts_at = node_center(&form.ts.engine(), form.ts_delete);
    let rust_at = node_center(&form.engine, form.rust_delete);
    assert_eq!(
        form.blocked_by(click_at(ts_at), click_at(rust_at)),
        (0, 0),
        "指针点击不计入默认提交拦截"
    );
    assert_eq!(
        (hits.ts_delete.get(), hits.rust_delete.get()),
        (1, 1),
        "指针点击在两侧各到达一次"
    );
}

/// 语义面对拍(M6):帧末 @eN 快照在两侧同样带出 `intent: destructive`,
/// 主操作节点不带 `intent` 键。
fn compact_snapshot(engine: &FrameEngine) -> forma_ax::compact::CompactSnapshot {
    forma_ax::compact::render_compact_from(engine.tree(), engine.ax(), None, |n| engine.hit_rect(n))
}

#[test]
fn compact_snapshot_exposes_destructive_intent_on_both_frontends() {
    let mut form = destructive_form();
    let _hits = form.declare();
    // 触发一次帧循环:P7 把意图表发布为语义树镜像。
    form.ts.tick_with_inputs(&[]).unwrap();
    form.engine
        .tick(&ReactiveGraph::new(), form.rust_root)
        .unwrap();
    let ts_engine = form.ts.engine();
    let ts = compact_snapshot(&ts_engine).render();
    drop(ts_engine);
    let rust = compact_snapshot(&form.engine).render();
    for (side, rendered) in [("TS", &ts), ("Rust", &rust)] {
        assert!(
            rendered.contains("name: \"删除\", intent: destructive"),
            "{side} 侧删除按钮应带 intent: destructive:\n{rendered}"
        );
        let save_line = rendered
            .lines()
            .find(|line| line.contains("保存"))
            .expect("保存按钮入快照");
        assert!(
            !save_line.contains("intent"),
            "{side} 侧主操作不带 intent 键:{save_line}"
        );
    }
    let anchors = |engine: &FrameEngine| {
        let mut anchors: Vec<(String, String, ActionIntent)> = compact_snapshot(engine)
            .nodes
            .iter()
            .map(|e| (format!("{:?}", e.role), e.name.clone(), e.intent))
            .collect();
        anchors.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        anchors
    };
    assert_eq!(
        anchors(&form.ts.engine()),
        anchors(&form.engine),
        "两侧 @eN 锚点的角色/名称/意图一致"
    );
}

/// 两侧表单锚点的 `(名称, hit_rect)` 列表(文档序)。
fn anchor_rects(engine: &FrameEngine) -> Vec<(String, Option<[i32; 4]>)> {
    compact_snapshot(engine)
        .nodes
        .iter()
        .map(|entry| (entry.name.clone(), entry.hit_rect))
        .collect()
}

/// 对拍 M7(AX-M11 §5):同一棵表两侧 `hit_rect` 逐项相等,且等于已知几何。
#[test]
fn hit_rect_identical_on_both_frontends() {
    let mut form = destructive_form();
    let _hits = form.declare();
    form.ts.tick_with_inputs(&[]).unwrap();
    form.engine
        .tick(&ReactiveGraph::new(), form.rust_root)
        .unwrap();
    let ts_engine = form.ts.engine();
    let ts = compact_snapshot(&ts_engine).render();
    drop(ts_engine);
    let rust = compact_snapshot(&form.engine).render();
    // 全文逐字一致:匿名根容器在两侧都不进语义树(对拍 M8),表头分母相等。
    assert_eq!(ts, rust, "两侧紧凑快照全文一致");
    // 列布局:padding 10、按钮 100×40、间距 8 → 保存 (10,10),删除 (10,58)。
    let expected = vec![
        ("保存".to_string(), Some([10, 10, 100, 40])),
        ("删除".to_string(), Some([10, 58, 100, 40])),
    ];
    assert_eq!(anchor_rects(&form.ts.engine()), expected, "TS 侧命中矩形");
    assert_eq!(
        anchor_rects(&form.engine),
        expected,
        "Rust 侧命中矩形:\n{rust}"
    );
    assert_eq!(ts.matches("hit_rect: [").count(), 2, "仅交互锚点带矩形");
}

/// 对拍 M7(AX-M11 §5):两侧改根内边距后,`hit_rect` 跟随重排且逐项相等。
#[test]
fn hit_rect_follows_relayout_on_both_frontends() {
    let mut form = destructive_form();
    let _hits = form.declare();
    // TS 侧:updateNode 合并样式(根是脚本里首个创建的节点 → 句柄 1)。
    form.ts
        .eval(r#"forma.updateNode(1, '{"padding":16}')"#)
        .unwrap();
    // Rust 侧:DSL 增量更新就地改写节点。视图是唯一真相,更新视图须带上
    // 意图声明(对应 TS 侧 updateNode 的 intent 属性;否则按 Primary 复位)。
    let view = Element::column(8.0)
        .padding(16.0)
        .width(200.0)
        .height(120.0)
        .push(form_button("保存"))
        .push(form_button("删除").intent(ActionIntent::Destructive));
    forma_rust_dsl::update(
        &mut form.engine,
        &mut form.rust_mounted,
        &View::Element(view),
    )
    .unwrap();
    form.ts.tick_with_inputs(&[]).unwrap();
    form.engine
        .tick(&ReactiveGraph::new(), form.rust_root)
        .unwrap();
    // padding 16:内容高恰为 120-32=88=40+8+40,不触发 flex 收缩。
    let expected = vec![
        ("保存".to_string(), Some([16, 16, 100, 40])),
        ("删除".to_string(), Some([16, 64, 100, 40])),
    ];
    let ts_engine = form.ts.engine();
    assert_eq!(anchor_rects(&ts_engine), expected, "TS 侧重排后的命中矩形");
    assert_eq!(ts_engine.hit_rect(form.ts_save), Some([16, 16, 100, 40]));
    drop(ts_engine);
    assert_eq!(
        anchor_rects(&form.engine),
        expected,
        "Rust 侧重排后的命中矩形"
    );
    assert_eq!(
        form.engine.hit_rect(form.rust_delete),
        Some([16, 64, 100, 40])
    );
    assert!(
        compact_snapshot(&form.engine)
            .render()
            .contains("intent: destructive"),
        "视图内声明的意图经增量更新仍在"
    );
}

/// 对拍 M8(§4 更正):内容超高时两侧 flex 收缩逐项相等。
/// 原记录「DSL 子项 flex_shrink = 0」不成立:反压缩只用于 ScrollView 内容。
#[test]
fn overflow_shrinks_identically_on_both_frontends() {
    let ts = TsRuntime::new(200, 60);
    ts.eval(
        r#"
        const root = forma.createNode("view", '{"width":200,"height":60,"padding":10,"gap":8}');
        for (const name of ["保存", "删除"]) {
            const btn = forma.createNode("button", '{"width":100,"height":40}');
            const label = forma.createNode("text", '{"role":"body","color":6}');
            forma.setText(label, name);
            forma.appendChild(btn, label);
            forma.setAccessible(btn, "button", name);
            forma.appendChild(root, btn);
        }
        if (forma.finish(root) < 0) throw new Error(forma.lastError());
    "#,
    )
    .unwrap();
    ts.tick_with_inputs(&[]).unwrap();
    let mut engine = FrameEngine::new(Size {
        width: 200.0,
        height: 60.0,
    });
    let view = Element::column(8.0)
        .padding(10.0)
        .width(200.0)
        .height(60.0)
        .push(form_button("保存"))
        .push(form_button("删除"));
    let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    // 内容高 40+8+40=88 > 内容区 60-20=40:两个按钮收缩到各自的最小内容高
    // (一行 Body 文本的行高 19.6,对拍 M11 起两侧同源),合计 19.6+8+19.6=47.2 仍超出。
    // 矩形取整后:第一个 10..29.6 → 高 20;第二个 37.6..57.2 → (10, 38) 高 19。
    let expected = vec![
        ("保存".to_string(), Some([10, 10, 100, 20])),
        ("删除".to_string(), Some([10, 38, 100, 19])),
    ];
    let buttons = |engine: &FrameEngine| -> Vec<(String, Option<[i32; 4]>)> {
        anchor_rects(engine)
            .into_iter()
            .filter(|(name, _)| name == "保存" || name == "删除")
            .collect()
    };
    assert_eq!(buttons(&ts.engine()), expected, "TS 侧收缩后的按钮矩形");
    assert_eq!(buttons(&engine), expected, "Rust 侧收缩后的按钮矩形");
    assert_eq!(
        buttons(&ts.engine()),
        buttons(&engine),
        "收缩后的按钮矩形两侧逐值相等"
    );
}

/// 对拍 M8(§3):具名容器在两侧注册面一致——TS `createNode("view", '{"name":…}')`
/// 对应 DSL `Element::new(Generic, 名)`:带名节点的文档序 `(Role, Name)` 相等,
/// 匿名根两侧都不计,紧凑快照全文一致。
#[test]
fn named_containers_register_identically_on_both_frontends() {
    let ts = TsRuntime::new(160, 100);
    ts.eval(
        r#"
        const root = forma.createNode("view", '{"width":160,"height":100}');
        const card = forma.createNode("view", '{"name":"卡片","width":100,"height":60,"padding":8,"gap":8}');
        const title = forma.createNode("text", '{"role":"body","color":6}');
        forma.setText(title, "标题");
        forma.appendChild(card, title);
        forma.appendChild(root, card);
        if (forma.finish(root) < 0) throw new Error(forma.lastError());
    "#,
    )
    .unwrap();
    ts.tick_with_inputs(&[]).unwrap();
    let mut engine = FrameEngine::new(Size {
        width: 160.0,
        height: 100.0,
    });
    let view = Element::column(0.0).width(160.0).height(100.0).push(
        Element::new(Role::Generic, "卡片")
            .direction(Direction::Column)
            .with_gap(8.0)
            .padding(8.0)
            .width(100.0)
            .height(60.0)
            .push(Text::new("标题")),
    );
    let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    // 语义面:带名节点的文档序 (Role, Name) 两侧一致(匿名根不计)。
    let expected = vec![
        (Role::Generic, "卡片".to_string()),
        (Role::Text, "标题".to_string()),
    ];
    let ts_root = ts.node_of_handle(1.0).unwrap();
    assert_eq!(ts_named(&ts, ts_root), expected, "TS 侧带名节点");
    assert_eq!(
        rust_named(&engine, mounted.root),
        expected,
        "Rust 侧带名节点"
    );
    // 紧凑面:两侧快照全文一致(注册面相等 → 表头分母相等)。
    let ts_engine = ts.engine();
    let ts = compact_snapshot(&ts_engine).render();
    drop(ts_engine);
    let rust = compact_snapshot(&engine).render();
    assert_eq!(ts, rust, "两侧紧凑快照全文一致");
    assert!(
        rust.contains("共 0/2 节点"),
        "两侧同为 2 个注册节点:\n{rust}"
    );
}

// 对拍 M10:列表容器的条目数与选中项引用在两侧同构(AX-M13,core-engine §7.3)。
#[test]
fn list_selection_renders_identically_on_both_frontends() {
    let ts = TsRuntime::new(160, 120);
    ts.eval(
        r#"
        const root = forma.createNode("view", '{"width":160,"height":120}');
        const list = forma.createNode(
            "view",
            '{"name":"项目列表","role":"list","width":120,"height":104,"padding":8,"gap":4}',
        );
        const a = forma.createNode(
            "view",
            '{"name":"FormaUI Core","role":"listitem","width":104,"height":24}',
        );
        const b = forma.createNode(
            "view",
            '{"name":"FormaUI Harness","role":"listitem","selected":true,"width":104,"height":24}',
        );
        const c = forma.createNode(
            "view",
            '{"name":"FormaUI Shell","role":"listitem","width":104,"height":24}',
        );
        forma.appendChild(list, a);
        forma.appendChild(list, b);
        forma.appendChild(list, c);
        forma.appendChild(root, list);
        if (forma.finish(root) < 0) throw new Error(forma.lastError());
    "#,
    )
    .unwrap();
    ts.tick_with_inputs(&[]).unwrap();
    let mut engine = FrameEngine::new(Size {
        width: 160.0,
        height: 120.0,
    });
    let list = Element::new(Role::List, "项目列表")
        .direction(Direction::Column)
        .with_gap(4.0)
        .padding(8.0)
        .width(120.0)
        .height(104.0)
        .push(
            Element::new(Role::ListItem, "FormaUI Core")
                .width(104.0)
                .height(24.0),
        )
        .push(
            Element::new(Role::ListItem, "FormaUI Harness")
                .width(104.0)
                .height(24.0)
                .states(AxStates::SELECTED),
        )
        .push(
            Element::new(Role::ListItem, "FormaUI Shell")
                .width(104.0)
                .height(24.0),
        );
    let view = Element::column(0.0).width(160.0).height(120.0).push(list);
    let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    let ts_engine = ts.engine();
    let ts = compact_snapshot(&ts_engine).render();
    drop(ts_engine);
    let rust = compact_snapshot(&engine).render();
    assert_eq!(ts, rust, "两侧紧凑快照全文一致");
    assert!(
        rust.contains(
            "\"@e1\": { role: listbox, name: \"项目列表\", count: 3, selected: \"@e3\" }"
        ),
        "{rust}"
    );
    // 选中子项自身仍带 selected: true(规范样例 L771),引用只是容器侧的定位捷径。
    assert!(
        rust.contains("\"@e3\": { role: option, name: \"FormaUI Harness\", selected: true }"),
        "{rust}"
    );
    assert!(rust.contains("共 4/4 节点"), "{rust}");
}

// 对拍 M14:多选容器的引用数组在两侧同构(AX-M19,规范 §7.3 多选样例)。
#[test]
fn multi_select_list_publishes_identical_references() {
    let ts = TsRuntime::new(160, 120);
    ts.eval(
        r#"
        const root = forma.createNode("view", '{"width":160,"height":120}');
        const list = forma.createNode(
            "view",
            '{"name":"项目列表","role":"list","multiselectable":true,"width":120,"height":104,"padding":8,"gap":4}',
        );
        const a = forma.createNode(
            "view",
            '{"name":"FormaUI Core","role":"listitem","selected":true,"width":104,"height":24}',
        );
        const b = forma.createNode(
            "view",
            '{"name":"FormaUI Harness","role":"listitem","width":104,"height":24}',
        );
        const c = forma.createNode(
            "view",
            '{"name":"FormaUI Shell","role":"listitem","selected":true,"width":104,"height":24}',
        );
        forma.appendChild(list, a);
        forma.appendChild(list, b);
        forma.appendChild(list, c);
        forma.appendChild(root, list);
        if (forma.finish(root) < 0) throw new Error(forma.lastError());
    "#,
    )
    .unwrap();
    ts.tick_with_inputs(&[]).unwrap();
    let mut engine = FrameEngine::new(Size {
        width: 160.0,
        height: 120.0,
    });
    let list = Element::new(Role::List, "项目列表")
        .direction(Direction::Column)
        .with_gap(4.0)
        .padding(8.0)
        .width(120.0)
        .height(104.0)
        .states(AxStates::MULTISELECTABLE)
        .push(
            Element::new(Role::ListItem, "FormaUI Core")
                .width(104.0)
                .height(24.0)
                .states(AxStates::SELECTED),
        )
        .push(
            Element::new(Role::ListItem, "FormaUI Harness")
                .width(104.0)
                .height(24.0),
        )
        .push(
            Element::new(Role::ListItem, "FormaUI Shell")
                .width(104.0)
                .height(24.0)
                .states(AxStates::SELECTED),
        );
    let view = Element::column(0.0).width(160.0).height(120.0).push(list);
    let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    let ts_engine = ts.engine();
    let ts = compact_snapshot(&ts_engine).render();
    drop(ts_engine);
    let rust = compact_snapshot(&engine).render();
    assert_eq!(ts, rust, "两侧紧凑快照全文一致");
    assert!(
        rust.contains("count: 3, selected: [\"@e2\", \"@e4\"], multiselectable: true }"),
        "{rust}"
    );
    assert!(
        rust.contains("\"@e4\": { role: option, name: \"FormaUI Shell\", selected: true }"),
        "{rust}"
    );
    assert!(
        !rust.contains("\"@e3\": { role: option, name: \"FormaUI Harness\", selected"),
        "未选中的子项不带选中位:\n{rust}"
    );
}

// 对拍 M14:选择联动两侧同构——单选列表里后选的顶掉先选的,切到多选后选择累加(AX-M19)。
#[test]
fn selection_linkage_matches_between_frontends() {
    let runtime = TsRuntime::new(160, 120);
    runtime
        .eval(
            r#"
        const root = forma.createNode("view", '{"width":160,"height":120}');
        const list = forma.createNode(
            "view",
            '{"name":"项目列表","role":"list","width":120,"height":104,"padding":8,"gap":4}',
        );
        const a = forma.createNode(
            "view",
            '{"name":"FormaUI Core","role":"listitem","width":104,"height":24}',
        );
        const harness = forma.createNode(
            "view",
            '{"name":"FormaUI Harness","role":"listitem","selected":true,"width":104,"height":24}',
        );
        const c = forma.createNode(
            "view",
            '{"name":"FormaUI Shell","role":"listitem","width":104,"height":24}',
        );
        forma.appendChild(list, a);
        forma.appendChild(list, harness);
        forma.appendChild(list, c);
        forma.appendChild(root, list);
        if (forma.finish(root) < 0) throw new Error(forma.lastError());
        if (forma.updateNode(c, '{"selected":true}') < 0) throw new Error(forma.lastError());
    "#,
        )
        .unwrap();
    runtime.tick_with_inputs(&[]).unwrap();
    let mut engine = FrameEngine::new(Size {
        width: 160.0,
        height: 120.0,
    });
    let list = Element::new(Role::List, "项目列表")
        .direction(Direction::Column)
        .with_gap(4.0)
        .padding(8.0)
        .width(120.0)
        .height(104.0)
        .push(
            Element::new(Role::ListItem, "FormaUI Core")
                .width(104.0)
                .height(24.0),
        )
        .push(
            Element::new(Role::ListItem, "FormaUI Harness")
                .width(104.0)
                .height(24.0),
        )
        .push(
            Element::new(Role::ListItem, "FormaUI Shell")
                .width(104.0)
                .height(24.0)
                .states(AxStates::SELECTED),
        );
    let view = Element::column(0.0).width(160.0).height(120.0).push(list);
    let mut mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    let ts_engine = runtime.engine();
    let ts = compact_snapshot(&ts_engine).render();
    drop(ts_engine);
    let rust = compact_snapshot(&engine).render();
    assert_eq!(ts, rust, "单选联动:两侧紧凑快照全文一致");
    assert!(
        rust.contains("count: 3, selected: \"@e4\" }"),
        "后选的顶掉先选的:\n{rust}"
    );

    // 切到多选:TS 走 updateNode,DSL 走声明更新,两侧选择集一致。
    runtime
        .eval(
            r#"
        if (forma.updateNode(2, '{"multiselectable":true}') < 0) throw new Error(forma.lastError());
        if (forma.updateNode(3, '{"selected":true}') < 0) throw new Error(forma.lastError());
    "#,
        )
        .unwrap();
    runtime.tick_with_inputs(&[]).unwrap();
    let list = Element::new(Role::List, "项目列表")
        .direction(Direction::Column)
        .with_gap(4.0)
        .padding(8.0)
        .width(120.0)
        .height(104.0)
        .states(AxStates::MULTISELECTABLE)
        .push(
            Element::new(Role::ListItem, "FormaUI Core")
                .width(104.0)
                .height(24.0)
                .states(AxStates::SELECTED),
        )
        .push(
            Element::new(Role::ListItem, "FormaUI Harness")
                .width(104.0)
                .height(24.0),
        )
        .push(
            Element::new(Role::ListItem, "FormaUI Shell")
                .width(104.0)
                .height(24.0)
                .states(AxStates::SELECTED),
        );
    let view = Element::column(0.0).width(160.0).height(120.0).push(list);
    update(&mut engine, &mut mounted, &View::Element(view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    let ts_engine = runtime.engine();
    let ts = compact_snapshot(&ts_engine).render();
    drop(ts_engine);
    let rust = compact_snapshot(&engine).render();
    assert_eq!(ts, rust, "多选联动:两侧紧凑快照全文一致");
    assert!(
        rust.contains("selected: [\"@e2\", \"@e4\"], multiselectable: true }"),
        "{rust}"
    );
}

// 对拍 M9:语义容器(列表与子项)两侧都进紧凑锚点,渲染全文一致(规范 §7.3 样例的 listbox 条目)。
#[test]
fn semantic_containers_render_identically_on_both_frontends() {
    let ts = TsRuntime::new(160, 120);
    ts.eval(
        r#"
        const root = forma.createNode("view", '{"width":160,"height":120}');
        const list = forma.createNode("view", '{"name":"项目列表","width":120,"height":80,"padding":8,"gap":4}');
        forma.setAccessible(list, "list", "项目列表");
        const a = forma.createNode("view", '{"name":"FormaUI Core","width":104,"height":24}');
        forma.setAccessible(a, "listitem", "FormaUI Core");
        const b = forma.createNode("view", '{"name":"Forma Harness","width":104,"height":24}');
        forma.setAccessible(b, "listitem", "Forma Harness");
        forma.appendChild(list, a);
        forma.appendChild(list, b);
        forma.appendChild(root, list);
        if (forma.finish(root) < 0) throw new Error(forma.lastError());
    "#,
    )
    .unwrap();
    ts.tick_with_inputs(&[]).unwrap();
    let mut engine = FrameEngine::new(Size {
        width: 160.0,
        height: 120.0,
    });
    let list = Element::new(Role::List, "项目列表")
        .direction(Direction::Column)
        .with_gap(4.0)
        .padding(8.0)
        .width(120.0)
        .height(80.0)
        .push(
            Element::new(Role::ListItem, "FormaUI Core")
                .width(104.0)
                .height(24.0),
        )
        .push(
            Element::new(Role::ListItem, "Forma Harness")
                .width(104.0)
                .height(24.0),
        );
    let view = Element::column(0.0).width(160.0).height(120.0).push(list);
    let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    let ts_engine = ts.engine();
    let ts = compact_snapshot(&ts_engine).render();
    drop(ts_engine);
    let rust = compact_snapshot(&engine).render();
    assert_eq!(ts, rust, "两侧紧凑快照全文一致");
    assert!(
        rust.contains("\"@e1\": { role: listbox, name: \"项目列表\", count: 2 }"),
        "{rust}"
    );
    assert!(
        rust.contains("role: option, name: \"FormaUI Core\""),
        "{rust}"
    );
    assert!(rust.contains("共 3/3 节点"), "{rust}");
}

/// 对拍 M12(AX-M17 详设 §3):同一棵带折行文本的树,两端切换
/// `text_scale: 1.5` 后叶子矩形逐值相等、像素逐字节相等,且确实发生了重排。
#[test]
fn text_scale_reflows_both_frontends_identically() {
    const TEXT: &str = "倍率重排验证文字";
    let ts = TsRuntime::new(100, 160);
    ts.eval(
        r#"
        const root = forma.createNode("view", '{"width":100,"height":160}');
        const body = forma.createNode("text", '{"role":"body","color":3,"width":60}');
        forma.setText(body, "倍率重排验证文字");
        forma.appendChild(root, body);
        if (forma.finish(root) < 0) throw new Error(forma.lastError());
    "#,
    )
    .unwrap();
    let ts_body = ts.node_of_handle(2.0).unwrap();
    let ts_first = ts.render().unwrap();

    let tokens = DefaultPack.tokens();
    let mut engine = FrameEngine::new(Size {
        width: 100.0,
        height: 160.0,
    });
    engine.set_backend(Box::new(CpuBackend::new(100, 160)));
    // DSL 的 Text 没有尺寸入参:用 60 宽的匿名容器约束折行宽度。
    let view = Element::column(0.0).width(100.0).height(160.0).push(
        Element::column(0.0)
            .width(60.0)
            .push(Text::new(TEXT).color(tokens.colors.text)),
    );
    let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    let rs_body = engine
        .leaf_texts()
        .keys()
        .into_iter()
        .next()
        .expect("DSL 文本叶子应存在");

    let ts_before = ts.engine().hit_rect(ts_body).unwrap();
    let rs_before = engine.hit_rect(rs_body).unwrap();
    assert_eq!(ts_before, rs_before, "切换倍率前两端文本矩形应一致");
    assert!(
        ts_first.rgba == engine.capture_rgba().unwrap().rgba,
        "切换倍率前两端像素应逐字节相等"
    );

    let scaled = AdaptiveEnvironment {
        text_scale: 1.5,
        ..AdaptiveEnvironment::default()
    };
    let ts_root = ts.root_node().unwrap();
    ts.engine_mut()
        .set_adaptive_environment(scaled.clone())
        .unwrap();
    ts.engine_mut()
        .tick(&ReactiveGraph::new(), ts_root)
        .unwrap();
    engine.set_adaptive_environment(scaled).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();

    let ts_after = ts.engine().hit_rect(ts_body).unwrap();
    let rs_after = engine.hit_rect(rs_body).unwrap();
    assert_eq!(ts_after, rs_after, "切换倍率后两端文本矩形应一致");
    assert_eq!(ts_after[2], ts_before[2], "定宽叶子的宽度不应随倍率变化");
    assert!(
        ts_after[3] > ts_before[3],
        "倍率 1.5 应放大字号并增加折行:{ts_before:?} → {ts_after:?}"
    );
    assert!(
        ts.engine_mut().capture_rgba().unwrap().rgba == engine.capture_rgba().unwrap().rgba,
        "切换倍率后两端像素应逐字节相等"
    );
    assert_ne!(ts_before, ts_after, "倍率切换必须真的触发了重排");
}

/// 对拍 M13(E-M8):环境切换驱动令牌重解析。两端切高对比后像素逐字节一致,
/// 且与切换前不同:绑了角色的底色与墨色随令牌集变化,字面色表不被改写。
#[test]
fn environment_switch_recolors_both_frontends_identically() {
    let ts = TsRuntime::new(120, 80);
    ts.eval(
        r#"
        const root = forma.createNode("view", '{"width":120,"height":80,"padding":10,"background":0}');
        const btn = forma.createNode("button", '{"width":100,"height":40,"background":5}');
        const label = forma.createNode("text", '{"role":"body","color":6}');
        forma.setText(label, "确认");
        forma.appendChild(btn, label);
        forma.setAccessible(btn, "button", "确认");
        forma.appendChild(root, btn);
        if (forma.finish(root) < 0) throw new Error(forma.lastError());
    "#,
    )
    .unwrap();
    let ts_before = ts.render().unwrap();

    let tokens = DefaultPack.tokens();
    let mut engine = FrameEngine::new(Size {
        width: 120.0,
        height: 80.0,
    });
    engine.set_backend(Box::new(CpuBackend::new(120, 80)));
    let view = Element::column(0.0)
        .padding(10.0)
        .width(120.0)
        .height(80.0)
        .fill(tokens.colors.background)
        .push(Button::new("确认").to_element().width(100.0).height(40.0));
    let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    let rs_before = engine.capture_rgba().unwrap();

    assert_eq!(engine.color_role(mounted.root), Some(ColorRole::Background));
    assert!(
        ts_before.rgba == rs_before.rgba,
        "切换前两端像素应逐字节相等:{:?}",
        first_diff(&ts_before, &rs_before)
    );
    assert!(
        count_pixels(&rs_before, tokens.colors.background) > 0,
        "切换前根节点是默认底色"
    );

    let high = AdaptiveEnvironment {
        contrast_mode: ContrastMode::High,
        ..AdaptiveEnvironment::default()
    };
    let ts_root = ts.root_node().unwrap();
    // 令牌重解析属于组合根(引擎不依赖设计层;ax 的 `set_adaptive_env` 是参考实现)。
    let high_tokens = resolve_tokens(&DefaultPack, MaterialTier::HighContrast);
    ts.engine_mut()
        .set_adaptive_environment(high.clone())
        .unwrap();
    ts.engine_mut().set_resolved_tokens(high_tokens);
    ts.engine_mut()
        .tick(&ReactiveGraph::new(), ts_root)
        .unwrap();
    engine.set_adaptive_environment(high).unwrap();
    engine.set_resolved_tokens(high_tokens);
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();

    let ts_after = ts.engine_mut().capture_rgba().unwrap();
    let rs_after = engine.capture_rgba().unwrap();
    let high_background = high_tokens.get(ColorRole::Background);
    assert_ne!(
        high_background, tokens.colors.background,
        "高对比底色应不同于默认"
    );
    assert!(
        count_pixels(&ts_after, high_background) > 0,
        "TS 侧根节点应取到高对比底色"
    );
    assert!(
        count_pixels(&rs_after, high_background) > 0,
        "Rust 侧根节点应取到高对比底色"
    );
    assert!(
        first_diff(&ts_before, &ts_after).is_some(),
        "切换必须真的改变 TS 侧像素"
    );
    assert!(
        first_diff(&rs_before, &rs_after).is_some(),
        "切换必须真的改变 Rust 侧像素"
    );
    assert!(
        first_diff(&ts_after, &rs_after).is_none(),
        "切换后两端像素应逐字节一致:{:?}",
        first_diff(&ts_after, &rs_after)
    );
    assert_eq!(
        engine.color(mounted.root),
        Some(tokens.colors.background),
        "字面色表不被改写(切回标准对比即还原)"
    );
}

/// 对拍 M14(E-M9):表面材质两端同构。TS `surface` 属性与 DSL `.surface(...)`
/// 解析出同一份材质;默认档两侧像素逐字节一致,Scrim 遮罩 alpha 恒为内核常量,
/// 环境档变化后按新档重绑,两端仍逐字节一致。
#[test]
fn surface_materials_render_identically_on_both_frontends() {
    let ts = TsRuntime::new(120, 80);
    ts.eval(
        r#"
        const scrim = forma.createNode("view", '{"width":60,"height":80,"surface":"scrim"}');
        const card = forma.createNode("view", '{"width":60,"height":80,"surface":"elevated"}');
        const root = forma.createNode("view", '{"width":120,"height":80,"direction":"row"}');
        forma.appendChild(root, scrim);
        forma.appendChild(root, card);
        if (forma.finish(root) < 0) throw new Error(forma.lastError());
    "#,
    )
    .unwrap();
    // TS 宿主只在创建时绑定;对拍里环境切换后与 DSL 侧做同样的手动重绑。
    let ts_root = ts.root_node().unwrap();
    let tier = material_tier(&ts.engine_mut().adaptive_environment());
    let ts_children: Vec<forma_kernel::NodeId> = ts.engine_mut().tree().children(ts_root).unwrap();
    rebind_materials(&mut ts.engine_mut(), &ts_children, tier);
    ts.engine_mut()
        .tick(&ReactiveGraph::new(), ts_root)
        .unwrap();
    let ts_before = ts.engine_mut().capture_rgba().unwrap();

    let mut engine = FrameEngine::new(Size {
        width: 120.0,
        height: 80.0,
    });
    engine.set_backend(Box::new(CpuBackend::new(120, 80)));
    let view = Element::row(0.0)
        .width(120.0)
        .height(80.0)
        .push(
            Element::row(0.0)
                .width(60.0)
                .height(80.0)
                .surface(forma_design::SurfaceRole::Scrim),
        )
        .push(
            Element::row(0.0)
                .width(60.0)
                .height(80.0)
                .surface(forma_design::SurfaceRole::Elevated),
        );
    let mounted = mount(&mut engine, None, &View::Element(view)).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    let rs_before = engine.capture_rgba().unwrap();

    let rs_children: Vec<forma_kernel::NodeId> = engine.tree().children(mounted.root).unwrap();

    assert!(
        first_diff(&ts_before, &rs_before).is_none(),
        "默认档两端像素应逐字节一致:{:?}",
        first_diff(&ts_before, &rs_before)
    );
    // Scrim 遮罩 alpha 是内核常量,不随环境滑块变化(两侧同值)。
    assert_eq!(
        ts.engine_mut().surface_fill_alpha(ts_children[0]),
        forma_kernel::SCRIM_ALPHA
    );
    assert_eq!(
        engine.surface_fill_alpha(rs_children[0]),
        forma_kernel::SCRIM_ALPHA
    );
    // Elevated 无遮罩:整片不透明。
    assert_eq!(ts.engine_mut().surface_fill_alpha(ts_children[1]), 1.0);

    // 档位变化(切高对比)后重绑,两端仍一致;Elevated 底色随档解析出 hc.elevated。
    let env = AdaptiveEnvironment {
        contrast_mode: ContrastMode::High,
        ..AdaptiveEnvironment::default()
    };
    let high_tokens = resolve_tokens(&DefaultPack, MaterialTier::HighContrast);
    ts.engine_mut()
        .set_adaptive_environment(env.clone())
        .unwrap();
    ts.engine_mut().set_resolved_tokens(high_tokens);
    engine.set_adaptive_environment(env.clone()).unwrap();
    engine.set_resolved_tokens(high_tokens);
    let new_tier = material_tier(&env);
    rebind_materials(&mut ts.engine_mut(), &ts_children, new_tier);
    rebind_materials(&mut engine, &rs_children, new_tier);
    ts.engine_mut()
        .tick(&ReactiveGraph::new(), ts_root)
        .unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();

    let ts_after = ts.engine_mut().capture_rgba().unwrap();
    let rs_after = engine.capture_rgba().unwrap();
    assert!(
        first_diff(&ts_before, &ts_after).is_some(),
        "档位变化必须真的改变 TS 侧像素(Elevated 底色随档解析)"
    );
    assert!(
        first_diff(&ts_after, &rs_after).is_none(),
        "重绑后两端像素应逐字节一致:{:?}",
        first_diff(&ts_after, &rs_after)
    );
}

/// 把一批节点的表面材质按当前档位重解析(E-M9:宿主只在创建时绑定,
/// 环境切换后的重绑是组合根职责,两端用同一份设计层结果)。
fn rebind_materials(engine: &mut FrameEngine, nodes: &[forma_kernel::NodeId], tier: MaterialTier) {
    for node in nodes {
        let Some(role) = engine.surface_role(*node) else {
            continue;
        };
        let design_role = match role {
            forma_kernel::SurfaceRole::Canvas => forma_design::SurfaceRole::Canvas,
            forma_kernel::SurfaceRole::Elevated => forma_design::SurfaceRole::Elevated,
            forma_kernel::SurfaceRole::Chrome => forma_design::SurfaceRole::Chrome,
            forma_kernel::SurfaceRole::Transient => forma_design::SurfaceRole::Transient,
            forma_kernel::SurfaceRole::Scrim => forma_design::SurfaceRole::Scrim,
        };
        let material = resolve_material(&DefaultPack, design_role, tier);
        engine.bind_surface_material(*node, Some(material));
    }
}
