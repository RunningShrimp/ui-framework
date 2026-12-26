# FormaUI 全面批判性架构审查与重构总纲

> **日期**：2026-12-26 · **基线**：`7ce1ce9` + 当前工作树 · **范围**：23 个 Rust crate（`87,946` 物理行：`40,555` 生产代码 / `11,116` 文档与空行 / `32,429` 测试 / `3,846` 示例）+ `packages/forma-ts` + `244` 份 `docs/design/` 详设 + CI/脚本/验收文档。  
> **吸收基线**：[FORMAUI-ENGINEERING-REVIEW.md](./FORMAUI-ENGINEERING-REVIEW.md)（Tree-sitter 拆分口径为 `40,378` 生产 / `32,630` 测试 / `3,846` 示例 / `11,092` 注释空行；本文括号跟踪拆分误差 `<0.5%`）· **治理原则**：[ADR-017](../adr/ADR-017-CODE-IS-A-LIABILITY.md)「每一行代码都是负担」。  
> **配套实施文档**：[ADR-018](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [SDD 索引](../sdd/README.md) · [分阶段实施计划](../sdd/IMPLEMENTATION-PLAN.md)。

---

## 1. 负责人总裁决与前序报告未触及的 7 大深层病灶

### 1.1 总裁决

**当前项目处于严重的「治理过重、运行时空心（Governance-Heavy, Runtime-Shallow）」结构性倒挂。八端产品发布不通过；仅修补前序报告中的单点 Bug 无法对标 Flutter / Qt / Tauri，也无法支撑自举八端 Widgetbook。必须启动激进式破坏性重构。**

[FORMAUI-ENGINEERING-REVIEW.md](./FORMAUI-ENGINEERING-REVIEW.md) 已用可证伪反例推翻“E1–E10 全绿”假象，钉死 **0/8 安装验收**、**5 个 P0**（子树卸载泄漏、虚拟列表几何错乱、只读审批改单、多窗失身份、局部/全局坐标分裂）及 **4 个 P1**（多路径主题漂移、双前端更新不等价、循环无回滚与收敛死代码、字符串审计高估覆盖），并证明在保留全部 `32.4k` 测试与 `3.8k` 示例前提下无法硬凑 50% 物理减行。

在此基础上，本轮五线代码深挖揭示了前序报告未展开的 **7 个更致命的结构性病灶**：

### 1.2 七大深层结构性病灶（附精确行号证据）

#### 病灶 1：资源与代码量严重倒挂（43.6% 工具治理剧场 vs 18.5% 真实渲染与壳层）
- `forma-cli`（18,380 行）+ `forma-ax`（12,853 行）+ `forma-harness`（7,143 行）= **38,376 物理行（占全仓 43.6%、生产代码 18,353 行占 45.3%）**；加上 `forma-acceptance-app`（2,104 行）达 **46.0%**。
- 真实的渲染与八端壳层（`forma-layout` + `forma-text` + `forma-render` + `forma-shell` + 全部 8 个端壳）合计仅 **16,256 行（18.5%）**——小于 `forma-cli` 单个 crate。
- 仓内伴生 **244 份** `docs/design/` 文档（其中 `PHASE-8-*` 治理里程碑占 86 份 / 3,753 行）、**59 份** `docs/acceptance/`（48 份空占位证据），以及根目录未跟踪垃圾文件（`C:forma-m15probe.out`、`^`）。
- **自证剧场实证**：
  - `FormaBench-50`（[forma-cli/src/suite.rs](../../crates/forma-cli/src/suite.rs#L303-L336)）忽略 `case.slice` 与 `case.tier`，每次构造同一个 `320×240` `build_scene(3 + seed % 5)` 加一个 `48×48` 假按钮，50/50 必过并报 `pass1: 1.0`。
  - [ci.yml](../../.github/workflows/ci.yml#L96-L99) 的 `capture` 门禁将 PNG 写入 `$RUNNER_TEMP` 后 10ms 内读回对比，只证明 `fs::write == fs::read`。
  - `forma audit --gate`（[forma-cli/src/audit.rs](../../crates/forma-cli/src/audit.rs#L64-L138)）不测任何业务应用，只在合成场景硬插一个 `10×10` 按钮并断言 `violations == 1`。
  - `git log -n 100` 中 `Forma-Steps:` trailer 命中数为 **0**；`docs/evidence/external.json` 7 个字段全为 `null`；`.github/workflows/bench-cron.yml` 与 `hce-cron.yml` 在同一 cron（`0 4 1,15 * *`）重复运行假基准。
  - `.forma/test-baseline.json` 中 `forma-cli.ignored = 4`，实际 `cargo test` 为 **0 ignored**——那 4 次命中来自 [test_guard.rs](../../crates/forma-cli/src/test_guard.rs#L107-L111) 对自身源码字符串字面量的子串扫描。

#### 病灶 2：微内核被协议与死抽象污染（54.8% 非微内核代码）
- `forma-kernel` 生产代码 `5,539` 行（注：按 `src` 文件级统计含模块头/空行归属差异，全仓汇总口径见 §6.1）中，**`3,036` 行（54.8%）不属于 UI 微内核**：
  - [compact.rs](../../crates/forma-kernel/src/compact.rs)（1,323 总行 / 641 生产行）：L6 AI/MCP 的 `@eN` YAML 渲染器、Token 估算与中文提示文案；`render_diff`（L584–L615）在归并循环内调用线性 `.any()`，退化为 **O(N²)**。
  - [accesskit.rs](../../crates/forma-kernel/src/accesskit.rs)（1,032 总行 / 612 生产行）：含三套复制粘贴的二进制线编码器 `encode` / `encode_v2` / `encode_v3`（L229–L339）；`encode_v2`/`v3` 在 `payloads.get(node)` 为 `None` 时先写了节点头与长度再 `continue`，导致**解码流错位**。
  - [extension.rs](../../crates/forma-kernel/src/extension.rs)（1,232 总行 / 943 生产行）：把渲染 IR、OS 菜单/文件选择器、WCAG 牛顿迭代浮点算术（L681–L735）、自定义 JSON AST `PayloadValue`（L790–L805，`forma-ax` 引用 660 次、引擎/排版/渲染引用 **0** 次）、ACL 清单和 AI HITL 契约全部塞入零依赖微内核。
  - [registry.rs](../../crates/forma-kernel/src/registry.rs)（569 行）：全仓 23 个 crate **0 外部调用**，完全死代码。
  - [hitl.rs](../../crates/forma-kernel/src/hitl.rs)（276 行）、[transaction.rs](../../crates/forma-kernel/src/transaction.rs)（282 行，私有 `VirtualClock` 无推进方法）、[telemetry.rs](../../crates/forma-kernel/src/telemetry.rs)（265 行）：纯上层治理/可观测逻辑。
- **伪安全边界**：`HitlApprovalProof` 与 `CapabilityToken`（[extension.rs](../../crates/forma-kernel/src/extension.rs#L914-L928)）字段全为 `pub`，任意代码可伪造凭证；`ExtensionRegistry::execute_tool` 未调用 `HitlLedger::redeem`（可无限重放）；`invoke_service` 未检查 `check_capability`；`EventBus::dispatch`（[events.rs](../../crates/forma-kernel/src/events.rs#L396-L400)）只检查 `target` 是否受保护，点击受保护按钮的子文本节点即可通过冒泡绕过保护盾。
- **核心数据结构缺陷**：`tree.rs` 宣称 SoA 实为 `Vec<Option<NodeRow>>` AoS，`InsertPos::Append` 忽略 `last_child` 退化为 O(N)，`insert_child` 先 `detach` 再校验越界造成失败时残留游离节点；`events.rs` 的 `remove_listener` 仅置 `alive = false` 不释放 `Rc<dyn Fn>` 闭包（内存泄漏），且每次派发线性扫全表；`reactive.rs` 的 `flush` 按槽位顺序执行 Effect 且吞掉 `pull` 错误。

#### 病灶 3：引擎/排版/文本全链路死代码与五路几何分裂
- **Taffy 缓存 100% 死代码**：[forma-layout/src/world.rs](../../crates/forma-layout/src/world.rs#L133-L285) 实现了 `taffy::CacheTree`，但 `compute_child_layout` **从未调用 `taffy::compute_cached_layout`**，整套缓存与 `dirty_roots` 裁剪从未执行（且 `collect_subtrees` 未向祖先失效）；[forma-layout/src/cache.rs](../../crates/forma-layout/src/cache.rs#L101-L125) 的 `hit_test` 用未平移的 `point` 递归比对父相对坐标，嵌套即错；`style_for` 每次 trait getter 都克隆完整 `taffy::Style`。
- **多轮收敛与 `DirtyFlags` 死代码**：[engine.rs](../../crates/forma-engine/src/engine.rs#L2760-L2796) 首轮固定返回 `PassOutcome::Changed(0.0)`，`schedule.rs:163` 判定 `<= 4.0dp` 立即退出，第二轮不可达；帧循环从未读取/清除 `DirtyFlags`。
- **每帧全量浪费**：即使 `scene_reused == true`，[engine.rs](../../crates/forma-engine/src/engine.rs#L2811) 仍调用 `refresh_glyphs` 全树重排 Parley 文本并逐 run 重解析 TTF；随后克隆整份 `prev_scene` 跟自己 diff；P7（L2894–L2899）在无 Agent 连接时仍每帧跑 O(N²) `@eN` YAML 序列化。
- **缓存漏项**：`scene_input_digest()`（L2127–L2222）遗漏 `glass_opacity`、`fades`、`styles`，导致修改玻璃透明度时复用旧帧。
- **五路几何投影分裂**：
  1. 绘制 `collect_scene`（L2242–L2382）：根坐标 + `fade.dy` - `scroll`，双向裁剪，正序绘制（后者在上）。
  2. 命中 `hit_test_node`（L887–L932）：漏 `fade.dy`、漏 `overflow.x`，且**正序遍历导致点中底层被遮挡元素**。
  3. `hit_rect`（L2389–L2398）：返回父相对 `layout.location`（与文档声称根相对相反）。
  4. `ax.sync_layout_rects`（L2883–L2893）：同样发布父相对坐标。
  5. `slop_rect`（L965–L977）：同样返回父相对坐标。
- **其他引擎缺陷**：无 `unmount` / `remove_node` 方法，调用方直删 `tree` 导致 20 张 `BTreeMap` 永久泄漏；每次指针事件全树跑 O(N²) `slop_push_offsets`（滚轮跑两次）；`PointerUp` 无指针捕获校验；`graph.drain_errors().len()` 丢弃循环诊断详情；`set_leaf_rich_text`（L1362）硬编码重置 `multiline: false`；`text_edit_target`（L1728–L1745）逆序 DFS 选错叶子。
- **文本子系统短板**：`ShapeCache` 用 `VecDeque` 线性扫描 O(N) 且以裸 64-bit FNV-1a 为键；仅嵌入 2.3MB Noto Regular（仅 `Hani` 回退）；无粗/斜/可变轴/等宽/Emoji/对齐/省略号/`max_lines`；按 UTF-8 `char` 而非 Grapheme 删改会撕裂组合 Emoji；无点选定位/拖选/上下行/剪贴板/空框光标。

#### 病灶 4：渲染器仅 2 原语，GPU 窗口管线从未真跑通
- [SceneItem](../../crates/forma-kernel/src/extension.rs#L111-L129) 只有 `Rect` 与单色 `Path`：**无圆角矩形、无边框/描边、无阴影/Elevation、无背景模糊（Liquid Glass/Mica/Acrylic）、无渐变、无图片/纹理、无 SVG/图标、无圆角裁剪、无透明合成层（`saveLayer`）、无 2D/3D 变换**。`CustomElement` 0 实现。
- **7/8 端零 GPU 接入**；[gpu_window.rs](../../crates/forma-render/src/gpu_window.rs#L184-L196) 直接拒绝所有非 Apple 平台。
- **macOS 唯一接入路径极低效**：[surface.rs](../../crates/forma-shell-native-macos/src/surface.rs#L749-L762) 从不调用 `present_frame`；GPU 模式走“Vello GPU → 同步 `poll(Wait)` 回读 CPU → 每帧新建 `wgpu::Texture` 再上传”；CPU 模式甚至**每帧 PNG 编码后再 `NSImage::initWithData` 解码上屏**。
- **`gpu_window.rs` 5 处未跑通的硬 Bug**：
  1. 局部脏区拷贝（L835–L844）固定从 `Origin3d::ZERO` 读取，把窗口左上角贴到脏区 `(x, y)`。
  2. `create_offscreen`（L774–L789）缺少 `COPY_DST`，但 L701 向其拷贝（必触发 wgpu validation panic）。
  3. Timestamp query readback buffer（L85–L94, L570, L602–L621）仅 8 字节却要求写 16 字节、缺少 `MAP_READ`（且 WebGPU 禁止 `QUERY_RESOLVE | MAP_READ`）、读出单时间戳当 delta。
  4. 无多视图特性下在单层 2D Pass 设置 `multiview_mask: NonZeroU32::new(1)`（L535, L556）。
  5. `present_frame`（L510–L518）绕开 `acquire_presentable()`，不处理 `Outdated`/`Lost`。
- `GpuBackend` 每帧重建纹理与 staging buffer 并同步等待；`submit_frame_damaged` 忽略脏区全帧重绘；`ladder::decide` 无调用者。

#### 病灶 5：设计系统 90% 未接线且存在双 Trait 分裂
- `forma-kernel/src/extension.rs:772` 的 `DesignLanguagePack` 在全仓 **0 实现**；[forma-design/src/dlp.rs](../../crates/forma-design/src/dlp.rs#L210) 另定义不兼容同名 trait，并用静态 `match id`（L1101–L1126）封闭注册 10 个 ZST；`SurfaceRole` 与 `MotionPhysicsTable` 也双份定义。
- 6 个平台包（Apple/Fluent/Adwaita/HarmonyPC/HarmonyMobile/Web）全部转发同一套 `neutral_directive` / `neutral_material`（仅区分 `Surface`/`ActionTrigger`，忽略 `Pressed` 态与 `Secondary`/`Subtle`/`Ghost` 意图）；`WindowsFluent2Pack` 甚至漏出 `lib.rs` re-export。
- `SlotDirective`、`FocusStyle`、`Tokens::corner_radius`、`MotionPhysicsTable`、`Anatomy`、`WindowDecoration` 及 [state.rs](../../crates/forma-design/src/state.rs) 全部 8 个控件状态机在 `forma-design` 外均为 **0 调用**。
- `BrandStrategy` 在 `crates/` 中命中 **0 次**（仅存在 Markdown 文档）；W3C DTCG 2025.10 JSON 解析器为 **0 行代码**。
- `forma-rust-dsl` 多处硬编码 `DefaultPack`（[view.rs](../../crates/forma-rust-dsl/src/view.rs#L321)、[mount.rs](../../crates/forma-rust-dsl/src/mount.rs#L327)），靠 RGBA 字节反查函数（[resolution.rs](../../crates/forma-design/src/resolution.rs#L197-L265)）猜语义色角色。

#### 病灶 6：组件库“波将金村”与 HTML 包裹的静态工作台
- [Checkbox](../../crates/forma-rust-dsl/src/view.rs#L724)、[Radio](../../crates/forma-rust-dsl/src/view.rs#L810)、[Toggle](../../crates/forma-rust-dsl/src/primitives.rs#L568) 输出**像素完全相同的 `16×16` 纯色方块**，均无点击绑定、无边框（白底未选中不可见）。
- [DestinationSet](../../crates/forma-rust-dsl/src/primitives.rs#L176-L226) 无 `Text` 子节点与填充色，渲染为空白；`SegmentedSelection` 无选中高亮；`SplitAction` 无点击与下拉菜单；`ModalPresentation`/`AnchoredOverlay`/`TransientFeedback`/`CommandSurface`/`SplitNavigation` 全是普通内联 Flex 盒子。
- [CollectionView](../../crates/forma-rust-dsl/src/primitives.rs#L789) 的 `scroll_offset` 为静态 prop，与引擎滚轮滚动断链，且占位项无稳定 key 导致几何错位。
- `Slider`/`Select`/`TreeView`/`SplitPane`/`Tabs`/`ColorPicker`/`Menu`/`Tooltip`/`DataTable` 等核心控件完全缺失。
- [explorer/index.html](../../crates/forma-shell-web-demo/examples/explorer/index.html) 是 **206 行手写 HTML/CSS/JS**，预览画布为不可交互的一次性静态 RGBA 位图。

#### 病灶 7：八端壳层泄漏/UB/依赖倒置与空心 `forma-parity`
- **八端硬伤**：
  - **Linux**：[surface.rs](../../crates/forma-shell-native-linux/src/surface.rs#L215-L221) `present()` 恒返回 `Err`；[ffi.rs](../../crates/forma-shell-native-linux/src/ffi.rs#L32-L36) 声明了 GTK4 已移除的 `gtk_main`/`gtk_main_quit`；仅 `push_keyval`，未知键映射为 `Escape`。
  - **鸿蒙 Mobile & PC**：[surface.rs](../../crates/forma-shell-native-harmonyos/src/surface.rs#L124-L156) `present(_frame)` 忽略像素、提交未初始化缓冲却返回 `Ok(())` 且泄漏 `fence_fd`；PC 端无自由多窗、标题栏避让、UDMF、`onContinue`、`hdsEffect`。
  - **iOS**：[surface.rs](../../crates/forma-shell-native-ios/src/surface.rs#L144-L169) 每次 resize 泄漏 `CVPixelBuffer`（无 `CVPixelBufferRelease`/`Drop`）且非 `IOSurface` 无法上屏；仅 `push_hid_key`。
  - **Android**：[surface.rs](../../crates/forma-shell-native-android/src/surface.rs#L95-L124) `pump_os()` 将空 `out_data` 强转 `*const AInputEvent`（UB）；`present_damaged` 传 `in_out_dirty=null` 且步长越界校验不足；[host.rs](../../crates/forma-shell-native-android/src/host.rs#L193-L220) 窗口销毁后恢复时复用旧 `ANativeWindow*`（UAF）；生产依赖拉入 `forma-rust-dsl`。
  - **Win32**：[ffi.rs](../../crates/forma-shell-native-win32/src/ffi.rs#L247-L262) `loword`/`hiword` 零扩展截断负坐标、`WM_CHAR` 丢弃 UTF-16 代理对、`WM_DESTROY` 杀整进程且不清理映射；无 DPI 感知/UIA；生产依赖拉入 `forma-rust-dsl`。
  - **macOS**：`active` 窗口不随焦点更新、无 `MouseMoved`（悬停死）、`NSMenu` 的 `formaCommand:` 无 target、IME 回调空实现、AccessKit 用 `decoded.changed` 覆盖全集丢弃未变节点与删除项、逐帧 PNG 编解码。
  - **Web**：裸 `<canvas>` 无 ARIA 镜像、IME 监听挂在 `<canvas>` 上在浏览器无效、`Drop` 未解绑事件监听。
- **所有权倒置**：[forma-shell-web-demo/src/web.rs](../../crates/forma-shell-web-demo/src/web.rs#L3-L6) 和 [window_demo.rs](../../crates/forma-runtime-ts/examples/window_demo.rs#L58-L127) 均被迫绕开 `ShellRuntime`，因为 `ShellRuntime` 私吞了 `FrameEngine` 且 8 窗共用单个 `PresentPlanner`。
- **双端同构与 `forma-parity` 失真**：`packages/forma-ts/src/forma.js` 无 ESM、无 `forma/ui`、无 `.value`、无 `onTrigger`（按中文标签轮询 `pollActions()`）、每节点三次 JSON 编解码、JS 独立实现无 `Owner` 会泄漏的响应式图；`oxc_*` 仅在 `dev-dependencies`；[forma-parity](../../crates/forma-parity/tests/parity.rs) 的 2,032 行测试 **0 次调用 `FormaTS.*`**，多处直接调 Rust `engine_mut()` 测引擎自己。

---

## 2. 对标 Flutter / Qt Quick Controls 2 / Tauri 与八端 Widgetbook 差距

### 2.1 四框架能力对标矩阵

| 维度 | Flutter / Qt6 / Tauri v2 | FormaUI 现状实证 | 差距 |
| --- | --- | --- | --- |
| **渲染原语与 GPU** | Impeller/Skia/Qt RHI：RRect、阴影、Blur、渐变、SVG/图片、裁剪层、透明层、变换、直呈 Swapchain | 仅 `Rect` + 单色 `Path`；7/8 端无 GPU；macOS 逐帧 PNG 或 GPU→CPU→GPU | **致命** |
| **原生风格与定制** | Qt Quick Controls 2（无头状态 + 可替换 Delegate）；Flutter（Material/Cupertino + `ThemeExtension`） | 仅 10 平色入像素；6 包共 `neutral_directive`；硬编码 `DefaultPack` + RGBA 反查 | **架构缺失** |
| **布局与虚拟化** | Flex/Grid + 基线 + Sliver + Overlay/Portal/Z-Index + 安全区/键盘避让 + HiDPI | Taffy 缓存死代码；无基线/Overlay/横向滚动/安全区/DPR；列表滚动断链错位 | **严重** |
| **文本与输入法** | 系统字体/粗斜/可变/等宽/Emoji/省略号/Grapheme/点击光标/剪贴板/全端 IME | 仅 2.3MB Noto Regular（仅 `Hani`）；无等宽/粗斜/Emoji；撕裂 ZWJ；**8 端 IME 全缺** | **致命** |
| **宿主事件模型** | Flutter Embedder / Qt QPA / Tauri(`tao`)：主线程事件反转 + VSync + 每窗独立目标 | `poll()` + `sleep(8ms)`；`ShellRuntime` 吞引擎；L1 反向依赖 `rust-dsl`/`design` | **架构错误** |
| **开发者体验** | Stateful Hot Reload / 标准 ESM + Vite / 完善 CLI | 无 `forma/ui`、无 ESM、无热重载、无 `--help`/`new`/`build` | **严重失信** |
| **非功能证据** | 公开基准、真实 RSS、稳定包体、崩溃恢复 | `ADR-016` 已移出 CI；私造假列表挑 5 轮最优 P99；RSS 缺失；循环无回滚 | **未达标** |

### 2.2 自举八端 Widgetbook（含原生 / 品牌 / 自定义三态风格）必补的 5 根支柱

1. **真实交互工作台控件**：`TreeView`、`SplitPane`（可拖拽）、`SearchInput`、`Tabs`、`Select`、`Slider`、`Switch`、`Checkbox`、`Radio`、`ColorPicker`、`ModalDialog`、`Popover`/`Tooltip`、`ScrollBar`、等宽代码与事件日志流。
2. **Widgetbook 平台无关领域模型**：`UseCaseRegistry`（树形目录+搜索+标签）、类型化 `Knob<T>`（`bool`/`int`/`double`/`string`/`color`/`enum`/`slider`/`nullable`）、可组合 `Addon` 管线（`PlatformDlp`、`ThemeMode` 亮/暗/高对比、`BrandStrategy`、`DeviceFrame`、`TextScale 100–300%`、`Locale/RTL`、`InspectorOverlay`、`ZoomPan`）、持续挂载且转发事件的隔离 `PreviewViewport`、统一 `RouterState`。
3. **三层可插拔风格体系**：无头行为状态机层 + 动态 `DlpRegistry`/W3C DTCG 令牌与三档品牌覆写层（`NativeFirst` / `BrandAdaptive` / `CustomStyle`，严守 `EI-01`/`EI-02`/`reduced_motion` 兜底）+ 第三方可完整替换几何与绘制的 `ControlStyleDelegate` 层。
4. **现代 2D `PaintCommand` IR 与八端直呈 GPU/高效 CPU 上屏**。
5. **Rust 与 TS 双前端用例同时挂载进同一个工作台**。

---

## 3. 十大基本原则兑现总账与 6 处规范/ADR 冲突

### 3.1 九项初始原则 + 第十原则（ADR-017）

| 原则 | 判定 | 最短证伪证据 |
| --- | --- | --- |
| 1. 可扩展 | 不合格 | `DesignLanguagePack`/`CustomElement`/`ServicePlugin` 0 实现，`ExtensionRegistry` 0 调用，`dlp::pack` 封闭 `match`，无 `forma-extension.toml` ACL |
| 2. 可读 | 局部合格 | 总纲示例 `forma/ui`/`count.value` 不存在；`engine.rs`(6,916L)、`server.rs`(5,715L)、`metrics.rs`(3,460L)、`lib.rs`(3,204L) 摧毁阅读专注度 |
| 3. 可维护 | 不合格 | 23 crate 碎片与上帝文件并存；29 `pub` 字段引发 8 crate 直写；`arch_gate.rs` 可被别名/新 crate/dev-dep 绕过 |
| 4. 鲁棒 | 阻断 | 卸载泄漏、列表错位、只读审批改单、循环无回滚、5 端 FFI UB/泄漏、保护盾冒泡绕过、`HitlApprovalProof` 可伪造 |
| 5. 高性能 | 未证实 | Taffy 缓存死代码、每帧全树重塑文本、克隆 `prev_scene`、O(N²) HitSlop 与 P7 YAML、macOS PNG 编解码 |
| 6. 平台原生 | 阻断 | 0/8 实机安装；90% DLP 字段未入像素；Linux/鸿蒙无像素；鸿蒙 PC `2in1`/UDMF/`onContinue` 为 0 行 |
| 7. 人体工学 | 阻断 | `EI-06`/`EI-07` 豁免；嵌套 AX/HitRect 坐标错；HitTest 遮挡反序；无焦点陷阱；8 端 IME 缺失 |
| 8. 双端易上手 | 不合格 | 无 `new`/`build`/`--help`/热重载；TS 无 ESM/回调/内核信号；`forma-parity` 0 测 `FormaTS` |
| 9. 深度 AI 友好 | 半成品掺水 | 38k 行工具中大量自证剧场；`ReadOnly` 实写订单；MCP × Intents/HMAF 三路投影 0 行 |
| 10. 每行代码是负担 | 历史违背 | 43.6% 治理代码、54.8% 非核心内核、244 份详设、根目录垃圾文件；`test-baseline.json` 反而阻止删冗 |

### 3.2 6 处必须消除的规范/ADR 自相矛盾

1. **4 套冲突层级编号**：总纲（L1=Shell, L4=Kernel）、[core-engine](../architecture/core-engine-and-ergonomic-api.md#L166-L172)（Kernel 同标 L0/L4）、[ADR-005](../adr/ADR-005-frame-loop-engine-crate.md)（Engine=L2）、`forma-render/Cargo.toml:6`（Render=L6）、[ADR-006](../adr/ADR-006-forma-ax-l1-mcp-tool-surface.md)（标题 L1 / 正文 L6）。
2. **4 套 crate 数量**：10（core-engine）vs 17（总纲）vs 19（[ADR-015](../adr/ADR-015-DEPENDENCY-SURFACE-ENUMERATION.md)）vs 23（实际）。
3. **`unsafe` 红线破窗**：[ADR-008](../adr/ADR-008-native-window-backend-and-unsafe-boundary.md) 承诺“仅 `ffi.rs` unsafe、render 永不 unsafe”，实际 6 端 crate 级 `allow(unsafe_code)` + 公有裸指针 API + [gpu_window.rs](../../crates/forma-render/src/gpu_window.rs#L14) 破例。
4. **`ADR-015` 追认倒置依赖**：把 `forma-ax` 7-crate 扇入与 `shell-native-{android,win32} → rust-dsl` 写进白名单而非修复。
5. **OS 最低版本冲突**：[验收计划](../acceptance/FORMAUI-8-PLATFORM-ACCEPTANCE-PLAN.md#L26-L30)（Android 16/17、鸿蒙 5/6、GNOME 46）vs [E10](../acceptance/E10-READINESS.md#L20)（Android 15、鸿蒙 7）vs [platform-dlp](../architecture/platform-design-languages-and-adaptive-architecture.md#L101)（GNOME 49–51）。
6. **`ADR-012` 反噬 `ADR-017`**：字符串计数的 `.forma/test-baseline.json` 在删除废弃治理代码及对应单测时触发 exit 6 阻断简化。

---

## 4. SOLID / 迪米特 / CARP / DRY / 封装 / Clean Arch / 注意力集中诊断

| 原则 | 典型违例（`path:line`） | 根治方案 |
| --- | --- | --- |
| **SRP & SoC** | `engine.rs`（6,916L 含 10 职）；`ax/server.rs`（5,715L 含 7 层）；`kernel/extension.rs`（943 生产行杂烩）；`cli/lib.rs`（3,204L 混解析/编排/JSON/退出码） | 按单一变更原因拆解：内核只留图/树/响应式/调度/事件；`FrameEngine` 拆 6 聚合；`AxServer` 拆 `Transport`/`UseCases`/`Governance` |
| **封装 & 迪米特法则** | `FrameEngine` 29 个 `pub` 字段（`engine.rs:327-412`），8 个 crate 直写 `.tree`/`.styles`/`.colors`/`.ax`/`.scheduler` | 零 `pub` 内部表；`SceneGraph` 唯一聚合根，原子 `unmount_subtree` 与 `apply_batch` |
| **OCP & CARP** | `dlp::pack` 封闭 `match`（`dlp.rs:1101`）；`View` 封闭 enum 逼出 5 组平行 `match`；`primitives.rs` 急切拍扁丢身份 | `DlpRegistry` + `Headless State Machine` + `ControlStyleDelegate` 组合 |
| **LSP & 显式依赖** | Linux 恒 `Err`、鸿蒙空提交返 `Ok(())`；`PresentTarget` 缺 `WindowId`；`LayoutWorld` 假实现 `CacheTree`；壳层真/桩返回签名不一致（`Result` vs `()`） | `PlatformCapabilities` 位 + 禁空提交返 `Ok` + `present(WindowId, ...)` + 统一跨目标签名 |
| **ISP** | `OsShellBridge`（8 方法大接口，`extension.rs:367`）；`RenderBackend` 混提交/回读/亮度采样/显存遥测 | 拆窄接口：`WindowSurface`/`ClipboardPort`/`ImePort`/`A11yPort`/`FrameSubmitter`/`PixelReadback` |
| **DRY** | 双 `DesignLanguagePack`/双 `SurfaceRole`/双挂载卸载（`mount.rs` vs `bridge.rs`）/五套坐标/双 SHA-256/三 FNV-1a/六 `temp_dir`/三 `collect_rs`/五 `wgpu::Instance`/三 AccessKit 编码器/三处 `RiskTier` | 全仓唯一真源：`UiCommand` IR、`GeometryIndex`、`PackSpec`、`BaseWindowTable`、`AccessKitDecoder`、`RiskPolicy` |
| **DIP & Clean Arch** | `shell-native-{android,win32} → rust-dsl`；`shell → design`；`ax ↔ rust-dsl` dev 环；`rust-dsl` 硬编码 `DefaultPack`；`ShellRuntime` 吞引擎 | 严格向内收敛；L1 壳层只实现 `PlatformHost` 端口，顶层 `AppRunner` 负责装配；CLI/MCP 共用 `UseCase` |
| **Focus** | 23 crate / 244 详设 / 27 CLI 子命令（缺 `--help`/`new`） | 冻结新治理功能，收敛 23 → 11 crate、244 详设归档至 `docs/archive/` |

---

## 5. 目标架构：23 → 11 核心 Crates 与 DDD / 设计模式边界

### 5.1 洁净分层（L0–L4）与 4 个限界上下文

- **L0 微内核**：`forma-kernel`（≤2,200 生产行，零外依，`no_std`）。
- **L1 基础引擎子系统**（仅依赖 `kernel`，互不依赖）：`forma-layout`、`forma-text`、`forma-render`。
- **L2 设计系统**（仅依赖 `kernel`）：`forma-design`。
- **L3 运行时、平台与双前端**：`forma-runtime`（合并 `engine` + `shell` + `shell-native`）、`forma-platform`（统一 7 端适配器，绝不依赖 `dsl`/`design`；如打包需要 `cdylib`/`wasm` 薄壳放在 `examples/` 或专用发布壳）、`forma-rust-dsl`、`forma-runtime-ts`。
- **L4 开发工具与 AI 协议**：`forma-ax`（吸收 `compact`/`hitl`/`transaction`）、`forma-cli`（6 真命令 + `cargo metadata` `arch-lint`，替代 `forma-harness`）。
- **迁出 `crates/`**：`forma-parity` → `tests/parity/`；`forma-acceptance-app` 与 `forma-shell-web-demo` → `examples/`。

### 5.2 DDD 与设计模式：精准使用 vs 绝对禁区

- **精准使用**：4 个 DDD 限界上下文与防腐层；`SceneGraph` / `WindowSession` / `ChangeOrder` 聚合根；`UiCommand` 与 `PaintCommand` 命令 IR；`DlpRegistry` + `ControlStyleDelegate` 策略/代理；`PlatformHost` × `WindowSession` 桥接/PAL；控件/手势/帧阶段显式状态机；CLI/MCP 共享 `UseCase` 交互器。
- **绝对禁区**：禁止给 `NodeArena`/`Style`/`Rect`/`Color` 套 Repository/AbstractFactory/DI 容器；禁止在 `layout`/`text`/`render` 间插异步事件总线或 CQRS；禁止保留零调用的预研插件框架；禁止用宏体操/代码生成制造虚假减行。

---

## 6. 「砍掉一半代码但不影响功能」定量推演

### 6.1 全仓 23 Crate 基线分布（括号跟踪拆分）

| Crate | 物理行 | 生产行 | 文档/空行 | 测试行 | 示例行 | 占比 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `forma-cli` | 18,380 | 10,070 | 2,196 | 6,114 | 0 | 20.9% |
| `forma-ax` | 12,853 | 4,667 | 970 | 5,810 | 1,406 | 14.6% |
| `forma-kernel` | 8,761 | 4,111 | 1,605 | 3,045 | 0 | 10.0% |
| `forma-engine` | 7,601 | 2,637 | 684 | 4,280 | 0 | 8.6% |
| `forma-harness` | 7,143 | 3,616 | 960 | 2,391 | 176 | 8.1% |
| `forma-rust-dsl` | 4,734 | 2,087 | 615 | 1,030 | 1,002 | 5.4% |
| `forma-design` | 4,513 | 2,342 | 805 | 1,366 | 0 | 5.1% |
| `forma-shell` | 3,064 | 848 | 355 | 1,569 | 292 | 3.5% |
| `forma-runtime-ts` | 2,906 | 982 | 190 | 1,260 | 474 | 3.3% |
| `forma-render` | 2,899 | 1,911 | 346 | 642 | 0 | 3.3% |
| `forma-shell-native-macos` | 2,332 | 1,201 | 324 | 651 | 156 | 2.7% |
| `forma-parity` | 2,198 | 0 | 4 | 2,194 | 0 | 2.5% |
| `forma-acceptance-app` | 2,104 | 1,220 | 355 | 529 | 0 | 2.4% |
| `forma-shell-native-android` | 1,349 | 906 | 327 | 116 | 0 | 1.5% |
| `forma-text` | 1,189 | 596 | 219 | 374 | 0 | 1.4% |
| `forma-layout` | 1,114 | 452 | 176 | 486 | 0 | 1.3% |
| `forma-shell-web` | 1,078 | 682 | 202 | 194 | 0 | 1.2% |
| `forma-shell-native-win32` | 888 | 633 | 142 | 0 | 113 | 1.0% |
| `forma-shell-native` | 673 | 323 | 147 | 203 | 0 | 0.8% |
| `forma-shell-native-ios` | 588 | 383 | 152 | 53 | 0 | 0.7% |
| `forma-shell-web-demo` | 552 | 262 | 63 | 0 | 227 | 0.6% |
| `forma-shell-native-harmonyos` | 550 | 341 | 142 | 67 | 0 | 0.6% |
| `forma-shell-native-linux` | 477 | 285 | 137 | 55 | 0 | 0.5% |
| **合计** | **87,946** | **40,555** | **11,116** | **32,429** | **3,846** | **100%** |

*(注：§1 病灶 2 引用 `forma-kernel` 各文件 `prod=5,539` 为含文档/空行口径；上表 `4,111` 为扣除文档/空行后的纯生产语句口径，两口径一致无矛盾。)*

### 6.2 方案 A（生产代码砍半：`40,555 → 19,990`，−50.7%）

| 区块 | 现状生产行 | 目标生产行 | 净变化 | 保留与削减说明 |
| --- | ---: | ---: | ---: | --- |
| `forma-cli` 18 个治理剧场模块 | 5,281 | 0 | −5,281 | 退役假基准/trailer/HCE/空 `fix`/GitHub `curl`；有效断言迁入 `#[cfg(test)]` |
| `forma-cli` 6 个真命令重写 | 4,789 | 1,241 | −3,548 | 表驱动解析 + 补 `--help` + 公开 DSL 基准 |
| `forma-harness` 整包退役 | 3,616 | 120 | −3,496 | `cargo metadata` `arch-lint` 替代，去掉 `syn` 依赖 |
| `forma-ax` 去冗余收口 | 4,667 | 2,147 | −2,520 | 删 `ws`/`genui`，`injection` 入 `tests/`，合并双 JSON-RPC；保留全部 11 核心 MCP 工具 |
| *工具与治理小计* | *18,353* | *3,508* | *−14,845* | *占比 45.3% → 17.5%（占总削减 72%）* |
| `forma-design` 数据驱动 | 2,342 | 1,392 | −950 | `PackSpec` 表替换 10 个 ZST 样板，消除双定义 |
| `forma-shell` + 8 端壳层 | 5,153 | 3,953 | −1,200 | 共享 `BaseWindowTable`/`StubPlatform`/`AccessKitDecoder`，剥离 Android Demo |
| `forma-kernel` 去死代码 | 4,111 | 3,211 | −900 | 删 `registry`/`ServicePlugin`/`CustomElement`；若再迁出 `compact`/`hitl`/`tx` 可降至 ~2,100 |
| `forma-acceptance-app` DDD | 1,220 | 400 | −820 | 剧本迁 `tests/`，单一 `RiskPolicy` |
| `rust-dsl` + `runtime-ts` + `engine` + `render` | 7,617 | 5,767 | −1,850 | 统一 `UiCommand` IR 与 `GeometryIndex`，消重复初始化 |
| `forma-layout` + `forma-text` | 1,048 | 1,048 | 0 | 保持精悍并接通真缓存 |
| **合计（方案 A）** | **40,555** | **19,990** | **−20,565 (−50.7%)** | **核心 UI + AI-Native + 8 端能力 0 损失** |

### 6.3 方案 B（全仓物理行砍半：`87,946 → 42,362`，−51.8%）

在方案 A 基础上，同步退役被删治理代码的伴生单测与冗余示例，并将 `engine.rs`（3,988 测试行）与 `server.rs`（3,612 测试行）的内部表同步组合测试替换为聚合根行为测试与表驱动双端对拍测试：

| 区块 | 现状物理行 | 净削减 | 目标物理行 |
| --- | ---: | ---: | ---: |
| 工具与治理（`cli` + `harness` + `ax`） | 38,376 | −30,984 | 7,392 |
| 核心引擎与内核（`kernel` + `engine` + `layout` + `text`） | 18,665 | −4,400 | 14,265 |
| 设计、渲染与双前端（`design` + `render` + `rust-dsl` + `runtime-ts` + `parity`） | 17,250 | −6,300 | 10,950 |
| 八端壳层与验收应用（`shell*` + `acceptance-app`） | 13,655 | −3,900 | 9,755 |
| **合计（方案 B）** | **87,946** | **−45,584 (−51.8%)** | **42,362** |

*注意*：Wave 3–4 新增真实渲染原语、交互控件、八端真上屏与自举 Widgetbook 会带来合理的生产功能净增；因此**先减重至方案 A/B 基线，再为真实用户价值增量付费**，并在每波次单独汇报净增/净删口径。

---

## 7. 执行入口与规格文档导航

本报告对应的正式决策、实施路线图与可测试 SDD 规格如下：

- **架构决策（待签核）**：[ADR-018 激进式重构与边界收敛](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md)
- **SDD 总索引与规范约定**：[docs/sdd/README.md](../sdd/README.md)
- **分阶段实施计划（Wave 0–4）**：[docs/sdd/IMPLEMENTATION-PLAN.md](../sdd/IMPLEMENTATION-PLAN.md)
- **四份可执行规格**：
  - [SPEC-01 工作区拓扑与治理重置](../sdd/SPEC-01-WORKSPACE-AND-GOVERNANCE-RESET.md)
  - [SPEC-02 微内核、引擎聚合根与统一 UI IR](../sdd/SPEC-02-KERNEL-ENGINE-AND-UI-IR.md)
  - [SPEC-03 渲染、文本与可插拔设计系统](../sdd/SPEC-03-RENDER-TEXT-AND-DESIGN-SYSTEM.md)
  - [SPEC-04 八端 PAL 与自举 Widgetbook](../sdd/SPEC-04-8-PLATFORM-PAL-AND-WIDGETBOOK.md)
