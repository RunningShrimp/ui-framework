//! Forma-TS 运行时 M1(QuickJS 嵌入式宿主;Bootstrap 层,ADR-001 §3/ADR-004)。
//!
//! 提供 Forma-TS 组件脚本的最小执行面:宿主函数把 JS 侧组件树操作
//! 映射到内核保留树 + 布局样式 + 文本载荷,`render()` 驱动 P0–P7
//! 单帧闭环并回读像素。M1 不含 JS 信号桥(AX-M4 由引擎 `tick_with_inputs`
//! 承担),宿主 API 见 [`bridge`] 模块文档。

pub mod bridge;

pub use bridge::{BridgeState, MAX_JS_NODES, TsRuntime};

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn quickjs_embeds_and_evaluates_arithmetic() {
        let runtime = TsRuntime::new(64, 48);
        runtime
            .eval("if (1 + 1 !== 2) throw new Error('math broke');")
            .unwrap();
    }

    #[test]
    fn js_reactive_diamond_publishes_one_settled_result_per_write() {
        TsRuntime::new(64, 48)
            .eval(
                r#"
                const {signal, computed, effect} = FormaTS;
                const n = signal(0);
                const left = computed(() => n.get() + 1);
                const right = computed(() => n.get() + 2);
                const sum = computed(() => left.get() + right.get());
                const seen = [];
                effect(() => seen.push(sum.get()));
                n.set(2);
                if (seen.join() !== "3,7") throw new Error("observed " + seen);
                "#,
            )
            .unwrap();
    }

    #[test]
    fn js_reactive_view_renders_once_per_derived_change() {
        TsRuntime::new(64, 48)
            .eval(
                r#"
                const n = FormaTS.signal(0);
                const label = FormaTS.computed(() => "count " + n.get());
                const rendered = [];
                const view = FormaTS.defineView({
                  render() {
                    rendered.push(label.get());
                    return FormaTS.h("text", {text: label.get()});
                  }
                });
                view.mount();
                rendered.length = 0;
                n.set(1);
                if (rendered.join() !== "count 1") throw new Error("rendered " + rendered);
                "#,
            )
            .unwrap();
    }

    #[test]
    fn js_reactive_branch_replaces_old_dependencies() {
        TsRuntime::new(64, 48)
            .eval(
                r#"
                const {signal, computed, effect} = FormaTS;
                const pickA = signal(true), a = signal("a"), b = signal("b");
                const selected = computed(() => (pickA.get() ? a : b).get());
                const seen = [];
                effect(() => seen.push(selected.get()));
                pickA.set(false);
                a.set("inactive");
                b.set("active");
                if (seen.join() !== "a,b,active") throw new Error("observed " + seen);
                "#,
            )
            .unwrap();
    }

    #[test]
    fn js_reactive_unchanged_derivation_skips_downstream_effect() {
        TsRuntime::new(64, 48)
            .eval(
                r#"
                const {signal, computed, effect} = FormaTS;
                const number = signal(0);
                const odd = computed(() => number.get() % 2);
                const seen = [];
                effect(() => seen.push(odd.get()));
                number.set(2);
                number.set(3);
                if (seen.join() !== "0,1") throw new Error("observed " + seen);
                "#,
            )
            .unwrap();
    }

    #[test]
    fn js_reactive_write_cycle_stops_at_kernel_limit() {
        let runtime = TsRuntime::new(64, 48);
        let err = runtime
            .eval(
                r#"
                const n = FormaTS.signal(0);
                globalThis.runs = 0;
                FormaTS.effect(() => { runs++; n.set(n.get() + 1); });
                "#,
            )
            .unwrap_err();
        assert!(err.to_string().contains("ReactiveCycleDetected"), "{err}");
        runtime
            .eval(&format!(
                "if (runs !== {}) throw new Error('runs=' + runs);",
                forma_kernel::MAX_REACTIVE_DEPTH
            ))
            .unwrap();
    }

    #[test]
    fn js_builds_tree_and_renders_without_platform_window() {
        let runtime = TsRuntime::new(120, 90);
        runtime
            .eval(
                r#"
                const root = forma.createNode("view", '{"width":120,"height":90,"background":0}');
                if (root < 0) throw new Error(forma.lastError());
                const text = forma.createNode("text", '{"role":"body","color":3}');
                if (text < 0) throw new Error(forma.lastError());
                forma.setText(text, "hi");
                if (forma.appendChild(root, text) < 0) throw new Error(forma.lastError());
                if (forma.finish(root) < 0) throw new Error(forma.lastError());
                "#,
            )
            .unwrap();
        let pixels = runtime.render().unwrap();
        assert_eq!(pixels.width, 120);
        assert_eq!(pixels.height, 90);
        assert_eq!(pixels.rgba.len(), 120 * 90 * 4);
        let opaque = pixels
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] == 255)
            .count();
        assert!(opaque > 0, "rendered frame must contain opaque pixels");
    }

    #[test]
    fn js_defineview_mounts_declarative_tree() {
        let runtime = TsRuntime::new(200, 120);
        runtime
            .eval(
                r#"
                globalThis.app = FormaTS.defineView({
                  state: () => ({ count: 0 }),
                  render: (vm) => FormaTS.h(
                    "view",
                    { width: 200, height: 120, padding: 8, gap: 4, background: 0 },
                    FormaTS.h("text", { role: "title", text: "计数器" }),
                    FormaTS.h("text", { role: "body", text: "n=" + vm.state.count.get() })
                  ),
                });
                const root = app.mount();
                if (root < 0) throw new Error(forma.lastError());
                "#,
            )
            .unwrap();
        let pixels = runtime.render().unwrap();
        let opaque = pixels
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] == 255)
            .count();
        assert!(opaque > 0, "declarative view must paint opaque pixels");
    }

    #[test]
    fn js_defineview_state_change_patches_text_in_place() {
        let runtime = TsRuntime::new(200, 120);
        runtime
            .eval(
                r#"
                globalThis.app = FormaTS.defineView({
                  state: () => ({ count: 0 }),
                  render: (vm) => FormaTS.h(
                    "view",
                    { width: 200, height: 120, padding: 8, background: 0 },
                    FormaTS.h("text", { role: "body", text: "n=" + vm.state.count.get() })
                  ),
                });
                if (app.mount() < 0) throw new Error(forma.lastError());
                "#,
            )
            .unwrap();
        let before = runtime.render().unwrap();
        runtime.eval("app.state.count.set(5);").unwrap();
        let after = runtime.render().unwrap();
        assert_ne!(before.rgba, after.rgba, "state change must repaint text");
    }

    #[test]
    fn js_defineview_grows_children_on_state_switch() {
        let runtime = TsRuntime::new(120, 90);
        runtime
            .eval(
                r#"
                globalThis.app = FormaTS.defineView({
                  state: () => ({ extra: false }),
                  render: (vm) => {
                    const kids = [FormaTS.h("text", { text: "base" })];
                    if (vm.state.extra.get()) kids.push(FormaTS.h("text", { text: "extra" }));
                    return FormaTS.h(
                      "view",
                      { width: 120, height: 90, background: 0 },
                      kids[0],
                      ...kids.slice(1)
                    );
                  },
                });
                if (app.mount() < 0) throw new Error(forma.lastError());
                "#,
            )
            .unwrap();
        runtime.render().unwrap();
        runtime.eval("app.state.extra.set(true);").unwrap();
        let pixels = runtime.render().unwrap();
        assert_eq!(pixels.rgba.len(), 120 * 90 * 4);
    }

    fn pixel_at(pixels: &forma_kernel::PixelBuffer, x: u32, y: u32) -> [u8; 4] {
        let offset = ((y * pixels.width + x) * 4) as usize;
        [
            pixels.rgba[offset],
            pixels.rgba[offset + 1],
            pixels.rgba[offset + 2],
            pixels.rgba[offset + 3],
        ]
    }

    #[test]
    fn js_insert_before_moves_child_to_front() {
        let runtime = TsRuntime::new(80, 100);
        runtime
            .eval(
                r#"
                globalThis.root = forma.createNode("view", JSON.stringify({
                  width: 80, height: 100, direction: "column",
                }));
                globalThis.a = forma.createNode("view", JSON.stringify({
                  width: 80, height: 40, background: 5,
                }));
                globalThis.b = forma.createNode("view", JSON.stringify({
                  width: 80, height: 40, background: 3,
                }));
                forma.appendChild(root, a);
                forma.appendChild(root, b);
                if (forma.finish(root) < 0) throw new Error(forma.lastError());
                "#,
            )
            .unwrap();
        let before = runtime.render().unwrap();
        assert_eq!(pixel_at(&before, 4, 4), [59, 130, 246, 255], "accent first");
        runtime
            .eval(
                r#"
                if (forma.insertBefore(root, b, 0) < 0) throw new Error(forma.lastError());
                if (forma.tick() < 0) throw new Error(forma.lastError());
                "#,
            )
            .unwrap();
        let after = runtime.render().unwrap();
        assert_eq!(
            pixel_at(&after, 4, 4),
            [24, 24, 27, 255],
            "dark moved to front"
        );
    }

    #[test]
    fn js_remove_node_frees_subtree_and_repaints_background() {
        let runtime = TsRuntime::new(80, 100);
        runtime
            .eval(
                r#"
                globalThis.root = forma.createNode("view", JSON.stringify({
                  width: 80, height: 100, direction: "column",
                }));
                globalThis.a = forma.createNode("view", JSON.stringify({
                  width: 80, height: 40, background: 5,
                }));
                globalThis.b = forma.createNode("view", JSON.stringify({
                  width: 80, height: 40, background: 3,
                }));
                forma.appendChild(root, a);
                forma.appendChild(root, b);
                if (forma.finish(root) < 0) throw new Error(forma.lastError());
                "#,
            )
            .unwrap();
        let before = runtime.render().unwrap();
        assert_eq!(
            pixel_at(&before, 4, 44),
            [24, 24, 27, 255],
            "dark second row"
        );
        runtime
            .eval(
                r#"
                if (forma.removeNode(b) < 0) throw new Error(forma.lastError());
                if (forma.tick() < 0) throw new Error(forma.lastError());
                "#,
            )
            .unwrap();
        let after = runtime.render().unwrap();
        assert_eq!(
            pixel_at(&after, 4, 44),
            [0, 0, 0, 0],
            "removed row no longer paints"
        );
    }

    #[test]
    fn js_defineview_shrinks_children_on_state_switch() {
        let runtime = TsRuntime::new(120, 90);
        runtime
            .eval(
                r#"
                globalThis.app = FormaTS.defineView({
                  state: () => ({ extra: true }),
                  render: (vm) => {
                    const kids = [FormaTS.h("text", { text: "base" })];
                    if (vm.state.extra.get()) kids.push(FormaTS.h("text", { text: "extra" }));
                    return FormaTS.h(
                      "view",
                      { width: 120, height: 90, background: 0 },
                      kids[0],
                      ...kids.slice(1)
                    );
                  },
                });
                if (app.mount() < 0) throw new Error(forma.lastError());
                "#,
            )
            .unwrap();
        let before = runtime.render().unwrap();
        runtime.eval("app.state.extra.set(false);").unwrap();
        let after = runtime.render().unwrap();
        assert_ne!(before.rgba, after.rgba, "removing a child must repaint");
    }

    #[test]
    fn js_destructive_prop_registers_intent_and_update_clears_it() {
        let runtime = TsRuntime::new(160, 90);
        runtime
            .eval(
                r#"
                globalThis.app = FormaTS.defineView({
                  state: () => ({ danger: true }),
                  render: (vm) => FormaTS.h(
                    "view",
                    { width: 160, height: 90, background: 0 },
                    vm.state.danger.get()
                      ? FormaTS.h("button", { intent: "destructive", label: "删除" })
                      : FormaTS.h("button", { label: "保存" })
                  ),
                });
                if (app.mount() < 0) throw new Error(forma.lastError());
                "#,
            )
            .unwrap();
        let destructive_node = {
            let engine = runtime.engine();
            let intents = engine.action_intent_entries();
            assert_eq!(intents.len(), 1);
            let (node, intent) = intents[0];
            assert_eq!(intent, forma_kernel::ActionIntent::Destructive);
            node
        };
        // 同 kind 同位置 patch:属性不再声明 intent → 意图条目必须消失。
        runtime.eval("app.state.danger.set(false);").unwrap();
        let _ = runtime.render().unwrap();
        let engine = runtime.engine();
        assert!(
            engine.action_intent(destructive_node).is_none(),
            "dropping the intent prop must clear the keyboard guard"
        );
    }

    #[test]
    fn js_destructive_button_blocks_default_enter_but_not_pointer() {
        let runtime = TsRuntime::new(160, 90);
        runtime
            .eval(
                r#"
                globalThis.app = FormaTS.defineView({
                  state: () => ({}),
                  render: () => FormaTS.h(
                    "view",
                    { width: 160, height: 90, background: 0 },
                    FormaTS.h("button", { intent: "destructive", label: "删除" })
                  ),
                });
                if (app.mount() < 0) throw new Error(forma.lastError());
                "#,
            )
            .unwrap();
        runtime.render().unwrap();
        let node = runtime.engine().action_intent_entries()[0].0;
        runtime.set_focus(Some(node)).unwrap();

        let enter = forma_runtime::EngineInput {
            event_type: forma_kernel::EventType::KeyDown,
            source: forma_kernel::InputSource::Human,
            at: forma_layout::Point { x: 0.0, y: 0.0 },
            delta: 0.0,
            key: Some(forma_kernel::Key::Enter),
            shift: false,
        };
        let report = runtime.tick_with_inputs(&[enter]).unwrap();
        assert_eq!(
            report.blocked_actions, 1,
            "default Enter on a destructive button must be intercepted"
        );

        // 显式指针点击不受默认提交拦截影响(EI-07:只拦键盘默认提交)。
        let pointer = |event_type| forma_runtime::EngineInput {
            event_type,
            source: forma_kernel::InputSource::Human,
            at: forma_layout::Point { x: 60.0, y: 45.0 },
            delta: 0.0,
            key: None,
            shift: false,
        };
        let report = runtime
            .tick_with_inputs(&[
                pointer(forma_kernel::EventType::PointerDown),
                pointer(forma_kernel::EventType::PointerUp),
            ])
            .unwrap();
        assert_eq!(report.blocked_actions, 0, "pointer path is not gated");
    }

    #[test]
    fn js_keyed_reorder_reuses_identity_and_swaps_pixels() {
        let runtime = TsRuntime::new(200, 120);
        runtime
            .eval(
                r#"
                globalThis.app = FormaTS.defineView({
                  state: () => ({ flipped: false }),
                  render: (vm) => {
                    const keys = vm.state.flipped.get() ? ["b", "a"] : ["a", "b"];
                    const colors = { a: 1, b: 5 };
                    const boxes = keys.map((key) =>
                      FormaTS.h("view", { key: key, width: 100, height: 40, background: colors[key] })
                    );
                    return FormaTS.h(
                      "view",
                      { width: 200, height: 120, background: 0, flexDirection: "column", padding: 4, gap: 4 },
                      ...boxes
                    );
                  },
                });
                if (app.mount() < 0) throw new Error(forma.lastError());
                "#,
            )
            .unwrap();
        let root = runtime.node_of_handle(1.0).unwrap();
        let before_ids = runtime.engine().tree().children(root).unwrap();
        assert_eq!(before_ids.len(), 2, "two keyed boxes mounted");
        let before = runtime.render().unwrap();
        let top_before = pixel_at(&before, 10, 10);
        let bottom_before = pixel_at(&before, 10, 55);

        runtime.eval("app.state.flipped.set(true);").unwrap();
        let after = runtime.render().unwrap();
        let after_ids = runtime.engine().tree().children(root).unwrap();
        assert_eq!(
            after_ids,
            vec![before_ids[1], before_ids[0]],
            "keyed reorder must reuse node identity, not recreate"
        );
        assert_eq!(
            pixel_at(&after, 10, 10),
            bottom_before,
            "top box shows b color"
        );
        assert_eq!(
            pixel_at(&after, 10, 55),
            top_before,
            "bottom box shows a color"
        );
    }

    #[test]
    fn js_keyed_delete_and_insert_keep_survivors() {
        let runtime = TsRuntime::new(200, 120);
        runtime
            .eval(
                r#"
                globalThis.app = FormaTS.defineView({
                  state: () => ({ mode: "abc" }),
                  render: (vm) => {
                    const keys = vm.state.mode.get() === "bd" ? ["b", "d"] : ["a", "b", "c"];
                    const colors = { a: 1, b: 5, c: 3, d: 7 };
                    const boxes = keys.map((key) =>
                      FormaTS.h("view", { key: key, width: 100, height: 20, background: colors[key] })
                    );
                    return FormaTS.h(
                      "view",
                      { width: 200, height: 120, background: 0, flexDirection: "column", padding: 4, gap: 4 },
                      ...boxes
                    );
                  },
                });
                if (app.mount() < 0) throw new Error(forma.lastError());
                "#,
            )
            .unwrap();
        let root = runtime.node_of_handle(1.0).unwrap();
        let before = runtime.engine().tree().children(root).unwrap();
        assert_eq!(before.len(), 3);
        runtime.eval("app.state.mode.set('bd');").unwrap();
        let after = runtime.engine().tree().children(root).unwrap();
        assert_eq!(after.len(), 2, "a and c removed");
        assert_eq!(after[0], before[1], "b survives with its NodeId");
        assert!(!before.contains(&after[1]), "d is a newly created node");
        let _ = runtime.render().unwrap();
    }

    #[test]
    fn js_duplicate_keys_fall_back_to_index_reconcile() {
        let runtime = TsRuntime::new(160, 80);
        runtime
            .eval(
                r#"
                globalThis.app = FormaTS.defineView({
                  state: () => ({ bump: 0 }),
                  render: (vm) => {
                    void vm.state.bump.get();
                    return FormaTS.h(
                      "view",
                      { width: 160, height: 80, background: 0, flexDirection: "column" },
                      FormaTS.h("view", { key: "x", width: 60, height: 20, background: 1 }),
                      FormaTS.h("view", { key: "x", width: 60, height: 20, background: 2 })
                    );
                  },
                });
                if (app.mount() < 0) throw new Error(forma.lastError());
                "#,
            )
            .unwrap();
        let root = runtime.node_of_handle(1.0).unwrap();
        let before = runtime.engine().tree().children(root).unwrap();
        runtime.eval("app.state.bump.set(1);").unwrap();
        let after = runtime.engine().tree().children(root).unwrap();
        assert_eq!(
            after, before,
            "duplicate keys fall back to in-place index update"
        );
        let _ = runtime.render().unwrap();
    }

    #[test]
    fn script_error_surfaces_as_invalid_operation() {
        let runtime = TsRuntime::new(64, 48);
        let err = runtime.eval("throw new Error('boom');").unwrap_err();
        assert!(err.to_string().contains("boom"));
    }

    #[test]
    fn js_reactive_effect_and_destructive_approval_flow() {
        let runtime = TsRuntime::new(200, 120);
        runtime
            .eval(
                r#"
                const root = forma.createNode("view", '{"width":200,"height":120,"background":0}');
                if (root < 0) throw new Error(forma.lastError());
                const text = forma.createNode("text", '{"role":"body","color":3}');
                if (text < 0) throw new Error(forma.lastError());
                forma.setText(text, "n=0");
                if (forma.appendChild(root, text) < 0) throw new Error(forma.lastError());
                if (forma.finish(root) < 0) throw new Error(forma.lastError());

                // 显式反应式:effect 在信号变更后重写文本并 tick 重绘。
                const n = FormaTS.signal(0);
                FormaTS.effect(() => {
                    forma.updateNode(text, JSON.stringify({ text: "n=" + n.get() }));
                    forma.tick();
                });
                if (n.get() !== 0) throw new Error("signal init");

                // Destructive 动作:Agent 通道先挂审批,人工确认后才执行。
                const archive = FormaTS.agentAction({
                    name: "archive_js",
                    risk: "destructive",
                    run: () => { n.set(7); },
                });
                let request = -1;
                try { archive.invokeFromAgent({}); } catch (e) {
                    if (!e || e.code !== "approval_required") throw e;
                    request = e.request;
                }
                if (request < 0) throw new Error("no approval request");
                if (n.get() !== 0) throw new Error("destructive ran before approval");
                if (forma.pendingApprovals() !== 1) throw new Error("expected pending");
                archive.approve(request);
                if (n.get() !== 7) throw new Error("approved action did not run");
                "#,
            )
            .unwrap();
        let pixels = runtime.render().unwrap();
        let opaque = pixels
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] == 255)
            .count();
        assert!(opaque > 0);
    }

    #[test]
    fn js_uses_last_error_after_bad_handle() {
        let runtime = TsRuntime::new(64, 48);
        runtime
            .eval(
                r#"
                const bad = forma.appendChild(9999, 9999);
                if (bad !== -1) throw new Error("expected -1");
                if (forma.lastError() === "") throw new Error("lastError empty");
                "#,
            )
            .unwrap();
    }
}
