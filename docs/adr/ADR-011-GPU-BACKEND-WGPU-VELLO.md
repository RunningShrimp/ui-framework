# ADR-011: GPU 后端采用 wgpu + Vello,特性门控 `gpu`

状态:已采纳(2026-12-11,Round 173) · 关联:ADR-003(CPU 光栅)、core-engine §6.2 降级阶梯、总纲 §4.5

## 背景

core-engine §6.2 定义四级渲染阶梯:Level 0(wgpu + vello_gpu,合成器背景可控)/ Level 1(wgpu 直绘)/ Level 2(vello_cpu)/ Level 3(高对比安全态)。R-Ladder-M1 已落决策引擎(`crates/forma-render/src/ladder.rs`),但 Level 0/1 的执行体(GPU 后端)缺失——CPU 管线当前承担全部绘制。

## 决策

1. **栈选择**:`wgpu`(Vulkan/Metal/DX12/GL 后端抽象,纯 Rust 安全封装)+ `vello`(GPU 2D,与 vello_cpu 同一场景图语义,Adam 曲线管线)。选 vello 而非自研 GPU 光栅:与 §6.2 文本、与 CPU 后端同构,双后端行为对拍成本最低。
2. **依赖形态**:`wgpu`、`vello` 均为 **forma-render 的可选依赖**,统一挂 `gpu` 特性;默认特性不含 `gpu`——内核红线、现有门禁、双平台回归全部零感知。启用方(未来 shell GPU 后端/CLI `--gpu`)显式开特性。
3. **层级映射**:Ladder 决策 → 执行体:Level 0/1 → `gpu` 模块(wgpu surface + vello 渲染);Level 2/3 → 既有 vello_cpu 管线。`on_surface_error(Lost|OutOfMemory) → RebuildDevice` 的自愈由 GPU 后端执行,决策语义复用 `ladder.rs`。
4. **确定性**:渲染输出确定性只在 CPU 后端承诺(ADR-003);GPU 后端按 §6.2 属表现层,像素级对拍不进回归门禁,行为级对拍(shared scene → 双后端绘制 → 结构断言)后续里程碑补。

## 备选与否定理由

- **winit+wgpu 自管管线**:winit 是窗口层(壳层职责,ADR-008),渲染后端不应捆绑窗口栈。
- **直接 vello 不引 wgpu**:vello 依赖 wgpu,不可拆。
- **skia-safe**:C++ FFI,违反 workspace 零 FFI 基调(native 平台层 ADR-008 例外不外溢到渲染层)。

## 后果

- AGENTS.md 外部依赖登记新增 `wgpu` / `vello`(宿主 forma-render,`gpu` 特性)。
- 门禁不变:默认特性全套照旧;`cargo check -p forma-render --features gpu` 作为 GPU 线编译门禁(mac + podman 各跑一次;无 GPU 环境只验编译)。
- Level 0/1 执行体按里程碑推进:M0(本 ADR + 依赖 + 骨架)→ M1(设备创建 + surface)→ M2(scene 接线)→ M3(EI-02 采样闭环 + Scrim 绘制)。

## M5 补充(窗口呈现,2026-12-11)

- **unsafe 单点扩展**:wgpu 从原生句柄建 `Surface`(`Instance::create_surface_unsafe` + `SurfaceTargetUnsafe::CoreAnimationLayer`)本身是 unsafe。为不让壳层 crate 引入 wgpu 依赖,该 unsafe 收敛在 `forma-render/src/gpu_window.rs` 的 `attach` 单个调用点——输入是平台 ffi(macOS `forma-shell-native-macos/src/ffi.rs`,ADR-008 破例区)校验过的 CAMetalLayer 指针(经 `GpuSurfaceSource{calayer_ptr: u64}` 纯数据传入)。这是 ADR-008「unsafe 仅限平台 ffi」的受控扩展:范围=一个文件一个调用点,理由=避免渲染栈依赖反注壳层,语义不变(仍只在平台层产生原始句柄)。
- **呈现路径**:vello 0.9 无 `render_to_surface`——窗口呈现 = offscreen `render_to_texture`(Rgba8Unorm)→ `queue.copy_texture_to_texture` 到 surface 当前帧 → `present()`。此往返是 vello 上游 API 面决定的,记录为已知成本。

## Wave 41 补充(CLI 默认特性,2026-12-30, Ruling 10)

- `forma-cli` 的 `default` 特性启用 `gpu = ["forma-render/gpu"]`,使 `forma capture --check --backends cpu,gpu,web` 可直接调用真实 `GpuBackend` 而无需额外 `--features gpu`。
- `forma-render` 的 `default` 特性仍保持零 GPU(`["std", "vello-cpu", "png"]`),L1/wasm/嵌入式构建零感知;`forma bench` 默认仍为 CPU-only(`gpu: false`)。
