# PHASE 5 · SHELL M7.7 · E3 三端壳层骨架(iOS / HarmonyOS / Linux 桌面)

> 依据:总纲 L85(L1 壳层桥接)、L213-216(平台栈布局)、core-engine §5.2(OsShellBridge)、
> ADR-008(原生后端与 unsafe 边界)、验收计划 §7 E3 与 §4 K4(三端壳层可构建)。
> 范式与安全边界沿用 PHASE-5-SHELL-M7.6(Android 最小适配层)。
> 状态:**骨架已落地,类型级通过;运行级未验证**(见 §6/§7,不伪造运行证据)。

## 1. 交付物

| 路径 | 说明 |
| --- | --- |
| `crates/forma-shell-native-ios/` | iOS 后端骨架;`target_os = "ios"` 编译真实实现,其他目标编译空壳 |
| `crates/forma-shell-native-harmonyos/` | HarmonyOS(OpenHarmony)后端骨架;`target_os = "linux" && target_env = "ohos"` 编译真实实现(aarch64-unknown-linux-ohos 的 rustc cfg 实测) |
| `crates/forma-shell-native-linux/` | Linux 桌面(GNOME/GTK4)后端骨架;`target_os = "linux"`(非 ohos)**且 `--features gtk-ffi`** 编译真实实现;默认特征=空壳(见 §4) |
| `crates/forma-harness/src/arch_gate.rs` | `allowed_externals` + `allowed_path_deps` 两表补三 crate(零外部依赖) |
| `scripts/cross-check.sh` | 追加 `aarch64-apple-ios` / `aarch64-unknown-linux-ohos` 目标(mac 宿主)与 Linux `gtk-ffi` 类型检查(podman rust:trixie 原生 Linux 容器;podman 缺席时 SKIP——linux-gnu 目标会拉 fontconfig-sys,其 build.rs 拒绝 mac 宿主交叉编译) |

三 crate 均与 `forma-shell-native-android` 同构:`src/ffi.rs`(平台符号 `unsafe` 声明)、
`src/keymap.rs`(平台键值 → `NativeKey` 纯映射,宿主可测)、`src/surface.rs`(`Surface` +
`PresentTarget` 安全实现)、`src/lib.rs`(cfg 门控 + 非 platform 空壳)、宿主 5 测试
(2 空壳 + 3 keymap)。`present_damaged` 用 trait 默认整帧回退(局部贴图属运行级,E4/E7)。

## 2. 平台结构映射

| 契约 | iOS | HarmonyOS(移动+PC 同 crate) | Linux 桌面(GNOME/GTK4) |
| --- | --- | --- | --- |
| 窗口获取 | 宿主 Swift 把 `CALayer`(不透明指针)交给 `attach_layer` | 宿主 ArkTS/XComponent 把 `OHNativeWindow*`(经 `OH_NativeXComponent_GetNativeWindow`)交给 `attach_window` | 宿主经 `gtk_window_new()`(GTK4 无参签名)创建后,把 `GtkWidget*` 交给 `attach_window`(与 iOS/鸿蒙同范式) |
| 生命周期 | 宿主回调 `set_focus`/`resize` → 事件队列 | 同左(geometry 由 XComponent 尺寸回调驱动) | `gtk_window_set_title` 符号已声明;焦点/尺寸经宿主回调 `set_focus`/`resize` |
| 事件 | 宿主把 HID usage code 交给 `push_hid_key`,指针事件待接入 | 宿主把 KeyCode 交给 `push_key_code` | 宿主把 GDK keyval 交给 `push_keyval`;GTK 主循环(`gtk_main`)由宿主运行 |
| 输入映射 | `UIKeyboardHIDUsage`(Enter=40/Escape=41/Tab=43/Space=44/Up=82/Down=81/Left=80/Right=79;来源:Apple 开发者文档各 case "raw usage code") | OpenHarmony `KeyCode`(DPAD_UP=2012/DOWN=2013/LEFT=2014/RIGHT=2015/TAB=2049/SPACE=2050/ENTER=2054/ESCAPE=2070;来源:@ohos.multimodalInput.keyCode 官方文档) | GDK keysyms(XK_*:space=0x20/Tab=0xFF09/Return=0xFF0D/Escape=0xFF1B/方向键 0xFF51-54) |
| 呈现 | `CVPixelBuffer` CPU 帧缓冲:`CVPixelBufferCreate`(BGRA FourCC `0x4247_5241`)→ lock → 逐行 RGBA→BGRA(尊重 bytesPerRow)→ 宿主经 `pixel_buffer()` 交给 `CALayer.contents` | `present` 完成 `RequestBuffer`→`FlushBuffer` 提交链(空脏区 `Region{null,0}`,与实证参考实现一致);像素 mmap 路径待运行级接入 | `GdkMemoryTexture`/`GtkPicture` 呈现管线待接入,`present` 显式报 `InvalidOperation`;窗口生命周期符号已声明 |
| 局部重绘 | trait 默认整帧回退 | 同左 | 同左 |

## 3. 依赖决策(为什么零外部依赖)

- **iOS**:不引入 `objc2`/`objc2-*`。CPU 呈现只需 CoreVideo 纯 C 符号(`CVPixelBuffer*`,
  签名稳定);UIKit/ObjC 入口(UIWindow/CALayer 编排)留在宿主 Swift 层,与 Android
  "JNI 入口留宿主"同决策。`kCVPixelFormatType_32BGRA` = FourCC `'BGRA'` = `0x4247_5241`。
- **HarmonyOS**:不引入任何 napi/ace crate。只声明 `OH_NativeWindow_NativeWindowRequestBuffer`、
  `OH_NativeWindow_NativeWindowFlushBuffer`、`OH_NativeXComponent_GetXComponentSize`
  三符号(前两者的调用形态经开源实证代码 `RequestBuffer(win,&buf,&fence)`/
  `RequestBuffer(win,&buf,&fence)`/`FlushBuffer(win,buf,fence,Region{null,0})` 核对),
  `OHNativeWindowBuffer` 保持不透明类型,避免未经头文件核实的结构体展开。
- **Linux**:不引入 `gtk4` crate(其无零依赖形态)。仅声明本骨架用到的 GTK 符号,不挂
  `#[link]`(cargo check 不链接;链接由运行级 E4/E7 的构建配置完成)。GTK4 签名按 4.x
  文档(`gtk_init`/`gtk_window_new` 均无参)。

## 4. Linux 为什么默认空壳 + `gtk-ffi` feature

workspace 门禁在 Linux 容器(podman,rust:trixie)内跑 `cargo test --workspace`:若 GTK 符号
无条件编入,测试二进制链接期会因系统无 GTK4 失败。因此 ffi/surface 挂在
`feature = "gtk-ffi"`(默认关):宿主与容器默认编译空壳,测试全绿;类型契约由
`cargo check -p forma-shell-native-linux --features gtk-ffi`(不链接,无需系统 GTK)守住。
iOS/HarmonyOS 无此问题:目标平台非 CI 宿主,ffi 由 `cfg(target_os=...)` 门控即可。

## 5. unsafe 边界(ADR-008)

- 三 crate 头部 `#![allow(unsafe_code)]`(与 native-macos/win32/android 同级,workspace
  第 4-6 个受控破例);其余模块安全。
- 全部 `unsafe` 集中 `ffi.rs`(extern 声明)与 `surface.rs` 的平台调用点;
  每个 `unsafe` 块附 `SAFETY:` 注释;空壳分支完全安全。
- 库代码无 `unwrap`/`expect`(tests 的 `#[cfg(test)]` mod 内豁免,与 android 同范式)。

## 6. 验证级别(不伪造)

| 项 | 结果 |
| --- | --- |
| 宿主构建 + 纯逻辑测试 | `cargo test -p forma-shell-native-{ios,harmonyos,linux}`:各 5 测试(2 空壳 + 3 keymap) |
| iOS 目标类型检查 | `cargo check -p forma-shell-native-ios --target aarch64-apple-ios`(check 不链接) |
| OHOS 目标类型检查 | `cargo check -p forma-shell-native-harmonyos --target aarch64-unknown-linux-ohos`(target_env=ohos 已由 rustc cfg 实测) |
| Linux 类型检查 | `cargo check -p forma-shell-native-linux --features gtk-ffi`(podman rust:trixie 容器内,原生 linux-gnu;不链接 GTK)——mac 宿主交叉编译被 fontconfig-sys build.rs 拒绝,已在 cross-check.sh 落为 podman 分支(缺席 SKIP) |
| cross-check 门禁 | `scripts/cross-check.sh` 扩展三 crate(见 §1) |
| 运行级 | **未验证**:iOS 需 Xcode+模拟器、OHOS 需 DevEco+模拟器、Linux 需 GNOME+GTK4 开发库;属 E4(运行级 CI)范围 |

## 7. 运行级落地清单(移交 E4/E7,本阶段不做)

1. iOS:Xcode 工程(宿主 Swift)建 `CAMetalLayer`/`CALayer`,把本层 `pixel_buffer()`
   指给 `layer.contents`;指针事件从 UIKit 手势回调转 `push_*`;判据=窗口出帧、
   点击计数 +1、Tab 焦点环。**E3-F5 登记**:`ensure_buffer` 目前 resize 时替换
   `CVPixelBuffer` 不释放旧对象;运行级接线前须补 `CVPixelBufferRelease`
   (或 `CVBufferRelease`)声明与 Drop/清理路径,否则每次 resize 泄漏一个 CF 对象。
2. HarmonyOS:DevEco 工程 XComponent 绑定本层;`OH_NativeWindow` mmap 像素路径
   (`RequestBuffer` → `BufferHandle` 映射 → 逐行拷贝 → `FlushBuffer`);PC(2in1)与移动
   共用本 crate(验收计划 :288 假设),分设备实测。
3. Linux:GNOME 容器装 `libgtk-4-dev`;`GdkMemoryTexture` + `GtkPicture` 呈现管线;
   `g_signal_connect_data` 接 key/focus/resize 信号替换宿主手动回调;判据同上。
4. 三端接入 E4 的运行级 CI 后,K4 全关闭(本阶段只关闭「可构建」半边)。
