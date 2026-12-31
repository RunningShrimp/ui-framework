# SPEC-V5-01: `no_std` 编译断链修复、CI 真实性锁版与安全卫生止血

> **状态**：Draft · **日期**：2026-12-31 · **波次**：Wave 42（`P0-1..P0-5`）  
> **代码基线**：`main` `91798d6` / `dev` `1254fc3`  
> **所属 Crate**：`forma-design`（L2）· `forma-kernel`（L0）· `forma-layout`（L1）· `forma-render`（L1）· `forma-runtime`（L3）· `forma-platform`（L3）· `apps/forma-inspect` · `.github/workflows/` · `scripts/`  
> **追踪审计项**：`FG-01`, `FG-02` (**critical**), `FG-03`, `FG-04`, `FG-07`, `FG-15`, `FG-16`, `FG-17`, `FG-20`, `FG-21`, `T2-RISK-01`, `T2-RISK-05`, `T3-RISK-05`, `T5-R5`  
> **关联文档**：[TASK-CHARTER.md](./TASK-CHARTER.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md)

---

## 1. 现状审计（Grounded at `91798d6`）

| 缺陷 | 精确 `file:line` | 实证问题 |
| --- | --- | --- |
| `no_std` 单测编译断链 | `crates/forma-design/src/state/collections.rs:1121`; `crates/forma-kernel/src/accesskit.rs:1021,1023`; `crates/forma-layout/src/world.rs:1109,1191`; `.github/workflows/ci.yml:190` | `forma-design` `--no-default-features --lib --no-run` 报 `std::time::Instant::now()` 错误并击穿 `ci.yml:190`；`forma-kernel` 16 错、`forma-layout` 6 错（缺 `ToString` 等） |
| `forma-inspect` 测试与硬编码 | `apps/forma-inspect/tests/forma_inspect_e2e.rs:401`; `apps/forma-inspect/src/ui/overlay_pane.rs:144-154` | `--no-default-features` 缺 `TrustCatalog` 诊断断言失败；APCA 叠加层硬编码绿色 `APCA_PASS_RGBA` |
| GPU 早退 / 吞 panic / 递归深度 | `crates/forma-render/src/gpu.rs:2613,2648,2740`; `crates/forma-runtime/src/compute.rs:402`; `crates/forma-kernel/src/reactive.rs:254` | 3 处 `if !super::gpu_available() { return; }` 早退；`ComputePool` `let _ = catch_unwind(...)` 静默丢 panic；`dep_depth` 递归无 `MAX_REACTIVE_DEPTH` 上限 |
| OHOS 泄漏与脚本漂移 | `crates/forma-platform/src/harmonyos/ffi.rs:1778-1799`; `scripts/build-ohos-host.sh:267-435`; `scripts/test-ohos-hap.sh:1612` | `pasteboard_lib_available()` 泄漏 `dlopen` 句柄；内联 `EntryAbility.js` 漏 `setFormFactor`/`applyPcWindowChrome`；测试脚本硬编码 `passed=26 failed=0` |
| CI 漂移与 `SAFETY:` 缺失 | `.github/workflows/ci.yml:464,480`; `.github/workflows/e2e-cron.yml:51`; `scripts/cross-check.sh:101-104`; `examples/forma-shell-web-demo/{pkg,pkg12}` | Miri/ASan 使用未锁版 `nightly`；`wasm-bindgen-cli 0.2.130` 硬编码；缺失 podman 时软跳过；未追踪超大 `pkg/`(9.5MB)/`pkg12/`(3.5MB)；34/519 处生产 `unsafe {` 缺 `SAFETY:`；`tech_T5.json` 错引 `live_ax_attach_e2e` |

---

## 2. 规范性需求（Normative Requirements）

- **SPEC-V5-01-R1（`no_std` 单测编译闭环）**：`forma-design`、`forma-kernel` 与 `forma-layout` 的 `#[cfg(test)]` 模块 MUST 在 `--no-default-features --lib --no-run` 下零错误编译。`std::time::Instant` 基准断言 MUST 使用 `#[cfg(feature = "std")]` 门控或注入单调时钟；缺失的 `alloc::string::ToString` 等 MUST 显式导入。
- **SPEC-V5-01-R2（`forma-inspect` 真实性）**：`apps/forma-inspect` 在 `--no-default-features` 下 MUST 完整通过 `forma_inspect_e2e.rs`（未启用 `mcp` 时断言 `validate_a2ui_jsonl` 诚实 fail-closed stub，`--all-features` 下断言 `TrustCatalog` 与 `DIAG_EI07_HITL_GATED` 诊断）；`overlay_pane.rs` MUST NOT 硬编码 `APCA_PASS_RGBA`，须基于真实前景/背景色计算 APCA 对比度并区分 pass/fail 颜色。
- **SPEC-V5-01-R3（GPU 严格测试、Worker Panic 传播与 `dep_depth` 有界性）**：`crates/forma-render/src/gpu.rs` MUST 删除全部 3 处 `if !super::gpu_available() { return; }` 早退，统一使用严格适配器断言；`ComputePool` MUST 将 worker panic 捕获为显式失败状态并通知任务句柄/错误回调（禁止 `let _ = catch_unwind(...)`）；`ReactiveGraph::dep_depth` MUST 改为迭代或受 `MAX_REACTIVE_DEPTH`（64）守卫，防深链栈溢出。
- **SPEC-V5-01-R4（OHOS 句柄卫生与脚本单一真相源）**：`harmonyos/ffi.rs` 中 `pasteboard_lib_available()` MUST 使用既有 `DlHandleGuard` 自动 `dlclose`；`scripts/build-ohos-host.sh` 生成的 `EntryAbility.js` MUST 同步包含 `setFormFactor` 与 `applyPcWindowChrome`（或改为直接编译 `EntryAbility.ets` 消除双份维护）；`scripts/test-ohos-hap.sh` MUST 动态解析 `FORMA_TEST_RESULT passed=N failed=0` 且要求 `N >= 26 && failed == 0`，禁止硬编码 `passed=26`。
- **SPEC-V5-01-R5（CI 锁版、去软跳过、`SAFETY:` 注释与文档纠偏）**：`.github/workflows/ci.yml` 中的 `dtolnay/rust-toolchain@nightly` MUST 锁定精确日期版本（如 `nightly-2026-XX-XX`）；`e2e-cron.yml` MUST 从 `Cargo.lock` 动态读取 `wasm-bindgen-cli` 版本；`scripts/cross-check.sh` 缺失 podman 时 MUST 返回非零退出码（除非显式 `--allow-skip-podman`）；`.gitignore` 明确排除临时 `pkg/`/`pkg12/` 并清理本地残留；全仓 34 处缺 `// SAFETY:` 的生产 `unsafe {` 块 MUST 补齐 5 行内真实不变量说明；`tech_T5` 引用真相在验收日志显式更正。

---

## 3. 可证伪机检验收标准（Acceptance Criteria）

- **SPEC-V5-01-AC1**：`cargo test -p forma-design --no-default-features --lib --no-run && cargo test -p forma-kernel --no-default-features --lib --no-run && cargo test -p forma-layout --no-default-features --lib --no-run` 全退出 `0`。
- **SPEC-V5-01-AC2**：`cargo test --manifest-path apps/forma-inspect/Cargo.toml --no-default-features` 退出 `0`；`! rg -n 'APCA_PASS_RGBA' apps/forma-inspect/src/ui/overlay_pane.rs` 退出 `0`，且新增低对比度失败用例通过。
- **SPEC-V5-01-AC3**：`! rg -nE 'if !super::gpu_available\(\) \{ return' crates/forma-render/src/gpu.rs` 退出 `0`；`cargo test -p forma-render --features gpu` 绿。
- **SPEC-V5-01-AC4**：`cargo test -p forma-runtime` 含 worker panic 传播回归测试通过；`cargo test -p forma-kernel` 含超 64 层 / 深链 `dep_depth` 不栈溢出测试通过。
- **SPEC-V5-01-AC5**：`harmonyos/ffi.rs` 中 `dlopen("libpasteboard.so")` 经 `DlHandleGuard` 托管；`grep -q 'setFormFactor' scripts/build-ohos-host.sh && grep -q 'applyPcWindowChrome' scripts/build-ohos-host.sh`；`! grep -q 'passed=26 failed=0' scripts/test-ohos-hap.sh`。
- **SPEC-V5-01-AC6**：`! rg -n 'dtolnay/rust-toolchain@nightly\b' .github/workflows/`（允许带 `@nightly-YYYY-MM-DD` 的精确锁版）；`e2e-cron.yml` 动态解析 `Cargo.lock` 中 `wasm-bindgen` 版本；`test ! -e examples/forma-shell-web-demo/pkg12`。
- **SPEC-V5-01-AC7**：自动校验脚本扫描 `crates/forma-platform/src/` 与其余生产文件，确认 `unsafe {` 上方 5 行内缺 `SAFETY:` 数量从 `34` 降至 `0`。
- **SPEC-V5-01-AC8**：统一双端退出门禁全绿（macOS + Podman Linux）。
