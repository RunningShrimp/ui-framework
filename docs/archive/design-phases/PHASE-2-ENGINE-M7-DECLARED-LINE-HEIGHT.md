# E-M7 详设:声明行高贯通(叶子文本 → 文本层的唯一出口)

状态:已实现(提交见工作日志)
范围:`crates/forma-engine`(`bridge.rs`、`engine.rs`)与 `crates/forma-text/src/spec.rs`(布局缓存键);不动内核、布局层。
前置:[core-engine §4.4](../architecture/core-engine-and-ergonomic-api.md) 文本栈;L-M4(提交 `75f0eef`)把 `line_height_px` 加进 `LeafText` 与 `FrameEngine::set_leaf_text`。

## 1. 缺陷与作废声明

### 1.1 现象

`FrameEngine::set_leaf_text(node, text, font_size, weight, Some(30.0))` 声明行高 30px 后:

| 观测点 | 期望 | 实测(修复前) |
| --- | --- | --- |
| 定宽 200 列内 35 个 14px 汉字(3 行)的布局高 | 90 | 60 |
| 光标从第 1 行行首移到第 2 行行首的下移量 | 30 | 20 |
| 字形行顶间距(60 宽叶子内「HHHH HHHH HHHH HHHH」) | 30 | 19 / 20 |

三处都停在字体度量默认行高(14px 字号下为 20px)。

### 1.2 根因

引擎里每一处构造 `TextStyleSpec` 的地方都写死 `line_height_px: None`:

- `crates/forma-engine/src/bridge.rs:35–40`(`TextBridgeAdapter::measure`)
- `crates/forma-engine/src/bridge.rs:67–72`(`measure_min_content`)
- `crates/forma-engine/src/engine.rs:810–815`(`needs_second_pass` 复测)
- `crates/forma-engine/src/engine.rs:858–863`(`refresh_glyphs`,字形/选区/光标共用)

此外还有两处各自独立的失效缺口,样式贯通之后才暴露出来:

- `FrameEngine::layout_inputs` 的叶子指纹只混入内容字节、字重、字号、span 与 `multiline`,不含 `line_height_px`——即使样式贯通了,「只改行高」也不会触发重排。
- 文本层布局缓存键 `ShapeKey::of(text, spec)`(`crates/forma-text/src/spec.rs`)只混入文本、字体栈、字号、字重,不含行高。即使触发了重排,同文本同字号、只改行高的度量也会命中旧行高的缓存布局(实测:行高 30 改 40 后布局高仍为 90)。

### 1.3 作废留痕

**作废对象**:提交 `75f0eef` 的说明口径「wire DLP type scale into text engine」,以及 2026-12-09 22:50 工作日志与交接账本 `handoff-20261209-225026.md` 中「LeafText/engine 五参贯通」「行高经 TypeScale 折算」的表述。

同一批记录里「`ShapeKey` 按行高区分」「行高进入布局缓存键」的表述一并作废:`ShapeKey::of` 当时没有混入行高。

**作废原因**:行高参数只被存进 `LeafText`,引擎四处文本规格构造点从未把它传给文本层,文本层缓存键也没有行高分量,DLP 行高百分比至今没有任何一处生效。字号(font_size)与字重(weight)两个参数是真正贯通的,不在作废范围内。

**后续**:`forma-ax::typography::text_style(tokens, role)` 自 L-M4 起给出的行高在本里程碑之后才首次生效。

## 2. 方案

### 2.1 唯一出口

在 `bridge.rs` 增加两个 crate 内函数,作为「叶子文本 → 文本层输入」的唯一出口:

```rust
pub(crate) fn text_style(leaf: &LeafText) -> TextStyleSpec;
pub(crate) fn text_spans(leaf: &LeafText) -> Vec<TextSpanSpec>;
// AX-M17 起改名为 text_style_at_scale(leaf, text_scale) / text_spans_at_scale(leaf, text_scale):
// 出口多带一个环境倍率入参,见 PHASE-3-AX-M17-ADAPTIVE-ENV.md §2.3。
```

`text_style` 的取值规则:

| 字段 | 取值 | 说明 |
| --- | --- | --- |
| `font_size` | `leaf.font_size` | 布局单位 px |
| `weight` | `leaf.weight` | CSS 字重 |
| `stack` | `FontStack::EmbeddedNotoSans` | 跨平台确定性首选 |
| `line_height_px` | `leaf.line_height_px`,且必须有限并 > 0,否则按 `None` | `None` = 字体度量默认;不做四舍五入,原样交给文本层 |

行高的合法性判断放在出口而不是各调用点:调用方只需给出意图,非法值(NaN、无穷、0、负数)一律退回默认行高,不 panic、不产生负高度。

### 2.2 调用点替换

| 调用点 | 原状 | 改为 |
| --- | --- | --- |
| `bridge.rs` `measure` | 手写 spec + 手写 span 映射 | `text_style(leaf)` + `text_spans(leaf)` |
| `bridge.rs` `measure_min_content` | 同上 | 同上 |
| `engine.rs` `needs_second_pass` | 手写 spec | `text_style(leaf)` |
| `engine.rs` `refresh_glyphs` | 手写 spec + 三处重复的 span 映射 | `text_style(leaf)` + `text_spans(leaf)` |

span 映射现有四份逐字相同的副本(`bridge.rs:47–52`、`engine.rs:875–880`、`engine.rs:895–903`、`engine.rs:928–936`),收敛为一份。

### 2.3 失效与缓存

失效要经过两道关,缺一不可:

1. 引擎侧:`layout_inputs` 的叶子指纹新增 `line_height_px` 的位模式(`None` 记 0),只改行高也会触发重排。
2. 文本层:`ShapeKey::of` 在字重之后追加行高位模式(`None` 记 0;正有限浮点数的位模式不会是 0,与 `None` 无碰撞)。同一份已排版布局同时服务于度量、字形轮廓、选区与光标,所以键里必须带行高。

塑形(字形选择)本身与行高无关,但本实现没有独立的塑形缓存条目可复用,行高不同即视为不同布局。这是用少量重复塑形换取正确性;行高在运行期很少变化,代价可接受。

本里程碑不新增任何缓存项。

### 2.4 字形、光标、选区同源

`refresh_glyphs` 用同一份 `spec` 产出字形轮廓、选区矩形与光标矩形,所以行高一旦贯通,三者的行距必然一致;测试分别断言这三处。

### 2.5 影响面

- DLP 行高首次真正生效:`forma-ax::typography::text_style(tokens, role)` 给出的行高(字号 × 百分比)进入所有 demo 与示例。默认 DLP 的 `line_height_pct` 是 140:正文 14px → 19.6px(字体度量默认约 20px),标题 20px → 28px,说明文字 12px → 16.8px;块高会随之变化,布局矩形是取整后的值。
- 富文本叶子同源:`set_leaf_rich_text` 也带 `line_height_px` 入参(§2.6),span 只覆盖字重与字号,行高是整叶一个声明值。

### 2.6 富文本叶子

`FrameEngine::set_leaf_rich_text(node, text, font_size, weight, line_height_px, spans)` 与 `set_leaf_text` 同序:行高是整叶一个声明值,span 只覆盖字重与字号。`None` 沿用字体度量;span 字号大于叶字号时,自然行盒按最大字号撑开,声明行高小于它时字形可能越出行盒,由调用方(设计语言适配层)保证。

本节为提交 `9198df4` 之后同里程碑补做:首版详设把它登记为「本里程碑不做」的边界,复核时判定该 API 全仓只有两处调用(引擎测试与 `crates/forma-rust-dsl/examples/rich_text_demo.rs`),没有外部调用方,补做不需要迁移成本,当场补齐。

## 3. 测试

全部在 `crates/forma-engine/src/engine.rs` 的 `#[cfg(test)] mod tests`,夹具 `line_height_fixture(line_height)`:视口 480×320,根为 200 宽的自适应高列,叶子文本为 35 个 14px 汉字。

| 测试 | 验证的行为 |
| --- | --- |
| `declared_line_height_sets_wrapped_layout_height` | 声明行高 30 时,3 行文本布局高为 90 |
| `declared_line_height_spaces_glyph_lines` | 字形行顶依次相距 30(4 行) |
| `declared_line_height_spaces_caret_lines` | 光标跨一行下移 30 |
| `default_line_height_is_kept_when_none_is_declared` | 未声明行高时保持字体度量默认(3 行高 60) |
| `line_height_only_change_triggers_relayout` | 文本、字号不变,仅行高从 30 改为 40,布局高从 90 变为 120 |
| `declared_line_height_applies_to_rich_text_leaf` | 富文本叶子声明行高 30:4 行布局高 120,字形行顶依次相距 30 |
| `rich_text_line_height_change_triggers_relayout` | 富文本叶子仅行高从 30 改为 40,布局高从 120 变为 160 |
| `rich_text_default_line_height_is_kept_when_none_is_declared` | 富文本叶子未声明行高时保持字体度量默认(4 行约 80) |
| `bridge.rs` `invalid_line_height_falls_back_to_default` | 0、负数、NaN、无穷的行高在出口处退回 `None` |
| `forma-text` spec `different_line_height_yields_different_key` | 行高不同则布局缓存键不同 |
| `forma-text` engine `line_height_change_is_not_hidden_by_layout_cache` | 同一引擎内同文本先默认行高、再行高 30,第二次度量高 = 30 × 行数 |

## 4. 边界与登记

- 不改 `LeafText`、不改文本层 API、不改内核。
- 富文本行高(作废留痕):首版此处写「`set_leaf_rich_text` 的签名没有行高入参……属文本层里程碑,本里程碑不做」,该口径作废——原因:该 API 没有外部调用方,补做只是加一个入参,不需要另立里程碑;已由 §2.6 落地。
- 行高是「声明值」而不是夹取值:引擎不限制行高上限,过大的行高由调用方(设计语言适配层)负责。

## 5. 门禁

`cargo fmt --all --check`、`cargo clippy --workspace --all-targets --all-features -- -D warnings`、`cargo test --workspace --no-fail-fast`、`cargo build -p forma-kernel --no-default-features`、内核 LOC ≤ 15000(本里程碑内核不变)、podman Linux(`rust:1.99-trixie`,命名卷 `forma-cargo-target`)交叉验证。

## 6. 与后续里程碑的关系

AX-M17(`set_adaptive_env`,系统字号倍率)已在本出口上落地(原计划「仍只经 `text_style` 一处」作废:span 字号需要单独缩放,出口是成对的两个):`text_style_at_scale(leaf, text_scale)` 与 `text_spans_at_scale(leaf, text_scale)`,字号、行高、span 字号同比缩放;无倍率的 `text_style` / `text_spans` 已删除,调用点一律显式传倍率。详见 `PHASE-3-AX-M17-ADAPTIVE-ENV.md` §2.2。
