# Phase 5 · 壳层 M3 呈现管线 — 详细设计

> 前置:壳层 M1 窗口/事件(`f300dd4`)、M2 事件泵(`3bcd73e`)。规范锚点:core-engine §4.1(P6 提交)、§5.2 着色回读契约、总纲 L85/L213-216(OS 壳层桥接)。
> M3 只做**平台后端契约与无头呈现闭环**,真实平台 SDK 适配(Cocoa/Win32/Android/Web)留给各平台 crate。

## 1. 问题

M2 让事件驱动出帧,但帧停在引擎后端里:没有「把像素交给窗口」的边界。平台后端各自持有
窗口句柄与合成器,壳层不能绑定任何一个 SDK(项目红线:零平台依赖、unsafe_code=deny)。

## 2. 契约

新增 `present` 模块:

```rust
pub trait PresentTarget {
    fn size(&self) -> (u16, u16);              // 设备像素
    fn present(&mut self, frame: &PixelBuffer) -> Result<(), FormaError>;
}
```

- `PresentTarget` 是**唯一平台边界**:真实后端只实现这个 trait 与 `Surface`,其余(C0..P7、
  布局、光栅、@eN、无障碍树)全部复用内核。
- `present` 语义:纯拷贝、不修改帧、尺寸不一致必须拒绝(`CapabilityDenied`),禁止静默缩放
  ——缩放属 DLP/自适应层职责,不属于壳层。
- `MemoryTarget`:无第三方依赖的内存实现,保存最近一帧与提交计数,供 CI 截图/测试。
- `ShellRuntime::present(id, target) -> PresentReport`:取窗口最近一帧(`capture_rgba`,
  须先有 `RedrawRequested` 触发的 tick),校验目标尺寸,提交。

## 3. 平台后端实现指引

| 平台 | Surface | PresentTarget |
| --- | --- | --- |
| macOS | NSWindow/NSEvent 循环 | `CALayer.contents = CGImage`(RGBA8 → CGDataProvider) |
| Windows | HWND/GetMessage | `StretchDIBits` 或 D3D11 纹理上传 |
| Android | ANativeWindow 事件 | `ANativeWindow_lock`/`unlockAndPost` |
| Web | `window.addEventListener` | `CanvasRenderingContext2D.putImageData` |
| 无头 CI | `HeadlessShell` | `MemoryTarget`(+ `encode_png`) |

约束:每个实现须保持 `unsafe_code=deny` 的边界策略——平台 FFI 收敛在独立 crate 并显式
allow(走 ADR),不污染 `forma-shell` 库本体。

## 4. 测试

1. `present_blits_last_frame_into_target` — 桩后端回读固定红色帧;`present` 后目标收到同像素、
   计数 1、报告尺寸一致。
2. `present_rejects_mismatched_target_size` — 目标 100×100 vs 帧 480×320 → `CapabilityDenied`。
3. `present_unknown_window_is_rejected` — 未附着窗口 → `InvalidOperation`。

## 5. 门禁

四门禁 + podman Linux 交叉测试,与既有一致。

## 6. 不做(M3 范围外)

- 平台 crate 本体与事件循环线程模型(ADR 另立)。
- 部分区域回读/增量呈现(当前整帧提交,足以支撑 CI 与首版平台)。
- GPU 上屏路径(wgpu 后端属后续 R-M3)。
