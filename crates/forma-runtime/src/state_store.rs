//! 类型化节点状态存储(`NodeStateStore`, Wave 11B):以 `(TypeId, key.name())`
//! 隔离不同同类型键,底层复用代际校验的 [`NodeTable`]。

use std::any::{Any, TypeId};

use forma_kernel::{FormaError, NodeId, NodeStateKey, NodeTable};

trait AnyNodeTable {
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn remove_node_boxed(&mut self, id: NodeId) -> Option<Box<dyn Any>>;
    fn insert_boxed(&mut self, id: NodeId, value: Box<dyn Any>);
    fn retain_live(&mut self, is_live: &dyn Fn(NodeId) -> bool);
    fn len(&self) -> usize;
}

impl<T: 'static> AnyNodeTable for NodeTable<T> {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn remove_node_boxed(&mut self, id: NodeId) -> Option<Box<dyn Any>> {
        self.remove(id).map(|v| Box::new(v) as Box<dyn Any>)
    }

    fn insert_boxed(&mut self, id: NodeId, value: Box<dyn Any>) {
        if let Ok(v) = value.downcast::<T>() {
            let _ = self.insert(id, *v);
        }
    }

    fn retain_live(&mut self, is_live: &dyn Fn(NodeId) -> bool) {
        self.retain(|id, _| is_live(id));
    }

    fn len(&self) -> usize {
        NodeTable::len(self)
    }
}

type StateKey = (TypeId, &'static str);
type StateTableEntry = (StateKey, Box<dyn AnyNodeTable>);

enum StateUndoOp {
    Inserted {
        map_key: StateKey,
        node: NodeId,
    },
    Removed {
        map_key: StateKey,
        node: NodeId,
        value: Box<dyn Any>,
    },
}

/// 事务检查点标记(供 [`NodeStateStore`] 严格 LIFO 回滚/提交配合 `ADR-027` 使用)。
#[must_use]
#[derive(Copy, Clone, Debug)]
pub(crate) struct StateStoreCheckpoint {
    marker: usize,
}

/// 运行时类型化节点附属状态仓库。
///
/// 每个 [`NodeStateKey<T>`] 按 `(TypeId::of::<T>(), key.name())` 映射到独立的
/// [`NodeTable<T>`],确保同类型不同名键互不覆盖,且所有读写受 `NodeId` 代际保护。
#[derive(Default)]
pub struct NodeStateStore {
    tables: Vec<StateTableEntry>,
    checkpoint_markers: Vec<usize>,
    undo_log: Vec<StateUndoOp>,
}

impl NodeStateStore {
    /// 创建空的状态存储。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 开启一次零 `Clone` 撤销记录窗口(严格 LIFO;仅在窗口活跃时记录新增与 `remove_all_for_node`)。
    pub(crate) fn begin_checkpoint(&mut self) -> StateStoreCheckpoint {
        let marker = self.undo_log.len();
        self.checkpoint_markers.push(marker);
        StateStoreCheckpoint { marker }
    }

    /// 提交一次撤销窗口(须与 [`begin_checkpoint`](Self::begin_checkpoint) 严格 LIFO 配对);
    /// 栈空时清空缓存的撤销条目避免内存滞留。
    pub(crate) fn commit_checkpoint(&mut self, cp: StateStoreCheckpoint) {
        debug_assert_eq!(
            self.checkpoint_markers.last().copied(),
            Some(cp.marker),
            "StateStoreCheckpoint must be committed in LIFO order"
        );
        if let Some(pos) = self
            .checkpoint_markers
            .iter()
            .rposition(|&m| m == cp.marker)
        {
            self.checkpoint_markers.truncate(pos);
        }
        if self.checkpoint_markers.is_empty() {
            self.undo_log.clear();
        }
    }

    /// 按逆序回放撤销日志至 `cp.marker`(严格 LIFO),还原 `remove_all_for_node` 移除的条目并删除新增条目。
    pub(crate) fn rollback_checkpoint(&mut self, cp: StateStoreCheckpoint) {
        debug_assert_eq!(
            self.checkpoint_markers.last().copied(),
            Some(cp.marker),
            "StateStoreCheckpoint must be rolled back in LIFO order"
        );
        let Some(pos) = self
            .checkpoint_markers
            .iter()
            .rposition(|&m| m == cp.marker)
        else {
            return;
        };
        self.checkpoint_markers.truncate(pos);
        while self.undo_log.len() > cp.marker {
            let Some(op) = self.undo_log.pop() else {
                break;
            };
            match op {
                StateUndoOp::Inserted { map_key, node } => {
                    if let Some((_, table)) = self.tables.iter_mut().find(|(k, _)| *k == map_key) {
                        let _ = table.remove_node_boxed(node);
                    }
                }
                StateUndoOp::Removed {
                    map_key,
                    node,
                    value,
                } => {
                    if let Some((_, table)) = self.tables.iter_mut().find(|(k, _)| *k == map_key) {
                        table.insert_boxed(node, value);
                    }
                }
            }
        }
        if self.checkpoint_markers.is_empty() {
            self.undo_log.clear();
        }
    }

    /// 清除所有不满足 `is_live` 的悬垂节点条目,确保回滚后零悬垂 `NodeId`。
    pub(crate) fn prune_stale(&mut self, is_live: impl Fn(NodeId) -> bool) {
        for (_, table) in &mut self.tables {
            table.retain_live(&is_live);
        }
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
            if !self.checkpoint_markers.is_empty() && table.get(node).is_some() {
                self.undo_log.push(StateUndoOp::Inserted { map_key, node });
            }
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

    /// 移除指定节点在全部状态表中的条目(原子卸载时调用;检查点期间零 `Clone` 暂存以便回滚)。
    pub fn remove_all_for_node(&mut self, node: NodeId) {
        let record = !self.checkpoint_markers.is_empty();
        for (map_key, table) in &mut self.tables {
            if let Some(value) = table.remove_node_boxed(node)
                && record
            {
                self.undo_log.push(StateUndoOp::Removed {
                    map_key: *map_key,
                    node,
                    value,
                });
            }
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

    #[test]
    fn checkpoint_lifo_handles_repeat_insert_stale_node_remove_all_and_prune() {
        static KEY_A: NodeStateKey<u32> = NodeStateKey::new("cp.a");
        static KEY_B: NodeStateKey<u32> = NodeStateKey::new("cp.b");
        let mut store = NodeStateStore::new();
        let n_live = NodeId {
            index: 1,
            generation: 1,
        };
        let n_stale = NodeId {
            index: 1,
            generation: 0,
        };
        let n_temp = NodeId {
            index: 2,
            generation: 0,
        };
        *store.get_or_insert_with(n_live, &KEY_A, || 7).unwrap() = 7;

        let outer = store.begin_checkpoint();
        // Repeated get_or_insert_with on existing node must not log an Inserted op.
        let _ = store.get_or_insert_with(n_live, &KEY_A, || 999).unwrap();
        // StaleNode rejection must not log into undo_log.
        assert!(matches!(
            store.get_or_insert_with(n_stale, &KEY_A, || 5),
            Err(FormaError::StaleNode)
        ));
        assert!(store.undo_log.is_empty());

        let inner = store.begin_checkpoint();
        store.remove_all_for_node(n_live);
        assert_eq!(store.get(n_live, &KEY_A), None);
        let _ = store.get_or_insert_with(n_temp, &KEY_B, || 42).unwrap();
        store.rollback_checkpoint(inner);
        assert_eq!(store.get(n_live, &KEY_A), Some(&7));
        assert_eq!(store.get(n_temp, &KEY_B), None);
        assert_eq!(store.checkpoint_markers.len(), 1);
        assert!(store.undo_log.is_empty());

        // Commit clears undo_log and drops marker cleanly.
        let _ = store.get_or_insert_with(n_temp, &KEY_B, || 11).unwrap();
        assert_eq!(store.undo_log.len(), 1);
        store.commit_checkpoint(outer);
        assert!(store.checkpoint_markers.is_empty());
        assert!(store.undo_log.is_empty());

        // prune_stale removes only non-live entries.
        store.prune_stale(|id| id == n_live);
        assert_eq!(store.get(n_live, &KEY_A), Some(&7));
        assert_eq!(store.get(n_temp, &KEY_B), None);
        assert_eq!(store.total_entries(), 1);
    }
}
