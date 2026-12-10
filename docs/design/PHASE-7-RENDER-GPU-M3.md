# PHASE-7-RENDER-GPU-M3 · GpuBackend RenderBackend 适配器(ADR-011 M3)

规范锚点:core-engine §6.2(Level 0/1 执行体)、ADR-007(裁剪矩形)、ADR-011(里程碑 M3)、extension.rs `RenderBackend` 契约。复用 M2c 冒烟已验证的管线:vello `render_to_texture(Rgba8Unorm, STORAGE_BINDING|COPY_SRC)` → `copy_texture_to_buffer`(行 256 对齐)→ `poll(Wait)` + `map_async` 回调通道 → `MappedRange` 作用域内取样、drop 后 `unmap`。

## 设计

- **结构**:`gpu.rs::GpuBackend { device, queue, renderer, width, height, latest: Option<PixelBuffer> }`;`GpuBackend::new(width, height)` 内部 `pollster::block_on`(adapter+device+Renderer,与 M2b 同法;RenderBackend 方法皆同步,构造期阻塞一次可接受)。
- **SceneItem 闭集转换**(§5.2 渲染契约最小面):
  - `Rect{rect,rgba,clip}` → `scene.fill(NonZero, Affine::IDENTITY, Color::from_rgba8, clip 层, &kurbo::Rect)`;
  - `Path{path,rgba,clip}` → `PathCommand{MoveTo,LineTo,QuadTo,CubicTo,Close}` 逐一映射 kurbo `BezPath`(move_to/line_to/quad_to/cubic_to/close_path),非空子路径才 fill;
  - `clip: Some(r)` → vello 层裁剪:`push_layer(Mix::Normal, Some(&kurbo_rect), 1.0, IDENTITY)` + 绘制 + `pop_layer`(ADR-007 语义)。
- **帧通路**:`submit_frame`/`submit_frame_damaged`(damage 忽略=整帧重绘,M3 非 GPU 增量范围)渲染到内部纹理 → 回读行去 padding 存 `latest`;`FrameStats{raster_time_ns:0, draw_calls:items.len()}`(确定性口径与 CpuBackend 对齐,虚时钟)。
- **readback_rgba(region)**:从 `latest` 切片取区域(越界/未提交 → `CapabilityDenied`,不伪造)。
- **sample_luminance_stats(region)**:与 CpuBackend 同算法(reuse `unpremultiply`/`luminance`),从 `latest` 取样;未提交返回 `None`。
- **on_resize**:更新 width/height(`latest` 清空,下帧重建纹理)。

## 测试(gated `gpu_available`)

1. `m3_gpu_backend_roundtrips_rect`:64×64 提交红矩形,readback 中心红通道>0、角点≈0;`backend_kind()==WgpuGpu`。
2. `m3_gpu_backend_luminance_matches_cpu_semantics`:同一红/黑帧,GpuBackend 与 CpuBackend 的 `sample_luminance_stats` mean/contrast 容差 0.02(GPU 滤波边界像素差异)。
3. Linux 容器无 GPU:测试体首行 `if !gpu_available() { return; }`,双平台门禁均绿。

## 非目标

GPU 增量提交(damage 路径)、surface 呈现窗口、显存水位、Path 反走样像素级对拍(ADR-011 已裁决不进像素对拍)。
