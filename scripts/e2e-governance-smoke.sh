#!/usr/bin/env bash
# PR-level MCP governance smoke: exercises `forma mcp serve` (stdio, sandbox profile)
# and verifies audit JSONL output is recorded on disk.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$REPO_ROOT"

tmp="$(mktemp -d /tmp/forma-governance-smoke.XXXXXX)"
trap 'rm -rf "$tmp"' EXIT

out=$(printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"forma/inspect_tree","arguments":{}}}' \
  | cargo run -q -p forma-cli -- mcp serve --transport stdio --profile sandbox --audit-dir "$tmp")

echo "$out" | grep -q '"id":1' || { echo "FAIL: initialize not answered" >&2; exit 1; }
echo "$out" | grep -q "forma/inspect_tree" || { echo "FAIL: tools/list missing inspect_tree" >&2; exit 1; }
echo "$out" | grep -q '"id":3' || { echo "FAIL: tools/call not answered" >&2; exit 1; }

records=$(cat "$tmp"/audit-*.jsonl 2>/dev/null | wc -l | tr -d " ")
[ "$records" -ge 1 ] || { echo "FAIL: no audit records written" >&2; exit 1; }

echo "e2e-governance-smoke: PASS (records=$records)"
