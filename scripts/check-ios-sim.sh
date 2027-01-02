#!/usr/bin/env bash
# iOS Simulator host + forma-platform verification script.
#
# Default mode (no simulator boot):
#   0. bash scripts/build-ios-xcframework.sh --sim-only --with-macos --debug --stage-ios-host
#   1. swift test --package-path examples/forma-ios-host
#   2. xcrun --sdk iphonesimulator swiftc -typecheck (arm64-apple-ios17.0-simulator, Swift 6)
#      on FormaUniFFI, FormaIosHost sources, and Tests/FormaUIKitSimProbe/main.swift
#   3. RUSTFLAGS='-D warnings' cargo check --target aarch64-apple-ios-sim -p forma-platform --features gpu
#
# Live simulator mode (--run-sim):
#   Runs all default checks, runs scripts/check-ios-rquickjs.sh (compile/bindgen check
#   only; in-simulator JS eval is a tracked follow-up),
#   builds forma-platform --lib unit tests for aarch64-apple-ios-sim, boots an
#   available iPhone simulator if not already Booted (with EXIT-trap shutdown),
#   executes the Rust test binary via `xcrun simctl spawn`, and compiles + runs
#   Tests/FormaUIKitSimProbe/main.swift inside the booted simulator.
#   When FORMA_IOS_SIM_CAPTURE_OUT is set, emits one deterministic RGBA8 PNG frame
#   from FormaUniFFI/CoreGraphics inside the booted simulator to that path.

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$SCRIPT_DIR/.." && pwd)

TARGET="aarch64-apple-ios-sim"
IOS_SIM_TRIPLE="arm64-apple-ios17.0-simulator"
HOST_PKG="$REPO_ROOT/examples/forma-ios-host"
HOST_SRC_DIR="$HOST_PKG/Sources/FormaIosHost"
PROBE_MAIN="$HOST_PKG/Tests/FormaUIKitSimProbe/main.swift"
DEFAULT_DEVICE_NAME="iPhone 18 Pro"

RUN_SIM=0
DEVICE_SELECTOR=""
BOOTED_UDID=""
BOOTED_BY_SCRIPT=0
TMP_JSON=""
TMP_UIKIT_BIN=""
TMP_UNIFFI_DIR=""

step() { echo "[check-ios-sim] $*"; }
die() { echo "[check-ios-sim] ERROR: $*" >&2; exit 1; }

usage() {
  cat <<'EOF'
Usage: scripts/check-ios-sim.sh [OPTIONS]

Default mode (does NOT boot any iOS Simulator):
  0. bash scripts/build-ios-xcframework.sh --sim-only --with-macos --debug --stage-ios-host
     (stages gitignored examples/forma-ios-host/.uniffi/ for both SwiftPM and Simulator)
  1. swift test --package-path examples/forma-ios-host
  2. xcrun --sdk iphonesimulator swiftc -typecheck -target arm64-apple-ios17.0-simulator -swift-version 6
     emitting FormaUniFFI.swiftmodule and typechecking FormaIosHost/*.swift + FormaUIKitSimProbe/main.swift
  3. RUSTFLAGS='-D warnings' cargo check --target aarch64-apple-ios-sim -p forma-platform --features gpu

Options:
  --run-sim                 Run checks above plus rquickjs check, forma-platform --lib
                            tests, and FormaUIKitSimProbe inside an iOS Simulator
  --device <name-or-udid>   Select simulator by exact UDID or exact device name
                            (requires --run-sim; defaults to "iPhone 18 Pro" or first
                            available iPhone simulator)
  -h, --help                Show this help message
EOF
}

cleanup() {
  if [[ -n "$TMP_JSON" ]]; then
    rm -f "$TMP_JSON"
  fi
  if [[ -n "$TMP_UIKIT_BIN" ]]; then
    rm -f "$TMP_UIKIT_BIN"
  fi
  if [[ -n "$TMP_UNIFFI_DIR" ]]; then
    rm -rf "$TMP_UNIFFI_DIR"
  fi
  if [[ "$BOOTED_BY_SCRIPT" -eq 1 && -n "$BOOTED_UDID" ]]; then
    step "shutting down simulator $BOOTED_UDID (trap)"
    xcrun simctl shutdown "$BOOTED_UDID" >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

while [[ $# -gt 0 ]]; do
  case "$1" in
    --run-sim)
      RUN_SIM=1
      shift
      ;;
    --device)
      if [[ $# -lt 2 || -z "$2" ]]; then
        die "--device requires a non-empty simulator name or UDID"
      fi
      if [[ "$2" == -* ]]; then
        die "--device value must not start with '-': $2"
      fi
      DEVICE_SELECTOR="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "[check-ios-sim] ERROR: unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
done

if [[ "$RUN_SIM" -eq 0 && -n "$DEVICE_SELECTOR" ]]; then
  die "--device requires --run-sim"
fi

for tool in cargo rustup swift xcrun xcodebuild; do
  command -v "$tool" >/dev/null 2>&1 || die "required tool not found: $tool"
done
if [[ "$RUN_SIM" -eq 1 ]]; then
  command -v python3 >/dev/null 2>&1 || die "required tool not found: python3"
fi

if ! rustup target list --installed | grep -qx "$TARGET"; then
  die "missing Rust target $TARGET (run: rustup target add $TARGET)"
fi

cd "$REPO_ROOT"

TOTAL_STEPS=4
if [[ "$RUN_SIM" -eq 1 ]]; then
  TOTAL_STEPS=8
fi

# ── 0. Stage FormaUniffi.xcframework (iOS Simulator + macOS debug slices) ──
step "1/${TOTAL_STEPS} build-ios-xcframework.sh --sim-only --with-macos --debug --stage-ios-host"
bash "$SCRIPT_DIR/build-ios-xcframework.sh" --sim-only --with-macos --debug --stage-ios-host

SIM_SLICE="$HOST_PKG/.uniffi/FormaUniffi.xcframework/ios-arm64-simulator"
SIM_HEADERS="$SIM_SLICE/Headers"
SIM_LIB="$SIM_SLICE/libforma_uniffi.a"
UNIFFI_SWIFT="$HOST_PKG/.uniffi/FormaUniFFI/FormaUniFFI.swift"
[[ -f "$SIM_LIB" ]] || die "missing staged simulator staticlib: $SIM_LIB"
[[ -d "$SIM_HEADERS" ]] || die "missing staged simulator headers: $SIM_HEADERS"
[[ -f "$UNIFFI_SWIFT" ]] || die "missing staged Swift bindings: $UNIFFI_SWIFT"

# ── 1. Host SwiftPM unit tests ──
step "2/${TOTAL_STEPS} swift test --package-path examples/forma-ios-host"
swift test --package-path "$HOST_PKG"

# ── 2. iOS Simulator Swift 6 typecheck ──
step "3/${TOTAL_STEPS} swiftc -typecheck ($IOS_SIM_TRIPLE, Swift 6)"
TMP_UNIFFI_DIR=$(mktemp -d "${TMPDIR:-/tmp}/forma-ios-uniffi.XXXXXX")
xcrun --sdk iphonesimulator swiftc \
  -target "$IOS_SIM_TRIPLE" \
  -swift-version 6 \
  -module-name FormaUniFFI \
  -I "$SIM_HEADERS" \
  -emit-module -emit-module-path "$TMP_UNIFFI_DIR/FormaUniFFI.swiftmodule" \
  "$UNIFFI_SWIFT"
SWIFT_SRCS=()
while IFS= read -r swift_file; do
  SWIFT_SRCS+=("$swift_file")
done < <(find "$HOST_SRC_DIR" -maxdepth 1 -name '*.swift' | sort)
[[ "${#SWIFT_SRCS[@]}" -gt 0 ]] || die "no Swift sources found under $HOST_SRC_DIR"
[[ -f "$PROBE_MAIN" ]] || die "UIKit simulator probe missing: $PROBE_MAIN"
xcrun --sdk iphonesimulator swiftc -typecheck -target "$IOS_SIM_TRIPLE" -swift-version 6 -I "$TMP_UNIFFI_DIR" -I "$SIM_HEADERS" "${SWIFT_SRCS[@]}"
xcrun --sdk iphonesimulator swiftc -typecheck -target "$IOS_SIM_TRIPLE" -swift-version 6 -I "$TMP_UNIFFI_DIR" -I "$SIM_HEADERS" "${SWIFT_SRCS[@]}" "$PROBE_MAIN"

# ── 3. Rust forma-platform check for aarch64-apple-ios-sim ──
step "4/${TOTAL_STEPS} cargo check --target $TARGET -p forma-platform --features gpu"
RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-D warnings" \
  cargo check --target "$TARGET" -p forma-platform --features gpu

if [[ "$RUN_SIM" -eq 0 ]]; then
  step "PASS (default non-boot mode; no simulator booted)"
  exit 0
fi

# ── 4. rquickjs iOS Simulator check (compile/bindgen check only) ──
step "5/${TOTAL_STEPS} bash scripts/check-ios-rquickjs.sh"
bash "$SCRIPT_DIR/check-ios-rquickjs.sh"

# ── 5. Build forma-platform --lib unit test binary ──
step "6/${TOTAL_STEPS} build forma-platform --lib unit test binary ($TARGET)"
TMP_JSON=$(mktemp "${TMPDIR:-/tmp}/forma-ios-sim-build.XXXXXX")
cargo test --no-run --target "$TARGET" -p forma-platform --lib --message-format=json >"$TMP_JSON"
TEST_BIN=$(python3 - "$TMP_JSON" <<'PY'
import json
import sys

found = []
with open(sys.argv[1], "r", encoding="utf-8") as fh:
    for line in fh:
        line = line.strip()
        if not line:
            continue
        msg = json.loads(line)
        if (
            msg.get("reason") == "compiler-artifact"
            and msg.get("profile", {}).get("test") is True
            and msg.get("target", {}).get("name") == "forma_platform"
            and any(k in ("lib", "rlib") for k in msg.get("target", {}).get("kind", []))
            and msg.get("executable") is not None
        ):
            found.append(msg["executable"])

if not found:
    sys.stderr.write("no forma_platform test executable found in cargo JSON output\n")
    sys.exit(1)

print(found[-1])
PY
)
[[ -x "$TEST_BIN" ]] || die "test binary missing or not executable: $TEST_BIN"

# ── 6. Resolve simulator, boot if needed, and spawn tests ──
step "7/${TOTAL_STEPS} resolve simulator and run forma-platform --lib tests"
SIM_INFO=$(python3 - "$DEVICE_SELECTOR" "$DEFAULT_DEVICE_NAME" <<'PY'
import json
import re
import subprocess
import sys

selector, preferred_name = sys.argv[1], sys.argv[2]
raw = subprocess.check_output(
    ["xcrun", "simctl", "list", "devices", "available", "-j"],
    text=True,
)
data = json.loads(raw)

def runtime_sort_key(runtime):
    m = re.search(r"iOS[- ](\d+(?:[-.]\d+)*)", runtime)
    if m:
        nums = tuple(int(p) for p in re.split(r"[-.]", m.group(1)))
        return (1, nums, runtime)
    return (0, (), runtime)

devices = []
for runtime, entries in sorted(
    data.get("devices", {}).items(),
    key=lambda item: runtime_sort_key(item[0]),
    reverse=True,
):
    if "iOS" not in runtime:
        continue
    for dev in entries:
        if not dev.get("isAvailable", False):
            continue
        devices.append(dev)

def pick(candidates):
    if not candidates:
        return None
    for dev in candidates:
        if dev.get("state") == "Booted":
            return dev
    return candidates[0]

chosen = None
if selector:
    udid_matches = [d for d in devices if d.get("udid") == selector]
    name_matches = [d for d in devices if d.get("name") == selector]
    chosen = pick(udid_matches) or pick(name_matches)
    if chosen is None:
        sys.stderr.write(f"no available iOS simulator matches '{selector}'\n")
        sys.exit(1)
else:
    preferred = [d for d in devices if d.get("name") == preferred_name]
    iphones = [d for d in devices if d.get("name", "").startswith("iPhone")]
    chosen = pick(preferred) or pick(iphones)
    if chosen is None:
        sys.stderr.write("no available iPhone simulator found\n")
        sys.exit(1)

print(f"{chosen['udid']}\t{chosen['name']}\t{chosen.get('state', 'Unknown')}")
PY
)
IFS=$'\t' read -r SIM_UDID SIM_NAME SIM_STATE <<< "$SIM_INFO"
[[ -n "$SIM_UDID" && -n "$SIM_NAME" ]] || die "failed to parse simulator selection: $SIM_INFO"

if [[ "$SIM_STATE" == "Booted" ]]; then
  SIM_SHUTDOWN_POLICY="kept-running"
  step "using already-booted simulator: $SIM_NAME ($SIM_UDID)"
else
  SIM_SHUTDOWN_POLICY="trap"
  step "booting simulator: $SIM_NAME ($SIM_UDID)"
  BOOTED_UDID="$SIM_UDID"
  BOOTED_BY_SCRIPT=1
  xcrun simctl boot "$SIM_UDID"
  xcrun simctl bootstatus "$SIM_UDID" -b
fi

step "spawn: xcrun simctl spawn $SIM_UDID $TEST_BIN --color never"
xcrun simctl spawn "$SIM_UDID" "$TEST_BIN" --color never

# ── 7. Compile and run FormaUIKitSimProbe inside simulator ──
step "8/${TOTAL_STEPS} compile and run FormaUIKitSimProbe ($IOS_SIM_TRIPLE, Swift 6)"
xcrun --sdk iphonesimulator swiftc \
  -target "$IOS_SIM_TRIPLE" \
  -swift-version 6 \
  -module-name FormaUniFFI \
  -I "$SIM_HEADERS" \
  -emit-module -emit-module-path "$TMP_UNIFFI_DIR/FormaUniFFI.swiftmodule" \
  -emit-library -static -o "$TMP_UNIFFI_DIR/libFormaUniFFI.a" \
  "$UNIFFI_SWIFT"
TMP_UIKIT_BIN=$(mktemp "${TMPDIR:-/tmp}/forma-ios-uikit-probe.XXXXXX")
xcrun --sdk iphonesimulator swiftc \
  -target "$IOS_SIM_TRIPLE" \
  -swift-version 6 \
  -I "$TMP_UNIFFI_DIR" \
  -I "$SIM_HEADERS" \
  -framework UIKit \
  -framework QuartzCore \
  -framework CoreFoundation \
  -framework CoreGraphics \
  -framework CoreText \
  -framework CoreVideo \
  -framework Foundation \
  -framework ImageIO \
  -framework Metal \
  -framework UniformTypeIdentifiers \
  "${SWIFT_SRCS[@]}" \
  "$PROBE_MAIN" \
  "$TMP_UNIFFI_DIR/libFormaUniFFI.a" \
  "$SIM_LIB" \
  -o "$TMP_UIKIT_BIN"
step "spawn: xcrun simctl spawn $SIM_UDID $TMP_UIKIT_BIN"
if [[ -n "${FORMA_IOS_SIM_CAPTURE_OUT:-}" ]]; then
  mkdir -p "$(dirname "$FORMA_IOS_SIM_CAPTURE_OUT")"
  rm -f "$FORMA_IOS_SIM_CAPTURE_OUT"
  PROBE_OUT=$(SIMCTL_CHILD_FORMA_IOS_SIM_CAPTURE_OUT="$FORMA_IOS_SIM_CAPTURE_OUT" xcrun simctl spawn "$SIM_UDID" "$TMP_UIKIT_BIN")
  echo "$PROBE_OUT"
  [[ -s "$FORMA_IOS_SIM_CAPTURE_OUT" ]] || die "expected deterministic capture PNG missing or empty: $FORMA_IOS_SIM_CAPTURE_OUT"
  step "wrote deterministic sim capture PNG: $FORMA_IOS_SIM_CAPTURE_OUT"
else
  PROBE_OUT=$(xcrun simctl spawn "$SIM_UDID" "$TMP_UIKIT_BIN")
  echo "$PROBE_OUT"
fi
if ! printf '%s\n' "$PROBE_OUT" | grep -qF 'FORMA_IOS_UIKIT_SIM_PROBE PASS'; then
  die "FormaUIKitSimProbe output missing expected 'FORMA_IOS_UIKIT_SIM_PROBE PASS' marker"
fi

step "PASS: device='$SIM_NAME' udid=$SIM_UDID test_bin=$TEST_BIN sim_shutdown=$SIM_SHUTDOWN_POLICY"
