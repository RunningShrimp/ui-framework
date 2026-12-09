//! 入场过渡演示:子树淡入 + 上移(MOTION-M5,platform-dlp §3.3 spatial 档)。
//!
//! 同一棵组件树:卡片节点先 `begin_enter_transition`,再逐帧 `step_motion(1/60)`
//! 并 `tick`,抓取 0/2/4/8/12 帧对比透明度与位移。验证三件事:
//!
//! 1. **淡入**:不透明度从 0 平滑升到 1(alpha 通道逐帧变化);
//! 2. **位移**:子树整体从 +8px 回到原位;
//! 3. **静止清理**:过渡结束后 `fades` 表自动清空,后续帧不再重绘。
//!
//! 运行:`cargo run -p forma-ax --example scene_transition_demo [输出目录]`
//! 产出:`enter-{0,2,4,8,12}.png`(默认写到 `target/scene-demo/`)。

use std::path::PathBuf;

use forma_design::dlp::{DefaultPack, DesignLanguagePack, Tokens};
use forma_engine::FrameEngine;
use forma_kernel::{FormaError, ReactiveGraph, Role};
use forma_layout::Size;
use forma_render::{CpuBackend, encode_png};
use forma_rust_dsl::mount::{Mounted, Semantic};
use forma_rust_dsl::prelude::*;

const VIEWPORT_W: u16 = 320;
const VIEWPORT_H: u16 = 200;
const DT: f32 = 1.0 / 60.0;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("target/scene-demo"), PathBuf::from);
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

    let Some(card) = find_node(&mounted, "enter card") else {
        return Err("card node missing".into());
    };
    engine.begin_enter_transition(card);

    for frame in 0..13 {
        engine.step_motion(DT);
        engine.tick(&graph, mounted.root)?;
        if matches!(frame, 0 | 2 | 4 | 8 | 12) {
            let path = out_dir.join(format!("enter-{frame}.png"));
            let pixels = engine.capture_rgba()?;
            std::fs::write(&path, encode_png(&pixels)?)?;
            println!("frame {frame:>2} → {}", path.display());
        }
    }
    Ok(())
}

fn build_view(tokens: &Tokens) -> View {
    let card = Element::new(Role::Generic, "enter card")
        .fill(tokens.colors.surface)
        .padding(12.0)
        .width(240.0)
        .push(Text::new("卡片随过渡淡入并上移").color(tokens.colors.text));
    Element::column(12.0)
        .padding(20.0)
        .fill(tokens.colors.background)
        .push(Text::title("入场过渡").color(tokens.colors.text))
        .push(card)
        .push(Text::new("spatial 档:240ms / 8px").color(tokens.colors.text_muted))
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
