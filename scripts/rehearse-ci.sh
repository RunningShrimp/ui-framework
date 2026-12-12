#!/usr/bin/env bash
# 在本地逐条复刻 .github/workflows/ci.yml 的门禁步骤(远端未配置 remote 时的替代证据)。
# 用法:scripts/rehearse-ci.sh [--with-cross] [--with-linux]
#   --with-cross  追加 scripts/cross-check.sh(windows-gnu + android 类型检查)
#   --with-linux  追加 podman rust:1.99-trixie 的 Linux 测试复刻
set -uo pipefail
cd "$(dirname "$0")/.."

WITH_CROSS=0
WITH_LINUX=0
for arg in "$@"; do
    case "$arg" in
        --with-cross) WITH_CROSS=1 ;;
        --with-linux) WITH_LINUX=1 ;;
        *) echo "unknown arg: $arg" >&2; exit 2 ;;
    esac
done

FAIL=0
step() {
    local name="$1"; shift
    echo "== $name"
    if "$@"; then
        echo "PASS $name"
    else
        echo "FAIL $name"
        FAIL=1
    fi
}

step "workflow yaml parses" bash -c '
ruby -ryaml -e "
  ci = YAML.load_file(%q(.github/workflows/ci.yml))
  e2e = YAML.load_file(%q(.github/workflows/e2e-cron.yml))
  raise %q(ci.yml missing jobs) unless ci[%q(jobs)].is_a?(Hash)
  raise %q(e2e-cron.yml missing jobs) unless e2e[%q(jobs)].is_a?(Hash)
  raise %q(ci.yml missing gates job) unless ci[%q(jobs)].key?(%q(gates))
  raise %q(ci.yml missing portable cross-check job) unless ci[%q(jobs)].key?(%q(portable-cross-check))
  puts %q(ci jobs: ) + ci[%q(jobs)].keys.join(%q(,))
"' 

step "fmt --all --check" cargo fmt --all --check
step "clippy -D warnings" cargo clippy --workspace --all-targets --all-features -- -D warnings
step "test workspace" cargo test --workspace
step "kernel LOC budget (<=15000)" bash -c '
  total=$(find crates/forma-kernel -name "*.rs" | xargs wc -l | tail -1 | awk "{print \$1}")
  echo "forma-kernel LOC: $total / 15000"
  [ "$total" -le 15000 ]
'
step "no_std build (kernel)" cargo build -p forma-kernel --no-default-features
step "wasm32 build (shell-web)" cargo build -p forma-shell-web --target wasm32-unknown-unknown

# 与 ci.yml gates job 同步的三条 CLI 门禁(PHASE-8-CI-GATE-M1)。
step "arch-lint" cargo run -q -p forma-cli -- arch-lint
step "agents budget" cargo run -q -p forma-cli -- agents --check
step "metrics report (informational)" cargo run -q -p forma-cli -- metrics report

# §8.3 Phase 3 红线入链(PHASE-8-REDLINE-CI-M2),与 ci.yml gates job 同步。
step "injection redline" cargo run -q -p forma-cli -- injection --check
step "checkpoint drill" bash -c '
  cargo run -q -p forma-cli -- checkpoint create --repo . --session ci-drill --step 0 >/dev/null
  cargo run -q -p forma-cli -- checkpoint list --repo . --session ci-drill >/dev/null
  cargo run -q -p forma-cli -- checkpoint restore --repo . --session ci-drill --step 0 >/dev/null
'

if [ "$WITH_CROSS" -eq 1 ]; then
    step "cross-check (windows-gnu + android)" bash scripts/cross-check.sh
fi
if [ "$WITH_LINUX" -eq 1 ]; then
    step "podman linux test replication" bash -c '
      podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie bash -c "
        rustup component add rustfmt clippy >/dev/null 2>&1
        cargo fmt --all --check
        cargo clippy --workspace --all-targets --all-features -- -D warnings
        cargo test --workspace
      "'
fi

if [ "$FAIL" -ne 0 ]; then
    echo "RESULT: FAIL"
    exit 1
fi
echo "RESULT: PASS (local rehearsal; remote Actions still unverified)"
