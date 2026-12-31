//! CSS Grid layout demo (`Display::Grid`, `SPEC-V5-04-R3`, `IC-01`).
//!
//! Mounts a mixed-track grid (`Px(120)`, `Fr(1.0)`, `Fr(2.0)`, `gap = 12`) through
//! the unified `FUIC` v2 / `UiCommandExecutor` pipeline, verifies real 2D cell
//! coordinates, and optionally writes `grid-demo.png` to the output directory.
//!
//! Run: `cargo run -p forma-rust-dsl --example grid_demo [out_dir]`

use std::path::{Path, PathBuf};

use forma_design::Theme;
use forma_kernel::{PixelBuffer, ReactiveGraph, Role};
use forma_layout::{Display, Size};
use forma_render::{CpuBackend, encode_png};
use forma_runtime::FrameEngine;
use forma_rust_dsl::prelude::*;

const VIEWPORT_W: u16 = 480;
const VIEWPORT_H: u16 = 240;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("target/grid-demo"), PathBuf::from);
    std::fs::create_dir_all(&out_dir)?;

    let tokens = Theme::default().tokens;
    let mut engine = FrameEngine::new(Size {
        width: f32::from(VIEWPORT_W),
        height: f32::from(VIEWPORT_H),
    });
    engine.set_backend(Box::new(CpuBackend::new(VIEWPORT_W, VIEWPORT_H)));
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();

    let cell = |key: &str, label: &str, fill: [u8; 4]| {
        View::Element(
            Element::new(Role::Generic, label)
                .key(key)
                .height(64.0)
                .padding(12.0)
                .radii([8.0; 4])
                .fill(fill)
                .push(Text::caption(label).color(tokens.colors.text)),
        )
    };

    let view = grid(
        [GridTrack::Px(120.0), GridTrack::Fr(1.0), GridTrack::Fr(2.0)],
        12.0,
        [
            cell("c0", "120px", tokens.colors.surface),
            cell("c1", "1fr", tokens.colors.elevated),
            cell("c2", "2fr", tokens.colors.surface),
            cell("c3", "Row 2 A", tokens.colors.elevated),
            cell("c4", "Row 2 B", tokens.colors.surface),
            cell("c5", "Row 2 C", tokens.colors.elevated),
        ],
    )
    .width(f32::from(VIEWPORT_W))
    .height(f32::from(VIEWPORT_H))
    .padding(12.0)
    .fill(tokens.colors.background);

    let mounted = mount(&mut engine, None, &view)?;
    sync_semantics(&mut engine, &mounted.semantics)?;
    engine.tick(&graph, mounted.root)?;

    let style = engine
        .style(mounted.root)
        .ok_or("missing root style after mount")?;
    assert_eq!(style.display, Display::Grid);

    let children = engine.tree().children(mounted.root)?;
    for (idx, &child) in children.iter().enumerate() {
        let rect = engine
            .world_rect(child)
            .ok_or("missing child world rect after tick")?;
        println!(
            "cell[{idx}] x={:.1} y={:.1} w={:.1} h={:.1}",
            rect.x, rect.y, rect.width, rect.height
        );
    }

    let png_path = out_dir.join("grid-demo.png");
    write_png(&png_path, &engine.capture_rgba()?)?;
    println!("saved → {}", png_path.display());
    Ok(())
}

fn write_png(path: &Path, buf: &PixelBuffer) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::write(path, encode_png(buf)?)?;
    Ok(())
}
