#!/usr/bin/env bash
# Wave 38 WP5 (SPEC-V4-03-R4): Reproducible Web <= 1.2 MiB bundle budget + Chrome CDP E2E + forma-ts test gate.
#
# Preconditions: wasm32-unknown-unknown Rust target, wasm-bindgen, wasm-opt (PATH or Homebrew),
# python3, node >= 22, npm, and Chrome/Chromium (CHROME_BIN or standard path).

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$SCRIPT_DIR/.." && pwd)
TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
MAX_GZ_BYTES=1258291 # 1.2 MiB (SPEC-V4-03-R4: wasm-opt -Oz wasm + JS glue gzip-9)

WORK=$(mktemp -d "${TMPDIR:-/tmp}/forma-web-e2e.XXXXXX")
SERVER_PID=""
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

cleanup() {
  local status=$?
  stop_chrome
  if [[ -n "$SERVER_PID" ]]; then
    kill "$SERVER_PID" >/dev/null 2>&1 || true
    wait "$SERVER_PID" 2>/dev/null || true
    SERVER_PID=""
  fi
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

command -v python3 >/dev/null 2>&1 || die "python3 not found"
command -v node >/dev/null 2>&1 || die "node not found"
command -v npm >/dev/null 2>&1 || die "npm not found"

cd "$REPO_ROOT"

# ── 1. Verify reachable wasm32 graph excludes png & forma-syntax, then build release-small ──
step "1/5 check wasm32 reachable graph excludes png & forma-syntax, build forma-shell-web-demo (release-small)"
# Use `cargo tree -p` (per-package feature resolution matching `cargo build -p`); workspace
# `cargo metadata` unifies `forma-workbench`'s desktop default features (`png`, `full-showcase`).
REACHABLE_TREE=$(cargo tree --locked -p forma-shell-web-demo --target wasm32-unknown-unknown -e normal,build --prefix none --format '{p}' | sort -u)
for forbidden in png forma-syntax; do
  if printf '%s\n' "$REACHABLE_TREE" | grep -q "^${forbidden} v"; then
    die "forbidden crate reachable in wasm32 graph: $forbidden"
  fi
done
REACHABLE_CRATES=$(printf '%s\n' "$REACHABLE_TREE" | wc -l | tr -d ' ')
step "graph check PASS: png and forma-syntax excluded (${REACHABLE_CRATES} reachable wasm32 crates)"
cargo build -p forma-shell-web-demo --lib --profile release-small --target wasm32-unknown-unknown

RAW_WASM_IN="$TARGET_DIR/wasm32-unknown-unknown/release-small/forma_shell_web_demo.wasm"
[[ -f "$RAW_WASM_IN" ]] || die "built wasm missing: $RAW_WASM_IN"

step "2/5 wasm-bindgen + wasm-opt -Oz + gzip -9 budget (<= $MAX_GZ_BYTES bytes / 1.2 MiB)"
mkdir -p "$WORK/pkg" "$WORK/fonts" "$WORK/chrome-profile"
"$WASM_BINDGEN" --target web --out-dir "$WORK/pkg" "$RAW_WASM_IN"

BG_WASM="$WORK/pkg/forma_shell_web_demo_bg.wasm"
BG_JS="$WORK/pkg/forma_shell_web_demo.js"
OPT_WASM="$WORK/forma_shell_web_demo_opt.wasm"
[[ -f "$BG_WASM" ]] || die "wasm-bindgen output missing: $BG_WASM"
[[ -f "$BG_JS" ]] || die "wasm-bindgen JS glue missing: $BG_JS"

"$WASM_OPT" -Oz \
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
  -o "$OPT_WASM" \
  "$BG_WASM"

RAW_IN_BYTES=$(wc -c < "$RAW_WASM_IN" | tr -d ' ')
RAW_IN_GZ9=$(gzip -9 -c "$RAW_WASM_IN" | wc -c | tr -d ' ')
BG_BYTES=$(wc -c < "$BG_WASM" | tr -d ' ')
BG_GZ9=$(gzip -9 -c "$BG_WASM" | wc -c | tr -d ' ')
OPT_BYTES=$(wc -c < "$OPT_WASM" | tr -d ' ')
OPT_GZ9=$(gzip -9 -c "$OPT_WASM" | wc -c | tr -d ' ')
JS_BYTES=$(wc -c < "$BG_JS" | tr -d ' ')
JS_GZ9=$(gzip -9 -c "$BG_JS" | wc -c | tr -d ' ')
TOTAL_GZ9=$((OPT_GZ9 + JS_GZ9))
CONCAT_GZ9=$(gzip -9 -c "$OPT_WASM" "$BG_JS" | wc -c | tr -d ' ')
OPT_HEADROOM=$((MAX_GZ_BYTES - TOTAL_GZ9))

step "wasm sizes: raw_in=${RAW_IN_BYTES} B (gz9=${RAW_IN_GZ9} B); bindgen=${BG_BYTES} B (gz9=${BG_GZ9} B); opt=${OPT_BYTES} B (gz9=${OPT_GZ9} B); js=${JS_BYTES} B (gz9=${JS_GZ9} B); total_gz9=${TOTAL_GZ9} B; concat_gz9=${CONCAT_GZ9} B; headroom=${OPT_HEADROOM} B (limit=${MAX_GZ_BYTES} B)"
if (( TOTAL_GZ9 > MAX_GZ_BYTES )); then
  die "total_gz9 (opt_wasm + js = $TOTAL_GZ9) > $MAX_GZ_BYTES (1.2 MiB)"
fi

# Serve the optimized artifact to Chrome.
cp "$OPT_WASM" "$BG_WASM"
cp "$REPO_ROOT/examples/forma-shell-web-demo/index.html" "$WORK/index.html"
cp "$REPO_ROOT/crates/forma-text/assets/NotoSans-Regular.ttf" "$WORK/fonts/NotoSans-Regular.ttf"

# ── 2. Start local static server + headless Chrome Pass 1 (WebGPU/WebGL2, DPR=1) ──
step "3/5 launch static server & headless Chrome pass 1 (webgpu,webgl2 @ DPR=1)"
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

# ── 3. Run existing CDP E2E (Pass 1) + extra font/hash/console assertions ──
step "4/5 run tests/e2e/e2e.mjs pass 1 (EXPECT_BACKEND=webgpu,webgl2, E2E_DPR=1) + CDP hardening/hash/console checks"
E2E_OUT=$(E2E_URL="http://127.0.0.1:${HTTP_PORT}/?font=./fonts/NotoSans-Regular.ttf" \
  CDP_PORT="$CDP_PORT" \
  E2E_DPR=1 \
  EXPECT_BACKEND="webgpu,webgl2" \
  node "$REPO_ROOT/tests/e2e/e2e.mjs")
echo "$E2E_OUT"
echo "$E2E_OUT" | grep -q "E2E PASS" || die "pass 1 tests/e2e/e2e.mjs did not print E2E PASS"

HTTP_PORT="$HTTP_PORT" CDP_PORT="$CDP_PORT" node --input-type=module <<'JS'
const httpPort = Number(process.env.HTTP_PORT);
const cdpPort = Number(process.env.CDP_PORT);
const timeoutMs = 20000;
const baseUrl = `http://127.0.0.1:${httpPort}`;

let ws;
let nextId = 1;
const pending = new Map();
const events = [];

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function send(method, params = {}, sessionId = undefined) {
  const id = nextId++;
  const payload = { id, method, params };
  if (sessionId) payload.sessionId = sessionId;
  ws.send(JSON.stringify(payload));
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject });
    setTimeout(() => {
      if (pending.has(id)) {
        pending.delete(id);
        reject(new Error(`CDP ${method} timed out (${timeoutMs}ms)`));
      }
    }, timeoutMs);
  });
}

function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}

async function evaluate(sessionId, expression) {
  const res = await send(
    "Runtime.evaluate",
    { expression, returnByValue: true, awaitPromise: true },
    sessionId,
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

async function openTrackedTab(url) {
  const bucket = { consoleErrors: [], pageErrors: [], logErrors: [], badHttp: [] };
  const { targetId } = await send("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
  events.push({ sessionId, bucket });
  await send("Page.enable", {}, sessionId);
  await send("Runtime.enable", {}, sessionId);
  await send("Network.enable", {}, sessionId);
  await send("Log.enable", {}, sessionId);
  await send("Page.navigate", { url }, sessionId);
  await waitFor(
    sessionId,
    "window.__forma_boot === 'ready' && typeof window.__forma !== 'undefined'",
    `ready on ${url}`,
  );
  return { targetId, sessionId, bucket };
}

function assertClean(label, bucket) {
  assert(
    bucket.consoleErrors.length === 0,
    `${label} console.error count=${bucket.consoleErrors.length}: ${JSON.stringify(bucket.consoleErrors)}`,
  );
  assert(
    bucket.pageErrors.length === 0,
    `${label} pageerror count=${bucket.pageErrors.length}: ${JSON.stringify(bucket.pageErrors)}`,
  );
  assert(
    bucket.logErrors.length === 0,
    `${label} browser error log count=${bucket.logErrors.length}: ${JSON.stringify(bucket.logErrors)}`,
  );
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

  // A) Bare `/` without `?font=` must not fetch ./fonts/NotoSans-Regular.ttf or log 404/errors.
  const bare = await openTrackedTab(`${baseUrl}/`);
  await sleep(400);
  assertClean("bare /", bare.bucket);
  await send("Target.closeTarget", { targetId: bare.targetId });
  console.log("PASS bare / (0 console errors, 0 pageerrors, 0 HTTP>=400)");

  // B) Font loader hardening on `/?font=./fonts/NotoSans-Regular.ttf`.
  const fontTab = await openTrackedTab(`${baseUrl}/?font=./fonts/NotoSans-Regular.ttf`);
  const sameOriginOk = await evaluate(fontTab.sessionId, "window.formaLoadFont('./fonts/NotoSans-Regular.ttf')");
  assert(sameOriginOk === true, `same-origin formaLoadFont expected true, got ${sameOriginOk}`);
  const crossOriginRejected = await evaluate(fontTab.sessionId, "window.formaLoadFont('https://example.com/font.ttf')");
  assert(crossOriginRejected === false, `cross-origin formaLoadFont expected false, got ${crossOriginRejected}`);
  const dataUrlRejected = await evaluate(fontTab.sessionId, "window.formaLoadFont('data:font/ttf;base64,AAAA')");
  assert(dataUrlRejected === false, `data URL formaLoadFont expected false, got ${dataUrlRejected}`);
  await sleep(200);
  assertClean("font hardening", fontTab.bucket);
  await send("Target.closeTarget", { targetId: fontTab.targetId });
  console.log("PASS formaLoadFont hardening (same-origin=true, https-cross-origin=false, data=false)");

  // C) `#case=selection-controls` canonicalizes and produces 0 rebuilds over 700ms.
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
} finally {
  ws?.close();
}
JS

stop_chrome

# ── 3b. Pass 2: forced Canvas2d fallback at E2E_DPR=2 (fresh profile & CDP port) ──
step "4b/5 run tests/e2e/e2e.mjs pass 2 (EXPECT_BACKEND=canvas2d, E2E_DPR=2)"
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

# ── 4. Run packages/forma-ts tests ──
step "5/5 npm --prefix packages/forma-ts test"
npm --prefix "$REPO_ROOT/packages/forma-ts" test

step "PASS"
