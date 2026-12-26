# ADR-020 渲染引擎分阶段性能架构（Phase R1–R4）

> **状态**：Accepted（Phase R1 随 Wave 7 实施） · **日期**：2026-12-27  
> **依据**：[RENDER-ENGINE-DEEP-OPTIMIZATION.md](../research/RENDER-ENGINE-DEEP-OPTIMIZATION.md) · [ADR-003](./ADR-003-ai-native-harness-and-behavior-first-verification.md) · [ADR-011](./ADR-011-GPU-BACKEND-WGPU-VELLO.md) · [ADR-017](./ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](./ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md)

## 背景

在 Apple M4（10 核、24 GiB、`Metal`）上以 `--release` 采集的真实基线（详见 [剖析报告](../research/RENDER-ENGINE-DEEP-OPTIMIZATION.md)）暴露出当前渲染引擎的结构性瓶颈：

- **`forma bench`（1000 项 `collection-view`，`800×600` CPU）**：aggregate `p50 = 0.431 ms`、`p95 = 0.510 ms`、`p99 = 0.573 ms`；冷字体首轮 `ttff_ms = 218.824 ms`（热轮次 `~21.5 ms`）。
- **`1120×700` 工作台场景（424 项、262 字形路径、`720×540` 嵌入图）**：`CpuBackend::submit_frame` `p50 = 1.596 ms` + `readback_rgba` `p50 = 0.675 ms`（合 `2.271 ms`）；稳态缓存帧 `WorkbenchApp::render_frame` `p50 = 0.670 ms`（几乎全部耗在逐像素反预乘回读）；脏帧切换 8dp 网格 `p50 = 10.589 ms`（**超过 120Hz 8.33 ms 预算**）。
- **`1206×2622` 3× Retina 移动重帧**：`submit_frame` `p50 = 6.902 ms` + `readback_rgba` `p50 = 2.975 ms`（合 `9.877 ms`，**超 120Hz 预算**）。
- **局部脏区 `120×40`**：纯矢量角落 `0.040 ms`，覆盖图片时飙升至 `0.278 ms`（**7×**），其中 `87.8%` 来自 `ImageSource::from_peniko_image_data` 重复拷贝与透明度扫描（`0.244 ms`）。
- **单项最重瓶颈**：CPU `BackdropBlur`（`400×200`, `sigma=12`）达 **`8.756 ms`**（朴素 `O(w×h×r)` 三遍全分辨率盒式模糊）；`GpuBackend::submit_frame`（`1120×700` 含同步回读）达 **`2.240 ms`**，因每帧 `Scene::new()`、重复上传图片与 `PollType::Wait` 同步阻塞，反比 CPU 慢 40%。
- **全链路拷贝与缺失特性**：`ImageBuffer::rgba` 为独占 `Vec<u8>`，在 `ui.rs` → `engine.rs` → `forma-render` → `vello_common` 发生 **4 次深拷贝**；文本以逐字形 `Vec<PathCommand>` 烘焙且每帧 `path.clone()`；`forma-render/Cargo.toml` 未开启 `vello_cpu` 的 `text` 或 `multithreading` 特性，也未配置 `wgpu::PipelineCache`。

## 决策

采用 **Phase R1 → R4** 四阶段渐进演进，拒绝推翻重写通用光栅器（遵循 [ADR-017](./ADR-017-CODE-IS-A-LIABILITY.md)）：

1. **Phase R1（Wave 7B-2 落地，零风险复用与低垂果实）**：
   - `CpuBackend` 持久化 `RenderContext`、`Resources` 及可复用的 `draw_damaged` scratch 缓冲（`Pixmap` + `RenderContext`），并为 `SceneItem::Image` 建立有界 LRU `ImageSource` 缓存；
   - `apply_backdrop_blur` 改写为严格等价的 `O(w×h)` 滑动窗口前缀和；`readback_rgba` 与 `sample_luminance_stats` 消除不必要的全画布反预乘与逐像素切片追加；
   - `GpuBackend` / `GpuWindowBackend` 持久化 `vello::Scene`（复用 `scene.reset()`），增量呈现复用临时离屏纹理；
   - 新增**可选** Cargo feature `parallel = ["vello_cpu/multithreading"]`（**默认关闭**，零默认依赖膨胀，避免将 `rayon` 引入默认构建与 `wasm32` 目标）。
2. **Phase R2（零拷贝数据面与保留式场景）**：
   - `forma-kernel` 的 `ImageBuffer` 演进为 `alloc::sync::Arc<[u8]>` 共享缓冲（保持 `no_std` + 零外依）；
   - 引入原生 `GlyphRun` + 按需字形图集（CPU 侧启用 `vello_cpu/text` `dep:glifo`，GPU 侧接通 `vello::Scene::draw_glyphs`），逐步替代全量贝塞尔轮廓烘焙；
   - 接入 `vello::Scene::append` 实现静态子树保留式片段缓存。
3. **Phase R3（GPU 混合快路径与 AOT 缓存）**：
   - `common::init_vello_renderer` 接入 `wgpu::PipelineCache` 落盘持久化；
   - 在 GPU 后端前置 Instanced SDF UI 快路径（圆角矩形 / 解析盒阴影 / 字形图集精灵），复杂矢量路径、渐变与多层合成回退 Vello Hybrid / Vello GPU；
   - 消除 `GpuWindowBackend::present_frame` 冗余 `copy_texture_to_texture` 与空 load/store 时间戳 `RenderPass`。
4. **Phase R4（120Hz 高刷呈现与 GPU 模糊）**：
   - 接入 120Hz VSync 帧节拍与硬件局部呈现（`CAMetalLayer` / `VK_KHR_incremental_present`）；
   - 引入 GPU 4 级降采样 Dual-Kawase `BackdropBlur` 与全异步回读/时间戳管线，彻底移除热路径 `PollType::Wait`。

### 不可妥协的不变量

- **CPU 逐字节确定性（[ADR-003](./ADR-003-ai-native-harness-and-behavior-first-verification.md)）**：默认 CPU 管线任何优化（含 `Resources` 复用、`ImageSource` LRU、`draw_damaged` scratch 复用、滑动窗模糊）必须保持整帧与局部重绘**逐字节一致**；启用 `parallel` 亦须先通过字节哈希对拍再允许作为 CI 选项。
- **零默认依赖膨胀**：`rayon` 等多线程依赖仅挂在可选 `parallel` feature；`forma-kernel` 保持 `no_std` 零外部依赖；`wgpu`/`vello` 继续仅挂在可选 `gpu` feature（[ADR-011](./ADR-011-GPU-BACKEND-WGPU-VELLO.md)）。
- **单一实测口径**：每个 Phase 退出必须复用同一份 `render-prof` harness 输出 Before / After 真实对比数据，严禁凭主观估算宣告提速。

## 后果与风险

- **正向收益**：Phase R1 在零公共 API 破坏下即可消除热点图片重建、朴素模糊与无效回读浪费；R2–R4 按收益递进支撑移动端 `1206×2622` 与桌面高分屏稳定 120Hz。
- **风险与缓解**：
  - *LRU 内存膨胀*：`ImageSource` 缓存须设硬容量上限（条目数 + 总字节预算），resize/低内存时可清理。
  - *多线程小帧负优化*：`parallel` 在小视口或简单帧可能因调度开销慢于单线程，须按像素面积/图元数设阈值并保持默认关闭。
  - *双路径视觉漂移*：Phase R3 引入 Instanced SDF 快路径时，须维护共享场景行为级对拍矩阵，CPU `vello_cpu` 继续作为黄金视觉真相源。
