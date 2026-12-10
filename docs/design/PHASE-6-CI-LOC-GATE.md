# CI-C-M1 · kernel LOC 预算门禁入 CI(含远端 CI 现状审计)

日期:2026-12-10(Round 129,基于 HEAD `458c449`)。动机:白板候选「远端 CI」经审计口径不符——`.github/workflows/ci.yml`(gates 三平台矩阵:fmt/clippy/test + no_std + wasm32;ws-smoke;android-ndk-smoke;portable-cross-check)与 `e2e-cron.yml` 早已存在,`scripts/rehearse-ci.sh` 提供无 remote 时的本地复刻证据。真实缺口两项:

1. **门禁缺 kernel LOC ≤15000 检查**(AGENTS.md 明文预算,CI 与复刻脚本均未执行);
2. 仓库无 git remote,Actions 从未实际运行(仅 yaml 解析 + 本地复刻可证)。

## 改动

- `.github/workflows/ci.yml` gates 任务新增 `kernel LOC budget` 步骤(Linux 档执行一次):`find crates/forma-kernel -name '*.rs' | xargs wc -l` 总行数 ≤15000,超限即失败并打印 `forma-kernel LOC: N / 15000`。
- `scripts/rehearse-ci.sh` 同步追加同口径 `kernel LOC budget (<=15000)` 步骤,保持「复刻脚本 = CI 步骤一一对应」。

## 验证

- `bash scripts/rehearse-ci.sh` → RESULT: PASS(含新 LOC 步骤;8083/15000);
- `ruby -ryaml` 重新解析 ci.yml 通过。

## 遗留

- 远端运行验证依赖用户配置 remote 后首推;yaml 语法与步骤语义已由本地复刻覆盖。
- 显存水位候选继续随 GPU 后端顺延。
