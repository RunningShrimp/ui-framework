# SPEC-03：现代渲染、生产级文本与可插拔设计系统

> **覆盖波次**：Wave 3A · **上游决策**：[ADR-018](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · **任务映射**：`W3-T1`–`W3-T4`（[IMPLEMENTATION-PLAN.md](./IMPLEMENTATION-PLAN.md)）  
> **对标标杆**：Flutter Impeller + Qt Quick Controls 2 Style Delegates + W3C DTCG 2025.10。

---

## 1. 升级 `PaintCommand` IR 与 GPU/CPU 渲染契约（`SPEC-03-R1`）

### 1.1 渲染指令集（取代仅 2 变体的 `SceneItem`）

```rust
pub enum PaintCommand {
    RoundedRect { rect: Rect, radii: [f32; 4], fill: Paint, border: Option<Stroke> },
    BoxShadow { rect: Rect, radii: [f32; 4], color: [u8; 4], blur: f32, spread: f32, offset: (f32, f32) },
    Path { path: Path, fill: Option<Paint>, stroke: Option<Stroke> },
    Image { rect: Rect, image: ImageHandle, fit: ImageFit, corner_radii: [f32; 4] },
    GlyphRun { origin: (f32, f32), run: CachedGlyphRun, color: [u8; 4] },
    BackdropBlur { rect: Rect, radii: [f32; 4], sigma: f32, tint: [u8; 4] },
    PushLayer { clip: Option<RoundedClip>, opacity: f32, transform: Affine2D },
    PopLayer,
}
// Paint = Solid([u8;4]) | LinearGradient { ... } | RadialGradient { ... }
```

- **`SPEC-03-R1.1`**：`vello_cpu` 与 `wgpu`/`vello` GPU 后端 `MUST` 实现同一组 `PaintCommand` 语义（`BackdropBlur` 在不支持平台/无头软件后端下按统一可测的近似模糊/降级策略渲染并标注能力位）。
- **`SPEC-03-R1.2`（DRY 提取）**：将 `PathCommand → kurbo::BezPath`、`sample_luminance_stats`、`wgpu::Instance`/`Renderer` 初始化及纹理回读提取为单一共享辅助模块，消除 `gpu.rs`/`gpu_window.rs`/`lib.rs` 中 4–5 份重复代码。
- **`SPEC-03-R1.3`（修复 `gpu_window.rs` 全部 5 处硬 Bug）**：
  1. 局部脏区拷贝源原点 `MUST` 为 `(x, y)`（严禁固定 `Origin3d::ZERO`）。
  2. 持久离屏纹理 `usage` `MUST` 包含 `COPY_DST`。
  3. Timestamp query `MUST` 使用 `16` 字节 `QUERY_RESOLVE | COPY_SRC` 中间缓冲，再 `copy_buffer_to_buffer` 到 `16` 字节 `COPY_DST | MAP_READ` 回读缓冲，正确计算 `ts1 - ts0`（若设备不支持时间戳特性则显式降级为 `None`）。
  4. 单层 2D `RenderPass` `MUST` 设置 `multiview_mask: None`。
  5. `present_frame` `MUST` 经由 `acquire_presentable()` 统一处理 `Outdated`（reconfigure）与 `Lost`（标记降级并触发重建）。
- **`SPEC-03-R1.4`（直呈 Swapchain 与资源复用）**：
  - `GpuBackend` `MUST` 复用持久离屏纹理与 staging buffer，非回读路径 `MUST NOT` 同步 `device.poll(Wait)`。
  - 原生窗口接入 GPU 时 `MUST` 通过 `RawWindowHandle` 直呈 Swapchain，**严禁** GPU → 同步 CPU 回读 → 每帧新建 GPU 纹理上传的往返；CPU 路径 `MUST NOT` 逐帧编码 PNG 上屏。
  - `ladder::decide` `MUST` 接到真实设备丢失恢复链路，或移除无调用死代码。

---

## 2. 生产级 `forma-text` 规格（`SPEC-03-R2`）

- **`SPEC-03-R2.1`（O(1) 布局缓存）**：将线性 `VecDeque` `ShapeCache` 替换为 O(1) 有界 LRU（键含完整文本切片或带长度/内容校验，禁止裸 64-bit FNV-1a 碰撞风险），直接缓存 `parley::Layout`；合并重复的 `measure`/`measure_rich` 与 `outline`/`outline_rich`。
- **`SPEC-03-R2.2`（完整字体栈与可变轴）**：
  - 提供 `FontFamily::{SystemUi, SansSerif, Serif, Monospace, Named(Arc<str>)}`（`Monospace` 支撑 Widgetbook 代码视图与令牌表）。
  - 缓存解析后的字体面句柄（严禁每帧对每 run 重复 `ttf_parser::Face::parse`），真正应用 `FontWeight` / `FontStyle::Italic` / `face.set_variation(...)`。
  - 支持系统字体回退（拉丁、CJK 中/日/韩、阿拉伯/希伯来 RTL）与彩色 Emoji（位图/COLR 图层或宿主栅格回退）。
- **`SPEC-03-R2.3`（排版属性）**：支持 `TextAlign::{Start, Center, End, Justify}`、`max_lines`、`TextOverflow::{Clip, Ellipsis}`、基线提取（供表单行对齐）与真实 HiDPI `scale_factor`。
- **`SPEC-03-R2.4`（Grapheme 与编辑原语）**：
  - 光标移动与 Backspace/Delete `MUST` 按 Unicode Grapheme Cluster 边界操作（禁止撕裂 ZWJ 组合 Emoji）。
  - 暴露 `point_to_caret(x, y) -> usize`、`line_up/line_down(caret, preferred_x)`、`word_boundaries(caret)`、`caret_rect_for_empty()`（确保空输入框显示光标），支持 `PushLayer`/下划线渲染 IME 预编辑文本。
  - 曲线校验 `MUST` 检查二次/三次贝塞尔控制点 `is_finite()`。

---

## 3. 可插拔设计系统与三档品牌策略（`SPEC-03-R3`）

### 3.1 统一契约与动态注册（修复 OCP / DIP）

- **`SPEC-03-R3.1`（单一 Trait）**：删除 `forma-design/src/dlp.rs:210` 的独立 `DesignLanguagePack` 与重复 `SurfaceRole`，全仓唯一实现 `forma_kernel::DesignLanguagePack`。
- **`SPEC-03-R3.2`（数据驱动 `PackSpec` + 运行时 `DlpRegistry`）**：
  - 用单一 `PackSpec` 数据结构承载内置 7+1 套基础包（`apple-hig-macos`、`apple-hig-ios`、`windows-fluent2`、`android-m3-expressive`、`gnome-adwaita`、`harmonyos-mobile`、`harmonyos-pc`、`web-adaptive` + `high-contrast`），含完整语义色（含 `surface_container_*`、`outline`、`warning`/`success`/`danger`、`scrim`、`shadow`）、字阶、圆角阶、阴影阶、动效弹簧表、焦点环样式（`Ring`/`DoubleRing`/`Glow`/`Dashed`）与平台解剖（`button_order`/`primary_modifier`/`scroll_physics`）。补齐遗漏导出的 `WindowsFluent2Pack` 与暗色模式（`ColorScheme::{Light, Dark}`）。
  - `DlpRegistry` 支持第三方在运行时 `register(Arc<dyn DesignLanguagePack>)` 或通过 **W3C DTCG 2025.10 JSON** 文件加载；`resolve(id)` 对未知包返回显式 `Err`，**禁止**静默回退 `DefaultPack`。
- **`SPEC-03-R3.3`（三档品牌策略 `BrandStrategy`）**：
  ```rust
  pub enum BrandStrategy {
      NativeFirst,                          // 继承宿主 OS 平台包、强调色、字体、材质与解剖
      BrandAdaptive(BrandOverlay),          // 覆写品牌色阶/圆角/字阶，保留平台交互/焦点/导航解剖
      CustomStyle(Arc<dyn StylePackage>),   // 第三方完整接管控件几何、绘制、焦点环与弹簧动效
  }
  ```
- **`SPEC-03-R3.4`（不可突破的人体工学兜底）**：无论何种 `BrandStrategy`，内核/设计解析器 `MUST` 强制保证：`EI-01` 触控热区下限（`≥44pt/48dp`）、`EI-02` `ForcedColors` 高对比与正文 `APCA Lc >= 75`、系统 `reduced_motion` 降级与 `EI-07` 危险动作禁默认回车。

### 3.2 `ControlStyleDelegate`（对标 Qt Quick Controls 2）

- **`SPEC-03-R3.5`**：每个交互控件拆为**两层**：
  1. **无头行为层**（接入 `forma-design/src/state.rs` 的 8+ 个状态机，拥有 `Normal`/`Hover`/`Pressed`/`Focused`/`Disabled`/`Error`、键盘语义、AX Role/States 与动作触发）；
  2. **外观代理层**（`ControlStyleDelegate`）：由当前 `DlpRegistry` + `BrandStrategy` 提供，输出控件各部位的 `PaintCommand` 与建议几何尺寸/圆角/焦点环/弹簧曲线。
- **`SPEC-03-R3.6`**：业务视图与 `forma-rust-dsl` `MUST NOT` 硬编码 `DefaultPack`，`MUST NOT` 使用 RGBA 字节相等反查语义色角色。

---

## 4. 真实交互组件库最小集合（`SPEC-03-R4`）

所有以下控件 `MUST` 接入真实状态机、真实 `ControlStyleDelegate`、真实点击/键盘/触控/焦点/AX 语义（彻底消灭 16×16 相同纯色方块等“波将金”控件）：

| 控件 | 最低真实要求（替换现状） |
| --- | --- |
| `Button` | 支持 `Primary`/`Secondary`/`Subtle`/`Ghost`/`Destructive` 语义配色与圆角/阴影；完整 Hover/Pressed/Focused/Disabled 态 + 图标槽 |
| `Checkbox` / `Radio` / `Switch` | **视觉明显可区分**（方框+勾/三态、圆环+内点、胶囊滑轨+滑动圆块）；未选中态带可见描边；支持点击与 Space 切换 |
| `TextInput` / `SearchInput` / `MultilineEditor` | 真实边框、Placeholder、空框光标、Grapheme 编辑、点击定位、拖选、上下行、剪贴板、`on_change` 与 IME 预编辑下划线 |
| `Slider` | 接入 `SliderState`，支持拖拽、键盘左右微调、刻度/气泡与无障碍数值范围 |
| `Select` / `Dropdown` | 真实 Overlay 浮层、键盘上下/Enter/Esc、外部点击关闭 |
| `Tabs` / `SegmentedSelection` | 可见标签/选中指示器（支持平台风格差异）、方向键切换与点击回调（修复 `DestinationSet` 空白） |
| `TreeView` | 支持层级展开/折叠、选中高亮、键盘上下左右导航（Widgetbook 目录必备） |
| `SplitPane` | 可拖拽分隔条、最小/最大宽约束、折叠面板（Widgetbook 三栏必备） |
| `ScrollView` / `CollectionView` | 双向滚动、可见滚动条（按平台风格）、惯性/弹性物理、`CollectionView` **直连引擎实时滚动偏移** + 稳定 key 虚拟化 |
| `ModalDialog` / `Popover` / `Tooltip` | 真正脱离普通文档流的 **Overlay/Portal 层**、背景 Scrim、焦点陷阱、焦点恢复、Esc 关闭与锚点避让 |
| `ColorPicker` / `CodeView` | 供 Widgetbook `color` knob 与等宽代码/令牌展示使用 |

---

## 5. 可证伪验收标准（Acceptance Criteria）

| ID | 验收测试 | 断言条件 |
| --- | --- | --- |
| `SPEC-03-AC1` | `paint_ir_cpu_and_gpu_match_golden_tolerance` | 同一组含 RRect/边框/阴影/渐变/裁剪层/透明度/图片的 `PaintCommand` 在 CPU 与 GPU（可用环境）输出像素差在容差内；`gpu_window` 无 validation error |
| `SPEC-03-AC2` | `gpu_damage_copy_nonzero_origin_matches_full_frame` | 仅更新 `(120, 80, 64, 32)` 脏区时结果与全帧重绘字节一致（证伪原 `Origin3d::ZERO` Bug） |
| `SPEC-03-AC3` | `text_handles_grapheme_mono_italic_ellipsis_and_empty_caret` | ZWJ Emoji Backspace 一次删完整字素；等宽/粗斜宽度与字形不同于 Regular；超宽文本输出 `…`；空 `TextInput` 返回非空 `caret_rect` |
| `SPEC-03-AC4` | `dlp_registry_loads_external_dtcg_and_rejects_unknown` | 运行时加载外部 DTCG JSON 生效；请求 `"unknown-pack"` 返回 `Err` |
| `SPEC-03-AC5` | `third_party_style_delegate_replaces_controls_without_touching_state` | 第三方 `CustomStyle` 完整替换 `Switch`/`Slider`/`Button`/`FocusRing` 圆角、滑轨与焦点环像素，控件状态机与 AX 角色/状态零改动且测试全过 |
| `SPEC-03-AC6` | `brand_strategy_preserves_forced_colors_and_touch_floor` | 即使品牌覆盖低对比色与 `12×12` 小按钮，高对比模式仍强制描边与 `APCA Lc >= 75`，触控热区仍受 `EI-01` 保护 |
| `SPEC-03-AC7` | `checkbox_radio_switch_are_visually_distinct_and_interactive` | 三控件未选中/选中 PNG 两两像素不同；点击与 Space 均翻转 `checked` 与 AX 状态 |
| `SPEC-03-AC8` | `modal_dialog_traps_focus_and_restores_on_esc` | 打开弹窗时 Tab 仅在弹窗内循环，按 Esc 关闭并精确恢复打开前焦点 |
