# 验收证据包（§8.4 / SPEC-04-R4）

> [!WARNING]
> **历史归档快照（已被诚实成熟度审计取代）**
> 本目录 8 端 Stage 6C（Wave 6 `7ce1ce9`）`manifest.json` 均为**已归档历史快照**（`"status": "historical-stage6c-snapshot"`），不代表当前生产就绪度，已被 [`docs/research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md`](../../research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md) 及后续 Wave 24–26 审计与收敛计划取代（`"superseded_by": "docs/research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md"`）。下方表格及各端历史产物、字节数、SHA-256 与备注原样保留供追溯。

统一发布签收单与诚实分级状态见 [`../RELEASE-SIGN-OFF.md`](../RELEASE-SIGN-OFF.md)。

## 8 端历史快照证据目录（Stage 6C / Wave 6 `forma-workbench` v2，commit `7ce1ce93633ce0b414bc9506edac24d9b1791890`，已归档）

所有 8 个平台运行同一份真实生产级 `forma-workbench` v2（12 stories、10 addons、W3C DTCG 2025.10 JSON、Command Palette、宿主 DLP 驱动 chrome、Desktop 3-col / Tablet 2-col / Mobile SafeArea + 4-tab 底部导航）。每个 `manifest.json` 均通过零占位符、文件字节数与 SHA-256 校验。

| 目录 | 状态 | `manifest.json` 核心产物 / 关键指标 | 目录内已校验文件 |
| :-- | :--: | :-- | :-- |
| [`macos/`](macos/manifest.json) | `GA` | `forma-workbench` `11,769,680 B` (`3e20c90fbf96`), CLI `10,427,424 B`; `1120×700` 3-col, `784,000 px` (`100%`) diff, P50/P95/P99 `0.428 / 0.555 / 0.611 ms` | `before.png`, `after.png`, `native-gui-frame.png`, `ergonomic-form-card.png`, `smoke-two-frames.png`, `workbench-walkthrough.png`, `ax-tree.json`, `interaction-log.json`, `perf-runs.json` |
| [`linux/`](linux/manifest.json) | `GA` | `forma-workbench` `12,182,104 B` (`96a5e4718db7`); `957×700` live Tablet 2-col, `VmRSS=215,880 kB` (`221,061,120 B`), headless CLI RSS `9.78 MiB`, `669,900 px` (`100%`) diff | `before.png`, `after.png`, `workbench-walkthrough.png`, `smoke-two-frames.png`, `workbench-headless.png`, `ax-tree.json`, `interaction-log.json`, `perf-runs.json` |
| [`windows/`](windows/manifest.json) | `GA` | `forma-workbench.exe` `10,808,832 B` (`f9b6bef30b47`, `--no-default-features`); `980×680` 3-col, `WorkingSet64=47,411,200 B`, `666,400 px` (`100%`) diff | `before.png`, `after.png`, `workbench-walkthrough.png`, `workbench-headless.png`, `smoke-two-frames.png`, `win32-smoke.png`, `ax-tree.json`, `interaction-log.json`, `perf-runs.json` |
| [`android/`](android/manifest.json) | `GA` | `forma-e2e.apk` `10,518,975 B` (`7b6d02e38112`), `.so` `10,492,296 B`, 4 `PT_LOAD` = `0x4000`; `1080×2400 → 540×1200`, 9 `adb` taps, `instance_id=1` 不变 | `before.png`, `catalog.png`, `knobs.png`, `after.png`, `android-e2e.png`, `ax-tree.json`, `interaction-log.txt`, `logcat.txt`, `elf-pt-load.txt` |
| [`ios/`](ios/manifest.json) | `GA` | `FormaIosDemo.app/FormaIosDemo` `17,759,536 B` (`397640ad8b65`), staticlib `42,054,544 B`; `402×874 → 1206×2622` direct `IOSurfaceRef` (`id=232`), 9 taps, `instance_id=1` 不变 | `ios-sim-before.png`, `ios-sim-catalog.png`, `ios-sim-knobs.png`, `ios-sim-after.png`, `ios-sim-live.png`, `probe-before.json`, `probe.json` |
| [`web/`](web/manifest.json) | `GA` | `forma_shell_web_demo_bg.wasm` `9,498,270 B` (`f90b26784f5e`, gzip `5,343,348 B`); `1120×700 → 2240×1400` @ DPR=2, 27/27 CDP assertions, `94` ARIA nodes, `instance_id=1` 不变 | `before.png`, `after.png`, `workbench-walkthrough.png`, `ax-tree.json`, `interaction-log.json` |
| [`harmonyos-mobile/`](harmonyos-mobile/manifest.json) | `GA` | Signed `com.formaui.workbench` HAP (local debug certs); `1280×2598 → 540×1096`, `SafeArea { top: 8, bottom: 20 }`, 9 `uinput` taps (`0.0px` err), `92.12%` diff, `instance_id=1` 不变 | `emulator-display.png`, `smoke-two-frames.png`, `workbench-walkthrough.png`, `ax-tree.json`, `interaction-log.json`, `probe-output.txt`, `unit-tests-output.txt`, `before.png`, `after.png`, `hap-install.log`, `hilog-xcomponent.log`, `workbench-output.txt`, `catalog.png`, `knobs.png` |
| [`harmonyos-pc/`](harmonyos-pc/manifest.json) | `GA` | Signed `com.formaui.workbench` HAP (local debug certs); `2090×1324 → 1040×658` 3-col, `93` AX nodes, 6 `uinput` clicks (`0.0px` err), `43.42%` diff, `instance_id=1` 不变 | `emulator-display.png`, `smoke-two-frames.png`, `workbench-walkthrough.png`, `ax-tree.json`, `interaction-log.json`, `probe-output.txt`, `unit-tests-output.txt`, `before.png`, `after.png`, `hap-install.log`, `hilog-xcomponent.log`, `workbench-output.txt`, `addons.png` |

> 说明：
> - 历史空占位目录 `linux-gnome/` 已于 Wave 5 Stage 5F 删除，Linux GNOME 现行证据位于 `linux/`。
> - `web/manifest.json` 已于 Stage 6D-1 补齐顶层 `"stories": 12` 与 `"addons": 10`（与 `web/ax-tree.json` 中 `CATALOG (12)` 及 `examples/forma-workbench/src/addons.rs` 10 个内置 addon 一致）。
> - `macOS` 与 `Web` 截图采于 Stage 6B-polish 之前；完整已知限制与后续项见 [`../RELEASE-SIGN-OFF.md#known-caveats--follow-ups-preserved-verbatim`](../RELEASE-SIGN-OFF.md)。

## 历史子目录约定（§8.4）

每端旧版占位子目录由首个对应工具产物落盘时填充；当前 `SPEC-04-R4` 自动化校验入口为 `examples/forma-workbench/tests/spec04_workbench.rs::evidence_manifest_zero_placeholders`。

| 子目录 | 内容 | 产出工具 |
| :-- | :-- | :-- |
| `build/` | 构建日志、源码树哈希、产物哈希、SBOM、签名 | `scripts/gate.sh`、`scripts/reproducible-build.sh`、`forma agents --check` |
| `probes/` | 设计语言探针 JSON、平台绑定表、EI 探针 | `forma verify --platform all --json`、`forma audit` |
| `visual/` | 像素基线对比报告（SSIM）、关键截图/录屏 | `forma capture --baseline` / `capture --check` |
| `a11y/` | a11y 树快照、读屏录屏 | `forma snapshot-a11y --out` / `--expect` |
| `e2e/` | L-b 端上 E2E 报告 | 各端取证脚本 |
| `nfr/` | 稳定性/性能/包体/安全/审计/可观测报告 | `forma bench-compare`、`forma audit`、`forma audit-verify` |
