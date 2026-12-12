# PHASE-8-GPU-M3-CLOSEOUT · ADR-011 M3 收口审计:EI-02 采样闭环 + Scrim 绘制

规范出处:`docs/adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md` 里程碑段——M3 = EI-02 采样闭环 +
Scrim 绘制。动工前盘点发现两者**已实现**,本轮补收口测试与审计记录(不新增生产代码):

- **EI-02 采样闭环**:`RenderBackend::sample_luminance_stats`(gpu.rs 627 行)+
  `m3_gpu_luminance_matches_cpu_within_tolerance`(GPU 亮度与 CPU 容差一致)。
- **Scrim 绘制**:`encode_items` 对 `SceneItem::Rect/Path` 的 `rgba[3]` 直接进
  `Color::from_rgba8` alpha 通道——半透明 Scrim(SCRAM_ALPHA=0.32 的黑白遮罩)按
  Normal 混合即得;clip 走 vello push_layer。

## 本轮新增

`m3_gpu_scrim_alpha_blend_matches_cpu`:黑底 + 白 32% 遮罩(SCRAM_ALPHA)同帧分别在
GpuBackend 与 CPU 路径渲染,readback 中心像素逐通道容差 ≤2——锁死「GPU 上的 Scrim
= 半透明 Rect,与 CPU 语义一致」;无 GPU 环境自动跳过(与既有 m3 测试同形)。

## 判读

ADR-011 M0–M5 全部落地:M0 ADR+依赖+骨架、M1 设备创建、M2 scene 接线
(gpu_scene_smoke)、M3 EI-02 采样+Scrim(本审计)、M4 make_backend 降级
(m4_* 测试)、M5 窗口呈现(gpu_window.rs attach,ADR-008 受控 unsafe 扩展)。
白板「GPU RenderBackend 适配器(ADR-011 M3)」差距条目就此关闭。

## 验证

`cargo test -p forma-render --features gpu` → `cargo check -p forma-render --features gpu`
→ fmt/clippy/gate.sh/cross-check.sh → 提交。
