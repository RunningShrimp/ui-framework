# PHASE-8 · ADR-H 系列 M1(ai-native §8.2)

## 目标
把 §8.2 的六项 Harness 关键决策(ADR-H01~H06)落成 `docs/adr/ADR-H01…H06-*.md`,每篇含:状态/背景/决策/放弃方案及否决原因/**实现落点**(crate·模块·证据),与既有 ADR-001~011 同格式。

## 范围
- 纯文档:6 个 ADR 文件 + 本详设。不改代码、不改 AGENTS.md 枚举(规范 §8.2 已定义 H 系列;AGENTS.md 预算紧,枚举更新随下次规范性改动一并走)。
- 内容以代码现状为真源,禁止写未落地的承诺;未落地项在状态标 `Proposed`(全部六项均已有实现证据,预期全 `Accepted`)。

## 各篇实现落点(对拍用)
- H01 同源双接口 → `crates/forma-harness`(code_view/code_edit/run_tests/docs/check_arch,SUMMARY 同源工具面)+ `forma` CLI 各子命令 JSON 信封;见 PHASE-8-HARNESS-*.md。
- H02 符号图+前置 Lint 原子编辑 → PHASE-8-HARNESS-SYMBOL-GRAPH-M1 / CODE-VIEW-M1 / CODE-EDIT-M2。
- H03 切片棘轮 → PHASE-8-ARCH-LINT-RATCHET-M1~M3(`Violation.fingerprint` 语义指纹对拍,d5ca7b2)。
- H04 行为优先无头测试 → PHASE-7-CLI-TEST-M1、PHASE-3-PARITY 系列、`vello_cpu` headless(ADR-011 前身线)。
- H05 沙箱/检查点/升级 → PHASE-8-ESCALATION-BRIEF-M1(dd09109)、checkpoint drill(metrics)、L1 前置实测化(6ad61e4 线)。
- H06 六指标元环+对照 → PHASE-8-{METRICS-*,CHURN*,VT-SESSION,HCE-COMMAND,BENCH-*,REPORT-RATCHET,WINDOW-BACKFILL,L1-PREREQ} 系列。

## 验收
1. 六文件齐,格式与 ADR-011 一致(状态/背景/决策/备选/后果/落点)。
2. 每篇"实现落点"引用的文件/详设真实存在(grep 验证)。
3. 纯文档轮:fmt/clippy/test 不受影响,跑 `bash scripts/gate.sh` 快线即可(macOS 单平台),不动 podman。
