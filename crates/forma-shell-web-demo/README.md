# forma-shell-web-demo

FormaUI 的 **Web 端到端演示**(wasm32):真实浏览器事件 → P0..P7 帧循环 → CPU 光栅 → Canvas 呈现。

## 构建

```sh
rustup target add wasm32-unknown-unknown
cargo build -p forma-shell-web-demo --target wasm32-unknown-unknown --release
wasm-bindgen --target web --out-dir crates/forma-shell-web-demo/pkg \
  target/wasm32-unknown-unknown/release/forma_shell_web_demo.wasm
```

> 需要 `wasm-bindgen-cli` 与 crate 依赖的 `wasm-bindgen` 版本一致(当前 0.2.130):
> `cargo install wasm-bindgen-cli --version 0.2.130`。

## 运行

```sh
cd crates/forma-shell-web-demo
python3 -m http.server 8091
# 浏览器打开 http://127.0.0.1:8091/
```

页面内建的 rAF 循环每帧调用 wasm 导出的 `tick()`;标签页不可见(`document.hidden`)时
浏览器会暂停 rAF,页面对此有 `setInterval` 兜底。

## 覆盖链路

- `WebSurface`(pointer 事件 → `EngineInput`,offset 归一到画布坐标)
- 引擎单帧:`P0` 输入派发 → `P1` 反应式 flush → `P3` 布局 → `P4/P6` 光栅 → `P7` 语义同步
- `CanvasTarget`(`putImageData` 呈现)
- Forma-Rust DSL 视图 + 信号驱动重建

## 已知限制

- 内嵌 Noto Sans 子集不含 CJK,wasm 端无系统字体回退 → 演示文案使用英文;中文字库嵌入属后续文本引擎工作。
