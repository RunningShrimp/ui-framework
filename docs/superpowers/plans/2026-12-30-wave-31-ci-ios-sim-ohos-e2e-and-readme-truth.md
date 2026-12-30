# Wave 31 实施计划：CI 覆盖补齐、iOS 模拟器脚本、HarmonyOS E2E 探针、`forma-hmi-twin` 缩放封顶与 README/CHANGELOG 对账

> **基线**: `71a8e56`（自 `feat/wave30-ohos-under-3mib-hap-inspect-gui-and-wayland-offers` 切出分支 `feat/wave31-ci-ios-sim-ohos-e2e-and-readme-truth`）
> **状态**: Wave 31A 进行中（计划编写与 Wave 30 计划头部 Nit 收口）。
> **前置波次**: [Wave 30 计划](2026-12-30-wave-30-ohos-under-3mib-hap-inspect-gui-and-wayland-offers.md) · [Wave 29 计划](2026-12-30-wave-29-ohos-under-3mb-wayland-clipboard-flagship-gui-and-nits.md)
> **关联规范**: [SPEC-V3-03](../../sdd/v3/SPEC-V3-03-HARMONYOS-NEXT-NATIVE-AND-MULTILANG-API.md) · [SPEC-V3-05](../../sdd/v3/SPEC-V3-05-FLAGSHIP-APPS-OSS-RELEASE-AND-V1-FREEZE.md) · [ADR-008](../../adr/ADR-008-native-window-backend-and-unsafe-boundary.md) · [ADR-011](../../adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md)

---

## 硬约束（Hard Invariants）

- **零新增外部依赖**：严禁新增外部 crate，严禁修改根 `Cargo.toml` / `Cargo.lock`；`git diff 71a8e56 -- Cargo.lock` 必须为空；根 `Cargo.lock` 中 `uniffi == 0`。
- **架构与契约冻结**：严格遵守 `ADR-018`（L0–L4 DAG，11 个核心 crate，零跨层违例）与 `ADR-025`（`tests/parity/tests/v1_contract_freeze.rs` `8/8`）。
- **内存与 Panic 安全**：全仓 `unsafe_code = deny`（仅 `ADR-008`/`011`/`018` 受控 FFI 单点破例）；库与生产代码零 `unwrap`/`expect`；错误统一 `forma_kernel::FormaError`；`bindings/forma-ohos-napi/Cargo.toml` 保持默认 `panic = "unwind"` 以维持 `capi.rs` 的 `catch_unwind` ABI 边界防护。
- **扁平公共 API**：严禁非 `unsafe` 的 `pub fn` 裸指针参数或返回（`*const`/`*mut`）；公共 API 零借用生命周期返回（`<'a>`）。
- **仓库卫生**：`AGENTS.md <= 3000` 字符；受跟踪文件严禁写入个人宿主绝对路径或本地 `file://` URI；独立子工作区（`bindings/forma-ohos-napi`、`examples/forma-embedded-mcu`、`examples/forma-embedded-rpi`）禁止残留临时 `Cargo.lock`。
- **诚实证据口径**：模拟器、虚拟机与转译层结果不替代物理真机硅片或商业 AGC 签收（保持 `"not 8/8 GA; pending-physical-board / pending-commercial-agc"`）。

---

## 阶段结构

```mermaid
flowchart LR
    W31A["31A: 分支/Wave 31 计划/关闭 Wave 30 计划 2 处文档 Nit"]
    W31B1["31B1: OHOS AvoidArea 守卫 + E2E 探针 (dark/FHMC/stats)"]
    W31B2["31B2: scripts/check-ios-sim.sh (默认无启动 + --run-sim)"]
    W31B3["31B3: .github/workflows/ci.yml 覆盖补齐"]
    W31B4["31B4: apps/forma-hmi-twin ConsoleGuiSession::resize 封顶"]
    W31B5["31B5: README.md / CHANGELOG.md 实情对账 (Wave 28–30)"]
    W31C["31C: 集成 + 复审 + 4 顺序 Live 站 + 文档对账 + 验收复审 + 最终双门禁"]

    W31A --> W31B1 & W31B2 & W31B3 & W31B4 & W31B5
    W31B1 & W31B2 & W31B3 & W31B4 & W31B5 --> W31C
```

---

## Wave 31A：分支、计划编写与 Wave 30 计划头部 Nit 收口

1. **分支切出**：确认工作区干净且 `HEAD == 71a8e56`，切出分支 `feat/wave31-ci-ios-sim-ohos-e2e-and-readme-truth`。
2. **收口 Wave 30 计划 2 处文档 Nit**（`docs/superpowers/plans/2026-12-30-wave-30-ohos-under-3mib-hap-inspect-gui-and-wayland-offers.md`）：
   - 状态头（第 4 行附近）从过期 `Wave 30A 进行中` 更新为反映 `71a8e56` 实际完成状态（同时保持 Final Dual Gate 状态如实标注）。
   - `30B2` 行（第 60 行附近）将 `last_input_serial == 0` selection 所有权守卫准确标注为 Wave 30 延期未改（不虚构已实现行为）。
3. **本计划文档**：新增 `docs/superpowers/plans/2026-12-30-wave-31-ci-ios-sim-ohos-e2e-and-readme-truth.md`。
4. **提交**：仅暂存上述 2 份文档并提交 `docs(wave31a): plan wave 31 and close wave 30 plan header nits`。

---

## Wave 31B：严格互斥并行矩阵（`31B1–31B5`，零文件重叠，子任务内不提交）

| Worker | 独占文件所有权（严禁跨界） | 核心交付范围 | 关键约束与验收 |
| --- | --- | --- | --- |
| **31B1** | `examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp`、`scripts/build-ohos-host.sh` | 1. 收口 `JsOnAvoidArea` `written == 0` Nit（返回 `false`，避免覆写为空串 `""`）；<br>2. 在 `HostState` 增加 `pending_avoid_seq` 计数器，使 `EnsureSessionCreatedLocked` 仅在 `pending_buf_ok && g_state.pending_avoid_seq == copied_seq` 时清空 `pending_avoid_area`；<br>3. 在 `scripts/build-ohos-host.sh` 生成的 `Index.js` 中（注意单引号 heredoc 内 `${SIGN_AND_TEST}` 与 `${BUNDLE_NAME}` 插值边界），当 `RUN_E2E_PROBE === 1` 时在 `onLoad()` 通过 `loadFormaHost` 加载 `forma_ohos_host`，调用 `setDarkMode(true)`（期望 `dark=1 ax=3`）、`exportContinuity()` + `restoreContinuity(pkt)`（日志 `FORMA_OHOS_FHMC_ROUNDTRIP bytes=<n> ok=<bool>`）及 `getStatus()`（日志 `FORMA_OHOS_E2E_STATS ...`）；<br>4. 更新 `--sign-and-test` Hilog 断言，要求出现 `rust_so=1`、`SURFACE_CREATED`、`dark=0 ax=3`、`dark=1 ax=3`、`FHMC_ROUNDTRIP ok=true` | 保持零 `libc++_shared.so`、`-fno-exceptions -fno-rtti` 与 `< 3.00 MB` `.hap` 体积；零新增依赖；供 `31C` `Mate 90 Pro` / `MateBook Pro` 实跑 |
| **31B2** | `scripts/check-ios-sim.sh`（新建可执行脚本） | **默认模式（不启动模拟器）**：依次执行 `swift test --package-path examples/forma-ios-host`、`xcrun --sdk iphonesimulator swiftc -typecheck -target arm64-apple-ios17.0-simulator -swift-version 6`（作用于 `Sources/FormaIosHost/*.swift`）、`cargo check --target aarch64-apple-ios-sim -p forma-platform --features gpu`（零警告）；<br>**`--run-sim [--device <name-or-udid>] [--skip-rquickjs]`**：运行默认检查 + `scripts/check-ios-rquickjs.sh`（除非 `--skip-rquickjs`），通过 `--message-format=json` 构建 `forma-platform --lib` 测试二进制，仅在目标模拟器未启动时拉起（由脚本拉起的模拟器在 `EXIT` trap 中优雅关机），并执行 `xcrun simctl spawn <UDID> <bin> --color never` | `chmod +x`；`set -euo pipefail`；零绝对个人路径；供 `31C` Station 1 实跑 |
| **31B3** | `.github/workflows/ci.yml` | **Linux `gates`**：新增 `npm --prefix packages/forma-ts test`、`cargo check -p forma-workbench --features linux-wayland`、`cargo test -p forma-design --no-default-features --lib`、`cargo test -p forma-text --no-default-features --lib`；<br>**macOS `gates`**：新增 `swift test --package-path examples/forma-ios-host`；<br>**`standalone-workspaces`**：新增 `apps/forma-hmi-twin` `--no-default-features --features device`、`apps/forma-hmi-twin --features linux-wayland` check、`apps/forma-inspect --features linux-wayland` check | 保持 YAML 语法合法、零个人路径、不弱化既有门禁 |
| **31B4** | `apps/forma-hmi-twin/src/main.rs` | 新增纯函数 `clamp_resize_dims(width: u32, height: u32) -> Option<(u32, u32)>`（任一维为 `0` 返回 `None`，上限封顶 `MAX_WINDOW_DIM = 16_384`，不禁止 `< 320` 的非零小尺寸）；在 `ConsoleGuiSession::resize` 中接入；补充单元测试（避免触发 1 GiB 级大内存分配） | 零新增依赖；零 `unwrap`/`expect`（生产代码）；`console`/`device` 与 `--features linux-wayland` 零警告 |
| **31B5** | `README.md`、`CHANGELOG.md` | **`README.md`**：移除过时的 `"macOS IME / NSTextInputClient pending"` 描述；补充 `forma-ios-host`、`forma-ohos-host`、`forma-inspect --gui`/`--self-mcp`、`forma-hmi-twin --gui`、Wave 30 真实平台成熟度（含 `< 3.00 MB` OHOS `.hap`）与 Quickstart 验证脚本入口，并明确保留 `"not 8/8 GA; pending-physical-board / pending-commercial-agc"`；<br>**`CHANGELOG.md`**：在顶部按倒序补齐准确的 Wave 30（`6aa473e..71a8e56`）、Wave 29（`3eda940..24e6fec`）与 Wave 28（`2ff2073..b503ff3`）条目 | 零个人绝对路径；所有数据严格对应 git 提交与实测证据，不夸大 GA 口径 |

> **共享禁区**：`31B1–31B5` 均不得修改 `AGENTS.md`、根 `Cargo.toml`/`Cargo.lock`、`apps/forma-inspect/Cargo.toml`/`Cargo.lock`、`apps/forma-hmi-twin/Cargo.toml`/`Cargo.lock`、`bindings/forma-ohos-napi/Cargo.toml`、`crates/forma-platform/Cargo.toml` 及 `tests/parity/tests/v1_contract_freeze.rs`；且 `31B1–31B5` 执行期间**严禁**执行 `git commit`。

---

## Wave 31C：集成、复审、4 顺序 Live 站、文档对账、验收复审与最终双门禁

1. **集成与提交**：合入 `31B1–31B5` 改动，核验零文件冲突、零残留临时 `Cargo.lock`、零个人路径、`git diff 71a8e56 -- Cargo.lock` 为空后统一提交。
2. **独立只读代码复审**：审查全部改动，修复所有 Critical / Important 问题直至 **`APPROVE`**。
3. **4 个顺序 Live 验证站（避免并发争用宿主机/模拟器资源）**：
   - **Station 1 — iOS Simulator**：执行 `scripts/check-ios-sim.sh --run-sim`。
   - **Station 2 — Android 15 AVD**：执行 `scripts/check-android-run.sh`。
   - **Station 3 — HarmonyOS**：依次在 `Mate 90 Pro` 与 `MateBook Pro` 上执行 `scripts/build-ohos-host.sh --sign-and-test`（验证 `rust_so=1`、`SURFACE_CREATED`、`dark=0 ax=3`、`dark=1 ax=3`、`FHMC_ROUNDTRIP ok=true` 及 `OHOS_SLIM_SIZE` `< 3.00 MB` `.hap`）。
   - **Station 4 — Web + macOS HMI Twin**：执行 `scripts/check-web-e2e.sh` 与 macOS `forma-hmi-twin --gui` 冒烟。
4. **文档对账**：更新 `docs/research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md` §12、`CHANGELOG.md` 与本 Wave 31 计划，回填实测输出、字节数、测试计数与诚实限制（保持 `pending-physical-board` / `pending-commercial-agc`）。
5. **最终验收复审**：独立复审确认代码、测试、Live 站证据与文档表述一致。
6. **最终双门禁（Final Dual Gates）与全仓卫生审计**：
   - macOS：`scripts/gate.sh` + 额外检查项 + 6 个独立子工作区验证（确认无残留临时 `Cargo.lock`）。
   - Podman Linux：6 项交叉/核心门禁。
   - 全仓卫生审计：`AGENTS.md <= 3000` 字符、零个人绝对路径、`git diff 71a8e56 -- Cargo.lock` 为空、`v1_contract_freeze` `8/8`、清洁 `git status -sb`。
