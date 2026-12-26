//! 锁步演示:HeadlessShell 窗口事件 → FrameEngine 帧循环 → CPU 渲染 PNG。
//!
//! 不依赖任何平台窗口系统,演示壳层 M1 契约:
//! `open → poll(Opened) → apply_event(Resized) → tick(P3 重排) → readback/PNG
//!  → apply_event(CloseRequested) → 泵退出`。
//!
//! 运行:`cargo run -p forma-runtime --example shell_lockstep_demo [输出目录]`
//! 产出:`shell-window-480x320.png`、`shell-window-640x480.png`。

use std::io::BufWriter;
use std::path::{Path, PathBuf};

use forma_kernel::{FormaError, InsertPos, NodeId, PixelBuffer, ReactiveGraph, Role};
use forma_layout::{Dimension, Display, FlexDirection, LengthPercentage, Rect, Size, Style};
use forma_render::{CpuBackend, encode_png};
use forma_runtime::FrameEngine;
use forma_runtime::{HeadlessShell, ShellEvent, Surface, WindowSpec, apply_event};

const SPACING_LG: f32 = 24.0;
const COLOR_BACKGROUND: [u8; 4] = [250, 250, 250, 255];
const COLOR_TEXT: [u8; 4] = [24, 24, 27, 255];
const COLOR_TEXT_MUTED: [u8; 4] = [107, 114, 128, 255];
const COLOR_ACCENT: [u8; 4] = [59, 130, 246, 255];
const LINE_HEIGHT_PCT: f32 = 140.0;

#[derive(Copy, Clone, PartialEq, Eq)]
enum TextRole {
    Title,
    Body,
    Caption,
}

impl TextRole {
    fn font_size(self) -> f32 {
        match self {
            Self::Title => 20.0,
            Self::Body => 14.0,
            Self::Caption => 12.0,
        }
    }

    fn line_height_px(self) -> f32 {
        self.font_size() * LINE_HEIGHT_PCT / 100.0
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("target/shell-demo"), PathBuf::from);
    std::fs::create_dir_all(&out_dir)?;

    let mut shell = HeadlessShell::new();
    let window = shell.open(&WindowSpec::new("FormaUI 壳层演示", 480, 320))?;

    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 320.0,
    });
    engine.set_backend(Box::new(CpuBackend::new(480, 320)));
    let graph = ReactiveGraph::new();

    // 首个事件:窗口已创建。
    let events = shell.poll();
    println!("[boot] 事件 {} 个,首个 {:?}", events.len(), events.first());
    for event in &events {
        assert!(!apply_event(&mut engine, event));
    }

    let root = build_tree(&mut engine)?;
    engine.tick(&graph, root)?;
    render_png(&mut engine, &out_dir, "shell-window-480x320.png")?;

    // 壳层缩放到 640×480:viewport 更新 → P3 重排 → 新尺寸 PNG。
    shell.push_event(ShellEvent::Resized {
        id: window,
        width: 640,
        height: 480,
        scale_factor: 1.0,
    });
    for event in shell.poll() {
        assert!(!apply_event(&mut engine, &event));
    }
    engine.set_backend(Box::new(CpuBackend::new(640, 480)));
    engine.tick(&graph, root)?;
    render_png(&mut engine, &out_dir, "shell-window-640x480.png")?;

    // P7 语义增量与关闭请求。
    let update = engine.take_ax_tree_update();
    println!("[P7] 增量 TreeUpdate: {update:?}");
    shell.push_event(ShellEvent::CloseRequested { id: window });
    let mut exit = false;
    for event in shell.poll() {
        exit |= apply_event(&mut engine, &event);
    }
    println!("[close] 事件泵退出 = {exit}");
    assert!(exit);
    assert!(shell.close(window).is_ok());
    assert!(!shell.is_open(window));
    Ok(())
}

/// 组装演示树:标题 → 说明 → 按钮 → 页脚。
fn build_tree(engine: &mut FrameEngine) -> Result<NodeId, FormaError> {
    let root = add_node(
        engine,
        None,
        Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            size: Size {
                width: Dimension::percent(1.0),
                height: Dimension::percent(1.0),
            },
            padding: Rect {
                left: LengthPercentage::length(SPACING_LG),
                right: LengthPercentage::length(SPACING_LG),
                top: LengthPercentage::length(SPACING_LG),
                bottom: LengthPercentage::length(SPACING_LG),
            },
            gap: Size {
                width: LengthPercentage::length(12.0),
                height: LengthPercentage::length(12.0),
            },
            ..Style::default()
        },
        Some(COLOR_BACKGROUND),
    )?;
    engine.register_ax(root, Role::Generic, "壳层演示窗口")?;

    let title = text_node(engine, root, TextRole::Title, "FormaUI 壳层演示")?;
    engine.register_ax(title, Role::Heading, "FormaUI 壳层演示")?;
    let body = text_node(
        engine,
        root,
        TextRole::Body,
        "窗口事件 → P3 重排 → CPU 渲染",
    )?;
    engine.register_ax(body, Role::Text, "事件链路说明")?;

    let button = add_node(
        engine,
        Some(root),
        Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            size: Size {
                width: Dimension::length(140.0),
                height: Dimension::length(40.0),
            },
            ..Style::default()
        },
        Some(COLOR_ACCENT),
    )?;
    engine.register_ax(button, Role::Button, "运行")?;
    let label = text_node(engine, button, TextRole::Body, "运行")?;
    engine.register_ax(label, Role::Text, "运行按钮文字")?;

    let footer = text_node(
        engine,
        root,
        TextRole::Caption,
        "HeadlessShell · 无平台窗口",
    )?;
    engine.register_ax(footer, Role::Text, "页脚")?;
    Ok(root)
}

fn add_node(
    engine: &mut FrameEngine,
    parent: Option<NodeId>,
    style: Style,
    color: Option<[u8; 4]>,
) -> Result<NodeId, FormaError> {
    let node = engine.create_node();
    if let Some(parent) = parent {
        engine.insert_child(parent, node, InsertPos::Append)?;
    }
    let _ = engine.set_style(node, style);
    if let Some(rgba) = color {
        engine.set_color(node, rgba);
    }
    Ok(node)
}

fn text_node(
    engine: &mut FrameEngine,
    parent: NodeId,
    role: TextRole,
    text: &str,
) -> Result<NodeId, FormaError> {
    let size = role.font_size();
    let line = role.line_height_px();
    let weight = if role == TextRole::Title { 600 } else { 400 };
    let color = if role == TextRole::Caption {
        COLOR_TEXT_MUTED
    } else {
        COLOR_TEXT
    };
    let node = engine.create_node();
    engine.insert_child(parent, node, InsertPos::Append)?;
    let _ = engine.set_style(
        node,
        Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            ..Style::default()
        },
    );
    engine.set_leaf_text(node, text, size, weight, Some(line));
    engine.set_color(node, color);
    Ok(node)
}

fn render_png(
    engine: &mut FrameEngine,
    out_dir: &Path,
    name: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let pixels: PixelBuffer = engine.capture_rgba()?;
    let png = encode_png(&pixels)?;
    let path = out_dir.join(name);
    let file = std::fs::File::create(&path)?;
    let mut writer = BufWriter::new(file);
    use std::io::Write as _;
    writer.write_all(&png)?;
    println!(
        "[png] {} ({}×{})",
        path.display(),
        pixels.width,
        pixels.height
    );
    Ok(())
}
