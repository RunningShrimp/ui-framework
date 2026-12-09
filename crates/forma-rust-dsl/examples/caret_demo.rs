//! 文本光标演示(文本 M4c):叶子内按字节索引绘制光标条 → PNG。
//!
//! 运行:`cargo run -p forma-rust-dsl --example caret_demo [输出目录]`
//! 产出:`caret-default.png`(默认 target/caret-demo/)。闪烁由宿主节拍驱动,
//! 本演示渲染常亮光标(与 `prefers-reduced-motion` 降级形态一致)。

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
        .map_or_else(|| PathBuf::from("target/caret-demo"), PathBuf::from);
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
    engine.set_leaf_text(title, "FormaUI 文本光标", 20.0, 600, Some(28.0));
    engine.colors.insert(title, [24, 24, 27, 255]);

    let body = engine.tree.create_node();
    engine.tree.insert_child(root, body, InsertPos::Append)?;
    let text = "光标停在这里继续输入";
    // 「里」字之后:1 个汉字 3 字节,光标停在其结束处。
    let caret = text.find('里').map_or(0, |p| p + '里'.len_utf8());
    engine.set_leaf_text(body, text, 16.0, 400, Some(24.0));
    engine.colors.insert(body, [24, 24, 27, 255]);
    engine.set_text_caret(body, caret);

    let graph = ReactiveGraph::new();
    engine.tick(&graph, root)?;

    let frame = engine.capture_rgba()?;
    let png = encode_png(&frame)?;
    let path = out_dir.join("caret-default.png");
    std::fs::write(&path, png)?;
    println!("caret → {}", path.display());
    Ok(())
}
