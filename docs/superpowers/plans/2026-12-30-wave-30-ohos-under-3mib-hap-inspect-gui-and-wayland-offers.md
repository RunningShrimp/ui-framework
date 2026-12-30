# Wave 30 实施计划：HarmonyOS `< 3 MiB` Unsigned HAP、`forma-inspect --gui`、Wayland Offer 零泄漏与 Nit 收口

> **基线**: `24e6fec`（自 `feat/wave29-ohos-under-3mb-wayland-clipboard-flagship-gui-and-nits` 切出分支 `feat/wave30-ohos-under-3mib-hap-inspect-gui-and-wayland-offers`）
> **状态**: Wave 30A–30C 实施与顺序 Live 验证完成（收口于 `71a8e56`；独立复审 **`APPROVE`**，`0 Critical / 0 Important`；Final Dual Gate 随 `71a8e56` 记录为 pending，待后续独立复核）。
> **前置波次**: [Wave 29 计划](2026-12-30-wave-29-ohos-under-3mb-wayland-clipboard-flagship-gui-and-nits.md)
> **关联规范**: [SPEC-V3-03](../../sdd/v3/SPEC-V3-03-HARMONYOS-NEXT-NATIVE-AND-MULTILANG-API.md) · [SPEC-V3-05](../../sdd/v3/SPEC-V3-05-FLAGSHIP-APPS-OSS-RELEASE-AND-V1-FREEZE.md) · [ADR-008](../../adr/ADR-008-native-window-backend-and-unsafe-boundary.md) · [ADR-011](../../adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md)

---

## 硬约束（Hard Invariants）

- **零新增外部依赖**：严禁新增外部 crate，严禁修改根 `Cargo.toml` / `Cargo.lock`；`git diff 24e6fec -- Cargo.lock` 必须为空；根 `Cargo.lock` 中 `uniffi == 0`。
- **架构与契约冻结**：严格遵守 `ADR-018`（L0–L4 DAG，11 个核心 crate，零跨层违例）与 `ADR-025`（`tests/parity/tests/v1_contract_freeze.rs` `8/8`）。
- **内存与 Panic 安全**：全仓 `unsafe_code = deny`（仅 `ADR-008`/`011`/`018` 受控 FFI 单点破例）；库与生产代码零 `unwrap`/`expect`；错误统一 `forma_kernel::FormaError`；`bindings/forma-ohos-napi/Cargo.toml` **保持**默认 `panic = "unwind"` 以维持 `bindings/forma-ohos-napi/src/capi.rs` 的 `std::panic::catch_unwind` ABI 边界防护。
- **扁平公共 API**：严禁非 `unsafe` 的 `pub fn` 裸指针参数或返回（`*const`/`*mut`）；公共 API 零借用生命周期返回（`<'a>`）。
- **仓库卫生**：`AGENTS.md <= 3000` 字符；受跟踪文件严禁写入个人宿主绝对路径或 `file://` 本地 URI；独立子工作区（`bindings/forma-ohos-napi`、`examples/forma-embedded-mcu`、`examples/forma-embedded-rpi`）禁止残留临时 `Cargo.lock`。
- **诚实证据口径**：模拟器、虚拟机与转译层结果不替代物理真机硅片或商业 AGC 签收（保持 `pending-physical-board` / `pending-commercial-agc`）。

---

## 阶段结构

```mermaid
flowchart LR
    W30A["30A: 分支/计划/forma-inspect 清单与离线 lock 对齐"]
    W30B1["30B1: OHOS < 3 MiB unsigned HAP (-fno-exceptions -fno-rtti)"]
    W30B2["30B2: Wayland pending_offers 零泄漏 / IME seat 门控 / 严格剪贴板断言"]
    W30B3["30B3: apps/forma-inspect 原生桌面 --gui (+ --self-mcp)"]
    W30B4["30B4: apps/forma-hmi-twin 窗口尺寸上限与外部关窗守卫"]
    W30B5["30B5: macOS pre-open fallback caret 保留 Nit"]
    W30C["30C: 集成 + 复审 + 4 顺序 Live 站 + 文档对账 + 验收复审 + 最终双门禁"]

    W30A --> W30B1 & W30B2 & W30B3 & W30B4 & W30B5
    W30B1 & W30B2 & W30B3 & W30B4 & W30B5 --> W30C
```

---

## Wave 30A：分支、计划与 `apps/forma-inspect` Manifest / Lockfile 对齐

1. **分支切出**：确认 `HEAD` 为 `24e6fec` 且工作区干净，切出 `feat/wave30-ohos-under-3mib-hap-inspect-gui-and-wayland-offers`。
2. **本计划文档**：新增 `docs/superpowers/plans/2026-12-30-wave-30-ohos-under-3mib-hap-inspect-gui-and-wayland-offers.md`。
3. **`apps/forma-inspect/Cargo.toml`**：
   - 在 `[dependencies]` 下添加 `forma-platform = { path = "../../crates/forma-platform", default-features = false, features = ["cpu"] }`。
   - 在 `[features]` 下添加可选特性 `linux-wayland = ["forma-platform/linux-wayland"]`。
   - 保持 `default = ["mcp"]` 与 `mcp = ["dep:forma-ax"]` 不变。
4. **`apps/forma-inspect/Cargo.lock` 离线对齐**：
   - 删除旧 `apps/forma-inspect/Cargo.lock`，在 Podman `docker.io/library/rust:1.99-trixie`（挂载 `forma-cc-registry` 与 `forma-cc-target`）中执行 `cargo generate-lockfile --offline --manifest-path apps/forma-inspect/Cargo.toml`。
   - 逐项对比 `apps/forma-inspect/Cargo.lock` 与根 `Cargo.lock` 中全部外部 `(name, version)` 集合，确认零版本漂移。
5. **离线与跨端预检**：
   - `cargo test --manifest-path apps/forma-inspect/Cargo.toml --offline`
   - `cargo clippy --manifest-path apps/forma-inspect/Cargo.toml --all-targets --offline -- -D warnings`
   - Podman Linux `cargo check -j 1 --offline --manifest-path apps/forma-inspect/Cargo.toml --features linux-wayland`
   - `cargo check --target x86_64-pc-windows-gnu --manifest-path apps/forma-inspect/Cargo.toml --offline`
   - `cargo run -q -p forma-cli -- arch-lint`
6. **卫生与提交**：确认 `git diff 24e6fec -- Cargo.lock` 为空、三个独立子工作区无 `Cargo.lock`、无个人绝对路径，仅暂存并提交计划文档、`apps/forma-inspect/Cargo.toml` 和 `apps/forma-inspect/Cargo.lock`。

---

## Wave 30B：严格互斥并行矩阵（`30B1–30B5`，零文件重叠）

| Worker | 独占文件所有权（严禁跨界） | 核心交付范围 | 关键约束与验收 |
| --- | --- | --- | --- |
| **30B1** | `scripts/build-ohos-host.sh`、`examples/forma-ohos-host/entry/src/main/cpp/**` | 对 `libforma_ohos_host.so` 启用 `-fno-exceptions -fno-rtti`（并按需移除对 `-static-libstdc++` 运行时膨胀的依赖），将 Wave 29 遗留的 `entry-unsigned.hap` `3,251,003 B`（超 `3 MiB` `3,145,728 B` **`+105,275 B`**）压缩至严格 `< 3 MiB`（`entry-unsigned.hap < 3,145,728 B`） | 保留 `bindings/forma-ohos-napi/Cargo.toml` 的 `panic = "unwind"` 与 `capi.rs` `catch_unwind`；保持零 `libc++_shared.so` 动态依赖；实测输出 `OHOS_SLIM_SIZE so_bytes=... host_so_bytes=... hap_bytes=...` 与 `DT_NEEDED` |
| **30B2** | `crates/forma-platform/src/linux/wayland/{mod.rs,state.rs,wire.rs,tests.rs}` | 修复 Wave 29 审查遗留：零泄漏 `pending_offers`（销毁孤立非 `Selection` `wl_data_offer` 并执行 `offer_mimes.clear()`）、为 `IME` 补齐 `seat` 存在性门控，并将 live Wayland 剪贴板测试从条件 `if let Some` 收紧为严格断言（明确断言并打印 `Some("forma-wl-clip")`）；注：`last_input_serial == 0` selection 所有权守卫在 Wave 30 延期未改（保持 `wire.rs` 既有 `set_selection(..., last_input_serial())` 行为） | 严格零 `unsafe`；零 `unwrap`/`expect`（库代码）；单测覆盖孤立 offer 销毁、`offer_mimes` 清理与 `IME` seat 门控（`last_input_serial == 0` 守卫延期），供 `30C` `wayland-0` 实跑 |
| **30B3** | `apps/forma-inspect/src/**`、`apps/forma-inspect/tests/**`（不改 `Cargo.toml`/`Cargo.lock`） | 为 `apps/forma-inspect` 接入原生桌面 `--gui` 窗口模式（及可选 `--gui --self-mcp` 协同运行，复用 `forma-platform`、`forma-layout`、`forma-render`），保持既有 `--headless-demo`、`--self-mcp`、`--attach`、`--export-bundle`、`--verify-journal` CLI 路径完整可用 | 零新增依赖；`#![forbid(unsafe_code)]`；零 `unwrap`/`expect`；错误统一 `FormaError` 向上传播；macOS/Windows/Linux `--features linux-wayland` 编译与测试全绿 |
| **30B4** | `apps/forma-hmi-twin/src/**`（不改 `Cargo.toml`/`Cargo.lock`） | 为 `apps/forma-hmi-twin` 的 `resolve_window_size` 添加合理的窗口尺寸上限封顶（防止异常宽高导致超大帧缓冲分配/OOM），并补齐外部关窗事件守卫（避免无谓错误或悬空循环） | 零新增依赖；零 `unwrap`/`expect`；`default`（`console`）、`device` 与 Linux `--features linux-wayland` 编译/测试全绿 |
| **30B5** | `crates/forma-platform/src/macos/{ffi.rs,surface.rs}`、`crates/forma-platform/tests/macos_ime.rs` | 修复 Wave 29 审查遗留 Nit：未触发 IME 的窗口保持打开时，避免关窗/新窗操作误清或污染 `MAC_IME_DEFAULT_RECT` pre-open fallback caret 状态 | 受控 FFI `unsafe` 单点；零 `unwrap`/`expect`；主线程 `macos_ime` 与 `forma-platform --lib` 通过 |

> **共享禁区**：`30B1–30B5` 均不得修改 `AGENTS.md`、根 `Cargo.toml`/`Cargo.lock`、`apps/forma-inspect/Cargo.toml`/`Cargo.lock`、`apps/forma-hmi-twin/Cargo.toml`/`Cargo.lock`、`bindings/forma-ohos-napi/Cargo.toml`、`crates/forma-platform/Cargo.toml` 及 `tests/parity/tests/v1_contract_freeze.rs`。

---

## Wave 30C：集成、复审、顺序 Live 站、文档对账与最终双门禁

1. **集成与提交**：合入 `30B1–30B5` 改动，核验零文件冲突、零残留临时 `Cargo.lock`、零个人路径、`git diff 24e6fec -- Cargo.lock` 为空。
2. **独立只读复审循环**：审查全部改动，修复所有 Critical / Important 问题直至 **`APPROVE`**。
3. **4 个顺序 Live 验证站（避免并发争用宿主机/模拟器资源）**：
   - **Station 1 — macOS 原生**：运行 `macos_ime`、`backdrop`、`forma-platform --lib`、`apps/forma-inspect --gui`（含可选 `--gui --self-mcp`）与 `apps/forma-hmi-twin --gui` 冒烟。
   - **Station 2 — Ubuntu 26.04 ARM64 Live `wayland-0`**：运行 `forma-platform --features linux-wayland,fbdev`，验证严格 `Some("forma-wl-clip")` 剪贴板 roundtrip、零泄漏 `pending_offers`、`IME` seat 门控及 `forma-inspect --features linux-wayland -- --gui` / `forma-hmi-twin --features linux-wayland -- --gui` 冒烟。
   - **Station 3 — Windows 11 Prism Live UIA**：运行 `forma-platform`（含 `win32::*`）回归及 `forma-inspect --gui` / `forma-hmi-twin --gui` 冒烟。
   - **Station 4 — HarmonyOS `Mate 90 Pro` + `MateBook Pro` `< 3 MiB` Unsigned HAP**：实测 `-fno-exceptions -fno-rtti` 构建后的 `OHOS_SLIM_SIZE`（验证 `entry-unsigned.hap < 3,145,728 B` 及 `DT_NEEDED`）与双端真渲染帧 Hilog，完成后优雅停止模拟器。
4. **文档对账**：回填全部实测字节数、测试计数、计划偏差与遗留非阻塞项（诚实标注 `pending-physical-board` / `pending-commercial-agc`）。
5. **最终验收复审**：独立复审确认代码、测试与文档证据链一致。
6. **最终双门禁（Final Dual Gates）**：
   - macOS 全量门禁：`fmt`、`clippy --workspace --all-targets --all-features -- -D warnings`、`cargo test --workspace`（含 `v1_contract_freeze` `8/8`）、`arch-lint`、`codegen-ir --check`、`AGENTS.md` 预算与根 `Cargo.lock` 校验。
   - 独立子工作区验证（确认无残留临时 `Cargo.lock`）。
   - Podman Linux 统一 `/target` 交叉门禁。

---

## 执行与实测验证汇总（Execution & Verification Summary）

- **提交链路**：`6aa473e`（Wave 30A：`3 files, +504/-55`）、`ca1a2c3`（Wave 30B：`11 files, +1197/-168`）、`6b5d76f`（Wave 30B-Fix：`3 files, +54/-21`；独立复审闭环：**`REQUEST_CHANGES` → `6b5d76f` → `APPROVE`**，`0 Critical / 0 Important`）。
- **HarmonyOS `< 3.00 MB` / `< 3 MiB` 判决（`Mate 90 Pro` Mobile & `MateBook Pro` PC `2in1` 模拟器）**：**达成全包（unsigned 与 signed `.hap`）双口径 `< 3.00 MB` 与 `< 3 MiB`**。零 `libc++` C++17 宿主（`-Os -fno-exceptions -fno-rtti -ffunction-sections -fdata-sections -Wl,--gc-sections -nostdlib++`，POSIX `pthread_mutex_t`/`pthread_once_t`，`OwnedArray<T>`，定长 `pending_avoid_area[kMaxAvoidAreaJsonLen + 1]` 及 `pending_buf_ok` OOM 保留守卫；同步 `CMakeLists.txt` 与 `scripts/build-ohos-host.sh`）。实测 `OHOS_SLIM_SIZE so_bytes=2853248 host_so_bytes=21376 hap_bytes=2886747 hap_headroom_3mib=258981`：
  - stripped `libforma_ohos_napi.so`：**`2,853,248 B`（`2.72 MiB`）**——较 Wave 27 `10,044,256 B` **`-7,191,008 B`（`-71.59%`）**、较 Wave 28 `4,479,488 B` **`-1,626,240 B`（`-36.30%`）**，`DT_NEEDED: [libc.so]`；
  - stripped `libforma_ohos_host.so`：**`21,376 B`（`20.88 KiB`）**——较 Wave 29 `385,632 B` **`-364,256 B`（`-94.46%`）**、较 Wave 28 `423,072 B` **`-401,696 B`**，零 `std::`、零 `libc++_shared.so`、零 `libstdc++`；
  - `entry-unsigned.hap`：**`2,886,747 B`（`2.75 MiB`）**——较 Wave 29 `3,251,003 B` **`-364,256 B`**、较 Wave 28 `4,914,683 B` **`-2,027,936 B`**，**低于 `3 MiB`（`3,145,728 B`）`258,981 B` 且低于 `3.00 MB`（`3,000,000 B`）`113,253 B`**；
  - `entry-signed.hap`：`Mate 90 Pro` **`2,962,908 B`**（低于 `3 MiB` `182,820 B` / 低于 `3.00 MB` `37,092 B`，较 Wave 27 `10,626,858 B` **`-72.12%`**），`MateBook Pro` **`2,962,892 B`**（低于 `3 MiB` `182,836 B` / 低于 `3.00 MB` `37,108 B`）；
  - 双端首次运行（零重试）即输出 live Hilog `FORMA_OHOS_FRAME_PRESENTED source=rust_cpu_backend ... ax=3`：**`Mate 90 Pro`（`1280×2598`）**、**`MateBook Pro`（`2090×1324`）**。
- **`apps/forma-inspect` 旗舰桌面 `--gui`（+ `--gui --self-mcp`）**：`#![forbid(unsafe_code)]`，`Cargo.lock` 离线对齐根 `Cargo.lock`（`166` 个 `[[package]]` 条目 = `155` 外部 + `11` 本地路径包，`0` 外部版本/校验和差异）；`InspectGuiSession::mount` 在首次 MCP poll #1 前先执行 frame 0 tick（回归测试 `inspect_gui_mount_populates_ax_hit_rects_before_render`）。Live `--gui --self-mcp 127.0.0.1:58834 --max-polls 1` 渲染并输出 `1280×800` RGBA PNG **`145,183 B`**；Live macOS `Forma-Inspect --gui` **`1280×800` RGBA PNG `145,183 B`** 与 Live Ubuntu Wayland `Forma-Inspect --features linux-wayland -- --gui` **`1280×800` RGBA PNG `145,183 B`** 实现 **`0 B` 差值完全一致**（SHA-256 `2bd4b1d4022ff0349d9697649f0e5267963673ed2e829ba2268bcf2f494fc377`）；Live Windows 11 Prism 原生 MSVC `forma-inspect --offline` **`43/0`**（零警告，`29 lib + 4 bin + 10 e2e`）。
- **Linux Wayland（`Ubuntu 26.04 ARM64` `wayland-0` / `gnome-shell`）**：`pending_offers: VecDeque` 零泄漏 FIFO 驱逐（`push_bounded_offer` / `take_and_evict_others` + `Drop` 清理），`IME` 门控于 `text_input_v3 && seat`，live Mutter 严格执行 `assert_eq!(surface.sync_clipboard().as_deref(), Some("forma-wl-clip"))`（`forma-platform --features linux-wayland,fbdev` **`138/0`**）。说明：live 测试未单独打印 `data_device_manager && seat` 布尔行（Wave 29 已确认 Mutter 公布 `wl_data_device_manager v3` 与 `wl_seat v10`）。
- **macOS（`AppKit`）**：`clear_ime_state_for_window(window_id, clear_default_rect)` 在首个未触发 IME 的窗口关闭后保留 pre-open fallback caret（`macos_ime` **`3/3`**、`backdrop` **`2/2`**，live `Forma-HMI-Twin --gui` **`1280×800` RGBA PNG `81,851 B`**）。
- **`apps/forma-hmi-twin`**：`clamp_window_dim`（`320..=16_384`）+ 置于 `if loop_state.dirty` 外的外部关窗守卫 `if !surface.is_open(win) { break; }`（`console` **`15/0`**、`device` **`15/0`**）。
- **Web（`wasm32`）**：`scripts/check-web-e2e.sh` **PASS**（`30s`，`raw_gz9=1,313,699 B`，`opt_gz9=1,364,810 B`，裸 `/` 0 errors，`E2E PASS`，`packages/forma-ts` **`6/0`**）。
- **Windows 11 Prism**：`forma-platform --lib` **`148/0`**、**`win32::*` `38/38`**（`1.03s`，零警告）。
- **遗留非阻塞审查 Nit**：`JsOnAvoidArea` `written == 0`；`ConsoleGuiSession::resize` 上限封顶；`EnsureSessionCreatedLocked` pending AvoidArea 序列计数器；Wayland `is_frame_pacing_ready() == false` 首轮迭代 MCP poll 顺序。
- **门禁与真实口径**：Final Dual Gate（`gate.sh` + Podman Linux）待本次 docs 提交后立即执行（pending）。模拟器、虚拟机与 Prism 转译结果**不构成**物理真机硅片或商业 AGC 签收（保持 `pending-physical-board` / `pending-commercial-agc`）。
