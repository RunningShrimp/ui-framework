# SPEC-V6-01: 安全治理闭环、CI 真实性锁版与外层宿主安全卫生止血

> **状态**：Draft · **日期**：2026-12-31 · **波次**：Wave 48（`P0-2`、`P0-5`、`P0-6`）  
> **代码基线**：`main` `c6825fc`（`c6825fcf4e435f291164cc17e4366d6d9b98b169`） / `dev` `dc62f18`  
> **内核与规范基线**：`11` 个核心 crate · `forma-kernel` = `11,693 / 15,000` LOC（零外依、`no_std + alloc`）· `AGENTS.md` = `2,841 / 3,000` 字符  
> **所属 Crate / 路径**：`forma-ax`（L4）· `forma-cli`（L4）· `forma-platform`（L3）· `examples/android-e2e` · `.github/workflows/` · `scripts/` · `docs/acceptance/`  
> **追踪审计项**：`P0-2`, `P0-5`, `P0-6`, `FG-06`, `FG-14`, `IC-09`, `PG-14`（及 Wave 46 延后 3 项安全细项、`x11/ffi.rs` `OnceLock` `dlclose`、`lsan-gpu.supp` 宽泛守卫与 Wave 47 文档 3 处微瑕）  
> **关联文档**：[ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md) · [ADR-026](../../adr/ADR-026-WEB-WASM-SLIM-RUNTIME-AND-FONT-PACK-BUDGET.md) · [SPEC-V5-01](../v5/SPEC-V5-01-NO-STD-CI-TRUTH-AND-SAFETY-HYGIENE.md)

---

## 1. 现状审计与基线证据（Grounded at `c6825fc`）

| 审计项 / ID | 精确 `file:line` | 实证缺陷 |
| --- | --- | --- |
| `P0-2` / `FG-06`（高危） | `crates/forma-ax/src/live.rs:610-619` | `LiveAxBridge::with_dev_reload` 文档自陈 `dev/reload_script` 显式绕过 `GovernanceGate` 与 `AuditJournal`；任意 `FORMA_ATTACH_TOKEN` 持有者（只要非 `SessionProfile::ReadOnly`）均可无审计留痕执行任意 QuickJS 代码，破坏 AI 控制面护城河。 |
| `P0-5` / `FG-14`（中危） | `crates/forma-cli/tests/dev_reload_e2e.rs:928-931` | `dev_reload_fuic_rolls_back_malformed_mid_edit_and_keeps_state` 缺 `#[cfg(unix)]` 却硬编码 `/tmp/ffu-{pid}` 与 `AttachTarget::UnixSocket`（Windows 不支持），且写入使用非原子 `fs::write` 重试循环、缺子进程/临时目录 RAII `Drop` 清理。 |
| `P0-5` / `IC-09`（微返工） | `crates/forma-platform/src/linux/wayland/hybrid.rs:1097-1098`; `crates/forma-platform/src/linux/x11/tests.rs:2286-2287` | 2 个真实合成器集成测试（`wayland_weston_subsurface_mount_position_z_order_destroy` 与 `x11_hybrid_shape_live_xvfb`）均标 `#[ignore]`，但在 `.github/workflows/ci.yml` 与 `platform-matrix.yml` 中**零调用**，成为 CI 孤儿测试。 |
| `P0-5`（CI 供应链与诚实度） | `.github/workflows/ci.yml:276,478,494`; `.github/workflows/e2e-cron.yml:77,95`; `scripts/check-web-e2e.sh:330`; `scripts/lsan-gpu.supp:1-7` | `ci.yml:276` 向 `scripts/cross-check.sh` 传递 `--allow-skip-podman`；`ci.yml:478,494`（红队报告注记 `475,494`，实测为 `478,494`）使用浮动引用 `dtolnay/rust-toolchain@master`；`e2e-cron.yml:77` 仅传裸 `--disable-gpu`（缺少 `scripts/check-web-e2e.sh:330` 配套的 SwiftShader WebGL 参数 `--enable-unsafe-swiftshader --use-gl=angle --use-angle=swiftshader-webgl`）且缺 `EXIT` trap 清理后台服务/浏览器进程，`:95` 使用 `if-no-files-found: ignore`；`scripts/lsan-gpu.supp` 虽仅 5 条驱动规则，但缺乏机器守卫防止后续混入 `^leak:.+` 等通配符。 |
| `P0-6` / `PG-14` | `examples/android-e2e/src/host.rs:183-260,346,361-400,585,966,1271,1291`; `crates/forma-cli/src/arch_lint.rs:540-551` | `cross_redteam.json` 4 行回看统计 `examples/android-e2e/src/host.rs` 缺失 `28` 处 `// SAFETY:`（`tech_T3` 6 行口径为 `24`；纯单行 `unsafe {` 正则扫出 `27` 处，需同时覆盖多行 `unsafe\n{` / `unsafe fn` / `unsafe impl`）。`arch_lint.rs:540-551` 对 `examples/android-e2e/src/` 豁免 `unsafe`，但缺少全仓统一的 `// SAFETY:` 4 行回看门禁。 |
| Wave 46 延后 3 项安全细项 | `crates/forma-platform/src/win32/ffi.rs:2659-2663`; `crates/forma-platform/src/win32/ffi.rs:3389-3411`; `crates/forma-platform/src/harmonyos/ffi.rs:2084-2092` | `win32/ffi.rs:2663` 调用 `ro_initialize(0)` 成功后未配对 `RoUninitialize` RAII 守卫；`win32/ffi.rs:3389` `ts_advise_sink` 在解引用 `punk` vtable 前缺 vtable 空指针与 `add_ref` 函数指针校验，且先释放旧 sink 再验证新 sink 存在异常丢失风险；`harmonyos/ffi.rs:2084` `get_data` 调用先判 `status != 0` 再判 `raw_data.is_null()`，未防范失败码附带非空指针泄漏或成功码返回空指针前的一致性防护。 |
| `x11/ffi.rs` `OnceLock` 泄漏 | `crates/forma-platform/src/linux/x11/ffi.rs:268-272` | `dlopen("libxcb.so.1")` / `dlopen("libvulkan.so.1")` 后若其一为空或后续任一 `load_sym(...)?` 失败返回 `None`，已打开的非空句柄未调用 `dlclose` 释放。 |
| Wave 47 验收包 3 处文档微瑕 | `docs/acceptance/wave-47-reaudit-packet.md:79,96,110` | `:96` 将 `15,454,208 B` 误写为 `15.1 MiB`（精确值为 `14.74 MiB`）；`:79` 将 Wave 46 延后代码细项 `R-W46-01` 混入 `Remote CI / Hardware / Owner Closure Status` 行标签；`:110` 的 `live_ax_attach_e2e` Podman Linux `1/1 passed` 缺少 `skipped` 限定词（本地缺 `dbus-run-session` 时跳过活体 AT-SPI 子测试）。 |

---

## 2. 规范性需求（Normative Requirements）

- **SPEC-V6-01-R1（`dev/reload_script` 治理与审计闭环，`P0-2`/`FG-06`）**：
  1. `LiveAxBridge::with_dev_reload` 开启后，**MUST** 同时校验显式开发模式策略/门控（**首选**非破坏性 `DevReloadPolicy` 或独立字段门控，避免向 `ADR-025` 下穷举枚举 `SessionProfile` 增补变体破坏既有 `match`；仅在走主版本/兼容评审时才考虑 `SessionProfile::DevReload`），与普通 Bearer token / `ReadOnly` / 标准生产 profile 严格分离；非 dev-mode 会话即使持有 `FORMA_ATTACH_TOKEN` 且非 `ReadOnly`，调用 `dev/reload_script` **MUST** fail-closed 返回 JSON-RPC `-32604`。
  2. 每次 `dev/reload_script` 调用（含成功、回滚与拒绝）**MUST** 经由 `AuditJournal` 追加不可篡改记录，至少包含负载类型（JS bundle / DTCG / FUIC）、负载字节长度、负载 **SHA-256** 摘要、决策结果（allow/deny/rollback）与前驱哈希链；链完整性校验 **MUST** 通过。
  3. 仅在 `GovernanceGate` 放行或显式 dev-reload 策略记录审计事件后，才允许回调 `poll_dev_reload` 的业务闭包执行。

- **SPEC-V6-01-R2（跨平台 `dev_reload_fuic` E2E 与测试卫生，`P0-5`/`FG-14`）**：
  1. `crates/forma-cli/tests/dev_reload_e2e.rs` 中 `dev_reload_fuic_rolls_back_malformed_mid_edit_and_keeps_state` **MUST** 支持双端运行：`#[cfg(unix)]` 继续走 `AttachTarget::UnixSocket`；`#[cfg(windows)]` 走 `AttachTarget::NamedPipe`（或仅限 `127.0.0.1` loopback TCP 附着，若 Windows 宿主默认路径为 NamedPipe 则优先 `NamedPipeStream`）。
  2. 写入测试 `.fuic` 文件 **MUST** 采用同目录临时文件 + `fs::rename` 原子替换（不再使用非原子 `fs::write` 重试覆盖）。
  3. 测试内拉起的子进程与临时目录 **MUST** 由 RAII `Drop` 守卫托管，确保断言失败 panic 时自动 `kill()`/`wait()` 子进程并删除临时文件与 socket/pipe 资源。

- **SPEC-V6-01-R3（Linux 合成器孤儿测试入 CI，`P0-5`/`IC-09`）**：
  1. `.github/workflows/ci.yml` 与 `.github/workflows/platform-matrix.yml` 的 Wayland Weston headless 步骤 **MUST** 显式运行 `wayland_weston_subsurface_mount_position_z_order_destroy`（`--ignored --exact`），断言 `1 passed; 0 ignored`。
  2. 上述两份工作流的 Xvfb 步骤 **MUST** 显式运行 `x11_hybrid_shape_live_xvfb`（`--ignored --exact`），断言 `1 passed; 0 ignored`。
  3. 全仓不得遗留未在 CI 引用的合成器 `#[ignore]` 测试。

- **SPEC-V6-01-R4（CI 供应链锁版、去软跳过、`e2e-cron.yml` 加固与 `lsan-gpu.supp` 宽泛守卫，`P0-5`）**：
  1. `.github/workflows/ci.yml:478,494` 中 `dtolnay/rust-toolchain@master` **MUST** 替换为经核验的 40 位 commit SHA（`.github/workflows/` 全部 `dtolnay/rust-toolchain` 引用不得含 `@master`）。
  2. `.github/workflows/ci.yml:276` **MUST** 移除 `--allow-skip-podman`，使 `portable-cross-check` 或对应步骤对 Podman 缺失 fail-closed；若 `ubuntu-latest` 无 Podman 且 `gtk-ffi` 已在 `gates` job 原生测试，须在 `scripts/cross-check.sh` 明确分离 `--skip-gtk-podman-ci-native` 并保留 `podman` 可用性硬断言，严禁通用软跳过参数出现在 `ci.yml`。
  3. `.github/workflows/e2e-cron.yml` **MUST** 将 Linux Chrome 启动参数对齐 `scripts/check-web-e2e.sh:330` 的 headless SwiftShader WebGL 完整旗标（`--disable-gpu --enable-unsafe-swiftshader --use-gl=angle --use-angle=swiftshader-webgl`），**并新增显式探测步骤验证真实 WebGL/WebGPU adapter 创建成功**（不得以裸 `! grep --disable-gpu` 充当渲染真伪门禁）；同时补充 `trap ... EXIT` 清理 `python3 -m http.server` 与 Chrome PID 并确认非空端口/进程清理，且将 `if-no-files-found: ignore`（`:95`）改为 `if-no-files-found: error`。
  4. 新增自动化守卫（置于 `arch-lint` 或独立 CI 步骤）检查 `scripts/lsan-gpu.supp`，**MUST** 拒绝 `^leak:\.\+`、`^leak:\*`、`^leak:forma_`、`^leak:vello`、`^leak:wgpu` 或任何宽泛通配规则，确保抑制清单仅包含驱动库精确前缀。

- **SPEC-V6-01-R5（外层宿主 `// SAFETY:` 注释补齐与 `arch-lint` 全仓门禁，`P0-6`/`PG-14`）**：
  1. `examples/android-e2e/src/host.rs` 全部缺失 `// SAFETY:` 注释的生产 `unsafe` 块（涵盖 `cross_redteam.json` 的 `28` 处 4 行回看缺口及多行 `unsafe\n{` / `unsafe fn` / `unsafe impl`）**MUST** 在其上方 4 行内补齐与该调用点真实指针/JNI/lifetime 不变量匹配的 `// SAFETY:` 注释，严禁复制粘贴空洞套话。
  2. `crates/forma-cli/src/arch_lint.rs` **MUST** 新增 `// SAFETY:` 4 行回看检查，覆盖 `crates/`、`bindings/`、`packages/`、`examples/` 全部非测试生产 Rust 文件（即使该路径位于 `is_unsafe_exempt` 白名单内也不得豁免 `// SAFETY:` 注释要求）；保留 ADR-008/011/018 对 `unsafe` 关键字本身的文件白名单隔离。

- **SPEC-V6-01-R6（Wave 46 延后 3 项安全细项与 X11 `OnceLock` `dlclose`）**：
  1. `crates/forma-platform/src/win32/ffi.rs:2659-2663`：`send_toast_notification` 在 `ro_initialize(0)` 返回 `S_OK` 或 `S_FALSE` 时 **MUST** 通过 RAII `RoInitGuard` 在函数退出时配对调用 `ro_uninitialize`（`RPC_E_CHANGED_MODE` 不得调用 `ro_uninitialize`）。
  2. `crates/forma-platform/src/win32/ffi.rs:3389-3411`：`ts_advise_sink` **MUST** 在调用 `release_retained_sink` 之前校验 `punk` 的 vtable 指针非空（避免无效 `punk` 先把旧 sink 清掉）；在 `com_catch_hresult` 内确认 `try_borrow_mut()` 成功后再提交替换与释放旧 sink（防止借用冲突泄漏引用计数）。
  3. `crates/forma-platform/src/harmonyos/ffi.rs:2084-2092`：在 `OH_Pasteboard_GetData` 调用后，若 `status != 0` 且 `raw_data` 非空 **MUST** 先用 `UdmfGuard`（或显式 `data_destroy`）销毁再返回错误；`raw_data.is_null()` 无论 `status` 为何均不得被解引用。
  4. `crates/forma-platform/src/linux/x11/ffi.rs:268-272`：定义局部 `DlCloseGuard`（RAII 守卫，初始化成功后通过 `into_raw()`/`forget` 交出永久句柄）；当 `xcb` 或 `vk` 其一为 null 或任意 `load_sym(...)?` 失败时 **MUST** 自动对已打开的非空句柄调用 `dlclose`。

- **SPEC-V6-01-R7（Wave 47 验收包 3 处文档微瑕修正）**：
  1. `docs/acceptance/wave-47-reaudit-packet.md:96` 将 `15.1 MiB` 修正为精确值 `14.74 MiB`（`15,454,208 / 1,048,576 = 14.738...`）。
  2. `docs/acceptance/wave-47-reaudit-packet.md:79` 将 `R-W46-01` 从 `Remote CI / Hardware / Owner Closure Status` 组合描述中拆分标注为 `DEFERRED (Wave 46)` 安全细项，不再混淆归类。
  3. `docs/acceptance/wave-47-reaudit-packet.md:110` 在 Podman Linux `live_ax_attach_e2e` 结果后显式添加 `skipped` 限定词（标注活体 AT-SPI 子测试因本地无 `dbus-run-session` 被跳过，CI 由 `FORMA_REQUIRE_LIVE_ATSPI=1` 强制实跑）。

---

## 3. 产物（Deliverables）

1. `crates/forma-ax/src/live.rs`（及 `forma-ax` 单测）：dev-reload 显式 profile 门控 + `AuditJournal` SHA-256 哈希链审计闭环。
2. `crates/forma-cli/tests/dev_reload_e2e.rs`：跨平台（UnixSocket / Windows NamedPipe 或 loopback）原子 `rename` 写入 + RAII `Drop` 清理的 FUIC 热重载回滚测试。
3. `.github/workflows/ci.yml`、`.github/workflows/platform-matrix.yml`、`.github/workflows/e2e-cron.yml`、`scripts/cross-check.sh`：孤儿测试入 CI、`@master` 锁 40 位 SHA、消除 `--allow-skip-podman`、`e2e-cron.yml` 真实 GPU + `EXIT` trap + `if-no-files-found: error`。
4. `crates/forma-cli/src/arch_lint.rs` + `scripts/lsan-gpu.supp` 宽泛规则校验 + `examples/android-e2e/src/host.rs` 补齐全部 `// SAFETY:` 注释。
5. `crates/forma-platform/src/win32/ffi.rs`、`crates/forma-platform/src/harmonyos/ffi.rs`、`crates/forma-platform/src/linux/x11/ffi.rs` 4 处精确 FFI 安全卫生修复及回归单测。
6. `docs/acceptance/wave-47-reaudit-packet.md` 3 处勘误 + `docs/acceptance/wave-48-gate-log.md` 机检验收记录。

---

## 4. 可证伪机检验收标准（Acceptance Criteria）

- **SPEC-V6-01-AC1（`P0-2`/`FG-06`）**：`cargo test -p forma-ax -- dev_reload audit_journal governance` 退出码 `0`；断言：① 每次 `dev/reload_script` 调用向 `AuditJournal` 追加含负载 SHA-256 摘要的记录且哈希链校验通过；② 非显式 dev-mode profile（即使持 Bearer token 且非 `ReadOnly`）返回 `-32604` 拒绝；`cargo test -p forma-cli --test dev_reload_e2e` 退出码 `0`。
- **SPEC-V6-01-AC2（`P0-5`/`FG-14`）**：`cargo test -p forma-cli --test dev_reload_e2e` 在 `ubuntu-latest`、`macos-latest` 与 `windows-latest` 均 `0` 失败（含原子 `rename` 与 RAII `Drop`）；代码扫描确认 `dev_reload_fuic_rolls_back_malformed_mid_edit_and_keeps_state` 不再无条件硬编码 `AttachTarget::UnixSocket`。
- **SPEC-V6-01-AC3（`P0-5`/`IC-09`）**：`grep -nE "wayland_weston_subsurface_mount_position_z_order_destroy|x11_hybrid_shape_live_xvfb" .github/workflows/ci.yml .github/workflows/platform-matrix.yml` 两个测试名在两份 workflow 中均命中 `>= 1` 次，且对应 CI 日志/本地 Weston+Xvfb 运行均为 `1 passed; 0 ignored`。
- **SPEC-V6-01-AC4（`P0-5` CI 与 `lsan-gpu.supp`）**：
  - `! grep -rn "dtolnay/rust-toolchain@master" .github/workflows/` 退出码 `0`（已替换为 40 位 hex SHA）；
  - `! grep -rn "allow-skip-podman" .github/workflows/ci.yml` 退出码 `0`；
  - `grep -q "if-no-files-found: error" .github/workflows/e2e-cron.yml && grep -q -- "--enable-unsafe-swiftshader" .github/workflows/e2e-cron.yml && grep -q -- "--use-angle=swiftshader-webgl" .github/workflows/e2e-cron.yml && grep -q "trap " .github/workflows/e2e-cron.yml` 退出码 `0`（且 `e2e-cron.yml` 含真实 WebGL/WebGPU adapter 创建探测步骤）；
  - `actionlint .github/workflows/*.yml` 退出码 `0`；
  - `arch-lint` 对含 `leak:.+` 或 `leak:forma_foo` 的临时 `lsan-gpu.supp` 夹具测试返回 `Err`，对现网 `scripts/lsan-gpu.supp` 返回 `Ok`。
- **SPEC-V6-01-AC5（`P0-6`/`PG-14`）**：同口径 4 行回看 Python 扫描脚本（覆盖 `unsafe {`、多行 `unsafe\n{`、`unsafe fn`、`unsafe impl`）扫描 `crates/`、`bindings/`、`packages/`、`examples/` 生产代码，缺失 `// SAFETY:` 总数 `== 0`；且 `cargo run -q -p forma-cli -- arch-lint` 退出码 `0`（含内置负向单测验证未标注的 `examples/android-e2e/src/` 文件会被拒绝）。
- **SPEC-V6-01-AC6（Wave 46 细项 + X11 `dlclose`）**：`cargo test -p forma-platform --features linux-x11` 与 `cargo check -p forma-platform --target x86_64-pc-windows-gnu`、`cargo check -p forma-platform --target aarch64-unknown-linux-ohos` 均退出码 `0`；新增单测证明 `X11` `load_sym` 失败路径触发 `dlclose`、`HarmonyOS` 非零状态附带非空指针仍销毁、`Win32` `RoInitGuard` 与 `ts_advise_sink` 空 vtable/借用冲突防护通过。
- **SPEC-V6-01-AC7（Wave 47 文档微瑕）**：`grep -q "14.74 MiB" docs/acceptance/wave-47-reaudit-packet.md && ! grep -q "15.1 MiB" docs/acceptance/wave-47-reaudit-packet.md && grep -q "skipped" docs/acceptance/wave-47-reaudit-packet.md` 退出码 `0`，且 `:79` 行不再把 `R-W46-01` 混作 remote/hardware/owner 项。
- **SPEC-V6-01-AC8（全仓退出门禁）**：`cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint` 在 macOS 与 Podman Linux 双端退出码 `0`；`forma-kernel` 保持 `< 15,000` LOC 且 `--no-default-features` 编译通过。

---

## 5. 非目标与 ADR 边界（Non-Goals / ADR Boundaries）

- **不改变 `ADR-018` 分层与核心 crate 数量**：严格保持 `11` 个核心 crate，`forma-kernel` 保持零外依、`no_std + alloc`、`11,693 < 15,000` LOC，不新增未在 `docs/design/DEPENDENCY-REGISTRY.md` 登记的 Cargo 依赖。
- **不破坏 `ADR-025` v1 公共 API 稳定性**：`SessionProfile`（`crates/forma-ax/src/transport.rs:356`）为无 `#[non_exhaustive]` 的穷举枚举；`LiveAxBridge` 新增 dev-reload 门控不得移除既有 `SessionProfile::ReadOnly`/`Sandbox` 或破坏已有公开构造函数签名，**首选**独立非破坏性 `DevReloadPolicy` / 字段门控（默认 fail-closed，例如 `LiveAxBridge::with_dev_reload_journal` 或 `DevReloadPolicy`），避免新增 `SessionProfile` 变体引发下游穷举 `match` 破坏，并在 `docs/sdd/v6/` 注明迁移。
- **不修改 `ADR-026` WASM 体积天花板**：本规格不涉及 Web 渲染管线或 WASM 包体裁剪（归属 `SPEC-V6-02` / Wave 49）。
- **不替代真机/远程硬件门禁**：本规格仅解决 CI 定义中的孤儿测试、锁版与安全性缺口；`HarmonyOS-PC`/`HarmonyOS-Mobile` 自托管 runner（`PG-13`）与 `38/51` 黄金矩阵补齐（`PG-10`）归属后续独立波次。
