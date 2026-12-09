# Phase 1 · L-M1 forma-layout 零拷贝布局适配器 详细设计

状态:设计定稿,实现中。真相源:`docs/architecture/core-engine.md` §4.4 + 总纲 L77。
实现级细化(本文件);规范常量/红线不动,本文件只落"怎么实现"。

## 1. 目标与范围

L-M1 交付 §4.4 的零拷贝布局通路:为内核保留树(`forma_kernel::RetainedTree`)直接实现
Taffy 的树 Trait,布局结果原地写回 `LayoutCacheTable`,全程零中间树拷贝。

- In:风格表(`StyleTable`)、零拷贝适配器(`LayoutWorld`)、布局缓存表(`LayoutCacheTable`)、
  ContentClamp 求解器(EI-03)、hit_test(L-M1 几何矩形投影,服务 forma-ax/HITL)。
- Out:Parley 文本测量(L-M2,叶子暂用显式 width/height)、渲染(§4.5 双路径)、
  容器查询(§4.4 重排 ≤4 轮由内核 `FrameScheduler::run_layout_passes` 承担,L-M1 接 1 个集成测试)。
- 红线对齐:layout 仅依赖 kernel;无 `unsafe`;错误经 `FormaError`;公共 API 无借用生命周期。

## 2. taffy 接入事实(0.9.2,vendored 已核对)

- 依赖登记:AGENTS.md「外部依赖登记」表,taffy 0.9(default-features=false,
  features=[std,flexbox,grid,block_layout])。
- 需实现 Trait 及关键签名(逐字核对自 `src/tree/traits.rs`):
  `TraversePartialTree`(child_ids/child_count/get_child_id + `type ChildIter<'a>`)、
  `LayoutPartialTree`(get_core_container_style/set_unrounded_layout/compute_child_layout)、
  `CacheTree`(cache_get/cache_store/cache_clear)、`RoundTree`(get/set_final_layout)、
  `LayoutFlexboxContainer`/`LayoutGridContainer`/`LayoutBlockContainer`(容器+子项风格 getter)。
- 计算入口:`compute_flexbox_layout` / `compute_grid_layout` / `compute_block_layout`
  (按 `Style::display` 分派);叶子 `compute_leaf_layout(inputs, style, resolve, measure)`;
  缓存 `compute_cached_layout(tree, node, inputs, compute_fn)`;取整 `round_layout(tree, root)`。
- `taffy::NodeId(u64)`:`NodeId::new(u64)` 构造,`From<u64>`/`Into<u64>`。

## 3. 结构与数据流

```
run_layout(&RetainedTree, root, viewport, &mut StyleTable, &mut LayoutCacheTable)
  → LayoutWorld<'a>{ tree, styles, cache }  // 三个借用合体,实现全部树 Trait
  → compute_cached_layout(world, root, viewport 输入, dispatch)
  → round_layout(world, root)               // 未取整→取整双份缓存
  → LayoutCacheTable{ unrounded: BTreeMap<NodeId, Layout>, final_: BTreeMap<NodeId, Layout> }
```

- NodeId 映射:内核 `NodeId{index:u32,generation:u32}` ↔ taffy u64 =
  `(generation as u64) << 32 | index`(`pack`/`unpack` 私有函数,代际错配直接 `FormaError::InvalidNodeId`)。
- StyleTable:`BTreeMap<NodeId, taffy::Style>`。taffy::Style 自身实现全部 Style Trait,
  getter 直接克隆返回(`type CoreContainerStyle<'a> = taffy::Style` 等关联类型直配)。
- compute_child_layout 分派:`style.display` = Flex→compute_flexbox_layout,
  Grid→compute_grid_layout,Block→compute_block_layout,None(叶子)→
  compute_leaf_layout(空测量闭包,L-M1 无文本)。
- ChildIter:内核 `RetainedTree::children(parent)`(owned Vec<NodeId>)→ `IntoIter` 包装。
- LayoutCacheTable 每节点附 16 槽测量缓存(taffy `Cache` 语义:精确匹配
  known_dimensions/available_space/run_mode),由 CacheTree 转发。

## 4. ContentClamp(EI-03,L-M1 版)

`content_clamp(style, font_px: f32, cjk: bool) -> (min_width, max_width)`:
拉丁正文 45–75ch(ch=0.6·font_px,占位常数,forma-text 落地后换真实度量),
CJK 正文 25–40 字(字宽=font_px)。作为 taffy Style 的 min/max width 注入,
一等布局参数而非渲染期裁剪。占比/行高不在 L-M1。

## 5. hit_test(投影基元,forma-ax/HITL 消费)

`hit_test(cache: &LayoutCacheTable, tree: &RetainedTree, root, point) -> Option<NodeId>`:
沿 final_ 布局矩形递归;命中者取最深且兄弟序最后(画序=文档序,顶层=末尾)→
逆序 DFS 后回溯返回。矩形含节点自身 offset+size(取整后)。

## 6. 与内核帧循环接线

- P3 驱动范围:只沿 `DIRTY_LAYOUT|DIRTY_TEXT` 子树(L-M1 以 `dirty_roots: Option<&[NodeId]>`
  透传,Some 时先对子树标脏裁剪;None=全树,测试与冷启动用)。
- 迟滞:集成测试用 `FrameScheduler::run_layout_passes`:每轮跑 run_layout,
  比较根内容宽度,`PassOutcome` 稳定/变化遵循 ±4.0dp;≤4 轮熔断由内核保证。
- 布局期禁回写业务 Signal:本 crate 无 Signal 访问,天然合规。

## 7. 测试计划(行为化命名,一个测试一个行为)

1. `flex_row_positions_children` — 100×100 视口,行向 2×50px 子节点,断言 x=0/50。
2. `grid_two_by_two_placements` — 2×2 grid,断言四子节点矩形。
3. `clamp_latin_bounds_45_75ch` / `clamp_cjk_bounds_25_40` — 边界数值。
4. `hit_test_returns_topmost_child` — 兄弟重叠时取后者。
5. `hysteresis_settles_within_pass_cap` — 内核调度器驱动,宽度波动收敛 ≤4 轮。
6. `stale_generation_node_is_rejected` — 打包代际错配返回 InvalidNodeId。

## 8. 门禁与预算

四门禁(macOS + podman Linux 同跑):fmt / clippy -D warnings / cargo test --workspace /
`cargo build -p forma-kernel --no-default-features`。LOC 预算只盯 kernel ≤15000
(forma-layout 为适配层,不计入内核预算,但保持精简)。

## 9. 规范映射

| §4.4 条款 | 模块 |
| --- | --- |
| 零拷贝树接入(L77) | world.rs Trait 实现 |
| 结果原地写回缓存表 | cache.rs LayoutCacheTable |
| Display 分派三种算法 | world.rs compute_child_layout |
| ContentClamp 一等参数(EI-03) | clamp.rs |
| 布局矩形→hit_test 投影 | cache.rs::hit_test |
| P3 脏子树驱动+≤4 轮 | lib.rs::run_layout + 调度器集成测试 |
