//! 文本 M8.4 演示:输入法组合(预编辑/提交/单步撤销)与多行 Enter。
//!
//! 输出 `target/text-composition-demo/text-composition-default.png`。

use forma_engine::{EngineInput, FrameEngine};
use forma_kernel::{InputSource, InsertPos, Key, ReactiveGraph, Role, events::EventType};
use forma_layout::{Dimension, Point, Size, Style};
use forma_render::CpuBackend;

const WIDTH: u32 = 480;
const HEIGHT: u32 = 240;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(Size {
        width: WIDTH as f32,
        height: HEIGHT as f32,
    });
    engine.backend = Box::new(CpuBackend::new(WIDTH as u16, HEIGHT as u16));

    let root = engine.tree.create_node();
    engine.styles.insert(
        root,
        Style {
            size: Size {
                width: Dimension::length(WIDTH as f32),
                height: Dimension::length(HEIGHT as f32),
            },
            padding: forma_layout::Rect {
                left: forma_layout::LengthPercentage::length(16.0),
                right: forma_layout::LengthPercentage::length(16.0),
                top: forma_layout::LengthPercentage::length(16.0),
                bottom: forma_layout::LengthPercentage::length(16.0),
            },
            ..Style::default()
        },
    );
    engine.colors.insert(root, [250, 250, 250, 255]);

    let text = engine.tree.create_node();
    engine.tree.insert_child(root, text, InsertPos::Append)?;
    engine.styles.insert(
        text,
        Style {
            size: Size {
                width: Dimension::length(360.0),
                height: Dimension::length(100.0),
            },
            ..Style::default()
        },
    );
    engine.set_leaf_text(text, "", 18.0, 400, Some(26.0));
    engine.set_leaf_multiline(text, true);
    engine.colors.insert(text, [24, 24, 27, 255]);
    engine.ax.register(text, Role::TextInput, "留言")?;
    engine.ax.set_focus(Some(text))?;
    engine.set_text_caret(text, 0);

    // 第一段:输入法组合(预编辑 "ni" → "你好"),提交为单个撤销步。
    engine.begin_composition(text);
    engine.update_composition(text, "ni");
    engine.update_composition(text, "你好");
    engine.commit_composition(text, "你好");

    // Enter:多行文本插入硬换行(独立撤销步)。
    let enter = EngineInput {
        event_type: EventType::KeyDown,
        source: InputSource::Human,
        at: Point { x: 0.0, y: 0.0 },
        delta: 0.0,
        key: Some(Key::Enter),
        shift: false,
    };
    engine.tick_with_inputs(&graph, root, &[enter])?;

    // 第二段:再次组合提交 "世界"。
    engine.begin_composition(text);
    engine.update_composition(text, "shi");
    engine.commit_composition(text, "世界");

    let content = engine
        .leaf_texts
        .get(&text)
        .map(|leaf| leaf.content.clone())
        .unwrap_or_default();
    println!("content = {:?}", content);
    println!("caret = {:?}", engine.caret.get(&text));
    println!("can_undo = {}", engine.can_undo_text(text));

    let report = engine.tick(&graph, root)?;
    println!(
        "frame {} passes {} compact {}",
        report.frame, report.layout_passes, report.compact_rendered
    );

    let pixels = engine
        .backend
        .readback_rgba(None)
        .map_err(|error| format!("读回失败: {error:?}"))?;
    std::fs::write(
        "target/text-composition-demo/text-composition-default.png",
        forma_render::encode_png(&pixels)?,
    )?;
    println!("composition → target/text-composition-demo/text-composition-default.png");
    Ok(())
}
