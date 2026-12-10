# FormaUI 开发者守则(AGENTS.md)

FormaUI:<15k LOC Rust 微内核 + 双同构前端(Forma-TS 默认 / Forma-Rust)的跨端 UI 框架。
真相源:`docs/architecture/`(总纲 + 4 专题规范 + 4 ADR);实现级设计:`docs/design/`。
改动本文件或规范常量,必须先改 `docs/architecture/` 并走 ADR,再动代码。

## 常用命令

- 构建与测试:`cargo build --workspace` / `cargo test --workspace`
- 提交前必须全绿:`cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint`(末项=ai-native §3 L151 门禁流程第②步,红线 1/2/2b + 外部依赖登记对拍;违例退出 2)
- 内核 no_std 线:`cargo build -p forma-kernel --no-default-features`
- LOC 预算(内核 ≤15000):`find crates/forma-kernel -name '*.rs' | xargs wc -l`
- Linux 交叉验证(Phase 1 门禁):`podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace`
- GPU 后端编译线(ADR-011):`cargo check -p forma-render --features gpu`(mac + podman 各一次,无 GPU 环境只验编译)
- Web 平台构建(wasm32,壳层 M4):`rustup target add wasm32-unknown-unknown && cargo build -p forma-shell-web --target wasm32-unknown-unknown`

## 架构红线(违反即打回)

1. `forma-kernel` 零外部依赖(仅 core+alloc;`std` 特性默认开,只用于 panic 隔离),不依赖任何 sibling crate。
2. layout/text/design/render 仅依赖 kernel,彼此禁依赖。
2b. `forma-engine`(帧循环总编,L2)依赖收口 kernel+layout+text(ADR-005),禁依赖 L6(ax/harness/test/shell)与前端;它不向红线 1/2 任何 crate 反向注依赖。
3. 全 workspace `unsafe_code = deny`;库代码禁 `unwrap/expect`(clippy deny);错误统一 `forma_kernel::FormaError`。
4. 公共句柄一律 `Copy` 代际句柄(NodeId);公共 API 禁返回借用生命周期、禁 `<‘a>` 借用迭代器(Flat Rust for Agents)。
5. 常量是护栏不是配置:`MAX_REACTIVE_DEPTH=64`、`MAX_LAYOUT_PASSES=4`、`LAYOUT_HYSTERESIS_DP=4.0`、DirtyFlags 位定义,改前先改规范。

## 帧循环不变量(core-engine §4.1,内核守卫强制)

- P1 冲刺 Glitch-Free(菱形依赖仅算一次),单帧重入深度 ≤64,闭环写入熔断 `ReactiveCycleDetected`。
- P3 起(布局到帧末)禁写业务 Signal,布局期禁增删节点;单帧重排 ≤4 轮,迟滞 ±4dp。
- 新交互节点必须携带 Role + 非空 AccessibleName(P2 校验,M2 落地)。

## 代码风格

- 公共项一律 `///` 文档并标注规范出处;`//` 只写"为什么"。
- 测试行为化命名(如 `diamond_dependency_evaluates_each_node_once`),一个测试只验证一个行为,放 `#[cfg(test)] mod tests`(允许 unwrap/expect)。
- 新增外部依赖必须先在此登记理由;kernel 现状:零依赖。

## 外部依赖登记

| crate | 宿主 crate | 理由(规范锚点) |
| --- | --- | --- |
| `parley` | forma-text | 文本塑形/断行(core-engine §4.4 文本栈 + §6.1 字形预算);`complex-scripts`(CJ 词典分词)为可选特性 `cjk-segmentation`,宿主默认开、wasm 关(省 3.08MB,见 PHASE-6-WASM-FEATURE-SPLIT) |
| `ttf-parser` | forma-text | core-engine §4.4 文本栈:TrueType 字形轮廓提取(outline.rs 的 `Face::parse`/`OutlineBuilder`,无 std 依赖面),纯 Rust 无 FFI |
| `pollster` | forma-render | ADR-011 M2b:wgpu `request_adapter/request_device` 是 async,测试与同步入口需 `pollster::block_on`(零依赖极简 executor);仅 `gpu` 特性编译,默认零感知 |
| `wgpu` / `vello` | forma-render | core-engine §6.2 降级阶梯 Level 0/1 执行体 + ADR-011:GPU 2D 后端(vello 与 vello_cpu 同场景图语义,双后端行为对拍成本最低);均为可选依赖统一挂 `gpu` 特性,默认特性零感知 |
| `taffy` | forma-layout | core-engine §4.4 + 总纲 L77:Block/Flexbox/Grid 布局求解,纯 Rust 零 FFI,支持按树 Trait 零拷贝接入;kernel 红线不动,仅布局层引入 |
| `serde_json` | forma-ax | AI-native §2.2 + ADR-006:JSON-RPC 2.0 / MCP 协议编解码(传输层),纯 Rust 无 FFI;仅 L6 层引入,kernel 红线不动 |
| `vello_cpu` | forma-render | 总纲 §4.5 + ADR-003:纯 Rust CPU 光栅(无 GPU 环境确定性渲染/CI 截图),默认特性关闭仅启 `std`+`u8_pipeline` |
| `png` | forma-render | 治理规范 §2.3 族 4:PNG 编码(纯 Rust,确定性字节;ax 的 capture_frame 复用 render::encode_png) |
| `wasm-bindgen` / `web-sys` / `js-sys` | forma-shell-web | 总纲 L213-216 + core-engine §5.2:Web 平台后端(Canvas2D 呈现),仅在 wasm32 目标编译;平台栈不进宿主构建,库层零 `unsafe` |
| `objc2-quartz-core` | forma-shell-native-macos | E-M12j:背景视图圆角(CALayer.cornerRadius),仅 macOS 目标编译;ADR-008 受控 `unsafe` 破例区 |
| `windows-sys` | forma-shell-native-win32 | ADR-008:Win32 原生窗口后端(仅 `cfg(windows)` 编译;非 Windows 目标空壳),与 native-macos 同级受控 `unsafe` 破例 |
| `serde` / `serde_json` | forma-harness | ai-native §5.2 Level C:任务租约与状态机持久化(`.forma/harness-state.json`,原子写),纯 Rust 无 FFI;仅 L6 层引入,kernel 红线不动 |
| `serde` | forma-runtime-ts | ADR-004 + ai-native §2.3:`createNode` 的 JSON props 解码与工具参数序列化(derive,纯 Rust) |
| `serde` / `serde_json` | forma-cli | ai-native §2.4 `forma bench --gate --json` + §2.5 `FormaDiagnosticEnvelope` 诊断信封的编解码(基线棘轮读上一轮输出),纯 Rust 无 FFI;仅 L6 CLI 层引入,kernel 红线不动(H-M4) |

## 目录速览

`docs/architecture/` 规范 · `docs/adr/` 决策记录 · `docs/design/` 实现设计 · `crates/` 实现
