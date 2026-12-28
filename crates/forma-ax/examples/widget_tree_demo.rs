//! 组件树端到端演示:DLP Token → 节点树 → 帧循环 → CPU 渲染 → PNG。
//!
//! 同一棵组件树用 `dlp-default` 与 `dlp-cjk` 两套皮肤各渲染一帧,验证
//! 语义原语 × DLP × 引擎链路(P0→P7)不依赖任何平台窗口系统。
//!
//! 运行:`cargo run -p forma-ax --example widget_tree_demo [输出目录]`
//! 产出:`widget-tree-default.png`、`widget-tree-cjk.png`(默认写到 target/widget-demo/)。

use std::io::BufWriter;
use std::path::{Path, PathBuf};

use forma_design::dlp::Tokens;
use forma_design::typography::{TextRole, text_metrics};
use forma_design::{ColorScheme, ContrastMode, Theme};
use forma_kernel::{FormaError, InsertPos, NodeId, PixelBuffer, ReactiveGraph, Role};
use forma_layout::{
    AlignItems, Dimension, Display, FlexDirection, JustifyContent, LengthPercentage, Overflow,
    Point, Rect, Size, Style,
};
use forma_render::{CpuBackend, encode_png};
use forma_runtime::FrameEngine;

/// 视口尺寸。
const VIEWPORT_W: u16 = 480;
/// 视口高度。
const VIEWPORT_H: u16 = 320;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("target/widget-demo"), PathBuf::from);
    std::fs::create_dir_all(&out_dir)?;

    let default_theme = Theme::by_id("default", ColorScheme::Light, ContrastMode::Standard)
        .ok_or("missing builtin theme: default")?;
    let cjk_theme = Theme::by_id("cjk", ColorScheme::Light, ContrastMode::Standard)
        .ok_or("missing builtin theme: cjk")?;
    let default_png = render_theme(&default_theme, "widget-tree-default", &out_dir)?;
    let cjk_png = render_theme(&cjk_theme, "widget-tree-cjk", &out_dir)?;

    println!("default 皮肤 → {}", default_png.display());
    println!("cjk 皮肤    → {}", cjk_png.display());
    Ok(())
}

/// 用指定主题渲染同一棵组件树并写出 PNG。
fn render_theme(
    theme: &Theme,
    name: &str,
    out_dir: &Path,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let tokens = &theme.tokens;
    let mut engine = FrameEngine::new(Size {
        width: f32::from(VIEWPORT_W),
        height: f32::from(VIEWPORT_H),
    });
    engine.set_backend(Box::new(CpuBackend::new(VIEWPORT_W, VIEWPORT_H)));

    let graph = ReactiveGraph::new();
    let _owner = graph.owner();

    let root = build_tree(&mut engine, tokens)?;
    engine.tick(&graph, root)?;
    // 第二帧:验证增量路径(缓存命中)后的录制仍一致。
    engine.tick(&graph, root)?;

    let scene = engine.record_scene(root)?;
    println!("[{name}] 场景项 {} 条", scene.items.len());
    let pixels = engine.capture_rgba()?;
    let mut opaque = 0usize;
    for px in pixels.rgba.as_chunks::<4>().0 {
        if px[3] > 0 {
            opaque += 1;
        }
    }
    println!(
        "[{name}] 覆盖 {} / {} px ({:.1}%)",
        opaque,
        (pixels.width * pixels.height) as usize,
        f64::from(u32::try_from(opaque).unwrap_or(u32::MAX))
            / f64::from(pixels.width * pixels.height)
            * 100.0
    );
    let path = out_dir.join(format!("{name}.png"));
    write_png(&path, &pixels)?;
    Ok(path)
}

/// 组装演示树:标题 → 卡片(标题/说明/按钮)→ 页脚。
fn build_tree(engine: &mut FrameEngine, tokens: &Tokens) -> Result<NodeId, FormaError> {
    let spacing = f32::from(tokens.spacing.lg);
    let root = add_node(
        engine,
        None,
        Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            size: Size {
                width: Dimension::length(f32::from(VIEWPORT_W)),
                height: Dimension::length(f32::from(VIEWPORT_H)),
            },
            padding: Rect {
                left: LengthPercentage::length(spacing),
                right: LengthPercentage::length(spacing),
                top: LengthPercentage::length(spacing),
                bottom: LengthPercentage::length(spacing),
            },
            gap: Size {
                width: LengthPercentage::length(f32::from(tokens.spacing.sm)),
                height: LengthPercentage::length(f32::from(tokens.spacing.sm)),
            },
            ..Style::default()
        },
        Some(tokens.colors.background),
    )?;
    engine.register_ax(root, Role::Generic, "演示窗口")?;

    let title = text_node(
        engine,
        root,
        tokens,
        TextRole::Title,
        "FormaUI 组件树演示",
        Some(tokens.colors.text),
    )?;
    engine.register_ax(title, Role::Heading, "FormaUI 组件树演示")?;

    let card = add_node(
        engine,
        Some(root),
        Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            size: Size {
                width: Dimension::percent(1.0),
                height: Dimension::auto(),
            },
            padding: Rect {
                left: LengthPercentage::length(16.0),
                right: LengthPercentage::length(16.0),
                top: LengthPercentage::length(16.0),
                bottom: LengthPercentage::length(16.0),
            },
            gap: Size {
                width: LengthPercentage::length(8.0),
                height: LengthPercentage::length(8.0),
            },
            ..Style::default()
        },
        Some(tokens.colors.surface),
    )?;
    engine.register_ax(card, Role::Generic, "内容卡片")?;

    let card_title = text_node(
        engine,
        card,
        tokens,
        TextRole::Body,
        "语义原语 × DLP × 引擎",
        Some(tokens.colors.text),
    )?;
    engine.register_ax(card_title, Role::Text, "语义原语 × DLP × 引擎")?;

    let subtitle = text_node(
        engine,
        card,
        tokens,
        TextRole::Caption,
        "同一棵组件树,两套皮肤",
        Some(tokens.colors.text_muted),
    )?;
    engine.register_ax(subtitle, Role::Text, "同一棵组件树,两套皮肤")?;

    // §4.4 两遍测量演示:容器定宽 → 长文本自动折行,按真实行数占高度。
    let paragraph = text_node(
        engine,
        card,
        tokens,
        TextRole::Body,
        "这是一段用于验证两遍测量的长文本:容器宽度固定,文本应当自动折行并按真实行数占高度,不再与下一行重叠。",
        Some(tokens.colors.text_muted),
    )?;
    engine.register_ax(paragraph, Role::Text, "两遍测量说明")?;

    let button = add_node(
        engine,
        Some(card),
        Style {
            display: Display::Flex,
            align_items: Some(AlignItems::Center),
            justify_content: Some(JustifyContent::Center),
            size: Size {
                width: Dimension::length(120.0),
                height: Dimension::length(40.0),
            },
            ..Style::default()
        },
        Some(tokens.colors.accent),
    )?;
    engine.register_ax(button, Role::Button, "运行")?;
    let button_label = text_node(
        engine,
        button,
        tokens,
        TextRole::Body,
        "运行",
        Some(tokens.colors.on_accent),
    )?;
    engine.register_ax(button_label, Role::Text, "运行按钮标签")?;

    // 可滚动列表(ADR-007 裁剪+滚动偏移):高 90 的裁剪视口,内容 4×30=120 溢出,
    // 滚动 40 后首行被裁掉、其余整体上移。
    let list = add_node(
        engine,
        Some(root),
        Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            size: Size {
                width: Dimension::percent(1.0),
                height: Dimension::length(90.0),
            },
            overflow: Point {
                x: Overflow::Visible,
                y: Overflow::Hidden,
            },
            gap: Size {
                width: LengthPercentage::length(0.0),
                height: LengthPercentage::length(0.0),
            },
            ..Style::default()
        },
        Some(tokens.colors.surface),
    )?;
    engine.register_ax(list, Role::List, "可滚动列表")?;
    for row in 0..4 {
        let row_node = add_node(
            engine,
            Some(list),
            Style {
                display: Display::Flex,
                size: Size {
                    width: Dimension::percent(1.0),
                    height: Dimension::length(30.0),
                },
                flex_shrink: 0.0,
                ..Style::default()
            },
            Some(if row % 2 == 0 {
                tokens.colors.background
            } else {
                blend(tokens.colors.background, tokens.colors.accent, 0.18)
            }),
        )?;
        engine.register_ax(
            row_node,
            Role::ListItem,
            if row == 0 {
                "列表项一"
            } else {
                "列表项"
            },
        )?;
    }
    engine.set_scroll_offset(list, 40.0)?;

    let footer = text_node(
        engine,
        root,
        tokens,
        TextRole::Caption,
        "P0→P7 单帧闭环 · 无平台窗口",
        Some(tokens.colors.text_muted),
    )?;
    engine.register_ax(footer, Role::Text, "单帧闭环说明")?;

    Ok(root)
}

/// 新建节点并挂载(可选父节点、样式、底色)。
fn add_node(
    engine: &mut FrameEngine,
    parent: Option<NodeId>,
    style: Style,
    fill: Option<[u8; 4]>,
) -> Result<NodeId, FormaError> {
    let node = engine.create_node();
    if let Some(parent) = parent {
        engine.insert_child(parent, node, InsertPos::Append)?;
    }
    let _ = engine.set_style(node, style);
    if let Some(rgba) = fill {
        engine.set_color(node, rgba);
    }
    Ok(node)
}

/// Derive `(font_size, weight, line_height_px)` from design tokens for a semantic text role.
fn text_style(tokens: &Tokens, role: TextRole) -> (f32, u16, Option<f32>) {
    let (font_size, weight, line_height) = text_metrics(tokens.type_scale, role);
    (font_size, weight, Some(line_height))
}

/// 叶子文本节点(高度由文本测量桥给出);`color` 是文字色,
/// 字形轮廓经 P5 场景以 `SceneItem::Path` 光栅化。
fn text_node(
    engine: &mut FrameEngine,
    parent: NodeId,
    tokens: &Tokens,
    role: TextRole,
    text: &str,
    color: Option<[u8; 4]>,
) -> Result<NodeId, FormaError> {
    let (font_size, weight, line_height_px) = text_style(tokens, role);
    let node = add_node(engine, Some(parent), Style::default(), color)?;
    engine.set_leaf_text(node, text, font_size, weight, line_height_px);
    Ok(node)
}

/// 两个不透明色按比例线性混合(demo 内联的浅色行底色)。
fn blend(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    let mix = |x: u8, y: u8| {
        let x = f32::from(x);
        let y = f32::from(y);
        (x + (y - x) * t).round() as u8
    };
    [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2]), 255]
}

/// 把 RGBA8 像素缓冲编码为 PNG。
fn write_png(path: &Path, pixels: &PixelBuffer) -> Result<(), Box<dyn std::error::Error>> {
    let bytes = encode_png(pixels)?;
    let file = std::fs::File::create(path)?;
    let mut writer = BufWriter::new(file);
    std::io::Write::write_all(&mut writer, &bytes)?;
    Ok(())
}
