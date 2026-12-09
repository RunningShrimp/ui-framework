# Phase 6 · wasm 特性拆分（R-M6）

## 背景

`forma-text` 在 M2 启用 `parley/complex-scripts` 后获得 CJK 词典分词（词界/选择质量提升），但该特性携带 ICU4X 词典数据，**wasm 产物 +3.08MB**。桌面/移动端有充足体积预算，wasm 首屏体积敏感——需要按目标裁剪。

## 方案

把「词典分词」提升为 Cargo 特性链，宿主默认开启、wasm 宿主选择性关闭：

```
forma-text:  default = ["cjk-segmentation"]; cjk-segmentation = ["parley/complex-scripts"]
forma-engine: default = ["cjk-segmentation"]; cjk-segmentation = ["forma-text/cjk-segmentation"]
forma-rust-dsl / forma-shell / forma-shell-web: 同构透传
forma-shell-web-demo: 对上述依赖统一 default-features = false
```

规则：**凡是传递 `forma-engine` 依赖的 crate，对 engine 一律 `default-features = false` 并暴露同名透传特性**，否则 Cargo 特性并集会把词典重新拉回 wasm。宿主二进制不声明任何事，默认特性自然开启。

## 验证

| 指标 | 开启（默认） | wasm demo（关闭） |
| --- | --- | --- |
| pkg `*_bg.wasm` | 8,634,722 B（无 LTO 构建） | **5,557,310 B** |
| 文本渲染 | 词典分词（词界更准） | 逐字符断行（CJK 正常显示，禁则质量下降） |
| e2e（CDP 冒烟） | PASS | PASS（点击计数/队列/Tab 焦点/像素断言） |
| 宿主四门禁 | fmt/clippy/test/no_std 全绿 | 不受影响（默认特性） |

## 已知取舍

- wasm 关闭后，中文行内折行退化为逐字符断行：断行位置仍合法，但可能把「浏览器」拆到两行；不引入错误。
- 后续若需 wasm 也保留分词，可把词典数据按语言拆成独立 wasm 资源按需 fetch（不在本轮范围）。
- `cargo tree -e features -p forma-shell-web-demo --target wasm32-unknown-unknown | grep complex-scripts` 应为空——这是特性链正确性的守门命令。

## 门禁

- `cargo check --workspace`、四门禁、podman Linux、wasm32 release 构建与 e2e 均通过。
- AGENTS.md 依赖登记同步（parley 行注明可选特性）。
