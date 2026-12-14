#!/usr/bin/env bash
# E7 K10:PR 级治理冒烟——一步覆盖 K7(治理门)+K9(审计台账)+CLI 面。
# 形态:mcp serve(stdio, sandbox 档)喂 initialize/tools/list/tools/call,
# 断言三响应齐备;再 audit-verify 校验落盘 JSONL 哈希链(audit-*.jsonl)。
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$REPO_ROOT"

tmp="$(mktemp -d /tmp/forma-governance-smoke.XXXXXX)"
trap 'rm -rf "$tmp"' EXIT

# K7/K9:治理会话(sandbox 全集,profile 走 GovernedSession)逐行应答,
# tools/call 后按水位增量密封进 audit-*.jsonl(SHA-256 哈希链)。
out=$(printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"forma/inspect_tree","arguments":{}}}' \
  | cargo run -q -p forma-cli -- mcp serve --transport stdio --profile sandbox --audit-dir "$tmp")

echo "$out" | grep -q '"id":1' || { echo "FAIL: initialize not answered" >&2; exit 1; }
echo "$out" | grep -q "forma/inspect_tree" || { echo "FAIL: tools/list missing inspect_tree" >&2; exit 1; }
echo "$out" | grep -q '"id":3' || { echo "FAIL: tools/call not answered" >&2; exit 1; }

# K9:至少一条审计记录落盘。
records=$(cat "$tmp"/audit-*.jsonl 2>/dev/null | wc -l | tr -d " ")
[ "$records" -ge 1 ] || { echo "FAIL: no audit records written" >&2; exit 1; }

# K9:读侧校验哈希链(段内 + 跨段 prev_hash/seq 连续)。
cargo run -q -p forma-cli -- audit-verify --dir "$tmp" | tee /dev/stderr | grep -q "chain intact"

echo "e2e-governance-smoke: PASS (records=$records)"
