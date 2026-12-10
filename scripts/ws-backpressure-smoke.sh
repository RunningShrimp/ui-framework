#!/usr/bin/env bash
# WS 背压冒烟:起宿主 → 慢读客户端灌入 >4 MiB 的单帧 → 断言宿主回 Close(1009) 并断开。
#
# 用法:bash scripts/ws-backpressure-smoke.sh
# 端口:FORMA_WS_PORT(默认 18114)。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

PORT="${FORMA_WS_PORT:-18114}"
export FORMA_WS_PORT="$PORT"
LOG="$(mktemp -t forma-ws-backpressure.XXXXXX.log)"

cleanup() {
  if [[ -n "${HOST_PID:-}" ]] && kill -0 "$HOST_PID" 2>/dev/null; then
    kill "$HOST_PID" 2>/dev/null || true
    wait "$HOST_PID" 2>/dev/null || true
  fi
  rm -f "$LOG"
}
trap cleanup EXIT

echo "[backpressure] building examples..."
cargo build -q -p forma-ax --examples

./target/debug/examples/ws_host_demo >"$LOG" 2>&1 &
HOST_PID=$!

# 宿主日志出现 listening on 才算就绪(避免探测连接改变行为)。
for _ in $(seq 1 100); do
  if grep -q "listening on" "$LOG" 2>/dev/null; then
    break
  fi
  if ! kill -0 "$HOST_PID" 2>/dev/null; then
    echo "[backpressure] host exited early:"
    cat "$LOG"
    exit 1
  fi
  sleep 0.1
done
if ! grep -q "listening on" "$LOG" 2>/dev/null; then
  echo "[backpressure] host not ready in 10s:"
  cat "$LOG"
  exit 1
fi

echo "[backpressure] host ready on :$PORT, sending oversized frame..."
if ./target/debug/examples/ws_backpressure_client; then
  CLIENT_RC=0
else
  CLIENT_RC=$?
fi

if ! grep -q "MAX_BUFFERED_BYTES\|关闭连接" "$LOG"; then
  echo "[backpressure] host log missing backpressure evidence:"
  cat "$LOG"
  exit 1
fi

if [[ "$CLIENT_RC" -ne 0 ]]; then
  echo "[backpressure] FAIL (client exit $CLIENT_RC); host log:"
  cat "$LOG"
  exit "$CLIENT_RC"
fi

echo "[backpressure] PASS"
