//! 富文本演示(文本 M4):同一叶子内按字节范围覆盖字重/字号,
//! 布局测量与字形轮廓都走 span 感知路径 → PNG。
//!
//! 运行:`cargo run -p forma-rust-dsl --example rich_text_demo [输出目录]`
//! 产出:`rich-default.png`(默认 target/rich-demo/)。

use std::path::PathBuf;

use forma_engine::FrameEngine;
use forma_kernel::{InsertPos, ReactiveGraph};
use forma_layout::{
    Dimension, Display, FlexDirection, LeafSpan, LengthPercentage, Rect, Size, Style,
};
use forma_render::{CpuBackend, encode_png};

const VIEWPORT_W: u16 = 480;
const VIEWPORT_H: u16 = 320;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("target/rich-demo"), PathBuf::from);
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
    engine.set_leaf_text(title, "FormaUI 富文本", 20.0, 600, Some(28.0));
    engine.colors.insert(title, [24, 24, 27, 255]);

    let mixed = engine.tree.create_node();
    engine.tree.insert_child(root, mixed, InsertPos::Append)?;
    let content = "普通正文 14px 与 粗体大字 28px 混排";
    let needle = "粗体大字";
    let start = content.find(needle).map_or(0, |p| p as u32);
    engine.set_leaf_rich_text(
        mixed,
        content,
        14.0,
        400,
        None,
        vec![LeafSpan {
            start,
            end: start + needle.len() as u32,
            weight: 700,
            size: 28.0,
        }],
    );
    engine.colors.insert(mixed, [24, 24, 27, 255]);

    let graph = ReactiveGraph::new();
    engine.tick(&graph, root)?;
    engine.tick(&graph, root)?;

    let frame = engine
        .backend
        .readback_rgba(None)
        .map_err(|e| Box::<dyn std::error::Error>::from(format!("{e}")))?;
    let path = out_dir.join("rich-default.png");
    std::fs::write(&path, encode_png(&frame)?)?;
    println!("富文本 → {}", path.display());

    // 文本 M8.5:编辑后 span 区间迁移(插入前缀不吞样式,粗体仍只覆盖原片段)。
    engine.set_text_caret(mixed, 0);
    assert!(engine.insert_text(mixed, "前缀:"), "插入前缀");
    engine.tick(&graph, root)?;
    engine.tick(&graph, root)?;
    let (spans, content) = {
        let leaf = engine
            .leaf_texts
            .get(&mixed)
            .ok_or_else(|| Box::<dyn std::error::Error>::from("mixed leaf missing"))?;
        let spans = leaf
            .spans
            .iter()
            .map(|s| (s.start, s.end))
            .collect::<Vec<_>>();
        (spans, leaf.content.clone())
    };
    println!("编辑后 span={spans:?} content={content:?}");
    let frame = engine
        .backend
        .readback_rgba(None)
        .map_err(|e| Box::<dyn std::error::Error>::from(format!("{e}")))?;
    let path = out_dir.join("rich-edited.png");
    std::fs::write(&path, encode_png(&frame)?)?;
    println!("编辑后富文本 → {}", path.display());
    Ok(())
}
