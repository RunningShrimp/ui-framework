# PHASE-8-ARTIFACT-ENVELOPE-M1:失败诊断包对齐 FormaDiagnosticEnvelope

规范锚点:ai-native §4.5(失败自愈诊断包,summary.json 应为标准
`FormaDiagnosticEnvelope` 形制)+ §2.5(信封 JSON Schema)。

## 1. 范围

| 能力 | 本里程碑 | defer |
| --- | --- | --- |
| summary.json 顶层补 `mode`/`truncated`/`token_estimate` 字段 | ✅ | — |
| diagnostic 条目补 `invariant`/`location`/`node_id`/`doc_ref`/`fixable`(§2.5 字段齐平,null 显式) | ✅ | — |
| suggested_patch 升级为可运行复现命令(带 `--seed <n>` 与 FORMA_TEST_SEED 说明) | ✅ | — |
| `event_trace.jsonl`(失败前 5 帧) | — | 需 forma-test 帧循环 trace 面,M2 |
| `snapshot_compact.yaml` / `visual_diff.png` | — | 需 vello_cpu 离屏捕获,M2 |

`event_trace/snapshot/visual_diff` 依赖帧循环只读探针与离屏光栅产物,M1 只做
信封字段对齐——这是「错误即 Prompt」的最低闭环。

## 2. 设计

### 2.1 顶层字段

- `mode`:现取 `"headless-tier<N>"`(run_tests 无 diff/audit 语境;自描述即可)。
- `truncated`:`raw.log` 是否被摘要截断(snippet 长度 == MAX_SNIPPET_CHARS 时 true;
  raw.log 本体不截断)。
- `token_estimate`:summary.json 全文字符数 / 4(§2.5 粗估口径),控制容预算
  (<2,000 tokens 由调用方 cap 兜底)。

### 2.2 diagnostic 条目

在 M1 已有 `code/slice/severity/category/reason/context_snippet` 基础上补:

- `fingerprint`: null(§3.4 语义指纹属 M3 棘轮对拍,此处显式 null)。
- `invariant`: null(run_tests 不携带 EI 编号;矩阵路径已带 EI-xx)。
- `location`: null(cargo 文本行号解析脆,defer)。
- `node_id`: null。
- `doc_ref`: `"docs/architecture/ai-native-harness-and-governance.md#45-失败自愈诊断包"`。
- `fixable`: true(行为测试失败属机械复现类)。
- `suggested_patch`:改为一行可运行复现命令:
  `FORMA_TEST_SEED=<seed|unset> cargo test -p forma-<slice> && forma test --slice <slice> --tier <tier> [--seed <seed>]`,
  Agent 拿到即可粘贴执行(§2.5「错误消息本身即为高质量单轮修复 Prompt」)。

### 2.3 实现

`crates/forma-harness/src/run_tests.rs::write_bundle` 的手拼 JSON 改为
`serde_json::json!` 宏组装(forma-harness 已登记 serde/serde_json,Level C);
测试:失败 bundle 断言新字段齐平 + seed 出现在 suggested_patch + token_estimate>0。

## 3. 兼容

顶层仅增字段、diagnostic 仅增字段,旧消费方(忽略未知字段)不受影响;
`deferred` 数组保留(M2 落地的 artifact 名仍在列)。
