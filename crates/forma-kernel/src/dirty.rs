//! 节点级增量脏标记(规范 §4.3 代码块逐字对齐;手写位掩码,零依赖)。

/// 节点级增量脏标记位掩码(驱动 P2–P7 精准剪枝)。
///
/// 出处:core-engine §4.3 L299-311;不引入 bitflags 依赖,由内核自实现等价语义。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct DirtyFlags(u16);

impl DirtyFlags {
    /// 需重算四轴样式与 DLP Token。
    pub const STYLE: Self = Self(1 << 0);
    /// 需重跑 Taffy 布局。
    pub const LAYOUT: Self = Self(1 << 1);
    /// 文本内容/字号/缩放变化,需重跑 Parley。
    pub const TEXT: Self = Self(1 << 2);
    /// 需重录 Vello Scene Fragment。
    pub const PAINT: Self = Self(1 << 3);
    /// 仅位移/缩放/透明度变化(跳过重排与重录,纯 GPU 矩阵合成,§4.3 快路径)。
    pub const TRANSFORM_ONLY: Self = Self(1 << 4);
    /// 需推送 AccessKit TreeUpdate 与 MCP 快照 Diff。
    pub const SEMANTICS: Self = Self(1 << 5);
    /// 子树存在脏节点,自顶向下遍历剪枝标记。
    pub const SUBTREE_DIRTY: Self = Self(1 << 6);
    /// 全部六个节点级脏位(不含 `SUBTREE_DIRTY`)。
    pub const NODE_DIRTY_ALL: Self = Self(0x003F);
    /// 脏标记上行传播掩码 = `STYLE|LAYOUT|TEXT|PAINT`(`TRANSFORM_ONLY/SEMANTICS` 不上行)。
    pub const UPDATE_FLAGS: Self = Self(0x000F);
    /// 全部已知位(含 `SUBTREE_DIRTY`)。
    const ALL_KNOWN: Self = Self(0x007F);

    /// 原始位。
    #[must_use]
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// 从原始位构造,截断未知位。
    #[must_use]
    pub const fn from_bits_truncate(bits: u16) -> Self {
        Self(bits & Self::ALL_KNOWN.0)
    }

    /// 是否不含任何位。
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 是否完整包含 `other` 的所有位。
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// 是否与 `other` 存在任一公共位。
    #[must_use]
    pub const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// 并集。
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// 置位。
    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// 清位。
    pub fn remove(&mut self, other: Self) {
        self.0 &= !other.0;
    }

    /// 是否置了 STYLE。
    #[must_use]
    pub const fn style_changed(self) -> bool {
        self.intersects(Self::STYLE)
    }

    /// 是否置了 LAYOUT。
    #[must_use]
    pub const fn needs_layout(self) -> bool {
        self.intersects(Self::LAYOUT)
    }

    /// 是否置了 TEXT。
    #[must_use]
    pub const fn needs_text_shaping(self) -> bool {
        self.intersects(Self::TEXT)
    }

    /// 是否置了 PAINT。
    #[must_use]
    pub const fn needs_repaint(self) -> bool {
        self.intersects(Self::PAINT)
    }

    /// 是否含变换级变更位(TRANSFORM_ONLY 零重排快路径判定)。
    #[must_use]
    pub const fn transform_only(self) -> bool {
        self.intersects(Self::TRANSFORM_ONLY)
    }

    /// 按给定掩码判定是否存在脏位。
    #[must_use]
    pub const fn is_dirty(self, mask: Self) -> bool {
        self.intersects(mask)
    }

    /// 上行传播掩码(§4.3:仅样式/布局/文本/绘制四类参与父链合并)。
    #[must_use]
    pub const fn update_flags(self) -> Self {
        Self::UPDATE_FLAGS
    }
}

impl core::ops::BitOr for DirtyFlags {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl core::ops::BitAnd for DirtyFlags {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
}

impl core::ops::BitOrAssign for DirtyFlags {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn dirty_flag_constants_match_spec_layout() {
        assert_eq!(DirtyFlags::STYLE.bits(), 1 << 0);
        assert_eq!(DirtyFlags::LAYOUT.bits(), 1 << 1);
        assert_eq!(DirtyFlags::TEXT.bits(), 1 << 2);
        assert_eq!(DirtyFlags::PAINT.bits(), 1 << 3);
        assert_eq!(DirtyFlags::TRANSFORM_ONLY.bits(), 1 << 4);
        assert_eq!(DirtyFlags::SEMANTICS.bits(), 1 << 5);
        assert_eq!(DirtyFlags::SUBTREE_DIRTY.bits(), 1 << 6);
        assert_eq!(DirtyFlags::NODE_DIRTY_ALL.bits(), 0x003F);
        assert_eq!(DirtyFlags::UPDATE_FLAGS.bits(), 0x000F);
    }

    #[test]
    fn convenience_predicates_match_constituents() {
        let flags = DirtyFlags::STYLE | DirtyFlags::TRANSFORM_ONLY;
        assert!(flags.style_changed());
        assert!(flags.transform_only());
        assert!(!flags.needs_layout());
        assert!(!flags.needs_text_shaping());
        assert!(!flags.needs_repaint());
        assert!(flags.is_dirty(DirtyFlags::UPDATE_FLAGS));
        let empty = DirtyFlags::default();
        assert!(empty.is_empty());
        assert!(!empty.style_changed());
    }
}
