# PHASE-8 · CI 门禁链 M1：arch-lint + agents --check + metrics report 进 CI

规范出处:AGENTS.md §1(全绿门禁含 arch-lint)、§4(agents --check 预算门)、ai-native §6.4(metrics 是自治等级的证据采集面)。

## 目标

`.github/workflows/ci.yml` 的 `gates` job 补齐三条 CLI 门禁,并把它们同步进
`scripts/rehearse-ci.sh` 本地复刻,保证"远端 CI = 本地排练"。

## 现状差距

| 门禁 | AGENTS.md 要求 | ci.yml | rehearse-ci.sh |
|---|---|---|---|
| arch-lint | §1 提交门禁 | ❌ 缺 | ❌ 缺 |
| agents --check | §4 预算门 | ❌ 缺 | ❌ 缺 |
| metrics report | §6.4 证据面 | ❌ 缺 | ❌ 缺 |

## 设计

1. **三步全加进 gates job**,插在 `test` 之后、kernel LOC budget 之前:
   - `arch-lint`:`cargo run -q -p forma-cli -- arch-lint`(exit≠0 即挂,门禁性)。
   - `agents budget`:`cargo run -q -p forma-cli -- agents --check`(超预算 exit 3,门禁性;当前 2793/3000)。
   - `metrics report`:`cargo run -q -p forma-cli -- metrics report`(恒 exit 0,信息性——CI 环境无 bench 快照,不得因缺证据挂 PR)。
2. **promote 不进 CI**:promote 依赖本地 bench-run 快照与真跑证据,CI 无法提供;
   棘轮只在有证据的开发机上推进(M1 详设既定)。
3. **rehearse-ci.sh** 在 wasm32 步后追加同样三步,保持排练与 CI 逐条对齐。
4. 不改 CLI 代码;纯编排层改动,复用 Round 237–239 已交付的子命令。

## 验证

- `bash scripts/rehearse-ci.sh` 全 PASS(新增三步可见)。
- mac `cargo test --workspace` 全绿(无代码改动,回归确认)。
- podman 交叉验证 `cargo test --workspace`。
- YAML 冒烟:ruby 解析 ci.yml 确认 jobs 完整。
