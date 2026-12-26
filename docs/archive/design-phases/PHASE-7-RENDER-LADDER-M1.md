# PHASE-7-RENDER-LADDER-M1 · 渲染硬件四级降级阶梯决策引擎

规范锚点:core-engine §6.2(四级降级阶梯 + `SurfaceError::Lost|OutOfMemory` 自愈语义)、§4.5(P6 GPU Submit/Headless)。

## 1. 现状与范围裁决

渲染栈现状只有 `vello_cpu`(Level 2 路径);wgpu+Vello GPU(Level 0/1)未落地——GPU 后端需要新依赖登记与 ADR,属独立大里程碑。M1 先落 §6.2 的**决策引擎**:输入硬件/环境事实,输出 `RenderLevel` 与降级原因,供 wgpu 后端落地时直接消费;这样阶梯语义先被测试锁死,GPU 后端接线时零歧义。

## 2. 设计

`crates/forma-render/src/ladder.rs`(render 仅依赖 kernel,红线 2 不动):

- `RenderLevel { FullGpu=0, VelloGpuFallback=1, CpuSparseStrips=2, HighContrastSafe=3 }`(编号对齐 §6.2)。
- `LadderInputs`:compositor_materials、gpu_available、gpu_device_lost_unrecoverable、headless、forced_colors、unfocused、power_saver、reduced_transparency(布尔事实,由壳层/环境采集,§6.2 触发词逐项对应)。
- `decide(inputs) -> LadderDecision { level, reasons: Vec<&'static str> }`:L3 由 `forced_colors` 独占触发(§6.2 Level3 触发词);L0→L1 触发 = 合成器材质不支持 ∨ 失焦 ∨ 省电 ∨ reduced_transparency;L1→L2 触发 = GPU Device Lost 不可恢复 ∨ 无 GPU ∨ headless ∨ 极旧驱动(driver_outdated);L2→L3 仅 forced_colors。
- 决策顺序按阶梯自上而下:先算可达最高级,再逐条收集降级原因(可诊断、可进 FormaDiagnosticEnvelope)。
- `on_surface_error(err) -> HealAction`:Lost/OutOfMemory → `RebuildDevice`(重建设备+恢复管线缓存+标记 `DirtyFlags::PAINT`,§6.2 自愈段);其余 → `Report`。

## 3. 测试

1. full_stack_stays_at_level_zero(全好 → L0、无原因)。
2. lost_compositor_materials_falls_to_level_one(仅材质缺失 → L1+原因)。
3. headless_without_gpu_lands_on_cpu(→ L2)。
4. forced_colors_pins_level_three(与其它触发并存时仍 L3,原因含 forced_colors)。
5. device_lost_maps_to_rebuild(Lost/OutOfMemory → RebuildDevice;其余 → Report)。

## 4. 非目标

wgpu/Vello GPU 后端接线、设备重建执行体(壳层侧)、HighContrastSafe 渲染样式表(forma-design 层,M2)。
