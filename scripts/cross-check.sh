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
#   - forma-platform(macos 模块):非 macOS 目标编译为空壳(cfg 门控);
#
# 说明:forma-platform 按目标 OS 编译真身(其余平台为空壳);
# Linux 桌面的 gtk-ffi 类型检查需原生 Linux 环境(podman rust:trixie):
# forma-runtime→forma-text→parley→fontique 在 linux-gnu 目标拉 fontconfig-sys,其
# build.rs 拒绝 mac 宿主交叉编译(pkg-config 无 sysroot),只能在容器内跑;
# podman 缺席时默认 fail-closed(exit 1);仅在传 --allow-skip-podman 或设
# CROSS_CHECK_SKIP_PODMAN=1 时显式跳过。
#
# 可选参数:
#   --allow-skip-podman       podman 不可用时显式跳过 Linux gtk-ffi 容器检查(默认关闭,缺失即 exit 1)
#
# 可选环境变量(未设置时与默认 CI 行为一致):
#   CROSS_CHECK_OFFLINE=1     向宿主与容器 cargo check 透传 --offline(默认 0)
#   CROSS_CHECK_JOBS=<n>      容器内 cargo check -j 并行度,须为正整数(默认空,沿用 Cargo 默认并行度)
#   CROSS_CHECK_SKIP_PODMAN=1 显式跳过 Linux gtk-ffi 容器检查并打印 SKIP(默认 0)
set -euo pipefail

ALLOW_SKIP_PODMAN=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --allow-skip-podman)
      ALLOW_SKIP_PODMAN=1
      shift
      ;;
    *)
      echo "ERROR: unknown argument '$1' (supported: --allow-skip-podman)" >&2
      exit 2
      ;;
  esac
done

CROSS_CHECK_OFFLINE="${CROSS_CHECK_OFFLINE:-0}"
CROSS_CHECK_SKIP_PODMAN="${CROSS_CHECK_SKIP_PODMAN:-0}"
CROSS_CHECK_JOBS="${CROSS_CHECK_JOBS:-}"
if [[ -n "$CROSS_CHECK_JOBS" ]] && ! [[ "$CROSS_CHECK_JOBS" =~ ^[1-9][0-9]*$ ]]; then
  echo "ERROR: CROSS_CHECK_JOBS must be a positive integer (got '$CROSS_CHECK_JOBS')" >&2
  exit 2
fi

CARGO_EXTRA_ARGS=()
PODMAN_CARGO_ARGS=()
if [[ -n "$CROSS_CHECK_JOBS" ]]; then
  PODMAN_CARGO_ARGS+=(-j "$CROSS_CHECK_JOBS")
fi
if [[ "$CROSS_CHECK_OFFLINE" == "1" ]]; then
  CARGO_EXTRA_ARGS+=(--offline)
  PODMAN_CARGO_ARGS+=(--offline)
fi

CRATES=(
  forma-kernel forma-layout forma-text forma-design forma-render
  forma-runtime forma-platform forma-ax forma-parity forma-cli
)
WINDOWS_EXTRA=()
ANDROID_EXTRA=()
IOS_EXTRA=(forma-platform)
OHOS_EXTRA=(forma-platform)
LINUX_EXTRA=(forma-platform)
TARGETS=(x86_64-pc-windows-gnu aarch64-linux-android)
SLOTS=0

for target in "${TARGETS[@]}"; do
  echo "== cross-check: $target"
  crates=("${CRATES[@]}")
  if [[ "$target" == *windows* && ${#WINDOWS_EXTRA[@]} -gt 0 ]]; then
    crates+=("${WINDOWS_EXTRA[@]}")
  fi
  if [[ "$target" == *android* && ${#ANDROID_EXTRA[@]} -gt 0 ]]; then
    crates+=("${ANDROID_EXTRA[@]}")
  fi
  for crate in "${crates[@]}"; do
    cargo check -q -p "$crate" --target "$target" ${CARGO_EXTRA_ARGS[@]+"${CARGO_EXTRA_ARGS[@]}"}
  done
  SLOTS=$((SLOTS + ${#crates[@]}))
done

# M7.7(E3):iOS / 鸿蒙 / Linux 桌面三壳的目标级类型检查。
echo "== cross-check: aarch64-apple-ios"
for crate in "${IOS_EXTRA[@]}"; do
  cargo check -q -p "$crate" --target aarch64-apple-ios ${CARGO_EXTRA_ARGS[@]+"${CARGO_EXTRA_ARGS[@]}"}
done
SLOTS=$((SLOTS + ${#IOS_EXTRA[@]}))

echo "== cross-check: aarch64-unknown-linux-ohos"
for crate in "${OHOS_EXTRA[@]}"; do
  cargo check -q -p "$crate" --target aarch64-unknown-linux-ohos ${CARGO_EXTRA_ARGS[@]+"${CARGO_EXTRA_ARGS[@]}"}
done
SLOTS=$((SLOTS + ${#OHOS_EXTRA[@]}))

SKIPPED_LINUX=0
echo "== cross-check: linux-gnu gtk-ffi (podman)"
if [[ "$CROSS_CHECK_SKIP_PODMAN" == "1" ]]; then
  echo "SKIP: CROSS_CHECK_SKIP_PODMAN=1;跳过 Linux gtk-ffi 容器类型检查(M7.7 §4)" >&2
  SKIPPED_LINUX=1
elif command -v podman >/dev/null 2>&1; then
  # target 与 registry 用命名卷:直写 mac 目录(virtiofs)曾把 rustc 拖到近乎停摆
  # (33 分钟仅 14s CPU);卷内(VM 原生存储)编译正常,且 registry 跨次复用。
  podman run --rm -v "$PWD:/work" \
    -v forma-cc-registry:/usr/local/cargo/registry \
    -v forma-cc-target:/target \
    -e CARGO_TARGET_DIR=/target \
    -w /work docker.io/library/rust:1.99-trixie \
    cargo check -q -p "${LINUX_EXTRA[0]}" --features gtk-ffi \
    ${PODMAN_CARGO_ARGS[@]+"${PODMAN_CARGO_ARGS[@]}"}
  SLOTS=$((SLOTS + ${#LINUX_EXTRA[@]}))
elif [[ "$ALLOW_SKIP_PODMAN" == "1" ]]; then
  echo "SKIP: podman 不可用(--allow-skip-podman);跳过 Linux gtk-ffi 容器类型检查" >&2
  SKIPPED_LINUX=1
else
  echo "ERROR: podman 不可用;Linux gtk-ffi 类型检查需原生 Linux 容器(传 --allow-skip-podman 或设 CROSS_CHECK_SKIP_PODMAN=1 显式跳过)" >&2
  exit 1
fi

if [[ "$SKIPPED_LINUX" == "1" ]]; then
  echo "cross-check: OK ($SLOTS crate-slots; 4/5 平台检查线,linux-gnu gtk-ffi skipped)"
else
  echo "cross-check: OK ($SLOTS crate-slots × 5 平台检查线)"
fi
