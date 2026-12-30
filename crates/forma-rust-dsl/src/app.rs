//! 精简响应式应用壳层([`MountedApp`])与无头语义测试驱动([`TestApp`])。
//!
//! 消除手写 `mount`/`sync_mounted`/`bind`/`tick` 样板代码:
//! - [`MountedApp`] 持有 [`ViewContext`] + `FrameEngine` + [`Mounted`],自动管理
//!   渲染期回调清理、持久化命令/动作保留、手势结果分发与视图增量更新;
//! - [`TestApp`] 在无头环境按语义标签驱动点击、文本录入与按键,用于快速验证 UI。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use forma_kernel::{
    EventType, FormaError, InputSource, Key, ListenerId, NodeId, ReactiveGraph, Role,
};
use forma_runtime::{EngineInput, FrameEngine, Point, Size, Theme, TickReport, UiEvent};

use crate::context::ViewContext;
use crate::mount::{LocalStateBinding, Mounted, bind, mount, sync_mounted, update};
use crate::view::View;

type ActionCallback = Rc<RefCell<dyn FnMut()>>;
type ViewBuilder = Box<dyn FnMut() -> Result<View, FormaError>>;

#[derive(Copy, Clone, Debug)]
enum LocalStateEvent {
    SelectTab {
        owner: NodeId,
        count: usize,
        index: usize,
    },
    ToggleAccordion {
        owner: NodeId,
    },
    VirtualJumpLatest {
        owner: NodeId,
    },
}

/// 精简响应式应用宿主:自动驱动挂载、增量更新、动作去重、手势分发与 `tick`。
pub struct MountedApp {
    cx: ViewContext,
    graph: ReactiveGraph,
    engine: FrameEngine,
    mounted: Mounted,
    bound_listeners: Vec<ListenerId>,
    fired_log: Rc<RefCell<Vec<String>>>,
    local_state_log: Rc<RefCell<Vec<LocalStateEvent>>>,
    last_fired: Vec<String>,
    handlers: BTreeMap<String, ActionCallback>,
    build: ViewBuilder,
}

impl MountedApp {
    /// 构建并挂载 DSL v2 响应式应用(`SPEC-V2-02` §4.1)。
    ///
    /// # Errors
    /// 首次构建、挂载、语义同步或首帧布局失败时返回 [`FormaError`]。
    pub fn mount<F>(
        mut engine: FrameEngine,
        cx: ViewContext,
        mut build: F,
    ) -> Result<Self, FormaError>
    where
        F: FnMut() -> Result<View, FormaError> + 'static,
    {
        cx.clear_render_callbacks();
        let initial_view = build()?;
        let mounted = mount(&mut engine, None, &initial_view)?;
        sync_mounted(&mut engine, &mounted)?;
        let fired_log = Rc::new(RefCell::new(Vec::new()));
        let local_state_log = Rc::new(RefCell::new(Vec::new()));
        let bound_listeners = bind_actions(&mut engine, &mounted, &fired_log, &local_state_log)?;
        let graph = cx.graph();
        let _ = engine.tick(&graph, mounted.root)?;
        Ok(Self {
            cx,
            graph,
            engine,
            mounted,
            bound_listeners,
            fired_log,
            local_state_log,
            last_fired: Vec::new(),
            handlers: BTreeMap::new(),
            build: Box::new(build),
        })
    }

    /// 兼容旧签名的便捷构造器(内部委托至 [`Self::mount`])。
    ///
    /// # Errors
    /// 首次挂载或语义同步失败时返回 [`FormaError`]。
    pub fn new(
        viewport: Size<f32>,
        graph: ReactiveGraph,
        mut builder: impl FnMut() -> View + 'static,
    ) -> Result<Self, FormaError> {
        let engine = FrameEngine::new(viewport);
        let cx = ViewContext::new(graph);
        Self::mount(engine, cx, move || Ok(builder()))
    }

    /// 注册命名动作回调;每次 `tick` 触发该动作时按触发顺序执行。
    pub fn on_action(
        &mut self,
        name: impl Into<String>,
        handler: impl FnMut() + 'static,
    ) -> &mut Self {
        self.handlers
            .insert(name.into(), Rc::new(RefCell::new(handler)));
        self
    }

    /// 冲刷反应式图、清空渲染期临时回调并增量更新视图树(保留持久回调与命令处理器)。
    ///
    /// # Errors
    /// 图冲刷、视图构建、增量更新或语义同步失败时返回 [`FormaError`]。
    pub fn refresh(&mut self) -> Result<(), FormaError> {
        self.cx.flush()?;
        for lid in self.bound_listeners.drain(..) {
            self.engine.remove_listener(lid);
        }
        // 仅清空渲染期临时回调,绝不触碰持久回调/命令处理器/AgentActionMeta。
        self.cx.clear_render_callbacks();
        let next_view = (self.build)()?;
        update(&mut self.engine, &mut self.mounted, &next_view)?;
        sync_mounted(&mut self.engine, &self.mounted)?;
        self.bound_listeners = bind_actions(
            &mut self.engine,
            &self.mounted,
            &self.fired_log,
            &self.local_state_log,
        )?;
        Ok(())
    }

    /// 推进一帧:派发输入、排空手势与 `UiEvent`、执行回调/命令,若有变化则 `refresh` 并补跑一帧。
    ///
    /// # Errors
    /// 引擎帧推进或视图刷新失败时返回 [`FormaError`]。
    pub fn tick(&mut self, inputs: &[EngineInput]) -> Result<TickReport, FormaError> {
        // FrameEngine 仅在 P3–P7 区间设置 ReactiveGraph::write_guard,此处无需伪造守卫。
        let mut report = self
            .engine
            .tick_with_inputs(&self.graph, self.mounted.root, inputs)?;
        let mut dirty = false;

        let outcomes = self.engine.drain_gesture_outcomes();
        if !outcomes.is_empty() {
            self.mounted.dispatch_gesture_outcomes(&outcomes);
            for outcome in &outcomes {
                for entry in &self.mounted.gesture_callbacks {
                    if entry.matches(outcome) {
                        if let Some(cmd) = entry.command {
                            dirty |= self.cx.invoke_command(cmd);
                        }
                        if let Some(cb) = entry.callback {
                            dirty |= self.cx.invoke_callback(cb);
                        }
                    }
                }
            }
        }

        let events = self.mounted.drain_events();
        for event in events {
            match event {
                UiEvent::Callback(cb_id) => {
                    dirty |= self.cx.invoke_callback(cb_id);
                }
                UiEvent::Command(cmd_id) | UiEvent::KeyShortcut(cmd_id) => {
                    dirty |= self.cx.invoke_command(cmd_id);
                }
                UiEvent::Drag { .. } | UiEvent::OverlayClosed(_) => {}
            }
        }

        let local_events = std::mem::take(&mut *self.local_state_log.borrow_mut());
        for ev in local_events {
            match ev {
                LocalStateEvent::SelectTab {
                    owner,
                    count,
                    index,
                } => {
                    let prev_count = self
                        .engine
                        .state_store()
                        .get(owner, &crate::widgets::TABS_COUNT_KEY)
                        .copied();
                    let prev_sel = self
                        .engine
                        .state_store()
                        .get(owner, &crate::widgets::TABS_STATE_KEY)
                        .map(forma_design::TabsState::selected)
                        .unwrap_or(0);
                    if prev_count != Some(count) {
                        let mut next = forma_design::TabsState::new(count);
                        let _ = next.select(prev_sel.min(count.saturating_sub(1)));
                        if let Ok(slot) = self.engine.state_store_mut().get_or_insert_with(
                            owner,
                            &crate::widgets::TABS_STATE_KEY,
                            || next.clone(),
                        ) {
                            *slot = next;
                        }
                        if let Ok(cnt_slot) = self.engine.state_store_mut().get_or_insert_with(
                            owner,
                            &crate::widgets::TABS_COUNT_KEY,
                            || count,
                        ) {
                            *cnt_slot = count;
                        }
                    }
                    if let Ok(st) = self.engine.state_store_mut().get_or_insert_with(
                        owner,
                        &crate::widgets::TABS_STATE_KEY,
                        || forma_design::TabsState::new(count),
                    ) && st.select(index).is_some()
                    {
                        dirty = true;
                    }
                }
                LocalStateEvent::ToggleAccordion { owner } => {
                    if let Ok(st) = self.engine.state_store_mut().get_or_insert_with(
                        owner,
                        &crate::widgets::ACCORDION_STATE_KEY,
                        forma_design::OverlayState::new,
                    ) {
                        if st.is_open() {
                            st.dismiss();
                        } else {
                            st.open();
                        }
                        dirty = true;
                    }
                }
                LocalStateEvent::VirtualJumpLatest { owner } => {
                    if crate::widgets::LogViewer::scroll_to_bottom(&mut self.engine, owner) {
                        dirty = true;
                    }
                }
            }
        }

        self.last_fired = std::mem::take(&mut *self.fired_log.borrow_mut());
        if !self.last_fired.is_empty() {
            let fired_snapshot = self.last_fired.clone();
            for action in &fired_snapshot {
                if let Some(cb) = self.handlers.get(action).cloned() {
                    cb.borrow_mut()();
                    dirty = true;
                }
            }
        }

        if dirty {
            self.refresh()?;
            report = self.engine.tick(&self.graph, self.mounted.root)?;
        }
        Ok(report)
    }

    /// 只读访问底层 [`FrameEngine`]。
    #[must_use]
    pub const fn engine(&self) -> &FrameEngine {
        &self.engine
    }

    /// 可变访问底层 [`FrameEngine`]。
    pub fn engine_mut(&mut self) -> &mut FrameEngine {
        &mut self.engine
    }

    /// 切换应用运行时主题(转发至 [`FrameEngine::set_theme`])。
    pub fn set_theme(&mut self, theme: Arc<Theme>) {
        self.engine.set_theme(theme);
    }

    /// 返回当前应用运行时主题(`&Arc<Theme>`)。
    #[must_use]
    pub fn theme(&self) -> &Arc<Theme> {
        self.engine.theme()
    }

    /// 焦点文本域的 P7 输入法光标矩形(世界逻辑 px, `SPEC-V4-05-R1`)。
    #[must_use]
    pub fn ime_cursor_rect(&self) -> Option<forma_runtime::ImeCursorRect> {
        self.engine.ime_cursor_rect()
    }

    /// 当前宿主诊断快照(CPU/场景水位与末帧耗时, `SPEC-V4-05-R1`)。
    #[must_use]
    pub fn host_diagnostics(&self, render_level: u8) -> forma_runtime::HostDiagnostics {
        self.engine.host_diagnostics(render_level)
    }

    /// 只读访问底层 [`ReactiveGraph`]。
    #[must_use]
    pub const fn graph(&self) -> &ReactiveGraph {
        &self.graph
    }

    /// 只读访问应用绑定的 [`ViewContext`]。
    #[must_use]
    pub const fn context(&self) -> &ViewContext {
        &self.cx
    }

    /// 只读访问当前挂载结果 [`Mounted`]。
    #[must_use]
    pub const fn mounted(&self) -> &Mounted {
        &self.mounted
    }

    /// 返回当前挂载根节点。
    #[must_use]
    pub const fn root(&self) -> NodeId {
        self.mounted.root
    }

    /// 返回最近一次 `tick` 触发的动作名列表。
    #[must_use]
    pub fn last_fired_actions(&self) -> &[String] {
        &self.last_fired
    }
}

fn bind_actions(
    engine: &mut FrameEngine,
    mounted: &Mounted,
    fired_log: &Rc<RefCell<Vec<String>>>,
    local_state_log: &Rc<RefCell<Vec<LocalStateEvent>>>,
) -> Result<Vec<ListenerId>, FormaError> {
    let mut ids = Vec::with_capacity(mounted.actions.len() + mounted.local_state_bindings.len());
    for action in &mounted.actions {
        let log = Rc::clone(fired_log);
        let name = action.name.clone();
        let lid = bind(engine, action, move || {
            log.borrow_mut().push(name.clone());
        })?;
        ids.push(lid);
    }
    for &binding in &mounted.local_state_bindings {
        let log = Rc::clone(local_state_log);
        let (node, event) = match binding {
            LocalStateBinding::TabItem {
                node,
                owner,
                count,
                index,
            } => (
                node,
                LocalStateEvent::SelectTab {
                    owner,
                    count,
                    index,
                },
            ),
            LocalStateBinding::AccordionHeader { node, owner } => {
                (node, LocalStateEvent::ToggleAccordion { owner })
            }
            LocalStateBinding::VirtualJumpLatest { node, owner } => {
                (node, LocalStateEvent::VirtualJumpLatest { owner })
            }
        };
        let lid = engine.add_listener(
            node,
            EventType::Click,
            forma_kernel::EventPhase::Bubble,
            move |_| {
                log.borrow_mut().push(event);
            },
        )?;
        ids.push(lid);
    }
    Ok(ids)
}

/// 无头语义测试驱动:按无障碍标签/角色驱动点击、输入与按键。
pub struct TestApp {
    app: MountedApp,
}

impl TestApp {
    /// 构造测试应用并立即完成首帧布局与语义同步。
    ///
    /// # Errors
    /// 挂载或首帧 tick 失败时返回 [`FormaError`]。
    pub fn new(
        viewport: Size<f32>,
        graph: ReactiveGraph,
        builder: impl FnMut() -> View + 'static,
    ) -> Result<Self, FormaError> {
        let mut app = MountedApp::new(viewport, graph, builder)?;
        let _ = app.tick(&[])?;
        Ok(Self { app })
    }

    /// 转发动作回调注册到内部 [`MountedApp`]。
    pub fn on_action(
        &mut self,
        name: impl Into<String>,
        handler: impl FnMut() + 'static,
    ) -> &mut Self {
        self.app.on_action(name, handler);
        self
    }

    /// 查找精确匹配 `label` 的语义节点并在其世界坐标中心执行人类点击。
    ///
    /// # Errors
    /// 未找到节点或缺少布局矩形时返回 [`FormaError::InvalidOperation`]。
    pub fn click_label(&mut self, label: &str) -> Result<TickReport, FormaError> {
        let node = self.find_by_label(label)?;
        let rect =
            self.app
                .engine()
                .world_rect(node)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("语义节点 `{label}` 缺少布局矩形"),
                })?;
        let center = Point {
            x: rect.x + rect.width * 0.5,
            y: rect.y + rect.height * 0.5,
        };
        let inputs = [
            EngineInput {
                event_type: EventType::PointerDown,
                source: InputSource::Human,
                at: center,
                delta: 0.0,
                key: None,
                shift: false,
            },
            EngineInput {
                event_type: EventType::PointerUp,
                source: InputSource::Human,
                at: center,
                delta: 0.0,
                key: None,
                shift: false,
            },
        ];
        self.app.tick(&inputs)
    }

    /// 聚焦精确匹配 `label` 的节点并向其(或其文本子节点)录入文本。
    ///
    /// # Errors
    /// 未找到节点或聚焦失败时返回 [`FormaError`]。
    pub fn type_text(&mut self, label: &str, text: &str) -> Result<TickReport, FormaError> {
        let node = self.find_by_label(label)?;
        self.app.engine_mut().set_focus(Some(node))?;
        let target = self.resolve_text_target(node).unwrap_or(node);
        let _ = self.app.engine_mut().insert_text(target, text);
        self.app.tick(&[])
    }

    fn resolve_text_target(&self, node: NodeId) -> Option<NodeId> {
        if self.app.engine().leaf_text(node).is_some() {
            return Some(node);
        }
        let mut stack = self.app.engine().tree().children(node).ok()?;
        while let Some(child) = stack.pop() {
            if self.app.engine().leaf_text(child).is_some() {
                return Some(child);
            }
            if let Ok(nested) = self.app.engine().tree().children(child) {
                stack.extend(nested);
            }
        }
        None
    }

    /// 发送一次人类按键按下+抬起事件。
    ///
    /// # Errors
    /// 引擎帧推进失败时返回 [`FormaError`]。
    pub fn press_key(&mut self, key: Key, shift: bool) -> Result<TickReport, FormaError> {
        let at = Point { x: 0.0, y: 0.0 };
        let inputs = [
            EngineInput {
                event_type: EventType::KeyDown,
                source: InputSource::Human,
                at,
                delta: 0.0,
                key: Some(key),
                shift,
            },
            EngineInput {
                event_type: EventType::KeyUp,
                source: InputSource::Human,
                at,
                delta: 0.0,
                key: Some(key),
                shift,
            },
        ];
        self.app.tick(&inputs)
    }

    /// 返回当前无障碍树中的全部非空名称。
    #[must_use]
    pub fn ax_names(&self) -> Vec<String> {
        self.app
            .engine()
            .ax()
            .entries()
            .map(|(_, entry)| entry.name)
            .filter(|name| !name.is_empty())
            .collect()
    }

    /// 断言语义树中存在指定 `role` 与 `label` 的节点,返回其 [`NodeId`]。
    ///
    /// # Errors
    /// 未找到匹配节点时返回 [`FormaError::InvalidOperation`]。
    pub fn assert_ax(&self, role: Role, label: &str) -> Result<NodeId, FormaError> {
        self.app
            .engine()
            .ax()
            .entries()
            .find(|(_, entry)| entry.role == role && entry.name == label)
            .map(|(node, _)| node)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("未找到语义节点 role={role:?} label=`{label}`"),
            })
    }

    /// 返回内部 [`MountedApp`] 只读引用。
    #[must_use]
    pub const fn app(&self) -> &MountedApp {
        &self.app
    }

    /// 返回内部 [`MountedApp`] 可变引用。
    pub fn app_mut(&mut self) -> &mut MountedApp {
        &mut self.app
    }

    fn find_by_label(&self, label: &str) -> Result<NodeId, FormaError> {
        self.app
            .engine()
            .ax()
            .entries()
            .find(|(_, entry)| entry.name == label)
            .map(|(node, _)| node)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("未找到语义标签 `{label}`"),
            })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::view::{Button, Element, Input, Text};

    #[test]
    fn counter_test_app_updates_on_click_without_duplicate_listeners() {
        let graph = ReactiveGraph::new();
        let cx = ViewContext::new(graph.clone());
        let count = cx.signal(0_i32).unwrap();
        let view_count = count.clone();
        let mut app = TestApp::new(
            Size {
                width: 320.0,
                height: 240.0,
            },
            graph,
            move || {
                let value = view_count.get().unwrap_or(0);
                let mut root = Element::new(Role::Generic, "counter-root");
                root.width = Some(320.0);
                root.height = Some(240.0);
                root.children
                    .push(View::Text(Text::new(format!("Count: {value}"))));
                root.children.push(Button::new("+1").action("inc").into());
                View::Element(root)
            },
        )
        .unwrap();

        let inc = count.clone();
        app.on_action("inc", move || {
            let _ = inc.update(|v| *v += 1);
        });

        app.assert_ax(Role::Button, "+1").unwrap();
        app.click_label("+1").unwrap();
        assert_eq!(count.get().unwrap(), 1);
        assert_eq!(app.app().last_fired_actions(), &["inc".to_owned()]);

        app.click_label("+1").unwrap();
        assert_eq!(count.get().unwrap(), 2);
        assert_eq!(app.app().last_fired_actions(), &["inc".to_owned()]);
    }

    #[test]
    fn test_app_supports_press_key_and_type_text() {
        let graph = ReactiveGraph::new();
        let mut app = TestApp::new(
            Size {
                width: 320.0,
                height: 240.0,
            },
            graph,
            || {
                let mut root = Element::new(Role::Generic, "form");
                root.width = Some(320.0);
                root.height = Some(240.0);
                root.children.push(Input::new("用户名", "init").into());
                root.children
                    .push(Button::new("提交").action("submit").into());
                View::Element(root)
            },
        )
        .unwrap();

        let hits = Rc::new(RefCell::new(0_u32));
        let hits_cb = Rc::clone(&hits);
        app.on_action("submit", move || {
            *hits_cb.borrow_mut() += 1;
        });

        let input_node = app.assert_ax(Role::TextInput, "用户名").unwrap();
        app.type_text("用户名", "abc").unwrap();
        assert_eq!(app.app().engine().ax().focus(), Some(input_node));
        let text_node = app
            .resolve_text_target(input_node)
            .expect("input text leaf");
        assert!(
            app.app()
                .engine()
                .leaf_text(text_node)
                .is_some_and(|t| t.content.contains("abc"))
        );

        app.press_key(Key::Tab, false).unwrap();
        app.press_key(Key::Enter, false).unwrap();
        assert_eq!(*hits.borrow(), 1);
    }

    #[test]
    fn counter_dsl_v2_increments_without_signal_reset_or_stale_callbacks() {
        use crate::view::{ModifierExt, button, column, text, title};
        use forma_kernel::CommandId;
        use forma_runtime::{CallbackId, Modifier, ModifierOp};
        use std::cell::Cell;

        let graph = ReactiveGraph::new();
        let cx = ViewContext::new(graph);
        let cmd_hits = Rc::new(Cell::new(0u32));
        let cmd_hits_in = Rc::clone(&cmd_hits);
        let persist_cmd = CommandId::from_name("app.audit");
        cx.on_command(persist_cmd, move || {
            cmd_hits_in.set(cmd_hits_in.get() + 1);
        });

        let captured_cbs = Rc::new(RefCell::new(Vec::<CallbackId>::new()));
        let captured_in = Rc::clone(&captured_cbs);
        let count = cx.signal(0u32).unwrap();
        let cx_build = cx.clone();
        let view_fn = move || -> Result<View, FormaError> {
            let inc = count.clone();
            let mod_btn = Modifier::new().on_click(&cx_build, move || {
                let next = inc.get().unwrap_or(0) + 1;
                inc.set(next);
            });
            for op in &mod_btn.ops {
                if let ModifierOp::BindCallback { id, .. } = op {
                    captured_in.borrow_mut().push(*id);
                }
            }
            Ok(column(
                12.0,
                (
                    title("Counter"),
                    text(format!("Count: {}", count.get()?)),
                    button("Increment", mod_btn),
                ),
            ))
        };

        let engine = FrameEngine::new(Size {
            width: 320.0,
            height: 240.0,
        });
        let mut app = MountedApp::mount(engine, cx.clone(), view_fn).unwrap();
        let btn_node_before = app
            .engine()
            .ax()
            .entries()
            .find(|(_, e)| e.role == Role::Button && e.name == "Increment")
            .unwrap()
            .0;
        let frame1_cb = captured_cbs.borrow()[0];

        let click_center = |app: &MountedApp| {
            let rect = app.engine().world_rect(btn_node_before).unwrap();
            Point {
                x: rect.x + rect.width * 0.5,
                y: rect.y + rect.height * 0.5,
            }
        };
        let click_at = click_center(&app);
        app.tick(&[EngineInput {
            event_type: EventType::Click,
            source: InputSource::Human,
            at: click_at,
            delta: 0.0,
            key: None,
            shift: false,
        }])
        .unwrap();

        let btn_node_after_1 = app
            .engine()
            .ax()
            .entries()
            .find(|(_, e)| e.role == Role::Button && e.name == "Increment")
            .unwrap()
            .0;
        assert_eq!(btn_node_before, btn_node_after_1);
        assert!(
            app.engine()
                .ax()
                .entries()
                .any(|(_, e)| e.name == "Count: 1"),
            "expected text to update to Count: 1"
        );
        assert!(
            !cx.invoke_callback(frame1_cb),
            "superseded render callback from frame 1 must be cleared"
        );
        assert!(cx.invoke_command(persist_cmd));
        assert_eq!(cmd_hits.get(), 1);

        let click_at = click_center(&app);
        app.tick(&[EngineInput {
            event_type: EventType::Click,
            source: InputSource::Human,
            at: click_at,
            delta: 0.0,
            key: None,
            shift: false,
        }])
        .unwrap();
        let btn_node_after_2 = app
            .engine()
            .ax()
            .entries()
            .find(|(_, e)| e.role == Role::Button && e.name == "Increment")
            .unwrap()
            .0;
        assert_eq!(btn_node_before, btn_node_after_2);
        assert!(
            app.engine()
                .ax()
                .entries()
                .any(|(_, e)| e.name == "Count: 2"),
            "expected text to update to Count: 2"
        );
        assert!(cx.invoke_command(persist_cmd));
        assert_eq!(cmd_hits.get(), 2);
    }
}
