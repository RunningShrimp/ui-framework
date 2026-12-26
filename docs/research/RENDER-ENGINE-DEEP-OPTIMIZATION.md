# FormaUI 渲染引擎深度性能剖析与演进路线图

> **阶段**：Stage 7A-2（源码审计 · Release 基准实测 · SOTA 对标 · 分阶段路线图）  
> **日期**：2026-12-27  
> **关联决策**：[ADR-020](../adr/ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md) · [ADR-011](../adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md) · [ADR-017](../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md)  
> **原始基线日志**：`/Users/rs/.gemini/antigravity/brain/b41b3d04-8369-45a1-ba74-3713eb28945e/scratch/render-prof/baseline.txt`

---

## 1. 测试环境与可复现 Release 基线

### 1.1 硬件与构建参数

| 维度 | 实测值 |
| --- | --- |
| CPU | `Apple M4`（10 核） |
| 内存 | `25,769,803,776` bytes（24 GiB 统一内存） |
| GPU | `Apple M4 / Metal`（`gpu_available = true`） |
| 工具链 | Rust `1.99.1`（`--release`，`CARGO_TARGET_DIR=/tmp/forma-perf-target`） |
| 渲染依赖版本 | `vello_cpu 0.5.0`、`vello 0.9.0`、`wgpu 29.0.4`、`png 0.17.16` |
| `forma-render` 当前特性 | `vello_cpu`: `["std", "u8_pipeline"]`（未开启 `multithreading` / `text`） |

### 1.2 复现命令

```bash
# 1) 仓库 CLI 虚拟列表基准（1000 项，5 轮）
CARGO_TARGET_DIR=/tmp/forma-perf-target \
  cargo run --release -p forma-cli -- bench --runs 5 --json

# 2) 独立剖析套件 render-prof（预热 5 帧，采样 20–40 帧）
CARGO_TARGET_DIR=/tmp/forma-perf-target \
  cargo run --release --manifest-path \
  /Users/rs/.gemini/antigravity/brain/b41b3d04-8369-45a1-ba74-3713eb28945e/scratch/render-prof/Cargo.toml
```

> 说明：Stage 7B-2 落地 Phase R1 后，必须复用**同一份** `render-prof` harness 做严格同口径 Before / After 对拍。

### 1.3 `forma bench --runs 5 --json` 实测结果

工作负载：`collection-view`，`items = 1000`，`window_rows = 17`，视口 `800×600`，后端 `vello_cpu_headless`，`frames_per_run = 24`。

| 轮次 | `ttff_ms` | `p50_ms` | `p95_ms` | `p99_ms` | `duration_ms` |
| --- | ---: | ---: | ---: | ---: | ---: |
| run 0（冷字体） | 218.824 | 0.422 | 0.573 | 0.574 | 229.686 |
| run 1 | 22.308 | 0.443 | 0.551 | 0.557 | 33.440 |
| run 2 | 21.422 | 0.428 | 0.498 | 0.503 | 32.157 |
| run 3 | 21.245 | 0.426 | 0.490 | 0.510 | 31.952 |
| run 4 | 21.137 | 0.436 | 0.498 | 0.512 | 31.969 |
| **Aggregate** | — | **0.431** | **0.510** | **0.573** | — |

产物大小：`artifact_bytes = 10,427,424` bytes（9.94 MiB）；macOS 下 `rss_bytes = null`。  
冷启动 `run 0` 比热轮次慢 `~197 ms`（与下方 D5 冷字体剖析互印）。

### 1.4 `render-prof` 实测基线表（全部为真实测量值）

| 场景 / 指标 | `n` | `p50` (ms) | `p95` (ms) | `min` (ms) | `max` (ms) | `mean` (ms) | 关键观察 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| **A1.** `CpuBackend::submit_frame` (`1120×700`, 424 项, 262 字形路径, `720×540` 图) | 25 | **1.596** | 1.732 | 1.490 | 1.929 | 1.612 | 含 `ImageSource` 重建与整帧栅格化 |
| **A2.** `CpuBackend::readback_rgba` (`1120×700`) | 25 | **0.675** | 0.776 | 0.657 | 0.969 | 0.692 | 占 `A1+A2` (2.271 ms) 的 **29.7%** |
| **A3.** `WorkbenchApp::render_frame`（稳态缓存帧） | 25 | **0.670** | 0.692 | 0.660 | 0.708 | 0.674 | **几乎 100% 耗在 `readback_rgba` 拷贝上** |
| **A4.** `WorkbenchApp::set_overlay+render`（脏帧切换 8dp 网格） | 20 | **10.589** | 10.895 | 10.115 | 10.965 | 10.540 | **超出 120Hz (8.33 ms) 预算 27%** |
| **B1.** `CpuBackend::submit_frame` (`1206×2622`, 3× Retina, 280 项, 8 阴影渐变卡片) | 20 | **6.902** | 7.404 | 6.749 | 7.519 | 6.984 | 单靠光栅已吃掉 120Hz 预算的 82.9% |
| **B2.** `CpuBackend::readback_rgba` (`1206×2622`) | 20 | **2.975** | 4.328 | 2.741 | 4.681 | 3.142 | `B1+B2 = 9.877 ms`，**超 120Hz 预算** |
| **C1.** `submit_frame_damaged` (`120×40` 角落，无图片) | 25 | **0.040** | 0.091 | 0.036 | 0.118 | 0.052 | 局部重绘对纯矢量区域收益显著（40×） |
| **C2.** `submit_frame_damaged` (`120×40` 覆盖 `720×540` 图) | 25 | **0.278** | 0.347 | 0.261 | 0.401 | 0.287 | 比 C1 慢 **7.0×**，87.8% 是 D3 图片重建 |
| **D1.** `image.rgba.clone()` (`720×540`, 1.55 MB) | 40 | **0.084** | 0.089 | 0.078 | 0.091 | 0.084 | 全链路 4 次拷贝 ≈ 0.336 ms 纯内存搬运 |
| **D2.** `RenderContext::new(1120,700)+Resources+drop` | 40 | **0.002** | 0.003 | 0.002 | 0.003 | 0.002 | 空壳构造/析构极轻，真正损失是缓存失热 |
| **D3.** `ImageSource::from_peniko_image_data` (`720×540`) | 40 | **0.244** | 0.263 | 0.223 | 0.286 | 0.246 | 占 A1 的 **15.3%**、占 C2 的 **87.8%** |
| **D4.** `TextEngine::outline`（18 标签，热缓存） | 25 | **0.121** | 0.135 | 0.118 | 0.156 | 0.123 | 每轮重解 `ttf_parser::Face` 并展开贝塞尔 |
| **D5.** `TextEngine::outline`（18 标签，冷字体） | 10 | **30.617** | 39.646 | 25.729 | 39.646 | 31.901 | 与 `forma bench` 首帧毛刺同源 |
| **E1.** CPU `BackdropBlur` (`400×200`, `sigma=12`) | 20 | **8.756** | 9.056 | 8.627 | 9.182 | 8.811 | **单个模糊节点超 120Hz 预算，占 60Hz 52.5%** |
| **E2.** `GpuBackend::submit_frame` (`1120×700`, 含同步回读) | 20 | **2.240** | 3.535 | 2.074 | 4.090 | 2.446 | 同步 `PollType::Wait` + 重复建 Scene 反超 CPU 40% |
| **E3.** `GpuBackend::readback_rgba`（克隆 `latest` 3.14 MB） | 40 | **0.174** | 0.183 | 0.168 | 0.193 | 0.174 | 每次读取整帧深拷贝 `Vec<u8>` |

> **关键认知修正**：在 Apple M4 上，`D2`（空 `RenderContext::new` + `Resources::new` + `drop`）仅 `0.002 ms`，并非自身构造开销大；持久化它们的真正价值是**保留内部矢量/tile 缓冲容量**以及**跨帧复用 `Resources::image_registry` 与（开启 `text` 后）4096×4096 `glyph_resources` 图集缓存**。

---

## 2. 源码级 7 大核心瓶颈（含实测占比与额外发现）

### 瓶颈 1：每帧丢弃 `RenderContext` 与 `Resources`，导致内部容量与资源缓存全失
- **位置**：`crates/forma-render/src/lib.rs:36-41`（`CpuBackend` 字段仅有 `width`/`height`/`pixmap`/`frames`）、`crates/forma-render/src/lib.rs:307-309`（`draw()` 每帧调用 `RenderContext::new(self.width, self.height)` 与 `Resources::new()`）。
- **根因**：`vello_cpu 0.5.0` 已提供 `RenderContext::reset()`（`vello_cpu-0.5.0/src/render.rs:776`）和持久 `Resources`（`vello_cpu-0.5.0/src/render.rs:46`，内含 `image_registry` 与 `feature="text"` 时的 `glyph_prep_cache`/`glyph_resources`）。每帧新建直接导致内部 scratch 缓冲反复扩容/释放，且后续无法挂载任何跨帧图片或字形图集缓存。
- **实测影响**：空壳 `D2 = 0.002 ms`，但在真实多帧绘制下因丢失 `image_registry` 直接放大瓶颈 3（`D3 = 0.244 ms`/图）。

### 瓶颈 2：`draw_damaged` 按脏矩形重建 `Pixmap` / `RenderContext` / `Resources`，且遇层/模糊全帧回退
- **位置**：`crates/forma-render/src/lib.rs:377-436`；第 `381-389` 行只要帧内任意处出现 `PushLayer`/`PopLayer`/`BackdropBlur` 即退化为整帧 `self.draw(frame)`；第 `406-408` 行每个脏区新建 `Pixmap::new(rw, rh)` 与 `RenderContext::new(rw, rh)`；第 `421` 行新建 `Resources::new()`。
- **根因**：缺乏可复用的局部 scratch `Pixmap` + `RenderContext` + 持久 `Resources`，且缺少按包围盒局部裁剪的合成层判定。
- **实测影响**：C2（`120×40` 覆盖图片）实测 **`0.278 ms`**（是 C1 `0.040 ms` 的 **7×**），其中 `87.8%` 来自脏区内对整张 `720×540` 图片重建 `ImageSource`；而 `forma-workbench` 一旦带 `PushLayer` 或毛玻璃弹窗，局部重绘收益瞬间归零。

### 瓶颈 3：`SceneItem::Image` 全链路 4 次 1.55 MB 深拷贝 + 透明通道全量扫描
- **位置**：
  1. `crates/forma-kernel/src/extension.rs:179-186`：`ImageBuffer { rgba: Vec<u8> }` 为独占堆缓冲，无法零拷贝共享；
  2. `examples/forma-workbench/src/ui.rs:1781`：`preview_px.rgba.clone()`（拷贝 #1）；
  3. `crates/forma-runtime/src/engine.rs:276`：`translate_scene_item` 内 `image.clone()`（拷贝 #2）；
  4. `crates/forma-render/src/lib.rs:235`：`Arc::new(image.rgba.clone())`（拷贝 #3）；
  5. 上游 `vello_common-0.5.0/src/paint.rs:165`：`ImageSource::from_peniko_image_data` 无条件执行 `image.data.data().to_vec()`（拷贝 #4）并扫描整图计算透明度提示；
  6. GPU 路径同样存在每帧拷贝：`crates/forma-render/src/gpu.rs:416`（`Arc::new(image.rgba.clone())` + 重建 `ImageBrush`）。
- **实测影响**：`720×540` 单图每帧仅 `D1` 就需 `0.084 ms`（4 次 ≈ `0.336 ms`），`D3` 实测 **`0.244 ms`**（占 A1 的 **15.3%**、占 C2 的 **87.8%**）。

### 瓶颈 4：文本烘焙为逐字形 `Vec<PathCommand>` 贝塞尔轮廓，而非原生 `GlyphRun` + 图集
- **位置**：
  - `crates/forma-render/Cargo.toml:10`：未启用 `vello_cpu` 的 `text` 特性（`dep:glifo`，内置 4096×4096 `GlyphAtlasResources`）；
  - `crates/forma-text/src/engine.rs:550-685`：`outline_spec_meta` 在第 `592` 行每次调用重新执行 `ttf_parser::Face::parse(...)`，第 `654`/`670` 行展开为 `Path`；
  - `crates/forma-text/src/outline.rs:206-254`：`glyph_path_with_synthesis` 对合成粗体将整条字形轮廓**复制第二遍**；
  - `crates/forma-runtime/src/engine.rs:1856-1883`：`refresh_glyphs` 全量清空并重建 `self.editor.glyphs`；
  - `crates/forma-runtime/src/engine.rs:2409-2414`：`record_scene` 每帧对每个字形执行 `path: path.clone()`。
- **实测影响**：262 条独立矢量路径放大场景编码、tile 分桶、抗锯齿边光栅与内存分配；热缓存重提取 `D4 = 0.121 ms`（18 短标签），冷字体首帧 `D5 = 30.617 ms`；在长列表或中文字幕密集页（数千字形）将按字形数线性恶化。`vello_cpu::RenderContext::glyph_run`（`vello_cpu-0.5.0/src/render.rs:525`）与 `vello::Scene::draw_glyphs`（`vello-0.9.0/src/scene.rs:455`）上游已就绪，尚未接入。

### 瓶颈 5：`vello_cpu 0.5.0` 未开启可选多线程稀疏条带（`multithreading`）与管线调优评估
- **位置**：`crates/forma-render/Cargo.toml:10`：`features = ["std", "u8_pipeline"]`。
- **事实核查**：
  - `u8_pipeline` **已启用**（整数 SIMD 管线，依赖 `fearless_simd 1.3.0`，优于高带宽 `f32_pipeline`），值得保持；
  - `multithreading` **未启用**（`vello_cpu-0.5.0/Cargo.toml` 定义其依赖 `rayon`/`thread_local`/`ordered-channel`/`crossbeam-channel` 与 `vello_common/multithreading`）。
- **权衡**：按 [ADR-017](../adr/ADR-017-CODE-IS-A-LIABILITY.md) 与内核零膨胀原则，`multithreading` 不应默认开启，应作为可选 `parallel` Cargo feature 提供，在高分辨率帧（如 B1 `1206×2622`, `6.902 ms`）或多核无头 CI 上按需激活，并须实测验证线程调度阈值（小视口或轻量帧单线程往往更快）。

### 瓶颈 6：`GpuBackend` / `GpuWindowBackend` 缺少持久 `Scene`、子树片段缓存、`PipelineCache` 与直呈路径
- **位置**：
  - `crates/forma-render/src/gpu.rs:171-180, 531`：`GpuBackend` 无持久 `vello::Scene`（每帧 `vello::Scene::new()`，未用 `scene.reset()` / `scene.append()`）；
  - `crates/forma-render/src/gpu.rs:640-645`：`readback_rgba` 每次深拷贝 `self.latest`（`E3 = 0.174 ms` / 3.14 MB）；
  - `crates/forma-render/src/common.rs:453-471`：`init_vello_renderer` 传默认 `RendererOptions`，`pipeline_cache` 恒为 `None`（冷启动着色器编译无落盘缓存）；
  - `crates/forma-render/src/common.rs:518-580`：`readback_texture` 每帧新建 `CommandEncoder`、`mpsc::channel()`，并以 `PollType::Wait` 同步阻塞等待 GPU；
  - `crates/forma-render/src/gpu_window.rs:489, 539-599`：`present_frame` 每帧 `vello::Scene::new()` → 离屏 `render_to_texture` → 两次仅写时间戳的空 `LoadOp::Load` RenderPass + `copy_texture_to_texture` → `present()`；
  - `crates/forma-render/src/gpu_window.rs:703, 705, 756-764`：`present_frame_damaged` 每脏帧新建临时 GPU 纹理 `create_offscreen(bw, bh)`，再做 temp → offscreen → surface 两次全纹理拷贝。
- **实测影响**：`E2 = 2.240 ms`（p95 `3.535 ms`）反而比 CPU `A1 = 1.596 ms` **慢 40%**；`E3 = 0.174 ms` 纯浪费在无意义整帧拷贝上。

### 瓶颈 7：`BackdropBlur` 朴素 O(w×h×r) 全分辨率盒式模糊 + `readback_rgba` 逐像素反预乘拷贝
- **位置**：
  - `crates/forma-render/src/lib.rs:442-535`：`apply_backdrop_blur` 对完整分辨率+`3×radius` 扩边区域分配缓冲并跑 3 遍模糊，无降采样（更无 GPU Dual-Kawase）；
  - `crates/forma-render/src/lib.rs:537-596`：`box_blur_h` / `box_blur_v` 内层使用朴素 `for ix in x_start..=x_end` / `for iy in y_start..=y_end` 求和——**未实现 O(w×h) 滑动窗口前缀和**！对于 `400×200`、`sigma=12`（`radius=12`, `pad=36`, 实际 `472×272 = 128,384 px`），3 遍 × 2 方向 × 25 抽头 ≈ **1,930 万次像素读取**；
  - `crates/forma-render/src/lib.rs:681-718`：`readback_rgba` 对每个像素逐个 `extend_from_slice(&[r, g, b, px.a])`，即使 `a == 255` 也逐字节分发，未按行批量快路径拷贝；
  - `crates/forma-render/src/lib.rs:728-737`：`sample_luminance_stats` 先把**整张画布**反预乘为新 `Vec<u8>`，再只读取目标 `region`！
- **实测影响**：`E1 = 8.756 ms`（p95 `9.056 ms`），**单个模糊节点即击穿 120Hz (8.33 ms) 帧预算**；`A2 = 0.675 ms`、`B2 = 2.975 ms`（且稳态缓存帧 `A3 = 0.670 ms` 全耗在 `readback_rgba`）。

### 额外发现：`WorkbenchApp` 脏帧开销远大于光栅自身
- **实测**：`A4 = 10.589 ms` vs `A1 + A2 = 2.271 ms`，多出的 **`~8.32 ms`**（78.6%）发生在壳层/预览重挂载、布局、文本轮廓重算与 4 次 1.55 MB 图片拷贝中。渲染引擎优化必须与 `forma-workbench` / `forma-runtime` 的零拷贝图像与增量场景提交协同推进。

---

## 3. 行业 SOTA 渲染引擎对标矩阵

| 引擎 | 核心管线模型 | 圆角 / 阴影 / 模糊 | 文本策略 | 缓存与着色器 | 典型帧率 / 适用边界 |
| --- | --- | --- | --- | --- | --- |
| **Zed GPUI** | 实例化 SDF 图元（Metal/DirectX/Blade） | 解析 SDF 圆角矩形 + 解析高斯盒阴影（单 Quad），GPU 模糊 | 平台原生光栅 + 次像素字形图集（Sprite Atlas） | 持久图集 + 极少状态切换，无场景图重编码 | 120Hz 桌面/编辑器极速；任意复杂矢量 SVG 表达弱于 Vello |
| **Flutter Impeller** | EntityPass 显式渲染图 + TBDR Subpass | 解析/预过滤圆角与阴影，多级降采样高斯模糊 | 预光栅字形图集（TypoGraphyContext） | **AOT 预编译着色器**（彻底消除首帧 shader jank） | 60–120Hz 移动端极稳；管线重、维护成本高 |
| **Vello GPU (`vello 0.9`)** | 全 Compute Shader 矢量前缀和/粗细光栅 | 通用矢量路径 + 模糊圆角矩形 | `draw_glyphs`（当前走路径/缓存，复杂 COLR 友好） | Compute 管线支持 `wgpu::PipelineCache`，`Scene::append` 复用 | 矢量与大缩放强；小 UI / 无批处理 / 同步回读时固定开销高 |
| **Vello Hybrid** | CPU 稀疏条带编码 + 轻量 GPU 片元着色 | 与 Vello 同构场景语义，避开重型 Compute 要求 | `glifo` 字形管线 + 纹理图集 | CPU 并行条带 + 轻量片段着色器，兼顾 WebGL2/老移动 GPU | 跨端一致性与性能甜点（移动端 TBDR 友好） |
| **Vello CPU (`vello_cpu 0.5`)** | 纯 CPU 稀疏条带 + `fearless_simd` `u8_pipeline` + 可选 Rayon | 确定性软件光栅（`fill_blurred_rounded_rect`） | 可选 `text` (`dep:glifo`) 4096² 图集缓存 | 持久 `Resources` 复用 `image_registry` 与字形图集 | CI 确定性截图与无 GPU 回退黄金标准；全屏高分帧受单核带宽限制 |
| **Skia Graphite** | 现代 Vulkan/Metal/Dawn RenderGraph + Atlas | 解析/RRect 快速路径 + 降采样 Blur/Shadow | 多层级 SDF/Bitmap 字形图集与子像素缓存 | 管线缓存 + 纹理图集自动回收 | 工业级全能标杆，但 C++ 体积与 FFI 成本违背 FormaUI 约束 |
| **Slint** | 多后端（FemtoVG / Skia / Software 局部脏区） | 简单图元直绘，软件后端行级脏区跳过未变项 | 预烘焙位图字体/字形图集 | 轻量保留式脏树，极小静态内存占用 | 嵌入式/低端 CPU 极省；复杂玻璃材质与任意动效较弱 |

**FormaUI 定位结论**：坚持**双轨同构**——**确定性 `CpuBackend`（`vello_cpu`）**作为 CI 截图与降级兜底 SSOT（字节级确定性不可妥协）；**高性能 GPU 路径**演进为「Instanced SDF UI 快路径（借鉴 GPUI）+ Vello Hybrid / Vello GPU 矢量回退 + `PipelineCache`（借鉴 Impeller）」。

---

## 4. 四阶段量化优化路线图（Phase R1 → R4）

> **声明**：下表中所有“预期收益 / 目标耗时”均为基于实测基线与源码开销占比的**工程估算（Estimates）**，非已实现测量值；每阶段须通过 `render-prof` 实测验收。

```mermaid
flowchart LR
    R1["Phase R1 (Wave 7B-2, 零风险)\n持久 RenderContext/Resources\nImageSource LRU + Scene 复用\n可选 parallel feature + 滑动窗 Blur"]
    R2["Phase R2 (结构性零拷贝)\nArc<[u8]> 图像零拷贝\nGlyphRun + 字形图集\n保留式 Scene::append 子树缓存"]
    R3["Phase R3 (混合快路径)\nInstanced SDF UI Shader\n(RRect/Shadow/Atlas)\nVello Hybrid 矢量回退 + PipelineCache"]
    R4["Phase R4 (高刷与端到端呈现)\n120Hz VSync 帧节拍\n硬件局部呈现 (Metal/VK)\nGPU Dual-Kawase 降采样模糊"]
    R1 --> R2 --> R3 --> R4
```

### Phase R1：零风险状态复用与低垂果实（随 Wave 7B-2 实施）
- **目标文件**：
  - `crates/forma-render/src/lib.rs`（`CpuBackend` 持久化 `ctx: RenderContext`、`resources: Resources`、可复用 damage scratch `pixmap`/`ctx`、`ImageSource` 有界 LRU 缓存；`box_blur_h`/`box_blur_v` 改 O(w×h) 滑动窗口前缀和；`readback_rgba` 与 `sample_luminance_stats` 仅处理目标区域 + 全不透明行快速拷贝）
  - `crates/forma-render/src/gpu.rs`（`GpuBackend` 持久化 `scene: vello::Scene` 并调用 `scene.reset()`；GPU 图片缓存；避免 `readback_rgba` 多余整帧拷贝接口设计或保留向后兼容）
  - `crates/forma-render/src/gpu_window.rs`（持久化 `vello::Scene` 与 `present_frame_damaged` 复用临时纹理而非每帧 `create_offscreen`）
  - `crates/forma-render/Cargo.toml`（新增**可选** `parallel = ["vello_cpu/multithreading"]`，**默认不开启**，遵循零默认依赖膨胀）
- **预期收益（估算）**：
  - `A1` (`1.596 ms`) → `~1.15–1.30 ms`（省去 `D3` `0.244 ms` + 缓冲重分配）
  - `C2` (`0.278 ms`) → `~0.04–0.07 ms`（**~4–6×** 提升，命中 `ImageSource` 缓存）
  - `E1` (`8.756 ms`) → `~0.8–1.5 ms`（**~6–10×** 提升，O(w×h) 滑动窗替代 25-tap 朴素求和，**仍保字节/算法一致**）
  - `A2` (`0.675 ms`) → `~0.25–0.45 ms`（不透明行快路径）
  - 开启 `--features parallel` 后，`B1` (`6.902 ms`) 估算可降至 `~2.5–4.0 ms`（待实测多线程临界尺寸）。
- **内存 / 功耗**：常驻 `RenderContext` + 有界 LRU（如上限 32 张 / 64 MiB）会略增常驻 RSS（桌面可忽略，需设硬上限防泄漏）；大幅降低每帧堆分配抖动与 CPU 功耗。
- **确定性**：**100% 保留 CPU 逐字节确定性**（单线程默认路径；`parallel` 模式下 `vello_cpu` 使用 `ordered-channel` 保序，上线前须对拍字节哈希）。
- **退出标准**：`render-prof` 同口径复跑，C2/E1 明显下降，`cargo test --workspace` 全绿，新增 LRU 容量淘汰单测与 `damaged_repaint_matches_full_repaint_bytes` 字节级对拍全绿。

### Phase R2：零拷贝图像载荷、原生字形图集与保留式子树缓存
- **目标文件**：
  - `crates/forma-kernel/src/extension.rs`（`ImageBuffer::rgba` 由 `Vec<u8>` 演进为 `Arc<[u8]>` 或独立零拷贝引用计数缓冲，含内容 ID 便于 O(1) 缓存键查表）
  - `crates/forma-text/src/engine.rs`、`crates/forma-text/src/outline.rs`（输出轻量 `PositionedGlyphRun` 而非 `Vec<PathCommand>`；缓存 `ttf_parser::Face` 元数据避免重复解析）
  - `crates/forma-runtime/src/engine.rs`（`refresh_glyphs` / `record_scene` 消费 `GlyphRun` 与零拷贝图像；引入脏标记驱动的子树 `RecordedSceneFrame` 切片缓存）
  - `crates/forma-render/Cargo.toml`、`src/lib.rs`、`src/gpu.rs`（启用 `vello_cpu/text` `dep:glifo` 接通 `glyph_run`；GPU 接通 `vello::Scene::draw_glyphs` 与 `scene.append(&subtree, transform)`）
- **预期收益（估算）**：
  - 彻底消除图像 4 次拷贝中的前 3 次（节省 `~0.25 ms`/图，且 `A4` 脏帧大幅减轻）
  - 文本场景编码内存与耗时降低 `3–8×`（长列表/中文密集页显著）
  - 静态复杂子树配合 `Scene::append` 跳过重复编码（估算 `E2` 场景构建降 `2–4×`）。
- **内存 / 功耗**：`ImageBuffer` `Arc` 共享可显著降低峰值 RSS；`glifo` 默认 4096² 字形图集需按需惰性分配（冷启动仅在首次画字时分配）。
- **确定性**：CPU 仍需锁定字形光栅算法与子像素量化模式，更新黄金截图基线前需逐帧目视核验。
- **退出标准**：`forma-kernel` 保持 `no_std` + 零外依（`alloc::sync::Arc` 可用）；`render-prof` 验证 `D1` 降至 O(1) 引用计数（`< 0.001 ms`）。

### Phase R3：Instanced SDF 混合快路径与 AOT `PipelineCache`
- **目标文件**：
  - `crates/forma-render/src/gpu.rs`、`crates/forma-render/src/gpu_window.rs`、`crates/forma-render/src/common.rs`
  - 架构：`common.rs::init_vello_renderer` 接入 `wgpu::PipelineCache`（落盘持久化消除冷启动着色器编译抖动）；在 GPU 后端前置轻量 Instanced SDF UI Pass 处理 90%+ 高频原语（`Rect` / `RoundedRect` / `BoxShadow` / 字形图集精灵），仅将任意 `Path` / 复杂渐变 / `PushLayer` 回退至 Vello Hybrid / Vello GPU；评估直绘 Swapchain 或去除 `present_frame` 中的冗余拷贝与同步 `RenderPass`。
- **预期收益（估算）**：
  - `1206×2622` 移动端重帧 GPU 绘制时间目标 `< 2.0 ms`（稳进 120Hz 8.33 ms 预算）
  - 消除 `gpu_window.rs` 额外 `copy_texture_to_texture`（省 1 次全屏 4K/3× 显存带宽往返）
  - 二次冷启动首帧管线编译卡顿趋近 `0 ms`。
- **内存 / 功耗**：TBDR 移动 GPU 带宽与功耗显著下降（SDF 单 Quad 替代多级 Compute 分桶）。
- **确定性**：GPU 路径依 ADR-011 不承诺跨硬件逐字节确定性；CPU `vello_cpu` 保持不变，语义/视觉容差通过行为级对拍守护。
- **退出标准**：macOS Metal 真窗与 Android/HarmonyOS 实机验证 120Hz 稳态零掉帧（无 `PipelineCache` 未命中抖动）。

### Phase R4：120Hz VSync 帧节拍、硬件局部呈现与 GPU Dual-Kawase 模糊
- **目标文件**：
  - `crates/forma-render/src/gpu_window.rs` + `crates/forma-platform/src/<os>/`
  - 能力：macOS `CAMetalLayer` / Android `VK_KHR_incremental_present` 硬件局部呈现与 120Hz ProMotion / DisplayLink 帧节拍；GPU 4-level 降采样 Dual-Kawase `BackdropBlur`；异步双缓冲时间戳/回读管线（消除 `PollType::Wait` 阻塞）。
- **预期收益（估算）**：
  - `E1` Equivalent `BackdropBlur`（GPU Dual-Kawase）：从 CPU `8.756 ms` 降至 `< 0.3–0.5 ms` GPU 时间（**>15×**）
  - 局部动画（光标闪烁/悬停高亮）显存带宽与能耗降至整帧呈现的 `< 5–10%`。
- **内存 / 功耗**：降采样模糊仅需 1/4 + 1/16 + 1/64 分辨率 mip 临时纹理，显存成本极低；120Hz 动态降频（无脏区不 submit）。
- **退出标准**：真机 120Hz 滑动与毛玻璃叠层帧时间 P99 `< 8.33 ms`，无阻塞式 `device.poll(Wait)` 出现在呈现热路径。

---

## 5. 不做的事（防过度工程约束）

1. **不自研替代 `vello_cpu` 的通用矢量光栅器**（维护成本违反 ADR-017）。
2. **不默认开启 `multithreading` / `rayon`**（避免污染小工具/WASM 包体与确定性排查复杂度）。
3. **不在 CPU 路径牺牲逐字节确定性**（ADR-003 铁律，所有 CPU 优化必须通过 `damaged == full` 与回归哈希校验）。
4. **不在未引入 `PipelineCache` 与去除同步回读前盲目切默认后端为 GPU**（当前 `E2 = 2.240 ms` 反比 `A1 = 1.596 ms` 慢）。

---

## 6. Phase R1 实证结果（Before vs After）

> **阶段**：Stage 7B-2（`forma-render` Phase R1 零风险热路径优化落地与同口径 Release 复测）  
> **测试环境**：`Apple M4`（10 核）/ 24 GiB / `Apple M4 / Metal` / Rust `1.99.1` `--release`（`CARGO_TARGET_DIR=/tmp/forma-perf-target`）  
> **原始日志**：[baseline.txt](file:///Users/rs/.gemini/antigravity/brain/b41b3d04-8369-45a1-ba74-3713eb28945e/scratch/render-prof/baseline.txt) vs [after_r1.txt](file:///Users/rs/.gemini/antigravity/brain/b41b3d04-8369-45a1-ba74-3713eb28945e/scratch/render-prof/after_r1.txt)

### 6.1 本轮已落地改动（仅触及 `crates/forma-render`）

1. **持久 `RenderContext` / `Resources` / damage scratch**（`lib.rs`）：以 `Mutex<CpuScratch>` 封装满足 `RenderBackend: Send + Sync`，热路径走 `&mut self` → `Mutex::get_mut()`（零锁开销）；`draw()` 调 `ctx.reset()`、`draw_damaged()` 复用 `damage_ctx` / `damage_pixmap` + `reset_with`。
2. **`ImageSource` 有界 LRU 缓存**（`lib.rs`）：上限 `IMAGE_CACHE_CAP = 16`，键为 `(width, height, hash_rgba_bytes)`（4 路并行全字节 64 位哈希，任意单像素变更即失效，命中仅 `Arc::clone` 免整图克隆与预乘）。
3. **O(w×h) 滑动窗口 `box_blur_h` / `box_blur_v`**（`lib.rs`）：行主序滑动窗口前缀和 + 精确倒数乘法（`win <= 1024`），单测验证与原朴素求和 **0-byte diff**。
4. **`readback_rgba` 整帧快路径 & `sample_luminance_stats` 区域直读**（`lib.rs`）：整帧走 `data_as_u8_slice().to_vec()` + 原地反预乘（`a == 255` / `a == 0` 免除法）；亮度采样直接传入 `data_as_u8_slice()`，消除整帧分配与双重反预乘。
5. **GPU 持久 `vello::Scene` 与脏区纹理复用**（`gpu.rs`、`gpu_window.rs`）：双后端持久化 `scene: vello::Scene` 并调 `scene.reset()`；`GpuWindowBackend` 新增 `damage_offscreen` 在同尺寸脏区帧间复用临时 GPU 纹理。
6. **可选 `parallel` Cargo feature**（`Cargo.toml`、`lib.rs`）：`parallel = ["vello_cpu/multithreading"]`（**默认关闭**）；新增 `CpuBackend::new_with_threads(width, height, num_threads)`，`CpuBackend::new` 恒走 `num_threads = 0` 单线程确定性光栅。

### 6.2 `render-prof` 严格同口径对拍（默认单线程 `CpuBackend` + Metal `GpuBackend`）

| 场景 / 指标 | Before `p50` (ms) | After R1 `p50` (ms) | After R1 `p95` (ms) | 变化 / 加速比 | 客观说明 |
| --- | ---: | ---: | ---: | ---: | --- |
| **A1.** `CpuBackend::submit_frame` (`1120×700`) | 1.596 | **1.259** | 1.403 | **1.27×**（-21.1%） | 省去 `ImageSource` 重建与缓冲失热，仅剩 ~0.075 ms 全字节哈希 |
| **A2.** `CpuBackend::readback_rgba` (`1120×700`) | 0.675 | **0.495** | 0.549 | **1.36×**（-26.7%） | 整帧 `memcpy` + 原地反预乘快路径生效 |
| **A1 + A2** 合计 | 2.271 | **1.753** | — | **1.30×**（-22.8%） | 单帧稳进 120Hz 预算 21% |
| **A3.** `WorkbenchApp::render_frame`（稳态缓存） | 0.670 | **0.501** | 0.518 | **1.34×**（-25.2%） | 几乎全部来自 A2 `readback_rgba` 提速 |
| **A4.** `WorkbenchApp::set_overlay+render`（脏帧） | 10.589 | **10.020** | 11.560 | **1.06×**（-5.4%） | 符合预期：~8.3 ms 仍在壳层重挂载/文本/图像拷贝（留待 R2） |
| **B1.** `CpuBackend::submit_frame` (`1206×2622`) | 6.902 | **6.233** | 6.521 | **1.11×**（-9.7%） | 3× 高分帧单核仍受光栅带宽支配（见 6.4 并行数据） |
| **B2.** `CpuBackend::readback_rgba` (`1206×2622`) | 2.975 | **2.008** | 2.156 | **1.48×**（-32.5%） | 大图 `memcpy` 快路径收益放大 |
| **B1 + B2** 合计 | 9.877 | **8.241** | — | **1.20×**（-16.6%） | **首次压进 120Hz（8.33 ms）预算** |
| **C1.** `submit_frame_damaged` (`120×40` 角落) | 0.040 | **0.028** | 0.028 | **1.43×**（-30.0%） | 复用 `damage_ctx` / `damage_pixmap` 后抖动归零（min=max=0.028） |
| **C2.** `submit_frame_damaged` (`120×40` 覆图) | 0.278 | **0.103** | 0.106 | **2.70×**（-62.9%） | 命中 LRU 缓存；与 C1 差值 ~0.075 ms 即全字节哈希 1.55 MB |
| **D1.** `image.rgba.clone()` (`720×540`) | 0.084 | **0.069** | 0.080 | 1.22×（噪声参考） | 微基准未改动代码，反映系统调度小幅波动 |
| **D2.** `RenderContext::new+Resources+drop` | 0.002 | **0.002** | 0.002 | 1.00×（中性） | 空壳基准，未改动 |
| **D3.** `ImageSource::from_peniko_image_data` | 0.244 | **0.192** | 0.220 | 1.27×（噪声参考） | 上游函数未改动，冷重建开销仍存在（缓存命中时完全跳过） |
| **D4.** `TextEngine::outline`（热缓存） | 0.121 | **0.110** | 0.117 | 1.10×（噪声参考） | 未改动 `forma-text`（留待 R2） |
| **D5.** `TextEngine::outline`（冷字体） | 30.617 | **20.550** | 22.377 | 1.49×（噪声参考） | 未改动 `forma-text`，冷启动仍约 20–30 ms |
| **E1.** CPU `BackdropBlur` (`400×200`, `sigma=12`) | 8.756 | **1.498** | 1.536 | **5.85×**（-82.9%） | **从击穿 120Hz 预算变为占 120Hz 仅 18%（0-byte diff）** |
| **E2.** `GpuBackend::submit_frame` (`1120×700`, w/rb) | 2.240 | **2.008** | 3.484 | **1.12×**（-10.4%） | 复用持久 `Scene`；同步 `PollType::Wait` 仍占大头（p95 3.48 ms） |
| **E3.** `GpuBackend::readback_rgba`（克隆 `latest`） | 0.174 | **0.166** | 0.182 | 1.05×（基本中性） | 接口仍返回拥有缓冲（待 R2/R3 优化） |

### 6.3 `forma bench --runs 5 --json` 对拍

工作负载：`collection-view`（1000 项，17 可见行，`800×600`，`vello_cpu_headless`）。

| 指标 | Before R1 | After R1 | 变化 |
| --- | ---: | ---: | ---: |
| Aggregate `p50_ms` | 0.431 | **0.382** | **-11.3%** |
| Aggregate `p95_ms` | 0.510 | **0.453** | **-11.1%** |
| Aggregate `p99_ms` | 0.573 | **0.474** | **-17.3%** |
| `run 0` `ttff_ms`（冷字体） | 218.824 | 115.653 | 受系统字体缓存状态影响 |
| `run 1–4` `ttff_ms`（热轮次） | 21.137–22.308 | 21.183–21.990 | 基本中性 |
| `artifact_bytes` | 10,427,424 | 10,447,312 | +19.4 KiB（+0.19%） |

### 6.4 可选 `--features parallel` 扩展实测（`Apple M4`, release）

使用独立 scratch harness 实测 `CpuBackend::new_with_threads`（`threads = 0 / 2 / 4 / 8`）：

| 场景 | `threads=0` `p50` (ms) | `threads=2` `p50` / `p95` (ms) | `threads=4` `p50` / `p95` (ms) | `threads=8` `p50` / `p95` (ms) | 相对 `threads=0` 最优加速 |
| --- | ---: | ---: | ---: | ---: | ---: |
| **A1.** `1120×700`（Workbench） | 1.168 | 0.742 / **9.227** | **0.636** / 1.177 | 0.682 / 1.258 | **1.84×**（4 线程最优） |
| **B1.** `1206×2622`（3× Retina） | 6.317 | 3.496 / 3.696 | 2.198 / 2.409 | **1.780** / 2.814 | **3.55×**（8 线程最优，较基线 6.902 ms **3.88×**） |

> **诚实观察与取舍**：
> 1. `A1` 在 `threads=2` 时出现 `p95 = 9.227 ms` 尾部毛刺（疑与大小核调度争抢有关），且 8 线程在中等视口反慢于 4 线程；验证了 **“不默认开启 `parallel`”** 的决策完全正确。
> 2. `C2` 虽达 `2.70×` 加速，但仍比 `C1` 多 `0.075 ms` 全字节哈希开销；Phase R2 将 `ImageBuffer` 演进为 `Arc<[u8]>` + 内容 ID 后可将其压至 `< 0.001 ms`。
> 3. `E1` 虽从 `8.756 ms` 降至 `1.498 ms`（**5.85×**），剩余时间主要耗在 6 pass 全分辨率缓冲与逐像素 `rrect_coverage`（`hypot` + `round`）混合；后续若需 `< 0.3 ms` 则交由 Phase R4 GPU Dual-Kawase。
> 4. `E2`（GPU 含同步回读 `2.008 ms`）仍慢于 CPU `A1`（`1.259 ms`），`PollType::Wait` 与无 `PipelineCache` 仍是主要瓶颈（Phase R3 解决）。

### 6.5 确定性与验证门禁

- `cargo fmt -p forma-render -- --check`：通过
- `cargo clippy -p forma-render --all-targets --all-features -- -D warnings`：通过
- `cargo test -p forma-render`：**17 passed / 0 failed**（含新增 `cpu_backend_reused_context_matches_fresh_byte_exact`、`cpu_backend_image_cache_invalidates_on_single_pixel_change`、`backdrop_blur_sliding_window_matches_naive_exact`、`readback_rgba_opaque_and_transparent_exact`）
- `cargo test -p forma-render --features "gpu parallel"`：**42 passed / 0 failed**（含 Metal GPU 全套测试与 `parallel_render_matches_single_thread_byte_exact` 逐字节对拍）
