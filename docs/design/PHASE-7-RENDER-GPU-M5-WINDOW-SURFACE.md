# Phase 7 · 渲染 GPU M5 窗口呈现(详细设计)

依据:`docs/adr/ADR-011-gpu-backend-wgpu-vello.md`(M5 行)、ADR-008(unsafe 边界)、core-engine §6.2(Level 0/1)。
前置:M3 `GpuBackend` readback 通路(04beca7)、M4 工厂(3bb9cda)、M4b `forma dev --gpu`(209f5b0)均已入库。

## 1. 目标与非目标

- **目标**:真窗口(先 macOS)把 vello 场景直接呈现到 Metal/CAMetalLayer,消除「GPU 渲染 → CPU 回读 → PNG → NSImage blit」的往返;阶梯 Level 0/1 在真窗口可执行。
- **非目标**:vsync/三重缓冲策略(规范 §6.2 未定,不做);damage 增量提交(M6);wasm WebGL 呈现(M8);Windows DXGI(M7)。

## 2. unsafe 边界(关键决策)

wgpu 从原生句柄创建 `Surface` 需 `unsafe`(raw-window-handle 转换)。ADR-008 已声明:平台后端 crate 的 unsafe **仅限 `ffi` 模块**。因此:

- **更正(实现调研后)**:unsafe 单点放 `forma-render/src/gpu_window.rs::attach`(wgpu 29 `Instance::create_surface_unsafe` 是 unsafe fn,签名无法在外层包 safe);输入为平台 ffi 校验过的 CAMetalLayer 指针(`GpuSurfaceSource{calayer_ptr: u64}` 纯数据跨层传递),已作为受控扩展记入 ADR-011「M5 补充」段。ADR-008 ffi 破例区不变,macOS crate 不新增 wgpu 依赖。
- **呈现路径修正**:vello 0.9 无 `render_to_surface`——offscreen `render_to_texture` → `copy_texture_to_texture` 到 surface 当前帧 → `present()`。

## 3. 接口草案

```rust
// forma-render/src/gpu_window.rs(gpu 特性)
pub struct GpuWindowBackend {
    device: Device, queue: Queue, renderer: Mutex<Renderer>,
    surface: Surface<'static>, config: SurfaceConfiguration,
}
impl GpuWindowBackend {
    /// `surface` 由平台 ffi 用 unsafe 从原生句柄构造;本函数安全。
    pub fn attach(surface: Surface<'static>, width: u16, height: u16) -> Result<Self, FormaError>;
    /// vello render_to_surface;交换帧策略 M5 固定双缓冲 AutoVsync→ Fifo 回退。
    pub fn present_frame(&mut self, frame: &RecordedSceneFrame) -> Result<FrameStats, FormaError>;
    pub fn resize(&mut self, width: u16, height: u16);
}
```

`ShellRuntime` 接线(M5b):`MacSurface::blit` 按 `MacWindow` 是否挂了 GPU 呈现器分派——挂了走 `present_frame`,否则维持 PNG blit(CPU 阶梯路径不变,满足 §6.2 降级可回退)。

## 4. 测试策略

- 纯逻辑(resize 配置重建、present 错误映射)单测;真窗口像素验证属 M7.3 型人工步骤,记录步骤清单不做 CI 断言。
- headless CI 门禁:GPU 编译线 mac + podman;无 GPU 环境不新建窗口。

## 5. 里程碑切分

- **M5a**:`gpu_window.rs` + `attach/present_frame/resize` + 单测(本轮起手);
- **M5b**:macOS ffi 句柄→Surface + `MacSurface` 分派接线;
- **M5c**:真窗口人工验证清单(对照 M7.3 模板)。

## 5. M5b 切片:macOS 侧 CAMetalLayer 供给(M5a 消费方)

- 依赖:objc2-quartz-core 0.3.2 开 `CAMetalLayer` 特性(已在 AGENTS.md 外部依赖登记内,仅 macOS 目标)。
- `ffi.rs` 新增:
  - `make_metal_layer(width, height) -> Retained<CAMetalLayer>`:`CAMetalLayer::new()` + `setDrawableSize`,像素格式交给 wgpu 协商;
  - `attach_layer(view, &layer)`:view.setLayer + setWantsLayer(true)(与 set_rounded 同型);
  - `layer_ptr(&layer) -> u64`:Retained 内部指针转地址,仅供 `GpuSurfaceSource` 一次性取用。
- 生命周期:Retained<CAMetalLayer> 由 MacSurface 持有保活;窗口关闭随视图树释放,`GpuWindowBackend` 先 drop(surface 引用 layer,不拥有)。
- 测试切片:创建层返回非零 drawable 尺寸(主线程测试,无需 NSApplication);attach 后 view.layer() 即该层。真窗口上屏验证留 M5c 人工清单。

## 6. M5d 窗口呈现代理(本轮)

- 特性门控:`forma-shell-native-macos` 拆 `default=["cpu"]` / `gpu = ["dep:forma-render", "forma-render?/gpu"]`;forma-render 转 optional。
- `MacWindow.gpu_backend: Option<GpuWindowBackend>`(cfg gpu);`blit` 金属层在位时一次性 `GpuWindowBackend::attach`(指针取 `ffi::layer_ptr`),成功缓存;`present_bitmap` 失败置空后端并回退 CPU 位图通路(§6.2 降级语义,不 panic)。
- 测试 `blit_gpu_dispatch_presents_once_and_stays_cached`(MTM guard,直接注入金属层,规避 env 不可写);gpu 特性线 27/27。
