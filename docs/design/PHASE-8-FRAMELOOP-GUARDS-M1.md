# PHASE-8 · Frame-Loop Guards M1:单帧重排复合封顶(M-8)与守卫接线(M-9)

## 1. 锚点与问题(评审 ui-framework-REVIEW-2026-12-13.md)

- M-8:规范红线「单帧重排 ≤4 轮」(core-engine §4.1)与实现矛盾——`run_layout_passes`
  每轮 ≤`MAX_LAYOUT_PASSES`(4) 熔断,但文本收口(P4 前置两遍测量失配)会清缓存重算,
  外层 settle 循环再跑一轮;`MAX_TEXT_SETTLE_ROUNDS`(engine.rs:66,=1)未在规范登记,
  复合上限(≤4×(1+1)=8 遍)无显式封顶会计。
- M-9:五个守卫无生产调用方——`check_tree_mutation`(kernel/schedule.rs:144)、
  `drain_errors`(kernel/reactive.rs:565)、`ladder::decide`(render/ladder.rs:54)、
  `is_degraded`(render/gpu_window.rs:325)、`TransactionLog::rollback`(kernel/transaction.rs:146)。

## 2. 设计

### 2.1 M-8:复合封顶 + 规范登记

1. core-engine §4.1 常量块登记 `MAX_TEXT_SETTLE_ROUNDS=1`(engine 内部常量),并把
   「单帧重排 ≤4 轮」措辞精确化:**单次** P3 布局 pass 循环 ≤`MAX_LAYOUT_PASSES`(4) 轮;
   文本收口至多追加 `MAX_TEXT_SETTLE_ROUNDS`(1) 轮清缓存重算;复合硬上限
   `MAX_LAYOUT_PASSES × (1 + MAX_TEXT_SETTLE_ROUNDS) = 8` 遍,由引擎帧内计数熔断。
2. engine 新增 `const fn composite_layout_cap() -> u32`;settle 循环每轮累计
   `layout_passes`,超过 cap 即返回 `FormaError::LayoutThrash { passes }`(防御性熔断:
   现行常量下不可达,但 settle 轮数或调度策略日后变化时第一时间暴露,不静默放宽)。
3. `docs` 子命令常量节(docs.rs:240)与 `MAX_LAYOUT_PASSES` 并列输出该常量。

### 2.2 M-9a:drain_errors → tick 帧末消费(reactive.rs:556 注释的「宿主」)

`tick_with_inputs` 帧末(写守卫解除后)调 `graph.drain_errors()`,错误数计入
`TickReport.reactive_errors: usize`(新字段;TickReport 字面量仅 engine.rs:2714 一处)。
图内错误不再无界累积(内存 + 可观测),宿主拿帧级证据;错误语义不变(判负仍走 Err)。

### 2.3 M-9b:check_tree_mutation → runtime-ts 桥突变入口

forma-runtime-ts 桥是唯一被宿主(JS)在帧间/帧中直接调用的树突变面。三个突变方法
(`append_child`/`remove_node`/`insert_before`)与元素构造路径在变更 `engine.tree` 前
调 `self.engine.scheduler.check_tree_mutation()`,守卫区间 [P3,P7] 内返回
`GuardViolation`(经既有 `fail_err` 通道映射 JS -1)。现行时序下桥调用落在帧外
(守卫不触发,零行为回归);未来重入/并行帧时该契约有真实执行点。

### 2.4 M-9c:ladder::decide → gpu_window 重建失败路径

`rebuild_device` 在 `request_device_pair` 失败时调 `ladder::decide(&LadderInputs {
gpu_device_lost_unrecoverable: true, ..Default::default() })`,把决策原因并入返回的
`CapabilityDenied.reason`(宿主据此切 CPU 阶梯)。完整 GPU 后端集成消费整条阶梯
属独立大里程碑(PHASE-7-RENDER-LADDER-M1 §1 既定);M1 先把决策引擎接进唯一存在的
GPU 故障路径,`is_degraded` 的置位(acquire_presentable)与查询语义不变。

### 2.5 M-9d:transaction rollback——已接线,登记勘误

评审所列「rollback 仅标记」已被 §5 M1(9c17034)收口:harness `AutoAnchor`(checkpoints.rs:164)
在生产路径调 `TransactionLog::rollback`,breaker Trip 语义 = rollback to last_green
+ escalate。本批不改代码,仅在此登记勘误。

## 3. 测试(行为化命名)

1. engine:`composite_layout_cap_equals_registered_bound`(= 8,与 §4.1 登记一致)。
2. engine:`tick_drains_reactive_errors_into_report`(构造已记录错误的图 → tick →
   `report.reactive_errors ≥ 1`,且错误不终止帧)。
3. runtime-ts:`bridge_mutations_reject_during_write_guard`(scheduler 推进到 P3 后
   append_child/insert_before/remove_node 全部 -1,`fail_err` 通道;帧外恢复 0)。
4. render:`rebuild_failure_reports_ladder_decision`(gpu feature 线;纯函数路径)。

## 4. 非目标

GPU 后端整条阶梯集成、shell 构建期树突变守卫(帧外合法)、reactive 错误的结构化
上抛语义变化(仍 Err)。

## 5. 验证

mac 五门(fmt/clippy/test/arch-lint/agents)+ podman workspace 全量双跑;
`forma docs` 常量节含 MAX_TEXT_SETTLE_ROUNDS=1;全绿后提交。
