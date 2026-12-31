# SPEC-V5-04: Linux X11 对齐 Wayland、`linux-portal` CI 与高性价比空转收割

> **状态**：Draft · **日期**：2026-12-31 · **波次**：Wave 45（`P1-3`, `P1-4`）  
> **代码基线**：`main` `91798d6` / 依赖 Wave 42（`SPEC-V5-01`）  
> **所属 Crate**：`crates/forma-platform/src/linux/{x11,wayland,portal.rs}` · `crates/forma-runtime/` · `crates/forma-render/` · `crates/forma-design/` · `crates/forma-rust-dsl/` · `packages/forma-ts/` · `crates/forma-cli/`  
> **追踪审计项**：`FG-05`, `FG-08`, `FG-09`, `FG-18`, `IC-01..05`, `IC-07..10`, `PC-02/04/07/08/09`  
> **关联文档**：[TASK-CHARTER.md](./TASK-CHARTER.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md)

---

## 1. 现状审计（Grounded at `91798d6`）

- **X11 滞后（`FG-08`）**：`x11/surface.rs:1332-1333,1365` 忽略 `viewport`/`scale_factor`、零 `register_font_bytes`（丢字形）、硬编码 screen 0、`gpu_window.rs:1050` 首错永久锁死 CPU 回退；`x11/input.rs:128-141` 仅纯 Rust `ImeBridgeState`（零 `XOpenIM`/`XCreateIC`）；无 `XInput2` 与 VSync；`linux-x11` CI 跳过 `--features gpu` 与 goldens。
- **`linux-portal` 空转（`FG-18`/`IC-09`）**：默认关闭、未入 CI，`read_appearance_settings` / `parse_setting_changed_signal` 在 Wayland/X11 中零调用。
- **高性价比空转能力（`IC-01..05, 07, 08, 10`）**：`Display::Grid` 仅单测；`FenwickHeights`/`clamp_sticky_header_y`/`reconcile_slots_with` 未接 widget 且 `ci.yml:503` 漏 `--variable-height`；`FrameEngine` 硬编码 DPR `1.0` + `LTR`；7 端 `query_system_locale()` 零调用；`MacVsyncDriver`/`Win32VsyncDriver`/`OhosVsyncDriver` 未被帧循环轮询；`attach_with_config` 除 `attach()` 外零调用（`FG-09`）；`forma_runtime::Router` 零生产调用；Web `take_inputs()` 绕过 shell/matchMedia 队列。
- **`Forma-TS` 空壳门禁（`FG-05`）**：`codegen-ir --check-widget-catalog`（`codegen_ir.rs:1716`）仅检符号名，`packages/forma-ts/src/forma.js:2965-3145` 中 `DataTable`/`DatePicker`/`LogViewer` 等 15+ 组件仍为空壳包装。

---

## 2. 规范性需求（Normative Requirements）

- **SPEC-V5-04-R1（Linux X11 对齐 Wayland）**：`x11/surface.rs` MUST 正确应用 `viewport` 与 `scale_factor`、调用 `register_font_bytes`、查询真实 RandR 默认屏及动态 DPI 变更（禁止硬编码 screen `0`）；`gpu_window.rs:1050` 须允许可控重试/恢复而非永久锁死 CPU 回退；`x11/input.rs` MUST 接入 `XOpenIM`/`XCreateIC` 与 `XInput2`（平滑滚动/多指基础），并实现 `X11VsyncDriver`；`.github/workflows/platform-matrix.yml` 的 `linux-x11` job MUST 运行 `--features gpu` 与 `capture --check --backends cpu,gpu`。
- **SPEC-V5-04-R2（`linux-portal` 默认启用与接线）**：`.github/workflows/ci.yml` 与 `platform-matrix.yml` MUST 测试并验证 `linux-portal`；Wayland 与 X11 surface MUST 在运行时调用 `read_appearance_settings` / `parse_setting_changed_signal` 以同步深浅色与高对比度令牌，闭合 `FG-18` 跨轨失配。
- **SPEC-V5-04-R3（收割全部 S/M 级空转能力）**：
  - `FrameEngine`（`crates/forma-runtime/src/engine/mod.rs:1938`）MUST 调用 `run_layout_with_text_dpr_dir` 传入真实 DPR 与解析后的 `LayoutDirection`，且启动时调用 `query_system_locale()`（`IC-03`, `IC-04`）。
  - Apple 平台 surface MUST 将 DisplayP3/HDR `GpuWindowConfig` 传入 `attach_with_config`（`IC-07`, `FG-09`）。
  - `forma_runtime::Router` MUST 接入至少一个核心示例/工作台替代临时 `RouterState`（`IC-08`）。
  - Web surface/demo MUST 使用统一多模态事件 drain（替代绕过 shell/matchMedia 队列的 `take_inputs()`，`IC-10`）。
  - `MacVsyncDriver`、`Win32VsyncDriver`、`OhosVsyncDriver` MUST 在生产帧循环轮询 `vsync_driver_mut()`（`IC-05`）。
  - `forma-rust-dsl` / `forma-ts` MUST 暴露 `Display::Grid` builder 并附示例（`IC-01`）。
  - `DataTable`/`LogViewer`/`mount.rs` MUST 接线 `FenwickHeights`、`clamp_sticky_header_y` 与 `reconcile_slots_with`，且 `ci.yml:503` `bench-gate` MUST 增加 `--variable-height`（`IC-02`）。
- **SPEC-V5-04-R4（行为级 `Forma-TS` 目录门禁）**：`packages/forma-ts/src/forma.js` 中 15+ 空壳组件（`DataTable`, `DatePicker`, `LogViewer` 等）MUST 改为真实状态/节点结构与交互契约；`codegen-ir --check-widget-catalog` MUST 增加行为/结构断言（校验真实属性映射、子节点与事件，非仅符号名）。

---

## 3. 可证伪机检验收标准（Acceptance Criteria）

- **SPEC-V5-04-AC1**：`grep -q 'register_font_bytes' crates/forma-platform/src/linux/x11/surface.rs` 且 `! grep -q 'viewport: _, scale_factor: _' crates/forma-platform/src/linux/x11/surface.rs`；`grep -q 'XOpenIM' crates/forma-platform/src/linux/x11/input.rs`。
- **SPEC-V5-04-AC2**：`platform-matrix.yml` 的 `linux-x11` job 执行 `--features gpu` 与 `capture --check --backends cpu,gpu` 且无静默跳过。
- **SPEC-V5-04-AC3**：`grep -rn 'read_appearance_settings\|parse_setting_changed_signal' crates/forma-platform/src/linux/{wayland,x11}` 命中 `>= 2`；CI 启用 `--features linux-portal` 并全绿。
- **SPEC-V5-04-AC4**：`grep -rn 'run_layout_with_text_dpr_dir\|query_system_locale\|attach_with_config\|vsync_driver_mut' crates/forma-runtime crates/forma-platform apps examples` 每项均存在生产调用命中（非仅测试）。
- **SPEC-V5-04-AC5**：`ci.yml` 中 `bench-gate` 命令包含 `--variable-height` 且在 100k 变高滚动基准下绿灯；`DataTable`/`LogViewer` 单测验证 `FenwickHeights` 与 `clamp_sticky_header_y` 生效。
- **SPEC-V5-04-AC6**：`forma-rust-dsl` 与 `forma-ts` 均包含 `Grid` layout builder 行为测试且示例渲染通过；Web demo 统一 event drain 单元测试验证 shell/matchMedia/pointer 事件零丢失。
- **SPEC-V5-04-AC7**：`cargo run -q -p forma-cli -- codegen-ir --check-widget-catalog` 执行行为断言；构造一个空壳组件夹具须被该门禁拒绝（红→绿验证）。
- **SPEC-V5-04-AC8**：统一双端退出门禁全绿（macOS + Podman Linux）。
