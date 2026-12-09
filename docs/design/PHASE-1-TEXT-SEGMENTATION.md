# 文本分词与 CJK 词界(实现级设计)

## 1. 问题

parley 0.14 的文本分析(`parley_engine::analysis`)在未启用 `complex-scripts` 时:

- 词分词器用 `WordSegmenter::new_for_non_complex_scripts`,遇到 Han/Hiragana/Thai/Lao/Khmer/Myanmar 时 `ComplexPayloads::select` 返回 `None`,ICU4X 记录 `DataError`("No segmentation model for complex script: Chinese/Japanese");
- 行分词器同理退化为 UAX#14 规则(对 CJK 换行足够),但**词界**(双击选词、词级选择、按词换行策略)质量下降。

## 2. 方案

`crates/forma-text/Cargo.toml`:

```toml
parley = { version = "0.14.0", features = ["complex-scripts"] }
```

`complex-scripts` 转发 `parley_engine/complex-scripts`,启用:

- `WordSegmenter::new_dictionary`(CJ 词典,`icu_segmenter_data` 的 `cjdict` 编译进二进制);
- `LineSegmenter::new_dictionary`(CJK 语言标识下使用词典分词)。

已编译进二进制的问题数据由 `icu_segmenter` 的 `compiled_data` 提供,无运行时文件依赖,`no_std` 线不受影响(文本层非 no_std)。

## 3. 代价与边界

| 指标 | 启用前 | 启用后 |
| --- | --- | --- |
| wasm demo 产物(`wasm-bindgen --target web`) | 5,539,313 B | 8,621,117 B(+3.08 MB) |
| 文本层测试 | 18 | 23(含 5 个 doc test) |

- 增加的主要是 CJ 词典数据(~3 MB),对 Web 首包有实际影响。
- 后续可选优化(未做):给 `forma-text` 增加 `cjk-segmentation` 特性(默认开),wasm 目标用 `default-features = false` 关闭,代价是特性联合需要沿 engine/shell-web 链路透传。
- 本层不引入新的外部 crate;仅开启已有依赖 `parley` 的特性,依赖登记见 AGENTS.md。

## 4. 验证

- `form_demo` / `widget_tree_demo` 运行时不再出现 segmentation 警告;
- `cargo test -p forma-text` 23 通过;workspace 383 测试 macOS + podman Linux 双绿;
- `cargo build -p forma-shell-web --target wasm32-unknown-unknown` 通过。
