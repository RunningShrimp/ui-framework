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
use forma_engine::EngineInput;
use forma_engine::FrameEngine;
use forma_kernel::{
    AxStates, EventPhase, EventType, InputSource, Key, NodeId, PixelBuffer, ReactiveGraph, Role,
};
use forma_layout::{Overflow, Point, Size};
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
        if !s.states.is_empty() {
            engine.ax.update_states(s.node, s.states)?;
        }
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
    let rust_content = engine.tree.children(rust_root).unwrap()[0];
    engine.styles.get_mut(&rust_root).unwrap().overflow = Point {
        x: Overflow::Hidden,
        y: Overflow::Hidden,
    };
    engine.styles.get_mut(&rust_content).unwrap().flex_shrink = 0.0;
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

    let ts_scroll = runtime.engine().scroll.get(&ts_root).copied();
    let rust_scroll = engine.scroll.get(&rust_root).copied();
    assert_eq!(ts_scroll, Some(40.0), "TS 侧滚轮 40px 应产生 40px 偏移");
    assert_eq!(rust_scroll, Some(40.0), "Rust 侧滚轮 40px 应产生 40px 偏移");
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
        .ax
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
    engine.ax.set_focus(Some(rust_btn)).unwrap();

    assert_eq!(runtime.engine().ax.focus(), Some(ts_btn));
    assert_eq!(engine.ax.focus(), Some(rust_btn));
    // 两侧焦点节点的语义身份一致(Role + Name)。
    let ts_role = runtime.engine().ax.role(ts_btn).unwrap();
    let ts_name = runtime.engine().ax.name(ts_btn).unwrap();
    let rs_role = engine.ax.role(rust_btn).unwrap();
    let rs_name = engine.ax.name(rust_btn).unwrap();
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
        .ax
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
    engine.bus.arm_approval_shield([rust_btn]);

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
    engine.ax.focus().and_then(|n| engine.ax.name(n).ok())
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
        .ax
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
            .bus
            .add_listener(ts_b, EventType::Click, EventPhase::Target, move |_| {
                hits.set(hits.get() + 1);
            })
            .unwrap();
    }
    {
        let hits = rs_hits.clone();
        engine
            .bus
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
            .ax
            .focus()
            .and_then(|n| runtime.engine().ax.name(n).ok())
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
        if let (Ok(role), Ok(name)) = (engine.ax.role(node), engine.ax.name(node))
            && role.is_interactive()
            && !name.is_empty()
        {
            let bits = engine.ax.states(node).map(|s| s.bits()).unwrap_or(0);
            out.push((role, name, bits));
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
        .ax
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
    engine.backend = Box::new(CpuBackend::new(160, 100));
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
    engine.ax.set_focus(Some(rust_btn)).unwrap();
    engine.tick(&ReactiveGraph::new(), mounted.root).unwrap();
    let rs = engine.capture_rgba().unwrap();

    // 诊断落盘(像素对拍产物,可人工查看)。
    let dir = std::path::Path::new("target/parity-m5");
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("ts.png"), forma_render::encode_png(&ts).unwrap()).unwrap();
    std::fs::write(dir.join("rs.png"), forma_render::encode_png(&rs).unwrap()).unwrap();
    // 焦点环颜色由引擎统一提供(两端共用同一 P5 场景生成器)。
    let ring = engine.focus_ring_color;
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
