//! 稳定节点句柄(规范 §4.3 逐字对齐)。

/// 64-bit 代际稳定节点句柄:渲染树、AccessKit 与 MCP @eN 的唯一真相源(SSOT)。
///
/// 出处:core-engine §4.3 L291-297。`generation` 保证槽位复用时旧句柄自动失效。
/// `Ord` 供事件总线审批盾保护集(`BTreeSet<NodeId>`)等有序容器使用;
/// 序仅在同类句柄间比较有意义,不承载跨树语义。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct NodeId {
    /// 槽位索引(arena 下标)。
    pub index: u32,
    /// 槽位代龄:每轮回收 +1,用于旧句柄失效检测。
    pub generation: u32,
}
