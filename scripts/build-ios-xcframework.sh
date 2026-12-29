#!/usr/bin/env bash
# Build FormaUniffi.xcframework for iOS from bindings/forma-uniffi.
# Outputs artifacts outside the repository (default: /tmp/forma-ios-xcframework).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MANIFEST="$ROOT/bindings/forma-uniffi/Cargo.toml"
OUT_DIR="/tmp/forma-ios-xcframework"
SIM_ONLY=0
PROFILE="release"
CARGO_FLAG="--release"

usage() {
  cat <<'EOF'
Usage: build-ios-xcframework.sh [--sim-only] [--debug] [--out <dir>]

Options:
  --sim-only   Build only the aarch64-apple-ios-sim slice
  --debug      Build debug instead of release profile
  --out <dir>  Output directory (default: /tmp/forma-ios-xcframework)
  -h, --help   Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --sim-only)
      SIM_ONLY=1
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

TARGETS=("aarch64-apple-ios-sim")
if [[ "$SIM_ONLY" -eq 0 ]]; then
  TARGETS+=("aarch64-apple-ios")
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
mkdir -p "$SWIFT_GEN_DIR" "$HEADERS_DIR" "$OUT_DIR"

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
if [[ ! -f "$SIM_LIB" ]]; then
  echo "build-ios-xcframework: ERROR expected staticlib not found: $SIM_LIB" >&2
  exit 1
fi

DEV_LIB="$TARGET_BASE/aarch64-apple-ios/$PROFILE/libforma_uniffi.a"
if [[ "$SIM_ONLY" -eq 0 && ! -f "$DEV_LIB" ]]; then
  echo "build-ios-xcframework: ERROR expected staticlib not found: $DEV_LIB" >&2
  exit 1
fi

echo "==> Generating Swift UniFFI bindings into temp dir..."
# Run from bindings/forma-uniffi so uniffi-bindgen picks up per-crate uniffi.toml
# (uniffi 0.33 rejects flat per-crate files passed via --config).
(cd "$ROOT/bindings/forma-uniffi" && \
  cargo run -q --manifest-path "$MANIFEST" --features cli --bin uniffi-bindgen -- \
    generate \
    --library "$SIM_LIB" \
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

XCFRAMEWORK_ARGS=(-library "$SIM_LIB" -headers "$HEADERS_DIR")
if [[ "$SIM_ONLY" -eq 0 ]]; then
  XCFRAMEWORK_ARGS+=(-library "$DEV_LIB" -headers "$HEADERS_DIR")
fi

echo "==> Creating FormaUniffi.xcframework..."
xcodebuild -create-xcframework "${XCFRAMEWORK_ARGS[@]}" -output "$STAGE_XCFRAMEWORK"

DEST_XCFRAMEWORK="$OUT_DIR/FormaUniffi.xcframework"
DEST_SWIFT_DIR="$OUT_DIR/swift"
rm -rf "$DEST_XCFRAMEWORK" "$DEST_SWIFT_DIR"
mv "$STAGE_XCFRAMEWORK" "$DEST_XCFRAMEWORK"
mkdir -p "$DEST_SWIFT_DIR"
cp "$SWIFT_GEN_DIR"/*.swift "$DEST_SWIFT_DIR/"

echo "build-ios-xcframework: OK"
echo "  XCFramework: $DEST_XCFRAMEWORK"
echo "  Swift bindings: $DEST_SWIFT_DIR"
