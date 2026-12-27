//! 精简响应式应用壳层([`MountedApp`])与无头语义测试驱动([`TestApp`])。
//!
//! 消除手写 `mount`/`sync_mounted`/`bind`/`tick` 样板代码:
//! - [`MountedApp`] 持有 `ReactiveGraph` + `FrameEngine` + `Mounted`,自动管理
//!   监听器去重、动作回调分发与视图增量更新;
//! - [`TestApp`] 在无头环境按语义标签驱动点击、文本录入与按键,用于快速验证 UI。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use forma_kernel::{
    EventType, FormaError, InputSource, Key, ListenerId, NodeId, ReactiveGraph, Role,
};
use forma_layout::{Point, Size};
use forma_runtime::{EngineInput, FrameEngine, TickReport};

use crate::mount::{Mounted, bind, mount, sync_mounted, update};
use crate::view::View;

type ActionCallback = Rc<RefCell<dyn FnMut()>>;

/// 精简响应式应用宿主:自动驱动挂载、增量更新、动作去重与 `tick`。
pub struct MountedApp {
    graph: ReactiveGraph,
    engine: FrameEngine,
    mounted: Mounted,
    bound_listeners: Vec<ListenerId>,
    fired_log: Rc<RefCell<Vec<String>>>,
    last_fired: Vec<String>,
    handlers: BTreeMap<String, ActionCallback>,
    builder: Box<dyn FnMut() -> View>,
}

impl MountedApp {
    /// 构建并挂载一个响应式应用。
    ///
    /// # Errors
    /// 首次挂载或语义同步失败时返回 [`FormaError`]。
    pub fn new(
        viewport: Size<f32>,
        graph: ReactiveGraph,
        mut builder: impl FnMut() -> View + 'static,
    ) -> Result<Self, FormaError> {
        let mut engine = FrameEngine::new(viewport);
        let initial_view = builder();
        let mounted = mount(&mut engine, None, &initial_view)?;
        sync_mounted(&mut engine, &mounted)?;
        let fired_log = Rc::new(RefCell::new(Vec::new()));
        let bound_listeners = bind_actions(&mut engine, &mounted, &fired_log)?;
        Ok(Self {
            graph,
            engine,
            mounted,
            bound_listeners,
            fired_log,
            last_fired: Vec::new(),
            handlers: BTreeMap::new(),
            builder: Box::new(builder),
        })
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

    /// 冲刷反应式图并按最新状态增量更新视图树(自动去重并重绑监听器)。
    ///
    /// # Errors
    /// 图冲刷、增量更新或语义同步失败时返回 [`FormaError`]。
    pub fn refresh(&mut self) -> Result<(), FormaError> {
        self.graph.flush()?;
        for lid in self.bound_listeners.drain(..) {
            self.engine.remove_listener(lid);
        }
        let next_view = (self.builder)();
        update(&mut self.engine, &mut self.mounted, &next_view)?;
        sync_mounted(&mut self.engine, &self.mounted)?;
        self.bound_listeners = bind_actions(&mut self.engine, &self.mounted, &self.fired_log)?;
        Ok(())
    }

    /// 推进一帧:派发输入、执行命中的动作回调,若产生动作则自动 `refresh` 并补跑一帧。
    ///
    /// # Errors
    /// 引擎帧推进或视图刷新失败时返回 [`FormaError`]。
    pub fn tick(&mut self, inputs: &[EngineInput]) -> Result<TickReport, FormaError> {
        let mut report = self
            .engine
            .tick_with_inputs(&self.graph, self.mounted.root, inputs)?;
        self.last_fired = std::mem::take(&mut *self.fired_log.borrow_mut());
        if !self.last_fired.is_empty() {
            let fired_snapshot = self.last_fired.clone();
            for action in &fired_snapshot {
                if let Some(cb) = self.handlers.get(action).cloned() {
                    cb.borrow_mut()();
                }
            }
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

    /// 只读访问底层 [`ReactiveGraph`]。
    #[must_use]
    pub const fn graph(&self) -> &ReactiveGraph {
        &self.graph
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
) -> Result<Vec<ListenerId>, FormaError> {
    let mut ids = Vec::with_capacity(mounted.actions.len());
    for action in &mounted.actions {
        let log = Rc::clone(fired_log);
        let name = action.name.clone();
        let lid = bind(engine, action, move || {
            log.borrow_mut().push(name.clone());
        })?;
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
    use crate::scope::Scope;
    use crate::view::{Button, Element, Input, Text};

    #[test]
    fn counter_test_app_updates_on_click_without_duplicate_listeners() {
        let graph = ReactiveGraph::new();
        let scope = Scope::new(&graph);
        let count = scope.signal(0_i32).unwrap();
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
                root.children
                    .push(View::Button(Button::new("+1").action("inc")));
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
                root.children
                    .push(View::Input(Input::new("用户名", "init")));
                root.children
                    .push(View::Button(Button::new("提交").action("submit")));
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
}
