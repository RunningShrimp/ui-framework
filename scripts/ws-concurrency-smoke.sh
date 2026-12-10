#!/usr/bin/env bash
# WebSocket 并发冒烟:启动宿主,并发跑 N 个客户端,断言每个客户端都完成
# 握手 → initialize → tools/list(9 工具) → 破坏性调用被治理门拒绝(-32000)。
#
# 用法:
#   scripts/ws-concurrency-smoke.sh [N]      # 默认 3 个并发客户端
# 环境:
#   FORMA_WS_PORT  宿主端口(默认 18097)
#
# 退出码:0 全部通过;1 有客户端失败/宿主未起来。
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

N="${1:-3}"
PORT="${FORMA_WS_PORT:-18097}"
BIN="$ROOT/target/debug/examples"
TMP="$(mktemp -d)"
HOST_LOG="$TMP/host.log"
HOST_PID=""

cleanup() {
    if [ -n "$HOST_PID" ] && kill -0 "$HOST_PID" 2>/dev/null; then
        kill "$HOST_PID" 2>/dev/null
        wait "$HOST_PID" 2>/dev/null
    fi
    rm -rf "$TMP"
}
trap cleanup EXIT

echo "== build examples =="
cargo build -q -p forma-ax --examples || { echo "FAIL: build"; exit 1; }

echo "== start host on :$PORT =="
FORMA_WS_PORT="$PORT" "$BIN/ws_host_demo" >"$HOST_LOG" 2>&1 &
HOST_PID=$!

# 用宿主日志判断就绪,避免探测连接被计入 accepted。
ready=0
for _ in $(seq 1 100); do
    if grep -q "listening on" "$HOST_LOG" 2>/dev/null; then ready=1; break; fi
    sleep 0.1
done
if [ "$ready" -ne 1 ]; then
    echo "FAIL: host not listening on :$PORT"
    sed 's/^/  host.log: /' "$HOST_LOG" | tail -5
    exit 1
fi

echo "== launch $N concurrent clients =="
pids=()
for i in $(seq 1 "$N"); do
    ( FORMA_WS_PORT="$PORT" "$BIN/ws_client_demo" >"$TMP/client-$i.log" 2>&1
      echo $? >"$TMP/client-$i.rc" ) &
    pids+=("$!")
done
for pid in "${pids[@]}"; do wait "$pid"; done

fails=0
for i in $(seq 1 "$N"); do
    rc="$(cat "$TMP/client-$i.rc" 2>/dev/null || echo 1)"
    log="$TMP/client-$i.log"
    if [ "$rc" -ne 0 ]; then
        echo "  client-$i: FAIL rc=$rc"; tail -3 "$log" | sed 's/^/    /'; fails=$((fails + 1)); continue
    fi
    if ! grep -q 'tools/list:' "$log"; then
        echo "  client-$i: FAIL missing tools/list"; fails=$((fails + 1)); continue
    fi
    if ! grep -q 'destructive call:.*-32000' "$log"; then
        echo "  client-$i: FAIL destructive call not rejected"; fails=$((fails + 1)); continue
    fi
    echo "  client-$i: PASS"
done

accepted="$(grep -c 'accepted' "$HOST_LOG" 2>/dev/null || true)"
if [ "$accepted" -lt "$N" ]; then
    echo "FAIL: host accepted $accepted/$N connections"
    fails=$((fails + 1))
fi

if [ "$fails" -ne 0 ]; then
    echo "RESULT: FAIL ($fails issue(s))"
    exit 1
fi
echo "RESULT: PASS ($N concurrent clients, host accepted $accepted)"
