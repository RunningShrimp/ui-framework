//! 帧循环总编本体(详设 §2/§3/§6):`FrameEngine::tick` 相位流水线。
//!
//! 相位推进依赖内核 [`FrameScheduler`] 守卫,布局迟滞依赖
//! [`forma_kernel::run_layout_passes`],本模块只做组装与判定,不复制守卫逻辑。

use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::time::Instant;

use forma_kernel::compact::{CompactSnapshot, render_compact_from, render_diff};
use forma_kernel::telemetry::PhaseHistogram;
use forma_kernel::{
    AccessibilityTree, ActionIntent, AdaptiveEnvironment, AxStates, BackendKind, ColorRole,
    DirtyFlags, EnvironmentSignal, EventBus, EventType, FormaError, FramePhase, FrameScheduler,
    FrameStats, InputSource, Key, LAYOUT_HYSTERESIS_DP, MAX_LAYOUT_PASSES, NodeArena, NodeId,
    PassOutcome, PixelBuffer, ReactiveGraph, RecordedSceneFrame, Rect, RenderBackend,
    ResolvedMaterial, ResolvedTokenSet, Role, SCRIM_ALPHA, SceneItem, SurfaceRole, VirtualClock,
    is_anchor, run_layout_passes,
};
use forma_layout::{
    LayoutCacheTable, LeafText, Overflow, Point, Size, StyleTable, run_layout_with_text,
};
use forma_text::TextEngine;

use crate::bridge::{TextBridgeAdapter, text_spans_at_scale, text_style_at_scale};
use crate::motion::{EnterFade, ScrollInertia};
use crate::render::NullBackend;

/// 文本编辑历史深度上限(文本 M8.3;超出丢弃最旧快照)。
pub const MAX_EDIT_HISTORY: usize = 32;

/// 一次文本编辑前的快照(文本 M8.3;undo 用)。
#[derive(Clone, Debug, Default)]
struct EditSnapshot {
    /// 编辑前全文。
    content: String,
    /// 编辑前光标位置(字节)。
    caret: usize,
    /// 编辑前选区(字节区间)。
    selection: Option<(usize, usize)>,
    /// 编辑前富文本 span(文本 M8.5:撤销/重做同时恢复样式区间)。
    spans: Vec<forma_layout::LeafSpan>,
}

/// 文本编辑类型(文本 M8.3b:同类连续编辑合并为一个撤销步)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditKind {
    /// 连续插入。
    Insert,
    /// 连续退格。
    Backspace,
}

/// 输入法组合态(文本 M8.4):预编辑文本内联进内容,提交时整体替换并只记一个撤销步。
#[derive(Clone, Debug)]
struct CompositionState {
    /// 组合开始前的快照(取消时还原;提交时作为唯一撤销步)。
    snapshot: EditSnapshot,
    /// 预编辑区间起点(字节)。
    start: usize,
    /// 预编辑区间终点(字节,不含)。
    end: usize,
}

/// 文本两遍测量最多额外重排轮数(§4.4:最终宽度下高度失配时收口一次)。
const MAX_TEXT_SETTLE_ROUNDS: u32 = 1;

/// M-8:单帧布局遍数复合硬上限 = 文本收口追加轮 × 单轮上限
/// (PHASE-8-FRAMELOOP-GUARDS-M1 §2.1;core-engine §4.1 登记口径)。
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
    /// 视口坐标(布局单位 px;指针类事件经 hit_test 定目标,其余落焦点/根)。
    pub at: Point<f32>,
    /// Wheel 垂直增量(px,其他事件忽略;ADR-007 滚动步进)。
    pub delta: f32,
    /// 键盘键位(KeyDown/KeyUp 有效;其余 `None`,§2.2-4 焦点遍历/激活)。
    pub key: Option<Key>,
    /// Shift 按住(Tab 反向遍历;其余事件忽略)。
    pub shift: bool,
}

/// 单帧执行报告(详设 §6)。
#[derive(Debug, Clone)]
pub struct TickReport {
    /// 引擎自增帧号(从 0 起)。
    pub frame: u64,
    /// P3 实际布局轮数(含首轮)。
    pub layout_passes: u32,
    /// P7 `@eN` 快照文本(§7.3)。
    pub compact_rendered: String,
    /// P7 增量 Diff 文本;首帧无前快照为 `None`(§7.3)。
    pub compact_diff: Option<String>,
    /// 本帧场景项数(R-M3 帧间增量重绘遥测)。
    pub scene_items: u32,
    /// 相对上一帧变化的场景项数(0 表示整帧无变化,后端提交被跳过)。
    pub scene_changed: u32,
    /// 本帧脏矩形(设备像素,R-M4):变化场景项的旧/新包围盒并集,
    /// 已合并重叠并按视口裁剪;空数组表示无需局部重绘。
    pub damage: Vec<Rect>,
    /// 本帧被 EI-07 拦截的默认键盘激活次数(破坏性意图节点上的 Enter/Space)。
    pub blocked_actions: u32,
    /// M-9a:帧末从响应式图汇流的诊断错误数(drain_errors 生产消费点)。
    pub reactive_errors: usize,
    /// M-10:本帧是否复用上一帧场景(P5 干净帧跳过全树录制;
    /// PHASE-8-INCREMENTAL-PAINT-M3 §2.3)。
    pub scene_reused: bool,
}

/// M-10 场景复用指纹(PHASE-8-INCREMENTAL-PAINT-M3 §2.3):场景输入状态
/// 摘要 + 解析令牌集。`ResolvedTokenSet` 字段私有无法哈希,经 `Copy+Eq`
/// 独立比对;其余输入走 [`FrameEngine::scene_input_digest`] 的状态式 FNV。
#[derive(PartialEq)]
struct SceneFingerprint {
    digest: u64,
    tokens: Option<ResolvedTokenSet>,
}

/// 布局输入指纹(R-M3):树修订、视口、叶子文本、样式表规模与字体倍率(AX-M17)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
struct LayoutInputs {
    tree_revision: u64,
    viewport_w: u32,
    viewport_h: u32,
    leaf_fingerprint: u64,
    styles_len: u32,
    /// 字体倍率位模式:倍率变化必须触发重排与重新塑形。
    text_scale_bits: u32,
}

/// 场景项差异计数(R-M3 增量重绘判定:索引对齐比较 + 长度差)。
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

/// 单条场景项的包围盒(设备像素,R-M4):矩形取自身;路径取控制点包络,
/// 再与条目裁剪矩形求交(裁剪区域外的像素不可能变化)。
fn scene_item_bounds(item: &SceneItem) -> Rect {
    let (bounds, clip) = match item {
        SceneItem::Rect { rect, clip, .. } => (*rect, *clip),
        SceneItem::Path { path, clip, .. } => (path_bounds(path), *clip),
    };
    match clip {
        Some(clip) => bounds.intersect(clip).unwrap_or(Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        }),
        None => bounds,
    }
}

/// 路径控制点包络(贝塞尔控制点参与,略保守但保证覆盖真实绘制区域)。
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

/// 包围盒并集。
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

/// 合并相交/相邻矩形,直到稳定(脏矩形数量小,平方级合并可接受)。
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

/// 脏矩形上限:超过则退化为整视口重绘(避免宿主端逐项开销失控)。
const MAX_DAMAGE_RECTS: usize = 32;

/// 计算两帧场景之间的脏矩形(R-M4):变化项取旧/新包围盒并集,
/// 增删项取存在一侧的包围盒;合并重叠后按视口裁剪。
fn damage_between(prev: &[SceneItem], next: &[SceneItem], viewport: Rect) -> Vec<Rect> {
    let common = prev.len().min(next.len());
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

/// 观测时钟:回纳秒(AX-M18 详设 §2.1;与仿真时钟 [`VirtualClock`] 无关)。
pub type TelemetryClock = fn() -> u64;

/// 默认观测时钟:进程内首次调用以来的墙钟纳秒。
fn wall_clock_ns() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_nanos() as u64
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

/// 按节点令牌解析事实(AX-M20)。
#[derive(Clone, Copy, Debug)]
pub struct NodeTokenInfo {
    /// 绑定的颜色角色;`None` = 字面色。
    pub color_role: Option<forma_kernel::ColorRole>,
    /// 当前生效色(RGBA,预乘 8bit)。
    pub color_rgba: [u8; 4],
}

/// 帧循环总编(详设 §2):聚合应用树与各子系统,`tick` 驱动 P1→P7 主链。
///
/// P0 输入派发留组合根(M1 事件经 [`FrameEngine::bus`] 直调,M2 接入 tick)。
pub struct FrameEngine {
    /// 保留树 SSOT(§4.3)。
    pub tree: NodeArena,
    /// 布局样式表(forma-layout,`NodeId → taffy::Style`)。
    pub styles: StyleTable,
    /// 布局缓存(taffy 适配,含 final_layout/hit_test)。
    pub cache: LayoutCacheTable,
    /// 文本测量引擎(forma-text)。
    pub text: TextEngine,
    /// 相位机(内核守卫,`begin_frame/advance_to/end_frame`)。
    pub scheduler: FrameScheduler,
    /// 事件总线(P0;M1 由组合根直调 dispatch)。
    pub bus: EventBus,
    /// 语义树(P2 校验/P7 消费源)。
    pub ax: AccessibilityTree,
    /// P4 渲染后端(M1 默认 [`NullBackend`])。
    pub backend: Box<dyn RenderBackend>,
    /// 视口尺寸(P3 布局约束,布局单位 px)。
    pub viewport: Size<f32>,
    /// 自适应环境快照(platform-dlp §4.1;AX-M17 详设 §2.2):帧内冻结于 P0,
    /// 宿主只在帧间经 [`Self::set_adaptive_environment`] 切换。
    adaptive_env: AdaptiveEnvironment,
    /// 引擎侧叶子文本载荷表(详设 §4)。
    pub leaf_texts: BTreeMap<NodeId, LeafText>,
    /// 文本选区(节点 → `[start, end)` 字节区间;文本 M4b 选中高亮)。
    pub selection: BTreeMap<NodeId, (usize, usize)>,
    /// 选区矩形缓存(节点 → 绝对坐标矩形;refresh_glyphs 预计算,P5 只读)。
    pub selection_rects: BTreeMap<NodeId, Vec<Rect>>,
    /// 选区高亮色(预乘 RGBA;默认 accent #3B82F6 @ alpha 120)。
    pub selection_color: [u8; 4],
    /// 节点动作意图表(EI-07):破坏性意图禁止默认 Enter/Space 提交。
    pub action_intents: BTreeMap<NodeId, ActionIntent>,
    /// 本帧被拦截的默认激活次数(随 tick 重置,出 TickReport)。
    pub blocked_actions: u32,
    /// 文本光标请求(文本 M4c):节点 → 字节索引。
    pub caret: BTreeMap<NodeId, usize>,
    /// 光标矩形缓存(节点 → 绝对坐标;refresh_glyphs 预计算,P5 只读)。
    pub caret_rects: BTreeMap<NodeId, Rect>,
    /// 光标颜色(预乘 RGBA,默认正文墨色)。
    pub caret_color: [u8; 4],
    /// 文本编辑锚点(Shift 扩展选区的起点;文本 M8.2)。
    pub text_edit_anchor: BTreeMap<NodeId, usize>,
    /// 文本编辑历史栈(节点 → 快照栈;文本 M8.3)。
    text_history: BTreeMap<NodeId, Vec<EditSnapshot>>,
    /// 文本重做栈(节点 → 快照栈;文本 M8.3b)。
    text_redo: BTreeMap<NodeId, Vec<EditSnapshot>>,
    /// 连续编辑合并锚点(节点 → (上次编辑类型, 编辑后光标);文本 M8.3b)。
    last_edit: BTreeMap<NodeId, (EditKind, usize)>,
    /// 输入法组合态(节点 → 组合快照/预编辑区间;文本 M8.4)。
    composition: BTreeMap<NodeId, CompositionState>,
    /// 确定性虚拟时钟(回放/合成输入时间轴,§2 L124)。
    pub clock: VirtualClock,
    /// 最近一次 tick 报告(遥测查询面,AX-M2)。
    pub last_report: Option<TickReport>,
    /// 最近一次 P6 后端提交返回的帧统计(M8b;GPU present 计时经诊断面透出)。
    pub last_frame_stats: Option<FrameStats>,
    /// 背景色表(节点 → 非预乘 RGBA8;P5 场景录制源,R-M1)。
    ///
    /// 这是字面色表:节点绑定了语义角色且引擎持有解析令牌集时,录制期改按
    /// 令牌取色,本表的值不动(解绑后的回退值,见 [`FrameEngine::node_color`])。
    pub colors: BTreeMap<NodeId, [u8; 4]>,
    /// 语义角色绑定表(节点 → 颜色角色;E-M8 详设 §2.3)。
    pub color_roles: BTreeMap<NodeId, ColorRole>,
    /// 显式表面声明(规范 §6.2 Surface 原语;E-M9)。
    pub surface_roles: BTreeMap<NodeId, SurfaceRole>,
    /// 组合根按当前环境解析出的表面材质,与 [`FrameEngine::bind_surface_role`]
    /// 成对出现(引擎不依赖设计层,只消费内核 [`ResolvedMaterial`])。
    pub surface_materials: BTreeMap<NodeId, ResolvedMaterial>,
    /// 当前解析令牌集(组合根与 `set_adaptive_env` 注入;`None` = 尚未注入,
    /// 此时一律按字面色与硬编码默认三色绘制)。
    resolved: Option<ResolvedTokenSet>,
    /// 文本节点字形轮廓缓存(节点 → 绝对坐标路径;P3 后刷新,P5 消费)。
    pub glyphs: BTreeMap<NodeId, Vec<forma_kernel::Path>>,
    /// 滚动偏移表(节点 → 垂直偏移 px;P5 绘制与命中平移,ADR-007)。
    pub scroll: BTreeMap<NodeId, f32>,
    /// 滚动惯性(节点 → 速度 px/s;`step_motion` 逐帧推进,platform-dlp §3.3)。
    scroll_inertia: BTreeMap<NodeId, ScrollInertia>,
    /// 入场过渡(节点 → 透明度/位移弹簧;子树继承,`step_motion` 逐帧推进)。
    fades: BTreeMap<NodeId, EnterFade>,
    /// 聚焦环颜色(设备 RGBA8;P5 对焦点交互节点绘制 2px 环,M6)。
    pub focus_ring_color: [u8; 4],
    /// 已渲染帧号。
    frame: u64,
    /// 上一帧 `@eN` 快照(增量 Diff 基准)。
    prev_snapshot: Option<forma_kernel::compact::CompactSnapshot>,
    /// R-M3:布局输入显式失效标记(结构与文本自动检测;样式值直写需调用方置位)。
    layout_dirty: bool,
    /// 上一帧布局输入指纹;`None` 表示尚未成功布局(首帧必排)。
    last_layout_inputs: Option<LayoutInputs>,
    /// 上一帧场景项(帧间增量重绘比较基准,R-M3)。
    prev_scene: Vec<SceneItem>,
    /// M-10:上一帧全量录制时的场景输入指纹;`None` 表示尚无可复用场景(首帧必录)。
    scene_inputs: Option<SceneFingerprint>,
    /// 跨帧相位耗时直方图(AX-M18;只写不读,不影响帧结果)。
    telemetry: PhaseHistogram,
    /// 观测时钟(AX-M18;默认墙钟,测试可注入)。
    telemetry_clock: TelemetryClock,
}

/// 点是否落在矩形内(半开区间,RustDoc 不导出)。
/// 前一个 UTF-8 字符边界(文本 M8.2;光标左移/退格用)。
/// 按一次「把 `[at, at + removed)` 替换为 `inserted` 字节」迁移富文本 span(文本 M8.5)。
///
/// 规则:完全位于替换点之前保持不动;完全位于替换区之后整体平移;与替换区相交时
/// 左缘夹到 `min(start, at)`、右缘保留替换区后的尾部长度,夹紧后为空则丢弃
/// (整段样式随被删文本一起消失)。
fn migrate_spans(
    spans: &[forma_layout::LeafSpan],
    at: usize,
    removed: usize,
    inserted: usize,
) -> Vec<forma_layout::LeafSpan> {
    let replace_end = at.saturating_add(removed);
    let delta = inserted as isize - removed as isize;
    let mut out = Vec::with_capacity(spans.len());
    for span in spans {
        let (start, end) = (span.start as usize, span.end as usize);
        if end <= at {
            out.push(*span);
            continue;
        }
        if start >= replace_end {
            let start = (start as isize + delta).max(0) as u32;
            let end = (end as isize + delta).max(0) as u32;
            if end > start {
                out.push(forma_layout::LeafSpan {
                    start,
                    end,
                    weight: span.weight,
                    size: span.size,
                });
            }
            continue;
        }
        let left = start.min(at);
        // 右缘:跨过替换区尾部的保留尾长(end + delta);只到替换区内部的取替换后游标。
        let right = if end >= replace_end {
            (end as isize + delta).max(0) as usize
        } else {
            at + inserted
        };
        if right > left {
            out.push(forma_layout::LeafSpan {
                start: left as u32,
                end: right as u32,
                weight: span.weight,
                size: span.size,
            });
        }
    }
    out
}

fn previous_char_boundary(text: &str, index: usize) -> usize {
    if index == 0 {
        return 0;
    }
    let mut i = index - 1;
    while i > 0 && !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// 后一个 UTF-8 字符边界(文本 M8.2;光标右移/删字用)。
fn next_char_boundary(text: &str, index: usize) -> usize {
    if index >= text.len() {
        return text.len();
    }
    let mut i = index + 1;
    while i < text.len() && !text.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// 按 0..=1 不透明度缩放 RGBA8 的 alpha 通道(场景过渡用)。
fn with_alpha(rgba: [u8; 4], alpha: f32) -> [u8; 4] {
    if alpha >= 1.0 {
        return rgba;
    }
    let a = (f32::from(rgba[3]) * alpha.clamp(0.0, 1.0)).round() as u8;
    [rgba[0], rgba[1], rgba[2], a]
}

/// 把不透明令牌色预乘到 0..=255 的目标不透明度(选区覆盖色:强调色 @120)。
fn with_alpha_bytes(rgba: [u8; 4], alpha: u8) -> [u8; 4] {
    let alpha = u32::from(alpha);
    [
        ((u32::from(rgba[0]) * alpha + 127) / 255) as u8,
        ((u32::from(rgba[1]) * alpha + 127) / 255) as u8,
        ((u32::from(rgba[2]) * alpha + 127) / 255) as u8,
        alpha as u8,
    ]
}

/// 沿矩形四边画等宽实线条(聚焦环 M6 与高对比描边 E-M8 共用)。
fn push_edge_bars(
    items: &mut Vec<SceneItem>,
    rect: Rect,
    thickness: f32,
    rgba: [u8; 4],
    alpha: f32,
    clip: Option<Rect>,
) {
    let Rect {
        x,
        y,
        width,
        height,
    } = rect;
    let bars = [
        Rect {
            x,
            y,
            width,
            height: thickness,
        },
        Rect {
            x,
            y: y + height - thickness,
            width,
            height: thickness,
        },
        Rect {
            x,
            y,
            width: thickness,
            height,
        },
        Rect {
            x: x + width - thickness,
            y,
            width: thickness,
            height,
        },
    ];
    for bar in bars {
        items.push(SceneItem::Rect {
            rect: bar,
            rgba: with_alpha(rgba, alpha),
            clip,
        });
    }
}

fn rect_contains(rect: Rect, point: Point<f32>) -> bool {
    point.x >= rect.x
        && point.y >= rect.y
        && point.x < rect.x + rect.width
        && point.y < rect.y + rect.height
}

impl FrameEngine {
    /// 构造:各子系统零值初始化,后端默认占位。
    pub fn new(viewport: Size<f32>) -> Self {
        Self {
            tree: NodeArena::new(),
            styles: StyleTable::new(),
            cache: LayoutCacheTable::new(),
            text: {
                let mut text = TextEngine::new();
                text.register_embedded_noto_sans();
                text
            },
            scheduler: FrameScheduler::new(),
            bus: EventBus::new(),
            ax: AccessibilityTree::default(),
            backend: Box::new(NullBackend::default()),
            viewport,
            adaptive_env: AdaptiveEnvironment::default(),
            leaf_texts: BTreeMap::new(),
            selection: BTreeMap::new(),
            selection_rects: BTreeMap::new(),
            selection_color: [28, 61, 116, 120],
            action_intents: BTreeMap::new(),
            blocked_actions: 0,
            caret: BTreeMap::new(),
            caret_rects: BTreeMap::new(),
            caret_color: [24, 24, 27, 255],
            text_edit_anchor: BTreeMap::new(),
            text_history: BTreeMap::new(),
            text_redo: BTreeMap::new(),
            last_edit: BTreeMap::new(),
            composition: BTreeMap::new(),
            clock: VirtualClock::new(0),
            last_report: None,
            last_frame_stats: None,
            colors: BTreeMap::new(),
            color_roles: BTreeMap::new(),
            surface_roles: BTreeMap::new(),
            surface_materials: BTreeMap::new(),
            resolved: None,
            glyphs: BTreeMap::new(),
            scroll: BTreeMap::new(),
            scroll_inertia: BTreeMap::new(),
            fades: BTreeMap::new(),
            focus_ring_color: [24, 24, 27, 255],
            frame: 0,
            prev_snapshot: None,
            layout_dirty: true,
            last_layout_inputs: None,
            prev_scene: Vec::new(),
            scene_inputs: None,
            telemetry: PhaseHistogram::default(),
            telemetry_clock: wall_clock_ns,
        }
    }

    /// 显式标记布局输入失效(R-M3):直接改写 `styles` 表值的调用方须调用本方法,
    /// 否则干净帧会跳过 P3 重排(结构/文本变化由指纹自动检测)。
    pub fn invalidate_layout(&mut self) {
        self.layout_dirty = true;
    }

    /// 当前自适应环境的 owned 副本(红线 4:公共 API 不返回借用)。
    #[must_use]
    pub fn adaptive_environment(&self) -> AdaptiveEnvironment {
        self.adaptive_env.clone()
    }

    /// 注入解析后的令牌集(E-M8 详设 §2.3;core-engine §5.2 `resolve_tokens` 的消费侧)。
    ///
    /// 已绑定角色的节点此后在录制期按新令牌取色,字面色不动;引擎级三色
    /// (焦点环、光标、选区)同步跟随。不改几何:下一帧只重录场景,不重排布局。
    /// 应在帧间调用(环境在帧内冻结于 P0)。
    pub fn set_resolved_tokens(&mut self, tokens: ResolvedTokenSet) {
        self.focus_ring_color = tokens.get(ColorRole::FocusRing);
        self.caret_color = tokens.get(ColorRole::Text);
        self.selection_color = with_alpha_bytes(tokens.get(ColorRole::Accent), 120);
        self.resolved = Some(tokens);
    }

    /// 当前解析令牌集(红线 4:公共 API 不返回借用);尚未注入时为 `None`。
    #[must_use]
    pub fn resolved_tokens(&self) -> Option<ResolvedTokenSet> {
        self.resolved
    }

    /// 绑定节点的颜色角色;`None` 解绑(此后回到字面色)。
    pub fn bind_color_role(&mut self, node: NodeId, role: Option<ColorRole>) {
        match role {
            Some(role) => {
                self.color_roles.insert(node, role);
            }
            None => {
                self.color_roles.remove(&node);
            }
        }
    }

    /// 节点绑定的颜色角色(未绑定为 `None`)。
    #[must_use]
    pub fn color_role(&self, node: NodeId) -> Option<ColorRole> {
        self.color_roles.get(&node).copied()
    }

    /// 绑定节点的表面角色(规范 §6.2 Surface 原语;E-M9);`None` 解绑。
    /// 与 [`Self::bind_surface_material`] 成对使用:组合根按当前环境解析材质。
    pub fn bind_surface_role(&mut self, node: NodeId, role: Option<SurfaceRole>) {
        match role {
            Some(role) => {
                self.surface_roles.insert(node, role);
            }
            None => {
                self.surface_roles.remove(&node);
            }
        }
    }

    /// 节点绑定的表面角色(未绑定为 `None`)。
    #[must_use]
    pub fn surface_role(&self, node: NodeId) -> Option<SurfaceRole> {
        self.surface_roles.get(&node).copied()
    }

    /// 绑定节点按环境解析出的表面材质(E-M9);`None` 解绑,底色回到色角色。
    pub fn bind_surface_material(&mut self, node: NodeId, material: Option<ResolvedMaterial>) {
        match material {
            Some(material) => {
                self.surface_materials.insert(node, material);
            }
            None => {
                self.surface_materials.remove(&node);
            }
        }
    }

    /// 表面材质的填充透明度(规范 §6.2 跨平台降级总表 + §6.1 EI-02):
    /// Chrome/Transient 随玻璃透明度滑块(E-M9),Scrim 固定 [`SCRIM_ALPHA`],
    /// 实色语义(Canvas/Elevated)不透明。
    #[must_use]
    pub fn surface_fill_alpha(&self, node: NodeId) -> f32 {
        match self.surface_roles.get(&node) {
            Some(SurfaceRole::Scrim) => SCRIM_ALPHA,
            Some(SurfaceRole::Chrome | SurfaceRole::Transient) => {
                // glass_opacity == 0 即 ultraclear(用户关透明,材质阶梯落
                // Solid):填充不再衰减,保持不透明(§6.2 降级总表)。
                let glass = self.adaptive_environment().glass_opacity;
                if glass <= 0.0 { 1.0 } else { glass }
            }
            _ => 1.0,
        }
    }

    /// 节点当前生效的颜色:已绑角色且持有令牌集 → 令牌色;否则 → `colors` 里的字面色。
    #[must_use]
    pub fn node_color(&self, node: NodeId) -> Option<[u8; 4]> {
        if let (Some(tokens), Some(role)) = (self.resolved, self.color_roles.get(&node)) {
            return Some(tokens.get(*role));
        }
        self.colors.get(&node).copied()
    }

    /// 节点级令牌解析事实(AX-M20):绑定的 `ColorRole` 与当前生效色。
    ///
    /// `color_role` 为 `None` 表示节点用字面色而非 DLP 令牌;`color_rgba`
    /// 沿用 [`Self::node_color`] 口径(角色+令牌集 → 令牌色,否则字面色)。
    #[must_use]
    pub fn node_token_info(&self, node: NodeId) -> Option<NodeTokenInfo> {
        let color_rgba = self.node_color(node)?;
        Some(NodeTokenInfo {
            color_role: self.color_roles.get(&node).copied(),
            color_rgba,
        })
    }

    /// 焦点环的背景取色(EI-04 口径):节点自身有颜色取自身,否则取最近的有色祖先。
    ///
    /// 环画在节点自己的边缘上,所以有底色的节点以自身底色为准;
    /// 透明容器上的环落在祖先的底色上。规范出处:ai-native §5.2 EI-04。
    #[must_use]
    pub fn focus_backdrop(&self, node: NodeId) -> Option<[u8; 4]> {
        if let Some(own) = self.node_color(node) {
            return Some(own);
        }
        let mut current = self.tree.parent(node).ok().flatten();
        while let Some(parent) = current {
            if let Some(color) = self.node_color(parent) {
                return Some(color);
            }
            current = self.tree.parent(parent).ok().flatten();
        }
        None
    }

    /// 当前帧该节点实际使用的焦点环颜色。
    ///
    /// 有解析令牌集时按 EI-04 取色(`focus_ring` 令牌与 [`Self::focus_backdrop`]
    /// 对比度不足则回退);没有令牌集时即 [`Self::focus_ring_color`]。
    #[must_use]
    pub fn focus_ring_color_for(&self, node: NodeId) -> [u8; 4] {
        match self.resolved {
            Some(tokens) => tokens.focus_ring_color_for(self.focus_backdrop(node)),
            None => self.focus_ring_color,
        }
    }

    /// 墨色:节点色 → 令牌集正文色 → 黑(注入令牌集之前的既有行为)。
    fn ink_color(&self, node: NodeId) -> [u8; 4] {
        self.node_color(node)
            .or_else(|| self.resolved.map(|tokens| tokens.get(ColorRole::Text)))
            .unwrap_or([0, 0, 0, 255])
    }

    /// 切换自适应环境(platform-dlp §4.1 四轴;AX-M17 详设 §2.2)。
    ///
    /// 倍率进入布局指纹:下一帧重排并重新塑形,字形、选区、光标同步放大。
    /// 应在帧间调用:环境在帧内冻结于 P0。校验先于写入——入参非法时引擎保持原状。
    /// 切到「减少动效」时在途的入场过渡与滚动惯性立即清空(EI-05:空间位移归零),
    /// 否则已登记的动效会在新环境下继续位移。
    ///
    /// # Errors
    ///
    /// 环境越界(见 [`AdaptiveEnvironment::validate`])时返回
    /// [`FormaError::InvalidOperation`],引擎保持原状。
    pub fn set_adaptive_environment(&mut self, env: AdaptiveEnvironment) -> Result<(), FormaError> {
        env.validate()?;
        if env.reduced_motion {
            self.fades.clear();
            self.scroll_inertia.clear();
        }
        self.adaptive_env = env;
        Ok(())
    }

    /// 应用单条环境信号(E-M12i;规范 platform-design-languages §6.1 的平台→运行时方向)。
    ///
    /// 与 [`Self::set_adaptive_environment`] 同口径:校验先于写入、越界保持原状;
    /// 信号把「减少动效」从关切到开时同样立即清空在途入场过渡与滚动惯性(EI-05)。
    /// 文本缩放进入布局指纹,下一帧自然重排,无需额外失效。
    ///
    /// # Errors
    ///
    /// 信号携带越界值(见 [`AdaptiveEnvironment::validate`])时返回
    /// [`FormaError::InvalidOperation`],环境保持原状。
    pub fn apply_environment_signal(
        &mut self,
        signal: EnvironmentSignal,
    ) -> Result<(), FormaError> {
        let mut env = self.adaptive_env.clone();
        signal.apply_to(&mut env)?;
        if env.reduced_motion {
            self.fades.clear();
            self.scroll_inertia.clear();
        }
        self.adaptive_env = env;
        Ok(())
    }

    /// 改写视口(P3 布局约束;AX-M17 详设 §2.2)。
    ///
    /// 视口本来就在布局指纹里,写入即触发下一帧重排;有限且 > 0 才接受。
    ///
    /// # Errors
    ///
    /// 宽或高非有限、非正时返回 [`FormaError::InvalidOperation`],视口不变。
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
        self.viewport = viewport;
        Ok(())
    }

    /// 布局输入指纹(R-M3):指纹不变且非显式失效时,帧间跳过 P3 重排。
    fn layout_inputs(&self) -> LayoutInputs {
        let mut fp: u64 = 0xcbf2_9ce4_8422_2325;
        for (node, leaf) in &self.leaf_texts {
            let mut mix = |v: u64| {
                fp ^= v;
                fp = fp.wrapping_mul(0x0000_0100_0000_01B3);
            };
            mix(u64::from(node.index));
            mix(u64::from(node.generation));
            mix(leaf.content.len() as u64);
            for b in leaf.content.as_bytes() {
                mix(u64::from(*b));
            }
            mix(u64::from(leaf.weight));
            mix(u64::from(leaf.font_size.to_bits()));
            for span in &leaf.spans {
                mix(u64::from(span.start));
                mix(u64::from(span.end));
                mix(u64::from(span.weight));
                mix(u64::from(span.size.to_bits()));
            }
            mix(u64::from(leaf.multiline));
            // 行高参与指纹(E-M7 §2.3):只改行高也必须触发重排。
            mix(u64::from(leaf.line_height_px.map_or(0, f32::to_bits)));
        }
        LayoutInputs {
            tree_revision: self.tree.revision(),
            viewport_w: self.viewport.width.to_bits(),
            viewport_h: self.viewport.height.to_bits(),
            leaf_fingerprint: fp,
            styles_len: self.styles.len() as u32,
            text_scale_bits: self.adaptive_env.text_scale.to_bits(),
        }
    }

    /// P0 指针命中(ADR-007):考虑祖先裁剪与滚动偏移,返回命中的最深节点。
    pub fn hit_test_scrolled(
        &self,
        root: NodeId,
        point: Point<f32>,
    ) -> Result<Option<NodeId>, FormaError> {
        let pushes = self.slop_push_offsets(root)?;
        self.hit_test_node(root, point, 0.0, 0.0, None, &pushes)
    }

    fn hit_test_node(
        &self,
        node: NodeId,
        point: Point<f32>,
        origin_x: f32,
        origin_y: f32,
        clip: Option<Rect>,
        pushes: &BTreeMap<NodeId, [f32; 2]>,
    ) -> Result<Option<NodeId>, FormaError> {
        let (x, y, width, height) = match self.cache.final_layout(node) {
            Some(l) => (
                origin_x + l.location.x,
                origin_y + l.location.y,
                l.size.width,
                l.size.height,
            ),
            None => (origin_x, origin_y, 0.0, 0.0),
        };
        let rect = Rect {
            x,
            y,
            width,
            height,
        };
        if let Some(c) = clip
            && !rect_contains(c, point)
        {
            return Ok(None);
        }
        let scroll = self.scroll.get(&node).copied().unwrap_or(0.0);
        let child_clip = if self
            .styles
            .get(&node)
            .is_some_and(|s| s.overflow.y != Overflow::Visible)
        {
            Some(clip.map_or(rect, |c| {
                c.intersect(rect).unwrap_or(Rect {
                    x,
                    y,
                    width: 0.0,
                    height: 0.0,
                })
            }))
        } else {
            clip
        };
        for child in self.tree.children(node)? {
            if let Some(hit) =
                self.hit_test_node(child, point, x, y - scroll, child_clip, pushes)?
            {
                return Ok(Some(hit));
            }
        }
        if rect_contains(rect, point) || self.slop_contains(node, &rect, point, pushes) {
            Ok(Some(node))
        } else {
            Ok(None)
        }
    }

    /// 交互节点的 HitSlop 命中判定(core-engine §4.1 P4 + EI-01)。
    ///
    /// 交互节点视觉盒小于当前指针模态的物理下限时,以中心对齐的不可见热区
    /// 扩展参与命中;非交互节点或已达标节点恒 `false`。clip 已在上游用视觉
    /// 盒拦截,热区不越出裁剪盒。
    fn slop_contains(
        &self,
        node: NodeId,
        rect: &Rect,
        point: Point<f32>,
        pushes: &BTreeMap<NodeId, [f32; 2]>,
    ) -> bool {
        if !self.ax.role(node).is_ok_and(|role| role.is_interactive()) {
            return false;
        }
        let min = self.adaptive_env.primary_pointer.min_hit_px();
        let dx = ((min - rect.width) / 2.0).max(0.0);
        let dy = ((min - rect.height) / 2.0).max(0.0);
        let mut slop = Rect {
            x: rect.x - dx,
            y: rect.y - dy,
            width: rect.width + 2.0 * dx,
            height: rect.height + 2.0 * dy,
        };
        // 推挤偏移在兄弟组内按同原点矩形求解,方向与量在滚动平移下不变。
        let [px, py] = pushes.get(&node).copied().unwrap_or([0.0, 0.0]);
        slop.x += px;
        slop.y += py;
        rect_contains(slop, point)
    }

    /// 交互节点的 HitSlop 热区矩形(EI-01;根相对坐标,查询期派生)。
    ///
    /// 视觉盒中心对齐扩展到当前指针模态最小目标;非交互或未布局为 `None`。
    /// 纯几何查询,不参与布局与渲染。
    #[must_use]
    pub fn slop_rect(&self, node: NodeId) -> Option<Rect> {
        let layout = self.cache.final_layout(node)?;
        let min = self.adaptive_env.primary_pointer.min_hit_px();
        let dx = ((min - layout.size.width) / 2.0).max(0.0);
        let dy = ((min - layout.size.height) / 2.0).max(0.0);
        self.ax.role(node).ok().filter(|r| r.is_interactive())?;
        Some(Rect {
            x: layout.location.x - dx,
            y: layout.location.y - dy,
            width: layout.size.width + 2.0 * dx,
            height: layout.size.height + 2.0 * dy,
        })
    }

    /// 同父兄弟间 HitSlop 热区重叠对(EI-01 Layout Lint 输入)。
    ///
    /// 只在同父兄弟内两两判定(跨父重叠由祖先布局裁决,不在此告警);结果
    /// 按节点 id 升序去重。与 `audit_ergonomics` 的间距违例互补:间距告警
    /// 看视觉盒,这里看扩展后的热区。
    pub fn hit_slop_overlaps(&self, root: NodeId) -> Result<Vec<[NodeId; 2]>, FormaError> {
        let mut pairs = Vec::new();
        self.collect_slop_overlaps(root, &mut pairs)?;
        pairs.sort();
        pairs.dedup();
        Ok(pairs)
    }

    fn collect_slop_overlaps(
        &self,
        node: NodeId,
        pairs: &mut Vec<[NodeId; 2]>,
    ) -> Result<(), FormaError> {
        let mut rects: Vec<(NodeId, Rect)> = Vec::new();
        for child in self.tree.children(node)? {
            if let Some(rect) = self.slop_rect(child) {
                rects.push((child, rect));
            }
            self.collect_slop_overlaps(child, pairs)?;
        }
        for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                let (a, ra) = rects[i];
                let (b, rb) = rects[j];
                let overlaps = ra.x < rb.x + rb.width
                    && rb.x < ra.x + ra.width
                    && ra.y < rb.y + rb.height
                    && rb.y < ra.y + ra.height;
                if overlaps {
                    pairs.push([a.min(b), a.max(b)]);
                }
            }
        }
        Ok(())
    }

    /// 同父兄弟热区碰撞的查询期推挤偏移(EI-01「碰撞则自动补足间距」)。
    ///
    /// 每对重叠热区沿重叠量较小的轴各推开一半:该轴坐标较小(左/上)者负向、
    /// 较大者正向,同节点多对偏移累加。只派生命中几何,不改布局与渲染;布局
    /// 违例仍由 `hit_slop_overlaps` 与 `audit_ergonomics` 告警。单遍两两处理,
    /// 不迭代到不动点(多对重叠近似可接受)。
    pub fn slop_push_offsets(
        &self,
        root: NodeId,
    ) -> Result<BTreeMap<NodeId, [f32; 2]>, FormaError> {
        let mut pushes = BTreeMap::new();
        self.collect_slop_pushes(root, &mut pushes)?;
        Ok(pushes)
    }

    fn collect_slop_pushes(
        &self,
        node: NodeId,
        pushes: &mut BTreeMap<NodeId, [f32; 2]>,
    ) -> Result<(), FormaError> {
        let mut rects: Vec<(NodeId, Rect)> = Vec::new();
        for child in self.tree.children(node)? {
            if let Some(rect) = self.slop_rect(child) {
                rects.push((child, rect));
            }
            self.collect_slop_pushes(child, pushes)?;
        }
        for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                let (a, ra) = rects[i];
                let (b, rb) = rects[j];
                let ox = (ra.x + ra.width).min(rb.x + rb.width) - ra.x.max(rb.x);
                let oy = (ra.y + ra.height).min(rb.y + rb.height) - ra.y.max(rb.y);
                if ox <= 0.0 || oy <= 0.0 {
                    continue;
                }
                let (axis, overlap) = if ox <= oy { (0usize, ox) } else { (1usize, oy) };
                let (left, right) = if axis == 0 {
                    if ra.x <= rb.x { (a, b) } else { (b, a) }
                } else if ra.y <= rb.y {
                    (a, b)
                } else {
                    (b, a)
                };
                let half = overlap / 2.0;
                pushes.entry(left).or_insert([0.0, 0.0])[axis] -= half;
                pushes.entry(right).or_insert([0.0, 0.0])[axis] += half;
            }
        }
        Ok(())
    }

    /// 含推挤偏移的热区矩形(EI-01;`root` 用于解算全树推挤表)。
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

    /// Wheel 滚动(ADR-007):命中节点的最近可滚动祖先累加偏移并钳制。
    ///
    /// 返回本次是否实际改变了偏移(已在边界或无可滚动祖先时为 `false`)。
    pub fn scroll_wheel(
        &mut self,
        root: NodeId,
        at: Point<f32>,
        delta_y: f32,
    ) -> Result<bool, FormaError> {
        if !delta_y.is_finite() || delta_y == 0.0 {
            return Ok(false);
        }
        let Some(mut node) = self.hit_test_scrolled(root, at)? else {
            return Ok(false);
        };
        loop {
            if self
                .styles
                .get(&node)
                .is_some_and(|s| s.overflow.y != Overflow::Visible)
            {
                let max = self.max_scroll(node);
                let current = self.scroll.get(&node).copied().unwrap_or(0.0);
                let next = (current + delta_y).clamp(0.0, max);
                if (next - current).abs() < f32::EPSILON {
                    return Ok(false);
                }
                self.scroll.insert(node, next);
                return Ok(true);
            }
            match self.tree.parent(node)? {
                Some(parent) => node = parent,
                None => return Ok(false),
            }
        }
    }

    /// 以 `velocity`(px/s,正向增大滚动偏移)开始滚动惯性;0 等价于取消。
    ///
    /// 动效运行时(platform-dlp §3.3):宿主在滚轮事件后调用,随后每帧在
    /// [`Self::tick`] 前调 [`Self::step_motion`]。不新增帧相位。
    ///
    /// EI-05:环境开启「减少动效」时不登记惯性(空间位移归零);此时的调用一律
    /// 视为取消——已登记的惯性(切换环境前的残留)立即移除。
    pub fn begin_scroll_fling(&mut self, node: NodeId, velocity: f32) {
        if self.tree.children(node).is_err() || !velocity.is_finite() {
            return;
        }
        if self.adaptive_env.reduced_motion {
            self.scroll_inertia.remove(&node);
            return;
        }
        let mut inertia = ScrollInertia::default();
        if velocity.abs() > 0.0 {
            inertia.start(velocity);
        } else {
            inertia.stop();
        }
        self.scroll_inertia.insert(node, inertia);
    }

    /// 是否有未静止的动效(入场过渡或滚动惯性)。
    ///
    /// `forma/advance_clock` 的 `until="springs_settled"` 据此停步;
    /// 两张表都由 [`Self::step_motion`] 在静止后清理(platform-dlp §3.3)。
    #[must_use]
    pub fn motion_active(&self) -> bool {
        !self.fades.is_empty() || !self.scroll_inertia.is_empty()
    }

    /// 推进所有滚动惯性 `dt_seconds`,返回本帧发生位移的节点数。
    ///
    /// 位移经 [`Self::max_scroll`] 钳制并在边界停止;惯性耗尽后自动清理。
    /// 应在 `tick` 之前调用,保证同帧刷新字形/场景读到新偏移。
    pub fn step_motion(&mut self, dt_seconds: f32) -> usize {
        let mut moved = 0_usize;
        let nodes: Vec<NodeId> = self.scroll_inertia.keys().copied().collect();
        for node in nodes {
            let max = self.max_scroll(node);
            let offset = self.scroll.get(&node).copied().unwrap_or(0.0);
            let Some(inertia) = self.scroll_inertia.get_mut(&node) else {
                continue;
            };
            let delta = inertia.step(dt_seconds, offset, max);
            if delta != 0.0 {
                self.scroll.insert(node, (offset + delta).clamp(0.0, max));
                moved += 1;
            }
        }
        self.scroll_inertia.retain(|_, inertia| inertia.is_active());
        // 入场过渡:淡入 + 上移,静止后清理(子树继承由 collect_scene 处理)。
        let fading: Vec<NodeId> = self.fades.keys().copied().collect();
        for node in fading {
            let Some(fade) = self.fades.get_mut(&node) else {
                continue;
            };
            fade.step(dt_seconds);
            if fade.is_settled() {
                self.fades.remove(&node);
            }
            moved += 1;
        }
        moved
    }

    /// 启动子树入场过渡(platform-dlp §3.3 spatial 档:8px 上移 + 淡入)。
    ///
    /// 每帧在 [`Self::tick`] 前调 [`Self::step_motion`] 推进;子树继承透明度与位移,
    /// 静止后自动清理。已存在的过渡会被替换(可中断)。
    ///
    /// EI-05:环境开启「减少动效」时整体不登记(空间位移归零),而不是登记后
    /// 不推进——登记会让 [`Self::motion_active`] 恒真。
    pub fn begin_enter_transition(&mut self, node: NodeId) {
        if self.adaptive_env.reduced_motion || self.tree.children(node).is_err() {
            return;
        }
        self.fades.insert(node, EnterFade::default());
    }

    /// 可滚动内容高度(直接子项包围盒底边)与容器高之差,非负。
    fn max_scroll(&self, node: NodeId) -> f32 {
        let Some(container) = self.cache.final_layout(node) else {
            return 0.0;
        };
        let mut bottom = 0.0f32;
        if let Ok(children) = self.tree.children(node) {
            for child in children {
                if let Some(l) = self.cache.final_layout(child) {
                    bottom = bottom.max(l.location.y + l.size.height);
                }
            }
        }
        (bottom - container.size.height).max(0.0)
    }

    /// 设置节点的滚动偏移(垂直 px,ADR-007;节点须存在)。
    ///
    /// 偏移只平移该节点子树的绘制与命中;负值钳制为 0。
    pub fn set_scroll_offset(&mut self, node: NodeId, offset: f32) -> Result<(), FormaError> {
        if self.tree.children(node).is_err() {
            return Err(FormaError::InvalidOperation {
                reason: "scroll target node does not exist".into(),
            });
        }
        let clamped = if offset.is_finite() {
            offset.max(0.0)
        } else {
            0.0
        };
        self.scroll.insert(node, clamped);
        Ok(())
    }

    /// 注册/更新叶子文本载荷(详设 §4)。
    pub fn set_leaf_text(
        &mut self,
        node: NodeId,
        text: impl Into<String>,
        font_size: f32,
        weight: u16,
        line_height_px: Option<f32>,
    ) {
        self.leaf_texts.insert(
            node,
            LeafText {
                content: text.into(),
                spans: Vec::new(),
                font_size,
                weight,
                line_height_px,
                multiline: false,
            },
        );
    }

    /// 设置叶子是否多行编辑(文本 M8.4:P0 Enter 插入硬换行而非激活)。
    pub fn set_leaf_multiline(&mut self, node: NodeId, multiline: bool) {
        if let Some(leaf) = self.leaf_texts.get_mut(&node) {
            leaf.multiline = multiline;
        }
    }

    /// 设置富文本叶子(文本 M4):span 按字节偏移覆盖字重/字号。
    ///
    /// `spans` 为空等价于 [`FrameEngine::set_leaf_text`] 的基础样式路径。
    /// `line_height_px` 是声明行高(E-M7 §2.6):与 [`FrameEngine::set_leaf_text`]
    /// 同义,`None` 表示沿用字体度量;它是声明值,引擎不夹取。
    pub fn set_leaf_rich_text(
        &mut self,
        node: NodeId,
        text: impl Into<String>,
        font_size: f32,
        weight: u16,
        line_height_px: Option<f32>,
        spans: Vec<forma_layout::LeafSpan>,
    ) {
        self.leaf_texts.insert(
            node,
            LeafText {
                content: text.into(),
                font_size,
                weight,
                line_height_px,
                spans,
                multiline: false,
            },
        );
    }

    /// §4.4 两遍测量判定:按每个文本叶子的**最终布局宽度**复测,折行高度
    /// 与布局高度相差超过迟滞阈值即返回 `true`(触发清缓存重排一次)。
    ///
    /// 跳过:非文本叶子、无最终布局、内容宽 ≤0、样式写死高度(Height::Length)。
    fn needs_text_resettle(&mut self) -> bool {
        let ids: Vec<NodeId> = self.leaf_texts.keys().copied().collect();
        for node in ids {
            let Some(leaf) = self.leaf_texts.get(&node) else {
                continue;
            };
            let Some(layout) = self.cache.final_layout(node) else {
                continue;
            };
            if self
                .styles
                .get(&node)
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
            let spec = text_style_at_scale(leaf, self.adaptive_env.text_scale);
            let measured = self.text.measure(&leaf.content, &spec, Some(available));
            if (measured.height - layout.size.height).abs() > LAYOUT_HYSTERESIS_DP {
                return true;
            }
        }
        false
    }

    /// P3 之后刷新文本节点字形轮廓(P5 场景消费)。
    ///
    /// 原点 = 节点绝对原点 + 边框 + 内边距;可用宽度取内容区宽度
    /// (size 减左右边框/内边距);字形按叶子样式展开为绝对坐标路径,
    /// 非文本节点与空轮廓不产生条目。
    fn refresh_glyphs(&mut self, root: NodeId) {
        self.glyphs.clear();
        let text_scale = self.adaptive_env.text_scale;
        self.selection_rects.clear();
        self.caret_rects.clear();
        let mut stack: Vec<(NodeId, f32, f32)> = vec![(root, 0.0, 0.0)];
        let mut collected: Vec<(NodeId, Vec<forma_kernel::Path>)> = Vec::new();
        while let Some((node, origin_x, origin_y)) = stack.pop() {
            let layout = self.cache.final_layout(node);
            let (x, y) = match &layout {
                Some(l) => (origin_x + l.location.x, origin_y + l.location.y),
                None => (origin_x, origin_y),
            };
            let dy = self
                .fades
                .get(&node)
                .map(EnterFade::offset_y)
                .unwrap_or(0.0);
            let y = y + dy;
            if let Some(leaf) = self.leaf_texts.get(&node)
                && let Some(l) = &layout
            {
                let inset_x = l.border.left + l.padding.left;
                let inset_y = l.border.top + l.padding.top;
                let available = (l.size.width
                    - l.border.left
                    - l.border.right
                    - l.padding.left
                    - l.padding.right)
                    .max(0.0);
                // 字形、选区、光标共用同一份样式与 span(E-M7 §2.4),行距必然一致;
                // 三者带同一环境倍率(AX-M17 §2.3)。
                let spec = text_style_at_scale(leaf, text_scale);
                let span_specs = text_spans_at_scale(leaf, text_scale);
                let paths = if leaf.spans.is_empty() {
                    self.text.outline(
                        &leaf.content,
                        &spec,
                        Some(available),
                        (x + inset_x, y + inset_y),
                    )
                } else {
                    let spans = span_specs.clone();
                    self.text.outline_rich(
                        &leaf.content,
                        &spec,
                        &spans,
                        Some(available),
                        (x + inset_x, y + inset_y),
                    )
                };
                if !paths.is_empty() {
                    collected.push((node, paths));
                }
                // 选区矩形(文本 M4b):与字形同源布局,绝对坐标平移后存档。
                if let Some(&(sel_start, sel_end)) = self.selection.get(&node) {
                    let rects = self.text.selection_rects(
                        &leaf.content,
                        &spec,
                        &span_specs,
                        Some(available),
                        sel_start,
                        sel_end,
                    );
                    if !rects.is_empty() {
                        let placed: Vec<Rect> = rects
                            .into_iter()
                            .map(|r| Rect {
                                x: x + inset_x + r.x,
                                y: y + inset_y + r.y,
                                width: r.width,
                                height: r.height,
                            })
                            .collect();
                        self.selection_rects.insert(node, placed);
                    }
                }
                // 光标矩形(文本 M4c):与字形/选区同源布局,绝对坐标平移后存档。
                if let Some(&index) = self.caret.get(&node)
                    && let Some(r) = self.text.caret_rect(
                        &leaf.content,
                        &spec,
                        &span_specs,
                        Some(available),
                        index,
                    )
                {
                    self.caret_rects.insert(
                        node,
                        Rect {
                            x: x + inset_x + r.x,
                            y: y + inset_y + r.y,
                            width: r.width,
                            height: r.height,
                        },
                    );
                }
            }
            // 滚动偏移只平移子树(与 collect_scene/hit_test 同规则,ADR-007):
            // 字形路径按绝对坐标烘焙,必须在此扣减,否则滚动时文字不动。
            let scroll_offset = self.scroll.get(&node).copied().unwrap_or(0.0);
            if let Ok(children) = self.tree.children(node) {
                for child in children {
                    stack.push((child, x, y - scroll_offset));
                }
            }
        }
        for (node, paths) in collected {
            self.glyphs.insert(node, paths);
        }
    }

    /// 设置节点文本选区(字节闭开区间;文本 M4b)。越界区间由文本层钳制。
    pub fn set_text_selection(&mut self, node: NodeId, start: usize, end: usize) {
        self.selection.insert(node, (start, end));
    }

    /// 清除节点文本选区。
    pub fn clear_text_selection(&mut self, node: NodeId) {
        self.selection.remove(&node);
    }

    /// 设置节点文本光标(字节索引;文本 M4c)。越界由文本层钳制;
    /// 同时把编辑锚点重置到同一位置(文本 M8.2)。
    pub fn set_text_caret(&mut self, node: NodeId, byte_index: usize) {
        self.caret.insert(node, byte_index);
        self.text_edit_anchor.insert(node, byte_index);
        // 光标外部移动打断连续编辑合并(文本 M8.3b)。
        self.last_edit.remove(&node);
    }

    /// 清除节点文本光标。
    pub fn clear_text_caret(&mut self, node: NodeId) {
        self.caret.remove(&node);
    }

    /// 处理文本编辑按键(文本 M8.2):方向键左右移动一个字符、Home/End 到行首尾;
    /// `shift` 时从锚点扩展选区。返回是否消费该键。
    pub fn apply_text_key(&mut self, node: NodeId, key: Key, shift: bool) -> bool {
        let Some(leaf) = self.leaf_texts.get(&node) else {
            return false;
        };
        let text = &leaf.content;
        let len = text.len();
        let current = self.caret.get(&node).copied().unwrap_or(0).min(len);
        let next = match key {
            Key::ArrowLeft => previous_char_boundary(text, current),
            Key::ArrowRight => next_char_boundary(text, current),
            Key::Home => 0,
            Key::End => len,
            _ => return false,
        };
        if shift {
            let anchor = self
                .text_edit_anchor
                .get(&node)
                .copied()
                .unwrap_or(current)
                .min(len);
            self.text_edit_anchor.insert(node, anchor);
            self.caret.insert(node, next);
            let (start, end) = if anchor < next {
                (anchor, next)
            } else {
                (next, anchor)
            };
            if start == end {
                self.selection.remove(&node);
            } else {
                self.selection.insert(node, (start, end));
            }
        } else {
            self.caret.insert(node, next);
            self.text_edit_anchor.insert(node, next);
            self.selection.remove(&node);
        }
        // 按键移动光标/调整选区打断连续编辑合并(文本 M8.3b)。
        self.last_edit.remove(&node);
        true
    }

    /// 对当前焦点节点应用文本编辑按键(宿主/P0 调用;文本 M8.2)。
    pub fn apply_text_key_to_focus(&mut self, key: Key, shift: bool) -> bool {
        let Some(node) = self.ax.focus().and_then(|n| self.text_edit_target(n)) else {
            return false;
        };
        self.apply_text_key(node, key, shift)
    }

    /// 记录一次编辑快照(文本 M8.3;深度超限丢最旧)。
    fn push_edit_snapshot(&mut self, node: NodeId, content: &str, caret: usize) {
        let selection = self.selection.get(&node).copied();
        let spans = self
            .leaf_texts
            .get(&node)
            .map(|leaf| leaf.spans.clone())
            .unwrap_or_default();
        let history = self.text_history.entry(node).or_default();
        if history.len() >= MAX_EDIT_HISTORY {
            history.remove(0);
        }
        history.push(EditSnapshot {
            content: content.to_owned(),
            caret,
            selection,
            spans,
        });
    }

    /// 在文本节点插入字符(文本 M8.3;有选区时替换选区)。
    ///
    /// 编辑按纯文本处理:插入后清空富文本 span(字节区间失效),文案由宿主重设。
    pub fn insert_text(&mut self, node: NodeId, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        let Some(leaf) = self.leaf_texts.get(&node) else {
            return false;
        };
        let content = leaf.content.clone();
        let caret = self
            .caret
            .get(&node)
            .copied()
            .unwrap_or(0)
            .min(content.len());
        // 直接编辑会结束输入法组合(预编辑文本保留为内容,文本 M8.4)。
        self.composition.remove(&node);
        // 连续同类插入(无选区、光标衔接)合并为一个撤销步(文本 M8.3b)。
        let merged = !self.selection.contains_key(&node)
            && self.last_edit.get(&node) == Some(&(EditKind::Insert, caret));
        if !merged {
            self.push_edit_snapshot(node, &content, caret);
        }
        self.text_redo.remove(&node);
        let (start, end) = match self.selection.get(&node).copied() {
            Some((s, e)) => (s.min(content.len()), e.min(content.len())),
            None => (caret, caret),
        };
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let mut updated = String::with_capacity(content.len() + text.len());
        updated.push_str(&content[..start]);
        updated.push_str(text);
        updated.push_str(&content[end..]);
        let new_caret = start + text.len();
        if let Some(leaf) = self.leaf_texts.get_mut(&node) {
            leaf.spans = migrate_spans(&leaf.spans, start, end - start, text.len());
            leaf.content = updated;
        }
        self.caret.insert(node, new_caret);
        self.text_edit_anchor.insert(node, new_caret);
        self.selection.remove(&node);
        self.last_edit.insert(node, (EditKind::Insert, new_caret));
        let _ = self.tree.propagate_dirty(node, DirtyFlags::TEXT);
        true
    }

    /// 退格:删除选区或光标前一个字符(文本 M8.3)。
    pub fn backspace(&mut self, node: NodeId) -> bool {
        let Some(leaf) = self.leaf_texts.get(&node) else {
            return false;
        };
        let content = leaf.content.clone();
        if content.is_empty() {
            return false;
        }
        let caret = self
            .caret
            .get(&node)
            .copied()
            .unwrap_or(0)
            .min(content.len());
        // 直接编辑会结束输入法组合(预编辑文本保留为内容,文本 M8.4)。
        self.composition.remove(&node);
        // 连续退格(无选区、光标衔接)合并为一个撤销步(文本 M8.3b)。
        let merged = !self.selection.contains_key(&node)
            && self.last_edit.get(&node) == Some(&(EditKind::Backspace, caret));
        if !merged {
            self.push_edit_snapshot(node, &content, caret);
        }
        self.text_redo.remove(&node);
        let (start, end) = match self.selection.get(&node).copied() {
            Some((s, e)) => (s.min(content.len()), e.min(content.len())),
            None => (previous_char_boundary(&content, caret), caret),
        };
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let mut updated = String::with_capacity(content.len());
        updated.push_str(&content[..start]);
        updated.push_str(&content[end..]);
        if let Some(leaf) = self.leaf_texts.get_mut(&node) {
            leaf.spans = migrate_spans(&leaf.spans, start, end - start, 0);
            leaf.content = updated;
        }
        self.caret.insert(node, start);
        self.text_edit_anchor.insert(node, start);
        self.selection.remove(&node);
        self.last_edit.insert(node, (EditKind::Backspace, start));
        let _ = self.tree.propagate_dirty(node, DirtyFlags::TEXT);
        true
    }

    /// 撤销最近一次文本编辑(文本 M8.3)。
    pub fn undo_text(&mut self, node: NodeId) -> bool {
        let Some(leaf) = self.leaf_texts.get(&node) else {
            return false;
        };
        let content = leaf.content.clone();
        let caret_now = self
            .caret
            .get(&node)
            .copied()
            .unwrap_or(0)
            .min(content.len());
        let selection_now = self.selection.get(&node).copied();
        let Some(snapshot) = self.text_history.get_mut(&node).and_then(Vec::pop) else {
            return false;
        };
        // 当前状态进入重做栈(文本 M8.3b;上限同 MAX_EDIT_HISTORY)。
        let spans_now = self
            .leaf_texts
            .get(&node)
            .map(|leaf| leaf.spans.clone())
            .unwrap_or_default();
        let redo = self.text_redo.entry(node).or_default();
        if redo.len() >= MAX_EDIT_HISTORY {
            redo.remove(0);
        }
        redo.push(EditSnapshot {
            content,
            caret: caret_now,
            selection: selection_now,
            spans: spans_now,
        });
        self.last_edit.remove(&node);
        if let Some(leaf) = self.leaf_texts.get_mut(&node) {
            leaf.content = snapshot.content;
            leaf.spans = snapshot.spans;
        }
        self.caret.insert(node, snapshot.caret);
        self.text_edit_anchor.insert(node, snapshot.caret);
        match snapshot.selection {
            Some((start, end)) => {
                self.selection.insert(node, (start, end));
            }
            None => {
                self.selection.remove(&node);
            }
        }
        let _ = self.tree.propagate_dirty(node, DirtyFlags::TEXT);
        true
    }

    /// 重做最近一次被撤销的文本编辑(文本 M8.3b)。
    pub fn redo_text(&mut self, node: NodeId) -> bool {
        let Some(leaf) = self.leaf_texts.get(&node) else {
            return false;
        };
        let content = leaf.content.clone();
        let caret_now = self
            .caret
            .get(&node)
            .copied()
            .unwrap_or(0)
            .min(content.len());
        let Some(snapshot) = self.text_redo.get_mut(&node).and_then(Vec::pop) else {
            return false;
        };
        // 重做前状态回历史栈(不参与合并,文本 M8.3b)。
        self.push_edit_snapshot(node, &content, caret_now);
        self.last_edit.remove(&node);
        if let Some(leaf) = self.leaf_texts.get_mut(&node) {
            leaf.content = snapshot.content;
            leaf.spans = snapshot.spans;
        }
        self.caret.insert(node, snapshot.caret);
        self.text_edit_anchor.insert(node, snapshot.caret);
        match snapshot.selection {
            Some((start, end)) => {
                self.selection.insert(node, (start, end));
            }
            None => {
                self.selection.remove(&node);
            }
        }
        let _ = self.tree.propagate_dirty(node, DirtyFlags::TEXT);
        true
    }

    /// 节点是否可撤销(文本 M8.3b)。
    pub fn can_undo_text(&self, node: NodeId) -> bool {
        self.text_history.get(&node).is_some_and(|s| !s.is_empty())
    }

    /// 节点是否可重做(文本 M8.3b)。
    pub fn can_redo_text(&self, node: NodeId) -> bool {
        self.text_redo.get(&node).is_some_and(|s| !s.is_empty())
    }

    /// 焦点节点的编辑目标:焦点若是文本输入容器(如 `input`),下沉到其文本叶子。
    ///
    /// 宿主把焦点放在容器上(无障碍名/角色在容器),文本编辑却发生在叶子上;
    /// 组合输入与直接键入都必须按此解析,否则容器焦点下编辑静默无效。
    ///
    /// 仅当焦点节点自身的角色是 `TextInput` 才有编辑目标(core-engine §2.2-4:
    /// Enter/Space 对焦点节点派发 Click)。按钮等交互节点的内联标签叶不是编辑
    /// 目标,否则空格会改写按钮标签、且绕过破坏性默认提交拦截(EI-07)。
    fn text_edit_target(&self, node: NodeId) -> Option<NodeId> {
        if self.ax.role(node) != Ok(Role::TextInput) {
            return None;
        }
        if self.leaf_texts.contains_key(&node) {
            return Some(node);
        }
        let mut stack = vec![node];
        while let Some(current) = stack.pop() {
            let Ok(children) = self.tree.children(current) else {
                continue;
            };
            for child in children {
                if self.leaf_texts.contains_key(&child) {
                    return Some(child);
                }
                stack.push(child);
            }
        }
        None
    }

    /// 开始输入法组合(文本 M8.4):记录组合前快照与预编辑区间(选区或光标处)。
    pub fn begin_composition(&mut self, node: NodeId) -> bool {
        let Some(leaf) = self.leaf_texts.get(&node) else {
            return false;
        };
        let content = leaf.content.clone();
        let caret = self
            .caret
            .get(&node)
            .copied()
            .unwrap_or(0)
            .min(content.len());
        let selection = self.selection.get(&node).copied();
        self.composition.remove(&node);
        let (start, end) = match selection {
            Some((s, e)) if s != e => (s.min(content.len()), e.min(content.len())),
            _ => (caret, caret),
        };
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let spans = leaf.spans.clone();
        self.composition.insert(
            node,
            CompositionState {
                snapshot: EditSnapshot {
                    content,
                    caret,
                    selection,
                    spans,
                },
                start,
                end,
            },
        );
        true
    }

    /// 更新输入法预编辑文本(文本 M8.4):替换预编辑区间,不记历史、不影响合并锚点。
    pub fn update_composition(&mut self, node: NodeId, preedit: &str) -> bool {
        if !self.composition.contains_key(&node) && !self.begin_composition(node) {
            return false;
        }
        let Some(state) = self.composition.get(&node) else {
            return false;
        };
        let (start, end) = (state.start, state.end);
        let Some(leaf) = self.leaf_texts.get_mut(&node) else {
            return false;
        };
        let content = leaf.content.clone();
        if start > end || end > content.len() {
            return false;
        }
        let mut updated = String::with_capacity(content.len() + preedit.len());
        updated.push_str(&content[..start]);
        updated.push_str(preedit);
        updated.push_str(&content[end..]);
        leaf.content = updated;
        leaf.spans = migrate_spans(&leaf.spans, start, end - start, preedit.len());
        let new_end = start + preedit.len();
        if let Some(state) = self.composition.get_mut(&node) {
            state.end = new_end;
        }
        self.caret.insert(node, new_end);
        self.text_edit_anchor.insert(node, new_end);
        self.selection.remove(&node);
        let _ = self.tree.propagate_dirty(node, DirtyFlags::TEXT);
        true
    }

    /// 提交输入法组合(文本 M8.4):预编辑区间替换为最终文本,整体作为单个撤销步入史。
    pub fn commit_composition(&mut self, node: NodeId, final_text: &str) -> bool {
        let Some(state) = self.composition.remove(&node) else {
            return false;
        };
        let Some(leaf) = self.leaf_texts.get(&node) else {
            return false;
        };
        let content = leaf.content.clone();
        let (start, end) = (state.start.min(content.len()), state.end.min(content.len()));
        let mut updated = String::with_capacity(content.len() + final_text.len());
        updated.push_str(&content[..start]);
        updated.push_str(final_text);
        updated.push_str(&content[end..]);
        if let Some(leaf) = self.leaf_texts.get_mut(&node) {
            leaf.spans = migrate_spans(&leaf.spans, start, end - start, final_text.len());
            leaf.content = updated;
        }
        let new_caret = start + final_text.len();
        self.caret.insert(node, new_caret);
        self.text_edit_anchor.insert(node, new_caret);
        self.selection.remove(&node);
        // 组合提交是独立撤销步:清合并锚点,压入组合前快照,清空重做栈。
        self.last_edit.remove(&node);
        let history = self.text_history.entry(node).or_default();
        if history.len() >= MAX_EDIT_HISTORY {
            history.remove(0);
        }
        history.push(state.snapshot);
        self.text_redo.remove(&node);
        let _ = self.tree.propagate_dirty(node, DirtyFlags::TEXT);
        true
    }

    /// 取消输入法组合(文本 M8.4):还原组合前内容/光标/选区,不产生历史。
    pub fn cancel_composition(&mut self, node: NodeId) -> bool {
        let Some(state) = self.composition.remove(&node) else {
            return false;
        };
        if let Some(leaf) = self.leaf_texts.get_mut(&node) {
            leaf.content = state.snapshot.content;
            leaf.spans = state.snapshot.spans;
        }
        self.caret.insert(node, state.snapshot.caret);
        self.text_edit_anchor.insert(node, state.snapshot.caret);
        match state.snapshot.selection {
            Some((start, end)) => {
                self.selection.insert(node, (start, end));
            }
            None => {
                self.selection.remove(&node);
            }
        }
        self.last_edit.remove(&node);
        let _ = self.tree.propagate_dirty(node, DirtyFlags::TEXT);
        true
    }

    /// 向焦点文本节点开始输入法组合(宿主调用;文本 M8.4)。
    pub fn begin_composition_to_focus(&mut self) -> bool {
        let Some(node) = self.ax.focus().and_then(|n| self.text_edit_target(n)) else {
            return false;
        };
        self.begin_composition(node)
    }

    /// 更新焦点文本节点的预编辑文本(宿主调用;文本 M8.4)。
    pub fn update_composition_to_focus(&mut self, preedit: &str) -> bool {
        let Some(node) = self.ax.focus().and_then(|n| self.text_edit_target(n)) else {
            return false;
        };
        self.update_composition(node, preedit)
    }

    /// 提交焦点文本节点的组合文本(宿主调用;文本 M8.4)。
    pub fn commit_composition_to_focus(&mut self, final_text: &str) -> bool {
        let Some(node) = self.ax.focus().and_then(|n| self.text_edit_target(n)) else {
            return false;
        };
        self.commit_composition(node, final_text)
    }

    /// 取消焦点文本节点的组合(宿主调用;文本 M8.4)。
    pub fn cancel_composition_to_focus(&mut self) -> bool {
        let Some(node) = self.ax.focus().and_then(|n| self.text_edit_target(n)) else {
            return false;
        };
        self.cancel_composition(node)
    }

    /// 向焦点文本节点插入字符(宿主调用;文本 M8.3)。
    pub fn insert_text_to_focus(&mut self, text: &str) -> bool {
        let Some(node) = self.ax.focus().and_then(|n| self.text_edit_target(n)) else {
            return false;
        };
        self.insert_text(node, text)
    }

    /// 对焦点文本节点退格(宿主调用;文本 M8.3;经 `text_edit_target` 解析容器焦点到叶)。
    pub fn backspace_to_focus(&mut self) -> bool {
        let Some(node) = self.ax.focus().and_then(|n| self.text_edit_target(n)) else {
            return false;
        };
        self.backspace(node)
    }

    /// 焦点文本域的精确 `CaretRect`(core-engine §4.4:每帧上报
    /// `OsShellBridge::update_ime_caret_rect` 对齐系统输入法候选窗)。
    /// 无焦点、焦点非文本域(`Role::TextInput` 解析失败)或本帧未产出光标矩形
    /// 时返回 `None`。返回值类型无借用生命周期(红线 4)。
    pub fn focused_caret_rect(&self) -> Option<(NodeId, Rect)> {
        let node = self.ax.focus().and_then(|n| self.text_edit_target(n))?;
        let rect = self.caret_rects.get(&node).copied()?;
        Some((node, rect))
    }

    /// 撤销焦点文本节点的最近编辑(宿主调用;文本 M8.3;经 `text_edit_target` 解析容器焦点到叶)。
    pub fn undo_text_to_focus(&mut self) -> bool {
        let Some(node) = self.ax.focus().and_then(|n| self.text_edit_target(n)) else {
            return false;
        };
        self.undo_text(node)
    }

    /// 重做焦点文本节点的最近撤销(宿主调用;文本 M8.3b;经 `text_edit_target` 解析容器焦点到叶)。
    pub fn redo_text_to_focus(&mut self) -> bool {
        let Some(node) = self.ax.focus().and_then(|n| self.text_edit_target(n)) else {
            return false;
        };
        self.redo_text(node)
    }

    /// Tab/Shift+Tab 焦点遍历(M6,§2.2-4):按文档序 DFS 收集可聚焦节点
    /// (`Role::is_interactive` 且非 DISABLED),首尾回绕;无焦点时从头/尾进入。
    pub fn focus_step(&mut self, root: NodeId, forward: bool) -> Result<(), FormaError> {
        let mut nodes = Vec::new();
        self.collect_focusables(root, &mut nodes)?;
        if nodes.is_empty() {
            return Ok(());
        }
        let current = self.ax.focus();
        let index = current.and_then(|c| nodes.iter().position(|n| *n == c));
        let next = match (index, forward) {
            (Some(i), true) => nodes[(i + 1) % nodes.len()],
            (Some(i), false) => nodes[(i + nodes.len() - 1) % nodes.len()],
            (None, true) => nodes[0],
            (None, false) => nodes[nodes.len() - 1],
        };
        self.ax.set_focus(Some(next))
    }

    /// 文档序(DFS 先序)收集可聚焦节点;DISABLED 节点跳过。
    fn collect_focusables(&self, root: NodeId, out: &mut Vec<NodeId>) -> Result<(), FormaError> {
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            let role = self.ax.role(node).ok();
            let disabled = self
                .ax
                .states(node)
                .map(|s| s.intersects(AxStates::DISABLED))
                .unwrap_or(false);
            if role.map(|r| r.is_interactive()).unwrap_or(false) && !disabled {
                out.push(node);
            }
            let mut children = self.tree.children(node)?;
            children.reverse();
            stack.extend(children);
        }
        Ok(())
    }

    /// 键盘动作:Tab 遍历;Enter/Space 对焦点节点派发 Click(键盘激活)。
    fn apply_key_action(&mut self, root: NodeId, input: &EngineInput) -> Result<(), FormaError> {
        match input.key {
            Some(Key::Tab) => self.focus_step(root, !input.shift),
            Some(Key::Enter) => {
                if let Some(focused) = self.ax.focus() {
                    // 多行文本:Enter 插入硬换行(独立撤销步,文本 M8.4)。
                    if let Some(leaf) = self.text_edit_target(focused)
                        && self
                            .leaf_texts
                            .get(&leaf)
                            .is_some_and(|item| item.multiline)
                    {
                        self.last_edit.remove(&leaf);
                        self.insert_text(leaf, "\n");
                        return Ok(());
                    }
                    if self
                        .action_intents
                        .get(&focused)
                        .is_some_and(|intent| intent.is_destructive())
                    {
                        // EI-07:破坏性动作禁止默认 Enter 提交,留给显式确认流程。
                        self.blocked_actions += 1;
                        return Ok(());
                    }
                    self.bus
                        .dispatch(&self.tree, EventType::Click, input.source, focused)?;
                }
                Ok(())
            }
            Some(Key::Space) => {
                if let Some(focused) = self.ax.focus() {
                    // 文本编辑:空格是输入字符而非激活(文本 M8.4)。
                    if let Some(leaf) = self.text_edit_target(focused) {
                        self.insert_text(leaf, " ");
                        return Ok(());
                    }
                    if self
                        .action_intents
                        .get(&focused)
                        .is_some_and(|intent| intent.is_destructive())
                    {
                        self.blocked_actions += 1;
                        return Ok(());
                    }
                    self.bus
                        .dispatch(&self.tree, EventType::Click, input.source, focused)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// M-10 场景输入摘要(PHASE-8-INCREMENTAL-PAINT-M3 §2.3):对全部影响
    /// `collect_scene` 输出的小表做状态式 FNV-1a 摘要。事件计数拦不住公开表
    /// 直写(colors/scroll/leaf_texts 等),故指纹按状态计算;`resolved` 令牌集
    /// 字段私有,由 [`SceneFingerprint`] 经 `Copy+Eq` 独立比对。复杂度
    /// O(场景输入表规模),远小于被替代的全树录制。
    fn scene_input_digest(&self) -> u64 {
        fn mix(h: &mut u64, v: u64) {
            *h ^= v;
            *h = h.wrapping_mul(0x100_0000_01B3);
        }
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        mix(&mut h, self.tree.scene_epoch());
        mix(&mut h, self.viewport.width.to_bits() as u64);
        mix(&mut h, self.viewport.height.to_bits() as u64);
        if let Some(focus) = self.ax.focus() {
            mix(&mut h, focus.index as u64);
            mix(&mut h, focus.generation as u64);
        }
        for color in [
            self.caret_color,
            self.selection_color,
            self.focus_ring_color,
        ] {
            mix(&mut h, u32::from_le_bytes(color) as u64);
        }
        for (id, offset) in &self.scroll {
            mix(&mut h, id.index as u64);
            mix(&mut h, id.generation as u64);
            mix(&mut h, offset.to_bits() as u64);
        }
        for (id, rgba) in &self.colors {
            mix(&mut h, id.index as u64);
            mix(&mut h, id.generation as u64);
            mix(&mut h, u32::from_le_bytes(*rgba) as u64);
        }
        for (id, rect) in &self.caret_rects {
            mix(&mut h, id.index as u64);
            mix(&mut h, id.generation as u64);
            mix(&mut h, rect.x.to_bits() as u64);
            mix(&mut h, rect.y.to_bits() as u64);
            mix(&mut h, rect.width.to_bits() as u64);
            mix(&mut h, rect.height.to_bits() as u64);
        }
        for (id, rects) in &self.selection_rects {
            mix(&mut h, id.index as u64);
            mix(&mut h, id.generation as u64);
            mix(&mut h, rects.len() as u64);
            for rect in rects {
                mix(&mut h, rect.x.to_bits() as u64);
                mix(&mut h, rect.y.to_bits() as u64);
                mix(&mut h, rect.width.to_bits() as u64);
                mix(&mut h, rect.height.to_bits() as u64);
            }
        }
        let role_key = |role: &SurfaceRole| -> u64 {
            match role {
                SurfaceRole::Canvas => 0,
                SurfaceRole::Elevated => 1,
                SurfaceRole::Chrome => 2,
                SurfaceRole::Transient => 3,
                SurfaceRole::Scrim => 4,
            }
        };
        for (id, role) in &self.surface_roles {
            mix(&mut h, id.index as u64);
            mix(&mut h, id.generation as u64);
            mix(&mut h, role_key(role));
        }
        for (id, material) in &self.surface_materials {
            mix(&mut h, id.index as u64);
            mix(&mut h, id.generation as u64);
            mix(&mut h, u32::from_le_bytes(material.color) as u64);
            mix(&mut h, u64::from(material.border.is_some()));
            if let Some(border) = material.border {
                mix(&mut h, u32::from_le_bytes(border) as u64);
            }
        }
        for (id, leaf) in &self.leaf_texts {
            mix(&mut h, id.index as u64);
            mix(&mut h, id.generation as u64);
            for byte in leaf.content.as_bytes() {
                mix(&mut h, u64::from(*byte));
            }
            mix(&mut h, 0xFF);
            mix(&mut h, leaf.font_size.to_bits() as u64);
            mix(&mut h, u64::from(leaf.weight));
            mix(&mut h, leaf.line_height_px.map_or(0, f32::to_bits) as u64);
            mix(&mut h, u64::from(leaf.multiline));
            mix(&mut h, leaf.spans.len() as u64);
            for span in &leaf.spans {
                mix(&mut h, u64::from(span.start));
                mix(&mut h, u64::from(span.end));
                mix(&mut h, u64::from(span.weight));
                mix(&mut h, span.size.to_bits() as u64);
            }
        }
        h
    }
    /// 录制场景帧(P5):遍历树,把颜色表命中的节点按绝对矩形展开(§5.2)。
    pub fn record_scene(&self, root: NodeId) -> Result<RecordedSceneFrame, FormaError> {
        let mut items = Vec::new();
        self.collect_scene(root, 0.0, 0.0, None, 1.0, &mut items)?;
        Ok(RecordedSceneFrame {
            frame_index: self.frame,
            items,
        })
    }

    /// 场景收集(P5,ADR-007):沿祖先溢出裁剪矩形求交,并按滚动表平移子树。
    fn collect_scene(
        &self,
        node: NodeId,
        origin_x: f32,
        origin_y: f32,
        clip: Option<Rect>,
        alpha: f32,
        items: &mut Vec<SceneItem>,
    ) -> Result<(), FormaError> {
        let layout = self.cache.final_layout(node);
        let (x, y, width, height) = match layout {
            Some(l) => (
                origin_x + l.location.x,
                origin_y + l.location.y,
                l.size.width,
                l.size.height,
            ),
            None => (origin_x, origin_y, 0.0, 0.0),
        };
        // 入场过渡:不透明度与位移由本节点决定并下传子树(platform-dlp §3.3)。
        let (node_alpha, dy) = match self.fades.get(&node) {
            Some(fade) => (alpha * fade.alpha(), fade.offset_y()),
            None => (alpha, 0.0),
        };
        let y = y + dy;
        let node_rect = Rect {
            x,
            y,
            width,
            height,
        };
        // 表面材质(E-M9):显式 Surface 声明的节点底色取组合根解析的
        // `ResolvedMaterial.color`,填充透明度按角色吃玻璃滑块/遮罩常量
        // (platform-design-languages §6.2);未声明节点保持令牌角色推断。
        let fill_alpha = node_alpha * self.surface_fill_alpha(node);
        let glyph_paths = self.glyphs.get(&node);
        let material = self.surface_materials.get(&node);
        if glyph_paths.is_none()
            && width > 0.0
            && height > 0.0
            && let Some(rgba) = material.map(|m| m.color).or_else(|| self.node_color(node))
            && rgba[3] > 0
        {
            items.push(SceneItem::Rect {
                rect: node_rect,
                rgba: with_alpha(rgba, fill_alpha),
                clip,
            });
        }
        // 材质描边(E-M9):解析材质携带描边色(高对比档浮层)时沿四边实线,
        // 与 E-M8 的字面色 Elevated 特判并存(后者服务令牌角色推断用法)。
        if let Some(tokens) = self.resolved
            && let Some(border) = material.and_then(|m| m.border)
            && tokens.surface_border_width > 0
        {
            let border_w = f32::from(tokens.surface_border_width);
            let thickness = border_w.min(width / 2.0).min(height / 2.0);
            if thickness > 0.0 {
                push_edge_bars(items, node_rect, thickness, border, node_alpha, clip);
            }
        }
        // 高对比描边(E-M8):绑定浮层角色的节点在令牌集要求描边时沿四边画实线
        // (platform-design-languages §6.2 Elevated「纯色 + 2px 高对比实边框」)。
        if let Some(tokens) = self.resolved
            && self.color_roles.get(&node) == Some(&ColorRole::Elevated)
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
        // 聚焦环(M6):焦点交互节点四边 2px 环(§2.2-4 可见焦点契约)。
        if self.ax.focus() == Some(node)
            && width > 0.0
            && height > 0.0
            && self
                .ax
                .role(node)
                .map(|r| r.is_interactive())
                .unwrap_or(false)
        {
            let t = 2.0_f32.min(width / 2.0).min(height / 2.0);
            let ring = self.focus_ring_color_for(node);
            push_edge_bars(items, node_rect, t, ring, node_alpha, clip);
        }
        if let Some(paths) = glyph_paths {
            let rgba = self.ink_color(node);
            if rgba[3] > 0 {
                for path in paths {
                    items.push(SceneItem::Path {
                        path: path.clone(),
                        rgba: with_alpha(rgba, node_alpha),
                        clip,
                    });
                }
            }
        }
        // 选区高亮(文本 M4b):在字形之后绘制半透明覆盖,clip 沿用所在容器。
        if let Some(rects) = self.selection_rects.get(&node) {
            for rect in rects {
                items.push(SceneItem::Rect {
                    rect: *rect,
                    rgba: self.selection_color,
                    clip,
                });
            }
        }
        // 光标(文本 M4c):绘制在字形与选区之上;闪烁由宿主节拍驱动(reduced-motion 静止)。
        if let Some(rect) = self.caret_rects.get(&node) {
            items.push(SceneItem::Rect {
                rect: *rect,
                rgba: self.caret_color,
                clip,
            });
        }
        // 溢出裁剪:节点样式 overflow 非 Visible 时,子树绘制限制在其边框盒内。
        let mut child_clip = clip;
        if let Some(style) = self.styles.get(&node) {
            let clips_x = style.overflow.x != Overflow::Visible;
            let clips_y = style.overflow.y != Overflow::Visible;
            if (clips_x || clips_y) && width > 0.0 && height > 0.0 {
                child_clip = Some(match clip {
                    Some(outer) => outer.intersect(node_rect).unwrap_or(Rect {
                        x: node_rect.x,
                        y: node_rect.y,
                        width: 0.0,
                        height: 0.0,
                    }),
                    None => node_rect,
                });
            }
        }
        // 滚动偏移只平移子树(节点自身不动),负偏移已在 set_scroll_offset 钳制。
        let scroll_offset = self.scroll.get(&node).copied().unwrap_or(0.0);
        for child in self.tree.children(node)? {
            self.collect_scene(child, x, y - scroll_offset, child_clip, node_alpha, items)?;
        }
        Ok(())
    }

    /// 节点的命中矩形 `[x, y, w, h]`(逻辑像素取整,相对根节点;core-engine §7.3 L773)。
    ///
    /// 取帧末取整布局盒;节点尚未布局(或已移除)时为 `None`。这是纯几何查询,
    /// 是否进入快照由紧凑投影(`forma_kernel::compact`)的角色策略决定。
    #[must_use]
    pub fn hit_rect(&self, node: NodeId) -> Option<[i32; 4]> {
        self.cache.final_layout(node).map(|layout| {
            [
                layout.location.x.round() as i32,
                layout.location.y.round() as i32,
                layout.size.width.round() as i32,
                layout.size.height.round() as i32,
            ]
        })
    }

    /// 当前 `@eN` 紧凑快照(交互锚点带 `hit_rect`,列表容器带 `count` 与
    /// 选中项引用;core-engine §7.3 L770–773)。
    ///
    /// 唯一的投影函数:P7 发布与 MCP 的 `@eN` 反查共用,保证帧末快照与
    /// 随后的 `@eN` 解析指向同一节点(矩形会改变 token 截断点)。结构事实取自
    /// 节点树 `self.tree`。
    #[must_use]
    pub fn compact_snapshot(&self) -> CompactSnapshot {
        render_compact_from(&self.tree, &self.ax, None, |node| self.hit_rect(node))
    }

    /// 节点的选择容器(AX-M19 详设 §2.3):最近的锚点祖先恰为 `Role::List` 时返回它。
    ///
    /// 未登记的节点与已登记但不是锚点的节点(`generic`/`text`)透明;先遇到其他
    /// 锚点角色即不属于列表选择,返回 `None`。
    pub fn selection_container(&self, node: NodeId) -> Result<Option<NodeId>, FormaError> {
        let mut cursor = self.tree.parent(node)?;
        while let Some(ancestor) = cursor {
            if let Ok(role) = self.ax.role(ancestor)
                && is_anchor(role)
            {
                return Ok((role == Role::List).then_some(ancestor));
            }
            cursor = self.tree.parent(ancestor)?;
        }
        Ok(None)
    }

    /// 选择容器的语义子项(文档序;与紧凑投影同一口径,见
    /// [`NodeArena::semantic_children`])。容器不是 `list` 角色时 `InvalidOperation`。
    pub fn selection_items(&self, container: NodeId) -> Result<Vec<NodeId>, FormaError> {
        self.require_list(container)?;
        self.tree.semantic_children(container, |node| {
            self.ax.is_registered(node) && self.ax.role(node).is_ok_and(is_anchor)
        })
    }

    /// 选择容器当前选中的语义子项(文档序)。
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

    /// 选择容器是否多选(`multiselectable` 状态位)。
    pub fn is_multiselectable(&self, container: NodeId) -> Result<bool, FormaError> {
        self.require_list(container)?;
        Ok(self
            .ax
            .states(container)?
            .intersects(AxStates::MULTISELECTABLE))
    }

    /// 切换选择容器的单选/多选模式。
    ///
    /// 单选化时已有多个选中子项则拒绝(`InvalidOperation`):不替应用决定保留哪一个,
    /// 只加保护不减保护(与 AX-M15 同一取向)。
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

    /// 选中或取消选中一个节点(选择联动的唯一写入口)。
    ///
    /// 节点属于单选列表且 `selected` 时,先清掉兄弟语义子项的选中位——选择是
    /// **移动**而不是叠加;多选列表只改自身;没有列表祖先时只写自身状态位。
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

    /// 整体替换选择容器的选中集合(文档序落位,未列出的子项取消选中)。
    ///
    /// `items` 必须都是该容器的语义子项;单选容器至多一项。违者 `InvalidOperation`,
    /// 且不写入任何位。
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

    /// 声明式同步后的归一:单选列表有多个选中子项时按文档序保留第一个。
    ///
    /// 返回清除掉的选中位个数;多选列表不动。前端可以在创建节点时看不到容器
    /// (先建后挂),归一放在声明完成的同步点,不做逐帧扫描(AX-M19 详设 §2.3)。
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

    /// 对全部已登记的 `list` 容器执行 [`Self::normalize_selection`],返回清除总数。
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

    /// 选择容器参数校验:不是 `list` 角色即 `InvalidOperation`。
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

    /// 回读最近一帧像素(全帧);后端不支持时返回 `CapabilityDenied`。
    pub fn capture_rgba(&mut self) -> Result<PixelBuffer, FormaError> {
        self.backend.readback_rgba(None)
    }

    /// 注入观测时钟(AX-M18 详设 §2.1);回纳秒,只用于帧遥测。
    pub fn set_telemetry_clock(&mut self, clock: TelemetryClock) {
        self.telemetry_clock = clock;
    }

    /// 跨帧相位耗时直方图的副本(AX-M18 详设 §2.3)。
    #[must_use]
    pub fn telemetry(&self) -> PhaseHistogram {
        self.telemetry.clone()
    }

    /// 结构性内存水位(AX-M18 详设 §2.5)。
    #[must_use]
    pub fn memory_watermark(&self) -> MemoryWatermark {
        let width = self.viewport.width.max(0.0);
        let height = self.viewport.height.max(0.0);
        MemoryWatermark {
            pixel_buffer_bytes: (width * height * 4.0).ceil() as u64,
            retained_scene_bytes: std::mem::size_of_val(self.prev_scene.as_slice()) as u64,
            backend: self.backend.backend_kind(),
        }
    }

    /// 驱动一帧:P0 输入派发 → P1 flush → P2 → P3 布局迟滞 → P4 → P5 渲染
    /// → P6 → P7 快照/Diff(详设 §3;相位机严格 +1,逐相位 advance)。
    ///
    /// `root` 由组合根每帧显式传入(详设 §3,引擎不做根推断);信号写守卫自
    /// P3 起置位、帧末解除(§4.1 禁写窗口 P3..=帧末)。
    pub fn tick(&mut self, graph: &ReactiveGraph, root: NodeId) -> Result<TickReport, FormaError> {
        self.tick_with_inputs(graph, root, &[])
    }

    /// 带 P0 输入队列的 `tick`(详设 §8/E-M2):指针类事件经 [`forma_layout::hit_test`]
    /// 定目标,键盘/输入类落当前焦点(无焦点回退根);审批盾在
    /// [`EventBus::dispatch`] 内核侧强制(EI-07)。
    pub fn tick_with_inputs(
        &mut self,
        graph: &ReactiveGraph,
        root: NodeId,
        inputs: &[EngineInput],
    ) -> Result<TickReport, FormaError> {
        self.scheduler.begin_frame()?;
        self.blocked_actions = 0;
        // AX-M18:9 个观测时间戳界定 8 个相位;帧逻辑不读这些值。
        let mut stamps = [0u64; 9];
        stamps[0] = (self.telemetry_clock)();

        // P0:输入派发(守卫未置,监听器可写业务 Signal,由 P1 收敛)。
        for input in inputs {
            let target = match input.event_type {
                EventType::PointerDown
                | EventType::PointerUp
                | EventType::PointerMove
                | EventType::Click
                | EventType::Wheel => {
                    // ADR-007:指针命中考虑滚动偏移与祖先裁剪。
                    self.hit_test_scrolled(root, input.at)?
                        .or(self.ax.focus())
                        .unwrap_or(root)
                }
                EventType::KeyDown | EventType::KeyUp | EventType::Input => {
                    self.ax.focus().unwrap_or(root)
                }
            };
            self.bus
                .dispatch(&self.tree, input.event_type, input.source, target)?;
            // 平台惯例:浏览器在 pointerup 后补发 click;同目标补派一次 (§4.1 P0)。
            if input.event_type == EventType::PointerUp {
                self.bus
                    .dispatch(&self.tree, EventType::Click, input.source, target)?;
            }
            if input.event_type == EventType::Wheel {
                self.scroll_wheel(root, input.at, input.delta)?;
            }
            // 键盘语义(M6,§2.2-4):Tab/Shift+Tab 遍历焦点;Enter/Space 激活焦点;
            // 文本编辑(M8.2):方向键/Home/End 在焦点文本叶子上移动光标与选区。
            if input.event_type == EventType::KeyDown {
                match input.key {
                    Some(Key::Tab | Key::Enter | Key::Space) => {
                        self.apply_key_action(root, input)?;
                    }
                    Some(k @ (Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End)) => {
                        self.apply_text_key_to_focus(k, input.shift);
                    }
                    _ => {}
                }
            }
        }

        stamps[1] = (self.telemetry_clock)();
        // P1:Push-Pull 收敛;熔断错误原样上抛终止本帧(§4.2)。
        self.scheduler.advance_to(FramePhase::ReactiveFlush)?;
        graph.flush()?;

        stamps[2] = (self.telemetry_clock)();
        // P2:树与自适应解析——注册校验已由 AccessibilityTree::register 强制
        // (P2 入口,内核侧);引擎无附加动作,推进相位(§4.1)。
        self.scheduler.advance_to(FramePhase::TreeAdaptiveResolve)?;

        stamps[3] = (self.telemetry_clock)();
        // P3:布局迟滞循环;起守卫禁写业务 Signal(§4.1)。
        self.scheduler.advance_to(FramePhase::LayoutTextCoPass)?;
        graph.set_write_guard(Some(FramePhase::LayoutTextCoPass));
        let layout_inputs = self.layout_inputs();
        let relayout = self.layout_dirty || self.last_layout_inputs != Some(layout_inputs);
        let mut layout_err: Option<FormaError> = None;
        let mut layout_passes = 0u32;
        let mut settle_round = 0u32;
        if relayout {
            loop {
                let mut prev_size: Option<(f32, f32)> = None;
                layout_passes += run_layout_passes(|_round| {
                    let mut bridge = TextBridgeAdapter::new(&mut self.text, &self.leaf_texts)
                        .with_text_scale(self.adaptive_env.text_scale);
                    if let Err(e) = run_layout_with_text(
                        &self.tree,
                        root,
                        self.viewport,
                        &self.styles,
                        &mut self.cache,
                        Some(&mut bridge),
                        None,
                    ) {
                        layout_err = Some(e);
                        return PassOutcome::Stable;
                    }
                    let (w, h) = match self.cache.final_layout(root) {
                        Some(l) => (l.size.width, l.size.height),
                        None => return PassOutcome::Stable,
                    };
                    match prev_size {
                        None => {
                            prev_size = Some((w, h));
                            PassOutcome::Changed(0.0)
                        }
                        Some((pw, ph)) => {
                            let delta = (w - pw).abs().max((h - ph).abs());
                            prev_size = Some((w, h));
                            if delta <= LAYOUT_HYSTERESIS_DP {
                                PassOutcome::Stable
                            } else {
                                PassOutcome::Changed(delta)
                            }
                        }
                    }
                })?;
                // M-8 防御性熔断:复合上限在现行常量下不可达;settle 轮数或
                // 调度策略日后变化时第一时间暴露,不静默放宽(PHASE-8 §2.1)。
                if layout_passes > composite_layout_cap() {
                    return Err(FormaError::LayoutThrash {
                        passes: layout_passes,
                    });
                }
                if let Some(e) = layout_err.take() {
                    return Err(e);
                }
                settle_round += 1;
                // P4 前置两遍测量:最终宽度下文本高度失配 → 清缓存重排一次(§4.4)。
                if settle_round > MAX_TEXT_SETTLE_ROUNDS || !self.needs_text_resettle() {
                    break;
                }
                self.cache.clear();
            }
        }
        // 布局已收敛:记录输入指纹,后续干净帧直接跳过 P3(过渡/滚动只重绘)。
        if relayout {
            self.last_layout_inputs = Some(layout_inputs);
            self.layout_dirty = false;
        }
        self.refresh_glyphs(root);

        stamps[4] = (self.telemetry_clock)();
        // P4:人体工学几何守卫(M1 占位,管线不跳相)。
        self.scheduler
            .advance_to(FramePhase::ErgonomicGeometryGuard)?;

        stamps[5] = (self.telemetry_clock)();
        // P5:增量绘制——录制场景帧(颜色表 + 布局矩形)并交后端(P5/P6 契约)。
        self.scheduler
            .advance_to(FramePhase::IncrementalPaintScene)?;
        // M-10 场景复用指纹(PHASE-8-INCREMENTAL-PAINT-M3 §2.3):场景输入
        // 状态摘要与令牌集全部未变,且已有一次全量录制,才允许复用。事件
        // 计数拦不住公开表直写(colors/scroll/leaf_texts),故按状态计算。
        let fingerprint = SceneFingerprint {
            digest: self.scene_input_digest(),
            tokens: self.resolved,
        };
        let scene_reused = self.frame > 0
            && !relayout
            && self.fades.is_empty()
            && self.scene_inputs.as_ref() == Some(&fingerprint);
        let scene = if scene_reused {
            RecordedSceneFrame {
                frame_index: self.frame,
                items: self.prev_scene.clone(),
            }
        } else {
            let recorded = self.record_scene(root)?;
            self.scene_inputs = Some(fingerprint);
            recorded
        };
        // R-M3 帧间增量重绘:与上一帧逐项比较,全等则后端提交直接跳过。
        let scene_changed = scene_changed(&self.prev_scene, &scene.items) as u32;
        let viewport_rect = Rect {
            x: 0.0,
            y: 0.0,
            width: self.viewport.width,
            height: self.viewport.height,
        };
        let damage = damage_between(&self.prev_scene, &scene.items, viewport_rect);
        // R-M5:首帧永远是整帧(后端像素缓冲此时为透明底,局部绘制会留下空洞);
        // 其余帧把脏矩形交给后端,无状态后端走默认整帧,CPU 后端按区局部重绘。
        let scene_items = scene.items.len() as u32;

        stamps[6] = (self.telemetry_clock)();
        // P6:GPU 提交 / Headless——后端提交(CPU 后端在此离屏光栅;AX-M18 §2.3)。
        self.scheduler.advance_to(FramePhase::GpuSubmitHeadless)?;
        let frame_stats = if self.frame == 0 {
            Some(self.backend.submit_frame(&scene)?)
        } else if scene_changed > 0 {
            Some(self.backend.submit_frame_damaged(&scene, &damage)?)
        } else {
            None
        };
        self.last_frame_stats = frame_stats;
        self.prev_scene = scene.items;

        stamps[7] = (self.telemetry_clock)();
        // P7:语义同步与遥测——@eN 快照与增量 Diff(§7.3);首帧无基准无 Diff。
        self.scheduler
            .advance_to(FramePhase::SemanticSyncTelemetry)?;
        // P7:意图表发布为语义树镜像(单写者),@eN 快照随后只读镜像。
        self.ax.sync_action_intents(&self.action_intents);
        // P7:布局矩形自动发布(E-M12u;ADR-010)——闭包仅捕获布局缓存,
        // 与 hit_rect 同源取整(AX-M11 §4),未变节点跳过不标 changed。
        {
            let cache = &self.cache;
            self.ax.sync_layout_rects(|node| {
                cache.final_layout(node).map(|layout| forma_kernel::Rect {
                    x: layout.location.x.round(),
                    y: layout.location.y.round(),
                    width: layout.size.width.round(),
                    height: layout.size.height.round(),
                })
            })?;
        }
        let snapshot = self.compact_snapshot();
        let diff = self
            .prev_snapshot
            .as_ref()
            .map(|prev| render_diff(prev, &snapshot).render());
        let rendered = snapshot.render();
        self.prev_snapshot = Some(snapshot);

        // M-9a:帧末汇流响应式诊断错误,纳入帧报告并清空诊断缓冲
        // (PHASE-8-FRAMELOOP-GUARDS-M1 §2.2;drain_errors 生产消费点)。
        let reactive_errors = graph.drain_errors().len();
        // 帧末解除写守卫:§4.1 禁写窗口为 P3..=帧末。
        graph.set_write_guard(None);
        self.scheduler.end_frame();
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
            compact_rendered: rendered,
            compact_diff: diff,
            scene_items,
            scene_changed,
            damage,
            blocked_actions: self.blocked_actions,
            reactive_errors,
            scene_reused,
        };
        self.last_report = Some(report.clone());
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use forma_kernel::{
        COLOR_ROLE_COUNT, ContrastMode, FOCUS_RING_MIN_CONTRAST, InsertPos, Role, contrast_ratio,
    };
    use forma_layout::Dimension;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn viewport() -> Size<f32> {
        Size {
            width: 200.0,
            height: 200.0,
        }
    }

    // M-8:复合上限 = MAX_LAYOUT_PASSES × (1 + MAX_TEXT_SETTLE_ROUNDS),
    // 与 core-engine §4.1 登记值一致(登记见 PHASE-8-FRAMELOOP-GUARDS-M1)。
    #[test]
    fn composite_layout_cap_equals_registered_bound() {
        assert_eq!(composite_layout_cap(), 8);
    }

    // M-9a:失败 Effect 不阻断帧;错误在帧末 drain 进 TickReport,图内不残留。
    #[test]
    fn tick_drains_reactive_errors_into_report() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _button) = small_button_tree(&mut engine, false);
        let graph = ReactiveGraph::new();
        let owner = graph.owner();
        owner
            .effect(|_ctx| -> Result<(), FormaError> { Err(FormaError::Disposed) })
            .unwrap();
        let report = engine.tick(&graph, root).unwrap();
        assert_eq!(report.reactive_errors, 1, "帧内失败 Effect 应记入帧报告");
        assert!(graph.drain_errors().is_empty(), "帧末已取走,不得残留");
    }

    // root(固定 100×100) 下挂两个固定尺寸盒,构最小可布局树。
    fn sample_tree(engine: &mut FrameEngine) -> NodeId {
        let root = engine.tree.create_node();
        let a = engine.tree.create_node();
        let b = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, a, InsertPos::Append)
            .unwrap();
        engine
            .tree
            .insert_child(root, b, InsertPos::Append)
            .unwrap();
        for (id, w, h) in [(root, 100.0, 100.0), (a, 50.0, 50.0), (b, 50.0, 50.0)] {
            engine.styles.insert(
                id,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(w),
                        height: forma_layout::Dimension::length(h),
                    },
                    ..forma_layout::Style::default()
                },
            );
        }
        root
    }

    // M6:root 下三个 50×30 按钮(P2 注册交互角色),供焦点遍历测试。
    fn three_button_tree(engine: &mut FrameEngine) -> (NodeId, [NodeId; 3]) {
        let root = engine.tree.create_node();
        let mut buttons = [root; 3];
        engine.styles.insert(
            root,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(160.0),
                    height: forma_layout::Dimension::length(120.0),
                },
                ..forma_layout::Style::default()
            },
        );
        for (index, button) in buttons.iter_mut().enumerate() {
            let b = engine.tree.create_node();
            engine
                .tree
                .insert_child(root, b, InsertPos::Append)
                .unwrap();
            engine.styles.insert(
                b,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(50.0),
                        height: forma_layout::Dimension::length(30.0),
                    },
                    ..forma_layout::Style::default()
                },
            );
            engine
                .ax
                .register(b, Role::Button, format!("按钮{}", index + 1))
                .unwrap();
            *button = b;
        }
        (root, buttons)
    }

    // E-M10:100×100 根 + 单个 20×20 按钮(Fine 阈值 24,热区外扩 2px)。
    // E-M10b:根(200×60,row)+两个定宽高、已注册 Button 角色的兄弟。
    fn two_buttons_tree(engine: &mut FrameEngine, sizes: [(f32, f32); 2]) -> (NodeId, [NodeId; 2]) {
        let r = engine.tree.create_node();
        engine.styles.insert(
            r,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(200.0),
                    height: forma_layout::Dimension::length(60.0),
                },
                ..forma_layout::Style::default()
            },
        );
        let mut bs = Vec::new();
        for (index, (w, h)) in sizes.into_iter().enumerate() {
            let b = engine.tree.create_node();
            engine.tree.insert_child(r, b, InsertPos::Append).unwrap();
            engine.styles.insert(
                b,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(w),
                        height: forma_layout::Dimension::length(h),
                    },
                    ..forma_layout::Style::default()
                },
            );
            engine
                .ax
                .register(b, Role::Button, format!("按钮{}", index + 1))
                .unwrap();
            bs.push(b);
        }
        (r, [bs[0], bs[1]])
    }

    fn small_button_tree(engine: &mut FrameEngine, register: bool) -> (NodeId, NodeId) {
        let root = engine.tree.create_node();
        let b = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, b, InsertPos::Append)
            .unwrap();
        for (id, w, h) in [(root, 100.0, 100.0), (b, 20.0, 20.0)] {
            engine.styles.insert(
                id,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(w),
                        height: forma_layout::Dimension::length(h),
                    },
                    ..forma_layout::Style::default()
                },
            );
        }
        if register {
            engine.ax.register(b, Role::Button, "小按钮").unwrap();
        }
        (root, b)
    }

    // E-M10:HitSlop 让视觉盒外 2px 内的点击仍命中 20×20 交互按钮。
    #[test]
    fn slop_extends_hit_for_small_interactive_node() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = small_button_tree(&mut engine, true);
        let hits = Rc::new(RefCell::new(0u32));
        let sink = hits.clone();
        engine
            .bus
            .add_listener(
                b,
                EventType::Click,
                forma_kernel::EventPhase::Target,
                move |_ev| {
                    *sink.borrow_mut() += 1;
                },
            )
            .unwrap();
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        engine
            .tick_with_inputs(
                &graph,
                root,
                &[EngineInput {
                    event_type: EventType::Click,
                    source: InputSource::Human,
                    // 视觉盒 0..20;x=21 落在 2px 热区内(Fine,扩到 24)。
                    at: Point { x: 21.0, y: 10.0 },
                    delta: 0.0,
                    key: None,
                    shift: false,
                }],
            )
            .unwrap();
        assert_eq!(*hits.borrow(), 1, "热区外 1px 的点击应命中按钮");
    }

    // E-M10:非交互节点没有热区,视觉盒外的点击落回父容器。
    #[test]
    fn non_interactive_node_has_no_slop() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = small_button_tree(&mut engine, false);
        let hits = Rc::new(RefCell::new(0u32));
        let sink = hits.clone();
        engine
            .bus
            .add_listener(
                b,
                EventType::Click,
                forma_kernel::EventPhase::Target,
                move |_ev| {
                    *sink.borrow_mut() += 1;
                },
            )
            .unwrap();
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        engine
            .tick_with_inputs(
                &graph,
                root,
                &[EngineInput {
                    event_type: EventType::Click,
                    source: InputSource::Human,
                    at: Point { x: 21.0, y: 10.0 },
                    delta: 0.0,
                    key: None,
                    shift: false,
                }],
            )
            .unwrap();
        assert_eq!(*hits.borrow(), 0, "非交互节点不享受热区扩展");
    }

    // E-M10:Coarse(48)下热区矩形扩到 48×48,非交互为 None。
    #[test]
    fn slop_rect_matches_pointer_precision() {
        let mut engine = FrameEngine::new(viewport());
        let (root, b) = small_button_tree(&mut engine, true);
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        // Fine 默认:20×20 扩到 24×24。
        let fine = engine.slop_rect(b).unwrap();
        assert_eq!((fine.width, fine.height), (24.0, 24.0));
        assert_eq!(engine.slop_rect(root), None, "非交互根无热区");
        let env = forma_kernel::AdaptiveEnvironment {
            primary_pointer: forma_kernel::PointerPrecision::Coarse,
            ..forma_kernel::AdaptiveEnvironment::default()
        };
        engine.set_adaptive_environment(env).unwrap();
        let coarse = engine.slop_rect(b).unwrap();
        assert_eq!((coarse.width, coarse.height), (48.0, 48.0));
        assert_eq!((coarse.x, coarse.y), (-14.0, -14.0), "中心对齐外扩 14px");
    }

    // E-M10:20×20 相邻兄弟热区重叠被检出;达标尺寸(30×30)不报。
    #[test]
    fn slop_overlaps_reports_colliding_brother_pair() {
        let mut engine = FrameEngine::new(viewport());
        let (root, buttons) = {
            let r = engine.tree.create_node();
            engine.styles.insert(
                r,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(200.0),
                        height: forma_layout::Dimension::length(60.0),
                    },
                    ..forma_layout::Style::default()
                },
            );
            let mut bs = Vec::new();
            for (index, (w, h)) in [(20.0, 20.0), (20.0, 20.0)].into_iter().enumerate() {
                let b = engine.tree.create_node();
                engine.tree.insert_child(r, b, InsertPos::Append).unwrap();
                engine.styles.insert(
                    b,
                    forma_layout::Style {
                        size: forma_layout::Size {
                            width: forma_layout::Dimension::length(w),
                            height: forma_layout::Dimension::length(h),
                        },
                        ..forma_layout::Style::default()
                    },
                );
                engine
                    .ax
                    .register(b, Role::Button, format!("按钮{}", index + 1))
                    .unwrap();
                bs.push(b);
            }
            (r, bs)
        };
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        assert_eq!(
            engine.hit_slop_overlaps(root).unwrap(),
            vec![[buttons[0], buttons[1]]],
            "相邻 20×20 按钮热区应重叠"
        );
    }

    // E-M10b:竖排两 20×20 按钮(Fine,热区 24×24)行距 10 → oy=14、ox=24,
    // 沿较薄轴(y)各推 ±7;根目录方向默认 row,这里改用两按钮不同宽制造 x 轴
    // 薄重叠(40+20 相邻:ox=2),左者 -1、右者 +1。
    #[test]
    fn slop_collision_pushes_brothers_apart_on_thinner_axis() {
        let mut engine = FrameEngine::new(viewport());
        let (root, buttons) = two_buttons_tree(&mut engine, [(40.0, 20.0), (20.0, 20.0)]);
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let pushes = engine.slop_push_offsets(root).unwrap();
        assert_eq!(
            pushes.get(&buttons[0]),
            Some(&[-1.0, 0.0]),
            "左侧热区负向推 1px"
        );
        assert_eq!(
            pushes.get(&buttons[1]),
            Some(&[1.0, 0.0]),
            "右侧热区正向推 1px"
        );
    }

    // E-M10b:推挤后两热区不再相交。
    #[test]
    fn pushed_slop_zones_no_longer_overlap() {
        let mut engine = FrameEngine::new(viewport());
        let (root, buttons) = two_buttons_tree(&mut engine, [(20.0, 20.0), (20.0, 20.0)]);
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let ra = engine.slop_rect_pushed(buttons[0], root).unwrap();
        let rb = engine.slop_rect_pushed(buttons[1], root).unwrap();
        let overlaps = ra.x < rb.x + rb.width
            && rb.x < ra.x + ra.width
            && ra.y < rb.y + rb.height
            && rb.y < ra.y + ra.height;
        assert!(!overlaps, "推挤后热区应分离:ra={ra:?} rb={rb:?}");
    }

    // E-M10b:原重叠区内的点位,推挤后改归属被推开的另一按钮。
    #[test]
    fn hit_in_pushed_zone_routes_to_pushed_node() {
        let mut engine = FrameEngine::new(viewport());
        let (root, buttons) = two_buttons_tree(&mut engine, [(40.0, 20.0), (20.0, 20.0)]);
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        // x=40.5:未推挤时落在按钮 A 的热区(右缘 42);推挤后 A 右缘 39、
        // B 左缘 39,该点只属于 B。
        let hit = engine
            .hit_test_scrolled(root, Point { x: 40.5, y: 10.0 })
            .unwrap();
        assert_eq!(hit, Some(buttons[1]), "推挤后应命中 B 而非先序 A");
    }

    // E-M10b:达标尺寸(30×30)兄弟无碰撞,推挤表为空。
    #[test]
    fn healthy_spacing_yields_zero_offsets() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _) = two_buttons_tree(&mut engine, [(30.0, 30.0), (30.0, 30.0)]);
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        assert!(
            engine.slop_push_offsets(root).unwrap().is_empty(),
            "无碰撞不应产生推挤偏移"
        );
    }

    #[test]
    fn slop_overlaps_empty_when_targets_meet_threshold() {
        let mut engine = FrameEngine::new(viewport());
        let (root, buttons) = {
            let r = engine.tree.create_node();
            engine.styles.insert(
                r,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(200.0),
                        height: forma_layout::Dimension::length(60.0),
                    },
                    ..forma_layout::Style::default()
                },
            );
            let mut bs = Vec::new();
            for (index, (w, h)) in [(30.0, 30.0), (30.0, 30.0)].into_iter().enumerate() {
                let b = engine.tree.create_node();
                engine.tree.insert_child(r, b, InsertPos::Append).unwrap();
                engine.styles.insert(
                    b,
                    forma_layout::Style {
                        size: forma_layout::Size {
                            width: forma_layout::Dimension::length(w),
                            height: forma_layout::Dimension::length(h),
                        },
                        ..forma_layout::Style::default()
                    },
                );
                engine
                    .ax
                    .register(b, Role::Button, format!("按钮{}", index + 1))
                    .unwrap();
                bs.push(b);
            }
            (r, bs)
        };
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let _ = buttons;
        assert!(
            engine.hit_slop_overlaps(root).unwrap().is_empty(),
            "达标热区紧邻但不相交,不报重叠"
        );
    }

    fn key_input(key: Key, shift: bool) -> EngineInput {
        EngineInput {
            event_type: EventType::KeyDown,
            source: InputSource::Human,
            at: forma_layout::Point { x: 0.0, y: 0.0 },
            delta: 0.0,
            key: Some(key),
            shift,
        }
    }

    // M6 §2.2-4:Tab 按文档序前进,末个回绕到首个;Shift+Tab 反向。
    #[test]
    fn tab_traverses_focusables_in_document_order_and_wraps() {
        let mut engine = FrameEngine::new(viewport());
        let (root, buttons) = three_button_tree(&mut engine);
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();

        engine
            .tick_with_inputs(&graph, root, &[key_input(Key::Tab, false)])
            .unwrap();
        assert_eq!(
            engine.ax.focus(),
            Some(buttons[0]),
            "首个焦点为文档序第一个"
        );
        engine
            .tick_with_inputs(&graph, root, &[key_input(Key::Tab, false)])
            .unwrap();
        engine
            .tick_with_inputs(&graph, root, &[key_input(Key::Tab, false)])
            .unwrap();
        assert_eq!(engine.ax.focus(), Some(buttons[2]));
        engine
            .tick_with_inputs(&graph, root, &[key_input(Key::Tab, false)])
            .unwrap();
        assert_eq!(engine.ax.focus(), Some(buttons[0]), "末尾回绕到首个");
        engine
            .tick_with_inputs(&graph, root, &[key_input(Key::Tab, true)])
            .unwrap();
        assert_eq!(engine.ax.focus(), Some(buttons[2]), "Shift+Tab 反向回绕");
    }

    // M6:Enter 对焦点节点派发 Click(键盘激活),监听器恰触发一次。
    #[test]
    fn enter_dispatches_click_to_focused_node() {
        let mut engine = FrameEngine::new(viewport());
        let (root, buttons) = three_button_tree(&mut engine);
        engine.ax.set_focus(Some(buttons[1])).unwrap();
        let hits = Rc::new(RefCell::new(0u32));
        let sink = hits.clone();
        engine
            .bus
            .add_listener(
                buttons[1],
                EventType::Click,
                forma_kernel::EventPhase::Target,
                move |_ev| {
                    *sink.borrow_mut() += 1;
                },
            )
            .unwrap();
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        engine
            .tick_with_inputs(&graph, root, &[key_input(Key::Enter, false)])
            .unwrap();
        assert_eq!(*hits.borrow(), 1);
    }

    // M6:P5 对焦点交互节点绘制 2px 聚焦环(四边条,颜色 focus_ring_color)。
    #[test]
    fn focus_ring_drawn_for_focused_interactive_node() {
        let mut engine = FrameEngine::new(viewport());
        let (root, buttons) = three_button_tree(&mut engine);
        engine.ax.set_focus(Some(buttons[0])).unwrap();
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let scene = engine.record_scene(root).unwrap();
        let ring = engine.focus_ring_color;
        let bars: Vec<_> = scene
            .items
            .iter()
            .filter_map(|item| match item {
                SceneItem::Rect { rect, rgba, .. } if *rgba == ring => Some(*rect),
                _ => None,
            })
            .collect();
        assert_eq!(bars.len(), 4, "四边各一条聚焦环");
        for bar in bars {
            assert!(
                (bar.width - 2.0).abs() < f32::EPSILON || (bar.height - 2.0).abs() < f32::EPSILON,
                "环条 2px: {bar:?}"
            );
        }
    }

    // 文本 M4b:选区覆盖在字形之后绘制,颜色独立于焦点环。
    #[test]
    fn text_selection_draws_overlay_after_glyphs() {
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        });
        let graph = ReactiveGraph::new();
        let root = engine.tree.create_node();
        let text = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, text, forma_kernel::InsertPos::Append)
            .unwrap();
        engine.styles.insert(
            root,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(480.0),
                    height: Dimension::length(320.0),
                },
                ..forma_layout::Style::default()
            },
        );
        engine.styles.insert(
            text,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::auto(),
                },
                ..forma_layout::Style::default()
            },
        );
        engine.set_leaf_text(text, "selected text", 14.0, 400, None);
        engine.colors.insert(text, [24, 24, 27, 255]);
        engine.set_text_selection(text, 0, 8);
        engine.tick(&graph, root).unwrap();
        let scene = engine.record_scene(root).unwrap();
        let glyph_pos = scene
            .items
            .iter()
            .position(|item| matches!(item, SceneItem::Path { .. }))
            .expect("字形路径存在");
        let overlay_pos = scene
            .items
            .iter()
            .position(|item| {
                matches!(item, SceneItem::Rect { rgba, .. } if *rgba == engine.selection_color)
            })
            .expect("选区覆盖存在");
        assert!(
            overlay_pos > glyph_pos,
            "选区覆盖必须在字形之后绘制: glyph={glyph_pos} overlay={overlay_pos}"
        );
    }

    // 文本 M4c:光标矩形绘制在字形之后,颜色取 caret_color(默认墨色)。
    #[test]
    fn text_caret_draws_after_glyphs() {
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        });
        let graph = ReactiveGraph::new();
        let root = engine.tree.create_node();
        let text = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, text, forma_kernel::InsertPos::Append)
            .unwrap();
        engine.styles.insert(
            root,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(480.0),
                    height: Dimension::length(320.0),
                },
                ..forma_layout::Style::default()
            },
        );
        engine.styles.insert(
            text,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::auto(),
                },
                ..forma_layout::Style::default()
            },
        );
        engine.set_leaf_text(text, "caret text", 14.0, 400, None);
        engine.colors.insert(text, [24, 24, 27, 255]);
        engine.set_text_caret(text, 3);
        engine.tick(&graph, root).unwrap();
        let scene = engine.record_scene(root).unwrap();
        let glyph_pos = scene
            .items
            .iter()
            .position(|item| matches!(item, SceneItem::Path { .. }))
            .expect("字形路径存在");
        let caret_pos = scene
            .items
            .iter()
            .position(
                |item| matches!(item, SceneItem::Rect { rgba, .. } if *rgba == engine.caret_color),
            )
            .expect("光标矩形存在");
        assert!(
            caret_pos > glyph_pos,
            "光标必须在字形之后绘制: glyph={glyph_pos} caret={caret_pos}"
        );
    }

    // 详设 §7-1/2:tick 走完主链产出报告;固定树首轮即收敛(轮数 ≥1 且 ≤4)。
    // §4.4 两遍测量:row 内长文本按 MinContent 收缩,最终宽度下折行高度被重测,
    // 不再以单行高度占位(否则与下一行重叠 / 撑破容器)。
    #[test]
    fn long_text_in_row_shrinks_and_wraps_instead_of_overflowing() {
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        });
        let graph = ReactiveGraph::new();
        let root = engine.tree.create_node();
        let text = engine.tree.create_node();
        let button = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, text, forma_kernel::InsertPos::Append)
            .unwrap();
        engine
            .tree
            .insert_child(root, button, forma_kernel::InsertPos::Append)
            .unwrap();
        engine.styles.insert(
            root,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(300.0),
                    height: Dimension::auto(),
                },
                flex_direction: forma_layout::FlexDirection::Row,
                ..forma_layout::Style::default()
            },
        );
        engine.styles.insert(
            text,
            forma_layout::Style {
                flex_shrink: 1.0,
                ..forma_layout::Style::default()
            },
        );
        engine.styles.insert(
            button,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(90.0),
                    height: Dimension::length(32.0),
                },
                flex_shrink: 0.0,
                ..forma_layout::Style::default()
            },
        );
        engine.set_leaf_text(
            text,
            "这是一段很长的中文说明文字用来验证行内收缩后换行高度是否被重新测量而不是按单行占位",
            14.0,
            400,
            None,
        );
        engine.tick(&graph, root).unwrap();
        let text_layout = engine.cache.final_layout(text).unwrap();
        let root_layout = engine.cache.final_layout(root).unwrap();
        assert!(
            text_layout.size.width <= 210.5,
            "文本必须收缩到按钮之外的空间,实际 {}",
            text_layout.size.width
        );
        assert!(
            text_layout.size.height > 40.0,
            "多行文本高度必须重测,实际 {}",
            text_layout.size.height
        );
        assert!(
            text_layout.location.x + text_layout.size.width <= root_layout.size.width + 0.5,
            "文本右缘不得溢出 row"
        );
    }

    // 定宽 column 内长文本:布局高度 = 折行后高度(多行),而非单行。
    #[test]
    fn long_text_in_fixed_width_column_gets_wrapped_height() {
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        });
        let graph = ReactiveGraph::new();
        let root = engine.tree.create_node();
        let text = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, text, forma_kernel::InsertPos::Append)
            .unwrap();
        engine.styles.insert(
            root,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::auto(),
                },
                flex_direction: forma_layout::FlexDirection::Column,
                ..forma_layout::Style::default()
            },
        );
        engine.set_leaf_text(
            text,
            "这是一段很长的中文说明文字用来验证定宽列内文本按折行高度占位而不是按单行高度",
            14.0,
            400,
            None,
        );
        engine.tick(&graph, root).unwrap();
        let text_layout = engine.cache.final_layout(text).unwrap();
        let root_layout = engine.cache.final_layout(root).unwrap();
        assert!(
            text_layout.size.height > 40.0,
            "定宽列内文本应为多行高度,实际 {}",
            text_layout.size.height
        );
        assert!(
            (root_layout.size.height - text_layout.size.height).abs() < 1.0,
            "列高度应包住文本折行高度"
        );
    }

    #[test]
    fn tick_drives_phases_and_converges_within_cap() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();

        let r1 = engine.tick(&graph, root).unwrap();
        assert_eq!(r1.frame, 0);
        assert!(
            (1..=4).contains(&r1.layout_passes),
            "首轮轮数 {}",
            r1.layout_passes
        );
        assert!(r1.compact_diff.is_none(), "首帧无前快照无 Diff");

        let r2 = engine.tick(&graph, root).unwrap();
        assert_eq!(r2.frame, 1);
        assert!(r2.compact_diff.is_some(), "次帧有前快照产 Diff 槽位");
        assert_eq!(
            r2.compact_rendered, r1.compact_rendered,
            "树未变快照逐位一致"
        );
    }

    // M-10(PHASE-8-INCREMENTAL-PAINT-M3 §3):干净帧跳过全树录制,复用上一帧场景。
    #[test]
    fn clean_tree_reuses_previous_scene_without_rerecording() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let r1 = engine.tick(&graph, root).unwrap();
        assert!(!r1.scene_reused, "首帧必须全量录制");
        let r2 = engine.tick(&graph, root).unwrap();
        assert!(r2.scene_reused, "干净帧应复用上一帧场景");
        assert_eq!(r2.scene_items, r1.scene_items, "复用帧场景项数不变");
    }

    #[test]
    fn dirty_mark_forces_full_scene_rerecord() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        engine
            .tree
            .propagate_dirty(root, forma_kernel::DirtyFlags::PAINT)
            .unwrap();
        let r2 = engine.tick(&graph, root).unwrap();
        assert!(!r2.scene_reused, "脏标记必须触发全量重录");
    }

    #[test]
    fn viewport_resize_forces_full_scene_rerecord() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        engine
            .set_viewport(Size {
                width: 320.0,
                height: 240.0,
            })
            .unwrap();
        let r2 = engine.tick(&graph, root).unwrap();
        assert!(!r2.scene_reused, "视口变化必须触发全量重录");
    }

    #[test]
    fn reused_scene_equals_fully_recorded_scene() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let r2 = engine.tick(&graph, root).unwrap();
        assert!(r2.scene_reused);
        let golden = engine.record_scene(root).unwrap();
        assert_eq!(
            r2.scene_items as usize,
            golden.items.len(),
            "复用帧与全量录制逐项等价(项数口径)"
        );
    }
    // AX-M12:语义容器进紧凑锚点(规范 §7.3 样例的列表条目),矩形仍只属于交互角色。
    #[test]
    fn p7_publishes_semantic_container_anchor_without_rect() {
        let mut engine = FrameEngine::new(viewport());
        let (root, buttons) = three_button_tree(&mut engine);
        engine.ax.register(root, Role::List, "按钮列表").unwrap();
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let report = engine.tick(&graph, root).unwrap();
        let snapshot = engine.compact_snapshot();
        assert_eq!(snapshot.selected, 4, "容器 + 三个按钮");
        let list = &snapshot.nodes[0];
        assert_eq!(list.node, root);
        assert_eq!(list.role, Role::List);
        assert_eq!(list.hit_rect, None, "语义容器不带矩形");
        assert!(!list.focusable, "语义容器不可聚焦");
        let rendered = snapshot.render();
        assert!(
            // AX-M13 起列表容器另带条目数(本例三个按钮即三个语义子项)。
            rendered.contains("\"@e1\": { role: listbox, name: \"按钮列表\", count: 3 }"),
            "{rendered}"
        );
        let button = snapshot
            .nodes
            .iter()
            .find(|entry| entry.node == buttons[0])
            .unwrap();
        assert_eq!(button.hit_rect, Some([0, 0, 50, 30]));
        assert_eq!(rendered, report.compact_rendered);
    }

    // E-M12u:P7 布局矩形自动发布——语义条目携带与 hit_rect 同源的取整矩形。
    #[test]
    fn p7_publishes_layout_rect_to_semantic_entry() {
        let mut engine = FrameEngine::new(viewport());
        let (root, buttons) = three_button_tree(&mut engine);
        let graph = forma_kernel::ReactiveGraph::new();
        let _ = graph.owner();
        engine.tick(&graph, root).unwrap();
        let entry = engine
            .ax
            .entries()
            .find(|(node, _)| *node == buttons[0])
            .unwrap()
            .1;
        let layout = engine.cache.final_layout(buttons[0]).unwrap();
        let expected = forma_kernel::Rect {
            x: layout.location.x.round(),
            y: layout.location.y.round(),
            width: layout.size.width.round(),
            height: layout.size.height.round(),
        };
        assert_eq!(entry.rect, Some(expected));
    }

    // E-M12u:布局稳定的下一帧不产生几何增量(不洪泛 AccessKit 重推)。
    #[test]
    fn p7_stable_geometry_produces_no_increment() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _) = three_button_tree(&mut engine);
        let graph = forma_kernel::ReactiveGraph::new();
        let _ = graph.owner();
        engine.tick(&graph, root).unwrap();
        // 首帧几何发布后清空增量;第二帧布局未变,不应再产生变更。
        let _ = engine.ax.take_tree_update();
        engine.tick(&graph, root).unwrap();
        assert!(
            engine.ax.take_tree_update().is_none(),
            "布局未变不应产生语义增量"
        );
    }

    // AX-M11 §4:帧末快照的 hit_rect 等于取整后布局盒,且 P7 发布与投影函数同源。
    #[test]
    fn p7_hit_rect_matches_final_layout() {
        let mut engine = FrameEngine::new(viewport());
        let (root, buttons) = three_button_tree(&mut engine);
        let graph = forma_kernel::ReactiveGraph::new();
        let _ = graph.owner();
        let report = engine.tick(&graph, root).unwrap();
        let layout = engine.cache.final_layout(buttons[0]).unwrap();
        let expected = [
            layout.location.x.round() as i32,
            layout.location.y.round() as i32,
            layout.size.width.round() as i32,
            layout.size.height.round() as i32,
        ];
        assert_eq!(expected, [0, 0, 50, 30]);
        assert_eq!(engine.hit_rect(buttons[0]), Some(expected));
        assert_eq!(engine.hit_rect(root), Some([0, 0, 160, 120]));
        let line = report
            .compact_rendered
            .lines()
            .find(|line| line.contains("按钮1"))
            .expect("按钮1 入快照");
        assert!(line.contains("hit_rect: [0, 0, 50, 30]"), "{line}");
        let snapshot = engine.compact_snapshot();
        assert_eq!(snapshot.render(), report.compact_rendered);
        let entry = snapshot
            .nodes
            .iter()
            .find(|e| e.node == buttons[2])
            .unwrap();
        assert_eq!(entry.hit_rect, Some([100, 0, 50, 30]));
        let orphan = engine.tree.create_node();
        assert_eq!(engine.hit_rect(orphan), None, "未布局节点无矩形");
    }

    #[test]
    fn p7_publishes_container_count_and_selection() {
        let mut engine = FrameEngine::new(viewport());
        let (root, buttons) = three_button_tree(&mut engine);
        engine.ax.register(root, Role::List, "按钮列表").unwrap();
        engine
            .ax
            .update_states(buttons[1], forma_kernel::AxStates::SELECTED)
            .unwrap();
        let graph = forma_kernel::ReactiveGraph::new();
        let _ = graph.owner();
        let report = engine.tick(&graph, root).unwrap();
        assert!(
            report.compact_rendered.contains(
                "\"@e1\": { role: listbox, name: \"按钮列表\", count: 3, selected: \"@e3\" }"
            ),
            "{}",
            report.compact_rendered
        );
        // 下钻视图与全量视图共用全局 eid 与同一个投影函数。
        let scoped = forma_kernel::compact::render_compact_from(
            &engine.tree,
            &engine.ax,
            Some(root),
            |_| None,
        );
        let scoped = scoped.render();
        assert!(
            scoped.starts_with("nodes: # 仅输出交互与语义锚点(共 4/4 节点;root=\"@e1\")"),
            "{scoped}"
        );
        assert!(scoped.contains("count: 3, selected: \"@e3\""), "{scoped}");
    }

    // AX-M11 §4:锚点位移(行首插入占位块)后,矩形随布局更新并进 Diff 的 changed。
    #[test]
    fn layout_shift_marks_anchor_changed() {
        let mut engine = FrameEngine::new(viewport());
        let (root, buttons) = three_button_tree(&mut engine);
        let graph = forma_kernel::ReactiveGraph::new();
        let _ = graph.owner();
        engine.tick(&graph, root).unwrap();
        assert_eq!(engine.hit_rect(buttons[2]), Some([100, 0, 50, 30]));

        let spacer = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, spacer, InsertPos::At(0))
            .unwrap();
        engine.styles.insert(
            spacer,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: Dimension::length(10.0),
                    height: Dimension::length(30.0),
                },
                ..forma_layout::Style::default()
            },
        );
        let report = engine.tick(&graph, root).unwrap();
        assert_eq!(engine.hit_rect(buttons[2]), Some([110, 0, 50, 30]));
        let diff = report.compact_diff.expect("次帧携带 Diff");
        assert!(
            diff.contains("~ \"@e3\": { role: button, name: \"按钮3\", hit_rect: [110, 0, 50, 30], focusable: true }"),
            "{diff}"
        );
    }

    // 详设 §7-5:P2 登记交互节点后,连续两帧无变化 → 快照一致且 Diff 无差异行。
    #[test]
    fn compact_diff_stable_between_identical_frames() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        engine.ax.register(root, Role::Button, "OK").unwrap();

        let graph = forma_kernel::ReactiveGraph::new();
        let _ = graph.owner();
        let r1 = engine.tick(&graph, root).unwrap();
        let r2 = engine.tick(&graph, root).unwrap();
        assert_eq!(r2.compact_rendered, r1.compact_rendered);
        let d = r2.compact_diff.unwrap_or_default();
        assert!(!d.contains('+'), "无变化 Diff 不含新增行: {d}");
    }

    // 详设 §7-4:帧末写守卫已解除(§4.1 禁写窗口 P3..=帧末)。
    #[test]
    fn tick_clears_write_guard_at_frame_end() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = forma_kernel::ReactiveGraph::new();
        let owner = graph.owner();
        let signal = owner.signal(1u32).unwrap();

        engine.tick(&graph, root).unwrap();
        // 帧外(P0 前)写业务 Signal 合法。
        signal.set(2).unwrap();
    }

    // 详设 §8/E-M2:P0 指针输入经 hit_test 定目标,目标段监听器恰触发一次。
    #[test]
    fn pointer_input_hits_child_and_dispatches_target_listener() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let b = engine.tree.children(root).unwrap()[1];
        let hits = Rc::new(RefCell::new(0u32));
        let sink = hits.clone();
        engine
            .bus
            .add_listener(
                b,
                EventType::Click,
                forma_kernel::EventPhase::Target,
                move |_ev| {
                    *sink.borrow_mut() += 1;
                },
            )
            .unwrap();

        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        // P0 派发基于上一帧布局(用户所见画面):预热一帧建立布局缓存。
        engine.tick(&graph, root).unwrap();
        *hits.borrow_mut() = 0;
        // taffy 0.9 默认子流:a 左 (0..50),b 右 (50..100)。
        let report = engine
            .tick_with_inputs(
                &graph,
                root,
                &[EngineInput {
                    event_type: EventType::Click,
                    source: InputSource::Human,
                    at: Point { x: 60.0, y: 10.0 },
                    delta: 0.0,
                    key: None,
                    shift: false,
                }],
            )
            .unwrap();
        assert_eq!(report.frame, 1, "预热帧后本帧 frame=1");
        // R-M3:输入帧不改布局输入,重排被跳过(命中用上一帧布局缓存)。
        assert_eq!(report.layout_passes, 0);
        assert_eq!(*hits.borrow(), 1, "P0 派发恰触发一次目标段监听器");
    }

    // EI-07:破坏性意图节点上默认 Enter 被内核拦截,不计点击、计数出报告。
    #[test]
    fn destructive_intent_blocks_default_enter_and_counts() {
        let mut engine = FrameEngine::new(viewport());
        let (root, buttons) = three_button_tree(&mut engine);
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        engine.ax.set_focus(Some(buttons[0])).unwrap();
        engine
            .action_intents
            .insert(buttons[0], ActionIntent::Destructive);
        let hits = Rc::new(RefCell::new(0u32));
        let sink = hits.clone();
        engine
            .bus
            .add_listener(
                buttons[0],
                EventType::Click,
                forma_kernel::EventPhase::Bubble,
                move |_ev| {
                    *sink.borrow_mut() += 1;
                },
            )
            .unwrap();
        let report = engine
            .tick_with_inputs(&graph, root, &[key_input(Key::Enter, false)])
            .unwrap();
        assert_eq!(*hits.borrow(), 0, "破坏性意图禁止默认 Enter 提交");
        assert_eq!(report.blocked_actions, 1, "拦截计数入报告");
        // Space 同样被拦。
        let report = engine
            .tick_with_inputs(&graph, root, &[key_input(Key::Space, false)])
            .unwrap();
        assert_eq!(*hits.borrow(), 0);
        assert_eq!(report.blocked_actions, 1);
    }

    // 带内联文本标签的按钮树:标签叶挂在第一个按钮下(对拍 M6 的真实表单形态)。
    fn tree_with_labeled_button(engine: &mut FrameEngine) -> (NodeId, NodeId, NodeId) {
        let (root, buttons) = three_button_tree(engine);
        let label = engine.tree.create_node();
        engine
            .tree
            .insert_child(buttons[0], label, InsertPos::Append)
            .unwrap();
        engine.styles.insert(
            label,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(40.0),
                    height: forma_layout::Dimension::length(20.0),
                },
                ..forma_layout::Style::default()
            },
        );
        engine.set_leaf_text(label, "删除", 14.0, 400, Some(20.0));
        (root, buttons[0], label)
    }

    // 对拍 M6 暴露的缺陷:带内联标签的按钮上,空格是激活而非往标签里输入。
    #[test]
    fn space_on_labeled_button_activates_and_keeps_label() {
        let mut engine = FrameEngine::new(viewport());
        let (root, button, label) = tree_with_labeled_button(&mut engine);
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        engine.ax.set_focus(Some(button)).unwrap();
        let hits = Rc::new(RefCell::new(0u32));
        let sink = hits.clone();
        engine
            .bus
            .add_listener(
                button,
                EventType::Click,
                forma_kernel::EventPhase::Bubble,
                move |_ev| {
                    *sink.borrow_mut() += 1;
                },
            )
            .unwrap();
        let report = engine
            .tick_with_inputs(&graph, root, &[key_input(Key::Space, false)])
            .unwrap();
        assert_eq!(*hits.borrow(), 1, "空格激活带内联标签的按钮");
        assert_eq!(report.blocked_actions, 0);
        assert_eq!(
            engine.leaf_texts.get(&label).unwrap().content,
            "删除",
            "按钮标签不是编辑目标"
        );
    }

    // EI-07 在带内联标签的按钮上同样生效:空格被拦,标签保持原样。
    #[test]
    fn destructive_intent_blocks_space_on_labeled_button() {
        let mut engine = FrameEngine::new(viewport());
        let (root, button, label) = tree_with_labeled_button(&mut engine);
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        engine.ax.set_focus(Some(button)).unwrap();
        engine
            .action_intents
            .insert(button, ActionIntent::Destructive);
        let report = engine
            .tick_with_inputs(&graph, root, &[key_input(Key::Space, false)])
            .unwrap();
        assert_eq!(report.blocked_actions, 1, "破坏性意图禁止默认 Space 提交");
        assert_eq!(engine.leaf_texts.get(&label).unwrap().content, "删除");
    }

    // P7 意图镜像:帧末与引擎意图表一致,非默认值进入 @eN 快照,缺省复位为 Primary。
    #[test]
    fn p7_publishes_intent_mirror_and_resets_default() {
        let mut engine = FrameEngine::new(viewport());
        let (root, buttons) = three_button_tree(&mut engine);
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        assert_eq!(
            engine.ax.action_intent(buttons[0]),
            Ok(ActionIntent::Primary),
            "未声明意图时镜像为默认"
        );
        engine
            .action_intents
            .insert(buttons[0], ActionIntent::Destructive);
        let report = engine.tick(&graph, root).unwrap();
        assert_eq!(
            engine.ax.action_intent(buttons[0]),
            Ok(ActionIntent::Destructive)
        );
        let line = report
            .compact_rendered
            .lines()
            .find(|line| line.contains("按钮1"))
            .expect("按钮1 入快照");
        assert!(line.contains("intent: destructive"), "{line}");
        engine.action_intents.clear();
        engine.tick(&graph, root).unwrap();
        assert_eq!(
            engine.ax.action_intent(buttons[0]),
            Ok(ActionIntent::Primary),
            "意图表清空后镜像复位默认"
        );
    }

    // EI-07 对照:Primary 意图的默认 Enter 激活不受影响。
    #[test]
    fn primary_intent_keeps_default_enter_activation() {
        let mut engine = FrameEngine::new(viewport());
        let (root, buttons) = three_button_tree(&mut engine);
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        engine.ax.set_focus(Some(buttons[1])).unwrap();
        engine
            .action_intents
            .insert(buttons[1], ActionIntent::Primary);
        let hits = Rc::new(RefCell::new(0u32));
        let sink = hits.clone();
        engine
            .bus
            .add_listener(
                buttons[1],
                EventType::Click,
                forma_kernel::EventPhase::Bubble,
                move |_ev| {
                    *sink.borrow_mut() += 1;
                },
            )
            .unwrap();
        let report = engine
            .tick_with_inputs(&graph, root, &[key_input(Key::Enter, false)])
            .unwrap();
        assert_eq!(*hits.borrow(), 1, "主操作 Enter 正常激活");
        assert_eq!(report.blocked_actions, 0);
    }

    // EI-07:拦截只针对默认键盘提交;显式指针点击仍可到达监听器(进入确认流程)。
    #[test]
    fn pointer_click_on_destructive_intent_still_reaches_listener() {
        let mut engine = FrameEngine::new(viewport());
        let (root, buttons) = three_button_tree(&mut engine);
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        engine
            .action_intents
            .insert(buttons[0], ActionIntent::Destructive);
        let hits = Rc::new(RefCell::new(0u32));
        let sink = hits.clone();
        engine
            .bus
            .add_listener(
                buttons[0],
                EventType::Click,
                forma_kernel::EventPhase::Target,
                move |_ev| {
                    *sink.borrow_mut() += 1;
                },
            )
            .unwrap();
        let at = forma_layout::Point { x: 25.0, y: 15.0 };
        let report = engine
            .tick_with_inputs(
                &graph,
                root,
                &[
                    EngineInput {
                        event_type: EventType::PointerDown,
                        source: InputSource::Human,
                        at,
                        delta: 0.0,
                        key: None,
                        shift: false,
                    },
                    EngineInput {
                        event_type: EventType::PointerUp,
                        source: InputSource::Human,
                        at,
                        delta: 0.0,
                        key: None,
                        shift: false,
                    },
                ],
            )
            .unwrap();
        assert_eq!(*hits.borrow(), 1, "显式点击不受默认提交拦截");
        assert_eq!(report.blocked_actions, 0);
    }

    // 平台惯例:pointerup 后引擎补派 click(浏览器同目标 click 语义)。
    #[test]
    fn pointer_up_synthesizes_click_on_same_target() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let b = engine.tree.children(root).unwrap()[1];
        let clicks = Rc::new(RefCell::new(0u32));
        let sink = clicks.clone();
        engine
            .bus
            .add_listener(
                b,
                EventType::Click,
                forma_kernel::EventPhase::Target,
                move |_ev| {
                    *sink.borrow_mut() += 1;
                },
            )
            .unwrap();

        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        *clicks.borrow_mut() = 0;
        engine
            .tick_with_inputs(
                &graph,
                root,
                &[EngineInput {
                    event_type: EventType::PointerUp,
                    source: InputSource::Human,
                    at: Point { x: 60.0, y: 10.0 },
                    delta: 0.0,
                    key: None,
                    shift: false,
                }],
            )
            .unwrap();
        assert_eq!(*clicks.borrow(), 1, "pointerup 合成 click 触发一次监听器");
    }

    // 详设 §8/EI-07:审批盾保护节点拒绝 Agent 合成输入,帧被熔断。
    #[test]
    fn agent_click_on_protected_node_is_blocked() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let b = engine.tree.children(root).unwrap()[1];
        engine.bus.arm_approval_shield([b]);

        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        // 预热一帧建立布局缓存(P0 hit_test 依赖上一帧布局)。
        engine.tick(&graph, root).unwrap();
        let result = engine.tick_with_inputs(
            &graph,
            root,
            &[EngineInput {
                event_type: EventType::Click,
                source: InputSource::Agent,
                at: Point { x: 60.0, y: 10.0 },
                delta: 0.0,
                key: None,
                shift: false,
            }],
        );
        assert!(result.is_err(), "Agent 对受保护节点的合成输入应被拒");
    }
    // ADR-007:溢出裁剪沿祖先求交,滚动偏移只平移子树。
    #[test]
    fn scroll_offset_translates_and_clips_subtree() {
        let mut engine = FrameEngine::new(viewport());
        let root = engine.tree.create_node();
        let container = engine.tree.create_node();
        let child_a = engine.tree.create_node();
        let child_b = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, container, InsertPos::Append)
            .unwrap();
        engine
            .tree
            .insert_child(container, child_a, InsertPos::Append)
            .unwrap();
        engine
            .tree
            .insert_child(container, child_b, InsertPos::Append)
            .unwrap();
        for id in [root, container] {
            engine.styles.insert(
                id,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(200.0),
                        height: forma_layout::Dimension::length(if id == root {
                            200.0
                        } else {
                            100.0
                        }),
                    },
                    flex_direction: forma_layout::FlexDirection::Column,
                    ..forma_layout::Style::default()
                },
            );
        }
        for id in [child_a, child_b] {
            engine.styles.insert(
                id,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(200.0),
                        height: forma_layout::Dimension::length(80.0),
                    },
                    flex_shrink: 0.0,
                    ..forma_layout::Style::default()
                },
            );
        }
        // 容器定高 100 并裁剪;内容总高 160 溢出。
        engine.styles.insert(
            container,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(200.0),
                    height: forma_layout::Dimension::length(100.0),
                },
                flex_direction: forma_layout::FlexDirection::Column,
                overflow: forma_layout::Point {
                    x: Overflow::Visible,
                    y: Overflow::Hidden,
                },
                ..forma_layout::Style::default()
            },
        );
        engine.colors.insert(container, [200, 200, 200, 255]);
        engine.colors.insert(child_a, [255, 0, 0, 255]);
        engine.colors.insert(child_b, [0, 255, 0, 255]);
        engine.set_scroll_offset(container, 40.0).unwrap();
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();

        let mut items = Vec::new();
        engine
            .collect_scene(root, 0.0, 0.0, None, 1.0, &mut items)
            .unwrap();

        // 容器自身不裁剪(其 clip 来自祖先,无)。
        let container_items: Vec<_> = items
            .iter()
            .filter(|i| matches!(i, SceneItem::Rect { rect, .. } if rect.width == 200.0 && rect.height == 100.0))
            .collect();
        assert!(
            container_items
                .iter()
                .all(|i| matches!(i, SceneItem::Rect { clip: None, .. }))
        );
        // 子项被平移 40 且裁剪到容器盒(200x100 @0,0)。
        let clipped: Vec<_> = items
            .iter()
            .filter_map(|i| match i {
                SceneItem::Rect {
                    rect,
                    clip: Some(c),
                    ..
                } if rect.height == 80.0 => Some((*rect, *c)),
                _ => None,
            })
            .collect();
        assert_eq!(clipped.len(), 2, "两个子项都应带裁剪: {items:?}");
        assert_eq!(clipped[0].0.y, -40.0);
        assert_eq!(clipped[1].0.y, 40.0);
        assert_eq!(clipped[0].1.height, 100.0);
        assert_eq!(clipped[1].1.y, 0.0);
    }
    // 构造可滚动列表:root 200x200,list 200x100 裁剪,两行 200x80 不收缩(内容 160)。
    fn scrollable_list(engine: &mut FrameEngine) -> (NodeId, NodeId, NodeId, NodeId) {
        let root = engine.tree.create_node();
        let list = engine.tree.create_node();
        let row_a = engine.tree.create_node();
        let row_b = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, list, InsertPos::Append)
            .unwrap();
        engine
            .tree
            .insert_child(list, row_a, InsertPos::Append)
            .unwrap();
        engine
            .tree
            .insert_child(list, row_b, InsertPos::Append)
            .unwrap();
        for id in [root, list] {
            engine.styles.insert(
                id,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(200.0),
                        height: forma_layout::Dimension::length(if id == root {
                            200.0
                        } else {
                            100.0
                        }),
                    },
                    flex_direction: forma_layout::FlexDirection::Column,
                    ..forma_layout::Style::default()
                },
            );
        }
        engine.styles.insert(
            list,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(200.0),
                    height: forma_layout::Dimension::length(100.0),
                },
                flex_direction: forma_layout::FlexDirection::Column,
                overflow: forma_layout::Point {
                    x: Overflow::Visible,
                    y: Overflow::Hidden,
                },
                ..forma_layout::Style::default()
            },
        );
        for id in [row_a, row_b] {
            engine.styles.insert(
                id,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(200.0),
                        height: forma_layout::Dimension::length(80.0),
                    },
                    flex_shrink: 0.0,
                    ..forma_layout::Style::default()
                },
            );
        }
        (root, list, row_a, row_b)
    }

    // ADR-007:字形路径按绝对坐标烘焙,滚动偏移必须在 refresh_glyphs 扣减,
    // 否则滚动只移动矩形、文字留在原地。
    #[test]
    fn scroll_offset_translates_glyph_paths() {
        let mut engine = FrameEngine::new(Size {
            width: 200.0,
            height: 200.0,
        });
        let (root, list, row_a, _) = scrollable_list(&mut engine);
        engine.set_leaf_text(row_a, "滚动文字", 14.0, 400, None);
        let graph = forma_kernel::ReactiveGraph::new();
        engine.tick(&graph, root).unwrap();

        let first_y = |engine: &FrameEngine| -> f32 {
            let path = engine
                .glyphs
                .get(&row_a)
                .and_then(|paths| paths.first())
                .expect("row_a 应有字形路径");
            match path.commands.first() {
                Some(forma_kernel::PathCommand::MoveTo(_, y)) => *y,
                _ => panic!("首条指令应为 MoveTo"),
            }
        };
        let before = first_y(&engine);

        engine.set_scroll_offset(list, 40.0).unwrap();
        engine.tick(&graph, root).unwrap();
        let after = first_y(&engine);
        assert!(
            (before - after - 40.0).abs() < 0.01,
            "滚动 40px 后字形应上移 40px:before={before} after={after}"
        );
    }

    // ADR-007 滚动步进:命中容器内任意点 → 最近可滚动祖先;钳制到 [0, 内容高-视口高]。
    #[test]
    fn wheel_scrolls_container_and_clamps_to_extent() {
        let mut engine = FrameEngine::new(Size {
            width: 200.0,
            height: 200.0,
        });
        let (root, list, _, _) = scrollable_list(&mut engine);
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let at = Point { x: 50.0, y: 50.0 };
        assert!(engine.scroll_wheel(root, at, 100.0).unwrap());
        assert_eq!(engine.scroll.get(&list).copied(), Some(60.0));
        assert!(!engine.scroll_wheel(root, at, 100.0).unwrap(), "已到边界");
        assert!(engine.scroll_wheel(root, at, -100.0).unwrap());
        assert_eq!(engine.scroll.get(&list).copied(), Some(0.0));
    }

    // ADR-007 命中平移:滚动后命中按屏幕坐标映射;裁剪区外不命中子树。
    #[test]
    fn hit_test_translates_through_scroll_offsets() {
        let mut engine = FrameEngine::new(Size {
            width: 200.0,
            height: 200.0,
        });
        let (root, list, row_a, row_b) = scrollable_list(&mut engine);
        engine.set_scroll_offset(list, 40.0).unwrap();
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        // 滚动 40:row_a 屏幕 y=-40..40,row_b 40..120(裁到 100)。
        assert_eq!(
            engine
                .hit_test_scrolled(root, Point { x: 50.0, y: 10.0 })
                .unwrap(),
            Some(row_a)
        );
        assert_eq!(
            engine
                .hit_test_scrolled(root, Point { x: 50.0, y: 50.0 })
                .unwrap(),
            Some(row_b)
        );
        // 容器裁剪区外(y=150)→ 不命中列表子树,落回根。
        assert_eq!(
            engine
                .hit_test_scrolled(root, Point { x: 50.0, y: 150.0 })
                .unwrap(),
            Some(root)
        );
    }

    // P0 集成:Wheel 事件走 tick_with_inputs → 目标派发后步进容器偏移。
    #[test]
    fn tick_with_inputs_wheel_scrolls_container() {
        let mut engine = FrameEngine::new(Size {
            width: 200.0,
            height: 200.0,
        });
        let (root, list, _, _) = scrollable_list(&mut engine);
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();
        // 首帧完成布局(命中依赖上一帧布局,P0 先于 P3)。
        engine.tick(&graph, root).unwrap();
        engine
            .tick_with_inputs(
                &graph,
                root,
                &[EngineInput {
                    event_type: EventType::Wheel,
                    source: InputSource::Human,
                    at: Point { x: 50.0, y: 50.0 },
                    delta: 100.0,
                    key: None,
                    shift: false,
                }],
            )
            .unwrap();
        assert_eq!(engine.scroll.get(&list).copied(), Some(60.0));
        engine
            .tick_with_inputs(
                &graph,
                root,
                &[EngineInput {
                    event_type: EventType::Wheel,
                    source: InputSource::Human,
                    at: Point { x: 50.0, y: 50.0 },
                    delta: -100.0,
                    key: None,
                    shift: false,
                }],
            )
            .unwrap();
        assert_eq!(engine.scroll.get(&list).copied(), Some(0.0));
    }

    // 文本 M8.2:可编辑文本叶子(注册为 TextInput 并聚焦),供编辑按键测试。
    fn editable_text(engine: &mut FrameEngine) -> (NodeId, NodeId) {
        let root = engine.tree.create_node();
        engine.styles.insert(
            root,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(200.0),
                    height: forma_layout::Dimension::length(60.0),
                },
                ..forma_layout::Style::default()
            },
        );
        let text = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, text, InsertPos::Append)
            .unwrap();
        engine.styles.insert(
            text,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(200.0),
                    height: forma_layout::Dimension::length(20.0),
                },
                ..forma_layout::Style::default()
            },
        );
        engine.set_leaf_text(text, "ab中c", 14.0, 400, Some(20.0));
        engine.ax.register(text, Role::TextInput, "昵称").unwrap();
        engine.ax.set_focus(Some(text)).unwrap();
        (root, text)
    }

    // 文本 M8.3b:指定初始内容的可编辑叶子。
    fn text_with(engine: &mut FrameEngine, content: &str) -> NodeId {
        let root = engine.tree.create_node();
        let text = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, text, InsertPos::Append)
            .unwrap();
        engine.styles.insert(
            text,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(200.0),
                    height: forma_layout::Dimension::length(20.0),
                },
                ..forma_layout::Style::default()
            },
        );
        engine.set_leaf_text(text, content, 14.0, 400, Some(20.0));
        engine.ax.register(text, Role::TextInput, "输入").unwrap();
        engine.ax.set_focus(Some(text)).unwrap();
        text
    }

    #[test]
    fn text_edit_arrow_keys_move_caret_by_char_boundaries() {
        let mut engine = FrameEngine::new(viewport());
        let (_root, text) = editable_text(&mut engine);
        engine.set_text_caret(text, 1);
        assert!(engine.apply_text_key(text, Key::ArrowRight, false));
        assert_eq!(engine.caret.get(&text).copied(), Some(2));
        engine.apply_text_key(text, Key::ArrowRight, false);
        assert_eq!(engine.caret.get(&text).copied(), Some(5));
        engine.apply_text_key(text, Key::ArrowLeft, false);
        assert_eq!(engine.caret.get(&text).copied(), Some(2));
    }

    #[test]
    fn shift_arrow_extends_selection_from_anchor() {
        let mut engine = FrameEngine::new(viewport());
        let (_root, text) = editable_text(&mut engine);
        engine.set_text_caret(text, 1);
        engine.apply_text_key(text, Key::ArrowRight, true);
        assert_eq!(engine.caret.get(&text).copied(), Some(2));
        assert_eq!(engine.selection.get(&text).copied(), Some((1, 2)));
        engine.apply_text_key(text, Key::ArrowRight, true);
        assert_eq!(engine.selection.get(&text).copied(), Some((1, 5)));
        engine.apply_text_key(text, Key::ArrowRight, false);
        assert_eq!(engine.caret.get(&text).copied(), Some(6));
        assert_eq!(engine.selection.get(&text).copied(), None);
    }

    #[test]
    fn home_and_end_jump_to_text_bounds() {
        let mut engine = FrameEngine::new(viewport());
        let (_root, text) = editable_text(&mut engine);
        engine.apply_text_key(text, Key::End, false);
        assert_eq!(engine.caret.get(&text).copied(), Some(6));
        engine.apply_text_key(text, Key::Home, false);
        assert_eq!(engine.caret.get(&text).copied(), Some(0));
    }

    #[test]
    fn insert_text_replaces_selection_and_advances_caret() {
        let mut engine = FrameEngine::new(viewport());
        let (_root, text) = editable_text(&mut engine);
        engine.set_text_caret(text, 0);
        engine.selection.insert(text, (0, 2));
        assert!(engine.insert_text(text, "X"));
        assert_eq!(engine.leaf_texts.get(&text).unwrap().content, "X中c");
        assert_eq!(engine.caret.get(&text).copied(), Some(1));
        assert_eq!(engine.selection.get(&text).copied(), None);
    }

    #[test]
    fn backspace_deletes_previous_char_at_caret() {
        let mut engine = FrameEngine::new(viewport());
        let (_root, text) = editable_text(&mut engine);
        engine.set_text_caret(text, 5);
        assert!(engine.backspace(text));
        assert_eq!(engine.leaf_texts.get(&text).unwrap().content, "abc");
        assert_eq!(engine.caret.get(&text).copied(), Some(2));
    }

    // 文本 M8.4:多行文本 Enter 插入硬换行(独立撤销步)。
    #[test]
    fn enter_inserts_newline_in_multiline_text() {
        let mut engine = FrameEngine::new(viewport());
        let root = engine.tree.create_node();
        let text = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, text, InsertPos::Append)
            .unwrap();
        engine.styles.insert(
            text,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(200.0),
                    height: forma_layout::Dimension::length(60.0),
                },
                ..forma_layout::Style::default()
            },
        );
        engine.set_leaf_text(text, "ab", 14.0, 400, Some(20.0));
        engine.set_leaf_multiline(text, true);
        engine.ax.register(text, Role::TextInput, "留言").unwrap();
        engine.ax.set_focus(Some(text)).unwrap();
        engine.set_text_caret(text, 2);
        engine
            .tick_with_inputs(&ReactiveGraph::new(), root, &[key_input(Key::Enter, false)])
            .unwrap();
        assert_eq!(engine.leaf_texts.get(&text).unwrap().content, "ab\n");
        assert!(engine.undo_text(text), "换行应可单独撤销");
        assert_eq!(engine.leaf_texts.get(&text).unwrap().content, "ab");
    }

    // 文本 M8.4:文本节点上空格是输入字符,不再触发激活。
    #[test]
    fn space_inserts_space_in_text_node() {
        let mut engine = FrameEngine::new(viewport());
        let node = text_with(&mut engine, "ab");
        engine.set_text_caret(node, 2);
        engine
            .tick_with_inputs(&ReactiveGraph::new(), node, &[key_input(Key::Space, false)])
            .unwrap();
        assert_eq!(engine.leaf_texts.get(&node).unwrap().content, "ab ");
    }

    // 文本 M8.4:组合提交整体作为单个撤销步。
    #[test]
    fn composition_commit_pushes_single_history_entry() {
        let mut engine = FrameEngine::new(viewport());
        let node = text_with(&mut engine, "ab");
        engine.set_text_caret(node, 2);
        assert!(engine.begin_composition(node));
        assert!(engine.update_composition(node, "ni"));
        assert_eq!(engine.leaf_texts.get(&node).unwrap().content, "abni");
        assert!(engine.update_composition(node, "你好"));
        assert_eq!(engine.leaf_texts.get(&node).unwrap().content, "ab你好");
        assert!(engine.commit_composition(node, "你好"));
        assert_eq!(engine.leaf_texts.get(&node).unwrap().content, "ab你好");
        assert_eq!(engine.caret.get(&node).copied(), Some(2 + "你好".len()));
        assert!(engine.undo_text(node), "组合应整体可撤销");
        assert_eq!(engine.leaf_texts.get(&node).unwrap().content, "ab");
    }

    // 文本 M8.4:取消组合还原内容且不产生历史。
    #[test]
    fn composition_cancel_restores_content_without_history() {
        let mut engine = FrameEngine::new(viewport());
        let node = text_with(&mut engine, "ab");
        engine.set_text_caret(node, 2);
        assert!(engine.begin_composition(node));
        assert!(engine.update_composition(node, "预编辑"));
        assert!(engine.cancel_composition(node));
        assert_eq!(engine.leaf_texts.get(&node).unwrap().content, "ab");
        assert_eq!(engine.caret.get(&node).copied(), Some(2));
        assert!(!engine.can_undo_text(node), "取消不应产生撤销步");
    }

    // 文本 M8.4b:焦点在 input 容器上时,组合输入必须下沉到文本叶子。
    #[test]
    fn composition_commits_into_focused_container_leaf() {
        let mut engine = FrameEngine::new(viewport());
        let leaf = text_with(&mut engine, "ab");
        let input = engine.tree.create_node();
        engine
            .tree
            .insert_child(input, leaf, InsertPos::Append)
            .unwrap();
        engine.ax.register(input, Role::TextInput, "昵称").unwrap();
        engine.ax.set_focus(Some(input)).expect("焦点可设");
        engine.set_text_caret(leaf, 2);
        assert!(engine.begin_composition_to_focus());
        assert!(engine.update_composition_to_focus("ni"));
        assert_eq!(engine.leaf_texts.get(&leaf).unwrap().content, "abni");
        assert!(engine.commit_composition_to_focus("你"));
        assert_eq!(engine.leaf_texts.get(&leaf).unwrap().content, "ab你");
    }

    // 文本 M8.4b:undo/redo/backspace *_to_focus 在容器焦点下同样下沉到叶,
    // 与同族 begin/update/commit/insert/apply_text_key 解析口径一致(E9-M2 R2)。
    #[test]
    fn undo_text_to_focus_resolves_container_focus_to_leaf() {
        let mut engine = FrameEngine::new(viewport());
        let leaf = text_with(&mut engine, "ab");
        let input = engine.tree.create_node();
        engine
            .tree
            .insert_child(input, leaf, InsertPos::Append)
            .unwrap();
        engine.ax.register(input, Role::TextInput, "昵称").unwrap();
        engine.ax.set_focus(Some(input)).expect("焦点可设");
        engine.set_text_caret(leaf, 2);
        assert!(engine.insert_text_to_focus("你"));
        assert_eq!(engine.leaf_texts.get(&leaf).unwrap().content, "ab你");
        assert!(engine.undo_text_to_focus(), "undo 必须经容器焦点解析到叶");
        assert_eq!(engine.leaf_texts.get(&leaf).unwrap().content, "ab");
        assert!(engine.redo_text_to_focus(), "redo 必须经容器焦点解析到叶");
        assert_eq!(engine.leaf_texts.get(&leaf).unwrap().content, "ab你");
        assert!(
            engine.backspace_to_focus(),
            "backspace 必须经容器焦点解析到叶"
        );
        assert_eq!(engine.leaf_texts.get(&leaf).unwrap().content, "ab");
    }

    // 文本 M8.4b:容器焦点下空格同样下沉到文本叶子。
    #[test]
    fn space_inserts_into_focused_container_leaf() {
        let mut engine = FrameEngine::new(viewport());
        let leaf = text_with(&mut engine, "ab");
        let input = engine.tree.create_node();
        engine
            .tree
            .insert_child(input, leaf, InsertPos::Append)
            .unwrap();
        engine.ax.register(input, Role::TextInput, "昵称").unwrap();
        engine.ax.set_focus(Some(input)).expect("焦点可设");
        engine.set_text_caret(leaf, 2);
        engine
            .tick_with_inputs(
                &ReactiveGraph::new(),
                input,
                &[key_input(Key::Space, false)],
            )
            .unwrap();
        assert_eq!(engine.leaf_texts.get(&leaf).unwrap().content, "ab ");
    }

    // 文本 M8.4:更新预编辑时原位替换,不累积。
    #[test]
    fn composition_update_replaces_preedit_in_place() {
        let mut engine = FrameEngine::new(viewport());
        let node = text_with(&mut engine, "ab");
        engine.set_text_caret(node, 2);
        assert!(engine.begin_composition(node));
        assert!(engine.update_composition(node, "ni"));
        assert_eq!(engine.leaf_texts.get(&node).unwrap().content, "abni");
        assert!(engine.update_composition(node, "n"));
        assert_eq!(engine.leaf_texts.get(&node).unwrap().content, "abn");
        assert!(engine.commit_composition(node, "你"));
        assert_eq!(engine.leaf_texts.get(&node).unwrap().content, "ab你");
    }

    #[test]
    fn redo_restores_undone_edit() {
        let mut engine = FrameEngine::new(Size {
            width: 100.0,
            height: 50.0,
        });
        let node = text_with(&mut engine, "abc");
        engine.set_text_caret(node, 3);
        assert!(engine.insert_text(node, "d"));
        assert!(engine.undo_text(node), "撤销应成功");
        assert_eq!(engine.leaf_texts.get(&node).unwrap().content, "abc");
        assert!(engine.redo_text(node), "重做应成功");
        assert_eq!(engine.leaf_texts.get(&node).unwrap().content, "abcd");
    }

    #[test]
    fn consecutive_insert_edits_form_single_undo_step() {
        let mut engine = FrameEngine::new(Size {
            width: 100.0,
            height: 50.0,
        });
        let node = text_with(&mut engine, "");
        assert!(engine.insert_text(node, "a"));
        assert!(engine.insert_text(node, "b"));
        assert!(engine.insert_text(node, "c"));
        assert_eq!(engine.leaf_texts.get(&node).unwrap().content, "abc");
        assert!(engine.undo_text(node), "一次撤销应回到空白");
        assert_eq!(engine.leaf_texts.get(&node).unwrap().content, "");
        assert!(!engine.can_undo_text(node), "合并后不应再有第二层撤销");
    }

    #[test]
    fn consecutive_backspaces_merge_into_single_undo_step() {
        let mut engine = FrameEngine::new(Size {
            width: 100.0,
            height: 50.0,
        });
        let node = text_with(&mut engine, "abc");
        engine.set_text_caret(node, 3);
        assert!(engine.backspace(node));
        assert!(engine.backspace(node));
        assert_eq!(engine.leaf_texts.get(&node).unwrap().content, "a");
        assert!(engine.undo_text(node), "连续退格应合并为一步");
        assert_eq!(engine.leaf_texts.get(&node).unwrap().content, "abc");
    }

    #[test]
    fn new_edit_clears_redo_stack() {
        let mut engine = FrameEngine::new(Size {
            width: 100.0,
            height: 50.0,
        });
        let node = text_with(&mut engine, "a");
        engine.set_text_caret(node, 1);
        assert!(engine.insert_text(node, "b"));
        assert!(engine.undo_text(node));
        assert!(engine.can_redo_text(node));
        assert!(engine.insert_text(node, "c"), "新编辑应清空重做栈");
        assert!(!engine.can_redo_text(node));
    }

    #[test]
    fn caret_move_splits_edit_history() {
        let mut engine = FrameEngine::new(Size {
            width: 100.0,
            height: 50.0,
        });
        let node = text_with(&mut engine, "a");
        engine.set_text_caret(node, 1);
        assert!(engine.insert_text(node, "b"), "首步: a→ab");
        engine.set_text_caret(node, 0);
        assert!(engine.insert_text(node, "c"), "第二步: 在开头插入 c");
        assert_eq!(engine.leaf_texts.get(&node).unwrap().content, "cab");
        assert!(engine.undo_text(node), "第一次撤销回到 ab");
        assert_eq!(engine.leaf_texts.get(&node).unwrap().content, "ab");
    }

    #[test]
    fn undo_restores_previous_content_and_caret() {
        let mut engine = FrameEngine::new(viewport());
        let (_root, text) = editable_text(&mut engine);
        engine.set_text_caret(text, 0);
        engine.insert_text(text, "X");
        assert_eq!(engine.leaf_texts.get(&text).unwrap().content, "Xab中c");
        assert!(engine.undo_text(text));
        assert_eq!(engine.leaf_texts.get(&text).unwrap().content, "ab中c");
        assert_eq!(engine.caret.get(&text).copied(), Some(0));
    }

    // 文本 M8.5:带富文本 span 的可编辑叶子。
    fn rich_editable(
        engine: &mut FrameEngine,
        content: &str,
        spans: Vec<forma_layout::LeafSpan>,
    ) -> NodeId {
        let root = engine.tree.create_node();
        let text = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, text, InsertPos::Append)
            .unwrap();
        engine.styles.insert(
            text,
            forma_layout::Style {
                size: forma_layout::Size {
                    width: forma_layout::Dimension::length(200.0),
                    height: forma_layout::Dimension::length(20.0),
                },
                ..forma_layout::Style::default()
            },
        );
        engine.set_leaf_rich_text(text, content, 14.0, 400, None, spans);
        engine.ax.register(text, Role::TextInput, "样式").unwrap();
        engine.ax.set_focus(Some(text)).unwrap();
        text
    }

    fn span(start: u32, end: u32) -> forma_layout::LeafSpan {
        forma_layout::LeafSpan {
            start,
            end,
            weight: 700,
            size: 14.0,
        }
    }

    #[test]
    fn insert_before_span_shifts_offsets() {
        let mut engine = FrameEngine::new(viewport());
        let node = rich_editable(&mut engine, "hello world", vec![span(6, 11)]);
        engine.set_text_caret(node, 0);
        assert!(engine.insert_text(node, "X"));
        let leaf = engine.leaf_texts.get(&node).unwrap();
        assert_eq!(leaf.content, "Xhello world");
        assert_eq!(leaf.spans.len(), 1);
        assert_eq!((leaf.spans[0].start, leaf.spans[0].end), (7, 12));
    }

    #[test]
    fn insert_inside_span_extends_span() {
        let mut engine = FrameEngine::new(viewport());
        let node = rich_editable(&mut engine, "hello world", vec![span(6, 11)]);
        engine.set_text_caret(node, 8);
        assert!(engine.insert_text(node, "AB"));
        let leaf = engine.leaf_texts.get(&node).unwrap();
        assert_eq!(leaf.content, "hello woABrld");
        assert_eq!((leaf.spans[0].start, leaf.spans[0].end), (6, 13));
    }

    #[test]
    fn backspace_before_span_shifts_offsets() {
        let mut engine = FrameEngine::new(viewport());
        let node = rich_editable(&mut engine, "hello world", vec![span(6, 11)]);
        engine.set_text_caret(node, 5);
        assert!(engine.backspace(node));
        let leaf = engine.leaf_texts.get(&node).unwrap();
        assert_eq!(leaf.content, "hell world");
        assert_eq!((leaf.spans[0].start, leaf.spans[0].end), (5, 10));
    }

    #[test]
    fn deleting_selection_inside_span_drops_span() {
        let mut engine = FrameEngine::new(viewport());
        let node = rich_editable(&mut engine, "abcdef", vec![span(2, 4)]);
        engine.set_text_selection(node, 2, 4);
        assert!(engine.backspace(node));
        let leaf = engine.leaf_texts.get(&node).unwrap();
        assert_eq!(leaf.content, "abef");
        assert!(leaf.spans.is_empty(), "整段样式随被删文本一起消失");
    }

    #[test]
    fn undo_restores_spans_and_redo_reapplies() {
        let mut engine = FrameEngine::new(viewport());
        let node = rich_editable(&mut engine, "hello world", vec![span(6, 11)]);
        engine.set_text_caret(node, 0);
        assert!(engine.insert_text(node, "X"));
        assert!(engine.undo_text(node));
        let leaf = engine.leaf_texts.get(&node).unwrap();
        assert_eq!((leaf.spans[0].start, leaf.spans[0].end), (6, 11));
        assert!(engine.redo_text(node));
        let leaf = engine.leaf_texts.get(&node).unwrap();
        assert_eq!((leaf.spans[0].start, leaf.spans[0].end), (7, 12));
    }

    #[test]
    fn composition_commit_migrates_spans() {
        let mut engine = FrameEngine::new(viewport());
        let node = rich_editable(&mut engine, "ab", vec![span(0, 2)]);
        engine.set_text_caret(node, 1);
        assert!(engine.begin_composition(node));
        assert!(engine.update_composition(node, "n"));
        assert!(engine.commit_composition(node, "你"));
        let leaf = engine.leaf_texts.get(&node).unwrap();
        assert_eq!(leaf.content, "a你b");
        assert_eq!(leaf.spans.len(), 1);
        assert_eq!(leaf.spans[0].start, 0);
        assert_eq!(leaf.spans[0].end as usize, leaf.content.len());
    }

    #[test]
    fn p0_arrow_key_updates_caret_on_focused_text_leaf() {
        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(viewport());
        let (root, text) = editable_text(&mut engine);
        engine
            .tick_with_inputs(&graph, root, &[key_input(Key::ArrowRight, false)])
            .unwrap();
        assert_eq!(engine.caret.get(&text).copied(), Some(1));
    }
    // MOTION-M5:入场过渡淡入 + 上移,静止后自动清理,子项继承透明度。
    // motion_active 跟随两张动效表:起过渡/起惯性后为真,步进到静止后为假。
    #[test]
    fn motion_active_reflects_fades_and_inertia() {
        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        engine.tick(&graph, root).unwrap();
        let child = engine.tree.children(root).unwrap()[0];
        assert!(!engine.motion_active());

        engine.begin_enter_transition(child);
        assert!(engine.motion_active());
        for _ in 0..600 {
            engine.step_motion(1.0 / 60.0);
            if !engine.motion_active() {
                break;
            }
        }
        assert!(!engine.motion_active());

        engine.begin_scroll_fling(child, 600.0);
        assert!(engine.motion_active());
        for _ in 0..600 {
            engine.step_motion(1.0 / 60.0);
            if !engine.motion_active() {
                break;
            }
        }
        assert!(!engine.motion_active());
    }

    #[test]
    fn enter_transition_fades_in_and_settles() {
        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        engine.colors.insert(root, [200, 100, 50, 255]);
        engine.tick(&graph, root).unwrap();
        let child = engine.tree.children(root).unwrap()[0];
        engine.colors.insert(child, [255, 0, 0, 255]);
        engine.begin_enter_transition(child);
        engine.step_motion(1.0 / 60.0);
        engine.tick(&graph, root).unwrap();

        let mut items = Vec::new();
        engine
            .collect_scene(root, 0.0, 0.0, None, 1.0, &mut items)
            .unwrap();
        let faded = items
            .iter()
            .find(|i| matches!(i, SceneItem::Rect { rect, .. } if rect.width == 50.0 && rect.height == 50.0))
            .unwrap();
        match faded {
            SceneItem::Rect { rgba, rect, .. } => {
                assert!(
                    rgba[3] > 0 && rgba[3] < 200,
                    "首帧应半透明,实际 alpha={}",
                    rgba[3]
                );
                let y_initial = rect.y;
                for _ in 0..120 {
                    engine.step_motion(1.0 / 60.0);
                }
                engine.tick(&graph, root).unwrap();
                assert!(engine.fades.is_empty(), "静止后过渡应清理");
                let mut settled = Vec::new();
                engine
                    .collect_scene(root, 0.0, 0.0, None, 1.0, &mut settled)
                    .unwrap();
                let settled_rect = settled
                    .iter()
                    .find(|i| matches!(i, SceneItem::Rect { rect, .. } if rect.width == 50.0 && rect.height == 50.0))
                    .unwrap();
                match settled_rect {
                    SceneItem::Rect { rgba, rect, .. } => {
                        assert_eq!(rgba[3], 255, "静止后不透明");
                        assert!(y_initial > rect.y, "初始下移应在过渡后回到原位");
                    }
                    _ => unreachable!(),
                }
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn with_alpha_scales_alpha_channel_only() {
        assert_eq!(with_alpha([10, 20, 30, 255], 0.5), [10, 20, 30, 128]);
        assert_eq!(with_alpha([10, 20, 30, 255], 1.0), [10, 20, 30, 255]);
        assert_eq!(with_alpha([10, 20, 30, 0], 0.9), [10, 20, 30, 0]);
    }

    /// R-M3:干净帧不重排、不重提交(场景与上一帧逐项相等)。
    #[test]
    fn static_frame_skips_relayout_and_backend_submit() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU64, Ordering};

        struct CountingBackend {
            submits: Arc<AtomicU64>,
        }
        impl forma_kernel::RenderBackend for CountingBackend {
            fn backend_kind(&self) -> forma_kernel::BackendKind {
                forma_kernel::BackendKind::Custom
            }
            fn capabilities(&self) -> forma_kernel::RenderCapabilities {
                forma_kernel::RenderCapabilities {
                    supports_readback: false,
                    max_layers: 0,
                }
            }
            fn submit_frame(
                &mut self,
                _frame: &RecordedSceneFrame,
            ) -> Result<forma_kernel::FrameStats, FormaError> {
                self.submits.fetch_add(1, Ordering::Relaxed);
                Ok(forma_kernel::FrameStats {
                    raster_time_ns: 0,
                    draw_calls: 0,
                    gpu_time_ns: 0,
                })
            }
            fn readback_rgba(&mut self, _region: Option<Rect>) -> Result<PixelBuffer, FormaError> {
                Err(FormaError::CapabilityDenied {
                    extension: "render".into(),
                    reason: "test backend".into(),
                })
            }
            fn sample_luminance_stats(
                &self,
                _region: Rect,
            ) -> Option<forma_kernel::LuminanceStats> {
                None
            }
        }

        let submits = Arc::new(AtomicU64::new(0));
        let mut engine = FrameEngine::new(Size {
            width: 300.0,
            height: 200.0,
        });
        engine.backend = Box::new(CountingBackend {
            submits: submits.clone(),
        });
        let graph = ReactiveGraph::new();
        let root = sample_tree(&mut engine);
        engine.colors.insert(root, [59, 130, 246, 255]);
        let first = engine.tick(&graph, root).unwrap();
        assert!(first.layout_passes > 0, "首帧必须布局");
        assert_eq!(submits.load(Ordering::Relaxed), 1);
        let second = engine.tick(&graph, root).unwrap();
        assert_eq!(second.layout_passes, 0, "干净帧不得重排(R-M3)");
        assert_eq!(second.scene_changed, 0, "场景未变化");
        assert_eq!(submits.load(Ordering::Relaxed), 1, "场景全等时后端提交跳过");
    }

    /// R-M5:脏矩形交给后端——首帧整视口,变化帧非空且落在视口内。
    #[test]
    fn damaged_submit_receives_change_region() {
        use std::sync::{Arc, Mutex};

        struct DamageSpy {
            calls: Arc<Mutex<Vec<Vec<Rect>>>>,
            full: Arc<Mutex<u32>>,
        }
        impl forma_kernel::RenderBackend for DamageSpy {
            fn backend_kind(&self) -> forma_kernel::BackendKind {
                forma_kernel::BackendKind::Custom
            }
            fn capabilities(&self) -> forma_kernel::RenderCapabilities {
                forma_kernel::RenderCapabilities {
                    supports_readback: false,
                    max_layers: 0,
                }
            }
            fn submit_frame(
                &mut self,
                _frame: &RecordedSceneFrame,
            ) -> Result<forma_kernel::FrameStats, FormaError> {
                *self.full.lock().unwrap() += 1;
                Ok(forma_kernel::FrameStats {
                    raster_time_ns: 0,
                    draw_calls: 0,
                    gpu_time_ns: 0,
                })
            }
            fn submit_frame_damaged(
                &mut self,
                _frame: &RecordedSceneFrame,
                damage: &[Rect],
            ) -> Result<forma_kernel::FrameStats, FormaError> {
                self.calls.lock().unwrap().push(damage.to_vec());
                Ok(forma_kernel::FrameStats {
                    raster_time_ns: 0,
                    draw_calls: 0,
                    gpu_time_ns: 0,
                })
            }
            fn readback_rgba(&mut self, _region: Option<Rect>) -> Result<PixelBuffer, FormaError> {
                Err(FormaError::CapabilityDenied {
                    extension: "render".into(),
                    reason: "test backend".into(),
                })
            }
            fn sample_luminance_stats(
                &self,
                _region: Rect,
            ) -> Option<forma_kernel::LuminanceStats> {
                None
            }
        }

        let calls = Arc::new(Mutex::new(Vec::new()));
        let full = Arc::new(Mutex::new(0));
        let mut engine = FrameEngine::new(Size {
            width: 300.0,
            height: 200.0,
        });
        engine.backend = Box::new(DamageSpy {
            calls: calls.clone(),
            full: full.clone(),
        });
        let graph = ReactiveGraph::new();
        let root = sample_tree(&mut engine);
        engine.colors.insert(root, [59, 130, 246, 255]);
        engine.tick(&graph, root).unwrap();
        {
            // 首帧一律整帧提交(像素缓冲为透明底,局部绘制会留空洞)。
            assert_eq!(*full.lock().unwrap(), 1, "首帧整帧提交一次");
            assert!(calls.lock().unwrap().is_empty(), "首帧不走脏区路径");
        }

        // 干净帧不提交。
        engine.tick(&graph, root).unwrap();
        assert_eq!(*full.lock().unwrap(), 1, "场景全等时跳过提交");

        // 改色后变化帧应带非空脏区,且不超出视口。
        engine.colors.insert(root, [10, 200, 10, 255]);
        let report = engine.tick(&graph, root).unwrap();
        assert!(report.scene_changed > 0);
        let recorded = calls.lock().unwrap();
        assert_eq!(recorded.len(), 1, "变化帧走脏区提交一次");
        let damage = &recorded[0];
        assert!(!damage.is_empty(), "变化帧必须给出脏区");
        for r in damage {
            assert!(r.x >= 0.0 && r.y >= 0.0, "脏区不得越出视口左上");
            assert!(
                r.x + r.width <= 300.0 + f32::EPSILON && r.y + r.height <= 200.0 + f32::EPSILON,
                "脏区不得越出视口右下"
            );
        }
    }

    /// R-M3:过渡帧只重绘、不重排(alpha/位移变化不触发 P3)。
    #[test]
    fn transition_frames_skip_relayout_but_repaint() {
        let mut engine = FrameEngine::new(Size {
            width: 300.0,
            height: 200.0,
        });
        let graph = ReactiveGraph::new();
        let root = sample_tree(&mut engine);
        engine.colors.insert(root, [59, 130, 246, 255]);
        engine.tick(&graph, root).unwrap();
        engine.begin_enter_transition(root);
        for _ in 0..5 {
            engine.step_motion(1.0 / 60.0);
            let report = engine.tick(&graph, root).unwrap();
            assert_eq!(report.layout_passes, 0, "过渡帧不得重排");
            assert!(report.scene_changed > 0, "过渡帧应重绘");
        }
    }

    /// R-M3:文本内容变化必须触发重排(指纹检测)。
    #[test]
    fn text_edit_triggers_relayout() {
        let mut engine = FrameEngine::new(Size {
            width: 300.0,
            height: 200.0,
        });
        let graph = ReactiveGraph::new();
        let root = sample_tree(&mut engine);
        engine.set_leaf_text(root, "标题", 14.0, 400, None);
        engine.tick(&graph, root).unwrap();
        engine.set_leaf_text(root, "标题变了", 14.0, 400, None);
        let report = engine.tick(&graph, root).unwrap();
        assert!(report.layout_passes > 0, "文本变化须重排(R-M3 指纹)");
    }

    // ---- R-M4 脏矩形 ----

    /// 帧间无变化:脏矩形为空,后端提交被跳过(R-M4)。
    #[test]
    fn damage_empty_for_identical_frames() {
        let mut engine = FrameEngine::new(Size {
            width: 300.0,
            height: 200.0,
        });
        let graph = ReactiveGraph::new();
        let root = sample_tree(&mut engine);
        engine.tick(&graph, root).unwrap();
        let report = engine.tick(&graph, root).unwrap();
        assert_eq!(report.scene_changed, 0);
        assert!(report.damage.is_empty(), "无变化帧不得产生脏矩形");
    }

    /// 滚动平移子树时:脏矩形同时覆盖旧位置与新位置(R-M4)。
    #[test]
    fn damage_covers_old_and_new_bounds_on_scroll() {
        let mut engine = FrameEngine::new(Size {
            width: 300.0,
            height: 200.0,
        });
        let graph = ReactiveGraph::new();
        let root = sample_tree(&mut engine);
        for node in engine.tree.children(root).unwrap() {
            engine.colors.insert(node, [200, 200, 200, 255]);
        }
        engine.tick(&graph, root).unwrap();
        let b = engine.tree.children(root).unwrap()[1];
        let before = layout_rect(&mut engine, b);
        engine.scroll.insert(root, 10.0);
        let report = engine.tick(&graph, root).unwrap();
        assert!(report.scene_changed > 0, "滚动帧应检测到场景变化");
        // 脏矩形按视口裁剪:新位置 -10..40 被裁到 0..40。
        let shifted_clipped = Rect {
            y: 0.0,
            height: before.height - 10.0,
            ..before
        };
        assert!(
            contains_rect(&report.damage, before),
            "脏矩形须覆盖旧位置 {before:?},实际 {damage:?}",
            damage = report.damage
        );
        assert!(
            contains_rect(&report.damage, shifted_clipped),
            "脏矩形须覆盖新位置(视口裁剪后){shifted_clipped:?}"
        );
    }

    /// 删除尾子节点:脏矩形覆盖腾空的原位置(R-M4)。
    ///
    /// 注意:前序节点被删时,后续兄弟会平移补位,原地可视结果可能不变——
    /// 这正是脏矩形存在的意义(只重绘真正变化的区域)。
    #[test]
    fn damage_covers_vacated_area_when_child_removed() {
        let mut engine = FrameEngine::new(Size {
            width: 300.0,
            height: 200.0,
        });
        let graph = ReactiveGraph::new();
        let root = sample_tree(&mut engine);
        for node in engine.tree.children(root).unwrap() {
            engine.colors.insert(node, [200, 200, 200, 255]);
        }
        engine.tick(&graph, root).unwrap();
        let b = engine.tree.children(root).unwrap()[1];
        let vacated = layout_rect(&mut engine, b);
        engine.tree.detach(b).unwrap();
        engine.invalidate_layout();
        let report = engine.tick(&graph, root).unwrap();
        assert!(
            contains_rect(&report.damage, vacated),
            "被删节点腾空区域必须进入脏矩形"
        );
    }

    /// 重叠脏矩形合并为一块(R-M4)。
    #[test]
    fn damage_rects_merge_when_overlapping() {
        let viewport = Rect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
        };
        let prev = vec![SceneItem::Rect {
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 20.0,
                height: 20.0,
            },
            rgba: [255, 0, 0, 255],
            clip: None,
        }];
        let next = vec![
            SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 20.0,
                    height: 20.0,
                },
                rgba: [0, 255, 0, 255],
                clip: None,
            },
            SceneItem::Rect {
                rect: Rect {
                    x: 10.0,
                    y: 10.0,
                    width: 20.0,
                    height: 20.0,
                },
                rgba: [0, 0, 255, 255],
                clip: None,
            },
        ];
        let damage = damage_between(&prev, &next, viewport);
        assert_eq!(damage.len(), 1, "重叠脏矩形应合并为一块");
        assert!(damage[0].width >= 30.0 && damage[0].height >= 30.0);
    }

    /// 脏矩形按视口裁剪;视口外变化不产生重绘(R-M4)。
    #[test]
    fn damage_is_clipped_to_viewport() {
        let viewport = Rect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
        };
        let off_screen = vec![SceneItem::Rect {
            rect: Rect {
                x: 500.0,
                y: 500.0,
                width: 20.0,
                height: 20.0,
            },
            rgba: [255, 0, 0, 255],
            clip: None,
        }];
        assert!(damage_between(&[], &off_screen, viewport).is_empty());
        let partially = vec![SceneItem::Rect {
            rect: Rect {
                x: -5.0,
                y: -5.0,
                width: 20.0,
                height: 20.0,
            },
            rgba: [255, 0, 0, 255],
            clip: None,
        }];
        let damage = damage_between(&[], &partially, viewport);
        assert_eq!(damage.len(), 1);
        assert!((damage[0].x - 0.0).abs() < 0.5 && (damage[0].width - 15.0).abs() < 0.5);
    }

    /// 布局矩形(round 后)辅助。
    fn layout_rect(engine: &mut FrameEngine, node: NodeId) -> Rect {
        let l = engine.cache.final_layout(node).unwrap();
        Rect {
            x: l.location.x,
            y: l.location.y,
            width: l.size.width,
            height: l.size.height,
        }
    }

    /// 表面材质夹具:200×100 view 节点,可选绑定角色与材质。
    fn surface_fixture(
        role: Option<SurfaceRole>,
        material: Option<ResolvedMaterial>,
    ) -> (FrameEngine, NodeId, NodeId) {
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        });
        let root = engine.tree.create_node();
        let view = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, view, InsertPos::Append)
            .unwrap();
        for node in [root, view] {
            engine.styles.insert(
                node,
                forma_layout::Style {
                    size: Size {
                        width: Dimension::length(200.0),
                        height: Dimension::length(100.0),
                    },
                    ..forma_layout::Style::default()
                },
            );
        }
        engine.bind_surface_role(view, role);
        engine.bind_surface_material(view, material);
        engine.tick(&ReactiveGraph::new(), root).unwrap();
        (engine, root, view)
    }

    /// 期望底色的场景项(0.5px 容差命中节点中心)。
    fn rect_at(frame: &RecordedSceneFrame, x: f32, y: f32) -> Option<[u8; 4]> {
        frame.items.iter().find_map(|item| match item {
            SceneItem::Rect { rect, rgba, .. }
                if x >= rect.x
                    && x < rect.x + rect.width
                    && y >= rect.y
                    && y < rect.y + rect.height =>
            {
                Some(*rgba)
            }
            _ => None,
        })
    }

    #[test]
    fn scrim_material_uses_fixed_mask_alpha() {
        let env = AdaptiveEnvironment {
            glass_opacity: 1.0,
            ..AdaptiveEnvironment::default()
        };
        let (mut engine, root, _view) = surface_fixture(
            Some(SurfaceRole::Scrim),
            Some(ResolvedMaterial {
                color: [255, 255, 255, 255],
                border: None,
            }),
        );
        engine.set_adaptive_environment(env).unwrap();
        engine.tick(&ReactiveGraph::new(), root).unwrap();
        let frame = engine.record_scene(root).unwrap();
        let rgba = rect_at(&frame, 100.0, 50.0).expect("Scrim 表面应有底色矩形");
        let expect = (255.0_f32 * SCRIM_ALPHA).round() as u8;
        assert_eq!(rgba[3], expect, "Scrim 遮罩恒为 32% 不透明,不随玻璃滑块走");
    }

    #[test]
    fn chrome_material_alpha_follows_glass_opacity() {
        let (mut engine, root, _view) = surface_fixture(
            Some(SurfaceRole::Chrome),
            Some(ResolvedMaterial {
                color: [10, 20, 30, 255],
                border: None,
            }),
        );
        let full = AdaptiveEnvironment {
            glass_opacity: 1.0,
            ..AdaptiveEnvironment::default()
        };
        engine.set_adaptive_environment(full).unwrap();
        engine.tick(&ReactiveGraph::new(), root).unwrap();
        let frame = engine.record_scene(root).unwrap();
        let rgba = rect_at(&frame, 100.0, 50.0).expect("Chrome 表面应有底色矩形");
        assert_eq!(rgba, [10, 20, 30, 255], "glass_opacity=1 时全不透明染色");
        let half = AdaptiveEnvironment {
            glass_opacity: 0.5,
            ..AdaptiveEnvironment::default()
        };
        engine.set_adaptive_environment(half).unwrap();
        engine.tick(&ReactiveGraph::new(), root).unwrap();
        let frame = engine.record_scene(root).unwrap();
        let rgba = rect_at(&frame, 100.0, 50.0).unwrap();
        assert_eq!(
            rgba[3],
            (255.0_f32 * 0.5).round() as u8,
            "Chrome 染色随玻璃滑块减半"
        );
    }

    #[test]
    fn material_border_paints_edge_bars_on_high_contrast() {
        let env = AdaptiveEnvironment {
            contrast_mode: forma_kernel::ContrastMode::High,
            ..AdaptiveEnvironment::default()
        };
        let (mut engine, root, _view) = surface_fixture(
            Some(SurfaceRole::Elevated),
            Some(ResolvedMaterial {
                color: [255, 255, 255, 255],
                border: Some([0, 0, 0, 255]),
            }),
        );
        engine.set_adaptive_environment(env).unwrap();
        let mut tokens = hc_tokens();
        tokens.surface_border_width = 2;
        engine.set_resolved_tokens(tokens);
        engine.tick(&ReactiveGraph::new(), root).unwrap();
        let frame = engine.record_scene(root).unwrap();
        let border_items = frame
            .items
            .iter()
            .filter(|item| match item {
                SceneItem::Rect { rgba, rect, .. } => {
                    *rgba == [0, 0, 0, 255] && rect.width.min(rect.height) <= 2.0
                }
                _ => false,
            })
            .count();
        assert!(
            border_items >= 4,
            "高对比材质描边应沿四边出实线条目,实际 {border_items} 条"
        );
        // 材质底色替代令牌角色推断:中心仍是材质色。
        let rgba = rect_at(&frame, 100.0, 50.0).unwrap();
        assert_eq!(rgba, [255, 255, 255, 255]);
    }

    #[test]
    fn nodes_without_surface_binding_keep_token_fill() {
        let (engine, root, _view) = surface_fixture(None, None);
        let frame = engine.record_scene(root).unwrap();
        let before = engine.node_color(root);
        let rgba = rect_at(&frame, 100.0, 50.0);
        assert_eq!(
            rgba.map(|r| r[3]),
            before.map(|c| c[3]),
            "未声明 Surface 的节点填充行为不变"
        );
    }

    #[test]
    fn surface_role_reports_bound_binding() {
        let (engine, _root, view) = surface_fixture(Some(SurfaceRole::Transient), None);
        assert_eq!(engine.surface_role(view), Some(SurfaceRole::Transient));
        // 默认环境 glass_opacity = 0.6:Transient 染色即 0.6。
        assert!((engine.surface_fill_alpha(view) - 0.6).abs() < 1e-6);
    }

    /// 脏矩形是否完整覆盖目标矩形(0.5px 容差)。
    fn contains_rect(damage: &[Rect], target: Rect) -> bool {
        damage.iter().any(|d| {
            d.x <= target.x + 0.5
                && d.y <= target.y + 0.5
                && d.x + d.width >= target.x + target.width - 0.5
                && d.y + d.height >= target.y + target.height - 0.5
        })
    }
    // ---- 声明行高(L-M4 `line_height_px`)必须在布局、字形、光标三处同时生效 ----

    /// 定宽 200 列 + 35 个 14px 汉字(折成 3 行)的夹具。
    fn line_height_fixture(line_height: Option<f32>) -> (FrameEngine, NodeId, NodeId) {
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        });
        let root = engine.tree.create_node();
        let text = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, text, InsertPos::Append)
            .unwrap();
        engine.styles.insert(
            root,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::auto(),
                },
                flex_direction: forma_layout::FlexDirection::Column,
                ..forma_layout::Style::default()
            },
        );
        engine.set_leaf_text(
            text,
            "这是一段很长的中文说明文字用来验证定宽列内文本按折行高度占位而不是按单行高度",
            14.0,
            400,
            line_height,
        );
        engine.tick(&ReactiveGraph::new(), root).unwrap();
        (engine, root, text)
    }

    /// 每个字形轮廓的最高点,按行聚类(同一行内字形顶点差 < 0.5px)后的行顶序列。
    fn glyph_line_tops(engine: &FrameEngine, text: NodeId) -> Vec<f32> {
        let mut tops: Vec<f32> = Vec::new();
        if let Some(paths) = engine.glyphs.get(&text) {
            for path in paths {
                let mut min_y = f32::MAX;
                for command in &path.commands {
                    let ys: Vec<f32> = match command {
                        forma_kernel::PathCommand::MoveTo(_, y)
                        | forma_kernel::PathCommand::LineTo(_, y) => vec![*y],
                        forma_kernel::PathCommand::QuadTo(_, y1, _, y2) => vec![*y1, *y2],
                        forma_kernel::PathCommand::CubicTo(_, y1, _, y2, _, y3) => {
                            vec![*y1, *y2, *y3]
                        }
                        forma_kernel::PathCommand::Close => Vec::new(),
                    };
                    for y in ys {
                        min_y = min_y.min(y);
                    }
                }
                if min_y < f32::MAX {
                    tops.push(min_y);
                }
            }
        }
        tops.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mut lines: Vec<f32> = Vec::new();
        for top in tops {
            if lines.last().is_none_or(|last| top - *last >= 0.5) {
                lines.push(top);
            }
        }
        lines
    }

    #[test]
    fn declared_line_height_sets_wrapped_layout_height() {
        let (engine, _root, text) = line_height_fixture(Some(30.0));
        let height = engine.cache.final_layout(text).unwrap().size.height;
        assert!(
            (height - 90.0).abs() < 1.0,
            "3 行 × 声明行高 30 应为 90,实际 {height}"
        );
    }

    #[test]
    fn declared_line_height_spaces_glyph_lines() {
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        });
        let root = engine.tree.create_node();
        let text = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, text, InsertPos::Append)
            .unwrap();
        engine.styles.insert(
            root,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::auto(),
                },
                ..forma_layout::Style::default()
            },
        );
        engine.styles.insert(
            text,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(60.0),
                    height: Dimension::auto(),
                },
                ..forma_layout::Style::default()
            },
        );
        // 60px 宽放不下两组 HHHH(约 90px):折成 4 行,每行 4 个同高字形。
        engine.set_leaf_text(text, "HHHH HHHH HHHH HHHH", 14.0, 400, Some(30.0));
        engine.tick(&ReactiveGraph::new(), root).unwrap();
        let lines = glyph_line_tops(&engine, text);
        assert_eq!(lines.len(), 4, "应折成 4 行,行顶 {lines:?}");
        for pair in lines.windows(2) {
            assert!(
                ((pair[1] - pair[0]) - 30.0).abs() < 0.6,
                "字形行距应为声明行高 30,行顶 {lines:?}"
            );
        }
    }

    #[test]
    fn focused_caret_rect_returns_focused_text_caret() {
        let (mut engine, root, text) = line_height_fixture(Some(30.0));
        engine.ax.register(text, Role::TextInput, "输入").unwrap();
        engine.ax.set_focus(Some(text)).unwrap();
        engine.set_text_caret(text, 0);
        engine.tick(&ReactiveGraph::new(), root).unwrap();
        let expected = engine.caret_rects.get(&text).unwrap();
        let (node, rect) = engine.focused_caret_rect().unwrap();
        assert_eq!(node, text);
        assert_eq!(rect, *expected);
    }

    #[test]
    fn focused_caret_rect_is_none_without_text_focus() {
        let (mut engine, root, text) = line_height_fixture(Some(30.0));
        engine.ax.register(text, Role::TextInput, "输入").unwrap();
        // 不设焦点。
        engine.set_text_caret(text, 0);
        engine.tick(&ReactiveGraph::new(), root).unwrap();
        assert!(engine.caret_rects.contains_key(&text));
        assert!(engine.focused_caret_rect().is_none());

        // 焦点落在非文本域节点上同样返回 None。
        let button = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, button, InsertPos::Append)
            .unwrap();
        engine.ax.register(button, Role::Button, "按钮").unwrap();
        engine.ax.set_focus(Some(button)).unwrap();
        engine.tick(&ReactiveGraph::new(), root).unwrap();
        assert!(engine.focused_caret_rect().is_none());
    }

    #[test]
    fn focused_caret_rect_is_none_when_role_is_not_text_input() {
        let (mut engine, root, text) = line_height_fixture(Some(30.0));
        // 文本叶子但语义角色是 Text(标签),不应被当作输入法目标。
        engine.ax.register(text, Role::Text, "标签").unwrap();
        engine.ax.set_focus(Some(text)).unwrap();
        engine.set_text_caret(text, 0);
        engine.tick(&ReactiveGraph::new(), root).unwrap();
        assert!(engine.focused_caret_rect().is_none());
    }

    #[test]
    fn declared_line_height_spaces_caret_lines() {
        let (mut engine, root, text) = line_height_fixture(Some(30.0));
        engine.set_text_caret(text, 0);
        engine.tick(&ReactiveGraph::new(), root).unwrap();
        let first = engine.caret_rects.get(&text).unwrap().y;
        // 第 2 行行首:14 个汉字 × 3 字节。
        engine.set_text_caret(text, 42);
        engine.tick(&ReactiveGraph::new(), root).unwrap();
        let second = engine.caret_rects.get(&text).unwrap().y;
        assert!(
            ((second - first) - 30.0).abs() < 0.6,
            "光标换行应下移声明行高 30,实际 {}",
            second - first
        );
    }

    #[test]
    fn default_line_height_is_kept_when_none_is_declared() {
        let (engine, _root, text) = line_height_fixture(None);
        let height = engine.cache.final_layout(text).unwrap().size.height;
        assert!(
            height > 40.0 && height < 90.0,
            "默认行高应保持原行为,实际 {height}"
        );
    }

    // E-M7 §2.3:文本与字号不变、只改行高,也必须重排。
    #[test]
    fn line_height_only_change_triggers_relayout() {
        let (mut engine, root, text) = line_height_fixture(Some(30.0));
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let before = engine.cache.final_layout(text).unwrap().size.height;
        engine.set_leaf_text(
            text,
            "这是一段很长的中文说明文字用来验证定宽列内文本按折行高度占位而不是按单行高度",
            14.0,
            400,
            Some(40.0),
        );
        engine.tick(&graph, root).unwrap();
        let after = engine.cache.final_layout(text).unwrap().size.height;
        assert!((before - 90.0).abs() < 1.0, "声明行高 30 时高 {before}");
        assert!((after - 120.0).abs() < 1.0, "行高改 40 后高 {after}");
    }

    // ---- 富文本叶子的声明行高(E-M7 §2.6):与普通叶子同一条路径 ----

    /// 首组 `HHHH` 的粗体 span(字节区间 [0, 4))。
    fn rich_span() -> forma_layout::LeafSpan {
        forma_layout::LeafSpan {
            start: 0,
            end: 4,
            weight: 700,
            size: 14.0,
        }
    }

    /// 60px 宽的富文本叶子:`HHHH HHHH HHHH HHHH` 折成 4 行,首组为粗体 span。
    fn rich_leaf_fixture(line_height: Option<f32>) -> (FrameEngine, NodeId, NodeId) {
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        });
        let root = engine.tree.create_node();
        let text = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, text, InsertPos::Append)
            .unwrap();
        engine.styles.insert(
            root,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::auto(),
                },
                ..forma_layout::Style::default()
            },
        );
        engine.styles.insert(
            text,
            forma_layout::Style {
                size: Size {
                    width: Dimension::length(60.0),
                    height: Dimension::auto(),
                },
                ..forma_layout::Style::default()
            },
        );
        engine.set_leaf_rich_text(
            text,
            "HHHH HHHH HHHH HHHH",
            14.0,
            400,
            line_height,
            vec![rich_span()],
        );
        engine.tick(&ReactiveGraph::new(), root).unwrap();
        (engine, root, text)
    }

    #[test]
    fn declared_line_height_applies_to_rich_text_leaf() {
        let (engine, _root, text) = rich_leaf_fixture(Some(30.0));
        let height = engine.cache.final_layout(text).unwrap().size.height;
        assert!(
            (height - 120.0).abs() < 1.0,
            "4 行 × 声明行高 30 应为 120,实际 {height}"
        );
        let lines = glyph_line_tops(&engine, text);
        assert_eq!(lines.len(), 4, "应折成 4 行,行顶 {lines:?}");
        for pair in lines.windows(2) {
            assert!(
                ((pair[1] - pair[0]) - 30.0).abs() < 0.6,
                "字形行距应为声明行高 30,行顶 {lines:?}"
            );
        }
    }

    #[test]
    fn rich_text_line_height_change_triggers_relayout() {
        let (mut engine, root, text) = rich_leaf_fixture(Some(30.0));
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let before = engine.cache.final_layout(text).unwrap().size.height;
        engine.set_leaf_rich_text(
            text,
            "HHHH HHHH HHHH HHHH",
            14.0,
            400,
            Some(40.0),
            vec![rich_span()],
        );
        engine.tick(&graph, root).unwrap();
        let after = engine.cache.final_layout(text).unwrap().size.height;
        assert!((before - 120.0).abs() < 1.0, "声明行高 30 时高 {before}");
        assert!((after - 160.0).abs() < 1.0, "行高改 40 后高 {after}");
    }

    #[test]
    fn rich_text_default_line_height_is_kept_when_none_is_declared() {
        let (engine, _root, text) = rich_leaf_fixture(None);
        let height = engine.cache.final_layout(text).unwrap().size.height;
        assert!(
            height > 60.0 && height < 120.0,
            "未声明行高时应保持字体度量默认(4 行约 80),实际 {height}"
        );
    }

    // ---- 自适应环境(AX-M17):倍率进布局与字形、越界拒绝、减少动效 ----

    /// 光标逐字符位置的首两个不同行顶(跨行步进 = 两者之差)。
    fn first_caret_line_tops(engine: &mut FrameEngine, root: NodeId, text: NodeId) -> Vec<f32> {
        let content = engine.leaf_texts.get(&text).unwrap().content.clone();
        let mut tops: Vec<f32> = Vec::new();
        for (index, ch) in content.char_indices() {
            engine.caret.insert(text, index + ch.len_utf8());
            engine.tick(&ReactiveGraph::new(), root).unwrap();
            if let Some(r) = engine.caret_rects.get(&text)
                && !tops.iter().any(|t| (t - r.y).abs() < 0.5)
            {
                tops.push(r.y);
            }
            if tops.len() == 2 {
                break;
            }
        }
        tops
    }

    #[test]
    fn text_scale_relayouts_wrapped_text() {
        let (mut engine, root, text) = line_height_fixture(Some(20.0));
        let inputs = engine.layout_inputs();
        let base = glyph_line_tops(&engine, text);
        assert!(base.len() >= 2, "夹具应至少折成两行,实际行顶 {base:?}");
        let base_height = engine.cache.final_layout(text).unwrap().size.height;
        engine
            .set_adaptive_environment(AdaptiveEnvironment {
                text_scale: 2.0,
                ..AdaptiveEnvironment::default()
            })
            .unwrap();
        assert_eq!(engine.adaptive_environment().text_scale, 2.0);
        assert_ne!(engine.layout_inputs(), inputs, "倍率变化必须让布局指纹失效");
        engine.tick(&ReactiveGraph::new(), root).unwrap();
        let scaled = glyph_line_tops(&engine, text);
        let scaled_height = engine.cache.final_layout(text).unwrap().size.height;
        assert!(
            scaled.len() > base.len() && scaled_height > base_height,
            "倍率放大后同宽列应折出更多行、叶子更高:{} 行 {base_height}px → {} 行 {scaled_height}px",
            base.len(),
            scaled.len()
        );
        let base_gap = base[1] - base[0];
        let scaled_gap = scaled[1] - scaled[0];
        assert!(
            (scaled_gap - 2.0 * base_gap).abs() < 0.5,
            "行距应随倍率翻倍:{base_gap} → {scaled_gap}"
        );
    }

    #[test]
    fn text_scale_scales_caret_line_step() {
        let (mut engine, root, text) = line_height_fixture(Some(20.0));
        let base = first_caret_line_tops(&mut engine, root, text);
        assert_eq!(base.len(), 2, "光标应跨到第二行,实际行顶 {base:?}");
        engine
            .set_adaptive_environment(AdaptiveEnvironment {
                text_scale: 2.0,
                ..AdaptiveEnvironment::default()
            })
            .unwrap();
        let scaled = first_caret_line_tops(&mut engine, root, text);
        assert_eq!(
            scaled.len(),
            2,
            "放大后光标仍应跨到第二行,实际行顶 {scaled:?}"
        );
        let (base_step, scaled_step) = (base[1] - base[0], scaled[1] - scaled[0]);
        assert!(
            (scaled_step - 2.0 * base_step).abs() < 0.5,
            "光标跨行步进应随倍率翻倍:{base_step} → {scaled_step}"
        );
    }

    #[test]
    fn environment_without_text_scale_change_keeps_layout_fingerprint() {
        let (mut engine, _root, _text) = line_height_fixture(None);
        let inputs = engine.layout_inputs();
        engine
            .set_adaptive_environment(AdaptiveEnvironment {
                reduced_motion: true,
                ..AdaptiveEnvironment::default()
            })
            .unwrap();
        assert_eq!(engine.layout_inputs(), inputs, "与排版无关的轴不应触发重排");
    }

    #[test]
    fn reduced_motion_skips_enter_and_fling() {
        let (mut engine, root, text) = line_height_fixture(None);
        engine.begin_enter_transition(root);
        engine.begin_scroll_fling(text, 600.0);
        assert!(engine.motion_active(), "默认环境下两个动效都应登记");
        engine
            .set_adaptive_environment(AdaptiveEnvironment {
                reduced_motion: true,
                ..AdaptiveEnvironment::default()
            })
            .unwrap();
        assert!(
            !engine.motion_active(),
            "切到减少动效时在途动效应立即清空(EI-05 空间位移归零)"
        );
        engine.begin_enter_transition(root);
        engine.begin_scroll_fling(text, 600.0);
        assert!(!engine.motion_active(), "减少动效下两个动效入口都不登记");
        engine
            .set_adaptive_environment(AdaptiveEnvironment::default())
            .unwrap();
        engine.begin_enter_transition(root);
        engine.begin_scroll_fling(text, 600.0);
        assert!(engine.motion_active(), "恢复默认环境后应重新登记");
    }

    #[test]
    fn set_viewport_rejects_non_positive() {
        let (mut engine, _root, _text) = line_height_fixture(None);
        let (width, height) = (engine.viewport.width, engine.viewport.height);
        for bad in [
            Size {
                width: 0.0,
                height: 100.0,
            },
            Size {
                width: -1.0,
                height: 100.0,
            },
            Size {
                width: f32::NAN,
                height: 100.0,
            },
            Size {
                width: 100.0,
                height: f32::INFINITY,
            },
        ] {
            assert!(engine.set_viewport(bad).is_err(), "{bad:?} 必须被拒");
        }
        assert_eq!(
            (engine.viewport.width, engine.viewport.height),
            (width, height)
        );
        let window = Size {
            width: 120.0,
            height: 320.0,
        };
        let inputs = engine.layout_inputs();
        engine.set_viewport(window).unwrap();
        assert_eq!(engine.viewport.width, 120.0);
        assert_ne!(engine.layout_inputs(), inputs, "视口变化必须让布局指纹失效");
    }

    #[test]
    fn set_adaptive_environment_rejects_invalid_values() {
        let (mut engine, _root, _text) = line_height_fixture(None);
        for env in [
            AdaptiveEnvironment {
                text_scale: 5.0,
                ..AdaptiveEnvironment::default()
            },
            AdaptiveEnvironment {
                text_scale: f32::NAN,
                ..AdaptiveEnvironment::default()
            },
            AdaptiveEnvironment {
                glass_opacity: -0.1,
                ..AdaptiveEnvironment::default()
            },
            AdaptiveEnvironment {
                glass_opacity: 1.1,
                ..AdaptiveEnvironment::default()
            },
        ] {
            assert!(engine.set_adaptive_environment(env).is_err());
        }
        assert_eq!(
            engine.adaptive_environment(),
            AdaptiveEnvironment::default()
        );
    }

    fn stepped_clock() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NOW: AtomicU64 = AtomicU64::new(0);
        NOW.fetch_add(250_000, Ordering::Relaxed)
    }

    /// AX-M18:注入时钟下 8 个相位各记一个步长,整帧为 8 段之和。
    #[test]
    fn telemetry_records_eight_phases_with_injected_clock() {
        let mut engine = FrameEngine::new(viewport());
        let (root, _buttons) = three_button_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.set_telemetry_clock(stepped_clock);
        engine.tick(&graph, root).unwrap();
        let telemetry = engine.telemetry();
        assert_eq!(telemetry.frames(), 1);
        for phase in FramePhase::all() {
            assert_eq!(telemetry.last_ns(phase), 250_000, "{phase:?}");
        }
        assert_eq!(telemetry.frame_last_ns(), 2_000_000);
        engine.tick(&graph, root).unwrap();
        assert_eq!(engine.telemetry().frames(), 2);
    }

    /// AX-M18:观测时钟回退时该段记 0,不 panic、不回绕。
    #[test]
    fn telemetry_ignores_clock_that_goes_backwards() {
        use std::sync::atomic::{AtomicU64, Ordering};
        fn backwards() -> u64 {
            static NOW: AtomicU64 = AtomicU64::new(1_000_000);
            NOW.fetch_sub(1, Ordering::Relaxed)
        }
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.set_telemetry_clock(backwards);
        engine.tick(&graph, root).unwrap();
        let telemetry = engine.telemetry();
        assert_eq!(telemetry.frames(), 1);
        assert_eq!(telemetry.last_ns(FramePhase::InputEnvIngestion), 0);
        assert_eq!(telemetry.frame_last_ns(), 0);
    }

    /// AX-M18:后端提交(离屏光栅)的耗时记在 P6,不记在 P5。
    #[test]
    fn raster_cost_lands_in_p6_not_p5() {
        use std::sync::atomic::{AtomicU64, Ordering};
        static WALL: AtomicU64 = AtomicU64::new(0);
        struct CostlyBackend;
        impl forma_kernel::RenderBackend for CostlyBackend {
            fn backend_kind(&self) -> forma_kernel::BackendKind {
                forma_kernel::BackendKind::Custom
            }
            fn capabilities(&self) -> forma_kernel::RenderCapabilities {
                forma_kernel::RenderCapabilities {
                    supports_readback: false,
                    max_layers: 0,
                }
            }
            fn submit_frame(
                &mut self,
                _frame: &RecordedSceneFrame,
            ) -> Result<forma_kernel::FrameStats, FormaError> {
                WALL.fetch_add(5_000_000, Ordering::Relaxed);
                Ok(forma_kernel::FrameStats {
                    raster_time_ns: 5_000_000,
                    draw_calls: 1,
                    gpu_time_ns: 0,
                })
            }
            fn readback_rgba(&mut self, _region: Option<Rect>) -> Result<PixelBuffer, FormaError> {
                Err(FormaError::CapabilityDenied {
                    extension: "render".into(),
                    reason: "test backend".into(),
                })
            }
            fn sample_luminance_stats(
                &self,
                _region: Rect,
            ) -> Option<forma_kernel::LuminanceStats> {
                None
            }
        }
        let mut engine = FrameEngine::new(viewport());
        engine.backend = Box::new(CostlyBackend);
        let root = sample_tree(&mut engine);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.set_telemetry_clock(|| WALL.load(Ordering::Relaxed));
        engine.tick(&graph, root).unwrap();
        let telemetry = engine.telemetry();
        assert_eq!(
            telemetry.last_ns(FramePhase::IncrementalPaintScene),
            0,
            "P5 只做录制与增量比较"
        );
        assert_eq!(
            telemetry.last_ns(FramePhase::GpuSubmitHeadless),
            5_000_000,
            "P6 含后端提交"
        );
        assert_eq!(
            engine.memory_watermark().backend,
            forma_kernel::BackendKind::Custom
        );
    }

    // E-M8:语义角色绑定 + 解析令牌集(PHASE-2-ENGINE-M8-ENV-TOKEN-RESOLUTION §3)。
    fn box_tree(engine: &mut FrameEngine) -> (NodeId, NodeId) {
        let root = engine.tree.create_node();
        let child = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, child, InsertPos::Append)
            .unwrap();
        for (id, w, h) in [(root, 100.0, 100.0), (child, 50.0, 50.0)] {
            engine.styles.insert(
                id,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: Dimension::length(w),
                        height: Dimension::length(h),
                    },
                    ..forma_layout::Style::default()
                },
            );
        }
        (root, child)
    }

    fn hc_tokens() -> ResolvedTokenSet {
        ResolvedTokenSet::from_colors([
            [0, 0, 0, 255],
            [0, 0, 0, 255],
            [32, 32, 32, 255],
            [255, 255, 255, 255],
            [200, 200, 200, 255],
            [255, 212, 0, 255],
            [0, 0, 0, 255],
            [255, 0, 0, 255],
            [255, 255, 255, 255],
            [0, 255, 255, 255],
        ])
    }

    fn scene_rects(scene: &RecordedSceneFrame, rgba: [u8; 4]) -> Vec<Rect> {
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                SceneItem::Rect { rect, rgba: r, .. } if *r == rgba => Some(*rect),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn bound_role_follows_tokens_without_restyle() {
        let mut engine = FrameEngine::new(viewport());
        let node = engine.tree.create_node();
        engine.colors.insert(node, [200, 0, 0, 255]);
        engine.bind_color_role(node, Some(ColorRole::Text));
        // 尚未注入令牌集:仍取字面色。
        assert_eq!(engine.node_color(node), Some([200, 0, 0, 255]));
        assert_eq!(engine.color_role(node), Some(ColorRole::Text));
        let mut colors = [[0, 0, 0, 0]; COLOR_ROLE_COUNT];
        colors[ColorRole::Text.index()] = [9, 9, 9, 255];
        let tokens = ResolvedTokenSet::from_colors(colors);
        engine.set_resolved_tokens(tokens);
        assert_eq!(engine.node_color(node), Some([9, 9, 9, 255]));
        // 字面色从未被改写。
        assert_eq!(engine.colors.get(&node), Some(&[200, 0, 0, 255]));
    }

    #[test]
    fn literal_color_ignores_token_changes() {
        let mut engine = FrameEngine::new(viewport());
        let node = engine.tree.create_node();
        engine.colors.insert(node, [200, 0, 0, 255]);
        engine.set_resolved_tokens(hc_tokens());
        assert_eq!(engine.node_color(node), Some([200, 0, 0, 255]));
        assert_eq!(engine.color_role(node), None);
    }

    #[test]
    fn unbinding_role_falls_back_to_literal() {
        let mut engine = FrameEngine::new(viewport());
        let node = engine.tree.create_node();
        engine.colors.insert(node, [200, 0, 0, 255]);
        engine.bind_color_role(node, Some(ColorRole::Text));
        let tokens = hc_tokens();
        engine.set_resolved_tokens(tokens);
        assert_eq!(engine.node_color(node), Some(tokens.get(ColorRole::Text)));
        engine.bind_color_role(node, None);
        assert_eq!(engine.color_role(node), None);
        assert_eq!(engine.node_color(node), Some([200, 0, 0, 255]));
    }

    #[test]
    fn resolved_tokens_drive_ring_caret_and_selection() {
        let mut engine = FrameEngine::new(viewport());
        assert_eq!(engine.resolved_tokens(), None);
        // 硬编码默认选区色 = 强调色预乘 @120(与注入后的规则同一结果)。
        assert_eq!(engine.selection_color, [28, 61, 116, 120]);
        let mut colors = [[0, 0, 0, 0]; COLOR_ROLE_COUNT];
        colors[ColorRole::Text.index()] = [4, 5, 6, 255];
        colors[ColorRole::Accent.index()] = [59, 130, 246, 255];
        colors[ColorRole::FocusRing.index()] = [1, 2, 3, 255];
        let tokens = ResolvedTokenSet::from_colors(colors);
        engine.set_resolved_tokens(tokens);
        assert_eq!(engine.resolved_tokens(), Some(tokens));
        assert_eq!(engine.focus_ring_color, [1, 2, 3, 255]);
        assert_eq!(engine.caret_color, [4, 5, 6, 255]);
        assert_eq!(engine.selection_color, [28, 61, 116, 120]);
    }

    #[test]
    fn high_contrast_tokens_draw_border_on_elevated_role() {
        let mut engine = FrameEngine::new(viewport());
        let (root, card) = box_tree(&mut engine);
        engine.colors.insert(card, [255, 255, 255, 255]);
        engine.bind_color_role(card, Some(ColorRole::Elevated));
        let mut tokens = hc_tokens();
        tokens.surface_border_width = 2;
        engine.set_resolved_tokens(tokens);
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let scene = engine.record_scene(root).unwrap();
        let white = scene_rects(&scene, [255, 255, 255, 255]);
        assert_eq!(white.len(), 4, "浮层四边各一条白色描边");
        for bar in &white {
            assert!(
                (bar.width - 2.0).abs() < f32::EPSILON || (bar.height - 2.0).abs() < f32::EPSILON,
                "描边 2px: {bar:?}"
            );
        }
        // 底色改取令牌的浮层色:字面纯白填充不再出现。
        let elevated = scene_rects(&scene, tokens.get(ColorRole::Elevated));
        assert_eq!(elevated.len(), 1, "浮层底色一块");
        assert_eq!(elevated[0].width, 50.0);
        assert_eq!(elevated[0].height, 50.0);
        assert_eq!(engine.colors.get(&card), Some(&[255, 255, 255, 255]));
    }

    #[test]
    fn token_change_repaints_without_relayout() {
        let mut engine = FrameEngine::new(viewport());
        let (root, card) = box_tree(&mut engine);
        engine.colors.insert(card, [255, 255, 255, 255]);
        engine.bind_color_role(card, Some(ColorRole::Elevated));
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.set_resolved_tokens(ResolvedTokenSet::from_colors(
            [[255, 255, 255, 255]; COLOR_ROLE_COUNT],
        ));
        // 首帧建立比较基准;随后的稳定帧必须无变化。
        engine.tick(&graph, root).unwrap();
        engine.tick(&graph, root).unwrap();
        let warm_changes = engine.last_report.as_ref().map_or(0, |r| r.scene_changed);
        assert_eq!(warm_changes, 0, "稳定帧无变化");
        let warm_frame = engine.last_report.as_ref().map_or(0, |r| r.frame);
        engine.set_resolved_tokens(hc_tokens());
        engine.tick(&graph, root).unwrap();
        let report = engine.last_report.as_ref().unwrap();
        assert_eq!(report.frame, warm_frame + 1);
        assert_eq!(report.layout_passes, 0, "换令牌集不触发布局");
        assert!(report.scene_changed > 0, "场景按新令牌重录");
    }

    // E-M8:注入令牌集后焦点环按 EI-04 取色(规范 ai-native §5.2)。
    #[test]
    fn focus_ring_contrasts_with_accent_fill() {
        let mut engine = FrameEngine::new(viewport());
        let (root, button) = box_tree(&mut engine);
        engine.ax.register(button, Role::Button, "运行").unwrap();
        let mut colors = [[0, 0, 0, 0]; COLOR_ROLE_COUNT];
        colors[ColorRole::Background.index()] = [250, 250, 250, 255];
        colors[ColorRole::Text.index()] = [24, 24, 27, 255];
        colors[ColorRole::Accent.index()] = [59, 130, 246, 255];
        colors[ColorRole::OnAccent.index()] = [255, 255, 255, 255];
        colors[ColorRole::FocusRing.index()] = [59, 130, 246, 255];
        let tokens = ResolvedTokenSet::from_colors(colors);
        engine.bind_color_role(button, Some(ColorRole::Accent));
        engine.ax.set_focus(Some(button)).unwrap();
        // 没有令牌集:保持引擎默认环色。
        assert_eq!(engine.focus_ring_color_for(button), engine.focus_ring_color);
        engine.set_resolved_tokens(tokens);
        // 环令牌与按钮底色同为强调色:回退到 on_accent,且对比度达标。
        assert_eq!(
            engine.focus_ring_color_for(button),
            tokens.get(ColorRole::OnAccent)
        );
        let ratio = contrast_ratio(
            engine.focus_ring_color_for(button),
            tokens.get(ColorRole::Accent),
        );
        assert!(ratio >= FOCUS_RING_MIN_CONTRAST, "{ratio}");
        // 透明节点:背景取自身字面色(没有则取最近的有色祖先)。
        assert_eq!(
            engine.focus_backdrop(button),
            Some(tokens.get(ColorRole::Accent))
        );
        engine
            .colors
            .insert(root, tokens.get(ColorRole::Background));
        assert_eq!(
            engine.focus_backdrop(root),
            Some(tokens.get(ColorRole::Background))
        );
        assert_eq!(
            engine.focus_ring_color_for(root),
            tokens.get(ColorRole::FocusRing)
        );
        // 场景里画出的就是回退后的环色,而不是与底色同色的环令牌。
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        engine.tick(&graph, root).unwrap();
        let scene = engine.record_scene(root).unwrap();
        assert!(!scene_rects(&scene, tokens.get(ColorRole::OnAccent)).is_empty());
        let mut ring_like_fills = scene_rects(&scene, tokens.get(ColorRole::FocusRing)).into_iter();
        // 按钮底色块与环令牌同色,只应出现底色这一块,不再有四条环。
        assert!(ring_like_fills.all(|rect| rect.width == 50.0 && rect.height == 50.0));
    }

    // AX-M19:列表容器下三个列表项,项外套一层匿名包装(未登记,对语义透明)。
    fn list_tree(engine: &mut FrameEngine, multiselectable: bool) -> (NodeId, NodeId, Vec<NodeId>) {
        let root = engine.tree.create_node();
        let list = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, list, InsertPos::Append)
            .unwrap();
        engine.ax.register(list, Role::List, "项目列表").unwrap();
        if multiselectable {
            engine
                .ax
                .update_states(list, AxStates::MULTISELECTABLE)
                .unwrap();
        }
        let mut items = Vec::new();
        for name in ["甲", "乙", "丙"] {
            let wrap = engine.tree.create_node();
            engine
                .tree
                .insert_child(list, wrap, InsertPos::Append)
                .unwrap();
            let item = engine.tree.create_node();
            engine
                .tree
                .insert_child(wrap, item, InsertPos::Append)
                .unwrap();
            engine.ax.register(item, Role::ListItem, name).unwrap();
            items.push(item);
        }
        (root, list, items)
    }

    #[test]
    fn set_selection_is_exclusive_in_single_select_lists() {
        let mut engine = FrameEngine::new(viewport());
        let (_root, list, items) = list_tree(&mut engine, false);
        engine.set_selection(items[0], true).unwrap();
        engine.set_selection(items[1], true).unwrap();
        assert_eq!(engine.selection(list).unwrap(), vec![items[1]]);
    }

    #[test]
    fn set_selection_accumulates_in_multiselectable_lists() {
        let mut engine = FrameEngine::new(viewport());
        let (_root, list, items) = list_tree(&mut engine, true);
        assert_eq!(engine.selection_container(items[0]).unwrap(), Some(list));
        engine.set_selection(items[0], true).unwrap();
        engine.set_selection(items[2], true).unwrap();
        assert_eq!(engine.selection(list).unwrap(), vec![items[0], items[2]]);
    }

    #[test]
    fn set_selection_without_list_ancestor_writes_the_raw_bit() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let a = engine.tree.create_node();
        let b = engine.tree.create_node();
        for node in [a, b] {
            engine
                .tree
                .insert_child(root, node, InsertPos::Append)
                .unwrap();
        }
        engine.ax.register(a, Role::Tab, "甲").unwrap();
        engine.ax.register(b, Role::Tab, "乙").unwrap();
        assert_eq!(engine.selection_container(a).unwrap(), None);
        engine.set_selection(a, true).unwrap();
        engine.set_selection(b, true).unwrap();
        assert!(engine.ax.states(a).unwrap().intersects(AxStates::SELECTED));
        assert!(engine.ax.states(b).unwrap().intersects(AxStates::SELECTED));
    }

    #[test]
    fn replace_selection_validates_items_and_mode() {
        let mut engine = FrameEngine::new(viewport());
        let (root, list, items) = list_tree(&mut engine, false);
        let err = engine
            .replace_selection(list, &[items[0], items[1]])
            .unwrap_err();
        assert!(matches!(err, FormaError::InvalidOperation { .. }), "{err}");
        assert!(
            engine.replace_selection(list, &[root]).is_err(),
            "容器外节点必须拒绝"
        );
        engine.replace_selection(list, &[items[2]]).unwrap();
        assert_eq!(engine.selection(list).unwrap(), vec![items[2]]);
    }

    #[test]
    fn set_multiselectable_refuses_while_multiple_items_are_selected() {
        let mut engine = FrameEngine::new(viewport());
        let (_root, list, items) = list_tree(&mut engine, true);
        engine.set_selection(items[0], true).unwrap();
        engine.set_selection(items[1], true).unwrap();
        assert!(matches!(
            engine.set_multiselectable(list, false),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(engine.is_multiselectable(list).unwrap());
        engine.set_selection(items[0], false).unwrap();
        engine.set_multiselectable(list, false).unwrap();
        assert!(!engine.is_multiselectable(list).unwrap());
        assert_eq!(engine.selection(list).unwrap(), vec![items[1]]);
    }

    #[test]
    fn selection_lists_items_in_document_order() {
        let mut engine = FrameEngine::new(viewport());
        let (_root, list, items) = list_tree(&mut engine, true);
        engine
            .replace_selection(list, &[items[2], items[0]])
            .unwrap();
        assert_eq!(engine.selection_items(list).unwrap(), items);
        assert_eq!(engine.selection(list).unwrap(), vec![items[0], items[2]]);
    }

    #[test]
    fn normalize_selection_keeps_the_first_item() {
        let mut engine = FrameEngine::new(viewport());
        let (_root, list, items) = list_tree(&mut engine, false);
        for item in &items {
            engine.ax.update_states(*item, AxStates::SELECTED).unwrap();
        }
        assert_eq!(engine.normalize_selections().unwrap(), 2);
        assert_eq!(engine.selection(list).unwrap(), vec![items[0]]);
        assert_eq!(engine.normalize_selection(list).unwrap(), 0);
    }
    #[test]
    fn environment_signal_updates_adaptive_environment() {
        let mut engine = FrameEngine::new(Size {
            width: 400.0,
            height: 300.0,
        });
        engine
            .apply_environment_signal(EnvironmentSignal::TextScaleChanged(1.5))
            .unwrap();
        assert_eq!(engine.adaptive_environment().text_scale, 1.5);
        engine
            .apply_environment_signal(EnvironmentSignal::ContrastModeChanged(
                ContrastMode::ForcedColors,
            ))
            .unwrap();
        assert_eq!(
            engine.adaptive_environment().contrast_mode,
            ContrastMode::ForcedColors
        );
        // 越界信号保持原状。
        assert!(
            engine
                .apply_environment_signal(EnvironmentSignal::GlassOpacityChanged(2.0))
                .is_err()
        );
        assert_eq!(engine.adaptive_environment().glass_opacity, 0.6);
    }
}
