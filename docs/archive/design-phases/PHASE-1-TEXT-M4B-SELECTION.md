# PHASE 1 · 文本 M4b — 选区高亮(实现级设计)

> 规范锚点:Platform 规范「文本选择与编辑」能力、core-engine §4.4 文本测量契约。
> 上游:`docs/design/PHASE-1-TEXT-M4-RICH-TEXT.md`(富文本 span)。本里程碑交付**选区渲染**,
> 光标/IME 编辑属 M8.2/M4c。

## 1. 范围

- 新增:按字节区间计算选中矩形,并在场景中**绘制于字形之上**的半透明高亮。
- 不在范围:鼠标拖拽选区的输入状态机、双击选词、光标绘制、IME 组合文本(后续里程碑)。

## 2. 文本层(`forma-text`)

`TextEngine::selection_rects(text, spec, spans, available_width, start, end) -> Vec<Rect>`:

- 与测量/轮廓同源构建 parley 布局(含富文本 span),按 `available_width` 折行;
- `Cursor::from_byte_index(start, Downstream)` / `(end, Upstream)` + `Selection::new`
  再取 `Selection::geometry(&layout)`(与 parley 编辑器同源,逐行返回 `BoundingBox`);
- 矩形折算为 `forma_kernel::Rect`(布局空间,原点为文本布局左上角);
- 空文本、`start >= end`、`start >= len` 返回空;`end` 超出钳制到 `text.len()`;
  非 UTF-8 边界由 parley 游标吸附到最近簇,不 panic。

## 3. 布局/引擎层

- `LeafText` 不变;选区属于**瞬时交互状态**,不进布局缓存。
- `FrameEngine` 新增:
  - `selection: BTreeMap<NodeId, (usize, usize)>` — 节点 → 字节区间;
  - `selection_rects: BTreeMap<NodeId, Vec<Rect>>` — 预计算矩形(绝对坐标);
  - `selection_color: [u8; 4]` — 预乘 RGBA,默认 accent `#3B82F6` @ alpha 120
    (`[28, 61, 116, 120]`);
  - `set_text_selection(node, start, end)` / `clear_text_selection(node)`。
- 相位归属:矩形在 `refresh_glyphs`(布局后、P5 场景构建前)与字形同源计算并缓存;
  `collect_scene` 只读,保证 P5 无文本塑形开销与时序抖动(§4.1 P3 后禁重入塑形)。
- 绘制顺序:节点字形 `SceneItem::Path` 之后追加 `SceneItem::Rect`(clip 沿用容器),
  即高亮覆盖在文字上;颜色预乘避免渲染层二次换算。

## 4. 验收

- 单元(`forma-text`):
  - `selection_rects_cover_selected_portion` — 前 5 字符一条矩形、宽高为正且小于全宽;
  - `collapsed_selection_yields_no_rects` — `start==end` 空;越界 `end` 钳制。
- 引擎(`forma-engine`):
  - `text_selection_draws_overlay_after_glyphs` — 场景中选区矩形位置在字形路径之后,
    颜色等于 `selection_color`。
- 演示:`cargo run -p forma-rust-dsl --example selection_demo` 产出
  `target/selection-demo/selection-default.png`,肉眼确认「这段」高亮且文字仍可读。
- 门禁:fmt/clippy -D warnings/workspace 测试/no_std/podman Linux/wasm32。

## 5. 后续

- M4c:光标(Caret)矩形与闪烁节拍(受 `prefers-reduced-motion` 降级);
- M8.2:PointerDown/Drag/PointerUp → 字节区间状态机 + Shift 扩展;平台 IME 组合文本桥。
