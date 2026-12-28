//! AccessKit v3 增量线格式编码器(ADR-010)。
//!
//! 从微内核 `forma-kernel::accesskit` 迁出:内核仅维护语义树模型与增量暂存,
//! 线格式序列化由运行时承担,平台解码器位于 `forma-platform`。

use std::collections::{BTreeMap, BTreeSet};

use forma_kernel::{AccessibilityTree, NodeId, TreeUpdate};

fn push_node(out: &mut Vec<u8>, node: NodeId) {
    out.extend_from_slice(&node.index.to_le_bytes());
    out.extend_from_slice(&node.generation.to_le_bytes());
}

/// Clamps `s` to at most `max_bytes` on a UTF-8 char boundary so wire lengths never wrap or split code points.
fn clamp_utf8_bytes(s: &str, max_bytes: usize) -> &[u8] {
    if s.len() <= max_bytes {
        return s.as_bytes();
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s.as_bytes()[..end]
}

/// 编码为确定性小端 v3 线格式(ADR-010):版本字节 3 + changed 计数 u32 +
/// 每个 changed 节点对(index u32 + generation u32)及语义载荷(role u8 +
/// name len u16 + utf8 字节 + states u16 + intent u8 + 几何尾块:存在字节 u8 +
/// 可选 x/y/width/height 4×f32,左上原点逻辑像素) + removed 计数 u32 + 节点对* +
/// focus 存在字节 u8 + 可选节点对。
///
/// 缺省载荷的节点会在写入计数字段前过滤,保证头部与条目数恒一致;
/// 超长名称按 UTF-8 字符边界截断至 `u16::MAX` 字节。
pub fn encode_tree_update(update: &TreeUpdate, tree: &AccessibilityTree) -> Vec<u8> {
    let wanted: BTreeSet<NodeId> = update.changed.iter().copied().collect();
    let mut entries = BTreeMap::new();
    if !wanted.is_empty() {
        tree.each_entry(|id, entry| {
            if wanted.contains(&id) {
                entries.insert(id, entry.clone());
            }
            // Stop once every distinct requested node has been collected.
            entries.len() < wanted.len()
        });
    }

    let mut out = Vec::new();
    out.push(3);
    // Reserve the changed count and patch it in place so the header matches emitted entries.
    let count_offset = out.len();
    out.extend_from_slice(&0u32.to_le_bytes());
    let mut count = 0u32;
    for &node in &update.changed {
        let Some(entry) = entries.get(&node) else {
            continue;
        };
        count += 1;
        push_node(&mut out, node);
        out.push(entry.role as u8);
        let name = clamp_utf8_bytes(&entry.name, usize::from(u16::MAX));
        let name_len = u16::try_from(name.len()).unwrap_or(u16::MAX);
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(&entry.states.bits().to_le_bytes());
        out.push(entry.intent as u8);
        match entry.rect {
            None => out.push(0),
            Some(rect) => {
                out.push(1);
                out.extend_from_slice(&rect.x.to_le_bytes());
                out.extend_from_slice(&rect.y.to_le_bytes());
                out.extend_from_slice(&rect.width.to_le_bytes());
                out.extend_from_slice(&rect.height.to_le_bytes());
            }
        }
    }
    out[count_offset..count_offset + 4].copy_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&(update.removed.len() as u32).to_le_bytes());
    for &node in &update.removed {
        push_node(&mut out, node);
    }
    match update.focus {
        None => out.push(0),
        Some(node) => {
            out.push(1);
            push_node(&mut out, node);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_kernel::{Rect, Role};

    use super::*;

    fn nid(index: u64, generation: u32) -> NodeId {
        NodeId {
            index: index as u32,
            generation,
        }
    }

    #[test]
    fn encode_clamps_long_names_on_utf8_char_boundary() {
        let mut tree = AccessibilityTree::default();
        let node = nid(15, 1);
        let max = usize::from(u16::MAX);
        // 65534 ASCII bytes + 3-byte char "中" places the limit inside the multi-byte sequence.
        let mut name = "a".repeat(max - 1);
        name.push('中');
        tree.register(node, Role::Button, name).unwrap();
        let update = tree.take_tree_update().unwrap();
        let bytes = encode_tree_update(&update, &tree);
        assert_eq!(bytes[0], 3);
        let name_len = usize::from(u16::from_le_bytes(bytes[14..16].try_into().unwrap()));
        assert_eq!(name_len, max - 1);
        let encoded_name = core::str::from_utf8(&bytes[16..16 + name_len]).unwrap();
        assert_eq!(encoded_name.len(), max - 1);
        assert!(encoded_name.bytes().all(|b| b == b'a'));
        // Tail: states(2) + intent(1) + absent rect(1) + removed(4) + focus(1) = 9 bytes.
        assert_eq!(16 + name_len + 9, bytes.len());
    }

    #[test]
    fn encode_is_deterministic_for_same_input() {
        let mut tree = AccessibilityTree::default();
        tree.register(nid(5, 1), Role::Checkbox, "勾选").unwrap();
        let update = tree.take_tree_update().unwrap();
        assert_eq!(
            encode_tree_update(&update, &tree),
            encode_tree_update(&update, &tree)
        );
    }

    #[test]
    fn encode_embeds_rect_payload_after_semantics() {
        let mut tree = AccessibilityTree::default();
        let a = nid(8, 1);
        tree.register(a, Role::Button, "保存").unwrap();
        tree.update_rect(
            a,
            Rect {
                x: 1.0,
                y: 2.0,
                width: 3.0,
                height: 4.0,
            },
        )
        .unwrap();
        let update = tree.take_tree_update().unwrap();
        let bytes = encode_tree_update(&update, &tree);
        assert_eq!(bytes[0], 3);
        // 载荷尾部:存在字节 1 + 4×f32(x,y,width,height);其后是
        // removed 计数 u32 + focus 字节(本用例均空,共 5 字节)。
        let tail = &bytes[bytes.len() - 22..bytes.len() - 5];
        assert_eq!(tail[0], 1);
        assert_eq!(f32::from_le_bytes(tail[1..5].try_into().unwrap()), 1.0);
        assert_eq!(f32::from_le_bytes(tail[5..9].try_into().unwrap()), 2.0);
        assert_eq!(f32::from_le_bytes(tail[9..13].try_into().unwrap()), 3.0);
        assert_eq!(f32::from_le_bytes(tail[13..17].try_into().unwrap()), 4.0);
    }

    #[test]
    fn encode_keeps_header_in_sync_when_payload_missing() {
        let mut tree = AccessibilityTree::default();
        let present = nid(1, 0);
        let missing = nid(2, 0);
        tree.register(present, Role::Button, "ok").unwrap();
        let update = TreeUpdate {
            changed: vec![missing, present],
            removed: vec![],
            focus: None,
        };
        let v3 = encode_tree_update(&update, &tree);
        assert_eq!(v3[0], 3);
        assert_eq!(u32::from_le_bytes(v3[1..5].try_into().unwrap()), 1);
        // 1(ver) + 4(count) + 8(node) + 1(role) + 2(len) + 2("ok") + 2(states) + 1(intent) + 1(absent rect) + 4(rem) + 1(focus) = 27
        assert_eq!(v3.len(), 27);
    }

    #[test]
    fn encode_writes_absent_rect_marker_without_geometry() {
        let mut tree = AccessibilityTree::default();
        tree.register(nid(9, 1), Role::Button, "保存").unwrap();
        let update = tree.take_tree_update().unwrap();
        let bytes = encode_tree_update(&update, &tree);
        // 无几何:存在字节 0,其后直接进 removed 计数。
        assert_eq!(bytes[bytes.len() - 6], 0);
    }
}
