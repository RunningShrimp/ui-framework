//! wasm 门面:绑定画布 → 首帧;帧循环由宿主页面驱动(`tick()`)。
//!
//! 设计取舍:demo 直接持有 [`FrameEngine`](forma_engine::FrameEngine)(不经
//! `ShellRuntime`)——运行时的窗口表把引擎封装在私有字段里,而本 demo 需要在
//! 信号变化时对同一引擎做 `update` 重建子树;平台边界(输入/呈现)仍全部走
//! `WebSurface` + `CanvasTarget` 两个真实后端。

use std::cell::RefCell;
use std::rc::Rc;

use forma_engine::FrameEngine;
use forma_kernel::ReactiveGraph;
use forma_layout::Size;
use forma_render::CpuBackend;
use forma_rust_dsl::prelude::*;
use forma_shell::{PresentDecision, PresentPlanner, PresentTarget};
use forma_shell_web::{CanvasTarget, WebSurface};
use wasm_bindgen::JsValue;

use crate::{VIEWPORT_HEIGHT, VIEWPORT_WIDTH};

// 单线程 wasm 下的 demo 持有(宿主 JS 每帧调用 `tick()` 驱动)。
thread_local! {
    static DEMO: RefCell<Option<Rc<RefCell<Demo>>>> = const { RefCell::new(None) };
}

/// demo 状态:引擎、图、视图快照、两个平台对象。
struct Demo {
    engine: FrameEngine,
    graph: ReactiveGraph,
    root: forma_kernel::NodeId,
    mounted: Mounted,
    count: Binding<u32>,
    last_count: u32,
    replay: Binding<u32>,
    last_replay: u32,
    dt: f32,
    surface: WebSurface,
    target: CanvasTarget,
    /// R-M6:上屏规划器(静态帧跳过/局部提交/整帧)。
    planner: PresentPlanner,
}

impl Demo {
    /// 单帧:输入 → P0..P7 → 状态变化时重建子树 → 回读 → 呈现。
    fn frame(&mut self) -> Result<(), forma_kernel::FormaError> {
        // 两条队列:组合输入等窗口级事件先落到引擎,再消费本帧输入。
        for event in self.surface.take_events() {
            forma_shell::apply_event(&mut self.engine, &event);
        }
        // 动效运行时(MOTION-M4/M5):先推进弹簧/惯性/过渡,再跑帧循环。
        self.engine.step_motion(self.dt);
        let replay = self.replay.get().unwrap_or(self.last_replay);
        if replay != self.last_replay {
            self.last_replay = replay;
            self.engine.begin_enter_transition(self.root);
        }
        let inputs = self.surface.take_inputs();
        self.engine
            .tick_with_inputs(&self.graph, self.root, &inputs)?;

        let count = self.count.get().unwrap_or(self.last_count);
        if count != self.last_count {
            self.last_count = count;
            let view = build_view(&self.count);
            update(&mut self.engine, &mut self.mounted, &view)?;
            self.engine.tick(&self.graph, self.root)?;
        }

        // R-M6:先把上屏决策定下来,静态帧不取帧、不贴图。
        let damage = self
            .engine
            .last_report
            .as_ref()
            .map(|report| report.damage.clone())
            .unwrap_or_default();
        let viewport = (
            self.engine.viewport.width as u32,
            self.engine.viewport.height as u32,
        );
        match self.planner.decide(viewport, &damage) {
            PresentDecision::Skip => return Ok(()),
            PresentDecision::Full => {
                let frame = self.engine.capture_rgba()?;
                self.target.present(&frame)?;
            }
            PresentDecision::Partial(damage) => {
                let frame = self.engine.capture_rgba()?;
                self.target.present_damaged(&frame, &damage)?;
            }
        }
        Ok(())
    }
}

/// 视图树:标题 + 计数 + 两个按钮 + 裁剪滚动列表(M6 输入演示)。
fn build_view(count: &Binding<u32>) -> View {
    let n = count.get().unwrap_or(0);
    let rows = (1..=6).fold(
        Element::column(4.0).height(90.0).width(240.0).clip(),
        |list, i| list.push(Text::new(format!("列表项 {i}"))),
    );
    View::Element(
        Element::column(10.0)
            .padding(20.0)
            .push(Text::title("FormaUI 输入演示"))
            .push(Text::new(format!("点击次数:{n}")))
            .push(
                Element::row(8.0)
                    .push(Button::new("加一").action("inc"))
                    .push(Button::new("重播").action("replay"))
                    .push(Button::new("重置")),
            )
            .push(Input::new("昵称", "ab").fill([255, 255, 255, 255]))
            .push(rows),
    )
}

/// 入口(`#[wasm_bindgen(start)]`,模块实例化即执行)。
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() -> Result<(), JsValue> {
    start_impl()
}

/// 启动主体:平台附着 → 视图挂载 → 首帧 → rAF 循环。
fn start_impl() -> Result<(), JsValue> {
    let surface = WebSurface::attach("stage").map_err(err)?;
    let target = CanvasTarget::attach("stage")?;
    target.set_backing_size(VIEWPORT_WIDTH, VIEWPORT_HEIGHT);

    let mut engine = FrameEngine::new(Size {
        width: VIEWPORT_WIDTH as f32,
        height: VIEWPORT_HEIGHT as f32,
    });
    engine.backend = Box::new(CpuBackend::new(
        VIEWPORT_WIDTH as u16,
        VIEWPORT_HEIGHT as u16,
    ));
    let graph = ReactiveGraph::new();
    let cx = Scope::new(&graph);
    let count = cx.signal(0u32).map_err(err)?;
    let replay = cx.signal(0u32).map_err(err)?;

    let root = engine.tree.create_node();
    let view = build_view(&count);
    let mounted = mount(&mut engine, Some(root), &view).map_err(err)?;
    // P2:把 DSL 语义登记表写入引擎 ax(M6 焦点遍历依赖交互角色)。
    for semantic in &mounted.semantics {
        engine
            .ax
            .register(semantic.node, semantic.role, semantic.name.clone())
            .map_err(err)?;
    }
    let action = mounted
        .actions
        .first()
        .cloned()
        .ok_or_else(|| JsValue::from_str("按钮行动未注册"))?;
    let count_in = count.clone();
    bind(&mut engine, &action, move || {
        let _ = count_in.set(count_in.get().unwrap_or(0) + 1);
    })
    .map_err(err)?;
    let replay_action = mounted
        .actions
        .iter()
        .find(|a| a.name == "replay")
        .cloned()
        .ok_or_else(|| JsValue::from_str("重播按钮行动未注册"))?;
    let replay_in = replay.clone();
    bind(&mut engine, &replay_action, move || {
        let _ = replay_in.set(replay_in.get().unwrap_or(0) + 1);
    })
    .map_err(err)?;

    let mut demo = Demo {
        engine,
        graph,
        root,
        mounted,
        count,
        last_count: 0,
        replay,
        last_replay: 0,
        dt: 1.0 / 60.0,
        surface,
        target,
        planner: PresentPlanner::new(),
    };
    // 首帧前启动入场过渡(MOTION-M5),整树淡入 + 上移。
    demo.engine.begin_enter_transition(demo.root);
    // 先同步渲染首帧,避免 rAF 前白屏。
    demo.frame().map_err(err)?;

    DEMO.with(|d| *d.borrow_mut() = Some(Rc::new(RefCell::new(demo))));
    Ok(())
}

/// 宿主每帧调用:消费输入 → 引擎一帧 → 呈现(`requestAnimationFrame` 由页面驱动)。
///
/// 把帧调度交给宿主 JS 是 Web 后端的常规集成方式;wasm 侧只暴露单帧推进。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn tick() -> Result<(), JsValue> {
    DEMO.with(|d| match d.borrow().as_ref() {
        Some(demo) => demo.borrow_mut().frame().map_err(err),
        None => Err(JsValue::from_str("demo 未初始化")),
    })
}

/// 调试探针:返回「焦点 + 文本输入内容/光标/锚点」(M8.4 组合输入 E2E 验证用)。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_text() -> Result<String, JsValue> {
    DEMO.with(|d| match d.borrow().as_ref() {
        Some(demo) => {
            let demo = demo.borrow();
            let engine = &demo.engine;
            let focus = engine.ax.focus();
            let input = engine
                .ax
                .entries()
                .find(|(_, e)| e.role == forma_kernel::Role::TextInput)
                .map(|(node, _)| node);
            let leaf = input.and_then(|node| {
                engine
                    .tree
                    .children(node)
                    .ok()
                    .and_then(|children| children.first().copied())
            });
            let content = leaf
                .and_then(|node| engine.leaf_texts.get(&node).map(|t| t.content.clone()))
                .unwrap_or_default();
            let caret = leaf.and_then(|node| engine.caret.get(&node).copied());
            Ok(format!(
                "focus={focus:?} input={input:?} content={content:?} caret={caret:?}"
            ))
        }
        None => Err(JsValue::from_str("demo 未初始化")),
    })
}

#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_queued() -> Result<u32, JsValue> {
    DEMO.with(|d| match d.borrow().as_ref() {
        Some(demo) => Ok(demo.borrow().surface.queued_event_count()),
        None => Err(JsValue::from_str("demo 未初始化")),
    })
}

/// 调试探针:当前点击计数。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_count() -> Result<u32, JsValue> {
    DEMO.with(|d| match d.borrow().as_ref() {
        Some(demo) => Ok(demo.borrow().count.get().unwrap_or(0)),
        None => Err(JsValue::from_str("demo 未初始化")),
    })
}

/// 调试探针:R-M6 上屏统计(JSON;E2E 断言静态帧确实被跳过)。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_present_stats() -> Result<String, JsValue> {
    DEMO.with(|d| match d.borrow().as_ref() {
        Some(demo) => {
            let stats = demo.borrow().planner.stats();
            Ok(format!(
                "{{\"frames\":{},\"full\":{},\"partial\":{},\"skipped\":{}}}",
                stats.frames, stats.full, stats.partial, stats.skipped
            ))
        }
        None => Err(JsValue::from_str("demo 未初始化")),
    })
}

/// 调试探针:交互节点的布局矩形(定位 E2E 点击坐标)。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_layout() -> Result<String, JsValue> {
    DEMO.with(|d| match d.borrow().as_ref() {
        Some(demo) => {
            let demo = demo.borrow();
            let engine = &demo.engine;
            let mut out = String::new();
            for (node, entry) in engine.ax.entries() {
                if let Some(layout) = engine.cache.final_layout(node) {
                    out.push_str(&format!(
                        "{node:?} {:?} {:?} @({},{}) {}x{}\n",
                        entry.role,
                        entry.name,
                        layout.location.x,
                        layout.location.y,
                        layout.size.width,
                        layout.size.height
                    ));
                }
            }
            Ok(out)
        }
        None => Err(JsValue::from_str("demo 未初始化")),
    })
}

/// [`forma_kernel::FormaError`] → `JsValue` 错误。
fn err(e: forma_kernel::FormaError) -> JsValue {
    JsValue::from_str(&format!("{e:?}"))
}
