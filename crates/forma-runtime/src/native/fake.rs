//! 脚本化事件源:在无窗口环境(CI/测试)驱动与真实宿主相同的「事件 → 帧」路径。
//!
//! 与 Web 的 `index.html` 循环、原生后端的 Cocoa 循环同构:
//! 平台事件 → [`super::NativeEvent`] → 壳层事件入队 / 引擎输入 → 帧。

#![allow(deprecated)]

use crate::EngineInput;
use forma_kernel::{FormaError, ReactiveGraph};

use crate::{HeadlessShell, ShellEvent, ShellRuntime, Surface, WindowId};

use super::scheduler::FrameScheduler;
use super::translate::{NativeEvent, input_event, shell_event, window_spec};

/// 壳层事件注入(测试/脚本专用;`Surface` 契约本身不含入队)。
pub trait EventInject {
    /// 入队一个壳层事件。
    fn inject(&mut self, event: ShellEvent);
}

impl EventInject for HeadlessShell {
    fn inject(&mut self, event: ShellEvent) {
        self.push_event(event);
    }
}

/// 脚本步骤。
#[derive(Clone, Debug)]
pub enum ScriptStep {
    /// 平台事件(开窗/尺寸/焦点/指针/键/滚轮,按类型自动分流)。
    Native(NativeEvent),
    /// 直接投递引擎输入到指定窗口(指针坐标已就绪的场景)。
    Inputs(WindowId, Vec<EngineInput>),
    /// 驱动一帧。
    Frame,
}

/// 脚本执行结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScriptReport {
    /// 已处理的壳层事件数(含开窗)。
    pub events: usize,
    /// 已投递的引擎输入批次。
    pub inputs: usize,
    /// 已驱动帧数。
    pub frames: usize,
    /// 是否收到关闭请求。
    pub exited: bool,
}

/// 脚本化事件源。
#[derive(Clone, Debug, Default)]
pub struct FakeEventLoop {
    steps: Vec<ScriptStep>,
}

impl FakeEventLoop {
    /// 以步骤构造。
    #[must_use]
    pub fn new(steps: Vec<ScriptStep>) -> Self {
        Self { steps }
    }

    /// 顺序执行脚本;返回累计报告。
    ///
    /// # Errors
    /// 壳层/引擎错误原样透传。
    pub fn run<S: Surface + EventInject>(
        &self,
        runtime: &mut ShellRuntime<S>,
        graph: &ReactiveGraph,
    ) -> Result<ScriptReport, FormaError> {
        run_script(runtime, graph, &self.steps)
    }
}

/// 顺序执行脚本。
///
/// # Errors
/// 壳层/引擎错误原样透传。
pub fn run_script<S: Surface + EventInject>(
    runtime: &mut ShellRuntime<S>,
    graph: &ReactiveGraph,
    steps: &[ScriptStep],
) -> Result<ScriptReport, FormaError> {
    let mut scheduler = FrameScheduler::new();
    let mut report = ScriptReport::default();
    for step in steps {
        match step {
            ScriptStep::Native(event) => {
                if let Some(spec) = window_spec(event) {
                    runtime.open(&spec)?;
                    report.events += 1;
                } else if let Some(shell) = shell_event(event) {
                    runtime.shell_mut().inject(shell);
                    report.events += 1;
                } else if let Some(input) = input_event(event) {
                    let id = super::translate::event_id(event).ok_or_else(|| {
                        FormaError::InvalidOperation {
                            reason: "输入事件缺少窗口句柄".to_owned(),
                        }
                    })?;
                    runtime.tick_with_inputs(id, graph, &[input])?;
                    report.inputs += 1;
                }
            }
            ScriptStep::Inputs(id, inputs) => {
                runtime.tick_with_inputs(*id, graph, inputs)?;
                report.inputs += 1;
            }
            ScriptStep::Frame => {
                let frame = scheduler.frame(runtime, graph)?;
                report.frames += 1;
                report.exited |= frame.exited;
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::FrameEngine;
    use crate::{WindowId, WindowSpec};
    use forma_kernel::{EventPhase, EventType, InsertPos, Role};
    use forma_layout::{Dimension, Display, FlexDirection, LengthPercentage, Rect, Size, Style};
    use std::cell::Cell;
    use std::rc::Rc;

    fn window_id_of(runtime: &mut ShellRuntime<HeadlessShell>) -> WindowId {
        runtime
            .open(&WindowSpec::new("测试窗口", 320, 200))
            .expect("开窗")
    }

    #[test]
    fn fake_loop_open_frame_close_exits() {
        let graph = ReactiveGraph::new();
        let mut runtime = ShellRuntime::new(HeadlessShell::new());
        let loop_ = FakeEventLoop::new(vec![
            ScriptStep::Native(NativeEvent::Open {
                title: "窗口".to_owned(),
                width: 320,
                height: 200,
                scale_factor: 1.0,
            }),
            ScriptStep::Frame,
            ScriptStep::Native(NativeEvent::Close { id: WindowId(1) }),
            ScriptStep::Frame,
        ]);
        let report = loop_.run(&mut runtime, &graph).expect("脚本");
        assert!(report.exited, "关闭请求应使帧报告退出");
        assert_eq!(report.events, 2);
    }

    #[test]
    fn fake_loop_click_on_button_dispatches_listener() {
        let graph = ReactiveGraph::new();
        let count = Rc::new(Cell::new(0));
        let mut engine = FrameEngine::new(Size {
            width: 200.0,
            height: 120.0,
        });
        let root = engine.create_node();
        engine
            .set_style(
                root,
                Style {
                    display: Display::Flex,
                    flex_direction: FlexDirection::Column,
                    padding: Rect {
                        left: LengthPercentage::length(20.0),
                        right: LengthPercentage::length(20.0),
                        top: LengthPercentage::length(20.0),
                        bottom: LengthPercentage::length(20.0),
                    },
                    ..Style::default()
                },
            )
            .expect("根样式");
        let button = engine.create_node();
        engine
            .insert_child(root, button, InsertPos::Append)
            .expect("挂载按钮");
        engine
            .set_style(
                button,
                Style {
                    display: Display::Flex,
                    size: Size {
                        width: Dimension::length(100.0),
                        height: Dimension::length(40.0),
                    },
                    ..Style::default()
                },
            )
            .expect("按钮样式");
        engine
            .register_ax(button, Role::Button, "加一")
            .expect("按钮语义");
        let hit = count.clone();
        engine
            .add_listener(button, EventType::Click, EventPhase::Bubble, move |_| {
                hit.set(hit.get() + 1);
            })
            .expect("监听");

        let mut runtime = ShellRuntime::new(HeadlessShell::new());
        let id = window_id_of(&mut runtime);
        runtime.attach(id, engine, root).expect("附着");

        let loop_ = FakeEventLoop::new(vec![
            ScriptStep::Native(NativeEvent::Redraw { id }),
            ScriptStep::Frame,
            ScriptStep::Native(NativeEvent::PointerPressed {
                id,
                x: 30.0,
                y: 30.0,
            }),
            ScriptStep::Native(NativeEvent::PointerReleased {
                id,
                x: 30.0,
                y: 30.0,
            }),
            ScriptStep::Frame,
        ]);
        let report = loop_.run(&mut runtime, &graph).expect("脚本");
        assert_eq!(report.inputs, 2, "两次指针事件应各投递一批输入");
        assert_eq!(count.get(), 1, "点击应经派发链到达监听器一次");
    }

    #[test]
    fn fake_loop_resize_updates_engine_viewport() {
        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 320.0,
            height: 200.0,
        });
        let root = engine.create_node();
        engine
            .set_style(
                root,
                Style {
                    display: Display::Flex,
                    flex_direction: FlexDirection::Column,
                    ..Style::default()
                },
            )
            .expect("根样式");
        let mut runtime = ShellRuntime::new(HeadlessShell::new());
        let id = window_id_of(&mut runtime);
        runtime.attach(id, engine, root).expect("附着");

        let loop_ = FakeEventLoop::new(vec![
            ScriptStep::Native(NativeEvent::Resize {
                id,
                width: 400,
                height: 300,
                scale_factor: 1.0,
            }),
            ScriptStep::Frame,
        ]);
        loop_.run(&mut runtime, &graph).expect("脚本");
        let viewport = runtime.engine(id).expect("窗口引擎").viewport();
        assert_eq!((viewport.width, viewport.height), (400.0, 300.0));
    }
}
