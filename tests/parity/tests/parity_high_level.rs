//! `SPEC-02-AC10`:高层 `FormaTS`(`defineView`/`h`/`signal`/`onTrigger`)与 `forma-rust-dsl`
//! 端到端对拍测试(全部经统一 `UiCommand` IR 与 `UiCommandExecutor` 执行)。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_design::dlp::DefaultPack;
use forma_design::primitives::MaterialTier;
use forma_design::resolve_tokens;
use forma_kernel::{AxStates, ColorRole, EventType, InputSource, Key, NodeId, ReactiveGraph, Role};
use forma_layout::{Point, Size};
use forma_render::CpuBackend;
use forma_runtime::{EngineInput, FrameEngine};
use forma_runtime_ts::TsRuntime;
use forma_rust_dsl::prelude::*;
use forma_rust_dsl::{Align, Justify};

fn named_preorder(engine: &FrameEngine, root: NodeId) -> Vec<(Role, String, AxStates)> {
    fn walk(engine: &FrameEngine, node: NodeId, out: &mut Vec<(Role, String, AxStates)>) {
        if let (Ok(role), Ok(name)) = (engine.ax().role(node), engine.ax().name(node))
            && !name.is_empty()
        {
            let states = engine.ax().states(node).ok().unwrap_or_default();
            out.push((role, name, states));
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

fn key_input(key: Key) -> EngineInput {
    EngineInput {
        event_type: EventType::KeyDown,
        source: InputSource::Human,
        at: Point { x: 0.0, y: 0.0 },
        delta: 0.0,
        key: Some(key),
        shift: false,
    }
}

fn ts_runtime(width: u16, height: u16) -> TsRuntime {
    TsRuntime::with_backend(width, height, Box::new(CpuBackend::new(width, height)))
}

fn rust_engine(width: u16, height: u16) -> FrameEngine {
    let mut engine = FrameEngine::new(Size {
        width: f32::from(width),
        height: f32::from(height),
    });
    engine.set_backend(Box::new(CpuBackend::new(width, height)));
    engine
}

#[test]
fn parity_dynamic_button_label_updates_text_and_ax_name() {
    let ts = ts_runtime(240, 120);
    ts.eval(
        r#"
        globalThis.renderCount = 0;
        globalThis.app = FormaTS.defineView({
            state: () => ({ count: 0 }),
            render: (vm) => {
                globalThis.renderCount += 1;
                const label = "Run #" + vm.state.count.value;
                return FormaTS.h(
                    "view",
                    { width: 240, height: 120, padding: 12, background: 0 },
                    FormaTS.h("button", {
                        key: "btn",
                        label: label,
                        width: 140,
                        height: 40,
                        background: 5,
                        onTrigger: () => { vm.state.count.value += 1; },
                    })
                );
            },
        });
        if (app.mount() < 0) throw new Error(forma.lastError());
        if (globalThis.renderCount !== 1) {
            throw new Error("expected single initial render, got " + globalThis.renderCount);
        }
        "#,
    )
    .unwrap();
    let ts_root = ts.root_node().unwrap();
    let _ = ts.render().unwrap();

    // Rust DSL equivalent.
    let mut rs = rust_engine(240, 120);
    let graph = ReactiveGraph::new();
    let tokens = DefaultPack.tokens();
    let make_rs = |count: u32| -> View {
        Element::column(0.0)
            .padding(12.0)
            .fill(tokens.colors.background)
            .width(240.0)
            .height(120.0)
            .push(
                Element::new(Role::Button, format!("Run #{count}"))
                    .key("btn")
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .width(140.0)
                    .height(40.0)
                    .fill(tokens.colors.accent)
                    .push(Text::new(format!("Run #{count}")).color(tokens.colors.on_accent)),
            )
            .into()
    };
    let mut mounted = mount(&mut rs, None, &make_rs(0)).unwrap();
    sync_semantics(&mut rs, &mounted.semantics).unwrap();
    rs.tick(&graph, mounted.root).unwrap();

    // Initial semantics match identically (button AX name + child text).
    assert_eq!(
        named_preorder(&ts.engine(), ts_root),
        named_preorder(&rs, mounted.root)
    );

    // Trigger button via keyboard Tab + Enter -> CommandId invokes onTrigger directly!
    ts.tick_with_inputs(&[key_input(Key::Tab), key_input(Key::Enter)])
        .unwrap();
    assert_eq!(ts.dispatch_actions().unwrap(), 1);
    ts.eval("if (app.state.count.value !== 1) throw new Error('count=' + app.state.count.value);")
        .unwrap();
    ts.eval("if (globalThis.renderCount !== 2) throw new Error('renderCount=' + globalThis.renderCount);")
        .unwrap();
    let _ = ts.render().unwrap();

    update(&mut rs, &mut mounted, &make_rs(1)).unwrap();
    sync_semantics(&mut rs, &mounted.semantics).unwrap();
    rs.tick(&graph, mounted.root).unwrap();

    // BOTH visible text AND button AX name updated identically on Rust & TS!
    let ts_sem = named_preorder(&ts.engine(), ts_root);
    let rs_sem = named_preorder(&rs, mounted.root);
    assert_eq!(ts_sem, rs_sem);
    assert_eq!(ts_sem[0].0, Role::Button);
    assert_eq!(ts_sem[0].1, "Run #1");
    assert_eq!(ts_sem[1].0, Role::Text);
    assert_eq!(ts_sem[1].1, "Run #1");
}

#[test]
fn parity_dynamic_checked_disabled_value_update() {
    let ts = ts_runtime(260, 160);
    ts.eval(
        r#"
        globalThis.app = FormaTS.defineView({
            state: () => ({ checked: false, disabled: false, value: "alpha" }),
            render: (vm) => FormaTS.h(
                "view",
                { width: 260, height: 160, padding: 12, gap: 8, background: 0 },
                FormaTS.h("checkbox", {
                    key: "chk",
                    name: "Sync",
                    checked: vm.state.checked.value,
                    disabled: vm.state.disabled.value,
                }),
                FormaTS.h("input", {
                    key: "inp",
                    name: "Name",
                    value: vm.state.value.value,
                    disabled: vm.state.disabled.value,
                })
            ),
        });
        if (app.mount() < 0) throw new Error(forma.lastError());
        "#,
    )
    .unwrap();

    let mut rs = rust_engine(260, 160);
    let graph = ReactiveGraph::new();
    let tokens = DefaultPack.tokens();
    let make_rs = |checked: bool, disabled: bool, value: &str| -> View {
        Element::column(8.0)
            .padding(12.0)
            .fill(tokens.colors.background)
            .width(260.0)
            .height(160.0)
            .push(
                Checkbox::new("Sync")
                    .key("chk")
                    .checked(checked)
                    .disabled(disabled),
            )
            .push(Input::new("Name", value).key("inp").disabled(disabled))
            .into()
    };
    let mut mounted = mount(&mut rs, None, &make_rs(false, false, "alpha")).unwrap();
    sync_semantics(&mut rs, &mounted.semantics).unwrap();
    rs.tick(&graph, mounted.root).unwrap();
    let _ = ts.render().unwrap();

    assert_eq!(
        named_preorder(&ts.engine(), ts.root_node().unwrap()),
        named_preorder(&rs, mounted.root)
    );

    // Flip checked=true, disabled=true, value="beta" dynamically.
    ts.eval(
        r#"
        app.state.checked.value = true;
        app.state.disabled.value = true;
        app.state.value.value = "beta";
        "#,
    )
    .unwrap();
    update(&mut rs, &mut mounted, &make_rs(true, true, "beta")).unwrap();
    sync_semantics(&mut rs, &mounted.semantics).unwrap();
    rs.tick(&graph, mounted.root).unwrap();
    let _ = ts.render().unwrap();

    let ts_sem = named_preorder(&ts.engine(), ts.root_node().unwrap());
    let rs_sem = named_preorder(&rs, mounted.root);
    assert_eq!(ts_sem, rs_sem);
    assert!(ts_sem[0].2.intersects(AxStates::CHECKED));
    assert!(ts_sem[0].2.intersects(AxStates::DISABLED));
    assert!(ts_sem[2].2.intersects(AxStates::DISABLED));
    assert_eq!(ts_sem[3].1, "beta");
}

#[test]
fn parity_keyed_reorder_reuses_node_ids_and_order() {
    let ts = ts_runtime(320, 120);
    ts.eval(
        r#"
        globalThis.app = FormaTS.defineView({
            state: () => ({ reordered: false }),
            render: (vm) => {
                const keys = vm.state.reordered.value
                    ? ["hasOwnProperty", "toString", "constructor"]
                    : ["toString", "constructor", "hasOwnProperty"];
                return FormaTS.h(
                    "view",
                    { width: 320, height: 120, direction: "row", gap: 8, background: 0 },
                    ...keys.map((k) => FormaTS.h("text", { key: k, role: "body", text: k }))
                );
            },
        });
        if (app.mount() < 0) throw new Error(forma.lastError());
        "#,
    )
    .unwrap();
    let ts_root = ts.root_node().unwrap();
    let ts_before = ts.engine().tree().children(ts_root).unwrap();

    let mut rs = rust_engine(320, 120);
    let make_rs = |reordered: bool| -> View {
        let keys = if reordered {
            ["hasOwnProperty", "toString", "constructor"]
        } else {
            ["toString", "constructor", "hasOwnProperty"]
        };
        let mut row = Element::row(8.0).width(320.0).height(120.0);
        for k in keys {
            row = row.push(Text::new(k).key(k));
        }
        row.into()
    };
    let mut mounted = mount(&mut rs, None, &make_rs(false)).unwrap();
    sync_semantics(&mut rs, &mounted.semantics).unwrap();
    let rs_before = rs.tree().children(mounted.root).unwrap();

    ts.eval("app.state.reordered.value = true;").unwrap();
    update(&mut rs, &mut mounted, &make_rs(true)).unwrap();
    sync_semantics(&mut rs, &mounted.semantics).unwrap();

    let ts_after = ts.engine().tree().children(ts_root).unwrap();
    let rs_after = rs.tree().children(mounted.root).unwrap();

    // Both frontends MUST reuse exact NodeIds across reorder (including prototype keys!).
    assert_eq!(ts_after, vec![ts_before[2], ts_before[0], ts_before[1]]);
    assert_eq!(rs_after, vec![rs_before[2], rs_before[0], rs_before[1]]);
    assert_eq!(
        named_preorder(&ts.engine(), ts_root),
        named_preorder(&rs, mounted.root)
    );
}

#[test]
fn parity_1000_cycle_mount_unmount_zero_leak_both_frontends() {
    // TS side: 1,000 cycles of defineView mount -> signal update -> unmount.
    let ts = ts_runtime(240, 120);
    let ts_baseline = ts.engine().table_counts();
    ts.eval(
        r#"
        for (let i = 0; i < 1000; i += 1) {
            const view = FormaTS.defineView({
                state: () => ({ n: i }),
                render: (vm) => FormaTS.h(
                    "view",
                    { width: 240, height: 120, background: 0 },
                    FormaTS.h("button", {
                        key: "b",
                        label: "Go " + vm.state.n.value,
                        onTrigger: () => { vm.state.n.value += 1; },
                    })
                ),
            });
            view.mount();
            view.state.n.value = i + 1;
            view.unmount();
        }
        "#,
    )
    .unwrap();
    assert_eq!(
        ts.engine().table_counts(),
        ts_baseline,
        "TS 1,000 mount/update/unmount cycles must leak zero table entries"
    );

    // Rust side: 1,000 cycles of mount -> update -> unmount.
    let mut rs = rust_engine(240, 120);
    let rs_baseline = rs.table_counts();
    let graph = ReactiveGraph::new();
    for i in 0..1000 {
        let mut mounted =
            mount(&mut rs, None, &View::from(Button::new(format!("Go {i}")))).unwrap();
        sync_semantics(&mut rs, &mounted.semantics).unwrap();
        rs.tick(&graph, mounted.root).unwrap();
        update(
            &mut rs,
            &mut mounted,
            &View::from(Button::new(format!("Go {}", i + 1))),
        )
        .unwrap();
        sync_semantics(&mut rs, &mounted.semantics).unwrap();
        rs.tick(&graph, mounted.root).unwrap();
        unmount(&mut rs, mounted).unwrap();
    }
    assert_eq!(
        rs.table_counts(),
        rs_baseline,
        "Rust 1,000 mount/update/unmount cycles must leak zero table entries"
    );
}

#[test]
fn parity_dlp_theme_switch_high_level() {
    let ts = ts_runtime(200, 100);
    ts.eval(
        r#"
        globalThis.app = FormaTS.defineView({
            state: () => ({}),
            render: () => FormaTS.h(
                "view",
                { width: 200, height: 100, padding: 10, background: 0 },
                FormaTS.h("button", {
                    key: "btn",
                    label: "Theme",
                    width: 120,
                    height: 40,
                    background: 5,
                    color: 6,
                })
            ),
        });
        if (app.mount() < 0) throw new Error(forma.lastError());
        "#,
    )
    .unwrap();
    let ts_default = ts.render().unwrap();

    let mut rs = rust_engine(200, 100);
    let graph = ReactiveGraph::new();
    let tokens = DefaultPack.tokens();
    let view: View = Element::column(0.0)
        .padding(10.0)
        .fill(tokens.colors.background)
        .width(200.0)
        .height(100.0)
        .push(
            Element::new(Role::Button, "Theme")
                .key("btn")
                .align(Align::Center)
                .justify(Justify::Center)
                .width(120.0)
                .height(40.0)
                .fill(tokens.colors.accent)
                .radii([8.0; 4])
                .push(Text::new("Theme").color(tokens.colors.on_accent)),
        )
        .into();
    let mounted = mount(&mut rs, None, &view).unwrap();
    sync_semantics(&mut rs, &mounted.semantics).unwrap();
    rs.tick(&graph, mounted.root).unwrap();
    let rs_default = rs.capture_rgba().unwrap();
    assert_eq!(ts_default.rgba, rs_default.rgba, "default DLP pixel parity");

    // Switch BOTH frontends to HighContrast resolved token set!
    let high_contrast = resolve_tokens(&DefaultPack, MaterialTier::HighContrast);
    assert_ne!(
        high_contrast.get(ColorRole::Accent),
        tokens.colors.accent,
        "HighContrast accent differs from DefaultPack"
    );
    ts.engine_mut().set_resolved_tokens(high_contrast);
    rs.set_resolved_tokens(high_contrast);

    let ts_hc = ts.render().unwrap();
    rs.tick(&graph, mounted.root).unwrap();
    let rs_hc = rs.capture_rgba().unwrap();
    assert_ne!(
        ts_default.rgba, ts_hc.rgba,
        "theme switch must repaint pixels"
    );
    assert_eq!(
        ts_hc.rgba, rs_hc.rgba,
        "HighContrast DLP theme switch must match byte-for-byte on Rust & TS"
    );
}
