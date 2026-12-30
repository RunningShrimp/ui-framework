//! 共享 AccessKit v4 增量线格式解码器(`SPEC-04-R1.4` / `SPEC-V4-06-R4` / `ADR-010`)。
//!
//! 统一收敛 v4 语义树增量解码(含 `LiveRegion`、`AxRelation`、`agent_actions`),
//! 供各端平台壳层共享唯一实现。
//! 所有载荷视为不可信输入:版本不符、截断、非法 UTF-8、越界判别值、重复/乱序关系、
//! 超限计数或尾部多余字节一律整体拒绝返回 `None`,绝不做部分应用。

use forma_kernel::{AxRelation, LiveRegion, RiskTier};

const MAX_WIRE_AGENT_ACTIONS: usize = 256;

/// Overflow-safe element count check for 32-bit (`wasm32`) and 64-bit targets.
fn ensure_count(rem: usize, count: u32, min_elem: usize) -> Option<usize> {
    let n = usize::try_from(count).ok()?;
    let need = n.checked_mul(min_elem)?;
    (rem >= need).then_some(n)
}

/// 解码后的节点间语义关系。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DecodedRelation {
    pub(crate) kind: AxRelation,
    pub(crate) target: u64,
}

/// 解码后的 Agent 工具动作元数据。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DecodedAgentAction {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) risk: RiskTier,
}

/// 解码后的节点语义载荷。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DecodedNode {
    /// 节点 ID(`index << 32 | generation`)。
    pub(crate) id: u64,
    /// 角色(`forma_kernel::Role as u8`)。
    pub(crate) role: u8,
    /// 无障碍名称(UTF-8)。
    pub(crate) name: String,
    /// 状态位(`forma_kernel::AxStates::bits`)。
    pub(crate) states: u16,
    /// 行动意图(`forma_kernel::ActionIntent as u8`)。
    pub(crate) intent: u8,
    /// 布局矩形镜像(ADR-010): `[x, y, width, height]`,左上原点逻辑像素。
    pub(crate) rect: Option<[f32; 4]>,
    /// 实时播报策略。
    pub(crate) live_region: LiveRegion,
    /// 出向语义关系(判别值严格升序)。
    pub(crate) relations: Vec<DecodedRelation>,
    /// 节点 Agent 工具动作元数据(按 `(name, risk, description)` 排序,最多 256 条)。
    pub(crate) agent_actions: Vec<DecodedAgentAction>,
}

impl DecodedNode {
    #[cfg_attr(all(target_arch = "wasm32", not(test)), allow(dead_code))]
    pub(crate) fn relations_tuples(&self) -> Vec<(AxRelation, u64)> {
        self.relations.iter().map(|r| (r.kind, r.target)).collect()
    }

    #[cfg_attr(all(target_arch = "wasm32", not(test)), allow(dead_code))]
    pub(crate) fn agent_action_tuples(&self) -> Vec<(String, String, RiskTier)> {
        self.agent_actions
            .iter()
            .map(|a| (a.name.clone(), a.description.clone(), a.risk))
            .collect()
    }
}

/// 解码后的语义更新。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DecodedTreeUpdate {
    /// 窗口内语义变更的存活节点(带语义载荷)。
    pub(crate) changed: Vec<DecodedNode>,
    /// 已注销节点 ID。
    pub(crate) removed: Vec<u64>,
    /// 变更后的焦点;未变更为 `None`。
    pub(crate) focus: Option<u64>,
}

/// 增量合并一次 v4 语义更新到已有无障碍元素表与焦点状态。
///
/// 语义:
/// 1. 从 `elements` 移除所有出现在 `decoded.removed` 中的节点;
/// 2. 对 `decoded.changed` 中每个节点:已存在则原地替换,否则追加;
/// 3. 若 `decoded.focus` 为 `Some(id)` 则更新 `*focus`;若当前焦点被移除则置 `None`。
///
/// 未出现在 `changed` 与 `removed` 中的既有节点保持不变。
#[cfg_attr(all(target_arch = "wasm32", not(test)), allow(dead_code))]
pub(crate) fn merge_ax_update<T>(
    elements: &mut Vec<T>,
    focus: &mut Option<u64>,
    decoded: &DecodedTreeUpdate,
    map_node: impl Fn(&DecodedNode) -> T,
    node_id: impl Fn(&T) -> u64,
) {
    if !decoded.removed.is_empty() {
        elements.retain(|el| !decoded.removed.contains(&node_id(el)));
        if let Some(focused_id) = *focus
            && decoded.removed.contains(&focused_id)
        {
            *focus = None;
        }
    }
    for node in &decoded.changed {
        let mapped = map_node(node);
        if let Some(existing) = elements.iter_mut().find(|el| node_id(el) == node.id) {
            *existing = mapped;
        } else {
            elements.push(mapped);
        }
    }
    if let Some(next_focus) = decoded.focus {
        *focus = Some(next_focus);
    }
}

/// 解码 ADR-010 / SPEC-V4-06-R4 无损 v4 线格式载荷(拒绝 v1/v2/v3 及任何越界/损坏载荷)。
#[must_use]
#[cfg_attr(all(target_arch = "wasm32", not(test)), allow(dead_code))]
pub(crate) fn decode_tree_update(bytes: &[u8]) -> Option<DecodedTreeUpdate> {
    let mut cur = Cursor::new(bytes);
    if cur.next_u8()? != 4 {
        return None;
    }
    let changed_raw = cur.next_u32()?;
    let changed_n = ensure_count(cur.remaining(), changed_raw, 19)?;
    let mut changed = Vec::with_capacity(changed_n);
    for _ in 0..changed_n {
        let id = cur.next_node()?;
        let role = cur.next_u8()?;
        let name = cur.next_str_u16()?;
        let states = cur.next_u16()?;
        let intent = cur.next_u8()?;
        if intent > 2 {
            return None;
        }
        let present = cur.next_u8()?;
        if present > 1 {
            return None;
        }
        let rect = if present == 1 {
            let x = f32::from_le_bytes(cur.take(4)?.try_into().ok()?);
            let y = f32::from_le_bytes(cur.take(4)?.try_into().ok()?);
            let width = f32::from_le_bytes(cur.take(4)?.try_into().ok()?);
            let height = f32::from_le_bytes(cur.take(4)?.try_into().ok()?);
            if ![x, y, width, height].iter().all(|v| v.is_finite()) {
                return None;
            }
            Some([x, y, width, height])
        } else {
            None
        };
        let live_region = LiveRegion::from_u8(cur.next_u8()?)?;
        let rel_count = cur.next_u8()?;
        if usize::from(rel_count) > AxRelation::COUNT {
            return None;
        }
        let rel_n = ensure_count(cur.remaining(), u32::from(rel_count), 9)?;
        let mut relations = Vec::with_capacity(rel_n);
        let mut prev_kind: Option<u8> = None;
        for _ in 0..rel_n {
            let raw_kind = cur.next_u8()?;
            let kind = AxRelation::from_u8(raw_kind)?;
            if prev_kind.is_some_and(|p| raw_kind <= p) {
                return None;
            }
            prev_kind = Some(raw_kind);
            let target = cur.next_node()?;
            relations.push(DecodedRelation { kind, target });
        }
        let action_count = cur.next_u16()?;
        if usize::from(action_count) > MAX_WIRE_AGENT_ACTIONS {
            return None;
        }
        let act_n = ensure_count(cur.remaining(), u32::from(action_count), 5)?;
        let mut agent_actions = Vec::with_capacity(act_n);
        for _ in 0..act_n {
            let act_name = cur.next_str_u16()?;
            let description = cur.next_str_u16()?;
            let risk = RiskTier::from_u8(cur.next_u8()?)?;
            agent_actions.push(DecodedAgentAction {
                name: act_name,
                description,
                risk,
            });
        }
        changed.push(DecodedNode {
            id,
            role,
            name,
            states,
            intent,
            rect,
            live_region,
            relations,
            agent_actions,
        });
    }
    let removed_raw = cur.next_u32()?;
    let removed_n = ensure_count(cur.remaining(), removed_raw, 8)?;
    let mut removed = Vec::with_capacity(removed_n);
    for _ in 0..removed_n {
        removed.push(cur.next_node()?);
    }
    let focus_byte = cur.next_u8()?;
    if focus_byte > 1 {
        return None;
    }
    let focus = if focus_byte == 1 {
        Some(cur.next_node()?)
    } else {
        None
    };
    if cur.pos != bytes.len() {
        return None;
    }
    Some(DecodedTreeUpdate {
        changed,
        removed,
        focus,
    })
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), ()> {
        if self.remaining() < buf.len() {
            return Err(());
        }
        buf.copy_from_slice(&self.bytes[self.pos..self.pos + buf.len()]);
        self.pos += buf.len();
        Ok(())
    }

    fn next_u8(&mut self) -> Option<u8> {
        if self.remaining() < 1 {
            return None;
        }
        let b = self.bytes[self.pos];
        self.pos += 1;
        Some(b)
    }

    fn next_u16(&mut self) -> Option<u16> {
        let mut buf = [0u8; 2];
        self.read_exact(&mut buf).ok()?;
        Some(u16::from_le_bytes(buf))
    }

    fn next_u32(&mut self) -> Option<u32> {
        let mut buf = [0u8; 4];
        self.read_exact(&mut buf).ok()?;
        Some(u32::from_le_bytes(buf))
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        if self.remaining() < len {
            return None;
        }
        let slice = &self.bytes[self.pos..self.pos + len];
        self.pos += len;
        Some(slice)
    }

    fn next_str_u16(&mut self) -> Option<String> {
        let len = usize::from(self.next_u16()?);
        let raw = self.take(len)?;
        String::from_utf8(raw.to_vec()).ok()
    }

    fn next_node(&mut self) -> Option<u64> {
        let idx = self.next_u32()?;
        let generation = self.next_u32()?;
        Some((u64::from(idx) << 32) | u64::from(generation))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_kernel::{AccessibilityTree, NodeId, Rect, Role};

    use super::*;

    fn node(index: u32) -> NodeId {
        NodeId {
            index,
            generation: 7,
        }
    }

    #[test]
    fn decode_v4_roundtrips_and_rejects_other_versions_or_corruption() {
        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::Button, "保存").unwrap();
        tree.update_rect(
            node(1),
            Rect {
                x: 1.0,
                y: 2.0,
                width: 30.0,
                height: 40.0,
            },
        )
        .unwrap();
        let update = tree.take_tree_update().unwrap();
        let v4_bytes = forma_runtime::encode_tree_update(&update, &tree);
        let decoded = decode_tree_update(&v4_bytes).expect("valid v4");
        assert_eq!(decoded.changed.len(), 1);
        assert_eq!(decoded.changed[0].name, "保存");
        assert_eq!(decoded.changed[0].rect, Some([1.0, 2.0, 30.0, 40.0]));
        for bad_ver in [1u8, 2, 3] {
            let mut bad = v4_bytes.clone();
            bad[0] = bad_ver;
            assert!(decode_tree_update(&bad).is_none());
        }
        assert!(decode_tree_update(&[99, 0, 0]).is_none());
        assert!(decode_tree_update(&v4_bytes[..v4_bytes.len() - 1]).is_none());
        // Tail after height f32: live(1)+rel(1)+act(2)+removed(4)+focus(1) = 9 bytes; height starts at len - 13.
        let height_offset = v4_bytes.len() - 13;
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut non_finite = v4_bytes.clone();
            non_finite[height_offset..height_offset + 4].copy_from_slice(&bad.to_le_bytes());
            assert!(decode_tree_update(&non_finite).is_none());
        }
        let mut trailing = v4_bytes;
        trailing.push(0);
        assert!(decode_tree_update(&trailing).is_none());
    }

    #[test]
    fn macos_accesskit_delta_preserves_unchanged_and_removes_deleted() {
        #[derive(Clone, Debug, PartialEq)]
        struct Entry {
            id: u64,
            name: String,
        }

        let mut elements = Vec::new();
        let mut focus = None;

        // 初始帧: 节点 1, 2, 3, 焦点在节点 2。
        let initial = DecodedTreeUpdate {
            changed: vec![
                DecodedNode {
                    id: 1,
                    role: Role::Button as u8,
                    name: "保存".to_owned(),
                    states: 0,
                    intent: 0,
                    rect: None,
                    live_region: LiveRegion::Off,
                    relations: Vec::new(),
                    agent_actions: Vec::new(),
                },
                DecodedNode {
                    id: 2,
                    role: Role::TextInput as u8,
                    name: "标题".to_owned(),
                    states: 0,
                    intent: 0,
                    rect: None,
                    live_region: LiveRegion::Off,
                    relations: Vec::new(),
                    agent_actions: Vec::new(),
                },
                DecodedNode {
                    id: 3,
                    role: Role::Checkbox as u8,
                    name: "启用".to_owned(),
                    states: 0,
                    intent: 0,
                    rect: None,
                    live_region: LiveRegion::Off,
                    relations: Vec::new(),
                    agent_actions: Vec::new(),
                },
            ],
            removed: Vec::new(),
            focus: Some(2),
        };
        merge_ax_update(
            &mut elements,
            &mut focus,
            &initial,
            |n| Entry {
                id: n.id,
                name: n.name.clone(),
            },
            |e| e.id,
        );
        assert_eq!(elements.len(), 3);
        assert_eq!(focus, Some(2));

        // 增量帧: 只改节点 1 名称, 删除节点 2(焦点应被清空), 新增节点 4, 保留节点 3 不动。
        let delta = DecodedTreeUpdate {
            changed: vec![
                DecodedNode {
                    id: 1,
                    role: Role::Button as u8,
                    name: "提交".to_owned(),
                    states: 0,
                    intent: 0,
                    rect: None,
                    live_region: LiveRegion::Off,
                    relations: Vec::new(),
                    agent_actions: Vec::new(),
                },
                DecodedNode {
                    id: 4,
                    role: Role::Switch as u8,
                    name: "夜间".to_owned(),
                    states: 0,
                    intent: 0,
                    rect: None,
                    live_region: LiveRegion::Off,
                    relations: Vec::new(),
                    agent_actions: Vec::new(),
                },
            ],
            removed: vec![2],
            focus: None,
        };
        merge_ax_update(
            &mut elements,
            &mut focus,
            &delta,
            |n| Entry {
                id: n.id,
                name: n.name.clone(),
            },
            |e| e.id,
        );

        assert_eq!(
            elements,
            vec![
                Entry {
                    id: 1,
                    name: "提交".to_owned(),
                },
                Entry {
                    id: 3,
                    name: "启用".to_owned(),
                },
                Entry {
                    id: 4,
                    name: "夜间".to_owned(),
                },
            ]
        );
        assert_eq!(focus, None);
    }

    #[test]
    fn decode_v4_roundtrips_and_rejects_v3_and_corrupt_payloads() {
        use forma_kernel::{AxAgentAction, AxRelation, LiveRegion, RiskTier};

        let mut tree = AccessibilityTree::default();
        let btn = node(1);
        let lbl = node(2);
        let desc = node(3);
        let err = node(4);
        let ctrl = node(5);
        for (id, role, name) in [
            (btn, Role::Button, "保存"),
            (lbl, Role::Text, "标签"),
            (desc, Role::Text, "说明"),
            (err, Role::Text, "错误"),
            (ctrl, Role::TabPanel, "面板"),
        ] {
            tree.register(id, role, name).unwrap();
        }
        tree.update_rect(
            btn,
            Rect {
                x: 1.0,
                y: 2.0,
                width: 30.0,
                height: 40.0,
            },
        )
        .unwrap();
        tree.set_live_region(btn, Some(LiveRegion::Assertive));
        tree.set_relation(btn, AxRelation::Controls, Some(ctrl))
            .unwrap();
        tree.set_relation(btn, AxRelation::LabelledBy, Some(lbl))
            .unwrap();
        tree.set_relation(btn, AxRelation::ErrorMessage, Some(err))
            .unwrap();
        tree.set_relation(btn, AxRelation::DescribedBy, Some(desc))
            .unwrap();
        tree.set_agent_actions(
            btn,
            vec![
                AxAgentAction {
                    name: String::from("zeta"),
                    description: String::from("删除"),
                    risk: RiskTier::Destructive,
                },
                AxAgentAction {
                    name: String::from("alpha"),
                    description: String::from("读取"),
                    risk: RiskTier::ReadOnly,
                },
            ],
        );
        tree.set_focus(Some(btn)).unwrap();
        let update = tree.take_tree_update().unwrap();
        let v4 = forma_runtime::encode_tree_update(&update, &tree);
        assert_eq!(v4[0], 4);
        let decoded = decode_tree_update(&v4).expect("valid v4");
        let n = decoded.changed.iter().find(|n| n.id == pack(btn)).unwrap();
        assert_eq!(n.live_region, LiveRegion::Assertive);
        assert_eq!(
            n.relations,
            vec![
                DecodedRelation {
                    kind: AxRelation::DescribedBy,
                    target: pack(desc),
                },
                DecodedRelation {
                    kind: AxRelation::ErrorMessage,
                    target: pack(err),
                },
                DecodedRelation {
                    kind: AxRelation::LabelledBy,
                    target: pack(lbl),
                },
                DecodedRelation {
                    kind: AxRelation::Controls,
                    target: pack(ctrl),
                },
            ]
        );
        assert_eq!(
            n.agent_actions,
            vec![
                DecodedAgentAction {
                    name: String::from("alpha"),
                    description: String::from("读取"),
                    risk: RiskTier::ReadOnly,
                },
                DecodedAgentAction {
                    name: String::from("zeta"),
                    description: String::from("删除"),
                    risk: RiskTier::Destructive,
                },
            ]
        );
        assert_eq!(decoded.focus, Some(pack(btn)));

        // Reject versions 1, 2, 3, 99.
        for bad_ver in [1u8, 2, 3, 99] {
            let mut bad = v4.clone();
            bad[0] = bad_ver;
            assert!(decode_tree_update(&bad).is_none(), "version {bad_ver}");
        }
        // Reject DoS huge changed_n = u32::MAX.
        let mut huge = v4.clone();
        huge[1..5].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_tree_update(&huge).is_none());

        // Single bare node crafted tests for live/relation/action/intent/risk bounds.
        let craft = |live: u8, rels: &[(u8, u64)], actions: &[(&str, &str, u8)], intent: u8| {
            let mut b = vec![4u8];
            b.extend_from_slice(&1u32.to_le_bytes()); // changed_n = 1
            b.extend_from_slice(&1u32.to_le_bytes()); // idx
            b.extend_from_slice(&1u32.to_le_bytes()); // gen
            b.push(Role::Button as u8);
            b.extend_from_slice(&2u16.to_le_bytes());
            b.extend_from_slice(b"ok");
            b.extend_from_slice(&0u16.to_le_bytes()); // states
            b.push(intent);
            b.push(0); // rect absent
            b.push(live);
            b.push(rels.len() as u8);
            for &(k, target) in rels {
                b.push(k);
                b.extend_from_slice(&((target >> 32) as u32).to_le_bytes());
                b.extend_from_slice(&(target as u32).to_le_bytes());
            }
            b.extend_from_slice(&(actions.len() as u16).to_le_bytes());
            for &(name, desc, risk) in actions {
                b.extend_from_slice(&(name.len() as u16).to_le_bytes());
                b.extend_from_slice(name.as_bytes());
                b.extend_from_slice(&(desc.len() as u16).to_le_bytes());
                b.extend_from_slice(desc.as_bytes());
                b.push(risk);
            }
            b.extend_from_slice(&0u32.to_le_bytes()); // removed_n = 0
            b.push(0); // focus absent
            b
        };
        assert!(decode_tree_update(&craft(3, &[], &[], 0)).is_none()); // bad live_region
        assert!(decode_tree_update(&craft(0, &[], &[], 3)).is_none()); // bad intent
        assert!(decode_tree_update(&craft(0, &[(4, 1)], &[], 0)).is_none()); // bad rel_kind
        assert!(decode_tree_update(&craft(0, &[(1, 1), (1, 2)], &[], 0)).is_none()); // dup rel
        assert!(decode_tree_update(&craft(0, &[(2, 1), (1, 2)], &[], 0)).is_none()); // desc rel
        assert!(
            decode_tree_update(&craft(0, &[(0, 1), (1, 2), (2, 3), (3, 4), (4, 5)], &[], 0))
                .is_none()
        ); // rel_count = 5
        assert!(decode_tree_update(&craft(0, &[], &[("a", "b", 3)], 0)).is_none()); // bad risk

        let acts_256: Vec<(&str, &str, u8)> = vec![("a", "b", 0); 256];
        assert!(decode_tree_update(&craft(0, &[], &acts_256, 0)).is_some());
        let acts_257: Vec<(&str, &str, u8)> = vec![("a", "b", 0); 257];
        assert!(decode_tree_update(&craft(0, &[], &acts_257, 0)).is_none());

        // Off-by-4 boundary checks: `remaining()` must be evaluated *after* reading the 4-byte count.
        // changed_n = 1 needs 19 bytes *after* the 5-byte header (24 total); 19 total bytes would
        // pass the old pre-consume check (19 >= 19) but must be rejected now (15 < 19).
        let mut changed_boundary = vec![4u8];
        changed_boundary.extend_from_slice(&1u32.to_le_bytes());
        changed_boundary.resize(19, 0);
        assert!(decode_tree_update(&changed_boundary).is_none());

        // removed_n = 1 needs 8 bytes *after* the 4-byte removed count; 8 bytes total (4 count + 4 pad)
        // would pass the old pre-consume check (8 >= 8) but must be rejected now (4 < 8).
        let mut removed_boundary = vec![4u8];
        removed_boundary.extend_from_slice(&0u32.to_le_bytes()); // changed_n = 0
        removed_boundary.extend_from_slice(&1u32.to_le_bytes()); // removed_n = 1
        removed_boundary.extend_from_slice(&[0u8; 4]);
        assert!(decode_tree_update(&removed_boundary).is_none());
    }

    fn pack(n: NodeId) -> u64 {
        (u64::from(n.index) << 32) | u64::from(n.generation)
    }
}
