# FormaUI 外部依赖登记(真源:ai-native §7.2 M2 由 AGENTS.md 外迁,arch-lint 静态对拍表 crates/forma-harness/src/arch_gate.rs::allowed_externals 须同步更新)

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
| `wasm-bindgen` / `web-sys` / `js-sys` | forma-shell-web / forma-shell-web-demo | 总纲 L213-216 + core-engine §5.2:Web 平台后端(Canvas2D 呈现),仅在 wasm32 目标编译;平台栈不进宿主构建,库层零 `unsafe` |
| `objc2-quartz-core` | forma-shell-native-macos | E-M12j:背景视图圆角(CALayer.cornerRadius),仅 macOS 目标编译;ADR-008 受控 `unsafe` 破例区 |
| `windows-sys` | forma-shell-native-win32 | ADR-008:Win32 原生窗口后端(仅 `cfg(windows)` 编译;非 Windows 目标空壳),与 native-macos 同级受控 `unsafe` 破例 |
| `serde` / `serde_json` | forma-harness | ai-native §5.2 Level C:任务租约与状态机持久化(`.forma/harness-state.json`,原子写),纯 Rust 无 FFI;仅 L6 层引入,kernel 红线不动 |
| `serde` | forma-runtime-ts | ADR-004 + ai-native §2.3:`createNode` 的 JSON props 解码与工具参数序列化(derive,纯 Rust) |
| `serde` / `serde_json` | forma-cli | ai-native §2.4 `forma bench --gate --json` + §2.5 `FormaDiagnosticEnvelope` 诊断信封的编解码(基线棘轮读上一轮输出),纯 Rust 无 FFI;仅 L6 CLI 层引入,kernel 红线不动(H-M4) |

| `syn` | forma-harness | ai-native §5.2:Harness 语义检查对 `.rs` 测试清单/断言做 AST 抽取,纯 Rust 无 FFI;仅 L6 层引入(ADR-015) |
| `rquickjs` | forma-runtime-ts | ADR-004 + ai-native §2.3:Forma-TS 行为仿真 JS 执行器(QuickJS 纯 Rust 绑定);仅 runtime 层引入,kernel 红线不动(ADR-015) |
| `serde_json` | forma-runtime-ts | ai-native §2.3:JS 执行器输入/输出信封 JSON 编解码;仅 runtime 层引入(ADR-015) |
| `oxc_allocator` / `oxc_parser` / `oxc_semantic` / `oxc_transformer` / `oxc_codegen` / `oxc_span` | forma-runtime-ts | M6 产品面:TS 直跑示例经 oxc 解析+typescript transform 剥型+codegen 重渲 JS 后交 QuickJS 求值;仅 dev-dependencies(示例与测试消费,不进库公共面),kernel 红线不动(PHASE-4-FORMA-TS-M6;swc 路线因 swc_common→serde 地板冲突废弃,见详设决策 4 与风险段) |
| `serde_json` | forma-acceptance-app | ai-native §2 + 验收计划 §3 F8:治理门工具参数 JSON 编解码(`serde_json::json!` 字面量)与审计记录 params_digest 复算;纯 Rust 无 FFI;仅 E9 验收应用层引入,kernel 红线不动(E9-M1 补登记) |
| `objc2` / `objc2-app-kit` / `objc2-core-foundation` / `objc2-foundation` | forma-shell-native-macos | E-M12 系列:AppKit/NSWindow 原生窗口后端(事件/视图层级/字体度量),仅 macOS 目标编译;ADR-008 受控 `unsafe` 破例区(ADR-015 补登记) |

## 平台构建期依赖(非 Cargo,不进依赖图)

| 依赖 | 宿主 crate | 用途与边界 |
| --- | --- | --- |
| Android NDK `android_native_app_glue.c`(NDK r27.2.12479018,经 `scripts/check-android-run.sh` 固定) | forma-shell-native-android | E4:NativeActivity 宿主线程/生命周期泵(build.rs 静态链入,入口 `-D` 重命名契约);仅构建期依赖,不进 Cargo 依赖图,不影响其他 crate |
## 目录速览

`docs/architecture/` 规范 · `docs/adr/` 决策记录 · `docs/design/` 实现设计 · `crates/` 实现
