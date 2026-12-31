//! 扩展契约:保留的标准端口 Trait、自适应环境/语义令牌值对象与风险分级(core-engine §5.2)。
//!
//! 本模块保留活跃端口(`RenderBackend` / `OsShellBridge`)与相关值对象。
//! 设计语言令牌、动效物理表、载荷值与 Agent/HITL 契约已上收至 L2/L3/L4。
//!
//! 错误统一 [`FormaError`](crate::FormaError)(红线 3),规范中的
//! `RenderError` / `ExtensionError` 均映射到统一类型。

use alloc::string::String;
use alloc::vec::Vec;

use crate::FormaError;

// ---------------------------------------------------------------------------
// 基础几何占位(M2 接入 layout 子系统后由统一几何类型替换)
// ---------------------------------------------------------------------------

/// 矩形(规范 §5.2 各契约的 region 参数)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Rect {
    /// 左上角 x。
    pub x: f32,
    /// 左上角 y。
    pub y: f32,
    /// 宽。
    pub width: f32,
    /// 高。
    pub height: f32,
}

impl Rect {
    /// 求两矩形交集;不相交或参与矩形为空时返回 [`None`](Option::None)。
    ///
    /// 依据 ADR-007:场景项裁剪矩形以交集传播(设备像素,左上原点)。
    #[must_use]
    pub fn intersect(self, other: Rect) -> Option<Rect> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = (self.x + self.width).min(other.x + other.width);
        let y1 = (self.y + self.height).min(other.y + other.height);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        Some(Rect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        })
    }
}

/// 尺寸(泛型承载 `Option<f32>` 已知约束或确定值)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Size<T> {
    /// 宽。
    pub width: T,
    /// 高。
    pub height: T,
}

/// Normalize IEEE `-0.0` to `+0.0` so bitwise/equality checks never see signed-zero noise.
#[inline]
fn normalize_signed_zero(v: f32) -> f32 {
    if v == 0.0 { 0.0 } else { v }
}

/// Foldable device posture state aligned with Android `FoldingFeature.State`
/// and HarmonyOS `display.FoldStatus` (`SPEC-V4-04-R5`).
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum FoldState {
    /// Posture not reported or not applicable (default for non-foldables).
    #[default]
    Unknown,
    /// Unfolded flat (`EXPANDED` / `FLAT`).
    Flat,
    /// Partially folded tabletop/book posture (`HALF_FOLDED` / `HALF_OPENED`).
    HalfOpened,
    /// Folded shut on outer cover screen (`FOLDED`).
    Closed,
}

/// Foldable display posture and optional physical hinge rectangle in logical coordinates
/// (`SPEC-V4-04-R5`).
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct FoldPosture {
    /// Whether the active device/display exposes a foldable hinge.
    pub is_foldable: bool,
    /// Current fold state.
    pub state: FoldState,
    /// Optional hinge/crease rectangle in the same coordinate space as root viewport.
    pub hinge_rect: Option<Rect>,
}

impl FoldPosture {
    /// Validate that any supplied `hinge_rect` has finite coordinates and non-negative size.
    /// Zero-area rectangles (`width == 0.0 || height == 0.0`) are valid and normalize to `None`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if any component is non-finite or width/height < 0.
    pub fn validate(&self) -> Result<(), FormaError> {
        if let Some(r) = self.hinge_rect {
            let finite =
                r.x.is_finite() && r.y.is_finite() && r.width.is_finite() && r.height.is_finite();
            if !finite || r.width < 0.0 || r.height < 0.0 {
                return Err(FormaError::InvalidOperation {
                    reason: String::from(
                        "fold posture hinge_rect must be finite with non-negative size",
                    ),
                });
            }
        }
        Ok(())
    }

    /// Return a copy with `-0.0` normalized to `+0.0` in `hinge_rect`, and zero-area
    /// `hinge_rect` (`width == 0.0 || height == 0.0`) canonicalized to `None`.
    #[must_use]
    pub fn canonicalized(self) -> Self {
        let hinge_rect = self.hinge_rect.and_then(|r| {
            let finite =
                r.x.is_finite() && r.y.is_finite() && r.width.is_finite() && r.height.is_finite();
            if !finite || r.width <= 0.0 || r.height <= 0.0 {
                None
            } else {
                Some(Rect {
                    x: normalize_signed_zero(r.x),
                    y: normalize_signed_zero(r.y),
                    width: normalize_signed_zero(r.width),
                    height: normalize_signed_zero(r.height),
                })
            }
        });
        Self {
            is_foldable: self.is_foldable,
            state: self.state,
            hinge_rect,
        }
    }

    /// Normalize a posture for layout: returns `None` when `!is_foldable`, `state == Closed`,
    /// `hinge_rect` is `None`, invalid, zero-area (`width <= 0.0 || height <= 0.0`), does not
    /// strictly intersect `(0, 0, viewport_w, viewport_h)`, or covers the full (or near-full)
    /// viewport within `0.5` on both axes.
    #[must_use]
    pub fn effective_hinge_rect(&self, viewport_w: f32, viewport_h: f32) -> Option<Rect> {
        if !self.is_foldable
            || self.state == FoldState::Closed
            || !viewport_w.is_finite()
            || !viewport_h.is_finite()
            || viewport_w <= 0.0
            || viewport_h <= 0.0
        {
            return None;
        }
        let r = self.hinge_rect?;
        let finite =
            r.x.is_finite() && r.y.is_finite() && r.width.is_finite() && r.height.is_finite();
        if !finite || r.width <= 0.0 || r.height <= 0.0 {
            return None;
        }
        let clipped = r.intersect(Rect {
            x: 0.0,
            y: 0.0,
            width: viewport_w,
            height: viewport_h,
        })?;
        // Guard against pathological full- or near-full-viewport creases leaving a sub-0.5px sliver.
        let full_eps = if viewport_w > 1.0 && viewport_h > 1.0 {
            0.5
        } else {
            0.0
        };
        if clipped.width >= viewport_w - full_eps && clipped.height >= viewport_h - full_eps {
            return None;
        }
        Some(Rect {
            x: normalize_signed_zero(clipped.x),
            y: normalize_signed_zero(clipped.y),
            width: normalize_signed_zero(clipped.width),
            height: normalize_signed_zero(clipped.height),
        })
    }
}

// ---------------------------------------------------------------------------
// 1. RenderBackend
// ---------------------------------------------------------------------------

/// 渲染后端类别(规范 §5.2 注释:L293 `WgpuGpu | VelloCpuHeadless | Custom`)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum BackendKind {
    /// wgpu GPU 后端。
    WgpuGpu,
    /// Vello CPU 无头后端(CI / 截图确定性)。
    VelloCpuHeadless,
    /// 自定义嵌入式光栅器。
    Custom,
}

/// 渲染后端能力集(M1 占位字段,M2 对齐规范完整清单)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct RenderCapabilities {
    /// 是否支持像素回读(截图 / 测试断言)。
    pub supports_readback: bool,
    /// 支持的最大合成层数。
    pub max_layers: u32,
}

/// 已录制场景帧(P5 录制、P6 提交消费;§4.1 相位契约)。
#[derive(Clone, Debug, PartialEq)]
pub struct RecordedSceneFrame {
    /// 帧序号(确定性回放用,见 [`crate::determinism`])。
    pub frame_index: u64,
    /// 按绘制序排列的场景项(坐标为设备像素,左上原点)。
    pub items: Vec<SceneItem>,
}

/// 填充画刷(SPEC-03-R1:纯色/线性渐变/径向渐变,`no_std` 纯值对象)。
#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    /// 非预乘 RGBA8 实色。
    Solid([u8; 4]),
    /// 线性渐变(起点、终点及 `[0.0, 1.0]` 色标列表)。
    LinearGradient {
        /// 渐变起点(设备像素)。
        start: (f32, f32),
        /// 渐变终点(设备像素)。
        end: (f32, f32),
        /// `(offset, rgba)` 色标列表。
        stops: Vec<(f32, [u8; 4])>,
    },
    /// 径向渐变(圆心、半径及 `[0.0, 1.0]` 色标列表)。
    RadialGradient {
        /// 渐变圆心(设备像素)。
        center: (f32, f32),
        /// 渐变半径(设备像素)。
        radius: f32,
        /// `(offset, rgba)` 色标列表。
        stops: Vec<(f32, [u8; 4])>,
    },
}

/// 描边样式(SPEC-03-R1)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Stroke {
    /// 线宽(设备像素)。
    pub width: f32,
    /// 非预乘 RGBA8 描边色。
    pub color: [u8; 4],
}

/// 圆角裁剪区域(SPEC-03-R1)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RoundedClip {
    /// 裁剪矩形(设备像素)。
    pub rect: Rect,
    /// 四角半径(顺时针:左上、右上、右下、左下)。
    pub radii: [f32; 4],
}

/// 二维仿射变换矩阵 `[a, b, c, d, e, f]`(与 `kurbo::Affine::as_coeffs` 同序)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Affine2D(pub [f64; 6]);

impl Affine2D {
    /// 单位矩阵。
    pub const IDENTITY: Self = Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
}

impl Default for Affine2D {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// 图片缩放适配模式(SPEC-03-R1)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ImageFit {
    /// 拉伸填满目标矩形。
    Fill,
    /// 等比完整容纳在目标矩形内(留白)。
    Contain,
    /// 等比覆盖整个目标矩形(溢出裁剪)。
    Cover,
}

/// 内联 RGBA8 图片缓冲(SPEC-03-R1,`no_std` 无外部图像句柄依赖;零拷贝共享字节 + 单调内容 ID)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageBuffer {
    /// 图片宽(像素)。
    pub width: u32,
    /// 图片高(像素)。
    pub height: u32,
    /// 非预乘 RGBA8 行主序像素字节(长度须为 `width * height * 4`,零拷贝共享)。
    pub rgba: alloc::sync::Arc<[u8]>,
    /// 单调非零内容 ID(`0` 表示未分配,渲染器退回全字节哈希)。
    pub content_id: u64,
}

impl ImageBuffer {
    /// 构造带单调非零 `content_id` 的零拷贝 [`ImageBuffer`]。
    #[must_use]
    pub fn new(width: u32, height: u32, rgba: impl Into<alloc::sync::Arc<[u8]>>) -> Self {
        Self {
            width,
            height,
            rgba: rgba.into(),
            content_id: next_image_content_id(),
        }
    }

    /// 构造显式 `content_id` 的零拷贝 [`ImageBuffer`](传 `0` 强制渲染器按全字节哈希校验)。
    #[must_use]
    pub fn with_id(
        width: u32,
        height: u32,
        rgba: impl Into<alloc::sync::Arc<[u8]>>,
        content_id: u64,
    ) -> Self {
        Self {
            width,
            height,
            rgba: rgba.into(),
            content_id,
        }
    }
}

fn next_image_content_id() -> u64 {
    #[cfg(target_has_atomic = "64")]
    {
        use core::sync::atomic::{AtomicU64, Ordering};
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        if id == 0 {
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        } else {
            id
        }
    }
    #[cfg(not(target_has_atomic = "64"))]
    {
        use core::sync::atomic::{AtomicU32, Ordering};
        static NEXT_ID: AtomicU32 = AtomicU32::new(1);
        let id = u64::from(NEXT_ID.fetch_add(1, Ordering::Relaxed));
        if id == 0 {
            u64::from(NEXT_ID.fetch_add(1, Ordering::Relaxed))
        } else {
            id
        }
    }
}

/// 单个已定位字形（设备像素坐标，零生命周期借用；SPEC-V3-01-R1）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionedGlyph {
    /// 字体内字形 ID。
    pub glyph_id: u32,
    /// X 坐标（设备像素）。
    pub x: f32,
    /// Y 基线坐标（设备像素）。
    pub y: f32,
}

/// 连续字形运行批次，支持单色字形图集与彩色 Emoji 标识（SPEC-V3-01-R1）。
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphRunData {
    /// 由 `forma-text` 共享注册表分配的单调非零字体 ID。
    pub font_id: u64,
    /// 字体索引（TTC 集合）。
    pub font_index: u32,
    /// 字号（设备像素）。
    pub font_size: f32,
    /// 非预乘 RGBA8 前景色（彩色字形时仅作透明度乘数）。
    pub rgba: [u8; 4],
    /// 是否包含彩色字形表（`COLR`/`sbix`/`CBDT`）。
    pub is_color: bool,
    /// 可变字体归一化轴坐标（可选；空切片不占堆）。
    pub variations: Vec<(u32, f32)>,
    /// 已定位字形序列。
    pub glyphs: Vec<PositionedGlyph>,
}

/// Maximum `occluding_rects` permitted per [`NativeViewSlot`] (wire DoS / bounded-memory guard).
pub const MAX_OCCLUDING_RECTS: usize = 128;

/// Generational handle for a cross-platform embedded native view (WebView / Video / Map; `SPEC-V4-06-R1`).
///
/// Field is named `generation` (not `gen`, reserved keyword in Rust 2024), matching [`crate::NodeId`].
/// Generation `0` is permanently invalid / never allocated by [`NativeViewArena`].
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct NativeViewId {
    /// Arena slot index.
    pub index: u32,
    /// Slot generation counter (`>= 1` for live handles); incremented on recycle to invalidate stale IDs.
    pub generation: u32,
}

/// Hybrid native view compositor slot descriptor (`SPEC-V4-06-R1`).
///
/// Intentionally `Clone` (not `Copy`) because `occluding_rects` is an owned `Vec<Rect>`.
#[derive(Clone, Debug, PartialEq)]
pub struct NativeViewSlot {
    /// Generational native view identifier.
    pub view_id: NativeViewId,
    /// Logical/device-pixel destination bounds in the scene's top-left coordinate space.
    pub rect: Rect,
    /// Uniform rounded-corner clip radius anchored to `rect` (clamped to `[0, 0.5 * min(w, h)]`).
    pub clip_radius: f32,
    /// Optional ancestor scroll/viewport clip rectangle (`None` = unclipped).
    /// Disjoint or zero-area `clip_rect` deterministically hides the layer and yields zero clicks.
    pub clip_rect: Option<Rect>,
    /// Stacking order across native views (higher value renders and hit-tests in front; ties break by slice order).
    pub z_order: i32,
    /// UI overlay rects above this view; clicks inside intercept to UI instead of passing through.
    pub occluding_rects: Vec<Rect>,
}

/// Outcome of pure hit-testing across ordered [`NativeViewSlot`]s.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum NativeViewHitResult {
    /// Unoccluded, unclipped hit inside the returned native view's rounded bounds.
    NativeView(NativeViewId),
    /// Hit landed inside a visible slot's `occluding_rects`; UI intercepts (no click-through to lower slots).
    OccludedByUi,
    /// Missed all visible slots (including fully scrolled-off or invalid-geometry slots).
    Miss,
}

/// Snapshot of external video/texture zero-copy GPU counters (`SPEC-V4-06-AC2`).
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct ExternalTextureProbe {
    /// Number of CPU pixel readback calls (`readPixels` / staging `map_async`).
    pub read_pixels_calls: u64,
    /// Total bytes copied through CPU `memcpy` staging paths.
    pub cpu_memcpy_bytes: u64,
    /// Number of zero-copy external GPU texture imports bound directly for compositing.
    pub gpu_imports: u64,
}

#[cfg(target_has_atomic = "64")]
#[derive(Debug, Default)]
struct AtomicCounter(core::sync::atomic::AtomicU64);

#[cfg(target_has_atomic = "64")]
impl AtomicCounter {
    const fn new() -> Self {
        Self(core::sync::atomic::AtomicU64::new(0))
    }

    fn saturating_add(&self, delta: u64) {
        use core::sync::atomic::Ordering;
        let mut cur = self.0.load(Ordering::Relaxed);
        while let Err(actual) = self.0.compare_exchange_weak(
            cur,
            cur.saturating_add(delta),
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            cur = actual;
        }
    }

    fn load(&self) -> u64 {
        self.0.load(core::sync::atomic::Ordering::Relaxed)
    }
}

#[cfg(not(target_has_atomic = "64"))]
#[derive(Debug, Default)]
struct AtomicCounter(core::sync::atomic::AtomicU32);

#[cfg(not(target_has_atomic = "64"))]
impl AtomicCounter {
    const fn new() -> Self {
        Self(core::sync::atomic::AtomicU32::new(0))
    }

    fn saturating_add(&self, delta: u64) {
        use core::sync::atomic::Ordering;
        let d = u32::try_from(delta).unwrap_or(u32::MAX);
        let mut cur = self.0.load(Ordering::Relaxed);
        while let Err(actual) = self.0.compare_exchange_weak(
            cur,
            cur.saturating_add(d),
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            cur = actual;
        }
    }

    fn load(&self) -> u64 {
        u64::from(self.0.load(core::sync::atomic::Ordering::Relaxed))
    }
}

/// Atomic counter bank producing [`ExternalTextureProbe`] snapshots (`no_std`, 32-bit saturating safe).
#[derive(Debug, Default)]
pub struct ExternalTextureCounters {
    read_pixels_calls: AtomicCounter,
    cpu_memcpy_bytes: AtomicCounter,
    gpu_imports: AtomicCounter,
}

impl ExternalTextureCounters {
    /// Construct zero-initialized counters.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            read_pixels_calls: AtomicCounter::new(),
            cpu_memcpy_bytes: AtomicCounter::new(),
            gpu_imports: AtomicCounter::new(),
        }
    }

    /// Record one CPU readback call and its copied byte count (saturating).
    pub fn record_readback(&self, bytes: u64) {
        self.read_pixels_calls.saturating_add(1);
        self.cpu_memcpy_bytes.saturating_add(bytes);
    }

    /// Record one direct CPU `memcpy` byte transfer (saturating).
    pub fn record_memcpy(&self, bytes: u64) {
        self.cpu_memcpy_bytes.saturating_add(bytes);
    }

    /// Record one zero-copy external GPU texture import (saturating).
    pub fn record_gpu_import(&self) {
        self.gpu_imports.saturating_add(1);
    }

    /// Read a relaxed snapshot (flat owned value).
    #[must_use]
    pub fn snapshot(&self) -> ExternalTextureProbe {
        ExternalTextureProbe {
            read_pixels_calls: self.read_pixels_calls.load(),
            cpu_memcpy_bytes: self.cpu_memcpy_bytes.load(),
            gpu_imports: self.gpu_imports.load(),
        }
    }
}

/// Pure `no_std + alloc` generational slot allocator for [`NativeViewId`]s.
///
/// Rejects stale generations and generation-`0` sentinel IDs with [`crate::FormaError::StaleNode`].
/// When a slot's generation reaches `u32::MAX`, `release` permanently retires that slot (does
/// **not** push `id.index` back onto `free_list`), so `allocate` never wraps a generation to `0`.
#[derive(Clone, Debug, Default)]
pub struct NativeViewArena {
    slots: Vec<Option<u32>>,
    generations: Vec<u32>,
    free_list: Vec<u32>,
}

impl NativeViewArena {
    /// Create an empty arena.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: Vec::new(),
            generations: Vec::new(),
            free_list: Vec::new(),
        }
    }

    /// Allocate a fresh [`NativeViewId`] with `generation >= 1`.
    ///
    /// # Errors
    /// Returns [`crate::FormaError::InvalidOperation`] on `u32::MAX` index exhaustion (never wraps).
    pub fn allocate(&mut self) -> Result<NativeViewId, crate::FormaError> {
        if let Some(index) = self.free_list.pop() {
            let idx = index as usize;
            let next_gen = self.generations[idx].checked_add(1).ok_or_else(|| {
                crate::FormaError::InvalidOperation {
                    reason: String::from("native view generation exhausted"),
                }
            })?;
            self.generations[idx] = next_gen;
            self.slots[idx] = Some(next_gen);
            return Ok(NativeViewId {
                index,
                generation: next_gen,
            });
        }
        let index =
            u32::try_from(self.slots.len()).map_err(|_| crate::FormaError::InvalidOperation {
                reason: String::from("native view arena index exhausted"),
            })?;
        self.slots.push(Some(1));
        self.generations.push(1);
        Ok(NativeViewId {
            index,
            generation: 1,
        })
    }

    /// Check whether `id` matches the live generation currently occupying `id.index`.
    #[must_use]
    pub fn is_live(&self, id: NativeViewId) -> bool {
        if id.generation == 0 {
            return false;
        }
        self.slots.get(id.index as usize).copied().flatten() == Some(id.generation)
    }

    /// Release `id` back to the free list (retiring the slot if `generation == u32::MAX`).
    ///
    /// # Errors
    /// Returns [`crate::FormaError::StaleNode`] for stale, retired, `generation == 0`, or freed IDs.
    pub fn release(&mut self, id: NativeViewId) -> Result<(), crate::FormaError> {
        if !self.is_live(id) {
            return Err(crate::FormaError::StaleNode);
        }
        let idx = id.index as usize;
        self.slots[idx] = None;
        if id.generation < u32::MAX {
            self.free_list.push(id.index);
        }
        Ok(())
    }

    /// Number of currently live handles.
    #[must_use]
    pub fn live_count(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }
}

fn is_finite_non_neg_rect(rect: Rect) -> bool {
    rect.x.is_finite()
        && rect.y.is_finite()
        && rect.width.is_finite()
        && rect.height.is_finite()
        && rect.width >= 0.0
        && rect.height >= 0.0
}

/// Validate a [`NativeViewSlot`] (finite geometry, non-negative size/radius, `generation >= 1`,
/// `occluding_rects.len() <= MAX_OCCLUDING_RECTS`).
///
/// # Errors
/// Returns [`crate::FormaError::StaleNode`] if `slot.view_id.generation == 0`;
/// [`crate::FormaError::InvalidOperation`] for non-finite/negative geometry or excess occluders.
pub fn validate_native_view_slot(slot: &NativeViewSlot) -> Result<(), crate::FormaError> {
    if slot.view_id.generation == 0 {
        return Err(crate::FormaError::StaleNode);
    }
    if !is_finite_non_neg_rect(slot.rect) {
        return Err(crate::FormaError::InvalidOperation {
            reason: String::from("native view rect must be finite with non-negative size"),
        });
    }
    if !slot.clip_radius.is_finite() || slot.clip_radius < 0.0 {
        return Err(crate::FormaError::InvalidOperation {
            reason: String::from("native view clip_radius must be finite and non-negative"),
        });
    }
    if let Some(clip) = slot.clip_rect
        && !is_finite_non_neg_rect(clip)
    {
        return Err(crate::FormaError::InvalidOperation {
            reason: String::from("native view clip_rect must be finite with non-negative size"),
        });
    }
    if slot.occluding_rects.len() > MAX_OCCLUDING_RECTS {
        return Err(crate::FormaError::InvalidOperation {
            reason: String::from("native view occluding_rects exceeds MAX_OCCLUDING_RECTS"),
        });
    }
    for occ in &slot.occluding_rects {
        if !is_finite_non_neg_rect(*occ) {
            return Err(crate::FormaError::InvalidOperation {
                reason: String::from("native view occluding rect must be finite and non-negative"),
            });
        }
    }
    Ok(())
}

/// Cross-platform native view host contract (`SPEC-V4-06-R1`, `no_std + alloc` port in L0).
pub trait HybridSurfaceHost {
    /// Mount a native surface backing for `slot`.
    ///
    /// # Errors
    /// Returns [`crate::FormaError::InvalidOperation`] for invalid geometry/slot limits,
    /// [`crate::FormaError::StaleNode`] if `slot.view_id.generation == 0` or already stale, or
    /// [`crate::FormaError::CapabilityDenied`] when the OS runtime/symbol/main-thread bridge is absent.
    fn mount(&mut self, slot: &NativeViewSlot) -> Result<(), crate::FormaError>;

    /// Synchronize bounds, rounded corner radius, parent scroll clip, Z-order, and occluding rects.
    ///
    /// # Errors
    /// Returns [`crate::FormaError::StaleNode`] if `slot.view_id` is not mounted or generation-mismatched,
    /// [`crate::FormaError::InvalidOperation`] for invalid geometry, or [`crate::FormaError::CapabilityDenied`].
    fn sync_geometry(&mut self, slot: &NativeViewSlot) -> Result<(), crate::FormaError>;

    /// Deterministically detach and release native resources owned by `view_id`.
    ///
    /// # Errors
    /// Returns [`crate::FormaError::StaleNode`] if `view_id` is not live or generation-mismatched.
    fn unmount(&mut self, view_id: NativeViewId) -> Result<(), crate::FormaError>;
}

/// Check whether `(x, y)` lies inside `rect` rounded by uniform `radius` (anchored to `rect`).
#[must_use]
pub fn is_point_in_rounded_rect(rect: Rect, radius: f32, x: f32, y: f32) -> bool {
    if !rect_contains_point(rect, x, y) {
        return false;
    }
    if !radius.is_finite() || radius <= 0.0 {
        return true;
    }
    let r = radius.min(0.5 * rect.width.min(rect.height));
    let r2 = r * r;
    let cx = if x < rect.x + r {
        rect.x + r
    } else if x > rect.x + rect.width - r {
        rect.x + rect.width - r
    } else {
        return true;
    };
    let cy = if y < rect.y + r {
        rect.y + r
    } else if y > rect.y + rect.height - r {
        rect.y + rect.height - r
    } else {
        return true;
    };
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy <= r2
}

/// Hit-test ordered [`NativeViewSlot`]s respecting `clip_rect`, `clip_radius`, Z-order, and `occluding_rects`.
#[must_use]
pub fn hit_test_native_views(slots: &[NativeViewSlot], x: f32, y: f32) -> NativeViewHitResult {
    if !x.is_finite() || !y.is_finite() {
        return NativeViewHitResult::Miss;
    }
    let mut best_key: Option<(i32, usize)> = None;
    let mut best_res = NativeViewHitResult::Miss;
    for (idx, slot) in slots.iter().enumerate() {
        let key = (slot.z_order, idx);
        if best_key.is_some_and(|b| key <= b) {
            continue;
        }
        if slot.view_id.generation == 0
            || !is_finite_non_neg_rect(slot.rect)
            || slot.rect.width <= 0.0
            || slot.rect.height <= 0.0
        {
            continue;
        }
        let visible = match slot.clip_rect {
            Some(c) => {
                if !is_finite_non_neg_rect(c) || c.width <= 0.0 || c.height <= 0.0 {
                    continue;
                }
                let Some(inter) = slot.rect.intersect(c) else {
                    continue;
                };
                inter
            }
            None => slot.rect,
        };
        if !rect_contains_point(visible, x, y) {
            continue;
        }
        if !is_point_in_rounded_rect(slot.rect, slot.clip_radius, x, y) {
            continue;
        }
        best_key = Some(key);
        best_res = if slot
            .occluding_rects
            .iter()
            .any(|occ| rect_contains_point(*occ, x, y))
        {
            NativeViewHitResult::OccludedByUi
        } else {
            NativeViewHitResult::NativeView(slot.view_id)
        };
    }
    best_res
}

/// 单条场景绘制指令(§5.2 渲染契约与 SPEC-03-R1 / SPEC-V3-01-R1 Paint IR)。
#[derive(Clone, Debug, PartialEq)]
pub enum SceneItem {
    /// 实心矩形(背景/分隔线/占位块)。
    Rect {
        /// 目标矩形(设备像素)。
        rect: Rect,
        /// 非预乘 RGBA8。
        rgba: [u8; 4],
        /// 裁剪矩形(设备像素,ADR-007;`None` 表示无裁剪)。
        clip: Option<Rect>,
    },
    /// 具名矢量路径(文本字形轮廓/矢量图形;坐标为设备像素)。
    Path {
        /// 已定位路径(绝对坐标,左上原点)。
        path: crate::paint::Path,
        /// 非预乘 RGBA8。
        rgba: [u8; 4],
        /// 裁剪矩形(设备像素,ADR-007;`None` 表示无裁剪)。
        clip: Option<Rect>,
    },
    /// 圆角矩形(支持纯色/渐变填充与可选描边)。
    RoundedRect {
        /// 目标矩形(设备像素)。
        rect: Rect,
        /// 四角半径(顺时针:左上、右上、右下、左下)。
        radii: [f32; 4],
        /// 填充画刷。
        fill: Paint,
        /// 可选描边。
        border: Option<Stroke>,
        /// 裁剪矩形(设备像素;`None` 表示无裁剪)。
        clip: Option<Rect>,
    },
    /// 圆角盒阴影(解析高斯模糊阴影近似)。
    BoxShadow {
        /// 投影源矩形(设备像素)。
        rect: Rect,
        /// 四角半径(顺时针:左上、右上、右下、左下)。
        radii: [f32; 4],
        /// 阴影颜色(非预乘 RGBA8)。
        color: [u8; 4],
        /// 模糊直径(设备像素)。
        blur: f32,
        /// 扩散半径(设备像素,可为负)。
        spread: f32,
        /// 阴影偏移 `(dx, dy)`(设备像素)。
        offset: (f32, f32),
        /// 裁剪矩形(设备像素;`None` 表示无裁剪)。
        clip: Option<Rect>,
    },
    /// 背景模糊玻璃材质(CPU 后端执行可分离盒式模糊 + 着色;GPU 编码近似着色彩层)。
    BackdropBlur {
        /// 目标矩形(设备像素)。
        rect: Rect,
        /// 四角半径(顺时针:左上、右上、右下、左下)。
        radii: [f32; 4],
        /// 模糊标准差(设备像素)。
        sigma: f32,
        /// 叠加着色(非预乘 RGBA8)。
        tint: [u8; 4],
        /// 裁剪矩形(设备像素;`None` 表示无裁剪)。
        clip: Option<Rect>,
    },
    /// 光栅图片(支持适配模式与圆角裁剪)。
    Image {
        /// 目标矩形(设备像素)。
        rect: Rect,
        /// RGBA8 像素缓冲。
        image: ImageBuffer,
        /// 适配模式。
        fit: ImageFit,
        /// 四角半径(顺时针:左上、右上、右下、左下)。
        radii: [f32; 4],
        /// 裁剪矩形(设备像素;`None` 表示无裁剪)。
        clip: Option<Rect>,
    },
    /// 连续字形运行批次（直接送往字形图集与 GPU `draw_glyphs`；SPEC-V3-01-R1）。
    GlyphRun {
        /// 已塑形并定位的字形批次。
        run: GlyphRunData,
        /// 批次保守包围盒（设备像素，用于脏区裁剪与增量重绘）。
        bounds: Rect,
        /// 裁剪矩形（设备像素；`None` 表示无裁剪）。
        clip: Option<Rect>,
    },
    /// 压入合成层(可选圆角裁剪、透明度与仿射变换)。
    PushLayer {
        /// 可选圆角裁剪。
        clip: Option<RoundedClip>,
        /// 层不透明度 `[0.0, 1.0]`。
        opacity: f32,
        /// 层仿射变换。
        transform: Affine2D,
    },
    /// Wide-gamut / HDR solid or rounded rectangle preserving unclamped floating-point color
    /// (`SPEC-V5-06-R2`; exhaustive addition noted in `ADR-025` amendment).
    WideRect {
        /// Target rectangle in device pixels.
        rect: Rect,
        /// Four corner radii (clockwise: TL, TR, BR, BL).
        radii: [f32; 4],
        /// Unclamped wide-gamut / HDR color.
        color: crate::color::WideColor,
        /// Optional clip rectangle in device pixels.
        clip: Option<Rect>,
    },
    /// Embedded native OS surface / external video texture slot (`SPEC-V4-06-R1`).
    NativeViewSlot(NativeViewSlot),
    /// 弹出合成层(与 [`Self::PushLayer`] 成对使用)。
    PopLayer,
}

/// 单帧提交统计。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FrameStats {
    /// GPU/CPU 栅格化耗时(纳秒,虚拟时钟口径)。
    pub raster_time_ns: u64,
    /// 绘制调用次数。
    pub draw_calls: u32,
    /// GPU 侧栅格化耗时(纳秒;0 = 不可用:CPU 阶梯/特性未启/查询失败,
    /// 非 0 为 timestamp query 换算的真实耗时,ADR-011 M8)。
    pub gpu_time_ns: u64,
}

/// 像素回读缓冲。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PixelBuffer {
    /// 宽(像素)。
    pub width: u32,
    /// 高(像素)。
    pub height: u32,
    /// RGBA8 行主序字节。
    pub rgba: Vec<u8>,
}

/// 亮度统计(EI-02 玻璃护栏采样)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct LuminanceStats {
    /// 区域平均相对亮度。
    pub mean: f32,
    /// 区域对比度。
    pub contrast: f32,
}

/// 1. 渲染后端契约(规范 §5.2:支持替换 GPU / CPU Headless / 自定义嵌入式光栅器)。
pub trait RenderBackend: Send + Sync {
    /// 后端类别。
    fn backend_kind(&self) -> BackendKind;
    /// 能力集。
    fn capabilities(&self) -> RenderCapabilities;
    /// 提交一帧已录制场景。
    fn submit_frame(&mut self, frame: &RecordedSceneFrame)
    -> Result<FrameStats, crate::FormaError>;
    /// 提交一帧,并把「本帧变化的区域」(R-M4 脏矩形)一并交给后端。
    ///
    /// 默认实现直接整帧重绘;有状态后端(如 CPU 光栅)可覆盖以按脏区局部重绘,
    /// 但必须保证输出与整帧重绘逐字节一致(§4.5 增量重绘)。
    fn submit_frame_damaged(
        &mut self,
        frame: &RecordedSceneFrame,
        damage: &[Rect],
    ) -> Result<FrameStats, crate::FormaError> {
        let _ = damage;
        self.submit_frame(frame)
    }

    /// 回读像素(全帧或指定区域)。
    fn readback_rgba(&mut self, region: Option<Rect>) -> Result<PixelBuffer, crate::FormaError>;
    /// 亮度采样;不支持时返回 `None`(EI-02 护栏数据源)。
    fn sample_luminance_stats(&self, region: Rect) -> Option<LuminanceStats>;
    /// 视口尺寸变化通知(窗口 resize 时调用,单位 px;默认无操作)。
    ///
    /// 有状态后端(CPU 光栅画布)应在此重建像素缓冲,否则下一帧回读尺寸与
    /// 窗口不符(§5.2 呈现契约)。
    fn on_resize(&mut self, width: u16, height: u16) {
        let _ = (width, height);
    }
    /// 注册字体字节供 [`SceneItem::GlyphRun`] 直接光栅化(默认无操作;SPEC-V3-01-R2)。
    fn register_font_bytes(
        &mut self,
        _font_id: u64,
        _bytes: alloc::sync::Arc<[u8]>,
    ) -> Result<(), crate::FormaError> {
        Ok(())
    }
    /// 显存水位(GPU 后端:持久纹理 + 交换链估算;§6.2 诊断面)。
    ///
    /// CPU 后端无 GPU 分配,默认 `None`;数值为估算口径时由实现方在
    /// 文档标注(诊断信封按 `estimate` 语义透出,不承诺精确分配)。
    fn gpu_memory_bytes(&self) -> Option<u64> {
        None
    }
}

// ---------------------------------------------------------------------------
// 2. OsShellBridge
// ---------------------------------------------------------------------------

/// 原生合成器背景材质(自适应规范 §6.1 同源词汇子集)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum NativeBackdrop {
    /// 无系统背景。
    None,
    /// Windows Acrylic。
    Acrylic,
    /// Windows Mica。
    Mica,
}

/// Native compositor backdrop material vocabulary (`ADR-017` alias of [`NativeBackdrop`]).
pub type BackdropKind = NativeBackdrop;

/// Window edge or corner hit zone for client-side resize (`SPEC-V4-04-R5`).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum ResizeEdge {
    /// Top border resize handle.
    Top,
    /// Bottom border resize handle.
    Bottom,
    /// Left border resize handle.
    Left,
    /// Right border resize handle.
    Right,
    /// Top-left corner resize handle.
    TopLeft,
    /// Top-right corner resize handle.
    TopRight,
    /// Bottom-left corner resize handle.
    BottomLeft,
    /// Bottom-right corner resize handle.
    BottomRight,
}

/// Resolved window chrome hit-test zone (`SPEC-V4-04-R5`).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum ChromeHitZone {
    /// Normal app client content (interactive buttons and overlays always win).
    Client,
    /// OS window move/drag handle (`HTCAPTION` / `performWindowDragWithEvent:` / `xdg_toplevel::move`).
    Drag,
    /// OS window resize handle (`HTTOPLEFT`..`HTBOTTOMRIGHT` / `xdg_toplevel::resize`).
    Resize(ResizeEdge),
}

/// Unified desktop window chrome specification (`SPEC-V4-04-R5`).
///
/// `Clone, Debug, PartialEq` (intentionally not `Copy` due to `title` and `drag_regions`).
#[derive(Clone, Debug, PartialEq)]
pub struct WindowChromeSpec {
    /// Window title text.
    pub title: String,
    /// `true` for OS titlebar/frame; `false` for frameless client-side chrome.
    pub decorations: bool,
    /// `true` to extend content under a transparent titlebar (keeps OS controls on macOS).
    pub transparent_titlebar: bool,
    /// Logical drag rects (top-left origin, dp). Interactive rects always win over these.
    pub drag_regions: Vec<Rect>,
    /// Logical resize border thickness (dp) when `!decorations`.
    pub resize_border_px: f32,
    /// Compositor backdrop material (`None` / `Acrylic` / `Mica`).
    pub backdrop: BackdropKind,
}

impl Default for WindowChromeSpec {
    fn default() -> Self {
        Self {
            title: String::new(),
            decorations: true,
            transparent_titlebar: false,
            drag_regions: Vec::new(),
            resize_border_px: 0.0,
            backdrop: BackdropKind::None,
        }
    }
}

impl WindowChromeSpec {
    /// Construct chrome spec with default native decorations and `title`.
    #[must_use]
    pub fn with_title(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Self::default()
        }
    }

    /// Resolve chrome hit zone against `window_size` and live `interactive_rects`.
    #[must_use]
    pub fn hit_test_chrome(
        &self,
        window_size: Size<f32>,
        point: (f32, f32),
        interactive_rects: &[Rect],
    ) -> ChromeHitZone {
        resolve_chrome_hit_zone(self, window_size, point, interactive_rects)
    }
}

/// Finite, positive-area half-open hit check matching `forma_runtime::input::rect_contains`.
#[must_use]
pub fn rect_contains_point(rect: Rect, x: f32, y: f32) -> bool {
    if !rect.x.is_finite()
        || !rect.y.is_finite()
        || !rect.width.is_finite()
        || !rect.height.is_finite()
        || !x.is_finite()
        || !y.is_finite()
        || rect.width <= 0.0
        || rect.height <= 0.0
    {
        return false;
    }
    x >= rect.x && y >= rect.y && x < rect.x + rect.width && y < rect.y + rect.height
}

/// Resolve window chrome hit-test zone (`SPEC-V4-04-R5`).
///
/// Precedence:
/// 1. Non-finite or out-of-bounds point/window size -> [`ChromeHitZone::Client`].
/// 2. Any hit inside `interactive_rects` -> [`ChromeHitZone::Client`].
/// 3. `!spec.decorations && spec.resize_border_px > 0.0` (clamped `<= 0.5 * min(w, h)`) -> [`ChromeHitZone::Resize`].
/// 4. `(!spec.decorations || spec.transparent_titlebar)` and point in `spec.drag_regions` -> [`ChromeHitZone::Drag`].
/// 5. Otherwise [`ChromeHitZone::Client`].
#[must_use]
pub fn resolve_chrome_hit_zone(
    spec: &WindowChromeSpec,
    window_size: Size<f32>,
    point: (f32, f32),
    interactive_rects: &[Rect],
) -> ChromeHitZone {
    let (x, y) = point;
    let w = window_size.width;
    let h = window_size.height;
    if !w.is_finite()
        || !h.is_finite()
        || !x.is_finite()
        || !y.is_finite()
        || w <= 0.0
        || h <= 0.0
        || x < 0.0
        || y < 0.0
        || x >= w
        || y >= h
    {
        return ChromeHitZone::Client;
    }
    if interactive_rects
        .iter()
        .any(|rect| rect_contains_point(*rect, x, y))
    {
        return ChromeHitZone::Client;
    }
    if !spec.decorations && spec.resize_border_px.is_finite() && spec.resize_border_px > 0.0 {
        let max_border = 0.5 * w.min(h);
        let border = spec.resize_border_px.min(max_border);
        let left = x < border;
        let right = x >= w - border;
        let top = y < border;
        let bottom = y >= h - border;
        let edge = match (top, bottom, left, right) {
            (true, _, true, _) => Some(ResizeEdge::TopLeft),
            (true, _, _, true) => Some(ResizeEdge::TopRight),
            (_, true, true, _) => Some(ResizeEdge::BottomLeft),
            (_, true, _, true) => Some(ResizeEdge::BottomRight),
            (true, _, _, _) => Some(ResizeEdge::Top),
            (_, true, _, _) => Some(ResizeEdge::Bottom),
            (_, _, true, _) => Some(ResizeEdge::Left),
            (_, _, _, true) => Some(ResizeEdge::Right),
            _ => None,
        };
        if let Some(edge) = edge {
            return ChromeHitZone::Resize(edge);
        }
    }
    if (!spec.decorations || spec.transparent_titlebar)
        && spec
            .drag_regions
            .iter()
            .any(|rect| rect_contains_point(*rect, x, y))
    {
        return ChromeHitZone::Drag;
    }
    ChromeHitZone::Client
}

/// 菜单命令树(M2,E-M12m):规范 platform-design-languages §3.4「全局菜单栏委托 OS 壳层」
/// 的数据面;macOS 映射 NSMenu,Windows/Linux 映射对应菜单模型。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandTree {
    /// 根标签(macOS 全局菜单栏首项)。
    pub root_label: String,
    /// 顶层菜单项(按声明顺序)。
    pub items: Vec<CommandItem>,
}

/// 单条菜单命令(E-M12m §2.1):纯数据、无借用生命周期(红线 4)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandItem {
    /// 稳定动作 id(回调分发用,平台侧透传)。
    pub id: String,
    /// 显示标签。
    pub label: String,
    /// 灰置与否。
    pub enabled: bool,
    /// 快捷键声明("Cmd+Q" 形式,平台侧解析);None = 无。
    pub shortcut: Option<String>,
    /// 子菜单(空 = 叶子命令)。
    pub children: Vec<CommandItem>,
}

/// 菜单嵌套深度护栏(E-M12m §2.1):超过由平台侧截断,不 panic。
pub const MAX_MENU_DEPTH: u32 = 8;

/// 桥接 AccessKit 挂起更新容量(E-M12n,规范 §5.2 桥接背压段):队满丢最旧并计遥测,
/// 帧线程永不因无障碍背压停摆。
pub const MAX_PENDING_ACCESSKIT_UPDATES: usize = 4;

impl CommandItem {
    /// 叶子命令便捷构造(id/label/enabled,无快捷键无子菜单)。
    pub fn leaf(id: impl Into<String>, label: impl Into<String>, enabled: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            enabled,
            shortcut: None,
            children: Vec::new(),
        }
    }

    /// 子菜单便捷构造(label + 子项,id 复用 label)。
    pub fn submenu(label: impl Into<String>, children: Vec<CommandItem>) -> Self {
        let label = label.into();
        Self {
            id: label.clone(),
            label,
            enabled: true,
            shortcut: None,
            children,
        }
    }
}

/// 文件选择器请求。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct FilePickerRequest {
    /// 是否允许多选。
    pub allow_multiple: bool,
}

/// 跨端键盘修饰键位掩码（零外依 `no_std`，SPEC-V3-02-R1）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct KeyModifiers(pub u8);

impl KeyModifiers {
    /// 无修饰键。
    pub const NONE: u8 = 0;
    /// Shift 修饰键。
    pub const SHIFT: u8 = 1 << 0;
    /// Control 修饰键。
    pub const CTRL: u8 = 1 << 1;
    /// Alt / Option 修饰键。
    pub const ALT: u8 = 1 << 2;
    /// Meta / Command / Super 修饰键。
    pub const META: u8 = 1 << 3;
    /// 全部已定义修饰位掩码。
    pub const ALL: u8 = Self::SHIFT | Self::CTRL | Self::ALT | Self::META;

    /// 从原始位值构造（保留已定义 4 位，忽略保留高位）。
    #[must_use]
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits & Self::ALL)
    }

    /// 返回底层位值。
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// 是否为空（无任何修饰键按下）。
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 是否包含指定全部位。
    #[must_use]
    pub const fn contains(self, mask: u8) -> bool {
        (self.0 & mask) == mask
    }

    /// 合并修饰键位。
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self((self.0 | other.0) & Self::ALL)
    }
}

impl core::ops::BitOr for KeyModifiers {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

/// 跨端指针按键（SPEC-V3-02-R1）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PointerButton {
    /// 主键（左键 / 触控）。
    #[default]
    Primary,
    /// 次键（右键菜单触发）。
    Secondary,
    /// 中键。
    Middle,
    /// 浏览器/鼠标后退键。
    Back,
    /// 浏览器/鼠标前进键。
    Forward,
}

/// 单帧多指触控上限（有界数组无堆分配，SPEC-V3-02-R1）。
pub const MAX_TOUCH_POINTS: usize = 10;

/// 剪贴板文本字节上限（4 MiB，SPEC-V3-02-R3）。
pub const MAX_CLIPBOARD_BYTES: usize = 4 * 1024 * 1024;
/// 剪贴板/拖放 RGBA8 图片解码后像素字节上限（16 MiB，SPEC-V4-04-R2）。
pub const MAX_CLIPBOARD_IMAGE_BYTES: usize = 16 * 1024 * 1024;
/// 剪贴板/拖放图片单边像素上限（防图片炸弹 OOM）。
pub const MAX_CLIPBOARD_IMAGE_DIM: u32 = 4096;
/// 单次剪贴板/拖放最大文件 URI 条目数（对齐 X11 `Xdnd` 上限）。
pub const MAX_CLIPBOARD_FILE_URIS: usize = 512;
/// 单条文件 URI 最大 UTF-8 字节数。
pub const MAX_CLIPBOARD_URI_BYTES: usize = 4096;
/// 编码容器头开销上限（`CF_HTML` 头部 `4 KiB`、`BMP`/`CF_DIBV5` 头及行对齐 `64 KiB`）。
/// 线协议读取端放宽至此上限，解码后载荷仍严格执行 `MAX_CLIPBOARD_BYTES` / `MAX_CLIPBOARD_IMAGE_BYTES`。
pub const MAX_CLIPBOARD_HTML_WIRE_BYTES: usize = MAX_CLIPBOARD_BYTES + 4096;
/// 图片编码容器头与行对齐开销上限（解码后仍严格执行 [`MAX_CLIPBOARD_IMAGE_BYTES`]）。
pub const MAX_CLIPBOARD_IMAGE_WIRE_BYTES: usize = MAX_CLIPBOARD_IMAGE_BYTES + 64 * 1024;

/// 校验剪贴板文本长度不超过 [`MAX_CLIPBOARD_BYTES`]。
///
/// # Errors
/// 载荷超过 4 MiB 时返回 [`FormaError::InvalidOperation`]。
pub fn validate_clipboard_text(text: &str) -> Result<(), FormaError> {
    if text.len() > MAX_CLIPBOARD_BYTES {
        return Err(FormaError::InvalidOperation {
            reason: alloc::format!(
                "clipboard payload exceeds MAX_CLIPBOARD_BYTES ({} > {})",
                text.len(),
                MAX_CLIPBOARD_BYTES
            ),
        });
    }
    Ok(())
}

fn validate_clipboard_entries(entries: &[String], label: &str) -> Result<(), FormaError> {
    if entries.len() > MAX_CLIPBOARD_FILE_URIS {
        return Err(FormaError::InvalidOperation {
            reason: alloc::format!(
                "clipboard {label} count exceeds MAX_CLIPBOARD_FILE_URIS ({} > {})",
                entries.len(),
                MAX_CLIPBOARD_FILE_URIS
            ),
        });
    }
    for entry in entries {
        if entry.is_empty()
            || entry.len() > MAX_CLIPBOARD_URI_BYTES
            || entry.chars().any(char::is_control)
        {
            return Err(FormaError::InvalidOperation {
                reason: alloc::format!("invalid clipboard {label} entry"),
            });
        }
    }
    Ok(())
}

/// 跨应用富剪贴板与拖放载荷（`no_std + alloc`，零借用生命周期；SPEC-V4-04-R2）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipboardPayload {
    /// 可选纯文本内容（UTF-8，`<= MAX_CLIPBOARD_BYTES`）。
    pub plain_text: Option<String>,
    /// 可选 HTML 片段（UTF-8，`<= MAX_CLIPBOARD_BYTES`）。
    pub html: Option<String>,
    /// 可选非预乘 RGBA8 图片缓冲（`<= MAX_CLIPBOARD_IMAGE_BYTES`，单边 `1..=MAX_CLIPBOARD_IMAGE_DIM`）。
    pub image_rgba: Option<ImageBuffer>,
    /// 可选文件 URI 列表（`<= MAX_CLIPBOARD_FILE_URIS`，每条 `1..=MAX_CLIPBOARD_URI_BYTES`）。
    pub file_uris: Vec<String>,
}

impl ClipboardPayload {
    /// 载荷是否不含任何表示。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.plain_text.is_none()
            && self.html.is_none()
            && self.image_rgba.is_none()
            && self.file_uris.is_empty()
    }

    /// 构造仅包含纯文本的剪贴板载荷。
    #[must_use]
    pub fn from_plain_text(text: impl Into<String>) -> Self {
        Self {
            plain_text: Some(text.into()),
            ..Self::default()
        }
    }

    /// 校验字节上限、图片非零宽高/溢出/`rgba.len()`、URI 数量/长度/无控制字符与 NUL。
    ///
    /// # Errors
    /// 任一字段越界或非法时返回 [`FormaError::InvalidOperation`]。
    pub fn validate(&self) -> Result<(), FormaError> {
        validate_clipboard_payload(self)
    }
}

/// 校验富剪贴板载荷全部字段边界与格式约束（`SPEC-V4-04-R2`）。
///
/// # Errors
/// 任一字段越界或非法时返回 [`FormaError::InvalidOperation`]。
pub fn validate_clipboard_payload(payload: &ClipboardPayload) -> Result<(), FormaError> {
    if let Some(text) = payload.plain_text.as_deref() {
        validate_clipboard_text(text)?;
    }
    if let Some(html) = payload.html.as_deref()
        && html.len() > MAX_CLIPBOARD_BYTES
    {
        return Err(FormaError::InvalidOperation {
            reason: alloc::format!(
                "clipboard HTML exceeds MAX_CLIPBOARD_BYTES ({} > {})",
                html.len(),
                MAX_CLIPBOARD_BYTES
            ),
        });
    }
    if let Some(img) = payload.image_rgba.as_ref() {
        if img.width == 0
            || img.height == 0
            || img.width > MAX_CLIPBOARD_IMAGE_DIM
            || img.height > MAX_CLIPBOARD_IMAGE_DIM
        {
            return Err(FormaError::InvalidOperation {
                reason: alloc::format!(
                    "clipboard image dimensions out of bounds: {}x{} (max {MAX_CLIPBOARD_IMAGE_DIM})",
                    img.width,
                    img.height
                ),
            });
        }
        let expected = (img.width as usize)
            .checked_mul(img.height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: String::from("clipboard image byte length overflow"),
            })?;
        if expected > MAX_CLIPBOARD_IMAGE_BYTES || img.rgba.len() != expected {
            return Err(FormaError::InvalidOperation {
                reason: alloc::format!(
                    "clipboard image byte length invalid: got {}, expected {expected} (max {MAX_CLIPBOARD_IMAGE_BYTES})",
                    img.rgba.len()
                ),
            });
        }
    }
    validate_clipboard_entries(&payload.file_uris, "URI")
}

/// 跨应用拖放事件（统一 8 端序列：`Enter -> Over* -> (Drop | Leave)`；SPEC-V4-04-R2）。
///
/// `Enter(items, x, y)` 中 `items` 在原生 API 可即时读取路径时为 URI 列表（Win32/macOS/模拟器），
/// 在仅通告类型的协议中为 MIME 列表（X11 `XdndEnter` / Wayland `wl_data_device.enter` / Web `dragenter`）。
#[derive(Clone, Debug, PartialEq)]
pub enum DragDropEvent {
    /// 拖拽进入窗口客户区。
    Enter(Vec<String>, f32, f32),
    /// 拖拽在窗口客户区内移动。
    Over(f32, f32),
    /// 载荷投递完成。
    Drop(ClipboardPayload, f32, f32),
    /// 拖拽离开窗口客户区或被取消。
    Leave,
}

impl DragDropEvent {
    /// 校验坐标有限性、条目上限/长度/无控制字符及 `Drop` 载荷合法性。
    ///
    /// # Errors
    /// 非有限坐标或载荷非法时返回 [`FormaError::InvalidOperation`]。
    pub fn validate(&self) -> Result<(), FormaError> {
        match self {
            Self::Enter(items, x, y) => {
                if !x.is_finite() || !y.is_finite() {
                    return Err(FormaError::InvalidOperation {
                        reason: String::from("drag-drop Enter coordinates must be finite"),
                    });
                }
                validate_clipboard_entries(items, "drag-enter item")
            }
            Self::Over(x, y) => {
                if !x.is_finite() || !y.is_finite() {
                    return Err(FormaError::InvalidOperation {
                        reason: String::from("drag-drop Over coordinates must be finite"),
                    });
                }
                Ok(())
            }
            Self::Drop(payload, x, y) => {
                if !x.is_finite() || !y.is_finite() {
                    return Err(FormaError::InvalidOperation {
                        reason: String::from("drag-drop Drop coordinates must be finite"),
                    });
                }
                payload.validate()
            }
            Self::Leave => Ok(()),
        }
    }
}

/// 多指触控单点快照（最多 [`MAX_TOUCH_POINTS`] 点有界数组，无堆分配）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TouchPoint {
    /// 触点 ID。
    pub id: u32,
    /// 视口逻辑 X 坐标。
    pub x: f32,
    /// 视口逻辑 Y 坐标。
    pub y: f32,
    /// 归一化压感（0.0..=1.0）。
    pub pressure: f32,
}

/// 有界多指触控快照批次（栈上固定 10 点，超出静默截断不 panic，无堆分配）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TouchBatch {
    points: [Option<TouchPoint>; MAX_TOUCH_POINTS],
    len: usize,
}

impl Default for TouchBatch {
    fn default() -> Self {
        Self::new()
    }
}

impl TouchBatch {
    /// 构造空批次。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            points: [None; MAX_TOUCH_POINTS],
            len: 0,
        }
    }

    /// 推入单点；超过 [`MAX_TOUCH_POINTS`] 时安全丢弃并返回 `false`。
    pub fn push(&mut self, point: TouchPoint) -> bool {
        if self.len >= MAX_TOUCH_POINTS {
            return false;
        }
        self.points[self.len] = Some(point);
        self.len += 1;
        true
    }

    /// 从切片构造有界批次（超出 10 点安全截断）。
    #[must_use]
    pub fn from_slice(points: &[TouchPoint]) -> Self {
        let mut batch = Self::new();
        for &pt in points {
            if !batch.push(pt) {
                break;
            }
        }
        batch
    }

    /// 当前保留的触点数（`<= MAX_TOUCH_POINTS`）。
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// 批次是否为空。
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 按下标读取触点。
    #[must_use]
    pub const fn get(&self, index: usize) -> Option<TouchPoint> {
        if index < self.len {
            self.points[index]
        } else {
            None
        }
    }

    /// 转换为 owned `Vec<TouchPoint>`（公共 API 不返回借用切片）。
    #[must_use]
    pub fn to_vec(&self) -> Vec<TouchPoint> {
        let mut out = Vec::with_capacity(self.len);
        for slot in self.points.iter().take(self.len) {
            if let Some(pt) = *slot {
                out.push(pt);
            }
        }
        out
    }
}

/// 跨端原生文件对话框请求（SPEC-V3-02-R3）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDialogRequest {
    /// 对话框标题。
    pub title: String,
    /// 是否允许多选。
    pub allow_multiple: bool,
    /// 允许的文件扩展名（不含前导点，空表示不限）。
    pub extensions: Vec<String>,
}

/// 文件选择器结果句柄(M1 占位:M2 落异步 Future 与焦点恢复)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickerFuture {
    /// 占位 id。
    pub request_id: u64,
}

/// AccessKit 树增量更新(M1 占位字节载荷)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessKitTreeUpdate {
    /// 序列化增量。
    pub serialized: Vec<u8>,
}

/// 环境信号接收槽(主题/语言/对比度变化,M1 占位)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EnvSignalSink {
    /// 占位:M2 接 winit 事件循环。
    pub attached: bool,
}

/// 环境信号载荷(E-M12i,规范 platform-design-languages §6.1):只覆盖轴 4
/// 用户偏好轴;轴 1/2/3 属宿主装配期决策,不来自运行中 OS 信号。
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum EnvironmentSignal {
    /// 系统字号缩放变化,值为原始倍率(合法区间见 [`MIN_TEXT_SCALE`]..=[`MAX_TEXT_SCALE`])。
    TextScaleChanged(f32),
    /// 系统对比度/高对比度模式变化。
    ContrastModeChanged(ContrastMode),
    /// 系统减少动效开关变化(EI-05:减少动效下空间位移归零)。
    ReducedMotionChanged(bool),
    /// 合成器材质透明度策略变化(0.0..=1.0,越大越实)。
    GlassOpacityChanged(f32),
}

impl EnvironmentSignal {
    /// 单轴写入后整体校验:越界**拒绝且不产生半写入**(与 [`AdaptiveEnvironment::validate`]
    /// 的"拒绝不夹取"口径一致;先校验待写值,再写轴)。
    ///
    /// # Errors
    ///
    /// [`Self::TextScaleChanged`] / [`Self::GlassOpacityChanged`] 携带越界值时返回
    /// [`FormaError::InvalidOperation`],其余轴不改动。
    pub fn apply_to(self, env: &mut AdaptiveEnvironment) -> Result<(), FormaError> {
        match self {
            Self::TextScaleChanged(scale) => {
                if !scale.is_finite() || !(MIN_TEXT_SCALE..=MAX_TEXT_SCALE).contains(&scale) {
                    return Err(FormaError::InvalidOperation {
                        reason: String::from("text_scale must be finite and within 0.8..=3.0"),
                    });
                }
                env.text_scale = scale;
            }
            Self::ContrastModeChanged(mode) => env.contrast_mode = mode,
            Self::ReducedMotionChanged(reduced) => env.reduced_motion = reduced,
            Self::GlassOpacityChanged(opacity) => {
                if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
                    return Err(FormaError::InvalidOperation {
                        reason: String::from("glass_opacity must be finite and within 0.0..=1.0"),
                    });
                }
                env.glass_opacity = opacity;
            }
        }
        env.validate()
    }
}

/// 2. 平台壳层桥接契约(规范 §5.2,与自适应架构规范 §6.1 完全同源)。
pub trait OsShellBridge: Send + Sync {
    /// 同步窗口装饰。
    fn sync_window_chrome(&self, spec: &WindowChromeSpec);
    /// 挂接合成器背景;平台不支持时返回 `false`(自适应降级)。
    fn attach_compositor_backdrop(
        &self,
        region: Rect,
        radius: f32,
        material: NativeBackdrop,
    ) -> bool;
    /// 同步全局菜单栏。
    fn sync_global_menu_bar(&self, commands: &CommandTree);
    /// 打开原生文件选择器(内置焦点恢复)。
    fn open_native_file_picker(&self, req: FilePickerRequest) -> PickerFuture;
    /// 对齐系统输入法候选窗(core-engine L330:每帧焦点文本域 CaretRect)。
    fn update_ime_caret_rect(&self, rect: Rect);
    /// 推送 AccessKit 增量更新。
    fn push_accesskit_update(&self, update: &AccessKitTreeUpdate);
    /// 订阅环境信号。
    fn subscribe_environment_signals(&self, sink: EnvSignalSink);
    /// 取走平台侧累积的环境信号(E-M12l,platform §5.2 上行通道);无平台源的
    /// 实现返回空表。带默认实现以免既有实现破坏。
    fn take_environment_signals(&self) -> Vec<EnvironmentSignal> {
        Vec::new()
    }
    /// 读取系统剪贴板纯文本(ADR-021);不支持的平台默认返回 `None`。
    fn read_clipboard(&self) -> Option<String> {
        None
    }
    /// 写入系统剪贴板纯文本(ADR-021);不支持的平台默认返回 [`FormaError::CapabilityDenied`]。
    fn write_clipboard(&mut self, _text: &str) -> Result<(), FormaError> {
        Err(FormaError::CapabilityDenied {
            extension: String::from("clipboard"),
            reason: String::from("clipboard not supported on this platform"),
        })
    }
    /// 读取系统富剪贴板载荷(`SPEC-V4-04-R2`);默认回退纯文本 [`Self::read_clipboard`]。
    fn read_clipboard_payload(&self) -> Option<ClipboardPayload> {
        self.read_clipboard().map(ClipboardPayload::from_plain_text)
    }
    /// 写入系统富剪贴板载荷(`SPEC-V4-04-R2`);不支持的平台默认返回 [`FormaError::CapabilityDenied`]。
    fn write_clipboard_payload(&mut self, _payload: &ClipboardPayload) -> Result<(), FormaError> {
        Err(FormaError::CapabilityDenied {
            extension: String::from("clipboard"),
            reason: String::from("rich clipboard payload not supported on this platform"),
        })
    }
    /// 打开原生文件对话框并返回选中的规范路径列表（SPEC-V3-02-R3）；
    /// 未授权或不支持的平台默认返回 [`FormaError::CapabilityDenied`]。
    fn open_file_dialog(&mut self, _req: &FileDialogRequest) -> Result<Vec<String>, FormaError> {
        Err(FormaError::CapabilityDenied {
            extension: String::from("file_dialog"),
            reason: String::from("file dialog capability denied on this platform"),
        })
    }
    /// Sync native OS cursor icon (`SPEC-V4-04-R1`); unsupported platforms return `CapabilityDenied`.
    fn set_cursor(&self, _cursor: crate::events::CursorIcon) -> Result<(), FormaError> {
        Err(FormaError::CapabilityDenied {
            extension: String::from("cursor"),
            reason: String::from("cursor icon not supported on this platform"),
        })
    }
}

// ---------------------------------------------------------------------------
// 3. 自适应环境与语义令牌基元
// ---------------------------------------------------------------------------

/// 动态字体倍率合法区间下界(platform-dlp §4.1 轴 4:0.8× ~ 3.0×)。
pub const MIN_TEXT_SCALE: f32 = 0.8;
/// 动态字体倍率合法区间上界。
pub const MAX_TEXT_SCALE: f32 = 3.0;

/// 主指针精度(轴 2:决定命中热区下限,EI-01)。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum PointerPrecision {
    /// 精密指针(鼠标 / 触控板)。
    #[default]
    Fine,
    /// 粗指针(手指)。
    Coarse,
    /// 无指针(纯键盘 / 辅助技术)。
    None,
}

impl PointerPrecision {
    /// 命中热区物理下限(px;platform-dlp §5 EI-01:触控 48dp / 指针 24px)。
    ///
    /// 护栏非配置:改值须先改规范。无指针模态返回指针下限(热区仍按可指
    /// 点目标守护,便于辅助技术模拟点击)。
    #[must_use]
    pub fn min_hit_px(self) -> f32 {
        match self {
            Self::Coarse => COARSE_MIN_HIT_DP,
            Self::Fine | Self::None => FINE_MIN_HIT_DP,
        }
    }
}

/// 粗指针(触控)命中热区下限(px;EI-01)。
pub const COARSE_MIN_HIT_DP: f32 = 48.0;
/// 精密指针命中热区下限(px;EI-01)。
pub const FINE_MIN_HIT_DP: f32 = 24.0;

/// 对比度模式(轴 4)。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum ContrastMode {
    /// 标准。
    #[default]
    Standard,
    /// 高对比。
    High,
    /// 强制颜色(系统接管配色)。
    ForcedColors,
}

/// 系统配色方案(Light / Dark;SPEC-03-R3.2)。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum ColorScheme {
    /// 浅色方案。
    #[default]
    Light,
    /// 深色方案。
    Dark,
}

/// 自适应环境快照(platform-dlp §4.1 四轴;AX-M17 承载运行时可切项)。
///
/// 规范 §6.1 的完整字段集里只收「工具面能切、引擎或审计能消费」的子集;
/// 其余各轴等消费者出现再入内核,不预先占位。
#[derive(Clone, Debug, PartialEq)]
pub struct AdaptiveEnvironment {
    /// 轴 3:平台标识(macos / windows / harmonyos / …)。
    pub platform: String,
    /// 轴 3:激活的设计语言包 id;空串表示由平台自动选择。
    pub dlp: String,
    /// 轴 2:主指针精度。
    pub primary_pointer: PointerPrecision,
    /// 轴 4:动态字体倍率,合法区间 [`MIN_TEXT_SCALE`]..=[`MAX_TEXT_SCALE`]。
    pub text_scale: f32,
    /// 轴 4:对比度模式。
    pub contrast_mode: ContrastMode,
    /// 轴 4:配色方案(浅色 / 深色)。
    pub color_scheme: ColorScheme,
    /// 轴 4:是否减少动效(EI-05:减少动效下空间位移归零)。
    pub reduced_motion: bool,
    /// 轴 4:玻璃透明度 0.0..=1.0,越大越实。
    pub glass_opacity: f32,
}

impl Default for AdaptiveEnvironment {
    /// 默认环境:倍率 1.0、透明度 0.6(设计层既有默认)、精密指针、标准对比度、浅色方案。
    fn default() -> Self {
        Self {
            platform: String::new(),
            dlp: String::new(),
            primary_pointer: PointerPrecision::Fine,
            text_scale: 1.0,
            contrast_mode: ContrastMode::Standard,
            color_scheme: ColorScheme::Light,
            reduced_motion: false,
            glass_opacity: 0.6,
        }
    }
}

impl AdaptiveEnvironment {
    /// 校验各轴取值(AX-M17 详设 §2.1):越界**拒绝**而不夹取。
    ///
    /// 夹取是给宿主上报的 OS 原始值用的(设计层 `resolve`);工具入参越界
    /// 按「错误即 Prompt」回报合法区间。
    ///
    /// # Errors
    ///
    /// 倍率或透明度非有限、越界时返回 [`FormaError::InvalidOperation`]。
    pub fn validate(&self) -> Result<(), FormaError> {
        if !self.text_scale.is_finite()
            || !(MIN_TEXT_SCALE..=MAX_TEXT_SCALE).contains(&self.text_scale)
        {
            return Err(FormaError::InvalidOperation {
                reason: String::from("text_scale must be finite and within 0.8..=3.0"),
            });
        }
        if !self.glass_opacity.is_finite() || !(0.0..=1.0).contains(&self.glass_opacity) {
            return Err(FormaError::InvalidOperation {
                reason: String::from("glass_opacity must be finite and within 0.0..=1.0"),
            });
        }
        Ok(())
    }
}

/// 表面角色(材质解析输入;规范 platform-design-languages §6.1 的五类语义表面,
/// 全仓唯一 SSOT)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum SurfaceRole {
    /// 主内容底层画布。
    Canvas,
    /// 抬升内容容器(卡片、分组列表)。
    Elevated,
    /// 持久化导航/工具壳层(侧边栏、顶栏、底栏)。
    Chrome,
    /// 瞬态浮层(右键菜单、气泡、提示)。
    Transient,
    /// 模态遮罩隔离层。
    Scrim,
}

impl SurfaceRole {
    /// 全部表面角色。
    pub const ALL: [SurfaceRole; 5] = [
        Self::Canvas,
        Self::Elevated,
        Self::Chrome,
        Self::Transient,
        Self::Scrim,
    ];
}

/// 语义颜色角色(规范 core-engine §5.2 `resolve_tokens` 的输出维度,
/// ADR-021 扩展至 13 个语义角色,含反馈语义色 `Success`/`Warning`/`Info`)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ColorRole {
    /// 画布底色。
    Background,
    /// 常规表面。
    Surface,
    /// 浮层表面。
    Elevated,
    /// 正文墨色。
    Text,
    /// 次要文字。
    TextMuted,
    /// 强调色。
    Accent,
    /// 强调色上的前景。
    OnAccent,
    /// 危险/错误。
    Danger,
    /// 边框。
    Border,
    /// 焦点环。
    FocusRing,
    /// 成功/正向反馈(ADR-021)。
    Success,
    /// 警告/提醒反馈(ADR-021)。
    Warning,
    /// 信息/中性提示反馈(ADR-021)。
    Info,
}

/// 语义颜色角色数量。
pub const COLOR_ROLE_COUNT: usize = 13;

impl ColorRole {
    /// 全部角色,按 [`index`](Self::index) 升序。
    pub const ALL: [ColorRole; COLOR_ROLE_COUNT] = [
        Self::Background,
        Self::Surface,
        Self::Elevated,
        Self::Text,
        Self::TextMuted,
        Self::Accent,
        Self::OnAccent,
        Self::Danger,
        Self::Border,
        Self::FocusRing,
        Self::Success,
        Self::Warning,
        Self::Info,
    ];

    /// 稳定序号(`0..COLOR_ROLE_COUNT`),即 [`ResolvedTokenSet`] 的存储下标。
    pub const fn index(self) -> usize {
        match self {
            Self::Background => 0,
            Self::Surface => 1,
            Self::Elevated => 2,
            Self::Text => 3,
            Self::TextMuted => 4,
            Self::Accent => 5,
            Self::OnAccent => 6,
            Self::Danger => 7,
            Self::Border => 8,
            Self::FocusRing => 9,
            Self::Success => 10,
            Self::Warning => 11,
            Self::Info => 12,
        }
    }

    /// 规范用名(调试与工具输出)。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Background => "Background",
            Self::Surface => "Surface",
            Self::Elevated => "Elevated",
            Self::Text => "Text",
            Self::TextMuted => "TextMuted",
            Self::Accent => "Accent",
            Self::OnAccent => "OnAccent",
            Self::Danger => "Danger",
            Self::Border => "Border",
            Self::FocusRing => "FocusRing",
            Self::Success => "Success",
            Self::Warning => "Warning",
            Self::Info => "Info",
        }
    }
}

/// 解析后的 Token 集:按 [`ColorRole`] 索引的实色 + 浮层描边宽度
/// (规范 platform-design-languages §6.2 降级阶梯在平面色管线上的投影)。
///
/// 内核只规定解析结果的形状,不认识任何具体的包、也不做降级判断;
/// 包与降级阶梯的真源在设计层。
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ResolvedTokenSet {
    /// 各角色实色,非预乘 RGBA8,下标 = `ColorRole::index()`。
    colors: [[u8; 4]; COLOR_ROLE_COUNT],
    /// 浮层表面描边宽度(逻辑像素);高对比安全态下为 2,其余为 0。
    pub surface_border_width: u16,
}

impl ResolvedTokenSet {
    /// 由按角色序号排列的实色构造,描边宽度为 0。
    pub const fn from_colors(colors: [[u8; 4]; COLOR_ROLE_COUNT]) -> Self {
        Self {
            colors,
            surface_border_width: 0,
        }
    }

    /// 取某个角色的实色。
    pub const fn get(self, role: ColorRole) -> [u8; 4] {
        self.colors[role.index()]
    }

    /// 焦点环取色(EI-04):环画在被聚焦节点自己的边缘上,必须与 `background` 形成
    /// ≥ [`FOCUS_RING_MIN_CONTRAST`] 的对比度。
    ///
    /// 候选顺序 `FocusRing` → `OnAccent` → `Text` → `Background`,取第一个达标的;
    /// 没有背景或全不达标时保持 `FocusRing`
    /// (规范 platform-design-languages §5.2 EI-04)。
    #[must_use]
    pub fn focus_ring_color_for(self, background: Option<[u8; 4]>) -> [u8; 4] {
        let preferred = self.get(ColorRole::FocusRing);
        let Some(background) = background else {
            return preferred;
        };
        [
            ColorRole::FocusRing,
            ColorRole::OnAccent,
            ColorRole::Text,
            ColorRole::Background,
        ]
        .into_iter()
        .map(|role| self.get(role))
        .find(|color| contrast_ratio(*color, background) >= FOCUS_RING_MIN_CONTRAST)
        .unwrap_or(preferred)
    }
}

/// EI-04 要求的焦点环最小对比度(规范 platform-design-languages §5.2:≥ 3:1)。
pub const FOCUS_RING_MIN_CONTRAST: f32 = 3.0;

/// WCAG 2.x 相对亮度对比度(1..=21),忽略 alpha;与参数顺序无关。
///
/// 规范出处:ai-native §5.2 的 EI-02 / EI-04 判定口径。委托至 [`crate::math::contrast_ratio`]。
#[must_use]
pub fn contrast_ratio(a: [u8; 4], b: [u8; 4]) -> f32 {
    crate::math::contrast_ratio(a, b)
}

/// Scrim 遮罩的固定不透明度(规范 §6.2 "scrim 32% 不透明黑";不随玻璃
/// 透明度滑块走——遮罩必须保持视觉隔离)。
pub const SCRIM_ALPHA: f32 = 0.32;

/// 解析后的材质:表面实色;高对比安全态下浮层另带一圈实色描边(规范 §6.2)。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResolvedMaterial {
    /// 表面实色,非预乘 RGBA8。
    pub color: [u8; 4],
    /// 描边色;仅 `SurfaceRole::Elevated` / `Transient` 在高对比档下为 `Some`。
    pub border: Option<[u8; 4]>,
}

// ---------------------------------------------------------------------------
// 4. 风险分级
// ---------------------------------------------------------------------------

/// 工具风险分级(规范 §5.2 / §6.3)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum RiskTier {
    /// 纯观测,允许 Agent 自主高频调用(受速率与 Token 预算约束)。
    ReadOnly,
    /// 可撤销变更:写入 TransactionLog 并支持 Checkpoint 回滚(M2 落地)。
    ReversibleMutation,
    /// 不可逆/外部副作用:强制内核级 HITL 人工审批盾。
    Destructive,
}

impl RiskTier {
    /// 该分级是否强制 HITL 审批(规范 §6.3:仅 Destructive 强制挂起)。
    #[must_use]
    pub const fn requires_hitl(&self) -> bool {
        matches!(self, Self::Destructive)
    }

    /// 稳定线格式判别值(`ReadOnly=0`, `ReversibleMutation=1`, `Destructive=2`)。
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::ReadOnly => 0,
            Self::ReversibleMutation => 1,
            Self::Destructive => 2,
        }
    }

    /// 解码线格式判别值;越界返回 `None`。
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::ReadOnly),
            1 => Some(Self::ReversibleMutation),
            2 => Some(Self::Destructive),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn only_destructive_tier_requires_hitl() {
        assert!(!RiskTier::ReadOnly.requires_hitl());
        assert!(!RiskTier::ReversibleMutation.requires_hitl());
        assert!(RiskTier::Destructive.requires_hitl());
    }

    // AX-M17 详设 §3:默认值与越界拒绝。

    #[test]
    fn adaptive_environment_defaults_match_spec_matrix() {
        let env = AdaptiveEnvironment::default();
        assert!((env.text_scale - 1.0).abs() < f32::EPSILON);
        assert!((env.glass_opacity - 0.6).abs() < f32::EPSILON);
        assert_eq!(env.primary_pointer, PointerPrecision::Fine);

        // E-M10:命中热区下限档位(EI-01)。
        assert_eq!(PointerPrecision::Coarse.min_hit_px(), COARSE_MIN_HIT_DP);
        assert_eq!(PointerPrecision::Fine.min_hit_px(), FINE_MIN_HIT_DP);
        assert_eq!(PointerPrecision::None.min_hit_px(), FINE_MIN_HIT_DP);
        assert_eq!(env.contrast_mode, ContrastMode::Standard);
        assert!(!env.reduced_motion);
        assert!(env.platform.is_empty() && env.dlp.is_empty());
        env.validate().unwrap();
    }

    #[test]
    fn adaptive_environment_rejects_out_of_range_axes() {
        for scale in [0.5, 3.5, f32::NAN, f32::INFINITY] {
            let env = AdaptiveEnvironment {
                text_scale: scale,
                ..AdaptiveEnvironment::default()
            };
            assert!(env.validate().is_err(), "text_scale {scale} 必须被拒");
        }
        for opacity in [-0.1, 1.1, f32::NEG_INFINITY] {
            let env = AdaptiveEnvironment {
                glass_opacity: opacity,
                ..AdaptiveEnvironment::default()
            };
            assert!(env.validate().is_err(), "glass_opacity {opacity} 必须被拒");
        }
        for scale in [MIN_TEXT_SCALE, 2.0, MAX_TEXT_SCALE] {
            let env = AdaptiveEnvironment {
                text_scale: scale,
                ..AdaptiveEnvironment::default()
            };
            env.validate().unwrap();
        }
    }

    fn sample_tokens() -> ResolvedTokenSet {
        let mut colors = [[0, 0, 0, 0]; COLOR_ROLE_COUNT];
        for (index, color) in colors.iter_mut().enumerate() {
            *color = [index as u8, 1, 2, 255];
        }
        ResolvedTokenSet::from_colors(colors)
    }

    #[test]
    fn color_role_index_roundtrips_through_resolved_tokens() {
        let tokens = sample_tokens();
        for role in ColorRole::ALL {
            assert_eq!(tokens.get(role), [role.index() as u8, 1, 2, 255]);
        }
        let mut names = [""; COLOR_ROLE_COUNT];
        for (slot, role) in names.iter_mut().zip(ColorRole::ALL) {
            *slot = role.name();
        }
        names.sort_unstable();
        assert!(
            names.windows(2).all(|pair| pair[0] != pair[1]),
            "角色名必须互不相同: {names:?}"
        );
    }

    #[test]
    fn resolved_material_border_is_optional() {
        let plain = ResolvedMaterial {
            color: [1, 2, 3, 255],
            border: None,
        };
        let bordered = ResolvedMaterial {
            color: [1, 2, 3, 255],
            border: Some([255, 255, 255, 255]),
        };
        assert_eq!(plain.border, None);
        assert_eq!(bordered.border, Some([255, 255, 255, 255]));
    }

    #[test]
    fn focus_ring_color_falls_back_until_contrast_passes() {
        let tokens = ResolvedTokenSet::from_colors([
            [250, 250, 250, 255],
            [255, 255, 255, 255],
            [255, 255, 255, 255],
            [24, 24, 27, 255],
            [107, 114, 128, 255],
            [29, 78, 216, 255],
            [255, 255, 255, 255],
            [220, 38, 38, 255],
            [229, 231, 235, 255],
            [29, 78, 216, 255],
            [22, 163, 74, 255],
            [217, 119, 6, 255],
            [2, 132, 199, 255],
        ]);
        let focus_ring = tokens.get(ColorRole::FocusRing);
        let on_accent = tokens.get(ColorRole::OnAccent);
        // 环与底色同为强调色:回退到 on_accent,且对比度达标。
        let accent = tokens.get(ColorRole::Accent);
        assert_eq!(tokens.focus_ring_color_for(Some(accent)), on_accent);
        assert!(contrast_ratio(on_accent, accent) >= FOCUS_RING_MIN_CONTRAST);
        // 危险色底色上环令牌不达标:同样回退。
        assert_eq!(
            tokens.focus_ring_color_for(Some(tokens.get(ColorRole::Danger))),
            on_accent
        );
        // 浅色背景上环令牌自己达标:保持不变。
        let background = tokens.get(ColorRole::Background);
        assert_eq!(tokens.focus_ring_color_for(Some(background)), focus_ring);
        assert!(contrast_ratio(focus_ring, background) >= FOCUS_RING_MIN_CONTRAST);
        // 没有背景:保持环令牌。
        assert_eq!(tokens.focus_ring_color_for(None), focus_ring);
    }

    #[test]
    fn contrast_ratio_matches_wcag_reference_pairs() {
        let black = [0, 0, 0, 255];
        let white = [255, 255, 255, 255];
        assert!((contrast_ratio(black, white) - 21.0).abs() < 0.01);
        assert!((contrast_ratio(white, white) - 1.0).abs() < f32::EPSILON);
        // 与参数顺序无关。
        let gray = [119, 119, 119, 255];
        assert!((contrast_ratio(gray, white) - contrast_ratio(white, gray)).abs() < f32::EPSILON);
    }
    #[test]
    fn apply_to_patches_requested_axis_and_keeps_others() {
        let variants = [
            EnvironmentSignal::TextScaleChanged(1.5),
            EnvironmentSignal::ContrastModeChanged(ContrastMode::High),
            EnvironmentSignal::ReducedMotionChanged(true),
            EnvironmentSignal::GlassOpacityChanged(0.2),
        ];
        for signal in variants {
            let mut env = AdaptiveEnvironment {
                platform: String::from("macos"),
                ..AdaptiveEnvironment::default()
            };
            signal.apply_to(&mut env).unwrap();
            assert_eq!(env.platform, "macos");
            match signal {
                EnvironmentSignal::TextScaleChanged(v) => assert_eq!(env.text_scale, v),
                EnvironmentSignal::ContrastModeChanged(v) => assert_eq!(env.contrast_mode, v),
                EnvironmentSignal::ReducedMotionChanged(v) => assert_eq!(env.reduced_motion, v),
                EnvironmentSignal::GlassOpacityChanged(v) => assert_eq!(env.glass_opacity, v),
            }
        }
    }

    #[test]
    fn apply_to_rejects_out_of_range_values_without_partial_write() {
        let mut env = AdaptiveEnvironment::default();
        let rejected = [
            EnvironmentSignal::TextScaleChanged(9.0),
            EnvironmentSignal::TextScaleChanged(f32::NAN),
            EnvironmentSignal::GlassOpacityChanged(1.5),
            EnvironmentSignal::GlassOpacityChanged(-0.1),
        ];
        for signal in rejected {
            assert!(signal.apply_to(&mut env).is_err());
        }
        assert_eq!(env.text_scale, 1.0);
        assert_eq!(env.glass_opacity, 0.6);
    }

    #[test]
    fn frame_stats_zero_gpu_time_means_unavailable() {
        // M8a:0 是「GPU 耗时不可用」哨兵值,与 raster_time_ns 正交。
        let stats = FrameStats {
            raster_time_ns: 1,
            draw_calls: 2,
            gpu_time_ns: 0,
        };
        assert_eq!(stats.gpu_time_ns, 0);
        assert_ne!(stats.raster_time_ns, stats.gpu_time_ns);
    }

    /// §6.2 显存水位:CPU 后端默认 `None`(GPU 后端才上报)。
    #[test]
    fn gpu_memory_defaults_to_none_for_cpu_backend() {
        struct CpuLike;
        impl RenderBackend for CpuLike {
            fn backend_kind(&self) -> BackendKind {
                BackendKind::VelloCpuHeadless
            }
            fn capabilities(&self) -> RenderCapabilities {
                RenderCapabilities {
                    supports_readback: true,
                    max_layers: 1,
                }
            }
            fn submit_frame(
                &mut self,
                _frame: &RecordedSceneFrame,
            ) -> Result<FrameStats, crate::FormaError> {
                unimplemented!()
            }
            fn readback_rgba(
                &mut self,
                _region: Option<Rect>,
            ) -> Result<PixelBuffer, crate::FormaError> {
                unimplemented!()
            }
            fn sample_luminance_stats(&self, _region: Rect) -> Option<LuminanceStats> {
                None
            }
        }
        assert!(CpuLike.gpu_memory_bytes().is_none());
    }

    #[test]
    fn glyph_run_scene_item_is_constructible_no_std() {
        let item = SceneItem::GlyphRun {
            run: GlyphRunData {
                font_id: 42,
                font_index: 0,
                font_size: 16.0,
                rgba: [10, 20, 30, 255],
                is_color: true,
                variations: alloc::vec![],
                glyphs: alloc::vec![
                    PositionedGlyph {
                        glyph_id: 7,
                        x: 12.0,
                        y: 24.0,
                    },
                    PositionedGlyph {
                        glyph_id: 8,
                        x: 20.0,
                        y: 24.0,
                    },
                ],
            },
            bounds: Rect {
                x: 12.0,
                y: 8.0,
                width: 18.0,
                height: 20.0,
            },
            clip: None,
        };
        match item {
            SceneItem::GlyphRun { run, bounds, clip } => {
                assert_eq!(run.font_id, 42);
                assert!(run.is_color);
                assert_eq!(run.glyphs.len(), 2);
                assert_eq!(bounds.width, 18.0);
                assert!(clip.is_none());
            }
            other => panic!("expected GlyphRun, got {other:?}"),
        }
    }

    #[test]
    fn key_modifiers_bitmask_roundtrips_all_four_bits() {
        let mods = KeyModifiers::from_bits(KeyModifiers::CTRL | KeyModifiers::SHIFT | 0xF0);
        assert_eq!(mods.bits(), KeyModifiers::CTRL | KeyModifiers::SHIFT);
        assert!(mods.contains(KeyModifiers::CTRL));
        assert!(mods.contains(KeyModifiers::SHIFT));
        assert!(!mods.contains(KeyModifiers::ALT));
        assert!(!mods.contains(KeyModifiers::META));
        let combined = mods | KeyModifiers::from_bits(KeyModifiers::ALT | KeyModifiers::META);
        assert_eq!(combined.bits(), KeyModifiers::ALL);
        assert!(KeyModifiers::default().is_empty());
        assert_eq!(PointerButton::default(), PointerButton::Primary);
    }

    #[test]
    fn touch_batch_caps_at_ten_points_without_panic() {
        let mut raw = Vec::new();
        for id in 0..12u32 {
            raw.push(TouchPoint {
                id,
                x: id as f32 * 10.0,
                y: id as f32 * 5.0,
                pressure: 0.5,
            });
        }
        let batch = TouchBatch::from_slice(&raw);
        assert_eq!(batch.len(), MAX_TOUCH_POINTS);
        assert_eq!(batch.get(0).map(|p| p.id), Some(0));
        assert_eq!(batch.get(9).map(|p| p.id), Some(9));
        assert_eq!(batch.get(10), None);
        assert_eq!(batch.to_vec().len(), 10);
    }

    #[test]
    fn clipboard_validation_allows_4mib_and_rejects_oversized_payload() {
        let ok = "a".repeat(MAX_CLIPBOARD_BYTES);
        assert!(validate_clipboard_text(&ok).is_ok());
        let too_big = "a".repeat(MAX_CLIPBOARD_BYTES + 1);
        assert!(matches!(
            validate_clipboard_text(&too_big),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn default_open_file_dialog_returns_capability_denied() {
        struct HeadlessBridge;
        impl OsShellBridge for HeadlessBridge {
            fn sync_window_chrome(&self, _spec: &WindowChromeSpec) {}
            fn attach_compositor_backdrop(
                &self,
                _region: Rect,
                _radius: f32,
                _material: NativeBackdrop,
            ) -> bool {
                false
            }
            fn sync_global_menu_bar(&self, _commands: &CommandTree) {}
            fn open_native_file_picker(&self, _req: FilePickerRequest) -> PickerFuture {
                PickerFuture { request_id: 0 }
            }
            fn update_ime_caret_rect(&self, _rect: Rect) {}
            fn push_accesskit_update(&self, _update: &AccessKitTreeUpdate) {}
            fn subscribe_environment_signals(&self, _sink: EnvSignalSink) {}
        }

        let mut bridge = HeadlessBridge;
        let req = FileDialogRequest {
            title: String::from("Open"),
            allow_multiple: false,
            extensions: alloc::vec![String::from("rs")],
        };
        assert!(matches!(
            bridge.open_file_dialog(&req),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }

    #[test]
    fn clipboard_payload_validation_checks_text_html_image_and_uris() {
        let ok_text = "a".repeat(MAX_CLIPBOARD_BYTES);
        let ok_img = ImageBuffer::new(2, 2, alloc::vec![255u8; 16]);
        let ok_uris: Vec<String> = (0..MAX_CLIPBOARD_FILE_URIS)
            .map(|i| alloc::format!("file:///tmp/f{i}.txt"))
            .collect();
        let valid = ClipboardPayload {
            plain_text: Some(ok_text.clone()),
            html: Some(ok_text),
            image_rgba: Some(ok_img.clone()),
            file_uris: ok_uris.clone(),
        };
        assert!(!valid.is_empty());
        assert!(validate_clipboard_payload(&valid).is_ok());

        let too_big_text = ClipboardPayload {
            plain_text: Some("x".repeat(MAX_CLIPBOARD_BYTES + 1)),
            ..ClipboardPayload::default()
        };
        assert!(matches!(
            too_big_text.validate(),
            Err(FormaError::InvalidOperation { .. })
        ));

        let too_big_html = ClipboardPayload {
            html: Some("h".repeat(MAX_CLIPBOARD_BYTES + 1)),
            ..ClipboardPayload::default()
        };
        assert!(matches!(
            too_big_html.validate(),
            Err(FormaError::InvalidOperation { .. })
        ));

        let zero_img = ClipboardPayload {
            image_rgba: Some(ImageBuffer::new(0, 4, alloc::vec![])),
            ..ClipboardPayload::default()
        };
        assert!(matches!(
            zero_img.validate(),
            Err(FormaError::InvalidOperation { .. })
        ));

        let dim_img = ClipboardPayload {
            image_rgba: Some(ImageBuffer::new(
                MAX_CLIPBOARD_IMAGE_DIM + 1,
                1,
                alloc::vec![0u8; 4],
            )),
            ..ClipboardPayload::default()
        };
        assert!(matches!(
            dim_img.validate(),
            Err(FormaError::InvalidOperation { .. })
        ));

        let mismatch_img = ClipboardPayload {
            image_rgba: Some(ImageBuffer::new(2, 2, alloc::vec![0u8; 12])),
            ..ClipboardPayload::default()
        };
        assert!(matches!(
            mismatch_img.validate(),
            Err(FormaError::InvalidOperation { .. })
        ));

        let mut too_many_uris = ok_uris;
        too_many_uris.push(String::from("file:///tmp/overflow.txt"));
        assert!(matches!(
            (ClipboardPayload {
                file_uris: too_many_uris,
                ..ClipboardPayload::default()
            })
            .validate(),
            Err(FormaError::InvalidOperation { .. })
        ));

        let bad_uri_ctrl = ClipboardPayload {
            file_uris: alloc::vec![String::from("file:///tmp/a\0b.txt")],
            ..ClipboardPayload::default()
        };
        assert!(matches!(
            bad_uri_ctrl.validate(),
            Err(FormaError::InvalidOperation { .. })
        ));

        let bad_enter = DragDropEvent::Enter(
            alloc::vec![String::from("file:///tmp/a.txt")],
            f32::NAN,
            10.0,
        );
        assert!(matches!(
            bad_enter.validate(),
            Err(FormaError::InvalidOperation { .. })
        ));
        let bad_over = DragDropEvent::Over(1.0, f32::INFINITY);
        assert!(matches!(
            bad_over.validate(),
            Err(FormaError::InvalidOperation { .. })
        ));
        let good_drop = DragDropEvent::Drop(ClipboardPayload::from_plain_text("ok"), 10.0, 20.0);
        assert!(good_drop.validate().is_ok());
        assert!(DragDropEvent::Leave.validate().is_ok());
        assert!(ClipboardPayload::default().is_empty());
        assert_eq!(MAX_CLIPBOARD_HTML_WIRE_BYTES, MAX_CLIPBOARD_BYTES + 4096);
        assert_eq!(
            MAX_CLIPBOARD_IMAGE_WIRE_BYTES,
            MAX_CLIPBOARD_IMAGE_BYTES + 64 * 1024
        );
    }

    #[test]
    fn fold_posture_validate_and_effective_hinge_rect_rules() {
        let valid_zero = FoldPosture {
            is_foldable: true,
            state: FoldState::HalfOpened,
            hinge_rect: Some(Rect {
                x: -0.0,
                y: 0.0,
                width: -0.0,
                height: 800.0,
            }),
        };
        assert!(valid_zero.validate().is_ok());
        assert_eq!(valid_zero.canonicalized().hinge_rect, None);
        assert_eq!(valid_zero.effective_hinge_rect(800.0, 800.0), None);

        let valid_hinge = FoldPosture {
            is_foldable: true,
            state: FoldState::HalfOpened,
            hinge_rect: Some(Rect {
                x: 390.0,
                y: -0.0,
                width: 20.0,
                height: 800.0,
            }),
        };
        let eff = valid_hinge.effective_hinge_rect(800.0, 800.0).unwrap();
        assert_eq!(eff.x, 390.0);
        assert_eq!(eff.y.to_bits(), 0.0_f32.to_bits());
        assert_eq!(eff.width, 20.0);
        assert_eq!(eff.height, 800.0);

        // Non-foldable or Closed ignores hinge rect.
        let closed = FoldPosture {
            state: FoldState::Closed,
            ..valid_hinge
        };
        assert_eq!(closed.effective_hinge_rect(800.0, 800.0), None);
        let non_foldable = FoldPosture {
            is_foldable: false,
            ..valid_hinge
        };
        assert_eq!(non_foldable.effective_hinge_rect(800.0, 800.0), None);

        // Near-full-viewport degenerate hinge within 0.5px on both axes returns None.
        let near_full = FoldPosture {
            is_foldable: true,
            state: FoldState::HalfOpened,
            hinge_rect: Some(Rect {
                x: 0.0,
                y: 0.0,
                width: 800.0,
                height: 799.6,
            }),
        };
        assert_eq!(near_full.effective_hinge_rect(800.0, 800.0), None);

        // Negative width or non-finite coords fail validate() and return None.
        for bad in [
            Rect {
                x: 0.0,
                y: 0.0,
                width: -1.0,
                height: 10.0,
            },
            Rect {
                x: f32::NAN,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: f32::INFINITY,
            },
        ] {
            let p = FoldPosture {
                is_foldable: true,
                state: FoldState::HalfOpened,
                hinge_rect: Some(bad),
            };
            assert!(matches!(
                p.validate(),
                Err(FormaError::InvalidOperation { .. })
            ));
            assert_eq!(p.effective_hinge_rect(800.0, 800.0), None);
        }

        // Disjoint hinge returns None.
        let disjoint = FoldPosture {
            is_foldable: true,
            state: FoldState::HalfOpened,
            hinge_rect: Some(Rect {
                x: 900.0,
                y: 0.0,
                width: 20.0,
                height: 800.0,
            }),
        };
        assert_eq!(disjoint.effective_hinge_rect(800.0, 800.0), None);
    }

    #[test]
    fn native_view_occluding_hit_test_and_clipped_off_view() {
        let low = NativeViewSlot {
            view_id: NativeViewId {
                index: 0,
                generation: 1,
            },
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 200.0,
                height: 200.0,
            },
            clip_radius: 12.0,
            clip_rect: None,
            z_order: 0,
            occluding_rects: Vec::new(),
        };
        let high = NativeViewSlot {
            view_id: NativeViewId {
                index: 1,
                generation: 1,
            },
            rect: Rect {
                x: 20.0,
                y: 20.0,
                width: 120.0,
                height: 120.0,
            },
            clip_radius: 16.0,
            clip_rect: Some(Rect {
                x: 20.0,
                y: 60.0,
                width: 120.0,
                height: 100.0,
            }),
            z_order: 10,
            occluding_rects: alloc::vec![Rect {
                x: 60.0,
                y: 80.0,
                width: 40.0,
                height: 30.0,
            }],
        };
        // Occluded point on higher slot must not leak through to lower slot.
        assert_eq!(
            hit_test_native_views(&[low.clone(), high.clone()], 75.0, 90.0),
            NativeViewHitResult::OccludedByUi
        );
        // Unoccluded visible region on higher slot hits high.
        assert_eq!(
            hit_test_native_views(&[low.clone(), high.clone()], 50.0, 90.0),
            NativeViewHitResult::NativeView(high.view_id)
        );
        // Top-clipped edge of high (y=30 < clip.y=60) falls through to low.
        assert_eq!(
            hit_test_native_views(&[low.clone(), high.clone()], 50.0, 30.0),
            NativeViewHitResult::NativeView(low.view_id)
        );
        // Bottom-left rounded corner (anchored to slot.rect, not clip_rect) is cut off.
        assert_eq!(
            hit_test_native_views(core::slice::from_ref(&high), 21.0, 139.0),
            NativeViewHitResult::Miss
        );
        // Fully clipped/scrolled-off view intercepts zero clicks.
        let scrolled_off = NativeViewSlot {
            clip_rect: Some(Rect {
                x: 500.0,
                y: 500.0,
                width: 100.0,
                height: 100.0,
            }),
            ..high.clone()
        };
        assert_eq!(
            hit_test_native_views(&[scrolled_off], 50.0, 90.0),
            NativeViewHitResult::Miss
        );
        // Equal z_order tie breaks by later slice index.
        let tie_b = NativeViewSlot {
            view_id: NativeViewId {
                index: 2,
                generation: 1,
            },
            z_order: 0,
            ..low.clone()
        };
        assert_eq!(
            hit_test_native_views(&[low, tie_b], 100.0, 100.0),
            NativeViewHitResult::NativeView(NativeViewId {
                index: 2,
                generation: 1,
            })
        );
        // Non-finite coordinates and zero-area rects miss cleanly.
        assert_eq!(
            hit_test_native_views(core::slice::from_ref(&high), f32::NAN, 90.0),
            NativeViewHitResult::Miss
        );
        assert_eq!(
            hit_test_native_views(&[high], 50.0, f32::INFINITY),
            NativeViewHitResult::Miss
        );
    }

    #[test]
    fn native_view_arena_rejects_stale_zero_and_retires_saturated_slot() {
        let mut arena = NativeViewArena::new();
        assert_eq!(arena.live_count(), 0);
        let zero = NativeViewId {
            index: 0,
            generation: 0,
        };
        assert!(!arena.is_live(zero));
        assert!(matches!(arena.release(zero), Err(FormaError::StaleNode)));

        let id1 = arena.allocate().unwrap();
        assert_eq!(id1.generation, 1);
        assert!(arena.is_live(id1));
        assert_eq!(arena.live_count(), 1);
        arena.release(id1).unwrap();
        assert!(!arena.is_live(id1));
        assert_eq!(arena.live_count(), 0);
        assert!(matches!(arena.release(id1), Err(FormaError::StaleNode)));

        let id2 = arena.allocate().unwrap();
        assert_eq!(id2.index, id1.index);
        assert_eq!(id2.generation, 2);
        assert!(!arena.is_live(id1));
        assert!(arena.is_live(id2));

        // Simulate saturated generation u32::MAX: releasing retires slot instead of wrapping to 0.
        arena.generations[id2.index as usize] = u32::MAX;
        arena.slots[id2.index as usize] = Some(u32::MAX);
        let saturated = NativeViewId {
            index: id2.index,
            generation: u32::MAX,
        };
        arena.release(saturated).unwrap();
        let fresh = arena.allocate().unwrap();
        assert_ne!(fresh.index, saturated.index);
        assert_eq!(fresh.generation, 1);
    }

    #[test]
    fn video_texture_zero_cpu_readback_counters() {
        let counters = ExternalTextureCounters::new();
        counters.record_gpu_import();
        counters.record_gpu_import();
        let probe = counters.snapshot();
        assert_eq!(probe.gpu_imports, 2);
        assert_eq!(probe.read_pixels_calls, 0);
        assert_eq!(probe.cpu_memcpy_bytes, 0);

        counters.record_readback(4096);
        counters.record_memcpy(1024);
        let after = counters.snapshot();
        assert_eq!(after.read_pixels_calls, 1);
        assert_eq!(after.cpu_memcpy_bytes, 5120);
        assert_eq!(after.gpu_imports, 2);
    }
}
