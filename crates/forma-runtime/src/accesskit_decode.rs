//! 共享 AccessKit 增量线格式解码器(`SPEC-04-R1.4`)。
//!
//! 统一收敛 v1 / v2 / v3 语义树增量解码(自 macOS 壳层抽离),
//! 供 macOS / Windows / Linux / iOS / Android / HarmonyOS / Web 共享唯一实现。
//! 所有载荷视为不可信输入:版本不符、截断、非法 UTF-8、越界存在字节或尾部多余字节
//! 一律整体拒绝返回 `None`,绝不做部分应用。

/// 解码后的 v1 语义更新(`u64 = index << 32 | generation`,与内核 `NodeId` 一致)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedTreeUpdate {
    /// 窗口内语义变更的存活节点。
    pub changed: Vec<u64>,
    /// 已注销节点。
    pub removed: Vec<u64>,
    /// 变更后的焦点;未变更为 `None`。
    pub focus: Option<u64>,
}

/// 解码后的 v2/v3 节点语义载荷。
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedNodeV2 {
    /// 节点 ID(`index << 32 | generation`)。
    pub id: u64,
    /// 角色(`forma_kernel::Role as u8`)。
    pub role: u8,
    /// 无障碍名称(UTF-8)。
    pub name: String,
    /// 状态位(`forma_kernel::AxStates::bits`)。
    pub states: u16,
    /// 行动意图(`forma_kernel::ActionIntent as u8`)。
    pub intent: u8,
    /// 布局矩形镜像(v3,ADR-010): `[x, y, width, height]`,左上原点逻辑像素;
    /// v2 载荷恒为 `None`。
    pub rect: Option<[f32; 4]>,
}

/// 解码后的 v2/v3 语义更新。
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedTreeUpdateV2 {
    /// 窗口内语义变更的存活节点(带语义载荷)。
    pub changed: Vec<DecodedNodeV2>,
    /// 已注销节点 ID。
    pub removed: Vec<u64>,
    /// 变更后的焦点;未变更为 `None`。
    pub focus: Option<u64>,
}

/// 按版本字节自动分派的解码结果。
#[derive(Clone, Debug, PartialEq)]
pub enum DecodedUpdate {
    /// v1 载荷(仅节点 ID 集合)。
    V1(DecodedTreeUpdate),
    /// v2/v3 载荷(带角色/名称/状态/动作及可选矩形)。
    V2(DecodedTreeUpdateV2),
}

/// 单一共享 AccessKit 增量解码器(`SPEC-04-R1.4`)。
#[derive(Clone, Copy, Debug, Default)]
pub struct AccessKitDecoder;

impl AccessKitDecoder {
    /// 创建解码器。
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// 按首字节版本号分派解码 v1/v2/v3 载荷;未知版本或坏载荷返回 `None`。
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<DecodedUpdate> {
        match bytes.first().copied()? {
            1 => decode_tree_update_v1(bytes).map(DecodedUpdate::V1),
            2 => decode_tree_update_v2(bytes).map(DecodedUpdate::V2),
            3 => decode_tree_update_v3(bytes).map(DecodedUpdate::V2),
            _ => None,
        }
    }

    /// 解码 v1 载荷。
    #[must_use]
    pub fn decode_v1(bytes: &[u8]) -> Option<DecodedTreeUpdate> {
        decode_tree_update_v1(bytes)
    }

    /// 解码 v2 载荷。
    #[must_use]
    pub fn decode_v2(bytes: &[u8]) -> Option<DecodedTreeUpdateV2> {
        decode_tree_update_v2(bytes)
    }

    /// 解码 v3 载荷。
    #[must_use]
    pub fn decode_v3(bytes: &[u8]) -> Option<DecodedTreeUpdateV2> {
        decode_tree_update_v3(bytes)
    }
}

/// 增量合并一次 v2/v3 语义更新到已有无障碍元素表与焦点状态。
///
/// 语义:
/// 1. 从 `elements` 移除所有出现在 `decoded.removed` 中的节点;
/// 2. 对 `decoded.changed` 中每个节点:已存在则原地替换,否则追加;
/// 3. 若 `decoded.focus` 为 `Some(id)` 则更新 `*focus`;若当前焦点被移除则置 `None`。
///
/// 未出现在 `changed` 与 `removed` 中的既有节点保持不变。
pub fn merge_ax_update<T>(
    elements: &mut Vec<T>,
    focus: &mut Option<u64>,
    decoded: &DecodedTreeUpdateV2,
    map_node: impl Fn(&DecodedNodeV2) -> T,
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

/// 解码 v1 线格式载荷。
#[must_use]
pub fn decode_tree_update_v1(bytes: &[u8]) -> Option<DecodedTreeUpdate> {
    let mut cur = Cursor::new(bytes);
    if cur.next_u8()? != 1 {
        return None;
    }
    let changed_n = cur.next_u32()?;
    let mut changed = Vec::new();
    for _ in 0..changed_n {
        changed.push(cur.next_node()?);
    }
    let removed_n = cur.next_u32()?;
    let mut removed = Vec::new();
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

/// 解码 ADR-009 v2 线格式载荷。
#[must_use]
pub fn decode_tree_update_v2(bytes: &[u8]) -> Option<DecodedTreeUpdateV2> {
    decode_v2_or_v3(bytes, 2, false)
}

/// 解码 ADR-010 v3 线格式载荷(changed 节点尾部附带可选 `[x, y, w, h]`)。
#[must_use]
pub fn decode_tree_update_v3(bytes: &[u8]) -> Option<DecodedTreeUpdateV2> {
    decode_v2_or_v3(bytes, 3, true)
}

fn decode_v2_or_v3(
    bytes: &[u8],
    expected_version: u8,
    with_rect: bool,
) -> Option<DecodedTreeUpdateV2> {
    let mut cur = Cursor::new(bytes);
    if cur.next_u8()? != expected_version {
        return None;
    }
    let changed_n = cur.next_u32()?;
    let mut changed = Vec::new();
    for _ in 0..changed_n {
        let id = cur.next_node()?;
        let role = cur.next_u8()?;
        let name_len = usize::from(cur.next_u16()?);
        let name_bytes = cur.take(name_len)?;
        let name = String::from_utf8(name_bytes.to_vec()).ok()?;
        let states = cur.next_u16()?;
        let intent = cur.next_u8()?;
        let rect = if with_rect {
            let present = cur.next_u8()?;
            if present > 1 {
                return None;
            }
            if present == 1 {
                let x = f32::from_le_bytes(cur.take(4)?.try_into().ok()?);
                let y = f32::from_le_bytes(cur.take(4)?.try_into().ok()?);
                let width = f32::from_le_bytes(cur.take(4)?.try_into().ok()?);
                let height = f32::from_le_bytes(cur.take(4)?.try_into().ok()?);
                Some([x, y, width, height])
            } else {
                None
            }
        } else {
            None
        };
        changed.push(DecodedNodeV2 {
            id,
            role,
            name,
            states,
            intent,
            rect,
        });
    }
    let removed_n = cur.next_u32()?;
    let mut removed = Vec::new();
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
    Some(DecodedTreeUpdateV2 {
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

    fn next_node(&mut self) -> Option<u64> {
        let idx = self.next_u32()?;
        let generation = self.next_u32()?;
        Some((u64::from(idx) << 32) | u64::from(generation))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_kernel::{AccessibilityTree, NodeId, Rect, Role, TreeUpdate};

    use super::*;

    fn node(index: u32) -> NodeId {
        NodeId {
            index,
            generation: 7,
        }
    }

    fn pack(node: &NodeId) -> u64 {
        (u64::from(node.index) << 32) | u64::from(node.generation)
    }

    #[test]
    fn decoder_dispatches_v1_v2_v3_and_rejects_unknown_version() {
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
        assert!(matches!(
            AccessKitDecoder::decode(&update.encode()),
            Some(DecodedUpdate::V1(_))
        ));
        assert!(matches!(
            AccessKitDecoder::decode(&update.encode_v2(&tree)),
            Some(DecodedUpdate::V2(_))
        ));
        match AccessKitDecoder::decode(&update.encode_v3(&tree)).unwrap() {
            DecodedUpdate::V2(v3) => {
                assert_eq!(v3.changed[0].rect, Some([1.0, 2.0, 30.0, 40.0]));
            }
            DecodedUpdate::V1(_) => panic!("expected V2 variant for v3 payload"),
        }
        assert!(AccessKitDecoder::decode(&[99, 0, 0]).is_none());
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
        let initial = DecodedTreeUpdateV2 {
            changed: vec![
                DecodedNodeV2 {
                    id: 1,
                    role: Role::Button as u8,
                    name: "保存".to_owned(),
                    states: 0,
                    intent: 0,
                    rect: None,
                },
                DecodedNodeV2 {
                    id: 2,
                    role: Role::TextInput as u8,
                    name: "标题".to_owned(),
                    states: 0,
                    intent: 0,
                    rect: None,
                },
                DecodedNodeV2 {
                    id: 3,
                    role: Role::Checkbox as u8,
                    name: "启用".to_owned(),
                    states: 0,
                    intent: 0,
                    rect: None,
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
        let delta = DecodedTreeUpdateV2 {
            changed: vec![
                DecodedNodeV2 {
                    id: 1,
                    role: Role::Button as u8,
                    name: "提交".to_owned(),
                    states: 0,
                    intent: 0,
                    rect: None,
                },
                DecodedNodeV2 {
                    id: 4,
                    role: Role::Switch as u8,
                    name: "夜间".to_owned(),
                    states: 0,
                    intent: 0,
                    rect: None,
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
    fn decode_v1_roundtrips_and_rejects_corruption() {
        let update = TreeUpdate {
            changed: vec![node(1), node(3)],
            removed: vec![node(9)],
            focus: Some(node(3)),
        };
        let bytes = update.encode();
        let decoded = decode_tree_update_v1(&bytes).expect("valid v1");
        assert_eq!(decoded.changed, vec![pack(&node(1)), pack(&node(3))]);
        assert_eq!(decoded.removed, vec![pack(&node(9))]);
        assert_eq!(decoded.focus, Some(pack(&node(3))));
        assert!(decode_tree_update_v1(&bytes[..bytes.len() - 1]).is_none());
    }
}
