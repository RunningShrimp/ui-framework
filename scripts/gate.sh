#!/usr/bin/env bash
# 一键本地全绿门禁(PHASE-8-GATE-SH-M1,AGENTS.md §1 Verify & Converge)。
# 用法:scripts/gate.sh [--with-wasm] [--with-linux]
#   --with-wasm  追加 wasm32 forma-shell-web 构建
#   --with-linux 追加 podman rust:1.99-trixie 交叉验证(慢)
# 任一步失败立即退出非零;promote 不在链内(棘轮由开发者显式决策)。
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
step "arch-lint" cargo run -q -p forma-cli -- arch-lint
step "g3 platform bindings" cargo run -q -p forma-cli -- verify --platform all
step "g2 reproducible build" bash scripts/reproducible-build.sh forma-kernel
# E8:验证工具链——a11y 结构快照与冻结基线对拍(结构等价,架构无关)。
step "snapshot a11y" cargo run -q -p forma-cli -- snapshot-a11y --expect .forma/snapshot-a11y-baseline.json
step "agents budget" cargo run -q -p forma-cli -- agents --check
step "check --fast" cargo run -q -p forma-cli -- check --fast
step "metrics report" cargo run -q -p forma-cli -- metrics report

# §8.3 Phase 3 红线入链(PHASE-8-REDLINE-CI-M2):确定性套件,可阻断。
step "injection redline" cargo run -q -p forma-cli -- injection --check
# E6-F2:检查点已锚定跟踪态快照,但脏树仍显式跳过演练,留痕告警。
DRILL_DIRTY=$(git status --porcelain --untracked-files=no | head -n 1)
if [ -n "$DRILL_DIRTY" ]; then
    echo "[gate] checkpoint drill skipped: dirty tracked tree detected" >&2
else
    step "checkpoint drill" bash -c '
      cargo run -q -p forma-cli -- checkpoint create --repo . --session ci-drill --step 0 >/dev/null
      cargo run -q -p forma-cli -- checkpoint list --repo . --session ci-drill >/dev/null
      cargo run -q -p forma-cli -- checkpoint restore --repo . --session ci-drill --step 0 >/dev/null
    '
fi

if [ "$WITH_WASM" -eq 1 ]; then
    step "wasm32 build (shell-web)" cargo build -p forma-shell-web --target wasm32-unknown-unknown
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
