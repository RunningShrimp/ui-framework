//! 集合与滚动无头状态机(ADR-021 Tier 1):
//! `PaginationState`、`VirtualWindowState`、`DragDropState`。

use alloc::vec;
use alloc::vec::Vec;
use forma_kernel::NodeId;

/// Shrink ratio relative to `prev_val` at which a Fenwick bucket covering multiple
/// rows may have lost low significand bits during prior addition, triggering `rebuild()`.
const CANCEL_SHRINK_RATIO: f64 = 1e-6;
/// Minimum prior bucket sum multiple of `max(new_h, default_height)` before a
/// multi-row bucket shrinkage triggers `rebuild()` (catches `1e16 -> 40.0` and
/// `1e12 -> 40.0` without spurious rebuilds on e.g. `50_000.0 -> 0.0`).
const CANCEL_ABS_MULTIPLE: f64 = 1_000_000.0;

#[inline]
const fn lowbit(i: usize) -> usize {
    i & i.wrapping_neg()
}

/// `O(log N)` variable-height prefix-sum index backed by a 1-indexed Fenwick tree
/// (`SPEC-V4-05-R3`).
///
/// Stores raw `values` alongside `tree` so `set_height` updates strictly by
/// `delta = new_h - old_h` (preventing repeated-resize drift) and triggers an
/// exact `O(N)` rebuild on extreme multi-row downward shrinkage (preventing
/// catastrophic floating-point cancellation).
#[derive(Clone, Debug, PartialEq)]
pub struct FenwickHeights {
    values: Vec<f64>,
    tree: Vec<f64>,
    default_height: f64,
}

impl FenwickHeights {
    /// Creates a new height index of length `len`, initialized to `default_height`.
    ///
    /// Non-finite or non-positive `default_height` values are sanitized to `1.0`.
    #[must_use]
    pub fn new(len: usize, default_height: f64) -> Self {
        let def = if default_height.is_finite() && default_height > 0.0 {
            default_height
        } else {
            1.0
        };
        let mut this = Self {
            values: vec![def; len],
            tree: vec![0.0; len.saturating_add(1)],
            default_height: def,
        };
        this.rebuild();
        this
    }

    /// Number of indexed rows.
    #[must_use]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Returns `true` when there are no indexed rows.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Sanitized default row height used when growing the index.
    #[must_use]
    pub fn default_height(&self) -> f64 {
        self.default_height
    }

    /// Raw height for `index`, or `0.0` if out of bounds.
    #[must_use]
    pub fn height(&self, index: usize) -> f64 {
        self.values.get(index).copied().unwrap_or(0.0)
    }

    /// Total height of all rows in `O(log N)`.
    #[must_use]
    pub fn total_height(&self) -> f64 {
        self.prefix_sum(self.values.len())
    }

    /// Updates row `index` to `height` using delta propagation (`O(log N)` amortized).
    ///
    /// Ignores out-of-bounds indices, negative heights, and non-finite inputs; `0.0`
    /// is permitted for collapsed rows. Triggers an exact `O(N)` rebuild only on
    /// extreme multi-row cancellation or floating-point overflow rollback.
    pub fn set_height(&mut self, index: usize, height: f64) {
        let _ = self.set_height_inner(index, height);
    }

    fn set_height_inner(&mut self, index: usize, height: f64) -> bool {
        let Some(raw) = self.values.get_mut(index) else {
            return false;
        };
        if !height.is_finite() || height < 0.0 {
            return false;
        }
        let old_h = *raw;
        let delta = height - old_h;
        if delta == 0.0 {
            return false;
        }
        *raw = height;

        let n = self.values.len();
        let mut i = index.saturating_add(1);
        let mut needs_rebuild = false;
        while i <= n {
            let lb = lowbit(i);
            if let Some(slot) = self.tree.get_mut(i) {
                if lb == 1 {
                    // Single-row buckets carry no sibling bits, so overwrite directly
                    // and skip cancellation checks to avoid spurious rebuilds on collapse.
                    *slot = height;
                } else {
                    let prev = *slot;
                    let next = prev + delta;
                    if !next.is_finite() {
                        if let Some(revert) = self.values.get_mut(index) {
                            *revert = old_h;
                        }
                        self.rebuild();
                        return true;
                    }
                    *slot = next;
                    if delta < 0.0
                        && prev > 0.0
                        && prev > height.max(self.default_height) * CANCEL_ABS_MULTIPLE
                        && next.abs() < prev * CANCEL_SHRINK_RATIO
                    {
                        needs_rebuild = true;
                    }
                }
            }
            if lb == 0 {
                break;
            }
            i = i.saturating_add(lb);
        }
        if needs_rebuild {
            self.rebuild();
            return true;
        }
        false
    }

    /// Prefix sum over rows `0..count.min(self.len())` in `O(log N)`.
    #[must_use]
    pub fn prefix_sum(&self, count: usize) -> f64 {
        let mut i = count.min(self.values.len());
        let mut sum = 0.0_f64;
        while i > 0 {
            if let Some(&v) = self.tree.get(i) {
                sum += v;
            }
            i -= lowbit(i);
        }
        sum.max(0.0)
    }

    /// First row index covering `scroll_y` (`prefix_sum(i) <= scroll_y < prefix_sum(i + 1)`)
    /// in `O(log N)`.
    ///
    /// Returns `0` for empty lists, `NaN`, or `scroll_y <= 0.0`, and `len - 1` for
    /// `+Inf` or offsets at/beyond `total_height()`.
    #[must_use]
    pub fn find_offset(&self, scroll_y: f64) -> usize {
        self.find_offset_with(scroll_y, true)
    }

    pub(crate) fn find_offset_strict(&self, y: f64) -> usize {
        self.find_offset_with(y, false)
    }

    fn find_offset_with(&self, y: f64, inclusive: bool) -> usize {
        let n = self.values.len();
        if n == 0 || y.is_nan() || y <= 0.0 {
            return 0;
        }
        if y.is_infinite() {
            return n - 1;
        }
        let mut pos = 0_usize;
        let mut sum = 0.0_f64;
        let mut bit = 1_usize << (usize::BITS - 1 - n.leading_zeros());
        while bit > 0 {
            let next = pos.saturating_add(bit);
            if next <= n
                && let Some(&bucket) = self.tree.get(next)
            {
                let candidate = sum + bucket;
                let advance = if inclusive {
                    candidate <= y
                } else {
                    candidate < y
                };
                if advance {
                    pos = next;
                    sum = candidate;
                }
            }
            bit >>= 1;
        }
        pos.min(n - 1)
    }

    /// Resizes the index (`O(1)` shrink, `O(k log N)` small grow, `O(N)` large grow).
    pub fn resize(&mut self, new_len: usize) {
        let old_len = self.values.len();
        if new_len == old_len {
            return;
        }
        if new_len < old_len {
            self.values.truncate(new_len);
            self.tree.truncate(new_len.saturating_add(1));
            return;
        }
        let added = new_len - old_len;
        self.values.resize(new_len, self.default_height);
        self.tree.resize(new_len.saturating_add(1), 0.0);
        if old_len == 0 || added > old_len {
            self.rebuild();
            return;
        }
        // Compute new buckets bottom-up from existing subtrees with zero subtractions.
        for idx in (old_len + 1)..=new_len {
            let start = idx - lowbit(idx);
            let mut sum = self.default_height;
            let mut j = idx - 1;
            while j > start {
                if let Some(&v) = self.tree.get(j) {
                    sum += v;
                }
                j -= lowbit(j);
            }
            if let Some(slot) = self.tree.get_mut(idx) {
                *slot = sum;
            }
        }
    }

    /// Rebuilds the Fenwick tree exactly from `values` in `O(N)`.
    pub fn rebuild(&mut self) {
        let n = self.values.len();
        let target_len = n.saturating_add(1);
        if self.tree.len() != target_len {
            self.tree.resize(target_len, 0.0);
        }
        if let Some(zero) = self.tree.get_mut(0) {
            *zero = 0.0;
        }
        for (idx, &val) in self.values.iter().enumerate() {
            if let Some(slot) = self.tree.get_mut(idx + 1) {
                *slot = val;
            }
        }
        for i in 1..=n {
            let p = i.saturating_add(lowbit(i));
            if p <= n {
                let cur = self.tree.get(i).copied().unwrap_or(0.0);
                if let Some(parent) = self.tree.get_mut(p) {
                    *parent += cur;
                }
            }
        }
    }
}

/// Active binding pairing a recycled `NodeId` slot with its current logical item index
/// (`SPEC-V4-05-R3`).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct RecycledSlot {
    /// Logical row index currently occupying `node`.
    pub item_index: usize,
    /// Recycled stable `NodeId` handle assigned to `item_index`.
    pub node: NodeId,
}

/// Clamps a sticky section header's content-space `y` offset (`SPEC-V4-05-R3`) using
/// CSS `clamp(min, preferred, max)` semantics: `max(section_y, min(scroll_y, next_section_y - header_h))`.
///
/// Allows `scroll_y = ±∞` to clamp cleanly to `[section_y, max_y]`; never panics on
/// `NaN`, inverted bounds (`header_h > section_height` or `next_section_y < section_y`),
/// or non-finite geometry.
#[must_use]
pub fn clamp_sticky_header_y(
    section_y: f32,
    scroll_y: f32,
    next_section_y: f32,
    header_h: f32,
) -> f32 {
    if !section_y.is_finite() {
        return 0.0;
    }
    let safe_h = if header_h.is_finite() {
        header_h.max(0.0)
    } else {
        0.0
    };
    let safe_scroll = if scroll_y.is_nan() {
        section_y
    } else {
        scroll_y
    };
    let safe_next = if next_section_y.is_finite() {
        next_section_y
    } else {
        section_y
    };
    let max_y = (safe_next - safe_h).max(section_y);
    safe_scroll.clamp(section_y, max_y)
}

/// 分页控件无头状态机(1-indexed 对外语义,0-indexed 切片区间)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PaginationState {
    total_items: usize,
    page_size: usize,
    current_page: usize,
}

impl PaginationState {
    /// 新建分页状态(`page_size` 至少为 1,`current_page` 从 1 开始)。
    #[must_use]
    pub fn new(total_items: usize, page_size: usize) -> Self {
        Self {
            total_items,
            page_size: page_size.max(1),
            current_page: 1,
        }
    }

    /// 总条数。
    #[must_use]
    pub fn total_items(&self) -> usize {
        self.total_items
    }

    /// 每页条数。
    #[must_use]
    pub fn page_size(&self) -> usize {
        self.page_size
    }

    /// 总页数(空集合至少 1 页)。
    #[must_use]
    pub fn total_pages(&self) -> usize {
        self.total_items.div_ceil(self.page_size).max(1)
    }

    /// 当前页码(1-indexed)。
    #[must_use]
    pub fn current_page(&self) -> usize {
        self.current_page
    }

    /// 当前页数据切片下标 `[start, end)`(0-indexed)。
    #[must_use]
    pub fn slice_range(&self) -> (usize, usize) {
        let start = (self.current_page.saturating_sub(1)).saturating_mul(self.page_size);
        let start = start.min(self.total_items);
        let end = start.saturating_add(self.page_size).min(self.total_items);
        (start, end)
    }

    /// 更新总条数并重新钳制当前页码。
    pub fn set_total_items(&mut self, total_items: usize) {
        self.total_items = total_items;
        self.current_page = self.current_page.clamp(1, self.total_pages());
    }

    /// 更新每页条数并重新钳制当前页码。
    pub fn set_page_size(&mut self, page_size: usize) {
        self.page_size = page_size.max(1);
        self.current_page = self.current_page.clamp(1, self.total_pages());
    }

    /// 跳转到指定页(1-indexed,越界钳制);返回是否变化。
    pub fn go_to(&mut self, page: usize) -> bool {
        let next = page.clamp(1, self.total_pages());
        if next == self.current_page {
            return false;
        }
        self.current_page = next;
        true
    }

    /// 下一页;返回是否变化。
    pub fn next_page(&mut self) -> bool {
        self.go_to(self.current_page.saturating_add(1))
    }

    /// 上一页;返回是否变化。
    pub fn prev_page(&mut self) -> bool {
        self.go_to(self.current_page.saturating_sub(1))
    }
}

/// 虚拟滚动锚定策略(ADR-021:支持正向列表与日志/对话底部粘滞)。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum VirtualAnchor {
    /// 正向顶部锚定(`DataTable` / 常规长列表)。
    #[default]
    Top,
    /// 底部粘滞锚定(`LogViewer` / `ChatList`,新项追加时保持贴底)。
    BottomSticky,
}

/// 虚拟化可见窗口快照(纯数值,无借用)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct VirtualWindow {
    /// 首个渲染项下标(含过扫描)。
    pub start: usize,
    /// 末个渲染项下标(不含,含过扫描)。
    pub end: usize,
    /// 顶部占位高度(dp)。
    pub top_spacer: f32,
    /// 底部占位高度(dp)。
    pub bottom_spacer: f32,
    /// 估算总内容高度(dp)。
    pub total_height: f32,
}

/// 通用虚拟滚动窗口状态机(支持等高估算 + 变高行缓存 + 正/反向锚定)。
#[derive(Clone, Debug)]
pub struct VirtualWindowState {
    item_count: usize,
    estimated_height: f32,
    viewport_height: f32,
    overscan: usize,
    scroll_offset: f32,
    anchor: VirtualAnchor,
    sticky_to_bottom: bool,
    heights: Option<FenwickHeights>,
    /// Sorted ascending and contiguous across the last reconciled window `start..end`.
    active_slots: Vec<RecycledSlot>,
    /// Released `NodeId` handles waiting to be reused on entering rows.
    free_slots: Vec<NodeId>,
    /// Monotonic counter for synthetic slot handles when `reconcile_slots` is used.
    next_slot_index: u32,
}

impl VirtualWindowState {
    /// 新建虚拟窗口状态机。
    #[must_use]
    pub fn new(item_count: usize, estimated_height: f32, viewport_height: f32) -> Self {
        Self {
            item_count,
            estimated_height: if estimated_height.is_finite() {
                estimated_height.max(1.0)
            } else {
                1.0
            },
            viewport_height: if viewport_height.is_finite() {
                viewport_height.max(0.0)
            } else {
                0.0
            },
            overscan: 2,
            scroll_offset: 0.0,
            anchor: VirtualAnchor::Top,
            sticky_to_bottom: false,
            heights: None,
            active_slots: Vec::new(),
            free_slots: Vec::new(),
            next_slot_index: 0,
        }
    }

    /// 设置锚定策略(`BottomSticky` 默认启用贴底尾随)。
    #[must_use]
    pub fn with_anchor(mut self, anchor: VirtualAnchor) -> Self {
        self.anchor = anchor;
        self.sticky_to_bottom = anchor == VirtualAnchor::BottomSticky;
        if self.sticky_to_bottom {
            self.scroll_offset = self.max_scroll();
        }
        self
    }

    /// 设置前后过扫描行数。
    #[must_use]
    pub fn with_overscan(mut self, overscan: usize) -> Self {
        self.overscan = overscan;
        self
    }

    /// 当前项数。
    #[must_use]
    pub fn item_count(&self) -> usize {
        self.item_count
    }

    /// 当前锚定策略。
    #[must_use]
    pub fn anchor(&self) -> VirtualAnchor {
        self.anchor
    }

    /// 当前是否处于贴底粘滞状态。
    #[must_use]
    pub fn is_stuck_to_bottom(&self) -> bool {
        self.sticky_to_bottom
    }

    /// 当前滚动偏移(dp)。
    #[must_use]
    pub fn scroll_offset(&self) -> f32 {
        self.scroll_offset
    }

    /// 某项有效高度(优先取实测缓存,否则取估算值)。
    #[must_use]
    pub fn item_height(&self, index: usize) -> f32 {
        if index >= self.item_count {
            return self.estimated_height;
        }
        match &self.heights {
            Some(h) => h.height(index) as f32,
            None => self.estimated_height,
        }
    }

    /// 记录变高行实测高度(有限正值),若此前贴底则自动维持贴底。
    pub fn record_height(&mut self, index: usize, height: f32) {
        if index >= self.item_count || !height.is_finite() || height <= 0.0 {
            return;
        }
        // Keep uniform-height lists lazy (`heights: None`, O(1) memory & clone).
        if self.heights.is_none() && f64::from(height) == f64::from(self.estimated_height) {
            return;
        }
        let est = f64::from(self.estimated_height);
        let heights = self
            .heights
            .get_or_insert_with(|| FenwickHeights::new(self.item_count, est));
        heights.set_height(index, f64::from(height));
        if self.sticky_to_bottom {
            self.scroll_offset = self.max_scroll();
        } else {
            self.scroll_offset = self.scroll_offset.clamp(0.0, self.max_scroll());
        }
    }

    /// 更新总行数(移除越界缓存并回收越界槽位);`BottomSticky` 且当前贴底时自动滚动到新底部。
    pub fn set_item_count(&mut self, item_count: usize) {
        self.item_count = item_count;
        if item_count == 0 {
            self.heights = None;
        } else if let Some(h) = &mut self.heights {
            h.resize(item_count);
        }
        self.recycle_slots_after(item_count);
        if self.anchor == VirtualAnchor::BottomSticky && self.sticky_to_bottom {
            self.scroll_offset = self.max_scroll();
        } else {
            self.scroll_offset = self.scroll_offset.clamp(0.0, self.max_scroll());
        }
    }

    /// 更新视口高度。
    pub fn set_viewport_height(&mut self, viewport_height: f32) {
        self.viewport_height = if viewport_height.is_finite() {
            viewport_height.max(0.0)
        } else {
            0.0
        };
        if self.anchor == VirtualAnchor::BottomSticky && self.sticky_to_bottom {
            self.scroll_offset = self.max_scroll();
        } else {
            self.scroll_offset = self.scroll_offset.clamp(0.0, self.max_scroll());
        }
    }

    fn total_height_f64(&self) -> f64 {
        match &self.heights {
            Some(h) => h.total_height(),
            None => (self.item_count as f64 * f64::from(self.estimated_height)).max(0.0),
        }
    }

    fn offset_of_f64(&self, index: usize) -> f64 {
        let clamped = index.min(self.item_count);
        match &self.heights {
            Some(h) => h.prefix_sum(clamped),
            None => (clamped as f64 * f64::from(self.estimated_height)).max(0.0),
        }
    }

    /// 估算总高度(dp)。
    #[must_use]
    pub fn total_height(&self) -> f32 {
        self.total_height_f64() as f32
    }

    /// 最大滚动偏移(dp)。
    #[must_use]
    pub fn max_scroll(&self) -> f32 {
        (self.total_height() - self.viewport_height).max(0.0)
    }

    /// 设置滚动偏移(dp,自动钳制);`BottomSticky` 模式下若用户上滑离开底部则解除粘滞,
    /// 回到底部阈值(≤1dp)内恢复粘滞。
    pub fn set_scroll_offset(&mut self, offset: f32) {
        if !offset.is_finite() {
            return;
        }
        let max_s = self.max_scroll();
        self.scroll_offset = offset.clamp(0.0, max_s);
        if self.anchor == VirtualAnchor::BottomSticky {
            self.sticky_to_bottom = (max_s - self.scroll_offset) <= 1.0;
        }
    }

    /// 强制滚动到底部并恢复粘滞态(用于日志“回到最新”按钮)。
    pub fn scroll_to_bottom(&mut self) {
        self.scroll_offset = self.max_scroll();
        if self.anchor == VirtualAnchor::BottomSticky {
            self.sticky_to_bottom = true;
        }
    }

    /// 计算第 `index` 项顶部偏移(等高 O(1),变高由 `FenwickHeights` 提供 O(log N))。
    #[must_use]
    pub fn offset_of(&self, index: usize) -> f32 {
        self.offset_of_f64(index) as f32
    }

    /// 计算当前可见窗口(等高 O(1),变高由 `FenwickHeights` 二分抬升提供 O(log N))。
    #[must_use]
    pub fn window(&self) -> VirtualWindow {
        if self.item_count == 0 {
            return VirtualWindow {
                start: 0,
                end: 0,
                top_spacer: 0.0,
                bottom_spacer: 0.0,
                total_height: 0.0,
            };
        }
        let total_f64 = self.total_height_f64();
        let top = f64::from(self.scroll_offset);
        let bottom = top + f64::from(self.viewport_height);

        let (first_vis, last_vis) = match &self.heights {
            None => {
                let top_f32 = self.scroll_offset;
                let bottom_f32 = top_f32 + self.viewport_height;
                let first =
                    crate::math::floor_f32(top_f32 / self.estimated_height).max(0.0) as usize;
                let last =
                    crate::math::ceil_f32(bottom_f32 / self.estimated_height).max(0.0) as usize;
                (
                    first.min(self.item_count),
                    last.clamp(first.min(self.item_count), self.item_count),
                )
            }
            Some(h) => {
                let first_vis = h.find_offset(top);
                let last_vis = if bottom <= 0.0 {
                    first_vis
                } else {
                    h.find_offset_strict(bottom)
                        .saturating_add(1)
                        .min(self.item_count)
                };
                (first_vis, last_vis.max(first_vis).min(self.item_count))
            }
        };

        let start = first_vis.saturating_sub(self.overscan);
        let end = last_vis.saturating_add(self.overscan).min(self.item_count);
        let top_spacer = self.offset_of_f64(start) as f32;
        let end_offset = self.offset_of_f64(end);
        let bottom_spacer = (total_f64 - end_offset).max(0.0) as f32;

        VirtualWindow {
            start,
            end,
            top_spacer,
            bottom_spacer,
            total_height: total_f64 as f32,
        }
    }

    fn recycle_slots_after(&mut self, item_count: usize) {
        let free = &mut self.free_slots;
        self.active_slots.retain(|slot| {
            if slot.item_index < item_count {
                true
            } else {
                free.push(slot.node);
                false
            }
        });
    }

    /// Reconciles the recycled `NodeId` slot pool against the current window (`SPEC-V4-05-R3`).
    ///
    /// Mints synthetic pool slots (`generation = 0`) only when `free_slots` is empty.
    /// Engine callers backed by a `FrameEngine` MUST use [`Self::reconcile_slots_with`]
    /// so handles carry real arena generations.
    pub fn reconcile_slots(&mut self) -> Vec<RecycledSlot> {
        let mut next_index = self.next_slot_index;
        let slots = self.reconcile_slots_with(|_| {
            let node = NodeId {
                index: next_index,
                generation: 0,
            };
            next_index = next_index.saturating_add(1);
            node
        });
        self.next_slot_index = next_index;
        slots
    }

    /// Reconciles the recycled slot pool against the current window, calling `alloc_node`
    /// only when no free recycled handle is available (`O(log N + W)`).
    ///
    /// Stationary rows keep their exact original `NodeId`.
    pub fn reconcile_slots_with(
        &mut self,
        mut alloc_node: impl FnMut(usize) -> NodeId,
    ) -> Vec<RecycledSlot> {
        let win = self.window();
        let free = &mut self.free_slots;
        self.active_slots.retain(|slot| {
            if slot.item_index >= win.start && slot.item_index < win.end {
                true
            } else {
                free.push(slot.node);
                false
            }
        });
        if win.start >= win.end {
            return Vec::new();
        }
        let (kept_start, kept_end) = match (self.active_slots.first(), self.active_slots.last()) {
            (Some(first), Some(last)) => (first.item_index, last.item_index.saturating_add(1)),
            _ => (win.start, win.start),
        };
        for idx in kept_end..win.end {
            let node = self.free_slots.pop().unwrap_or_else(|| alloc_node(idx));
            self.active_slots.push(RecycledSlot {
                item_index: idx,
                node,
            });
        }
        let prefix_len = kept_start.saturating_sub(win.start);
        for idx in win.start..kept_start {
            let node = self.free_slots.pop().unwrap_or_else(|| alloc_node(idx));
            self.active_slots.push(RecycledSlot {
                item_index: idx,
                node,
            });
        }
        if prefix_len > 0 {
            self.active_slots.rotate_right(prefix_len);
        }
        self.active_slots.clone()
    }

    /// Number of currently active slot bindings.
    #[must_use]
    pub fn active_slot_count(&self) -> usize {
        self.active_slots.len()
    }

    /// Number of idle recycled handles available for reuse.
    #[must_use]
    pub fn free_slot_count(&self) -> usize {
        self.free_slots.len()
    }

    /// Total slot handles held by the pool (`active + free`).
    #[must_use]
    pub fn allocated_slot_count(&self) -> usize {
        self.active_slots
            .len()
            .saturating_add(self.free_slots.len())
    }

    /// Returns all handles currently tracked in `active_slots` and `free_slots`.
    #[must_use]
    pub fn slot_handles(&self) -> Vec<NodeId> {
        let mut out = Vec::with_capacity(self.active_slots.len() + self.free_slots.len());
        out.extend(self.active_slots.iter().map(|slot| slot.node));
        out.extend(self.free_slots.iter().copied());
        out
    }

    /// Drops dead handles rejected by `is_live` from both `active_slots` and `free_slots`
    /// so freed arena `NodeId`s are never moved into `free_slots` or reissued.
    pub fn prune_slots(&mut self, mut is_live: impl FnMut(NodeId) -> bool) {
        self.active_slots.retain(|slot| is_live(slot.node));
        self.free_slots.retain(|&node| is_live(node));
    }

    /// Looks up the active `NodeId` currently assigned to `item_index` in `O(log W)`.
    #[must_use]
    pub fn slot_of(&self, item_index: usize) -> Option<NodeId> {
        let idx = self
            .active_slots
            .binary_search_by_key(&item_index, |slot| slot.item_index)
            .ok()?;
        self.active_slots.get(idx).map(|slot| slot.node)
    }

    /// Returns the content-space `y` position of a sticky header starting at `section_index`,
    /// clamped against `next_section_index` (or list `total_height` when `None`) in `O(log N)`.
    ///
    /// Returns `None` when the list is empty or `section_index >= self.item_count()`.
    #[must_use]
    pub fn sticky_header_y(
        &self,
        section_index: usize,
        next_section_index: Option<usize>,
        header_height: f32,
    ) -> Option<f32> {
        if self.item_count == 0 || section_index >= self.item_count {
            return None;
        }
        let section_y = self.offset_of_f64(section_index);
        let next_section_y = match next_section_index {
            Some(idx) => self.offset_of_f64(idx.min(self.item_count)),
            None => self.total_height_f64(),
        };
        let safe_section = if section_y.is_finite() {
            section_y
        } else {
            0.0
        };
        let safe_next = if next_section_y.is_finite() {
            next_section_y
        } else {
            safe_section
        };
        let safe_h = if header_height.is_finite() {
            f64::from(header_height).max(0.0)
        } else {
            0.0
        };
        let safe_scroll = if self.scroll_offset.is_nan() {
            safe_section
        } else {
            f64::from(self.scroll_offset)
        };
        let max_y = (safe_next - safe_h).max(safe_section);
        let clamped = safe_scroll.clamp(safe_section, max_y) as f32;
        Some(if clamped.is_finite() {
            clamped.max(0.0)
        } else {
            0.0
        })
    }
}

/// 列表/看板拖拽重排无头状态机(跨容器/列内均适用)。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DragDropState {
    dragging: Option<(u32, usize)>,
    drop_target: Option<(u32, usize)>,
}

impl DragDropState {
    /// 新建空闲拖拽状态。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 开始拖拽 `(container_id, item_index)`。
    pub fn begin(&mut self, container: u32, index: usize) {
        self.dragging = Some((container, index));
        self.drop_target = Some((container, index));
    }

    /// 更新悬停落点 `(container_id, insert_index)`;无活跃拖拽时忽略。
    pub fn hover(&mut self, container: u32, insert_index: usize) -> bool {
        if self.dragging.is_none() {
            return false;
        }
        let next = Some((container, insert_index));
        if self.drop_target == next {
            return false;
        }
        self.drop_target = next;
        true
    }

    /// 当前活跃拖拽源。
    #[must_use]
    pub fn dragging(&self) -> Option<(u32, usize)> {
        self.dragging
    }

    /// 当前悬停落点。
    #[must_use]
    pub fn drop_target(&self) -> Option<(u32, usize)> {
        self.drop_target
    }

    /// 结束并提交拖拽,返回 `Some((source, target))` 供宿主重排数组。
    pub fn commit(&mut self) -> Option<((u32, usize), (u32, usize))> {
        let src = self.dragging.take()?;
        let dst = self.drop_target.take()?;
        Some((src, dst))
    }

    /// 取消拖拽并复位。
    pub fn cancel(&mut self) -> bool {
        let active = self.dragging.is_some();
        self.dragging = None;
        self.drop_target = None;
        active
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn pagination_clamps_bounds_and_slices_accurately() {
        let mut p = PaginationState::new(25, 10);
        assert_eq!(p.total_pages(), 3);
        assert_eq!(p.slice_range(), (0, 10));
        assert!(p.next_page());
        assert_eq!(p.slice_range(), (10, 20));
        assert!(p.go_to(99));
        assert_eq!(p.current_page(), 3);
        assert_eq!(p.slice_range(), (20, 25));
        assert!(!p.next_page());
        p.set_total_items(5);
        assert_eq!(p.current_page(), 1);
        assert_eq!(p.slice_range(), (0, 5));
    }

    #[test]
    fn virtual_window_supports_variable_heights_and_bottom_sticky() {
        let mut vw =
            VirtualWindowState::new(100, 20.0, 100.0).with_anchor(VirtualAnchor::BottomSticky);
        assert!(vw.is_stuck_to_bottom());
        assert_eq!(vw.total_height(), 2000.0);
        assert_eq!(vw.scroll_offset(), 1900.0);

        vw.record_height(99, 60.0);
        assert_eq!(vw.total_height(), 2040.0);
        assert_eq!(vw.scroll_offset(), 1940.0);

        vw.set_item_count(110);
        assert_eq!(vw.scroll_offset(), vw.max_scroll());

        vw.set_scroll_offset(500.0);
        assert!(!vw.is_stuck_to_bottom());
        vw.set_item_count(120);
        assert_eq!(vw.scroll_offset(), 500.0);

        vw.scroll_to_bottom();
        assert!(vw.is_stuck_to_bottom());
        let win = vw.window();
        assert_eq!(win.end, 120);
        assert!(win.start < 120);
        assert!((win.bottom_spacer).abs() < 0.01);
    }

    #[test]
    fn drag_drop_commits_and_cancels_cleanly() {
        let mut dd = DragDropState::new();
        assert!(!dd.hover(0, 2));
        dd.begin(0, 1);
        assert!(dd.hover(1, 3));
        assert_eq!(dd.commit(), Some(((0, 1), (1, 3))));
        assert_eq!(dd.dragging(), None);
        dd.begin(0, 0);
        assert!(dd.cancel());
        assert!(!dd.cancel());
    }

    #[test]
    fn fenwick_heights_handles_repeated_row_resizes_without_drift() {
        let mut fh = FenwickHeights::new(20, 40.0);
        assert_eq!(fh.len(), 20);
        assert!(!fh.is_empty());
        assert_eq!(fh.prefix_sum(6), 240.0);
        assert_eq!(fh.total_height(), 800.0);

        for _ in 0..50 {
            fh.set_height(5, 80.0);
            assert_eq!(fh.prefix_sum(6), 280.0);
            fh.set_height(5, 40.0);
            assert_eq!(fh.prefix_sum(6), 240.0);
        }
        assert_eq!(fh.total_height(), 800.0);

        // Single-row bucket (1-indexed i=1) collapse must not trigger spurious rebuild.
        fh.set_height_inner(0, 50_000.0);
        assert!(!fh.set_height_inner(0, 0.0));
        assert_eq!(fh.height(0), 0.0);
        fh.set_height(0, 40.0);

        // Extreme multi-row downward shrinkage triggers exact cancellation rebuild.
        fh.set_height(5, 1e16);
        assert!(fh.set_height_inner(5, 40.0));
        assert_eq!((fh.prefix_sum(6) - 240.0).abs(), 0.0);
        assert_eq!((fh.total_height() - 800.0).abs(), 0.0);

        fh.set_height(5, 1e12);
        assert!(fh.set_height_inner(5, 40.0));
        assert_eq!((fh.prefix_sum(6) - 240.0).abs(), 0.0);

        // Overflow rollback preserves prior height and keeps total_height finite.
        let mut ov = FenwickHeights::new(4, 40.0);
        ov.set_height(1, f64::MAX);
        assert!(ov.set_height_inner(0, f64::MAX));
        assert_eq!(ov.height(0), 40.0);
        assert!(ov.total_height().is_finite());

        // Invalid updates are ignored.
        fh.set_height(5, -10.0);
        fh.set_height(5, f64::NAN);
        fh.set_height(5, f64::INFINITY);
        fh.set_height(99, 100.0);
        assert_eq!(fh.height(5), 40.0);
        assert_eq!(fh.height(99), 0.0);
        assert_eq!(fh.prefix_sum(6), 240.0);

        // find_offset edge cases and zero-height prefix.
        assert_eq!(fh.find_offset(-5.0), 0);
        assert_eq!(fh.find_offset(0.0), 0);
        assert_eq!(fh.find_offset(f64::NAN), 0);
        assert_eq!(fh.find_offset(f64::INFINITY), 19);
        assert_eq!(fh.find_offset(fh.total_height()), 19);
        assert_eq!(fh.find_offset(fh.total_height() + 100.0), 19);
        fh.set_height(0, 0.0);
        fh.set_height(1, 0.0);
        assert_eq!(fh.find_offset(0.0), 0);
        assert_eq!(fh.find_offset(1.0), 2);
        assert_eq!(fh.prefix_sum(999), fh.total_height());

        // Empty list and resize 0 -> 6 -> 10 -> 4 match naive sums at every prefix.
        let mut resized = FenwickHeights::new(0, 30.0);
        assert!(resized.is_empty());
        assert_eq!(resized.prefix_sum(3), 0.0);
        assert_eq!(resized.find_offset(10.0), 0);
        let mut oracle = Vec::new();
        for new_len in [6_usize, 10, 4] {
            resized.resize(new_len);
            oracle.resize(new_len, 30.0);
            if new_len >= 6 {
                resized.set_height(2, 75.0);
                oracle[2] = 75.0;
            }
            if new_len >= 10 {
                resized.set_height(8, 12.5);
                oracle[8] = 12.5;
            }
            for k in 0..=new_len {
                let expected: f64 = oracle.iter().take(k).sum();
                assert_eq!(resized.prefix_sum(k), expected);
            }
        }

        // Invalid defaults sanitize to 1.0.
        assert_eq!(FenwickHeights::new(3, f64::NAN).default_height(), 1.0);
        assert_eq!(FenwickHeights::new(3, -5.0).default_height(), 1.0);
        assert_eq!(FenwickHeights::new(3, f64::INFINITY).default_height(), 1.0);
    }

    #[test]
    fn virtual_window_100k_variable_height_bench_and_sticky_clamp() {
        // Lazy init stays None when recording uniform estimated height.
        let mut lazy = VirtualWindowState::new(100, 40.0, 200.0);
        lazy.record_height(0, 40.0);
        assert!(lazy.heights.is_none());

        // Non-finite constructor & viewport inputs sanitize cleanly.
        let mut bad = VirtualWindowState::new(10, f32::INFINITY, f32::NAN);
        assert_eq!(bad.item_height(0), 1.0);
        assert_eq!(bad.max_scroll(), 10.0);
        bad.set_viewport_height(f32::INFINITY);
        assert_eq!(bad.max_scroll(), 10.0);

        // bottom <= 0.0 with active Fenwick index must not include an extra row.
        let mut zero_vp = VirtualWindowState::new(10, 40.0, 0.0).with_overscan(0);
        zero_vp.record_height(1, 60.0);
        let zw = zero_vp.window();
        assert_eq!(zw.start, 0);
        assert_eq!(zw.end, 0);

        // 100k variable-height oracle check.
        let count = 100_000_usize;
        let mut vw = VirtualWindowState::new(count, 40.0, 600.0).with_overscan(2);
        let mut oracle_heights = vec![40.0_f64; count];
        for (i, slot) in oracle_heights.iter_mut().enumerate() {
            let h = if i % 7 == 0 {
                104.0_f32
            } else if i % 5 == 0 {
                24.0_f32
            } else {
                continue;
            };
            vw.record_height(i, h);
            *slot = f64::from(h);
        }
        // Invalid heights remain rejected.
        let before_invalid = vw.total_height();
        vw.record_height(3, 0.0);
        vw.record_height(3, -12.0);
        vw.record_height(3, f32::NAN);
        assert_eq!(vw.item_height(3), 40.0);
        assert_eq!(vw.total_height(), before_invalid);

        let total_oracle: f64 = oracle_heights.iter().sum();
        for idx in [0_usize, 17, 50_000, 99_999] {
            let expected: f64 = oracle_heights.iter().take(idx).sum();
            assert_eq!(vw.offset_of(idx), expected as f32);
        }
        vw.set_scroll_offset(vw.max_scroll() * 0.5);
        let mid_win = vw.window();
        let end_oracle: f64 = oracle_heights.iter().take(mid_win.end).sum();
        assert_eq!(
            mid_win.bottom_spacer,
            (total_oracle - end_oracle).max(0.0) as f32
        );

        // Surviving rows preserve exact NodeId across small overlapping scroll.
        vw.set_scroll_offset(0.0);
        let first_slots = vw.reconcile_slots();
        let first_win = vw.window();
        assert_eq!(vw.active_slot_count(), first_win.end - first_win.start);
        vw.set_scroll_offset(40.0);
        let second_slots = vw.reconcile_slots();
        for s in &second_slots {
            if let Some(prev) = first_slots.iter().find(|p| p.item_index == s.item_index) {
                assert_eq!(prev.node, s.node);
                assert_eq!(vw.slot_of(s.item_index), Some(prev.node));
            }
        }

        // 500-step scroll mix (forward, backward, large jumps) with timing & slot pool ceiling.
        let max_s = vw.max_scroll();
        #[cfg(feature = "std")]
        let mut max_frame_ms = 0.0_f64;
        for step in 0..500_usize {
            let offset = match step % 5 {
                0 => (step as f32 * 40.0) % max_s,
                1 => (max_s - step as f32 * 65.0).max(0.0),
                2 => ((step * 17_389) as f32) % max_s,
                3 => ((step as f32) * 0.002) * max_s,
                _ => ((step as f32) * 12.0).min(max_s),
            };
            #[cfg(feature = "std")]
            let t0 = std::time::Instant::now();
            vw.set_scroll_offset(offset);
            let win = vw.window();
            let _slots = vw.reconcile_slots();
            let _sticky = vw.sticky_header_y(0, Some(50), 32.0);
            #[cfg(feature = "std")]
            {
                let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
                if elapsed_ms > max_frame_ms {
                    max_frame_ms = elapsed_ms;
                }
            }
            assert_eq!(vw.active_slot_count(), win.end - win.start);
            assert!(
                vw.allocated_slot_count() <= 30,
                "slot pool grew to {} at step {step}",
                vw.allocated_slot_count()
            );
        }
        #[cfg(all(feature = "std", not(debug_assertions)))]
        assert!(
            max_frame_ms <= 1.0,
            "release 100k variable-height scroll frame exceeded 1.0 ms: max={max_frame_ms:.4} ms"
        );
        #[cfg(all(feature = "std", debug_assertions))]
        assert!(
            max_frame_ms <= 10.0,
            "debug 100k variable-height scroll frame exceeded 10.0 ms sanity ceiling: max={max_frame_ms:.4} ms"
        );

        // Geometric sticky header clamping & edge cases.
        assert_eq!(clamp_sticky_header_y(100.0, 0.0, 300.0, 30.0), 100.0);
        assert_eq!(clamp_sticky_header_y(100.0, 180.0, 300.0, 30.0), 180.0);
        assert_eq!(clamp_sticky_header_y(100.0, 285.0, 300.0, 30.0), 270.0);
        assert_eq!(clamp_sticky_header_y(100.0, 400.0, 300.0, 30.0), 270.0);
        assert_eq!(
            clamp_sticky_header_y(100.0, f32::NEG_INFINITY, 300.0, 30.0),
            100.0
        );
        assert_eq!(
            clamp_sticky_header_y(100.0, f32::INFINITY, 300.0, 30.0),
            270.0
        );
        assert_eq!(clamp_sticky_header_y(100.0, 110.0, 120.0, 50.0), 100.0);
        assert!(clamp_sticky_header_y(100.0, 110.0, 50.0, 20.0).is_finite());
        assert!(clamp_sticky_header_y(100.0, f32::NAN, 300.0, -5.0).is_finite());
        assert_eq!(clamp_sticky_header_y(f32::NAN, 10.0, 300.0, 30.0), 0.0);

        let sec_y = vw.offset_of(10);
        let next_y = vw.offset_of(20);
        vw.set_scroll_offset(sec_y + 10.0);
        assert_eq!(
            vw.sticky_header_y(10, Some(20), 32.0),
            Some(clamp_sticky_header_y(sec_y, sec_y + 10.0, next_y, 32.0))
        );
        vw.set_scroll_offset(vw.max_scroll());
        assert_eq!(
            vw.sticky_header_y(10, None, 32.0),
            Some(clamp_sticky_header_y(
                sec_y,
                vw.scroll_offset(),
                vw.total_height(),
                32.0
            ))
        );
        assert_eq!(vw.sticky_header_y(count, None, 32.0), None);

        // Shrink & empty list release Fenwick tree and active slots.
        vw.set_item_count(50);
        assert_eq!(vw.sticky_header_y(50, None, 32.0), None);
        vw.set_item_count(0);
        assert_eq!(vw.sticky_header_y(0, None, 32.0), None);
        assert_eq!(vw.active_slot_count(), 0);
        assert!(vw.heights.is_none());
        assert!(vw.reconcile_slots().is_empty());
    }

    #[test]
    fn prune_slots_drops_dead_active_and_free_handles() {
        let mut vw = VirtualWindowState::new(20, 20.0, 60.0).with_overscan(0);
        let initial = vw.reconcile_slots_with(|idx| NodeId {
            index: idx as u32 + 1,
            generation: 1,
        });
        assert_eq!(initial.len(), 3);
        let kept_active = initial[0].node;
        let dead_active = initial[1].node;
        let dead_free = initial[2].node;
        // Shrink viewport so row 2 moves into free_slots while rows 0..2 stay active.
        vw.set_viewport_height(40.0);
        let _ = vw.reconcile_slots_with(|idx| NodeId {
            index: idx as u32 + 100,
            generation: 2,
        });
        assert_eq!(vw.active_slot_count(), 2);
        assert_eq!(vw.free_slot_count(), 1);
        vw.prune_slots(|n| n != dead_active && n != dead_free);
        assert_eq!(vw.slot_handles(), vec![kept_active]);
        assert_eq!(vw.active_slot_count(), 1);
        assert_eq!(vw.free_slot_count(), 0);
    }
}
