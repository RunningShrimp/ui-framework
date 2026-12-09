//! DLP 皮肤画廊(设计层 M2):同一棵语义树,四套皮肤各渲染一张 PNG。
//!
//! 运行:`cargo run -p forma-rust-dsl --example dlp_gallery [输出目录]`
//! 产出:`{dlp-id}.png`(默认 target/dlp-demo/)。

use std::path::PathBuf;

use forma_design::{PrimitiveKind, SurfaceRole, TriggerIntent, VisualState, pack};
use forma_engine::FrameEngine;
use forma_kernel::{InsertPos, ReactiveGraph};
use forma_layout::{Dimension, Display, FlexDirection, LengthPercentage, Rect, Size, Style};
use forma_render::{CpuBackend, encode_png};

const W: u16 = 360;
const H: u16 = 240;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("target/dlp-demo"), PathBuf::from);
    std::fs::create_dir_all(&out_dir)?;

    for id in [
        "dlp-default",
        "dlp-cjk",
        "dlp-android-m3e",
        "dlp-high-contrast",
    ] {
        let skin = pack(id).ok_or_else(|| format!("missing pack {id}"))?;
        let tokens = skin.tokens();
        let canvas = skin.directive(
            PrimitiveKind::Surface(SurfaceRole::Canvas),
            VisualState::Rest,
            None,
        );
        let action = skin.directive(
            PrimitiveKind::ActionTrigger,
            VisualState::Rest,
            Some(TriggerIntent::Primary),
        );

        let mut engine = FrameEngine::new(Size {
            width: f32::from(W),
            height: f32::from(H),
        });
        engine.backend = Box::new(CpuBackend::new(W, H));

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
                    width: Dimension::length(f32::from(W)),
                    height: Dimension::length(f32::from(H)),
                },
                ..Style::default()
            },
        );
        engine.colors.insert(root, canvas.fill);

        let title = engine.tree.create_node();
        engine.tree.insert_child(root, title, InsertPos::Append)?;
        engine.set_leaf_text(
            title,
            skin.id(),
            f32::from(tokens.type_scale.title),
            600,
            Some(
                f32::from(tokens.type_scale.title) * f32::from(tokens.type_scale.line_height_pct)
                    / 100.0,
            ),
        );
        engine.colors.insert(title, tokens.colors.text);

        let desc = engine.tree.create_node();
        engine.tree.insert_child(root, desc, InsertPos::Append)?;
        engine.set_leaf_text(
            desc,
            "同一棵语义树 · 四套皮肤",
            f32::from(tokens.type_scale.caption),
            400,
            Some(
                f32::from(tokens.type_scale.caption) * f32::from(tokens.type_scale.line_height_pct)
                    / 100.0,
            ),
        );
        engine.colors.insert(desc, tokens.colors.text_muted);

        let button = engine.tree.create_node();
        engine.tree.insert_child(root, button, InsertPos::Append)?;
        engine.styles.insert(
            button,
            Style {
                size: Size {
                    width: Dimension::length(120.0),
                    height: Dimension::length(40.0),
                },
                padding: Rect {
                    left: LengthPercentage::length(f32::from(action.padding)),
                    right: LengthPercentage::length(f32::from(action.padding)),
                    top: LengthPercentage::length(f32::from(action.padding)),
                    bottom: LengthPercentage::length(f32::from(action.padding)),
                },
                ..Style::default()
            },
        );
        engine.colors.insert(button, action.fill);
        engine
            .ax
            .register(button, forma_kernel::Role::Button, "动作")?;

        let label = engine.tree.create_node();
        engine.tree.insert_child(button, label, InsertPos::Append)?;
        engine.set_leaf_text(
            label,
            "主行动",
            f32::from(tokens.type_scale.body),
            400,
            None,
        );
        engine.colors.insert(label, action.foreground);
        engine.ax.register(label, forma_kernel::Role::Text, "")?;

        let graph = ReactiveGraph::new();
        engine.tick(&graph, root)?;
        engine.tick(&graph, root)?;

        let frame = engine
            .backend
            .readback_rgba(None)
            .map_err(|e| Box::<dyn std::error::Error>::from(format!("{e}")))?;
        let path = out_dir.join(format!("{id}.png"));
        std::fs::write(&path, encode_png(&frame)?)?;
        println!("{id} → {}", path.display());
    }
    Ok(())
}
