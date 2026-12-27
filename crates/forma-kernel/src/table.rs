//! 代际校验的稀疏节点关联表与类型化节点状态键(Wave 11A L0 基元)。
//!
//! 仅依赖 `core` + `alloc`,零外部依赖,无借用生命周期迭代器。

use alloc::vec::Vec;
use core::cmp::Ordering;
use core::marker::PhantomData;

use crate::id::NodeId;

/// 按 [`NodeId`] 槽位索引并校验代龄的稀疏关联表。
///
/// 槽位代龄单调递增:对已占位槽位写入更旧代龄(`existing_gen > id.generation`)
/// 会被静默忽略并保留较新条目;写入同代龄会替换并返回旧值;写入更新代龄会
/// 直接覆盖且不将旧代龄值误作为同键旧值返回。
pub struct NodeTable<T> {
    slots: Vec<Option<(u32, T)>>,
    len: usize,
}

// 手写 Default 避免为 `NodeTable<T>` 引入不必要的 `T: Default` 约束。
impl<T> Default for NodeTable<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> NodeTable<T> {
    /// 创建空表。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: Vec::new(),
            len: 0,
        }
    }

    /// 创建至少可容纳 `cap` 个槽位的空表。
    #[must_use]
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            slots: Vec::with_capacity(cap),
            len: 0,
        }
    }

    /// 当前存活条目数。
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// 表中是否没有存活条目。
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 按代际匹配的句柄读取只读引用。
    #[must_use]
    pub fn get(&self, id: NodeId) -> Option<&T> {
        match self.slots.get(id.index as usize)? {
            Some((generation, value)) if *generation == id.generation => Some(value),
            _ => None,
        }
    }

    /// 按代际匹配的句柄读取可变引用。
    #[must_use]
    pub fn get_mut(&mut self, id: NodeId) -> Option<&mut T> {
        match self.slots.get_mut(id.index as usize)? {
            Some((generation, value)) if *generation == id.generation => Some(value),
            _ => None,
        }
    }

    /// 插入或更新指定代际句柄对应的条目。
    ///
    /// - 槽位为空:写入并使 `len` 加一,返回 `None`。
    /// - 槽位代龄等于 `id.generation`:替换并返回 `Some(old)`,`len` 不变。
    /// - 槽位代龄小于 `id.generation`:以新代龄覆盖并返回 `None`,`len` 不变。
    /// - 槽位代龄大于 `id.generation`:忽略过期写入,返回 `None`,`len` 与现值不变。
    pub fn insert(&mut self, id: NodeId, value: T) -> Option<T> {
        let index = id.index as usize;
        if self.slots.len() <= index {
            self.slots.resize_with(index + 1, || None);
        }
        let slot = self.slots.get_mut(index)?;
        match slot {
            Some((existing_gen, existing_val)) => match id.generation.cmp(existing_gen) {
                Ordering::Less => None,
                Ordering::Equal => Some(core::mem::replace(existing_val, value)),
                Ordering::Greater => {
                    *slot = Some((id.generation, value));
                    None
                }
            },
            None => {
                *slot = Some((id.generation, value));
                self.len += 1;
                None
            }
        }
    }

    /// 仅在代龄匹配时移除条目并返回其值。
    pub fn remove(&mut self, id: NodeId) -> Option<T> {
        let slot = self.slots.get_mut(id.index as usize)?;
        match slot {
            Some((generation, _)) if *generation == id.generation => {
                let (_, value) = slot.take()?;
                self.len = self.len.saturating_sub(1);
                Some(value)
            }
            _ => None,
        }
    }

    /// 清空全部条目并归零计数。
    pub fn clear(&mut self) {
        self.slots.clear();
        self.len = 0;
    }

    /// 按槽位索引升序遍历并原地保留满足谓词的条目。
    pub fn retain(&mut self, mut f: impl FnMut(NodeId, &mut T) -> bool) {
        for (idx, slot) in self.slots.iter_mut().enumerate() {
            let Ok(index) = u32::try_from(idx) else {
                continue;
            };
            let drop_entry = match slot {
                Some((generation, value)) => !f(
                    NodeId {
                        index,
                        generation: *generation,
                    },
                    value,
                ),
                None => false,
            };
            if drop_entry {
                *slot = None;
                self.len = self.len.saturating_sub(1);
            }
        }
    }

    /// 按槽位索引升序只读访问全部存活条目。
    pub fn for_each(&self, mut f: impl FnMut(NodeId, &T)) {
        for (idx, slot) in self.slots.iter().enumerate() {
            let Ok(index) = u32::try_from(idx) else {
                continue;
            };
            if let Some((generation, value)) = slot {
                f(
                    NodeId {
                        index,
                        generation: *generation,
                    },
                    value,
                );
            }
        }
    }

    /// 按槽位索引升序可变访问全部存活条目。
    pub fn for_each_mut(&mut self, mut f: impl FnMut(NodeId, &mut T)) {
        for (idx, slot) in self.slots.iter_mut().enumerate() {
            let Ok(index) = u32::try_from(idx) else {
                continue;
            };
            if let Some((generation, value)) = slot {
                f(
                    NodeId {
                        index,
                        generation: *generation,
                    },
                    value,
                );
            }
        }
    }

    /// 按槽位索引升序返回全部存活条目的 [`NodeId`] 快照。
    #[must_use]
    pub fn keys(&self) -> Vec<NodeId> {
        let mut out = Vec::with_capacity(self.len);
        self.for_each(|id, _| out.push(id));
        out
    }
}

/// 绑定状态值类型与静态名称的类型化节点状态键。
pub struct NodeStateKey<T: 'static> {
    name: &'static str,
    // 使用 `fn() -> T` 避免为键自身引入 `T` 的 Send/Sync 等约束。
    _marker: PhantomData<fn() -> T>,
}

impl<T: 'static> NodeStateKey<T> {
    /// 编译期构造命名状态键。
    #[must_use]
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            _marker: PhantomData,
        }
    }

    /// 返回状态键名称。
    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.name
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn node_table_rejects_stale_generation_on_get_and_remove() {
        let mut table = NodeTable::new();
        let v0 = NodeId {
            index: 2,
            generation: 0,
        };
        let v1 = NodeId {
            index: 2,
            generation: 1,
        };
        assert_eq!(table.insert(v0, 10), None);
        assert_eq!(table.len(), 1);
        assert_eq!(table.get(v1), None);
        assert_eq!(table.remove(v1), None);
        assert_eq!(table.len(), 1);
        // Replacing stale slot with newer generation keeps len accurate and returns None.
        assert_eq!(table.insert(v1, 20), None);
        assert_eq!(table.len(), 1);
        assert_eq!(table.get(v0), None);
        assert_eq!(table.get(v1), Some(&20));
        // Inserting an older generation into a slot holding a newer one is ignored.
        assert_eq!(table.insert(v0, 99), None);
        assert_eq!(table.len(), 1);
        assert_eq!(table.get(v1), Some(&20));
        assert_eq!(table.get(v0), None);
        // Same-generation insert replaces and returns previous occupant.
        assert_eq!(table.insert(v1, 30), Some(20));
        assert_eq!(table.len(), 1);
        assert_eq!(table.get(v1), Some(&30));
        assert_eq!(table.remove(v0), None);
        assert_eq!(table.get(v1), Some(&30));
        assert_eq!(table.remove(v1), Some(30));
        assert!(table.is_empty());
    }

    #[test]
    fn node_table_retain_and_for_each_drop_entries_without_ghost_counts() {
        let mut table = NodeTable::new();
        let a = NodeId {
            index: 0,
            generation: 1,
        };
        let b = NodeId {
            index: 3,
            generation: 2,
        };
        let c = NodeId {
            index: 5,
            generation: 0,
        };
        table.insert(a, 1);
        table.insert(b, 2);
        table.insert(c, 3);
        table.retain(|id, val| {
            *val *= 10;
            id != b
        });
        assert_eq!(table.len(), 2);
        assert_eq!(table.get(b), None);
        let mut seen = alloc::vec::Vec::new();
        table.for_each(|id, &val| seen.push((id, val)));
        assert_eq!(seen, alloc::vec![(a, 10), (c, 30)]);
        assert_eq!(table.keys(), alloc::vec![a, c]);
    }

    #[test]
    fn node_table_default_requires_no_value_default_and_supports_mutation_and_clear() {
        #[derive(Debug, PartialEq, Eq)]
        struct NoDefault(u32);

        let mut table: NodeTable<NoDefault> = NodeTable::default();
        assert!(table.is_empty());
        let id = NodeId {
            index: 1,
            generation: 0,
        };
        table.insert(id, NoDefault(7));
        if let Some(entry) = table.get_mut(id) {
            entry.0 = 42;
        }
        table.for_each_mut(|_id, val| val.0 += 1);
        assert_eq!(table.get(id), Some(&NoDefault(43)));
        table.clear();
        assert!(table.is_empty());
        assert_eq!(table.len(), 0);
        assert_eq!(table.get(id), None);

        let prealloc: NodeTable<NoDefault> = NodeTable::with_capacity(8);
        assert!(prealloc.is_empty());
    }

    #[test]
    fn node_state_key_is_const_and_exposes_name() {
        const KEY: NodeStateKey<u32> = NodeStateKey::new("test.state");
        assert_eq!(KEY.name(), "test.state");
    }
}
