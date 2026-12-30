#!/usr/bin/env bash
# G2 可复现构建校验(验收计划 §4 G2/§11)。
# 用法:scripts/reproducible-build.sh <crate> [额外 cargo 参数...]
#   例:scripts/reproducible-build.sh forma-kernel
# 纪律:--locked 固定依赖图;CARGO_INCREMENTAL=0;SOURCE_DATE_EPOCH 归一;
#       两个独立 target 目录各构建一次,crate 自身产物(.rlib 与二进制,若产出)
#       哈希必须一致——任一差异或无产物即 exit 1。
set -euo pipefail
cd "$(dirname "$0")/.."

CRATE="${1:?usage: scripts/reproducible-build.sh <crate> [extra cargo args...]}"
shift

WORK="$(mktemp -d)"
TARGET1="$WORK/build1"
TARGET2="$WORK/build2"
trap 'rm -rf "$WORK"' EXIT

export CARGO_INCREMENTAL=0
export SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-0}"

if command -v sha256sum >/dev/null 2>&1; then
    HASH_TOOL="sha256sum"
elif command -v shasum >/dev/null 2>&1; then
    HASH_TOOL="shasum -a 256"
else
    echo "reproducible-build: no sha256 tool found (sha256sum/shasum)" >&2
    exit 1
fi

echo "reproducible-build: $CRATE pass 1/2"
cargo build --locked -p "$CRATE" "$@" --target-dir "$TARGET1" >/dev/null
echo "reproducible-build: $CRATE pass 2/2"
cargo build --locked -p "$CRATE" "$@" --target-dir "$TARGET2" >/dev/null

slug="${CRATE//-/_}"
collect() {
    local root="$1"
    local files
    files="$(find "$root" -type f -name "lib${slug}-*.rlib" 2>/dev/null | sort || true)"
    if [ -n "$files" ]; then
        printf '%s\n' "$files" | xargs $HASH_TOOL | awk '{print $1}'
    fi
    if [ -f "$root/debug/$CRATE" ]; then
        $HASH_TOOL "$root/debug/$CRATE" | awk '{print $1}'
    fi
}

H1="$(collect "$TARGET1")"
H2="$(collect "$TARGET2")"

if [ -z "$H1" ]; then
    echo "reproducible-build: FAIL (no artifacts found for $CRATE)" >&2
    exit 1
fi

if [ "$H1" = "$H2" ]; then
    echo "reproducible-build: PASS ($CRATE: $(printf '%s\n' "$H1" | wc -l | tr -d ' ') artifacts, hashes identical)"
    exit 0
fi

echo "reproducible-build: FAIL ($CRATE: two builds produced different hashes)" >&2
diff <(printf '%s\n' "$H1") <(printf '%s\n' "$H2") >&2 || true
exit 1
