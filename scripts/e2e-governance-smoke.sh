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

SMOKE_OUT="$out" python3 - "$tmp" <<'PY'
import glob
import hashlib
import json
import os
import sys

audit_dir = sys.argv[1]
raw_lines = [line for line in os.environ["SMOKE_OUT"].splitlines() if line.strip()]
if len(raw_lines) < 3:
    raise SystemExit(f"FAIL: expected >=3 JSON-RPC responses, got {len(raw_lines)}")

seen_ids = set()
for idx, line in enumerate(raw_lines):
    msg = json.loads(line)
    if "error" in msg and msg["error"] is not None:
        raise SystemExit(f"FAIL: JSON-RPC line {idx} contains error: {msg['error']}")
    if "id" in msg:
        seen_ids.add(msg["id"])
for expected_id in (1, 2, 3):
    if expected_id not in seen_ids:
        raise SystemExit(f"FAIL: missing JSON-RPC response id={expected_id}")

segments = sorted(glob.glob(os.path.join(audit_dir, "audit-*.jsonl")))
if not segments:
    raise SystemExit("FAIL: no audit-*.jsonl segment files found")

GENESIS_HASH = "0" * 64
expected_seq = 0
expected_prev = GENESIS_HASH
records = 0

for seg in segments:
    with open(seg, "r", encoding="utf-8") as fh:
        for line_no, line in enumerate(fh, start=1):
            entry = json.loads(line)
            for key in ("actor", "session", "prev_hash", "record", "hash"):
                if key not in entry:
                    raise SystemExit(f"FAIL: {seg}:{line_no} missing field {key!r}")
            rec = entry["record"]
            for key in ("seq", "tick_ns", "tool", "risk", "verdict", "checkpoint", "params_digest"):
                if key not in rec:
                    raise SystemExit(f"FAIL: {seg}:{line_no} record missing field {key!r}")
            if rec["seq"] != expected_seq:
                raise SystemExit(
                    f"FAIL: {seg}:{line_no} seq={rec['seq']} expected={expected_seq}"
                )
            if entry["prev_hash"] != expected_prev:
                raise SystemExit(
                    f"FAIL: {seg}:{line_no} prev_hash={entry['prev_hash']} expected={expected_prev}"
                )
            canonical = {
                "actor": entry["actor"],
                "session": entry["session"],
                "prev_hash": entry["prev_hash"],
                "record": rec,
            }
            digest = hashlib.sha256(
                json.dumps(canonical, sort_keys=True, separators=(",", ":")).encode("utf-8")
            ).hexdigest()
            if digest != entry["hash"]:
                raise SystemExit(
                    f"FAIL: {seg}:{line_no} hash mismatch got={entry['hash']} computed={digest}"
                )
            expected_prev = entry["hash"]
            expected_seq += 1
            records += 1

if records < 1:
    raise SystemExit("FAIL: no audit records written")

print(f"e2e-governance-smoke: PASS (records={records}, segments={len(segments)}, chain=valid)")
PY
