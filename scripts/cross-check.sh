#!/usr/bin/env bash
# 可移植性门禁(M7.4):宿主无 Win32/Android 硬件时,用交叉目标 `cargo check` 守住
# 「纯 Rust 层在目标平台类型检查通过」这条底线。运行环境需预装目标 std:
#   rustup target add x86_64-pc-windows-gnu aarch64-linux-android
#
# 覆盖范围:不含 C/平台工具链的 crate。
# 明确排除:
#   - forma-runtime-ts:rquickjs-sys 需目标平台的 C 工具链(mingw/NDK),由原生 CI 矩阵覆盖;
#   - forma-shell-web-demo:仅 wasm32;
#   - forma-shell-native-macos:非 macOS 目标编译为空壳(cfg 门控),无需交叉检查。
#
# 说明:forma-shell-native-win32 在非 Windows 目标编译为空壳,列在 Windows 目标下检查;
# 真正平台代码由 windows-gnu 目标类型检查覆盖。
set -euo pipefail

CRATES=(
  forma-kernel forma-layout forma-text forma-design forma-render
  forma-engine forma-shell forma-shell-native forma-ax forma-parity forma-shell-web forma-harness forma-cli
)
WINDOWS_EXTRA=(forma-shell-native-win32)
ANDROID_EXTRA=(forma-shell-native-android)
TARGETS=(x86_64-pc-windows-gnu aarch64-linux-android)

for target in "${TARGETS[@]}"; do
  echo "== cross-check: $target"
  crates=("${CRATES[@]}")
  if [[ "$target" == *windows* ]]; then
    crates+=("${WINDOWS_EXTRA[@]}")
  fi
  if [[ "$target" == *android* ]]; then
    crates+=("${ANDROID_EXTRA[@]}")
  fi
  for crate in "${crates[@]}"; do
    cargo check -q -p "$crate" --target "$target"
  done
done
echo "cross-check: OK ($(( ${#CRATES[@]} + ${#WINDOWS_EXTRA[@]} + ${#ANDROID_EXTRA[@]} )) crate-slots × ${#TARGETS[@]} targets)"
