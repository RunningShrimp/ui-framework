//! 单一世界坐标几何索引(`GeometryIndex`, SPEC-02-R2.3)。
//!
//! 每帧 P3 布局结束后单次遍历生成,为每个活节点保存:
//! - `world_rect`:累加祖先偏移 + `fade.offset_y()` - 祖先 `scroll`
//! - `clip_rect`:双轴裁剪(`overflow.x != Visible || overflow.y != Visible`)
//! - `paint_order`:严格递增的绘制序(DFS 先序,后绘制兄弟值更大)
//! - `node_alpha`:从根累乘的入场透明度
//!
//! 绘制、逆序命中测试、HitSlop、AccessKit v3 与 `hit_rect` 全部只读本索引。

use forma_kernel::{NodeArena, NodeId, NodeTable, Rect};
use forma_layout::{Display, LayoutCacheTable, Overflow, StyleTable};

use crate::motion::TransitionRuntime;

/// 单个活节点的世界坐标几何快照。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GeometryEntry {
    /// 世界坐标包围盒(已累加祖先偏移 + `fade.offset_y()` - 祖先 `scroll`)。
    pub(crate) world_rect: Rect,
    /// 祖先双轴裁剪交集(`None` = 无裁剪)。
    pub(crate) clip_rect: Option<Rect>,
    /// 绘制序(DFS 先序递增;后绘节点值更大,命中测试按降序遍历)。
    pub(crate) paint_order: u32,
    /// 累乘透明度(含祖先入场过渡)。
    pub(crate) node_alpha: f32,
    /// 节点自身边框 + 内边距偏移(文本/选区/光标共用)。
    pub(crate) content_inset: (f32, f32),
    /// 节点内容区可用宽度(扣除边框与内边距,非负)。
    pub(crate) content_width: f32,
}

/// 单一世界坐标几何索引:每帧单次遍历产出,5 大消费方只读。
#[derive(Default)]
pub(crate) struct GeometryIndex {
    entries: NodeTable<GeometryEntry>,
    /// 按 `paint_order` 升序排列的活节点(命中测试 `.iter().rev()` 即为绘制逆序)。
    paint_order: Vec<NodeId>,
}

impl GeometryIndex {
    /// 批量移除已卸载节点条目(线性 `O(|ids| + |paint_order|)`)。
    pub(crate) fn remove_nodes(&mut self, ids: &[NodeId], removed: &NodeTable<()>) {
        for &id in ids {
            self.entries.remove(id);
        }
        self.paint_order.retain(|node| removed.get(*node).is_none());
    }

    /// 查询节点的世界坐标几何快照。
    #[must_use]
    pub(crate) fn get(&self, id: NodeId) -> Option<&GeometryEntry> {
        self.entries.get(id)
    }

    /// 按绘制序升序返回节点切片(供绘制/字形刷新顺序遍历,命中测试逆序遍历)。
    pub(crate) fn paint_order(&self) -> &[NodeId] {
        &self.paint_order
    }

    /// 单次世界坐标遍历重建整张索引。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn rebuild(
        &mut self,
        tree: &NodeArena,
        root: NodeId,
        styles: &StyleTable,
        cache: &LayoutCacheTable,
        motion: &TransitionRuntime,
        opacity: &NodeTable<f32>,
        z_indices: &NodeTable<i16>,
    ) {
        self.entries.clear();
        self.paint_order.clear();
        // (node, origin_x, origin_y, clip, alpha, parent_scale)
        let mut stack: Vec<(NodeId, f32, f32, Option<Rect>, f32, f32)> =
            vec![(root, 0.0, 0.0, None, 1.0, 1.0)];
        while let Some((node, origin_x, origin_y, clip, alpha, parent_scale)) = stack.pop() {
            let layout = cache.final_layout(node);
            let parent_scaled = (parent_scale - 1.0).abs() > f32::EPSILON;
            let (raw_x, raw_y, raw_w, raw_h, inset_x, inset_y, content_width) = match layout {
                Some(l) => {
                    let ix = l.border.left + l.padding.left;
                    let iy = l.border.top + l.padding.top;
                    let cw = (l.size.width
                        - l.border.left
                        - l.border.right
                        - l.padding.left
                        - l.padding.right)
                        .max(0.0);
                    if parent_scaled {
                        (
                            origin_x + l.location.x * parent_scale,
                            origin_y + l.location.y * parent_scale,
                            l.size.width * parent_scale,
                            l.size.height * parent_scale,
                            ix,
                            iy,
                            cw,
                        )
                    } else {
                        (
                            origin_x + l.location.x,
                            origin_y + l.location.y,
                            l.size.width,
                            l.size.height,
                            ix,
                            iy,
                            cw,
                        )
                    }
                }
                None => (origin_x, origin_y, 0.0, 0.0, 0.0, 0.0, 0.0),
            };
            let node_opacity = opacity
                .get(node)
                .copied()
                .filter(|v| v.is_finite())
                .map_or(1.0, |v| v.clamp(0.0, 1.0));
            let (node_alpha, dx, dy, local_scale) = match motion.sample(node) {
                Some((a, dx, dy, scale)) => (
                    alpha * a * node_opacity,
                    if parent_scaled { dx * parent_scale } else { dx },
                    if parent_scaled { dy * parent_scale } else { dy },
                    if scale.is_finite() {
                        scale.max(0.0)
                    } else {
                        1.0
                    },
                ),
                None => (alpha * node_opacity, 0.0, 0.0, 1.0),
            };
            // 以节点自身中心为锚点施加缩放过渡并向子树传播缩放比;scale == 1.0 时保持零漂移恒等。
            let (x, y, width, height, node_scale) = if (local_scale - 1.0).abs() > f32::EPSILON {
                let sw = raw_w * local_scale;
                let sh = raw_h * local_scale;
                (
                    raw_x + dx + (raw_w - sw) * 0.5,
                    raw_y + dy + (raw_h - sh) * 0.5,
                    sw,
                    sh,
                    parent_scale * local_scale,
                )
            } else {
                (raw_x + dx, raw_y + dy, raw_w, raw_h, parent_scale)
            };
            let world_rect = Rect {
                x,
                y,
                width,
                height,
            };
            let order = self.paint_order.len() as u32;
            self.paint_order.push(node);
            self.entries.insert(
                node,
                GeometryEntry {
                    world_rect,
                    clip_rect: clip,
                    paint_order: order,
                    node_alpha,
                    content_inset: (inset_x, inset_y),
                    content_width,
                },
            );

            // 双轴溢出裁剪:任一轴非 Visible 即把子树裁剪到自身世界包围盒内。
            let mut child_clip = clip;
            if let Some(style) = styles.get(node) {
                if style.display == Display::None {
                    continue;
                }
                let clips_x = style.overflow.x != Overflow::Visible;
                let clips_y = style.overflow.y != Overflow::Visible;
                if (clips_x || clips_y) && width > 0.0 && height > 0.0 {
                    child_clip = Some(match clip {
                        Some(outer) => outer.intersect(world_rect).unwrap_or(Rect {
                            x: world_rect.x,
                            y: world_rect.y,
                            width: 0.0,
                            height: 0.0,
                        }),
                        None => world_rect,
                    });
                }
            }
            let raw_scroll = motion.scroll.get(node).copied().unwrap_or(0.0);
            let scroll_offset = if (node_scale - 1.0).abs() > f32::EPSILON {
                raw_scroll * node_scale
            } else {
                raw_scroll
            };
            if let Ok(mut children) = tree.children(node) {
                // 存在显式 z_index 时按升序稳定排序(未设置视为 0),保证绘制与逆序命中均尊重层级。
                if !z_indices.is_empty()
                    && children.iter().any(|child| z_indices.get(*child).is_some())
                {
                    children.sort_by_key(|child| z_indices.get(*child).copied().unwrap_or(0));
                }
                // 逆序压栈以保证 DFS 先序(与绘制顺序严格一致:后绘制兄弟 paint_order 更大)。
                children.reverse();
                for child in children {
                    stack.push((
                        child,
                        x,
                        y - scroll_offset,
                        child_clip,
                        node_alpha,
                        node_scale,
                    ));
                }
            }
        }
    }
}
