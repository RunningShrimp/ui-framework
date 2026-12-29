#!/usr/bin/env bash
# Local verification gate (`SPEC-01`).
# Usage: scripts/gate.sh [--with-wasm] [--with-linux]
set -euo pipefail
cd "$(dirname "$0")/.."

WITH_WASM=0
WITH_LINUX=0
for arg in "$@"; do
    case "$arg" in
        --with-wasm) WITH_WASM=1 ;;
        --with-linux) WITH_LINUX=1 ;;
        *) echo "unknown arg: $arg" >&2; exit 2 ;;
    esac
done

step() {
    local name="$1"; shift
    echo "== $name"
    "$@"
    echo "PASS $name"
}

step "fmt --all --check" cargo fmt --all --check
step "clippy -D warnings" cargo clippy --workspace --all-targets --all-features -- -D warnings
step "test workspace" cargo test --workspace
step "agents budget" bash -c 'test $(wc -m < AGENTS.md) -le 3000'
step "cli help" cargo run -q -p forma-cli -- --help
step "arch-lint" cargo run -q -p forma-cli -- arch-lint
step "codegen-ir --check" cargo run -q -p forma-cli -- codegen-ir --check
step "no_std kernel" cargo build -p forma-kernel --no-default-features
step "gpu check (forma-render)" cargo check -p forma-render --features gpu
step "gpu tests (forma-render)" cargo test -p forma-render --features gpu
step "g2 reproducible build" bash scripts/reproducible-build.sh forma-kernel
step "governance audit smoke" bash scripts/e2e-governance-smoke.sh

if [ "$WITH_WASM" -eq 1 ]; then
    step "wasm32 build (forma-platform)" cargo build -p forma-platform --target wasm32-unknown-unknown
fi
if [ "$WITH_LINUX" -eq 1 ]; then
    step "podman linux cross-check" bash -c '
      podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie bash -c "
        rustup component add rustfmt clippy >/dev/null 2>&1
        cargo fmt --all --check
        cargo clippy --workspace --all-targets --all-features -- -D warnings
        cargo test --workspace
      "'
fi

echo "RESULT: PASS"
