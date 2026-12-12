# PHASE-8-METRICS-EVIDENCE-BASELINE-M1 · 外部证据基线落地

规范出处:ai-native §6(外部数据源)、§8.3 红线对拍 ◐「HCE 外部基线未建」。
前置:PHASE-8-EXTERNAL-EVIDENCE-M1(load_external_evidence/merge_external,只填空优先级链)、
PHASE-8-HCE-ECHO-M1(`metrics hce --save-evidence` 片段写入)。

## 目标

外部证据文件 `docs/evidence/external.json` 至今无人创建(缺文件 → unknown,无假数字,正确但
不可操作)。本里程碑给 CLI 一对轻量子命令,把「建基线」变成一步操作:

1. `forma metrics evidence --init`:写模板文件(全字段显式 `null`,附 `_comment` 说明)。
   已存在则拒绝覆盖(exit 2,防踩真实数据)。目录不存在自动创建。
2. `forma metrics evidence --check`:只读体检——逐字段报告 filled/unknown,`verdict`
   = `baseline-complete`(DER/P0/P1/HCE/VT 判定字段齐)/`baseline-partial`/`absent`(文件缺失,
   exit 0,不视为错误)。JSON 信封 `{command:"metrics-evidence",path,verdict,fields:{...}}`,
   `--format md` 出清单文本。

## 范围

- 仅读/写 `--external-evidence` 显式路径,缺省 [`DEFAULT_EXTERNAL_EVIDENCE`]。
- 判定语义零改动:evidence_check 不调用 merge_external,不碰 gate/promote。
- schema 沿用 ExternalEvidence(source/trr/pass1/der/p0_escapes/p1_escapes/hce_pp/vt_median_min);
  template 额外 `_comment` 字段由 serde 默认忽略(deserialize 不 deny_unknown_fields)。

## 验证

- 测试:evidence_check_reports_filled_and_unknown_fields / evidence_init_refuses_existing /
  evidence_init_template_roundtrips(模板可被 load_external_evidence 读回)。
- 冒烟:`evidence --init` → `evidence --check` verdict=absent→partial;重复 init 拒绝。
- 双平台门禁 gate.sh --with-linux 全绿后提交。
