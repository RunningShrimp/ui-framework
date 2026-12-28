# ADR-H05: 沙箱/回滚采用 Worktree + 三级检查点 + 四维熔断 + Doer/Reviewer 分离

状态:Superseded by ADR-018 / ADR-024 (2026-12-28) · 原状态:已采纳(2026-12-12,Round 263) · 关联:ai-native §5/§8.2

> **历史归档说明**：原 `forma metrics` / `forma escalate` 等早期 CLI 子命令规划已按 `ADR-018` / `ADR-024` 收敛；现行运行时治理与回滚能力由 `crates/forma-ax`（`TransactionLog`、`AuditJournal`、`forma/escalate_to_human`）及宿主工作流（Git worktree + 独立只读 Reviewer）提供。

## 背景
单 Agent 自改自审并直接操作主分支,存在确认偏差与 Doom Loop:预算烧光、本地状态被破坏且不可回退。自治交付需要"可回退的执行面"与"独立视角的审核面"。

## 决策
**Worktree 隔离 + 三级检查点(影子引用/事务日志/快照) + 四维熔断(步数/Token/自愈次数/时间) + Doer/Reviewer 上下文分离**:Reviewer 使用零共享历史的独立上下文只读核验;超熔断或审核打回走有界人工升级协议,产出标准 `[FormaUI Escalation]` 简报(退出码 6)。

## 放弃方案
- 单 Agent 自改自审直接操作主分支:确认偏差、Doom Loop 烧光预算且破坏本地状态。

## 实现落点
- 检查点演练与治理指标已入 `forma metrics`(checkpoint_drill、L1 前置实测化,PHASE-8-L1-PREREQ-MEASURED-M1)。
- 有界人工升级:`forma escalate`(PHASE-8-ESCALATION-BRIEF-M1,提交 dd09109,退出码 6 + 超时上限 + JSON 信封)。
- Reviewer 零共享历史:由外部 harness(如 Agent Teams/子代理)按本 ADR 编排,forma 侧提供只读核验工具面(ADR-H01)。

## 后果
沙箱编排器本体属宿主环境,Forma 侧只承诺协议与工具面;三级检查点的存储后端随宿主,契约以 checkpoint drill 治理指标约束。
