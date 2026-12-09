//! 锁步演示:HeadlessShell 窗口事件 → FrameEngine 帧循环 → CPU 渲染 PNG。
//!
//! 不依赖任何平台窗口系统,演示壳层 M1 契约:
//! `open → poll(Opened) → apply_event(Resized) → tick(P3 重排) → readback/PNG
//!  → apply_event(CloseRequested) → 泵退出`。
//!
//! 运行:`cargo run -p forma-shell --example shell_lockstep_demo [输出目录]`
//! 产出:`shell-window-480x320.png`、`shell-window-640x480.png`。

use std::io::BufWriter;
use std::path::{Path, PathBuf};

use forma_design::dlp::{DesignLanguagePack, Tokens};
use forma_design::typography::TextRole;
use forma_engine::FrameEngine;
use forma_kernel::{FormaError, InsertPos, NodeId, PixelBuffer, ReactiveGraph, Role};
use forma_layout::{Dimension, Display, FlexDirection, LengthPercentage, Rect, Size, Style};
use forma_render::{CpuBackend, encode_png};
use forma_shell::{HeadlessShell, ShellEvent, Surface, WindowSpec, apply_event};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("target/shell-demo"), PathBuf::from);
    std::fs::create_dir_all(&out_dir)?;

    let tokens = forma_design::dlp::DefaultPack.tokens();
    let mut shell = HeadlessShell::new();
    let window = shell.open(&WindowSpec::new("FormaUI 壳层演示", 480, 320))?;

    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 320.0,
    });
    engine.backend = Box::new(CpuBackend::new(480, 320));
    let graph = ReactiveGraph::new();

    // 首个事件:窗口已创建。
    let events = shell.poll();
    println!("[boot] 事件 {} 个,首个 {:?}", events.len(), events.first());
    for event in &events {
        assert!(!apply_event(&mut engine, event));
    }

    let root = build_tree(&mut engine, &tokens)?;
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
    engine.backend = Box::new(CpuBackend::new(640, 480));
    engine.tick(&graph, root)?;
    render_png(&mut engine, &out_dir, "shell-window-640x480.png")?;

    // P7 语义增量与关闭请求。
    let update = engine.ax.take_tree_update();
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
fn build_tree(engine: &mut FrameEngine, tokens: &Tokens) -> Result<NodeId, FormaError> {
    let spacing = f32::from(tokens.spacing.lg);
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
                left: LengthPercentage::length(spacing),
                right: LengthPercentage::length(spacing),
                top: LengthPercentage::length(spacing),
                bottom: LengthPercentage::length(spacing),
            },
            gap: Size {
                width: LengthPercentage::length(12.0),
                height: LengthPercentage::length(12.0),
            },
            ..Style::default()
        },
        Some(tokens.colors.background),
    )?;
    engine.ax.register(root, Role::Generic, "壳层演示窗口")?;

    let title = text_node(engine, root, tokens, TextRole::Title, "FormaUI 壳层演示")?;
    engine
        .ax
        .register(title, Role::Heading, "FormaUI 壳层演示")?;
    let body = text_node(
        engine,
        root,
        tokens,
        TextRole::Body,
        "窗口事件 → P3 重排 → CPU 渲染",
    )?;
    engine.ax.register(body, Role::Text, "事件链路说明")?;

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
        Some(tokens.colors.accent),
    )?;
    engine.ax.register(button, Role::Button, "运行")?;
    let label = text_node(engine, button, tokens, TextRole::Body, "运行")?;
    engine.ax.register(label, Role::Text, "运行按钮文字")?;

    let footer = text_node(
        engine,
        root,
        tokens,
        TextRole::Caption,
        "HeadlessShell · 无平台窗口",
    )?;
    engine.ax.register(footer, Role::Text, "页脚")?;
    Ok(root)
}

fn add_node(
    engine: &mut FrameEngine,
    parent: Option<NodeId>,
    style: Style,
    color: Option<[u8; 4]>,
) -> Result<NodeId, FormaError> {
    let node = engine.tree.create_node();
    if let Some(parent) = parent {
        engine.tree.insert_child(parent, node, InsertPos::Append)?;
    }
    engine.styles.insert(node, style);
    if let Some(rgba) = color {
        engine.colors.insert(node, rgba);
    }
    Ok(node)
}

fn text_node(
    engine: &mut FrameEngine,
    parent: NodeId,
    tokens: &Tokens,
    role: TextRole,
    text: &str,
) -> Result<NodeId, FormaError> {
    let size = tokens.type_scale.font_size(role);
    let line = tokens.type_scale.line_height_px(role);
    let weight = if role == TextRole::Title { 600 } else { 400 };
    let color = if role == TextRole::Caption {
        tokens.colors.text_muted
    } else {
        tokens.colors.text
    };
    let node = engine.tree.create_node();
    engine.tree.insert_child(parent, node, InsertPos::Append)?;
    engine.styles.insert(
        node,
        Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            ..Style::default()
        },
    );
    engine.set_leaf_text(node, text, f32::from(size), weight, Some(line));
    engine.colors.insert(node, color);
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
