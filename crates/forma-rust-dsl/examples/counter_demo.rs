//! Forma-Rust DSL v2 演示:零生命周期 `ViewContext` + `ModifierExt` + `MountedApp::mount`。
//!
//! 运行:`cargo run -p forma-rust-dsl --example counter_demo`
//! 产出:`target/rust-dsl-demo/counter.png`。

use std::path::PathBuf;

use forma_kernel::{EventType, InputSource, ReactiveGraph, RiskTier, Role};
use forma_layout::{Point, Size};
use forma_render::{CpuBackend, encode_png};
use forma_runtime::EngineInput;
use forma_rust_dsl::prelude::*;

const VIEWPORT_W: u16 = 480;
const VIEWPORT_H: u16 = 320;

fn counter_app(cx: ViewContext) -> Result<impl FnMut() -> Result<View, FormaError>, FormaError> {
    let count = cx.signal(0u32)?;
    Ok(move || {
        let (inc, n) = (count.clone(), count.get()?);
        let m = Modifier::new()
            .agent_action("increment", "Increment", RiskTier::ReversibleMutation)
            .on_click(&cx, move || inc.set(inc.get().unwrap_or(0) + 1));
        let rows = vec![
            title("Counter"),
            text(format!("Count: {n}")),
            button("Increment", m),
        ];
        Ok(column(12.0, rows))
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut engine = FrameEngine::new(Size {
        width: f32::from(VIEWPORT_W),
        height: f32::from(VIEWPORT_H),
    });
    engine.set_backend(Box::new(CpuBackend::new(VIEWPORT_W, VIEWPORT_H)));
    let cx = ViewContext::new(ReactiveGraph::new());
    let view_fn = counter_app(cx.clone())?;
    let mut app = MountedApp::mount(engine, cx, view_fn)?;

    for tool in &app.mounted().agent_actions {
        println!(
            "[agent] forma/invoke_agent_action name={} risk={:?} desc={}",
            tool.name, tool.risk, tool.description
        );
    }
    let btn_node = app
        .engine()
        .ax()
        .entries()
        .find(|(_, e)| e.role == Role::Button && e.name == "Increment")
        .ok_or_else(|| std::io::Error::other("button missing"))?
        .0;
    let rect = app
        .engine()
        .world_rect(btn_node)
        .ok_or_else(|| std::io::Error::other("button not laid out"))?;
    let click_at = Point {
        x: rect.x + rect.width * 0.5,
        y: rect.y + rect.height * 0.5,
    };
    app.tick(&[EngineInput {
        event_type: EventType::Click,
        source: InputSource::Human,
        at: click_at,
        delta: 0.0,
        key: None,
        shift: false,
    }])?;
    let count_label = app
        .engine()
        .ax()
        .entries()
        .find(|(_, e)| e.name.starts_with("Count: "))
        .map(|(_, e)| e.name)
        .unwrap_or_default();
    println!("[counter] {count_label}");

    let pixels = app.engine_mut().capture_rgba()?;
    let png = encode_png(&pixels)?;
    let out_dir = PathBuf::from("target/rust-dsl-demo");
    std::fs::create_dir_all(&out_dir)?;
    let path = out_dir.join("counter.png");
    std::fs::write(&path, png)?;
    println!("[counter] frame -> {}", path.display());
    Ok(())
}
