# ADR-H06: 治理演进采用六大 AX 指标元环 + FormaBench 对照 + Parallelize Last 四级解锁

状态:Superseded by ADR-018 / ADR-024 (2026-12-28) · 原状态:已采纳(2026-12-12,Round 263) · 关联:ai-native §6/§8.2/§8.3 Phase 4 红线

> **历史归档说明**：原 `forma metrics report` / `forma metrics hce` 与旧 `forma-harness` 元环规划已按 `ADR-018` / `ADR-024` 收敛归档；现行性能基准由 `forma-cli bench` 与 `forma-cli size-report` 提供，治理门禁由 `forma-cli arch-lint` 与 `forma-ax` 执行。

## 背景
无度量地堆砌规则会过约束并反降 HCE;未建好裁判与回滚就开多路并发,会重演"关灯工厂"式缺陷雪崩。治理必须由证据驱动,并发必须由红线解锁。

## 决策
**六大 AX 指标(TRR/Pass@1/VT/Churn/DER/HCE)驱动元环治理**:`forma metrics report` 单一判定入口 + 外部证据链 + 单调棘轮(PHASE-8-REPORT-RATCHET-M1);多模型对照以 `forma metrics hce` Δ≥15pp 为裁决口径(PHASE-8-HCE-COMMAND-M1);Parallelize Last 以 L1/L2 红线分级解锁并发度。

## 放弃方案
- 无度量盲目堆砌规则:引发过约束反降 HCE。
- 未建裁判/回滚即开多路并发:重演"关灯工厂"缺陷雪崩。

## 实现落点
- 采集与判定:`metrics report` 实测窗口回填(PHASE-8-{WINDOW-BACKFILL,L1-PREREQ-MEASURED}-M1)、Churn-14d(CHURN14D/CHURN-GATEBACKFILL/CHURN-SHARED)、VT 会话口径(VT-SESSION-M1)、外部证据(EXTERNAL-EVIDENCE-M1)、HCE 回显(REPORT-HCE-ECHO-M1,提交 8495876)。
- 对照评测:`forma bench run`(FORMA-BENCH-RUN-M2/FORMABENCH-SUITE/BENCH-COMPARE/BENCH-SAVE-BASELINE)、`metrics hce` Δ≥15pp 阈值。
- 元环分诊:METRICS-TRIAGE/META-TRIAGE/METRICS-WARN 自动检测。

## 后果
并发解锁是门槛行为不是配置:红线未达即保持单路;指标口径变更须走详设并同步判定器与报告回显(单一入口纪律)。
