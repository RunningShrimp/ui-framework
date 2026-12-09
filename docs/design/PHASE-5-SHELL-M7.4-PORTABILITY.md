# PHASE-5 · 壳层 M7.4:跨平台可移植性门禁

> 规范锚点:总纲 §L213-216(平台壳层)、core-engine §5.2(OsShellBridge)、ADR-008(平台后端与 unsafe 边界)、
> M7.3(`docs/design/PHASE-6-CI-CROSSPLATFORM.md`)。

## 1 目的

本机只有 macOS 与 Linux 容器,没有 Win32/Android 硬件;但「跨平台」至少要能守住
**纯 Rust 层在目标平台类型检查通过**这条底线,并把真正的平台后端按 ADR-008 分层逐步补齐。

## 2 平台后端能力矩阵

| 平台 | 事件泵 | 帧呈现 | 输入(指针/滚轮/键盘/组合) | 状态 |
| --- | --- | --- | --- | --- |
| macOS(Cocoa) | NSApplication | NSImageView 整图 | 全量(含 IME) | M7.2c 完成 |
| Web(wasm32) | rAF + 隐藏页兜底 | Canvas2D 整图/脏区 | 全量(含 IME) | M5/M5b/M5c 完成 |
| Win32 | — | — | — | 交叉类型检查通过,后端待做 |
| Android | — | — | — | 交叉类型检查通过,后端待做 |

安全层 `forma-shell-native`(NativeEventLoop / FrameScheduler / FakeEventLoop)与
`PresentTarget`/`Surface` 契约平台无关,Win32/Android 后端只需实现`Surface` + `PresentTarget`
并复用事件翻译与调度,不允许在安全层引入平台依赖。

## 3 门禁

`scripts/cross-check.sh`:对 11 个纯 Rust crate 跑
`cargo check --target x86_64-pc-windows-gnu` 与 `--target aarch64-linux-android`;
CI 见 `.github/workflows/ci.yml` 的 `portable-cross-check` 任务。

**明确排除**:

- `forma-runtime-ts`:rquickjs-sys 需目标平台 C 工具链(mingw / NDK),由原生 CI 矩阵
  (ubuntu/macos/windows)覆盖;
- `forma-shell-web-demo`:仅 wasm32;
- `forma-shell-native-macos`:非 macOS 目标编译为空壳(`cfg(target_os)` 门控)。

## 4 结果

- 11 crate × 2 目标全部通过类型检查(macOS 宿主 + podman Linux 容器均验证);
- 目标 std 安装:`rustup target add x86_64-pc-windows-gnu aarch64-linux-android`;
- 该门禁不证明运行时正确性——Win32/Android 后端的验收标准仍是真机/模拟器跑通
  P0→P7 与像素断言(见 M7.3 人工验证清单)。
