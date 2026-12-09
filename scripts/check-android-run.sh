#!/usr/bin/env bash
# Android 运行级验证脚本(M7.6-R)。只做可判定部分,没有设备/APK 时输出 BLOCKED,不伪造 PASS。
# 判据与取证格式见 docs/design/PHASE-5-SHELL-M7.6-ANDROID-RUN-CHECKLIST.md。
set -u

blocked=0
say() { printf '%s\n' "$*"; }

say "== M7.6-R Android 运行级检查 =="

if [ -z "${ANDROID_NDK_HOME:-}" ] || [ ! -d "${ANDROID_NDK_HOME}/toolchains" ]; then
  say "BLOCKED NDK 缺失:设置 ANDROID_NDK_HOME 到 NDK r27+"
  blocked=1
else
  say "PASS NDK: ${ANDROID_NDK_HOME}"
fi

if [ -z "${ANDROID_HOME:-}" ] || ! command -v adb >/dev/null 2>&1; then
  say "BLOCKED adb 缺失:设置 ANDROID_HOME 并确保 adb 在 PATH"
  blocked=1
else
  devices=$(adb devices | awk 'NR>1 && $2=="device" {print $1}')
  if [ -z "${devices}" ]; then
    say "BLOCKED 无设备:adb devices 为空"
    blocked=1
  else
    say "PASS 设备: $(echo "${devices}" | tr '\n' ' ')"
    say "  API: $(adb shell getprop ro.build.version.sdk 2>/dev/null | tr -d '\r')"
  fi
fi

if [ -z "${FORMA_APK:-}" ] || [ ! -f "${FORMA_APK}" ]; then
  say "BLOCKED 无 APK:FORMA_APK 未指向可安装包(M7.6 仅 crate 骨架,需最小宿主 Activity)"
  blocked=1
else
  say "PASS APK: ${FORMA_APK}"
fi

if command -v cargo >/dev/null 2>&1; then
  if cargo check -q -p forma-shell-native-android --target aarch64-linux-android >/dev/null 2>&1; then
    say "PASS android 类型检查(aarch64-linux-android)"
  else
    say "FAIL android 类型检查: cargo check -p forma-shell-native-android --target aarch64-linux-android"
    blocked=1
  fi
fi

if [ "${blocked}" -ne 0 ]; then
  say "RESULT BLOCKED(未执行运行级判据;不是 PASS)"
  exit 0
fi

say "READY:人工执行 A1–A5 并保存截图/哈希:"
say "  adb install -r \"${FORMA_APK}\""
say "  adb shell am start -n <package>/.MainActivity"
say "  adb exec-out screencap -p > a1.png && sha256sum a1.png"
say "  adb shell input tap <x> <y>;adb exec-out screencap -p > a2.png"
say "  adb shell input keyevent KEYCODE_TAB;adb exec-out screencap -p > a3.png"
say "  adb shell settings put system user_rotation 1;adb exec-out screencap -p > a4.png"
say "  adb logcat -d | grep -E 'panic|FATAL|forma' || true"
say "RESULT READY(待人工取证)"
