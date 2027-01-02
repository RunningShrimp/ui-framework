# Wave 49: Desktop `GpuWindowBackend` External Textures/HDR & Web Pipeline Hardening Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在真实桌面窗口 `GpuWindowBackend` 接通 `ExternalTextureTable`、`WideColorPipeline` 与 HDR/P3 动态协商（修复 `T4-03` Linux `L1-FakeGreen`、`P0-1`/`FG-01`/`IC-01`），补齐 iOS EDR 真实查询与墓碑自动回收；同时修复 Web `negotiate_backend` 回退锁死（`IC-04`）、补齐 `SceneDirect` 脏区/`BackdropBlur`/`WideRect`（`FG-02`/`PG-05`）、压减 `full_demo` 至 `<= 1,228,800 B` 并归档 CI 体积 JSON（`P0-4`），升级为真实 Rust WASM Worker + `SharedArrayBuffer`/`Atomics` 环形缓冲并消除 3 处 `Closure::once_into_js` 泄漏与图集/图片缓存缺陷（`P1-2`/`FG-05`）。

**Architecture:** 桌面端直接复用 `crates/forma-render/src/gpu.rs` 既有的 `ExternalTextureTable`、`ExternalTexturePipeline` 与 `WideColorPipeline` 挂载到 `GpuWindowBackend`，以单调 `retired_floor_generation` 安全回收墓碑；Web 端修正协商状态机、复用同一 WASM 编译单元导出 Worker 入口并通过 `SharedArrayBuffer`+`Atomics` 环形缓冲通信，统一用 `Option<Closure<...>>` 托管一次性回调。严格保持 `11` 核心 crate、`0` 未登记新 crate 与 `ADR-026` `1,258,291 B` 硬天花板。

**Tech Stack:** Rust 2024、`wgpu 29`、`vello 0.9`、`wasm-bindgen 0.2`、`js-sys 0.3`、`web-sys 0.3`、`wasm-opt`（binaryen `version_134.a`）、headless Chrome CDP、Metal / Lavapipe。

**Spec:** `docs/sdd/v6/SPEC-V6-02-GPU-WINDOW-EXT-TEXTURES-HDR-AND-WEB-PIPELINE.md`

## Global Constraints

- 基线锚点：`main c6825fc` / `dev dc62f18`；核心 `crates/` 严格锁定为 **11**（`ADR-018`）；`forma-kernel` = `11,693 < 15,000` LOC（零外依、`no_std + alloc`）；`AGENTS.md` = `2,841 <= 3,000` 字符。
- 全仓 `unsafe_code = deny`（仅 `ffi.rs`/`gpu_window.rs` 单点豁免且 4 行内必带 `// SAFETY:`）；库代码零 `unwrap`/`expect`；错误统一 `forma_kernel::FormaError`；扁平 Rust API（禁 `<'a>` 借用返回）。
- **严禁放宽 `ADR-026` `full_demo` 天花板 `1,258,291 B`（`gzip-9`）**；本波次内控目标 **`<= 1,228,800 B`**（恢复 `>= 29,491 B (28.80 KiB)` 余量；`30 KiB = 30,720 B` 参考 `1,227,571 B`）。
- 零新增未登记 Cargo crate / 外依（Worker 入口复用既有 WASM 产物）；保持 `ADR-025` v1 `GpuSurfaceSource` 枚举变体兼容。
- 完整覆盖审计 ID：`P0-1`、`P0-4`、`P1-2`、`FG-01`、`FG-02`、`FG-05`、`IC-01`、`IC-04`、`PG-05`、`T4-03`（Linux `L1-FakeGreen`）。

## Review Focus

1. **墓碑自动回收破坏代际防复活保证**：若直接删除最老墓碑而不抬升最小合法代际水位，已被注销的 `(index, gen=1)` 可能被旧句柄复活并误绑到新纹理；必须用 `retired_floor_generation`（按被回收索引历史最高 `gen` 单调提升）拒绝所有 `gen <= floor` 的陈旧 ID（固定在 Task 1）。
2. **非 Apple HDR 协商在不支持 `Rgba16Float` 的软光栅/旧驱动上崩溃**：`gpu_window.rs` 移除 `SdrSrgb` 硬钳制后，必须同时核查 `caps.formats` 与 `adapter.get_texture_format_features` 的可渲染+可滤波标志，缺失时回退 `Rgba8Unorm` 而不是创建非法纹理/管线（固定在 Task 2）。
3. **Web `negotiate_backend` 在 `CpuPixels` 先到达时错误锁死或误报 `context_loss`**：WebGPU 初始化抛错后继续回退 WebGL2/Canvas2D 不得把 `context_loss` 置为丢失；`dev.lost` 只在 WebGPU 已成功激活后触发恢复与降级，且 `CpuPixels` 不得阻断后续 `negotiate_backend()`（固定在 Task 3）。
4. **`ShelfAtlasPacker` LRU 误覆写同一帧仍在引用的字形槽位**：CJK 长句单帧字形密集时，驱逐必须跳过 `last_used_frame == current_frame` 的槽位，仅在整页全为当前帧活体槽位时才走兜底重置，绝不能在帧内撕裂字形（固定在 Task 5）。
5. **Web Worker `SharedArrayBuffer` 环形缓冲在跨线程取消/trap 后的半写状态与闭包析构顺序**：JS/WASM 销毁 Worker 或收到超时前须先将 `Option<Closure<...>>` 从 `Slot` 取出并确保不再被 `removeEventListener` 后挂起触发，防止 `recursive use of an object` 或内存泄漏（固定在 Task 6）。

---

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `crates/forma-render/src/gpu.rs` | `ExternalTextureTable` 墓碑自动回收 + `retired_floor_generation` 防复活水位；导出 `pub(crate)` 供 `gpu_window.rs` 复用 |
| Modify | `crates/forma-render/src/gpu_window.rs` | 接入 `ExternalTextureTable`/`ExternalTexturePipeline`/`WideColorPipeline`、非 Apple HDR/P3 动态协商、计入 `gpu_memory_bytes()`、明确 `WebCanvas` 路由文档 |
| Modify | `crates/forma-platform/src/ios/ffi.rs` | `screen_gpu_config()` 实查 `currentPotentialEDRHeadroom`（含 `respondsToSelector:` 守卫） |
| Modify | `crates/forma-platform/src/web/canvas.rs` | 修复 `negotiate_backend` `Err` 回退与 `CpuPixels` 锁死；消费 `damage`；上报 blur/wide 遥测；消除 `canvas.rs:434,443,810,816` 闭包泄漏 |
| Modify | `crates/forma-platform/src/web/scene_gpu.rs` | `BackdropBlur` 双 pass/Dual-Kawase（或受限层级显式 fallback 计数）；`WideRect` 宽色域/量化遥测；`BoundedImageCache::insert` 超限拒插；`ShelfAtlasPacker` 帧级 LRU |
| Modify | `crates/forma-platform/src/web/worker.rs`, `crates/forma-runtime/src/compute.rs` | 真实 Rust WASM Worker + `SharedArrayBuffer`/`Atomics` 环形缓冲 + 协作取消 + 修复 `worker.rs:496` 闭包泄漏 + 显式 `wait_mode` |
| Modify | `examples/forma-shell-web-demo/`, `scripts/check-web-e2e.sh`, `.github/workflows/{ci,platform-matrix}.yml` | 压减 `full_demo` 至 `<= 1,228,800 B`（`gzip-9`），CI 归档 `target/wasm-size-report.json`，升级 Pass 1/1b/2 CDP 断言 |
| Create | `docs/acceptance/wave-49-gate-log.md` | 记录 AC1..AC8 双端（macOS Metal + Podman Lavapipe + Chrome CDP）实测输出 |

---

### Task 1: Add Generation-Safe Tombstone Auto-Reclaim to `ExternalTextureTable` (`SPEC-V6-02-R2`, `P0-1`, `T4-03`)

**Files:**
- Modify: `crates/forma-render/src/gpu.rs:25,83-195`
- Test: `crates/forma-render/src/gpu.rs`（`#[cfg(test)] mod tests`）

**Interfaces:**
- Consumes: 既有 `ExternalTextureTable`、`MAX_EXTERNAL_TEXTURES = 256`、`MAX_EXTERNAL_TEXTURE_SLOTS = 1024`、`FormaError::StaleNode`
- Produces: 带 `retired_floor_generation: u32` 与墓碑回收逻辑（`reclaim_oldest_tombstones_if_needed`）的 `ExternalTextureTable`；`lookup_status`/`precheck_register` 同步拒绝 `view_id.generation <= self.retired_floor_generation`

**Deliverables (产物):**
- 支持 `>= 2,048` 轮创建/注销不撞满 `1024` 上限且防复活的 `ExternalTextureTable`
- 覆盖防复活水位、并发活体 `<= 256` 上限与墓碑回收的单元测试

**Acceptance Criteria (验收标准):**
- `cargo test -p forma-render --features gpu -- external_texture_table_reclaims_tombstones` 退出码 `0`

- [ ] **Step 1: Write failing unit test `external_texture_table_reclaims_tombstones_without_resurrection`**

循环执行 `2,048` 轮：使用单调递增 `index = i`、`generation = i + 1`（或固定窗口活体 `<= 256`、不断注销最老纹理）注册并注销外部纹理，断言每轮注册均返回 `Ok(())` 且 `table.slots.len() <= 1024`；随后拿已被回收的旧 `(index=1, gen=2)` 再次调用 `lookup_status` 与 `register`，断言均返回 `Err(FormaError::StaleNode)`。

- [ ] **Step 2: Run test to verify RED**

Run: `cargo test -p forma-render --features gpu -- external_texture_table_reclaims_tombstones`
Expected: FAIL（第 `1,025` 个槽位耗尽 `MAX_EXTERNAL_TEXTURE_SLOTS = 1024`）。

- [ ] **Step 3: Implement tombstone auto-reclaim with monotonic `retired_floor_generation` in `crates/forma-render/src/gpu.rs`**

在 `ExternalTextureSlot` 中记录 `retired_seq: u64`（注销时赋全局递增序号）；当新 `index` 插入即将达到 `MAX_EXTERNAL_TEXTURE_SLOTS` 且 `live_count < MAX_EXTERNAL_TEXTURES` 时，按最小 `retired_seq` 批量驱逐最老墓碑槽位（至少腾出 1 槽或 128 槽），并将被驱逐槽位的 `generation` 并入 `retired_floor_generation = retired_floor_generation.max(evicted.generation)`；`lookup_status`/`precheck_register` 中先校验若 `view_id.generation <= self.retired_floor_generation` 且该 `index` 不在 `slots` 内（或被驱逐后新 `gen` 未超水位）则确定性返 `Err(FormaError::StaleNode)`。注意同步更新 `gpu.rs:83-87` 文档注释。

- [ ] **Step 4: Run test to verify GREEN**

Run: `cargo test -p forma-render --features gpu -- external_texture`
Expected: PASS（`0 failed`）。

- [ ] **Step 5: Commit**

```bash
git add crates/forma-render/src/gpu.rs
git commit -m "fix(render): add generation-safe tombstone auto-reclaim to ExternalTextureTable"
```

---

### Task 2: Wire `ExternalTextureTable`, `WideColorPipeline` & Non-Apple HDR Negotiation in `GpuWindowBackend` + Real iOS EDR Query (`SPEC-V6-02-R1`, `P0-1`, `FG-01`, `IC-01`, `T4-03`)

**Files:**
- Modify: `crates/forma-render/src/gpu_window.rs:390-405,1050-1065,1165-1190,1685-1745`（及结构体字段与 `gpu_memory_bytes()`、`register_external_texture` / `unregister_external_texture` 转发方法）
- Modify: `crates/forma-platform/src/ios/ffi.rs:205-225`

**Interfaces:**
- Consumes: Task 1 `ExternalTextureTable`、既有 `ExternalTexturePipeline`、`WideColorPipeline`、`prepare_composite_plan`、`blur.encode_all`、`resolve_apple_gpu_window_config`
- Produces:
  - `GpuWindowBackend`: 新增/复用 `register_external_texture`、`unregister_external_texture`、`offscreen_format(&self) -> wgpu::TextureFormat`、`last_frame_counters`（含 `encoded_ext_textures`、`encoded_wide_rects`）
  - 离屏格式协商辅助 `fn select_offscreen_working_format(adapter: &wgpu::Adapter, pref: ColorSpacePreference, surface_format: wgpu::TextureFormat) -> wgpu::TextureFormat`
  - `ios/ffi.rs`: 真实 `query_screen_supports_edr() -> bool`（带 `respondsToSelector:` 守卫读取 `potentialEDRHeadroom > 1.0`）

**Deliverables (产物):**
- 真实桌面窗口 `GpuWindowBackend` 零拷贝外部纹理 + `WideColorPipeline` + HDR/P3 动态协商接线
- `ios/ffi.rs` 真实 EDR 探测
- 明确记录 `GpuSurfaceSource::WebCanvas` 路由至 `WebGpuCanvasTarget` 的契约说明

**Acceptance Criteria (验收标准):**
- `cargo test -p forma-render --features gpu -- external_texture wide_color gpu_window color_space_negotiation --nocapture` 退出码 `0`
- 断言 `GpuWindowBackend` 渲染外部纹理与 `SceneItem::WideRect` 时 `read_pixels_calls == 0`、`encoded_ext_textures >= 1`、`encoded_wide_rects >= 1`、`Rgba16Float` 分支在适配器支持时生效
- `cargo check -p forma-platform --target aarch64-apple-ios` 退出码 `0`

- [ ] **Step 1: Write failing tests in `crates/forma-render/src/gpu_window.rs`**

1. `gpu_window_renders_external_texture_and_wide_rect_without_readback`：用真实 `GpuWindowBackend`（或共享核心渲染路径 helper `render_frame_to_target`）提交含 `SceneItem::NativeViewSlot`（已注册外部纹理）与 `SceneItem::WideRect` 的帧，断言 `read_pixels_calls == 0`、`encoded_ext_textures >= 1`、`encoded_wide_rects >= 1` 且 `gpu_memory_bytes()` 增加。
2. `color_space_negotiation_selects_rgba16float_on_non_apple_when_supported`：测试 `select_offscreen_working_format` 在 `pref = HdrExtendedLinear` 且能力含可渲染+可滤波 `Rgba16Float` 时返回 `Rgba16Float`，不支持时安全回退 `Rgba8Unorm`。

- [ ] **Step 2: Run tests to verify RED**

Run: `cargo test -p forma-render --features gpu -- gpu_window_renders_external_texture_and_wide_rect_without_readback color_space_negotiation_selects_rgba16float`
Expected: FAIL（`GpuWindowBackend` 当前传 `None, None, None` 且硬编码 `Rgba8Unorm` / 非 Apple 强制 `SdrSrgb`）。

- [ ] **Step 3: Implement wiring in `gpu_window.rs` and real EDR query in `ios/ffi.rs`**

1. 在 `GpuWindowBackend` 初始化/设备重建时创建 `ext_table`、`ext_pipeline` 与 `wide_pipeline`（按协商后的 `offscreen_format` 建管线）；将 `:1702-1731` 的 `Rgba8Unorm, None` 与 `None, None` 替换为真实引用；设备丢失重建时清空并重置 `ext_table`（递增代际或标注重注册需求）。
2. 在 `:1175-1180` 移除 `if cfg!(target_vendor = "apple") { ... } else { SdrSrgb }` 硬钳制，改为基于 `caps.formats` 与 `adapter.get_texture_format_features` 协商（不支持时回退 `SdrSrgb`）。
3. 在 `gpu_window.rs:1055-1060` 保持 `GpuSurfaceSource::WebCanvas` 枚举兼容（`ADR-025`），在错误理由中明确指引 `WebGpuCanvasTarget`。
4. 在 `ios/ffi.rs:220` 通过 `sel!(potentialEDRHeadroom)` + `responds_fn` 守卫读取真实 `CGFloat`（`> 1.0` 则 `true`），保留 `// SAFETY:` 4 行内注释，替换硬编码 `false`。

- [ ] **Step 4: Run covering tests (Metal + Podman Lavapipe) and iOS cross-check**

Run: `cargo test -p forma-render --features gpu -- external_texture wide_color gpu_window color_space_negotiation --nocapture && cargo check -p forma-platform --target aarch64-apple-ios`
Expected: PASS（`0 failed`）。

- [ ] **Step 5: Commit**

```bash
git add crates/forma-render/src/gpu_window.rs crates/forma-platform/src/ios/ffi.rs
git commit -m "feat(render,ios): wire ExternalTextureTable/WideColorPipeline in GpuWindowBackend and query iOS EDR"
```

---

### Task 3: Fix Web `negotiate_backend` Fallback Lockout & Remove `canvas.rs` `Closure::once_into_js` Leaks (`SPEC-V6-02-R3`, `SPEC-V6-02-R5`, `P0-4`, `IC-04`, `PG-05`)

**Files:**
- Modify: `crates/forma-platform/src/web/canvas.rs:425-460,805-830,2375-2435,2525-2585`

**Interfaces:**
- Consumes: `WebGpuPresenter::negotiate`、`WebGl2Presenter::try_attach`、`acquire_canvas_2d`、`ContextLossState`
- Produces:
  - `WebGpuCanvasTarget`: 新增 `last_negotiation_error(&self) -> Option<&str>`、`implicit_canvas2d_from_cpu: bool`（不把未协商时的 `CpuPixels` 永久锁死为 Canvas2D）、允许 WebGPU `Err` 继续回退 WebGL2→Canvas2D、允许 `dev.lost` 后重新协商降级
  - 可析构 `Closure` 托管辅助（替换 `canvas.rs:434,443` `JsPromiseFuture` 与 `canvas.rs:810,816` `hook_lost` 的 4 个 `Closure::once_into_js`）

**Deliverables (产物):**
- 无 `Err` 提前返回锁死、无 `CpuPixels` 永久锁死 Canvas2D 的协商状态机
- `canvas.rs` 零 `Closure::once_into_js`

**Acceptance Criteria (验收标准):**
- `! grep -n "Closure::once_into_js" crates/forma-platform/src/web/canvas.rs` 退出码 `0`
- `cargo test -p forma-platform -- web_canvas_negotiation` 与 `cargo build -p forma-platform --target wasm32-unknown-unknown` 退出码 `0`

- [ ] **Step 1: Write failing host-side state-machine tests `web_canvas_negotiation_falls_back_on_error_and_survives_early_cpu_pixels`**

抽取纯 Rust 决策函数测试 3 个场景：① WebGPU 返 `Err` → 自动尝试 WebGL2 → 若 WebGL2 也 `Err` → 回退 Canvas2D 且不置 `context_loss`；② 尚未 `negotiate_backend` 时先呈现 `CpuPixels` → 仅临时 Canvas2D 显示，随后调用 `negotiate_backend()` 仍能升级至 WebGPU/WebGL2；③ `JsPromiseFuture` 在未 resolve 时被 `Drop` 会释放双方 `Option<Closure<...>>`（计数器归零）。

- [ ] **Step 2: Run tests to verify RED**

Run: `cargo test -p forma-platform -- web_canvas_negotiation`
Expected: FAIL（现行代码遇 `Err` 直接返回并标 `context_loss`，`CpuPixels` 直接把 `backend_impl` 写成 `Canvas2d`）。

- [ ] **Step 3: Implement fallback state machine and owned `Closure` slots in `crates/forma-platform/src/web/canvas.rs`**

1. `:2393-2414`：WebGPU/WebGL2 `Err(e)` 仅记录 `last_negotiation_error = Some(js_value_string(&e))` 并继续 fallthrough 至下一层级；仅在连 Canvas2D 也失败时才标记丢失。
2. `:2534-2538`：在 `Uninitialized` 状态收到 `CpuPixels` 时用临时 Canvas2D 上下文完成呈现但保留可升级标志（不阻断下一次 `negotiate_backend()`）。
3. `JsPromiseFuture`（`:434,443`）与 `hook_lost`（`:810,816`）：改用 `Rc<RefCell<Option<Closure<dyn FnMut(JsValue)>>>>`；任一分支触发后同时将 `on_ok`/`on_er`（或 `on_lost`/`on_er`）置 `None` 释放另一侧闭包；在 `JsPromiseFuture::drop` 与 `WebGpuPresenter::drop` 中清理残留闭包并更新 `closure_live_count` 计数。

- [ ] **Step 4: Run covering tests and `wasm32` build**

Run: `! grep -n "Closure::once_into_js" crates/forma-platform/src/web/canvas.rs && cargo test -p forma-platform -- web_canvas_negotiation && cargo build -p forma-platform --target wasm32-unknown-unknown`
Expected: PASS（`0 failed`）。

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/web/canvas.rs
git commit -m "fix(web): fall back across WebGPU/WebGL2/Canvas2D on Err, avoid CpuPixels lock, drop Closure leaks"
```

---

### Task 4: Honor `SceneDirect` `damage`, `BackdropBlur` & `WideRect` Telemetry + `BoundedImageCache` Oversize Reject & `ShelfAtlasPacker` LRU (`SPEC-V6-02-R4`, `SPEC-V6-02-R6`, `P0-4`, `P1-2`, `FG-02`, `PG-05`)

**Files:**
- Modify: `crates/forma-platform/src/web/scene_gpu.rs:311-375,413-468,1216-1234,1425-1441`
- Modify: `crates/forma-platform/src/web/canvas.rs:2560-2620`（`damage` 传递与遥测导出字段）

**Interfaces:**
- Consumes: Task 3 `WebGpuCanvasTarget` 与 `WebPresentCounters`
- Produces:
  - `WebPresentCounters`: 新增 `dirty_rects_honored: u64`、`backdrop_blur_mode`（`"kawase"` | `"fallback-tint"`）、`backdrop_blur_fallbacks: u64`、`wide_color_mode`（`"hdr-p3"` | `"srgb8-clamped"`）、`wide_color_clamped: u64`
  - `BoundedImageCache::insert`: 遇 `max_bytes == 0 || bytes > max_bytes` 时移除同 `key` 旧值并直接拒绝（绝不驱逐健康项、绝不插入超限项）
  - `ShelfAtlasPacker`: 新增 `begin_frame(&mut self, frame_seq: u64)` 与 `alloc_or_evict_lru(&mut self, cell_w: u16, cell_h: u16) -> Option<AtlasAllocResult>`（追踪 `last_used_frame`、`full_page_resets: u64`，不覆写同帧活体槽位）

**Deliverables (产物):**
- `damage` scissor / 局部重绘、`BackdropBlur` 双 pass 模糊（或受限层级显式 fallback 计数）、`WideRect` 宽色域/量化遥测
- 安全的 `BoundedImageCache` 超限拒插与帧级 `ShelfAtlasPacker` LRU

**Acceptance Criteria (验收标准):**
- `cargo test -p forma-platform -- web_scene_gpu bounded_image_cache shelf_atlas_lru` 退出码 `0`
- 断言超限单图插入后 `len() == 0` 且健康条目未被误删；CJK 多帧槽位复用下 `full_page_resets == 0`

- [ ] **Step 1: Write failing unit tests in `crates/forma-platform/src/web/scene_gpu.rs`**

1. `bounded_image_cache_rejects_oversize_without_evicting_healthy_entries`：缓存容量 `1024 B`，先插入 `256 B` 健康条目 `k1`，再插入 `1025 B` 超限条目 `k2`，断言 `k1` 仍在、`k2` 不在且 `total_bytes() == 256`；在空缓存插入 `1025 B` 断言 `len() == 0`、`total_bytes() == 0`。
2. `shelf_atlas_lru_reuses_stale_slots_without_full_page_reset`：连续多帧分配超过单页容量但每帧活体 `< 50%` 的 CJK 字形尺寸，断言触发 LRU 复用、不覆写当帧活体槽位、且 `full_page_resets == 0`；单帧活体超出整页时安全触发兜底。
3. `web_scene_gpu_tracks_damage_backdrop_blur_and_wide_rect_telemetry`：编码含 `BackdropBlur` 与 `WideRect` 的帧，断言在不支持 Kawase / HDR 的模式下显式递增 `backdrop_blur_fallbacks >= 1` 与 `wide_color_clamped >= 1`；支持模式下编码模糊 pass 与 P3 色彩指令；传入局部 `damage` 时递增 `dirty_rects_honored >= 1`。

- [ ] **Step 2: Run tests to verify RED**

Run: `cargo test -p forma-platform -- bounded_image_cache shelf_atlas_lru web_scene_gpu`
Expected: FAIL（现行 `insert` 会清空并强插超限项，`ShelfAtlasPacker` 无 LRU，`SceneDirect` 用 `..` 丢弃 `damage`）。

- [ ] **Step 3: Implement `damage`, `BackdropBlur`/`WideRect` paths & telemetry, `BoundedImageCache` guard, and `ShelfAtlasPacker` LRU**

1. `canvas.rs:2562-2566` 解构 `damage` 并在 WebGPU/WebGL2 `render_pass` 中设置 scissor rect 限制重绘区域，同时递增 `counters.dirty_rects_honored`。
2. `scene_gpu.rs:1216-1234` 在 WebGPU/WebGL2 float-renderable 可用时编码双 pass/Dual-Kawase 离屏模糊，否则走半透明圆角回退并递增 `backdrop_blur_fallbacks` 置 `"fallback-tint"`；`:1425-1441` 若画布色彩空间已协商 P3/HDR 则保留浮点线性色，否则量化并递增 `wide_color_clamped` 置 `"srgb8-clamped"`。
3. `scene_gpu.rs:447` 参照 `crates/forma-render/src/cache.rs:94` 在循环驱逐前加入 `if self.max_bytes == 0 || bytes > self.max_bytes` 提前返回逻辑。
4. `scene_gpu.rs:311-375` 为已分配槽位表记录 `(rect, last_used_frame)`，分配失败时按最老 `last_used_frame < current_frame` 查找可容纳 `(cell_w, cell_h)` 的槽位进行原地复用；仅全部不可驱逐时才执行 `reset()` 并递增 `full_page_resets`。

- [ ] **Step 4: Run covering tests to verify GREEN**

Run: `cargo test -p forma-platform -- bounded_image_cache shelf_atlas_lru web_scene_gpu`
Expected: PASS（`0 failed`）。

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/web/scene_gpu.rs crates/forma-platform/src/web/canvas.rs
git commit -m "fix(web): honor SceneDirect damage/blur/wide telemetry, reject oversize cache items, add atlas LRU"
```

---

### Task 5: Upgrade to Real Rust WASM Worker + `SharedArrayBuffer`/`Atomics` Ring Buffer & Fix `worker.rs:496` Leak (`SPEC-V6-02-R5`, `P1-2`, `FG-05`, `PG-05`)

**Files:**
- Modify: `crates/forma-platform/src/web/worker.rs:1-120,485-550`
- Modify: `crates/forma-runtime/src/compute.rs:140-175`（明确 `wait_mode` 与无 `atomics` 行为）
- Modify: `examples/forma-shell-web-demo/src/lib.rs`（导出供 Worker 加载的 Rust WASM 计算入口 `forma_worker_dispatch`，避免新建未登记 Cargo crate）

**Interfaces:**
- Consumes: 既有 `WorkerComputePool`、`WorkerTransport`、`check_shared_memory_ready`
- Produces:
  - `worker.rs`: 真实 Rust WASM Worker 引导脚本（实例化同一 WASM 模块并调用 `forma_worker_dispatch`），`worker_kind() -> &'static str`（`"wasm"`）；`SharedArrayBuffer` + `Atomics` 环形缓冲（control header：`head`/`tail`/`cancel_flags`/`trap_code`）；协作式取消（优先置原子取消位，仅超时兜底 `slot.terminate()`）；可释放 `on_to` `Option<Closure<...>>`（零 `Closure::once_into_js`）
  - `compute.rs`: `JobHandle::wait_mode(&self) -> WaitMode`（`AtomicsBlocking` | `AsyncPollOnly`）

**Deliverables (产物):**
- 执行真实 Rust WASM 函数（含真实 WASM trap 隔离）的浏览器 Worker
- COOP/COEP 下的 `SharedArrayBuffer` + `Atomics` 环形缓冲与协作取消
- `worker.rs` 零 `Closure::once_into_js` 与 `closure_live_count` 计量钩子

**Acceptance Criteria (验收标准):**
- `! grep -n "Closure::once_into_js" crates/forma-platform/src/web/worker.rs` 退出码 `0`
- `cargo test -p forma-runtime -- compute` 退出码 `0`
- `cargo build -p forma-platform --target wasm32-unknown-unknown` 与 `cargo build -p forma-shell-web-demo --target wasm32-unknown-unknown --profile release-small` 退出码 `0`

- [ ] **Step 1: Write failing unit tests for ring-buffer protocol, cooperative cancel & `wait_mode`**

在 `forma-runtime` 与 `forma-platform/src/web/worker.rs`（宿主 `cfg(test)` 模块）添加：
1. `compute_wait_mode_reports_async_poll_without_atomics`：断言非 `atomics` 目标不静默假装阻塞等待，而是返回 `WaitMode::AsyncPollOnly`。
2. `worker_ring_buffer_roundtrip_and_cooperative_cancel`：对纯 Rust 环形缓冲编解码器（`encode_job_frame`/`decode_job_frame`/原子取消位/满环拒绝）验证往返零拷贝语义、取消位生效与越界拒绝。

- [ ] **Step 2: Run tests to verify RED**

Run: `cargo test -p forma-runtime -- compute_wait_mode && cargo test -p forma-platform -- worker_ring_buffer`
Expected: FAIL（`WaitMode` 与环形缓冲编解码器尚未实现）。

- [ ] **Step 3: Implement Rust WASM worker entrypoint, `Atomics` ring buffer & owned timeout closure**

1. 在 `forma-shell-web-demo`（并通过 `worker.rs` 统一协议调用）导出 `forma_worker_dispatch(op, payload)` 处理 `echo`、`sum_u32` 与真实 Rust `panic_test`（`panic!` 经 `wasm32` trap 捕获隔离，外层 Worker JS 报告 `kind: 'wasm-trap'` 且不拖死主线程）。
2. 在 `worker.rs` 中将 `DEFAULT_WORKER_JS` 改为仅做模块实例化与 `SharedArrayBuffer`/`Atomics` 环形缓冲轮询的薄加载器（严禁再把 `echo`/`sum_u32` 业务写在 JS 中）；`cancel()` 先写 `Atomics.store(cancel_flag, 1)`，仅在宽限超时后才 `slot.terminate()`。
3. 修复 `worker.rs:496`：将 `on_to` 改为存入 `TimerSlot`/`Rc<RefCell<Option<Closure<...>>>>`，无论任务先完成、先取消还是先超时，均显式 `take()` 释放并递减 `closure_live_count`。

- [ ] **Step 4: Run covering tests and `wasm32` builds**

Run: `! grep -n "Closure::once_into_js" crates/forma-platform/src/web/worker.rs && cargo test -p forma-runtime -- compute && cargo test -p forma-platform -- worker_ring_buffer && cargo build -p forma-platform --target wasm32-unknown-unknown && cargo build -p forma-shell-web-demo --target wasm32-unknown-unknown --profile release-small`
Expected: PASS（`0 failed`）。

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/web/worker.rs crates/forma-runtime/src/compute.rs examples/forma-shell-web-demo/src/lib.rs
git commit -m "feat(web): replace JS worker stub with Rust WASM + Atomics ring buffer and drop Closure leak"
```

---

### Task 6: Reclaim `>= 29,491 B (28.80 KiB)` `full_demo` WASM Headroom, Archive Size JSON in CI & Run Full CDP + Dual-OS Gate (`SPEC-V6-02-R4`, `AC3..AC8`, `P0-4`, `P1-2`)

**Files:**
- Modify: `examples/forma-shell-web-demo/Cargo.toml`（及 `examples/forma-shell-web-demo/src/` 中非必须进 `full_demo` 的冗余演示符号/特性精简，严禁删减核心 E2E 功能）
- Modify: `scripts/check-web-e2e.sh`（补充 Pass 1/1b/2 断言：`dirty_rects_honored >= 1`、`backdrop_blur_mode`/`fallbacks`、`wide_color_mode`/`clamped`、`worker_kind == "wasm"`、`cancel_mode == "cooperative"`、`closure_live_count` 增量 `== 0`，并强制 `.full_demo.total_gz9 <= 1228800`）
- Modify: `.github/workflows/ci.yml:395-470`, `.github/workflows/platform-matrix.yml:441-575`（用 `actions/upload-artifact@v4` 归档 `target/wasm-size-report.json`）
- Create: `docs/acceptance/wave-49-gate-log.md`

**Interfaces:**
- Consumes: Tasks 1–5 全部产物与 `ADR-026` `1,258,291 B` / `1,192,755 B` 天花板（**严禁放宽**）
- Produces: `target/wasm-size-report.json`（含 `.full_demo.total_gz9 <= 1228800`、`.web_slim.total_gz9 <= 1192755`）、CI 制品归档配置与 `docs/acceptance/wave-49-gate-log.md`

**Deliverables (产物):**
- `full_demo` 恢复 `>= 29,491 B (28.80 KiB)` 余量（`30 KiB = 30,720 B` 参考 `1,227,571 B`）并消除文档快照漂移
- 覆盖 `FG-02`/`FG-05`/`IC-04` 的实测 Chrome CDP 门禁
- `docs/acceptance/wave-49-gate-log.md` 双端实测日志

**Acceptance Criteria (验收标准):**
- `bash scripts/check-web-e2e.sh` 退出码 `0`
- `jq -e '(.full_demo.total_gz9 | type == "number") and (.web_slim.total_gz9 | type == "number") and .full_demo.total_gz9 <= 1228800 and .web_slim.total_gz9 <= 1192755' target/wasm-size-report.json` 退出码 `0`
- `grep -n "wasm-size-report.json" .github/workflows/ci.yml .github/workflows/platform-matrix.yml` 均命中 `upload-artifact` 归档
- `AC8` 双端（macOS Metal + Podman Linux Lavapipe）全绿

- [ ] **Step 1: Measure current baseline `target/wasm-size-report.json` (RED)**

Run: `bash scripts/check-web-e2e.sh && jq '{web_slim_total_gz9: .web_slim.total_gz9, full_demo_total_gz9: .full_demo.total_gz9}' target/wasm-size-report.json`
Expected: 基线 `.full_demo.total_gz9` 高于 `1,228,800 B`（接近 `1,255,781`–`1,258,035 B`），新 CDP 字段（`worker_kind == "wasm"`、`dirty_rects_honored >= 1`）尚未断言。

- [ ] **Step 2: Profile top WASM contributors and reclaim `>= 29,491 B (28.80 KiB)` (`.full_demo.total_gz9 <= 1,228,800 B`; `30 KiB` ref `1,227,571 B`)**

使用 `wasm-opt`/`twiggy` 或按符号段分析 `forma_shell_web_demo.wasm`，精简非必需的格式化/调试/重复路径（严禁修改 `MAX_GZ_BYTES=1258291`、严禁剥离 `SceneDirect` 或 Worker 测试断言）。优先复用现有 `forma-platform` 精简策略（如剔除多余 panic 格式化字符串、避免单态化膨胀、校验 `release-small` `opt-level = "z"` + `lto = "fat"`）。

- [ ] **Step 3: Update `scripts/check-web-e2e.sh` CDP assertions & upload `target/wasm-size-report.json` in CI**

1. 在 `scripts/check-web-e2e.sh` 中增加内控阈值校验 `.full_demo.total_gz9 <= 1228800` 及 Pass 1/1b/2 断言（含 `WEBGL_lose_context` 注入恢复、100 次取消/结算 `closure_live_count` 增量 `== 0`、`worker_kind == "wasm"`、`dirty_rects_honored >= 1`、blur/wide 遥测）。
2. 在 `.github/workflows/ci.yml` `web-cdp-smoke` 和 `platform-matrix.yml` `web-cdp` 末尾添加 `actions/upload-artifact@v4`（`if: always()`，`if-no-files-found: error`）归档 `target/wasm-size-report.json`。

- [ ] **Step 4: Run full Web CDP gate + Dual-OS exit gate & write `docs/acceptance/wave-49-gate-log.md`**

Run: `bash scripts/check-web-e2e.sh && jq -e '(.full_demo.total_gz9 | type == "number") and (.web_slim.total_gz9 | type == "number") and .full_demo.total_gz9 <= 1228800 and .web_slim.total_gz9 <= 1192755' target/wasm-size-report.json && actionlint .github/workflows/*.yml && cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo test -p forma-render --features gpu && cargo test -p forma-platform --features gpu && cargo run -q -p forma-cli -- arch-lint`
（在 Podman Linux `docker.io/library/rust:1.99-trixie` 复跑含 Lavapipe GPU 的全套门禁，把实测输出写入 `docs/acceptance/wave-49-gate-log.md`。）
Expected: 全部退出码 `0`。

- [ ] **Step 5: Commit**

```bash
git add examples/forma-shell-web-demo/ scripts/check-web-e2e.sh .github/workflows/ci.yml .github/workflows/platform-matrix.yml docs/acceptance/wave-49-gate-log.md
git commit -m "perf(web,ci): reclaim >=29491 B (28.80 KiB) full_demo WASM headroom, archive size report, enforce CDP parity"
```
