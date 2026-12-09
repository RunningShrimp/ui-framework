//! 文本 M8.3b 演示:字符插入、退格、撤销与重做(M8.3b:重做栈+合并窗口)。
//!
//! 输出 `target/text-input-demo/text-input-default.png`。

use forma_engine::FrameEngine;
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
    engine.set_leaf_text(text, "输入演示", 20.0, 400, Some(28.0));
    engine.colors.insert(text, [24, 24, 27, 255]);
    engine.ax.register(text, Role::TextInput, "编辑区")?;
    engine.ax.set_focus(Some(text))?;
    engine.set_text_caret(text, 0);

    // 光标处插入前缀。
    engine.insert_text(text, "FormaUI ");
    // 光标移到行尾,退格一次(删除「示」),再撤销恢复。
    engine.apply_text_key(text, forma_kernel::events::Key::End, false);
    engine.backspace(text);
    let content_of = |engine: &FrameEngine, node| {
        engine
            .leaf_texts
            .get(&node)
            .map(|leaf| leaf.content.clone())
            .unwrap_or_default()
    };
    let after_backspace = content_of(&engine, text);
    engine.undo_text(text);
    let after_undo = content_of(&engine, text);
    let redo_ok = engine.redo_text(text);
    let after_redo = content_of(&engine, text);
    println!(
        "backspace→{after_backspace} | undo→{after_undo} | redo({redo_ok})→{after_redo} | caret={:?}",
        engine.caret.get(&text)
    );

    let report = engine.tick(&graph, root)?;
    println!("frame={}", report.frame);

    let pixels = engine.capture_rgba()?;
    let path = std::path::Path::new("target/text-input-demo");
    std::fs::create_dir_all(path)?;
    std::fs::write(
        path.join("text-input-default.png"),
        forma_render::encode_png(&pixels)?,
    )?;
    println!(
        "text-input → {}",
        path.join("text-input-default.png").display()
    );
    Ok(())
}
