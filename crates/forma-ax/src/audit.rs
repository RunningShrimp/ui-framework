//! 人体工学审计(`audit_ergonomics` M1):EI-01/02/03/04/08 的确定性检查。
//!
//! 规范锚点:platform-design-languages §5.1 红线表;core-engine §2.2(L6 工具)、
//! §4.1 P4;ai-native §2.3(工具族 1)。只读 `FrameEngine` 既有状态,不改帧循环。

use forma_engine::FrameEngine;
use forma_kernel::{AxStates, NodeId, Role};

/// 精密指针(EI-01 Fine)默认目标下限(CSS px)。
pub const DEFAULT_MIN_TARGET_PX: f32 = 24.0;
/// 相邻交互热区最小间距(EI-01,dp)。
pub const MIN_TARGET_GAP_PX: f32 = 8.0;
/// 正文字号阈值(EI-02 大文本判定,px)。
pub const LARGE_TEXT_PX: f32 = 24.0;
/// 正文对比度下限(WCAG 2.2 AA,普通文本)。
pub const MIN_TEXT_CONTRAST: f32 = 4.5;
/// 大文本对比度下限。
pub const MIN_LARGE_TEXT_CONTRAST: f32 = 3.0;
/// 焦点环对比度下限(EI-04)。
pub const MIN_FOCUS_RING_CONTRAST: f32 = 3.0;
/// 行高比下限(EI-03)。
pub const MIN_LINE_HEIGHT_RATIO: f32 = 1.4;
/// 焦点环宽度(px,规范 ≥2)。
pub const FOCUS_RING_WIDTH_PX: f32 = 2.0;

/// 一条人体工学违例(精确到节点,供「错误即 Prompt」自愈)。
#[derive(Debug, Clone, PartialEq)]
pub struct ErgonomicsViolation {
    /// 不变量编号(`EI-01` … `EI-08`)。
    pub invariant: &'static str,
    /// 违例节点。
    pub node: NodeId,
    /// 修复建议式描述。
    pub message: String,
}

/// 单次审计报告。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ErgonomicsReport {
    /// 参与检查的节点数。
    pub checked: u32,
    /// 违例列表(稳定序:按检查顺序)。
    pub violations: Vec<ErgonomicsViolation>,
}

impl ErgonomicsReport {
    /// 序列化为 MCP 工具返回 JSON。
    #[must_use]
    /// 仅违例列表的 JSON 数组(工具面用;`to_json` 是完整报告)。
    pub fn violations_json(&self) -> String {
        let violations: Vec<serde_json::Value> = self
            .violations
            .iter()
            .map(|v| {
                serde_json::json!({
                    "invariant": v.invariant,
                    "node": { "index": v.node.index, "generation": v.node.generation },
                    "message": v.message,
                })
            })
            .collect();
        serde_json::to_string(&violations).unwrap_or_else(|_| "[]".to_owned())
    }

    /// 完整报告 JSON(`{checked, violations}`);工具面只用 `violations_json`。
    pub fn to_json(&self) -> String {
        let violations: Vec<serde_json::Value> = self
            .violations
            .iter()
            .map(|v| {
                serde_json::json!({
                    "invariant": v.invariant,
                    "node": { "index": v.node.index, "generation": v.node.generation },
                    "message": v.message,
                })
            })
            .collect();
        serde_json::json!({ "checked": self.checked, "violations": violations }).to_string()
    }
}

/// 以精密指针下限(24px)审计。
#[must_use]
pub fn audit(engine: &FrameEngine) -> ErgonomicsReport {
    audit_with(engine, DEFAULT_MIN_TARGET_PX)
}

/// 按指定最小目标尺寸审计(`Coarse` 触控传 44)。
#[must_use]
pub fn audit_with(engine: &FrameEngine, min_target_px: f32) -> ErgonomicsReport {
    let mut report = ErgonomicsReport::default();

    // 交互节点集合:非禁用交互角色。
    let mut interactive: Vec<(NodeId, Rect)> = Vec::new();
    for (node, entry) in engine.ax.entries() {
        report.checked += 1;
        // EI-08:交互角色必须有非空可访问名(注册期已强制,此处兜底)。
        if entry.name.is_empty() && entry.role.is_interactive() {
            report.violations.push(ErgonomicsViolation {
                invariant: "EI-08",
                node,
                message: "交互节点缺少 AccessibleName".to_owned(),
            });
        }
        let disabled = entry.states.intersects(AxStates::DISABLED);
        let Some(layout) = engine.cache.final_layout(node) else {
            continue;
        };
        let rect = Rect {
            x: layout.location.x,
            y: layout.location.y,
            w: layout.size.width,
            h: layout.size.height,
        };
        if entry.role.is_interactive() && !disabled {
            interactive.push((node, rect));
            // EI-01:目标尺寸下限。
            if rect.w < min_target_px || rect.h < min_target_px {
                report.violations.push(ErgonomicsViolation {
                    invariant: "EI-01",
                    node,
                    message: format!(
                        "命中热区 {:.1}×{:.1}px 小于 {min_target_px:.0}×{min_target_px:.0}px,需注入 HitSlop",
                        rect.w, rect.h
                    ),
                });
            }
        }
        // EI-02:文本对比度。
        if let Some(leaf) = engine.leaf_texts.get(&node)
            && let Some(text_color) = engine.colors.get(&node).copied()
            && let Some(bg) = nearest_fill(engine, node)
        {
            let ratio = contrast_ratio(text_color, bg);
            let threshold = if leaf.font_size >= LARGE_TEXT_PX {
                MIN_LARGE_TEXT_CONTRAST
            } else {
                MIN_TEXT_CONTRAST
            };
            if ratio < threshold {
                report.violations.push(ErgonomicsViolation {
                    invariant: "EI-02",
                    node,
                    message: format!(
                        "文本对比度 {ratio:.2}:1 低于 {threshold:.1}:1(正文 {MIN_TEXT_CONTRAST}:1 / 大文本 {MIN_LARGE_TEXT_CONTRAST}:1)"
                    ),
                });
            }
        }
        // EI-03:行高比。
        if let Some(leaf) = engine.leaf_texts.get(&node)
            && let Some(line_height) = leaf.line_height_px
            && leaf.font_size > 0.0
        {
            let ratio = line_height / leaf.font_size;
            if ratio < MIN_LINE_HEIGHT_RATIO {
                report.violations.push(ErgonomicsViolation {
                    invariant: "EI-03",
                    node,
                    message: format!(
                        "行高 {line_height:.1}px / 字号 {:.1}px = {ratio:.2} < {MIN_LINE_HEIGHT_RATIO:.1}",
                        leaf.font_size
                    ),
                });
            }
        }
    }

    // EI-01:同父相邻交互热区间距/重叠。
    let mut by_parent: std::collections::BTreeMap<Option<NodeId>, Vec<(NodeId, Rect)>> =
        std::collections::BTreeMap::new();
    for (node, rect) in &interactive {
        let parent = engine.tree.parent(*node).ok().flatten();
        by_parent.entry(parent).or_default().push((*node, *rect));
    }
    for siblings in by_parent.values() {
        let mut sorted = siblings.clone();
        sorted.sort_by(|a, b| {
            (a.1.y, a.1.x)
                .partial_cmp(&(b.1.y, b.1.x))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for pair in sorted.windows(2) {
            let (a_node, a) = pair[0];
            let (_b_node, b) = pair[1];
            let dx = (b.x - (a.x + a.w)).max(a.x - (b.x + b.w));
            let dy = (b.y - (a.y + a.h)).max(a.y - (b.y + b.h));
            let gap = dx.max(dy);
            if gap < MIN_TARGET_GAP_PX {
                report.violations.push(ErgonomicsViolation {
                    invariant: "EI-01",
                    node: a_node,
                    message: format!(
                        "相邻交互热区间距 {gap:.1}px < {MIN_TARGET_GAP_PX:.0}dp(或重叠),需补足间距"
                    ),
                });
            }
        }
    }

    // EI-04:焦点环对比度。
    if let Some(focus) = engine.ax.focus()
        && let Some(fill) = nearest_fill(engine, focus)
    {
        let ratio = contrast_ratio(engine.focus_ring_color, fill);
        if ratio < MIN_FOCUS_RING_CONTRAST {
            report.violations.push(ErgonomicsViolation {
                invariant: "EI-04",
                node: focus,
                message: format!(
                    "焦点环对比度 {ratio:.2}:1 < {MIN_FOCUS_RING_CONTRAST:.1}:1(环宽 {FOCUS_RING_WIDTH_PX:.0}px)"
                ),
            });
        }
    }

    report
}

/// 节点矩形(逻辑像素)。
#[derive(Debug, Clone, Copy)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// 最近的带色祖先(用于取背景色;文本叶子自身是文字色,须向上找)。
fn nearest_fill(engine: &FrameEngine, node: NodeId) -> Option<[u8; 4]> {
    let mut current = engine.tree.parent(node).ok().flatten();
    while let Some(parent) = current {
        if let Some(color) = engine.colors.get(&parent).copied() {
            return Some(color);
        }
        current = engine.tree.parent(parent).ok().flatten();
    }
    None
}

/// sRGB 通道 → 线性光。
fn channel_linear(v: u8) -> f32 {
    let c = f32::from(v) / 255.0;
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG 相对亮度。
fn luminance(rgba: [u8; 4]) -> f32 {
    0.212_6 * channel_linear(rgba[0])
        + 0.715_2 * channel_linear(rgba[1])
        + 0.072_2 * channel_linear(rgba[2])
}

/// WCAG 对比度(2.2 AA 口径)。
fn contrast_ratio(a: [u8; 4], b: [u8; 4]) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// EI-01 判定所需的角色集合恒为 `Role::is_interactive`;导出以便测试与宿主复用。
#[must_use]
pub fn is_target_role(role: Role) -> bool {
    role.is_interactive()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use forma_engine::FrameEngine;
    use forma_kernel::{ReactiveGraph, Role};
    use forma_layout::{Dimension, LeafText, Size, Style};

    use super::*;

    fn engine_with_button(width: f32, height: f32) -> (FrameEngine, NodeId) {
        let mut engine = FrameEngine::new(Size {
            width: 400.0,
            height: 300.0,
        });
        let root = engine.tree.create_node();
        let button = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, button, forma_kernel::InsertPos::Append)
            .unwrap();
        engine.styles.insert(
            root,
            Style {
                size: Size {
                    width: Dimension::length(400.0),
                    height: Dimension::length(300.0),
                },
                ..Style::default()
            },
        );
        engine.styles.insert(
            button,
            Style {
                size: Size {
                    width: Dimension::length(width),
                    height: Dimension::length(height),
                },
                ..Style::default()
            },
        );
        engine.ax.register(root, Role::Button, "Root").unwrap();
        engine.ax.register(button, Role::Button, "OK").unwrap();
        let graph = ReactiveGraph::new();
        engine.tick(&graph, root).unwrap();
        (engine, button)
    }

    #[test]
    fn tiny_button_violates_ei01_target_size() {
        let (engine, button) = engine_with_button(10.0, 10.0);
        let report = audit(&engine);
        assert!(
            report
                .violations
                .iter()
                .any(|v| v.invariant == "EI-01" && v.node == button),
            "10×10 按钮必须报 EI-01: {report:?}"
        );
    }

    #[test]
    fn healthy_button_and_spacing_pass() {
        let (engine, _button) = engine_with_button(24.0, 24.0);
        let report = audit(&engine);
        assert!(
            report.violations.is_empty(),
            "24×24 按钮无文本应零违例: {report:?}"
        );
    }

    #[test]
    fn low_contrast_text_violates_ei02() {
        let mut engine = FrameEngine::new(Size {
            width: 400.0,
            height: 300.0,
        });
        let root = engine.tree.create_node();
        let text = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, text, forma_kernel::InsertPos::Append)
            .unwrap();
        engine.colors.insert(root, [255, 255, 255, 255]);
        engine.colors.insert(text, [200, 200, 200, 255]);
        engine.ax.register(root, Role::Generic, "Card").unwrap();
        engine.ax.register(text, Role::Text, "muted").unwrap();
        engine.leaf_texts.insert(
            text,
            LeafText {
                spans: Vec::new(),
                content: "low".to_owned(),
                font_size: 14.0,
                weight: 400,
                line_height_px: Some(20.0),
                multiline: false,
            },
        );
        let graph = ReactiveGraph::new();
        engine.tick(&graph, root).unwrap();
        let report = audit(&engine);
        assert!(
            report.violations.iter().any(|v| v.invariant == "EI-02"),
            "浅灰文字对白底必须报 EI-02: {report:?}"
        );
    }

    #[test]
    fn tight_line_height_violates_ei03() {
        let mut engine = FrameEngine::new(Size {
            width: 400.0,
            height: 300.0,
        });
        let root = engine.tree.create_node();
        let text = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, text, forma_kernel::InsertPos::Append)
            .unwrap();
        engine.colors.insert(root, [255, 255, 255, 255]);
        engine.colors.insert(text, [24, 24, 27, 255]);
        engine.ax.register(root, Role::Generic, "Card").unwrap();
        engine.ax.register(text, Role::Text, "body").unwrap();
        engine.leaf_texts.insert(
            text,
            LeafText {
                spans: Vec::new(),
                content: "body".to_owned(),
                font_size: 14.0,
                weight: 400,
                line_height_px: Some(16.0),
                multiline: false,
            },
        );
        let graph = ReactiveGraph::new();
        engine.tick(&graph, root).unwrap();
        let report = audit(&engine);
        assert!(
            report.violations.iter().any(|v| v.invariant == "EI-03"),
            "14px 字号 16px 行高(1.14)必须报 EI-03: {report:?}"
        );
    }

    #[test]
    fn report_serializes_node_and_invariant() {
        let (engine, _) = engine_with_button(10.0, 10.0);
        let json = audit(&engine).to_json();
        assert!(json.contains("\"EI-01\""), "JSON 必须含不变量编号: {json}");
        assert!(json.contains("\"checked\""), "JSON 必须含 checked: {json}");
    }
}
