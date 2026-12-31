# Wave 48: Security Governance, CI Truth & Safety Hygiene Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 封堵 `LiveAxBridge::with_dev_reload` 绕过 `GovernanceGate`/`AuditJournal` 的安全破窗（`P0-2`/`FG-06`），修复跨平台 `dev_reload_fuic` E2E 测试（`P0-5`/`FG-14`）、Linux 合成器 2 个 CI 孤儿测试（`IC-09`）、CI `@master` 锁版/`--allow-skip-podman`/`e2e-cron.yml`/`lsan-gpu.supp` 守卫、外层 Android 宿主 `28` 处缺失 `// SAFETY:` 注释及 `arch-lint` 门禁（`P0-6`/`PG-14`），并收口 Wave 46 延后 3 项安全细项、`x11/ffi.rs` `dlclose` 与 Wave 47 验收包 3 处文档微瑕。

**Architecture:** 采用最小原子改动，按职责拆分为 6 个独立可测任务：`forma-ax` 审计与档案门控、`forma-cli` 跨平台测试卫生、CI/脚本真值收紧、`arch-lint` + `examples/android-e2e/src/host.rs` `SAFETY:` 门禁、`forma-platform` 4 处 FFI RAII/空指针细项，以及 Wave 47 文档勘误与 Wave 48 门禁日志。零新增外部依赖，保持 11 核心 crate 与 flat Rust API。

**Tech Stack:** Rust 2024、`forma-ax`、`forma-cli`、`forma-platform`（Win32/X11/Wayland/HarmonyOS）、GitHub Actions YAML、POSIX Bash、Python 3（`SAFETY:` 扫描验收）。

**Spec:** `docs/sdd/v6/SPEC-V6-01-SECURITY-CI-TRUTH-AND-SAFETY-HYGIENE.md`

## Global Constraints

- 基线锚点：`main c6825fc` / `dev dc62f18`；核心 `crates/` 严格锁定为 **11**（`ADR-018`）；`AGENTS.md` = `2,841 <= 3,000` 字符（禁改 `AGENTS.md`）。
- `forma-kernel` 保持 `no_std + alloc`、零外部依赖、`11,693 < 15,000` LOC；本波次零新增未登记 Cargo 依赖。
- 全仓 `unsafe_code = deny`（仅 ADR-008/011/018 FFI 单点豁免且必带 4 行内 `// SAFETY:`）；库代码零 `unwrap`/`expect`；错误统一 `forma_kernel::FormaError`；公共 API 禁返回 `<'a>` 借用生命周期。
- 严格遵循 `ADR-025`（保留既有 `SessionProfile` 变体语义）与 `ADR-026`（不动 WASM 预算天花板）。
- 完整覆盖审计 ID：`P0-2`、`P0-5`、`P0-6`、`FG-06`、`FG-14`、`IC-09`、`PG-14`、`R-W46-01`。

## Review Focus

1. **`dev/reload_script` 在 `GovernanceGate` 拒绝或负载畸形时漏写审计日志**：无论允许、拒绝（含非 dev-mode profile / `ReadOnly`）还是执行后回滚，都必须在 `AuditJournal` 留下含负载 SHA-256 与哈希链的记录；`AuditJournal` 写入失败时必须 fail-closed 拒绝执行（固定在 Task 1）。
2. **`dev_reload_fuic` 子进程在断言 panic 时变成僵尸进程且残留临时文件/管道**：必须通过 RAII `Drop` 守卫在展开时 `kill`/`wait` 并清理临时目录，且原子 `rename` 写入在 Windows 下若目标已存在不会触发 `ERROR_ALREADY_EXISTS`（固定在 Task 2）。
3. **CI 孤儿测试命令未加 `--exact` 或漏启 compositor**：仅跑 `cargo test --ignored` 会误拉起无关测试，且 `wayland_weston_subsurface_mount_position_z_order_destroy` 必须在 `WAYLAND_DISPLAY` 存活期间执行，否则假失败或静默跳过（固定在 Task 3）。
4. **`arch-lint` 的 `// SAFETY:` 回看遗漏多行 `unsafe\n{` 或误放过 `examples/` 白名单文件**：必须覆盖 `unsafe {`、`unsafe\n{`、`unsafe /*...*/ {`、`unsafe fn`、`unsafe impl`，同时在 `examples/android-e2e/src/host.rs` 上拒绝缺乏不变量说明的空白 `// SAFETY:`（固定在 Task 4）。
5. **`win32/ffi.rs` `ro_initialize` 返回 `RPC_E_CHANGED_MODE` 时误调 `ro_uninitialize` 导致 STA/MTA 引用失衡，及 `x11/ffi.rs` 提前 `dlclose` 悬垂成功路径句柄**：`RoInitGuard` 仅在 `S_OK`/`S_FALSE` 时释放；`DlCloseGuard` 仅在失败返回路径释放，成功路径必须 `into_raw()` 移交进程生命周期（固定在 Task 5）。

---

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `crates/forma-ax/src/live.rs` | 为 `dev/reload_script` 增加显式 dev-mode profile 门控与 `AuditJournal` SHA-256 链式审计 |
| Modify | `crates/forma-cli/tests/dev_reload_e2e.rs` | 跨平台 UnixSocket / Windows NamedPipe（或 loopback）+ 原子 `rename` + RAII `Drop` 清理 |
| Modify | `.github/workflows/ci.yml`, `.github/workflows/platform-matrix.yml`, `.github/workflows/e2e-cron.yml`, `scripts/cross-check.sh` | 激活 2 个 Linux 孤儿测试、`dtolnay/rust-toolchain@<40-hex-sha>`、移除 `--allow-skip-podman`、加固 `e2e-cron.yml` |
| Modify | `crates/forma-cli/src/arch_lint.rs`, `examples/android-e2e/src/host.rs` | 新增全仓 4 行 `// SAFETY:` 门禁与 `lsan-gpu.supp` 宽泛规则守卫；补齐 Android 宿主全部缺失 `// SAFETY:` |
| Modify | `crates/forma-platform/src/win32/ffi.rs`, `crates/forma-platform/src/harmonyos/ffi.rs`, `crates/forma-platform/src/linux/x11/ffi.rs` | Wave 46 延后 3 项安全细项（`RoUninitialize`、`ts_advise_sink`、`GetData`）与 X11 `OnceLock` `dlclose` |
| Modify | `docs/acceptance/wave-47-reaudit-packet.md` | 修复 `:96` `15.1 MiB -> 14.74 MiB`、`:79` `R-W46-01` 标签、`:110` `skipped` 限定词 |
| Create | `docs/acceptance/wave-48-gate-log.md` | 记录 AC1..AC8 机检验收输出 |

---

### Task 1: Close `LiveAxBridge::with_dev_reload` Governance & Audit Bypass (`SPEC-V6-01-R1`, `P0-2`, `FG-06`)

**Files:**
- Modify: `crates/forma-ax/src/live.rs:605-680`（及 `SessionProfile` / `AuditJournal` 调用点所在区域）
- Test: `crates/forma-ax/src/live.rs`（`#[cfg(test)] mod tests`）

**Interfaces:**
- Consumes: 既有 `AuditJournal`（SHA-256 哈希链）、`GovernanceGate`、`SessionProfile`、`LiveAxBridge::poll_dev_reload`
- Produces: 显式 dev-reload 门控判定（遵循 `ADR-025` 穷举枚举稳定性原则，**首选**非破坏性 `DevReloadPolicy` / 独立字段门控而非向 `SessionProfile` 追加变体；保持既有 `with_dev_reload` 仍可编译但默认普通 Bearer profile 拒绝 `-32604`）；每次 `dev/reload_script` RPC 经 `AuditJournal` 记录负载 SHA-256、`byte_len`、`payload_kind`、`outcome`（`allowed`/`denied`/`rolled_back`）

**Deliverables (产物):**
- 受 `AuditJournal` + 显式 dev-mode profile 守卫的 `dev/reload_script` 路径
- 覆盖普通 Bearer 拒绝、哈希链校验、拒绝/回滚同样入账与 `AuditJournal` 失败 fail-closed 的单测

**Acceptance Criteria (验收标准):**
- `cargo test -p forma-ax -- dev_reload audit_journal governance` 退出码 `0`
- 普通非 `ReadOnly` 但非显式 dev-mode 的 profile 调用 `dev/reload_script` 返回 `-32604` 且留下 `denied` 审计记录

- [ ] **Step 1: Write failing unit tests in `crates/forma-ax/src/live.rs`**

添加以下 3 个行为化测试：
1. `dev_reload_rejects_generic_bearer_profile_and_audits_denial`：构造启用 `with_dev_reload()` 但使用标准非 `ReadOnly`、非显式 dev-mode profile 的 `LiveAxBridge`，发送 `dev/reload_script`，断言返回 JSON-RPC 错误码 `-32604` 且 `AuditJournal` 新增 `1` 条含负载 SHA-256 与 `denied` 状态的链式记录、哈希链校验通过。
2. `dev_reload_records_sha256_chain_for_allow_and_rollback`：使用显式 dev-mode profile 连续发送 1 次成功与 1 次返回 `Err`（模拟回滚）的 `dev/reload_script`，断言 `AuditJournal` 新增 `2` 条记录、SHA-256 分别与对应 JSON 负载精确一致、且 `verify_chain()` 为 `Ok(())`。
3. `dev_reload_fails_closed_when_audit_journal_write_fails`：注入/触发审计记录失败（或只读 journal），断言 `handler` 调用次数 `== 0` 且返回错误码 `-32604`。

- [ ] **Step 2: Run tests to verify RED output**

Run: `cargo test -p forma-ax -- dev_reload_rejects_generic_bearer_profile_and_audits_denial dev_reload_records_sha256_chain_for_allow_and_rollback dev_reload_fails_closed_when_audit_journal_write_fails`
Expected: FAIL（现行实现仅拦截 `SessionProfile::ReadOnly` 且无 `AuditJournal` 记录）。

- [ ] **Step 3: Implement explicit dev-mode gate and `AuditJournal` logging in `crates/forma-ax/src/live.rs`**

在 `poll_dev_reload` 调度闭包前后：① 校验独立 `DevReloadPolicy` / 字段门控是否显式允许 dev-reload（**首选**不改动穷举枚举 `SessionProfile` 的非破坏性方案，保持 `ReadOnly`/`Sandbox` 等既有变体语义不变以遵循 `ADR-025`）；② 使用既有 SHA-256 辅助函数对序列化后的 `params` 字节计算摘要并经 `AuditJournal` 写入；③ 写入失败时 fail-closed 不调用 `handler` 并返 `-32604`；④ 同步更新 `with_dev_reload` 的 `/// # Security` 文档注释（删除“bypasses GovernanceGate and AuditJournal”陈旧描述）。

- [ ] **Step 4: Run covering tests to verify GREEN**

Run: `cargo test -p forma-ax -- dev_reload audit_journal governance`
Expected: PASS（`0 failed`）。

- [ ] **Step 5: Commit**

```bash
git add crates/forma-ax/src/live.rs
git commit -m "fix(ax): gate dev/reload_script behind explicit dev profile and AuditJournal SHA-256 chain"
```

---

### Task 2: Make `dev_reload_fuic` E2E Cross-Platform with Atomic Rename & RAII Cleanup (`SPEC-V6-01-R2`, `P0-5`, `FG-14`)

**Files:**
- Modify: `crates/forma-cli/tests/dev_reload_e2e.rs:900-1005`（及对应 child host 启动分支）

**Interfaces:**
- Consumes: Task 1 `LiveAxBridge` dev-mode profile 配置；`AttachTarget::UnixSocket`（`#[cfg(unix)]`）与 `AttachTarget::NamedPipe`（`#[cfg(windows)]`）
- Produces: 可在 `ubuntu-latest` / `macos-latest` / `windows-latest` 三端运行的 `dev_reload_fuic_rolls_back_malformed_mid_edit_and_keeps_state`；局部 `TempDirAndChildGuard`（`Drop` 自动 `kill`/`wait` + `remove_dir_all`）与 `write_fuic_atomic(path, bytes, prev_mtime)`

**Deliverables (产物):**
- 无 `#[cfg(unix)]` 缺失缺陷的跨平台 `dev_reload_fuic` 回滚 E2E 测试
- 原子临时文件 + `fs::rename` 写入与 RAII 清理守卫

**Acceptance Criteria (验收标准):**
- `cargo test -p forma-cli --test dev_reload_e2e -- --test-threads=1` 在 macOS/Linux/Windows 均退出码 `0`
- `grep -n "AttachTarget::UnixSocket" crates/forma-cli/tests/dev_reload_e2e.rs` 确认均位于 `#[cfg(unix)]` 分支内

- [ ] **Step 1: Inspect Windows attach target helper in `dev_reload_e2e.rs` and write failing check for atomic rename + RAII guard**

新增辅助单测/断言（置于 `dev_reload_e2e.rs` 同模块）：验证 `TempDirAndChildGuard` 提前 `drop` 会终止子进程并删除临时目录，以及 `write_fuic_atomic` 在目标文件已存在时通过 `tmp -> rename` 完成替换且不遗留 `.tmp` 文件（`#[cfg(windows)]` 使用 `NamedPipe` 与 `\\.\pipe\forma-dev-fuic-{pid}`）。

- [ ] **Step 2: Run test to verify RED**

Run: `cargo test -p forma-cli --test dev_reload_e2e -- --test-threads=1`
Expected: 若未适配 Task 1 dev-mode profile 或缺少新原子 helper 测试则 FAIL（作为红基线）。

- [ ] **Step 3: Refactor `dev_reload_fuic_rolls_back_malformed_mid_edit_and_keeps_state` in `crates/forma-cli/tests/dev_reload_e2e.rs`**

1. 子进程环境与 `AttachTarget` 按 `#[cfg(unix)]` / `#[cfg(windows)]` 分流；宿主子进程按 Task 1 启用显式 dev-mode profile。
2. 抽取 `write_fuic_atomic(path: &Path, bytes: &[u8], prev: &mut SystemTime)`：写入同目录 `*.fuic.tmp`，`sync_all()` 后 `fs::rename(&tmp, path)`（Windows 覆盖已存在文件失败时先 `remove_file`? 不，std `fs::rename` 在 Windows Rust 1.80+ 已用 `MoveFileExW(MOVEFILE_REPLACE_EXISTING)` 原子替换），并保证 mtime 推进。
3. 使用 `struct ChildAndDirGuard` 在 `Drop` 中执行 `let _ = child.kill(); let _ = child.wait(); let _ = fs::remove_dir_all(&dir);`（Unix 下同时清理 socket）。

- [ ] **Step 4: Run covering tests to verify GREEN**

Run: `cargo test -p forma-cli --test dev_reload_e2e -- --test-threads=1 && cargo check -p forma-cli --tests --target x86_64-pc-windows-gnu`
Expected: PASS（`0 failed`，`0` 警告）。

- [ ] **Step 5: Commit**

```bash
git add crates/forma-cli/tests/dev_reload_e2e.rs
git commit -m "test(cli): make dev_reload_fuic cross-platform with atomic rename and RAII cleanup"
```

---

### Task 3: Wire Orphaned Linux Compositor Tests, Pin `@master`, Remove `--allow-skip-podman` & Harden `e2e-cron.yml` (`SPEC-V6-01-R3`, `SPEC-V6-01-R4`, `P0-5`, `IC-09`)

**Files:**
- Modify: `.github/workflows/ci.yml:130-150,265-278,476-498`
- Modify: `.github/workflows/platform-matrix.yml:180-196,298-310`
- Modify: `.github/workflows/e2e-cron.yml:68-95`
- Modify: `scripts/cross-check.sh`（仅当 `ci.yml:276` 移除 `--allow-skip-podman` 后需显式拆分 native-covered GTK 步骤）

**Interfaces:**
- Consumes: `wayland_weston_subsurface_mount_position_z_order_destroy`（`wayland/hybrid.rs:1098`）、`x11_hybrid_shape_live_xvfb`（`x11/tests.rs:2287`）、`dtolnay/rust-toolchain` 上游精确 40 位 commit SHA
- Produces: 无孤儿测试、无 `@master`、无 `--allow-skip-podman`、对齐 `check-web-e2e.sh:330` SwiftShader WebGL 参数并含 adapter 探测 + `EXIT` trap + `if-no-files-found: error` 的工作流文件

**Deliverables (产物):**
- `.github/workflows/{ci,platform-matrix,e2e-cron}.yml` 与 `scripts/cross-check.sh`
- `actionlint` 零错误验证

**Acceptance Criteria (验收标准):**
- `! grep -rn "dtolnay/rust-toolchain@master" .github/workflows/` 退出码 `0`
- `! grep -rn "allow-skip-podman" .github/workflows/ci.yml` 退出码 `0`
- 2 个孤儿测试名在 `ci.yml` 和 `platform-matrix.yml` 中各出现 `>= 1` 次且带 `--ignored --exact`
- `e2e-cron.yml` 对齐 `--disable-gpu --enable-unsafe-swiftshader --use-gl=angle --use-angle=swiftshader-webgl`（含真实 WebGL/WebGPU adapter 探测步骤）、含 `trap `、含 `if-no-files-found: error`
- `actionlint .github/workflows/*.yml` 退出码 `0`

- [ ] **Step 1: Verify RED baseline via grep checks**

Run: `grep -rn "dtolnay/rust-toolchain@master" .github/workflows/; grep -rn "allow-skip-podman" .github/workflows/ci.yml; grep -rnE "wayland_weston_subsurface_mount_position_z_order_destroy|x11_hybrid_shape_live_xvfb" .github/workflows/; grep -nE "disable-gpu|swiftshader|if-no-files-found: ignore" .github/workflows/e2e-cron.yml`
Expected: 命中 `@master`、`--allow-skip-podman`、裸 `--disable-gpu`（无 `swiftshader` 参数）、`if-no-files-found: ignore`，且 2 个孤儿测试零命中。

- [ ] **Step 2: Resolve exact 40-char commit SHA for `dtolnay/rust-toolchain` and edit workflows**

1. 在 `ci.yml:132-148` 与 `platform-matrix.yml:182-195`（Weston 存活窗口内）增加 `cargo test -p forma-platform --features linux-wayland -- --ignored --exact wayland_weston_subsurface_mount_position_z_order_destroy --nocapture`；在 Xvfb 步骤增加 `xvfb-run -a cargo test -p forma-platform --features linux-x11 -- --ignored --exact x11_hybrid_shape_live_xvfb --nocapture`（`platform-matrix.yml:304` 可带 `linux-x11,gpu`）。
2. 将 `ci.yml:478,494` 的 `dtolnay/rust-toolchain@master` 替换为通过 `git ls-remote https://github.com/dtolnay/rust-toolchain.git refs/heads/master` 核验后的 40 位 commit SHA（若环境离线则停下回报 `BLOCKED`，严禁猜写虚假 SHA）。
3. 移除 `ci.yml:276` 的 `--allow-skip-podman`（同步核对 `scripts/cross-check.sh`：如 `gtk-ffi` 已在 `gates` 原生执行，则用明确的 `--skip-gtk-podman` 标注或确保 Podman 存在且真跑）。
4. 更新 `e2e-cron.yml`：将后台 `python3 -m http.server` 与 Chrome 启动合并进单个带 `trap 'kill "$CHROME_PID" "$SERVER_PID" 2>/dev/null || true; wait 2>/dev/null || true; rm -rf /tmp/chrome-e2e' EXIT` 的步骤（或记录 PID 文件并在 `if: always()` 清理步骤与 shell `trap` 双保险）；Linux Chrome 参数与 `scripts/check-web-e2e.sh:330` 严格对齐（`--disable-gpu --enable-unsafe-swiftshader --use-gl=angle --use-angle=swiftshader-webgl`），**并新增显式探测步骤验证真实 WebGL/WebGPU adapter 创建成功**（替代裸 `! grep --disable-gpu`）；并将 `:95` 改为 `if-no-files-found: error`。

- [ ] **Step 3: Verify GREEN via grep, `actionlint`, and local Weston/Xvfb (when available)**

Run: `! grep -rn "dtolnay/rust-toolchain@master" .github/workflows/ && ! grep -rn "allow-skip-podman" .github/workflows/ci.yml && grep -q "wayland_weston_subsurface_mount_position_z_order_destroy" .github/workflows/ci.yml && grep -q "wayland_weston_subsurface_mount_position_z_order_destroy" .github/workflows/platform-matrix.yml && grep -q "x11_hybrid_shape_live_xvfb" .github/workflows/ci.yml && grep -q "x11_hybrid_shape_live_xvfb" .github/workflows/platform-matrix.yml && grep -q -- "--enable-unsafe-swiftshader" .github/workflows/e2e-cron.yml && grep -q -- "--use-angle=swiftshader-webgl" .github/workflows/e2e-cron.yml && grep -q "if-no-files-found: error" .github/workflows/e2e-cron.yml && grep -q "trap " .github/workflows/e2e-cron.yml && actionlint .github/workflows/*.yml`
Expected: 全部退出码 `0`（且 `e2e-cron.yml` 实跑确认 WebGL/WebGPU adapter 探测步骤通过）。

- [ ] **Step 4: Commit**

```bash
git add .github/workflows/ci.yml .github/workflows/platform-matrix.yml .github/workflows/e2e-cron.yml scripts/cross-check.sh
git commit -m "ci: run orphaned Linux compositor tests, pin rust-toolchain SHA, harden e2e-cron"
```

---

### Task 4: Document 28 Missing `// SAFETY:` Comments in `android-e2e` & Add `arch-lint` `SAFETY:` + `lsan-gpu.supp` Guards (`SPEC-V6-01-R4`, `SPEC-V6-01-R5`, `P0-6`, `PG-14`)

**Files:**
- Modify: `examples/android-e2e/src/host.rs:180-1300`（覆盖全部 28 处 4 行内缺 `// SAFETY:` 的生产 `unsafe` 块/函数）
- Modify: `crates/forma-cli/src/arch_lint.rs:540-565`（新增 `check_safety_comments` 与 `check_lsan_supp_breadth`）

**Interfaces:**
- Consumes: `scripts/lsan-gpu.supp`、`examples/android-e2e/src/host.rs` 现有 JNI/NDK 调用上下文
- Produces:
  - `fn check_safety_comments(root: &Path, violations: &mut Vec<String>)`（4 行回看，覆盖 `crates/`、`bindings/`、`packages/`、`examples/` 生产代码，不豁免 `is_unsafe_exempt` 文件，识别 `unsafe {`、多行 `unsafe\n{`、`unsafe /*...*/ {`、`unsafe fn`、`unsafe impl`）
  - `fn check_lsan_supp_breadth(path: &Path) -> Result<(), Vec<String>>`（拒绝 `leak:.+`、`leak:*`、`leak:forma_*`、`leak:vello*`、`leak:wgpu*` 等宽泛通配规则）

**Deliverables (产物):**
- `examples/android-e2e/src/host.rs` 全量精确 `// SAFETY:` 注释（0 缺失）
- `arch-lint` 新增 2 项硬门禁及正负向单测

**Acceptance Criteria (验收标准):**
- `cargo test -p forma-cli -- arch_lint` 退出码 `0`（含 `arch_lint_rejects_missing_safety_in_exempt_outer_host` 与 `arch_lint_rejects_broad_lsan_supp_pattern`）
- 4 行回看脚本扫描 `crates/`、`bindings/`、`packages/`、`examples/` 缺失总数 `== 0`
- `cargo run -q -p forma-cli -- arch-lint` 退出码 `0`

- [ ] **Step 1: Write failing unit tests in `crates/forma-cli/src/arch_lint.rs`**

1. `arch_lint_rejects_missing_safety_in_exempt_outer_host`：在临时目录写入 `examples/android-e2e/src/host.rs` 含无 `// SAFETY:` 的 `unsafe {`、多行 `unsafe\n{`、`unsafe fn`，断言 `check_safety_comments` 精确报出 `3` 条违规；写入 4 行内含有效 `// SAFETY: ...` 的版本则 `0` 条。
2. `arch_lint_rejects_broad_lsan_supp_pattern`：断言包含 `leak:.+`、`leak:*`、`leak:forma_render`、`leak:vello_cpu`、`leak:wgpu_hal` 的内容均被拒绝；现网 5 条精确驱动前缀（`libvulkan_lvp.so`、`libvulkan.so`、`libLLVM`、`libmesa`、`libdrm`）通过。

- [ ] **Step 2: Run tests and repo scan to verify RED**

Run: `cargo test -p forma-cli -- arch_lint_rejects_missing_safety_in_exempt_outer_host arch_lint_rejects_broad_lsan_supp_pattern`
Expected: FAIL（两个检查函数尚未实现）。同时对 `examples/android-e2e/src/host.rs` 运行 4 行回看扫描确认缺失清单（含 `:183,193,205,241-243,250,257-260,346,361-400,585,966,1271,1291` 等）。

- [ ] **Step 3: Implement guards in `arch_lint.rs` and annotate every missing `unsafe` site in `examples/android-e2e/src/host.rs`**

每条 `// SAFETY:` 必须写明该行真实的 JNI env 有效性、非空指针/数组长度或 NDK 生命周期不变量（禁止占位文本）；在 `arch_lint.rs` 主流程接线 `check_safety_comments` 与 `check_lsan_supp_breadth`（仅对非 `#[cfg(test)]` 生产代码生效，复用既有字符串/注释词法跳过逻辑）。

- [ ] **Step 4: Run covering tests and `arch-lint` to verify GREEN**

Run: `cargo test -p forma-cli -- arch_lint && cargo run -q -p forma-cli -- arch-lint`
Expected: PASS（`0` 违规），且 Android NDK（若本机已设 `ANDROID_NDK_HOME`）`cargo check -p forma-android-e2e --target aarch64-linux-android` 编译通过。

- [ ] **Step 5: Commit**

```bash
git add crates/forma-cli/src/arch_lint.rs examples/android-e2e/src/host.rs
git commit -m "fix(safety): document 28 Android host SAFETY invariants and enforce SAFETY/lsan guards in arch-lint"
```

---

### Task 5: Fix Wave 46 Deferred 3-Line Safety Nits & X11 `OnceLock` `dlclose` (`SPEC-V6-01-R6`, `R-W46-01`)

**Files:**
- Modify: `crates/forma-platform/src/win32/ffi.rs:2659-2670,3389-3412`
- Modify: `crates/forma-platform/src/harmonyos/ffi.rs:2084-2095`
- Modify: `crates/forma-platform/src/linux/x11/ffi.rs:263-295`

**Interfaces:**
- Consumes: 既有 `UdmfGuard`、`release_retained_sink`、`load_sym`、`dlopen`/`dlclose`
- Produces:
  - `win32/ffi.rs`: 局部 `struct RoInitGuard(bool)`（仅在 `S_OK`/`S_FALSE` 时 `Drop` 调 `ro_uninitialize`）；`ts_advise_sink` 先判 `punk` vtable 非空与 `try_borrow_mut()` 再 `release_retained_sink`
  - `harmonyos/ffi.rs`: `OH_Pasteboard_GetData` 后先以 `UdmfGuard` 托管非空 `raw_data`，再判定 `status != 0`
  - `linux/x11/ffi.rs`: 局部 `struct DlCloseGuard(*mut c_void)`，任一 `dlopen` 或 `load_sym` 失败即自动 `dlclose` 已打开句柄，成功则 `into_raw()`

**Deliverables (产物):**
- 4 处 FFI 边界修复及回归单测

**Acceptance Criteria (验收标准):**
- `cargo test -p forma-platform --features linux-x11 -- x11_dlclose_on_init_failure` 退出码 `0`
- `cargo test -p forma-platform -- harmonyos_getdata_destroys_nonnull_on_error` 退出码 `0`
- `cargo check -p forma-platform --target x86_64-pc-windows-gnu` 与 `cargo check -p forma-platform --target aarch64-unknown-linux-ohos` 均退出码 `0`

- [ ] **Step 1: Write failing unit tests for X11 `DlCloseGuard`, HarmonyOS `GetData` error+nonnull cleanup, and Win32 `RoInitGuard` decision helper**

将可纯 Rust 测量的决策逻辑抽成小型 `pub(crate)` / 私有辅助函数（如 `should_ro_uninitialize(hr: HRESULT) -> bool`、`DlCloseGuard` 配计数回调函数测试、`destroy_udmf_on_err_if_nonnull`），写明行为断言。

- [ ] **Step 2: Run tests to verify RED**

Run: `cargo test -p forma-platform --features linux-x11 -- x11_dlclose_on_init_failure harmonyos_getdata_destroys_nonnull_on_error win32_ro_init_guard`
Expected: FAIL（辅助函数/修复未添加）。

- [ ] **Step 3: Apply the 4 minimal FFI fixes**

按 Interfaces 逐点修改 `win32/ffi.rs:2659,3389`、`harmonyos/ffi.rs:2084` 与 `linux/x11/ffi.rs:268-272`；注意 `win32/ffi.rs` 中若 `CombaseFns` 尚未加载 `RoUninitialize` 符号，在 `ensure_combase` 中补 `load_sym("RoUninitialize")`（或保持可选，确保真实 Win32 调用）。

- [ ] **Step 4: Run covering tests and cross-target checks**

Run: `cargo test -p forma-platform --features linux-x11 -- x11_dlclose_on_init_failure harmonyos_getdata_destroys_nonnull_on_error win32_ro_init_guard && cargo check -p forma-platform --target x86_64-pc-windows-gnu && cargo check -p forma-platform --target aarch64-unknown-linux-ohos`
Expected: PASS（`0 failed`）。

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/win32/ffi.rs crates/forma-platform/src/harmonyos/ffi.rs crates/forma-platform/src/linux/x11/ffi.rs
git commit -m "fix(platform): resolve Wave 46 deferred safety nits and X11 OnceLock dlclose leak"
```

---

### Task 6: Fix 3 Wave 47 Packet Doc Nits & Record Wave 48 Exit Gate Log (`SPEC-V6-01-R7`, `AC8`)

**Files:**
- Modify: `docs/acceptance/wave-47-reaudit-packet.md:79,96,110`
- Create: `docs/acceptance/wave-48-gate-log.md`

**Deliverables (产物):**
- 修正后的 `docs/acceptance/wave-47-reaudit-packet.md`（`14.74 MiB`、`R-W46-01` 独立标注、`live_ax_attach_e2e` `skipped` 限定词）
- `docs/acceptance/wave-48-gate-log.md`（AC1..AC8 逐条命令与输出快照）

**Acceptance Criteria (验收标准):**
- `grep -q "14.74 MiB" docs/acceptance/wave-47-reaudit-packet.md && ! grep -q "15.1 MiB" docs/acceptance/wave-47-reaudit-packet.md && grep -q "skipped" docs/acceptance/wave-47-reaudit-packet.md` 退出码 `0`
- 全量双端退出门禁退出码 `0`

- [ ] **Step 1: Verify the 3 doc nits exist (RED)**

Run: `sed -n '79p;96p;110p' docs/acceptance/wave-47-reaudit-packet.md`
Expected: 显示 `:79` 混含 `R-W46-01`、`:96` 含 `15.1 MiB`、`:110` 缺 `skipped`。

- [ ] **Step 2: Patch the 3 exact lines in `docs/acceptance/wave-47-reaudit-packet.md`**

1. `:79` 将 `R-W46-01` 拆分标注为“Wave 46 延后安全细项（非远程 CI/硬件/Owner 项，排入 Wave 48）”。
2. `:96` `15.1 MiB` → `14.74 MiB`（`15,454,208 B`）。
3. `:110` 在 Podman Linux `1/1 passed` 后显式注明 `live AT-SPI probe skipped`（本地无 `dbus-run-session`；CI 由 `FORMA_REQUIRE_LIVE_ATSPI=1` 强制实跑）。

- [ ] **Step 3: Run full Wave 48 Dual-OS Exit Gate and write `docs/acceptance/wave-48-gate-log.md`**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint && cargo build -p forma-kernel --no-default-features && grep -q "14.74 MiB" docs/acceptance/wave-47-reaudit-packet.md && ! grep -q "15.1 MiB" docs/acceptance/wave-47-reaudit-packet.md`
（并在 Podman `docker.io/library/rust:1.99-trixie` 复跑 Linux 门禁，将实测输出写入 `docs/acceptance/wave-48-gate-log.md`。）
Expected: 全部退出码 `0`。

- [ ] **Step 4: Commit**

```bash
git add docs/acceptance/wave-47-reaudit-packet.md docs/acceptance/wave-48-gate-log.md
git commit -m "docs(acceptance): fix 3 Wave 47 packet nits and record Wave 48 exit gate log"
```
