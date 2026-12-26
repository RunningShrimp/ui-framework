# PHASE-7-SHELL-SCRIM-RUNTIME-M1 · ShellRuntime 呈现期 Scrim 采样接线

规范锚点:platform L333/L352(EI-02 按差额注入遮罩)、core-engine §6.2(scrim 32% 基线 = 内核 `SCRIM_ALPHA`)、`PHASE-7-DESIGN-EI02-LOOP-M1.md`(决策函数已落)。

## 设计

- **采样**:`FrameEngine.backend` 本就是 `pub`(engine.rs:316),shell 直接 `engine.backend.sample_luminance_stats(全帧 Rect)`——不加引擎转发层(不加公共面)。
- **目标亮度**:EI-02 的可读性目标锚定 WCAG 4.5:1(正文文本对比度);取白字(L≈1.0)反推背景亮度上限 `(1.05/4.5) − 0.05 = 0.1833…` → `present.rs::SCRIM_TARGET_LUMINANCE`。这是**运行时策略常量**(非规范护栏),文档注明推导式;真实前景亮度取自 DLP 的属 GPU/文本采样里程碑(M2)。
- **决策时机**:`ShellRuntime::present` 捕获帧后、上屏前采样全帧 → `decide_scrim(stats, SCRIM_TARGET_LUMINANCE, forma_kernel::SCRIM_ALPHA)` → 存 `WindowRuntime.last_scrim`。**M1 只记录决策不画遮罩**(遮罩合成属呈现管线改造,M2);`last_scrim(id)` 供遥测/审计与测试断言。
- **失败语义**:采样 `None`(空帧/后端不支持)→ 不更新 `last_scrim`(保持上一次决策,不伪造)。

## 测试

1. `present_records_scrim_decision`:present 后 `last_scrim` 为 Some 且 alpha 与手工 `decide_scrim` 一致。
2. `scrim_target_matches_wcag_derivation`:常量值 = `(1.05/4.5)−0.05`。

## 非目标

遮罩实际绘制(PresentTarget 增加 overlay 通道,M2)、按节点 DLP 令牌透出、GPU readback 采样统一抽象。
