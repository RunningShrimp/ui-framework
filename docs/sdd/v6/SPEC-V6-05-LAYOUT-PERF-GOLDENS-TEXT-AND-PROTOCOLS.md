# SPEC-V6-05: 布局热路径、跨 OS 基准、38/51 黄金像素闭环、文本缓存与 Web/Linux 协议修复

> **状态**：Draft · **日期**：2026-12-31 · **波次**：Wave 52（`P1-1`, `P1-4`, `P1-5`）  
> **代码基线**：`main` `c6825fc` / `dev` `dc62f18`（依赖 Wave 48 治理审计收口与 Wave 49 Web `full_demo` WASM 余量回收）  
> **所属 Crate**：`crates/forma-runtime/` · `crates/forma-render/` · `crates/forma-design/` · `crates/forma-rust-dsl/` · `crates/forma-platform/src/{web,linux}/` · `crates/forma-cli/` · `packages/forma-ts/` · `tests/goldens/`  
> **追踪审计项**：`P1-1`, `P1-4`, `P1-5`, `FG-10`, `FG-11`, `FG-12`, `IC-02`, `IC-07`, `PG-04`, `PG-06`, `PG-07`, `PG-08`, `PG-10`  
> **关联文档**：[FINAL_AUDIT_REPORT.md](../../../.audit/FINAL_AUDIT_REPORT.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md) · [ADR-026](../../adr/ADR-026-WEB-WASM-SLIM-RUNTIME-AND-FONT-PACK-BUDGET.md)

---

## 1. 现状审计（Grounded at `c6825fc` / `dev dc62f18`）

- **布局热路径与回滚缺口（`P1-4`）**：
  - `crates/forma-runtime/src/engine/mod.rs:2199` 附近在存在 `content_clamps` 或任意 `root inset > 0` 时对 `self.scene.styles` 执行全量 `StyleTable` 克隆，重创移动端与低内存设备脏重排开销。
  - `crates/forma-runtime/src/engine/mod.rs:190,247` 定义 `MAX_TEXT_SETTLE_ROUNDS = 1` 与 `composite_layout_cap() = (MAX_TEXT_SETTLE_ROUNDS + 1) * MAX_LAYOUT_PASSES = 8`（`engine_tests.rs:20` 断言 `8`），与 `AGENTS.md` 规范常量 `MAX_LAYOUT_PASSES = 4`（`forma-kernel/src/lib.rs:81`）存在未走 ADR 统一口径的双数风险。
  - `crates/forma-runtime/src/engine/mod.rs:2255` 在 `needs_text_resettle()` 触发时直接 `self.cache.clear()` 清空整张 `LayoutCacheTable`，将单节点换行变更放大为全树重算。
  - `crates/forma-cli/src/bench.rs:26` 记录 `collection-view` Linux `VmHWM` 峰值达 **`78.7 MiB`**（默认值天花板 `128 MiB`；稳态 RSS 仅 **`15,454,208 B` = `14.74 MiB`**），峰值/稳态比超 `5.3×`。
  - `crates/forma-runtime/src/engine/mod.rs:641` `NodeUndoSnapshot` 与 `EngineRollbackCheckpoint` 遗漏 `editor`（光标/选区/亲和）与 `state_store`，导致 `apply_bytes_rollback_safe`（`ir.rs:2692`）在热重载中途失败后无法恢复编辑器与状态仓库。
- **粘滞表头、TS 可变行高、伪基准与 RSS 盲区（`FG-10`, `FG-11`, `IC-07`, `PG-10`）**：
  - `VIRTUAL_STICKY_HEADER_Y_KEY`（`forma-rust-dsl/src/widgets/mod.rs:37`、`mount.rs:1153`）由 `clamp_sticky_header_y`（`forma-design/src/state/collections.rs:289`）算出并存入 `state_store`，由 `VirtualList::sticky_header_y`（`data.rs:89-95`）读取，但零布局/渲染 pass 消费。
  - `packages/forma-ts/src/forma.js:3617` `DataTable` 与行 `3985` `LogViewer` 在传入 `rowHeights` 时仍硬编码 `height: rowH`，且 `computeVirtualWindow`（行 `2708`）每次调用重建 `O(N)` 前缀和数组。
  - `crates/forma-cli/src/bench.rs:312-358` `measure_variable_window_run` 忽略 `config.gpu`，仅计时纯算术 `VirtualWindowState`，返回 `backend = "headless-state-machine"`。
  - `crates/forma-cli/src/bench.rs:208,233-239` `resident_bytes()` 与 `peak_resident_bytes()` 在非 Linux 平台无条件返回 `None`。
- **文本缓存、Web 导航/DPI 与 Linux 协议断层（`P1-5`, `FG-12`, `IC-02`, `PG-04`, `PG-06`, `PG-07`, `PG-08`）**：
  - `crates/forma-runtime/src/text_edit.rs:338` `GlyphCacheKey` 遗漏 `direction` 与 `locale`。
  - `crates/forma-runtime/src/engine/text.rs:1657` 使用 `#[cfg(not(target_arch = "wasm32"))]` 禁用 Web 视觉 BiDi `CaretAffinity` 导航；且 CI 缺乏直接针对 `wasm32` 的 BiDi/字体包排版校验（`PG-06`）。
  - `crates/forma-render/src/lib.rs:217` 暴露 `CpuBackend::set_subpixel_order`（`subpixel.rs` 已实现完整 RGB/BGR 3× 超采样 5-tap FIR），但全仓生产调用方为 **`0`**（`IC-02`）。
  - `crates/forma-platform/src/web/navigation.rs:62-80` `extract_route_from_parts` 在根路径 `""`/`"/"`/`"/index.html"` 且存在非空 hash 时丢弃 `search` 查询参数；`on_route_change`（行 `424`）只增不删闭包。
  - `crates/forma-platform/src/web/web_surface.rs` 仅在 `window resize` 轮询 `device_pixel_ratio()`，缺 canvas `ResizeObserver` 与 `matchMedia('(resolution: ...dppx)')`。
  - Linux X11（`PG-04`）：`x11/clipboard.rs:552` 拒收入站 `INCR`；`dlopen libX11` XIM 未调 `setlocale(LC_CTYPE, "")` 且缺 `XIMPreeditCallbacks`；缺 `open_popup`、`begin_interactive_resize` 与 per-monitor RandR DPI（注：`x11/ffi.rs:268-272` `OnceLock` 失败路径漏 `dlclose` 由前置 Wave 48 Task 5 / `SPEC-V6-01-R6` 收口，本波次仅保留并验证）。
  - Linux Wayland（`FG-12`, `PG-04`）：`wayland/hybrid.rs:36-40` 声明 `wp_viewporter` `crop_rect` 与 `clip_radius` 但未绑定协议且无圆角视觉裁剪；`wayland/mod.rs:442` 硬编码 `VsyncScheduler::new(60)`；`zwp_text_input_v3` 忽略 `DeleteSurroundingText` 并丢弃 `preedit cursor`。
  - Linux AT-SPI2（`PG-04`）：`linux/atspi_dbus.rs` 暴露 `Accessible/Action/Component`，但未实现 `org.a11y.atspi.Socket.Embed` 与向 `org.a11y.atspi.Registry` 注册，Orca 无法自动发现。
- **黄金像素矩阵与清单校验漏洞（`P1-1`, `PG-10`）**：
  - `tests/goldens/manifest.json`（`schema_version = 2`）共 `51` 条，仅 `13/51` 已验证（`macos-aarch64` `12/12`、`web-chromium` `1/1`），**`38/51` 处于 `PENDING-CI-REMOTE`**（`windows-x64` `0/12`、`linux-wayland` `0/12`、`linux-x11` `0/12`、`android-emu` `0/1`、`ios-sim` `0/1`）。
  - `tests/goldens/manifest.json:724` 将 `android-emu.arch` 误记为 `"x86_64"`，与 CI API 35 `"arm64-v8a"` 漂移。
  - `crates/forma-cli/src/capture.rs:1875` `load_manifest_for_check` 静默放行缺失 `manifest.json`（返回 `Ok(None)`）并接受旧 `schema_version == 1`。

---

## 2. 规范性需求（Normative Requirements）

- **SPEC-V6-05-R1（布局热路径优化、常量 ADR 对账与回滚快照完整化）**（`P1-4`）：
  - `FrameEngine` 布局入口（`engine/mod.rs:2199`）MUST 消除 `content_clamps` / `root inset > 0` 场景下的 `StyleTable` 全表克隆，改为按受影响节点构造轻量覆盖映射（`style_overrides: NodeTable<Style>`），脏重排时 `style_table_clones == 0`。
  - MUST 通过正式 ADR（修订 `docs/architecture/` 与 `AGENTS.md`）对账 `composite_layout_cap()`（`8`）与 `MAX_LAYOUT_PASSES`（`4`）：将 `MAX_TEXT_SETTLE_ROUNDS = 1` 登记为规范派生常量，明确单轮布局 `<= MAX_LAYOUT_PASSES (4)`、含文本二次收口总上限 `<= composite_layout_cap() (8)`，严禁代码与文档双口径漂移。
  - `needs_text_resettle()`（`engine/mod.rs:2255`）MUST 仅失效文本测量尺寸发生变化的节点及其祖先链缓存，不得无条件清空整张 `LayoutCacheTable`。
  - 剖析并压降 `collection-view` 基准的 `VmHWM` 峰值（当前 `78.7 MiB` vs 稳态 `14.74 MiB`），通过消除临时全量行构造/重复布局缓冲区分配，使 `VmHWM <= 48 MiB` 且稳态 `rss_bytes <= 20 MiB`。
  - `NodeUndoSnapshot` 与 `EngineRollbackCheckpoint` MUST 覆盖 `editor`（caret/selection/affinity/marked）与 `state_store`，保证 `apply_bytes_rollback_safe` 任意中途失败后零状态残留。

- **SPEC-V6-05-R2（粘滞表头接线、TS 可变行高、真实 100k 渲染基准与跨 OS RSS）**（`P1-4`, `FG-10`, `FG-11`, `IC-07`, `PG-10`）：
  - 布局/挂载/绘制管线 MUST 消费 `VIRTUAL_STICKY_HEADER_Y_KEY`，将 `clamp_sticky_header_y` 算出的偏移实时应用到对应粘滞表头节点的布局或平移变换（覆盖 `VirtualList`/`DataTable`/`LogViewer`）。
  - `packages/forma-ts/src/forma.js` 中 `DataTable` 与 `LogViewer` MUST 在提供 `rowHeights` 时输出每行真实 `height: rowHeights[r]`（严禁统一回填 `rowH`）；`computeVirtualWindow` MUST 复用可增量更新的 Fenwick 树或版本化前缀和缓存，避免每次滚动 `O(N)` 全量重建。
  - `forma bench --check --items 100000 --frames 500 --variable-height` MUST 执行真实布局+文本排版+渲染循环（CPU/GPU 均可选），输出 `backend != "headless-state-machine"`，强制 `window_rows <= viewport_cap + overscan` 并门禁稳态 `rss_bytes`。
  - `bench::resident_bytes()` 与 `bench::peak_resident_bytes()` MUST 支持 Linux（`/proc/self/smaps_rollup` + `VmHWM`）、macOS（`mach task_info`：`phys_footprint`/`resident_size` 与峰值）及 Windows（`GetProcessMemoryInfo`：`WorkingSetSize`/`PeakWorkingSetSize`）；为允许 `forma-cli` 在 `macOS`/`Windows` 目标依赖 `forma-platform`（`default-features = false`）承载安全 RSS helper，MUST 先追加 `ADR-018` target-gated 增补（比照 `ADR-018:27` `forma-ax` Windows 增补）并同步更新 `crates/forma-cli/src/arch_lint.rs:51-55` `CRATE_RULES`；所有 `unsafe` FFI 仅限隔离 helper 且附 `// SAFETY:`，返回值保持平扁 `Option<u64>`。

- **SPEC-V6-05-R3（文本缓存完备性、`wasm32` BiDi 光标亲和与亚像素光栅接线）**（`P1-5`, `IC-02`, `PG-06`）：
  - `GlyphCacheKey`（`text_edit.rs:338`）MUST 包含 `direction`（布局/文本方向）与规范化 `locale` 标签，确保切换 LTR↔RTL 或 CJK 区域字形（`zh-CN` ↔ `ja-JP`）时立即失效旧字形轮廓。
  - 移除 `engine/text.rs:1657` 的 `#[cfg(not(target_arch = "wasm32"))]`，在 `wasm32` 上恢复视觉 BiDi `CaretAffinity` 导航；本项依赖 Wave 49 已收回的 WASM `full_demo` 包体余量，合入后 `scripts/check-web-e2e.sh` MUST 仍满足 `.full_demo.total_gz9 <= 1,228,800 B`（`>= 29,491 B (28.80 KiB)` 余量；`30 KiB = 30,720 B` 参考 `1,227,571 B`）。
  - `forma-platform` 各 CPU 呈现路径 MUST 从 OS 显示器像素排列查询或显式外观配置读取 `SubpixelOrder` 并调用 `CpuBackend::set_subpixel_order`（`crates/forma-render/src/lib.rs:217`），无硬件信息时诚实保持 `Grayscale` 并记录诊断位。
  - CI MUST 增加面向 `wasm32` 的 BiDi 与外部/最小字体包加载排版测试（`PG-06`），严禁仅靠桌面宿主单测宣称 Web 文本正确性。

- **SPEC-V6-05-R4（Web 路由/DPI 监听与 Linux X11/Wayland/AT-SPI2 协议闭环）**（`P1-5`, `FG-12`, `PG-04`, `PG-06`, `PG-07`, `PG-08`）：
  - `WebNavigationHost::extract_route_from_parts`（`web/navigation.rs:62-80`）MUST 在根路径 `""`/`"/"`/`"/index.html"` 且存在非空 hash 时完整保留 `search`（`/?a=1#h` → `"/?a=1#h"` 或与 `normalize_route` 统一规则，不得静默丢弃 `?a=1`）；`on_route_change` MUST 返回可取消订阅的 `RouteSubscription`（或 `unsubscribe(id)` 方法），释放对应回调避免内存泄漏。
  - `web/web_surface.rs` MUST 注册 canvas `ResizeObserver` 与 `matchMedia('(resolution: ...dppx)')` 监听（并在表面 `Drop` 时断开/解绑 `Closure`），覆盖跨屏恒定逻辑尺寸 DPR 变动。
  - Linux X11：`x11/clipboard.rs:552` MUST 实现有界入站 `INCR` 增量接收（复用 `max_wire_bytes` 上限）；`x11/ffi.rs` 初始化 XIM 前 MUST 调用 `setlocale(LC_CTYPE, "")` 并接入 `XIMPreeditCallbacks`（并保留/验证 Wave 48 Task 5 已修复的行 `268-272` `OnceLock` `DlCloseGuard`）；补齐 `open_popup`（`override_redirect` / 焦点与抓取安全释放）、`begin_interactive_resize`（`_NET_WM_MOVERESIZE` 方向常量）及 per-monitor RandR DPI（按窗口中心所在输出选择 DPI）。
  - Linux Wayland：`wayland/hybrid.rs` MUST 真实绑定 `wp_viewporter`（`wp_viewport.set_source`/`set_destination`）应用 `crop_rect`；对 `clip_radius > 0` MUST 实施圆角区域遮罩裁剪或在能力协商/计划阶段显式拒绝假绿；`wayland/mod.rs:442` `VsyncScheduler` MUST 使用 `wl_output.mode` 上报的真实刷新率 Hz（仅无输出事件时回退 `60`）；`zwp_text_input_v3` MUST 处理 `DeleteSurroundingText` 并转发 `preedit cursor` 区间。
  - Linux AT-SPI2：`linux/atspi_dbus.rs` MUST 实现 `org.a11y.atspi.Socket.Embed` 调用并向 `org.a11y.atspi.Registry` 注册根应用对象路径，保证 Orca 等读屏可自动发现。

- **SPEC-V6-05-R5（38/51 黄金像素矩阵远端采集闭环与 Manifest v2 严格门禁）**（`P1-1`, `PG-10`）：
  - 在原生 CI runner 上采集并回填其余 **5 个非 OHOS 远端平台**的全部 **`38/51`** `PENDING-CI-REMOTE` 条目：`windows-x64`（`12/12`）、`linux-wayland`（`12/12`）、`linux-x11`（`12/12`）、`android-emu`（`1/1`）、`ios-sim`（`1/1`）（连同已验 `macos-aarch64` `12/12` 与 `web-chromium` `1/1` 合计 **7/7 非 OHOS 平台全绿**；`harmonyos-pc`/`harmonyos-mobile` 的 `.platforms` 与 `.entries` 维持 `PENDING-CI-REMOTE` 并由 `SPEC-V6-03-R5` / `W50-T6` 及自托管 OHOS runner 单独跟踪）；**严禁在本地跨平台伪造或手写哈希填充 PNG 基线**。
  - 修正 `tests/goldens/manifest.json:724` `android-emu.arch` 为 `"arm64-v8a"`，与 `platform-matrix.yml` 实际 API 35 模拟器一致；保持 `schema_version = 2`、`max_channel_diff <= 2`、`min_ssim >= 0.995`。
  - 收紧 `crates/forma-cli/src/capture.rs:1875` `load_manifest_for_check`：当 `manifest.json` 缺失或 `schema_version != 2`（含旧版 `v1`）时 MUST 返回 `Err(CliError)` 非零退出，杜绝静默跳过基线校验。

---

## 3. 可证伪机检验收标准（Acceptance Criteria）

- **SPEC-V6-05-AC1**：`cargo test -p forma-runtime -- style_table_no_full_clone text_resettle_partial_invalidation` 退出码 `0`，断言 `root inset > 0` 与 `content_clamps` 存在时脏重排 `style_table_clones == 0`，且单节点换行变化不清空无关子树布局缓存；`docs/adr/` 已合入 `composite_layout_cap()` 对账 ADR 并通过 `cargo test -p forma-runtime -- composite_layout_cap`。
- **SPEC-V6-05-AC2**：`cargo test -p forma-runtime -- apply_bytes_rollback_safe_restores_editor_and_state_store` 退出码 `0`，断言中途失败后光标、选区、`caret_affinity` 与 `NodeStateStore` 键值精确恢复。
- **SPEC-V6-05-AC3**：`cargo test -p forma-rust-dsl -- sticky_header_offset_applied` 退出码 `0`，断言滚动后表头节点布局 Y 偏移等于 `clamp_sticky_header_y` 结果；`npm --prefix packages/forma-ts test` 退出码 `0`，断言 `DataTable`/`LogViewer` 在 `rowHeights=[24,48,36]` 下输出对应 `height` 且连续滚动复用缓存前缀和/Fenwick 结构。
- **SPEC-V6-05-AC4**：`cargo run --release -p forma-cli -- bench --check --items 100000 --frames 500 --variable-height` 退出码 `0`，JSON 断言 `backend != "headless-state-machine"`、`window_rows <= viewport_cap + overscan`；`collection-view` 在 Linux 上 `peak_resident_bytes <= 50,331,648`（`48 MiB`）且 `resident_bytes <= 20,971,520`（`20 MiB`）；`bench::peak_resident_bytes()` 单测在 Linux、macOS、Windows 上均返回 `Some(n)` 且 `n > 0`。
- **SPEC-V6-05-AC5**：`cargo test -p forma-runtime -- glyph_cache_invalidates_on_bidi_and_locale` 退出码 `0`；`cargo check -p forma-runtime --target wasm32-unknown-unknown` 退出码 `0` 且 `engine/text.rs:1657` 不再排除 `wasm32`；`bash scripts/check-web-e2e.sh` 退出码 `0`（含 `wasm32` BiDi/字体包冒烟）且 `jq -e '(.full_demo.total_gz9 | type == "number") and (.web_slim.total_gz9 | type == "number") and .full_demo.total_gz9 <= 1228800 and .web_slim.total_gz9 <= 1192755' target/wasm-size-report.json` 退出码 `0`（恢复 `>= 29,491 B (28.80 KiB)` 余量）。
- **SPEC-V6-05-AC6**：`grep -rn "set_subpixel_order" crates/forma-platform/` 命中 `>= 1` 且 `cargo test -p forma-render -- subpixel_order_wired` 退出码 `0`。
- **SPEC-V6-05-AC7**：`cargo test -p forma-platform -- web_navigation_root_query_hash web_route_unsubscribe web_resize_observer_dpr` 退出码 `0`，断言 `/?a=1#h` 保留 `?a=1`、退订后不再触发回调、且 DPR 变化驱动表面重缩放。
- **SPEC-V6-05-AC8**：`cargo test -p forma-platform --features linux-x11,linux-wayland,linux-atspi -- x11_clipboard_inbound_incr x11_xim_preedit_callbacks x11_popup_and_resize x11_randr_per_monitor_dpi wayland_subsurface_viewporter_crop wayland_output_hz_vsync wayland_text_input_delete_and_cursor atspi_socket_embed_registers` 在对应 Linux/Xvfb/Weston/DBus CI 退出码 `0`。
- **SPEC-V6-05-AC9**：`python3 -c 'import json; m=json.load(open("tests/goldens/manifest.json")); assert m["schema_version"]==2; assert m["platforms"]["android-emu"]["arch"]=="arm64-v8a"; ohos={"harmonyos-pc","harmonyos-mobile"}; assert sum(1 for v in m["entries"].values() if v.get("platform") not in ohos and v.get("status")=="PENDING-CI-REMOTE")==0'` 退出码 `0`（覆盖 5 个非 OHOS 远端平台 `windows-x64`/`linux-wayland`/`linux-x11`/`android-emu`/`ios-sim`，连同 `macos-aarch64` 与 `web-chromium` 合计 7/7 非 OHOS 平台全绿；`harmonyos-pc`/`harmonyos-mobile` 由 `SPEC-V6-03-AC5` / `W50-T6` 单独跟踪）；各非 OHOS 平台 `forma capture --check --backends cpu,gpu --platform <p>` 满足 `max_channel_diff <= 2` 与 `ssim >= 0.995`；`cargo test -p forma-cli -- load_manifest_for_check_rejects_v1_and_missing` 退出码 `0`。
- **SPEC-V6-05-AC10**：全仓门禁通过：`cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint && cargo build -p forma-kernel --no-default-features` 退出码 `0`；`forma-kernel` `< 15,000` LOC，`AGENTS.md <= 3,000` 字符。

---

## 4. 交付产物（Deliverables）

- `docs/adr/ADR-027-LAYOUT-PASS-CAP-AND-TEXT-RESETTLE.md`（对账 `composite_layout_cap()` 与 `MAX_LAYOUT_PASSES`）、`docs/adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md` 增量增补（target-gated `macOS`/`Windows` `forma-cli` → `forma-platform`，`default-features = false`）及 `docs/architecture/` 同步修订、`crates/forma-cli/src/arch_lint.rs:51-55` `CRATE_RULES` 同步更新。
- `crates/forma-runtime/src/{engine/mod.rs,engine/text.rs,text_edit.rs,ir.rs}`：无全表克隆覆盖映射、增量文本重结算失效、`NodeUndoSnapshot`/`EngineRollbackCheckpoint` 补齐、`GlyphCacheKey` `direction`/`locale`、恢复 `wasm32` BiDi `CaretAffinity`。
- `crates/forma-rust-dsl/src/widgets/`、`packages/forma-ts/src/forma.js`、`crates/forma-cli/src/bench.rs`：粘滞表头消费、TS 可变行高 + Fenwick/缓存前缀和、真实 100k 渲染基准、`collection-view` 峰值降载、macOS/Windows `peak_resident_bytes()`。
- `crates/forma-render/src/lib.rs`、`crates/forma-platform/src/{web/navigation.rs,web/web_surface.rs,linux/x11/{clipboard.rs,ffi.rs,surface.rs,input.rs},linux/wayland/{hybrid.rs,mod.rs},linux/atspi_dbus.rs}`：亚像素接线、Web 路由/DPI 修复、X11/Wayland/AT-SPI2 协议闭环。
- `tests/goldens/`（原生 CI 采集的 `38` 项基线 PNG 与修复 `android-emu.arch="arm64-v8a"` 的 `manifest.json`）及 `crates/forma-cli/src/capture.rs` 严校验。

---

## 5. 非目标与 ADR 边界（Non-Goals / ADR Boundaries）

- **ADR-018（分层与零新增未登记 crate）**：`forma-kernel` 维持 `no_std + alloc` 零依赖；严禁在 `forma-layout`/`forma-text`/`forma-render` 间建立横向依赖；`forma-cli` 在 `macOS`/`Windows` 目标新增生产依赖 `forma-platform`（`default-features = false`，仅用于承载安全 RSS helper）MUST 走 `ADR-018` target-gated 增补（比照 `ADR-018:27` `forma-ax` Windows 增补）并同步更新 `crates/forma-cli/src/arch_lint.rs:51-55` `CRATE_RULES` 方可通过 `arch-lint`；本波次零新增外部 Cargo crate（macOS `mach task_info` 与 Windows `GetProcessMemoryInfo` 复用系统库，绝不引入新第三方依赖）。
- **ADR-025（API 稳定性与平扁句柄）**：不修改公共 `Copy` `NodeId` 与响应句柄语义；所有新增/修改的公共 API 禁返回 `<'a>` 借用引用；`NodeUndoSnapshot` 属 `pub(crate)` 内部实现。
- **ADR-026（WASM 体积上限）**：不回退 Web 内置字体剥离策略；恢复 `wasm32` BiDi 必须基于 Wave 49 已收回的余量并通过 `scripts/check-web-e2e.sh` 实测校验，严禁靠调高天花板硬过。
- **非目标**：本波次不改动 `OP_GRID` IR 字节码（归 Wave 53 `SPEC-V6-06`）、不实现 `RichEditor` 多格式引擎（归 Wave 53）、不新增移动端/Web 远程 `LiveAxBridge`（归 Wave 53）、不处理 HarmonyOS `B-abort`/OHOS NDK 自托管 runner 接入（归前置/并行 OHOS 规格）。
- **严禁本地造假**：`38/51` 黄金图严禁在非原生 OS 上用软件渲染替代并写入他端条目；若某远端 runner 临时未就绪，须诚实保持单条 CI 阻断并记录原因，不得改写为虚假 `pass`。
