//! 代际槽保留节点树:代际槽 + 双向兄弟链表(规范 §4.3)。
//!
//! M1 落拓扑与脏标记分表;布局几何/渲染层/语义分表随 M2 对应 crate 落地。
//! 森林模型:允许并存多棵树,唯一根包装由 UI 层在 M2 提供。

use alloc::vec::Vec;

use crate::dirty::DirtyFlags;
use crate::error::FormaError;
use crate::id::NodeId;

#[derive(Clone, Debug)]
struct NodeRow {
    parent: Option<NodeId>,
    prev: Option<NodeId>,
    next: Option<NodeId>,
    first_child: Option<NodeId>,
    last_child: Option<NodeId>,
    child_count: u32,
    flags: DirtyFlags,
}

impl NodeRow {
    fn empty() -> Self {
        Self {
            parent: None,
            prev: None,
            next: None,
            first_child: None,
            last_child: None,
            child_count: 0,
            flags: DirtyFlags::default(),
        }
    }
}

#[derive(Clone, Debug)]
struct Slot {
    generation: u32,
    row: Option<NodeRow>,
}

/// 代际槽保留节点树(拓扑 + 脏标记)。
///
/// 复杂度:插入/摘除 O(k)(k = 定位插入时的走链步数),子树回收 O(子树规模),
/// 脏标记上行 O(树高,含首次剪枝)。
#[derive(Default)]
pub struct NodeArena {
    slots: Vec<Slot>,
    free: Vec<u32>,
    live: u32,
    /// 结构修订号(拓扑变更自增;引擎 R-M3 据此跳过无变更帧的布局重排)。
    revision: u64,
    /// 场景修订号(任意树突变入口自增;引擎 P5 干净帧场景复用指纹,
    /// core-engine §4.3 P5 与 PHASE-8-INCREMENTAL-PAINT-M3 §2.2)。
    scene_epoch: u64,
}

/// 子节点插入位置。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum InsertPos {
    /// 追加为最后一个子节点。
    Append,
    /// 插到第 `index` 个位置(0 基;越界报 `InsertIndexOutOfBounds`)。
    At(u32),
}

impl NodeArena {
    /// 空树。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 当前存活节点数(诊断用)。
    #[must_use]
    pub const fn live_count(&self) -> u32 {
        self.live
    }

    /// 结构修订号(拓扑变更自增;布局缓存可据此判断是否需重排,R-M3)。
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// 场景修订号(任意树突变入口自增;引擎 P5 据此判断上一帧场景是否可复用,
    /// M-10/PHASE-8-INCREMENTAL-PAINT-M3 §2.2)。
    #[must_use]
    pub const fn scene_epoch(&self) -> u64 {
        self.scene_epoch
    }

    /// 新建孤立节点(未挂树)。
    pub fn create_node(&mut self) -> NodeId {
        let index = if let Some(index) = self.free.pop() {
            index
        } else {
            let index = self.slots.len() as u32;
            self.slots.push(Slot {
                generation: 0,
                row: None,
            });
            index
        };
        self.slots[index as usize].row = Some(NodeRow::empty());
        self.live += 1;
        self.scene_epoch = self.scene_epoch.wrapping_add(1);
        NodeId {
            index,
            generation: self.slots[index as usize].generation,
        }
    }

    /// 父节点(根/孤立节点返回 `None`)。
    pub fn parent(&self, id: NodeId) -> Result<Option<NodeId>, FormaError> {
        Ok(self.row(id)?.parent)
    }

    /// 直接子节点数。
    pub fn child_count(&self, id: NodeId) -> Result<u32, FormaError> {
        Ok(self.row(id)?.child_count)
    }

    /// 当前脏标记位。
    pub fn flags(&self, id: NodeId) -> Result<DirtyFlags, FormaError> {
        Ok(self.row(id)?.flags)
    }

    /// 第一个直接子节点(供零分配兄弟链遍历)。
    pub fn first_child(&self, id: NodeId) -> Result<Option<NodeId>, FormaError> {
        Ok(self.row(id)?.first_child)
    }

    /// 下一个兄弟节点。
    pub fn next_sibling(&self, id: NodeId) -> Result<Option<NodeId>, FormaError> {
        Ok(self.row(id)?.next)
    }

    /// 按插入序返回直接子节点。
    ///
    /// 语义接口返回 owned `Vec`(Flat Rust:公共 API 禁借用生命周期);
    /// 热路径在 M2 经内部链表直行,不经此分配。
    pub fn children(&self, id: NodeId) -> Result<Vec<NodeId>, FormaError> {
        let _ = self.row(id)?;
        Ok(self.children_raw(id))
    }

    /// 语义子项(core-engine §7.3;AX-M12/AX-M19):`parent` 下按文档序的最近语义后代。
    ///
    /// `is_semantic` 由调用方按自己的登记表回答「这个节点算不算语义边界」。
    /// 算语义边界的**直接**子节点即语义子项;不算的子节点(匿名包装层)透明,
    /// 取它下面最近的语义后代;`parent` 自身不计。节点树无环,每个节点至多访问一次。
    ///
    /// 语义接口返回 owned `Vec`(Flat Rust:公共 API 禁借用生命周期)。
    pub fn semantic_children(
        &self,
        parent: NodeId,
        mut is_semantic: impl FnMut(NodeId) -> bool,
    ) -> Result<Vec<NodeId>, FormaError> {
        let first = self.row(parent)?.first_child;
        let mut out = Vec::new();
        let mut stack = Vec::new();
        let mut cur = first;
        while let Some(node) = cur {
            if is_semantic(node) {
                out.push(node);
                cur = self.next_sibling_raw(node);
            } else if let Some(child_first) = self.row(node).ok().and_then(|r| r.first_child) {
                // Save wrapper's next sibling to resume after descending into its children.
                if let Some(next) = self.next_sibling_raw(node) {
                    stack.push(next);
                }
                cur = Some(child_first);
            } else {
                cur = self.next_sibling_raw(node);
            }
            if cur.is_none() {
                cur = stack.pop();
            }
        }
        Ok(out)
    }

    /// `maybe_ancestor` 是否为 `node` 的祖先(或同一节点)。
    ///
    /// 句柄失效按"否"处理(与 [`Self::row`] 的严格校验互补,供成环检测短路)。
    #[must_use]
    pub fn is_ancestor(&self, maybe_ancestor: NodeId, node: NodeId) -> bool {
        let mut cur = match self.parent(node) {
            Ok(p) => p,
            Err(_) => return false,
        };
        if maybe_ancestor == node {
            return true;
        }
        while let Some(p) = cur {
            if p == maybe_ancestor {
                return true;
            }
            cur = match self.parent(p) {
                Ok(p2) => p2,
                Err(_) => return false,
            };
        }
        false
    }

    /// 把 `child` 挂到 `parent` 下指定位置;`child` 已有父时先摘除(移动语义)。
    ///
    /// 成环判定:`child == parent` 或 `parent` 位于 `child` 子树内 → `NodeCycle`。
    pub fn insert_child(
        &mut self,
        parent: NodeId,
        child: NodeId,
        pos: InsertPos,
    ) -> Result<(), FormaError> {
        let current_count = self.row(parent)?.child_count;
        let child_parent = self.row(child)?.parent;
        if parent == child || self.is_ancestor(child, parent) {
            return Err(FormaError::NodeCycle);
        }
        // Validate bounds against the post-detach child count BEFORE detaching so
        // a rejected insert leaves the tree completely unchanged.
        let effective_count = if child_parent == Some(parent) {
            current_count.saturating_sub(1)
        } else {
            current_count
        };
        if let InsertPos::At(index) = pos
            && index > effective_count
        {
            return Err(FormaError::InsertIndexOutOfBounds {
                index,
                child_count: effective_count,
            });
        }
        self.detach_internal(child);
        self.link_child(parent, child, pos);
        self.revision = self.revision.wrapping_add(1);
        self.scene_epoch = self.scene_epoch.wrapping_add(1);
        Ok(())
    }

    /// 把节点从父链摘下(子树保持完整,节点本身保留)。
    pub fn detach(&mut self, id: NodeId) -> Result<(), FormaError> {
        if self.row(id)?.parent.is_none() {
            return Ok(());
        }
        self.detach_internal(id);
        self.revision = self.revision.wrapping_add(1);
        self.scene_epoch = self.scene_epoch.wrapping_add(1);
        Ok(())
    }

    /// 回收整棵子树(含自身),返回回收的节点数;旧句柄此后全部 `StaleNode`。
    pub fn remove_subtree(&mut self, id: NodeId) -> Result<u32, FormaError> {
        let _ = self.row(id)?;
        let mut to_free = Vec::new();
        self.collect_subtree(id, &mut to_free);
        self.detach_internal(id);
        self.revision = self.revision.wrapping_add(1);
        self.scene_epoch = self.scene_epoch.wrapping_add(1);
        let freed = to_free.len() as u32;
        for node in to_free {
            {
                let slot = &mut self.slots[node.index as usize];
                slot.generation = slot.generation.wrapping_add(1);
                slot.row = None;
            }
            self.free.push(node.index);
        }
        self.live -= freed;
        Ok(freed)
    }

    /// 置脏并上行传播:`SUBTREE_DIRTY` 一路上行;`(flags & UPDATE_FLAGS)` 按掩码上行;
    /// 祖先已含等价标记时剪枝停止。`TRANSFORM_ONLY/SEMANTICS` 不上行但触发祖先 `SUBTREE_DIRTY`。
    pub fn propagate_dirty(&mut self, id: NodeId, flags: DirtyFlags) -> Result<(), FormaError> {
        if flags.is_empty() {
            let _ = self.row(id)?;
            return Ok(());
        }
        self.row_mut(id)?.flags |= flags;
        let mask = flags & DirtyFlags::UPDATE_FLAGS;
        self.scene_epoch = self.scene_epoch.wrapping_add(1);
        let mut cur = self.parent(id)?;
        while let Some(p) = cur {
            let already_marked = {
                let row = self.row(p)?;
                row.flags.contains(DirtyFlags::SUBTREE_DIRTY) && row.flags.contains(mask)
            };
            if already_marked {
                break;
            }
            {
                let row = self.row_mut(p)?;
                row.flags |= DirtyFlags::SUBTREE_DIRTY;
                row.flags |= mask;
            }
            cur = self.parent(p)?;
        }
        Ok(())
    }

    /// 直接置位(不传播)。
    pub fn set_flags(&mut self, id: NodeId, flags: DirtyFlags) -> Result<(), FormaError> {
        self.row_mut(id)?.flags |= flags;
        self.scene_epoch = self.scene_epoch.wrapping_add(1);
        Ok(())
    }

    /// 直接清位(不传播;P1 冲刷完成后清理用;不递增 `scene_epoch`)。
    pub fn clear_flags(&mut self, id: NodeId, flags: DirtyFlags) -> Result<(), FormaError> {
        self.row_mut(id)?.flags.remove(flags);
        Ok(())
    }

    fn row(&self, id: NodeId) -> Result<&NodeRow, FormaError> {
        match self.slots.get(id.index as usize) {
            Some(slot) if slot.generation == id.generation => {
                slot.row.as_ref().ok_or(FormaError::StaleNode)
            }
            _ => Err(FormaError::StaleNode),
        }
    }

    fn row_mut(&mut self, id: NodeId) -> Result<&mut NodeRow, FormaError> {
        let slot = self
            .slots
            .get_mut(id.index as usize)
            .ok_or(FormaError::StaleNode)?;
        if slot.generation != id.generation {
            return Err(FormaError::StaleNode);
        }
        slot.row.as_mut().ok_or(FormaError::StaleNode)
    }

    fn children_raw(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut cur = self.row(id).ok().and_then(|r| r.first_child);
        while let Some(c) = cur {
            out.push(c);
            cur = self.row(c).ok().and_then(|r| r.next);
        }
        out
    }

    fn next_sibling_raw(&self, id: NodeId) -> Option<NodeId> {
        self.row(id).ok().and_then(|r| r.next)
    }

    fn detach_internal(&mut self, id: NodeId) {
        let (parent, prev, next) = match self.row(id) {
            Ok(r) => (r.parent, r.prev, r.next),
            Err(_) => return,
        };
        if let Some(p) = parent
            && let Ok(prow) = self.row_mut(p)
        {
            if prow.first_child == Some(id) {
                prow.first_child = next;
            }
            if prow.last_child == Some(id) {
                prow.last_child = prev;
            }
            prow.child_count = prow.child_count.saturating_sub(1);
        }
        if let Some(p) = prev
            && let Ok(row) = self.row_mut(p)
        {
            row.next = next;
        }
        if let Some(n) = next
            && let Ok(row) = self.row_mut(n)
        {
            row.prev = prev;
        }
        if let Ok(row) = self.row_mut(id) {
            row.parent = None;
            row.prev = None;
            row.next = None;
        }
    }

    fn link_child(&mut self, parent: NodeId, child: NodeId, pos: InsertPos) {
        let (first_child, last_child, count) = match self.row(parent) {
            Ok(r) => (r.first_child, r.last_child, r.child_count),
            Err(_) => return,
        };
        let (prev, next) = match pos {
            InsertPos::Append => (last_child, None),
            InsertPos::At(0) => (None, first_child),
            InsertPos::At(index) if index == count => (last_child, None),
            InsertPos::At(index) => {
                let mut cur = first_child;
                let mut prev = None;
                for _ in 0..index {
                    let Some(c) = cur else { break };
                    prev = Some(c);
                    cur = self.next_sibling_raw(c);
                }
                (prev, cur)
            }
        };
        if let Ok(row) = self.row_mut(child) {
            row.parent = Some(parent);
            row.prev = prev;
            row.next = next;
        }
        if let Some(p) = prev
            && let Ok(row) = self.row_mut(p)
        {
            row.next = Some(child);
        }
        if let Some(n) = next
            && let Ok(row) = self.row_mut(n)
        {
            row.prev = Some(child);
        }
        if let Ok(row) = self.row_mut(parent) {
            if prev.is_none() {
                row.first_child = Some(child);
            }
            if next.is_none() {
                row.last_child = Some(child);
            }
            row.child_count += 1;
        }
    }

    fn collect_subtree(&self, id: NodeId, out: &mut Vec<NodeId>) {
        let mut stack = alloc::vec![id];
        while let Some(cur) = stack.pop() {
            out.push(cur);
            // Reverse sibling walk preserves DFS preorder without per-node Vec allocation.
            let mut child = self.row(cur).ok().and_then(|r| r.last_child);
            while let Some(c) = child {
                stack.push(c);
                child = self.row(c).ok().and_then(|r| r.prev);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use alloc::vec;

    #[test]
    fn append_children_preserves_insertion_order() {
        let mut arena = NodeArena::new();
        let root = arena.create_node();
        let a = arena.create_node();
        let b = arena.create_node();
        let c = arena.create_node();
        arena.insert_child(root, a, InsertPos::Append).unwrap();
        arena.insert_child(root, b, InsertPos::Append).unwrap();
        arena.insert_child(root, c, InsertPos::Append).unwrap();
        assert_eq!(arena.children(root).unwrap(), vec![a, b, c]);
        assert_eq!(arena.child_count(root).unwrap(), 3);
        assert_eq!(arena.parent(a).unwrap(), Some(root));
        assert_eq!(arena.next_sibling(b).unwrap(), Some(c));
    }

    #[test]
    fn insert_at_index_positions_child_correctly() {
        let mut arena = NodeArena::new();
        let root = arena.create_node();
        let a = arena.create_node();
        let b = arena.create_node();
        let mid = arena.create_node();
        arena.insert_child(root, a, InsertPos::Append).unwrap();
        arena.insert_child(root, b, InsertPos::Append).unwrap();
        arena.insert_child(root, mid, InsertPos::At(1)).unwrap();
        assert_eq!(arena.children(root).unwrap(), vec![a, mid, b]);
        assert_eq!(arena.parent(mid).unwrap(), Some(root));
    }

    #[test]
    fn tree_scene_epoch_bumps_on_every_mutation_entry() {
        let mut arena = NodeArena::new();
        let root = arena.create_node();
        let a = arena.create_node();
        let e0 = arena.scene_epoch();
        arena.insert_child(root, a, InsertPos::Append).unwrap();
        assert!(arena.scene_epoch() > e0, "insert_child 计入 epoch");
        arena.set_flags(a, DirtyFlags::PAINT).unwrap();
        let e1 = arena.scene_epoch();
        arena.propagate_dirty(a, DirtyFlags::LAYOUT).unwrap();
        assert!(arena.scene_epoch() > e1, "propagate_dirty 计入 epoch");
        let e2 = arena.scene_epoch();
        arena.clear_flags(a, DirtyFlags::LAYOUT).unwrap();
        assert_eq!(arena.scene_epoch(), e2, "clear_flags 不递增 epoch");
        let e3 = arena.scene_epoch();
        arena.detach(a).unwrap();
        assert!(arena.scene_epoch() > e3, "detach 计入 epoch");
        let e4 = arena.scene_epoch();
        arena.insert_child(root, a, InsertPos::Append).unwrap();
        arena.remove_subtree(a).unwrap();
        assert!(arena.scene_epoch() > e4, "remove_subtree 计入 epoch");
        let e5 = arena.scene_epoch();
        arena.create_node();
        assert!(arena.scene_epoch() > e5, "create_node 计入 epoch");
    }

    #[test]
    fn failed_insert_out_of_bounds_leaves_tree_unchanged() {
        let mut arena = NodeArena::new();
        let p1 = arena.create_node();
        let p2 = arena.create_node();
        let a = arena.create_node();
        let b = arena.create_node();
        arena.insert_child(p1, a, InsertPos::Append).unwrap();
        arena.insert_child(p2, b, InsertPos::Append).unwrap();
        let rev = arena.revision();
        let epoch = arena.scene_epoch();

        // Cross-parent out-of-bounds insert must not detach `a` from `p1`.
        assert_eq!(
            arena.insert_child(p2, a, InsertPos::At(5)),
            Err(FormaError::InsertIndexOutOfBounds {
                index: 5,
                child_count: 1
            })
        );
        assert_eq!(arena.parent(a).unwrap(), Some(p1));
        assert_eq!(arena.children(p1).unwrap(), vec![a]);
        assert_eq!(arena.children(p2).unwrap(), vec![b]);
        assert_eq!(arena.revision(), rev);
        assert_eq!(arena.scene_epoch(), epoch);

        // Same-parent out-of-bounds insert must not detach `a` either.
        assert_eq!(
            arena.insert_child(p1, a, InsertPos::At(1)),
            Err(FormaError::InsertIndexOutOfBounds {
                index: 1,
                child_count: 0
            })
        );
        assert_eq!(arena.parent(a).unwrap(), Some(p1));
        assert_eq!(arena.children(p1).unwrap(), vec![a]);
    }

    #[test]
    fn remove_subtree_handles_deep_chain_iteratively() {
        let mut arena = NodeArena::new();
        let root = arena.create_node();
        let mut prev = root;
        for _ in 0..2000 {
            let next = arena.create_node();
            arena.insert_child(prev, next, InsertPos::Append).unwrap();
            prev = next;
        }
        assert_eq!(arena.live_count(), 2001);
        let freed = arena.remove_subtree(root).unwrap();
        assert_eq!(freed, 2001);
        assert_eq!(arena.live_count(), 0);
    }

    #[test]
    fn insert_index_out_of_bounds_is_rejected() {
        let mut arena = NodeArena::new();
        let root = arena.create_node();
        let a = arena.create_node();
        arena.insert_child(root, a, InsertPos::At(1)).unwrap_err();
    }

    #[test]
    fn ancestor_child_insert_rejected_as_cycle() {
        let mut arena = NodeArena::new();
        let root = arena.create_node();
        let child = arena.create_node();
        let grand = arena.create_node();
        arena.insert_child(root, child, InsertPos::Append).unwrap();
        arena.insert_child(child, grand, InsertPos::Append).unwrap();
        // 把祖先挂到后代之下
        assert_eq!(
            arena.insert_child(grand, root, InsertPos::Append),
            Err(FormaError::NodeCycle)
        );
        // 自挂
        assert_eq!(
            arena.insert_child(root, root, InsertPos::Append),
            Err(FormaError::NodeCycle)
        );
    }

    #[test]
    fn reparent_moves_subtree_and_updates_links() {
        let mut arena = NodeArena::new();
        let p1 = arena.create_node();
        let p2 = arena.create_node();
        let a = arena.create_node();
        arena.insert_child(p1, a, InsertPos::Append).unwrap();
        arena.insert_child(p2, a, InsertPos::Append).unwrap();
        assert_eq!(arena.child_count(p1).unwrap(), 0);
        assert_eq!(arena.child_count(p2).unwrap(), 1);
        assert_eq!(arena.parent(a).unwrap(), Some(p2));
        assert!(arena.is_ancestor(p2, a));
        assert!(!arena.is_ancestor(p1, a));
    }

    #[test]
    fn remove_subtree_frees_descendants_and_reuses_slot() {
        let mut arena = NodeArena::new();
        let root = arena.create_node();
        let a = arena.create_node();
        let leaf = arena.create_node();
        arena.insert_child(root, a, InsertPos::Append).unwrap();
        arena.insert_child(a, leaf, InsertPos::Append).unwrap();
        let freed = arena.remove_subtree(a).unwrap();
        assert_eq!(freed, 2);
        assert_eq!(arena.child_count(root).unwrap(), 0);
        assert_eq!(arena.live_count(), 1);
        // 旧句柄失效
        assert_eq!(arena.parent(leaf), Err(FormaError::StaleNode));
        // 槽位复用且代龄变化(free 栈为 LIFO,复用 a 或 leaf 之一均正确)
        let reused = arena.create_node();
        assert!(
            reused.index == a.index || reused.index == leaf.index,
            "复用被回收槽位"
        );
        let old_gen = if reused.index == a.index {
            a.generation
        } else {
            leaf.generation
        };
        assert_ne!(reused.generation, old_gen, "代龄已更新");
    }

    #[test]
    fn propagate_dirty_marks_ancestors_with_subtree_flag() {
        let mut arena = NodeArena::new();
        let root = arena.create_node();
        let mid = arena.create_node();
        let leaf = arena.create_node();
        let sibling = arena.create_node();
        arena.insert_child(root, mid, InsertPos::Append).unwrap();
        arena.insert_child(mid, leaf, InsertPos::Append).unwrap();
        arena
            .insert_child(root, sibling, InsertPos::Append)
            .unwrap();
        arena.propagate_dirty(leaf, DirtyFlags::PAINT).unwrap();
        assert!(arena.flags(leaf).unwrap().needs_repaint());
        let mid_flags = arena.flags(mid).unwrap();
        assert!(mid_flags.contains(DirtyFlags::SUBTREE_DIRTY));
        assert!(mid_flags.needs_repaint());
        let root_flags = arena.flags(root).unwrap();
        assert!(root_flags.contains(DirtyFlags::SUBTREE_DIRTY));
        assert!(root_flags.needs_repaint());
        // 兄弟分支不受牵连
        assert!(arena.flags(sibling).unwrap().is_empty());
    }

    #[test]
    fn transform_only_propagates_subtree_flag_without_layout_bits() {
        let mut arena = NodeArena::new();
        let root = arena.create_node();
        let leaf = arena.create_node();
        arena.insert_child(root, leaf, InsertPos::Append).unwrap();
        arena
            .propagate_dirty(leaf, DirtyFlags::TRANSFORM_ONLY)
            .unwrap();
        assert!(
            arena
                .flags(leaf)
                .unwrap()
                .intersects(DirtyFlags::TRANSFORM_ONLY)
        );
        let root_flags = arena.flags(root).unwrap();
        assert!(root_flags.contains(DirtyFlags::SUBTREE_DIRTY));
        assert!(!root_flags.needs_layout(), "TRANSFORM_ONLY 不得上行布局位");
    }

    #[test]
    fn clear_flags_removes_only_requested_bits() {
        let mut arena = NodeArena::new();
        let node = arena.create_node();
        arena
            .set_flags(node, DirtyFlags::PAINT | DirtyFlags::TEXT)
            .unwrap();
        arena.clear_flags(node, DirtyFlags::PAINT).unwrap();
        let flags = arena.flags(node).unwrap();
        assert!(!flags.needs_repaint());
        assert!(flags.needs_text_shaping());
    }

    #[test]
    fn semantic_children_skips_unregistered_wrappers() {
        // root → [a, wrap → (w1, w2), b];wrap 自身不算语义边界。
        let mut arena = NodeArena::new();
        let root = arena.create_node();
        let a = arena.create_node();
        let wrap = arena.create_node();
        let w1 = arena.create_node();
        let w2 = arena.create_node();
        let b = arena.create_node();
        for node in [a, wrap, b] {
            arena.insert_child(root, node, InsertPos::Append).unwrap();
        }
        for node in [w1, w2] {
            arena.insert_child(wrap, node, InsertPos::Append).unwrap();
        }
        let semantic = [a, w1, w2, b];
        let children = arena
            .semantic_children(root, |node| semantic.contains(&node))
            .unwrap();
        assert_eq!(children, vec![a, w1, w2, b]);
    }

    #[test]
    fn semantic_children_handles_nested_and_empty_wrappers() {
        // root -> [empty_wrap, outer -> (inner -> (x), y), z]
        let mut arena = NodeArena::new();
        let root = arena.create_node();
        let empty_wrap = arena.create_node();
        let outer = arena.create_node();
        let inner = arena.create_node();
        let x = arena.create_node();
        let y = arena.create_node();
        let z = arena.create_node();
        for node in [empty_wrap, outer, z] {
            arena.insert_child(root, node, InsertPos::Append).unwrap();
        }
        for node in [inner, y] {
            arena.insert_child(outer, node, InsertPos::Append).unwrap();
        }
        arena.insert_child(inner, x, InsertPos::Append).unwrap();
        let semantic = [x, y, z];
        let children = arena
            .semantic_children(root, |node| semantic.contains(&node))
            .unwrap();
        assert_eq!(children, vec![x, y, z]);
    }

    #[test]
    fn first_child_and_next_sibling_traverse_without_alloc() {
        let mut arena = NodeArena::new();
        let root = arena.create_node();
        assert_eq!(arena.first_child(root).unwrap(), None);
        let a = arena.create_node();
        let b = arena.create_node();
        let c = arena.create_node();
        for node in [a, b, c] {
            arena.insert_child(root, node, InsertPos::Append).unwrap();
        }
        let mut visited = Vec::new();
        let mut cur = arena.first_child(root).unwrap();
        while let Some(id) = cur {
            visited.push(id);
            cur = arena.next_sibling(id).unwrap();
        }
        assert_eq!(visited, vec![a, b, c]);
    }

    #[test]
    fn is_ancestor_rejects_stale_identical_handle() {
        let mut arena = NodeArena::new();
        let node = arena.create_node();
        arena.remove_subtree(node).unwrap();
        assert!(!arena.is_ancestor(node, node));
    }

    #[test]
    fn detach_already_detached_and_empty_propagate_keep_epochs_stable() {
        let mut arena = NodeArena::new();
        let node = arena.create_node();
        let rev_before = arena.revision();
        let epoch_before = arena.scene_epoch();
        arena.detach(node).unwrap();
        arena.propagate_dirty(node, DirtyFlags::default()).unwrap();
        assert_eq!(arena.revision(), rev_before);
        assert_eq!(arena.scene_epoch(), epoch_before);
    }
}
