# ADR-003：AI-Native Harness 底座、同源双接口（MCP + 无头 CLI）与行为优先确定性门禁

- **状态**：已采纳（Accepted）
- **日期**：2026-12-09
- **关联文档**：
  - [AI 大模型与 Agent 时代：开发工具框架核心特征](file:///Users/rs/Desktop/AI%E5%8F%8B%E5%A5%BD%E5%9E%8B%E5%BC%80%E5%8F%91%E6%A1%86%E6%9E%B6%E7%89%B9%E5%BE%81.md)
  - [FormaUI AI-Native Harness 与治理体系架构规范](../architecture/ai-native-harness-and-governance.md)

---

## 1. 背景与决策驱动（Context & Decision Drivers）

《AI 大模型与 Agent 时代：开发工具框架核心特征》中的多项实证研究揭示了构建 AI 友好开发框架的底层法则（**`Agent = Model + Harness`**）：

1. **概率性提示词无法替代确定性门禁**：即使单步成功率高达 95%，20 步自治链路的联合无错率也仅约 36%。靠在规则文档里不断堆砌自然语言要求，既无法阻止 Agent 犯错，还会污染上下文窗口（将仓库引导压缩至 ≤3,000 字符 / ~750 Tokens 可将降级回退率从 30.8% 压至 14.8%）。
2. **传统人类接口会诱发大模型上下文塌陷**：无上限 grep、全文件倾倒、自由翻页搜索和无缓冲全量无障碍树倾倒（Playwright 基准显示单任务高达 114,000 Tokens）会让 Agent 在探索中烧毁预算；而硬截断检索、30 行局部滑窗、内嵌前置 Lint 拒写的原子编辑与观察折叠可带来 40 倍级 Token 成本差距与显著通过率提升。
3. **行为验证的价值远高于重型静态类型体操**：Evil Martians（2026-11）的实测证明，类型错误仅占 Agent 总耗时 <1%，几乎所有真实失败均源于业务逻辑、交互契约、并发竞态与权限缺陷；重型类型校验反而拖慢 Agent 20%–28% 且未多抓出测试漏掉的 Bug。
4. **“成功得很快，失败得很慢”规律**：SWE-agent 统计显示成功任务中位数仅 12 步，失败任务平均 21 步并持续撞向预算上限，必须依赖步数熔断、快速检查点回滚与 Doer/Reviewer 分离。

---

## 2. 备选方案评估（Considered Options）

| 维度 | 方案 A：事后外挂 AI 插件 + 纯文档 RAG | 方案 B：重度依赖复杂静态类型系统约束 AI | **方案 C（采纳）：内核同源 ACI/MCP + 无头 CLI + 垂直切片棘轮门禁 + 行为优先无头验证底座** |
| :--- | :--- | :--- | :--- |
| 运行态自省与调试 | 依赖外部 IDE 插件或脆弱截图猜坐标 | 无运行态感知 | **应用内嵌 MCP Server + `@eN` 紧凑语义树 + `vello_cpu` 无头截屏（零显示器 CI 闭环）** |
| 架构防漂移能力 | 靠人类 Code Review 事后返工（高验证税） | 仅能查语法/类型，拦不住跨模块耦合与 UI 行为缺陷 | **`forma-arch-lint` 强制垂直切片边界 + 棘轮基线（`--mode diff` `<1.5s` 阻断新债）** |
| 校验速度与 Token 成本 | 慢且 Token 消耗极高 | 类型推导耗时高，报错晦涩 | **毫秒级内环校验 + 结构化“错误即 Prompt”JSON 诊断 + 观察折叠** |
| 安全性与可控自治 | 易遭遇提示词注入与失控循环 | 无运行期安全拦截 | **三层沙箱 + 步数/Token 熔断 + 毫秒级 Checkpoints 回滚 + 内核级 HITL 审批盾** |

---

## 3. 架构决策（Decision）

1. **同源双接口（Embedded MCP + Headless CLI）与 ACI 硬约束**：
   - 应用内嵌 **MCP Server**（`stdio` / `Streamable HTTP`）与非交互式 **无头 CLI（`forma`）** 共享同一 Rust Schema、确定性退出码（`0–6`）与结构化 `FormaDiagnosticEnvelope`（每个错误自带定位片段、规则 ID 与可直接执行的修复指引）。
   - 接口层内置 ACI 纪律：搜索结果硬上限 `≤ 50` 条、快照默认 `≤ 150` 交互节点与 `≤ 2,500 Tokens`（支持 `@e1` 短 Ref 与增量 Diff）、文件读取默认 `30` 行滑窗、编辑原语前置 Lint 校验失败即拒写磁盘、会话自动保留近 `5` 轮完整观察并折叠早期输出。
2. **垂直切片（Vertical Slice / Feature-First）边界门禁与棘轮机制**：
   - 官方脚手架默认按业务特性切分目录（`features/<slice>/` + `manifest.toml`），严禁平铺式技术层级相互串扰。
   - 内置 `forma-arch-lint`：内环 `--mode diff`（`< 1.5 s`）仅扫描变更文件及 1 阶依赖闭包以阻断一切新架构违规；外环 `--mode audit` 执行全仓审计；历史存量债记录于抗行号漂移指纹的 `.forma/ratchet-baseline.json`，实行“只减不增 + TTL 衰减 + CODEOWNERS 守卫”棘轮收敛。
3. **行为优先的无头确定性测试引擎（`forma-test`）**：
   - 借助 `VirtualClock` + `vello_cpu` + `MockOsShellBridge`，不依赖真实显示器或手机模拟器即可毫秒级执行三层验证：Tier 1 业务行为与状态流断言 → Tier 2 五套 DLP × 四轴自适应与 `EI-01 ~ EI-08` 机器探针 → Tier 3 感知 SSIM 视觉回归与提示词注入对抗测试；失败自动聚合 `< 2,000 Tokens` 自愈诊断包。
4. **安全沙箱、双 Agent 分离、HITL 护栏与六大 AX 度量**：
   - 遵循 `Constrain → Inform → Verify → Correct → Escalate` 五步闭环与 `Parallelize Last` 原则：Git Worktree + 断网微沙箱 + 内核级 Checkpoints 毫秒回滚 + 四维熔断器（25 步 / 120k Tokens / 3 次自愈 / 同错 2 次）；所有声明式业务 `@action` 强制标注 `ReadOnly` / `Mutating` / `Destructive`，后两类由内核不可绕过拦截并触发 HITL 人工确认；运行期生成式 UI 走白名单 `GenUiCatalog`（兼容 A2UI / AG-UI），严禁执行任意脚本。
   - 零幻觉文档链：框架与每个三方包随锁文件自动同步 `llms.txt`、`Accept: text/markdown` 响应头、`/.well-known/skills/index.json` 与包级 `SKILL.md`；项目根 `AGENTS.md` 硬上限 `≤ 3,000` 字符（~750 Tokens）。
   - 通过 Git Trailers 与 CI 自动追踪 **六大核心指标**：任务解决率（TRR）、首次通过率（Pass@1）、14 天代码翻修率（Churn）、验证税（VT）、底座约束效应（HCE）与缺陷逃逸率（DER），并依据指标防“过约束”。

---

## 4. 演进后果（Consequences）

- **正面收益**：将人类原本耗费在下游 Code Review 与跨端肉眼走查中的高昂“验证税”前置为毫秒级机器门禁；大幅降低编码 Agent 幻觉率与 Token 成本，实现高置信度的低介入自治迭代。
- **需管理的权衡**：框架维护者必须持续遵循“元环防过约束分诊”原则——规则集从小范围高精度起步，若某条 Lint 误伤合理重构导致 Pass@1 下降或 Churn 上升，必须立即降级或重构规则，绝不教条堆砌静态约束。
