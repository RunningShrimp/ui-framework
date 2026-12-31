# SPEC-V6-02: 桌面 `GpuWindowBackend` 外部纹理/HDR 接线与 Web 渲染/Worker/WASM 体积治理

> **状态**：Draft · **日期**：2026-12-31 · **波次**：Wave 49（`P0-1`、`P0-4`、`P1-2`）  
> **代码基线**：`main` `c6825fc`（`c6825fcf4e435f291164cc17e4366d6d9b98b169`） / `dev` `dc62f18`  
> **内核与规范基线**：`11` 个核心 crate · `forma-kernel` = `11,693 / 15,000` LOC（零外依、`no_std + alloc`）· `AGENTS.md` = `2,841 / 3,000` 字符  
> **所属 Crate / 路径**：`forma-render`（L1）· `forma-platform`（L3：`ios/`、`web/`）· `forma-runtime`（L3）· `examples/forma-shell-web-demo` · `scripts/check-web-e2e.sh` · `.github/workflows/ci.yml`  
> **追踪审计项**：`P0-1`, `P0-4`, `P1-2`, `FG-01`, `FG-02`, `FG-05`, `IC-01`, `IC-04`, `PG-05`, `T4-03`（Linux `L1-FakeGreen`）  
> **关联文档**：[ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md) · [ADR-026](../../adr/ADR-026-WEB-WASM-SLIM-RUNTIME-AND-FONT-PACK-BUDGET.md) · [SPEC-V5-06](../v5/SPEC-V5-06-WEB-GPU-EXT-TEXTURES-GOLDENS-AND-DX.md)

---

## 1. 现状审计与基线证据（Grounded at `c6825fc`）

| 审计项 / ID | 精确 `file:line` | 实证缺陷 |
| --- | --- | --- |
| `P0-1` / `FG-01` / `IC-01` / `T4-03`（Linux `L1-FakeGreen`） | `crates/forma-render/src/gpu_window.rs:1175-1180,1702-1731`; `crates/forma-render/src/gpu.rs:25,89-105,620,2040` | 真实桌面窗口 `GpuWindowBackend` 硬编码离屏纹理格式为 `wgpu::TextureFormat::Rgba8Unorm`，向 `prepare_composite_plan` 传 `ext_table = None`、向 `blur.encode_all` 传 `ext_pipeline = None, wide_pipeline = None`；`ExternalTextureTable` 与 `WideColorPipeline` 仅在无头 `gpu.rs` 接线，导致所有桌面真实窗口完全绕过零拷贝外部纹理与宽色域管线（**`T4-03` Linux 被红队强制降级为 `L1-FakeGreen`**）。 |
| 桌面 HDR 强钳制与 iOS EDR 硬编码 | `crates/forma-render/src/gpu_window.rs:1175-1180`; `crates/forma-platform/src/ios/ffi.rs:220` | 非 Apple 平台在 `gpu_window.rs:1175` 无条件被钳制为 `ColorSpacePreference::SdrSrgb`（即便表面/适配器实际支持 HDR/P3）；iOS `screen_gpu_config()` 调用 `resolve_apple_gpu_window_config(supports_p3, false)` 硬编码 `supports_edr = false`。 |
| `ExternalTextureTable` 墓碑上限永不回收 | `crates/forma-render/src/gpu.rs:25,83-89` | `MAX_EXTERNAL_TEXTURE_SLOTS = 1024`，卸载纹理仅把 `entry` 置 `None` 保留墓碑且永不自动回收；长期创建不同 `index` 外部视图的宿主会撞满 `1024` 上限拒绝注册。 |
| `P0-4` / `IC-04` / `PG-05` | `crates/forma-render/src/gpu_window.rs:394,1055-1060`; `crates/forma-platform/src/web/canvas.rs:2380-2430,2531-2538` | `negotiate_backend` 在 WebGPU 或 WebGL2 分支遇 `Err(e)` 时直接将 `context_loss` 置为丢失并提前 `return`（阻断自动回退至 WebGL2/Canvas2D，且 `dev.lost` 永久锁死）；若调用方先提交 `PresentFrame::CpuPixels`，`:2531-2538` 会静默锁死为 `Canvas2d` 跳过 GPU 协商；`gpu_window.rs:394` 虽定义 `GpuSurfaceSource::WebCanvas`，但 `:1055-1060` 恒拒 `CapabilityDenied`。 |
| `P0-4` / `FG-02` / `PG-05` | `crates/forma-platform/src/web/scene_gpu.rs:1216-1234,1425-1441`; `crates/forma-platform/src/web/canvas.rs:2562-2566` | Web `SceneDirect` 用 `..` 静默丢弃 `damage` 脏矩形；将 `SceneItem::BackdropBlur` 静默降级为纯色圆角矩形 `push_solid_rrect`（零模糊核）；将 `SceneItem::WideRect` 静默截断为 `color.to_srgb_rgba8()`，且无任何能力降级遥测。 |
| `P0-4` / `ADR-026` WASM 刀锋余量与快照漂移 | `scripts/check-web-e2e.sh:15-16`; `.audit/cross_redteam.json`; `docs/acceptance/wave-47-reaudit-packet.md:66,95` | 同一天花板 `1,258,291 B`（`gzip-9`，`ADR-026` 禁松动）下，来源 A（`cross_redteam.json` / `ADR-026:27-28`）记录 `full_demo = 1,255,781 B`（余量 **`+2,510 B`**，约 `0.20%`），来源 B（`wave-47-reaudit-packet.md`）记录 `1,258,035 B`（余量 **`+256 B`**，约 `0.02%`），相差 `2,254 B`；CI 未直接归档 `target/wasm-size-report.json` 导致文档漂移。 |
| `P1-2` / `FG-05` / `PG-05` | `crates/forma-platform/src/web/worker.rs:19-20,496`; `crates/forma-runtime/src/compute.rs:155-158`; `crates/forma-platform/src/web/canvas.rs:434,443,810,816` | `DEFAULT_WORKER_JS` 仅为 JS `echo`/`sum_u32`/`panic_test`（抛 JS `Error` 非 Rust WASM panic）/`hang_test` 桩；`cancel()` 硬杀 `slot.terminate()`；无 `atomics` 时 `JobOutcome::wait()` 静默退化为 `status()`；**3 处 `Closure::once_into_js`（共 5 个闭包）泄漏**：`worker.rs:496`（超时未触发）、`canvas.rs:434,443`（`JsPromiseFuture` 未结算分支）、`canvas.rs:810,816`（`dev.lost` 从未触发）。 |
| Web 图集抖动与超预算单图强插 | `crates/forma-platform/src/web/scene_gpu.rs:311-375,413-462` | `BoundedImageCache::insert`（`:447`）遇到单图 `bytes > max_bytes` 时循环清空全部现有缓存后仍**强行插入**该超限单图；`ShelfAtlasPacker`（`:311`，`1024×1024` / `MAX_GLYPH_SLOTS`）满页仅提供 `reset()` 全页清空，引发 CJK 频繁抖动与全图集重传。 |

---

## 2. 规范性需求（Normative Requirements）

- **SPEC-V6-02-R1（桌面 `GpuWindowBackend` 外部纹理、宽色域管线与 HDR/EDR 协商，`P0-1`/`FG-01`/`IC-01`/`T4-03`）**：
  1. `GpuWindowBackend` **MUST** 持有并驱动 `ExternalTextureTable`、`ExternalTexturePipeline` 与 `WideColorPipeline`（复用 `crates/forma-render/src/gpu.rs` 既有实现，严禁复制着色器或管线逻辑）。
  2. 离屏工作纹理格式 **MUST** 与协商结果一致：启用 HDR/EDR 或 Display P3 且适配器/表面能力支持 `Rgba16Float`（可渲染且可滤波）时选用 `Rgba16Float`（否则安全回退 `Rgba8Unorm`）；严禁无条件硬编码 `wgpu::TextureFormat::Rgba8Unorm`。
  3. `prepare_composite_plan` **MUST** 传入 `Some(&self.ext_table)`，`blur.encode_all` **MUST** 传入 `Some(&self.ext_pipeline)` 与 `Some(&self.wide_pipeline)`，并把外部纹理显存占用计入 `gpu_memory_bytes()`。
  4. `crates/forma-render/src/gpu_window.rs:1175-1180` **MUST** 移除对非 Apple 平台的无条件 `ColorSpacePreference::SdrSrgb` 硬钳制：改为根据 `caps.formats`（是否存在 `Rgba16Float` / `Rgb10a2Unorm` / P3 对应格式）与调用方 `requested_config.color_space` 协商；仅当适配器/表面不支持 HDR/P3 时回退 `SdrSrgb`。
  5. `crates/forma-platform/src/ios/ffi.rs:220` **MUST** 移除硬编码 `supports_edr = false`，在 `#[cfg(all(feature = "gpu", target_os = "ios"))]` 下通过 `respondsToSelector:` 守卫查询 `UIScreen.currentPotentialEDRHeadroom`（或 `potentialEDRHeadroom > 1.0`），缺失选择器时安全返 `false`。

- **SPEC-V6-02-R2（`ExternalTextureTable` 墓碑自动回收，`P0-1`/`T4-03`）**：
  1. `ExternalTextureTable`（`gpu.rs:25,89`）**MUST** 保持 `MAX_EXTERNAL_TEXTURE_SLOTS = 1024` 与代际防复活安全性（已注销 `(index, gen)` 绝不得复活）。
  2. 当墓碑数逼近 `MAX_EXTERNAL_TEXTURE_SLOTS` 且 `live_count < MAX_EXTERNAL_TEXTURES` 时，**MUST** 自动执行墓碑回收策略：按“每槽位退休顺序 + 全局单调 `retired_floor_generation` 水位（或回收最老墓碑槽位时同步维护 `max_retired_gen` / `floor` 拒绝表）”驱逐过期墓碑，使得持续分配新 `index`（单次并发活体 `<= 256`）超过 `2,048` 轮也不会耗尽 `1024` 槽位；同时任何 `gen <= floor` 的陈旧 ID 仍确定性返回 `FormaError::StaleNode`。

- **SPEC-V6-02-R3（Web 后端协商回退、防锁定与 `WebCanvas` 对齐，`P0-4`/`IC-04`/`PG-05`）**：
  1. `WebGpuCanvasTarget::negotiate_backend`（`web/canvas.rs:2380-2430`）在 WebGPU 或 WebGL2 分支返回 `Err(e)` 时，**MUST** 记录降级原因遥测（`last_negotiation_error`）并**继续向下尝试** `WebGL2` → `Canvas2d`，严禁在 WebGPU/WebGL2 初始化报错时置位 `context_loss` 并永久锁死。
  2. `dev.lost`（`hook_lost`）仅在 WebGPU 设备**真正已成功激活后**发生运行时丢失时触发恢复路径，且允许调用方触发重新协商回退至 `WebGL2`/`Canvas2d`（而非永久锁死）。
  3. 收到 `PresentFrame::CpuPixels` 且 `backend_impl` 为 `Uninitialized` 时（`web/canvas.rs:2531-2538`），**MUST** 记录显式状态/指标 `implicit_canvas2d_lock = false` 并在未显式禁止 GPU 时拒绝静默锁死（要求或允许下一次 `negotiate_backend()` 正常升级至 WebGPU/WebGL2）。
  4. 针对 `GpuSurfaceSource::WebCanvas`（`gpu_window.rs:394,1055-1060`），**MUST** 消除语义含糊的空挂变体：在 `gpu_window.rs` 文档与 `map_surface_target` 错误消息中明确 Web 端统一经 `WebGpuCanvasTarget`（或为 `wasm32` 提供真实桥接），并保留单测校验。

- **SPEC-V6-02-R4（Web `SceneDirect` 脏区、`BackdropBlur`、`WideRect` 与 `full_demo` `>= 29,491 B (28.80 KiB)` 余量，`P0-4`/`FG-02`/`PG-05`）**：
  1. `WebGpuCanvasTarget::present_frame`（`web/canvas.rs:2562-2566`）**MUST** 消费 `damage`（禁止 `..` 静默丢弃）：当提供非空局部脏矩形时在 WebGPU/WebGL2 scissor 或局部重绘路径生效并递增 `counters.dirty_rects_honored`。
  2. `SceneItem::BackdropBlur`（`web/scene_gpu.rs:1216-1234`）**MUST** 接入真实背景模糊 pass（WebGPU/WebGL2 双 pass/Dual-Kawase 离屏降采样模糊）；若当前降级层级（如受限 WebGL2 无 float-renderable）确实无法运行模糊 pass，**MUST** 递增显式能力降级计数 `counters.backdrop_blur_fallbacks` 并上报遥测字段（严禁静默当成无事发生的纯色圆角矩形）。
  3. `SceneItem::WideRect`（`web/scene_gpu.rs:1425-1441`）**MUST** 在画布成功协商 HDR/Display P3 色彩空间时保留宽色域输出（或在线性 P3 shader 路径渲染）；在仅支持 sRGB8 的设备上若执行色调映射/量化，**MUST** 递增显式计数 `counters.wide_color_clamped` 并上报色彩能力状态，严禁静默截断。
  4. **严禁放宽 `ADR-026` `full_demo` `1,258,291 B` 天花板**：**MUST** 通过死代码/特性精简（如审查 `examples/forma-shell-web-demo` 特性与体积热点、`opt-level = 'z'` / LTO / 非核心演示依赖拆分，保持全部核心功能与 E2E 断言不退化）将 `full_demo`（`wasm-opt -O1 --converge` + `gzip-9`）压至 **`<= 1,228,800 B`**（恢复 **`>= 29,491 B (28.80 KiB)`** 余量；注：`30 KiB = 30,720 B` 内控参考值为 `1,258,291 - 30,720 = 1,227,571 B`，本门禁硬锁 `<= 1,228,800 B`）；同时在 `.github/workflows/ci.yml` 的 `web-cdp-smoke`（及 `platform-matrix.yml` `web-cdp`）中用 `actions/upload-artifact@v4` **直接归档 `target/wasm-size-report.json`**，彻底消除 `1,255,781 B` vs `1,258,035 B` 的文档快照漂移。

- **SPEC-V6-02-R5（真实 Rust WASM Worker + `SharedArrayBuffer`/`Atomics` 环形缓冲 + 修复 3 处闭包泄漏，`P1-2`/`FG-05`/`PG-05`）**：
  1. 替换 `crates/forma-platform/src/web/worker.rs:19-20` 的纯 JS `echo`/`sum_u32` `DEFAULT_WORKER_JS` 桩：构建并加载真实 **Rust 编译的 `wasm32` Worker 模块**（`worker_kind == "wasm"`），使计算任务与 `panic_test` 均在独立 Worker 实例内的 Rust WASM 代码执行（验证真实 WASM `trap`/错误隔离传播，不再抛 JS `Error` 假冒）。
  2. 在 `crossOriginIsolated && SharedArrayBuffer` 就绪（COOP/COEP Pass 1b）时，Worker 通信与取消 **MUST** 走 **`SharedArrayBuffer` + `Atomics` 无锁环形缓冲** 与协作式原子取消标志（`cancel()` 优先设置原子取消位等待协作退出，仅在超时后才调用 `slot.terminate()` 作为兜底硬杀，不再默认硬杀重建）。
  3. 明确 `JobOutcome::wait()` 契约（`crates/forma-runtime/src/compute.rs:155-158`）：无 `atomics` 环境下不得静默伪装为阻塞等待——通过显式 `wait_mode` / `WorkerComputeCapabilities` 标记（`"atomics-ring"` vs `"async-poll"`）并在无 `atomics` 时返回或文档化非阻塞结果。
  4. 彻底修复全部 **3 处 `Closure::once_into_js` 泄漏点**（共 5 个闭包）：
     - `crates/forma-platform/src/web/worker.rs:496`（超时取消后未回收的 `on_to`）；
     - `crates/forma-platform/src/web/canvas.rs:434,443`（`JsPromiseFuture` 的 `on_ok`/`on_er` 未结算或仅走其一导致的另一侧泄漏）；
     - `crates/forma-platform/src/web/canvas.rs:810,816`（`hook_lost` 的 `on_lost`/`on_er` 在设备未丢失时永久泄漏）。
     统一改为可析构的 `Rc<RefCell<Option<Closure<...>>>>`（或在 `Drop` / 结算分支显式置 `None` 释放 WASM 闭包槽位），并提供 `closure_live_count` 计量断言连续 100 次任务取消/结算后增量为 `0`。

- **SPEC-V6-02-R6（`BoundedImageCache` 超限拒插与 `ShelfAtlasPacker` LRU，`P1-2`/`PG-05`）**：
  1. `BoundedImageCache::insert`（`crates/forma-platform/src/web/scene_gpu.rs:447`）**MUST** 与 `forma_render::cache::ByteBudgetLru::insert_with_bytes` 语义对齐：若 `max_bytes == 0 || bytes > max_bytes`，**MUST** 先移除同 `key` 旧值（若有）并直接拒绝插入，**绝不得驱逐任何其他健康缓存条目，也不得把超限条目插入 `entries`**（返回 `rejected` 信息或空 `entries` 且 `total_bytes() == 0`）。
  2. `ShelfAtlasPacker`（`crates/forma-platform/src/web/scene_gpu.rs:311-375`）**MUST** 引入条目级/行级 **LRU 驱逐与槽位复用机制**，替代满页即全盘 `reset()` 清空策略：记录最近使用帧号（`last_used_frame`），满页时优先回收最久未使用且非当前帧锁定的字形槽位（保持 `<= MAX_GLYPH_SLOTS` 且仅在整页全为当前帧活字形时才触发整页兜底），避免 CJK 滚动时逐帧全图集抖动重传。

---

## 3. 产物（Deliverables）

1. `crates/forma-render/src/gpu_window.rs` & `crates/forma-render/src/gpu.rs`：`GpuWindowBackend` 接通 `ExternalTextureTable` / `ExternalTexturePipeline` / `WideColorPipeline`、非 Apple HDR/P3 动态协商、墓碑自动回收。
2. `crates/forma-platform/src/ios/ffi.rs`：真实 `currentPotentialEDRHeadroom` 查询。
3. `crates/forma-platform/src/web/{canvas.rs,scene_gpu.rs,worker.rs}` & `crates/forma-runtime/src/compute.rs`：回退修复、`damage`/`BackdropBlur`/`WideRect`（含显式能力遥测）、Rust WASM Worker + `SharedArrayBuffer`/`Atomics` 环形缓冲、修复 3 处闭包泄漏、`BoundedImageCache` 超限拒插、`ShelfAtlasPacker` LRU。
4. `examples/forma-shell-web-demo` & `scripts/check-web-e2e.sh` & `.github/workflows/{ci,platform-matrix}.yml`：压减 `full_demo` 至 `<= 1,228,800 B`（`gzip-9`）、归档 `target/wasm-size-report.json` 制品、升级 Pass 1/1b/2 CDP 断言。
5. `docs/acceptance/wave-49-gate-log.md`：机检验收输出（含 `full_demo` / `web_slim` 双预算 JSON 快照与双端 GPU 测试结果）。

---

## 4. 可证伪机检验收标准（Acceptance Criteria）

- **SPEC-V6-02-AC1（`P0-1`/`FG-01`/`IC-01`/`T4-03`）**：`cargo test -p forma-render --features gpu -- external_texture wide_color gpu_window --nocapture` 退出码 `0`，断言：① 真实 `GpuWindowBackend` 渲染外部纹理与 `SceneItem::WideRect` 时 `read_pixels_calls == 0`、`encoded_ext_textures >= 1`、`encoded_wide_rects >= 1`；② 支持 `Rgba16Float` 的适配器选中 `Rgba16Float`（不再硬编码 `Rgba8Unorm`）；③ `ExternalTextureTable` 在活体 `<= 256` 下连续创建/注销 `2,048` 次不报槽位耗尽，且被回收槽位的旧代际 ID 仍返回 `Err(FormaError::StaleNode)`。
- **SPEC-V6-02-AC2（非 Apple 协商 + iOS EDR）**：`cargo test -p forma-render --features gpu -- color_space_negotiation` 退出码 `0`（验证非 Apple 目标上 `caps` 含 `Rgba16Float` 时不再强制降为 `SdrSrgb`）；`cargo check -p forma-platform --target aarch64-apple-ios` 退出码 `0` 且 `grep -n "currentPotentialEDRHeadroom\|potentialEDRHeadroom" crates/forma-platform/src/ios/ffi.rs` 命中 `>= 1` 次。
- **SPEC-V6-02-AC3（`P0-4`/`IC-04`）**：`cargo test -p forma-platform --target wasm32-unknown-unknown`（或 `wasm-bindgen-test` / 宿主逻辑单测）与 `bash scripts/check-web-e2e.sh` 退出码 `0`；注入 WebGPU 初始化失败与 `WEBGL_lose_context` 时断言成功自动回退到 WebGL2/Canvas2D（零永久 `dev.lost` 锁死），且先投递 `CpuPixels` 不再阻断后续 `negotiate_backend()`。
- **SPEC-V6-02-AC4（`P0-4`/`FG-02`）**：`bash scripts/check-web-e2e.sh` CDP Pass 1/Pass 2 JSON 断言：① `dirty_rects_honored >= 1`（`damage` 真实生效）；② `backdrop_blur_mode == "kawase"` 或（受限层级下）`backdrop_blur_fallbacks >= 1` 且显式上报能力遥测；③ `wide_color_mode` 明确区分 `"hdr-p3"` 与 `"srgb8-clamped"` 且后者 `wide_color_clamped >= 1`；④ `cargo test -p forma-platform -- web_scene_gpu` 退出码 `0`。
- **SPEC-V6-02-AC5（`P0-4`/`ADR-026` 体积与制品归档）**：`bash scripts/check-web-e2e.sh` 生成 `target/wasm-size-report.json`，机检 `jq -e '(.full_demo.total_gz9 | type == "number") and (.web_slim.total_gz9 | type == "number") and .full_demo.total_gz9 <= 1228800 and .web_slim.total_gz9 <= 1192755' target/wasm-size-report.json` 退出码 `0`（较天花板 `1,258,291 B` 恢复 `>= 29,491 B (28.80 KiB)` 余量；`30 KiB = 30,720 B` 参考 `1,227,571 B`）；且 `grep -n "wasm-size-report.json" .github/workflows/ci.yml .github/workflows/platform-matrix.yml` 均命中 `upload-artifact` 归档步骤。
- **SPEC-V6-02-AC6（`P1-2`/`FG-05` Worker 与闭包零泄漏）**：`bash scripts/check-web-e2e.sh` Pass 1b 断言：① `worker_kind == "wasm"` 且 `panic_test` 触发真实 Rust WASM trap 隔离并恢复服务；② `shared_memory` 冒烟验证 `Atomics.load/store` 与零拷贝 `SharedArrayBuffer` 环形缓冲字节往返；③ 协作式取消成功（`cancel_mode == "cooperative"`）且连续 `100` 次取消/结算后 `closure_live_count` 增量 `== 0`；④ `! grep -rn "Closure::once_into_js" crates/forma-platform/src/web/{worker,canvas}.rs` 退出码 `0`。
- **SPEC-V6-02-AC7（缓存拒插与图集 LRU）**：`cargo test -p forma-platform -- bounded_image_cache shelf_atlas_lru` 退出码 `0`，断言：① `BoundedImageCache::insert` 传入 `bytes = max_bytes + 1` 时 `len() == 0` 且不驱逐此前健康条目；② `ShelfAtlasPacker` 在插入超出单页但非同帧活体的 CJK 字形集合时触发 LRU 局部槽位复用，`full_page_resets == 0` 且当前帧活体槽位完好无覆写。
- **SPEC-V6-02-AC8（全仓退出门禁）**：`cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo test -p forma-render --features gpu && cargo test -p forma-platform --features gpu && cargo build -p forma-platform --target wasm32-unknown-unknown && cargo run -q -p forma-cli -- arch-lint` 在 macOS（Metal）与 Podman Linux（Lavapipe）双端退出码 `0`。

---

## 5. 非目标与 ADR 边界（Non-Goals / ADR Boundaries）

- **严禁放宽 `ADR-026` 天花板**：`full_demo` 天花板永久锁定 `1,258,291 B`（`gzip-9`），本规格只能做减法/拆包恢复余量，不得修改 `MAX_GZ_BYTES`。
- **不改 `forma-kernel` 内核边界（`ADR-018`）**：`forma-kernel` 保持 `no_std + alloc`、零外依、`11,693 < 15,000` LOC；所有 GPU/Worker/WASM 改动均限定在 L1 `forma-render`、L3 `forma-runtime`/`forma-platform` 与 `examples/forma-shell-web-demo`。
- **不引入未登记外部 Cargo 依赖**：Web WASM Worker 与 `SharedArrayBuffer` 通信复用既有 `wasm-bindgen`/`js-sys`/`web-sys` 绑定（任何新 feature 均须保持 `wasm32` 体积受控且不得引入 `Cargo.toml` 新 crate）；如需新建独立 Rust worker crate，必须先更新 `docs/design/DEPENDENCY-REGISTRY.md` 并走 ADR，本规格优先复用 `forma-shell-web-demo` / `forma-platform` 既有编译单元导出 worker entry，避免新增 Cargo crate。
- **保持 `ADR-025` v1 API 兼容**：公开 `GpuWindowBackend`、`WebGpuCanvasTarget`、`BoundedImageCache`、`ShelfAtlasPacker` 签名如变更行为（如超限拒插），须保留兼容返回类型或提供清晰文档说明；不删除已有 `GpuSurfaceSource` 枚举变体以免破坏下游 `match`。
- **不含鸿蒙 OHOS Vulkan 交换链（`PG-03`/`IC-03`）**：HarmonyOS `OhosNativeWindow` 需 OHOS NDK/自托管 runner，归属后续独立规格，不在 Wave 49 范围内。
