#!/usr/bin/env bash
# 可移植性门禁(M7.4/M7.7):宿主无 Win32/Android/iOS/鸿蒙/Linux 桌面硬件时,用交叉
# 目标 `cargo check` 守住「纯 Rust 层在目标平台类型检查通过」这条底线。运行环境需预装
# 目标 std:
#   rustup target add x86_64-pc-windows-gnu aarch64-linux-android \
#                 aarch64-apple-ios aarch64-unknown-linux-ohos \
#                 x86_64-unknown-linux-gnu(Linux gtk-ffi 类型检查目标)
#
# 覆盖范围:不含 C/平台工具链的 crate。
# 明确排除:
#   - forma-runtime-ts:rquickjs-sys 需目标平台的 C 工具链(mingw/NDK),由原生 CI 矩阵覆盖;
#   - forma-shell-web-demo:仅 wasm32;
#   - forma-shell-native-macos:非 macOS 目标编译为空壳(cfg 门控),无需交叉检查。
#
# 说明:forma-shell-native-win32 在非 Windows 目标编译为空壳,列在 Windows 目标下检查;
# 真正平台代码由 windows-gnu 目标类型检查覆盖。M7.7 三壳同理:iOS/鸿蒙在各自目标下
# 编译真身;Linux 桌面的 gtk-ffi 类型检查需原生 Linux 环境(podman rust:trixie):
# forma-shell→forma-text→parley→fontique 在 linux-gnu 目标拉 fontconfig-sys,其
# build.rs 拒绝 mac 宿主交叉编译(pkg-config 无 sysroot),只能在容器内跑;
# podman 缺席时显式 SKIP 并告警。
set -euo pipefail

CRATES=(
  forma-kernel forma-layout forma-text forma-design forma-render
  forma-engine forma-shell forma-shell-native forma-ax forma-parity forma-shell-web forma-harness forma-cli
)
WINDOWS_EXTRA=(forma-shell-native-win32)
ANDROID_EXTRA=(forma-shell-native-android)
IOS_EXTRA=(forma-shell-native-ios)
OHOS_EXTRA=(forma-shell-native-harmonyos)
LINUX_EXTRA=(forma-shell-native-linux)
TARGETS=(x86_64-pc-windows-gnu aarch64-linux-android)
SLOTS=0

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
  SLOTS=$((SLOTS + ${#crates[@]}))
done

# M7.7(E3):iOS / 鸿蒙 / Linux 桌面三壳的目标级类型检查。
echo "== cross-check: aarch64-apple-ios"
for crate in "${IOS_EXTRA[@]}"; do
  cargo check -q -p "$crate" --target aarch64-apple-ios
done
SLOTS=$((SLOTS + ${#IOS_EXTRA[@]}))

echo "== cross-check: aarch64-unknown-linux-ohos"
for crate in "${OHOS_EXTRA[@]}"; do
  cargo check -q -p "$crate" --target aarch64-unknown-linux-ohos
done
SLOTS=$((SLOTS + ${#OHOS_EXTRA[@]}))

echo "== cross-check: linux-gnu gtk-ffi (podman)"
if command -v podman >/dev/null 2>&1; then
  # target 与 registry 用命名卷:直写 mac 目录(virtiofs)曾把 rustc 拖到近乎停摆
  # (33 分钟仅 14s CPU);卷内(VM 原生存储)编译正常,且 registry 跨次复用。
  podman run --rm -v "$PWD:/work" \
    -v forma-cc-registry:/usr/local/cargo/registry \
    -v forma-cc-target:/work/target \
    -w /work docker.io/library/rust:1.99-trixie \
    cargo check -q -p "${LINUX_EXTRA[0]}" --features gtk-ffi
  SLOTS=$((SLOTS + ${#LINUX_EXTRA[@]}))
else
  echo "SKIP: podman 不可用;Linux gtk-ffi 类型检查需原生 Linux 容器(M7.7 §4)" >&2
fi

echo "cross-check: OK ($SLOTS crate-slots × 4 平台检查线)"
