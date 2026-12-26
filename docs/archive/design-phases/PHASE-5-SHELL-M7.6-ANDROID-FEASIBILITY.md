# PHASE 5 · SHELL M7.6 · Android 后端可行性结论

> 依据：总纲 L85（L1 壳层桥接）、L213-216（平台栈布局）、core-engine §5.2（OsShellBridge）、ADR-008（原生后端与 unsafe 边界）。
> 状态：**可行性已定，实现暂缓**——缺 NDK 环境；类型级就绪已由 cross-check 门禁守住。

## 1. 已具备的条件

| 项 | 现状 | 证据 |
| --- | --- | --- |
| 目标平台 std | `aarch64-linux-android` 已安装 | `rustup target list --installed` |
| 纯 Rust 层类型检查 | 14 crate-slots × android 目标通过 | `scripts/cross-check.sh` |
| 平台契约 | `Surface` / `PresentTarget` / `ShellEvent` / `NativeEvent` 已固定（M7.2 起） | `forma-shell-native` |
| unsafe 边界范式 | `ffi.rs` 集中 + crate 级 `#![allow(unsafe_code)]`（ADR-008） | macOS/Win32 后端 |

## 2. 缺失的条件（本机实测）

```
ANDROID_NDK_HOME=（空）    ANDROID_HOME=（空）
~/Library/Android/sdk/ndk  不存在
Android Studio / cargo-ndk / sdkmanager / ndk-build  均未安装
```

结论：**无法进行 Android 目标的链接与运行验证**，也无法构建 `rquickjs-sys` 这类含 C 依赖的 crate（需要 NDK clang）。这不是代码缺口，是环境缺口。

## 3. 实现方案（NDK 可用后按此落地）

新增 `crates/forma-shell-native-android`（与 macOS/Win32 同级，`cfg(target_os = "android")` + 非 Android 空壳）：

1. **窗口句柄**：`NativeActivity` 经 JNI 传入 `ANativeWindow`；不引入 `jni`/`ndk` crate，直接声明所需 `extern "C"` 符号（`ALooper_*`、`AInputQueue_*`、`ANativeWindow_*`），链接 `libandroid`/`liblog`，与 `macos/ffi.rs` 同范式。
2. **事件泵**：`ALooper_prepare` + `ALooper_pollOnce`；`AInputQueue_attachLooper` 后把 `AInputEvent` 翻译为 `NativeEvent`（动作为 `AINPUT_EVENT_TYPE_*`，坐标取指针轴）。
3. **呈现**：`ANativeWindow_setBuffersGeometry(w, h, WINDOW_FORMAT_RGBA_8888)`；每帧 `ANativeWindow_lock` 得到 buffer stride/pixels，逐行拷贝 CPU 帧，`ANativeWindow_unlockAndPost`。脏矩形按行区间贴图（与 `submit_frame_damaged` 对齐）。
4. **入口**：不写 `android_main`/native-glue C 源码；以 JNI `Java_*_onSurfaceCreated` 之类宿主导出进入 Rust（具体入口待 NDK 实测确定）。
5. **测试**：与 macOS 相同——宿主构建下 `cargo check`；运行级验证需真机或模拟器（本机不具备）。

## 4. 门禁设计（已落地）

- `scripts/check-android.sh`：
  - 无 NDK → `SKIP`（退出 0），提示 cross-check 覆盖；
  - 有 NDK → 用 `${TARGET}${API}-clang` 作为 CC/AR/linker，检查 `forma-runtime-ts`（C 依赖）。
- `.github/workflows/ci.yml` 增加 `android-ndk-smoke` 作业：`android-ndk/setup-ndk@v1`（r27c）+ 目标 std + `scripts/check-android.sh`；无远端仓库时不产生运行证据。

## 5. 风险与遗留

- **JNI 入口不稳定**：NativeActivity 的 surface 生命周期与 Rust 事件泵的挂接点需真机试错，接口可能微调。
- **rquickjs**：NDK clang 可编，但 wasm 之外的第二条 C 链路会拉长 CI 时长（NDK 镜像约 1GB）。
- **运行验证门槛**：模拟器需要系统镜像与加速；CI 上只能做类型/构建级检查。
- **呈现语义**：Android 的 buffer stride 与 RGB_8888 预乘约定需与 `vello_cpu` 输出对齐，否则颜色偏移。

## 6. 决策

1. **暂缓实现** Android 后端；保留类型级门禁（cross-check）+ 新增 NDK 探测脚本与 CI 作业。
2. 环境阻塞写在本文件与日志/白板，**不当成待办转嫁给用户**；一旦有 NDK/真机，按 §3 落地并在白板更新能力矩阵。
3. 能力矩阵维持：macOS/Web 运行验证；Win32/Android 类型检查级。
