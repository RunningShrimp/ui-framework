# SPEC-V4-03: Linux Wayland/X11 双协议零拷贝、WebGPU/Vulkan 与体积内存门禁

> **状态**：Draft · **日期**：2026-12-30 · **波次**：Wave 38（`P1-1`, `P1-2`）  
> **代码基线**：`HEAD` `44aef71`  
> **所属 Crate / 目录**：`crates/forma-platform/src/{linux,web,harmonyos}/` · `crates/forma-render/` · `crates/forma-text/` · `bindings/{forma-ohos-napi,forma-uniffi}/` · `examples/forma-shell-web-demo/` · `.github/workflows/ci.yml`  
> **追踪审计项**：`FG-07`, `FG-10`, `FG-20`, `FG-21`, `FG-22`, `PC-01`, `PC-10`  
> **关联文档**：[TASK-CHARTER.md](./TASK-CHARTER.md) · [ADR-011](../../adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md)

---

## 1. 现状审计（Grounded Current-State Audit）

| 缺陷域 | 精确文件与行号 | 实证问题 |
| --- | --- | --- |
| Wayland 拒 `SceneDirect` 与三重整帧拷贝 | `crates/forma-platform/src/linux/wayland/mod.rs:821-829` | 纯 Rust `wayland-client 0.31` 未暴露 raw handle 导致 `PresentFrame::SceneDirect` 恒拒；每帧执行 swizzle + tempfile `seek`/`write_all` + 仅单测读取的死备份 `WaylandShmBuffer::pixels`；缺 `wp_fractional_scale_v1`/`xdg_popup`/CSD 拖拽 |
| Linux X11 100% 缺失 | `crates/forma-render/src/gpu_window.rs:47-51,526-532`, `crates/forma-platform/src/linux/mod.rs:14-37` | 零 Xlib/XCB 依赖、零 XIM/Xdnd/X11 模块；`GpuSurfaceSource::X11Window` 落入 `Err(CapabilityDenied)` |
| Web WebGPU 假探测与无 WebGL2 | `crates/forma-platform/src/web/canvas.rs:235-254`, `crates/forma-render/src/gpu.rs` | `WebGpuCanvasTarget` 探测 `navigator.gpu` 后仍恒设 `active_backend = Canvas2d`；`wgpu::Backends::PRIMARY` 忽略 `gles` feature，无 WebGL2；demo 2x 最近邻放大 |
| OHOS Vulkan 探测恒拒与全帧拷贝 | `crates/forma-platform/src/harmonyos/ffi.rs:272-283`, `harmonyos/surface.rs:528-534` | `probe_vulkan_ohos_surface` 恒返回 `Err`；每帧 `mmap` + 全帧拷贝（null Region）+ `munmap` |
| WASM 与 NAPI 包体失控 | `examples/forma-shell-web-demo/Cargo.toml`, `bindings/forma-ohos-napi/Cargo.toml`, `bindings/forma-uniffi/Cargo.toml` | WASM 磁盘 `4,693,750 B` raw / `1,536,068 B` gzip-9（距 1.5 MiB 仅余 36 KiB 且不含 glue），误拉 `png`；`libforma_ohos_napi.so` 达 `6.1 MiB`（release 缺 `opt-level`/`lto`/`strip`）；`forma-uniffi` 无 release 调优 |
| 无界缓存与零内存 CI 门禁 | `crates/forma-render/`, `crates/forma-text/`, `.github/workflows/ci.yml` | `fonts`/`registered_fonts` 无淘汰上限；`ImageBlobCache`/`DualKawasePipelines` 按数量不按字节；`ShapeCache::layout()` 命中克隆整棵 `parley::Layout`；零 Miri/ASan/LSan/`forma bench` CI |

---

## 2. 破坏性变更与删除清单（ADR-017）

| 删除 / 替换目标 | 位置 | 替代方案 |
| --- | --- | --- |
| `WaylandShmBuffer::pixels` 死备份全帧拷贝 | `crates/forma-platform/src/linux/wayland/` | 删除冗余 `copy_from_slice`（测试改直接检查 `shm` 映射或软件回退缓冲） |
| `WebGpuCanvasTarget` 硬编码 `active_backend = Canvas2d` | `crates/forma-platform/src/web/canvas.rs:235-254` | 按真实异步探测结果择优选择 `WebGpu` → `WebGl2` → `Canvas2d` |
| `probe_vulkan_ohos_surface` 无条件 `return Err(...)` | `crates/forma-platform/src/harmonyos/ffi.rs:272-283` | 真实动态 `dlsym("vkCreateSurfaceOHOS")` + 适配器能力探测（不可用时按 damage Region 部分上传） |
| `examples/forma-shell-web-demo` 默认 `forma-render` `png` feature | `examples/forma-shell-web-demo/Cargo.toml` | 关闭默认 `png` feature，仅保留必需光栅与文字模块 |
| `GpuBackend`/`CpuBackend` 无界 `fonts` HashMap | `crates/forma-render/src/` | 统一 `ByteBudgetLru<K, V>`（默认上限可配，超限按字节驱逐） |

---

## 3. 核心架构与精确 API 契约

### 3.1 Linux `Wayland` `SceneDirect` + 分数缩放与 `X11` 双协议

- **Wayland (`linux/wayland/`)**：
  - 在 `crates/forma-platform/src/linux/wayland/ffi.rs`（`ADR-018` 单点豁免 `unsafe`、`// SAFETY:` 详注）提取 `wl_display` 与 `wl_surface` 裸指针，接入 `GpuSurfaceSource::WaylandSurface` 完成零拷贝 `SceneDirect`；
  - 接线 `wp_fractional_scale_v1` + `wp_viewporter` 精确非整数 DPR 缩放；
  - 接线 `xdg_popup`（瞬态弹窗定位/约束）与 `xdg_toplevel::move` / `resize` 客户端装饰拖拽。
- **X11 (`linux/x11/`, Cargo feature `linux-x11`)**：
  - 先在 `docs/design/DEPENDENCY-REGISTRY.md` 登记 `x11rb` 或 `xcb`（纯 Rust 优先）；
  - 实现 `X11Surface`、`GpuSurfaceSource::X11Window`（`gpu_window.rs:47-51,526-532`）、`XRRGetScreenResources` DPI、`_MOTIF_WM_HINTS`/`_NET_WM_STATE` 窗管提示、`XOpenIM`/`XCreateIC` 或 xim 输入、`XdndEnter` 拖放与 `XSetSelectionOwner` 剪贴板。

### 3.2 Web WebGPU/WebGL2 与 OHOS Vulkan 运行时探测

- `crates/forma-render/src/gpu.rs`：`selected_backends()` 在启用 `gles` feature 时纳入 `wgpu::Backends::GL`，在 `wasm32` 上优先 `wgpu::Backends::BROWSER_WEBGPU` 再回退 `wgpu::Backends::GL`（WebGL2）。
- `crates/forma-platform/src/web/canvas.rs` 移除 2x 最近邻 `drawImage` 拉伸，按 `window.devicePixelRatio` 原生尺寸渲染。
- `crates/forma-platform/src/harmonyos/ffi.rs` 探测 `libvulkan.so` / `vkCreateSurfaceOHOS` 并绑定 `GpuSurfaceSource::OhosNativeWindow`；CPU 回退路径向 `OH_NativeWindow_NativeWindowFlushBuffer` 传入真实 `Region` 脏矩形集合替代 `null`。

### 3.3 体积 Profile 与字节预算 LRU（`ByteBudgetLru`）

- `bindings/forma-ohos-napi/Cargo.toml` 与 `bindings/forma-uniffi/Cargo.toml` 增加：
  ```toml
  [profile.release]
  opt-level = "z"
  lto = true
  codegen-units = 1
  strip = true
  ```
- 新增 `ByteBudgetLru<K, V>`（`crates/forma-render/src/cache.rs`）统一管理 `fonts`、`registered_fonts`、`ImageBlobCache` 与 `DualKawasePipelines` 纹理池（禁止超限清空全池），并限制 `uniform` buffer 复用池上限。
- `ShapeCache::layout()`（`crates/forma-text/src/engine.rs`）改为返回 `Arc<parley::Layout>` 共享引用，消除命中时整树深拷贝；复用 `GlyphRun` 临时缓冲区避免逐帧 `Vec<Glyph>`/`Vec<i16>` 分配。

### 3.4 内存安全与性能 CI 门禁

- `.github/workflows/ci.yml` 增加：
  - `cargo miri test -p forma-kernel`（验证 `no_std` 核心零 UB/泄漏）；
  - Linux `ASAN`/`LSAN` 定向跑 `forma-render`/`forma-platform`（非阻塞→阻断）；
  - `scripts/check-web-e2e.sh` 强制执行 `wasm-opt -Oz` 与 `gzip-9 <= 1,258,291 B`（含 `wasm-bindgen` glue）；
  - `forma bench --check` 回归门禁与 `libforma_ohos_napi.so` 体积检查。

---

## 4. 规范性需求（Normative Requirements）

- **SPEC-V4-03-R1（Wayland 零拷贝与完整协议）**：Linux Wayland 后端 MUST 支持 `PresentFrame::SceneDirect`、`wp_fractional_scale_v1`、`xdg_popup` 与 CSD 拖拽，并删除无生产读者的 `WaylandShmBuffer::pixels` 备份拷贝。
- **SPEC-V4-03-R2（Linux X11 后端）**：仓库 MUST 在 `linux-x11` feature 下提供真实 X11/XCB 后端并打通 `GpuSurfaceSource::X11Window`，支持窗口生命周期、DPI、基础剪贴板、XIM 与 Xdnd。
- **SPEC-V4-03-R3（Web/OHOS 零拷贝加速）**：`forma-render` MUST 启用 `GL`/`WebGL2` 与 `BROWSER_WEBGPU` 选择逻辑；`WebGpuCanvasTarget` MUST NOT 无条件强制 `Canvas2d`；`probe_vulkan_ohos_surface` MUST 执行真实运行时探测，CPU 回退路径 MUST 传递非空 `Region` 脏区。
- **SPEC-V4-03-R4（包体硬红线）**：`forma_shell_web_demo.wasm` 经 `wasm-opt -Oz` 后连同 JS glue 的 `gzip-9` 体积 MUST `<= 1,258,291 B`（1.2 MiB）；`libforma_ohos_napi.so` stripped MUST `<= 2,500,000 B`（2.4 MiB），且 MUST 在 CI 中硬拦截。
- **SPEC-V4-03-R5（有界缓存与内存门禁）**：所有渲染/字体/图像/模糊缓存 MUST 按字节预算淘汰且 `ShapeCache` 命中 MUST 零深拷贝；CI MUST 运行 `cargo miri test -p forma-kernel`、ASan/LSan 检漏与 `forma bench` 回归门。

---

## 5. 可证伪机检验收标准（Acceptance Criteria）

- **SPEC-V4-03-AC1**：Linux CI 在 headless `weston`/`cage` 下运行 Wayland `SceneDirect` 首帧与 resize 冒烟测试，`wl_shm` 写入计数探针 `== 0`，零 `CapabilityDenied`。
- **SPEC-V4-03-AC2**：Linux CI 在 `Xvfb :99` 下运行 `cargo test -p forma-platform --features linux-x11` 通过首帧呈现、resize、`XSetSelectionOwner` 剪贴板往返与 `GpuSurfaceSource::X11Window` 检查（零 `CapabilityDenied`）。
- **SPEC-V4-03-AC3**：`! rg -n "pixels\.copy_from_slice" crates/forma-platform/src/linux/wayland/`（死备份已移除）；Web Chrome CDP E2E 断言存在真实 `WebGPU` 或 `WebGL2` 后端激活（禁用二者时方回退 `Canvas2d`）。
- **SPEC-V4-03-AC4**：`! rg -n 'probe_vulkan_ohos_surface.*Err\(' crates/forma-platform/src/harmonyos/ffi.rs` 无恒报错桩；OHOS CPU 脏帧单测断言 `FlushBuffer` 收到非空 `Region` 且像素拷贝字节 `< full_frame_bytes`。
- **SPEC-V4-03-AC5**：`bash scripts/check-web-e2e.sh` 实测 `(wasm + glue).gz <= 1,258,291 B` 且退出码 `0`；`cargo metadata --manifest-path examples/forma-shell-web-demo/Cargo.toml` 无 `png` 依赖。
- **SPEC-V4-03-AC6**：`libforma_ohos_napi.so`（release stripped）`wc -c <= 2,500,000`。
- **SPEC-V4-03-AC7**：1000 帧稳态模糊 + 随机字体压力单测断言 `DualKawasePipelines` 与 `fonts` 缓存字节数严格 `<= budget_bytes`，堆与显存尾段增速 `<= 1%`；`ShapeCache` 命中分配计数 == `0`（仅 `Arc::clone`）。
- **SPEC-V4-03-AC8**：`.github/workflows/ci.yml` 中 `cargo miri test -p forma-kernel` 与 ASan/LSan 检漏 job 全绿通过。
- **SPEC-V4-03-AC9**：统一双系统退出门禁全绿。

---

## 6. 交付产物清单（Deliverables / Artifacts）

| 产物类型 | 精确路径 | 说明 |
| --- | --- | --- |
| Wayland 零拷贝与协议 | `crates/forma-platform/src/linux/wayland/{ffi,mod,state,wire}.rs` | `SceneDirect` 桥、`wp_fractional_scale_v1`、`xdg_popup`、CSD 拖拽、去死备份 |
| Linux X11 后端 | `crates/forma-platform/src/linux/x11/{mod,surface,input,clipboard,dnd}.rs` | `linux-x11` 完整模块与 `GpuSurfaceSource::X11Window` 接线 |
| Web/OHOS 图形加速 | `crates/forma-render/src/gpu.rs`, `crates/forma-platform/src/{web/canvas.rs,harmonyos/ffi.rs}` | `BROWSER_WEBGPU`/`GL` 激活、真实 `dlsym vkCreateSurfaceOHOS`、脏区 Region |
| 缓存与零拷贝优化 | `crates/forma-render/src/cache.rs`, `crates/forma-text/src/engine.rs` | `ByteBudgetLru`、`Arc<parley::Layout>`、模糊缓冲池上限 |
| 体积 Profile 与 CI | `bindings/*/Cargo.toml`, `examples/forma-shell-web-demo/Cargo.toml`, `scripts/check-web-e2e.sh`, `.github/workflows/ci.yml` | release profile、去 `png`、1.2 MiB/2.4 MiB 硬门、Miri/ASan/Bench CI |
| 依赖登记更新 | `docs/design/DEPENDENCY-REGISTRY.md` | 登记 `x11rb`/`xcb`（如引入） |
| 验收证据产物 | `docs/acceptance/wave-38-zerocopy-footprint.md` | `weston`/`Xvfb`/CDP/WASM 字节/`libforma_ohos_napi.so` 字节/Miri 实测报告 |
