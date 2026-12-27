//! 集合与滚动无头状态机(ADR-021 Tier 1):
//! `PaginationState`、`VirtualWindowState`、`DragDropState`。

use alloc::collections::BTreeMap;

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
    measured: BTreeMap<usize, f32>,
}

impl VirtualWindowState {
    /// 新建虚拟窗口状态机。
    #[must_use]
    pub fn new(item_count: usize, estimated_height: f32, viewport_height: f32) -> Self {
        Self {
            item_count,
            estimated_height: estimated_height.max(1.0),
            viewport_height: viewport_height.max(0.0),
            overscan: 2,
            scroll_offset: 0.0,
            anchor: VirtualAnchor::Top,
            sticky_to_bottom: false,
            measured: BTreeMap::new(),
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
        self.measured
            .get(&index)
            .copied()
            .unwrap_or(self.estimated_height)
    }

    /// 记录变高行实测高度(有限正值),若此前贴底则自动维持贴底。
    pub fn record_height(&mut self, index: usize, height: f32) {
        if index >= self.item_count || !height.is_finite() || height <= 0.0 {
            return;
        }
        self.measured.insert(index, height);
        if self.sticky_to_bottom {
            self.scroll_offset = self.max_scroll();
        } else {
            self.scroll_offset = self.scroll_offset.clamp(0.0, self.max_scroll());
        }
    }

    /// 更新总行数(移除越界缓存);`BottomSticky` 且当前贴底时自动滚动到新底部。
    pub fn set_item_count(&mut self, item_count: usize) {
        self.item_count = item_count;
        self.measured.retain(|&idx, _| idx < item_count);
        if self.anchor == VirtualAnchor::BottomSticky && self.sticky_to_bottom {
            self.scroll_offset = self.max_scroll();
        } else {
            self.scroll_offset = self.scroll_offset.clamp(0.0, self.max_scroll());
        }
    }

    /// 更新视口高度。
    pub fn set_viewport_height(&mut self, viewport_height: f32) {
        self.viewport_height = viewport_height.max(0.0);
        if self.anchor == VirtualAnchor::BottomSticky && self.sticky_to_bottom {
            self.scroll_offset = self.max_scroll();
        } else {
            self.scroll_offset = self.scroll_offset.clamp(0.0, self.max_scroll());
        }
    }

    /// 估算总高度(dp)。
    #[must_use]
    pub fn total_height(&self) -> f32 {
        let base = (self.item_count as f32) * self.estimated_height;
        let delta: f32 = self
            .measured
            .values()
            .map(|&h| h - self.estimated_height)
            .sum();
        (base + delta).max(0.0)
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

    /// 计算第 `index` 项顶部偏移(仅遍历已缓存偏差项,复杂度 O(缓存数))。
    #[must_use]
    pub fn offset_of(&self, index: usize) -> f32 {
        let clamped = index.min(self.item_count);
        let base = (clamped as f32) * self.estimated_height;
        let delta: f32 = self
            .measured
            .range(..clamped)
            .map(|(_, &h)| h - self.estimated_height)
            .sum();
        (base + delta).max(0.0)
    }

    /// 计算当前可见窗口(无缓存变高项时为 O(1),有变高缓存时按已测偏差精确推进)。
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
        let total = self.total_height();
        let top = self.scroll_offset;
        let bottom = top + self.viewport_height;

        let (first_vis, last_vis) = if self.measured.is_empty() {
            let first = crate::math::floor_f32(top / self.estimated_height).max(0.0) as usize;
            let last = crate::math::ceil_f32(bottom / self.estimated_height).max(0.0) as usize;
            (
                first.min(self.item_count),
                last.clamp(first.min(self.item_count), self.item_count),
            )
        } else {
            let mut y = 0.0_f32;
            let mut first = self.item_count;
            let mut last = self.item_count;
            for i in 0..self.item_count {
                let h = self.item_height(i);
                if first == self.item_count && y + h > top {
                    first = i;
                }
                y += h;
                if y >= bottom {
                    last = i + 1;
                    break;
                }
            }
            if first == self.item_count {
                first = self.item_count.saturating_sub(1);
            }
            (first, last.max(first).min(self.item_count))
        };

        let start = first_vis.saturating_sub(self.overscan);
        let end = last_vis.saturating_add(self.overscan).min(self.item_count);
        let top_spacer = self.offset_of(start);
        let end_offset = self.offset_of(end);
        let bottom_spacer = (total - end_offset).max(0.0);

        VirtualWindow {
            start,
            end,
            top_spacer,
            bottom_spacer,
            total_height: total,
        }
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
}
