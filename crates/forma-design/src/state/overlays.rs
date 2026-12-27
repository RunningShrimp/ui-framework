//! 菜单与瞬态通知队列无头状态机(ADR-021 Tier 1):
//! `MenuState`、`ToastQueueState`。

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

/// 弹出/嵌套菜单键盘导航无头状态机。
#[derive(Clone, Debug)]
pub struct MenuState {
    item_count: usize,
    open: bool,
    active_index: Option<usize>,
}

impl MenuState {
    /// 新建菜单状态机(默认收起)。
    #[must_use]
    pub fn new(item_count: usize) -> Self {
        Self {
            item_count,
            open: false,
            active_index: None,
        }
    }

    /// 是否展开。
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// 当前激活项下标。
    #[must_use]
    pub fn active_index(&self) -> Option<usize> {
        self.active_index
    }

    /// 打开菜单并默认高亮首项(非空时)。
    pub fn open(&mut self) {
        self.open = true;
        self.active_index = (self.item_count > 0).then_some(0);
    }

    /// 关闭菜单并清除高亮。
    pub fn close(&mut self) {
        self.open = false;
        self.active_index = None;
    }

    /// 高亮下一项(循环)。
    pub fn move_next(&mut self) -> Option<usize> {
        if !self.open || self.item_count == 0 {
            return None;
        }
        let next = self.active_index.map_or(0, |i| (i + 1) % self.item_count);
        self.active_index = Some(next);
        Some(next)
    }

    /// 高亮上一项(循环)。
    pub fn move_prev(&mut self) -> Option<usize> {
        if !self.open || self.item_count == 0 {
            return None;
        }
        let prev = self.active_index.map_or(self.item_count - 1, |i| {
            (i + self.item_count - 1) % self.item_count
        });
        self.active_index = Some(prev);
        Some(prev)
    }

    /// 触发当前激活项并自动关闭菜单;返回激活下标。
    pub fn activate(&mut self) -> Option<usize> {
        if !self.open {
            return None;
        }
        let idx = self.active_index?;
        self.close();
        Some(idx)
    }
}

/// 单条通知队列条目。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToastEntry {
    /// 单调递增通知 ID。
    pub id: u64,
    /// 提示文案。
    pub message: String,
    /// 剩余生存时间(ms)。
    pub remaining_ms: u64,
    /// 是否附带撤销动作。
    pub has_undo: bool,
}

/// 瞬态通知堆栈队列(确定性流逝计时,零系统时钟依赖)。
#[derive(Clone, Debug)]
pub struct ToastQueueState {
    next_id: u64,
    max_visible: usize,
    entries: VecDeque<ToastEntry>,
}

impl ToastQueueState {
    /// 新建通知队列(`max_visible` 至少为 1,满额淘汰最旧条目)。
    #[must_use]
    pub fn new(max_visible: usize) -> Self {
        Self {
            next_id: 1,
            max_visible: max_visible.max(1),
            entries: VecDeque::new(),
        }
    }

    /// 推入一条通知,返回分配的 ID。
    pub fn push(&mut self, message: impl Into<String>, duration_ms: u64, has_undo: bool) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        if self.entries.len() >= self.max_visible {
            self.entries.pop_front();
        }
        self.entries.push_back(ToastEntry {
            id,
            message: message.into(),
            remaining_ms: duration_ms,
            has_undo,
        });
        id
    }

    /// 确定性推进时间 `elapsed_ms`,返回本轮到期淘汰的通知 ID 列表。
    pub fn tick(&mut self, elapsed_ms: u64) -> Vec<u64> {
        let mut expired = Vec::new();
        for entry in &mut self.entries {
            entry.remaining_ms = entry.remaining_ms.saturating_sub(elapsed_ms);
        }
        let mut kept = VecDeque::with_capacity(self.entries.len());
        while let Some(entry) = self.entries.pop_front() {
            if entry.remaining_ms == 0 {
                expired.push(entry.id);
            } else {
                kept.push_back(entry);
            }
        }
        self.entries = kept;
        expired
    }

    /// 手动关闭指定通知。
    pub fn dismiss(&mut self, id: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() < before
    }

    /// 当前活跃通知数量。
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 队列是否为空。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 按入队顺序返回所有活跃通知快照。
    #[must_use]
    pub fn entries(&self) -> Vec<ToastEntry> {
        self.entries.iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use alloc::vec;

    #[test]
    fn menu_navigates_wraps_and_closes_on_activate() {
        let mut m = MenuState::new(3);
        assert_eq!(m.move_next(), None);
        m.open();
        assert_eq!(m.active_index(), Some(0));
        assert_eq!(m.move_prev(), Some(2));
        assert_eq!(m.move_next(), Some(0));
        assert_eq!(m.activate(), Some(0));
        assert!(!m.is_open());
        assert_eq!(m.active_index(), None);
    }

    #[test]
    fn toast_queue_expires_deterministically_and_caps_capacity() {
        let mut q = ToastQueueState::new(2);
        let a = q.push("A", 1000, false);
        let b = q.push("B", 3000, true);
        let c = q.push("C", 2000, false);
        assert_eq!(q.len(), 2);
        assert!(!q.dismiss(a), "超出容量后最旧条目应已淘汰");
        assert_eq!(q.tick(1500), Vec::<u64>::new());
        assert_eq!(q.tick(600), vec![c]);
        assert_eq!(q.len(), 1);
        assert_eq!(q.entries()[0].id, b);
        assert!(q.dismiss(b));
        assert!(q.is_empty());
    }
}
