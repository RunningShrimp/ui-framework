# PHASE-8-EVIDENCE-TEMPLATE-TRIAGE-M1 — 外部证据模板落库 + 分诊接入

出处:ai-native §6(外部证据面)、§8.2(metrics 元环分诊)。前置:PHASE-8-METRICS-EVIDENCE-BASELINE-M1(baa74cc)。

## 目标

1. **模板落库**:仓库提供 `docs/evidence/external.json`(与 `evidence_init` 模板同构、全 null),
   团队/CI 有稳定的唯一填写位;`metrics evidence --check` 对真实仓库路径开箱可判 partial。
2. **分诊接入**:`forma metrics triage` 的 run_triage 路径同样自动加载外部证据
   (显式 `--external-evidence` 优先,约定路径静默缺省),让分诊报告的判定输入与
   report/promote 同链(§6.2 同口径证据)。

## 设计

### A. 模板落库

- 新文件 `docs/evidence/external.json`,内容 = `metrics.rs::evidence_init` 写入的模板逐字节一致
  (source 字段 `"human"`;8 个证据字段全 null)。
- 对拍测试放 `metrics::tests`:`repo_template_matches_init_template` —
  读 `../../docs/evidence/external.json`(相对 workspace crate 目录,测试用
  `env!("CARGO_MANIFEST_DIR")` 拼绝对路径),反序列化为 `ExternalEvidence`,并与
  `evidence_init` 的模板字符串语义相等(serde 比较而非字符串比较,容忍键序)。
- `evidence --check` 无需改动:文件已在约定路径,partial 语义自动成立。

### B. triage 接入(lib.rs `parse_metrics` triage 分支)

- `TriageConfig` 增字段 `external_evidence: Option<PathBuf>`(缺省 None)。
- `run_triage` 开头:路径 = repo(用 `--repo`,与 report 同源)join 显式或约定路径;
  `load_external_evidence` 失败 → usage error(与 gate/promote 同口径);存在则把
  `der` / `hce_pp` 等字段并进输出 JSON 的 `external` 段(只读展示,不参与信号判定——
  分诊判定仍以遥测矩阵为唯一事实源,证据仅作上下文回显)。
- md 输出追加一行 `External evidence: partial|complete|absent`。

### 边界

- triage 判定逻辑(triage.rs::triage)不动;证据不进阈值,不产生新信号。
- JSON 输出新增顶层 `external` 对象,旧键不变(附加非破坏)。

## 验收

- `cargo test -p forma-cli --lib`:+2(repo_template_matches_init_template、
  run_triage_embeds_external_evidence)。
- `bash scripts/gate.sh --with-linux` 全绿。
- 冒烟:仓库根 `forma metrics evidence --check` → partial;`forma metrics triage --signal churn`
  输出含 `External evidence: partial`。
