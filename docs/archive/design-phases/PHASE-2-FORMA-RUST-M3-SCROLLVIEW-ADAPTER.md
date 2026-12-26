# PHASE-2 Forma-Rust M3 · ScrollView 前端适配器详细设计

> 状态:已实现(2026-12-09)。上游契约:`docs/design/PHASE-2-SCROLLVIEW-CONTRACT-DESIGN.md`
> (`ScrollViewProps`);引擎侧:ADR-007(溢出裁剪 + 滚动偏移)。

## 1. 范围

把 `forma-design` 的 `ScrollViewProps` 契约物化为 Forma-Rust 视图树:

- `ScrollView::new(props, height_dp)` + `.push(child)`;
- 展开为「裁剪容器 + 内容子项」:`to_element()` 生成 `Element`(方向/gap/padding/视口高
  `overflow_hidden`);
- 挂载期对直属内容子项清零 `flex_shrink`(内容不被视口压缩,超出即溢出供滚动);
- AX 按 `props.ax_role()` 与 `name` 登记(宿主 P2 校验);
- 滚动交互沿用引擎 `scroll_wheel`(P0 指针路径:最近可滚动祖先 → `max_scroll` →
  `set_scroll_offset` 钳制),前端不重复实现。

非目标:横向滚动缺省、惯性、滚动条绘制、嵌套滚动的焦点仲裁(交后续里程碑)。

## 2. 数据流

```
ScrollViewProps(design 契约)
  └─ ScrollView::to_element() → Element(Container: Direction/height/overflow_hidden)
        └─ mount_view → NodeArena + StyleTable(overflow: Hidden) + AX 登记
              └─ pin_children_against_shrink(child flex_shrink=0)
                    └─ engine.tick → 布局 → P5 场景裁剪(ADR-007)
                          └─ tick_with_inputs(Wheel) → engine.scroll_wheel → 偏移生效
```

## 3. 契约映射

| 契约字段 | 树/样式落点 |
| --- | --- |
| `orientation` | `flex_direction`:Vertical→Column,Horizontal→Row |
| `gap_dp` / `padding_dp` | `Style.gap` / `Style.padding` |
| 视口高 | `Style.size.height = height_dp` + 双向 `Overflow::Hidden` |
| `ax_role` / `name` | 语义登记(`Semantic{node, role, name}`) |
| `focusable` / `wheel_step_dp` | 引擎滚动行为与宿主焦点序列(本层直通,不新增状态) |

## 4. 更新语义

`update()` 沿用 M2 差量规则:`View::ScrollView` 与同族同形(容器)按同一规则原地改写元素
样式;子项按位置差量。`same_kind` 视 ScrollView 为容器族,与 Element 可互换(形状一致时)。

## 5. 测试

- `scroll_view_mounts_clipped_container_with_pinned_children`:overflow=Hidden、视口高、
  内容子项 flex_shrink=0、语义登记 Generic+名称;
- `wheel_scrolls_mounted_scroll_view`:内容高于视口时 `scroll_wheel` 生效并钳制偏移;
- `update_rewrites_scroll_view_name`:同名更新原地改写名称。

## 6. 门禁

macOS 四门禁 + podman Linux(`rust:1.99-trixie`)全绿;240 测试(workspace)。
