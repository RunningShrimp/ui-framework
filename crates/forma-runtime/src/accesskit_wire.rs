//! AccessKit v4 增量线格式编码器(`ADR-010` / `SPEC-V4-06-R4`)。
//!
//! 从微内核 `forma-kernel::accesskit` 迁出:内核仅维护语义树模型与增量暂存,
//! 线格式序列化由运行时承担,平台解码器位于 `forma-platform`。

use forma_kernel::{AccessibilityTree, NodeId, TreeUpdate};

/// Current lossless AccessKit binary wire format version.
pub const ACCESSKIT_WIRE_VERSION: u8 = 4;

/// Maximum number of `AxAgentAction` entries encoded per node on wire v4.
pub const MAX_WIRE_AGENT_ACTIONS: usize = 256;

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

fn push_str_u16(out: &mut Vec<u8>, s: &str) {
    let clamped = clamp_utf8_bytes(s, usize::from(u16::MAX));
    let len = u16::try_from(clamped.len()).unwrap_or(u16::MAX);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(clamped);
}

/// 编码为确定性小端 v4 线格式(`ADR-010` / `SPEC-V4-06-R4`):
/// 版本字节 4 + changed 计数 u32 + 每个 changed 节点(index u32, gen u32, role u8,
/// name len u16 + utf8, states u16, intent u8, rect present u8 + optional 4×f32,
/// live_region u8, relation_count u8 + ascending (kind u8, target idx/gen),
/// action_count u16 + sorted/clamped (name, desc, risk u8)) + removed 计数 u32 +
/// 节点对* + focus 存在字节 u8 + 可选节点对。
///
/// 缺省载荷的节点会在写入计数字段前过滤,保证头部与条目数恒一致;
/// 超长字符串按 UTF-8 字符边界截断至 `u16::MAX` 字节。
pub fn encode_tree_update(update: &TreeUpdate, tree: &AccessibilityTree) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(ACCESSKIT_WIRE_VERSION);
    // Reserve the changed count and patch it in place so the header matches emitted entries.
    let count_offset = out.len();
    out.extend_from_slice(&0u32.to_le_bytes());
    let mut count = 0u32;
    for &node in &update.changed {
        let Some(entry) = tree.entry(node) else {
            continue;
        };
        count += 1;
        push_node(&mut out, node);
        out.push(entry.role as u8);
        push_str_u16(&mut out, &entry.name);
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
        out.push(tree.live_region(node).as_u8());
        let relations = tree.relations_of(node);
        let rel_count = u8::try_from(relations.len()).unwrap_or(u8::MAX);
        out.push(rel_count);
        for (kind, target) in relations {
            out.push(kind.as_u8());
            push_node(&mut out, target);
        }
        let mut actions = tree.agent_actions(node);
        actions.sort_by(|a, b| {
            (a.name.as_str(), a.risk.as_u8(), a.description.as_str()).cmp(&(
                b.name.as_str(),
                b.risk.as_u8(),
                b.description.as_str(),
            ))
        });
        actions.truncate(MAX_WIRE_AGENT_ACTIONS);
        let action_count = u16::try_from(actions.len()).unwrap_or(u16::MAX);
        out.extend_from_slice(&action_count.to_le_bytes());
        for action in actions {
            push_str_u16(&mut out, &action.name);
            push_str_u16(&mut out, &action.description);
            out.push(action.risk.as_u8());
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
        assert_eq!(bytes[0], 4);
        let name_len = usize::from(u16::from_le_bytes(bytes[14..16].try_into().unwrap()));
        assert_eq!(name_len, max - 1);
        let encoded_name = core::str::from_utf8(&bytes[16..16 + name_len]).unwrap();
        assert_eq!(encoded_name.len(), max - 1);
        assert!(encoded_name.bytes().all(|b| b == b'a'));
        // Tail: states(2) + intent(1) + absent rect(1) + live(1) + rel(1) + act(2) + removed(4) + focus(1) = 13 bytes.
        assert_eq!(16 + name_len + 13, bytes.len());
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
        assert_eq!(bytes[0], 4);
        // 载荷尾部:存在字节 1 + 4×f32(x,y,width,height);其后是
        // live(1) + rel_count(1) + act_count(2) + removed(4) + focus(1) = 9 字节。
        let tail = &bytes[bytes.len() - 26..bytes.len() - 9];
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
        let v4 = encode_tree_update(&update, &tree);
        assert_eq!(v4[0], 4);
        assert_eq!(u32::from_le_bytes(v4[1..5].try_into().unwrap()), 1);
        // 1(ver)+4(count)+8(node)+1(role)+2(len)+2("ok")+2(states)+1(intent)+1(rect=0)+1(live)+1(rel=0)+2(act=0)+4(rem)+1(focus)=31
        assert_eq!(v4.len(), 31);
    }

    #[test]
    fn encode_writes_absent_rect_marker_without_geometry() {
        let mut tree = AccessibilityTree::default();
        tree.register(nid(9, 1), Role::Button, "保存").unwrap();
        let update = tree.take_tree_update().unwrap();
        let bytes = encode_tree_update(&update, &tree);
        // 无几何:存在字节 0,其后进 live(1)+rel(1)+act(2)+removed(4)+focus(1)=9 字节。
        assert_eq!(bytes[bytes.len() - 10], 0);
    }

    #[test]
    fn accesskit_wire_preserves_live_region_relations_and_agent_actions() {
        use forma_kernel::{AxAgentAction, AxRelation, LiveRegion, RiskTier};

        let mut tree = AccessibilityTree::default();
        let btn = nid(1, 2);
        let lbl = nid(2, 2);
        let desc = nid(3, 2);
        let err = nid(4, 2);
        let panel = nid(5, 2);
        for (id, role, name) in [
            (btn, Role::Button, "删除"),
            (lbl, Role::Text, "标签"),
            (desc, Role::Text, "说明"),
            (err, Role::Text, "错误"),
            (panel, Role::TabPanel, "面板"),
        ] {
            tree.register(id, role, name).unwrap();
        }
        tree.set_live_region(btn, Some(LiveRegion::Assertive));
        tree.set_relation(btn, AxRelation::Controls, Some(panel))
            .unwrap();
        tree.set_relation(btn, AxRelation::LabelledBy, Some(lbl))
            .unwrap();
        tree.set_relation(btn, AxRelation::ErrorMessage, Some(err))
            .unwrap();
        tree.set_relation(btn, AxRelation::DescribedBy, Some(desc))
            .unwrap();
        let a_high = AxAgentAction {
            name: String::from("zeta"),
            description: String::from("永久删除"),
            risk: RiskTier::Destructive,
        };
        let a_low = AxAgentAction {
            name: String::from("alpha"),
            description: String::from("查看详情"),
            risk: RiskTier::ReadOnly,
        };
        tree.set_agent_actions(btn, vec![a_high.clone(), a_low.clone()]);
        let update = tree.take_tree_update().unwrap();
        let bytes = encode_tree_update(&update, &tree);
        assert_eq!(bytes[0], ACCESSKIT_WIRE_VERSION);
        assert_eq!(ACCESSKIT_WIRE_VERSION, 4);

        // Reversed insertion order must yield byte-identical wire output.
        let mut tree2 = AccessibilityTree::default();
        for (id, role, name) in [
            (btn, Role::Button, "删除"),
            (lbl, Role::Text, "标签"),
            (desc, Role::Text, "说明"),
            (err, Role::Text, "错误"),
            (panel, Role::TabPanel, "面板"),
        ] {
            tree2.register(id, role, name).unwrap();
        }
        tree2.set_live_region(btn, Some(LiveRegion::Assertive));
        tree2
            .set_relation(btn, AxRelation::DescribedBy, Some(desc))
            .unwrap();
        tree2
            .set_relation(btn, AxRelation::ErrorMessage, Some(err))
            .unwrap();
        tree2
            .set_relation(btn, AxRelation::LabelledBy, Some(lbl))
            .unwrap();
        tree2
            .set_relation(btn, AxRelation::Controls, Some(panel))
            .unwrap();
        tree2.set_agent_actions(btn, vec![a_low, a_high]);
        let update2 = tree2.take_tree_update().unwrap();
        assert_eq!(bytes, encode_tree_update(&update2, &tree2));

        // Encoder sorts and truncates >256 agent actions to MAX_WIRE_AGENT_ACTIONS (256).
        let mut big_tree = AccessibilityTree::default();
        let n = nid(9, 1);
        big_tree.register(n, Role::Button, "big").unwrap();
        let many: Vec<AxAgentAction> = (0..260u16)
            .rev()
            .map(|i| AxAgentAction {
                name: format!("act_{i:03}"),
                description: format!("d{i}"),
                risk: RiskTier::ReadOnly,
            })
            .collect();
        big_tree.set_agent_actions(n, many);
        let big_update = big_tree.take_tree_update().unwrap();
        let big_bytes = encode_tree_update(&big_update, &big_tree);
        // Header: 1(ver) + 4(changed_n) + 8(node) + 1(role) + 2(len) + 3("big") + 2(states) + 1(intent) + 1(rect=0) + 1(live) + 1(rel=0) = 25
        let act_count = u16::from_le_bytes(big_bytes[25..27].try_into().unwrap());
        assert_eq!(usize::from(act_count), MAX_WIRE_AGENT_ACTIONS);
    }
}
