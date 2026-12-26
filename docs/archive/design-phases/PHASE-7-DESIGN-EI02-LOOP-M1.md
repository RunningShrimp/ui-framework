# PHASE-7-DESIGN-EI02-LOOP-M1 · EI-02 亮度采样 → Scrim 决策闭环

规范锚点:platform §4 L333(对比度护栏)、L352(按差额注入 Scrim)、core-engine §6.2(HighContrastSafe);实现依赖:render CPU 后端已有 `sample_luminance_stats`(回 `LuminanceStats { mean, contrast }`,extension.rs `RenderBackend` 契约)、design 已有 `scrim_alpha_for(measured_lc, target_lc, base_alpha)`。

## 现状裁决

两端都已落库但互不相认(leaf 函数):采样在 render、决策在 design、无人消费。闭环的编排层只能是 **forma-shell**——红线允许:shell(L6)可依赖 design 与 render;engine(L2)被 ADR-005 收口禁碰 render/design。

## 设计

1. **forma-design**:`scrim_alpha_from_stats(stats: LuminanceStats, target_lc: f32, base_alpha: f32) -> f32`——取 `stats.contrast` 作为 measured Lc 委托 `scrim_alpha_for`。类型来自 kernel(EI-02 采样契约),design→kernel 红线允许。空区域(mean=contrast=0)语义 = 不可测 → 上限(过保护红线)。
2. **forma-shell(present)**:`ScrimDecision { apply: bool, alpha: f32 }` + `decide_scrim(stats, target_lc, base_alpha) -> ScrimDecision`(`alpha>0` 即 apply)。present 规划器持有决策结果供绘制层注入半透明遮罩;M1 只接决策,**遮罩注入绘制命令留 M2**(需要 present→scene 绘制通路扩展)。
3. 测试:达标不 apply / 差额按比例 / 不可测回上限且 apply。

## 非目标

GPU readback 亮度采样(gpu.rs 的 readback 暂不实现 sample_luminance_stats,阶梯 L2 已保证 CPU 路径兜底)、Scrim 遮罩绘制命令(M2)、每帧采样节流(帧循环仲裁属引擎,引擎不可见渲染——经 shell 编排层节流,M2 一并落)。
