# PHASE-8 · 一键本地门禁 gate.sh M1

规范出处:AGENTS.md §1(4-Step Workflow 第 4 步 Verify & Converge)、ai-native §6.4
(L1 门禁 = check_fast + audit,本脚本把它们串成一条命令,减少逐条手敲遗漏)。

## 目标

`scripts/gate.sh`:一条命令跑完整 AGENTS.md 全绿门禁 + promote 链,失败即停。

## 设计

1. **步骤链**(`set -e`,任一步失败立即退出非零):
   1. `cargo fmt --all --check`
   2. `cargo clippy --workspace --all-targets --all-features -- -D warnings`
   3. `cargo test --workspace`
   4. `cargo run -q -p forma-cli -- arch-lint`
   5. `cargo run -q -p forma-cli -- agents --check`
   6. `cargo run -q -p forma-cli -- check --fast`
   7. `cargo run -q -p forma-cli -- metrics report`
2. **不用裸 `audit`**:CLI audit 自带确定性违例 fixture
   (crates/forma-cli/src/audit.rs:53 内置 10×10 小按钮),裸跑恒 exit 3;
   门禁语义由 `check --fast` 承接——它内部委托 audit 并按
   `.forma/check-baseline.json` 只拦**新增**违例(baseline 缺失时首拍建档)。
2. **退出码**:步骤自身退出码透传;全过打印 `RESULT: PASS` exit 0。
3. **旗标**:
   - `--with-linux`:追加 podman rust:1.99-trixie 交叉验证(慢,默认不跑)。
   - `--with-wasm`:追加 wasm32 forma-shell-web 构建。
4. **不进 promote**:promote 改变棘轮等级,由开发者显式决策,不藏在默认链里。
5. 纯编排层,不改 CLI。

## 验证

- `bash scripts/gate.sh` 全步 PASS。
- 故意破坏性冒烟不需要(每步已在 CI 验证过);验证 --with-wasm 组合。
