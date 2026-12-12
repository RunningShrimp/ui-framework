# PHASE-8-REDLINE-CI-M2 · §8.3 Phase 3 红线入 CI 门禁链(对账缺口②)

规范出处:§8.3 Phase 3 红线 + PHASE-8-PHASE3-REDLINE-MEASURED-M1(判定面已就绪)。
此前 `forma injection` 只能手动跑;M2 把两条确定性红线作为 CI/gate 步骤:

- **injection**:对抗测试未 100% 拦截 → exit 非零(`run_injection` 已有 EXIT_SECURITY)。
- **checkpoint drill**:三级检查点回滚演练(create/list/restore)失败 → 非零。
  (既有 `checkpoint drill` 能力,此前只藏在 metrics report 内部)

## 改动(三处同步,保持 rehearse-ci 与 ci.yml gates job 对拍口径)

1. `scripts/gate.sh`:追加 `injection redline`、`checkpoint drill` 两步。
2. `scripts/rehearse-ci.sh`:gates job 复刻区追加同样两步。
3. `.github/workflows/ci.yml` gates job:追加同名两步骤(informational→阻断式:
   套件纯内存确定性,无外部依赖,可阻断;失败 exit 非零)。
   drill 用 `forma metrics report --check-parallel-gate`?——不,直接用
   `forma checkpoint create/list/restore --repo . --session ci-drill --step 0` 三连。

## 验证

本地跑 `bash scripts/gate.sh`(全绿)+ `bash scripts/rehearse-ci.sh`(全绿)
→ 提交;podman 面由既有 cross-check 覆盖,不重复。
