//! 人体工学审计(`audit_ergonomics` M1):EI-01/02/03/04/05/07/08 的确定性检查。
//!
//! 规范锚点:platform-design-languages §5.1 红线表;core-engine §2.2(L6 工具)、
//! §4.1 P4;ai-native §2.3(工具族 1)。只读 `FrameEngine` 既有状态,不改帧循环。

use forma_kernel::{AxStates, NodeId, Role, contrast_ratio};
use forma_runtime::FrameEngine;

/// 精密指针(EI-01 Fine)默认目标下限(CSS px)。
///
/// 与设计层 [`forma_design::environment::FINE_MIN_HIT_DP`] 同源;`audit_ergonomics` 工具
/// 未传参时的下限另按环境主指针取值(AX-M17)。
pub const DEFAULT_MIN_TARGET_PX: f32 = forma_design::environment::FINE_MIN_HIT_DP as f32;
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
/// 正文 APCA Lc 下限(规范 L573:正文 `Lc ≥ 75`)。
pub const MIN_TEXT_APCA_LC: f32 = 75.0;
/// 大文本 APCA Lc 下限(规范 L573:大字 `Lc ≥ 60`)。
pub const MIN_LARGE_TEXT_APCA_LC: f32 = 60.0;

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
    /// EI-05/06/07 覆盖状态段(E8;有实现或书面豁免,不计入违例)。
    pub ei_status: &'static [EiStatus],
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
        let ei_status: Vec<serde_json::Value> = self
            .ei_status
            .iter()
            .map(|s| {
                serde_json::json!({
                    "evidence": s.evidence,
                    "invariant": s.invariant,
                    "state": s.state.as_str(),
                })
            })
            .collect();
        serde_json::json!({
            "checked": self.checked,
            "ei_status": ei_status,
            "violations": violations,
        })
        .to_string()
    }
}

/// 单个文本节点的对比度实测(EI-02 双算法;AX-M14)。
///
/// 取色口径与审计一致:文字色取节点自身颜色,背景色取最近的带色祖先。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextContrast {
    /// WCAG 2.2 对比度比值。
    pub ratio: f32,
    /// WCAG 下限(按字号取正文或大文本)。
    pub min_ratio: f32,
    /// APCA Lc(带符号:正值为深色字浅色底;判定取绝对值)。
    pub lc: f32,
    /// APCA Lc 下限。
    pub min_lc: f32,
}

impl TextContrast {
    /// WCAG 与 APCA 是否同时达标(规范 L573:双算法都要过)。
    #[must_use]
    pub fn passes(&self) -> bool {
        self.ratio >= self.min_ratio && self.lc.abs() >= self.min_lc
    }
}

/// APCA 对比度 `L_c`(0.0.98G-4g 常量;规范 L573 的 Lc 口径)。
///
/// 校验值:黑字白底 `≈ 106`,白字黑底 `≈ -108`,同色为 `0`;
/// 实现委托 `forma_kernel::math::apca_lc` 以消除与内核/设计层的口径漂移。
#[must_use]
#[inline]
pub fn apca_lc(text: [u8; 4], bg: [u8; 4]) -> f32 {
    forma_kernel::math::apca_lc(text, bg)
}

/// 文本节点以最近带色祖先为底色的对比度实测(便捷形式);节点无叶文本、无文字色
/// 或找不到带色祖先时返回 `None`。
#[must_use]
pub fn text_contrast(engine: &FrameEngine, node: NodeId) -> Option<TextContrast> {
    text_contrast_against(engine, node, nearest_fill(engine, node)?)
}

/// 文本节点在给定底色上的对比度实测(WCAG 2.2 比值与 APCA Lc 双算法,规范 EI-02)。
/// 底色由调用方决定:可以是采样到的合成后真实像素,也可以是带色祖先;节点无叶文本
/// 或无文字色时返回 `None`。
#[must_use]
pub fn text_contrast_against(
    engine: &FrameEngine,
    node: NodeId,
    background: [u8; 4],
) -> Option<TextContrast> {
    let leaf = engine.leaf_text(node)?;
    let text_color = engine.node_color(node)?;
    let large = leaf.font_size >= LARGE_TEXT_PX;
    let (min_ratio, min_lc) = if large {
        (MIN_LARGE_TEXT_CONTRAST, MIN_LARGE_TEXT_APCA_LC)
    } else {
        (MIN_TEXT_CONTRAST, MIN_TEXT_APCA_LC)
    };
    Some(TextContrast {
        ratio: contrast_ratio(text_color, background),
        min_ratio,
        lc: apca_lc(text_color, background),
        min_lc,
    })
}

/// 以精密指针下限(24px)审计。
#[must_use]
pub fn audit(engine: &FrameEngine) -> ErgonomicsReport {
    audit_with(engine, DEFAULT_MIN_TARGET_PX)
}

/// 一条 EI 探针覆盖状态(E8;计划 §5 :147「有实现或书面豁免」)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EiStatus {
    /// 不变量编号。
    pub invariant: &'static str,
    /// 覆盖状态。
    pub state: EiState,
    /// 实现证据或豁免理由(引用规范/详设锚点,机器可读)。
    pub evidence: &'static str,
}

/// EI 探针覆盖状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EiState {
    /// 有实现:引擎/设计层有受测实现或可运行检查。
    Implemented,
    /// 书面豁免:前提能力未落地,理由与锚点见 `evidence`。
    Exempted,
}

impl EiState {
    /// JSON/文本口径的稳定字面量。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Implemented => "implemented",
            Self::Exempted => "exempted",
        }
    }
}

/// EI-05/06/07 覆盖状态表(E8 编译期固定;EI-01…05/07/08 违例判定见 [`audit_with`])。
pub const EI_STATUS_TABLE: &[EiStatus] = &[
    EiStatus {
        invariant: "EI-05",
        state: EiState::Implemented,
        evidence: "audit_with flags reduced_motion && motion_active; engine reduced_motion clears fades/scroll_inertia and skips enter/fling (reduced_motion_skips_enter_and_fling); MotionPhysicsTable::validate enforces effects springs zeta>=1.0 (PHASE-10-VERIFY-E8-M1 §5.1)",
    },
    EiStatus {
        invariant: "EI-06",
        state: EiState::Exempted,
        evidence: "engine has no corner_radius/safe_insets geometry fields; concentric derivation deferred with geometry (MVP-2 route :505)",
    },
    EiStatus {
        invariant: "EI-07",
        state: EiState::Implemented,
        evidence: "audit_with flags ActionIntent::Destructive and RiskTier::Destructive AgentAction nodes missing interactive Role, non-empty AccessibleName, or with focusable=false; CommandRegistry::invoke_with_ledger (HitlLedger::redeem), A2uiCompiler payload-bound HITL gate (HitlLedger::redeem_bound), Modifier EI-07 shortcut guard, and AutoForm destructive confirm",
    },
];

fn missing_accessible_name(role: Role, name: &str) -> bool {
    role.is_interactive() && name.trim().is_empty()
}

/// 按指定最小目标尺寸审计(`Coarse` 触控传 44)。
#[must_use]
pub fn audit_with(engine: &FrameEngine, min_target_px: f32) -> ErgonomicsReport {
    let mut report = ErgonomicsReport {
        ei_status: EI_STATUS_TABLE,
        ..ErgonomicsReport::default()
    };

    // 交互节点集合:非禁用交互角色。
    let mut interactive: Vec<(NodeId, Rect)> = Vec::new();
    for (node, entry) in engine.ax().entries() {
        report.checked += 1;
        // EI-08:交互角色必须有非空可访问名(注册期已强制,此处兜底含纯空白)。
        if missing_accessible_name(entry.role, &entry.name) {
            report.violations.push(ErgonomicsViolation {
                invariant: "EI-08",
                node,
                message: "交互节点缺少 AccessibleName".to_owned(),
            });
        }
        let disabled = entry.states.intersects(AxStates::DISABLED);
        let Some(layout) = engine.cache().final_layout(node) else {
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
        // EI-02:文本对比度(WCAG 2.2 与 APCA Lc 双算法,任一不达标即违例)。
        if let Some(contrast) = text_contrast(engine, node)
            && !contrast.passes()
        {
            report.violations.push(ErgonomicsViolation {
                invariant: "EI-02",
                node,
                message: format!(
                    "文本对比度 WCAG {:.2}:1(需 ≥{:.1}:1)/ APCA Lc {:.0}(需 ≥{:.0})",
                    contrast.ratio, contrast.min_ratio, contrast.lc, contrast.min_lc
                ),
            });
        }
        // EI-03:行高比。
        if let Some(leaf) = engine.leaf_text(node)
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
        let parent = engine.tree().parent(*node).ok().flatten();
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

    // E-M10:HitSlop 热区重叠(EI-01):视觉盒之外,扩展后的热区是否互相碰撞。
    // 用审计传入的 min_target_px(而非环境档位),与上方间距告警同基线。
    for siblings in by_parent.values() {
        let sloped: Vec<(NodeId, (f32, f32, f32, f32))> = siblings
            .iter()
            .map(|(node, r)| {
                let dx = ((min_target_px - r.w) / 2.0).max(0.0);
                let dy = ((min_target_px - r.h) / 2.0).max(0.0);
                let rect = (r.x - dx, r.y - dy, r.w + 2.0 * dx, r.h + 2.0 * dy);
                (*node, rect)
            })
            .collect();
        for i in 0..sloped.len() {
            for j in i + 1..sloped.len() {
                let (a, (ax, ay, aw, ah)) = sloped[i];
                let (b, (bx, by, bw, bh)) = sloped[j];
                let _ = b;
                let overlaps = ax < bx + bw && bx < ax + aw && ay < by + bh && by < ay + ah;
                if overlaps {
                    report.violations.push(ErgonomicsViolation {
                        invariant: "EI-01",
                        node: a,
                        message: format!(
                            "hit_slop 热区与相邻按钮重叠(目标 {min_target_px:.0}px),需拉开间距"
                        ),
                    });
                }
            }
        }
    }

    // EI-04:焦点环对比度。
    if let Some(focus) = engine.focus()
        && let Some(fill) = engine.focus_backdrop(focus)
    {
        let ratio = contrast_ratio(engine.focus_ring_color_for(focus), fill);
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

    // EI-05: reduced_motion 开启时不得仍有未静止动效。
    check_ei05(
        engine.adaptive_environment().reduced_motion,
        engine.motion_active(),
        &mut report,
    );

    // EI-07: Destructive 意图节点必须具备交互角色、非空可访问名且未被设为不可聚焦。
    for (node, intent) in engine.action_intent_entries() {
        if intent.is_destructive() && !destructive_node_valid(engine, node) {
            report.violations.push(ErgonomicsViolation {
                invariant: "EI-07",
                node,
                message: "ActionIntent::Destructive node must be focusable and registered with an interactive Role and non-empty AccessibleName".to_owned(),
            });
        }
    }

    // EI-07: Destructive AgentAction 绑定节点同样须满足交互角色、非空可访问名且可聚焦。
    for (node, action_name, _description, risk) in engine.agent_action_entries() {
        if risk.requires_hitl() && !destructive_node_valid(engine, node) {
            report.violations.push(ErgonomicsViolation {
                invariant: "EI-07",
                node,
                message: format!(
                    "AgentAction `{action_name}` with RiskTier::Destructive must be focusable and registered with an interactive Role and non-empty AccessibleName"
                ),
            });
        }
    }

    // EI-08:手势绑定缺少键盘/无障碍动作替代。
    for node in engine.gestures_missing_a11y_fallback() {
        report.violations.push(ErgonomicsViolation {
            invariant: "EI-08",
            node,
            message: "Gesture binding lacks GestureA11yFallback keyboard/action alternative"
                .to_owned(),
        });
    }

    report
}

fn destructive_node_valid(engine: &FrameEngine, node: NodeId) -> bool {
    engine.focusable(node) != Some(false)
        && engine
            .ax()
            .entry(node)
            .is_some_and(|entry| entry.role.is_interactive() && !entry.name.trim().is_empty())
}

fn check_ei05(reduced_motion: bool, motion_active: bool, report: &mut ErgonomicsReport) {
    if reduced_motion && motion_active {
        report.violations.push(ErgonomicsViolation {
            invariant: "EI-05",
            node: NodeId {
                index: 0,
                generation: 0,
            },
            message: "reduced_motion is enabled while motion/inertia is still active; snap or clear active transitions and scroll inertia".to_owned(),
        });
    }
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
    let mut current = engine.tree().parent(node).ok().flatten();
    while let Some(parent) = current {
        if let Some(color) = engine.node_color(parent) {
            return Some(color);
        }
        current = engine.tree().parent(parent).ok().flatten();
    }
    None
}

/// EI-01 判定所需的角色集合恒为 `Role::is_interactive`;导出以便测试与宿主复用。
#[must_use]
pub fn is_target_role(role: Role) -> bool {
    role.is_interactive()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use forma_kernel::{ReactiveGraph, Role};
    use forma_layout::{Dimension, Size, Style};
    use forma_runtime::FrameEngine;

    use super::*;

    fn engine_with_button(width: f32, height: f32) -> (FrameEngine, NodeId) {
        let mut engine = FrameEngine::new(Size {
            width: 400.0,
            height: 300.0,
        });
        let root = engine.create_node();
        let button = engine.create_node();
        engine
            .insert_child(root, button, forma_kernel::InsertPos::Append)
            .unwrap();
        let _ = engine.set_style(
            root,
            Style {
                size: Size {
                    width: Dimension::length(400.0),
                    height: Dimension::length(300.0),
                },
                ..Style::default()
            },
        );
        let _ = engine.set_style(
            button,
            Style {
                size: Size {
                    width: Dimension::length(width),
                    height: Dimension::length(height),
                },
                ..Style::default()
            },
        );
        engine.register_ax(root, Role::Button, "Root").unwrap();
        engine.register_ax(button, Role::Button, "OK").unwrap();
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

    // E-M10:相邻 20×20 按钮热区(扩到 24)重叠必须报 EI-01;达标 30×30 不报。
    #[test]
    fn slop_overlap_violates_ei01_but_healthy_targets_pass() {
        let mut engine = FrameEngine::new(Size {
            width: 400.0,
            height: 300.0,
        });
        let root = engine.create_node();
        let _ = engine.set_style(
            root,
            Style {
                size: Size {
                    width: Dimension::length(400.0),
                    height: Dimension::length(300.0),
                },
                ..Style::default()
            },
        );
        engine.register_ax(root, Role::Generic, "画板").unwrap();
        let mut buttons = Vec::new();
        for (index, (w, h)) in [(20.0_f32, 20.0_f32), (20.0, 20.0)].into_iter().enumerate() {
            let b = engine.create_node();
            engine
                .insert_child(root, b, forma_kernel::InsertPos::Append)
                .unwrap();
            let _ = engine.set_style(
                b,
                Style {
                    size: Size {
                        width: Dimension::length(w),
                        height: Dimension::length(h),
                    },
                    ..Style::default()
                },
            );
            engine
                .register_ax(b, Role::Button, format!("按钮{}", index + 1))
                .unwrap();
            buttons.push(b);
        }
        let graph = ReactiveGraph::new();
        engine.tick(&graph, root).unwrap();
        let report = audit(&engine);
        assert!(
            report.violations.iter().any(|v| v.invariant == "EI-01"
                && v.message.contains("hit_slop")
                && v.node == buttons[0]),
            "相邻 20×20 热区重叠应报 hit_slop: {report:?}"
        );

        // 达标:30×30 无热区扩展,紧邻不相交。
        for (index, b) in buttons.iter().enumerate() {
            let _ = engine.set_style(
                *b,
                Style {
                    size: Size {
                        width: Dimension::length(30.0),
                        height: Dimension::length(30.0),
                    },
                    ..Style::default()
                },
            );
            let _ = index;
        }
        engine.invalidate_layout();
        engine.tick(&graph, root).unwrap();
        let healthy = audit(&engine);
        assert!(
            healthy
                .violations
                .iter()
                .all(|v| !v.message.contains("hit_slop")),
            "30×30 紧邻不报 hit_slop: {healthy:?}"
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
        let root = engine.create_node();
        let text = engine.create_node();
        engine
            .insert_child(root, text, forma_kernel::InsertPos::Append)
            .unwrap();
        engine.set_color(root, [255, 255, 255, 255]);
        engine.set_color(text, [200, 200, 200, 255]);
        engine.register_ax(root, Role::Generic, "Card").unwrap();
        engine.register_ax(text, Role::Text, "muted").unwrap();
        engine.set_leaf_text(text, "low".to_owned(), 14.0, 400, Some(20.0));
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
        let root = engine.create_node();
        let text = engine.create_node();
        engine
            .insert_child(root, text, forma_kernel::InsertPos::Append)
            .unwrap();
        engine.set_color(root, [255, 255, 255, 255]);
        engine.set_color(text, [24, 24, 27, 255]);
        engine.register_ax(root, Role::Generic, "Card").unwrap();
        engine.register_ax(text, Role::Text, "body").unwrap();
        engine.set_leaf_text(text, "body".to_owned(), 14.0, 400, Some(16.0));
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

    #[test]
    fn to_json_lists_ei_status_table() {
        // E8-F3:EI-05/06/07 状态段必须进完整报告 JSON(违反面为零覆盖)。
        let (engine, _) = engine_with_button(10.0, 10.0);
        let json = audit(&engine).to_json();
        assert!(
            json.contains("\"ei_status\""),
            "报告必须含 ei_status: {json}"
        );
        assert!(json.contains("\"EI-05\""), "EI-05 必须在表: {json}");
        assert!(json.contains("\"EI-06\""), "EI-06 必须在表: {json}");
        assert!(json.contains("\"EI-07\""), "EI-07 必须在表: {json}");
        assert!(
            json.contains("\"implemented\""),
            "EI-05 必须标 implemented: {json}"
        );
        assert!(
            json.contains("\"exempted\""),
            "EI-06 必须标 exempted: {json}"
        );
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        let ei07 = parsed["ei_status"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["invariant"] == "EI-07")
            .unwrap();
        assert_eq!(
            ei07["state"], "implemented",
            "EI-07 必须标 implemented: {json}"
        );
    }

    /// 白底上一段指定字号与颜色的文本;返回 `(engine, text)`。
    fn engine_with_text(font_size: f32, text_color: [u8; 4]) -> (FrameEngine, NodeId) {
        let mut engine = FrameEngine::new(Size {
            width: 400.0,
            height: 300.0,
        });
        let root = engine.create_node();
        let text = engine.create_node();
        engine
            .insert_child(root, text, forma_kernel::InsertPos::Append)
            .unwrap();
        engine.set_color(root, [255, 255, 255, 255]);
        engine.set_color(text, text_color);
        engine.register_ax(root, Role::Generic, "Card").unwrap();
        engine.register_ax(text, Role::Text, "body").unwrap();
        engine.set_leaf_text(text, "body", font_size, 400, Some(font_size * 1.5));
        let graph = ReactiveGraph::new();
        engine.tick(&graph, root).unwrap();
        (engine, text)
    }

    #[test]
    fn apca_black_on_white_is_about_106() {
        let lc = apca_lc([0, 0, 0, 255], [255, 255, 255, 255]);
        assert!((lc - 106.0).abs() < 0.5, "黑字白底 Lc 应约 106,实测 {lc}");
    }

    #[test]
    fn apca_white_on_black_is_about_minus_108() {
        let lc = apca_lc([255, 255, 255, 255], [0, 0, 0, 255]);
        assert!((lc + 108.0).abs() < 0.5, "白字黑底 Lc 应约 -108,实测 {lc}");
    }

    #[test]
    fn apca_same_color_is_zero() {
        let gray = [90, 90, 90, 255];
        assert_eq!(apca_lc(gray, gray), 0.0);
    }

    #[test]
    fn ei02_flags_text_that_passes_wcag_but_fails_apca() {
        // #767676 是 WCAG AA(4.54:1)刚好达标的浅灰,但 APCA Lc 约 71.6,低于正文红线 75。
        let (engine, text) = engine_with_text(14.0, [118, 118, 118, 255]);
        let contrast = text_contrast(&engine, text).unwrap();
        assert!(contrast.ratio > 4.5 && contrast.ratio < 4.6);
        assert!(!contrast.passes());
        let report = audit(&engine);
        let violation = match report
            .violations
            .iter()
            .find(|v| v.invariant == "EI-02" && v.node == text)
        {
            Some(violation) => violation,
            None => panic!("必须报 EI-02: {report:?}"),
        };
        assert_eq!(
            violation.message,
            "文本对比度 WCAG 4.54:1(需 ≥4.5:1)/ APCA Lc 72(需 ≥75)"
        );
    }

    #[test]
    fn large_text_uses_lower_apca_threshold() {
        // #808080:WCAG 3.95:1、Lc 约 66.6;24px 大字双项达标,14px 正文双项不足。
        let gray = [128, 128, 128, 255];
        let (large_engine, large) = engine_with_text(24.0, gray);
        let large_contrast = text_contrast(&large_engine, large).unwrap();
        assert_eq!(
            (large_contrast.min_ratio, large_contrast.min_lc),
            (3.0, 60.0)
        );
        assert!(large_contrast.passes());
        let (body_engine, body) = engine_with_text(14.0, gray);
        let body_contrast = text_contrast(&body_engine, body).unwrap();
        assert_eq!((body_contrast.min_ratio, body_contrast.min_lc), (4.5, 75.0));
        assert!(!body_contrast.passes());
    }

    #[test]
    fn text_contrast_is_none_without_text_or_fill() {
        let (mut engine, text) = engine_with_text(14.0, [0, 0, 0, 255]);
        // 祖先失去带色:背景不可知,不参与对比度判定。
        engine.clear_color(engine.tree().parent(text).unwrap().unwrap());
        engine.set_color(text, [0, 0, 0, 255]);
        assert!(text_contrast(&engine, text).is_none());
        // 节点没有叶文本:同样不可算。
        let (mut plain_engine, _text) = engine_with_text(14.0, [0, 0, 0, 255]);
        let fresh = plain_engine.create_node();
        assert!(text_contrast(&plain_engine, fresh).is_none());
    }

    #[test]
    fn ei_status_table_marks_ei07_implemented() {
        assert_eq!(
            EI_STATUS_TABLE
                .iter()
                .find(|s| s.invariant == "EI-07")
                .unwrap()
                .state,
            EiState::Implemented
        );
    }

    #[test]
    fn audit_flags_drag_gesture_missing_a11y_fallback_as_ei08() {
        use forma_runtime::{Gesture, GestureAxis, GestureBinding};

        let mut engine = FrameEngine::new(Size {
            width: 400.0,
            height: 300.0,
        });
        let root = engine.create_node();
        let drag_node = engine.create_node();
        engine
            .insert_child(root, drag_node, forma_kernel::InsertPos::Append)
            .unwrap();
        engine.register_ax(root, Role::Generic, "Root").unwrap();
        engine
            .register_ax(drag_node, Role::Button, "Draggable")
            .unwrap();
        engine.register_gesture(
            drag_node,
            GestureBinding {
                gesture: Gesture::Drag {
                    axis: GestureAxis::Horizontal,
                    threshold_dp: None,
                },
                fallback: None,
            },
        );
        let graph = ReactiveGraph::new();
        engine.tick(&graph, root).unwrap();

        let report = audit(&engine);
        assert!(
            report
                .violations
                .iter()
                .any(|v| v.invariant == "EI-08" && v.node == drag_node),
            "drag node without GestureA11yFallback must violate EI-08: {report:?}"
        );
    }

    #[test]
    fn audit_flags_whitespace_only_accessible_name_as_ei08() {
        let mut engine = FrameEngine::new(Size {
            width: 400.0,
            height: 300.0,
        });
        let root = engine.create_node();
        let btn = engine.create_node();
        engine
            .insert_child(root, btn, forma_kernel::InsertPos::Append)
            .unwrap();
        let _ = engine.set_style(
            btn,
            Style {
                size: Size {
                    width: Dimension::length(40.0),
                    height: Dimension::length(40.0),
                },
                ..Style::default()
            },
        );
        assert!(missing_accessible_name(Role::Button, ""));
        assert!(missing_accessible_name(Role::Button, "   \t\n"));
        assert!(!missing_accessible_name(Role::Button, "Save"));
        assert!(!missing_accessible_name(Role::Generic, "   "));
        assert!(matches!(
            engine.register_ax(btn, Role::Button, "   \t\n"),
            Err(forma_kernel::FormaError::MissingAccessibleName { .. })
        ));
    }

    #[test]
    fn audit_flags_ei05_when_reduced_motion_and_motion_active() {
        let mut engine = FrameEngine::new(Size {
            width: 400.0,
            height: 300.0,
        });
        let root = engine.create_node();
        engine.register_ax(root, Role::Generic, "Root").unwrap();
        let graph = ReactiveGraph::new();
        engine.tick(&graph, root).unwrap();

        // Start scroll inertia while motion is allowed; flipping reduced_motion clears it cleanly.
        engine.begin_scroll_fling(root, 400.0);
        assert!(engine.motion_active());
        assert!(
            audit(&engine)
                .violations
                .iter()
                .all(|v| v.invariant != "EI-05")
        );
        engine
            .set_adaptive_environment(forma_kernel::AdaptiveEnvironment {
                reduced_motion: true,
                ..engine.adaptive_environment()
            })
            .unwrap();
        assert!(!engine.motion_active());
        assert!(
            audit(&engine)
                .violations
                .iter()
                .all(|v| v.invariant != "EI-05")
        );

        // Verify the EI-05 guard itself flags any invariant breach where both flags are true.
        let mut report = ErgonomicsReport::default();
        check_ei05(true, true, &mut report);
        assert_eq!(report.violations.len(), 1);
        assert_eq!(report.violations[0].invariant, "EI-05");
        let mut clean = ErgonomicsReport::default();
        check_ei05(true, false, &mut clean);
        check_ei05(false, true, &mut clean);
        assert!(clean.violations.is_empty());
    }

    #[test]
    fn audit_flags_ei07_for_destructive_node_without_interactive_role_or_name() {
        use forma_kernel::ActionIntent;

        let mut engine = FrameEngine::new(Size {
            width: 400.0,
            height: 300.0,
        });
        let root = engine.create_node();
        let non_interactive = engine.create_node();
        let unregistered = engine.create_node();
        let valid_btn = engine.create_node();
        engine
            .insert_child(root, non_interactive, forma_kernel::InsertPos::Append)
            .unwrap();
        engine
            .insert_child(root, unregistered, forma_kernel::InsertPos::Append)
            .unwrap();
        engine
            .insert_child(root, valid_btn, forma_kernel::InsertPos::Append)
            .unwrap();
        engine.register_ax(root, Role::Generic, "Root").unwrap();
        engine
            .register_ax(non_interactive, Role::Text, "Danger label")
            .unwrap();
        engine
            .register_ax(valid_btn, Role::Button, "Delete account")
            .unwrap();
        let _ = engine.set_action_intent(non_interactive, Some(ActionIntent::Destructive));
        let _ = engine.set_action_intent(unregistered, Some(ActionIntent::Destructive));
        let _ = engine.set_action_intent(valid_btn, Some(ActionIntent::Destructive));
        let graph = ReactiveGraph::new();
        engine.tick(&graph, root).unwrap();

        let report = audit(&engine);
        assert!(
            report
                .violations
                .iter()
                .any(|v| v.invariant == "EI-07" && v.node == non_interactive),
            "non-interactive destructive node must violate EI-07: {report:?}"
        );
        assert!(
            report
                .violations
                .iter()
                .any(|v| v.invariant == "EI-07" && v.node == unregistered),
            "unregistered destructive node must violate EI-07: {report:?}"
        );
        assert!(
            report
                .violations
                .iter()
                .all(|v| !(v.invariant == "EI-07" && v.node == valid_btn)),
            "interactive named destructive button must pass EI-07: {report:?}"
        );
    }

    #[test]
    fn audit_flags_ei07_for_unfocusable_destructive_intent_and_agent_actions() {
        use forma_kernel::{ActionIntent, RiskTier};

        let mut engine = FrameEngine::new(Size {
            width: 400.0,
            height: 300.0,
        });
        let root = engine.create_node();
        let unfocusable_intent = engine.create_node();
        let action_no_role = engine.create_node();
        let action_unregistered = engine.create_node();
        let action_unfocusable = engine.create_node();
        let action_valid = engine.create_node();
        let action_readonly = engine.create_node();

        for node in [
            unfocusable_intent,
            action_no_role,
            action_unregistered,
            action_unfocusable,
            action_valid,
            action_readonly,
        ] {
            engine
                .insert_child(root, node, forma_kernel::InsertPos::Append)
                .unwrap();
        }
        engine.register_ax(root, Role::Generic, "Root").unwrap();
        engine
            .register_ax(unfocusable_intent, Role::Button, "Hidden delete")
            .unwrap();
        let _ = engine.set_action_intent(unfocusable_intent, Some(ActionIntent::Destructive));
        engine.set_focusable(unfocusable_intent, Some(false));

        engine
            .register_ax(action_no_role, Role::Text, "Danger text")
            .unwrap();
        engine.set_agent_actions(
            action_no_role,
            vec![(
                String::from("wipe"),
                String::from("Wipe data"),
                RiskTier::Destructive,
            )],
        );
        engine.set_agent_actions(
            action_unregistered,
            vec![(
                String::from("drop"),
                String::from("Drop table"),
                RiskTier::Destructive,
            )],
        );
        engine
            .register_ax(action_unfocusable, Role::Button, "Purge logs")
            .unwrap();
        engine.set_focusable(action_unfocusable, Some(false));
        engine.set_agent_actions(
            action_unfocusable,
            vec![(
                String::from("purge"),
                String::from("Purge logs"),
                RiskTier::Destructive,
            )],
        );
        engine
            .register_ax(action_valid, Role::Button, "Reset workspace")
            .unwrap();
        engine.set_agent_actions(
            action_valid,
            vec![(
                String::from("reset"),
                String::from("Reset workspace"),
                RiskTier::Destructive,
            )],
        );
        engine
            .register_ax(action_readonly, Role::Text, "Read status")
            .unwrap();
        engine.set_agent_actions(
            action_readonly,
            vec![(
                String::from("read"),
                String::from("Read status"),
                RiskTier::ReadOnly,
            )],
        );

        let graph = ReactiveGraph::new();
        engine.tick(&graph, root).unwrap();

        let report = audit(&engine);
        for expected in [
            unfocusable_intent,
            action_no_role,
            action_unregistered,
            action_unfocusable,
        ] {
            assert!(
                report
                    .violations
                    .iter()
                    .any(|v| v.invariant == "EI-07" && v.node == expected),
                "expected EI-07 violation for node {expected:?}: {report:?}"
            );
        }
        for clean in [action_valid, action_readonly] {
            assert!(
                report
                    .violations
                    .iter()
                    .all(|v| !(v.invariant == "EI-07" && v.node == clean)),
                "unexpected EI-07 violation for node {clean:?}: {report:?}"
            );
        }
    }
}
