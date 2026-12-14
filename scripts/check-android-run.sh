#!/usr/bin/env bash
# M7.8 E4:Android 运行级 E2E(aarch64-linux-android + AVD)。
#
# 前置:ANDROID_NDK_HOME(默认 ~/android-env/sdk/ndk/27.2.12479018)、
# ANDROID_SDK_HOME(默认 ~/android-env/sdk)、已装 aarch64-linux-android std、
# 一个在线模拟器或真机(默认尝试启动 pixel7_api35)。Java 用 DevEco jbr
# (keytool/jarsigner)。无模拟器时显式 BLOCKED,不伪造运行证据。
#
# 证据:logcat 的 FORMA_E2E 行(e2e_boot/e2e_input/e2e_exit)+ adb screencap
# 前后帧 PNG,落 /tmp/forma-android-e2e/,sha256 汇总打印。

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$SCRIPT_DIR/.." && pwd)

SDK="${ANDROID_SDK_HOME:-$HOME/android-env/sdk}"
NDK="${ANDROID_NDK_HOME:-$SDK/ndk/27.2.12479018}"
BT="$SDK/build-tools/35.0.0"
PLATFORM_JAR="$SDK/platforms/android-35/android.jar"
ADB="$SDK/platform-tools/adb"
JAVA_HOME="${ANDROID_JAVA_HOME:-/Applications/DevEco-Studio.app/Contents/jbr/Contents/Home}"
export JAVA_HOME
export PATH="$JAVA_HOME/bin:$PATH"   # apksigner 是包装脚本,经 PATH 找 java(/usr/bin/java 是系统桩)
CRATE=forma-shell-native-android
LIB=libforma_shell_native_android.so
TARGET=aarch64-linux-android
PKG=com.formaui.e2e
EVIDENCE_DIR=/tmp/forma-android-e2e

case "$(uname -s)" in
  Darwin) HOST_TAG=darwin-x86_64 ;;
  Linux) HOST_TAG=linux-x86_64 ;;
  *) HOST_TAG=windows-x86_64 ;;
esac
CLANG="$NDK/toolchains/llvm/prebuilt/$HOST_TAG/bin/aarch64-linux-android24-clang"

step() { echo "[android-e2e] $*"; }
blocked() { echo "[android-e2e] BLOCKED: $*" >&2; exit 3; }

[[ -d "$NDK" ]] || blocked "NDK 不存在:$NDK(先 sdkmanager 'ndk;27.2.12479018')"
[[ -x "$CLANG" ]] || blocked "NDK clang 不存在:$CLANG"
[[ -f "$PLATFORM_JAR" ]] || blocked "android.jar 不存在:$PLATFORM_JAR(先 sdkmanager 'platforms;android-35')"
[[ -d "$BT" ]] || blocked "build-tools 不存在:$BT"
[[ -x "$ADB" ]] || blocked "adb 不存在:$ADB"

mkdir -p "$EVIDENCE_DIR"
WORK=$(mktemp -d "$EVIDENCE_DIR/work.XXXXXX")

# ── 1. 构建 cdylib(build.rs 编译 native_app_glue 并链接 libandroid/liblog)──
step "1/5 build $TARGET cdylib"
cd "$REPO_ROOT"
ANDROID_NDK_HOME="$NDK" \
  CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CLANG" \
  cargo build --locked --target "$TARGET" -p "$CRATE"
SO="target/$TARGET/debug/$LIB"
[[ -f "$SO" ]] || blocked "cdylib 未产出:$SO"

# ── 2. 手工组装 APK(aapt2 + aapt add .so + zipalign + apksigner)──
step "2/5 assemble apk"
mkdir -p "$WORK/lib/arm64-v8a"
cp "$SO" "$WORK/lib/arm64-v8a/$LIB"
# aapt2 link 产出 manifest-only 基础 APK(build-tools 35 的 aapt v1 package 静默失效,
# aapt add 则正常);.so 随后用 aapt add 追加。
"$BT/aapt2" link -o "$WORK/base.apk" \
  -I "$PLATFORM_JAR" \
  --manifest "$SCRIPT_DIR/android/AndroidManifest.xml"
(cd "$WORK" && "$BT/aapt" add base.apk "lib/arm64-v8a/$LIB") >/dev/null
"$BT/zipalign" -f 4 "$WORK/base.apk" "$WORK/aligned.apk"
KEYSTORE="$HOME/.forma-android-debug.keystore"
if [[ ! -f "$KEYSTORE" ]]; then
  step "generate debug keystore"
  "$JAVA_HOME/bin/keytool" -genkeypair -keystore "$KEYSTORE" -alias forma \
    -keyalg RSA -keysize 2048 -validity 10000 \
    -storepass android -keypass android \
    -dname "CN=FormaUI Debug,O=FormaUI,C=CN" >/dev/null 2>&1
fi
"$BT/apksigner" sign --ks "$KEYSTORE" --ks-pass pass:android --key-pass pass:android \
  --out "$WORK/forma-e2e.apk" "$WORK/aligned.apk"

# ── 3. 设备就绪(模拟器或真机)──
step "3/5 wait device"
if ! "$ADB" devices | grep -qw "emulator\|device$"; then
  if command -v emulator >/dev/null 2>&1; then
    EMU="$SDK/emulator/emulator"
    step "boot pixel7_api35"
    "$EMU" -avd pixel7_api35 -no-snapshot-save >/dev/null 2>&1 &
    EMU_PID=$!
  fi
fi
"$ADB" wait-for-device
for _ in $(seq 1 60); do
  BOOT=$($ADB shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')
  [[ "$BOOT" == "1" ]] && break
  sleep 2
done
[[ "$($ADB shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" == "1" ]] \
  || blocked "设备未完成启动"
"$ADB" devices

# ── 4. 安装 + 运行 + 真实输入 ──
step "4/5 install & run e2e"
"$ADB" uninstall "$PKG" >/dev/null 2>&1 || true
"$ADB" install "$WORK/forma-e2e.apk"
"$ADB" logcat -c
"$ADB" exec-out screencap -p > "$EVIDENCE_DIR/before.png"
"$ADB" shell am start -W -n "$PKG/android.app.NativeActivity"
sleep 3
"$ADB" shell input keyevent 61   # TAB:焦点遍历
sleep 1
"$ADB" shell input tap 540 1200  # 屏幕中心,原始显示坐标(未缩放至 480x320 逻辑面)→ PointerPressed(540,1200)
sleep 2
"$ADB" exec-out screencap -p > "$EVIDENCE_DIR/after.png"

# 等待宿主 30 秒预算后自行 finish(pidof 消失),最多再等 45 秒
for _ in $(seq 1 45); do
  [[ -z "$($ADB shell pidof "$PKG" 2>/dev/null | tr -d '\r')" ]] && break
  sleep 1
done

"$ADB" logcat -d | grep FORMA_E2E > "$EVIDENCE_DIR/e2e.log" || true
E2E_INPUTS=$(grep -c 'e2e_input' "$EVIDENCE_DIR/e2e.log" || true)
if [[ "$E2E_INPUTS" -eq 0 ]]; then
  echo "[android-e2e] FAIL: logcat 无 e2e_input 行(输入链路未打通)" >&2
  cat "$EVIDENCE_DIR/e2e.log" >&2 || true
  exit 1
fi

# ── 5. 证据汇总 ──
step "5/5 evidence"
if command -v sha256sum >/dev/null 2>&1; then
  sha256sum "$EVIDENCE_DIR/before.png" "$EVIDENCE_DIR/after.png" "$EVIDENCE_DIR/e2e.log"
else
  shasum -a 256 "$EVIDENCE_DIR/before.png" "$EVIDENCE_DIR/after.png" "$EVIDENCE_DIR/e2e.log"
fi
cp "$WORK/forma-e2e.apk" "$EVIDENCE_DIR/forma-e2e.apk"
cat "$EVIDENCE_DIR/e2e.log"
step "PASS:e2e_input 行=$E2E_INPUTS;证据目录 $EVIDENCE_DIR"

# 清理模拟器(由本脚本拉起时)
if [[ -n "${EMU_PID:-}" ]]; then
  "$ADB" emu kill >/dev/null 2>&1 || true
  wait "$EMU_PID" 2>/dev/null || true
fi
