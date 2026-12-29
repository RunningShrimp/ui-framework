# Wave 26 实施计划：移动端与 HarmonyOS 原生壳层收敛（iOS / Android / HarmonyOS NEXT）

> **基线**: `b230684`（自 `feat/wave25-desktop-web-embedded-capabilities` 切出分支 `feat/wave26-mobile-and-harmonyos-native-shells`）
> **前置波次**: [Wave 25 计划](2026-12-29-wave-25-desktop-web-embedded-capabilities.md)
> **关联规范**: [SPEC-V3-03](../../sdd/v3/SPEC-V3-03-HARMONYOS-NEXT-NATIVE-AND-MULTILANG-API.md) · [ADR-004](../../adr/ADR-004-mobile-and-harmonyos-all-scenario-architecture.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md)

---

## 硬约束（Hard Invariants）

- **架构与精简**：遵循 `AGENTS.md` 四步工作流与 L0–L4 DAG（`ADR-017`、`ADR-018`，核心 `crates/` 严格保持 `11` 个）；`bindings/`、`examples/` 置于 `crates/` 外。
- **契约冻结**：保护 `ADR-025` v1.0 契约冻结（`tests/parity/tests/v1_contract_freeze.rs`）。
- **内存与 Panic 安全**：全仓 `unsafe_code = deny`（仅 `ADR-008`/`011`/`018` FFI 单点受控破例）；库代码零 `unwrap`/`expect`；错误统一 `forma_kernel::FormaError`。
- **扁平公共 API**：`pub fn` 零裸指针（`*const`/`*mut`）、零返回借用生命周期（`<'a>`）。
- **依赖红线**：根 `Cargo.lock` 中 `uniffi == 0`；`AGENTS.md <= 3000` 字符；禁在受跟踪文件写入个人绝对路径。
- **凭据红线（`SPEC-V3-03-R4`）**：严禁向仓库提交任何签名私钥、证书、描述文件或口令（`.p12`/`.cer`/`.p7b`/`.keystore`/`.jks`/API Token/明文密码）；仅允许通过环境变量注入；签名脚本缺环境变量必须非 `0` 退出。
- **独立子工作区卫生**：构建/检查 `bindings/forma-ohos-napi`、`examples/forma-embedded-mcu`、`examples/forma-embedded-rpi` 后必须立即删除生成的临时 `Cargo.lock`。

---

## 阶段结构

```mermaid
flowchart LR
    W26A["26A: 分支/计划/清单准备/GPU与证据探测"]
    W26B1["26B1: forma-ohos-napi + CpuBackend 渲染"]
    W26B2["26B2: HarmonyOS 原生壳层 / 2in1 / HAP"]
    W26B3["26B3: Android 瘦身 APK + 原生壳层"]
    W26B4["26B4: iOS 原生壳层 + Metal 路径"]
    W26B5["26B5: SurfaceCore/gpu_window + 证据审计"]
    W26C["26C: 独立复审 + 双平台门禁 + 模拟器实跑与收尾"]

    W26A --> W26B1 & W26B2 & W26B3 & W26B4 & W26B5
    W26B1 & W26B2 & W26B3 & W26B4 & W26B5 --> W26C
```

---

## Wave 26A：清单准备、GPU 探测与证据审计（本提交）

### 1. 分支与清单改动
- 自 `b230684` 创建并切至分支 `feat/wave26-mobile-and-harmonyos-native-shells`。
- `bindings/forma-ohos-napi/Cargo.toml`：新增 `forma-render = { path = "../../crates/forma-render" }`，供 `OhosNapiHost::render_session_rgba` 复用 `CpuBackend`。
  - 验证：`cargo check --manifest-path bindings/forma-ohos-napi/Cargo.toml --offline` → **exit `0`**（`1.66s`，`Locking 147 packages`）；检查完成后已删除临时 `bindings/forma-ohos-napi/Cargo.lock`。
- `examples/android-e2e/Cargo.toml`：解耦默认大字体与 CJK 词典以收敛 Android APK（目标 `< 7 MB`），保留拉丁 UI 离线渲染：
  - `forma-platform = { path = "../../crates/forma-platform", default-features = false, features = ["cpu"] }`
  - `forma-runtime = { path = "../../crates/forma-runtime", default-features = false }`
  - `forma-workbench = { path = "../forma-workbench", default-features = false, features = ["embedded-latin-font"] }`
  - 新增可选特性：`default = []`，`cjk-fonts`（透传 `cjk-segmentation` 与 `embedded-cjk-font` 至 `forma-platform`/`forma-runtime`/`forma-workbench`；上述 6 个特性名均已核验存在于对应 `Cargo.toml`）。
  - 验证（NDK r27 `27.2.12479018`，API 24，`ANDROID_NDK_HOME` + `CC_aarch64_linux_android`/`AR_aarch64_linux_android`/`CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER`）：`cargo check -p forma-android-e2e --target aarch64-linux-android` → **exit `0`**（`9.83s`，`0 warnings`）。

#### `forma-android-e2e` 特性树核验（`cargo tree -p forma-android-e2e --target aarch64-linux-android -f "{p} {f}"`）
```text
├── forma-platform v0.1.0 (crates/forma-platform) cpu,embedded-latin-font
│   └── forma-runtime v0.1.0 (crates/forma-runtime) embedded-latin-font
│       └── forma-text v0.1.0 (crates/forma-text) embedded-latin-font
│           ├── parley v0.14.0 default,std,system
│           │   ├── parley_engine v0.14.0 std
│           │   │   ├── parley_data v0.14.0 std
│           │   │   └── parley_emoji v0.14.0 std
├── forma-runtime v0.1.0 (crates/forma-runtime) embedded-latin-font (*)
└── forma-workbench v0.1.0 (examples/forma-workbench) embedded-latin-font
    │   ├── forma-runtime v0.1.0 (crates/forma-runtime) embedded-latin-font (*)
    ├── forma-platform v0.1.0 (crates/forma-platform) cpu,embedded-latin-font (*)
    ├── forma-runtime v0.1.0 (crates/forma-runtime) embedded-latin-font (*)
    │   └── forma-runtime v0.1.0 (crates/forma-runtime) embedded-latin-font (*)
    ├── forma-text v0.1.0 (crates/forma-text) embedded-latin-font (*)
```
结论：`cjk-segmentation`、`embedded-cjk-font`、`parley/complex-scripts` 均已关闭；`embedded-latin-font` 保持开启。

### 2. 目标端 GPU 构建探测结果（实测）

| 目标平台 | 命令 | 退出码 | 耗时 | 警告 / 错误 |
| --- | --- | --- | --- | --- |
| iOS Simulator | `cargo check -p forma-render --target aarch64-apple-ios-sim --features gpu` | **`0`** | `18.25s` | `0 warnings, 0 errors` |
| iOS Simulator | `cargo check -p forma-platform --target aarch64-apple-ios-sim --features gpu` | **`0`** | `31.99s` | `1 warning`: `dead_code` — `methods first_id, close_window, and resize_all are never used`（`crates/forma-platform/src/common/surface_core.rs:126:23`）；`0 errors` |
| Android ARM64 | `cargo check -p forma-render --target aarch64-linux-android --features gpu`（NDK `27.2.12479018`, API 24） | **`0`** | `27.95s` | `0 warnings, 0 errors` |
| Android ARM64 | `cargo check -p forma-platform --target aarch64-linux-android --features gpu`（NDK `27.2.12479018`, API 24） | **`0`** | `20.72s` | `0 warnings, 0 errors` |

说明：四个目标端 `--features gpu` 检查均已通过（iOS Metal / `objc2-metal` / `raw-window-metal` 与 Android `ash` / `khronos-egl` / `wgpu` 均可解析编译）；`26B5` 负责清理 `surface_core.rs` 在 iOS 目标上的 `dead_code` 警告。

### 3. 证据清单 `grep` 审计结果
- 执行 `grep -rnE 'evidence/|"status": "GA"|status.*GA' crates/ tests/ scripts/` → **`NONE`**（当前无任何代码、测试或脚本断言 `docs/acceptance/evidence/*/manifest.json` 中必须为 `"status": "GA"`）。
- 现场核对：`docs/acceptance/evidence/{android,ios,harmonyos-mobile,harmonyos-pc}/manifest.json` 第 3 行当前均为 `"status": "GA"`，供 `26B5` 在更新证据口径时确保诚实区分模拟器/虚拟机与真机/商业 AGC 签收（`pending-physical-device` / `pending-commercial-agc`）。

### 4. Wave 26A 门禁检查结果
- `cargo check --workspace` → **exit `0`**（`2.87s`）
- `cargo run -q -p forma-cli -- arch-lint` → **exit `0`**（`arch-lint: clean (11 crates checked, 0 violations)`）
- `grep -c 'name = "uniffi"' Cargo.lock || true` → **`0`**
- 独立子工作区无残留 `Cargo.lock`：`bindings/forma-ohos-napi`、`examples/forma-embedded-mcu`、`examples/forma-embedded-rpi` 均干净。

---

## Wave 26B：严格互斥文件所有权矩阵

| Worker | 独占文件所有权（严禁跨界） | 核心交付范围 | 关键验收指标 |
| --- | --- | --- | --- |
| **26B1** | `bindings/forma-ohos-napi/**` | 基于新增 `forma-render` 依赖补齐 `OhosNapiHost::render_session_rgba`（`CpuBackend`）、`FUIC` v2 / `FUEV` v2 / `FHMC` / `AvoidArea` 薄壳门面与宿主离线单测 | `cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml --offline` 全绿；删除临时 `Cargo.lock`；零 `unsafe`、零 `unwrap`/`expect`、`uniffi == 0` |
| **26B2** | `crates/forma-platform/src/harmonyos/**`、`scripts/test-ohos-hap.sh`、`scripts/ohos-package-release.sh`、（若新建 ArkTS `XComponent`/`hvigor` 壳层：`apps/harmonyos/**` 或 `examples/forma-ohos-shell/**`） | `HarmonySurfaceHolder` / `AvoidArea` / PC `2in1` 5 步沉浸式标题栏 / IME / A11y / `FHMC` 接续闭环与 ArkTS `XComponent` + `hvigor` 对接；签名脚本严格零硬编码凭据与缺省环境变量非 0 退出 | `cargo test -p forma-platform harmonyos` 全绿；`aarch64-unknown-linux-ohos` 目标检查通过；`git grep` 零私钥/证书/口令 |
| **26B3** | `crates/forma-platform/src/android/**`、`examples/android-e2e/**`、`scripts/android/**`、`scripts/check-android-run.sh` | Android 瘦身 APK（`< 7 MB`，默认 `embedded-latin-font`、可选 `cjk-fonts`）、16 KiB ELF 对齐（`-Wl,-z,max-page-size=16384`）、`NativeActivity`/`SurfaceView` 原生壳层与输入/生命周期/损害区闭环；保留 `rquickjs` 按需验证路径 | `cargo check -p forma-android-e2e --target aarch64-linux-android` 零警告；`forma-platform` Android 单测通过；若运行 AVD 产出的 APK 体积 `< 7 MB` |
| **26B4** | `crates/forma-platform/src/ios/**`、`examples/ios-e2e/**`（新建时）、`scripts/ios/**`（新建时） | iOS `UIWindowScene` / `CALayer` / `CAMetalLayer` 原生壳层、SwiftPM/`XCFramework` 打包脚本与 Metal `SceneDirect` 接入，覆盖触摸/键盘/SafeArea/VoiceOver | `aarch64-apple-ios-sim` 构建零错误（含 `--features gpu`）；iOS 平台单测全绿 |
| **26B5** | `crates/forma-platform/src/common/surface_core.rs`、`crates/forma-render/src/gpu_window.rs`、`docs/acceptance/evidence/{android,ios,harmonyos-mobile,harmonyos-pc}/**` | 消除 `surface_core.rs` 在 `aarch64-apple-ios-sim` 的 `dead_code` 警告；按需完善 `gpu_window.rs` 移动端 `SurfaceSource` 适配边界；审计并更新 4 份 `manifest.json` 状态口径以如实标注真机与商业 AGC 边界 | `cargo check -p forma-platform --target aarch64-apple-ios-sim --features gpu` 零警告；`cargo test -p forma-render --features gpu` 全绿；证据文档零虚假真机签收 |

> 约束：`26B1–26B5` 严禁修改 `AGENTS.md`、根 `Cargo.toml`/`Cargo.lock`（除非经主控显式授权并走 `DEPENDENCY-REGISTRY.md`）与 `tests/parity/tests/v1_contract_freeze.rs`。

---

## Wave 26C：收尾门禁与模拟器卫生规范

### 验收门禁
1. **格式与静态检查**：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets --all-features -- -D warnings`
2. **测试与冻结契约**：`cargo test --workspace`（含 `tests/parity/tests/v1_contract_freeze.rs`）、`cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml --offline`（完成后删临时 `Cargo.lock`）
3. **架构与安全门**：
   - `cargo run -q -p forma-cli -- arch-lint`（11 核心 crate，0 违规）
   - `cargo run -q -p forma-cli -- codegen-ir --check`
   - `test $(wc -m < AGENTS.md) -le 3000`
   - `grep -c 'name = "uniffi"' Cargo.lock` == `0`
   - 凭据扫描：`git grep -E "(BEGIN.*PRIVATE KEY|\.p12|\.cer|\.p7b|\.keystore|\.jks)"` 零命中
4. **跨端与 GPU 双跑**：
   - `cargo check -p forma-render --target aarch64-apple-ios-sim --features gpu`
   - `cargo check -p forma-platform --target aarch64-apple-ios-sim --features gpu`
   - `cargo check -p forma-render --target aarch64-linux-android --features gpu`
   - `cargo check -p forma-platform --target aarch64-linux-android --features gpu`
   - `cargo check -p forma-android-e2e --target aarch64-linux-android`
   - Podman Linux（`docker.io/library/rust:1.99-trixie`）`cargo check --offline -j 1 --workspace` / `cargo test --workspace`

### 模拟器与工作区卫生规范（Emulator Hygiene）
- 每次 Android AVD、iOS Simulator 或 HarmonyOS 模拟器实跑结束后必须优雅关停对应实例（`adb emu kill` / `xcrun simctl shutdown` / 停止模拟器进程），不得遗留常驻后台模拟器或抓包进程。
- 临时构建产物（未签名/调试 APK、HAP、`.xcframework`、截图草稿、日志转储）不得散落提交至仓库根目录或 `examples/`、`bindings/` 下；仅经审查的必要证据写入 `docs/acceptance/evidence/` 且须标注环境来源（模拟器/真机）。
- 任何 `cargo` 离线检查在独立子工作区（`bindings/forma-ohos-napi`、`examples/forma-embedded-mcu`、`examples/forma-embedded-rpi`）生成的临时 `Cargo.lock` 必须在收尾前删除。
- 模拟器结果不得替代物理真机 GPU/性能签收或商业 AGC 签名签收（保持诚实状态标记）。
