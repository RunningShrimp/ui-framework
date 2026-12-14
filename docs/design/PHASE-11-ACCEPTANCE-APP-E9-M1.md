# PHASE-11: 验收应用 E9-M1 — 变更审批与故障处置工作台(无头核心)

- 状态:已裁决(2026-12-14)
- 依据:验收计划 §3(P0 功能 F1–F13)、§8.2 阶段三;E1–E5 已关账。
- 范围裁定:E9 为多里程碑项。本详设定义 M1 并显式声明后续里程碑移交面,不做隐性缩窄。

## 1. 里程碑切分

| 里程碑 | 内容 | 状态 |
| :-- | :-- | :-- |
| M1(本轮) | crate 骨架 + F1(10k 虚拟列表+选择)+ F3(三类风险动作)+ F4(HITL 台账)+ F8(审计对账+哈希链落盘)+ F13(无头确定性) | 本详设 |
| M2 | F2 详情编辑区(多行文本/IME 组合/撤销重做)+ F5 全键盘可达+焦点环+完整语义树 E2E + F6 自适应矩阵回归(15 断点×4 模态×3 对比度) | 后续轮,基于 RichEditor/text_*_demo 既有底座 |
| M3 | F7 Agent 面板(内嵌 MCP 读 @eN 快照/只读工具/受控变更) + 审计视图 UI 完整化 | 后续轮,基于 AxServer/UiActionRegistry(agent_host_demo 形态) |
| 阶段四(验收期) | F9 8 端同一断言集 / F10 折叠 9 态+多窗 / F11 跨端接续 / F12 原生外壳 | 运行级验证,依赖 E10 8 端资源;E9 计划翻转时如实注记 |

## 2. 结构与依赖

```
crates/forma-acceptance-app/
  src/model.rs     领域模型:变更单存储/选择/状态迁移(确定性种子,零随机)
  src/workbench.rs 视图装配:工具栏三类按钮 + CollectionView 虚拟列表 + 审计视图
  src/actions.rs   治理接线:GovernanceGate 三风险工具 + HitlLedger + AuditJournal
  src/headless.rs  无头场景:VirtualClock + CpuBackend + 固定脚本 → 可复现哈希
```

- path 依赖:forma-ax / forma-engine / forma-kernel / forma-layout / forma-render / forma-rust-dsl。
- 外部依赖:`serde_json = "1"`(GovernanceGate::execute 参数载体)——已登记 DEPENDENCY-REGISTRY.md 并同步 arch_gate allowed_externals;其余零外部。
- 业务源码纪律:全 crate 零 `cfg(target_os)` 分支、零平台 SDK 引用(可过 arch-lint --gate g1)。

## 3. 行为定义(M1 验收行为测试)

1. F1:`CollectionView` 10,000 行,窗口节点数有界(视口+overscan,不随 total 增长);
   mount→update(滚动/选择变化)走 M5 键控差量,行 key `row-{index}`;
   选中行经 `AxStates::SELECTED` 进语义树。
2. F3:批准=ReadOnly(直接执行,审计 Allowed);驳回=ReversibleMutation
   (事务检查点 commit,审计含 checkpoint);回滚删除=Destructive。
3. F4:破坏性动作无证明→Blocked 审计 + `HitlApprovalRequired`;`InputSource::Agent`
   确认被拒且请求保留待决(应用层留痕 refusals);人类确认签发一次性证明,
   execute 核销;同 serial 重放→redeem 失败→Blocked 审计。
4. F8:审计视图行与 `gate.audit().records()` 一一对应(seq 键控);
   每条执行同步 `AuditJournal::append`(actor/session),`verify_dir` 通过,
   哈希链尾随调用数增长。
5. F13:同一脚本(VirtualClock 固定刻度 + CPU 渲染)两次运行 rgba sha256、
   审计 tick、节点数完全一致;滚动场景节点数不随 10k 行增长。

## 4. 门禁设计

- `cargo test -p forma-acceptance-app`(新增行为测试,check 水位只增不减)。
- `arch-lint`(新 crate 注册 allowed_externals/allowed_path_deps 两表)。
- `arch-lint --gate g1 --path crates/forma-acceptance-app`(业务源码平台 SDK 针扫描)。
- 全量 scripts/gate.sh 12 步;先提交后门禁(drill 锚当前跟踪态快照,E7 后安全)。

## 5. 风险与移交

- F2 文本栈/IME 深度(组合输入、选区、撤销栈)不在 M1,M2 详设另行评审。
- F7 面板需要 MCP 快照工具与 Token 上限断言,M3 落地。
- `AuditVerdict` 无 Display,审计视图用 Debug 变体名(Allowed/Blocked/Approved)。
- CollectionView 行闭包持有选择快照;选择变化经 `update` 重建视图差量生效。