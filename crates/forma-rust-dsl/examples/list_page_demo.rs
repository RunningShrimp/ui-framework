//! 列表页演示:键控重排与 @eN 引用稳定性。
//!
//! 同一列表先按 `alpha, beta, gamma` 渲染一帧,再以键控差量重排为
//! `gamma, alpha, beta` 渲染第二帧,验证三件事:
//!
//! 1. **节点身份复用**:每行带稳定 `key`,重排后 key 对应的 `NodeId` 不变;
//! 2. **@eN 稳定**:语义锚点按 `NodeId` 全序编号,重排不改变任何节点身份;
//! 3. **语义不变**:重排只换文档序,不产生节点增删或角色/名称变更。
//!
//! 运行:`cargo run -p forma-rust-dsl --example list_page_demo [输出目录]`
//! 产出:`list-before.png`、`list-after.png`(默认写到 `target/list-demo/`)。

use std::io::BufWriter;
use std::path::{Path, PathBuf};

use forma_design::dlp::{DefaultPack, Tokens};
use forma_kernel::{FormaError, NodeId, PixelBuffer, ReactiveGraph, Role};
use forma_layout::Size;
use forma_render::{CpuBackend, encode_png};
use forma_runtime::FrameEngine;
use forma_rust_dsl::mount::{Mounted, Semantic};
use forma_rust_dsl::prelude::*;

/// 视口尺寸。
const VIEWPORT_W: u16 = 480;
/// 视口高度。
const VIEWPORT_H: u16 = 320;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("target/list-demo"), PathBuf::from);
    std::fs::create_dir_all(&out_dir)?;

    let tokens = DefaultPack.tokens();
    let mut engine = FrameEngine::new(Size {
        width: f32::from(VIEWPORT_W),
        height: f32::from(VIEWPORT_H),
    });
    engine.set_backend(Box::new(CpuBackend::new(VIEWPORT_W, VIEWPORT_H)));
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();

    // 第一帧:alpha, beta, gamma。
    let order_before = ["alpha", "beta", "gamma"];
    let page_before = page_view(&tokens, &order_before);
    let mut mounted = mount(&mut engine, None, &page_before)?;
    sync_semantics(&mut engine, &mounted.semantics)?;
    engine.tick(&graph, mounted.root)?;

    let rows_before = row_nodes(&mounted);
    let ax_before = semantic_summary(&engine);
    write_png(&out_dir.join("list-before.png"), &engine.capture_rgba()?)?;

    // 第二帧:键控重排为 gamma, alpha, beta(内容与 key 不变,只换顺序)。
    let order_after = ["gamma", "alpha", "beta"];
    let page_after = page_view(&tokens, &order_after);
    update(&mut engine, &mut mounted, &page_after)?;
    sync_semantics(&mut engine, &mounted.semantics)?;
    engine.tick(&graph, mounted.root)?;

    let rows_after = row_nodes(&mounted);
    let ax_after = semantic_summary(&engine);
    let added = ax_after
        .iter()
        .filter(|entry| !ax_before.contains(entry))
        .count();
    let removed = ax_before
        .iter()
        .filter(|entry| !ax_after.contains(entry))
        .count();
    write_png(&out_dir.join("list-after.png"), &engine.capture_rgba()?)?;

    // 证据输出。
    println!("== 文档序(先序遍历) ==");
    println!("重排前: {:?}", names_of(&rows_before));
    println!("重排后: {:?}", names_of(&rows_after));
    println!("\n== 节点身份(键 → NodeId) ==");
    for (name, node) in &rows_before {
        let kept = rows_after
            .iter()
            .find(|(n, _)| n == name)
            .is_some_and(|(_, id)| id == node);
        println!(
            "{name}: {} → {} ({})",
            node.index,
            rows_after
                .iter()
                .find(|(n, _)| n == name)
                .map_or(0, |(_, id)| id.index),
            if kept { "复用" } else { "重建" }
        );
    }
    println!("\n== 语义差异 ==\nadded={added} removed={removed}");

    println!("\nbefore → {}", out_dir.join("list-before.png").display());
    println!("after  → {}", out_dir.join("list-after.png").display());
    Ok(())
}

/// 页面视图:标题 + 键控列表 + 页脚;`order` 决定行的文档序。
fn page_view(tokens: &Tokens, order: &[&str]) -> View {
    let mut list = Element::new(Role::List, "任务列表")
        .with_gap(8.0)
        .width(f32::from(VIEWPORT_W) - 40.0)
        .height(160.0)
        .clip();
    for name in order {
        list = list.push(row_view(tokens, name));
    }

    Element::new(Role::Generic, "列表页")
        .with_gap(12.0)
        .width(f32::from(VIEWPORT_W))
        .height(f32::from(VIEWPORT_H))
        .padding(20.0)
        .fill(tokens.colors.background)
        .push(View::Text(Text::title("FormaUI · 列表页")))
        .push(View::Text(
            Text::caption("键控重排:节点身份不变,@eN 跨帧稳定").color(tokens.colors.text_muted),
        ))
        .push(View::Element(list))
        .push(View::Text(
            Text::caption("P0→P7 单帧闭环 · 无平台窗口").color(tokens.colors.text_muted),
        ))
        .into()
}

/// 一行列表项:key 即身份(重排复用),底色按 key 固定(不随位置变化)。
fn row_view(tokens: &Tokens, name: &str) -> View {
    let fill = match name {
        "alpha" => tokens.colors.accent,
        "beta" => blend(tokens.colors.surface, tokens.colors.accent, 0.25),
        _ => tokens.colors.elevated,
    };
    Element::new(Role::Button, name)
        .key(name)
        .height(44.0)
        .padding(10.0)
        .fill(fill)
        .push(View::Text(Text::new(name).color(tokens.colors.text)))
        .into()
}

/// 把 `mount`/`update` 收集的语义注册进无障碍树(宿主侧接线面)。
fn sync_semantics(engine: &mut FrameEngine, semantics: &[Semantic]) -> Result<(), FormaError> {
    for semantic in semantics {
        engine.register_ax(semantic.node, semantic.role, &semantic.name)?;
    }
    Ok(())
}

/// 文档序的列表项 `(name, NodeId)`(先父后子的语义登记表过滤)。
fn row_nodes(mounted: &Mounted) -> Vec<(String, NodeId)> {
    mounted
        .semantics
        .iter()
        .filter(|semantic| semantic.role == Role::Button)
        .map(|semantic| (semantic.name.clone(), semantic.node))
        .collect()
}

/// 只取名字序列(文档序)。
fn names_of(rows: &[(String, NodeId)]) -> Vec<String> {
    rows.iter().map(|(name, _)| name.clone()).collect()
}

/// 语义树条目快照 `(NodeId, Role, name)`(按 `NodeId` 全序)。
fn semantic_summary(engine: &FrameEngine) -> Vec<(NodeId, Role, String)> {
    let mut entries = Vec::new();
    engine.ax().each_entry(|node, entry| {
        entries.push((node, entry.role, entry.name.clone()));
        true
    });
    entries
}

/// 两个不透明色按比例线性混合。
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
