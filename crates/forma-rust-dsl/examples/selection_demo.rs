//! 文本选区高亮演示(文本 M4b):同一叶子内按字节区间选中,选中段以半透明
//! accent 覆盖绘制在字形之上 → PNG。
//!
//! 运行:`cargo run -p forma-rust-dsl --example selection_demo [输出目录]`
//! 产出:`selection-default.png`(默认 target/selection-demo/)。

use std::path::PathBuf;

use forma_engine::FrameEngine;
use forma_kernel::{InsertPos, ReactiveGraph};
use forma_layout::{Dimension, Display, FlexDirection, LengthPercentage, Rect, Size, Style};
use forma_render::{CpuBackend, encode_png};

const VIEWPORT_W: u16 = 480;
const VIEWPORT_H: u16 = 240;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("target/selection-demo"), PathBuf::from);
    std::fs::create_dir_all(&out_dir)?;

    let mut engine = FrameEngine::new(Size {
        width: f32::from(VIEWPORT_W),
        height: f32::from(VIEWPORT_H),
    });
    engine.backend = Box::new(CpuBackend::new(VIEWPORT_W, VIEWPORT_H));

    let root = engine.tree.create_node();
    let edge = LengthPercentage::length(20.0);
    engine.styles.insert(
        root,
        Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            gap: Size {
                width: LengthPercentage::length(12.0),
                height: LengthPercentage::length(12.0),
            },
            padding: Rect {
                left: edge,
                right: edge,
                top: edge,
                bottom: edge,
            },
            size: Size {
                width: Dimension::length(f32::from(VIEWPORT_W)),
                height: Dimension::length(f32::from(VIEWPORT_H)),
            },
            ..Style::default()
        },
    );
    engine.colors.insert(root, [250, 250, 250, 255]);

    let title = engine.tree.create_node();
    engine.tree.insert_child(root, title, InsertPos::Append)?;
    engine.set_leaf_text(title, "FormaUI 文本选区", 20.0, 600, Some(28.0));
    engine.colors.insert(title, [24, 24, 27, 255]);

    let body = engine.tree.create_node();
    engine.tree.insert_child(root, body, InsertPos::Append)?;
    let content = "选中这段文字可以高亮显示";
    let needle = "这段";
    let start = content.find(needle).map_or(0, |p| p as u32);
    engine.set_leaf_text(body, content, 16.0, 400, Some(24.0));
    engine.colors.insert(body, [24, 24, 27, 255]);
    engine.set_text_selection(body, start as usize, (start + needle.len() as u32) as usize);

    let graph = ReactiveGraph::new();
    engine.tick(&graph, root)?;

    let frame = engine.capture_rgba()?;
    let png = encode_png(&frame)?;
    let path = out_dir.join("selection-default.png");
    std::fs::write(&path, png)?;
    println!("selection → {}", path.display());
    Ok(())
}
