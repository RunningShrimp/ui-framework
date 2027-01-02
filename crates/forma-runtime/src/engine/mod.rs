//! 帧循环总编门面(`FrameEngine`, SPEC-02-R2):聚合子系统并编排 P0–P7。
//!
//! 子模块划分:`paint`(场景录制与增量脏区)、`text`(文本/字形/视觉/树与无障碍命令)、
//! `selection`(选择容器、焦点/浮层、命中/手势与滚动/动效)。

mod paint;
mod selection;
mod text;
pub use text::resolve_effective_root_insets;

use std::collections::BTreeMap;
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::OnceLock;
#[cfg(target_arch = "wasm32")]
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;

use forma_design::{MotionPhysicsTable, SafeAreaInsets, Theme};
use forma_kernel::{
    AccessibilityTree, ActionIntent, BackendKind, ColorRole, CommandId, CursorIcon, EventBus,
    EventType, FoldPosture, FormaError, FramePhase, FrameScheduler, FrameStats, InputSource, Key,
    KeyModifiers, LAYOUT_HYSTERESIS_DP, MAX_LAYOUT_PASSES, Modifiers, NativeViewId, NativeViewSlot,
    NodeArena, NodeId, NodeTable, PassOutcome, PointerButton, PointerSample, ReactiveGraph,
    RecordedSceneFrame, Rect, RenderBackend, ScrollDelta, SurfaceRole, TouchBatch, UiEvent,
    VirtualClock, run_layout_passes,
};
#[cfg(test)]
use forma_layout::run_layout_with_text;
use forma_layout::{Dimension, LayoutCacheTable, LeafText, Point, Size, Style, StyleTable};
use forma_text::{CacheStats, TextEngine};

use crate::bridge::TextBridgeAdapter;
use crate::geometry::GeometryIndex;
use crate::input::{GestureOutcome, InputRouter};
use crate::modifier::{CursorKind, ModifierOp, ModifierTransition, VisualStateSelector};
use crate::motion::{DEFAULT_PHYSICS, TransitionRuntime};
use crate::render::NullBackend;
use crate::scene::SceneGraph;
use crate::state_store::NodeStateStore;
use crate::telemetry::{PhaseHistogram, ProfilerSnapshot};
use crate::text_edit::TextEditorService;
use crate::visual::VisualThemeService;

#[cfg(test)]
use crate::input::GestureBinding;
#[cfg(test)]
use crate::paint::CustomPaint;
#[cfg(test)]
use forma_design::{BoxShadowSpec, FocusKind, FocusRingSpec};
#[cfg(test)]
use forma_kernel::{
    AdaptiveEnvironment, AxRelation, AxStates, EnvironmentSignal, PixelBuffer, ResolvedMaterial,
    ResolvedTokenSet, Role, SceneItem, Stroke,
};
#[cfg(test)]
use forma_layout::Overflow;
#[cfg(test)]
use paint::{damage_between, with_alpha};

#[cfg(not(target_arch = "wasm32"))]
static SYSTEM_LOCALE_PROVIDER: OnceLock<fn() -> String> = OnceLock::new();

#[cfg(target_arch = "wasm32")]
thread_local! {
    static SYSTEM_LOCALE_PROVIDER: std::cell::Cell<Option<fn() -> String>> =
        const { std::cell::Cell::new(None) };
}

fn is_valid_bcp47(tag: &str) -> bool {
    if tag.is_empty() || !tag.is_ascii() {
        return false;
    }
    let mut parts = tag.split('-');
    let Some(lang) = parts.next() else {
        return false;
    };
    if !(2..=3).contains(&lang.len()) || !lang.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    parts.all(|sub| (1..=8).contains(&sub.len()) && sub.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// Normalizes POSIX / BCP 47 locale strings identically to `forma-platform/src/common/locale.rs`
/// (stripping `.encoding` and `@modifier` before rejecting `"C"` / `"POSIX"`).
pub(crate) fn normalize_posix_locale(raw: &str) -> Option<String> {
    let trimmed = raw.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\0');
    let base_end = trimmed.find(['.', '@']).unwrap_or(trimmed.len());
    let base = trimmed[..base_end].trim();
    if base.is_empty() || base.eq_ignore_ascii_case("C") || base.eq_ignore_ascii_case("POSIX") {
        return None;
    }
    let replaced = base.replace('_', "-");
    if replaced.starts_with('-') || replaced.ends_with('-') || replaced.contains("--") {
        return None;
    }
    let mut out = String::with_capacity(replaced.len());
    for (idx, subtag) in replaced.split('-').enumerate() {
        if idx > 0 {
            out.push('-');
        }
        if idx == 0 {
            for b in subtag.bytes() {
                out.push(b.to_ascii_lowercase() as char);
            }
        } else if subtag.len() == 4 && subtag.bytes().all(|b| b.is_ascii_alphabetic()) {
            for (i, b) in subtag.bytes().enumerate() {
                out.push(if i == 0 {
                    b.to_ascii_uppercase() as char
                } else {
                    b.to_ascii_lowercase() as char
                });
            }
        } else if subtag.len() == 2 && subtag.bytes().all(|b| b.is_ascii_alphabetic()) {
            for b in subtag.bytes() {
                out.push(b.to_ascii_uppercase() as char);
            }
        } else {
            for b in subtag.bytes() {
                out.push(b.to_ascii_lowercase() as char);
            }
        }
    }
    is_valid_bcp47(&out).then_some(out)
}

#[cfg(not(target_arch = "wasm32"))]
fn query_posix_env_locale() -> Option<String> {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(key)
            && let Some(tag) = normalize_posix_locale(&val)
        {
            return Some(tag);
        }
    }
    None
}

/// Registers the platform backend's native `query_system_locale` provider once.
/// Returns `true` iff installed by this call (idempotent thereafter; zero `unsafe`).
pub fn register_system_locale_provider(provider: fn() -> String) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        SYSTEM_LOCALE_PROVIDER.set(provider).is_ok()
    }
    #[cfg(target_arch = "wasm32")]
    {
        SYSTEM_LOCALE_PROVIDER.with(|cell| {
            if cell.get().is_none() {
                cell.set(Some(provider));
                true
            } else {
                false
            }
        })
    }
}

/// Queries the active system locale (registered platform provider -> POSIX env -> `"en-US"`).
#[must_use]
pub fn query_system_locale() -> String {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(provider) = SYSTEM_LOCALE_PROVIDER.get() {
        return normalize_posix_locale(&provider()).unwrap_or_else(|| String::from("en-US"));
    }
    #[cfg(target_arch = "wasm32")]
    if let Some(provider) = SYSTEM_LOCALE_PROVIDER.with(std::cell::Cell::get) {
        return normalize_posix_locale(&provider()).unwrap_or_else(|| String::from("en-US"));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(tag) = query_posix_env_locale() {
        return tag;
    }
    String::from("en-US")
}

fn resolve_layout_direction(locale: &str) -> forma_layout::LayoutDirection {
    if forma_design::is_rtl_locale(locale) {
        forma_layout::LayoutDirection::Rtl
    } else {
        forma_layout::LayoutDirection::Ltr
    }
}

/// 文本两遍测量最多额外重排轮数(§4.4:最终宽度下高度失配时收口一次)。
const MAX_TEXT_SETTLE_ROUNDS: u32 = 1;

/// 脏矩形上限:超过则退化为整视口重绘(避免宿主端逐项开销失控)。
const MAX_DAMAGE_RECTS: usize = 32;

/// `content_clamp_ch` 换算像素宽度的保守字符均宽系数(em)。
const CH_WIDTH_EM: f32 = 0.6;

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

/// Owned snapshot of the focused editable node's text geometry (world coordinates).
#[derive(Clone, Debug, PartialEq)]
pub struct FocusedTextGeometry {
    /// Focused editable leaf text node ID.
    pub node: NodeId,
    /// Current UTF-8 text content.
    pub text: String,
    /// Caret UTF-8 byte offset, if explicitly set.
    pub caret_byte: Option<usize>,
    /// Caret rectangle in world coordinates (falls back to non-zero empty-text caret when absent).
    pub caret_rect: Option<Rect>,
    /// Active selection UTF-8 byte interval `[start, end)`.
    pub selection: Option<(usize, usize)>,
    /// Selection rectangles in world coordinates.
    pub selection_rects: Vec<Rect>,
}

/// M-8:单帧布局遍数复合硬上限 = 文本收口追加轮 × 单轮上限(`ADR-027`: `(1 + 1) * 4 = 8`)。
#[must_use]
pub const fn composite_layout_cap() -> u32 {
    (MAX_TEXT_SETTLE_ROUNDS + 1) * MAX_LAYOUT_PASSES
}

/// 仅失效需要文本高度收口的叶子及其到根的祖先链,保留未受影响兄弟子树缓存(`ADR-027`)。
pub(crate) fn invalidate_text_resettle_ancestors(
    cache: &mut LayoutCacheTable,
    tree: &forma_kernel::NodeArena,
    changed: &[NodeId],
) {
    let mut visited = NodeTable::new();
    for &leaf in changed {
        let mut cursor = Some(leaf);
        while let Some(node) = cursor {
            if visited.insert(node, ()).is_some() {
                break;
            }
            cache.remove_node(node);
            cursor = tree.parent(node).ok().flatten();
        }
    }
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

/// P7 发布的焦点文本输入法光标矩形(世界逻辑 px,SPEC-V3-02-R2)。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ImeCursorRect {
    /// 左边缘 X。
    pub x: f32,
    /// 顶边缘 Y。
    pub y: f32,
    /// 光标宽度。
    pub width: f32,
    /// 光标高度。
    pub height: f32,
}

/// Owned focused-text layout snapshot mapping view-local `(x, y)` (top-left logical dp)
/// to UTF-16 code unit offsets for AppKit `NSTextInputClient::characterIndexForPoint:`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImeHitTestSnapshot {
    /// Focused text leaf origin X in window-content top-left logical dp.
    pub origin_x: f32,
    /// Focused text leaf origin Y in window-content top-left logical dp.
    pub origin_y: f32,
    /// Ordered `(line_top, line_bottom, stops)` in layout-local logical dp;
    /// each stop is `(layout_x, utf16_offset)`.
    pub lines: Vec<forma_text::ImeHitTestLine>,
}

impl ImeHitTestSnapshot {
    /// Hit-test a view-local top-left point `(view_x, view_y)` and return the nearest UTF-16 offset.
    #[must_use]
    pub fn hit_test(&self, view_x: f32, view_y: f32) -> Option<usize> {
        if !view_x.is_finite() || !view_y.is_finite() || self.lines.is_empty() {
            return None;
        }
        let lx = view_x - self.origin_x;
        let ly = view_y - self.origin_y;
        let (_, _, stops) = self.lines.iter().min_by(|(t0, b0, _), (t1, b1, _)| {
            let d0 = if ly < *t0 {
                *t0 - ly
            } else if ly > *b0 {
                ly - *b0
            } else {
                0.0
            };
            let d1 = if ly < *t1 {
                *t1 - ly
            } else if ly > *b1 {
                ly - *b1
            } else {
                0.0
            };
            d0.total_cmp(&d1)
        })?;
        stops
            .iter()
            .min_by(|(x0, o0), (x1, o1)| {
                (*x0 - lx)
                    .abs()
                    .total_cmp(&(*x1 - lx).abs())
                    .then_with(|| o0.cmp(o1))
            })
            .map(|&(_, offset)| offset)
    }
}

/// Cache key for `ImeHitTestSnapshot` (includes monotonic `edit_revision` so same-length edits
/// and style updates always invalidate the cached snapshot).
pub(crate) type ImeHitTestCacheKey = (NodeId, u64, u32, u32, u32, u32);

/// Unified hit-test outcome distinguishing UI nodes from embedded native views (`SPEC-V4-06-R1`).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum PointerHitTarget {
    /// Hit landed on a retained UI node (including floating overlays and occluding UI over native views).
    UiNode(NodeId),
    /// Hit landed on an unoccluded, visible region of a [`NativeViewSlot`].
    NativeView(NativeViewId),
}

/// 跨端无障碍反向语义动作(VoiceOver / UIA / AT-SPI2 统一注入,SPEC-V3-02-R4)。
#[derive(Clone, Debug, PartialEq)]
pub enum AxAction {
    /// 触发点击 / 默认激活。
    Press,
    /// 请求语义焦点。
    Focus,
    /// 滚动偏移增量(逻辑 px)。
    ScrollBy {
        /// 水平增量。
        dx: f32,
        /// 垂直增量。
        dy: f32,
    },
    /// 直接设置可编辑文本节点值。
    SetValue(String),
}

/// 扩展输入变体(与既有 [`EngineInput`] 并存以保持零破坏兼容,SPEC-V3-02-R1/R2/R4)。
#[derive(Clone, Debug, PartialEq)]
pub enum ExtendedEngineInput {
    /// 携带完整 4 位修饰键与可选键名的键盘事件。
    Key {
        /// 映射后的内核键位(非导航键可为 `None`)。
        key: Option<Key>,
        /// 归一化键名(如 `"k"`、`"p"`、`"Tab"`)。
        key_name: Option<String>,
        /// 完整修饰键位掩码(`SHIFT`/`CTRL`/`ALT`/`META`)。
        modifiers: KeyModifiers,
        /// `true` 为按下,`false` 为抬起。
        pressed: bool,
        /// 输入来源。
        source: InputSource,
    },
    /// 携带显式按键身份的指针事件(支持右键菜单 `PointerButton::Secondary`)。
    Pointer {
        /// 指针事件类型。
        event_type: EventType,
        /// 指针按键。
        button: PointerButton,
        /// 视口坐标(逻辑 px)。
        at: Point<f32>,
        /// 输入来源。
        source: InputSource,
    },
    /// 有界多指触控快照(上限 10 点)。
    Touch(TouchBatch),
    /// 输入法预编辑更新(空串表示取消组合并保持 Undo 历史干净)。
    ImePreedit {
        /// 预编辑文本。
        text: String,
        /// 光标 UTF-16 偏移。
        cursor_utf16: u32,
    },
    /// 输入法最终提交文本。
    ImeCommit {
        /// 提交文本。
        text: String,
    },
    /// 原生辅助技术反向语义动作。
    SemanticAction {
        /// 目标节点句柄(失效或未注册时安全忽略)。
        node_id: NodeId,
        /// 语义动作。
        action: AxAction,
    },
    /// 无损多模态指针/触控/手写笔事件（`SPEC-V4-04-R1`）。
    PointerEvent {
        /// 指针事件类型。
        event_type: EventType,
        /// 完整指针采样。
        sample: PointerSample,
        /// 4 位结构化修饰键快照。
        modifiers: Modifiers,
        /// 输入来源。
        source: InputSource,
    },
    /// 系统取消指定指针跟踪（不合成 `PointerUp`/`Click`）。
    CancelPointer {
        /// 被取消的指针 ID。
        pointer_id: u32,
    },
    /// 无损双轴滚动/动量阶段事件（`+dx` 向右、`+dy` 向下）。
    Scroll {
        /// 视口坐标(逻辑 px)。
        at: Point<f32>,
        /// 双轴增量与阶段。
        delta: ScrollDelta,
        /// 4 位结构化修饰键快照。
        modifiers: Modifiers,
        /// 输入来源。
        source: InputSource,
    },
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
    /// `visual.opacity` 节点不透明度表条目数。
    pub opacity: usize,
    /// `scene.z_indices` 节点层级表条目数。
    pub z_indices: usize,
    /// `scene.content_clamps` 节点行宽上限表条目数。
    pub content_clamps: usize,
    /// `cursors` 节点光标形状表条目数。
    pub cursors: usize,
    /// `focusables` 节点显式可聚焦覆盖表条目数。
    pub focusables: usize,
    /// `focus_orders` 节点焦点顺序权重表条目数。
    pub focus_orders: usize,
    /// `ax_live_regions` 无障碍实时播报策略表条目数。
    pub ax_live_regions: usize,
    /// `node_transitions` 节点声明式过渡表条目数。
    pub node_transitions: usize,
    /// `when_states` 节点条件视觉状态覆盖表条目数。
    pub when_states: usize,
    /// `agent_actions` 节点 Agent 工具动作表条目数。
    pub agent_actions: usize,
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

#[cfg(target_arch = "wasm32")]
static WASM_MONOTONIC_NS: AtomicU64 = AtomicU64::new(0);
#[cfg(target_arch = "wasm32")]
static WASM_MONOTONIC_SET: AtomicBool = AtomicBool::new(false);

/// 设置 `wasm32` 单调观测时钟(纳秒);只接受单调推进(`fetch_max`)以防回退。
///
/// 未设置时 [`monotonic_now_ns`] 每次递增 `1_000` ns;设置后每次读取递增 `1` ns,
/// 确保同一帧内连续采样的耗时差值仍严格单调非零。
#[cfg(target_arch = "wasm32")]
pub fn set_monotonic_clock_ns(ns: u64) {
    WASM_MONOTONIC_NS.fetch_max(ns, Ordering::Release);
    WASM_MONOTONIC_SET.store(true, Ordering::Release);
}

pub(crate) fn monotonic_now_ns() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        let step = if WASM_MONOTONIC_SET.load(Ordering::Acquire) {
            1
        } else {
            1_000
        };
        let mut cur = WASM_MONOTONIC_NS.load(Ordering::Acquire);
        loop {
            let next = cur.saturating_add(step);
            match WASM_MONOTONIC_NS.compare_exchange_weak(
                cur,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return next,
                Err(actual) => cur = actual,
            }
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_nanos() as u64
    }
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
    /// Live GPU allocation bytes reported by `RenderBackend::gpu_memory_bytes()` (`None` on CPU backends).
    pub gpu_bytes: Option<u64>,
}

/// Flat owned diagnostic envelope for non-desktop & web HUDs (`SPEC-V4-05-R1`).
///
/// Covers CPU/scene watermarks; Task 5 (`W40-WP5`) wires `RenderBackend::gpu_memory_bytes()`
/// and `ProfilerSnapshot` directly in `apps/forma-inspect/`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HostDiagnostics {
    /// Active render backend discriminant (`forma_kernel::BackendKind`).
    pub backend: BackendKind,
    /// Current backing pixel buffer size in bytes.
    pub pixel_buffer_bytes: u64,
    /// Current retained scene command size in bytes.
    pub retained_scene_bytes: u64,
    /// Most recent whole-frame duration in microseconds (`telemetry().frame_last_ns() / 1_000`).
    pub last_frame_us: u64,
    /// Active `RenderLevel` discriminant (`0..=3`).
    pub render_level: u8,
}

/// Per-node undo snapshot used by [`UiCommandExecutor::apply_bytes_rollback_safe`].
pub(crate) struct NodeUndoSnapshot {
    style: Option<Style>,
    leaf_text: Option<LeafText>,
    action_intent: Option<ActionIntent>,
    z_index: Option<i16>,
    content_clamp: Option<u16>,
    color: Option<[u8; 4]>,
    color_role: Option<ColorRole>,
    ink_color: Option<[u8; 4]>,
    ink_color_role: Option<ColorRole>,
    surface_role: Option<SurfaceRole>,
    surface_material: Option<forma_kernel::ResolvedMaterial>,
    border: Option<forma_kernel::Stroke>,
    border_role: Option<ColorRole>,
    corner_radii: Option<[f32; 4]>,
    shadow: Option<forma_design::BoxShadowSpec>,
    custom_paint: Option<crate::paint::CustomPaint>,
    opacity: Option<f32>,
    cursor: Option<CursorKind>,
    focusable: Option<bool>,
    focus_order: Option<i16>,
    transitions: Option<Vec<ModifierTransition>>,
    when_state: Option<Vec<(VisualStateSelector, Vec<ModifierOp>)>>,
    scroll_offset: Option<f32>,
    gestures: Vec<crate::input::GestureBinding>,
    pub(crate) parent_pos: Option<(NodeId, usize)>,
}

/// Engine-wide checkpoint for transactional `.fuic` hot-reload rollback (`ADR-027`).
pub(crate) struct EngineRollbackCheckpoint {
    overlay_stack: Vec<OverlayEntry>,
    trapped_overlay_nodes: Vec<NodeId>,
    focus_trap_stack: Vec<(NodeId, Option<NodeId>)>,
    ax: AccessibilityTree,
    command_handlers: Vec<(NodeId, Vec<CommandId>)>,
    shortcut_bindings: Vec<(String, KeyModifiers, CommandId)>,
    triggered_shortcuts: Vec<CommandId>,
    editor_snapshot: crate::text_edit::EditorRollbackSnapshot,
    state_store_snapshot: crate::state_store::StateStoreCheckpoint,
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
    scale_factor: f32,
    locale: String,
    layout_direction: forma_layout::LayoutDirection,
    safe_area: SafeAreaInsets,
    fold_posture: FoldPosture,
    clock: VirtualClock,
    blocked_actions: u32,
    frame: u64,
    last_report: Option<TickReport>,
    last_frame_stats: Option<FrameStats>,
    last_reactive_eval_count: u64,
    last_render_batches: u32,
    last_reactive_errors: Vec<FormaError>,
    last_scene: Option<Arc<RecordedSceneFrame>>,
    last_layout_root: Option<NodeId>,
    last_geometry_root: Option<NodeId>,
    last_scene_root: Option<NodeId>,
    last_scene_viewport: Size<f32>,
    has_valid_scene: bool,
    protected_nodes: NodeTable<()>,
    focus_trap_stack: Vec<(NodeId, Option<NodeId>)>,
    overlay_stack: Vec<OverlayEntry>,
    trapped_overlay_nodes: NodeTable<()>,
    command_handlers: NodeTable<Vec<CommandId>>,
    cursors: NodeTable<CursorKind>,
    focusables: NodeTable<bool>,
    focus_orders: NodeTable<i16>,
    node_transitions: NodeTable<Vec<ModifierTransition>>,
    when_states: NodeTable<Vec<(VisualStateSelector, Vec<ModifierOp>)>>,
    shortcut_bindings: Vec<(String, KeyModifiers, CommandId)>,
    triggered_shortcuts: Vec<CommandId>,
    last_key_modifiers: KeyModifiers,
    last_pointer_button: Option<PointerButton>,
    last_pointer_sample: Option<PointerSample>,
    last_scroll_delta: Option<ScrollDelta>,
    last_legacy_wheel_consumed: Vec<bool>,
    last_extended_scroll_consumed: Vec<bool>,
    last_pointer_hit: Option<NodeId>,
    active_cursor: CursorIcon,
    pending_pointer_buttons: Vec<(Option<NodeId>, PointerButton, EventType, Point<f32>)>,
    active_touches: TouchBatch,
    native_view_slots: Vec<NativeViewSlot>,
    last_ime_cursor_rect: Option<ImeCursorRect>,
    cached_ime_hit_test: Option<(ImeHitTestCacheKey, ImeHitTestSnapshot)>,
    telemetry: PhaseHistogram,
    telemetry_clock: TelemetryClock,
    #[cfg(test)]
    pub(crate) style_table_clones: u64,
    #[cfg(test)]
    pub(crate) last_resettle_retained_nodes: Vec<NodeId>,
}

impl FrameEngine {
    /// 构造:各子系统零值初始化,后端默认占位。
    #[must_use]
    pub fn new(viewport: Size<f32>) -> Self {
        let mut text = TextEngine::new();
        text.register_embedded_noto_sans();
        let locale = query_system_locale();
        let layout_direction = resolve_layout_direction(&locale);
        Self {
            scene: SceneGraph::new(),
            geometry: GeometryIndex::default(),
            cache: LayoutCacheTable::new(),
            text,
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
            scale_factor: 1.0,
            locale,
            layout_direction,
            safe_area: SafeAreaInsets::zero(),
            fold_posture: FoldPosture::default(),
            clock: VirtualClock::new(0),
            blocked_actions: 0,
            frame: 0,
            last_report: None,
            last_frame_stats: None,
            last_reactive_eval_count: 0,
            last_render_batches: 0,
            last_reactive_errors: Vec::new(),
            last_scene: None,
            last_layout_root: None,
            last_geometry_root: None,
            last_scene_root: None,
            last_scene_viewport: viewport,
            has_valid_scene: false,
            protected_nodes: NodeTable::new(),
            focus_trap_stack: Vec::new(),
            overlay_stack: Vec::new(),
            trapped_overlay_nodes: NodeTable::new(),
            command_handlers: NodeTable::new(),
            cursors: NodeTable::new(),
            focusables: NodeTable::new(),
            focus_orders: NodeTable::new(),
            node_transitions: NodeTable::new(),
            when_states: NodeTable::new(),
            shortcut_bindings: Vec::new(),
            triggered_shortcuts: Vec::new(),
            last_key_modifiers: KeyModifiers::default(),
            last_pointer_button: None,
            last_pointer_sample: None,
            last_scroll_delta: None,
            last_legacy_wheel_consumed: Vec::new(),
            last_extended_scroll_consumed: Vec::new(),
            last_pointer_hit: None,
            active_cursor: CursorIcon::Default,
            pending_pointer_buttons: Vec::new(),
            active_touches: TouchBatch::new(),
            native_view_slots: Vec::new(),
            last_ime_cursor_rect: None,
            cached_ime_hit_test: None,
            telemetry: PhaseHistogram::default(),
            telemetry_clock: monotonic_now_ns,
            #[cfg(test)]
            style_table_clones: 0,
            #[cfg(test)]
            last_resettle_retained_nodes: Vec::new(),
        }
    }

    /// Active display scale factor (DPR) passed to `run_layout_with_text_dpr_dir`.
    #[must_use]
    pub const fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// Update display scale factor (DPR) for physical-pixel layout rounding.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `scale_factor` is non-finite or `<= 0.0`.
    pub fn set_scale_factor(&mut self, scale_factor: f32) -> Result<(), FormaError> {
        if !scale_factor.is_finite() || scale_factor <= 0.0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("scale_factor must be finite and > 0.0, got {scale_factor}"),
            });
        }
        if self.scale_factor.to_bits() != scale_factor.to_bits() {
            self.scale_factor = scale_factor;
            self.scene.mark_structure_dirty();
        }
        Ok(())
    }

    /// Active layout writing direction (`Ltr` or `Rtl`).
    #[must_use]
    pub const fn layout_direction(&self) -> forma_layout::LayoutDirection {
        self.layout_direction
    }

    /// Explicitly override the layout writing direction, invalidating layout when changed.
    pub fn set_layout_direction(&mut self, direction: forma_layout::LayoutDirection) {
        if self.layout_direction != direction {
            self.layout_direction = direction;
            self.scene.mark_structure_dirty();
        }
    }

    /// Owned copy of the active BCP 47 locale tag used to derive layout direction.
    #[must_use]
    pub fn locale(&self) -> String {
        self.locale.clone()
    }

    /// Update the active locale tag (blank defaults to `"en-US"`) and recompute layout direction.
    pub fn set_locale(&mut self, locale: impl Into<String>) {
        let raw = locale.into();
        let trimmed = raw.trim();
        let next = if trimmed.is_empty() {
            String::from("en-US")
        } else {
            trimmed.to_owned()
        };
        let next_dir = resolve_layout_direction(&next);
        let locale_changed = self.locale != next;
        self.locale = next;
        if self.layout_direction != next_dir || locale_changed {
            self.layout_direction = next_dir;
            self.scene.mark_structure_dirty();
        }
    }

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
    pub fn surface_material(&self, node: NodeId) -> Option<forma_kernel::ResolvedMaterial> {
        self.visual.surface_materials.get(node).copied()
    }
    /// 查询节点光标字节索引。
    #[must_use]
    pub fn caret(&self, node: NodeId) -> Option<usize> {
        self.editor.caret.get(node).copied()
    }
    /// Query the BiDi caret affinity stored for `node` (`SPEC-V6-05-R3`).
    #[must_use]
    pub fn text_caret_affinity(&self, node: NodeId) -> Option<forma_text::CaretAffinity> {
        self.editor.caret_affinity.get(node).copied()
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
    /// Snapshot of reactive flush and render batch/draw-call counters for the last frame.
    #[must_use]
    pub fn profiler_snapshot(&self) -> ProfilerSnapshot {
        ProfilerSnapshot {
            reactive_eval_count: self.last_reactive_eval_count,
            reactive_duration_us: self.telemetry.last_ns(FramePhase::ReactiveFlush) / 1_000,
            render_batches: self.last_render_batches,
            draw_calls: self.last_frame_stats.as_ref().map_or(0, |s| s.draw_calls),
        }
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
    /// 切换运行时主题并同步解析令牌集、焦点环规格与动效物理参数。
    pub fn set_theme(&mut self, theme: Arc<Theme>) {
        let tokens = theme.resolved_tokens();
        let mut focus_spec = theme.focus_ring_spec();
        // Preserve resolved-token clamping (e.g. HighContrast opaque FocusRing) over raw theme color.
        focus_spec.color = tokens.get(ColorRole::FocusRing);
        self.visual.theme = Arc::clone(&theme);
        self.visual.set_resolved_tokens(tokens);
        self.visual.focus_ring_spec = focus_spec;
        self.visual.focus_ring_color = focus_spec.color;
        self.motion_physics = theme.tokens.physics;
        self.scene.mark_structure_dirty();
    }
    /// 当前运行时主题(`Arc<Theme>`)。
    #[must_use]
    pub fn theme(&self) -> &Arc<Theme> {
        &self.visual.theme
    }
    /// 检查当前相位是否允许树结构变更(P3 起至帧末禁增删节点)。
    pub fn check_tree_mutation(&self) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()
    }
    /// 检查当前帧相位是否允许写操作(委托 [`FrameScheduler::check_tree_mutation`]:
    /// Idle 与 P0–P2 返回 `Ok(())`,P3–P7 返回 `Err(FormaError::GuardViolation(phase))`)。
    pub fn check_write_guard(&self) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()
    }
    /// 焦点文本域的 P7 输入法光标矩形(世界逻辑 px,SPEC-V3-02-R2)。
    #[must_use]
    pub fn ime_cursor_rect(&self) -> Option<ImeCursorRect> {
        self.last_ime_cursor_rect
    }
    /// 最近一次键盘输入携带的完整修饰键位掩码。
    #[must_use]
    pub fn last_key_modifiers(&self) -> KeyModifiers {
        self.last_key_modifiers
    }
    /// 最近一次指针输入携带的按键。
    #[must_use]
    pub fn last_pointer_button(&self) -> Option<PointerButton> {
        self.last_pointer_button
    }
    /// 最近一次无损多模态指针采样。
    #[must_use]
    pub fn last_pointer_sample(&self) -> Option<PointerSample> {
        self.last_pointer_sample
    }
    /// 最近一次无损双轴滚动增量与阶段。
    #[must_use]
    pub fn last_scroll_delta(&self) -> Option<ScrollDelta> {
        self.last_scroll_delta
    }
    /// Per-event scroll consumption flags for legacy `EventType::Wheel` inputs in the last tick.
    #[must_use]
    pub fn last_legacy_wheel_consumed(&self) -> Vec<bool> {
        self.last_legacy_wheel_consumed.clone()
    }
    /// Per-event scroll consumption flags for `ExtendedEngineInput::Scroll` events in the last tick.
    #[must_use]
    pub fn last_extended_scroll_consumed(&self) -> Vec<bool> {
        self.last_extended_scroll_consumed.clone()
    }
    /// 当前悬停命中的有效 OS 光标图标（`SPEC-V4-04-R1`）。
    #[must_use]
    pub fn active_cursor(&self) -> CursorIcon {
        self.active_cursor
    }
    /// 排空非主键/显式按键指针事件队列 `(hit_target, button, event_type, at)`（如右键菜单触发）。
    pub fn drain_pointer_button_events(
        &mut self,
    ) -> Vec<(Option<NodeId>, PointerButton, EventType, Point<f32>)> {
        std::mem::take(&mut self.pending_pointer_buttons)
    }
    /// 最近一次多指触控快照(最多 10 点)。
    #[must_use]
    pub fn active_touches(&self) -> TouchBatch {
        self.active_touches
    }
    /// 注册跨端键名快捷键绑定(大小写无关匹配;相同键与修饰键覆盖旧绑定,SPEC-V3-02-R1)。
    pub fn register_shortcut(
        &mut self,
        key_name: impl Into<String>,
        modifiers: KeyModifiers,
        command: CommandId,
    ) {
        let normalized = key_name.into().to_ascii_lowercase();
        if let Some((_, _, slot)) = self
            .shortcut_bindings
            .iter_mut()
            .find(|(name, mods, _)| *name == normalized && *mods == modifiers)
        {
            *slot = command;
        } else {
            self.shortcut_bindings
                .push((normalized, modifiers, command));
        }
    }
    /// 排空已触发的快捷键命令 ID。
    pub fn drain_triggered_shortcuts(&mut self) -> Vec<CommandId> {
        std::mem::take(&mut self.triggered_shortcuts)
    }
    /// 记录完整 4 位修饰键并匹配快捷键绑定。
    ///
    /// 仅 [`InputSource::Human`] 可触发快捷键命令:`FrameEngine` 不持有
    /// `CommandRegistry` 的 `RiskTier` 元数据,非人类合成按键不得借快捷键绕过 HITL 闸门。
    pub fn dispatch_key_modifiers(
        &mut self,
        key_name: &str,
        modifiers: KeyModifiers,
        pressed: bool,
        source: InputSource,
    ) -> Option<CommandId> {
        match source {
            InputSource::Human => {}
            InputSource::Agent | InputSource::System => return None,
        }
        self.last_key_modifiers = modifiers;
        if !pressed {
            return None;
        }
        let normalized = key_name.to_ascii_lowercase();
        let matched = self
            .shortcut_bindings
            .iter()
            .find(|(name, mods, _)| *name == normalized && *mods == modifiers)
            .map(|(_, _, cmd)| *cmd);
        if let Some(cmd) = matched {
            self.triggered_shortcuts.push(cmd);
        }
        matched
    }
    /// 执行一条来自辅助技术的反向语义动作;未注册或过期 `NodeId` 安全忽略返回 `Ok(false)`。
    pub fn apply_semantic_action(
        &mut self,
        root: NodeId,
        node_id: NodeId,
        action: AxAction,
    ) -> Result<bool, FormaError> {
        if !self.ax.is_registered(node_id) || self.scene.tree.flags(node_id).is_err() {
            return Ok(false);
        }
        let _ = root;
        match action {
            AxAction::Press => {
                self.bus.dispatch(
                    &self.scene.tree,
                    EventType::Click,
                    InputSource::System,
                    node_id,
                )?;
                Ok(true)
            }
            AxAction::Focus => {
                self.set_focus(Some(node_id))?;
                Ok(true)
            }
            AxAction::ScrollBy { dx, dy } => {
                if dx != 0.0 {
                    return Err(FormaError::InvalidOperation {
                        reason: "horizontal ScrollBy (dx != 0) is not yet supported in FrameEngine"
                            .to_owned(),
                    });
                }
                self.scroll_from_hit(node_id, dy, f32::EPSILON)
            }
            AxAction::SetValue(text) => {
                let Some((font_size, weight, line_height_px)) = self
                    .scene
                    .leaf_texts
                    .get(node_id)
                    .map(|l| (l.font_size, l.weight, l.line_height_px))
                else {
                    return Ok(false);
                };
                self.set_leaf_text(node_id, text, font_size, weight, line_height_px);
                Ok(true)
            }
        }
    }
    /// 带基础输入与扩展输入队列驱动一帧(在 P0 守卫内执行全部扩展输入,SPEC-V3-02/V4-04)。
    pub fn tick_with_extended_inputs(
        &mut self,
        graph: &ReactiveGraph,
        root: NodeId,
        inputs: &[EngineInput],
        extended: &[ExtendedEngineInput],
    ) -> Result<TickReport, FormaError> {
        self.scheduler.begin_frame()?;
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.run_frame_with_extended(graph, root, inputs, extended)
        }));
        graph.set_write_guard(None);
        self.scheduler.end_frame();
        match outcome {
            Ok(result) => result,
            Err(payload) => {
                self.scene.mark_structure_dirty();
                std::panic::resume_unwind(payload);
            }
        }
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

    /// 内部全部表条目数快照(`SPEC-02-AC1` 卸载基线验证)。
    #[must_use]
    pub fn table_counts(&self) -> TableCounts {
        self.collect_table_counts()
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
            self.run_frame_with_extended(graph, root, inputs, &[])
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

    /// 取消指定指针的捕获与手势竞技场跟踪;若任一状态被清除则返回 `true`。
    pub fn cancel_pointer(&mut self, pointer_id: u32) -> bool {
        let cleared_capture = self.input.take_captured(pointer_id).is_some();
        let cleared_arena = self
            .input
            .arena
            .captured_pointer_target(pointer_id)
            .is_some();
        self.input.arena.cancel_pointer(pointer_id);
        let cleared_drag = if self.editor.dragging_pointer == Some(pointer_id) {
            self.editor.dragging_node = None;
            self.editor.dragging_pointer = None;
            self.editor.drag_selection_moved = false;
            true
        } else {
            false
        };
        cleared_capture || cleared_arena || cleared_drag
    }

    /// P0 统一投递指定指针事件到手势竞技场并追加待处理结果。
    fn feed_gesture(
        &mut self,
        pointer_id: u32,
        event_type: EventType,
        target: Option<NodeId>,
        at: Point<f32>,
        drag_threshold: f32,
    ) -> bool {
        let (outcomes, suppress) = self.input.arena.feed_pointer(
            pointer_id,
            event_type,
            target,
            at,
            self.clock.now_ns(),
            drag_threshold,
            self.viewport.width,
        );
        self.pending_gesture_outcomes.extend(outcomes);
        suppress
    }

    /// Resolve a hit-test node to its owning `(Role::TextInput, text_leaf)` pair, if any.
    fn editable_text_target_for_hit(&self, hit: NodeId) -> Option<(NodeId, NodeId)> {
        if self.ax.role(hit) == Ok(forma_kernel::Role::TextInput) {
            let leaf =
                self.editor
                    .text_edit_target(&self.scene.tree, &self.ax, &self.scene, hit)?;
            return Some((hit, leaf));
        }
        self.scene.leaf_texts.get(hit)?;
        let mut cursor = self.scene.tree.parent(hit).ok().flatten();
        while let Some(anc) = cursor {
            if self.ax.role(anc) == Ok(forma_kernel::Role::TextInput) {
                return (self.editor.text_edit_target(
                    &self.scene.tree,
                    &self.ax,
                    &self.scene,
                    anc,
                ) == Some(hit))
                .then_some((anc, hit));
            }
            cursor = self.scene.tree.parent(anc).ok().flatten();
        }
        None
    }

    /// 路由单条带显式 `pointer_id` 的 P0 指针事件;返回 `None` 表示被模态浮层/遮罩拦截。
    /// `primary_shift` 为 `Some(shift)` 表示主键按下/移动/抬起,`None` 表示非主键。
    fn route_p0_pointer(
        &mut self,
        root: NodeId,
        pointer_id: u32,
        event_type: EventType,
        at: Point<f32>,
        drag_threshold: f32,
        primary_shift: Option<bool>,
    ) -> Result<Option<(Option<NodeId>, NodeId, bool)>, FormaError> {
        let hit_target = self.hit_test_with_native_views(root, at)?;
        let hit = match hit_target {
            Some(PointerHitTarget::UiNode(node)) => Some(node),
            Some(PointerHitTarget::NativeView(_)) | None => None,
        };
        let hits_native_view = matches!(hit_target, Some(PointerHitTarget::NativeView(_)));
        match event_type {
            EventType::PointerDown => {
                if let Some(top) = self.overlay_stack.last().copied()
                    && (top.dismiss_on_outside || top.modal_scrim)
                    && !hit.is_some_and(|h| self.is_node_within_subtree(h, top.node))
                {
                    if top.dismiss_on_outside {
                        let _ = self.pop_overlay();
                    }
                    let _ = self.cancel_pointer(pointer_id);
                    return Ok(None);
                }
                if self.blocked_by_modal_scrim(hit) {
                    let _ = self.cancel_pointer(pointer_id);
                    return Ok(None);
                }
                if hits_native_view {
                    let _ = self.input.take_captured(pointer_id);
                    return Ok(None);
                }
                if let Some(h) = hit {
                    self.input.set_captured(pointer_id, h);
                } else {
                    let _ = self.input.take_captured(pointer_id);
                }
                if let Some(shift) = primary_shift
                    && let Some(h) = hit
                    && let Some((owner_input, text_target)) = self.editable_text_target_for_hit(h)
                {
                    // Focus the owning Role::TextInput and suppress GestureArena drag capture so
                    // selecting text does not scroll parent containers.
                    let _ = self.set_focus(Some(owner_input));
                    let _ = self.drag_select_text(text_target, at.x, at.y, shift);
                    self.editor.dragging_node = Some(text_target);
                    self.editor.dragging_pointer = Some(pointer_id);
                    self.editor.drag_selection_moved = false;
                    return Ok(Some((Some(h), h, false)));
                }
                let gesture_target = self.resolve_gesture_target(hit);
                self.feed_gesture(
                    pointer_id,
                    EventType::PointerDown,
                    gesture_target,
                    at,
                    drag_threshold,
                );
                Ok(Some((
                    hit,
                    hit.unwrap_or_else(|| self.ax.focus().unwrap_or(root)),
                    false,
                )))
            }
            EventType::PointerMove => {
                if self.editor.dragging_pointer == Some(pointer_id)
                    && let Some(text_target) = self.editor.dragging_node
                {
                    let captured = self
                        .input
                        .arena
                        .captured_pointer_target(pointer_id)
                        .or(self.input.captured(pointer_id));
                    let guard_target = captured.unwrap_or(text_target);
                    if self.blocked_by_modal_scrim(Some(guard_target)) {
                        let _ = self.cancel_pointer(pointer_id);
                        self.last_pointer_hit = None;
                        self.active_cursor = CursorIcon::Default;
                        return Ok(None);
                    }
                    let prev_sel = self.editor.selection.get(text_target).copied();
                    let _ = self.drag_select_text(text_target, at.x, at.y, true);
                    if self.editor.selection.get(text_target).copied() != prev_sel {
                        self.editor.drag_selection_moved = true;
                    }
                    self.last_pointer_hit = Some(guard_target);
                    self.active_cursor = CursorIcon::Text;
                    return Ok(Some((Some(guard_target), guard_target, false)));
                }
                if let Some(locked) = self.input.arena.captured_pointer_target(pointer_id) {
                    if self.blocked_by_modal_scrim(Some(locked)) {
                        let _ = self.cancel_pointer(pointer_id);
                        self.last_pointer_hit = None;
                        self.active_cursor = CursorIcon::Default;
                        return Ok(None);
                    }
                    self.last_pointer_hit = Some(locked);
                    self.active_cursor = self.effective_cursor(locked);
                    self.feed_gesture(
                        pointer_id,
                        EventType::PointerMove,
                        Some(locked),
                        at,
                        drag_threshold,
                    );
                    Ok(Some((Some(locked), locked, false)))
                } else if self.blocked_by_modal_scrim(hit) || hits_native_view {
                    self.last_pointer_hit = None;
                    self.active_cursor = CursorIcon::Default;
                    Ok(None)
                } else {
                    self.last_pointer_hit = hit;
                    self.active_cursor =
                        hit.map_or(CursorIcon::Default, |n| self.effective_cursor(n));
                    Ok(Some((
                        hit,
                        hit.unwrap_or_else(|| self.ax.focus().unwrap_or(root)),
                        false,
                    )))
                }
            }
            EventType::PointerUp => {
                if self.editor.dragging_pointer == Some(pointer_id) {
                    let text_target = self.editor.dragging_node.take();
                    self.editor.dragging_pointer = None;
                    let moved = core::mem::take(&mut self.editor.drag_selection_moved);
                    let captured = self.input.captured(pointer_id);
                    if let Some(target) = captured.or(hit).or(text_target) {
                        if self.blocked_by_modal_scrim(Some(target)) {
                            let _ = self.input.take_captured(pointer_id);
                            return Ok(None);
                        }
                        return Ok(Some((Some(target), target, moved)));
                    }
                    let _ = self.input.take_captured(pointer_id);
                    return Ok(None);
                }
                let locked = self.input.arena.captured_pointer_target(pointer_id);
                let locked_allowed = locked.is_some_and(|l| !self.blocked_by_modal_scrim(Some(l)));
                if !locked_allowed && self.blocked_by_modal_scrim(hit) {
                    let _ = self.cancel_pointer(pointer_id);
                    return Ok(None);
                }
                let was_dragging_before = self.input.arena.is_pointer_dragging(pointer_id);
                let up_target = locked.or_else(|| self.resolve_gesture_target(hit));
                let suppress = self.feed_gesture(
                    pointer_id,
                    EventType::PointerUp,
                    up_target,
                    at,
                    drag_threshold,
                );
                if was_dragging_before
                    && let Some(drag_target) = locked
                    && locked_allowed
                {
                    let hit_out = (!self.blocked_by_modal_scrim(hit)).then_some(hit).flatten();
                    Ok(Some((hit_out, drag_target, suppress)))
                } else if let Some(target) = hit {
                    if self.blocked_by_modal_scrim(hit) {
                        let _ = self.input.take_captured(pointer_id);
                        return Ok(None);
                    }
                    Ok(Some((Some(target), target, suppress)))
                } else {
                    let _ = self.input.take_captured(pointer_id);
                    Ok(None)
                }
            }
            EventType::Wheel | EventType::Click => {
                if self.blocked_by_modal_scrim(hit) || hits_native_view {
                    return Ok(None);
                }
                Ok(Some((
                    hit,
                    hit.unwrap_or_else(|| self.ax.focus().unwrap_or(root)),
                    false,
                )))
            }
            _ => Ok(None),
        }
    }

    /// 处理单条 P0 输入;返回 `None` 表示事件被模态浮层/遮罩拦截吞掉。
    fn route_p0_input(
        &mut self,
        root: NodeId,
        input: &EngineInput,
        drag_threshold: f32,
    ) -> Result<Option<(Option<NodeId>, NodeId, bool)>, FormaError> {
        match input.event_type {
            EventType::PointerDown
            | EventType::PointerUp
            | EventType::PointerMove
            | EventType::Click
            | EventType::Wheel => self.route_p0_pointer(
                root,
                0,
                input.event_type,
                input.at,
                drag_threshold,
                Some(input.shift),
            ),
            EventType::KeyDown => {
                // 解析 Escape 真实目标以避免 run_frame 与 apply_key_action 双重派发 KeyDown。
                let target = if input.key == Some(Key::Escape) {
                    self.overlay_stack
                        .last()
                        .map(|e| e.node)
                        .or_else(|| self.active_focus_trap())
                        .or_else(|| self.ax.focus())
                        .unwrap_or(root)
                } else {
                    self.ax.focus().unwrap_or(root)
                };
                Ok(Some((None, target, false)))
            }
            EventType::KeyUp | EventType::Input => {
                Ok(Some((None, self.ax.focus().unwrap_or(root), false)))
            }
        }
    }

    fn dispatch_legacy_p0_input(
        &mut self,
        root: NodeId,
        input: &EngineInput,
        drag_threshold: f32,
    ) -> Result<(), FormaError> {
        let Some((hit_target, dispatch_target, suppress_click)) =
            self.route_p0_input(root, input, drag_threshold)?
        else {
            if input.event_type == EventType::Wheel {
                self.last_legacy_wheel_consumed.push(false);
            }
            return Ok(());
        };
        self.bus.dispatch(
            &self.scene.tree,
            input.event_type,
            input.source,
            dispatch_target,
        )?;
        if input.event_type == EventType::PointerUp {
            let captured = self.input.take_captured(0);
            if let Some(hit) = hit_target
                && captured == Some(hit)
                && !suppress_click
            {
                self.bus
                    .dispatch(&self.scene.tree, EventType::Click, input.source, hit)?;
            }
        }
        if input.event_type == EventType::Wheel {
            let consumed = if let Some(hit) = hit_target {
                self.scroll_from_hit(hit, input.delta, f32::EPSILON)?
            } else {
                false
            };
            self.last_legacy_wheel_consumed.push(consumed);
        }
        if input.event_type == EventType::KeyDown {
            match input.key {
                Some(Key::Tab | Key::Enter | Key::Space | Key::Escape) => {
                    self.apply_key_action(root, input)?;
                }
                Some(
                    k @ (Key::ArrowLeft
                    | Key::ArrowRight
                    | Key::ArrowUp
                    | Key::ArrowDown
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
        Ok(())
    }

    fn apply_touch_batch(
        &mut self,
        root: NodeId,
        batch: TouchBatch,
        drag_threshold: f32,
    ) -> Result<(), FormaError> {
        let prev = self.active_touches;
        // Pre-resolve hit tests for all new touches before mutating state so Err leaves active_touches intact.
        let mut added_hits: Vec<(forma_kernel::TouchPoint, Option<NodeId>)> =
            Vec::with_capacity(batch.len());
        for idx in 0..batch.len() {
            let Some(pt) = batch.get(idx) else {
                continue;
            };
            let existed = (0..prev.len()).any(|j| prev.get(j).is_some_and(|p| p.id == pt.id));
            if !existed {
                let hit = self.hit_test_scrolled(root, Point { x: pt.x, y: pt.y })?;
                added_hits.push((pt, hit));
            }
        }
        // 1. Lifted touches (present in prev, absent in batch): lift only that pointer_id.
        for idx in 0..prev.len() {
            let Some(pt) = prev.get(idx) else {
                continue;
            };
            let still_down = (0..batch.len()).any(|j| batch.get(j).is_some_and(|n| n.id == pt.id));
            if !still_down {
                let target = self.input.arena.captured_pointer_target(pt.id);
                let _ = self.feed_gesture(
                    pt.id,
                    EventType::PointerUp,
                    target,
                    Point { x: pt.x, y: pt.y },
                    drag_threshold,
                );
                let _ = self.input.take_captured(pt.id);
            }
        }
        // 2. Continuing touches reuse captured target without re-hit-testing.
        for idx in 0..batch.len() {
            let Some(pt) = batch.get(idx) else {
                continue;
            };
            let existed = (0..prev.len()).any(|j| prev.get(j).is_some_and(|p| p.id == pt.id));
            if existed {
                let target = self.input.arena.captured_pointer_target(pt.id);
                let _ = self.feed_gesture(
                    pt.id,
                    EventType::PointerMove,
                    target,
                    Point { x: pt.x, y: pt.y },
                    drag_threshold,
                );
            }
        }
        // 3. Added touches enforce overlay outside-dismiss and modal scrim matching route_p0_pointer.
        for (pt, hit) in added_hits {
            if let Some(top) = self.overlay_stack.last().copied()
                && (top.dismiss_on_outside || top.modal_scrim)
                && !hit.is_some_and(|h| self.is_node_within_subtree(h, top.node))
            {
                if top.dismiss_on_outside {
                    let _ = self.pop_overlay();
                }
                let _ = self.cancel_pointer(pt.id);
                continue;
            }
            if self.blocked_by_modal_scrim(hit) {
                let _ = self.cancel_pointer(pt.id);
                continue;
            }
            if let Some(h) = hit {
                self.input.set_captured(pt.id, h);
            }
            let gesture_target = self.resolve_gesture_target(hit);
            let _ = self.feed_gesture(
                pt.id,
                EventType::PointerDown,
                gesture_target,
                Point { x: pt.x, y: pt.y },
                drag_threshold,
            );
        }
        self.active_touches = batch;
        Ok(())
    }

    fn run_frame_with_extended(
        &mut self,
        graph: &ReactiveGraph,
        root: NodeId,
        inputs: &[EngineInput],
        extended: &[ExtendedEngineInput],
    ) -> Result<TickReport, FormaError> {
        self.blocked_actions = 0;
        self.last_legacy_wheel_consumed.clear();
        self.last_extended_scroll_consumed.clear();
        let mut stamps = [0u64; 9];
        stamps[0] = (self.telemetry_clock)();

        // P0:输入派发(逆绘制序命中;活跃 modal_scrim 拦截后方指针事件;扩展输入同在 P0 内执行)。
        let drag_threshold = self.current_drag_threshold();
        self.input
            .arena
            .set_viewport(self.viewport.width, self.viewport.height);
        for input in inputs {
            self.dispatch_legacy_p0_input(root, input, drag_threshold)?;
        }
        for item in extended {
            match item {
                ExtendedEngineInput::Key {
                    key,
                    key_name,
                    modifiers,
                    pressed,
                    source,
                } => {
                    self.last_key_modifiers = *modifiers;
                    let matched_cmd = key_name.as_deref().and_then(|name| {
                        self.dispatch_key_modifiers(name, *modifiers, *pressed, *source)
                    });
                    let resolved_key =
                        (*key).or_else(|| key_name.as_deref().and_then(parse_key_name));
                    let mut consumed_by_text = false;
                    if *pressed
                        && *source == InputSource::Human
                        && matched_cmd.is_none()
                        && self.focused_text_target().is_some()
                    {
                        let primary = (modifiers.contains(KeyModifiers::CTRL)
                            || modifiers.contains(KeyModifiers::META))
                            && !modifiers.contains(KeyModifiers::ALT);
                        let shift = modifiers.contains(KeyModifiers::SHIFT);
                        if primary && let Some(name) = key_name.as_deref() {
                            consumed_by_text = match name.to_ascii_lowercase().as_str() {
                                "a" if !shift => self.select_all_text_to_focus(),
                                "c" if !shift => self.copy_text_selection_to_focus().is_some(),
                                "x" if !shift => self.cut_text_selection_to_focus().is_some(),
                                "v" if !shift => {
                                    if let Some(payload) = self.text_clipboard() {
                                        self.paste_text_payload_to_focus(&payload)
                                    } else {
                                        false
                                    }
                                }
                                "z" if !shift => self.undo_text_to_focus(),
                                "z" if shift => self.redo_text_to_focus(),
                                "y" if !shift => self.redo_text_to_focus(),
                                _ => false,
                            };
                        }
                        if !consumed_by_text
                            && (modifiers.contains(KeyModifiers::CTRL)
                                || modifiers.contains(KeyModifiers::ALT))
                            && !modifiers.contains(KeyModifiers::META)
                        {
                            consumed_by_text = match resolved_key {
                                Some(k @ (Key::ArrowLeft | Key::ArrowRight)) => self
                                    .apply_word_key_to_focus(matches!(k, Key::ArrowRight), shift),
                                Some(k @ (Key::Backspace | Key::Delete)) => {
                                    self.delete_word_to_focus(matches!(k, Key::Delete))
                                }
                                _ => false,
                            };
                        }
                    }
                    if !consumed_by_text && let Some(k) = resolved_key {
                        let eng = EngineInput {
                            event_type: if *pressed {
                                EventType::KeyDown
                            } else {
                                EventType::KeyUp
                            },
                            source: *source,
                            at: Point { x: 0.0, y: 0.0 },
                            delta: 0.0,
                            key: Some(k),
                            shift: modifiers.contains(KeyModifiers::SHIFT),
                        };
                        self.dispatch_legacy_p0_input(root, &eng, drag_threshold)?;
                    }
                }
                ExtendedEngineInput::Pointer {
                    event_type,
                    button,
                    at,
                    source,
                } => {
                    self.last_pointer_button = Some(*button);
                    if *button == PointerButton::Primary {
                        let eng = EngineInput {
                            event_type: *event_type,
                            source: *source,
                            at: *at,
                            delta: 0.0,
                            key: None,
                            shift: self.last_key_modifiers.contains(KeyModifiers::SHIFT),
                        };
                        self.dispatch_legacy_p0_input(root, &eng, drag_threshold)?;
                    } else {
                        let hit = self.hit_test_scrolled(root, *at).ok().flatten();
                        self.pending_pointer_buttons
                            .push((hit, *button, *event_type, *at));
                    }
                }
                ExtendedEngineInput::PointerEvent {
                    event_type,
                    sample,
                    modifiers,
                    source,
                } => {
                    let clean = sample.sanitized();
                    self.last_pointer_sample = Some(clean);
                    if let Some(button) = clean.button {
                        self.last_pointer_button = Some(button);
                    }
                    self.last_key_modifiers = (*modifiers).into();
                    let at = Point {
                        x: clean.x,
                        y: clean.y,
                    };
                    let primary_shift = clean
                        .button
                        .is_none_or(|b| b == PointerButton::Primary)
                        .then_some(modifiers.shift);
                    let Some((hit_target, dispatch_target, suppress_click)) = self
                        .route_p0_pointer(
                            root,
                            clean.pointer_id,
                            *event_type,
                            at,
                            drag_threshold,
                            primary_shift,
                        )?
                    else {
                        continue;
                    };
                    if let Some(button) = clean.button
                        && button != PointerButton::Primary
                    {
                        self.pending_pointer_buttons
                            .push((hit_target, button, *event_type, at));
                    }
                    let ui_event = UiEvent::new(*event_type, *source)
                        .with_pointer_sample(clean)
                        .with_modifiers(*modifiers);
                    self.bus
                        .dispatch_event(&self.scene.tree, ui_event, dispatch_target)?;
                    if *event_type == EventType::PointerUp {
                        let captured = self.input.take_captured(clean.pointer_id);
                        let is_primary = clean.button.is_none_or(|b| b == PointerButton::Primary);
                        if is_primary
                            && let Some(hit) = hit_target
                            && captured == Some(hit)
                            && !suppress_click
                        {
                            let click = UiEvent::new(EventType::Click, *source)
                                .with_pointer_sample(clean)
                                .with_modifiers(*modifiers);
                            self.bus.dispatch_event(&self.scene.tree, click, hit)?;
                        }
                    }
                }
                ExtendedEngineInput::CancelPointer { pointer_id } => {
                    let _ = self.cancel_pointer(*pointer_id);
                }
                ExtendedEngineInput::Scroll {
                    at,
                    delta,
                    modifiers,
                    source,
                } => {
                    self.last_scroll_delta = Some(*delta);
                    self.last_key_modifiers = (*modifiers).into();
                    let hit_target = self.hit_test_with_native_views(root, *at)?;
                    let hit = match hit_target {
                        Some(PointerHitTarget::UiNode(node)) => Some(node),
                        Some(PointerHitTarget::NativeView(_)) => {
                            self.last_extended_scroll_consumed.push(false);
                            continue;
                        }
                        None => None,
                    };
                    if self.blocked_by_modal_scrim(hit) {
                        self.last_extended_scroll_consumed.push(false);
                        continue;
                    }
                    let dispatch_target = hit.unwrap_or_else(|| self.ax.focus().unwrap_or(root));
                    let wheel = UiEvent::new(EventType::Wheel, *source)
                        .with_scroll_delta(*delta)
                        .with_modifiers(*modifiers);
                    self.bus
                        .dispatch_event(&self.scene.tree, wheel, dispatch_target)?;
                    let consumed = if let Some(h) = hit
                        && delta.dy != 0.0
                    {
                        self.scroll_from_hit(h, delta.dy, f32::EPSILON)?
                    } else {
                        false
                    };
                    self.last_extended_scroll_consumed.push(consumed);
                }
                ExtendedEngineInput::Touch(batch) => {
                    self.apply_touch_batch(root, *batch, drag_threshold)?;
                }
                ExtendedEngineInput::ImePreedit {
                    text,
                    cursor_utf16: _,
                } => {
                    if text.is_empty() {
                        let _ = self.cancel_composition_to_focus();
                    } else {
                        let _ = self.update_composition_to_focus(text);
                    }
                }
                ExtendedEngineInput::ImeCommit { text } => {
                    if !self.commit_composition_to_focus(text) && self.begin_composition_to_focus()
                    {
                        let _ = self.commit_composition_to_focus(text);
                    }
                }
                ExtendedEngineInput::SemanticAction { node_id, action } => {
                    let _ = self.apply_semantic_action(root, *node_id, action.clone())?;
                }
            }
        }

        stamps[1] = (self.telemetry_clock)();
        self.scheduler.advance_to(FramePhase::ReactiveFlush)?;
        let flush_res = graph.flush();
        self.last_reactive_eval_count = graph.last_flush_eval_count();
        if let Err(err) = flush_res {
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
        self.scheduler.advance_to(FramePhase::LayoutTextCoPass)?;
        graph.set_write_guard(Some(FramePhase::LayoutTextCoPass));
        let (relayout, layout_passes) = self.run_layout_phase(root)?;
        let geometry_rebuilt = self.scene.geometry_dirty || self.last_geometry_root != Some(root);
        if geometry_rebuilt {
            self.ensure_geometry(root);
            self.scene.geometry_dirty = false;
        }

        stamps[4] = (self.telemetry_clock)();
        self.scheduler
            .advance_to(FramePhase::ErgonomicGeometryGuard)?;
        stamps[5] = (self.telemetry_clock)();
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
        let (scene_items, scene_changed_count, damage, frame_stats) =
            self.run_paint_and_submit(root, scene_reused, resized, &mut stamps[6])?;
        self.last_frame_stats = frame_stats;

        stamps[7] = (self.telemetry_clock)();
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
        // P7 自动发布焦点文本光标矩形供系统 IME 候选窗定位(SPEC-V3-02-R2)。
        self.last_ime_cursor_rect = self
            .focused_caret_rect()
            .map(|(_, rect)| ImeCursorRect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            })
            .or_else(|| {
                let focus = self.ax.focus()?;
                if self.ax.role(focus) != Ok(forma_kernel::Role::TextInput) {
                    return None;
                }
                let entry = self.geometry.get(focus)?;
                Some(ImeCursorRect {
                    x: entry.world_rect.x,
                    y: entry.world_rect.y,
                    width: 1.0,
                    height: entry.world_rect.height,
                })
            });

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

    fn run_layout_phase(&mut self, root: NodeId) -> Result<(bool, u32), FormaError> {
        let (full_dirty, dirty_nodes) = self.scene.take_layout_dirty();
        let root_changed = self.last_layout_root != Some(root);
        let full_relayout = full_dirty || root_changed || self.cache.is_empty();
        let relayout = full_relayout || !dirty_nodes.is_empty();
        let mut layout_err: Option<FormaError> = None;
        let mut layout_passes = 0u32;
        let mut settle_round = 0u32;
        if relayout {
            let root_insets = self.effective_root_insets();
            let has_root_insets = root_insets.top > 0.0
                || root_insets.right > 0.0
                || root_insets.bottom > 0.0
                || root_insets.left > 0.0;
            let style_overrides =
                (!self.scene.content_clamps.is_empty() || has_root_insets).then(|| {
                    let mut out = StyleTable::new();
                    let text_scale = self.visual.adaptive_env.text_scale;
                    self.scene.content_clamps.for_each(|node, &max_ch| {
                        let font_size = self
                            .scene
                            .leaf_texts
                            .get(node)
                            .map_or(16.0, |l| l.font_size);
                        let limit = f32::from(max_ch) * font_size * text_scale * CH_WIDTH_EM;
                        let mut style = self.scene.styles.get(node).cloned().unwrap_or_default();
                        let next_max = match style.max_size.width.into_option() {
                            Some(existing) if existing.is_finite() => existing.min(limit),
                            _ => limit,
                        };
                        style.max_size.width = Dimension::length(next_max);
                        out.insert(node, style);
                    });
                    if has_root_insets {
                        let mut root_style = out
                            .get(root)
                            .or_else(|| self.scene.styles.get(root))
                            .cloned()
                            .unwrap_or_default();
                        // Physical cutouts/hinges never mirror under RTL (`world.rs:708-712`).
                        let (inset_r, inset_l) =
                            if self.layout_direction == forma_layout::LayoutDirection::Rtl {
                                (root_insets.left, root_insets.right)
                            } else {
                                (root_insets.right, root_insets.left)
                            };
                        forma_layout::add_root_inset_padding(
                            &mut root_style,
                            root_insets.top,
                            inset_r,
                            root_insets.bottom,
                            inset_l,
                            self.viewport,
                        );
                        out.insert(root, root_style);
                    }
                    out
                });
            let mut prev_sizes: NodeTable<(f32, f32)> = NodeTable::new();
            if !full_relayout {
                self.cache.for_each_final_layout(|id, layout| {
                    prev_sizes.insert(id, (layout.size.width, layout.size.height));
                });
            }
            let mut round_dirty: Option<Vec<NodeId>> = (!full_relayout).then_some(dirty_nodes);
            loop {
                layout_passes += run_layout_passes(|_round| {
                    let mut bridge = TextBridgeAdapter::new(&mut self.text, &self.scene.leaf_texts)
                        .with_text_scale(self.visual.adaptive_env.text_scale)
                        .with_locale(&self.locale);
                    if let Err(e) = forma_layout::run_layout_with_text_dpr_dir_overrides(
                        &self.scene.tree,
                        root,
                        self.viewport,
                        &self.scene.styles,
                        style_overrides.as_ref(),
                        &mut self.cache,
                        Some(&mut bridge),
                        round_dirty.as_deref(),
                        self.scale_factor,
                        self.layout_direction,
                    ) {
                        layout_err = Some(e);
                        return PassOutcome::Stable;
                    }
                    let mut max_delta = 0.0_f32;
                    let mut next_sizes = NodeTable::new();
                    let mut changed_nodes = Vec::new();
                    self.cache.for_each_final_layout(|id, layout| {
                        let sz = (layout.size.width, layout.size.height);
                        if let Some(&(pw, ph)) = prev_sizes.get(id) {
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
                let changed_text_nodes = self.changed_text_resettles();
                if settle_round > MAX_TEXT_SETTLE_ROUNDS || changed_text_nodes.is_empty() {
                    break;
                }
                invalidate_text_resettle_ancestors(
                    &mut self.cache,
                    &self.scene.tree,
                    &changed_text_nodes,
                );
                #[cfg(test)]
                {
                    let mut retained = Vec::new();
                    self.cache.for_each_final_layout(|id, _| retained.push(id));
                    self.last_resettle_retained_nodes = retained;
                }
                round_dirty = Some(changed_text_nodes);
            }
            self.last_layout_root = Some(root);
            self.scene.geometry_dirty = true;
            self.scene.paint_dirty = true;
        }
        Ok((relayout, layout_passes))
    }
}

/// 将跨端键名字符串解析为内核导航/编辑 [`Key`]（非导航字符键返回 `None`）。
#[must_use]
pub fn parse_key_name(name: &str) -> Option<Key> {
    match name {
        "Tab" | "tab" => Some(Key::Tab),
        "Enter" | "enter" | "Return" => Some(Key::Enter),
        "Space" | "space" | " " => Some(Key::Space),
        "Escape" | "escape" | "Esc" => Some(Key::Escape),
        "ArrowUp" | "Up" => Some(Key::ArrowUp),
        "ArrowDown" | "Down" => Some(Key::ArrowDown),
        "ArrowLeft" | "Left" => Some(Key::ArrowLeft),
        "ArrowRight" | "Right" => Some(Key::ArrowRight),
        "Home" | "home" => Some(Key::Home),
        "End" | "end" => Some(Key::End),
        "Backspace" | "backspace" => Some(Key::Backspace),
        "Delete" | "delete" => Some(Key::Delete),
        _ => None,
    }
}

#[cfg(test)]
#[path = "../engine_tests.rs"]
mod tests;

#[cfg(test)]
mod scroll_by_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn apply_semantic_action_rejects_non_finite_horizontal_scroll() {
        let mut engine = FrameEngine::new(Size {
            width: 200.0,
            height: 200.0,
        });
        let root = engine.create_node();
        engine.register_ax(root, Role::List, "list").unwrap();
        for dx in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(matches!(
                engine.apply_semantic_action(root, root, AxAction::ScrollBy { dx, dy: 0.0 }),
                Err(FormaError::InvalidOperation { .. })
            ));
        }
    }
}
