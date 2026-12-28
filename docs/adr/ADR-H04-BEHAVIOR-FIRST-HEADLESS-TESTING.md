# ADR-H04: 无头自动化测试采用行为优先语义定位器 + vello_cpu EI 矩阵

状态:Superseded by ADR-018 / ADR-024 (2026-12-28) · 原状态:已采纳(2026-12-12,Round 263) · 关联:ai-native §4/§8.2、ADR-003、ADR-011(Level 2 vello_cpu)

> **历史归档说明**：行为优先无头验证思想已延续落地；原 `forma-harness` 与旧 `forma audit --matrix` 入口已由 `crates/forma-ax` 与 `crates/forma-cli` 的 `forma test --matrix-dlp --scale 1.0,2.0,3.0`（结合 `VirtualClock` 与 `vello_cpu`）替代。

## 背景
无显示器容器内必须能跑完整行为验证;类型体操式测试框架实证耗时占比 <1% 却拖慢 1.4–2.6× 且漏行为 Bug;真实桌面/模拟器逐像素比对慢、脆、无法进轻容器。

## 决策
**行为优先(语义定位器)+ VirtualClock + vello_cpu 无头渲染 + 四轴 EI 矩阵(5-DLP × 字号/触达/对比/动效)+ 感知级比对**:断言写"行为"不写"实现",渲染判定在 CPU 光栅器上完成,矩阵由 `forma audit --matrix` 批量执行。

## 放弃方案
- 复杂类型体操:收益错位——耗时 <1% 却拖慢 1.4–2.6× 并漏行为缺陷。
- 拉起真实桌面/模拟器逐像素比对:慢、脆、轻容器不可达。

## 实现落点
- `forma test` 行为用例执行(PHASE-7-CLI-TEST-M1、PHASE-8-HARNESS-RUN-TESTS-M1);`forma audit --matrix`(PHASE-8-CLI-AUDIT-MATRIX-M1)。
- vello_cpu 为渲染阶梯 Level 2(ADR-011),headless 后端已落地;EI 断言器见 PHASE-7-DESIGN-{EI02-SCRIM,EI02-LOOP,L3-ENFORCE}-M1。

## 后果
Tier 1 内环在容器内 <1.5s;感知差异场景(SSIM 类)仍留 Level 3 人工/离线复核通道。
