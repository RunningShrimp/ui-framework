#!/usr/bin/env bash
# Check forma-runtime-ts (rquickjs-sys + bindgen) against aarch64-apple-ios-sim.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

TARGET="aarch64-apple-ios-sim"

for tool in cargo rustup xcrun; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "check-ios-rquickjs: ERROR required tool not found: $tool" >&2
    exit 1
  fi
done

if ! rustup target list --installed | grep -qx "$TARGET"; then
  echo "check-ios-rquickjs: ERROR missing Rust target $TARGET (run: rustup target add $TARGET)" >&2
  exit 1
fi

SDK_PATH="$(xcrun --sdk iphonesimulator --show-sdk-path)"
if [[ -z "$SDK_PATH" || ! -d "$SDK_PATH" ]]; then
  echo "check-ios-rquickjs: ERROR iphonesimulator SDK not found" >&2
  exit 1
fi

CC_BIN="$(xcrun --sdk iphonesimulator --find clang)"
AR_BIN="$(xcrun --sdk iphonesimulator --find ar)"
if [[ ! -x "$CC_BIN" || ! -x "$AR_BIN" ]]; then
  echo "check-ios-rquickjs: ERROR clang or ar not found via xcrun --sdk iphonesimulator" >&2
  exit 1
fi

if [[ -z "${LIBCLANG_PATH:-}" ]]; then
  TOOLCHAIN_LIB="$(cd "$(dirname "$CC_BIN")/.." && pwd)/lib"
  for candidate in \
    "$TOOLCHAIN_LIB" \
    "/Applications/Xcode.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/lib" \
    "/Library/Developer/CommandLineTools/usr/lib" \
    "/opt/homebrew/opt/llvm/lib" \
    "/usr/local/opt/llvm/lib" \
    /usr/lib/llvm-*/lib; do
    if [[ -f "$candidate/libclang.dylib" || -f "$candidate/libclang.so" ]]; then
      export LIBCLANG_PATH="$candidate"
      break
    fi
  done
fi
if [[ -z "${LIBCLANG_PATH:-}" ]]; then
  echo "check-ios-rquickjs: ERROR libclang not found (set LIBCLANG_PATH)" >&2
  exit 1
fi

# Single-quote SDK_PATH with POSIX escaping because bindgen parses
# BINDGEN_EXTRA_CLANG_ARGS via shlex::split (spaces otherwise split the path).
ESCAPED_SDK_PATH="$(printf '%s' "$SDK_PATH" | sed "s/'/'\\\\''/g")"
BINDGEN_IOS_ARGS="--target=arm64-apple-ios17.0-simulator -isysroot '${ESCAPED_SDK_PATH}'"
if [[ -n "${BINDGEN_EXTRA_CLANG_ARGS:-}" ]]; then
  export BINDGEN_EXTRA_CLANG_ARGS="$BINDGEN_EXTRA_CLANG_ARGS $BINDGEN_IOS_ARGS"
else
  export BINDGEN_EXTRA_CLANG_ARGS="$BINDGEN_IOS_ARGS"
fi

export CC_aarch64_apple_ios_sim="$CC_BIN"
export AR_aarch64_apple_ios_sim="$AR_BIN"

echo "check-ios-rquickjs: SDK=$SDK_PATH LIBCLANG_PATH=$LIBCLANG_PATH"
cargo check -p forma-runtime-ts --target "$TARGET"
echo "check-ios-rquickjs: OK (forma-runtime-ts passed C toolchain and bindgen check for $TARGET)"
