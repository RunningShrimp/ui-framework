#!/usr/bin/env bash
# HCE 双周周期本地实跑(与 .github/workflows/hce-cron.yml 同序;PHASE-8-HCE-CRON-RUN-M1)。
# 用法:scripts/hce-cron-run.sh   (在仓库根执行)
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"
LATEST=".forma/metrics/bench-run-latest.json"

echo "[1/5] baseline preserve"
BASELINE=""
if [ -f "$LATEST" ]; then
  BASELINE="/tmp/hce-baseline-$(date +%s).json"
  cp "$LATEST" "$BASELINE"
  echo "  saved: $BASELINE"
else
  echo "  no previous snapshot, first cycle: regression gate skipped"
fi

echo "[2/5] bench-suite --run"
cargo run -q -p forma-cli -- bench-suite --run

if [ -n "$BASELINE" ]; then
  echo "[3/5] metrics regress (ratchet vs previous cycle)"
  cargo run -q -p forma-cli -- metrics regress \
    --baseline "$BASELINE" --candidate "$LATEST"
else
  echo "[3/5] skipped (first cycle)"
fi

echo "[4/5] metrics evidence --check (informational)"
cargo run -q -p forma-cli -- metrics evidence --check || true

echo "[5/5] archive this cycle's snapshot"
mkdir -p .forma/metrics/history
cp "$LATEST" ".forma/metrics/history/bench-run-$(date +%s).json"
echo "hce-cron-run: PASS"
