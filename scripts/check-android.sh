#!/usr/bin/env bash
# Android 构建环境探测 + 类型检查门禁(M7.6)。
#
# 有 NDK: 用 NDK 的 clang 作为 CC/AR,为 aarch64-linux-android 检查含 C 依赖的
#         forma-runtime-ts(rquickjs-sys)——这是纯 Rust cross-check 覆盖不到的部分。
# 无 NDK: 打印明确跳过原因(退出码 0,CI 可继续),并验证目标 std 已安装。
#
# 环境变量:ANDROID_NDK_HOME 或 ANDROID_NDK_ROOT;可选 ANDROID_API(默认 24)。
set -euo pipefail

NDK="${ANDROID_NDK_HOME:-${ANDROID_NDK_ROOT:-}}"
TARGET=aarch64-linux-android
API="${ANDROID_API:-24}"

if [[ -z "$NDK" || ! -d "$NDK" ]]; then
  echo "check-android: SKIP —— 未检测到 NDK(设置 ANDROID_NDK_HOME 后重跑)。"
  echo "check-android: 纯 Rust 层已由 scripts/cross-check.sh 覆盖($TARGET)。"
  if rustup target list --installed | grep -qx "$TARGET"; then
    echo "check-android: 目标 std 已安装:$TARGET"
  else
    echo "check-android: 提示未安装目标 std:rustup target add $TARGET"
  fi
  exit 0
fi

HOST_TAG="darwin-x86_64"
case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) HOST_TAG=linux-x86_64 ;;
  Linux-aarch64) HOST_TAG=linux-aarch64 ;;
  Darwin-arm64) HOST_TAG=darwin-x86_64 ;; # NDK 提供通用 darwin 工具链
esac
TOOLCHAIN_ROOT="$NDK/toolchains/llvm/prebuilt/$HOST_TAG"
TOOLCHAIN="$TOOLCHAIN_ROOT/bin"
SYSROOT="$TOOLCHAIN_ROOT/sysroot"
CC_BIN="$TOOLCHAIN/${TARGET}${API}-clang"
if [[ ! -x "$CC_BIN" ]]; then
  echo "check-android: ERROR 找不到 $CC_BIN(NDK=$NDK)" >&2
  exit 1
fi

# rquickjs-sys 0.9.0 does not ship pregenerated aarch64-linux-android bindings,
# so Android builds enable `rquickjs/bindgen` and need libclang + NDK sysroot args.
if [[ -z "${LIBCLANG_PATH:-}" ]]; then
  for candidate in \
    "$TOOLCHAIN_ROOT/lib" \
    "/opt/homebrew/opt/llvm/lib" \
    "/usr/local/opt/llvm/lib" \
    "/Library/Developer/CommandLineTools/usr/lib" \
    "/Applications/Xcode.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/lib" \
    /usr/lib/llvm-*/lib; do
    if [[ -f "$candidate/libclang.dylib" || -f "$candidate/libclang.so" ]]; then
      export LIBCLANG_PATH="$candidate"
      break
    fi
  done
fi
if [[ -z "${LIBCLANG_PATH:-}" ]]; then
  echo "check-android: ERROR 未找到 libclang(请设置 LIBCLANG_PATH)" >&2
  exit 1
fi

BINDGEN_SYSROOT_ARGS="--target=${TARGET}${API} --sysroot=$SYSROOT"
if [[ -n "${BINDGEN_EXTRA_CLANG_ARGS:-}" ]]; then
  export BINDGEN_EXTRA_CLANG_ARGS="$BINDGEN_EXTRA_CLANG_ARGS $BINDGEN_SYSROOT_ARGS"
else
  export BINDGEN_EXTRA_CLANG_ARGS="$BINDGEN_SYSROOT_ARGS"
fi

echo "check-android: NDK=$NDK API=$API LIBCLANG_PATH=$LIBCLANG_PATH"
export CC_aarch64_linux_android="$CC_BIN"
export AR_aarch64_linux_android="$TOOLCHAIN/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_BIN"
cargo check -q -p forma-runtime-ts --target "$TARGET"
echo "check-android: OK(runtime-ts 在 $TARGET 上通过 C 工具链与 bindgen 检查)"
