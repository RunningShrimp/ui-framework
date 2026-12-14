<!-- SuperProject template v0.1.0 -->
# 现有项目阶段 0 探测报告（superproject-discovery）

本报告由 `scripts/init-existing.sh` 对**已存在**的目标目录做确定性、只读探索后机械渲染。它只记录可追溯到文件、命令与日期的事实；探索结论只是事实，不等于用户答案，不得代替四轮问卷或八道 Gate（含 G1.5 / G3.5 / G5.5）的人工确认。

- 目标目录：/Users/rs/Desktop/project/ui-framework
- 生成时间：2026-12-13T02:39:04Z（UTC）
- 生成方式：确定性探测（不联网、不修改任何已有文件、不写业务代码）
- 合并策略：merge 而非 overwrite；已有同名文件不覆盖

## 一、现状摘要表（bootstrap/SKILL.md 阶段 0）

| 技术栈 | 已有规约 | 已有测试 | 已有门禁 | 上游状态 | 书单模块启用意向 | 待启用的 L 组 | 待启用的 D 组 | 待启用的 P 组 | 待启用的 C 组 | 冲突风险 |
|---|---|---|---|---|---|---|---|---|---|---|
| Cargo.toml: 存在； | AGENTS.md 存在；docs/ 存在； | 存在测试用例或目录（详见第七节；来源: find 探测；日期: 2026-12-13T02:39:04Z） | 存在 CI 配置（详见第七节；来源: 文件存在性探测；日期: 2026-12-13T02:39:04Z） | upstream/: 不存在；docs/upstream/merge-notes.md: 不存在（UPSTREAM_STATUS: pending） | UNKNOWN（轮 4 逐模块确认） | UNKNOWN（轮 3 架构子领域与部署形态推导） | UNKNOWN（轮 3 详细设计触发项推导） | UNKNOWN（轮 3 产品形态与是否对外发布推导） | UNKNOWN（轮 3 语言与构建命令推导 C-B；是否存量代码推导 C-C） | 已存在规约文件，与模板默认值可能冲突（须 merge，按 7.2 优先级单独询问）；已存在 CI 门禁，与模板 CI 阈值可能冲突（须人工比对）； |

表下声明：本次采用 merge 而非 overwrite，已有同名文件不覆盖；缺项写 `UNKNOWN` 并注明来源与日期。

## 二、目录树（最多 3 层，排除 .git / node_modules / dist / build / .venv / __pycache__ / vendor）

```text
.forma
.forma/check-baseline.json
.forma/llms-local.sha256
.forma/llms-local.txt
.forma/metrics
.forma/metrics/bench-run-latest.json
.forma/metrics/history
.forma/metrics/report-latest.json
.forma/worktrees
.github
.github/workflows
.github/workflows/bench-cron.yml
.github/workflows/ci.yml
.github/workflows/e2e-cron.yml
.github/workflows/hce-cron.yml
.gitignore
.mimosa
.mimosa/finding-ledger
.mimosa/finding-ledger/v1
.mimosa/history
.mimosa/history/run-20261212T230446409Z-96388-55d10ac1a6a5.json
.mimosa/history/run-20261213T015605999Z-56414-17a973b25e72.json
.mimosa/hook-state
.mimosa/hook-state/sess_962cdd03-5b75-4806-8b3d-63c80acacd27.continue.json
.mimosa/hook-status
.mimosa/hook-status/sess_962cdd03-5b75-4806-8b3d-63c80acacd27-728c116bb6.json
.mimosa/reports
.mimosa/reports/task-review-sess_962cdd03-5b75-4806-8b3d-63c80acacd27-20261212T230446409Z-96388-55d10ac1a6a5.json
.mimosa/reports/task-review-sess_962cdd03-5b75-4806-8b3d-63c80acacd27-20261213T015605999Z-56414-17a973b25e72.json
.mimosa/reports/task-review-sess_962cdd03-5b75-4806-8b3d-63c80acacd27.json
.screenshots
.screenshots/.tmp
.v2c
.v2c/plugin_root
.well-known
.well-known/skills
.well-known/skills/index.json
.workbuddy
.workbuddy/memory
.workbuddy/memory/2026-12-11.md
AGENTS.md
Cargo.lock
Cargo.toml
crates
crates/forma-ax
crates/forma-ax/Cargo.toml
crates/forma-ax/examples
crates/forma-ax/src
crates/forma-cli
crates/forma-cli/Cargo.toml
crates/forma-cli/src
crates/forma-design
crates/forma-design/Cargo.toml
crates/forma-design/src
crates/forma-engine
crates/forma-engine/Cargo.toml
crates/forma-engine/examples
crates/forma-engine/src
crates/forma-harness
crates/forma-harness/Cargo.toml
crates/forma-harness/examples
crates/forma-harness/src
crates/forma-kernel
crates/forma-kernel/Cargo.toml
crates/forma-kernel/SKILL.md
crates/forma-kernel/src
crates/forma-layout
crates/forma-layout/Cargo.toml
crates/forma-layout/src
crates/forma-parity
crates/forma-parity/Cargo.toml
crates/forma-parity/src
crates/forma-parity/target
crates/forma-parity/tests
crates/forma-render
crates/forma-render/Cargo.toml
crates/forma-render/src
crates/forma-runtime-ts
crates/forma-runtime-ts/Cargo.toml
crates/forma-runtime-ts/SKILL.md
crates/forma-runtime-ts/assets
crates/forma-runtime-ts/examples
crates/forma-runtime-ts/src
crates/forma-rust-dsl
crates/forma-rust-dsl/Cargo.toml
crates/forma-rust-dsl/SKILL.md
crates/forma-rust-dsl/examples
crates/forma-rust-dsl/src
crates/forma-shell
crates/forma-shell-native
crates/forma-shell-native-android
crates/forma-shell-native-android/Cargo.toml
crates/forma-shell-native-android/src
crates/forma-shell-native-macos
crates/forma-shell-native-macos/Cargo.toml
crates/forma-shell-native-macos/examples
crates/forma-shell-native-macos/src
crates/forma-shell-native-macos/tests
crates/forma-shell-native-win32
crates/forma-shell-native-win32/Cargo.toml
crates/forma-shell-native-win32/examples
crates/forma-shell-native-win32/src
crates/forma-shell-native/Cargo.toml
crates/forma-shell-native/src
crates/forma-shell-web
crates/forma-shell-web-demo
crates/forma-shell-web-demo/Cargo.toml
crates/forma-shell-web-demo/README.md
crates/forma-shell-web-demo/index.html
crates/forma-shell-web-demo/pkg
crates/forma-shell-web-demo/pkg12
crates/forma-shell-web-demo/src
crates/forma-shell-web/Cargo.toml
crates/forma-shell-web/src
crates/forma-shell/Cargo.toml
crates/forma-shell/examples
crates/forma-shell/src
crates/forma-text
crates/forma-text/Cargo.toml
crates/forma-text/assets
crates/forma-text/examples
crates/forma-text/src
docs
docs/acceptance
docs/acceptance/FORMAUI-8-PLATFORM-ACCEPTANCE-PLAN.md
docs/adr
docs/adr/ADR-001-microkernel-and-dual-isomorphic-languages.md
docs/adr/ADR-002-semantic-primitives-and-platform-dlp.md
docs/adr/ADR-003-ai-native-harness-and-behavior-first-verification.md
docs/adr/ADR-004-mobile-and-harmonyos-all-scenario-architecture.md
docs/adr/ADR-005-frame-loop-engine-crate.md
docs/adr/ADR-006-forma-ax-l1-mcp-tool-surface.md
docs/adr/ADR-007-overflow-clip-and-scroll.md
docs/adr/ADR-008-native-window-backend-and-unsafe-boundary.md
docs/adr/ADR-009-ACCESSKIT-V2-PAYLOAD.md
docs/adr/ADR-010-ACCESSKIT-V3-GEOMETRY-PAYLOAD.md
docs/adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md
docs/adr/ADR-H01-DUAL-INTERFACE-MCP-HEADLESS-CLI.md
docs/adr/ADR-H02-SYMBOL-GRAPH-ATOMIC-EDIT.md
docs/adr/ADR-H03-SLICE-RATCHET-GOVERNANCE.md
docs/adr/ADR-H04-BEHAVIOR-FIRST-HEADLESS-TESTING.md
docs/adr/ADR-H05-SANDBOX-CHECKPOINT-REVIEW-SEPARATION.md
docs/adr/ADR-H06-AX-METRIC-METARING-PARALLELIZE-LAST.md
docs/architecture
docs/architecture/FORMAUI-ARCHITECTURE-MASTER.md
docs/architecture/ai-native-harness-and-governance.md
docs/architecture/core-engine-and-ergonomic-api.md
docs/architecture/mobile-and-harmonyos-architecture.md
docs/architecture/platform-design-languages-and-adaptive-architecture.md
docs/design
docs/design/DEPENDENCY-REGISTRY.md
docs/design/PHASE-0-KERNEL-M1-DETAILED-DESIGN.md
docs/design/PHASE-0-KERNEL-M2-DETAILED-DESIGN.md
docs/design/PHASE-1-LAYOUT-M1-DETAILED-DESIGN.md
docs/design/PHASE-1-TEXT-M4-RICH-TEXT.md
docs/design/PHASE-1-TEXT-M4B-SELECTION.md
docs/design/PHASE-1-TEXT-M4C-CARET.md
docs/design/PHASE-1-TEXT-M8.2-TEXT-EDIT.md
docs/design/PHASE-1-TEXT-M8.3-TEXT-INPUT.md
docs/design/PHASE-1-TEXT-M8.3b-EDIT-MERGE-REDO.md
docs/design/PHASE-1-TEXT-M8.4-COMPOSITION-INPUT.md
docs/design/PHASE-1-TEXT-M8.5-SPAN-MIGRATION.md
docs/design/PHASE-1-TEXT-SEGMENTATION.md
docs/design/PHASE-2-DLP-M1-DETAILED-DESIGN.md
docs/design/PHASE-2-DLP-M2-MULTI-PACK.md
docs/design/PHASE-2-DLP-M3-MOTION-PHYSICS.md
docs/design/PHASE-2-ENGINE-E-M11-ENV-INVALIDATION-AUDIT.md
docs/design/PHASE-2-ENGINE-E-M12-IME-CARET.md
docs/design/PHASE-2-ENGINE-M1-DETAILED-DESIGN.md
docs/design/PHASE-2-ENGINE-M10-HITSLOP.md
docs/design/PHASE-2-ENGINE-M10B-SLOP-COMPENSATE.md
docs/design/PHASE-2-ENGINE-M6-EI07-DEFAULT-COMMIT-GUARD.md
docs/design/PHASE-2-ENGINE-M7-DECLARED-LINE-HEIGHT.md
docs/design/PHASE-2-ENGINE-M8-ENV-TOKEN-RESOLUTION.md
docs/design/PHASE-2-ENGINE-M9-SURFACE-MATERIALS.md
docs/design/PHASE-2-ENGINE-R-M4-DAMAGE-RECTS.md
docs/design/PHASE-2-ENGINE-R-M5-LOCAL-REPAINT.md
docs/design/PHASE-2-FORM-M8-DETAILED-DESIGN.md
docs/design/PHASE-2-FORMA-RUST-M3-SCROLLVIEW-ADAPTER.md
docs/design/PHASE-2-FORMA-RUST-M4-AGENT-ACTION.md
docs/design/PHASE-2-FORMA-RUST-M5-KEYED-LIST.md
docs/design/PHASE-2-MOTION-M4-RUNTIME.md
docs/design/PHASE-2-MOTION-M5-SCENE-TRANSITION.md
docs/design/PHASE-2-PRIMITIVES-M1-DETAILED-DESIGN.md
docs/design/PHASE-2-RENDER-M6-PRESENT-PLANNER.md
docs/design/PHASE-2-SCROLLVIEW-CONTRACT-DESIGN.md
docs/design/PHASE-3-AX-M1-DETAILED-DESIGN.md
docs/design/PHASE-3-AX-M10-INTENT-MIRROR-COMPACT.md
docs/design/PHASE-3-AX-M11-HIT-RECT-PROJECTION.md
docs/design/PHASE-3-AX-M12-SEMANTIC-CONTAINER-ANCHORS.md
docs/design/PHASE-3-AX-M13-CONTAINER-STRUCTURE.md
docs/design/PHASE-3-AX-M14-CAPTURE-REGION-OVERLAY.md
docs/design/PHASE-3-AX-M15-PATCH-INTENT-AND-KEYBOARD-INPUT.md
docs/design/PHASE-3-AX-M16-ADVANCE-CLOCK-SETTLE.md
docs/design/PHASE-3-AX-M17-ADAPTIVE-ENV.md
docs/design/PHASE-3-AX-M18-FRAME-TELEMETRY.md
docs/design/PHASE-3-AX-M19-SELECTION-LINKAGE.md
docs/design/PHASE-3-AX-M2-DETAILED-DESIGN.md
docs/design/PHASE-3-AX-M20-NODE-TOKEN-INSPECT.md
docs/design/PHASE-3-AX-M20A-ROLE-STRING-ALIGNMENT.md
```

## 三、技术栈探测

- Cargo.toml：存在（来源: Cargo.toml）

## 四、可执行命令探测（轮 3 必问项，探测值待人工确认）

- build：UNKNOWN（轮 3 必问；探测未发现明确命令）
- test：UNKNOWN（轮 3 必问；探测未发现明确命令）
- lint：UNKNOWN（轮 3 必问；探测未发现明确命令）

以上命令若由配置文件推导而来均标注"候选"，仍须在轮 3 由人确认；找不到明确依据时写 `UNKNOWN`，不得推测。

## 五、git 仓库状态与历史

是否 git 仓库: 是（工作树根: /Users/rs/Desktop/project/ui-framework）
工作树状态（git status --short）:
?? .mimosa/
?? .v2c/
最近 20 条 git log --oneline:
6e73f48 docs: VoiceOver 手测清单 M1(AX-VOICEOVER-MANUAL-M1,运维项④)
9068133 feat(harness): Microsandbox 沙箱编排 M1(SANDBOX-ORCH-M1)
bd84e26 feat(scripts): HCE 双周周期本地实跑 hce-cron-run.sh(HCE-CRON-RUN-M1)
3e59776 feat(cli): 外部数据源在线接入 M1 —— metrics evidence --fetch-repo(EVIDENCE-FETCH-GH-M1)
cf6446e docs(design): coverage-audit §6/§8/结论刷新至代码侧缺口清零
9a9734c docs(design): coverage-audit 刷新 Level B 接通与 Doer/Reviewer 联动状态
987d9ca feat(harness): Doer/Reviewer 职责分离与熔断联动 M1(ROLE-GATE-M1)
1917adc feat(harness): Session 任务循环自动锚点钩子(CHECKPOINT-AUTO-M2)
66ea3ae feat(harness): Level B 内核检查点任务循环自动锚点 AutoAnchor(M1)
bd2eb04 feat(cli): metrics regress 棘轮回归门 + 双周 HCE CI 编排 hce-cron(M1)
b3ce652 fix(render): 去除 scrim 测试重复 #[test](clippy -D duplicate-macro-attributes)
f2d8b5c test(render): ADR-011 M3 收口 — GPU Scrim alpha 混合与 CPU 语义一致
3443f80 feat(ci): §8.3 Phase3 红线入 CI 门禁链 M2(injection+checkpoint drill)
81c93f4 feat(cli): Phase3 红线量化列入并发门禁 M1 — 代码部分(补 0415ea7)
0415ea7 feat(cli): Phase3 红线量化列入并发门禁 M1(ai-native §8.3×§6.4)
4e9db10 docs(design): ai-native 规范逐节覆盖对账(截至 9c17034)
9c17034 feat(harness): guard 熔断即回滚闭环 M1(ai-native §5.2×§5.3)
0a13d45 feat(harness): checkpoint finalize 整理为单原子提交 M2(ai-native §5.2)
a40320a feat(harness): breaker 阈值配置覆盖 M2(ai-native §5.3)
8f0cbe5 docs(design): checkpoint Level A 实现盘点 — 重复开发回退,记录 M2 候选

## 六、现存规约清单

- AGENTS.md：存在（来源: AGENTS.md）
- CLAUDE.md：不存在
- .cursorrules：不存在
- .clinerules：不存在
- .cursor/rules/*.mdc：不存在
- rules/：不存在
- specs/：不存在
- docs/：存在（来源: docs/）

## 七、测试与 CI 清单

- tests/：存在（来源: tests/）
- test/：不存在
- __tests__/：不存在
- *.test.* / *.spec.*：不存在
- .github/workflows：存在（来源: .github/workflows）
- .gitlab-ci.yml：不存在
- Jenkinsfile：不存在

## 八、上游状态

upstream/: 不存在；docs/upstream/merge-notes.md: 不存在（UPSTREAM_STATUS: pending）

## 九、边界与下一步

- 探索结论只是事实，不等于用户答案；探测到的命令、规约与冲突风险均须在 S1~S4 问卷中由人确认。
- 模板默认值 / 探测事实 / 上游沉淀 / 书单原则发生冲突时，按 `AGENTS.md` 冲突裁决优先级（详见 `upstream/README.md` §2.3）裁决；无法裁决的冲突项单独询问用户，不静默覆盖。
- 请让 agent 读取本报告，进入 bootstrap S0 现状汇总 → S1 轮 1 问卷；探测事实不得代替用户回答。
