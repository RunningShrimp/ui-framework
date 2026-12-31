# SPEC-V5-06: Web 原生 GPU 光栅、真实零拷贝外部纹理、多 OS 金图矩阵与 DX 超越

> **状态**：Draft · **日期**：2026-12-31 · **波次**：Wave 47（`P2-1..P2-4`）  
> **代码基线**：`main` `91798d6` / 依赖 Wave 42–46  
> **所属 Crate**：`crates/forma-platform/src/web/` · `crates/forma-render/` · `crates/forma-design/` · `crates/forma-text/` · `crates/forma-layout/` · `crates/forma-cli/` · `tests/goldens/`  
> **追踪审计项**：`FG-06`, `IC-06`, `T1` 风险, `T4-RISK-03/05/06/08`, `T5-R1/R4/R6`, 基线 `FG-21`/`FG-22`  
> **关联文档**：[TASK-CHARTER.md](./TASK-CHARTER.md) · [ADR-011](../../adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md) · [ADR-020](../../adr/ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md)

---

## 1. 现状审计（Grounded at `91798d6`）

- **Web `CpuPixels` 瓶颈（基线 `FG-21`/`FG-22` `OPEN`）**：`web/canvas.rs:1406` 无条件拒绝 `SceneDirect`，无 `wasm32` GPU 矢量/字形图集光栅器；`wasm32` 无 Web Worker `ComputePool`；真实 `-O1` WASM 包体仅余约 `+3,238 B` 余量（`1,255,053 / 1,258,291 B`），缺乏 CI 体积趋势跟踪。
- **外部纹理假零拷贝与 `WideColor` 孤岛（`FG-06`/`IC-06`）**：`gpu.rs:1329-1348` `register_external_texture_import` 仅自增计数器未保留/绑定/合成 `wgpu::Texture`；`WideColor` 在 `forma-design` 外零消费，无法穿透 `Rgba8Unorm`。
- **渲染器性能与一致性短板**：`CPU_GPU_SCENES` 缺 `BackdropBlur`/HDR/P3/DPR>1；`deterministic_atlas` 仅 CPU 可选且未接 GPU；`active_atlas_map` 缺 LRU 上限；`damage_offscreen` 在 `on_resize` 后残留；`ImageBlobCache` patchless 帧全量失效；金图基线仅锚定 `macos-aarch64` 7 张；缺 `ttff_ms` 与峰值 RSS CI 门禁；`asan-lsan` 排除 `--features gpu`。
- **文本/交互/热重载代差**：无跨应用出站拖拽；缺 RGB 子像素 AA、内置 CJK/Arabic/Emoji 字体回退、视觉 BiDi 光标遍历与 ICU/CLDR 格式化；`.fuic` 变更未支持增量热重载（`T5-R4`）。

---

## 2. 规范性需求（Normative Requirements）

- **SPEC-V5-06-R1（Web `wasm32` `SceneDirect` + Web Worker + 包体余量门禁）**：`web/canvas.rs` MUST 实现基于 WebGPU/WebGL2 的 GPU 矢量与字形图集管线以接受 `PresentFrame::SceneDirect`（消除每帧 `CpuPixels` 全屏上传）；为 `wasm32` 提供基于 Web Worker 的异步 `ComputePool` 实现；CI MUST 记录 raw/gzip WASM 体积趋势并强制 `< 1,258,291 B` 且余量 `>= 65,536 B`（或通过 ADR 调整独立字体分包后重定预算）。
- **SPEC-V5-06-R2（真实外部纹理零拷贝合成 + `WideColor` 穿透 + 渲染器打磨）**：`register_external_texture_import` MUST 保留 `wgpu::Texture`、生成 bind group 并在合成 pass 中真实绘制，附硬件/软件 GPU 零 CPU 回读测试；将 `WideColor` 穿透至 `SceneItem`、Forma 着色器与 `Rgba16Float` 离屏目标；将 `deterministic_atlas` 接入 GPU 并将 `active_atlas_map` 改为有界 LRU；修复 `on_resize` 残留 `damage_offscreen` 与 `ImageBlobCache` patchless 全量失效悬崖；消除 `overlay_pool.clone()` 热路径拷贝。
- **SPEC-V5-06-R3（多 OS 黄金像素矩阵 + `ttff_ms`/RSS 门禁 + GPU ASan/LSan）**：`tests/goldens/manifest.json` 扩展为多 OS 矩阵（macOS/Windows/Linux Wayland+X11/Web/iOS/Android）并纳入 `BackdropBlur`、DisplayP3/HDR 与 `DPR > 1` 场景；CI 强制校验冷启动 `ttff_ms` 与峰值 RSS 阈值，并启用包含 GPU 路径的 ASan/LSan 检测。
- **SPEC-V5-06-R4（文本、拖拽与 `.fuic` 热重载超越）**：实现桌面三端跨应用出站拖拽（`start_drag`）；接入 RGB 子像素 AA、可分包 CJK/Arabic/Emoji 字体回退、视觉 BiDi 光标左右遍历与 ICU/CLDR 日期/数字/复数格式化；扩展 `forma-cli dev` 热重载支持 `.fuic` 增量热更新且保持运行时状态。

---

## 3. 可证伪机检验收标准（Acceptance Criteria）

- **SPEC-V5-06-AC1**：`web/canvas.rs` 单元测试与 Web CDP E2E 验证 `PresentFrame::SceneDirect` 真实呈现且无每帧 `CpuPixels` 全屏回上传；Web Worker `ComputePool` 执行并行任务并正确传递 panic/取消。
- **SPEC-V5-06-AC2**：`scripts/check-web-e2e.sh` 输出 WASM 体积 JSON 报告并卡死 `gzip-9 <= 1,192,755 B`（`>= 64 KiB` 余量）。
- **SPEC-V5-06-AC3**：`crates/forma-render/src/gpu.rs` 外部纹理测试校验采样像素与导入纹理一致且零 CPU 回读；`grep -rn 'WideColor' crates/forma-render crates/forma-kernel` 命中 `>= 4`。
- **SPEC-V5-06-AC4**：`active_atlas_map` 有界 LRU 压测（10,000 不同字形）内存封顶；`on_resize` 与 patchless 帧不触发全量缓存抖动测试通过。
- **SPEC-V5-06-AC5**：`tests/goldens/manifest.json` 涵盖 `>= 5` OS 基线且 `CPU_GPU_SCENES` 包含 `backdrop_blur`、`wide_color` 与 `dpr_2x`；`forma capture --check` `SSIM >= 0.995`。
- **SPEC-V5-06-AC6**：CI 门禁实际输出并校验 `ttff_ms`、`peak_rss_bytes`；`asan-lsan` job 启用 GPU 特征通过。
- **SPEC-V5-06-AC7**：BiDi 视觉光标、Emoji 回退、桌面出站 DnD 与 `.fuic` 增量热重载 E2E 全部通过。
- **SPEC-V5-06-AC8**：交付 `docs/acceptance/wave-47-reaudit-packet.md` 并触发新一轮 4 阶段双轨终审（目标：全部 `P0/P1` 清零、关键域达成 `L3 UPHELD`）。
