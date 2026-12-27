//! 帧循环总编门面(`FrameEngine`, SPEC-02-R2):聚合六个内聚子系统并编排 P0–P7。
//!
//! 所有内部集合与子系统字段均为私有;外部仅通过维持不变量的公共命令方法与
//! 只读查询接口访问。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::OnceLock;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;

use forma_kernel::{
    AccessibilityTree, ActionIntent, AdaptiveEnvironment, AxRelation, AxStates, BackendKind,
    BoxShadowSpec, COLOR_ROLE_COUNT, ColorRole, CommandId, DirtyFlags, DispatchReport,
    EnvironmentSignal, EventBus, EventType, FocusKind, FocusRingSpec, FormaError, FramePhase,
    FrameScheduler, FrameStats, InputSource, InsertPos, Key, LAYOUT_HYSTERESIS_DP, ListenerId,
    MAX_LAYOUT_PASSES, MotionPhysicsTable, NodeArena, NodeId, NodeTable, Paint, PassOutcome, Path,
    PathCommand, PixelBuffer, PointerPrecision, ReactiveGraph, RecordedSceneFrame, Rect,
    RenderBackend, ResolvedMaterial, ResolvedTokenSet, Role, SCRIM_ALPHA, SceneItem, Stroke,
    SurfaceRole, TreeUpdate, VirtualClock, is_anchor, run_layout_passes,
};
use forma_layout::{
    LayoutCacheTable, LeafSpan, LeafText, Overflow, Point, Size, Style, StyleTable,
    run_layout_with_text,
};
use forma_text::{CacheStats, TextEngine};

use crate::bridge::{TextBridgeAdapter, text_spans_at_scale, text_style_at_scale};
use crate::geometry::GeometryIndex;
use crate::input::{
    DRAG_THRESHOLD_COARSE_DP, DRAG_THRESHOLD_FINE_DP, GestureBinding, GestureOutcome, InputRouter,
};
use crate::motion::{DEFAULT_PHYSICS, MotionProperty, TransitionRuntime, TransitionSpec};
use crate::paint::CustomPaint;
use crate::render::NullBackend;
use crate::scene::SceneGraph;
use crate::state_store::NodeStateStore;
use crate::telemetry::PhaseHistogram;
use crate::text_edit::TextEditorService;
use crate::visual::{NodeTokenInfo, VisualThemeService};

/// 文本两遍测量最多额外重排轮数(§4.4:最终宽度下高度失配时收口一次)。
const MAX_TEXT_SETTLE_ROUNDS: u32 = 1;

/// 脏矩形上限:超过则退化为整视口重绘(避免宿主端逐项开销失控)。
const MAX_DAMAGE_RECTS: usize = 32;

/// 浮层类别(ADR-021:G3 Overlay Portal 栈)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum OverlayKind {
    /// 阻断式模态对话框(默认伴随焦点陷阱)。
    Modal,
    /// 锚定气泡/下拉菜单。
    Popover,
    /// 侧滑或底部抽屉。
    Sheet,
    /// 悬停/聚焦说明气泡。
    Tooltip,
    /// 瞬态通知浮层。
    Toast,
}

/// 顶层浮层栈条目(ADR-021:G3 Overlay Portal 栈)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct OverlayEntry {
    /// 浮层根节点句柄。
    pub node: NodeId,
    /// 浮层语义类别。
    pub kind: OverlayKind,
    /// 可选锚点节点(供 `Popover`/`Tooltip` 避障定位)。
    pub anchor: Option<NodeId>,
    /// 点击浮层外部是否自动关闭并吞掉事件(禁穿透)。
    pub dismiss_on_outside: bool,
    /// 是否绘制全屏半透明遮罩隔离层。
    pub modal_scrim: bool,
}

/// M-8:单帧布局遍数复合硬上限 = 文本收口追加轮 × 单轮上限。
#[must_use]
pub const fn composite_layout_cap() -> u32 {
    (MAX_TEXT_SETTLE_ROUNDS + 1) * MAX_LAYOUT_PASSES
}

/// 引擎级输入(详设 §8/E-M2):组合根每帧投递,P0 相位内派发。
#[derive(Debug, Clone, Copy)]
pub struct EngineInput {
    /// 事件类型(内核 `EventType` 八变体)。
    pub event_type: EventType,
    /// 输入来源(审批盾按 Human/Agent 分流,EI-07)。
    pub source: InputSource,
    /// 视口坐标(布局单位 px;指针类事件经 `GeometryIndex` 逆序命中)。
    pub at: Point<f32>,
    /// Wheel 垂直增量(px,其他事件忽略;ADR-007 滚动步进)。
    pub delta: f32,
    /// 键盘键位(KeyDown/KeyUp 有效;其余 `None`)。
    pub key: Option<Key>,
    /// Shift 按住(Tab 反向遍历/文本扩展选区;其余事件忽略)。
    pub shift: bool,
}

/// 单帧执行报告(详设 §6)。
#[derive(Debug, Clone)]
pub struct TickReport {
    /// 引擎自增帧号(从 0 起)。
    pub frame: u64,
    /// P3 实际布局轮数(含首轮)。
    pub layout_passes: u32,
    /// P7 `@eN` 快照文本(按需惰性构建;常规 `tick` 留空,避免稳态 YAML 开销)。
    pub compact_rendered: String,
    /// P7 增量 Diff 文本(按需惰性构建;常规 `tick` 为 `None`)。
    pub compact_diff: Option<String>,
    /// 本帧场景项数(R-M3 帧间增量重绘遥测)。
    pub scene_items: u32,
    /// 相对上一帧变化的场景项数。
    pub scene_changed: u32,
    /// 本帧脏矩形(设备像素,R-M4)。
    pub damage: Vec<Rect>,
    /// 本帧被 EI-07 拦截的默认键盘激活次数。
    pub blocked_actions: u32,
    /// M-9a:帧末从响应式图汇流的诊断错误数。
    pub reactive_errors: usize,
    /// 本帧汇流的响应式错误详情(SPEC-02-R2.4:不丢弃错误语义)。
    pub reactive_error_details: Vec<FormaError>,
    /// M-10:本帧是否复用上一帧场景(P5 干净帧跳过全树录制、字形刷新与场景克隆)。
    pub scene_reused: bool,
}

/// 引擎内部全部表的条目数快照(用于原子卸载基线验收 `SPEC-02-AC1`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableCounts {
    /// `styles` 样式表条目数。
    pub styles: usize,
    /// `leaf_texts` 文本载荷表条目数。
    pub leaf_texts: usize,
    /// `action_intents` 动作意图表条目数。
    pub action_intents: usize,
    /// `colors` 字面背景色表条目数。
    pub colors: usize,
    /// `color_roles` 颜色角色表条目数。
    pub color_roles: usize,
    /// `surface_roles` 表面角色表条目数。
    pub surface_roles: usize,
    /// `surface_materials` 表面材质表条目数。
    pub surface_materials: usize,
    /// `scroll` 滚动偏移表条目数。
    pub scroll: usize,
    /// `scroll_inertia` 滚动惯性表条目数。
    pub scroll_inertia: usize,
    /// `fades` 入场过渡表条目数。
    pub fades: usize,
    /// `motion_tracks` 通用弹簧轨道总条目数。
    pub motion_tracks: usize,
    /// `caret` 光标请求表条目数。
    pub caret: usize,
    /// `selection` 选区表条目数。
    pub selection: usize,
    /// `text_edit_anchor` 文本编辑锚点表条目数。
    pub text_edit_anchor: usize,
    /// `text_history` 撤销历史表条目数。
    pub text_history: usize,
    /// `text_redo` 重做栈表条目数。
    pub text_redo: usize,
    /// `last_edit` 连续编辑合并锚点表条目数。
    pub last_edit: usize,
    /// `composition` 输入法组合态表条目数。
    pub composition: usize,
    /// `selection_rects` 选区矩形缓存条目数。
    pub selection_rects: usize,
    /// `caret_rects` 光标矩形缓存条目数。
    pub caret_rects: usize,
    /// `glyphs` 字形轮廓缓存条目数。
    pub glyphs: usize,
    /// `glyph_keys` 节点级字形轮廓缓存键条目数。
    pub glyph_keys: usize,
    /// `corner_radii` 圆角表条目数。
    pub corner_radii: usize,
    /// `borders` 描边表条目数。
    pub borders: usize,
    /// `border_roles` 描边语义颜色角色绑定表条目数。
    pub border_roles: usize,
    /// `shadows` 盒阴影表条目数。
    pub shadows: usize,
    /// `custom_paint` 自定义绘制表条目数。
    pub custom_paint: usize,
    /// `glyph_colors` 富文本字形前景色表条目数。
    pub glyph_colors: usize,
    /// `text_backgrounds` 富文本背景高亮表条目数。
    pub text_backgrounds: usize,
    /// `text_underlines` 富文本下划线表条目数。
    pub text_underlines: usize,
    /// `state_store` 类型化节点状态总条目数。
    pub state_store_entries: usize,
    /// `cache.final_layout` 条目数。
    pub cache_final: usize,
    /// `cache.unrounded` 条目数。
    pub cache_unrounded: usize,
    /// `cache.measure` 条目数。
    pub cache_measure: usize,
    /// `ax` 无障碍注册条目数。
    pub ax: usize,
    /// `geometry` 几何索引条目数。
    pub geometry: usize,
    /// 审批盾保护节点数。
    pub protected_nodes: usize,
}

/// 观测时钟:回纳秒(AX-M18 详设 §2.1;与仿真时钟 [`VirtualClock`] 无关)。
pub type TelemetryClock = fn() -> u64;

pub(crate) fn monotonic_now_ns() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        0
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_nanos() as u64
    }
}

fn wall_clock_ns() -> u64 {
    monotonic_now_ns()
}

/// 结构性内存水位(AX-M18 详设 §2.5;不是进程常驻内存)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryWatermark {
    /// 像素缓冲字节数(视口宽 × 高 × 4,RGBA8)。
    pub pixel_buffer_bytes: u64,
    /// 保留的上一帧场景项字节数。
    pub retained_scene_bytes: u64,
    /// 当前后端类别。
    pub backend: BackendKind,
}

fn with_alpha(rgba: [u8; 4], alpha: f32) -> [u8; 4] {
    let a = (f32::from(rgba[3]) * alpha.clamp(0.0, 1.0)).round() as u8;
    [rgba[0], rgba[1], rgba[2], a]
}

fn translate_path(path: &Path, dx: f32, dy: f32) -> Path {
    let mut out = Path::new();
    for cmd in &path.commands {
        out.push(match *cmd {
            PathCommand::MoveTo(x, y) => PathCommand::MoveTo(x + dx, y + dy),
            PathCommand::LineTo(x, y) => PathCommand::LineTo(x + dx, y + dy),
            PathCommand::QuadTo(cx, cy, x, y) => {
                PathCommand::QuadTo(cx + dx, cy + dy, x + dx, y + dy)
            }
            PathCommand::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                PathCommand::CubicTo(c1x + dx, c1y + dy, c2x + dx, c2y + dy, x + dx, y + dy)
            }
            PathCommand::Close => PathCommand::Close,
        });
    }
    out
}

fn translate_scene_item(item: &SceneItem, dx: f32, dy: f32, clip: Option<Rect>) -> SceneItem {
    let shift_rect = |r: Rect| Rect {
        x: r.x + dx,
        y: r.y + dy,
        width: r.width,
        height: r.height,
    };
    let merge_clip = |inner: Option<Rect>| match (inner.map(shift_rect), clip) {
        (Some(a), Some(b)) => a.intersect(b),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    match item {
        SceneItem::Rect {
            rect,
            rgba,
            clip: inner,
        } => SceneItem::Rect {
            rect: shift_rect(*rect),
            rgba: *rgba,
            clip: merge_clip(*inner),
        },
        SceneItem::Path {
            path,
            rgba,
            clip: inner,
        } => SceneItem::Path {
            path: translate_path(path, dx, dy),
            rgba: *rgba,
            clip: merge_clip(*inner),
        },
        SceneItem::RoundedRect {
            rect,
            radii,
            fill,
            border,
            clip: inner,
        } => SceneItem::RoundedRect {
            rect: shift_rect(*rect),
            radii: *radii,
            fill: fill.clone(),
            border: *border,
            clip: merge_clip(*inner),
        },
        SceneItem::BoxShadow {
            rect,
            radii,
            color,
            blur,
            spread,
            offset,
            clip: inner,
        } => SceneItem::BoxShadow {
            rect: shift_rect(*rect),
            radii: *radii,
            color: *color,
            blur: *blur,
            spread: *spread,
            offset: *offset,
            clip: merge_clip(*inner),
        },
        SceneItem::BackdropBlur {
            rect,
            radii,
            sigma,
            tint,
            clip: inner,
        } => SceneItem::BackdropBlur {
            rect: shift_rect(*rect),
            radii: *radii,
            sigma: *sigma,
            tint: *tint,
            clip: merge_clip(*inner),
        },
        SceneItem::Image {
            rect,
            image,
            fit,
            radii,
            clip: inner,
        } => SceneItem::Image {
            rect: shift_rect(*rect),
            image: image.clone(),
            fit: *fit,
            radii: *radii,
            clip: merge_clip(*inner),
        },
        other => other.clone(),
    }
}

fn push_focus_ring(
    items: &mut Vec<SceneItem>,
    node_rect: Rect,
    spec: FocusRingSpec,
    rgba: [u8; 4],
    alpha: f32,
    clip: Option<Rect>,
) {
    let color = with_alpha(rgba, alpha);
    if color[3] == 0 {
        return;
    }
    let w = spec.width.max(1.0);
    let off = spec.offset.max(0.0);
    // Keep exact legacy bar geometry for default Ring/width=2/offset=0.
    if spec.kind == FocusKind::Ring && off == 0.0 && (w - 2.0).abs() < f32::EPSILON {
        let t = w.min(node_rect.width / 2.0).min(node_rect.height / 2.0);
        push_edge_bars(items, node_rect, t, rgba, alpha, clip);
        return;
    }
    let expand = |d: f32| Rect {
        x: node_rect.x - d,
        y: node_rect.y - d,
        width: node_rect.width + 2.0 * d,
        height: node_rect.height + 2.0 * d,
    };
    match spec.kind {
        FocusKind::Ring => {
            items.push(SceneItem::RoundedRect {
                rect: expand(off),
                radii: [4.0; 4],
                fill: Paint::Solid([0, 0, 0, 0]),
                border: Some(Stroke { width: w, color }),
                clip,
            });
        }
        FocusKind::DoubleRing => {
            items.push(SceneItem::RoundedRect {
                rect: expand(1.0),
                radii: [4.0; 4],
                fill: Paint::Solid([0, 0, 0, 0]),
                border: Some(Stroke {
                    width: 1.0,
                    color: with_alpha([255, 255, 255, 255], alpha),
                }),
                clip,
            });
            items.push(SceneItem::RoundedRect {
                rect: expand(off + w + 1.0),
                radii: [5.0; 4],
                fill: Paint::Solid([0, 0, 0, 0]),
                border: Some(Stroke { width: w, color }),
                clip,
            });
        }
        FocusKind::Glow => {
            let halo = with_alpha([rgba[0], rgba[1], rgba[2], 96], alpha);
            items.push(SceneItem::RoundedRect {
                rect: expand(off + 2.0),
                radii: [6.0; 4],
                fill: Paint::Solid([0, 0, 0, 0]),
                border: Some(Stroke {
                    width: w + 2.0,
                    color: halo,
                }),
                clip,
            });
            items.push(SceneItem::RoundedRect {
                rect: expand(off),
                radii: [4.0; 4],
                fill: Paint::Solid([0, 0, 0, 0]),
                border: Some(Stroke {
                    width: w.min(2.0),
                    color,
                }),
                clip,
            });
        }
        FocusKind::Dashed => {
            let outer = expand(off);
            let dash = 5.0_f32;
            let step = 8.0_f32;
            let mut x = outer.x;
            while x < outer.x + outer.width {
                let dw = dash.min(outer.x + outer.width - x);
                for y in [outer.y, outer.y + outer.height - w] {
                    items.push(SceneItem::Rect {
                        rect: Rect {
                            x,
                            y,
                            width: dw,
                            height: w,
                        },
                        rgba: color,
                        clip,
                    });
                }
                x += step;
            }
            let mut y = outer.y;
            while y < outer.y + outer.height {
                let dh = dash.min(outer.y + outer.height - y);
                for x in [outer.x, outer.x + outer.width - w] {
                    items.push(SceneItem::Rect {
                        rect: Rect {
                            x,
                            y,
                            width: w,
                            height: dh,
                        },
                        rgba: color,
                        clip,
                    });
                }
                y += step;
            }
        }
    }
}

fn push_edge_bars(
    items: &mut Vec<SceneItem>,
    rect: Rect,
    thickness: f32,
    rgba: [u8; 4],
    alpha: f32,
    clip: Option<Rect>,
) {
    let color = with_alpha(rgba, alpha);
    if color[3] == 0 {
        return;
    }
    let edges = [
        Rect {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: thickness,
        },
        Rect {
            x: rect.x,
            y: rect.y + rect.height - thickness,
            width: rect.width,
            height: thickness,
        },
        Rect {
            x: rect.x,
            y: rect.y + thickness,
            width: thickness,
            height: (rect.height - 2.0 * thickness).max(0.0),
        },
        Rect {
            x: rect.x + rect.width - thickness,
            y: rect.y + thickness,
            width: thickness,
            height: (rect.height - 2.0 * thickness).max(0.0),
        },
    ];
    for edge in edges {
        if edge.width > 0.0 && edge.height > 0.0 {
            items.push(SceneItem::Rect {
                rect: edge,
                rgba: color,
                clip,
            });
        }
    }
}

fn scene_changed(prev: &[SceneItem], next: &[SceneItem]) -> usize {
    let common = prev.len().min(next.len());
    let mut changed = next.len().saturating_sub(common) + prev.len().saturating_sub(common);
    for i in 0..common {
        if prev[i] != next[i] {
            changed += 1;
        }
    }
    changed
}

fn scene_item_bounds(item: &SceneItem) -> Rect {
    let empty = Rect {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    };
    let (bounds, clip) = match item {
        SceneItem::Rect { rect, clip, .. }
        | SceneItem::BackdropBlur { rect, clip, .. }
        | SceneItem::Image { rect, clip, .. } => (*rect, *clip),
        SceneItem::Path { path, clip, .. } => (path_bounds(path), *clip),
        SceneItem::RoundedRect {
            rect, border, clip, ..
        } => {
            let pad = border.map_or(0.0, |s| (s.width.max(0.0)) * 0.5);
            (
                Rect {
                    x: rect.x - pad,
                    y: rect.y - pad,
                    width: rect.width + pad * 2.0,
                    height: rect.height + pad * 2.0,
                },
                *clip,
            )
        }
        SceneItem::BoxShadow {
            rect,
            blur,
            spread,
            offset,
            clip,
            ..
        } => {
            // vello 模糊核截断范围为 2.5 * std_dev,其中 std_dev = 0.5 * blur。
            let blur_pad = blur.max(0.0) * 1.25;
            let w = (rect.width + spread * 2.0).max(0.0);
            let h = (rect.height + spread * 2.0).max(0.0);
            (
                Rect {
                    x: rect.x + offset.0 - spread - blur_pad,
                    y: rect.y + offset.1 - spread - blur_pad,
                    width: w + blur_pad * 2.0,
                    height: h + blur_pad * 2.0,
                },
                *clip,
            )
        }
        SceneItem::PushLayer { clip, .. } => (clip.map_or(empty, |c| c.rect), None),
        SceneItem::PopLayer => (empty, None),
    };
    match clip {
        Some(clip) => bounds.intersect(clip).unwrap_or(empty),
        None => bounds,
    }
}

fn path_bounds(path: &forma_kernel::paint::Path) -> Rect {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut visit = |x: f32, y: f32| {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    };
    for command in &path.commands {
        match *command {
            forma_kernel::paint::PathCommand::MoveTo(x, y)
            | forma_kernel::paint::PathCommand::LineTo(x, y) => visit(x, y),
            forma_kernel::paint::PathCommand::QuadTo(cx, cy, x, y) => {
                visit(cx, cy);
                visit(x, y);
            }
            forma_kernel::paint::PathCommand::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                visit(c1x, c1y);
                visit(c2x, c2y);
                visit(x, y);
            }
            forma_kernel::paint::PathCommand::Close => {}
        }
    }
    if min_x.is_infinite() {
        return Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        };
    }
    Rect {
        x: min_x,
        y: min_y,
        width: max_x - min_x,
        height: max_y - min_y,
    }
}

fn union_rect(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = (a.x + a.width).max(b.x + b.width);
    let y1 = (a.y + a.height).max(b.y + b.height);
    Rect {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    }
}

fn merge_rects(rects: Vec<Rect>) -> Vec<Rect> {
    let mut pending = rects;
    let mut merged = true;
    while merged {
        merged = false;
        let mut out: Vec<Rect> = Vec::with_capacity(pending.len());
        for rect in pending {
            if let Some(index) = out
                .iter()
                .position(|existing| existing.intersect(rect).is_some())
            {
                out[index] = union_rect(out[index], rect);
                merged = true;
            } else {
                out.push(rect);
            }
        }
        pending = out;
    }
    pending
}

fn damage_between(prev: &[SceneItem], next: &[SceneItem], viewport: Rect) -> Vec<Rect> {
    let common = prev.len().min(next.len());
    // 含合成层或背景模糊且帧有变化时,局部包围盒未包含祖先变换/邻域采样,保守回退全视口。
    let has_layer_or_blur = prev.iter().chain(next.iter()).any(|it| {
        matches!(
            it,
            SceneItem::PushLayer { .. } | SceneItem::PopLayer | SceneItem::BackdropBlur { .. }
        )
    });
    if has_layer_or_blur && (prev.len() != next.len() || (0..common).any(|i| prev[i] != next[i])) {
        return vec![viewport];
    }
    let mut raw: Vec<Rect> = Vec::new();
    for i in 0..common {
        if prev[i] != next[i] {
            raw.push(union_rect(
                scene_item_bounds(&prev[i]),
                scene_item_bounds(&next[i]),
            ));
        }
    }
    for item in prev.iter().skip(common) {
        raw.push(scene_item_bounds(item));
    }
    for item in next.iter().skip(common) {
        raw.push(scene_item_bounds(item));
    }
    let raw: Vec<Rect> = raw
        .into_iter()
        .filter(|rect| rect.width > 0.0 && rect.height > 0.0)
        .collect();
    if raw.is_empty() {
        return Vec::new();
    }
    let merged = merge_rects(raw);
    if merged.len() > MAX_DAMAGE_RECTS {
        return vec![viewport];
    }
    merged
        .into_iter()
        .filter_map(|rect| rect.intersect(viewport))
        .collect()
}

/// 帧循环总编(详设 §2 + SPEC-02-R2.1):零 `pub` 内部字段聚合根门面。
pub struct FrameEngine {
    scene: SceneGraph,
    geometry: GeometryIndex,
    cache: LayoutCacheTable,
    text: TextEngine,
    editor: TextEditorService,
    visual: VisualThemeService,
    motion: TransitionRuntime,
    motion_physics: MotionPhysicsTable,
    state_store: NodeStateStore,
    input: InputRouter,
    pending_gesture_outcomes: Vec<GestureOutcome>,
    scheduler: FrameScheduler,
    bus: EventBus,
    ax: AccessibilityTree,
    backend: Box<dyn RenderBackend>,
    viewport: Size<f32>,
    clock: VirtualClock,
    blocked_actions: u32,
    frame: u64,
    last_report: Option<TickReport>,
    last_frame_stats: Option<FrameStats>,
    last_reactive_errors: Vec<FormaError>,
    last_scene: Option<Arc<RecordedSceneFrame>>,
    last_layout_root: Option<NodeId>,
    last_geometry_root: Option<NodeId>,
    last_scene_root: Option<NodeId>,
    last_scene_viewport: Size<f32>,
    has_valid_scene: bool,
    protected_nodes: BTreeSet<NodeId>,
    focus_trap_stack: Vec<(NodeId, Option<NodeId>)>,
    overlay_stack: Vec<OverlayEntry>,
    trapped_overlay_nodes: BTreeSet<NodeId>,
    command_handlers: NodeTable<Vec<CommandId>>,
    telemetry: PhaseHistogram,
    telemetry_clock: TelemetryClock,
}

impl FrameEngine {
    /// 构造:各子系统零值初始化,后端默认占位。
    #[must_use]
    pub fn new(viewport: Size<f32>) -> Self {
        Self {
            scene: SceneGraph::new(),
            geometry: GeometryIndex::default(),
            cache: LayoutCacheTable::new(),
            text: {
                let mut text = TextEngine::new();
                text.register_embedded_noto_sans();
                text
            },
            editor: TextEditorService::new(),
            visual: VisualThemeService::new(),
            motion: TransitionRuntime::new(),
            motion_physics: DEFAULT_PHYSICS,
            state_store: NodeStateStore::new(),
            input: InputRouter::new(),
            pending_gesture_outcomes: Vec::new(),
            scheduler: FrameScheduler::new(),
            bus: EventBus::new(),
            ax: AccessibilityTree::default(),
            backend: Box::new(NullBackend::default()),
            viewport,
            clock: VirtualClock::new(0),
            blocked_actions: 0,
            frame: 0,
            last_report: None,
            last_frame_stats: None,
            last_reactive_errors: Vec::new(),
            last_scene: None,
            last_layout_root: None,
            last_geometry_root: None,
            last_scene_root: None,
            last_scene_viewport: viewport,
            has_valid_scene: false,
            protected_nodes: BTreeSet::new(),
            focus_trap_stack: Vec::new(),
            overlay_stack: Vec::new(),
            trapped_overlay_nodes: BTreeSet::new(),
            command_handlers: NodeTable::new(),
            telemetry: PhaseHistogram::default(),
            telemetry_clock: wall_clock_ns,
        }
    }

    // -----------------------------------------------------------------------
    // 只读访问面(不暴露可变内部集合)
    // -----------------------------------------------------------------------

    /// 只读访问保留树。
    #[must_use]
    pub fn tree(&self) -> &NodeArena {
        &self.scene.tree
    }

    /// 只读访问布局样式表。
    #[must_use]
    pub fn styles(&self) -> &StyleTable {
        &self.scene.styles
    }

    /// 查询单节点布局样式的 owned 副本。
    #[must_use]
    pub fn style(&self, node: NodeId) -> Option<Style> {
        self.scene.styles.get(node).cloned()
    }

    /// 只读访问布局缓存表。
    #[must_use]
    pub fn cache(&self) -> &LayoutCacheTable {
        &self.cache
    }

    /// 只读访问语义树。
    #[must_use]
    pub fn ax(&self) -> &AccessibilityTree {
        &self.ax
    }

    /// 只读访问渲染后端。
    #[must_use]
    pub fn backend(&self) -> &dyn RenderBackend {
        self.backend.as_ref()
    }

    /// 当前渲染后端类别。
    #[must_use]
    pub fn backend_kind(&self) -> BackendKind {
        self.backend.backend_kind()
    }

    /// 当前视口尺寸(布局单位 px)。
    #[must_use]
    pub fn viewport(&self) -> Size<f32> {
        self.viewport
    }

    /// 只读访问虚拟时钟(`Rc<Cell<u64>>`,支持推进)。
    #[must_use]
    pub fn clock(&self) -> &VirtualClock {
        &self.clock
    }

    /// 当前焦点节点。
    #[must_use]
    pub fn focus(&self) -> Option<NodeId> {
        self.ax.focus()
    }

    /// 只读访问类型化节点状态存储。
    #[must_use]
    pub fn state_store(&self) -> &NodeStateStore {
        &self.state_store
    }

    /// 可变访问类型化节点状态存储。
    pub fn state_store_mut(&mut self) -> &mut NodeStateStore {
        &mut self.state_store
    }

    /// 当前节点滚动偏移(垂直 px)。
    #[must_use]
    pub fn scroll_offset(&self, node: NodeId) -> f32 {
        self.motion.scroll.get(node).copied().unwrap_or(0.0)
    }

    /// 查询节点字面背景色。
    #[must_use]
    pub fn color(&self, node: NodeId) -> Option<[u8; 4]> {
        self.visual.colors.get(node).copied()
    }

    /// 查询节点动作意图。
    #[must_use]
    pub fn action_intent(&self, node: NodeId) -> Option<ActionIntent> {
        self.scene.action_intents.get(node).copied()
    }

    /// 查询全部非默认动作意图的 `(NodeId, ActionIntent)` 列表(无借用生命周期)。
    #[must_use]
    pub fn action_intent_entries(&self) -> Vec<(NodeId, ActionIntent)> {
        let mut out = Vec::with_capacity(self.scene.action_intents.len());
        self.scene
            .action_intents
            .for_each(|node, &intent| out.push((node, intent)));
        out
    }

    /// 查询节点叶子文本载荷。
    #[must_use]
    pub fn leaf_text(&self, node: NodeId) -> Option<&LeafText> {
        self.scene.leaf_texts.get(node)
    }

    /// 只读访问叶子文本载荷表。
    #[must_use]
    pub fn leaf_texts(&self) -> &NodeTable<LeafText> {
        &self.scene.leaf_texts
    }

    /// 查询全部已绑定表面角色的 `(NodeId, SurfaceRole)` 列表(无借用生命周期)。
    #[must_use]
    pub fn surface_role_entries(&self) -> Vec<(NodeId, SurfaceRole)> {
        let mut out = Vec::with_capacity(self.visual.surface_roles.len());
        self.visual
            .surface_roles
            .for_each(|node, &role| out.push((node, role)));
        out
    }

    /// 查询节点解析材质。
    #[must_use]
    pub fn surface_material(&self, node: NodeId) -> Option<ResolvedMaterial> {
        self.visual.surface_materials.get(node).copied()
    }

    /// 查询节点光标字节索引。
    #[must_use]
    pub fn caret(&self, node: NodeId) -> Option<usize> {
        self.editor.caret.get(node).copied()
    }

    /// 查询节点文本选区字节区间。
    #[must_use]
    pub fn text_selection(&self, node: NodeId) -> Option<(usize, usize)> {
        self.editor.selection.get(node).copied()
    }

    /// 查询节点文本编辑锚点字节索引。
    #[must_use]
    pub fn text_edit_anchor(&self, node: NodeId) -> Option<usize> {
        self.editor.text_edit_anchor.get(node).copied()
    }

    /// 查询节点世界坐标光标矩形。
    #[must_use]
    pub fn caret_rect(&self, node: NodeId) -> Option<Rect> {
        self.editor.caret_rects.get(node).copied()
    }

    /// 当前聚焦环默认色。
    #[must_use]
    pub fn focus_ring_color(&self) -> [u8; 4] {
        self.visual.focus_ring_color
    }

    /// 当前选区高亮色。
    #[must_use]
    pub fn selection_color(&self) -> [u8; 4] {
        self.visual.selection_color
    }

    /// 当前光标色。
    #[must_use]
    pub fn caret_color(&self) -> [u8; 4] {
        self.visual.caret_color
    }

    /// 最近一次 `tick` 报告。
    #[must_use]
    pub fn last_report(&self) -> Option<&TickReport> {
        self.last_report.as_ref()
    }

    /// 最近一次后端帧提交统计。
    #[must_use]
    pub fn last_frame_stats(&self) -> Option<&FrameStats> {
        self.last_frame_stats.as_ref()
    }

    /// 最近一帧汇流的响应式错误详情(保留完整 `FormaError`)。
    #[must_use]
    pub fn last_reactive_errors(&self) -> &[FormaError] {
        &self.last_reactive_errors
    }

    /// 文本测量缓存统计。
    #[must_use]
    pub fn text_cache_stats(&self) -> CacheStats {
        self.text.cache_stats()
    }

    /// 检查当前相位是否允许树结构变更(P3 起至帧末禁增删节点)。
    pub fn check_tree_mutation(&self) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()
    }

    /// 帧生命周期控制:检查是否允许进入新帧(供单元测试验证守卫)。
    pub fn begin_frame_guard(&mut self) -> Result<FramePhase, FormaError> {
        self.scheduler.begin_frame()
    }

    /// 推进相位机(供单元测试验证 P3 树变更守卫)。
    pub fn advance_phase_guard(&mut self, phase: FramePhase) -> Result<FramePhase, FormaError> {
        self.scheduler.advance_to(phase)
    }

    /// 结束当前帧守卫。
    pub fn end_frame_guard(&mut self) -> Option<FramePhase> {
        self.scheduler.end_frame()
    }

    /// 节点当前世界坐标包围盒(来自单一 `GeometryIndex`, SPEC-02-AC3)。
    #[must_use]
    pub fn world_rect(&self, node: NodeId) -> Option<Rect> {
        self.geometry.get(node).map(|entry| entry.world_rect)
    }

    /// 节点当前世界坐标裁剪框(来自单一 `GeometryIndex`)。
    #[must_use]
    pub fn geometry_clip_rect(&self, node: NodeId) -> Option<Rect> {
        self.geometry.get(node).and_then(|entry| entry.clip_rect)
    }

    /// 节点当前绘制序(来自单一 `GeometryIndex`, 后绘值更大)。
    #[must_use]
    pub fn paint_order(&self, node: NodeId) -> Option<u32> {
        self.geometry.get(node).map(|entry| entry.paint_order)
    }

    /// 内部全部表条目数快照(`SPEC-02-AC1` 卸载基线验证)。
    #[must_use]
    pub fn table_counts(&self) -> TableCounts {
        TableCounts {
            styles: self.scene.styles.len(),
            leaf_texts: self.scene.leaf_texts.len(),
            action_intents: self.scene.action_intents.len(),
            colors: self.visual.colors.len(),
            color_roles: self.visual.color_roles.len(),
            surface_roles: self.visual.surface_roles.len(),
            surface_materials: self.visual.surface_materials.len(),
            scroll: self.motion.scroll.len(),
            scroll_inertia: self.motion.scroll_inertia.len(),
            fades: self.motion.active_transition_count(),
            motion_tracks: self.motion.track_count(),
            caret: self.editor.caret.len(),
            selection: self.editor.selection.len(),
            text_edit_anchor: self.editor.text_edit_anchor.len(),
            text_history: self.editor.text_history.len(),
            text_redo: self.editor.text_redo.len(),
            last_edit: self.editor.last_edit.len(),
            composition: self.editor.composition.len(),
            selection_rects: self.editor.selection_rects.len(),
            caret_rects: self.editor.caret_rects.len(),
            glyphs: self.editor.glyphs.len(),
            glyph_keys: self.editor.glyph_keys.len(),
            corner_radii: self.visual.corner_radii.len(),
            borders: self.visual.borders.len(),
            border_roles: self.visual.border_roles.len(),
            shadows: self.visual.shadows.len(),
            custom_paint: self.visual.custom_paint.len(),
            glyph_colors: self.editor.glyph_colors.len(),
            text_backgrounds: self.editor.text_backgrounds.len(),
            text_underlines: self.editor.text_underlines.len(),
            state_store_entries: self.state_store.total_entries(),
            cache_final: self.cache.len(),
            cache_unrounded: self.cache.unrounded_len(),
            cache_measure: self.cache.measure_len(),
            ax: self.ax.len(),
            geometry: self.geometry.paint_order().len(),
            protected_nodes: self.protected_nodes.len(),
        }
    }

    /// 节点是否处于审批盾保护集合。
    #[must_use]
    pub fn is_protected(&self, node: NodeId) -> bool {
        self.bus.is_protected(node)
    }

    /// 本帧被拦截的默认激活次数。
    #[must_use]
    pub fn blocked_actions(&self) -> u32 {
        self.blocked_actions
    }

    // -----------------------------------------------------------------------
    // 场景图 / 树结构变更命令(自动维护 DirtyFlags 与原子卸载)
    // -----------------------------------------------------------------------

    /// 创建节点。
    pub fn create_node(&mut self) -> NodeId {
        self.scene.create_node()
    }

    /// 插入子节点。
    pub fn insert_child(
        &mut self,
        parent: NodeId,
        child: NodeId,
        pos: InsertPos,
    ) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()?;
        self.scene.insert_child(parent, child, pos)
    }

    /// 摘除节点(保留节点本身与子树)。
    pub fn detach_node(&mut self, id: NodeId) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()?;
        self.scene.detach(id)
    }

    /// 原子卸载整棵子树(含 `root`, `SPEC-02-AC1`)。
    ///
    /// 在树仍可遍历时收集完整子树,一次性清理全部内部表、缓存、无障碍项、
    /// 监听器、审批盾保护与捕获/焦点态;返回回收节点数。
    pub fn unmount_subtree(&mut self, root: NodeId) -> Result<usize, FormaError> {
        self.scheduler.check_tree_mutation()?;
        let collected = self.scene.collect_subtree(root)?;
        let count = collected.len();
        let mut protected_removed = false;
        let current_focus = self.ax.focus();
        for &node in &collected {
            self.visual.remove_node(node);
            self.motion.remove_node(node);
            self.editor.remove_node(node);
            self.state_store.remove_all_for_node(node);
            self.cache.remove_node(node);
            self.geometry.remove_node(node);
            self.command_handlers.remove(node);
            let _ = self.ax.unregister(node);
            self.bus.remove_node_listeners(node);
            self.input.clear_if_captured(node);
            if current_focus == Some(node) {
                let _ = self.ax.set_focus(None);
            }
            if self.protected_nodes.remove(&node) {
                protected_removed = true;
            }
        }
        if protected_removed {
            self.bus.disarm_approval_shield();
            if !self.protected_nodes.is_empty() {
                self.bus
                    .arm_approval_shield(self.protected_nodes.iter().copied());
            }
        }
        if self
            .last_layout_root
            .is_some_and(|r| collected.contains(&r))
        {
            self.last_layout_root = None;
        }
        if self
            .last_geometry_root
            .is_some_and(|r| collected.contains(&r))
        {
            self.last_geometry_root = None;
        }
        if self.last_scene_root.is_some_and(|r| collected.contains(&r)) {
            self.last_scene_root = None;
            self.has_valid_scene = false;
            self.last_scene = None;
        }
        let top_trap_removed = self
            .focus_trap_stack
            .last()
            .is_some_and(|(trap, _)| collected.contains(trap));
        let focus_cleared_by_unmount = current_focus.is_some_and(|f| collected.contains(&f));
        let mut restored_focus: Option<NodeId> = None;
        if top_trap_removed {
            // 连续卸载栈顶焦点陷阱时,取最外层被弹出陷阱保存的打开前焦点。
            while let Some((trap, saved)) = self.focus_trap_stack.last().copied() {
                if collected.contains(&trap) {
                    self.focus_trap_stack.pop();
                    restored_focus = saved;
                } else {
                    break;
                }
            }
        }
        self.focus_trap_stack
            .retain(|(trap, _)| !collected.contains(trap));
        if top_trap_removed
            && (focus_cleared_by_unmount || self.ax.focus().is_none())
            && let Some(saved) = restored_focus
            && !collected.contains(&saved)
            && self.ax.is_registered(saved)
        {
            let _ = self.ax.set_focus(Some(saved));
        }
        self.overlay_stack
            .retain(|entry| !collected.contains(&entry.node));
        self.trapped_overlay_nodes
            .retain(|node| !collected.contains(node));
        self.scene.remove_subtree_nodes(root, &collected)?;
        Ok(count)
    }

    /// 显式标记节点脏位并同步引擎脏状态。
    pub fn mark_node_dirty(&mut self, node: NodeId, flags: DirtyFlags) -> Result<(), FormaError> {
        self.scene.tree.propagate_dirty(node, flags)?;
        if flags.intersects(DirtyFlags::LAYOUT | DirtyFlags::TEXT) {
            self.scene.mark_layout_node_dirty(node);
        } else if flags.intersects(DirtyFlags::TRANSFORM_ONLY) {
            self.scene.mark_geometry_dirty();
        } else if flags.intersects(DirtyFlags::PAINT) {
            self.scene.mark_paint_dirty();
        }
        Ok(())
    }

    /// 设置节点布局样式并精确置位脏标。
    pub fn set_style(&mut self, node: NodeId, style: Style) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()?;
        self.scene.set_style(node, style)
    }

    /// 原地修改节点布局样式并精确置位脏标。
    pub fn set_style_mut(
        &mut self,
        node: NodeId,
        mutate: impl FnOnce(&mut Style),
    ) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()?;
        self.scene.set_style_mut(node, mutate)
    }

    /// 移除节点布局样式。
    pub fn remove_style(&mut self, node: NodeId) {
        if self.scene.styles.remove(node).is_some() {
            self.scene.mark_layout_node_dirty(node);
        }
    }

    /// 清空布局缓存表并标记全树重排。
    pub fn clear_layout_cache(&mut self) {
        self.cache.clear();
        self.scene.mark_structure_dirty();
    }

    /// 显式标记布局输入失效(全树重排)。
    pub fn invalidate_layout(&mut self) {
        self.scene.mark_structure_dirty();
    }

    /// 设置或清除节点动作意图。
    pub fn set_action_intent(
        &mut self,
        node: NodeId,
        intent: Option<ActionIntent>,
    ) -> Result<(), FormaError> {
        self.scene.set_action_intent(node, intent)
    }

    // -----------------------------------------------------------------------
    // 无障碍 / 事件总线 / 后端命令
    // -----------------------------------------------------------------------

    /// 注册无障碍节点并标记绘制脏(交互角色影响焦点环/命中)。
    pub fn register_ax(
        &mut self,
        node: NodeId,
        role: Role,
        name: impl Into<String>,
    ) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()?;
        self.ax.register(node, role, name)?;
        self.scene.mark_paint_dirty();
        Ok(())
    }

    /// 取消无障碍注册。
    pub fn unregister_ax(&mut self, node: NodeId) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()?;
        self.ax.unregister(node)?;
        self.scene.mark_paint_dirty();
        Ok(())
    }

    /// 更新节点无障碍名称。
    pub fn set_ax_name(&mut self, node: NodeId, name: impl Into<String>) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()?;
        self.ax.update_name(node, name)
    }

    /// 更新节点无障碍状态位。
    pub fn set_ax_states(&mut self, node: NodeId, states: AxStates) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()?;
        self.ax.update_states(node, states)
    }

    /// 设置或清除节点间的语义关系(`target == None` 表示解除关系)。
    pub fn set_ax_relation(
        &mut self,
        node: NodeId,
        rel: AxRelation,
        target: Option<NodeId>,
    ) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()?;
        self.ax.set_relation(node, rel, target)
    }

    /// 读取指定节点的语义关系目标。
    #[must_use]
    pub fn ax_relation(&self, node: NodeId, rel: AxRelation) -> Option<NodeId> {
        self.ax.relation(node, rel)
    }

    /// 更新节点无障碍布局矩形。
    pub fn update_ax_rect(&mut self, node: NodeId, rect: Rect) -> Result<(), FormaError> {
        self.ax.update_rect(node, rect)
    }

    /// 设置焦点并标记绘制脏(焦点环变化)。
    pub fn set_focus(&mut self, node: Option<NodeId>) -> Result<(), FormaError> {
        if self.ax.focus() != node {
            self.ax.set_focus(node)?;
            self.scene.mark_paint_dirty();
        } else {
            self.ax.set_focus(node)?;
        }
        Ok(())
    }

    /// 取出增量无障碍树更新(AccessKit v3)。
    pub fn take_ax_tree_update(&mut self) -> Option<TreeUpdate> {
        self.ax.take_tree_update()
    }

    /// 取出增量无障碍树更新并按 AccessKit v3 线格式编码。
    pub fn take_encoded_ax_update_v3(&mut self) -> Option<Vec<u8>> {
        let update = self.ax.take_tree_update()?;
        Some(update.encode_v3(&self.ax))
    }

    /// 注册事件监听器。
    pub fn add_listener(
        &mut self,
        node: NodeId,
        event_type: EventType,
        phase: forma_kernel::EventPhase,
        handler: impl Fn(&mut forma_kernel::UiEvent) + 'static,
    ) -> Result<ListenerId, FormaError> {
        self.bus.add_listener(node, event_type, phase, handler)
    }

    /// 移除事件监听器。
    pub fn remove_listener(&mut self, id: ListenerId) -> bool {
        self.bus.remove_listener(id)
    }

    /// 武装审批盾并记录保护节点集合。
    pub fn arm_approval_shield(&mut self, protected: impl IntoIterator<Item = NodeId>) {
        let nodes: Vec<NodeId> = protected.into_iter().collect();
        self.protected_nodes.extend(nodes.iter().copied());
        self.bus.arm_approval_shield(nodes);
    }

    /// 解除审批盾。
    pub fn disarm_approval_shield(&mut self) {
        self.protected_nodes.clear();
        self.bus.disarm_approval_shield();
    }

    /// 派发单个事件。
    pub fn dispatch_event(
        &mut self,
        event_type: EventType,
        source: InputSource,
        target: NodeId,
    ) -> Result<DispatchReport, FormaError> {
        self.bus
            .dispatch(&self.scene.tree, event_type, source, target)
    }

    /// 替换渲染后端并标记场景需完整提交。
    pub fn set_backend(&mut self, backend: Box<dyn RenderBackend>) {
        self.backend = backend;
        self.has_valid_scene = false;
        self.last_scene = None;
        self.last_scene_root = None;
        self.scene.mark_paint_dirty();
    }

    /// 通知后端画布尺寸变更(与 `set_viewport` 配套)。
    pub fn on_backend_resize(&mut self, width: u16, height: u16) {
        self.backend.on_resize(width, height);
        self.has_valid_scene = false;
        self.last_scene = None;
        self.last_scene_root = None;
        self.scene.mark_paint_dirty();
    }

    /// 回读指定区域像素(`None` 表示全帧)。
    pub fn readback_rgba(&mut self, region: Option<Rect>) -> Result<PixelBuffer, FormaError> {
        self.backend.readback_rgba(region)
    }

    // -----------------------------------------------------------------------
    // 视觉与主题服务命令
    // -----------------------------------------------------------------------

    /// 当前自适应环境的 owned 副本。
    #[must_use]
    pub fn adaptive_environment(&self) -> AdaptiveEnvironment {
        self.visual.adaptive_env.clone()
    }

    /// 注入解析后的令牌集并标记绘制脏。
    pub fn set_resolved_tokens(&mut self, tokens: ResolvedTokenSet) {
        self.visual.set_resolved_tokens(tokens);
        self.scene.mark_paint_dirty();
    }

    /// 当前解析令牌集。
    #[must_use]
    pub fn resolved_tokens(&self) -> Option<ResolvedTokenSet> {
        self.visual.resolved
    }

    /// 设置节点字面背景色并标记绘制脏。
    pub fn set_color(&mut self, node: NodeId, rgba: [u8; 4]) {
        if self.visual.set_color(node, Some(rgba)) {
            self.scene.mark_paint_dirty();
        }
    }

    /// 清除节点字面背景色。
    pub fn clear_color(&mut self, node: NodeId) {
        if self.visual.set_color(node, None) {
            self.scene.mark_paint_dirty();
        }
    }

    /// 设置节点字面前景/文本色并标记绘制脏。
    pub fn set_ink_color(&mut self, node: NodeId, rgba: [u8; 4]) {
        if self.visual.set_ink_color(node, Some(rgba)) {
            self.scene.mark_paint_dirty();
        }
    }

    /// 清除节点字面前景/文本色并标记绘制脏。
    pub fn clear_ink_color(&mut self, node: NodeId) {
        if self.visual.clear_ink_color(node) {
            self.scene.mark_paint_dirty();
        }
    }

    /// 设置聚焦环默认颜色。
    pub fn set_focus_ring_color(&mut self, rgba: [u8; 4]) {
        if self.visual.focus_ring_color != rgba {
            self.visual.focus_ring_color = rgba;
            self.visual.focus_ring_spec.color = rgba;
            self.scene.mark_paint_dirty();
        }
    }

    /// 设置焦点环绘制规格(`Ring`/`DoubleRing`/`Glow`/`Dashed`)。
    pub fn set_focus_ring_spec(&mut self, spec: FocusRingSpec) {
        if self.visual.focus_ring_spec != spec {
            self.visual.focus_ring_color = spec.color;
            self.visual.focus_ring_spec = spec;
            self.scene.mark_paint_dirty();
        }
    }

    /// 当前焦点环绘制规格。
    #[must_use]
    pub fn focus_ring_spec(&self) -> FocusRingSpec {
        self.visual.focus_ring_spec
    }

    /// 返回最近一次成功录制场景帧对应的逻辑视口尺寸。
    #[must_use]
    pub const fn last_scene_viewport(&self) -> Size<f32> {
        self.last_scene_viewport
    }

    /// 设置节点圆角(顺时针:左上/右上/右下/左下)。
    pub fn set_corner_radii(&mut self, node: NodeId, radii: Option<[f32; 4]>) {
        if self.visual.set_corner_radii(node, radii) {
            self.scene.mark_paint_dirty();
        }
    }

    /// 查询节点圆角。
    #[must_use]
    pub fn corner_radii(&self, node: NodeId) -> Option<[f32; 4]> {
        self.visual.corner_radii.get(node).copied()
    }

    /// 设置节点描边。
    pub fn set_border(&mut self, node: NodeId, border: Option<Stroke>) {
        if self.visual.set_border(node, border) {
            self.scene.mark_paint_dirty();
        }
    }

    /// 绑定节点描边语义颜色角色(DLP/暗色/高对比度切换时自动重解析)。
    pub fn bind_border_role(&mut self, node: NodeId, role: Option<ColorRole>) {
        if self.visual.bind_border_role(node, role) {
            self.scene.mark_paint_dirty();
        }
    }

    /// 查询节点当前生效描边(若绑定语义角色且已注入令牌集,返回重解析色)。
    #[must_use]
    pub fn border(&self, node: NodeId) -> Option<Stroke> {
        self.visual.node_border(node)
    }

    /// 设置节点盒阴影。
    pub fn set_shadow(&mut self, node: NodeId, shadow: Option<BoxShadowSpec>) {
        if self.visual.set_shadow(node, shadow) {
            self.scene.mark_paint_dirty();
        }
    }

    /// 查询节点盒阴影。
    #[must_use]
    pub fn shadow(&self, node: NodeId) -> Option<BoxShadowSpec> {
        self.visual.shadows.get(node).copied()
    }

    /// 设置节点自定义控件绘制指令(局部坐标,源自 `ControlStyleDelegate`)。
    pub fn set_custom_paint(&mut self, node: NodeId, items: Option<Vec<SceneItem>>) {
        self.set_custom_paint_v2(node, items.map(CustomPaint::Static));
    }

    /// 设置节点自定义绘制载荷(静态指令或动态回调)。
    pub fn set_custom_paint_v2(&mut self, node: NodeId, paint: Option<CustomPaint>) {
        if self.visual.set_custom_paint_v2(node, paint) {
            self.scene.mark_paint_dirty();
        }
    }

    /// 设置选区高亮色。
    pub fn set_selection_color(&mut self, rgba: [u8; 4]) {
        if self.visual.selection_color != rgba {
            self.visual.selection_color = rgba;
            self.scene.mark_paint_dirty();
        }
    }

    /// 设置光标颜色。
    pub fn set_caret_color(&mut self, rgba: [u8; 4]) {
        if self.visual.caret_color != rgba {
            self.visual.caret_color = rgba;
            self.scene.mark_paint_dirty();
        }
    }

    /// 绑定节点的颜色角色;`None` 解绑。
    pub fn bind_color_role(&mut self, node: NodeId, role: Option<ColorRole>) {
        if self.visual.bind_color_role(node, role) {
            self.scene.mark_paint_dirty();
        }
    }

    /// 绑定节点的前景/文本颜色角色;`None` 解绑。
    pub fn bind_ink_color_role(&mut self, node: NodeId, role: Option<ColorRole>) {
        if self.visual.bind_ink_color_role(node, role) {
            self.scene.mark_paint_dirty();
        }
    }

    /// 节点绑定的颜色角色。
    #[must_use]
    pub fn color_role(&self, node: NodeId) -> Option<ColorRole> {
        self.visual.color_roles.get(node).copied()
    }

    /// 绑定节点的表面角色;`None` 解绑。
    pub fn bind_surface_role(&mut self, node: NodeId, role: Option<SurfaceRole>) {
        if self.visual.bind_surface_role(node, role) {
            self.scene.mark_paint_dirty();
        }
    }

    /// 节点绑定的表面角色。
    #[must_use]
    pub fn surface_role(&self, node: NodeId) -> Option<SurfaceRole> {
        self.visual.surface_roles.get(node).copied()
    }

    /// 绑定节点解析表面材质;`None` 解绑。
    pub fn bind_surface_material(&mut self, node: NodeId, material: Option<ResolvedMaterial>) {
        if self.visual.bind_surface_material(node, material) {
            self.scene.mark_paint_dirty();
        }
    }

    /// 表面材质填充透明度(受 `glass_opacity` 与 `Scrim` 影响)。
    #[must_use]
    pub fn surface_fill_alpha(&self, node: NodeId) -> f32 {
        self.visual.surface_fill_alpha(node)
    }

    /// 节点当前生效颜色。
    #[must_use]
    pub fn node_color(&self, node: NodeId) -> Option<[u8; 4]> {
        self.visual.node_color(node)
    }

    /// 节点当前生效前景/文本色。
    #[must_use]
    pub fn node_ink_color(&self, node: NodeId) -> Option<[u8; 4]> {
        self.visual.node_ink_color(node)
    }

    /// 节点当前解析出的墨色(前景/文本色 → 节点色 → 令牌集正文色 → 黑)。
    #[cfg(test)]
    #[must_use]
    pub(crate) fn ink_color(&self, node: NodeId) -> [u8; 4] {
        self.visual.ink_color(node)
    }

    /// 节点级令牌解析事实。
    #[must_use]
    pub fn node_token_info(&self, node: NodeId) -> Option<NodeTokenInfo> {
        self.visual.node_token_info(node)
    }

    /// 焦点环背景取色(EI-04)。
    #[must_use]
    pub fn focus_backdrop(&self, node: NodeId) -> Option<[u8; 4]> {
        self.visual.focus_backdrop(&self.scene.tree, node)
    }

    /// 节点实际焦点环颜色(EI-04)。
    #[must_use]
    pub fn focus_ring_color_for(&self, node: NodeId) -> [u8; 4] {
        self.visual.focus_ring_color_for(&self.scene.tree, node)
    }

    /// 切换自适应环境(精确标记布局/绘制脏位,包含 `glass_opacity`)。
    pub fn set_adaptive_environment(&mut self, env: AdaptiveEnvironment) -> Result<(), FormaError> {
        let (layout_changed, paint_changed, reduced) = self.visual.set_adaptive_environment(env)?;
        self.motion
            .set_reduced_motion(self.visual.adaptive_env.reduced_motion);
        if reduced {
            self.motion.clear_active();
            self.scene.mark_geometry_dirty();
        }
        if layout_changed {
            self.scene.mark_structure_dirty();
        } else if paint_changed {
            self.scene.mark_paint_dirty();
        }
        Ok(())
    }

    /// 应用单条环境信号。
    pub fn apply_environment_signal(
        &mut self,
        signal: EnvironmentSignal,
    ) -> Result<(), FormaError> {
        let (layout_changed, paint_changed, reduced) =
            self.visual.apply_environment_signal(signal)?;
        self.motion
            .set_reduced_motion(self.visual.adaptive_env.reduced_motion);
        if reduced {
            self.motion.clear_active();
            self.scene.mark_geometry_dirty();
        }
        if layout_changed {
            self.scene.mark_structure_dirty();
        } else if paint_changed {
            self.scene.mark_paint_dirty();
        }
        Ok(())
    }

    /// 改写视口尺寸(标记全树布局与绘制脏)。
    pub fn set_viewport(&mut self, viewport: Size<f32>) -> Result<(), FormaError> {
        let valid = viewport.width.is_finite()
            && viewport.height.is_finite()
            && viewport.width > 0.0
            && viewport.height > 0.0;
        if !valid {
            return Err(FormaError::InvalidOperation {
                reason: String::from("viewport must be finite and positive"),
            });
        }
        if self.viewport != viewport {
            self.viewport = viewport;
            self.scene.mark_structure_dirty();
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // 几何索引与命中测试(全部基于单一 GeometryIndex)
    // -----------------------------------------------------------------------

    /// 确保 `GeometryIndex` 与当前树/布局/滚动/过渡一致。
    fn ensure_geometry(&mut self, root: NodeId) {
        if self.scene.geometry_dirty || self.last_geometry_root != Some(root) {
            self.geometry.rebuild(
                &self.scene.tree,
                root,
                &self.scene.styles,
                &self.cache,
                &self.motion,
            );
            self.last_geometry_root = Some(root);
        }
    }

    /// P0 指针命中(逆绘制序,优先探测浮层栈顶,再探主树 `GeometryIndex`)。
    pub fn hit_test_scrolled(
        &self,
        root: NodeId,
        point: Point<f32>,
    ) -> Result<Option<NodeId>, FormaError> {
        self.scene.tree.flags(root)?;
        let min_hit = self.visual.adaptive_env.primary_pointer.min_hit_px();
        // 若 GeometryIndex 尚未针对当前 root 构建(如测试直接改 cache 后调用),
        // 使用临时索引保证返回值仍严格遵循同一几何口径。
        let temp;
        let geom = if self.last_geometry_root == Some(root) && !self.scene.geometry_dirty {
            &self.geometry
        } else {
            let mut built = GeometryIndex::default();
            built.rebuild(
                &self.scene.tree,
                root,
                &self.scene.styles,
                &self.cache,
                &self.motion,
            );
            temp = built;
            &temp
        };
        if let Some(hit) = self.hit_test_overlays(geom, min_hit, point) {
            return Ok(Some(hit));
        }
        Ok(self.input.hit_test(geom, &self.ax, min_hit, point))
    }

    fn hit_test_overlays(
        &self,
        main_geom: &GeometryIndex,
        min_hit_px: f32,
        point: Point<f32>,
    ) -> Option<NodeId> {
        for entry in self.overlay_stack.iter().rev() {
            if let Some(hit) = self.hit_test_overlay_entry(entry.node, main_geom, min_hit_px, point)
            {
                return Some(hit);
            }
        }
        None
    }

    fn hit_test_overlay_entry(
        &self,
        overlay_root: NodeId,
        main_geom: &GeometryIndex,
        min_hit_px: f32,
        point: Point<f32>,
    ) -> Option<NodeId> {
        let Ok(subtree) = self.scene.collect_subtree(overlay_root) else {
            return None;
        };
        let subtree_set: BTreeSet<NodeId> = subtree.iter().copied().collect();
        let temp;
        let geom = if main_geom.get(overlay_root).is_some() {
            main_geom
        } else {
            let mut built = GeometryIndex::default();
            built.rebuild(
                &self.scene.tree,
                overlay_root,
                &self.scene.styles,
                &self.cache,
                &self.motion,
            );
            temp = built;
            &temp
        };
        // 浮层脱离主树父级裁剪,按逆绘制序命中子树内节点。
        for &node in geom.paint_order().iter().rev() {
            if !subtree_set.contains(&node) {
                continue;
            }
            let Some(ge) = geom.get(node) else {
                continue;
            };
            if crate::input::rect_contains(ge.world_rect, point) {
                return Some(node);
            }
            if self.ax.role(node).is_ok_and(|role| role.is_interactive()) {
                let slop = crate::input::expand_hit_slop(ge.world_rect, min_hit_px);
                if crate::input::rect_contains(slop, point) {
                    return Some(node);
                }
            }
        }
        None
    }

    /// 压入顶层浮层(ADR-021:G3 Portal 栈);`Modal` 默认联动压入焦点陷阱。
    pub fn push_overlay(&mut self, entry: OverlayEntry) -> Result<(), FormaError> {
        self.push_overlay_with_trap(entry, entry.kind == OverlayKind::Modal)
    }

    /// 压入顶层浮层并显式指定是否联动焦点陷阱(供 `Sheet`/`Popover` 模态浮层使用)。
    pub fn push_overlay_with_trap(
        &mut self,
        entry: OverlayEntry,
        trap_focus: bool,
    ) -> Result<(), FormaError> {
        self.scene.tree.flags(entry.node)?;
        self.overlay_stack.retain(|e| e.node != entry.node);
        self.trapped_overlay_nodes.remove(&entry.node);
        self.overlay_stack.push(entry);
        if trap_focus {
            self.trapped_overlay_nodes.insert(entry.node);
            self.push_focus_trap(entry.node)?;
        }
        self.scene.mark_paint_dirty();
        Ok(())
    }

    /// 弹出栈顶浮层;若该浮层启用了焦点陷阱则联动弹出并恢复打开前焦点。
    pub fn pop_overlay(&mut self) -> Option<OverlayEntry> {
        let entry = self.overlay_stack.pop()?;
        let trapped =
            self.trapped_overlay_nodes.remove(&entry.node) || entry.kind == OverlayKind::Modal;
        if trapped && self.active_focus_trap() == Some(entry.node) {
            let _ = self.pop_focus_trap();
        }
        self.scene.mark_paint_dirty();
        Some(entry)
    }

    /// 关闭栈顶浮层;返回是否确有浮层被关闭。
    pub fn close_top_overlay(&mut self) -> bool {
        self.pop_overlay().is_some()
    }

    /// 查询指定浮层节点当前是否启用了焦点陷阱。
    #[must_use]
    pub fn is_overlay_trapped(&self, node: NodeId) -> bool {
        self.trapped_overlay_nodes.contains(&node)
    }

    /// 当前活跃浮层数量。
    #[must_use]
    pub fn overlay_count(&self) -> usize {
        self.overlay_stack.len()
    }

    /// 按从底到顶顺序返回当前活跃浮层栈切片。
    #[must_use]
    pub fn overlays(&self) -> &[OverlayEntry] {
        &self.overlay_stack
    }

    /// 绑定节点级命令处理器(用于作用域响应链路由)。
    ///
    /// # Errors
    /// 节点不存在或代际过期时返回 [`FormaError`]。
    pub fn bind_command_handler(
        &mut self,
        node: NodeId,
        command: CommandId,
    ) -> Result<(), FormaError> {
        self.scene.tree.flags(node)?;
        if let Some(list) = self.command_handlers.get_mut(node) {
            if !list.contains(&command) {
                list.push(command);
            }
        } else {
            self.command_handlers.insert(node, vec![command]);
        }
        Ok(())
    }

    /// 沿作用域响应链解析命令处理器:自 `ax.focus()` 向父节点回溯,
    /// 遇栈顶 [`OverlayKind::Modal`] 根节点立即截断(绝不越过模态陷阱)。
    #[must_use]
    pub fn resolve_command_responder(&self, command: CommandId) -> Option<NodeId> {
        let modal_root = self
            .overlay_stack
            .iter()
            .rev()
            .find(|entry| entry.kind == OverlayKind::Modal)
            .map(|entry| entry.node);
        let start = self.ax.focus()?;
        if let Some(modal) = modal_root
            && !self.is_node_within_subtree(start, modal)
        {
            return None;
        }
        let mut cursor = Some(start);
        while let Some(node) = cursor {
            if self
                .command_handlers
                .get(node)
                .is_some_and(|list| list.contains(&command))
            {
                return Some(node);
            }
            if modal_root == Some(node) {
                return None;
            }
            cursor = self.scene.tree.parent(node).ok().flatten();
        }
        None
    }

    fn is_node_within_subtree(&self, node: NodeId, root: NodeId) -> bool {
        let mut cursor = Some(node);
        while let Some(cur) = cursor {
            if cur == root {
                return true;
            }
            cursor = self.scene.tree.parent(cur).ok().flatten();
        }
        false
    }

    /// 当前活跃拖拽会话的目标节点与累计位移(ADR-021:G4 拖拽捕获)。
    #[must_use]
    pub fn active_drag_delta(&self) -> Option<(NodeId, Point<f32>)> {
        self.input.arena.active_drag_delta()
    }

    /// 指定节点是否正处于活跃拖拽态。
    #[must_use]
    pub fn is_dragging(&self, node: NodeId) -> bool {
        self.input.arena.is_dragging(node)
    }

    /// 注册节点手势绑定及可选无障碍退路(EI-08)。
    pub fn register_gesture(&mut self, node: NodeId, binding: GestureBinding) {
        self.input.arena.register(node, binding);
    }

    /// 原子清除节点的全部手势绑定、点击历史与进行中指针跟踪。
    pub fn clear_gestures(&mut self, node: NodeId) {
        self.input.arena.remove_node(node);
    }

    fn resolve_gesture_target(&self, hit: Option<NodeId>) -> Option<NodeId> {
        let hit_node = hit?;
        if self.input.arena.has_bindings(hit_node) {
            return Some(hit_node);
        }
        let mut cur = Some(hit_node);
        while let Some(node) = cur {
            if self.input.arena.has_bindings(node) {
                return Some(node);
            }
            // Stop at interactive controls (including their non-interactive label/icon leaves)
            // so an ancestor gesture wrapper cannot hijack or suppress the child control's click.
            if self.ax.role(node).is_ok_and(Role::is_interactive) {
                return Some(hit_node);
            }
            // Never climb past any stacked overlay root into underlying gesture bindings.
            if self.overlay_stack.iter().any(|o| o.node == node) {
                break;
            }
            cur = self.scene.tree.parent(node).ok().flatten();
        }
        Some(hit_node)
    }

    /// 喂入多指针事件到统一手势竞技场(支持双指 `Pinch` / `Pan` 等)。
    pub fn feed_pointer_event(
        &mut self,
        pointer_id: u32,
        event_type: EventType,
        at: Point<f32>,
        now_ns: u64,
    ) -> Result<Vec<GestureOutcome>, FormaError> {
        let hit = match self.last_geometry_root.or(self.last_layout_root) {
            Some(root) => self.hit_test_scrolled(root, at)?,
            None => None,
        };
        let gesture_target = self.resolve_gesture_target(hit);
        let threshold = self.current_drag_threshold();
        self.input
            .arena
            .set_viewport(self.viewport.width, self.viewport.height);
        let (outcomes, _suppress) = self.input.arena.feed_pointer(
            pointer_id,
            event_type,
            gesture_target,
            at,
            now_ns,
            threshold,
            self.viewport.width,
        );
        self.pending_gesture_outcomes.extend(outcomes.clone());
        Ok(outcomes)
    }

    /// 定向喂入单指针事件到统一手势竞技场(供 `UiCommandExecutorV2::DragOp` 复用)。
    pub(crate) fn feed_targeted_pointer_event(
        &mut self,
        pointer_id: u32,
        event_type: EventType,
        target: Option<NodeId>,
        at: Point<f32>,
        now_ns: u64,
    ) -> Vec<GestureOutcome> {
        let threshold = self.current_drag_threshold();
        self.input
            .arena
            .set_viewport(self.viewport.width, self.viewport.height);
        let (outcomes, _suppress) = self.input.arena.feed_pointer(
            pointer_id,
            event_type,
            target,
            at,
            now_ns,
            threshold,
            self.viewport.width,
        );
        self.pending_gesture_outcomes.extend(outcomes.clone());
        outcomes
    }

    /// 取消指定指针跟踪(供 `UiCommandExecutorV2::DragOp::Cancel` 复用)。
    pub(crate) fn cancel_pointer_event(&mut self, pointer_id: u32) {
        self.input.arena.cancel_pointer(pointer_id);
    }

    /// 取走自上次读取以来积攒的全部手势结果。
    pub fn drain_gesture_outcomes(&mut self) -> Vec<GestureOutcome> {
        std::mem::take(&mut self.pending_gesture_outcomes)
    }

    /// 审计缺少无障碍替代动作(`fallback: None`)的交互节点(EI-08)。
    #[must_use]
    pub fn gestures_missing_a11y_fallback(&self) -> Vec<NodeId> {
        self.input.arena.bindings_missing_fallback(&self.ax)
    }

    fn current_drag_threshold(&self) -> f32 {
        match self.visual.adaptive_env.primary_pointer {
            PointerPrecision::Coarse => DRAG_THRESHOLD_COARSE_DP,
            PointerPrecision::Fine | PointerPrecision::None => DRAG_THRESHOLD_FINE_DP,
        }
    }

    /// 交互节点的世界坐标 HitSlop 热区矩形(基于 `GeometryIndex`)。
    #[must_use]
    pub fn slop_rect(&self, node: NodeId) -> Option<Rect> {
        let min_hit = self.visual.adaptive_env.primary_pointer.min_hit_px();
        self.input
            .slop_rect(&self.geometry, &self.ax, min_hit, node)
    }

    /// 同父兄弟间 HitSlop 热区重叠对(显式 Lint 查询)。
    pub fn hit_slop_overlaps(&self, root: NodeId) -> Result<Vec<[NodeId; 2]>, FormaError> {
        let min_hit = self.visual.adaptive_env.primary_pointer.min_hit_px();
        self.input
            .hit_slop_overlaps(&self.scene.tree, &self.geometry, &self.ax, min_hit, root)
    }

    /// 同父兄弟热区碰撞推挤偏移(显式 Lint 查询)。
    pub fn slop_push_offsets(
        &self,
        root: NodeId,
    ) -> Result<BTreeMap<NodeId, [f32; 2]>, FormaError> {
        let min_hit = self.visual.adaptive_env.primary_pointer.min_hit_px();
        self.input
            .slop_push_offsets(&self.scene.tree, &self.geometry, &self.ax, min_hit, root)
    }

    /// 含推挤偏移的世界坐标热区矩形。
    #[must_use]
    pub fn slop_rect_pushed(&self, node: NodeId, root: NodeId) -> Option<Rect> {
        let rect = self.slop_rect(node)?;
        let [dx, dy] = self
            .slop_push_offsets(root)
            .ok()?
            .get(&node)
            .copied()
            .unwrap_or([0.0, 0.0]);
        Some(Rect {
            x: rect.x + dx,
            y: rect.y + dy,
            width: rect.width,
            height: rect.height,
        })
    }

    // -----------------------------------------------------------------------
    // 滚动与动效运行时
    // -----------------------------------------------------------------------

    /// 对指定命中节点向上查找最近可滚动祖先并累加偏移(供单次命中 Wheel 复用)。
    fn scroll_from_hit(&mut self, mut node: NodeId, delta_y: f32) -> Result<bool, FormaError> {
        if !delta_y.is_finite() || delta_y == 0.0 {
            return Ok(false);
        }
        loop {
            if self
                .scene
                .styles
                .get(node)
                .is_some_and(|s| s.overflow.y != Overflow::Visible)
            {
                let max = self.max_scroll(node);
                let current = self.motion.scroll.get(node).copied().unwrap_or(0.0);
                let next = (current + delta_y).clamp(0.0, max);
                if (next - current).abs() < f32::EPSILON {
                    return Ok(false);
                }
                self.motion.scroll.insert(node, next);
                self.scene.mark_geometry_dirty();
                return Ok(true);
            }
            match self.scene.tree.parent(node)? {
                Some(parent) => node = parent,
                None => return Ok(false),
            }
        }
    }

    /// Scroll the nearest enclosing `overflow_hidden` container at `point` by `delta_y` (dp),
    /// clamping to `0.0..=(content_height - viewport_height).max(0.0)`.
    pub fn scroll_by(&mut self, point: Point<f32>, delta_y: f32) -> bool {
        if !delta_y.is_finite() || delta_y == 0.0 {
            return false;
        }
        let min_hit = self.visual.adaptive_env.primary_pointer.min_hit_px();
        let mut cursor = self
            .input
            .hit_test(&self.geometry, &self.ax, min_hit, point)
            .or_else(|| {
                self.geometry
                    .paint_order()
                    .iter()
                    .rev()
                    .copied()
                    .find(|&id| {
                        let Some(entry) = self.geometry.get(id) else {
                            return false;
                        };
                        if let Some(clip) = entry.clip_rect
                            && !crate::input::rect_contains(clip, point)
                        {
                            return false;
                        }
                        crate::input::rect_contains(entry.world_rect, point)
                    })
            });
        while let Some(node) = cursor {
            if self
                .scene
                .styles
                .get(node)
                .is_some_and(|s| s.overflow.y == Overflow::Hidden)
            {
                let max = self.max_scroll(node);
                let current = self.motion.scroll.get(node).copied().unwrap_or(0.0);
                let next = (current + delta_y).clamp(0.0, max);
                if (next - current).abs() > 0.01 {
                    self.motion.scroll.insert(node, next);
                    self.scene.mark_geometry_dirty();
                    return true;
                }
                return false;
            }
            cursor = self.scene.tree.parent(node).ok().flatten();
        }
        false
    }

    /// Wheel 滚动(单次命中测试)。
    pub fn scroll_wheel(
        &mut self,
        root: NodeId,
        at: Point<f32>,
        delta_y: f32,
    ) -> Result<bool, FormaError> {
        if !delta_y.is_finite() || delta_y == 0.0 {
            return Ok(false);
        }
        let Some(hit) = self.hit_test_scrolled(root, at)? else {
            return Ok(false);
        };
        self.scroll_from_hit(hit, delta_y)
    }

    /// 开始滚动惯性;0 等价于取消。
    pub fn begin_scroll_fling(&mut self, node: NodeId, velocity: f32) {
        if self.scene.tree.children(node).is_err() || !velocity.is_finite() {
            return;
        }
        if self.visual.adaptive_env.reduced_motion {
            self.motion.scroll_inertia.remove(node);
            return;
        }
        let mut inertia = crate::motion::ScrollInertia::default();
        if velocity.abs() > 0.0 {
            inertia.start(velocity);
        } else {
            inertia.stop();
        }
        self.motion.scroll_inertia.insert(node, inertia);
    }

    /// 是否有未静止的动效。
    #[must_use]
    pub fn motion_active(&self) -> bool {
        self.motion.is_active()
    }

    /// 推进所有滚动惯性与入场过渡,标记几何/绘制脏。
    pub fn step_motion(&mut self, dt_seconds: f32) -> usize {
        let mut moved = 0_usize;
        let nodes: Vec<NodeId> = self.motion.scroll_inertia.keys();
        for node in nodes {
            let max = self.max_scroll(node);
            let offset = self.motion.scroll.get(node).copied().unwrap_or(0.0);
            let Some(inertia) = self.motion.scroll_inertia.get_mut(node) else {
                continue;
            };
            let delta = inertia.step(dt_seconds, offset, max);
            if delta != 0.0 {
                self.motion
                    .scroll
                    .insert(node, (offset + delta).clamp(0.0, max));
                moved += 1;
            }
        }
        self.motion
            .scroll_inertia
            .retain(|_, inertia| inertia.is_active());
        moved += self.motion.step(dt_seconds);
        if moved > 0 {
            self.scene.mark_geometry_dirty();
        }
        moved
    }

    /// 设置动效物理弹簧表(DLP 热插拔)。
    pub fn set_motion_physics(&mut self, physics: MotionPhysicsTable) {
        self.motion_physics = physics;
    }

    /// 启动或中途改写节点的通用弹簧动效轨道(尊重 `reduced_motion` EI-05)。
    pub fn animate_spring(
        &mut self,
        node: NodeId,
        property: MotionProperty,
        from: f32,
        to: f32,
        spring: forma_kernel::SpringSpec,
    ) {
        if self.scene.tree.children(node).is_err() {
            return;
        }
        if self.visual.adaptive_env.reduced_motion {
            self.motion.snap_track(node, property, to, spring);
        } else {
            self.motion.set_track(node, property, from, to, spring);
        }
        self.scene.mark_geometry_dirty();
    }

    /// 读取指定节点通用弹簧轨道当前值。
    #[must_use]
    pub fn spring_value(&self, node: NodeId, property: MotionProperty) -> Option<f32> {
        self.motion.track_value(node, property)
    }

    /// 启动指定规格的节点过渡(标记几何/绘制脏)。
    pub fn begin_transition(&mut self, node: NodeId, spec: TransitionSpec) {
        if self.visual.adaptive_env.reduced_motion || self.scene.tree.children(node).is_err() {
            return;
        }
        self.motion.begin_enter(
            node,
            spec,
            self.motion_physics,
            self.visual.adaptive_env.reduced_motion,
        );
        self.scene.mark_geometry_dirty();
    }

    /// 启动子树入场过渡(标记几何/绘制脏)。
    pub fn begin_enter_transition(&mut self, node: NodeId) {
        self.begin_transition(node, TransitionSpec::fade_rise());
    }

    fn max_scroll(&self, node: NodeId) -> f32 {
        let Some(container) = self.cache.final_layout(node) else {
            return 0.0;
        };
        let mut bottom = 0.0f32;
        if let Ok(children) = self.scene.tree.children(node) {
            for child in children {
                if let Some(l) = self.cache.final_layout(child) {
                    bottom = bottom.max(l.location.y + l.size.height);
                }
            }
        }
        (bottom + container.padding.bottom - container.size.height).max(0.0)
    }

    /// 设置节点滚动偏移(垂直 px;标记几何/绘制脏)。
    pub fn set_scroll_offset(&mut self, node: NodeId, offset: f32) -> Result<(), FormaError> {
        if self.scene.tree.children(node).is_err() {
            return Err(FormaError::InvalidOperation {
                reason: "scroll target node does not exist".into(),
            });
        }
        let clamped = if offset.is_finite() {
            offset.max(0.0)
        } else {
            0.0
        };
        if self.motion.scroll.insert(node, clamped) != Some(clamped) {
            self.scene.mark_geometry_dirty();
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // 文本与编辑服务命令
    // -----------------------------------------------------------------------

    /// 注册/更新叶子文本载荷(保留既有 `multiline` 属性)。
    pub fn set_leaf_text(
        &mut self,
        node: NodeId,
        text: impl Into<String>,
        font_size: f32,
        weight: u16,
        line_height_px: Option<f32>,
    ) {
        self.set_leaf_rich_text(node, text, font_size, weight, line_height_px, Vec::new());
    }

    /// 清除叶子文本载荷。
    pub fn clear_leaf_text(&mut self, node: NodeId) {
        if self.scene.leaf_texts.remove(node).is_some() {
            self.editor.remove_node(node);
            self.scene.mark_layout_node_dirty(node);
        }
    }

    /// 设置叶子是否多行编辑。
    pub fn set_leaf_multiline(&mut self, node: NodeId, multiline: bool) {
        self.scene.set_leaf_multiline(node, multiline);
    }

    /// 设置富文本叶子载荷(保留既有 `multiline` 属性, SPEC-02-R2.5)。
    pub fn set_leaf_rich_text(
        &mut self,
        node: NodeId,
        text: impl Into<String>,
        font_size: f32,
        weight: u16,
        line_height_px: Option<f32>,
        spans: Vec<LeafSpan>,
    ) {
        let content = text.into();
        let changed = self.scene.set_leaf_rich_text(
            node,
            content.clone(),
            font_size,
            weight,
            line_height_px,
            spans,
        );
        if changed {
            self.editor.on_content_replaced(node, &content);
        }
    }

    fn needs_text_resettle(&mut self) -> bool {
        let ids: Vec<NodeId> = self.scene.leaf_texts.keys();
        for node in ids {
            let Some(leaf) = self.scene.leaf_texts.get(node) else {
                continue;
            };
            let Some(layout) = self.cache.final_layout(node) else {
                continue;
            };
            if self
                .scene
                .styles
                .get(node)
                .is_some_and(|style| !style.size.height.is_auto())
            {
                continue;
            }
            let available = (layout.size.width
                - layout.border.left
                - layout.border.right
                - layout.padding.left
                - layout.padding.right)
                .max(0.0);
            if available <= 0.0 {
                continue;
            }
            let spec = text_style_at_scale(leaf, self.visual.adaptive_env.text_scale);
            let measured = self.text.measure(&leaf.content, &spec, Some(available));
            if (measured.height - layout.size.height).abs() > LAYOUT_HYSTERESIS_DP {
                return true;
            }
        }
        false
    }

    /// 返回节点级字形轮廓缓存统计 `(hits, misses)`。
    #[must_use]
    pub const fn glyph_outline_stats(&self) -> (u64, u64) {
        (self.editor.glyph_cache_hits, self.editor.glyph_cache_misses)
    }

    /// 增量刷新文本节点字形、选区与光标矩形(未变更节点直接复用缓存,跳过 `text.outline*`)。
    fn refresh_glyphs(&mut self) {
        self.editor.selection_rects.clear();
        self.editor.caret_rects.clear();
        let text_scale = self.visual.adaptive_env.text_scale;
        let order: Vec<NodeId> = self.geometry.paint_order().to_vec();
        let active: BTreeSet<NodeId> = order
            .iter()
            .copied()
            .filter(|n| self.scene.leaf_texts.get(*n).is_some() && self.geometry.get(*n).is_some())
            .collect();
        self.editor.glyph_keys.retain(|n, _| active.contains(&n));
        self.editor.glyphs.retain(|n, _| active.contains(&n));
        self.editor.glyph_colors.retain(|n, _| active.contains(&n));
        self.editor
            .text_backgrounds
            .retain(|n, _| active.contains(&n));
        self.editor
            .text_underlines
            .retain(|n, _| active.contains(&n));

        for node in order {
            let Some(leaf) = self.scene.leaf_texts.get(node) else {
                continue;
            };
            let Some(geom) = self.geometry.get(node) else {
                continue;
            };
            let x = geom.world_rect.x + geom.content_inset.0;
            let y = geom.world_rect.y + geom.content_inset.1;
            let available = geom.content_width;
            let spec = text_style_at_scale(leaf, text_scale);
            let span_specs = text_spans_at_scale(leaf, text_scale);
            let key = crate::text_edit::GlyphCacheKey {
                content: leaf.content.clone(),
                font_size_bits: leaf.font_size.to_bits(),
                font_weight: leaf.weight,
                line_height_bits: leaf.line_height_px.map(f32::to_bits),
                spans: leaf
                    .spans
                    .iter()
                    .map(crate::text_edit::CachedSpanKey::from_span)
                    .collect(),
                text_scale_bits: text_scale.to_bits(),
                x_bits: x.to_bits(),
                y_bits: y.to_bits(),
                available_bits: available.to_bits(),
            };
            let cache_hit = self.editor.glyph_keys.get(node) == Some(&key);
            if cache_hit {
                self.editor.glyph_cache_hits = self.editor.glyph_cache_hits.saturating_add(1);
            } else {
                self.editor.glyph_cache_misses = self.editor.glyph_cache_misses.saturating_add(1);
                self.editor.glyphs.remove(node);
                self.editor.glyph_colors.remove(node);
                self.editor.text_backgrounds.remove(node);
                self.editor.text_underlines.remove(node);
                if leaf.spans.is_empty() {
                    let paths = self
                        .text
                        .outline(&leaf.content, &spec, Some(available), (x, y));
                    if !paths.is_empty() {
                        self.editor.glyphs.insert(node, paths);
                    }
                } else {
                    let styled = self.text.outline_styled(
                        &leaf.content,
                        &spec,
                        &span_specs,
                        Some(available),
                        (x, y),
                    );
                    let mut paths = Vec::with_capacity(styled.glyphs.len());
                    let mut colors = Vec::with_capacity(styled.glyphs.len());
                    let mut has_custom_color = false;
                    for g in styled.glyphs {
                        has_custom_color |= g.color.is_some();
                        paths.push(g.path);
                        colors.push(g.color);
                    }
                    if !paths.is_empty() {
                        self.editor.glyphs.insert(node, paths);
                        if has_custom_color {
                            self.editor.glyph_colors.insert(node, colors);
                        }
                    }
                    if !styled.backgrounds.is_empty() {
                        self.editor
                            .text_backgrounds
                            .insert(node, styled.backgrounds);
                    }
                    if !styled.underlines.is_empty() {
                        self.editor.text_underlines.insert(node, styled.underlines);
                    }
                }
                self.editor.glyph_keys.insert(node, key);
            }
            if let Some(&(sel_start, sel_end)) = self.editor.selection.get(node) {
                let rects = self.text.selection_rects(
                    &leaf.content,
                    &spec,
                    &span_specs,
                    Some(available),
                    sel_start,
                    sel_end,
                );
                if !rects.is_empty() {
                    let placed = rects
                        .into_iter()
                        .map(|r| Rect {
                            x: x + r.x,
                            y: y + r.y,
                            width: r.width,
                            height: r.height,
                        })
                        .collect();
                    self.editor.selection_rects.insert(node, placed);
                }
            }
            if let Some(&index) = self.editor.caret.get(node)
                && let Some(r) =
                    self.text
                        .caret_rect(&leaf.content, &spec, &span_specs, Some(available), index)
            {
                self.editor.caret_rects.insert(
                    node,
                    Rect {
                        x: x + r.x,
                        y: y + r.y,
                        width: r.width,
                        height: r.height,
                    },
                );
            }
        }
    }

    /// 设置节点文本选区。
    pub fn set_text_selection(&mut self, node: NodeId, start: usize, end: usize) {
        self.editor.set_selection(&self.scene, node, start, end);
        self.scene.mark_geometry_dirty();
    }

    /// 清除节点文本选区。
    pub fn clear_text_selection(&mut self, node: NodeId) {
        self.editor.clear_selection(node);
        self.scene.mark_geometry_dirty();
    }

    /// 设置节点文本光标。
    pub fn set_text_caret(&mut self, node: NodeId, byte_index: usize) {
        self.editor.set_caret(&self.scene, node, byte_index);
        self.scene.mark_geometry_dirty();
    }

    /// 清除节点文本光标。
    pub fn clear_text_caret(&mut self, node: NodeId) {
        self.editor.clear_caret(node);
        self.scene.mark_geometry_dirty();
    }

    /// 处理文本编辑按键。
    pub fn apply_text_key(&mut self, node: NodeId, key: Key, shift: bool) -> bool {
        let consumed = self
            .editor
            .apply_text_key(&mut self.scene, node, key, shift);
        if consumed {
            self.scene.mark_geometry_dirty();
        }
        consumed
    }

    /// 对当前焦点节点应用文本编辑按键。
    pub fn apply_text_key_to_focus(&mut self, key: Key, shift: bool) -> bool {
        let Some(node) = self.ax.focus().and_then(|n| {
            self.editor
                .text_edit_target(&self.scene.tree, &self.ax, &self.scene, n)
        }) else {
            return false;
        };
        self.apply_text_key(node, key, shift)
    }

    /// 在文本节点插入字符。
    pub fn insert_text(&mut self, node: NodeId, text: &str) -> bool {
        self.editor.insert_text(&mut self.scene, node, text)
    }

    /// 对文本节点退格。
    pub fn backspace(&mut self, node: NodeId) -> bool {
        self.editor.backspace(&mut self.scene, node)
    }

    /// 撤销最近一次文本编辑。
    pub fn undo_text(&mut self, node: NodeId) -> bool {
        self.editor.undo_text(&mut self.scene, node)
    }

    /// 重做最近一次被撤销的文本编辑。
    pub fn redo_text(&mut self, node: NodeId) -> bool {
        self.editor.redo_text(&mut self.scene, node)
    }

    /// 节点是否可撤销。
    #[must_use]
    pub fn can_undo_text(&self, node: NodeId) -> bool {
        self.editor.can_undo(node)
    }

    /// 节点是否可重做。
    #[must_use]
    pub fn can_redo_text(&self, node: NodeId) -> bool {
        self.editor.can_redo(node)
    }

    /// 开始输入法组合。
    pub fn begin_composition(&mut self, node: NodeId) -> bool {
        self.editor.begin_composition(&self.scene, node)
    }

    /// 更新输入法预编辑文本。
    pub fn update_composition(&mut self, node: NodeId, preedit: &str) -> bool {
        self.editor
            .update_composition(&mut self.scene, node, preedit)
    }

    /// 提交输入法组合。
    pub fn commit_composition(&mut self, node: NodeId, final_text: &str) -> bool {
        self.editor
            .commit_composition(&mut self.scene, node, final_text)
    }

    /// 取消输入法组合。
    pub fn cancel_composition(&mut self, node: NodeId) -> bool {
        self.editor.cancel_composition(&mut self.scene, node)
    }

    /// 向焦点文本节点开始输入法组合。
    pub fn begin_composition_to_focus(&mut self) -> bool {
        let Some(node) = self.ax.focus().and_then(|n| {
            self.editor
                .text_edit_target(&self.scene.tree, &self.ax, &self.scene, n)
        }) else {
            return false;
        };
        self.begin_composition(node)
    }

    /// 更新焦点文本节点预编辑文本。
    pub fn update_composition_to_focus(&mut self, preedit: &str) -> bool {
        let Some(node) = self.ax.focus().and_then(|n| {
            self.editor
                .text_edit_target(&self.scene.tree, &self.ax, &self.scene, n)
        }) else {
            return false;
        };
        self.update_composition(node, preedit)
    }

    /// 提交焦点文本节点组合文本。
    pub fn commit_composition_to_focus(&mut self, final_text: &str) -> bool {
        let Some(node) = self.ax.focus().and_then(|n| {
            self.editor
                .text_edit_target(&self.scene.tree, &self.ax, &self.scene, n)
        }) else {
            return false;
        };
        self.commit_composition(node, final_text)
    }

    /// 取消焦点文本节点组合。
    pub fn cancel_composition_to_focus(&mut self) -> bool {
        let Some(node) = self.ax.focus().and_then(|n| {
            self.editor
                .text_edit_target(&self.scene.tree, &self.ax, &self.scene, n)
        }) else {
            return false;
        };
        self.cancel_composition(node)
    }

    /// 向焦点文本节点插入字符。
    pub fn insert_text_to_focus(&mut self, text: &str) -> bool {
        let Some(node) = self.ax.focus().and_then(|n| {
            self.editor
                .text_edit_target(&self.scene.tree, &self.ax, &self.scene, n)
        }) else {
            return false;
        };
        self.insert_text(node, text)
    }

    /// 对焦点文本节点退格。
    pub fn backspace_to_focus(&mut self) -> bool {
        let Some(node) = self.ax.focus().and_then(|n| {
            self.editor
                .text_edit_target(&self.scene.tree, &self.ax, &self.scene, n)
        }) else {
            return false;
        };
        self.backspace(node)
    }

    /// 焦点文本域的精确光标矩形。
    #[must_use]
    pub fn focused_caret_rect(&self) -> Option<(NodeId, Rect)> {
        let node = self.ax.focus().and_then(|n| {
            self.editor
                .text_edit_target(&self.scene.tree, &self.ax, &self.scene, n)
        })?;
        let rect = self.editor.caret_rects.get(node).copied()?;
        Some((node, rect))
    }

    /// 撤销焦点文本节点的最近编辑。
    pub fn undo_text_to_focus(&mut self) -> bool {
        let Some(node) = self.ax.focus().and_then(|n| {
            self.editor
                .text_edit_target(&self.scene.tree, &self.ax, &self.scene, n)
        }) else {
            return false;
        };
        self.undo_text(node)
    }

    /// 重做焦点文本节点的最近撤销。
    pub fn redo_text_to_focus(&mut self) -> bool {
        let Some(node) = self.ax.focus().and_then(|n| {
            self.editor
                .text_edit_target(&self.scene.tree, &self.ax, &self.scene, n)
        }) else {
            return false;
        };
        self.redo_text(node)
    }

    // -----------------------------------------------------------------------
    // 焦点与键盘动作
    // -----------------------------------------------------------------------

    /// 压入焦点陷阱(模态对话框打开时调用):保存当前焦点并将焦点移入 `trap_root` 首项。
    pub fn push_focus_trap(&mut self, trap_root: NodeId) -> Result<(), FormaError> {
        self.scene.tree.flags(trap_root)?;
        let prev = self.ax.focus();
        self.focus_trap_stack.push((trap_root, prev));
        let mut focusables = Vec::new();
        self.input
            .collect_focusables(&self.scene.tree, &self.ax, trap_root, &mut focusables)?;
        if let Some(&first) = focusables.first() {
            let _ = self.ax.set_focus(Some(first));
            self.scene.mark_paint_dirty();
        }
        Ok(())
    }

    /// 弹出栈顶焦点陷阱并精确恢复打开前焦点(若仍存活)。
    pub fn pop_focus_trap(&mut self) -> Option<NodeId> {
        let (_trap_root, saved) = self.focus_trap_stack.pop()?;
        if let Some(node) = saved
            && self.ax.is_registered(node)
        {
            let _ = self.ax.set_focus(Some(node));
            self.scene.mark_paint_dirty();
            return Some(node);
        }
        let _ = self.ax.set_focus(None);
        self.scene.mark_paint_dirty();
        None
    }

    /// 当前栈顶焦点陷阱根节点(若有)。
    #[must_use]
    pub fn active_focus_trap(&self) -> Option<NodeId> {
        self.focus_trap_stack.last().map(|(trap, _)| *trap)
    }

    /// Tab/Shift+Tab 焦点遍历(若存在活跃焦点陷阱,则严格限制在弹窗子树内循环)。
    pub fn focus_step(&mut self, root: NodeId, forward: bool) -> Result<(), FormaError> {
        let prev = self.ax.focus();
        let scope_root = self.active_focus_trap().unwrap_or(root);
        self.input
            .focus_step(&self.scene.tree, &mut self.ax, scope_root, forward)?;
        if self.ax.focus() != prev {
            self.scene.mark_paint_dirty();
        }
        Ok(())
    }

    fn apply_key_action(&mut self, root: NodeId, input: &EngineInput) -> Result<(), FormaError> {
        match input.key {
            Some(Key::Tab) => self.focus_step(root, !input.shift),
            Some(Key::Escape) => {
                if let Some(top) = self.overlay_stack.last().copied() {
                    let _ = self.bus.dispatch(
                        &self.scene.tree,
                        EventType::KeyDown,
                        input.source,
                        top.node,
                    );
                    let _ = self.pop_overlay();
                } else if let Some(trap_root) = self.active_focus_trap() {
                    let _ = self.bus.dispatch(
                        &self.scene.tree,
                        EventType::KeyDown,
                        input.source,
                        trap_root,
                    );
                    let _ = self.pop_focus_trap();
                } else if let Some(focused) = self.ax.focus() {
                    let _ = self.bus.dispatch(
                        &self.scene.tree,
                        EventType::KeyDown,
                        input.source,
                        focused,
                    );
                }
                Ok(())
            }
            Some(Key::Enter) => {
                if let Some(focused) = self.ax.focus() {
                    if let Some(leaf) = self.editor.text_edit_target(
                        &self.scene.tree,
                        &self.ax,
                        &self.scene,
                        focused,
                    ) && self
                        .scene
                        .leaf_texts
                        .get(leaf)
                        .is_some_and(|item| item.multiline)
                    {
                        self.editor.last_edit.remove(leaf);
                        self.insert_text(leaf, "\n");
                        return Ok(());
                    }
                    if self
                        .scene
                        .action_intents
                        .get(focused)
                        .is_some_and(|intent| intent.is_destructive())
                    {
                        self.blocked_actions += 1;
                        return Ok(());
                    }
                    self.bus
                        .dispatch(&self.scene.tree, EventType::Click, input.source, focused)?;
                }
                Ok(())
            }
            Some(Key::Space) => {
                if let Some(focused) = self.ax.focus() {
                    if let Some(leaf) = self.editor.text_edit_target(
                        &self.scene.tree,
                        &self.ax,
                        &self.scene,
                        focused,
                    ) {
                        self.insert_text(leaf, " ");
                        return Ok(());
                    }
                    if self
                        .scene
                        .action_intents
                        .get(focused)
                        .is_some_and(|intent| intent.is_destructive())
                    {
                        self.blocked_actions += 1;
                        return Ok(());
                    }
                    self.bus
                        .dispatch(&self.scene.tree, EventType::Click, input.source, focused)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    // -----------------------------------------------------------------------
    // P5 场景录制(只读 GeometryIndex)
    // -----------------------------------------------------------------------

    /// 录制场景帧(P5):只读单一 `GeometryIndex`。
    pub fn record_scene(&self, root: NodeId) -> Result<RecordedSceneFrame, FormaError> {
        self.scene.tree.flags(root)?;
        let mut items = Vec::new();
        let temp;
        let geom = if self.last_geometry_root == Some(root) && !self.scene.geometry_dirty {
            &self.geometry
        } else {
            let mut built = GeometryIndex::default();
            built.rebuild(
                &self.scene.tree,
                root,
                &self.scene.styles,
                &self.cache,
                &self.motion,
            );
            temp = built;
            &temp
        };
        let focus = self.ax.focus();
        let mut overlay_nodes = BTreeSet::new();
        for entry in &self.overlay_stack {
            if let Ok(subtree) = self.scene.collect_subtree(entry.node) {
                overlay_nodes.extend(subtree);
            }
        }
        for &node in geom.paint_order() {
            if overlay_nodes.contains(&node) {
                continue;
            }
            let Some(entry) = geom.get(node) else {
                continue;
            };
            self.record_node_items(node, entry, entry.clip_rect, focus, &mut items);
        }
        if !self.overlay_stack.is_empty() {
            let scrim_alpha = (SCRIM_ALPHA * 255.0).round() as u8;
            for overlay in &self.overlay_stack {
                if overlay.modal_scrim {
                    items.push(SceneItem::Rect {
                        rect: Rect {
                            x: 0.0,
                            y: 0.0,
                            width: self.viewport.width,
                            height: self.viewport.height,
                        },
                        rgba: [0, 0, 0, scrim_alpha],
                        clip: None,
                    });
                }
                let Ok(subtree) = self.scene.collect_subtree(overlay.node) else {
                    continue;
                };
                let subtree_set: BTreeSet<NodeId> = subtree.iter().copied().collect();
                let o_temp;
                let o_geom = if geom.get(overlay.node).is_some() {
                    geom
                } else {
                    let mut built = GeometryIndex::default();
                    built.rebuild(
                        &self.scene.tree,
                        overlay.node,
                        &self.scene.styles,
                        &self.cache,
                        &self.motion,
                    );
                    o_temp = built;
                    &o_temp
                };
                for &node in o_geom.paint_order() {
                    if !subtree_set.contains(&node) {
                        continue;
                    }
                    let Some(entry) = o_geom.get(node) else {
                        continue;
                    };
                    // 顶层浮层不受主树父级 clip_rect 裁切(ADR-021)。
                    self.record_node_items(node, entry, None, focus, &mut items);
                }
            }
        }
        Ok(RecordedSceneFrame {
            frame_index: self.frame,
            items,
        })
    }

    fn record_node_items(
        &self,
        node: NodeId,
        entry: &crate::geometry::GeometryEntry,
        clip: Option<Rect>,
        focus: Option<NodeId>,
        items: &mut Vec<SceneItem>,
    ) {
        let node_rect = entry.world_rect;
        let width = node_rect.width;
        let height = node_rect.height;
        let node_alpha = entry.node_alpha;
        let fill_alpha = node_alpha * self.visual.surface_fill_alpha(node);
        let glyph_paths = self.editor.glyphs.get(node);
        let material = self.visual.surface_materials.get(node);
        let node_radii = self.visual.corner_radii.get(node).copied();
        let node_border = self.visual.node_border(node);
        let node_shadow = self.visual.shadows.get(node).copied();
        let custom_items = self.visual.custom_paint.get(node);
        if width > 0.0
            && height > 0.0
            && let Some(shadow) = node_shadow
            && shadow.color[3] > 0
        {
            items.push(SceneItem::BoxShadow {
                rect: node_rect,
                radii: node_radii.unwrap_or([0.0; 4]),
                color: with_alpha(shadow.color, node_alpha),
                blur: shadow.blur,
                spread: shadow.spread,
                offset: shadow.offset,
                clip,
            });
        }
        if let Some(custom) = custom_items {
            match custom {
                CustomPaint::Static(list) => {
                    for item in list {
                        items.push(translate_scene_item(item, node_rect.x, node_rect.y, clip));
                    }
                }
                CustomPaint::Dynamic(cb) => {
                    let local_rect = Rect {
                        x: 0.0,
                        y: 0.0,
                        width,
                        height,
                    };
                    let fallback =
                        ResolvedTokenSet::from_colors([[0, 0, 0, 255]; COLOR_ROLE_COUNT]);
                    let tokens = self.visual.resolved.as_ref().unwrap_or(&fallback);
                    for item in cb(local_rect, tokens) {
                        items.push(translate_scene_item(&item, node_rect.x, node_rect.y, clip));
                    }
                }
            }
        } else if glyph_paths.is_none()
            && width > 0.0
            && height > 0.0
            && let Some(rgba) = material
                .map(|m| m.color)
                .or_else(|| self.visual.node_color(node))
            && (rgba[3] > 0 || node_border.is_some())
        {
            let has_radius = node_radii.is_some_and(|r| r.iter().any(|&v| v > 0.0));
            if has_radius || node_border.is_some() {
                items.push(SceneItem::RoundedRect {
                    rect: node_rect,
                    radii: node_radii.unwrap_or([0.0; 4]),
                    fill: Paint::Solid(with_alpha(rgba, fill_alpha)),
                    border: node_border.map(|s| Stroke {
                        width: s.width,
                        color: with_alpha(s.color, node_alpha),
                    }),
                    clip,
                });
            } else {
                items.push(SceneItem::Rect {
                    rect: node_rect,
                    rgba: with_alpha(rgba, fill_alpha),
                    clip,
                });
            }
        } else if glyph_paths.is_none()
            && width > 0.0
            && height > 0.0
            && let Some(border) = node_border
            && border.width > 0.0
            && border.color[3] > 0
        {
            items.push(SceneItem::RoundedRect {
                rect: node_rect,
                radii: node_radii.unwrap_or([0.0; 4]),
                fill: Paint::Solid([0, 0, 0, 0]),
                border: Some(Stroke {
                    width: border.width,
                    color: with_alpha(border.color, node_alpha),
                }),
                clip,
            });
        }
        if let Some(tokens) = self.visual.resolved
            && let Some(border) = material.and_then(|m| m.border)
            && tokens.surface_border_width > 0
        {
            let border_w = f32::from(tokens.surface_border_width);
            let thickness = border_w.min(width / 2.0).min(height / 2.0);
            if thickness > 0.0 {
                push_edge_bars(items, node_rect, thickness, border, node_alpha, clip);
            }
        }
        if let Some(tokens) = self.visual.resolved
            && self.visual.color_roles.get(node) == Some(&ColorRole::Elevated)
            && tokens.surface_border_width > 0
        {
            let border = f32::from(tokens.surface_border_width);
            let thickness = border.min(width / 2.0).min(height / 2.0);
            if thickness > 0.0 {
                push_edge_bars(
                    items,
                    node_rect,
                    thickness,
                    tokens.get(ColorRole::Border),
                    node_alpha,
                    clip,
                );
            }
        }
        if focus == Some(node)
            && width > 0.0
            && height > 0.0
            && self
                .ax
                .role(node)
                .map(|r| r.is_interactive())
                .unwrap_or(false)
        {
            let ring = self.visual.focus_ring_color_for(&self.scene.tree, node);
            push_focus_ring(
                items,
                node_rect,
                self.visual.focus_ring_spec,
                ring,
                node_alpha,
                clip,
            );
        }
        if let Some(bgs) = self.editor.text_backgrounds.get(node) {
            for (rect, rgba) in bgs {
                if rgba[3] > 0 {
                    items.push(SceneItem::Rect {
                        rect: *rect,
                        rgba: with_alpha(*rgba, node_alpha),
                        clip,
                    });
                }
            }
        }
        if let Some(paths) = glyph_paths {
            let default_rgba = self.visual.ink_color(node);
            let colors = self.editor.glyph_colors.get(node);
            for (idx, path) in paths.iter().enumerate() {
                let rgba = colors
                    .and_then(|c| c.get(idx))
                    .copied()
                    .flatten()
                    .unwrap_or(default_rgba);
                if rgba[3] > 0 {
                    items.push(SceneItem::Path {
                        path: path.clone(),
                        rgba: with_alpha(rgba, node_alpha),
                        clip,
                    });
                }
            }
        }
        if let Some(lines) = self.editor.text_underlines.get(node) {
            for (rect, rgba) in lines {
                if rgba[3] > 0 {
                    items.push(SceneItem::Rect {
                        rect: *rect,
                        rgba: with_alpha(*rgba, node_alpha),
                        clip,
                    });
                }
            }
        }
        if let Some(rects) = self.editor.selection_rects.get(node) {
            for rect in rects {
                items.push(SceneItem::Rect {
                    rect: *rect,
                    rgba: self.visual.selection_color,
                    clip,
                });
            }
        }
        if let Some(rect) = self.editor.caret_rects.get(node) {
            items.push(SceneItem::Rect {
                rect: *rect,
                rgba: self.visual.caret_color,
                clip,
            });
        }
    }

    // -----------------------------------------------------------------------
    // 紧凑快照(按需惰性构建,只读 GeometryIndex)
    // -----------------------------------------------------------------------

    /// 节点的命中矩形 `[x, y, w, h]`(世界坐标取整,只读 `GeometryIndex`, SPEC-02-AC3)。
    #[must_use]
    pub fn hit_rect(&self, node: NodeId) -> Option<[i32; 4]> {
        self.geometry.get(node).map(|entry| {
            let r = entry.world_rect;
            [
                r.x.round() as i32,
                r.y.round() as i32,
                r.width.round() as i32,
                r.height.round() as i32,
            ]
        })
    }

    // -----------------------------------------------------------------------
    // 选择容器联动(AX-M19)
    // -----------------------------------------------------------------------

    /// 节点的选择容器(最近的锚点祖先恰为 `Role::List`)。
    pub fn selection_container(&self, node: NodeId) -> Result<Option<NodeId>, FormaError> {
        let mut cursor = self.scene.tree.parent(node)?;
        while let Some(ancestor) = cursor {
            if let Ok(role) = self.ax.role(ancestor)
                && is_anchor(role)
            {
                return Ok((role == Role::List).then_some(ancestor));
            }
            cursor = self.scene.tree.parent(ancestor)?;
        }
        Ok(None)
    }

    /// 选择容器的语义子项(文档序)。
    pub fn selection_items(&self, container: NodeId) -> Result<Vec<NodeId>, FormaError> {
        self.require_list(container)?;
        self.scene.tree.semantic_children(container, |node| {
            self.ax.is_registered(node) && self.ax.role(node).is_ok_and(is_anchor)
        })
    }

    /// 选择容器当前选中的语义子项。
    pub fn selection(&self, container: NodeId) -> Result<Vec<NodeId>, FormaError> {
        Ok(self
            .selection_items(container)?
            .into_iter()
            .filter(|item| {
                self.ax
                    .states(*item)
                    .is_ok_and(|states| states.intersects(AxStates::SELECTED))
            })
            .collect())
    }

    /// 选择容器是否多选。
    pub fn is_multiselectable(&self, container: NodeId) -> Result<bool, FormaError> {
        self.require_list(container)?;
        Ok(self
            .ax
            .states(container)?
            .intersects(AxStates::MULTISELECTABLE))
    }

    /// 切换选择容器单选/多选模式。
    pub fn set_multiselectable(
        &mut self,
        container: NodeId,
        multiselectable: bool,
    ) -> Result<(), FormaError> {
        self.require_list(container)?;
        if !multiselectable {
            let selected = self.selection(container)?.len();
            if selected > 1 {
                return Err(FormaError::InvalidOperation {
                    reason: format!(
                        "list ({}, {}) has {selected} selected items; clear them before making it single-select",
                        container.index, container.generation
                    ),
                });
            }
        }
        let current = self.ax.states(container)?;
        let next = if multiselectable {
            current.union(AxStates::MULTISELECTABLE)
        } else {
            current.minus(AxStates::MULTISELECTABLE)
        };
        self.ax.update_states(container, next)
    }

    /// 选中或取消选中一个节点。
    pub fn set_selection(&mut self, node: NodeId, selected: bool) -> Result<(), FormaError> {
        if selected
            && let Some(container) = self.selection_container(node)?
            && !self.is_multiselectable(container)?
        {
            for item in self.selection(container)? {
                if item == node {
                    continue;
                }
                let current = self.ax.states(item)?;
                self.ax
                    .update_states(item, current.minus(AxStates::SELECTED))?;
            }
        }
        let current = self.ax.states(node)?;
        let next = if selected {
            current.union(AxStates::SELECTED)
        } else {
            current.minus(AxStates::SELECTED)
        };
        self.ax.update_states(node, next)
    }

    /// 整体替换选择容器的选中集合。
    pub fn replace_selection(
        &mut self,
        container: NodeId,
        items: &[NodeId],
    ) -> Result<(), FormaError> {
        self.require_list(container)?;
        if items.len() > 1 && !self.is_multiselectable(container)? {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "list ({}, {}) is single-select; make it multiselectable first",
                    container.index, container.generation
                ),
            });
        }
        let children = self.selection_items(container)?;
        if let Some(outsider) = items.iter().find(|item| !children.contains(item)) {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "node ({}, {}) is not an item of list ({}, {})",
                    outsider.index, outsider.generation, container.index, container.generation
                ),
            });
        }
        for item in children {
            let selected = items.contains(&item);
            let current = self.ax.states(item)?;
            let next = if selected {
                current.union(AxStates::SELECTED)
            } else {
                current.minus(AxStates::SELECTED)
            };
            if next != current {
                self.ax.update_states(item, next)?;
            }
        }
        Ok(())
    }

    /// 归一单选列表的多余选中项。
    pub fn normalize_selection(&mut self, container: NodeId) -> Result<usize, FormaError> {
        self.require_list(container)?;
        if self.is_multiselectable(container)? {
            return Ok(0);
        }
        let mut cleared = 0usize;
        let mut kept = false;
        for item in self.selection_items(container)? {
            let states = self.ax.states(item)?;
            if !states.intersects(AxStates::SELECTED) {
                continue;
            }
            if !kept {
                kept = true;
                continue;
            }
            self.ax
                .update_states(item, states.minus(AxStates::SELECTED))?;
            cleared += 1;
        }
        Ok(cleared)
    }

    /// 对全部已登记 `list` 容器执行归一。
    pub fn normalize_selections(&mut self) -> Result<usize, FormaError> {
        let lists: Vec<NodeId> = self
            .ax
            .entries()
            .filter(|(_, entry)| entry.role == Role::List)
            .map(|(node, _)| node)
            .collect();
        let mut cleared = 0usize;
        for list in lists {
            cleared += self.normalize_selection(list)?;
        }
        Ok(cleared)
    }

    fn require_list(&self, container: NodeId) -> Result<(), FormaError> {
        if self.ax.role(container) == Ok(Role::List) {
            return Ok(());
        }
        Err(FormaError::InvalidOperation {
            reason: format!(
                "node ({}, {}) is not a list container",
                container.index, container.generation
            ),
        })
    }

    // -----------------------------------------------------------------------
    // 像素回读与遥测
    // -----------------------------------------------------------------------

    /// 回读最近一帧像素(全帧)。
    pub fn capture_rgba(&mut self) -> Result<PixelBuffer, FormaError> {
        self.backend.readback_rgba(None)
    }

    /// 注入观测时钟。
    pub fn set_telemetry_clock(&mut self, clock: TelemetryClock) {
        self.telemetry_clock = clock;
    }

    /// 跨帧相位耗时直方图副本。
    #[must_use]
    pub fn telemetry(&self) -> PhaseHistogram {
        self.telemetry.clone()
    }

    /// 最近一次录制的场景帧(零拷贝共享,供 `PresentFrame::SceneDirect` 使用)。
    #[must_use]
    pub fn last_recorded_scene(&self) -> Option<Arc<RecordedSceneFrame>> {
        self.last_scene.as_ref().map(Arc::clone)
    }

    /// 结构性内存水位。
    #[must_use]
    pub fn memory_watermark(&self) -> MemoryWatermark {
        let width = self.viewport.width.max(0.0);
        let height = self.viewport.height.max(0.0);
        MemoryWatermark {
            pixel_buffer_bytes: (width * height * 4.0).ceil() as u64,
            retained_scene_bytes: self
                .last_scene
                .as_ref()
                .map_or(0, |s| std::mem::size_of_val(s.items.as_slice()) as u64),
            backend: self.backend.backend_kind(),
        }
    }

    // -----------------------------------------------------------------------
    // 主帧循环 P0–P7
    // -----------------------------------------------------------------------

    /// 驱动一帧:P0 → P1 → P2 → P3 → P4 → P5 → P6 → P7。
    pub fn tick(&mut self, graph: &ReactiveGraph, root: NodeId) -> Result<TickReport, FormaError> {
        self.tick_with_inputs(graph, root, &[])
    }

    /// 带 P0 输入队列的 `tick`(逆绘制序命中、PointerDown→Up 捕获、单次命中 Wheel)。
    pub fn tick_with_inputs(
        &mut self,
        graph: &ReactiveGraph,
        root: NodeId,
        inputs: &[EngineInput],
    ) -> Result<TickReport, FormaError> {
        self.scheduler.begin_frame()?;
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.run_frame(graph, root, inputs)
        }));
        graph.set_write_guard(None);
        self.scheduler.end_frame();
        match outcome {
            Ok(result) => result,
            Err(payload) => {
                // `take_layout_dirty` runs before layout; restore full dirty state on unwind so the next tick recomputes cleanly.
                self.scene.mark_structure_dirty();
                std::panic::resume_unwind(payload);
            }
        }
    }

    /// 在 P0/P1 布局前按帧预算排空后台 [`crate::ComputeBridge`] 事件并提交到 UI 态,
    /// 随后执行常规 [`Self::tick_with_inputs`]。
    ///
    /// 返回 `(帧报告, 本帧提交的新鲜计算事件数)`。
    pub fn tick_with_compute<T, F>(
        &mut self,
        graph: &ReactiveGraph,
        root: NodeId,
        inputs: &[EngineInput],
        bridge: &mut crate::ComputeBridge<T>,
        budget_ns: u64,
        mut apply: F,
    ) -> Result<(TickReport, usize), FormaError>
    where
        T: Send + 'static,
        F: FnMut(&mut Self, crate::ComputeEvent<T>),
    {
        let commit = bridge.drain_budgeted(budget_ns, |ev| {
            apply(self, ev);
        });
        if commit.committed > 0 {
            self.scene.mark_paint_dirty();
        }
        let report = self.tick_with_inputs(graph, root, inputs)?;
        Ok((report, commit.committed))
    }

    fn run_frame(
        &mut self,
        graph: &ReactiveGraph,
        root: NodeId,
        inputs: &[EngineInput],
    ) -> Result<TickReport, FormaError> {
        self.blocked_actions = 0;
        let mut stamps = [0u64; 9];
        stamps[0] = (self.telemetry_clock)();

        // P0:输入派发(使用当前 GeometryIndex 逆绘制序命中;Wheel 单次命中)。
        let drag_threshold = self.current_drag_threshold();
        self.input
            .arena
            .set_viewport(self.viewport.width, self.viewport.height);
        for input in inputs {
            let mut suppress_click = false;
            let (hit_target, dispatch_target) = match input.event_type {
                EventType::PointerDown
                | EventType::PointerUp
                | EventType::PointerMove
                | EventType::Click
                | EventType::Wheel => {
                    let hit = self.hit_test_scrolled(root, input.at)?;
                    match input.event_type {
                        EventType::PointerDown => {
                            if let Some(top) = self.overlay_stack.last().copied()
                                && (top.dismiss_on_outside || top.modal_scrim)
                            {
                                let inside_top = hit.is_some_and(|h| {
                                    self.scene
                                        .collect_subtree(top.node)
                                        .is_ok_and(|sub| sub.contains(&h))
                                });
                                if !inside_top {
                                    if top.dismiss_on_outside {
                                        let _ = self.pop_overlay();
                                    }
                                    self.input.captured_target = None;
                                    self.input.arena.cancel_pointer(0);
                                    continue;
                                }
                            }
                            self.input.captured_target = hit;
                            let gesture_target = self.resolve_gesture_target(hit);
                            let (outcomes, _) = self.input.arena.feed_pointer(
                                0,
                                EventType::PointerDown,
                                gesture_target,
                                input.at,
                                self.clock.now_ns(),
                                drag_threshold,
                                self.viewport.width,
                            );
                            self.pending_gesture_outcomes.extend(outcomes);
                            let target = hit.unwrap_or_else(|| self.ax.focus().unwrap_or(root));
                            (hit, target)
                        }
                        EventType::PointerMove => {
                            if let Some(locked) = self.input.arena.captured_pointer_target(0) {
                                let (outcomes, _) = self.input.arena.feed_pointer(
                                    0,
                                    EventType::PointerMove,
                                    Some(locked),
                                    input.at,
                                    self.clock.now_ns(),
                                    drag_threshold,
                                    self.viewport.width,
                                );
                                self.pending_gesture_outcomes.extend(outcomes);
                                (Some(locked), locked)
                            } else {
                                let target = hit.unwrap_or_else(|| self.ax.focus().unwrap_or(root));
                                (hit, target)
                            }
                        }
                        EventType::PointerUp => {
                            let locked = self.input.arena.captured_pointer_target(0);
                            let was_dragging_before =
                                self.input.arena.active_drag_delta().is_some();
                            let up_target = locked.or_else(|| self.resolve_gesture_target(hit));
                            let (outcomes, suppress) = self.input.arena.feed_pointer(
                                0,
                                EventType::PointerUp,
                                up_target,
                                input.at,
                                self.clock.now_ns(),
                                drag_threshold,
                                self.viewport.width,
                            );
                            self.pending_gesture_outcomes.extend(outcomes);
                            suppress_click = suppress;
                            if was_dragging_before && let Some(drag_target) = locked {
                                (hit, drag_target)
                            } else {
                                let Some(target) = hit else {
                                    self.input.captured_target = None;
                                    continue;
                                };
                                (Some(target), target)
                            }
                        }
                        _ => {
                            let target = hit.unwrap_or_else(|| self.ax.focus().unwrap_or(root));
                            (hit, target)
                        }
                    }
                }
                EventType::KeyDown | EventType::KeyUp | EventType::Input => {
                    let target = self.ax.focus().unwrap_or(root);
                    (None, target)
                }
            };
            self.bus.dispatch(
                &self.scene.tree,
                input.event_type,
                input.source,
                dispatch_target,
            )?;
            // PointerUp 仅当未发生越阈值拖拽/手势抑制且命中目标与捕获目标一致时合成 Click(SPEC-02-R2.5, ADR-021)。
            if input.event_type == EventType::PointerUp {
                let captured = self.input.captured_target.take();
                if let Some(hit) = hit_target
                    && captured == Some(hit)
                    && !suppress_click
                {
                    self.bus
                        .dispatch(&self.scene.tree, EventType::Click, input.source, hit)?;
                }
            }
            if input.event_type == EventType::Wheel
                && let Some(hit) = hit_target
            {
                self.scroll_from_hit(hit, input.delta)?;
            }
            if input.event_type == EventType::KeyDown {
                match input.key {
                    Some(Key::Tab | Key::Enter | Key::Space | Key::Escape) => {
                        self.apply_key_action(root, input)?;
                    }
                    Some(
                        k @ (Key::ArrowLeft
                        | Key::ArrowRight
                        | Key::Home
                        | Key::End
                        | Key::Backspace
                        | Key::Delete),
                    ) => {
                        self.apply_text_key_to_focus(k, input.shift);
                    }
                    _ => {}
                }
            }
        }

        stamps[1] = (self.telemetry_clock)();
        // P1:Push-Pull 收敛;保留错误详情并在帧边界释放写守卫。
        self.scheduler.advance_to(FramePhase::ReactiveFlush)?;
        if let Err(err) = graph.flush() {
            let mut details = graph.drain_errors();
            if !details.contains(&err) {
                details.push(err.clone());
            }
            self.last_reactive_errors = details;
            return Err(err);
        }

        stamps[2] = (self.telemetry_clock)();
        self.scheduler.advance_to(FramePhase::TreeAdaptiveResolve)?;

        stamps[3] = (self.telemetry_clock)();
        // P3:布局迟滞循环;起守卫禁写业务 Signal(§4.1)。
        self.scheduler.advance_to(FramePhase::LayoutTextCoPass)?;
        graph.set_write_guard(Some(FramePhase::LayoutTextCoPass));
        let (full_dirty, dirty_nodes) = self.scene.take_layout_dirty();
        let root_changed = self.last_layout_root != Some(root);
        let full_relayout = full_dirty || root_changed || self.cache.is_empty();
        let relayout = full_relayout || !dirty_nodes.is_empty();
        let mut layout_err: Option<FormaError> = None;
        let mut layout_passes = 0u32;
        let mut settle_round = 0u32;
        if relayout {
            let mut prev_sizes: BTreeMap<NodeId, (f32, f32)> = BTreeMap::new();
            if !full_relayout {
                self.cache.for_each_final_layout(|id, layout| {
                    prev_sizes.insert(id, (layout.size.width, layout.size.height));
                });
            }
            let mut round_dirty: Option<Vec<NodeId>> = if full_relayout {
                None
            } else {
                Some(dirty_nodes)
            };
            loop {
                layout_passes += run_layout_passes(|_round| {
                    let mut bridge = TextBridgeAdapter::new(&mut self.text, &self.scene.leaf_texts)
                        .with_text_scale(self.visual.adaptive_env.text_scale);
                    if let Err(e) = run_layout_with_text(
                        &self.scene.tree,
                        root,
                        self.viewport,
                        &self.scene.styles,
                        &mut self.cache,
                        Some(&mut bridge),
                        round_dirty.as_deref(),
                    ) {
                        layout_err = Some(e);
                        return PassOutcome::Stable;
                    }
                    let mut max_delta = 0.0_f32;
                    let mut next_sizes = BTreeMap::new();
                    let mut changed_nodes = Vec::new();
                    self.cache.for_each_final_layout(|id, layout| {
                        let sz = (layout.size.width, layout.size.height);
                        if let Some(&(pw, ph)) = prev_sizes.get(&id) {
                            let d = (sz.0 - pw).abs().max((sz.1 - ph).abs());
                            if d > LAYOUT_HYSTERESIS_DP {
                                changed_nodes.push(id);
                            }
                            max_delta = max_delta.max(d);
                        }
                        next_sizes.insert(id, sz);
                    });
                    prev_sizes = next_sizes;
                    if max_delta <= LAYOUT_HYSTERESIS_DP {
                        PassOutcome::Stable
                    } else {
                        round_dirty = Some(changed_nodes);
                        PassOutcome::Changed(max_delta)
                    }
                })?;
                if layout_passes > composite_layout_cap() {
                    return Err(FormaError::LayoutThrash {
                        passes: layout_passes,
                    });
                }
                if let Some(e) = layout_err.take() {
                    return Err(e);
                }
                settle_round += 1;
                if settle_round > MAX_TEXT_SETTLE_ROUNDS || !self.needs_text_resettle() {
                    break;
                }
                self.cache.clear();
                round_dirty = None;
            }
            self.last_layout_root = Some(root);
            self.scene.geometry_dirty = true;
            self.scene.paint_dirty = true;
        }

        // 仅在几何/布局脏或根变更时重建 GeometryIndex(单一世界坐标真值)。
        let geometry_rebuilt = self.scene.geometry_dirty || self.last_geometry_root != Some(root);
        if geometry_rebuilt {
            self.ensure_geometry(root);
            self.scene.geometry_dirty = false;
        }

        stamps[4] = (self.telemetry_clock)();
        self.scheduler
            .advance_to(FramePhase::ErgonomicGeometryGuard)?;

        stamps[5] = (self.telemetry_clock)();
        // P5:场景复用判定(基于真实 DirtyFlags,零 FNV 哈希、零 prev_scene 克隆)。
        self.scheduler
            .advance_to(FramePhase::IncrementalPaintScene)?;
        let resized = self.has_valid_scene && self.last_scene_viewport != self.viewport;
        let scene_reused = self.frame > 0
            && self.has_valid_scene
            && !relayout
            && !geometry_rebuilt
            && !self.scene.paint_dirty
            && !resized
            && self.last_scene_root == Some(root);

        let (scene_items, scene_changed_count, damage, frame_stats) = if scene_reused {
            // SPEC-02-R2.4:复用帧不刷新字形、不克隆场景。
            stamps[6] = (self.telemetry_clock)();
            self.scheduler.advance_to(FramePhase::GpuSubmitHeadless)?;
            let count = self
                .last_scene
                .as_ref()
                .map_or(0, |scene| scene.items.len() as u32);
            (count, 0u32, Vec::new(), None)
        } else {
            self.refresh_glyphs();
            let scene = self.record_scene(root)?;
            let prev_items = self
                .last_scene
                .as_ref()
                .map_or(&[][..], |prev| prev.items.as_slice());
            let changed = scene_changed(prev_items, &scene.items) as u32;
            let viewport_rect = Rect {
                x: 0.0,
                y: 0.0,
                width: self.viewport.width,
                height: self.viewport.height,
            };
            let damage = if resized {
                vec![viewport_rect]
            } else {
                damage_between(prev_items, &scene.items, viewport_rect)
            };
            let count = scene.items.len() as u32;

            stamps[6] = (self.telemetry_clock)();
            self.scheduler.advance_to(FramePhase::GpuSubmitHeadless)?;
            let stats = if self.frame == 0 || !self.has_valid_scene || resized {
                Some(self.backend.submit_frame(&scene)?)
            } else if changed > 0 {
                Some(self.backend.submit_frame_damaged(&scene, &damage)?)
            } else {
                None
            };
            self.last_scene = Some(Arc::new(scene));
            self.has_valid_scene = true;
            self.last_scene_root = Some(root);
            self.last_scene_viewport = self.viewport;
            self.scene.paint_dirty = false;
            (count, changed, damage, stats)
        };
        self.last_frame_stats = frame_stats;

        stamps[7] = (self.telemetry_clock)();
        // P7:语义同步与遥测(只读 GeometryIndex;不无条件 YAML 序列化)。
        self.scheduler
            .advance_to(FramePhase::SemanticSyncTelemetry)?;
        let mut intents_snapshot = BTreeMap::new();
        self.scene.action_intents.for_each(|node, &intent| {
            intents_snapshot.insert(node, intent);
        });
        self.ax.sync_action_intents(&intents_snapshot);
        {
            let geometry = &self.geometry;
            self.ax.sync_layout_rects(|node| {
                geometry.get(node).map(|entry| Rect {
                    x: entry.world_rect.x.round(),
                    y: entry.world_rect.y.round(),
                    width: entry.world_rect.width.round(),
                    height: entry.world_rect.height.round(),
                })
            })?;
        }

        let reactive_error_details = graph.drain_errors();
        let reactive_errors = reactive_error_details.len();
        self.last_reactive_errors = reactive_error_details.clone();
        stamps[8] = (self.telemetry_clock)();
        let mut phase_ns = [0u64; 8];
        for (slot, pair) in phase_ns.iter_mut().zip(stamps.windows(2)) {
            *slot = pair[1].saturating_sub(pair[0]);
        }
        self.telemetry.record_frame(phase_ns);
        let frame = self.frame;
        self.frame += 1;
        let report = TickReport {
            frame,
            layout_passes,
            compact_rendered: String::new(),
            compact_diff: None,
            scene_items,
            scene_changed: scene_changed_count,
            damage,
            blocked_actions: self.blocked_actions,
            reactive_errors,
            reactive_error_details,
            scene_reused,
        };
        self.last_report = Some(report.clone());
        Ok(report)
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
