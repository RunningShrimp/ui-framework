# ADR-001：微内核架构与无 WebView 同构双语言前端（Rust Kernel + Forma-TS / Forma-Rust）

- **状态**：已采纳（Accepted）
- **日期**：2026-12-09
- **关联文档**：
  - [2026 主流跨平台 UI 框架体系深度调研与 AI 友好度评估报告](../research/ui-frameworks-survey-report.md)
  - [FormaUI 核心引擎架构与人体工学 API 设计规范](../architecture/core-engine-and-ergonomic-api.md)

---

## 1. 背景与决策驱动（Context & Decision Drivers）

在前序 10 款主流 UI 框架调研与《AI 友好型开发框架特征》实证分析中，核心矛盾集中在“系统级性能/体量”与“人类上手速度/AI 一次通过率”的双重撕裂：

1. **资源与渲染确定性**：Electron 虽具备极高 AI 代码通过率（9.8/10），却背负 106 MB+ 安装包与多窗口 400 MB+ 内存；Tauri 虽将安装包压至 1 MB，但 Windows 仍依赖 ~142 MB WebView2，且面临 WebKit/Chromium 渲染割裂。
2. **多语言胶水与 LLM 语料现实**：Multi-SWE-bench 与 Evil Martians（2026-11）实证表明，繁琐的静态类型体操、多语言跨桥构建链路（如 C++/QML/CMake、TS/Rust/Capabilities）显著拉低编码 Agent 的首次通过率与迭代速度；反观扁平声明式 JS/TS 语料最丰富、热重载最快。
3. **底层图形/布局生态收口**：Linebender 生态（`Taffy`、`Parley`、`Vello`、`AccessKit`）与 `wgpu` 均原生以 Rust 实现，提供无 GC 停顿、内存安全、全平台统一抽象与零着色器编译抖动（Sparse Strips）能力。

---

## 2. 备选方案评估（Considered Options）

| 维度 | 方案 A：纯 Rust 全栈（内核 + 业务） | 方案 B：Rust 内核 + 私有模板 DSL（类 Slint） | 方案 C：纯 Go 全栈 + 自研 GPU | **方案 D（采纳）：Rust 微内核 + 无 WebView 同构双前端（Forma-TS 主推 / Forma-Rust 原生）** |
| :--- | :--- | :--- | :--- | :--- |
| 渲染/布局生态集成 | 零胶水直连 `Taffy`/`Parley`/`Vello`/`wgpu` | 零胶水直连 | 需大量 CGo/purego 封装或从零重写布局/排版/无障碍 | **零胶水直连完整 Linebender + `wgpu` 现代栈** |
| 人类学习曲线 | 高（借用检查器、生命周期、编译耗时） | 中（需另学 DSL 语法与宿主绑定） | 低（Go 语法简单编译快） | **极低（业务层默认使用扁平 TypeScript，10 行上手）** |
| AI Pass@1 与语料密度 | 中偏低（复杂生命周期与慢编译拖慢内环） | 低（私有 DSL 存在严重 LLM 语料冷启动） | 中（Go 后端强，但 Go 声明式 UI 语料极少） | **极高（Forma-TS 复用全球最高 TS/JSX 语料 + `<80ms` 热重载）** |
| 体积与内存基线 | 极佳（`< 6 MB` / `< 20 MB RAM`） | 极佳（`< 6 MB`） | 优良（`~8–15 MB`） | **极佳（Forma-TS 嵌入 QuickJS-NG 仅增 ~1.2 MB，单文件 `< 8 MB`、空闲 `< 25 MB`；Forma-Rust `< 6 MB`）** |
| 可扩展与鲁棒性 | 高，但业务热重载困难 | 中，跨 DSL 调试链路割裂 | 中，GC 帧抖动需额外治理 | **极高（微内核 `<15k LOC` + 双前端共享 1:1 同构 API、语义树与 Harness）** |

---

## 3. 架构决策（Decision）

1. **采用 `< 15k LOC` 极薄 Rust 微内核（`forma-kernel`）**：
   - 内核仅承担六项最小职责：稳定 `NodeId` Arena 存储、Glitch-Free Push-Pull Signals DAG、SoA 保留节点树与 16-bit 脏标志调度、事件/焦点总线、Capability 注册表与事务 Checkpoints。
   - 布局（`Taffy`）、文本（`Parley` + `HarfBuzz`）、渲染（`wgpu` + `Vello Sparse Strips` + `vello_cpu` Headless）、无障碍（`AccessKit`）、OS 壳层桥接与设计语言包（DLP）全部作为单向 Trait 扩展子系统，严禁任何子系统反向污染内核。
   - 内核代码强制遵循 **Flat Rust for Agents** 约束：使用句柄/索引替代跨结构生命周期参数、限制泛型嵌套深度，确保内核自身亦对 AI 维护高度友好。
2. **业务应用层采用“无 WebView 同构双前端”**：
   - **默认主推轨道 `Forma-TS`**：通过轻量零 DOM 的 **QuickJS-NG / Wasm 宿主**（约 1.2 MB，无浏览器/Chromium/WebView）运行扁平声明式 TypeScript 代码，支持 `< 80 ms` 亚秒级状态保留热重载；明确禁止类型体操（严禁过度条件类型与深层泛型），确保人类易读与 AI 高 Pass@1。
   - **系统原生轨道 `Forma-Rust`**：为极致体量（`< 6 MB`）、高吞吐计算、嵌入式 Linux 或纯 Rust 团队提供与 Forma-TS **1:1 语义、原语名、Token 与测试断言完全同构**的原生 API，支持零重写渐进下沉热点模块。

---

## 4. 量化红线与演进后果（Consequences & Budgets）

- **硬性能预算**：桌面 Release 单文件 `< 8 MB`（Forma-TS）/ `< 6 MB`（Forma-Rust）；单窗口空闲内存 `< 25 MB`；冷启动 `< 150 ms`；120Hz 帧预算 `8.33 ms` 且首帧零 JIT 着色器编译卡顿。
- **正面收益**：同时获得 Rust/Linebender 的底层性能安全性与 TypeScript 的全球最强 AI/开发者生态；彻底消灭 WebView 渲染碎片化与百 MB 体积膨胀。
- **需管理的权衡与缓解措施**：
  - *双前端 API 漂移风险*：通过单一 Rust Schema 自动生成 Forma-TS `.d.ts` 绑定与 Forma-Rust API 签名，并在 CI 中用同一套 `FormaBench` 行为测试用例双端互检。
  - *JS/Native 跨边界批处理开销*：Signals 更新与树变更采用批量平坦指令缓冲（Flat Command Buffer）跨边界提交，绝不做逐属性同步跨桥调用；高频动画与手势完全留在 Rust 内核线程执行。
