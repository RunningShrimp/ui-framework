#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

PROFILE="release"
CARGO_FLAG="--release"
if [[ "${1:-}" == "--debug" ]]; then
    PROFILE="debug"
    CARGO_FLAG=""
fi

case "$(uname -s)" in
    Darwin) LIB_EXT="dylib" ;;
    Linux)  LIB_EXT="so" ;;
    *)
        echo "Unsupported OS: $(uname -s)" >&2
        exit 1
        ;;
esac

MANIFEST="$ROOT/bindings/forma-uniffi/Cargo.toml"
TARGET_BASE="${CARGO_TARGET_DIR:-$ROOT/bindings/forma-uniffi/target}"
LIB_PATH="$TARGET_BASE/$PROFILE/libforma_uniffi.$LIB_EXT"
OUT_BASE="$ROOT/bindings/forma-uniffi/generated"

echo "==> Building forma-uniffi ($PROFILE)..."
if [[ -n "$CARGO_FLAG" ]]; then
    cargo build --manifest-path "$MANIFEST" "$CARGO_FLAG"
else
    cargo build --manifest-path "$MANIFEST"
fi

if [[ ! -f "$LIB_PATH" ]]; then
    echo "Expected library not found: $LIB_PATH" >&2
    exit 1
fi

rm -rf "$OUT_BASE"
mkdir -p "$OUT_BASE/swift" "$OUT_BASE/kotlin" "$OUT_BASE/python"

for lang in swift kotlin python; do
    echo "==> Generating $lang bindings..."
    cargo run -q --manifest-path "$MANIFEST" --features cli --bin uniffi-bindgen -- \
        generate \
        --library "$LIB_PATH" \
        --language "$lang" \
        --out-dir "$OUT_BASE/$lang"
done

ln -sf "$LIB_PATH" "$OUT_BASE/python/libforma_uniffi.$LIB_EXT"

echo "==> Generated bindings under $OUT_BASE"
find "$OUT_BASE" -type f | sort
