# PHASE-8-CHURN-GATEBACKFILL-M1 详设

规范出处:ai-native §6.4(并发门禁 L2 `churn_lt_012`,Churn <0.12)。
前置:PHASE-8-CHURN14D-M1(提交 9ffc2fd)已提供 `collect_commit_files`/`churn_ratio` 实测口径;
PHASE-8-GATE-PROMOTE-M1 的 promote 路径已有 bench 快照回填先例
(`merge_bench_snapshot`:显式输入优先,快照只填缺省,过期不回填)。

## 范围

仅 `forma metrics promote` 路径(lib.rs promote 分支):GateInputs 缺省 `churn_14d` 时,
用与 report 相同的实测口径自动回填。report/check 的 `check_parallel_gate` 展示路径不变。

## 口径(唯一,与 CHURN14D-M1 一致)

- 采集:`collect_commit_files(repo, config.window_days)`(缺省 14 天窗口)。
- 翻修回看窗:`CHURN_FOLLOWUP_DAYS=14` 天。
- 空窗口/无 git → `None` → 不回填,judge 维持 `unknown`,零幻觉。

## 决策

- 新增纯函数 `metrics::merge_churn_auto(inputs, churn: Option<f64>) -> GateInputs`:
  `inputs.churn_14d` 为 `None` 且实测 `Some(v)` 时填入;显式 gate-input 值永远优先。
- promote 输出 JSON 追加 `"churn_source"`:`"measured"`(实测回填)/`"gate-input"`(显式)/`"null"`(无数据)。
- 不改 GateInputs 结构、不改 judge 阈值(0.12);不改 promote_gate 状态机。

## 非目标

- 不写回 gate-input 文件(输入文件保持只读)。
- 不接入 DER/HCE/VT(仍需外部数据源)。
- report 路径的展示 churn 不参与 promote 判定(判定只走 promote 分支)。

## 验收

1. gate-input 无 churn_14d + 仓库可测 → promote 输出 churn_source="measured",judge 收到实测值。
2. gate-input 显式 churn_14d → 不被实测覆盖,churn_source="gate-input"。
3. git 不可得/空窗口 → churn_source="null",churn_lt_012 进 unknown。
4. 测试:merge_churn_auto 三分支纯函数测试 + promote 端到端各一;mac+podman 双平台门禁全绿。
