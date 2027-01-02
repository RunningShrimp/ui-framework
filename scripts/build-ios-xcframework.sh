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
SIZE_JSON=""
BUDGET_BYTES=""

usage() {
  cat <<'EOF'
Usage: build-ios-xcframework.sh [OPTIONS]

Options:
  --sim-only            Build only the aarch64-apple-ios-sim slice
  --with-macos          Also build the host macOS slice (for swift test on macOS)
  --macos-only          Build only the host macOS slice (mutually exclusive with --sim-only)
  --stage-ios-host      Atomically stage FormaUniffi.xcframework and FormaUniFFI.swift
                        into examples/forma-ios-host/.uniffi/ (gitignored)
  --debug               Build debug instead of release profile
  --out <dir>           Output directory (default: /tmp/forma-ios-xcframework)
  --size-json <path>    Write per-slice .a and framework byte counts as JSON
  --budget-bytes <n>    Fail non-zero if any slice exceeds <n> bytes (positive integer)
  -h, --help            Show this help message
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
    --size-json)
      if [[ $# -lt 2 || -z "$2" ]]; then
        echo "build-ios-xcframework: ERROR --size-json requires a file path" >&2
        exit 1
      fi
      SIZE_JSON="$2"
      shift 2
      ;;
    --budget-bytes)
      if [[ $# -lt 2 || ! "$2" =~ ^[1-9][0-9]*$ ]]; then
        echo "build-ios-xcframework: ERROR --budget-bytes requires a positive integer" >&2
        exit 1
      fi
      BUDGET_BYTES="$2"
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

json_escape() {
  local s="$1"
  s="${s//\\/\\\\}"
  s="${s//\"/\\\"}"
  s="${s//$'\n'/\\n}"
  s="${s//$'\r'/\\r}"
  s="${s//$'\t'/\\t}"
  printf '%s' "$s"
}

dir_bytes() {
  local dir="$1"
  local total=0
  local f sz
  while IFS= read -r -d '' f; do
    if [[ -L "$f" ]]; then
      sz="$(stat -f%z "$f" 2>/dev/null || stat -c%s "$f")"
    else
      sz="$(wc -c < "$f" | tr -d ' ')"
    fi
    total=$((total + sz))
  done < <(find "$dir" \( -type f -o -type l \) -print0)
  printf '%s' "$total"
}

slice_dir_for_target() {
  local xcf="$1"
  local target="$2"
  case "$target" in
    aarch64-apple-ios-sim)
      if [[ -d "$xcf/ios-arm64-simulator" ]]; then
        printf '%s' "$xcf/ios-arm64-simulator"
      else
        find "$xcf" -mindepth 1 -maxdepth 1 -type d -name '*simulator*' | head -n 1 || true
      fi
      ;;
    aarch64-apple-ios)
      if [[ -d "$xcf/ios-arm64" ]]; then
        printf '%s' "$xcf/ios-arm64"
      else
        find "$xcf" -mindepth 1 -maxdepth 1 -type d -name 'ios-*' ! -name '*simulator*' | head -n 1 || true
      fi
      ;;
    aarch64-apple-darwin)
      if [[ -d "$xcf/macos-arm64" ]]; then
        printf '%s' "$xcf/macos-arm64"
      else
        find "$xcf" -mindepth 1 -maxdepth 1 -type d -name 'macos-*' | head -n 1 || true
      fi
      ;;
    x86_64-apple-darwin)
      if [[ -d "$xcf/macos-x86_64" ]]; then
        printf '%s' "$xcf/macos-x86_64"
      else
        find "$xcf" -mindepth 1 -maxdepth 1 -type d -name 'macos-*' | head -n 1 || true
      fi
      ;;
  esac
}

if [[ -n "$SIZE_JSON" || -n "$BUDGET_BYTES" ]]; then
  TOTAL_XCF_BYTES="$(dir_bytes "$STAGE_XCFRAMEWORK")"
  BUDGET_FAILED=0
  BUDGET_ERRORS=()
  SLICE_ENTRIES=""
  FIRST_ENTRY=1

  for target in "${TARGETS[@]}"; do
    ARCHIVE_PATH="$TARGET_BASE/$target/$PROFILE/libforma_uniffi.a"
    ARCHIVE_BYTES="$(wc -c < "$ARCHIVE_PATH" | tr -d ' ')"
    SLICE_DIR_PATH="$(slice_dir_for_target "$STAGE_XCFRAMEWORK" "$target")"
    if [[ -z "$SLICE_DIR_PATH" || ! -d "$SLICE_DIR_PATH" ]]; then
      echo "build-ios-xcframework: ERROR failed to locate XCFramework slice directory for target $target" >&2
      exit 1
    fi
    SLICE_DIR_NAME="$(basename "$SLICE_DIR_PATH")"
    FW_SLICE_BYTES="$(dir_bytes "$SLICE_DIR_PATH")"
    EXCEEDS="false"
    if [[ -n "$BUDGET_BYTES" ]]; then
      if [[ "$ARCHIVE_BYTES" -gt "$BUDGET_BYTES" || "$FW_SLICE_BYTES" -gt "$BUDGET_BYTES" ]]; then
        EXCEEDS="true"
        BUDGET_FAILED=1
        BUDGET_ERRORS+=("slice $target ($SLICE_DIR_NAME) exceeds budget: archive_bytes=$ARCHIVE_BYTES, framework_slice_bytes=$FW_SLICE_BYTES, budget_bytes=$BUDGET_BYTES")
      fi
    fi

    ESC_TARGET="$(json_escape "$target")"
    ESC_SLICE_DIR="$(json_escape "$SLICE_DIR_NAME")"
    ESC_ARCHIVE="$(json_escape "$ARCHIVE_PATH")"
    ENTRY="    {\"target\": \"$ESC_TARGET\", \"slice_dir\": \"$ESC_SLICE_DIR\", \"archive_path\": \"$ESC_ARCHIVE\", \"archive_bytes\": $ARCHIVE_BYTES, \"framework_slice_bytes\": $FW_SLICE_BYTES, \"exceeds_budget\": $EXCEEDS}"
    if [[ "$FIRST_ENTRY" -eq 1 ]]; then
      SLICE_ENTRIES="$ENTRY"
      FIRST_ENTRY=0
    else
      SLICE_ENTRIES="${SLICE_ENTRIES},"$'\n'"${ENTRY}"
    fi
  done

  if [[ -n "$SIZE_JSON" ]]; then
    mkdir -p "$(dirname "$SIZE_JSON")"
    JSON_BUDGET="null"
    if [[ -n "$BUDGET_BYTES" ]]; then
      JSON_BUDGET="$BUDGET_BYTES"
    fi
    JSON_PASSED="true"
    if [[ "$BUDGET_FAILED" -eq 1 ]]; then
      JSON_PASSED="false"
    fi
    ESC_PROFILE="$(json_escape "$PROFILE")"
    {
      printf '{\n'
      printf '  "profile": "%s",\n' "$ESC_PROFILE"
      printf '  "budget_bytes": %s,\n' "$JSON_BUDGET"
      printf '  "passed": %s,\n' "$JSON_PASSED"
      printf '  "total_xcframework_bytes": %s,\n' "$TOTAL_XCF_BYTES"
      printf '  "slices": [\n'
      printf '%s\n' "$SLICE_ENTRIES"
      printf '  ]\n'
      printf '}\n'
    } > "$SIZE_JSON"
    echo "build-ios-xcframework: size report written to $SIZE_JSON"
  fi

  if [[ "$BUDGET_FAILED" -eq 1 ]]; then
    for msg in "${BUDGET_ERRORS[@]}"; do
      echo "build-ios-xcframework: ERROR $msg" >&2
    done
    exit 1
  fi
fi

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
