# PHASE-2 ENGINE · R-M4 脏矩形(Damage Rects)

> 上下游:R-M3 帧间增量重绘(scene_changed 计数)之上,把「变了多少项」推进为
> 「变了哪些区域」;为 R-M5(按脏矩形裁剪场景、局部重绘)提供几何契约。
> 当前后端(`vello_cpu` 全帧重绘)暂不消费,契约先行。

## 1. 契约

`TickReport` 新增:

```rust
/// 本帧相对上一帧的脏矩形(设备像素,左上原点,已按视口裁剪)。
/// 空数组表示视觉结果与上一帧完全一致;首帧为整视口。
pub damage: Vec<Rect>,
```

- 坐标系与 `SceneItem` 一致:设备像素、左上原点、非预乘 RGBA 无影响。
- 后端可选择整帧重绘(忽略 `damage`),契约不强制局部化。
- `MAX_DAMAGE_RECTS = 32`:合并后仍超过 32 块时退化为整视口(避免绘制调用爆炸)。

## 2. 算法

1. **逐项差分**:`prev[i]` 与 `next[i]` 不相等时,取「旧包围盒 ∪ 新包围盒」;
   新增项取新包围盒,删除项取旧包围盒。
2. **包围盒**:
   - `SceneItem::Rect` → `rect ∩ clip`(裁剪为空则忽略该变化);
   - `SceneItem::Path` → 控制点包络(贝塞尔控制点凸包,保守覆盖,近似无害)∩ clip。
3. **合并**:相交矩形迭代合并(两两相交并集,直到不动点)。
4. **裁剪**:合并结果逐个与视口求交;空集丢弃。

## 3. 不变量

- I1 无变化帧 `damage = []`(与 R-M3 `scene_changed == 0` 同帧一致)。
- I2 每个脏矩形 ⊆ 视口。
- I3 视觉变化区域被脏矩形并集覆盖(保守超集;不保证最小)。
- I4 引擎不因 `damage` 改变其他相位行为(布局/提交路径与 R-M3 完全相同)。

## 4. 边界与已知限制

- 前序兄弟删除导致后续节点平移补位时,原位置可视结果不变 → 不产生脏矩形,
  仅腾空区域进入脏矩形(测试 `damage_covers_vacated_area_when_child_removed`)。
- 文本字形路径按控制点包络取界,曲率大的字形可能略大;只影响效率不影响正确性。
- 透明度/过渡动画每帧整树变化时,`damage` 即整树包围盒(仍 ≤ 32 块,
  通常合并为 1..2 块);R-M5 可按子树裁剪。

## 5. 验证

| 测试 | 断言 |
| --- | --- |
| `damage_empty_for_identical_frames` | 相同帧 `damage == []` |
| `damage_covers_old_and_new_bounds_on_scroll` | 滚动帧覆盖旧位置与视口裁剪后的新位置 |
| `damage_covers_vacated_area_when_child_removed` | 删除尾子节点时覆盖腾空区域 |
| `damage_rects_merge_when_overlapping` | 重叠变化合并为一块(≥30×30) |
| `damage_is_clipped_to_viewport` | 视口外变化不产生脏矩形;部分越界被裁剪 |

- `forma-engine` 64 测试通过;workspace 全量门禁与 podman Linux 交叉验证照常。
