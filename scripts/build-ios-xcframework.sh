#!/usr/bin/env bash
# Build FormaUniffi.xcframework for iOS from bindings/forma-uniffi.
# Outputs artifacts outside the repository (default: /tmp/forma-ios-xcframework).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MANIFEST="$ROOT/bindings/forma-uniffi/Cargo.toml"
OUT_DIR="/tmp/forma-ios-xcframework"
SIM_ONLY=0
WITH_MACOS=0
MACOS_ONLY=0
STAGE_IOS_HOST=0
PROFILE="release"
CARGO_FLAG="--release"

usage() {
  cat <<'EOF'
Usage: build-ios-xcframework.sh [OPTIONS]

Options:
  --sim-only        Build only the aarch64-apple-ios-sim slice
  --with-macos      Also build the host macOS slice (for swift test on macOS)
  --macos-only      Build only the host macOS slice (mutually exclusive with --sim-only)
  --stage-ios-host  Atomically stage FormaUniffi.xcframework and FormaUniFFI.swift
                    into examples/forma-ios-host/.uniffi/ (gitignored)
  --debug           Build debug instead of release profile
  --out <dir>       Output directory (default: /tmp/forma-ios-xcframework)
  -h, --help        Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --sim-only)
      SIM_ONLY=1
      shift
      ;;
    --with-macos)
      WITH_MACOS=1
      shift
      ;;
    --macos-only)
      MACOS_ONLY=1
      shift
      ;;
    --stage-ios-host)
      STAGE_IOS_HOST=1
      shift
      ;;
    --debug)
      PROFILE="debug"
      CARGO_FLAG=""
      shift
      ;;
    --out)
      if [[ $# -lt 2 ]]; then
        echo "build-ios-xcframework: ERROR --out requires a directory path" >&2
        exit 1
      fi
      OUT_DIR="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "build-ios-xcframework: ERROR unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
done

if [[ "$SIM_ONLY" -eq 1 && "$MACOS_ONLY" -eq 1 ]]; then
  echo "build-ios-xcframework: ERROR --sim-only and --macos-only are mutually exclusive" >&2
  exit 1
fi

HOST_ARCH="$(uname -m)"
case "$HOST_ARCH" in
  arm64)
    MACOS_TARGET="aarch64-apple-darwin"
    ;;
  x86_64)
    MACOS_TARGET="x86_64-apple-darwin"
    ;;
  *)
    echo "build-ios-xcframework: ERROR unsupported macOS host architecture: $HOST_ARCH" >&2
    exit 1
    ;;
esac

if [[ ! -f "$MANIFEST" ]]; then
  echo "build-ios-xcframework: ERROR missing manifest: $MANIFEST" >&2
  exit 1
fi

for tool in cargo rustup xcrun xcodebuild; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "build-ios-xcframework: ERROR required tool not found: $tool" >&2
    exit 1
  fi
done

BUILD_SIM=0
BUILD_DEV=0
BUILD_MACOS=0
TARGETS=()
if [[ "$MACOS_ONLY" -eq 1 ]]; then
  BUILD_MACOS=1
  TARGETS=("$MACOS_TARGET")
else
  BUILD_SIM=1
  TARGETS=("aarch64-apple-ios-sim")
  if [[ "$SIM_ONLY" -eq 0 ]]; then
    BUILD_DEV=1
    TARGETS+=("aarch64-apple-ios")
  fi
  if [[ "$WITH_MACOS" -eq 1 ]]; then
    BUILD_MACOS=1
    TARGETS+=("$MACOS_TARGET")
  fi
fi

INSTALLED_TARGETS="$(rustup target list --installed)"
MISSING_TARGETS=()
for target in "${TARGETS[@]}"; do
  if ! printf '%s\n' "$INSTALLED_TARGETS" | grep -qx "$target"; then
    MISSING_TARGETS+=("$target")
  fi
done
if [[ ${#MISSING_TARGETS[@]} -gt 0 ]]; then
  echo "build-ios-xcframework: ERROR missing Rust target(s): ${MISSING_TARGETS[*]}" >&2
  echo "build-ios-xcframework: run: rustup target add ${MISSING_TARGETS[*]}" >&2
  exit 1
fi

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/forma-ios-xcframework.XXXXXX")"
cleanup() {
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT

TARGET_BASE="${CARGO_TARGET_DIR:-$ROOT/bindings/forma-uniffi/target}"
SWIFT_GEN_DIR="$WORK_DIR/swift-gen"
HEADERS_DIR="$WORK_DIR/include"
STAGE_XCFRAMEWORK="$WORK_DIR/FormaUniffi.xcframework"
mkdir -p "$SWIFT_GEN_DIR" "$HEADERS_DIR"

build_staticlib() {
  local target="$1"
  echo "==> Building forma-uniffi staticlib ($target, $PROFILE)..."
  if [[ -n "$CARGO_FLAG" ]]; then
    cargo rustc --manifest-path "$MANIFEST" --target "$target" "$CARGO_FLAG" --lib --crate-type staticlib
  else
    cargo rustc --manifest-path "$MANIFEST" --target "$target" --lib --crate-type staticlib
  fi
}

for target in "${TARGETS[@]}"; do
  build_staticlib "$target"
done

SIM_LIB="$TARGET_BASE/aarch64-apple-ios-sim/$PROFILE/libforma_uniffi.a"
DEV_LIB="$TARGET_BASE/aarch64-apple-ios/$PROFILE/libforma_uniffi.a"
MACOS_LIB="$TARGET_BASE/$MACOS_TARGET/$PROFILE/libforma_uniffi.a"
REF_LIB=""

if [[ "$BUILD_SIM" -eq 1 ]]; then
  if [[ ! -f "$SIM_LIB" ]]; then
    echo "build-ios-xcframework: ERROR expected staticlib not found: $SIM_LIB" >&2
    exit 1
  fi
  REF_LIB="$SIM_LIB"
fi

if [[ "$BUILD_DEV" -eq 1 && ! -f "$DEV_LIB" ]]; then
  echo "build-ios-xcframework: ERROR expected staticlib not found: $DEV_LIB" >&2
  exit 1
fi

if [[ "$BUILD_MACOS" -eq 1 ]]; then
  if [[ ! -f "$MACOS_LIB" ]]; then
    echo "build-ios-xcframework: ERROR expected staticlib not found: $MACOS_LIB" >&2
    exit 1
  fi
  if [[ -z "$REF_LIB" ]]; then
    REF_LIB="$MACOS_LIB"
  fi
fi

echo "==> Generating Swift UniFFI bindings into temp dir..."
# Run from bindings/forma-uniffi so uniffi-bindgen picks up per-crate uniffi.toml
# (uniffi 0.33 rejects flat per-crate files passed via --config).
(cd "$ROOT/bindings/forma-uniffi" && \
  cargo run -q --manifest-path "$MANIFEST" --features cli --bin uniffi-bindgen -- \
    generate \
    --library "$REF_LIB" \
    --language swift \
    --out-dir "$SWIFT_GEN_DIR")

HEADER_COUNT="$(find "$SWIFT_GEN_DIR" -maxdepth 1 -name '*.h' | wc -l | tr -d ' ')"
if [[ "$HEADER_COUNT" -eq 0 ]]; then
  echo "build-ios-xcframework: ERROR no generated C header (*.h) found in $SWIFT_GEN_DIR" >&2
  exit 1
fi
cp "$SWIFT_GEN_DIR"/*.h "$HEADERS_DIR/"

MODULEMAP_SRC="$(find "$SWIFT_GEN_DIR" -maxdepth 1 -name '*.modulemap' | head -n 1 || true)"
if [[ -z "$MODULEMAP_SRC" ]]; then
  echo "build-ios-xcframework: ERROR no generated modulemap (*.modulemap) found in $SWIFT_GEN_DIR" >&2
  exit 1
fi
cp "$MODULEMAP_SRC" "$HEADERS_DIR/module.modulemap"

XCFRAMEWORK_ARGS=()
if [[ "$BUILD_SIM" -eq 1 ]]; then
  XCFRAMEWORK_ARGS+=(-library "$SIM_LIB" -headers "$HEADERS_DIR")
fi
if [[ "$BUILD_DEV" -eq 1 ]]; then
  XCFRAMEWORK_ARGS+=(-library "$DEV_LIB" -headers "$HEADERS_DIR")
fi
if [[ "$BUILD_MACOS" -eq 1 ]]; then
  XCFRAMEWORK_ARGS+=(-library "$MACOS_LIB" -headers "$HEADERS_DIR")
fi

echo "==> Creating FormaUniffi.xcframework..."
xcodebuild -create-xcframework "${XCFRAMEWORK_ARGS[@]}" -output "$STAGE_XCFRAMEWORK"

if [[ "$STAGE_IOS_HOST" -eq 1 ]]; then
  IOS_HOST_UNIFFI_DIR="$ROOT/examples/forma-ios-host/.uniffi"
  mkdir -p "$ROOT/examples/forma-ios-host"
  HOST_STAGE="$(mktemp -d "$ROOT/examples/forma-ios-host/.uniffi-stage.XXXXXX")"
  mkdir -p "$HOST_STAGE/FormaUniFFI"
  cp -R "$STAGE_XCFRAMEWORK" "$HOST_STAGE/FormaUniffi.xcframework"
  cp "$SWIFT_GEN_DIR"/*.swift "$HOST_STAGE/FormaUniFFI/"
  rm -rf "$IOS_HOST_UNIFFI_DIR"
  mv "$HOST_STAGE" "$IOS_HOST_UNIFFI_DIR"
  echo "build-ios-xcframework: staged into $IOS_HOST_UNIFFI_DIR"
fi

mkdir -p "$OUT_DIR"
DEST_XCFRAMEWORK="$OUT_DIR/FormaUniffi.xcframework"
DEST_SWIFT_DIR="$OUT_DIR/swift"
rm -rf "$DEST_XCFRAMEWORK" "$DEST_SWIFT_DIR"
mv "$STAGE_XCFRAMEWORK" "$DEST_XCFRAMEWORK"
mkdir -p "$DEST_SWIFT_DIR"
cp "$SWIFT_GEN_DIR"/*.swift "$DEST_SWIFT_DIR/"

echo "build-ios-xcframework: OK"
echo "  XCFramework: $DEST_XCFRAMEWORK"
echo "  Swift bindings: $DEST_SWIFT_DIR"
