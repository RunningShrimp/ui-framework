//! 动效运行时演示:滚动惯性(fling)逐帧推进(platform-dlp §3.3)。
//!
//! 同一棵裁剪列表:先 `begin_scroll_fling` 施加速度,再逐帧 `step_motion(1/60)`
//! 并 `tick`,抓取 0/4/9 帧对比偏移与画面。验证三件事:
//!
//! 1. **速度驱动**:偏移随帧递增,不依赖平台滚动条;
//! 2. **指数摩擦**:帧间位移递减(`ScrollInertia` 的 FRICTION=4/s);
//! 3. **边界停止**:内容到底后偏移钳制在 `max_scroll`,不再抖动。
//!
//! 运行:`cargo run -p forma-ax --example motion_demo [输出目录]`
//! 产出:`fling-{0,4,9}.png`(默认写到 `target/motion-demo/`)。

use std::path::PathBuf;

use forma_design::dlp::{DefaultPack, DesignLanguagePack, Tokens};
use forma_engine::FrameEngine;
use forma_kernel::{FormaError, ReactiveGraph, Role};
use forma_layout::Size;
use forma_render::{CpuBackend, encode_png};
use forma_rust_dsl::mount::{Mounted, Semantic};
use forma_rust_dsl::prelude::*;

const VIEWPORT_W: u16 = 480;
const VIEWPORT_H: u16 = 320;
const DT: f32 = 1.0 / 60.0;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("target/motion-demo"), PathBuf::from);
    std::fs::create_dir_all(&out_dir)?;

    let tokens = DefaultPack.tokens();
    let mut engine = FrameEngine::new(Size {
        width: f32::from(VIEWPORT_W),
        height: f32::from(VIEWPORT_H),
    });
    engine.backend = Box::new(CpuBackend::new(VIEWPORT_W, VIEWPORT_H));
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();

    let view = build_view(&tokens);
    let mounted = mount(&mut engine, None, &view)?;
    sync_semantics(&mut engine, &mounted.semantics)?;
    engine.tick(&graph, mounted.root)?;

    let Some(list) = find_node(&mounted, "fling list") else {
        return Err("list node missing".into());
    };
    engine.set_scroll_offset(list, 0.0)?;
    engine.begin_scroll_fling(list, 600.0);

    println!("帧  偏移(px)  本帧位移");
    let mut last = 0.0_f32;
    for frame in 0..10 {
        let moved = engine.step_motion(DT);
        engine.tick(&graph, mounted.root)?;
        let offset = engine.scroll.get(&list).copied().unwrap_or(0.0);
        println!("{frame:>2}  {offset:>8.2}  {:>8.2}", offset - last);
        if frame == 0 || frame == 4 || frame == 9 {
            let path = out_dir.join(format!("fling-{frame}.png"));
            let pixels = engine.capture_rgba()?;
            std::fs::write(&path, encode_png(&pixels)?)?;
            println!("  → {}", path.display());
        }
        last = offset;
        let _ = moved;
    }
    Ok(())
}

fn build_view(tokens: &Tokens) -> View {
    let mut list = Element::new(Role::List, "fling list").clip().height(120.0);
    for i in 1..=8 {
        list = list.push(Text::new(format!("列表项 {i}")).color(tokens.colors.text));
    }
    Element::column(8.0)
        .padding(16.0)
        .fill(tokens.colors.background)
        .push(Text::title("滚动惯性").color(tokens.colors.text))
        .push(list)
        .into()
}

fn sync_semantics(engine: &mut FrameEngine, semantics: &[Semantic]) -> Result<(), FormaError> {
    for semantic in semantics {
        engine
            .ax
            .register(semantic.node, semantic.role, &semantic.name)?;
    }
    Ok(())
}

fn find_node(mounted: &Mounted, name: &str) -> Option<forma_kernel::NodeId> {
    mounted
        .semantics
        .iter()
        .find(|s| s.name == name)
        .map(|s| s.node)
}
