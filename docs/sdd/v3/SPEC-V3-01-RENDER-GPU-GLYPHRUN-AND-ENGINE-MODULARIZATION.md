# SPEC-V3-01: 渲染管线 `GlyphRun`、跨端 GPU 直通与 `FrameEngine` 模块化

> **状态**：Draft · **日期**：2026-12-28  
> **代码基线**：`HEAD` `558a51a`（`origin/main` 同步）  
> **所属 Crate**：`forma-kernel`（L0，`no_std + alloc`，0 外依）· `forma-layout`（L1）· `forma-text`（L1）· `forma-render`（L1）· `forma-runtime`（L3）· 协作 `forma-platform`（L3）  
> **分层检查**：严格保持 `ADR-018` 11 核心 crate 单向 `L0 → L4` DAG；新外依（如 `vello_hybrid`）MUST 先登记 [DEPENDENCY-REGISTRY.md](../../design/DEPENDENCY-REGISTRY.md) 且仅限 L1/L3 可选 feature  
> **关联文档**：[TASK-CHARTER.md](./TASK-CHARTER.md) · [ADR-011](../../adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-020](../../adr/ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md)

---

## 1. 现状审计（Grounded Current-State Audit）

以下定位均核对自 `HEAD 558a51a`（已排除 Waves 11A–11E 完成的 `ImageBuffer` `Arc<[u8]>` + `content_id`、增量 `refresh_glyphs`、scoped `draw_damaged`、`PresentFrame::SceneDirect` 与 `PresentPlanner::decide`）：

| 子系统 | 精确文件与符号定位 | 当前真实缺口 |
| --- | --- | --- |
| 场景字形原语缺失 | `crates/forma-kernel/src/extension.rs:246` `SceneItem` | 尚无 `GlyphRun` 变体；文本仍逐字形输出矢量 `SceneItem::Path` |
| 录制期克隆字形路径 | `crates/forma-runtime/src/engine.rs:2404` `refresh_glyphs`、`:2972` `record_node_items` | 仍逐字形克隆 `Path` 并构造独立 `SceneItem::Path`，CPU/GPU 均无法走字形图集与实例化快路径 |
| 重复线程本地字体引擎 | `crates/forma-text/src/editing.rs:20-21` `thread_local! static EDIT_ENGINE` | 每个调用线程独立创建 `TextEngine` 并重复注册约 `2.33 MiB` 内嵌字体 |
| 彩色字体检测后丢弃 | `crates/forma-text/src/outline.rs:34,57,87` `is_color_font` | 已识别 `COLR`/`sbix`/`CBDT` 表，但轮廓提取返回空路径，彩色 Emoji 静默丢失 |
| GPU 表面仅限 Apple | `crates/forma-render/src/gpu_window.rs:23` `GpuSurfaceSource`、`:255` `attach`、`:273` `attach_apple`（单文件 `1,183` LOC） | 仅接受 Apple `CAMetalLayer`（`calayer_ptr: u64`），拒绝 Win32/Linux/Wayland/Web/Android/OHOS |
| GPU 管线缓存与模糊缺失 | `crates/forma-render/src/gpu.rs:366,1050` `SceneItem::BackdropBlur` | 无 `wgpu::PipelineCache`；`BackdropBlur` 仍为纯色半透明占位；无 `vello_hybrid` 评估/后端；无 120 Hz VSync 回调 |
| `engine.rs` 单体膨胀 | `crates/forma-runtime/src/engine.rs`（**`3,850` LOC**） | 单文件承载帧调度、树挂载、录制绘制、输入路由与浮层管理，超过可审阅上限 |
| 布局舍入忽略 DPR | `crates/forma-layout/src/world.rs:411` `round_layout(&mut world, pack(root))` | 未按设备缩放倍率（`1.25×/1.5×/2×/3×`）做物理像素对齐，高分屏易产生 1px 抖动与模糊发虚 |

---

## 2. 破坏性变更与删除清单（ADR-017: Code is a Liability）

| 删除 / 替换目标 | 所在位置 | 替代方案 | ADR-017 理由 |
| --- | --- | --- | --- |
| `thread_local! static EDIT_ENGINE` | `crates/forma-text/src/editing.rs:20-21` | `forma-text` 进程级 `OnceLock<Arc<SharedFontRegistry>>` | 消除每线程 `2.33 MiB` 重复字体注册与解析开销 |
| `GpuSurfaceSource { calayer_ptr: u64 }` 单平台结构 | `crates/forma-render/src/gpu_window.rs:23` | 跨端 `enum GpuSurfaceSource`（保留 `from_apple_calayer` 便捷构造） | 解锁 Win32/Wayland/X11/OHOS/Android/Web GPU 直通 |
| `gpu.rs:366` `BackdropBlur` 纯色占位分支 | `crates/forma-render/src/gpu.rs:366,1050` | Dual-Kawase 多级降采样/升采样模糊 Pass | 消除视觉失真，对齐桌面与 PC `2in1` 玻璃态需求 |
| 单体 `crates/forma-runtime/src/engine.rs`（`3,850` LOC） | `crates/forma-runtime/src/engine.rs` | `engine/{mod,frame,tree,paint,input,overlay}.rs` | 每子模块 `<= 900` LOC，公共 API 零破坏重导出 |
| 文本路径克隆录制（逐字形 `SceneItem::Path`） | `crates/forma-runtime/src/engine.rs:2972` | 默认发射 `SceneItem::GlyphRun`（仅纯装饰描边/特技保留 `Path`） | 打通 `glifo` 字形图集与 GPU `draw_glyphs`，大幅压缩脏帧分配 |

---

## 3. 核心架构与精确 API 契约

### 3.1 `SceneItem::GlyphRun`（`crates/forma-kernel/src/extension.rs`，`no_std + alloc`）

```rust
/// 单个已定位字形（绝对坐标或相对 `origin` 偏移，零生命周期借用）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionedGlyph {
    /// 字体内字形 ID。
    pub glyph_id: u32,
    /// X 坐标（设备像素）。
    pub x: f32,
    /// Y 基线坐标（设备像素）。
    pub y: f32,
}

/// 连续字形运行批次，支持单色字形图集与彩色 Emoji 标识。
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphRunData {
    /// 由 `forma-text` 共享注册表分配的单调非零字体 ID。
    pub font_id: u64,
    /// 字体索引（TTC 集合）。
    pub font_index: u32,
    /// 字号（设备像素）。
    pub font_size: f32,
    /// 非预乘 RGBA8 前景色（彩色字形时仅作透明度乘数）。
    pub rgba: [u8; 4],
    /// 是否包含彩色字形表（`COLR`/`sbix`/`CBDT`）。
    pub is_color: bool,
    /// 可变字体归一化轴坐标（可选；空切片不占堆）。
    pub variations: alloc::vec::Vec<(u32, f32)>,
    /// 已定位字形序列。
    pub glyphs: alloc::vec::Vec<PositionedGlyph>,
}
```

在 `SceneItem` 中新增变体：
`GlyphRun { run: GlyphRunData, bounds: Rect, clip: Option<Rect> }`。

### 3.2 跨端 `GpuSurfaceSource` 与 `PipelineCache`（`crates/forma-render/src/gpu_window.rs`）

```rust
/// 跨端原生 GPU 窗口表面句柄（仅在 `ffi.rs`/`gpu_window.rs` 边界内解包）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuSurfaceSource {
    /// macOS / iOS `CAMetalLayer` 指针。
    AppleMetalLayer { layer_ptr: u64 },
    /// Win32 `HWND` + `HINSTANCE`。
    Win32Hwnd { hwnd: u64, hinstance: u64 },
    /// Linux Wayland `wl_display` + `wl_surface`。
    WaylandSurface { display_ptr: u64, surface_ptr: u64 },
    /// Linux X11/XCB 连接与窗口 ID。
    X11Window { display_ptr: u64, window_id: u64 },
    /// HarmonyOS `OHNativeWindow` / `OH_ArkUI_SurfaceHolder` 导出指针。
    OhosNativeWindow { native_window_ptr: u64 },
    /// Android `ANativeWindow` 指针。
    AndroidNativeWindow { native_window_ptr: u64 },
    /// Web Canvas 元素句柄标识（仅 `wasm32` 消费）。
    WebCanvas { canvas_id_hash: u64 },
}
```

- `GpuWindowConfig` 新增 `pipeline_cache_path: Option<PathBuf>`（非 `wasm32`）与 `enable_vello_hybrid: bool`（由可选 feature `vello-hybrid` 控制）。
- `VsyncScheduler` trait 定义于 `forma-render/src/gpu_window.rs`（或 `forma-runtime/src/present.rs`）：`next_frame_deadline_ns(&self) -> u64`、`request_frame_callback(&mut self)`、`refresh_rate_hz(&self) -> f32`（支持 60/120 Hz ProMotion/DXGI/Wayland frame callback）。

### 3.3 Dual-Kawase 模糊管线（`crates/forma-render/src/gpu.rs`）

- 替换 `SceneItem::BackdropBlur { rect, corner_radius, blur_sigma, tint_rgba, clip }` 纯色分支。
- 依据 `blur_sigma` 映射降采样级数 `iterations = ((blur_sigma / 4.0).ceil() as u32).clamp(1, 5)`，执行 `iterations` 次 downsample + `iterations` 次 upsample 双线性偏移采样，再叠加 `tint_rgba` 与圆角 `clip`；纹理池按 `(width, height, level)` 复用，严禁每帧重建 `wgpu::Texture`。

### 3.4 `FrameEngine` 子模块布局（`crates/forma-runtime/src/engine/`）

| 文件 | 单一职责 | 行数预算 |
| --- | --- | ---: |
| `engine/mod.rs` | `FrameEngine` 结构体定义、`new`/`with_*`、公共重导出 | `<= 650` |
| `engine/frame.rs` | `run_frame` P0–P7 帧循环、写守卫、预算/遥测汇总 | `<= 800` |
| `engine/tree.rs` | `mount`/`unmount_subtree`/`TableCounts` 与节点属性读写 | `<= 850` |
| `engine/paint.rs` | `refresh_glyphs`、`record_node_items`（`GlyphRun`）、场景帧组装 | `<= 850` |
| `engine/input.rs` | 指针/键盘/IME/手势与响应者链派发 | `<= 750` |
| `engine/overlay.rs` | `overlay_stack`、`PortalSpec`、`DragSession` 与无障碍查询 | `<= 650` |

### 3.5 DPR 感知布局舍入（`crates/forma-layout/src/world.rs`）

新增公共方法：
```rust
/// 按物理缩放倍率 `scale_factor` 计算并舍入布局（严禁 `<= 0.0` 或非有限值，默认退回 `1.0`）。
pub fn compute_with_scale(
    &mut self,
    root: NodeId,
    available_w: f32,
    available_h: f32,
    scale_factor: f32,
) -> Result<(), FormaError>;
```
舍入规则：`physical = (logical * scale).round() / scale`，保证 `scale ∈ {1.0, 1.25, 1.5, 2.0, 3.0}` 下节点边界精确落在物理像素网格。

---

## 4. 规范性需求（Normative Requirements）

- **SPEC-V3-01-R1**：`forma-kernel` MUST 在 `extension.rs` 提供零外依 `no_std + alloc` 的 `SceneItem::GlyphRun`、`PositionedGlyph` 与 `GlyphRunData`；`forma-text` MUST 删除 `editing.rs` 的 `thread_local! EDIT_ENGINE` 并改用进程级共享字体注册表，且对 `is_color_font == true` 的 `COLR`/`sbix`/`CBDT` 字形 MUST 保留彩色渲染数据（位图 RGBA 或 `COLR` 层色序列）而不得静默丢弃。
- **SPEC-V3-01-R2**：`forma-render`（CPU 启用 `vello_cpu/text` `glifo` 与 GPU `vello::Scene::draw_glyphs`）MUST 直接消费 `SceneItem::GlyphRun`；`FrameEngine` 录制文本节点时 MUST 默认发射 `SceneItem::GlyphRun` 而不得逐字形克隆 `Path`；无字体注册回退时 MUST 输出可诊断错误或显式回退，不得 panic。
- **SPEC-V3-01-R3**：`GpuSurfaceSource` MUST 扩展为跨端枚举并覆盖 Apple/Win32/Wayland/X11/OHOS/Android/Web 7 类表面变体；`GpuWindowBackend` MUST 接入 `wgpu::PipelineCache` 持久化读写（缓存损坏 MUST 自动丢弃重建）与 `PresentPlanner::decide` 选路；若引入 `vello_hybrid`，MUST 先登记 `DEPENDENCY-REGISTRY.md` 并置于可选 feature `vello-hybrid` 后。
- **SPEC-V3-01-R4**：`forma-render::gpu` MUST 以 Dual-Kawase 多级模糊 Pass 替换 `gpu.rs:366` `BackdropBlur` 纯色占位；`forma-platform` 与 `forma-render` MUST 提供 120 Hz VSync 回调接口（macOS `CVDisplayLink`、Win32 DXGI、Linux Wayland `wl_surface::frame`），无硬件 VSync 时退回安全单调时钟。
- **SPEC-V3-01-R5**：`crates/forma-runtime/src/engine.rs` MUST 拆分为 `engine/{mod,frame,tree,paint,input,overlay}.rs` 六个内聚子模块，每个文件 `<= 900` LOC，外部公共签名与 `engine_tests.rs` 行为 MUST 100% 保持兼容。
- **SPEC-V3-01-R6**：`forma-layout` MUST 支持 DPR 感知物理像素舍入（`compute_with_scale`），在 `1.0×`、`1.25×`、`1.5×`、`2.0×`、`3.0×` 下确保物理坐标无小数漂移与零溢出；`scale_factor <= 0.0` 或 `NaN`/`Inf` MUST 安全归一化为 `1.0` 或返回 `FormaError`。

---

## 5. 可证伪验收标准（Falsifiable Acceptance Criteria）

- **SPEC-V3-01-AC1**：`cargo build -p forma-kernel --no-default-features` 退出码 `0`；`SceneItem::GlyphRun` 可在 `no_std + alloc` 构造且不引入任何新外依。
- **SPEC-V3-01-AC2**：跨 4 个新建线程调用 `forma_text::editing` API 时，共享字体注册表仅初始化 1 次（原子计数器断言 `== 1`），`rg "thread_local!" crates/forma-text/src/editing.rs` 无匹配。
- **SPEC-V3-01-AC3**：使用含 `COLR`/`sbix` 测试字形样本渲染后，输出像素缓冲至少含 `>= 2` 种非背景 RGB 色相（不再为空白或单色丢失）。
- **SPEC-V3-01-AC4**：在 `FrameEngine` 录制 200 字中文+英文文本后，`RecordedSceneFrame` 中 `SceneItem::GlyphRun` 数量 `>= 1` 且文本生成的 `SceneItem::Path` 数量 `== 0`。
- **SPEC-V3-01-AC5**：`cargo run -q -p forma-cli -- bench` 中 Workbench 脏帧 P50/中位耗时 `< 3.5 ms`（对比 `558a51a` 基线显著下降并写入 JSON 证据）。
- **SPEC-V3-01-AC6**：构造非 Apple `GpuSurfaceSource`（如 `Win32Hwnd`/`WaylandSurface`/`OhosNativeWindow`）在无真窗口句柄单测中返回明确 `FormaError`（非硬编码 `"only Apple"` 拒绝分支）；损坏 `PipelineCache` 文件被加载时自动清空重建且不 panic。
- **SPEC-V3-01-AC7**：GPU Dual-Kawase `BackdropBlur` 对黑白棋盘背景执行 `blur_sigma = 8.0` 后，模糊区相邻像素方差较原图下降 `>= 40%` 且均值介于黑白之间（证明非纯色占位）。
- **SPEC-V3-01-AC8**：`wc -l crates/forma-runtime/src/engine/*.rs` 显示全部 6 个子模块均 `<= 900` LOC，`cargo test -p forma-runtime` 全绿且 `crates/forma-runtime/src/engine.rs` 已删除。
- **SPEC-V3-01-AC9**：在 `scale_factor = 1.5` 与 `1.25` 下调用 `compute_with_scale`，全部节点 `x * scale`、`y * scale`、`width * scale`、`height * scale` 距最近整数误差 `< 1e-3`。

---

## 6. 安全、性能与平台边界约束

- **`unsafe` 边界**：`GpuSurfaceSource` 原生指针解包与 `CVDisplayLink`/DXGI/Wayland VSync FFI 仅允许位于 `gpu_window.rs` 与对应平台 `ffi.rs`，每处 `unsafe` 须附 `// SAFETY:` 证明；全仓保持 `unsafe_code = deny`。
- **`no_std` 与 `wasm32`**：`forma-kernel` 与 `forma-layout` 保持 `no_std + alloc`；`wgpu::PipelineCache` 文件持久化仅限 `#[cfg(not(target_arch = "wasm32"))]`。
- **依赖登记**：启用 `vello_cpu/text`、`vello_hybrid` 前须核对 `Cargo.lock` 与 `docs/design/DEPENDENCY-REGISTRY.md`，并通过 `forma-cli arch-lint`。
- **回退策略**：`vello_hybrid` 若在两次验证内与 `wgpu 29` 产生不兼容冲突，保持默认 `vello` + `vello_cpu` 管线并记录评估结论至 `ADR-020` 附录。
