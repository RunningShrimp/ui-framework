//! 类型化节点状态存储(`NodeStateStore`, Wave 11B):以 `(TypeId, key.name())`
//! 隔离不同同类型键,底层复用代际校验的 [`NodeTable`]。

use std::any::{Any, TypeId};

use forma_kernel::{FormaError, NodeId, NodeStateKey, NodeTable};

trait AnyNodeTable {
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn remove_node(&mut self, id: NodeId);
    fn len(&self) -> usize;
}

impl<T: 'static> AnyNodeTable for NodeTable<T> {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn remove_node(&mut self, id: NodeId) {
        let _ = self.remove(id);
    }

    fn len(&self) -> usize {
        NodeTable::len(self)
    }
}

type StateTableEntry = ((TypeId, &'static str), Box<dyn AnyNodeTable>);

/// 运行时类型化节点附属状态仓库。
///
/// 每个 [`NodeStateKey<T>`] 按 `(TypeId::of::<T>(), key.name())` 映射到独立的
/// [`NodeTable<T>`],确保同类型不同名键互不覆盖,且所有读写受 `NodeId` 代际保护。
#[derive(Default)]
pub struct NodeStateStore {
    tables: Vec<StateTableEntry>,
}

impl NodeStateStore {
    /// 创建空的状态存储。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 读取指定节点在 `key` 下的状态;未设置或代际不匹配返回 `None`。
    #[must_use]
    pub fn get<T: 'static>(&self, node: NodeId, key: &NodeStateKey<T>) -> Option<&T> {
        let target = (TypeId::of::<T>(), key.name());
        let (_, table) = self.tables.iter().find(|(k, _)| *k == target)?;
        table.as_any().downcast_ref::<NodeTable<T>>()?.get(node)
    }

    /// 可变读取指定节点在 `key` 下的状态;未设置或代际不匹配返回 `None`。
    #[must_use]
    pub fn get_mut<T: 'static>(&mut self, node: NodeId, key: &NodeStateKey<T>) -> Option<&mut T> {
        let target = (TypeId::of::<T>(), key.name());
        let (_, table) = self.tables.iter_mut().find(|(k, _)| *k == target)?;
        table
            .as_any_mut()
            .downcast_mut::<NodeTable<T>>()?
            .get_mut(node)
    }

    /// 若节点尚未在该 `key` 下存储值则调用 `init` 初始化并返回可变引用。
    ///
    /// 若底层 [`NodeTable`] 因过期代际拒绝写入,返回 `Err(FormaError::StaleNode)`。
    pub fn get_or_insert_with<T: 'static>(
        &mut self,
        node: NodeId,
        key: &NodeStateKey<T>,
        init: impl FnOnce() -> T,
    ) -> Result<&mut T, FormaError> {
        let map_key = (TypeId::of::<T>(), key.name());
        let pos = match self.tables.iter().position(|(k, _)| *k == map_key) {
            Some(i) => i,
            None => {
                self.tables.push((map_key, Box::new(NodeTable::<T>::new())));
                self.tables.len() - 1
            }
        };
        let table = self.tables[pos]
            .1
            .as_any_mut()
            .downcast_mut::<NodeTable<T>>()
            .ok_or(FormaError::StaleNode)?;
        if table.get(node).is_none() {
            let value = init();
            let _ = table.insert(node, value);
        }
        table.get_mut(node).ok_or(FormaError::StaleNode)
    }

    /// 移除指定节点在 `key` 下的状态并返回旧值。
    pub fn remove<T: 'static>(&mut self, node: NodeId, key: &NodeStateKey<T>) -> Option<T> {
        let target = (TypeId::of::<T>(), key.name());
        let (_, table) = self.tables.iter_mut().find(|(k, _)| *k == target)?;
        table
            .as_any_mut()
            .downcast_mut::<NodeTable<T>>()?
            .remove(node)
    }

    /// 移除指定节点在全部状态表中的条目(原子卸载时调用)。
    pub fn remove_all_for_node(&mut self, node: NodeId) {
        for (_, table) in &mut self.tables {
            table.remove_node(node);
        }
    }

    /// 所有状态表中的存活条目总数。
    #[must_use]
    pub fn total_entries(&self) -> usize {
        self.tables.iter().map(|(_, table)| table.len()).sum()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn node_state_store_distinguishes_same_type_keys_and_drops_on_remove() {
        static KEY_A: NodeStateKey<u32> = NodeStateKey::new("a");
        static KEY_B: NodeStateKey<u32> = NodeStateKey::new("b");
        let mut store = NodeStateStore::new();
        let node = NodeId {
            index: 0,
            generation: 0,
        };
        *store.get_or_insert_with(node, &KEY_A, || 1).unwrap() = 10;
        *store.get_or_insert_with(node, &KEY_B, || 2).unwrap() = 20;
        assert_eq!(store.get(node, &KEY_A), Some(&10));
        assert_eq!(store.get(node, &KEY_B), Some(&20));
        assert_eq!(store.total_entries(), 2);
        store.remove_all_for_node(node);
        assert_eq!(store.total_entries(), 0);
    }

    #[test]
    fn node_state_store_remove_and_get_mut_respect_generation() {
        static KEY: NodeStateKey<String> = NodeStateKey::new("label");
        let mut store = NodeStateStore::new();
        let v0 = NodeId {
            index: 3,
            generation: 0,
        };
        let v1 = NodeId {
            index: 3,
            generation: 1,
        };
        *store
            .get_or_insert_with(v1, &KEY, || "new".to_string())
            .unwrap() = "live".to_string();
        assert_eq!(store.get(v0, &KEY), None);
        assert_eq!(store.get_mut(v0, &KEY), None);
        assert_eq!(store.remove(v0, &KEY), None);
        assert!(matches!(
            store.get_or_insert_with(v0, &KEY, || "stale".to_string()),
            Err(FormaError::StaleNode)
        ));
        assert_eq!(store.get(v1, &KEY).map(String::as_str), Some("live"));
        assert_eq!(store.remove(v1, &KEY), Some("live".to_string()));
        assert_eq!(store.total_entries(), 0);
    }
}
