# PHASE 1 · 文本 M4 · 富文本 span（实现级设计）

> 状态：已实现（2026-12-10）。规范锚点：core-engine §3.3（文本样式跑与富文本）、§4.4（L1 塑形摘要）。

## 1. 范围

| 项 | 设计 |
| --- | --- |
| span 模型 | 字节偏移闭开区间 + 局部覆盖（字重/字号），不引入 per-span 颜色（颜色属绘制层，仍按节点单色） |
| 形与测 | `TextEngine::build_layout_spans`：基础样式 `push_default` + 每个 span `builder.push(StyleProperty::FontWeight/FontSize, start..end)`；`measure_rich`/`outline_rich` 与普通路径共用同一布局函数 |
| 布局层 | `forma_layout::LeafText` 增 `spans: Vec<LeafSpan>`；`LeafSpan{start,end,weight,size}` 为纯数据（layout 仅依 kernel）。`LeafTextBridge::measure(&LeafText, available)` 改为整叶子入参，避免参数字段膨胀 |
| 引擎层 | `FrameEngine::set_leaf_rich_text(node, text, size, weight, line_height_px, spans)`(行高入参由 [E-M7 §2.6](PHASE-2-ENGINE-M7-DECLARED-LINE-HEIGHT.md) 补入)；字形收集（`refresh_glyphs`）按 span 走 `outline_rich`，run 级字号取自 `Run::font_size()` |
| 边界 | span 起点/终点非 UTF-8 边界或越界 → 跳过该 span（不 panic）；空文本短路 |
| 缓存 | 富文本不进 L1 形态缓存（span 组合维度独立，先保正确性；后续可按 span 指纹扩展键） |

## 2. 既有语义

- 行高：基础样式 `line_height_px` 仍经 `push_default(LineHeight::Absolute)` 生效；span 字号放大时 parley 按行内最大字号取行高（两遍测量机制保证容器高度增长）。
- 与两遍测量（文本 M3）正交：`measure_min_content` 同样走 span 感知路径。

## 3. 验收

- `forma-text`：`rich_span_overrides_size_and_weight_for_the_run`（span 字号 28 的测量高度 > 基础 14；三个汉字各一条轮廓）、`invalid_span_boundaries_are_skipped_without_panic`。
- 演示：`cargo run -p forma-rust-dsl --example rich_text_demo` → `target/rich-demo/rich-default.png`，混排中间段 28px/700 可见且不重叠。
- 门禁：workspace 四门禁 + podman Linux + no_std（与既有流程一致）。

## 4. 后续（M4b）

- 选区模型：`Selection{node, anchor, focus}` + 按 cluster 前进量计算高亮矩形（需 shape cache 暴露 cluster 位置）。
- span 颜色：SceneItem 按 run 拆分或引入 `SpanColor` 表，属于绘制层扩展，需 ADR 评估对增量绘制的影响。
