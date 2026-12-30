# SPEC-V4-04: 全端多模态输入、富文本/IME/i18n/RTL 与统一桌面/移动 Shell

> **状态**：Draft · **日期**：2026-12-30 · **波次**：Wave 39（`P1-3`, `P1-4`）  
> **代码基线**：`HEAD` `44aef71`  
> **所属 Crate / 目录**：`crates/forma-kernel/` · `crates/forma-runtime/` · `crates/forma-text/` · `crates/forma-layout/` · `crates/forma-design/` · `crates/forma-rust-dsl/` · `crates/forma-platform/`  
> **追踪审计项**：`PC-03`, `PC-04`, `PC-05`, `PC-06`, `PC-08`, `PC-09`, `PC-10`  
> **关联文档**：[TASK-CHARTER.md](./TASK-CHARTER.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md)

---

## 1. 现状审计（Grounded Current-State Audit）

| 缺陷域 | 精确文件与行号 | 实证问题 |
| --- | --- | --- |
| 多模态输入字段丢失 | `crates/forma-runtime/src/input.rs:289-291`, `crates/forma-kernel/src/events.rs` | `NativeEvent` 丢弃鼠标按键身份、Ctrl/Alt/Meta/Super、横滚轮、多点触控 ID、手写笔压感与倾角；`GestureArena::set_viewport` 丢弃 `_width`；`pointer_id=0` 硬编码且 `ExtendedEngineInput::Touch` 未注入 `GestureArena`；`FrameEngine::set_cursor` 未同步 OS 光标 |
| 拖拽与富剪贴板空白 | `crates/forma-platform/` 全 8 端 | 零跨应用拖放/文件拖放、零 HTML/图片剪贴板（仅 Win32/macOS/Wayland 纯文本剪贴板） |
| 文本编辑与 IME 断层 | `crates/forma-text/src/engine.rs:283,639`, `crates/forma-runtime/src/text_edit.rs`, `crates/forma-platform/src/macos/ffi.rs:406-408,498-501`, `crates/forma-platform/src/web/web_surface.rs` | 文本编辑未接复制/剪切/粘贴与 `Ctrl/Cmd+Z/Y/A`；`RichEditor` 漏设 `multiline: true`；`TextBridgeAdapter` 丢弃对齐/省略/斜体/字体族/DPR；省略截断丢弃富 span；`set_fallbacks` 覆盖系统 `Hani` 链；Web 候选窗固定 `left:-9999px;top:0`；macOS `characterIndexForPoint` 忽略 `_point` 且 `doCommandBySelector` no-op；撤消快照全量克隆文档、字素边界从 0 扫描 |
| i18n / RTL / 非拉丁字体空白 | `crates/forma-kernel/`, `crates/forma-layout/`, `crates/forma-text/` | 全 8 端系统 Locale 探测 `L0`（`environment.rs:280-288` 死分支）；无消息目录/复数/格式化；无 Taffy RTL 镜像；内嵌 Noto 缺阿拉伯/希伯来/印地/泰语/日韩/彩色 Emoji，渲染器忽略 `GlyphRunData::is_color` |
| 桌面 Shell 与系统能力缺失 | `crates/forma-platform/`, `crates/forma-rust-dsl/` | `WindowChromeSpec` 仅含 `title: String`；无无边框拖拽/圆角/resize、OS Popup/Tooltip 子窗口、系统托盘/上下文菜单/全局热键/`NSSavePanel`/XDG Portal/通知/权限、框架级 `Router`/`Navigator` |
| 移动安全区与折叠屏断链 | `bindings/forma-ohos-napi/src/lib.rs:519-522`, `examples/android-e2e/` | OHOS `on_avoid_area` 写入后布局从未读取；无折叠屏 `FoldingFeature`/`foldStatusChange` 注入 |

---

## 2. 破坏性变更与删除清单（ADR-017）

| 删除 / 替换目标 | 位置 | 替代方案 |
| --- | --- | --- |
| `GestureArena::set_viewport(_width)` 死参数与 `pointer_id = 0` | `crates/forma-runtime/src/input.rs:289-291` | 保存真实 `viewport_width` 并透传真实 `pointer_id` |
| `TextEditorService` 整文档 `String` 快照克隆与 `O(N)` 字素扫描 | `crates/forma-runtime/src/text_edit.rs` | 增量 diff edit-op 撤消栈 + 从当前光标双向邻域扫描 UAX #29 边界 |
| `set_fallbacks` 覆盖 `Hani` 系统回退链 | `crates/forma-text/src/engine.rs:283` | 追加式保留系统 CJK/RTL/Emoji 回退链 |
| `characterIndexForPoint` 忽略 `_point` 恒返 0 | `crates/forma-platform/src/macos/ffi.rs:498-501` | 查询 `TextEditorService` 真实坐标 hit-test |
| `WindowChromeSpec { title: String }` 单字段结构 | `crates/forma-platform/src/` | 扩展为包含 `frameless`/`drag_regions`/`corner_radius`/`backdrop`/`resizable` 的完整规约 |
| `environment.rs:280-288` 死 locale 回退分支 | `crates/forma-kernel/src/` / `forma-runtime/` | 接通 8 端真实 OS Locale 查询与 `I18nCatalog` |

---

## 3. 核心架构与精确 API 契约

### 3.1 完整 `NativeEvent` 与 OS 光标同步（`crates/forma-kernel/src/events.rs`）

- 扩展指针/按键事件结构（零外依 `no_std`）：
  - `PointerSample { pointer_id: u32, kind: PointerKind /* Mouse|Touch|Pen */, button: Option<MouseButton>, buttons_mask: u16, x: f32, y: f32, pressure: f32, tilt_x: f32, tilt_y: f32, twist: f32 }`
  - `ScrollDelta { dx: f32, dy: f32, phase: ScrollPhase /* Begin|Update|End|Momentum */ }`
  - `Modifiers { shift: bool, ctrl: bool, alt: bool, meta: bool }`
- `FrameEngine::set_cursor(CursorIcon)` 同步下发至 `PlatformHost::set_cursor`。
- `ExtendedEngineInput::Touch` 接入 `GestureArena` 并在多指缩放/滑动场景保持独立 `pointer_id`。

### 3.2 跨应用拖拽、富剪贴板与文本编辑全量交互

- 统一 `ClipboardPayload { plain_text: Option<String>, html: Option<String>, image_rgba: Option<ImageBuffer>, file_uris: Vec<String> }` 与 `DragDropEvent::{Enter, Over, Drop, Leave}` 接口（Win32 `RegisterDragDrop` / macOS `NSDraggingDestination` / Wayland `wl_data_device` / X11 `Xdnd` / Web `DataTransfer` / OHOS `OH_UdmfData` / Android `startDragAndDrop` / iOS `UIDragInteraction`）。
- `TextEditorService` 补齐：`copy`/`cut`/`paste`、`undo`/`redo`（增量 edit-op）、`select_all`、按词与垂直行移动、鼠标拖选；`RichEditor` 默认启用 `multiline: true`；`TextBridgeAdapter` 完整透传 `align`/`ellipsis`/`italic`/`family`/`scale_factor`；`engine.rs:639` 省略截断保留被截断前缀的富文本 span；Web 隐藏 `<input>` 按光标矩形动态更新 CSS `left`/`top`。

### 3.3 国际化、RTL 镜像与非拉丁/Emoji 可选字体包

- 新增 `I18nCatalog`（轻量键值 + 复数规则 `zero`/`one`/`two`/`few`/`many`/`other`，可选 Fluent feature 先登记 `DEPENDENCY-REGISTRY.md`）。
- `crates/forma-platform` 提供 `query_system_locale() -> String`（BCP 47，8 端真实 OS API）。
- `crates/forma-layout` 新增 `LayoutDirection::{Ltr, Rtl}`：在 `Rtl` 下自动镜像 flex/grid 主轴起点、`padding_start/end`、`margin_start/end`。
- `crates/forma-text` 支持外部按需加载 CJK/Arabic/Hebrew/Indic/Thai/Color Emoji 字体包（**禁止默认打入 WASM/NAPI 主包**）；渲染器真实消费 `GlyphRunData::is_color`。

### 3.4 统一桌面 Shell、移动安全区/折叠屏与 `Router`

- `WindowChromeSpec` 扩充：`decorations: bool`, `transparent_titlebar: bool`, `drag_regions: Vec<Rect>`, `resize_border_px: f32`, `backdrop: BackdropKind`。
- 新增 `TrayHandle` / `GlobalHotkeyHandle` / `SaveFileDialogSpec` / `NotificationSpec` / `PermissionKind`（未实现平台严格返回 `CapabilityDenied`，并由 `platform_capabilities_never_fake_ok` 校验）。
- `crates/forma-runtime/src/router.rs`（从 Workbench 提升为框架级 `Router` / `Navigator`）：栈式/嵌套路由、守卫、深链派发与 Back 键集成。
- 移动与折叠屏：`SafeAreaInsets`（含键盘避让）与 `FoldPosture { is_foldable: bool, state: FoldState, hinge_rect: Option<Rect> }` 强制注入根布局节点。

---

## 4. 规范性需求（Normative Requirements）

- **SPEC-V4-04-R1（多模态输入与光标）**：`NativeEvent` MUST 无损保留鼠标按键、4 类修饰键、横/纵滚轮与惯性阶段、独立 `pointer_id` 与手写笔压感/倾角；`GestureArena::set_viewport` MUST 使用真实宽度且 `Touch` 必经 `GestureArena`；`set_cursor` MUST 同步原生光标。
- **SPEC-V4-04-R2（剪贴板与跨应用 DnD）**：平台层 MUST 支持 `ClipboardPayload`（纯文本/HTML/图片/文件 URI）与 `DragDropEvent`，支持平台MUST通过真实原生 API 实现，不支持端 MUST 返回 `CapabilityDenied`。
- **SPEC-V4-04-R3（文本编辑与 IME 完善）**：`TextEditorService` MUST 接通复制/剪切/粘贴/增量撤销重做/全选/按词/垂直/鼠标选区；`RichEditor` MUST 支持多行；省略截断 MUST 保留富 span；Web IME 候选框 MUST 动态跟随光标矩形；macOS `characterIndexForPoint` 与 `doCommandBySelector` MUST 真实接线。
- **SPEC-V4-04-R4（i18n / RTL / 复杂脚本）**：8 端 MUST 提供 `query_system_locale()`；`I18nCatalog` MUST 支持复数规则与动态切换；`forma-layout` MUST 支持 `LayoutDirection::Rtl` 主轴镜像；外部加载 Arabic/Hebrew/CJK/Emoji 字体包时 shaping 缺字 `tofu == 0` 且渲染 `is_color` 彩色字形。
- **SPEC-V4-04-R5（Shell / 系统集成 / 路由 / 安全区）**：MUST 提升框架级 `Router`/`Navigator`、扩展 `WindowChromeSpec`、实现 OS Popup/托盘/热键/`NSSavePanel`/XDG Portal/通知/权限接口（遵守诚实能力位），并将实时 `SafeAreaInsets` + `FoldPosture` 注入根布局。

---

## 5. 可证伪机检验收标准（Acceptance Criteria）

- **SPEC-V4-04-AC1**：`NativeEvent` 单测验证多点 `pointer_id=1,2`、Ctrl+Alt+Shift+Meta、`dx=-12.5`、笔压 `0.73` 全程透传零丢失；`GestureArena` 边缘手势测试断言宽度 `390` vs `1280` 判定边界不同。
- **SPEC-V4-04-AC2**：Win32/macOS/Wayland/Web 剪贴板测试验证文本 + HTML + PNG/RGBA 往返一致；文件拖放事件模拟测试触发 `Enter -> Over -> Drop` 并携带 URI。
- **SPEC-V4-04-AC3**：`TextEditorService` 单测验证 `Ctrl+A` → `Ctrl+C` → 移动光标 → `Ctrl+V` → `Ctrl+Z` → `Ctrl+Y` 结果一致；`RichEditor` 多行 `\n` 测试断言行数 `>= 2`；富文本省略测试断言前缀保留粗体/颜色 span。
- **SPEC-V4-04-AC4**：Web CDP E2E 断言光标移动后隐藏 `<input>` `getBoundingClientRect().left > 0`（不再是 `-9999px`）；macOS `characterIndexForPoint` 测试对不同 X 坐标返回不同字符索引。
- **SPEC-V4-04-AC5**：复杂脚本黄金集（CJK 混排、阿拉伯 RTL BiDi、希伯来、Emoji ZWJ `👨‍👩‍👧‍👦`）在挂载测试字体包下断言缺字 `tofu == 0` 且 `is_color` 输出非单色像素。
- **SPEC-V4-04-AC6**：`forma-layout` 单测在 `LayoutDirection::Rtl`（模拟 `ar-SA` locale）下断言子元素 X 坐标严格镜像翻转。
- **SPEC-V4-04-AC7**：`I18nCatalog` 单测验证英文/中文/阿拉伯语复数规则选择正确；8 端 `query_system_locale()` 返回合法 BCP 47 标签（非空）。
- **SPEC-V4-04-AC8**：安全区/键盘弹出/折叠屏单测断言根节点内容区 `inset` 与输入 `SafeAreaInsets`/`FoldPosture` 误差 `<= 1.0 px`。
- **SPEC-V4-04-AC9**：`platform_capabilities_never_fake_ok` 单测扫描全部 8 端新增托盘/热键/保存对话框/通知/权限接口：未支持端必返 `Err(CapabilityDenied)`，已支持端必绑定真实符号。
- **SPEC-V4-04-AC10**：统一双系统退出门禁全绿。

---

## 6. 交付产物清单（Deliverables / Artifacts）

| 产物类型 | 精确路径 | 说明 |
| --- | --- | --- |
| 输入与光标 | `crates/forma-kernel/src/events.rs`, `crates/forma-runtime/src/input.rs`, `crates/forma-platform/` | 完整 `PointerSample`/`ScrollDelta`/`Modifiers`、`GestureArena` 修复、OS 光标同步 |
| DnD 与富剪贴板 | `crates/forma-platform/src/{win32,macos,linux,web,android,ios,harmonyos}/` | `ClipboardPayload` 与 `DragDropEvent` 统一接口与原生实现 |
| 文本编辑与 IME | `crates/forma-runtime/src/text_edit.rs`, `crates/forma-text/src/engine.rs`, `crates/forma-platform/src/{web,macos}/` | 增量撤销、快捷键、富省略、保留 `Hani` 链、Web 锚定、macOS IME 命中 |
| i18n/RTL/字体加载 | `crates/forma-design/src/i18n.rs`, `crates/forma-layout/src/world.rs`, `crates/forma-text/` | `I18nCatalog`、`LayoutDirection::Rtl`、按需非拉丁/Emoji 字体加载接口 |
| Shell/路由/安全区 | `crates/forma-runtime/src/router.rs`, `crates/forma-platform/src/`, `crates/forma-rust-dsl/` | 框架级 `Router`、完整 `WindowChromeSpec`、托盘/热键/Portal、安全区/折叠屏注入 |
| 测试与证据 | `tests/i18n_rtl_shaping.rs`, `docs/acceptance/wave-39-input-i18n-shell.md` | CJK/RTL/Emoji 黄金集与 8 端输入/Shell 验证记录 |
