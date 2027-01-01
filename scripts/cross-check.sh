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
# podman 缺席时默认 fail-closed(exit 1);仅在 Linux GitHub Actions CI 已原生覆盖 gtk-ffi 时传
# --skip-gtk-podman-ci-native,或本地显式设 CROSS_CHECK_SKIP_PODMAN=1 跳过。
#
# 可选参数:
#   --skip-gtk-podman-ci-native 仅限 Linux GitHub Actions CI(gates 已在 ci.yml:159-165 原生测试 gtk-ffi)跳过重复 Podman 检查;非 Linux 或非 GITHUB_ACTIONS=true 一律 exit 2
#
# 可选环境变量(未设置时与默认 CI 行为一致):
#   CROSS_CHECK_OFFLINE=1     向宿主与容器 cargo check 透传 --offline(默认 0)
#   CROSS_CHECK_JOBS=<n>      容器内 cargo check -j 并行度,须为正整数(默认空,沿用 Cargo 默认并行度)
#   CROSS_CHECK_SKIP_PODMAN=1 显式跳过 Linux gtk-ffi 容器检查并打印 SKIP(默认 0)
set -euo pipefail

SKIP_GTK_PODMAN_CI_NATIVE=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-gtk-podman-ci-native)
      SKIP_GTK_PODMAN_CI_NATIVE=1
      shift
      ;;
    *)
      echo "ERROR: unknown argument '$1' (supported: --skip-gtk-podman-ci-native)" >&2
      exit 2
      ;;
  esac
done

if [[ "$SKIP_GTK_PODMAN_CI_NATIVE" == "1" ]]; then
  if [[ "$(uname -s)" != "Linux" ]]; then
    echo "ERROR: --skip-gtk-podman-ci-native is only valid on Linux CI hosts where gates tests gtk-ffi natively" >&2
    exit 2
  fi
  if [[ "${GITHUB_ACTIONS:-}" != "true" ]]; then
    echo "ERROR: --skip-gtk-podman-ci-native requires GITHUB_ACTIONS=true (use CROSS_CHECK_SKIP_PODMAN=1 locally)" >&2
    exit 2
  fi
fi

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
SKIP_REASON=""
echo "== cross-check: linux-gnu gtk-ffi (podman)"
if [[ "$SKIP_GTK_PODMAN_CI_NATIVE" == "1" ]]; then
  echo "SKIP: --skip-gtk-podman-ci-native; gtk-ffi covered natively by CI gates job (ci.yml:159-165)" >&2
  SKIPPED_LINUX=1
  SKIP_REASON="covered natively by CI gates"
elif [[ "$CROSS_CHECK_SKIP_PODMAN" == "1" ]]; then
  echo "SKIP: CROSS_CHECK_SKIP_PODMAN=1;跳过 Linux gtk-ffi 容器类型检查(M7.7 §4)" >&2
  SKIPPED_LINUX=1
  SKIP_REASON="CROSS_CHECK_SKIP_PODMAN=1"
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
else
  echo "ERROR: podman 不可用;Linux gtk-ffi 类型检查需原生 Linux 容器(设 CROSS_CHECK_SKIP_PODMAN=1 显式跳过,或在 Linux GitHub Actions CI 原生覆盖场景使用 --skip-gtk-podman-ci-native)" >&2
  exit 1
fi

if [[ "$SKIPPED_LINUX" == "1" ]]; then
  echo "cross-check: OK ($SLOTS crate-slots; 4/5 平台检查线,linux-gnu gtk-ffi skipped: $SKIP_REASON)"
else
  echo "cross-check: OK ($SLOTS crate-slots × 5 平台检查线)"
fi
