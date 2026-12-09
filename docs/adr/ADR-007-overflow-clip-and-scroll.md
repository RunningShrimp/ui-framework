# ADR-007：溢出裁剪与滚动偏移（场景裁剪矩形 + P0 命中平移）

- 状态：已接受（2026-12-09）
- 关联：core-engine §4.1（P0/P5 相位）、§4.4（布局盒）、总纲 §4.5（P5 场景与录制帧）；ADR-005（帧循环总编）

## 背景

`RecordedSceneFrame` 的 `SceneItem::{Rect, Path}` 只携带几何与颜色，没有裁剪概念。仓库需要最小可用的「可滚动容器」：内容超出容器盒时被裁掉，滚动时整体平移。vello_cpu 0.5 提供 `push_clip_rect`/`push_clip_layer`/`pop_clip`，能力已就绪；缺的是自顶向下的契约：场景如何表达裁剪、引擎如何按样式求交、命中测试如何随滚动平移。

## 决策

1. **场景项携带裁剪**：`SceneItem::{Rect, Path}` 增加 `clip: Option<Rect>`（设备像素、与祖先裁剪求交后的结果；`None` 表示不裁剪）。后端在绘制该 item 期间执行 push_clip_rect→draw→pop_clip。可选字段保持「场景即帧」的纯数据契约，录制帧仍可序列化/回放。
2. **内核提供矩形求交**：`Rect::intersect(self, other) -> Option<Rect>`，空交返回 `None`。裁剪矩形为半开区间。
3. **样式来源**：t 树 `Style.overflow: Point<Overflow>`（taffy 0.9）。`overflow.y != Visible` 的节点把自身盒作为子树的裁剪矩形，与祖先裁剪求交（空交 → 零尺寸矩形，子树不可见也不可命中）。
4. **滚动偏移**：`FrameEngine.scroll: BTreeMap<NodeId, f32>` + `set_scroll_offset`（负值/NaN 钳 0，未注册节点 `InvalidOperation`）。P5 录制时子节点原点减去父节点偏移；命中测试使用同一平移，保证「看到哪里、点到哪里」一致。
5. **P0 命中**：引擎提供 `hit_test_scrolled`（考虑滚动与裁剪的 DFS，返回最深命中）；Wheel 事件在 P0 派发后由 `scroll_wheel` 步进最近的「可滚动祖先」（`overflow.y != Visible`），偏移钳制在 `[0, 内容高 - 视口高]`，内容高取直接子项包围盒底边。
6. **输入契约**：`EngineInput` 增加 `delta: f32`（Wheel 垂直增量 px，其他事件为 0）。

## 后果

- 后端只需按 `clip` 执行裁剪，不知道滚动语义；换后端零契约变更。
- 布局层不需要感知滚动（缓存布局保持未平移坐标），平移只在录制与命中两处发生，避免布局失效。
- 已知边界（M2 补）：滚动不产生布局变化，因此不触发 P3；虚拟列表、滚动条绘制、惯性/回弹、水平滚动与 hit_test 的滚动碰撞检测留待组件层 ScrollView 契约。
- 测试：引擎 `wheel_scrolls_container_and_clamps_to_extent`、`hit_test_translates_through_scroll_offsets`、`tick_with_inputs_wheel_scrolls_container`；demo 90px 视口 4×30 行列表（scroll=40）双皮肤 PNG 核验。

## 备选方案

- 在布局层直接平移坐标：会让滚动触发重排，违反 P3 迟滞目标；且后端与命中都需二次换算，弃用。
- 用 `push_clip_layer`（路径裁剪）表达矩形裁剪：矩形裁剪更便宜且语义更准，路径裁剪留给未来的自定义形状裁剪。
