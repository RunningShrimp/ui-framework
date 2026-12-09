//! Forma-Rust 前端 M2 演示:信号计数 → 事件回调 → 增量更新 → PNG。
//!
//! 链路:挂载视图树 → 绑定按钮点击 → 模拟一次点击(引擎 P0 命中派发)→
//! 回调改写信号 → 同一棵子树增量更新文案 → 再渲染一帧落 PNG。
//!
//! 运行:`cargo run -p forma-rust-dsl --example counter_demo`
//! 产出:`target/rust-dsl-demo/counter.png`。

use std::path::PathBuf;

use forma_engine::{EngineInput, FrameEngine};
use forma_kernel::{EventType, InputSource, ReactiveGraph, RiskTier};
use forma_layout::{Point, Size};
use forma_render::{CpuBackend, encode_png};
use forma_rust_dsl::prelude::*;

const VIEWPORT_W: u16 = 480;
const VIEWPORT_H: u16 = 320;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut engine = FrameEngine::new(Size {
        width: f32::from(VIEWPORT_W),
        height: f32::from(VIEWPORT_H),
    });
    engine.backend = Box::new(CpuBackend::new(VIEWPORT_W, VIEWPORT_H));

    let graph = ReactiveGraph::new();
    let cx = Scope::new(&graph);
    let count = cx.signal(0u32)?;

    let view = View::Element(
        Element::column(12.0)
            .padding(20.0)
            .push(Text::title("Forma-Rust 前端"))
            .push(Text::new(format!("点击 {} 次", count.get()?)))
            .push(
                Button::new("加一").action("inc").agent_action(
                    AgentActionTool::new("increment", RiskTier::ReversibleMutation)
                        .description("把点击计数加一"),
                ),
            ),
    );

    // UI-as-API:宿主把 agent_actions 映射为 MCP 工具(此处打印清单)。
    let root = engine.tree.create_node();
    let mut mounted = mount(&mut engine, Some(root), &view)?;
    for tool in &mounted.agent_actions {
        println!(
            "[agent] forma/invoke_agent_action name={} risk={:?} desc={}",
            tool.name, tool.risk, tool.description
        );
    }
    let action = mounted.actions[0].clone();
    let count_in = count.clone();
    bind(&mut engine, &action, move || {
        let _ = count_in.set(count_in.get().unwrap_or(0) + 1);
    })?;

    // 首帧布局(命中测试依赖上一帧布局)。
    engine.tick(&graph, root)?;
    let button_layout = engine
        .cache
        .final_layout(action.node)
        .ok_or_else(|| std::io::Error::other("按钮未完成布局"))?;
    let click_at = Point {
        x: button_layout.location.x + button_layout.size.width / 2.0,
        y: button_layout.location.y + button_layout.size.height / 2.0,
    };
    engine.tick_with_inputs(
        &graph,
        root,
        &[EngineInput {
            event_type: EventType::Click,
            source: InputSource::Human,
            at: click_at,
            delta: 0.0,
            key: None,
            shift: false,
        }],
    )?;
    println!("[counter] 点击后计数 = {}", count.get()?);

    // 增量更新文案(节点复用),再渲染最终帧。
    let updated = View::Element(
        Element::column(12.0)
            .padding(20.0)
            .push(Text::title("Forma-Rust 前端"))
            .push(Text::new(format!("点击 {} 次", count.get()?)))
            .push(Button::new("加一").action("inc")),
    );
    update(&mut engine, &mut mounted, &updated)?;
    engine.tick(&graph, root)?;

    let pixels = engine.backend.readback_rgba(None)?;
    let png = encode_png(&pixels)?;
    let out_dir = PathBuf::from("target/rust-dsl-demo");
    std::fs::create_dir_all(&out_dir)?;
    let path = out_dir.join("counter.png");
    std::fs::write(&path, png)?;
    println!("[counter] 计数帧 → {}", path.display());
    Ok(())
}
