# ADR-015:依赖面实然化枚举(L6 工具面与 shell 系入闸)

状态:已接受 · 日期 2026-12-13 · 来源:ui-framework-REVIEW-2026-12-13.md M-4/M-5 · 详设:docs/design/PHASE-8-DEPSURFACE-GATE-M2.md

## 背景

红线 1/2/2b 的静态对拍表 `forma-harness/src/arch_gate.rs::allowed_path_deps` / `allowed_externals`
仅枚举 L1/L2 六 crate(kernel/design/layout/text/render/engine),其余 13 个 crate
(L6 工具面 ax/cli/harness、运行时 runtime-ts、前端 DSL 与 shell 系、parity)整体逃逸对拍,
仅以 unlinted 行提示。评审判定:forma-ax 实际 6 crate 依赖、forma-cli 直依 engine 超出
ai-native §1.3 允许表(且该表自身 forma-cli 双行冲突)、10 条外部依赖未登记——门禁对
这些既成事实零约束力(B-2 已修解析面,本 ADR 补决策面)。

## 决策

1. **对拍表全量枚举**:`allowed_path_deps` / `allowed_externals` 覆盖全部 19 个 workspace crate,
   表值与各 Cargo.toml 实然依赖一致(含 dev-dependencies 与 target 嵌套表)。表即现实:
   新增任何依赖必须先改 `docs/design/DEPENDENCY-REGISTRY.md` 与本表,否则 `forma arch-lint` exit 2。
2. **forma-ax 全栈只读依赖溯源豁免**:ai-native §1.3 允许表由「仅 forma-kernel」修订为
   kernel(只读视图 + 受限 ActionDispatcher)+ layout/text/design/render/engine(快照渲染与
   无头仿真只读面)+ dev rust-dsl。理由:UI-as-API/@eN 快照要产出布局树、字形与像素
   (capture_frame 复用 render::encode_png),MCP 工具面本质是全栈只读投影;方向仍严格自下而上,
   kernel 红线不受影响。§3.1「forma-ax 仅经内核受控接口访问状态」按本 ADR 读作「状态写回仅经内核受控接口」。
3. **forma-cli 直依 forma-engine 溯源豁免**:ai-native §1.3 两行(无头子命令行 / 扩展行)合并为
   单行,允许集 = harness、ax、engine、kernel、layout、render。理由:无头测试运行器与
   bench 仿真需要直接驱动 engine tick(不经 ax 协议层),CLI 是 L6 收口分发器,直依
   L2 引擎与 L1 层属编排职责;依赖方向不跨层倒挂。
4. **未登记 crate 通道保留**:`lint_crate` 对表外新 crate 仍跳过并经 unlinted 显式报告;
   填表后当前 workspace unlinted 集为空,该通道转为未来新 crate 的逃逸警报。

## 放弃的方案

- **立即削减 forma-ax/forma-cli 依赖面**:需拆 MCP 工具面与无头运行器为独立 crate,
  牵动 ai-native §2/§5 与既有子命令契约,风险与收益不匹配;留作后续 PHASE 演进项。
- **对拍表改为读取 DEPENDENCY-REGISTRY.md 动态解析**:运行时解析 markdown 把门禁
  正确性绑定到文档格式,违背静态表零依赖原则;两处同步由 AGENTS.md §2 登记纪律约束。

## 影响

- `arch_gate.rs`:两张表扩至 19 crate;`lint_crate` 文档注释更新(None=未登记,unlinted 通道);
- `DEPENDENCY-REGISTRY.md` 增补 syn/rquickjs/serde_json(runtime-ts)/objc2 四件套(shell-web-demo 并行);
- `ai-native-harness-and-governance.md` §1.3 forma-ax 行扩、forma-cli 双行合一;
- 新增负向测试 2 条 + 真实 manifest 防回归锚 1 条;arch-lint 全 workspace exit 0 且 unlinted 为空。