//! 表单控件演示(白板下一步① M8):Forma-Rust DSL 声明 Input/Checkbox/Radio,
//! 挂载 → 帧循环 → CPU 渲染 → PNG,并打印无障碍树里的表单指纹。
//!
//! 运行:`cargo run -p forma-rust-dsl --example form_demo [输出目录]`
//! 产出:`form-default.png`(默认 target/form-demo/)。

use std::path::PathBuf;

use forma_engine::{EngineInput, FrameEngine};
use forma_kernel::ReactiveGraph;
use forma_kernel::events::EventType;
use forma_kernel::{InputSource, Key};
use forma_layout::{Point, Size};
use forma_render::{CpuBackend, encode_png};
use forma_rust_dsl::prelude::*;

const VIEWPORT_W: u16 = 360;
const VIEWPORT_H: u16 = 240;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("target/form-demo"), PathBuf::from);
    std::fs::create_dir_all(&out_dir)?;

    let mut engine = FrameEngine::new(Size {
        width: f32::from(VIEWPORT_W),
        height: f32::from(VIEWPORT_H),
    });
    engine.backend = Box::new(CpuBackend::new(VIEWPORT_W, VIEWPORT_H));

    let view = Element::column(10.0)
        .padding(20.0)
        .width(f32::from(VIEWPORT_W))
        .fill([250, 250, 250, 255])
        .push(Text::title("FormaUI 表单").color([24, 24, 27, 255]))
        .push(Input::new("昵称", "张三").fill([255, 255, 255, 255]))
        .push(Checkbox::new("接收通知").checked(true))
        .push(Radio::new("标准版").disabled(true));
    let mounted = mount(&mut engine, None, &View::Element(view))?;
    for sem in &mounted.semantics {
        engine.ax.register(sem.node, sem.role, &sem.name)?;
        if !sem.states.is_empty() {
            engine.ax.update_states(sem.node, sem.states)?;
        }
    }
    let graph = ReactiveGraph::new();
    engine.tick(&graph, mounted.root)?;
    engine.tick(&graph, mounted.root)?;

    let frame = engine
        .backend
        .readback_rgba(None)
        .map_err(|e| Box::<dyn std::error::Error>::from(format!("{e}")))?;
    let path = out_dir.join("form-default.png");
    std::fs::write(&path, encode_png(&frame)?)?;

    // 合成一次 Tab(原生键路径):焦点应落到第一个表单控件,聚焦环随帧渲染。
    engine.tick_with_inputs(
        &graph,
        mounted.root,
        &[EngineInput {
            event_type: EventType::KeyDown,
            source: InputSource::Human,
            at: Point { x: 0.0, y: 0.0 },
            delta: 0.0,
            key: Some(Key::Tab),
            shift: false,
        }],
    )?;
    let tabbed = engine
        .backend
        .readback_rgba(None)
        .map_err(|e| Box::<dyn std::error::Error>::from(format!("{e}")))?;
    let tab_path = out_dir.join("form-tab-default.png");
    std::fs::write(&tab_path, encode_png(&tabbed)?)?;
    println!("tab 后焦点 → {}", tab_path.display());

    let mut forms = 0u32;
    for (node, entry) in engine.ax.entries() {
        if entry.role.is_interactive() && !entry.name.is_empty() {
            let states = engine.ax.states(node).map(|s| s.bits()).unwrap_or(0);
            println!(
                "{:?} name={:?} states=0x{states:04x}",
                entry.role, entry.name
            );
            forms += 1;
        }
    }
    println!("form controls: {forms}");
    println!("form 皮肤 → {}", path.display());
    Ok(())
}
