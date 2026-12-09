# PHASE 1 · 文本 M4c — 光标(Caret)渲染(实现级设计)

> 规范锚点:Platform 规范「文本编辑与光标」、core-engine §4.4 文本测量契约。
> 上游:`PHASE-1-TEXT-M4B-SELECTION.md`(选区)。本里程碑交付**光标几何与渲染**,
> 编辑输入状态机(按键/IME)属 M8.2。

## 1. 范围

- 新增:按字节索引取光标矩形,在场景中绘制于字形与选区之上。
- 不在范围:光标闪烁节拍(引擎不持有时钟,由宿主每帧传入 `visible` 或重绘决策)、
  IME 组合文本、按键编辑状态机(M8.2)。

## 2. 文本层(`forma-text`)

`TextEngine::caret_rect(text, spec, spans, available_width, byte_index) -> Option<Rect>`:

- 与测量/轮廓/选区同源构建 parley 布局(`build_layout_spans` + `break_all_lines`);
- `Cursor::from_byte_index(index, Affinity::Downstream)` + `Cursor::geometry(&layout, 2.0)`
  得到行内矩形(宽固定 2px 逻辑像素,高为该行行高);
- `byte_index` 越界钳制到 `text.len()`;非 UTF-8 边界由 parley 游标吸附到最近簇;
- 空文本返回 `None`。

## 3. 引擎层(`forma-engine`)

- 字段:`caret: BTreeMap<NodeId, usize>`(请求的字节索引)、
  `caret_rects: BTreeMap<NodeId, Rect>`(预计算绝对坐标)、
  `caret_color: [u8; 4]`(预乘 RGBA,默认正文墨色 `[24,24,27,255]`);
- 方法:`set_text_caret(node, byte_index)` / `clear_text_caret(node)`;
- 相位归属:矩形在 `refresh_glyphs`(P3 后、&mut)与字形/选区同源计算并存档;
  `collect_scene`(&self)只读,按 **字形 → 选区 → 光标** 顺序追加(光标在最上层);
- 闪烁:引擎不持有节拍;宿主按 500ms 翻转 `visible` 或仅在可见帧绘制,
  `prefers-reduced-motion` 时保持常亮(与 M4c 演示一致)。

## 4. 验收

- 单元(`forma-text`):`caret_rect_tracks_byte_index` —— 索引越大 x 越大、
  不越行尾、空文本无光标。
- 引擎:`text_caret_draws_after_glyphs` —— 光标 `SceneItem::Rect` 在字形之后,
  颜色等于 `caret_color`。
- 演示:`cargo run -p forma-rust-dsl --example caret_demo` 产出
  `target/caret-demo/caret-default.png`,肉眼确认光标条位于「里」字之后。
- 门禁:fmt/clippy -D warnings/workspace 测试/no_std/podman Linux/wasm32。

## 5. 后续

- M8.2:按键 → 光标移动(字符/词/行)、Shift 选区扩展、IME 组合文本桥;
- 闪烁节拍与无障碍:`prefers-reduced-motion` 降级为常亮,屏幕阅读器焦点不依赖闪烁。
