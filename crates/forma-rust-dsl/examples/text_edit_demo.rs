//! 文本 M8.2 演示:方向键移动光标、Shift 扩展选区。
//!
//! 输出 `target/text-edit-demo/text-edit-default.png`。

use forma_engine::FrameEngine;
use forma_kernel::events::Key;
use forma_kernel::{InsertPos, ReactiveGraph, Role};
use forma_layout::{Dimension, Size, Style};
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
            ..Style::default()
        },
    );

    let text = engine.tree.create_node();
    engine.tree.insert_child(root, text, InsertPos::Append)?;
    engine.styles.insert(
        text,
        Style {
            size: Size {
                width: Dimension::length(WIDTH as f32),
                height: Dimension::length(40.0),
            },
            ..Style::default()
        },
    );
    engine.set_leaf_text(text, "你好世界abc 光标移动与选区", 20.0, 400, Some(28.0));
    engine.colors.insert(text, [24, 24, 27, 255]);
    engine.ax.register(text, Role::TextInput, "编辑区")?;
    engine.ax.set_focus(Some(text))?;
    engine.set_text_caret(text, 0);

    // 光标右移三个全角字符(各 3 字节):0 → 9。
    for _ in 0..3 {
        engine.apply_text_key(text, Key::ArrowRight, false);
    }
    // Shift+右 扩展两个字符:选区 (9, 15)。
    for _ in 0..2 {
        engine.apply_text_key(text, Key::ArrowRight, true);
    }
    let report = engine.tick(&graph, root)?;
    println!(
        "frame={} caret={:?} selection={:?}",
        report.frame,
        engine.caret.get(&text),
        engine.selection.get(&text)
    );

    let pixels = engine.capture_rgba()?;
    let path = std::path::Path::new("target/text-edit-demo");
    std::fs::create_dir_all(path)?;
    std::fs::write(
        path.join("text-edit-default.png"),
        forma_render::encode_png(&pixels)?,
    )?;
    println!(
        "text-edit → {}",
        path.join("text-edit-default.png").display()
    );
    Ok(())
}
