# FormaUI 外部依赖登记(真源:ai-native §7.2 M2 由 AGENTS.md 外迁;架构与依赖边界由 `forma-cli` 的 `cargo metadata` `arch-lint` 校验,见 ADR-018)

| crate | 宿主 crate | 理由(规范锚点) |
| --- | --- | --- |
| `parley` | forma-text | 文本塑形/断行(core-engine §4.4 文本栈 + §6.1 字形预算);`complex-scripts`(CJ 词典分词)为可选特性 `cjk-segmentation`,宿主默认开、wasm 关(省 3.08MB,见 PHASE-6-WASM-FEATURE-SPLIT) |
| `ttf-parser` | forma-text | core-engine §4.4 文本栈:TrueType 字形轮廓提取(outline.rs 的 `Face::parse`/`OutlineBuilder`,无 std 依赖面),纯 Rust 无 FFI |
| `unicode-segmentation` | forma-text | UAX #29 字素簇边界切分(`crates/forma-text/src/editing.rs`),纯 Rust 无 FFI(`Cargo.lock` v1.14.0) |
| `pollster` | forma-render | ADR-011 M2b:wgpu `request_adapter/request_device` 是 async,测试与同步入口需 `pollster::block_on`(零依赖极简 executor);仅 `gpu` 特性编译,默认零感知 |
| `wgpu` / `vello` | forma-render | core-engine §6.2 降级阶梯 Level 0/1 执行体 + ADR-011:GPU 2D 后端(vello 与 vello_cpu 同场景图语义,双后端行为对拍成本最低);均为可选依赖统一挂 `gpu` 特性,默认特性零感知。Wave 25A 启用 `wgpu` 的 `dx12` 特性(Windows `x86_64-pc-windows-gnu` 编译通过),新增传递依赖 `range-alloc` `0.1.5`(`MIT OR Apache-2.0`,仅 `[target."cfg(windows)".dependencies]`) |
| `range-alloc` | forma-render(经 `wgpu` → `wgpu-hal` `dx12` 传递) | Wave 25A:Windows DX12 后端显存区间分配器(`range-alloc 0.1.5`, `MIT OR Apache-2.0`, `https://github.com/gfx-rs/range-alloc`);仅挂 `gpu` 特性且仅在 `cfg(windows)` 目标编译 |
| `taffy` | forma-layout | core-engine §4.4 + 总纲 L77:Block/Flexbox/Grid 布局求解,纯 Rust 零 FFI,支持按树 Trait 零拷贝接入;kernel 红线不动,仅布局层引入 |
| `serde_json` | forma-ax | AI-native §2.2 + ADR-006:JSON-RPC 2.0 / MCP 协议编解码(传输层),纯 Rust 无 FFI;仅 L4 层引入,kernel 红线不动 |
| `vello_cpu` | forma-render | 总纲 §4.5 + ADR-003:纯 Rust CPU 光栅(无 GPU 环境确定性渲染/CI 截图),默认特性关闭仅启 `std`+`u8_pipeline`+`text`(Wave 12 启用 `text` 支持原生 `GlyphRun` 绘制) |
| `png` | forma-render | 治理规范 §2.3 族 4:PNG 编码(纯 Rust,确定性字节;ax 的 capture_frame 与示例 `forma-embedded-demo` 复用 render::encode_png) |
| `wasm-bindgen` / `web-sys` / `js-sys` | forma-platform / forma-shell-web-demo | 总纲 L213-216 + core-engine §5.2:Web 平台后端(Canvas2D 呈现),仅在 wasm32 目标编译;平台栈不进宿主构建,库层零 `unsafe` |
| `objc2-quartz-core` | forma-platform | E-M12j:背景视图圆角(CALayer.cornerRadius),仅 macOS 目标编译;ADR-008/018 受控 `unsafe` 破例区(`src/macos/ffi.rs`) |
| `windows-sys` | forma-platform | ADR-008/018:Win32 原生窗口后端(仅 `cfg(windows)` 编译;非 Windows 目标空壳),受控 `unsafe` 破例(`src/win32/ffi.rs`) |
| `serde` | forma-runtime-ts | ADR-004 + ai-native §2.3:`createNode` 的 JSON props 解码与工具参数序列化(derive,纯 Rust) |
| `serde` / `serde_json` | forma-cli | ADR-018 + SPEC-01:`arch-lint` 解析 `cargo metadata` JSON、`bench`/`inspect`/`audit` 结构化 JSON 输出,纯 Rust 无 FFI;仅 L4 CLI 层引入,kernel 红线不动 |
| `wayland-client` / `wayland-protocols` | forma-platform | Wave 22 A3 / Wave 25A / Wave 38:纯 Rust Linux Wayland 客户端后端与 `xdg-shell` / `wp_fractional_scale_v1` / `wp_viewporter` / `xdg-decoration-unstable-v1` 等官方协议扩展(`wayland-client 0.31`, MIT, `features = ["system", "dlopen"]`,Wave 38 启用 `system`+`dlopen` 提取原始指针以挂接零拷贝 `SceneDirect` 且免 `libwayland-dev`,传递依赖 `scoped-tls 1.0.1` [`MIT OR Apache-2.0`],运行期测试需系统提供 `libwayland-client.so.0` / `libwayland-client0` [`localhost/forma-wayland-vm:trixie` 与 CI `ubuntu-latest` 具备,裸 `docker.io/library/rust:1.99-trixie` 不具备]; `wayland-protocols 0.32`, MIT, `features = ["client", "staging", "unstable"]`,Wave 38 启用 `staging` 以接入 `wp_fractional_scale_v1`);仅 `[target.'cfg(target_os = "linux")'.dependencies]` 可选依赖,挂 `linux-wayland` 特性,默认零感知 |
| `rquickjs` | forma-runtime-ts | ADR-004 + ai-native §2.3:Forma-TS 行为仿真 JS 执行器(QuickJS 纯 Rust 绑定);仅 runtime 层引入,kernel 红线不动(ADR-015)。Wave 22 A2 / Wave 24A:因 `rquickjs-sys 0.9.0` 未随包携带 `aarch64-linux-android`、`aarch64-apple-ios(-sim)`、`aarch64-unknown-linux-ohos` 与 `aarch64-pc-windows-msvc` 预生成绑定,在 `[target.'cfg(any(target_os = "android", target_os = "ios", target_env = "ohos", all(target_os = "windows", target_arch = "aarch64")))'.dependencies]` 启用 `features = ["bindgen"]`(仅构建期传递引入 `bindgen 0.69`, `BSD-3-Clause`,不影响 macOS/Linux x86_64/arm64 与 Windows x86_64 目标) |
| `serde_json` | forma-runtime-ts | ai-native §2.3:JS 执行器输入/输出信封 JSON 编解码;仅 runtime 层引入(ADR-015) |
| `oxc_allocator` / `oxc_parser` / `oxc_semantic` / `oxc_transformer` / `oxc_codegen` / `oxc_span` | forma-runtime-ts | M6 产品面:TS 直跑示例经 oxc 解析+typescript transform 剥型+codegen 重渲 JS 后交 QuickJS 求值;仅 dev-dependencies(示例与测试消费,不进库公共面),kernel 红线不动(PHASE-4-FORMA-TS-M6;swc 路线因 swc_common→serde 地板冲突废弃,见详设决策 4 与风险段) |
| `serde_json` | forma-acceptance-app / forma-workbench | ai-native §2 + 验收计划 §3 F8 + SPEC-04-R3:治理门工具参数/审计记录与工作台 JSON 编解码;纯 Rust 无 FFI;仅应用层引入,kernel 红线不动 |
| `serde_json` | forma-inspect (`apps/forma-inspect`) / forma-hmi-twin (`apps/forma-hmi-twin`) | SPEC-V3-05-R1/R2:独立 `[workspace]` 旗舰应用层的 MCP / A2UI JSON 载荷与 HMI 遥测配置编解码;纯 Rust 无 FFI,严格隔离于 `crates/` 11 核心 crate 之外 |
| `objc2` / `objc2-app-kit` / `objc2-core-foundation` / `objc2-foundation` | forma-platform | E-M12 系列:AppKit/NSWindow 原生窗口后端(事件/视图层级/字体度量),仅 macOS 目标编译;ADR-008/018 受控 `unsafe` 破例区(`src/macos/ffi.rs`) |
| `uniffi` | forma-uniffi (`bindings/forma-uniffi`) | ADR-019:统一多语言绑定(Swift / Kotlin / Python 与社区生成器)与跨语言布局引擎导出;proc-macro 零 `.udl`,**许可边界为 `MPL-2.0`**(`uniffi 0.33.0`, 9 个传递 `uniffi*` crate 均为 `MPL-2.0`,独立 copyleft 文件级隔离)。Wave 22 A5:已物理隔离为独立 `[workspace]`,移出根 `Cargo.toml` 默认成员与根 `Cargo.lock`,见 `bindings/forma-uniffi/NOTICE` |
| `serde_json` | forma-uniffi (`bindings/forma-uniffi`) | ADR-019:`bindings/forma-uniffi/src/session.rs` 的 AX 树 JSON 导出;纯 Rust 无 FFI,严格隔离于 `crates/` 11 核心 crate 之外 |
| `clap` | forma-cli | Wave R4 / CLI 参数解析(`derive`):替换手写命令行解析,复用 `Cargo.lock` 已锁版本(`v4.6.10`),纯 Rust 无 FFI;仅 L4 CLI 层引入,kernel 红线不动 |
| `base64` | forma-ax / forma-cli | Wave R4 / RFC 4648 Base64 编解码:替换手写编解码实现,复用 `Cargo.lock` 已锁版本(`v0.22.1`),纯 Rust 无 FFI;仅 L4 层引入,kernel 红线不动 |

> **许可与隔离说明（`MPL-2.0`）**：`bindings/forma-uniffi` 引入的 `uniffi 0.33.0`（共 9 个 `uniffi*` crate）采用 **`MPL-2.0`**（文件级 weak copyleft），与核心仓 `MIT OR Apache-2.0` 不同。Wave 22 A5 起，`bindings/forma-uniffi` 已从根 `Cargo.toml` 移除并隔离为独立 `[workspace]`（附独立 `Cargo.lock` 与 `bindings/forma-uniffi/NOTICE`），根工作区保持纯 `MIT OR Apache-2.0` 且禁止任何 `crates/*` 反向依赖 `forma-uniffi`；若需分发该绑定层，请随附 `MPL-2.0` 声明与对应修改源码。

> **Wave 13 依赖说明（SPEC-V3-02）**：Wave 13 阶段零新增外部 crate，复用既有 `objc2-app-kit`、`objc2-foundation`、`windows-sys` 与 `web-sys` 条件特性；AT-SPI2 与 WebGPU 探测仍保持零新增依赖回退路径（系统级 UIA/AT-SPI2 实机联动标记 `pending-hardware`）。原 `linux-wayland` 零依赖骨架路线已由 Wave 22 A3 决策替换为官方可选依赖 `wayland-client` (`0.31`, MIT) + `wayland-protocols` (`0.32`, MIT, `features = ["client"]`)。

> **已退役依赖（ADR-018）**：`forma-harness` 专用外部依赖 `syn`（原 AST 抽取语义检查）已移出登记表，随 `forma-harness` 在 Wave 1 一并退役。

## 组件工作台内部依赖（ADR-015）

`forma-shell-web-demo`（含 `explorer` 示例）在 `[dependencies]` 中直接依赖内部 crate `forma-design` 以解析平台、颜色和高对比策略（非 dev-dependency）；详见 [组件工作台](COMPONENT-EXPLORER.md)。

## 平台构建期依赖(非 Cargo,不进依赖图)

| 依赖 | 宿主 crate | 用途与边界 |
| --- | --- | --- |
| Android NDK `android_native_app_glue.c`(NDK r27.2.12479018,经 `scripts/check-android-run.sh` 固定) | forma-android-e2e (`examples/android-e2e/build.rs`) | E4:NativeActivity 宿主线程/生命周期泵(build.rs 静态链入,入口 `-D` 重命名契约);仅构建期依赖,不进 Cargo 依赖图,不影响其他 crate |
## 目录速览

`docs/architecture/` 规范 · `docs/adr/` 决策记录 · `docs/design/` 实现设计 · `crates/` 核心实现 · `packages/{forma-syntax, forma-render-embedded, forma-ts}` 可选扩展包 · `recipes/{charts, markdown}` 等 8 份 UI 配方 · `bindings/` · `examples/` · `tests/`
