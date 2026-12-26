# PHASE-5 SHELL M7.8 — E4 运行级 E2E(三端)

- 依据: `docs/architecture/` 总纲 L85/L213-216(跨端同构渲染)、core-engine §5.2(原生事件进入引擎)、ADR-008(平台 FFI 受控 unsafe 破例区)、`docs/acceptance/FORMAUI-8-PLATFORM-ACCEPTANCE-PLAN.md` :57(K5 关闭标准)/:199(E4)。
- 前置: E3(三壳层 crate 可构建)已关账;本里程碑把 macOS/Win32/Android 三端从**类型级**升到**运行级**。
- K5 关闭标准(逐端): 至少一条运行级 E2E = **真实窗口 + 真实 OS 输入 + 截图取证**。三样齐备才算该端通过;缺任一样必须如实记录为未通过项,不得用类型级检查冒充。

## 1. 交付物

| 交付物 | 路径 | 状态 |
|---|---|---|
| E2E 日志模式(FORMA_E2E_LOG=1) | crates/forma-shell-native-macos/examples/window.rs、crates/forma-shell-native-win32/examples/window.rs | 已落地(含 e2e_input 行 + 基线帧/终态帧) |
| macOS 运行级执行 | 本机 cargo run --example window + osascript 注入 | PASS(窗口+真实键盘+桌面截图三样齐备) |
| Win32 运行级执行 | Parallels Windows 11 VM(x64)+ Downloads/forma-vm/{build,run,launch-run} 脚本 | PASS(VM 桌面窗口+SendKeys 真实按键+桌面截图) |
| Android 运行级执行 | crates/forma-shell-native-android/src/host.rs(NativeActivity 宿主)+ scripts/android/AndroidManifest.xml + scripts/check-android-run.sh | PASS(AVD 真实窗口+input 真实事件+screencap) |
| 详设文档 | 本文档 | 已落地 |

## 2. E2E 模式设计

`FORMA_E2E_LOG=1` 时(默认关闭,不影响既有行为):
1. **不注入合成事件**——焦点/键盘只由真实 OS 事件驱动,合成 Tab 注入路径被禁用;
2. 每批经 input_event 进入引擎的真实输入打一行 `e2e_input n=N {inputs:?}`,作为「真实输入到达引擎」的日志证据;
3. 首帧照常落盘(`target/native-window-frame.png` / Win32 `target/win32-window-frame.png`)作为基线;
4. 退出时落盘终态帧(macOS `native-window-e2e-final.png` / Win32 `win32-window-e2e-final.png`),与基帧对比证明输入改变了画面状态。
Android 宿主的证据行经 `__android_log_write`(tag `FORMA_E2E`)写 logcat,由脚本抓取为 e2e.log。

## 3. 三端执行方案

### 3.1 Win32(x64,Parallels VM)

- 构建: VM 内 `vcvars/独立 rustc` + `cargo build --target x86_64-pc-windows-msvc -p forma-shell-native-win32 --example window`(宿主 aarch64 需要 MSVC ARM64 原生工具链编译 proc-macro 宿主件;x64 产物为被测目标)。
- 运行: `schtasks /IT` 在用户 rs 桌面会话内以 PowerShell `Start-Process` 启动 window.exe,`AppActivate(pid)` 聚焦 + `SendKeys('{TAB}')` 经 SendInput 注入**真实按键**;stdout 重定向取证 `e2e_input` 行。
- 截图: 运行窗口期间对 VM 桌面截图(PowerShell System.Drawing CopyFromScreen),连同窗口自绘基线帧/终态帧一起拷回宿主存证。

### 3.2 Android(NativeActivity + glue,宿主 mac + AVD)

- 形态: **纯 Rust cdylib 宿主**(src/host.rs),不引入任何 Java 源码——`AndroidManifest.xml` 声明 `android.app.NativeActivity` + `meta-data android.app.lib_name` 指向本 crate(`hasCode=false`),NDK `android_native_app_glue` 由 build.rs 编入;打包只用 aapt2 link + aapt add + zipalign + apksigner(build-tools 35.0.0,java 用 DevEco jbr)。
- 线程模型: glue 在主线程 `ALooper_prepare` 后调 `android_main`;宿主自管 `ALooper_pollAll` 循环,`LOOPER_ID_MAIN`(命令源)与 `LOOPER_ID_INPUT`(输入源)**两个 ident 都必须手动调 `source->process`**——只分发 MAIN 会让输入事件被 poll 走却无人处理(E4 实测无 e2e_input 的第二个根因)。
- 输入回调: 宿主设 `onInputEvent`,把 KEY/MOTION 翻译为 NativeEvent 入静态队列,主循环 drain 后经 `input_event` 进引擎;不走 surface 的 `attach_input_queue`,避免与 glue 的 `process_input` 双消费。
- 生命周期: `APP_CMD_INIT_WINDOW` 存窗口 → 引擎启动;30s 预算或 `DESTROY` 后 `ANativeActivity_finish` 自退。

**两个入口/像素契约(E4 实机定位,必须保持)**:
1. **glue 入口导出**: rustc 对 cdylib 施加 version script(只导出 Rust `#[no_mangle]` 符号),C 侧定义的 `ANativeActivity_onCreate` 会被降为 local——`-u`/`--export-dynamic-symbol` 都无法对抗 version script(E4 实测 UnsatisfiedLinkError 根因)。解法: build.rs 以 `-DANativeActivity_onCreate=forma_glue_activity_on_create` 重命名 glue 定义,host.rs 的 Rust 包装 `#[unsafe(no_mangle)] ANativeActivity_onCreate` 转发并导出;归档成员由包装的引用自然拉取,无需 `-u`。
2. **像素通道序**: `WINDOW_FORMAT_RGBA_8888` 内存序为 R,G,B,A(低地址在前),present 直接写 RGBA。蓝按钮 [59,130,246] 若做 R/B 互换在实机渲染为橙色(E4 实测,已修复并以截图哈希前后对照证明)。

- 真实输入: `adb shell input keyevent 61`(TAB)/ `input tap`;截图: `adb exec-out screencap -p`。

### 3.3 macOS(本机)

- `FORMA_E2E_LOG=1 cargo run -p forma-shell-native-macos --example window`;真实输入经 `osascript System Events key code 48`(Tab)注入辅助功能授权链路;桌面截图 `screencapture -x`。TCC 两项授权(辅助功能/屏幕录制)已在本机在位,注入与截屏均成功。

## 4. 验证级别与已知限制(如实)

| 端 | 窗口 | 真实输入 | 截图 | 结论 |
|---|---|---|---|---|
| Win32 | VM 桌面真实窗口 | SendKeys 真实按键(会话内) | 桌面截图+自绘帧 | PASS(APP_EXIT=0,e2e_input KeyDown/KeyUp Tab source=Human) |
| Android | AVD 真实窗口(NativeActivity+glue) | adb input 真实事件 | screencap | PASS(e2e_input ×3:KeyDown Tab + PointerDown/Up source=Human;before/after.png) |
| macOS | 本机真实窗口(NSApplication) | osascript System Events 真实按键(TCC 已授权) | screencapture -x + 自绘帧 | PASS(e2e_input KeyDown/KeyUp Tab source=Human) |

- Win32 已知限制: 仅 x64 目标(ARM64 目标与 DPI 感知未做,沿用 M7.5 记录);VM 为模拟运行(x64 代码经 ARM64 Windows 模拟执行)。
- Android 已知限制: AVD 模拟器而非真机;窗口缓冲在合成器上的缩放/裁剪策略未对齐(标题文字在整机截图中不可辨,按钮/背景渲染正确)——属呈现保真项,不阻塞 K5 三样证据;留 E5/E8 排期。
- macOS 已知限制: 注入依赖本机 TCC 授权状态;授权撤销后该腿会退化为窗口+截图两样(届时须如实降级呈报)。

## 5. 门禁与 CI

- CI(无 VM 资源)只保持类型级: `cargo check --target x86_64-pc-windows-msvc`(win32)/`cargo check --target aarch64-linux-android`(android,需 ANDROID_NDK_HOME)与既有门禁;运行级证据由本机/VM 执行产生并归档,不进 CI 必过路径。
- `scripts/check-android-run.sh` 五步(构建 cdylib→打包 APK→等设备→安装+真实输入→证据汇总)已可执行并 PASS;`scripts/check-win32-run.ps1` 保持 VM 一键口径。

## 6. 决策记录

- proc-macro 宿主件需要与 rustc host 一致的 MSVC ARM64 原生工具链(HostARM64\ARM64 linker + Lib\ARM64);缺它时任何带 proc-macro 依赖的宿主编译都无法链接——这是运行级前置条件,不是 FormaUI 代码问题。
- 不引入 gradle/AGP 构建链,也不用 javac Activity 壳: NativeActivity + `android_native_app_glue` 让宿主保持纯 Rust,打包仅需 build-tools 四件套。
- rustc cdylib version script 只导出 Rust `#[no_mangle]` 符号是平台入口契约的一部分: 任何需要从 C/运行时侧解析的入口都必须以 Rust 包装导出(见 §3.2 契约 1)。
- 运行级证据一律落盘(sha256 归档),文档只引用,不在文档内嵌图。

<!-- 验证级别: 运行级(本里程碑)。三端均已集齐三样证据并 PASS;新增平台腿必须重复同标准。 -->
