# M7.6 Android 运行级验证清单

> 类型级证据已在 `PHASE-5-SHELL-M7.6-ANDROID-MINIMAL-LAYER.md` §5;本清单只定义**运行级**判据与证据格式。
> 当前状态:**未执行**——本机无 NDK、无 adb 设备、本里程碑只交付 crate 骨架(尚无宿主 APK)。任何报告不得把本清单写成"已验证"。

## 1. 前置条件(全部满足才可进入判据)

| 项 | 检查 | 说明 |
| --- | --- | --- |
| NDK r27+ | `echo $ANDROID_NDK_HOME` 非空且 `$ANDROID_NDK_HOME/toolchains` 存在 | `cargo-ndk` 或 Gradle `externalNativeBuild` 均可 |
| Android SDK | `echo $ANDROID_HOME` 非空 | 需要 `adb`、`sdkmanager` |
| 设备/模拟器 | `adb devices` 至少一台 `device`(API 33+) | 记录 `ro.build.version.sdk` |
| 宿主 APK | `FORMA_APK=<path>` 指向可安装 APK | **当前缺口**:M7.6 只交付 `forma-shell-native-android` crate,需最小宿主 Activity(JNI 调 `AndroidSurface` + 帧循环)才能产出 APK |

## 2. 判据(逐条截图/日志取证)

| # | 判据 | 操作 | 证据 |
| --- | --- | --- | --- |
| A1 | 窗口出首帧 | 安装启动;`adb exec-out screencap -p > a1.png` | PNG 非全透明,`sha256sum a1.png` |
| A2 | 点击 +1 | 点按钮中心(先 `debug_layout` 或固定坐标);再截 `a2.png` | 画面计数 0→1,PNG 哈希变化 |
| A3 | 键盘焦点环 | `adb shell input keyevent KEYCODE_TAB`;截 `a3.png` | 首个可交互节点出现 2px 焦点环 |
| A4 | 旋转重排 | `adb shell settings put system accelerometer_rotation 0; adb shell settings put system user_rotation 1`;截 `a4.png` | 行/列表重排,不重叠裁剪 |
| A5 | 无崩溃 | `adb logcat -d \| grep -E "panic\|FATAL\|forma"` | 无 panic/FATAL;允许业务日志 |

## 3. 自动化边界

`scripts/check-android-run.sh` 只做可判定部分:环境探测 → 类型检查 → 设备/APK 检查。
- 无 NDK / 无设备 / 无 APK → 输出 `BLOCKED <原因>`,退出码 0,不伪造 PASS;
- 三项齐备 → 打印待人工执行的 A1–A5 命令与取证格式。

## 4. 判定话术

- 任一项未取证:**不得**使用"Android 运行验证通过";
- 只有 A1–A5 全部有截图/日志哈希:**才可**写"Android 运行级 A1–A5 通过(设备 API xx,截图 SHA256 …)"。
