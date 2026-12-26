# PHASE-8-TRR-POOLS-M1 · `forma metrics trr` TRR 三池统计

规范出处:`docs/architecture/ai-native.md` §6.2 指标 1——TRR = CI 全绿且成功合入 / 派发总任务数,**按纯 UI 切片 / 跨端适配 / 内核改造三池分别统计**,目标 MVP ≥0.70 / 长期 ≥0.88(UI 切片 ≥0.92)。

## 口径(M1 本地可判定代理)

TRR 全口径需要 CI Webhook + PR 状态机(外部依赖,DER/VT 同批暂缓)。本地可判定的 M1 代理口径,逐条留痕:

- **任务(task)**:窗口内 `Agent-Authored: true` 的 commit(§6.1 trailer 携带 = Harness 派发痕迹)。
- **解决(resolved)**:该 commit 的 `Harness-Audit-Matrix` 携带 `passed` 正整数(审计矩阵通过项 = 本地全绿门禁的落盘凭证)。
- **三池归类**:按 commit 触达路径,优先级 kernel > cross > ui:
  - `kernel` 内核改造:`crates/forma-kernel/`、`docs/architecture/`、`docs/adr/`;
  - `cross` 跨端适配:`forma-parity`、`forma-shell-web`、`forma-runtime-ts`、`forma-rust-dsl` 路径前缀;
  - `ui` 纯 UI 切片:其余(engine/layout/text/design/render/shell/cli/harness/docs-design 等)。
- 归类看**本 commit 自己的文件**,不做历史回溯;CI/PR 数据源接入后(M2+)换算真口径,函数签名不变。

## 设计

- metrics.rs:`TaskPool` 枚举(`Ui`/`Cross`/`Kernel`,Display 用 spec 词)+ `pool_of(files: &[&str]) -> TaskPool`(纯函数)+ `TrrPoolRow{pool,tasks,resolved,ratio: Option<f64>}` + `trr_rows(repo, window_days) -> Vec<TrrPoolRow>`:git log `--format=%H%x1e%B%x1e`(hash 供 `show --name-only`)逐 commit 取 body+files,合并入池。
- 输出:markdown 表(池/tasks/resolved/TRR 行 + 口径脚注)与 JSON 信封(`tool:"forma/trr"`,载荷 `pools` 数组,`None` ratio 记 `null`);`forma metrics trr --window-days N [--json]`。
- 复用 `parse_trailers`/`audit_passed`;不改 §6.1 trailer 契约(池由文件路径推导,不加第 10 行)。

## 验收口径

1. `pool_of` 三分支 + 优先级(kernel 路径压过 cross 路径)。
2. 构造临时 git 仓:1 个 ui 池 resolved(agent+audit passed)+ 1 个 cross 池 unresolved(无 audit passed)→ 行内 ratio 1.0/0.0,overall 正确。
3. 无 trailer / 非 agent commit 不计入 tasks。

## 非目标

不接 CI webhook、不算 PR 时间线 VT;不改 report/promote 既有输出。

## M-6 修订(2026-12-13):最小样本阈值

评审 M-6 实测「TRR 4/4=1.0 小样本失真」。裁决:`trr_overall` 引入
`MIN_TRR_SAMPLE_TASKS = 5`——窗口内合计任务数不足 5 时返回 `None`,
judge 按 unknown 呈现(零幻觉),不把偶然全绿放大成达标证据;池级 ratio
仍如实显示。CI/PR 数据源接入后阈值可按真分母重校。
