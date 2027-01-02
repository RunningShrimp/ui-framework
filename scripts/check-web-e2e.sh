#!/usr/bin/env bash
# Wave 38 WP5 / Wave 47 Task 1 (SPEC-V5-06-R1, ADR-026):
# Reproducible Web WASM size JSON report & dual budget gates (web-slim <= 1,192,755 B,
# full demo <= 1,258,291 B under wasm-opt -O1 + gzip-9), mandatory COOP/COEP + Worker CDP E2E,
# SceneDirect zero-CpuPixels-upload assertions, and forma-ts test gate.
#
# Preconditions: wasm32-unknown-unknown Rust target, wasm-bindgen, wasm-opt (PATH or Homebrew),
# python3, node >= 22, npm, and Chrome/Chromium (CHROME_BIN or standard path).

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$SCRIPT_DIR/.." && pwd)
TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
MAX_GZ_BYTES=1258291 # 1.2 MiB full Workbench demo ceiling (ADR-026: NEVER loosened)
INTERNAL_FULL_DEMO_GZ_BYTES=1228800 # Wave 49 internal gate (>= 29,491 B / 28.80 KiB headroom; 30 KiB ref 1,227,571 B)
TARGET_HEADROOM_GZ_BYTES=1192755 # >= 64 KiB headroom below 1.2 MiB for web-slim core runtime
SIZE_REPORT_PATH="${WASM_SIZE_REPORT_PATH:-$TARGET_DIR/wasm-size-report.json}"

WORK=$(mktemp -d "${TMPDIR:-/tmp}/forma-web-e2e.XXXXXX")
SERVER_PID=""
COOP_SERVER_PID=""
CHROME_PID=""

step() { echo "[web-e2e] $*"; }
die() { echo "[web-e2e] FAIL: $*" >&2; exit 1; }

stop_chrome() {
  if [[ -n "$CHROME_PID" ]]; then
    kill "$CHROME_PID" >/dev/null 2>&1 || true
    wait "$CHROME_PID" 2>/dev/null || true
    CHROME_PID=""
  fi
}

stop_servers() {
  if [[ -n "$SERVER_PID" ]]; then
    kill "$SERVER_PID" >/dev/null 2>&1 || true
    wait "$SERVER_PID" 2>/dev/null || true
    SERVER_PID=""
  fi
  if [[ -n "$COOP_SERVER_PID" ]]; then
    kill "$COOP_SERVER_PID" >/dev/null 2>&1 || true
    wait "$COOP_SERVER_PID" 2>/dev/null || true
    COOP_SERVER_PID=""
  fi
}

cleanup() {
  local status=$?
  stop_chrome
  stop_servers
  if [[ "$status" -ne 0 && -f "$WORK/chrome.log" ]]; then
    echo "--- chrome.log ---" >&2
    tail -n 60 "$WORK/chrome.log" >&2 || true
  fi
  rm -rf "$WORK"
}

alloc_port() {
  python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()'
}

wait_for_url() {
  local url="$1"
  local label="$2"
  python3 - "$url" "$label" <<'PY'
import sys, time, urllib.request
url, label = sys.argv[1], sys.argv[2]
for _ in range(100):
    try:
        with urllib.request.urlopen(url, timeout=1) as resp:
            if resp.status == 200:
                sys.exit(0)
    except Exception:
        time.sleep(0.1)
sys.stderr.write(f"timed out waiting for {label}: {url}\n")
sys.exit(1)
PY
}

launch_chrome() {
  local profile_dir="$1"
  local cdp_port="$2"
  shift 2
  mkdir -p "$profile_dir"
  "$CHROME" \
    --headless=new \
    --no-sandbox \
    --no-first-run \
    --no-default-browser-check \
    --disable-background-networking \
    --user-data-dir="$profile_dir" \
    --remote-debugging-address=127.0.0.1 \
    --remote-debugging-port="$cdp_port" \
    "$@" \
    about:blank >"$WORK/chrome.log" 2>&1 &
  CHROME_PID=$!
  wait_for_url "http://127.0.0.1:${cdp_port}/json/version" "Chrome CDP (${cdp_port})"
}

run_wasm_opt_o1() {
  local in_wasm="$1"
  local out_wasm="$2"
  "$WASM_OPT" -O1 \
    --converge \
    --low-memory-unused \
    --strip-debug \
    --strip-producers \
    --enable-bulk-memory-opt \
    --enable-nontrapping-float-to-int \
    --enable-sign-ext \
    --enable-mutable-globals \
    --enable-reference-types \
    --enable-multivalue \
    -o "$out_wasm" \
    "$in_wasm"
}

trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# ── Resolve required host tools ──
WASM_BINDGEN=$(command -v wasm-bindgen || true)
[[ -n "$WASM_BINDGEN" ]] || die "wasm-bindgen not found in PATH"

WASM_OPT=$(command -v wasm-opt || true)
if [[ -z "$WASM_OPT" && -x /opt/homebrew/bin/wasm-opt ]]; then
  WASM_OPT=/opt/homebrew/bin/wasm-opt
fi
[[ -n "$WASM_OPT" ]] || die "wasm-opt not found in PATH or /opt/homebrew/bin/wasm-opt"

CHROME="${CHROME_BIN:-}"
if [[ -z "$CHROME" ]]; then
  for candidate in \
    google-chrome \
    chromium \
    chromium-browser \
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
    "/Applications/Chromium.app/Contents/MacOS/Chromium"; do
    if [[ -x "$candidate" ]]; then
      CHROME="$candidate"
      break
    elif command -v "$candidate" >/dev/null 2>&1; then
      CHROME=$(command -v "$candidate")
      break
    fi
  done
fi
[[ -n "$CHROME" ]] || die "Chrome/Chromium not found (set CHROME_BIN)"

command -v jq >/dev/null 2>&1 || die "jq not found"
command -v python3 >/dev/null 2>&1 || die "python3 not found"
command -v node >/dev/null 2>&1 || die "node not found"
command -v npm >/dev/null 2>&1 || die "npm not found"

cd "$REPO_ROOT"

# ── 1. Verify reachable wasm32 feature graphs exclude forbidden crates & embedded font features ──
step "1/6 check wasm32 feature graphs exclude png, forma-syntax, embedded-latin-font, embedded-cjk-font"
FULL_FEAT_TREE=$(cargo tree --locked -p forma-shell-web-demo --target wasm32-unknown-unknown -e normal,build,features --prefix none --format '{p} {f}' | sort -u)
for forbidden in png forma-syntax; do
  if printf '%s\n' "$FULL_FEAT_TREE" | grep -q "^${forbidden} v"; then
    die "forbidden crate reachable in full_demo wasm32 graph: $forbidden"
  fi
done
for forbidden_feat in embedded-latin-font embedded-cjk-font; do
  if printf '%s\n' "$FULL_FEAT_TREE" | grep -qE "(^|[, ])${forbidden_feat}([, ]|$)"; then
    die "forbidden embedded font feature enabled in full_demo wasm32 graph: $forbidden_feat"
  fi
done
FULL_CRATES=$(printf '%s\n' "$FULL_FEAT_TREE" | wc -l | tr -d ' ')

SLIM_FEAT_TREE=$(cargo tree --locked -p forma-shell-web-demo --no-default-features --features web-slim-probe --target wasm32-unknown-unknown -e normal,build,features --prefix none --format '{p} {f}' | sort -u)
for forbidden in png forma-syntax forma-workbench serde_json; do
  if printf '%s\n' "$SLIM_FEAT_TREE" | grep -q "^${forbidden} v"; then
    die "forbidden crate reachable in web-slim wasm32 graph: $forbidden"
  fi
done
for forbidden_feat in embedded-latin-font embedded-cjk-font; do
  if printf '%s\n' "$SLIM_FEAT_TREE" | grep -qE "(^|[, ])${forbidden_feat}([, ]|$)"; then
    die "forbidden embedded font feature enabled in web-slim wasm32 graph: $forbidden_feat"
  fi
done
SLIM_CRATES=$(printf '%s\n' "$SLIM_FEAT_TREE" | wc -l | tr -d ' ')
step "graph checks PASS: full_demo=${FULL_CRATES} entries, web_slim=${SLIM_CRATES} entries (zero embedded fonts)"

WASM_RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--remap-path-prefix=$REPO_ROOT=. --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=c"
RUSTFLAGS="$WASM_RUSTFLAGS" cargo build -p forma-shell-web-demo --example web_slim_probe --no-default-features --features web-slim-probe --profile release-small --target wasm32-unknown-unknown
RUSTFLAGS="$WASM_RUSTFLAGS" cargo build -p forma-shell-web-demo --example bidi_text_probe --no-default-features --profile release-small --target wasm32-unknown-unknown
RUSTFLAGS="$WASM_RUSTFLAGS" cargo build -p forma-shell-web-demo --lib --profile release-small --target wasm32-unknown-unknown

SLIM_RAW_IN="$TARGET_DIR/wasm32-unknown-unknown/release-small/examples/web_slim_probe.wasm"
BIDI_RAW_IN="$TARGET_DIR/wasm32-unknown-unknown/release-small/examples/bidi_text_probe.wasm"
FULL_RAW_IN="$TARGET_DIR/wasm32-unknown-unknown/release-small/forma_shell_web_demo.wasm"
[[ -f "$SLIM_RAW_IN" ]] || die "built web-slim wasm missing: $SLIM_RAW_IN"
[[ -f "$BIDI_RAW_IN" ]] || die "built bidi_text_probe wasm missing: $BIDI_RAW_IN"
[[ -f "$FULL_RAW_IN" ]] || die "built full_demo wasm missing: $FULL_RAW_IN"

# ── 2. wasm-bindgen + wasm-opt -O1 + gzip-9 dual budget & JSON report (ADR-026) ──
step "2/6 wasm-bindgen + wasm-opt -O1 + gzip-9 dual budgets (web-slim <= $TARGET_HEADROOM_GZ_BYTES, full_demo <= $MAX_GZ_BYTES)"
mkdir -p "$WORK/slim-pkg" "$WORK/bidi-pkg" "$WORK/pkg" "$WORK/fonts" "$WORK/chrome-profile"
"$WASM_BINDGEN" --target web --out-dir "$WORK/slim-pkg" "$SLIM_RAW_IN"
"$WASM_BINDGEN" --target web --out-dir "$WORK/bidi-pkg" "$BIDI_RAW_IN"
"$WASM_BINDGEN" --target web --out-dir "$WORK/pkg" "$FULL_RAW_IN"

SLIM_BG_WASM="$WORK/slim-pkg/web_slim_probe_bg.wasm"
SLIM_BG_JS="$WORK/slim-pkg/web_slim_probe.js"
SLIM_OPT_WASM="$WORK/web_slim_probe_opt.wasm"
run_wasm_opt_o1 "$SLIM_BG_WASM" "$SLIM_OPT_WASM"

BIDI_BG_WASM="$WORK/bidi-pkg/bidi_text_probe_bg.wasm"
BIDI_OPT_WASM="$WORK/bidi_text_probe_opt.wasm"
run_wasm_opt_o1 "$BIDI_BG_WASM" "$BIDI_OPT_WASM"

BG_WASM="$WORK/pkg/forma_shell_web_demo_bg.wasm"
BG_JS="$WORK/pkg/forma_shell_web_demo.js"
OPT_WASM="$WORK/forma_shell_web_demo_opt.wasm"
run_wasm_opt_o1 "$BG_WASM" "$OPT_WASM"

GIT_COMMIT=$(git rev-parse --short HEAD 2>/dev/null || echo "unknown")
mkdir -p "$(dirname "$SIZE_REPORT_PATH")"
python3 - "$GIT_COMMIT" "$SLIM_RAW_IN" "$SLIM_BG_WASM" "$SLIM_OPT_WASM" "$SLIM_BG_JS" "$SLIM_CRATES" "$FULL_RAW_IN" "$BG_WASM" "$OPT_WASM" "$BG_JS" "$FULL_CRATES" "$MAX_GZ_BYTES" "$INTERNAL_FULL_DEMO_GZ_BYTES" "$TARGET_HEADROOM_GZ_BYTES" "$SIZE_REPORT_PATH" <<'PY'
import gzip, json, sys
from pathlib import Path

(
    commit,
    slim_raw, slim_bg, slim_opt, slim_js, slim_crates,
    full_raw, full_bg, full_opt, full_js, full_crates,
    max_gz, internal_full_gz, target_headroom, out_path,
) = sys.argv[1:]
max_gz = int(max_gz)
internal_full_gz = int(internal_full_gz)
target_headroom = int(target_headroom)

def gz9(path: str) -> int:
    return len(gzip.compress(Path(path).read_bytes(), compresslevel=9))

def raw(path: str) -> int:
    return Path(path).stat().st_size

def wasm_sections(path: str) -> dict:
    data = Path(path).read_bytes()
    code_raw = 0
    data_raw = 0
    if data[:4] == b"\x00asm":
        pos = 8
        n = len(data)
        while pos < n:
            sec_id = data[pos]; pos += 1
            size = 0; shift = 0
            while pos < n:
                b = data[pos]; pos += 1
                size |= (b & 0x7F) << shift
                if (b & 0x80) == 0:
                    break
                shift += 7
            if sec_id == 10:
                code_raw += size
            elif sec_id == 11:
                data_raw += size
            pos += size
    return {"code_raw": code_raw, "data_raw": data_raw}

def measure(raw_p, bg_p, opt_p, js_p, crates, ceiling, internal_target=None):
    opt_bytes = Path(opt_p).read_bytes()
    opt_gz = len(gzip.compress(opt_bytes, compresslevel=9))
    snippet_files = sorted(Path(js_p).parent.glob("snippets/**/*.js"))
    js_blob = Path(js_p).read_bytes() + b"".join(p.read_bytes() for p in snippet_files)
    js_gz = len(gzip.compress(js_blob, compresslevel=9))
    total = opt_gz + js_gz
    concat = len(gzip.compress(opt_bytes + js_blob, compresslevel=9))
    entry = {
        "reachable_entries": int(crates),
        "raw_in_bytes": raw(raw_p),
        "raw_in_gz9": gz9(raw_p),
        "bindgen_wasm_bytes": raw(bg_p),
        "bindgen_wasm_gz9": gz9(bg_p),
        "opt_wasm_bytes": len(opt_bytes),
        "opt_wasm_gz9": opt_gz,
        "js_glue_bytes": len(js_blob),
        "js_glue_gz9": js_gz,
        "snippet_files": len(snippet_files),
        "total_gz9": total,
        "concat_gz9": concat,
        "ceiling_gz9": ceiling,
        "headroom_bytes": ceiling - total,
        "pass": total <= ceiling,
        "sections": wasm_sections(raw_p),
    }
    if internal_target is not None:
        entry["internal_target_gz9"] = internal_target
        entry["internal_pass"] = total <= internal_target
    return entry

slim_m = measure(slim_raw, slim_bg, slim_opt, slim_js, slim_crates, target_headroom)
full_m = measure(full_raw, full_bg, full_opt, full_js, full_crates, max_gz, internal_full_gz)
report = {
    "commit": commit,
    "target": "wasm32-unknown-unknown",
    "profile": "release-small",
    "wasm_opt_level": "-O1",
    "budget_ceiling_gz9": max_gz,
    "target_headroom_gz9": target_headroom,
    "embedded_fonts_in_wasm": False,
    "web_slim": slim_m,
    "full_demo": full_m,
    # Flat top-level aliases matching historical single-binary consumers.
    "reachable_crates": full_m["reachable_entries"],
    "raw_in_bytes": full_m["raw_in_bytes"],
    "raw_in_gz9": full_m["raw_in_gz9"],
    "bindgen_wasm_bytes": full_m["bindgen_wasm_bytes"],
    "bindgen_wasm_gz9": full_m["bindgen_wasm_gz9"],
    "opt_wasm_bytes": full_m["opt_wasm_bytes"],
    "opt_wasm_gz9": full_m["opt_wasm_gz9"],
    "js_glue_bytes": full_m["js_glue_bytes"],
    "js_glue_gz9": full_m["js_glue_gz9"],
    "total_gz9": full_m["total_gz9"],
    "concat_gz9": full_m["concat_gz9"],
    "headroom_bytes": full_m["headroom_bytes"],
    "sections": full_m["sections"],
}
text = json.dumps(report, indent=2) + "\n"
Path(out_path).write_text(text, encoding="utf-8")
print(f"[web-e2e] wasm-size-report ({out_path}):\n{text}", end="")
if not slim_m["pass"]:
    sys.stderr.write(f"[web-e2e] FAIL: web_slim total_gz9={slim_m['total_gz9']} > {target_headroom}\n")
    sys.exit(1)
if not full_m["pass"]:
    sys.stderr.write(f"[web-e2e] FAIL: full_demo total_gz9={full_m['total_gz9']} > {max_gz}\n")
    sys.exit(1)
if not full_m["internal_pass"]:
    sys.stderr.write(f"[web-e2e] FAIL: full_demo total_gz9={full_m['total_gz9']} > internal target {internal_full_gz}\n")
    sys.exit(1)
PY

jq -e '(.full_demo.total_gz9 | type == "number") and (.web_slim.total_gz9 | type == "number") and .full_demo.total_gz9 <= 1228800 and .web_slim.total_gz9 <= 1192755' "$SIZE_REPORT_PATH" >/dev/null \
  || die "wasm-size-report.json failed AC5 jq gate"

cp "$BIDI_OPT_WASM" "$BIDI_BG_WASM"
cp "$OPT_WASM" "$BG_WASM"
cp "$REPO_ROOT/examples/forma-shell-web-demo/index.html" "$WORK/index.html"
cp "$REPO_ROOT/crates/forma-text/assets/NotoSans-Regular.ttf" "$WORK/fonts/NotoSans-Regular.ttf"

# ── 3. Pass 1: plain static server (no COOP/COEP) + headless Chrome (webgpu,webgl2 @ DPR=1) ──
step "3/6 launch plain static server & Chrome pass 1 (webgpu,webgl2 @ DPR=1, no COOP/COEP)"
HTTP_PORT=$(alloc_port)
CDP_PORT=$(alloc_port)
python3 -m http.server "$HTTP_PORT" --bind 127.0.0.1 --directory "$WORK" >/dev/null 2>&1 &
SERVER_PID=$!
wait_for_url "http://127.0.0.1:${HTTP_PORT}/index.html" "static server"

GPU_CHROME_FLAGS=()
if [[ "$(uname -s)" == "Linux" ]]; then
  GPU_CHROME_FLAGS=(--disable-gpu --enable-unsafe-swiftshader --use-gl=angle --use-angle=swiftshader-webgl)
fi
launch_chrome "$WORK/chrome-profile" "$CDP_PORT" ${GPU_CHROME_FLAGS[@]+"${GPU_CHROME_FLAGS[@]}"}

step "4/6 run tests/e2e/e2e.mjs pass 1 + hardening/hash/console/worker smoke checks"
E2E_OUT=$(E2E_URL="http://127.0.0.1:${HTTP_PORT}/?font=./fonts/NotoSans-Regular.ttf" \
  CDP_PORT="$CDP_PORT" \
  E2E_DPR=1 \
  EXPECT_BACKEND="webgpu,webgl2" \
  node "$REPO_ROOT/tests/e2e/e2e.mjs")
echo "$E2E_OUT"
echo "$E2E_OUT" | grep -q "E2E PASS" || die "pass 1 tests/e2e/e2e.mjs did not print E2E PASS"

# ── Mandatory COOP/COEP server for Pass 1b ──
COOP_PORT=$(alloc_port)
python3 - "$COOP_PORT" "$WORK" <<'PY' >/dev/null 2>&1 &
import functools, http.server, sys
port, directory = int(sys.argv[1]), sys.argv[2]
class CoopCoepHandler(http.server.SimpleHTTPRequestHandler):
    def end_headers(self):
        self.send_header("Cross-Origin-Opener-Policy", "same-origin")
        self.send_header("Cross-Origin-Embedder-Policy", "require-corp")
        super().end_headers()
    def log_message(self, fmt, *args):
        pass
handler = functools.partial(CoopCoepHandler, directory=directory)
http.server.ThreadingHTTPServer(("127.0.0.1", port), handler).serve_forever()
PY
COOP_SERVER_PID=$!
wait_for_url "http://127.0.0.1:${COOP_PORT}/index.html" "COOP/COEP server"

HTTP_PORT="$HTTP_PORT" COOP_PORT="$COOP_PORT" CDP_PORT="$CDP_PORT" node --input-type=module <<'JS'
const httpPort = Number(process.env.HTTP_PORT);
const coopPort = Number(process.env.COOP_PORT);
const cdpPort = Number(process.env.CDP_PORT);
const timeoutMs = 20000;
const baseUrl = `http://127.0.0.1:${httpPort}`;
const coopUrl = `http://127.0.0.1:${coopPort}`;

let ws;
let nextId = 1;
const pending = new Map();
const events = [];

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function send(method, params = {}, sessionId = undefined, customTimeoutMs = timeoutMs) {
  const id = nextId++;
  const payload = { id, method, params };
  if (sessionId) payload.sessionId = sessionId;
  ws.send(JSON.stringify(payload));
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject });
    setTimeout(() => {
      if (pending.has(id)) {
        pending.delete(id);
        reject(new Error(`CDP ${method} timed out (${customTimeoutMs}ms)`));
      }
    }, customTimeoutMs);
  });
}

function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}

async function evaluate(sessionId, expression, customTimeoutMs = timeoutMs) {
  const res = await send(
    "Runtime.evaluate",
    { expression, returnByValue: true, awaitPromise: true },
    sessionId,
    customTimeoutMs,
  );
  if (res.exceptionDetails) {
    throw new Error(`evaluate failed: ${res.exceptionDetails.text}`);
  }
  return res.result.value;
}

async function waitFor(sessionId, expr, label) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await evaluate(sessionId, expr)) return;
    await sleep(100);
  }
  throw new Error(`timeout waiting for ${label}`);
}

async function openTrackedTab(url, initScript = null) {
  const bucket = { consoleErrors: [], pageErrors: [], logErrors: [], badHttp: [] };
  const { targetId } = await send("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
  events.push({ sessionId, bucket });
  await send("Page.enable", {}, sessionId);
  await send("Runtime.enable", {}, sessionId);
  await send("Network.enable", {}, sessionId);
  await send("Log.enable", {}, sessionId);
  if (initScript) {
    await send("Page.addScriptToEvaluateOnNewDocument", { source: initScript }, sessionId);
  }
  await send("Page.navigate", { url }, sessionId);
  await waitFor(
    sessionId,
    "window.__forma_boot === 'ready' && typeof window.__forma !== 'undefined'",
    `ready on ${url}`,
  );
  return { targetId, sessionId, bucket };
}

function assertNoDroppedClosure(label, bucket) {
  const needle = "closure invoked recursively or after being dropped";
  const all = [...bucket.consoleErrors, ...bucket.pageErrors, ...bucket.logErrors];
  const hits = all.filter((m) => String(m).includes(needle));
  assert(hits.length === 0, `${label} dropped-closure errors: ${JSON.stringify(hits)}`);
}

function assertClean(label, bucket, allowSubstrings = []) {
  assertNoDroppedClosure(label, bucket);
  const keep = (arr) => arr.filter((m) => !allowSubstrings.some((s) => String(m).includes(s)));
  const ce = keep(bucket.consoleErrors);
  const pe = keep(bucket.pageErrors);
  const le = keep(bucket.logErrors);
  assert(ce.length === 0, `${label} console.error count=${ce.length}: ${JSON.stringify(ce)}`);
  assert(pe.length === 0, `${label} pageerror count=${pe.length}: ${JSON.stringify(pe)}`);
  assert(le.length === 0, `${label} browser error log count=${le.length}: ${JSON.stringify(le)}`);
  assert(
    bucket.badHttp.length === 0,
    `${label} HTTP >=400 count=${bucket.badHttp.length}: ${JSON.stringify(bucket.badHttp)}`,
  );
}

try {
  const ver = await fetch(`http://127.0.0.1:${cdpPort}/json/version`);
  const { webSocketDebuggerUrl } = await ver.json();
  ws = new WebSocket(webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    ws.onopen = resolve;
    ws.onerror = (ev) => reject(new Error(`CDP connect failed: ${ev.message ?? ev}`));
  });
  ws.onmessage = (ev) => {
    const msg = JSON.parse(ev.data);
    if (msg.id && pending.has(msg.id)) {
      const { resolve, reject } = pending.get(msg.id);
      pending.delete(msg.id);
      if (msg.error) reject(new Error(`${msg.error.message} (${msg.error.code})`));
      else resolve(msg.result);
      return;
    }
    const entry = events.find((e) => e.sessionId === msg.sessionId);
    if (!entry) return;
    if (msg.method === "Runtime.consoleAPICalled" && msg.params.type === "error") {
      entry.bucket.consoleErrors.push(msg.params.args.map((a) => a.value ?? a.description).join(" "));
    } else if (msg.method === "Runtime.exceptionThrown") {
      entry.bucket.pageErrors.push(msg.params.exceptionDetails.text);
    } else if (msg.method === "Log.entryAdded" && msg.params.entry.level === "error") {
      entry.bucket.logErrors.push(`${msg.params.entry.source}: ${msg.params.entry.text}`);
    } else if (msg.method === "Network.responseReceived" && msg.params.response.status >= 400) {
      entry.bucket.badHttp.push(`${msg.params.response.status} ${msg.params.response.url}`);
    }
  };

  // A) Bare `/` without COOP/COEP: zero errors + real WASM worker smoke tests + 100-cycle closure leak check.
  const bare = await openTrackedTab(`${baseUrl}/`);
  await sleep(300);
  const wStatus = await evaluate(bare.sessionId, "JSON.parse(window.__forma.debug_worker_status())");
  assert(wStatus.cross_origin_isolated === false, `expected cross_origin_isolated=false, got ${JSON.stringify(wStatus)}`);
  assert(wStatus.shared_array_buffer === false, `expected shared_array_buffer=false, got ${JSON.stringify(wStatus)}`);
  assert(
    wStatus.capability === "message-workers-only",
    `expected message-workers-only on plain server, got ${JSON.stringify(wStatus)}`,
  );
  assert(wStatus.worker_kind === "wasm", `expected worker_kind=wasm, got ${JSON.stringify(wStatus)}`);
  assert(wStatus.wait_mode === "async-poll", `expected wait_mode=async-poll, got ${JSON.stringify(wStatus)}`);
  const shmReject = await evaluate(
    bare.sessionId,
    `(async () => {
      const t0 = performance.now();
      try { await window.__forma.debug_worker_smoke("shared_memory"); return { ok: true, ms: performance.now() - t0 }; }
      catch (e) { return { ok: false, ms: performance.now() - t0, err: String(e) }; }
    })()`,
  );
  assert(
    shmReject.ok === false && shmReject.ms < 200 && shmReject.err.includes("missing-coop-coep"),
    `expected immediate missing-coop-coep rejection, got ${JSON.stringify(shmReject)}`,
  );
  const echoRes = await evaluate(
    bare.sessionId,
    `(async () => {
      const bytes = await window.__forma.debug_worker_smoke("echo");
      return new TextDecoder().decode(bytes);
    })()`,
  );
  assert(echoRes === "forma-ok", `expected worker echo 'forma-ok', got ${JSON.stringify(echoRes)}`);
  const panicRes = await evaluate(
    bare.sessionId,
    `(async () => {
      try { await window.__forma.debug_worker_smoke("panic"); return { ok: true }; }
      catch (e) { return { ok: false, err: String(e) }; }
    })()`,
  );
  assert(
    panicRes.ok === false && panicRes.err.includes("wasm-trap") && panicRes.err.includes("panic_test"),
    `expected real WASM trap + panic_test error propagation, got ${JSON.stringify(panicRes)}`,
  );
  const postPanicEcho = await evaluate(
    bare.sessionId,
    `(async () => {
      const bytes = await window.__forma.debug_worker_smoke("echo");
      return new TextDecoder().decode(bytes);
    })()`,
  );
  assert(
    postPanicEcho === "forma-ok",
    `expected worker echo recovery after WASM trap, got ${JSON.stringify(postPanicEcho)}`,
  );
  const cancelRes = await evaluate(
    bare.sessionId,
    `(async () => {
      const t0 = performance.now();
      const val = await window.__forma.debug_worker_smoke("cancel");
      const status = JSON.parse(window.__forma.debug_worker_status());
      return { val, ms: performance.now() - t0, cancel_mode: status.cancel_mode };
    })()`,
  );
  assert(
    cancelRes.val === "cancelled" && cancelRes.ms < 2000 && cancelRes.cancel_mode === "cooperative",
    `expected cooperative cancel within 2s, got ${JSON.stringify(cancelRes)}`,
  );
  const leakA = await evaluate(
    bare.sessionId,
    `(async () => {
      const c0 = JSON.parse(window.__forma.debug_worker_status()).closure_live_count;
      for (let i = 0; i < 100; i++) {
        const cv = await window.__forma.debug_worker_smoke("cancel");
        if (cv !== "cancelled") throw new Error("cycle " + i + " cancel=" + cv);
        const ev = new TextDecoder().decode(await window.__forma.debug_worker_smoke("echo"));
        if (ev !== "forma-ok") throw new Error("cycle " + i + " echo=" + ev);
      }
      await new Promise((r) => setTimeout(r, 50));
      const c1 = JSON.parse(window.__forma.debug_worker_status()).closure_live_count;
      return { c0, c1, delta: c1 - c0 };
    })()`,
    60000,
  );
  assert(
    Number.isFinite(leakA.c0) && leakA.c0 >= 0 && leakA.delta === 0,
    `expected 100-cycle closure_live_count delta=0 (no COOP/COEP), got ${JSON.stringify(leakA)}`,
  );
  assertClean("bare /", bare.bucket);
  await send("Target.closeTarget", { targetId: bare.targetId });
  console.log(`PASS worker (no COOP/COEP): kind=${wStatus.worker_kind} wait=${wStatus.wait_mode} status=${wStatus.capability} shm_reject_ms=${shmReject.ms.toFixed(1)} echo=${echoRes} panic=wasm-trap+recovered cancel=${cancelRes.cancel_mode} leak_delta=${leakA.delta}`);

  // A2) Isolated tab: 2-frame SceneDirect effects probe (warm scene_tex + partial damage + BackdropBlur + WideRect).
  const fxTab = await openTrackedTab(`${baseUrl}/?font=./fonts/NotoSans-Regular.ttf`);
  const fxStats = await evaluate(fxTab.sessionId, "JSON.parse(window.__forma.debug_probe_scene_effects())");
  assert(
    fxStats.dirty_rects_honored >= 1,
    `A2 expected dirty_rects_honored >= 1, got ${JSON.stringify(fxStats)}`,
  );
  assert(
    fxStats.backdrop_blur_mode === "kawase" ||
      (fxStats.backdrop_blur_mode === "fallback-tint" && fxStats.backdrop_blur_fallbacks >= 1),
    `A2 unexpected backdrop_blur telemetry: ${JSON.stringify(fxStats)}`,
  );
  assert(
    fxStats.wide_color_mode === "hdr-p3" ||
      (fxStats.wide_color_mode === "srgb8-clamped" && fxStats.wide_color_clamped >= 1),
    `A2 unexpected wide_color telemetry: ${JSON.stringify(fxStats)}`,
  );
  assertClean("A2 scene effects", fxTab.bucket);
  await send("Target.closeTarget", { targetId: fxTab.targetId });
  console.log(`PASS A2 scene effects: dirty_rects_honored=${fxStats.dirty_rects_honored} blur=${fxStats.backdrop_blur_mode}(fb=${fxStats.backdrop_blur_fallbacks}) wide=${fxStats.wide_color_mode}(clamp=${fxStats.wide_color_clamped})`);

  // A3) Isolated tab: inject WebGPU failure -> verify fallback + mandatory WEBGL_lose_context restore when webgl2.
  const a3Init = `(() => {
    if (navigator.gpu) {
      const rejectFail = () => Promise.reject(new Error("injected-webgpu-fail"));
      try { navigator.gpu.requestAdapter = rejectFail; } catch {
        Object.defineProperty(navigator.gpu, "requestAdapter", { value: rejectFail, configurable: true });
      }
    }
    const origGetContext = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = function(type, ...args) {
      const ctx = origGetContext.call(this, type, ...args);
      if (type === "webgl2" && ctx) window.__forma_test_gl = ctx;
      return ctx;
    };
  })();`;
  const a3Tab = await openTrackedTab(`${baseUrl}/`, a3Init);
  const a3Stats = await evaluate(a3Tab.sessionId, "JSON.parse(window.__forma.debug_stats())");
  assert(
    (a3Stats.backend === "webgl2" || a3Stats.backend === "canvas2d") &&
      a3Stats.context_lost === false &&
      String(a3Stats.last_negotiation_error || "").includes("injected-webgpu-fail"),
    `A3 expected WebGPU fallback with injected-webgpu-fail, got ${JSON.stringify(a3Stats)}`,
  );
  let a3RestoreSummary = "canvas2d-fallback";
  if (a3Stats.backend === "webgl2") {
    const extOk = await evaluate(
      a3Tab.sessionId,
      `(() => {
        const gl = window.__forma_test_gl;
        if (!gl) return { ok: false, reason: "missing __forma_test_gl" };
        const ext = gl.getExtension("WEBGL_lose_context");
        if (!ext) return { ok: false, reason: "WEBGL_lose_context unavailable" };
        window.__forma_lose_ext = ext;
        ext.loseContext();
        return { ok: true };
      })()`,
    );
    assert(extOk.ok === true, `A3 WEBGL_lose_context failed (no skip allowed): ${JSON.stringify(extOk)}`);
    await waitFor(
      a3Tab.sessionId,
      "JSON.parse(window.__forma.debug_stats()).context_lost === true",
      "A3 context_lost === true",
    );
    await evaluate(a3Tab.sessionId, "window.__forma_lose_ext.restoreContext(); true;");
    await waitFor(
      a3Tab.sessionId,
      `(() => {
        const s = JSON.parse(window.__forma.debug_stats());
        return s.context_lost === false && s.context_restored_count >= 1;
      })()`,
      "A3 context_restored_count >= 1",
    );
    const afterRestore = await evaluate(a3Tab.sessionId, "JSON.parse(window.__forma.debug_stats())");
    a3RestoreSummary = `webgl2-restored(${afterRestore.context_restored_count})`;
  }
  assertClean("A3 fallback & lose_context", a3Tab.bucket, [
    "injected-webgpu-fail",
    "WebGL: CONTEXT_LOST_WEBGL",
  ]);
  await send("Target.closeTarget", { targetId: a3Tab.targetId });
  console.log(`PASS A3 fallback: backend=${a3Stats.backend} restore=${a3RestoreSummary}`);

  // B) Font loader hardening.
  const fontTab = await openTrackedTab(`${baseUrl}/?font=./fonts/NotoSans-Regular.ttf`);
  const sameOriginOk = await evaluate(fontTab.sessionId, "window.formaLoadFont('./fonts/NotoSans-Regular.ttf')");
  assert(sameOriginOk === true, `same-origin formaLoadFont expected true, got ${sameOriginOk}`);
  const bidiProbe = await evaluate(
    fontTab.sessionId,
    `(async () => {
      const mod = await import('./bidi-pkg/bidi_text_probe.js');
      await mod.default('./bidi-pkg/bidi_text_probe_bg.wasm');
      const fontBytes = new Uint8Array(await (await fetch('./fonts/NotoSans-Regular.ttf')).arrayBuffer());
      return JSON.parse(mod.probe_bidi_text(fontBytes));
    })()`,
  );
  assert(bidiProbe.font_loaded === true, `wasm32 BiDi probe font_loaded expected true, got ${JSON.stringify(bidiProbe)}`);
  assert(bidiProbe.latin_glyphs > 0, `wasm32 BiDi probe latin_glyphs expected > 0, got ${JSON.stringify(bidiProbe)}`);
  assert(bidiProbe.forward_reached_end === true, `wasm32 BiDi probe forward_reached_end expected true, got ${JSON.stringify(bidiProbe)}`);
  assert(bidiProbe.backward_returned_start === true, `wasm32 BiDi probe backward_returned_start expected true, got ${JSON.stringify(bidiProbe)}`);
  assert(bidiProbe.visited_rtl_interior === true, `wasm32 BiDi probe visited_rtl_interior expected true, got ${JSON.stringify(bidiProbe)}`);
  assert(bidiProbe.saw_downstream === true, `wasm32 BiDi probe saw_downstream expected true, got ${JSON.stringify(bidiProbe)}`);
  assert(bidiProbe.saw_upstream === true, `wasm32 BiDi probe saw_upstream expected true, got ${JSON.stringify(bidiProbe)}`);
  assert(bidiProbe.oscillations === 0, `wasm32 BiDi probe oscillations expected 0, got ${JSON.stringify(bidiProbe)}`);
  const crossOriginRejected = await evaluate(fontTab.sessionId, "window.formaLoadFont('https://example.com/font.ttf')");
  assert(crossOriginRejected === false, `cross-origin formaLoadFont expected false, got ${crossOriginRejected}`);
  const dataUrlRejected = await evaluate(fontTab.sessionId, "window.formaLoadFont('data:font/ttf;base64,AAAA')");
  assert(dataUrlRejected === false, `data URL formaLoadFont expected false, got ${dataUrlRejected}`);
  await sleep(200);
  assertClean("font hardening", fontTab.bucket);
  await send("Target.closeTarget", { targetId: fontTab.targetId });
  console.log("PASS formaLoadFont hardening (same-origin=true, https-cross-origin=false, data=false)");

  // C) `#case=selection-controls` canonicalization & 0 rebuilds.
  const hashTab = await openTrackedTab(`${baseUrl}/#case=selection-controls`);
  await waitFor(
    hashTab.sessionId,
    `(() => {
      const s = JSON.parse(window.__forma.debug_stats());
      const p = JSON.parse(window.__forma.debug_present_stats());
      return s.active_case === 'selection-controls' && window.location.hash === s.hash && p.skipped >= 1;
    })()`,
    "hash canonicalization on #case=selection-controls",
  );
  const beforeStats = await evaluate(hashTab.sessionId, "JSON.parse(window.__forma.debug_stats())");
  const beforePresent = await evaluate(hashTab.sessionId, "JSON.parse(window.__forma.debug_present_stats())");
  await sleep(700);
  const afterStats = await evaluate(hashTab.sessionId, "JSON.parse(window.__forma.debug_stats())");
  const afterPresent = await evaluate(hashTab.sessionId, "JSON.parse(window.__forma.debug_present_stats())");
  const rebuildDelta = afterPresent.full - beforePresent.full;
  assert(afterStats.active_case === "selection-controls", `expected selection-controls, got ${afterStats.active_case}`);
  assert(afterStats.hash === beforeStats.hash, `hash drifted: ${beforeStats.hash} -> ${afterStats.hash}`);
  assert(afterStats.instance_id === beforeStats.instance_id, `instance rebuilt: ${beforeStats.instance_id} -> ${afterStats.instance_id}`);
  assert(rebuildDelta === 0, `expected 0 rebuilds over 700ms, got ${rebuildDelta}`);
  assertClean("#case=selection-controls", hashTab.bucket);
  await send("Target.closeTarget", { targetId: hashTab.targetId });
  console.log(`PASS #case=selection-controls canonical=${afterStats.hash} rebuilds_700ms=${rebuildDelta} console_errors=0 pageerrors=0`);

  // D) Mandatory Pass 1b: COOP/COEP server proves Atomics ring + cooperative cancel + zero closure leak.
  const coopTab = await openTrackedTab(`${coopUrl}/`);
  const coopStatus = await evaluate(coopTab.sessionId, "JSON.parse(window.__forma.debug_worker_status())");
  assert(
    coopStatus.cross_origin_isolated === true && coopStatus.shared_array_buffer === true,
    `Pass 1b COOP/COEP expected cross_origin_isolated=true & shared_array_buffer=true, got ${JSON.stringify(coopStatus)}`,
  );
  assert(
    coopStatus.capability === "shared-memory-workers",
    `Pass 1b expected shared-memory-workers, got ${JSON.stringify(coopStatus)}`,
  );
  assert(coopStatus.worker_kind === "wasm", `Pass 1b expected worker_kind=wasm, got ${JSON.stringify(coopStatus)}`);
  assert(coopStatus.wait_mode === "async-poll", `Pass 1b expected wait_mode=async-poll, got ${JSON.stringify(coopStatus)}`);
  assert(coopStatus.transport_mode === "atomics-ring", `Pass 1b expected transport_mode=atomics-ring, got ${JSON.stringify(coopStatus)}`);
  const rt0 = coopStatus.atomics_roundtrips;
  const shmOk = await evaluate(
    coopTab.sessionId,
    `(async () => {
      const bytes = await window.__forma.debug_worker_smoke("shared_memory");
      return new TextDecoder().decode(bytes);
    })()`,
  );
  assert(shmOk === "shm-ok", `Pass 1b shared_memory smoke expected 'shm-ok', got ${JSON.stringify(shmOk)}`);
  const coopAfterShm = await evaluate(coopTab.sessionId, "JSON.parse(window.__forma.debug_worker_status())");
  assert(
    coopAfterShm.atomics_roundtrips > rt0,
    `Pass 1b expected atomics_roundtrips to increase (${rt0} -> ${coopAfterShm.atomics_roundtrips})`,
  );
  const coopCancel = await evaluate(
    coopTab.sessionId,
    `(async () => {
      const t0 = performance.now();
      const val = await window.__forma.debug_worker_smoke("cancel");
      const status = JSON.parse(window.__forma.debug_worker_status());
      return { val, ms: performance.now() - t0, cancel_mode: status.cancel_mode };
    })()`,
  );
  assert(
    coopCancel.val === "cancelled" && coopCancel.ms < 2000 && coopCancel.cancel_mode === "cooperative",
    `Pass 1b expected cooperative cancel within 2s, got ${JSON.stringify(coopCancel)}`,
  );
  const leakD = await evaluate(
    coopTab.sessionId,
    `(async () => {
      const c0 = JSON.parse(window.__forma.debug_worker_status()).closure_live_count;
      for (let i = 0; i < 100; i++) {
        const cv = await window.__forma.debug_worker_smoke("cancel");
        if (cv !== "cancelled") throw new Error("cycle " + i + " cancel=" + cv);
        const ev = new TextDecoder().decode(await window.__forma.debug_worker_smoke("shared_memory"));
        if (ev !== "shm-ok") throw new Error("cycle " + i + " shm=" + ev);
      }
      await new Promise((r) => setTimeout(r, 50));
      const c1 = JSON.parse(window.__forma.debug_worker_status()).closure_live_count;
      return { c0, c1, delta: c1 - c0 };
    })()`,
    60000,
  );
  assert(
    Number.isFinite(leakD.c0) && leakD.c0 >= 0 && leakD.delta === 0,
    `Pass 1b expected 100-cycle closure_live_count delta=0, got ${JSON.stringify(leakD)}`,
  );
  assertClean("pass 1b COOP/COEP", coopTab.bucket);
  await send("Target.closeTarget", { targetId: coopTab.targetId });
  console.log(`PASS Pass 1b COOP/COEP kind=${coopStatus.worker_kind} wait=${coopStatus.wait_mode} transport=${coopStatus.transport_mode} rt=${rt0}->${coopAfterShm.atomics_roundtrips} cancel=${coopCancel.cancel_mode} leak_delta=${leakD.delta}`);
} finally {
  ws?.close();
}
JS

stop_chrome

# ── 5. Pass 2: forced Canvas2d fallback at E2E_DPR=2 ──
step "5/6 run tests/e2e/e2e.mjs pass 2 (EXPECT_BACKEND=canvas2d, E2E_DPR=2)"
CDP_PORT_2=$(alloc_port)
launch_chrome "$WORK/chrome-profile-2" "$CDP_PORT_2" --disable-gpu --disable-webgl --disable-webgl2
E2E_OUT_2=$(E2E_URL="http://127.0.0.1:${HTTP_PORT}/?font=./fonts/NotoSans-Regular.ttf" \
  CDP_PORT="$CDP_PORT_2" \
  E2E_DPR=2 \
  EXPECT_BACKEND="canvas2d" \
  node "$REPO_ROOT/tests/e2e/e2e.mjs")
echo "$E2E_OUT_2"
echo "$E2E_OUT_2" | grep -q "E2E PASS" || die "pass 2 tests/e2e/e2e.mjs did not print E2E PASS"
stop_chrome

# ── 6. Run packages/forma-ts tests ──
step "6/6 npm --prefix packages/forma-ts test"
npm --prefix "$REPO_ROOT/packages/forma-ts" test

step "PASS"
