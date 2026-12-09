//! 壳层 M2 事件泵演示:HeadlessShell + ShellRuntime 驱动一个窗口到关闭。
//!
//! 运行:`cargo run -p forma-shell --example event_pump_demo`
//! 演示链路:open → attach → 注入 Resized/Redraw/CloseRequested → pump 逐帧。

use forma_engine::FrameEngine;
use forma_kernel::{InsertPos, ReactiveGraph};
use forma_layout::{Dimension, Size, Style};
use forma_shell::{HeadlessShell, ShellEvent, ShellRuntime, WindowSpec};

fn main() {
    let mut runtime = ShellRuntime::new(HeadlessShell::new());
    let spec = WindowSpec::new("FormaUI 事件泵", 480, 320);
    let id = runtime.open(&spec).expect("open");
    let (engine, root) = tree_engine();
    runtime.attach(id, engine, root).expect("attach");

    // 模拟平台推送:窗口尺寸变化 + 三次重绘 + 关闭。
    runtime.shell_mut().push_event(ShellEvent::Resized {
        id,
        width: 640,
        height: 480,
        scale_factor: 1.0,
    });
    for _ in 0..3 {
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
    }
    runtime
        .shell_mut()
        .push_event(ShellEvent::CloseRequested { id });

    let graph = ReactiveGraph::new();
    let mut frame = 0;
    loop {
        let report = runtime.pump(&graph).expect("pump");
        println!(
            "pump#{frame}: events={} redraws={} exited={} attached={}",
            report.events,
            report.redraws,
            report.exited,
            runtime.attached()
        );
        frame += 1;
        if report.exited {
            break;
        }
    }
}

/// 单窗口最小树:root(整窗) + 一个标题盒。
fn tree_engine() -> (FrameEngine, forma_kernel::NodeId) {
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 320.0,
    });
    let root = engine.tree.create_node();
    let card = engine.tree.create_node();
    engine
        .tree
        .insert_child(root, card, InsertPos::Append)
        .expect("insert");
    for (node, w, h) in [(root, 480.0, 320.0), (card, 200.0, 80.0)] {
        engine.styles.insert(
            node,
            Style {
                size: Size {
                    width: Dimension::length(w),
                    height: Dimension::length(h),
                },
                ..Style::default()
            },
        );
    }
    (engine, root)
}
