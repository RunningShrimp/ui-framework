#!/usr/bin/env bash
# 3-leg MCP governance smoke:
#   Leg A: `forma mcp serve --transport stdio --profile sandbox` (dynamic @eN lookup, real
#          checked -> unchecked mutation, closed-fail invoke_agent_action, SHA-256 audit chain)
#   Leg B: `forma mcp serve --transport http` (Bearer 401 gate, live GET /events SSE push,
#          SHA-256 audit chain)
#   Leg C: `cargo test -p forma-ax --test governance_e2e` (real HitlLedger::redeem single-use
#          ticket + Agent confirm reject + replay reject, A2UI sandbox, deterministic 30 Hz SSE,
#          AuditJournal verify_dir + tamper detection)
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$REPO_ROOT"

tmp_stdio="$(mktemp -d /tmp/forma-governance-stdio.XXXXXX)"
tmp_http="$(mktemp -d /tmp/forma-governance-http.XXXXXX)"
http_pid=""
cleanup() {
  if [[ -n "$http_pid" ]] && kill -0 "$http_pid" 2>/dev/null; then
    kill "$http_pid" 2>/dev/null || true
    wait "$http_pid" 2>/dev/null || true
  fi
  rm -rf "$tmp_stdio" "$tmp_http"
}
trap cleanup EXIT

# Build once so Leg A/B launch promptly and deterministically.
cargo build -q -p forma-cli
FORMA_BIN="$REPO_ROOT/target/debug/forma"

# ---------------------------------------------------------------------------
# Leg A: stdio sandbox — mutate story-option checked -> unchecked + closed-fail action
# ---------------------------------------------------------------------------
python3 - "$FORMA_BIN" "$tmp_stdio" <<'PY'
import glob
import hashlib
import json
import os
import re
import subprocess
import sys

forma_bin, audit_dir = sys.argv[1], sys.argv[2]

def verify_audit_chain(directory, required_verdicts=None):
    segments = sorted(glob.glob(os.path.join(directory, "audit-*.jsonl")))
    if not segments:
        raise SystemExit(f"FAIL: no audit-*.jsonl segment files found in {directory}")
    expected_seq = 0
    expected_prev = "0" * 64
    records = 0
    seen = {}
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
                    raise SystemExit(f"FAIL: {seg}:{line_no} seq={rec['seq']} expected={expected_seq}")
                if entry["prev_hash"] != expected_prev:
                    raise SystemExit(f"FAIL: {seg}:{line_no} prev_hash mismatch")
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
                    raise SystemExit(f"FAIL: {seg}:{line_no} hash mismatch")
                expected_prev = entry["hash"]
                expected_seq += 1
                records += 1
                seen.setdefault(rec["tool"], set()).add(rec["verdict"])
    if required_verdicts:
        for tool, verdict in required_verdicts:
            if verdict not in seen.get(tool, set()):
                raise SystemExit(f"FAIL: expected audit ({tool}, {verdict}) in {seen}")
    return records, len(segments)

proc = subprocess.Popen(
    [forma_bin, "mcp", "serve", "--transport", "stdio", "--profile", "sandbox", "--audit-dir", audit_dir],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    stderr=subprocess.PIPE,
    text=True,
)

def rpc(msg):
    proc.stdin.write(json.dumps(msg) + "\n")
    proc.stdin.flush()
    line = proc.stdout.readline()
    if not line:
        stderr = proc.stderr.read()
        raise SystemExit(f"FAIL: EOF from stdio MCP server (stderr={stderr})")
    return json.loads(line)

r1 = rpc({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})
if r1.get("id") != 1 or r1.get("error") is not None:
    raise SystemExit(f"FAIL: initialize failed: {r1}")

r2 = rpc({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
tool_names = {t["name"] for t in r2.get("result", {}).get("tools", [])}
for required in (
    "forma/inspect_tree",
    "forma/patch_nodes",
    "forma/invoke_agent_action",
    "forma/escalate_to_human",
    "forma/audit_ergonomics",
):
    if required not in tool_names:
        raise SystemExit(f"FAIL: tools/list missing {required}: {sorted(tool_names)}")

def extract_untrusted_text(rpc_resp):
    content = rpc_resp.get("result", {}).get("content", [])
    if not content:
        return json.dumps(rpc_resp.get("result", {}), ensure_ascii=False)
    payload = json.loads(content[0].get("text", "{}"))
    return payload.get("untrusted_text", json.dumps(payload, ensure_ascii=False))

r3 = rpc({
    "jsonrpc": "2.0", "id": 3, "method": "tools/call",
    "params": {"name": "forma/inspect_tree", "arguments": {}},
})
tree_before = extract_untrusted_text(r3)
m = re.search(r'"(@e\d+)":\s*\{[^}]*story-option[^}]*\}', tree_before)
if not m:
    raise SystemExit(f"FAIL: could not locate story-option @eN in inspect_tree: {tree_before}")
option_eid = m.group(1)
option_line_before = m.group(0)
if "checked: true" not in option_line_before:
    raise SystemExit(f"FAIL: expected story-option to start checked: true, got {option_line_before}")

r4 = rpc({
    "jsonrpc": "2.0", "id": 4, "method": "tools/call",
    "params": {
        "name": "forma/patch_nodes",
        "arguments": {"patches": [{"target": option_eid, "state": "unchecked"}]},
    },
})
patch_text = json.dumps(r4.get("result", {}), ensure_ascii=False)
if r4.get("error") is not None or r4.get("result", {}).get("isError") is True:
    raise SystemExit(f"FAIL: patch_nodes failed: {r4}")
if '"applied": 1' not in patch_text and '"applied":1' not in patch_text and '\\"applied\\":1' not in patch_text and '\\"applied\\": 1' not in patch_text:
    raise SystemExit(f"FAIL: patch_nodes did not report applied=1: {patch_text}")

r5 = rpc({
    "jsonrpc": "2.0", "id": 5, "method": "tools/call",
    "params": {"name": "forma/inspect_tree", "arguments": {}},
})
tree_after = extract_untrusted_text(r5)
m_after = re.search(r'"' + re.escape(option_eid) + r'":\s*\{[^}]*\}', tree_after)
if not m_after:
    raise SystemExit(f"FAIL: could not re-read {option_eid} after patch: {tree_after}")
if "checked: true" in m_after.group(0):
    raise SystemExit(f"FAIL: {option_eid} remained checked: true after unchecked patch: {m_after.group(0)}")

r6 = rpc({
    "jsonrpc": "2.0", "id": 6, "method": "tools/call",
    "params": {
        "name": "forma/invoke_agent_action",
        "arguments": {"action": "unregistered_destructive_op", "payload": {}},
    },
})
is_closed_fail = r6.get("error") is not None or r6.get("result", {}).get("isError") is True
if not is_closed_fail:
    raise SystemExit(f"FAIL: unregistered invoke_agent_action must fail closed: {r6}")

proc.stdin.close()
proc.wait(timeout=5)

records, segments = verify_audit_chain(
    audit_dir,
    required_verdicts=[
        ("forma/patch_nodes", "allowed"),
        ("forma/invoke_agent_action", "blocked"),
    ],
)
if records < 4:
    raise SystemExit(f"FAIL: expected >=4 stdio audit records, got {records}")
print(f"e2e-governance-smoke [Leg A stdio]: PASS (eid={option_eid}, records={records}, segments={segments}, chain=valid)")
PY

# ---------------------------------------------------------------------------
# Leg B: HTTP + Bearer 401 + live GET /events SSE push + audit chain
# ---------------------------------------------------------------------------
FREE_PORT="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()')"
export FORMA_SMOKE_TOKEN="w41-smoke-token-$$"
"$FORMA_BIN" mcp serve \
  --transport http \
  --http "127.0.0.1:$FREE_PORT" \
  --token-env FORMA_SMOKE_TOKEN \
  --profile sandbox \
  --audit-dir "$tmp_http" >"$tmp_http/server.log" 2>&1 &
http_pid=$!

python3 - "$FREE_PORT" "$FORMA_SMOKE_TOKEN" "$tmp_http" <<'PY'
import glob
import hashlib
import http.client
import json
import os
import re
import select
import socket
import sys
import time

port = int(sys.argv[1])
token = sys.argv[2]
audit_dir = sys.argv[3]
host = f"127.0.0.1:{port}"

# Wait for listener readiness.
deadline = time.monotonic() + 5.0
while True:
    try:
        probe = socket.create_connection(("127.0.0.1", port), timeout=0.2)
        probe.close()
        break
    except OSError:
        if time.monotonic() >= deadline:
            raise SystemExit("FAIL: HTTP MCP server did not start in time")
        time.sleep(0.05)

# Unauthenticated GET /events must return 401.
conn = http.client.HTTPConnection("127.0.0.1", port, timeout=2.0)
conn.request("GET", "/events", headers={"Host": host, "Accept": "text/event-stream"})
resp = conn.getresponse()
_ = resp.read()
if resp.status != 401:
    raise SystemExit(f"FAIL: unauthenticated GET /events returned {resp.status}, expected 401")
conn.close()

# Authenticated GET /events SSE stream.
sse = socket.create_connection(("127.0.0.1", port), timeout=3.0)
sse.sendall(
    f"GET /events HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nAccept: text/event-stream\r\n\r\n".encode("utf-8")
)
hdr = b""
while b"\r\n\r\n" not in hdr:
    chunk = sse.recv(4096)
    if not chunk:
        raise SystemExit("FAIL: SSE stream closed before headers")
    hdr += chunk
hdr_text = hdr.split(b"\r\n\r\n", 1)[0].decode("utf-8", errors="replace")
if not hdr_text.startswith("HTTP/1.1 200") or "text/event-stream" not in hdr_text:
    raise SystemExit(f"FAIL: unexpected SSE headers: {hdr_text}")
sse_buf = hdr.split(b"\r\n\r\n", 1)[1]

def post_rpc(msg):
    body = json.dumps(msg).encode("utf-8")
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=3.0)
    c.request(
        "POST",
        "/mcp",
        body=body,
        headers={
            "Host": host,
            "Authorization": f"Bearer {token}",
            "Content-Type": "application/json",
            "Content-Length": str(len(body)),
        },
    )
    r = c.getresponse()
    data = r.read().decode("utf-8")
    c.close()
    if r.status != 200:
        raise SystemExit(f"FAIL: POST /mcp returned {r.status}: {data}")
    return json.loads(data)

post_rpc({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})
r_tree = post_rpc({
    "jsonrpc": "2.0", "id": 2, "method": "tools/call",
    "params": {"name": "forma/inspect_tree", "arguments": {}},
})
content = r_tree.get("result", {}).get("content", [])
tree_text = json.loads(content[0]["text"]).get("untrusted_text", "") if content else json.dumps(r_tree.get("result", {}), ensure_ascii=False)
m = re.search(r'"(@e\d+)":\s*\{[^}]*story-option[^}]*\}', tree_text)
if not m:
    raise SystemExit(f"FAIL: HTTP inspect_tree missing story-option: {tree_text}")
option_eid = m.group(1)

post_rpc({
    "jsonrpc": "2.0", "id": 3, "method": "tools/call",
    "params": {
        "name": "forma/patch_nodes",
        "arguments": {"patches": [{"target": option_eid, "state": "unchecked"}]},
    },
})

sse.setblocking(False)
sse_deadline = time.monotonic() + 3.0
while b"event: semantics_diff" not in sse_buf and time.monotonic() < sse_deadline:
    ready, _, _ = select.select([sse], [], [], 0.1)
    if ready:
        try:
            chunk = sse.recv(4096)
            if not chunk:
                break
            sse_buf += chunk
        except BlockingIOError:
            pass
sse.close()

sse_text = sse_buf.decode("utf-8", errors="replace")
if "event: semantics_diff" not in sse_text or option_eid not in sse_text:
    raise SystemExit(f"FAIL: SSE stream missing semantics_diff for {option_eid}: {sse_text!r}")

segments = sorted(glob.glob(os.path.join(audit_dir, "audit-*.jsonl")))
if not segments:
    raise SystemExit("FAIL: no HTTP audit-*.jsonl segment files found")
expected_seq = 0
expected_prev = "0" * 64
records = 0
for seg in segments:
    with open(seg, "r", encoding="utf-8") as fh:
        for line in fh:
            entry = json.loads(line)
            rec = entry["record"]
            if rec["seq"] != expected_seq or entry["prev_hash"] != expected_prev:
                raise SystemExit("FAIL: HTTP audit chain broken")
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
                raise SystemExit("FAIL: HTTP audit hash mismatch")
            expected_prev = entry["hash"]
            expected_seq += 1
            records += 1
if records < 2:
    raise SystemExit(f"FAIL: expected >=2 HTTP audit records, got {records}")
print(f"e2e-governance-smoke [Leg B http+sse]: PASS (eid={option_eid}, records={records}, segments={len(segments)}, chain=valid)")
PY

# ---------------------------------------------------------------------------
# Leg C: HITL single-use redeem + replay reject + A2UI sandbox + 30 Hz SSE + verify_dir
# ---------------------------------------------------------------------------
cargo test -q -p forma-ax --test governance_e2e -- --nocapture
echo "e2e-governance-smoke: PASS (all 3 legs green)"
