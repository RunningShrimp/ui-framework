//! 零依赖 `no_std + alloc` 代际副表([`SecondaryTable`],O(1) 按 [`NodeId`] 索引)。
//!
//! 替代大量 `BTreeMap<NodeId, T>` 的按节点旁表存储:以 `id.index` 直接寻址,
//! 以 `id.generation` 防护槽位复用后的悬挂读取;公共 API 遵循 Flat Rust 约定,
//! 不暴露借用生命周期迭代器。

use alloc::vec::Vec;

use crate::id::NodeId;

/// 以代际 [`NodeId`] 为键的 O(1) 稀疏副表(`no_std + alloc`)。
#[derive(Clone, Debug)]
pub struct SecondaryTable<T> {
    entries: Vec<Option<(u32, T)>>,
    len: usize,
}

impl<T> Default for SecondaryTable<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> SecondaryTable<T> {
    /// 创建空副表。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
            len: 0,
        }
    }

    /// 预分配槽位容量。
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: Vec::with_capacity(capacity),
            len: 0,
        }
    }

    /// 当前存储的有效条目数。
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// 副表是否为空。
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 插入或覆盖指定节点的条目。
    ///
    /// 仅当槽位已有**同代际**条目时返回旧值;旧代际残留会被安静替换且不重复计入 `len`。
    pub fn insert(&mut self, id: NodeId, value: T) -> Option<T> {
        let idx = id.index as usize;
        if idx >= self.entries.len() {
            self.entries.resize_with(idx + 1, || None);
        }
        match self.entries[idx].replace((id.generation, value)) {
            Some((old_gen, old_val)) if old_gen == id.generation => Some(old_val),
            Some(_) => None,
            None => {
                self.len += 1;
                None
            }
        }
    }

    /// 查询指定节点(代际必须精确匹配)。
    #[must_use]
    pub fn get(&self, id: NodeId) -> Option<&T> {
        self.entries
            .get(id.index as usize)?
            .as_ref()
            .and_then(|(g, v)| (*g == id.generation).then_some(v))
    }

    /// 可变查询指定节点(代际必须精确匹配)。
    #[must_use]
    pub fn get_mut(&mut self, id: NodeId) -> Option<&mut T> {
        self.entries
            .get_mut(id.index as usize)?
            .as_mut()
            .and_then(|(g, v)| (*g == id.generation).then_some(v))
    }

    /// 移除指定节点(仅同代际时移除并返回旧值)。
    pub fn remove(&mut self, id: NodeId) -> Option<T> {
        let slot = self.entries.get_mut(id.index as usize)?;
        match slot.as_ref() {
            Some((g, _)) if *g == id.generation => {
                self.len -= 1;
                slot.take().map(|(_, v)| v)
            }
            _ => None,
        }
    }

    /// 是否包含指定代际节点。
    #[must_use]
    pub fn contains(&self, id: NodeId) -> bool {
        self.get(id).is_some()
    }

    /// 清空全部条目并保留底层容量。
    pub fn clear(&mut self) {
        self.entries.clear();
        self.len = 0;
    }

    /// 返回当前所有存活键(按槽位索引升序,全 owned)。
    #[must_use]
    pub fn keys(&self) -> Vec<NodeId> {
        let mut out = Vec::with_capacity(self.len);
        for (index, slot) in self.entries.iter().enumerate() {
            if let Some((generation, _)) = slot {
                out.push(NodeId {
                    index: index as u32,
                    generation: *generation,
                });
            }
        }
        out
    }

    /// 对每个有效条目按槽位升序执行回调(避免公共 API 暴露借用迭代器)。
    pub fn for_each(&self, mut f: impl FnMut(NodeId, &T)) {
        for (index, slot) in self.entries.iter().enumerate() {
            if let Some((generation, value)) = slot {
                f(
                    NodeId {
                        index: index as u32,
                        generation: *generation,
                    },
                    value,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use alloc::vec;

    use super::*;

    #[test]
    fn secondary_table_enforces_generations_and_keeps_len_exact() {
        let mut table = SecondaryTable::new();
        let n0 = NodeId {
            index: 0,
            generation: 0,
        };
        let n0_next = NodeId {
            index: 0,
            generation: 1,
        };
        let n3 = NodeId {
            index: 3,
            generation: 2,
        };
        assert!(table.is_empty());
        assert_eq!(table.insert(n0, "old"), None);
        assert_eq!(table.insert(n3, "three"), None);
        assert_eq!(table.len(), 2);
        assert_eq!(table.get(n0), Some(&"old"));
        assert_eq!(table.get(n0_next), None);
        assert_eq!(table.remove(n0_next), None);
        assert_eq!(table.len(), 2);

        // Reusing the same slot with a bumped generation must not return stale value or double-count len.
        assert_eq!(table.insert(n0_next, "new"), None);
        assert_eq!(table.len(), 2);
        assert_eq!(table.get(n0), None);
        assert_eq!(table.get(n0_next), Some(&"new"));
        *table.get_mut(n3).unwrap() = "updated";
        assert_eq!(table.keys(), vec![n0_next, n3]);

        let mut seen = Vec::new();
        table.for_each(|id, val| seen.push((id, *val)));
        assert_eq!(seen, vec![(n0_next, "new"), (n3, "updated")]);

        assert_eq!(table.remove(n0_next), Some("new"));
        assert_eq!(table.len(), 1);
        table.clear();
        assert!(table.is_empty());
    }
}
