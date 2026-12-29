<!-- SuperProject template v0.1.0 -->
# 实例记录（INSTANCE.md）

本文件由 `scripts/one-shot-init.sh` 或 `scripts/init-existing.sh` 机械生成。全部产品决策初始标记为 `UNKNOWN`，等待四轮问卷与八道 Gate（G1 / **G1.5** / G2 / G3 / **G3.5** / G4 / G5 / **G5.5**，原编号不重排）的人工确认。

PROJECT_CODE: FormaUI
PROJECT_NAME: FormaUI
INPUT_SOURCE: 用户决策锁定（2026-12-27，`docs/research/FUTURE-DIRECTION-AND-ROADMAP.md`）+ 现有项目探测
GEN_DATE: 2026-12-13T02:39:04Z

## 一、本次输入

| 字段 | 值 | 来源 | 记录日期 |
|---|---|---|---|
| PROJECT_DESC | FormaUI：`<15k LOC` `no_std` Rust 微内核 + 双同构前端的跨端 UI 框架（MIT OR Apache-2.0） | 现有项目与战略路线图 | 2026-12-27 |
| PROJECT_NAME | FormaUI | 用户确认（2026-12-27） | 2026-12-27 |
| PROJECT_CODE | FormaUI | 用户确认（2026-12-27） | 2026-12-27 |
| LICENSE | `MIT OR Apache-2.0`（根目录 `LICENSE-MIT` / `LICENSE-APACHE`） | `Cargo.toml` 与根目录许可全文 | 2026-12-28 |
| INPUT_SOURCE | 战略调研报告与对话框锁定决策 | `docs/research/FUTURE-DIRECTION-AND-ROADMAP.md` §7 | 2026-12-27 |
| GEN_DATE | 2026-12-13T02:39:04Z | 系统 UTC 时间 | 2026-12-13T02:39:04Z |

一句话原文：用 SuperProject 初始化现有项目；目标目录 /Users/rs/Desktop/project/ui-framework

## 一·补 阶段 0 探测事实（现有项目初始化）

- 目标路径：/Users/rs/Desktop/project/ui-framework
- 探索时间：2026-12-13T02:39:04Z（UTC）
- 技术栈：Cargo.toml: 存在；
- 已有规约：AGENTS.md 存在；docs/ 存在；
- 已有测试：存在测试用例或目录（详见第七节；来源: find 探测；日期: 2026-12-13T02:39:04Z）
- 已有门禁：存在 CI 配置（详见第七节；来源: 文件存在性探测；日期: 2026-12-13T02:39:04Z）
- 上游状态：upstream/: 不存在；docs/upstream/merge-notes.md: 不存在（UPSTREAM_STATUS: pending）
- build 命令：`cargo build --workspace`（内核 `no_std`：`cargo build -p forma-kernel --no-default-features`）
- test 命令：`cargo test --workspace`（双跑 macOS + Linux Podman `rust:1.99-trixie`）
- lint 命令：`cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo run -q -p forma-cli -- arch-lint`
- 探索结论只是事实，不等于用户答案；四轮问卷状态见第三节，未获人工正式签收的 Gate 与书单矩阵继续保持 `pending` / `UNKNOWN`。
- 明细报告：docs/discovery/superproject-discovery.md（请让 agent 读取后进入 bootstrap S-0E → S0 汇总 → S1 轮 1 问卷）。

## 二、决策总览

已锁定三项战略决策（2026-12-27，详见 `docs/research/FUTURE-DIRECTION-AND-ROADMAP.md`）：

- **A1 主定位（三锚并行）**：AI 可操作桌面/工具 + 宽松协议（MIT OR Apache-2.0）Rust 嵌入式/边缘 HMI + 鸿蒙 NEXT（Mobile + PC `2in1`）差异化突破（iOS/Android 维持 Tier-2 Preview）。
- **A2 语言策略**：Rust 微内核作为唯一真相源，通过 `ADR-019` UniFFI、HarmonyOS NAPI/Web 宿主桥与对齐的 `Forma-TS` 契约提供多语言 API。
- **A3 切入顺序**：先收口 Wave 10（`ADR-023`），经 Wave 11–15 补齐运行时/GPU/桌面/鸿蒙/嵌入式闭环，并以 Wave 16（`SPEC-V3-05`）完成开源治理、`crates.io` 预发与 `ADR-025` `v1.0` API 契约冻结。

## 三、四轮问卷状态

| 轮次 | 问卷文件 | 状态 | 值 | 来源 | 来源日期 | 记录日期 |
|---|---|---|---|---|---|---|
| 轮 1 项目定位 | questionnaires/01-project-positioning.md | confirmed | 三锚并行（AI 桌面 / 嵌入式 HMI / 鸿蒙 NEXT） | 用户对话框确认 | 2026-12-27 | 2026-12-27 |
| 轮 2 需求材料 | questionnaires/02-requirements.md | confirmed | `docs/research/FUTURE-DIRECTION-AND-ROADMAP.md` | 用户调研与确认 | 2026-12-27 | 2026-12-27 |
| 轮 3 技术约束 | questionnaires/03-tech-constraints.md | confirmed | Rust `no_std` 微内核 + 11 crate L0–L4 DAG + 零外依内核 | `AGENTS.md` / `ADR-018` | 2026-12-27 | 2026-12-27 |
| 轮 4 质量档位 | questionnaires/04-quality-bar.md | confirmed | macOS + Linux Podman 双跑、零 `unwrap/expect`、零未授权 `unsafe` | `AGENTS.md` | 2026-12-27 | 2026-12-27 |

轮末得到用户"确认"后，才把对应行的状态、值、来源与来源日期改为真实记录；用户答"暂无/跳过"时保持 `UNKNOWN` 并补记来源与日期。

### 三·补 轮 1~4 结构化小结（已确认项回填；未拍板项诚实保持 `UNKNOWN`）

| 轮次 | 结构化字段 | 当前值 | 来源与日期 |
|---|---|---|---|
| 轮 1 | 商业模式与当前阶段 | Open Core 方向（核心运行时与嵌入式永久 `MIT OR Apache-2.0`，商业化细节待独立确认）；当前 `0.1.0` 迈向 `v1.0` 契约冻结 | `docs/research/FUTURE-DIRECTION-AND-ROADMAP.md` §6（2026-12-27，最终商业条款仍 `UNKNOWN`） |
| 轮 1 | OMTM 与产品阶段 | UNKNOWN（生态北极星草案见路线图 §6，未做正式 OMTM 签收） | UNKNOWN |
| 轮 1 | 关键决策权归属 | UNKNOWN（仓库负责人拍板战略决策，正式治理矩阵待定） | UNKNOWN |
| 轮 3 | 主编程语言（用于语言惯用法校验） | Rust（Edition 2024，MSRV `1.92`，CI `1.99`）；`Forma-TS` 作为对齐 Rust 单一真相源的可选脚本/插件层 | `Cargo.toml` / `docs/research/FUTURE-DIRECTION-AND-ROADMAP.md` §7（2026-12-27） |
| 轮 4 | 质量档位与四项强度开关（档位 / 严格 TDD / 规格先行 / 依赖准入 / 技能行数上限 / 复杂度预算） | 生产级工程门禁：先复现再修改（4 步工作流）、SDD 规格先行（`docs/sdd/`）、外依登记准入（`DEPENDENCY-REGISTRY.md`）、`AGENTS.md <= 3000` chars；技能行数上限与复杂度数值预算为 UNKNOWN | `AGENTS.md`（2026-12-27） |
| 轮 4 | 帧率与内存预算（L-D 启用填，对应 FRAME_BUDGET / MEMORY_BUDGET；未启用填 N/A） | 目标基线：120 FPS（`8.33 ms`）与 `Forma-Inspect` stripped `< 8 MiB` / RSS `< 30 MB`；`RELEASE-SIGN-OFF.md` 实测 Linux GTK4 Live RSS 仍 `215.9 MB`（持续优化中） | `docs/sdd/v3/SPEC-V3-05-*.md` / `docs/acceptance/RELEASE-SIGN-OFF.md`（2026-12-28） |

## 四、八道 Gate 状态（G1 / G1.5 / G2 / G3 / G3.5 / G4 / G5 / G5.5，原编号不重排）

| Gate | 产出 | 状态 | 确认人 | 确认时间 |
|---|---|---|---|---|
| G1 | docs/research/ 调研摘要、四层记录、竞品证据矩阵、UNKNOWN 清单 | pending | UNKNOWN | UNKNOWN |
| G1.5 | `docs/product/` 按 P 组启用的适用产出（定位 / 价值主张 / 战略 / 路线图 / PRD / 指标树 / 实验 / GTM / 前置映射 / README） | pending | UNKNOWN | UNKNOWN |
| G2 | docs/specs/constitution.md + docs/specs/ 规格树（EARS / Given-When-Then / 五层 / 本期不做 / 验收人 / OMTM） | pending | UNKNOWN | UNKNOWN |
| G3 | docs/architecture/plan.md（技术方案 / 依赖方向 / 限界上下文） | pending | UNKNOWN | UNKNOWN |
| G3.5 | `docs/design/` 按 D 组启用的适用产出（职责 / 机器可读契约 / 数据模型 / 状态并发 / 测试设计 / 四列矩阵 / README） | pending | UNKNOWN | UNKNOWN |
| G4 | docs/tasks/tasks.md + Analyze 核对结果 + AGENTS.md + 工具适配 + 技能裁剪 + validation-matrix + 书单映射核对（主体 9 + L 6 + D 6 + P 6 + C 6）+ 背诵测试 | pending | UNKNOWN | UNKNOWN |
| G5 | CI + Hooks + pre-commit + lint / 静态分析 / 测试 / 覆盖率阈值 | pending | UNKNOWN | UNKNOWN |
| G5.5 | `docs/coding/` 始终保留实现合约、DoD、安全编码与可观测性，其他编码资产按 C 组启用裁剪 + 运行时技能挂载 | pending | UNKNOWN | UNKNOWN |

未获人工确认不得跨 Gate；**产品设计（G1.5）、规格（G2）、详细设计（G3.5）、编码合约（G5.5）任一未确认，不写任何业务代码；G1.5 未确认亦不写任何规格**；不得把 `pending` 写成已确认。

## 五、书单模块启用矩阵（待轮 4 填写｜模块零~八 + L-A~L-F + D-A~D-F + P-A~P-F + C-A~C-F 五矩阵）

主体 9 模块（81 本）：

| 模块 | 启用状态 | 理由 | 确认轮次 |
|---|---|---|---|
| 模块零 | UNKNOWN | UNKNOWN | 轮 4 |
| 模块一 | UNKNOWN | UNKNOWN | 轮 4 |
| 模块二 | UNKNOWN | UNKNOWN | 轮 4 |
| 模块三 | UNKNOWN | UNKNOWN | 轮 4 |
| 模块四 | UNKNOWN | UNKNOWN | 轮 4 |
| 模块五 | UNKNOWN | UNKNOWN | 轮 4 |
| 模块六 | UNKNOWN | UNKNOWN | 轮 4 |
| 模块七 | UNKNOWN | UNKNOWN | 轮 4 |
| 模块八 | UNKNOWN | UNKNOWN | 轮 4 |

补编 6 组（L-A~L-F，共 36 本）：

| L 组 | 启用状态 | 理由 | 触发条件（轮 3） | 确认轮次 |
|---|---|---|---|---|
| L-A 方法论 | UNKNOWN | UNKNOWN | 所有项目 | 轮 4 |
| L-B 后端 | UNKNOWN | UNKNOWN | 服务化 / Serverless / 分布式 | 轮 4 |
| L-C 前端 | UNKNOWN | UNKNOWN | 含 Web / 跨端 UI | 轮 4 |
| L-D 桌面 | UNKNOWN | UNKNOWN | 含桌面客户端 / 原生 / 系统级 | 轮 4 |
| L-E 治理 | UNKNOWN | UNKNOWN | 生产级及以上 | 轮 4 |
| L-F 中文实战 | UNKNOWN | UNKNOWN | 国内团队 / 企业级 | 轮 4 |

补编 6 组（D-A~D-F，共 36 本）：

| D 组 | 启用状态 | 理由 | 触发条件（轮 3） | 确认轮次 |
|---|---|---|---|---|
| D-A 责任设计 | UNKNOWN | UNKNOWN | 所有项目 | 轮 4 |
| D-B 接口契约 | UNKNOWN | UNKNOWN | 对外 API / 跨模块调用 / 事件 | 轮 4 |
| D-C 数据模型 | UNKNOWN | UNKNOWN | 有持久化存储 | 轮 4 |
| D-D 测试设计 | UNKNOWN | UNKNOWN | 所有项目 | 轮 4 |
| D-E 状态并发 | UNKNOWN | UNKNOWN | 状态机 / 并发 / 实时 / 分布式重试 | 轮 4 |
| D-F 表达与可追溯 | UNKNOWN | UNKNOWN | 生产级及以上 | 轮 4 |

附录 P 组（P-A~P-F，共 36 本）：

| P 组 | 启用状态 | 理由 | 触发条件（轮 1 / 轮 3） | 确认轮次 |
|---|---|---|---|---|
| P-A 策略定位 | UNKNOWN | UNKNOWN | 所有项目 | 轮 4 |
| P-B 发现进阶 | UNKNOWN | UNKNOWN | 所有项目 | 轮 4 |
| P-C 产出物 | UNKNOWN | UNKNOWN | 所有项目 | 轮 4 |
| P-D 指标实验 | UNKNOWN | UNKNOWN | 有可观测上线 | 轮 4 |
| P-E 平台/AI | UNKNOWN | UNKNOWN | 平台 / 双边 / AI 能力 / 品类创新 | 轮 4 |
| P-F GTM 叙事 | UNKNOWN | UNKNOWN | 需对外发布或跨部门推动 | 轮 4 |

附录 C 组（C-A~C-F，共 36 本）：

| C 组 | 启用状态 | 理由 | 触发条件（轮 3） | 确认轮次 |
|---|---|---|---|---|
| C-A 构造可读性 | UNKNOWN | UNKNOWN | 所有项目 | 轮 4 |
| C-B 语言惯用法 | UNKNOWN | UNKNOWN | 轮 3 语言 / 框架确定后 | 轮 4 |
| C-C 重构与技术债 | UNKNOWN | UNKNOWN | 已有代码库 或 生产级以上 | 轮 4 |
| C-D 测试编写 | UNKNOWN | UNKNOWN | 所有项目 | 轮 4 |
| C-E 提交协作 | UNKNOWN | UNKNOWN | 所有项目 | 轮 4 |
| C-F 安全与可观测 | **强制（不可关闭）** | 安全底线，任何档位保留 | 所有项目 | 轮 4 |

本五矩阵由轮 4 质量档位问卷逐模块/逐组确认后填写，并决定哪些 skills / rules / design / product / coding 骨架被裁剪进项目；**未启用 L 组的 `templates/rules/arch-*.md.tpl`（6 个，渲染产物 `rules/arch-*.md`）与 `arch-review` / `adr` / `design-system` / `dependency-cycle`（4 个技能）不得渲染进项目；未启用 D 组的 `templates/rules/detail-*.md.tpl`（6 个，渲染产物 `rules/detail-*.md`）、`detail-design` / `api-contract` / `data-model-review` / `state-concurrency` / `traceability`（5 个技能）与 `templates/design/` 骨架不得渲染进项目；未启用 P 组的 `templates/rules/product-*.md.tpl`（6 个，渲染产物 `rules/product-*.md`）、`product-design` / `roadmap` / `experiment-design` / `product-positioning`（4 个技能）与 `templates/product/` 骨架不得渲染进项目；未启用 C 组的 `templates/rules/coding-*.md.tpl`（6 个，渲染产物 `rules/coding-*.md`）、`coding-implement` / `commit-checkpoint` / `self-repair-loop` / `secure-coding` / `observability-instrument`（5 个技能）与 `templates/coding/` 骨架不得渲染进项目**；**C-F 安全底线例外，任何档位都保留 `docs/coding/secure-coding.md` 与 `docs/coding/observability.md`**。主体 81 + 附录 L 36 + 附录 D 36 + 附录 P 36 + 附录 C 36 = **225 本**，五套编号独立校验、合并报告（⭐ 合计 38 个）。

## 六、上游状态

UPSTREAM_STATUS: pending

上游仓库的拉取、失败降级与合并记录属于 bootstrap 阶段 0；本文件不预设 `MERGED` 或 `UNREACHABLE`，实际结果写入 `docs/upstream/merge-notes.md` 后再同步到本节。

## 七、冲突记录

| 编号 | 冲突项 | 模板默认值 | 项目实际 | 上游沉淀 | 书单模块 | 裁决 | 来源日期 |
|---|---|---|---|---|---|---|---|
| C-1 | UNKNOWN | UNKNOWN | UNKNOWN | UNKNOWN | UNKNOWN | UNKNOWN | UNKNOWN |

冲突按「用户本轮确认 > 探测事实 > 上游沉淀 > 书单原则 > 模板默认值」裁决；无法裁决时单独询问用户，不静默选择。

## 八、下一步

1. 四轮问卷已于 `2026-12-27` 确认；后续如补充商业模式、OMTM、决策权归属或签收 `G1–G5.5` Gate，须经人工明确确认后更新第四节（不得把 `pending` 写成已确认）。
2. 当前工程推进以 `docs/sdd/v3/`（`SPEC-V3-01..05`）与 `docs/adr/ADR-025-V1-API-STABILITY-CONTRACT.md` 为准；保持 `crates/` 严格 `11` 核心 crate（`ADR-018`）与 `AGENTS.md <= 3000` chars。
3. 规则生成属于 bootstrap S6；未经人工确认不调用 `scripts/generate-rules.sh`。
