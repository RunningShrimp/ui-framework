# PHASE 5 · SHELL M7.6 · Android 最小适配层（类型级）

> 依据：总纲 L85（L1 壳层桥接）、L213-216（平台栈布局）、core-engine §5.2（OsShellBridge）、
> ADR-008（原生后端与 unsafe 边界）、PHASE-5-SHELL-M7.6-ANDROID-FEASIBILITY（环境结论）。
> 状态：**骨架已落地，类型级通过；运行级未验证**（本机无 NDK/真机，见 §5）。

## 1. 交付物

| 路径 | 说明 |
| --- | --- |
| `crates/forma-shell-native-android/` | 与 macOS/Win32 同级的平台后端 crate；`target_os = "android"` 编译真实实现，其他目标编译空壳 |
| `src/ffi.rs` | NDK 符号的 `unsafe` 声明（`ANativeWindow_*` / `ALooper_*` / `AInputQueue_*` / `AInputEvent_*`） |
| `src/surface.rs` | `Surface` + `PresentTarget` 实现：事件泵、窗口生命周期、RGBA→BGRA 逐行贴图 |
| `src/lib.rs` | cfg 门控 + 非 Android 空壳（所有调用返回 `InvalidOperation`） |
| `scripts/cross-check.sh` | `android` 目标追加本 crate（类型级门禁） |

## 2. 结构映射

| 契约 | Android 实现 |
| --- | --- |
| `Surface::open` | 取宿主 `attach_window` 传入的 `ANativeWindow`；`ANativeWindow_setBuffersGeometry(RGBA_8888)` |
| `Surface::poll` | 返回累积的 `ShellEvent`（`Opened/Resized/FocusChanged/RedrawRequested`） |
| 事件泵 | `ALooper_prepare` + `ALooper_pollOnce(0)`；`AInputQueue_attachLooper` 后从 `out_data` 取 `AInputEvent` |
| 输入翻译 | motion：`DOWN/MOVE/UP` → `NativeEvent::Pointer{Pressed,Moved,Released}`；key：`KEYCODE → NativeKey`(Tab/Enter/Space/Escape/方向键) |
| `PresentTarget::present` | `ANativeWindow_lock` → 逐行 RGBA→BGRA 拷贝（尊重 `stride`）→ `unlockAndPost` |
| 局部重绘 | `present_damaged` → `rows_for_damage` 归并行区间 → `blit(y0..y1)`；`PresentPlanner` 的 Partial 决策可直接映射 |
| 焦点/尺寸变化 | `set_focus` / `resize`（宿主 `surfaceChanged`/`focusChanged` 时调用） |

## 3. 为什么不用 `jni`/`ndk` crate

可行性文档 §3 的约束：NDK 环境不可用，任何引入的 crate 都只能在真机上验证。
本层只用 `extern "C"` 声明所需符号（NDK 链接期提供），crate 无外部依赖，
`cargo check --target aarch64-linux-android` 即可在无 NDK 的机器上守住类型契约。
JNI 入口（`android_main`/native-glue）留在宿主编排层，不在本 crate 内。

## 4. unsafe 边界（ADR-008）

- 全部 `unsafe` 集中在 `src/ffi.rs`（extern 声明）与 `src/surface.rs` 的 NDK 调用点；
- crate 级 `#![allow(unsafe_code)]`，与 native-macos / native-win32 同级；
- 每个 `unsafe` 块附 `SAFETY:` 注释说明指针来源；
- 空壳分支完全安全，workspace 其余部分仍 `unsafe_code = deny`。

## 5. 验证级别（不伪造）

| 项 | 结果 |
| --- | --- |
| 宿主构建 + 纯逻辑测试 | `cargo test -p forma-shell-native-android`：**10** 测试——2 空壳（attach/open 报 `InvalidOperation`）+ 3 `keymap`（导航/激活/未知键回退）+ 5 `damage`（空集/单矩形外扩/多矩形并集/裁剪/零尺寸） |
| Android 目标类型检查 | `cargo check -p forma-shell-native-android --target aarch64-linux-android` 通过 |
| cross-check 门禁 | `scripts/cross-check.sh` android 目标纳入本 crate |
| 运行级 | **未验证**：本机无 NDK、无真机/模拟器；需要 `ANDROID_NDK_HOME` + API 21+ clang |

## 6. 运行级落地清单（有 NDK 后）

1. `rustup target add aarch64-linux-android`；设置 `ANDROID_NDK_HOME`。
2. 宿主工程（NativeActivity）在 `onNativeWindowCreated` 调 `attach_window`，
   `onInputQueueCreated` 调 `attach_input_queue`，`onSurfaceChanged` 调 `resize`。
3. 帧循环：`pump_os()` → `take_native_events()` → `tick_with_inputs` → `present`；
   局部重绘用 `blit(y0..y1)` 区间。
4. 判据：窗口出帧、点击计数 +1、Tab 焦点环、旋转后视口重排。
5. NDK 可用后把本节判据并入 PHASE-5-SHELL-M7.5-WIN32-RUN-CHECKLIST 同级清单。

## 7. 已知限制

- 事件缓冲是 crate 内队列，非线程本地；`AInputQueue` 回调线程需与 `pump_os` 同线程（宿主保证）。
- 未处理多指/触摸轴之外的轴、IME 组合输入（需要 `AInputQueue` 的 key 事件 + `android.text` 层）。
- 逐行贴图假设 `ANativeWindow` 为 `RGBA_8888`；其他格式需增加转换分支。
- 空壳在非 Android 目标返回错误而不是 panic，便于上层按能力矩阵降级。
## 6. 运行级验证(未执行,占位)

运行级判据见 [PHASE-5-SHELL-M7.6-ANDROID-RUN-CHECKLIST.md](PHASE-5-SHELL-M7.6-ANDROID-RUN-CHECKLIST.md)(A1–A5 与取证格式);
自动探测:`bash scripts/check-android-run.sh`(无 NDK/设备/APK 时输出 BLOCKED,不伪造 PASS)。
当前状态:仅类型级证据(§5),运行级为 **未执行**。
