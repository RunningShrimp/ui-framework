#!/usr/bin/env bash
# Stage 6C-2c: Android 15 (pixel7_api35) live mobile forma-workbench v2 APK verification.
#
# Preconditions: ANDROID_NDK_HOME (default ~/android-env/sdk/ndk/27.2.12479018),
# ANDROID_SDK_HOME (default ~/android-env/sdk), aarch64-linux-android Rust target,
# and pixel7_api35 AVD (or an attached device).
#
# Evidence written to /tmp/forma-android-e2e/:
#   before.png, sim-default.png, catalog.png, knobs.png, after.png, android-e2e.png,
#   boot-logcat.txt, logcat.txt, interaction-log.txt, ax-tree.json, elf-pt-load.txt,
#   forma-e2e.apk, am-start.txt, taps.txt.

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$SCRIPT_DIR/.." && pwd)

SDK="${ANDROID_SDK_HOME:-$HOME/android-env/sdk}"
NDK="${ANDROID_NDK_HOME:-$SDK/ndk/27.2.12479018}"
BT="$SDK/build-tools/35.0.0"
PLATFORM_JAR="$SDK/platforms/android-35/android.jar"
ADB="$SDK/platform-tools/adb"
JAVA_HOME="${ANDROID_JAVA_HOME:-/Applications/DevEco-Studio.app/Contents/jbr/Contents/Home}"
export JAVA_HOME
export PATH="$JAVA_HOME/bin:$PATH"
CRATE=forma-android-e2e
LIB=libforma_android_e2e.so
TARGET=aarch64-linux-android
PROFILE="${CARGO_PROFILE:-release-small}"
TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/forma-android-target}"
PKG=com.formaui.e2e
EVIDENCE_DIR=/tmp/forma-android-e2e
EMU_PID=""
MAX_APK_BYTES=7340032

case "$(uname -s)" in
  Darwin) HOST_TAG=darwin-x86_64 ;;
  Linux) HOST_TAG=linux-x86_64 ;;
  *) HOST_TAG=windows-x86_64 ;;
esac
NDK_BIN="$NDK/toolchains/llvm/prebuilt/$HOST_TAG/bin"
CLANG="$NDK_BIN/aarch64-linux-android24-clang"
READELF="$NDK_BIN/llvm-readelf"
LLVM_STRIP="$NDK_BIN/llvm-strip"
JAVAC="$JAVA_HOME/bin/javac"

step() { echo "[android-e2e] $*"; }
blocked() { echo "[android-e2e] BLOCKED: $*" >&2; exit 3; }

cleanup() {
  if [[ -n "$EMU_PID" ]]; then
    "$ADB" emu kill >/dev/null 2>&1 || true
    wait "$EMU_PID" 2>/dev/null || true
  fi
}
trap cleanup EXIT

[[ -d "$NDK" ]] || blocked "NDK not found: $NDK"
[[ -x "$CLANG" ]] || blocked "NDK clang not found: $CLANG"
[[ -x "$READELF" ]] || blocked "llvm-readelf not found: $READELF"
[[ -x "$LLVM_STRIP" ]] || blocked "llvm-strip not found: $LLVM_STRIP"
[[ -x "$JAVAC" ]] || blocked "javac not found: $JAVAC"
[[ -f "$PLATFORM_JAR" ]] || blocked "android.jar not found: $PLATFORM_JAR"
[[ -d "$BT" ]] || blocked "build-tools not found: $BT"
[[ -x "$ADB" ]] || blocked "adb not found: $ADB"

rm -rf "$EVIDENCE_DIR"
mkdir -p "$EVIDENCE_DIR"
WORK=$(mktemp -d "$EVIDENCE_DIR/work.XXXXXX")

# ── 1. Build aarch64-linux-android cdylib, strip & verify 16 KiB PT_LOAD alignment ──
step "1/5 build $TARGET cdylib ($PROFILE)"
cd "$REPO_ROOT"
PROFILE_ARGS=()
if [[ "$PROFILE" == "release" ]]; then
  PROFILE_ARGS+=(--release)
elif [[ "$PROFILE" != "debug" ]]; then
  PROFILE_ARGS+=(--profile "$PROFILE")
fi
ANDROID_NDK_HOME="$NDK" \
  CARGO_TARGET_DIR="$TARGET_DIR" \
  CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CLANG" \
  cargo build "${PROFILE_ARGS[@]}" --target "$TARGET" -p "$CRATE"
SO="$TARGET_DIR/$TARGET/$PROFILE/$LIB"
[[ -f "$SO" ]] || blocked "cdylib missing: $SO"

STRIPPED_SO="$WORK/lib/arm64-v8a/$LIB"
mkdir -p "$WORK/lib/arm64-v8a"
"$LLVM_STRIP" --strip-unneeded -o "$STRIPPED_SO" "$SO"

"$READELF" -lW "$STRIPPED_SO" > "$EVIDENCE_DIR/elf-pt-load.txt"
BAD_ALIGN=$(python3 -c 'import sys; bad=[l.split()[-1] for l in open(sys.argv[1]) if l.lstrip().startswith("LOAD ") and int(l.split()[-1],16)<16384]; print("\n".join(bad))' "$EVIDENCE_DIR/elf-pt-load.txt")
if [[ -n "$BAD_ALIGN" ]]; then
  echo "[android-e2e] FAIL: ELF PT_LOAD alignment < 0x4000: $BAD_ALIGN" >&2
  exit 1
fi
SO_BYTES=$(wc -c < "$STRIPPED_SO" | tr -d ' ')
step "stripped .so size: $SO_BYTES bytes"

# ── 2. Compile Java host, dex, assemble, 16 KiB zipalign, sign & verify < 7 MB APK ──
step "2/5 compile Java host, dex, assemble & sign apk (16 KiB aligned)"
mkdir -p "$WORK/classes" "$WORK/dex"
JAVA_SRCS=()
while IFS= read -r java_file; do
  JAVA_SRCS+=("$java_file")
done < <(find "$REPO_ROOT/examples/android-e2e/java/com/formaui/e2e" -name '*.java' | sort)
[[ "${#JAVA_SRCS[@]}" -gt 0 ]] || blocked "no Java sources found under examples/android-e2e/java"
"$JAVAC" --release 11 -cp "$PLATFORM_JAR" -d "$WORK/classes" "${JAVA_SRCS[@]}"
CLASS_FILES=()
while IFS= read -r class_file; do
  CLASS_FILES+=("$class_file")
done < <(find "$WORK/classes" -name '*.class' | sort)
"$BT/d8" --min-api 24 --lib "$PLATFORM_JAR" --output "$WORK/dex" "${CLASS_FILES[@]}"
[[ -f "$WORK/dex/classes.dex" ]] || blocked "classes.dex missing after d8"

cp "$SCRIPT_DIR/android/AndroidManifest.xml" "$WORK/AndroidManifest.xml"
"$BT/aapt2" link -o "$WORK/base.apk" \
  -I "$PLATFORM_JAR" \
  --manifest "$WORK/AndroidManifest.xml"
(cd "$WORK/dex" && zip -q -u "$WORK/base.apk" classes.dex)
(cd "$WORK" && zip -q -0 -u base.apk "lib/arm64-v8a/$LIB")
"$BT/zipalign" -P 16 -f 4 "$WORK/base.apk" "$WORK/aligned.apk"
"$BT/zipalign" -c -P 16 4 "$WORK/aligned.apk"
KEYSTORE="$HOME/.forma-android-debug.keystore"
if [[ ! -f "$KEYSTORE" ]]; then
  step "generate debug keystore"
  "$JAVA_HOME/bin/keytool" -genkeypair -keystore "$KEYSTORE" -alias forma \
    -keyalg RSA -keysize 2048 -validity 10000 \
    -storepass android -keypass android \
    -dname "CN=FormaUI Debug,O=FormaUI,C=CN" >/dev/null 2>&1
fi
"$BT/apksigner" sign --ks "$KEYSTORE" --ks-pass pass:android --key-pass pass:android \
  --out "$WORK/forma-e2e.apk" "$WORK/aligned.apk"
"$BT/apksigner" verify "$WORK/forma-e2e.apk"
cp "$WORK/forma-e2e.apk" "$EVIDENCE_DIR/forma-e2e.apk"
APK_BYTES=$(wc -c < "$EVIDENCE_DIR/forma-e2e.apk" | tr -d ' ')
step "APK size: $APK_BYTES bytes (budget < $MAX_APK_BYTES), .so size: $SO_BYTES bytes"
if (( APK_BYTES >= MAX_APK_BYTES )); then
  echo "[android-e2e] FAIL: APK size $APK_BYTES >= $MAX_APK_BYTES bytes (7 MB)" >&2
  exit 1
fi

# ── 3. Boot pixel7_api35 if needed ──
step "3/5 wait device"
if ! "$ADB" devices | grep -qw "emulator\|device$"; then
  if [[ -x "$SDK/emulator/emulator" ]]; then
    EMU="$SDK/emulator/emulator"
    step "boot pixel7_api35"
    "$EMU" -avd pixel7_api35 -no-snapshot-save -no-audio -no-boot-anim -gpu swiftshader_indirect -no-window >/dev/null 2>&1 &
    EMU_PID=$!
  fi
fi
"$ADB" wait-for-device
for _ in $(seq 1 90); do
  BOOT=$("$ADB" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')
  [[ "$BOOT" == "1" ]] && break
  sleep 2
done
[[ "$("$ADB" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" == "1" ]] \
  || blocked "device did not complete boot"
# Let Android 15 finish post-boot Dynamic Color overlay before launching NativeActivity.
sleep 5
"$ADB" devices

# ── 4. Install, launch & execute full mobile Widgetbook v2 tap flow ──
step "4/5 install & run mobile workbench v2 flow"
"$ADB" uninstall "$PKG" >/dev/null 2>&1 || true
"$ADB" install "$EVIDENCE_DIR/forma-e2e.apk"
"$ADB" logcat -c
"$ADB" shell input keyevent 224 || true
"$ADB" shell wm dismiss-keyguard || true
"$ADB" shell am start -W -n "$PKG/.FormaActivity" | tee "$EVIDENCE_DIR/am-start.txt"

wait_for_log() {
  local pattern="$1"
  local label="$2"
  local timeout_s="${3:-30}"
  for _ in $(seq 1 "$timeout_s"); do
    if "$ADB" logcat -d -s FORMA_E2E:I | grep -qE "$pattern"; then
      return 0
    fi
    sleep 1
  done
  echo "[android-e2e] FAIL: timed out waiting for $label ($pattern)" >&2
  "$ADB" logcat -d -s FORMA_E2E:I > "$EVIDENCE_DIR/logcat.txt" || true
  exit 1
}

tap_action() {
  local action="$1"
  local expect_pattern="$2"
  local log_now line sx sy
  log_now=$("$ADB" logcat -d -s FORMA_E2E:I)
  line=$(echo "$log_now" | grep "e2e_action name=${action} " | tail -n 1 || true)
  if [[ -z "$line" ]]; then
    echo "[android-e2e] FAIL: missing e2e_action for '$action'" >&2
    echo "$log_now" | tail -n 30 >&2
    exit 1
  fi
  sx=$(echo "$line" | sed -n 's/.* sx=\([0-9]*\).*/\1/p')
  sy=$(echo "$line" | sed -n 's/.* sy=\([0-9]*\).*/\1/p')
  if [[ -z "$sx" || -z "$sy" ]]; then
    echo "[android-e2e] FAIL: could not parse coords from: $line" >&2
    exit 1
  fi
  step "tap $action at ($sx, $sy)"
  echo "$action $sx $sy" >> "$EVIDENCE_DIR/taps.txt"
  "$ADB" shell input tap "$sx" "$sy"
  if [[ -n "$expect_pattern" ]]; then
    wait_for_log "$expect_pattern" "state after $action" 15
  fi
  sleep 1
}

wait_for_log 'e2e_boot ready' 'boot ready' 30
sleep 2

# Verify NativeActivity actually holds window focus before capturing/tapping.
for _ in $(seq 1 15); do
  if "$ADB" shell dumpsys window 2>/dev/null | grep -q 'mCurrentFocus=.*com\.formaui\.e2e'; then
    break
  fi
  sleep 1
done

# Step 0: Preview (Light, M3ExpressivePack, Buttons & Variants)
wait_for_log 'e2e_display ' 'display metrics' 5
wait_for_log 'e2e_safe_area ' 'safe area insets' 5
step "capture before.png (Preview tab 0)"
"$ADB" exec-out screencap -p > "$EVIDENCE_DIR/before.png"

# Emit deterministic app-content PNG excluding OS status/navigation/cutout insets (zero clock/bar drift).
"$ADB" logcat -d -s FORMA_E2E:I > "$EVIDENCE_DIR/boot-logcat.txt"
python3 - "$EVIDENCE_DIR/before.png" "$EVIDENCE_DIR/boot-logcat.txt" "$EVIDENCE_DIR/sim-default.png" <<'PY'
import math, re, struct, sys, zlib

in_png, log_path, out_png = sys.argv[1], sys.argv[2], sys.argv[3]
log_text = open(log_path, "r", encoding="utf-8", errors="replace").read()

disp_matches = re.findall(r"e2e_display\s+\d+x\d+\s+logical\s+\d+x\d+\s+render\s+\d+x\d+\s+dpr=([0-9.]+)", log_text)
if not disp_matches:
    sys.stderr.write("ERROR: missing e2e_display dpr in boot-logcat.txt\n")
    sys.exit(1)
dpr = float(disp_matches[-1])
if not math.isfinite(dpr) or dpr <= 0.0:
    sys.stderr.write(f"ERROR: invalid dpr={dpr}\n")
    sys.exit(1)

safe_matches = re.findall(
    r"e2e_safe_area\s+top=([0-9.]+)\s+right=([0-9.]+)\s+bottom=([0-9.]+)\s+left=([0-9.]+)",
    log_text,
)
if not safe_matches:
    sys.stderr.write("ERROR: missing e2e_safe_area in boot-logcat.txt\n")
    sys.exit(1)
top_dp, right_dp, bottom_dp, left_dp = (float(v) for v in safe_matches[-1])

def inset_px(dp: float) -> int:
    # Add 0.1 dp to absorb :.1f formatting truncation in e2e_safe_area logs so no bar edge leaks.
    return 0 if dp <= 0.0 else math.ceil((dp + 0.1) * dpr)

top_px, right_px, bottom_px, left_px = (inset_px(v) for v in (top_dp, right_dp, bottom_dp, left_dp))

def read_png_rgba(path: str):
    data = open(path, "rb").read()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("invalid PNG signature")
    pos = 8
    ihdr = None
    idat = bytearray()
    while pos + 8 <= len(data):
        length = struct.unpack(">I", data[pos:pos + 4])[0]
        ctype = data[pos + 4:pos + 8]
        chunk = data[pos + 8:pos + 8 + length]
        pos += 12 + length
        if ctype == b"IHDR":
            ihdr = struct.unpack(">IIBBBBB", chunk)
        elif ctype == b"IDAT":
            idat.extend(chunk)
        elif ctype == b"IEND":
            break
    if ihdr is None:
        raise ValueError("missing IHDR")
    w, h, bit_depth, color_type, comp, flt, interlace = ihdr
    if bit_depth != 8 or interlace != 0 or color_type not in (2, 6):
        raise ValueError(f"unsupported PNG format depth={bit_depth} color={color_type} interlace={interlace}")
    bpp = 4 if color_type == 6 else 3
    stride = w * bpp
    raw = zlib.decompress(bytes(idat))
    if len(raw) != h * (1 + stride):
        raise ValueError(f"unexpected raw length {len(raw)}")
    recon = bytearray(h * stride)

    def paeth(a: int, b: int, c: int) -> int:
        p = a + b - c
        pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
        if pa <= pb and pa <= pc:
            return a
        return b if pb <= pc else c

    for y in range(h):
        ftype = raw[y * (1 + stride)]
        row_src = y * (1 + stride) + 1
        row_dst = y * stride
        prev_dst = (y - 1) * stride
        for x in range(stride):
            val = raw[row_src + x]
            a = recon[row_dst + x - bpp] if x >= bpp else 0
            b = recon[prev_dst + x] if y > 0 else 0
            c = recon[prev_dst + x - bpp] if (y > 0 and x >= bpp) else 0
            if ftype == 0:
                recon[row_dst + x] = val
            elif ftype == 1:
                recon[row_dst + x] = (val + a) & 0xFF
            elif ftype == 2:
                recon[row_dst + x] = (val + b) & 0xFF
            elif ftype == 3:
                recon[row_dst + x] = (val + ((a + b) >> 1)) & 0xFF
            elif ftype == 4:
                recon[row_dst + x] = (val + paeth(a, b, c)) & 0xFF
            else:
                raise ValueError(f"unsupported PNG filter {ftype}")
    if bpp == 4:
        return w, h, bytes(recon)
    rgba = bytearray(w * h * 4)
    for i in range(w * h):
        rgba[i * 4:i * 4 + 3] = recon[i * 3:i * 3 + 3]
        rgba[i * 4 + 3] = 255
    return w, h, bytes(rgba)

def write_png_rgba(path: str, w: int, h: int, rgba: bytes):
    def chunk(ctype: bytes, body: bytes) -> bytes:
        crc = zlib.crc32(ctype + body) & 0xFFFFFFFF
        return struct.pack(">I", len(body)) + ctype + body + struct.pack(">I", crc)
    stride = w * 4
    raw = bytearray(h * (1 + stride))
    for y in range(h):
        raw[y * (1 + stride)] = 0
        raw[y * (1 + stride) + 1:(y + 1) * (1 + stride)] = rgba[y * stride:(y + 1) * stride]
    ihdr = struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(bytes(raw), 6)) + chunk(b"IEND", b"")
    open(path, "wb").write(png)

w, h, rgba = read_png_rgba(in_png)
x0, y0 = min(left_px, w), min(top_px, h)
x1, y1 = max(x0, w - right_px), max(y0, h - bottom_px)
cw, ch = x1 - x0, y1 - y0
if cw <= 0 or ch <= 0:
    sys.stderr.write(f"ERROR: invalid cropped sim-default dims {cw}x{ch} from {w}x{h} insets=({top_px},{right_px},{bottom_px},{left_px})\n")
    sys.exit(1)
cropped = bytearray(cw * ch * 4)
for y in range(ch):
    src_off = ((y0 + y) * w + x0) * 4
    dst_off = y * cw * 4
    cropped[dst_off:dst_off + cw * 4] = rgba[src_off:src_off + cw * 4]
first = bytes(cropped[:4])
if not any(bytes(cropped[i:i + 4]) != first for i in range(4, len(cropped), 4)):
    sys.stderr.write("ERROR: cropped sim-default.png is blank/uniform\n")
    sys.exit(1)
write_png_rgba(out_png, cw, ch, bytes(cropped))
print(f"wrote sim-default.png: {cw}x{ch} (cropped from {w}x{h}, insets px t={top_px} r={right_px} b={bottom_px} l={left_px}, dpr={dpr:.3f})")
PY

# Step 1: Catalog (12 stories)
tap_action "mobile:1" 'e2e_state .* tab=1 '
step "capture catalog.png (Catalog tab 1)"
"$ADB" exec-out screencap -p > "$EVIDENCE_DIR/catalog.png"

# Step 2: Select Ergonomic Form Card -> auto-switches to Preview tab 0
tap_action "case:ergonomic-form-card" 'e2e_state .* tab=0 case=ergonomic-form-card '

# Step 3: Knobs tab -> section=1 (Security), cloud_sync=false
tap_action "mobile:2" 'e2e_state .* tab=2 case=ergonomic-form-card '
tap_action "knob:enum:section:1" 'e2e_state .* tab=2 case=ergonomic-form-card .*k\.section=e%3A1'
tap_action "knob:bool:cloud_sync" 'e2e_state .* tab=2 case=ergonomic-form-card .*k\.cloud_sync=b%3Afalse'
step "capture knobs.png (Knobs tab 2)"
"$ADB" exec-out screencap -p > "$EVIDENCE_DIR/knobs.png"

# Step 4: Addons tab -> Dark + DTCG JSON (Sunset Amber)
tap_action "mobile:3" 'e2e_state .* tab=3 case=ergonomic-form-card '
tap_action "theme:dark" 'e2e_state .* tab=3 case=ergonomic-form-card theme=dark '
tap_action "brand:dtcg" 'e2e_state .* tab=3 case=ergonomic-form-card theme=dark brand=dtcg '

# Step 5: Preview tab -> Dark DTCG JSON Ergonomic Form Card
tap_action "mobile:0" 'e2e_state .* tab=0 case=ergonomic-form-card theme=dark brand=dtcg '
step "capture after.png (Preview tab 0 Dark DTCG)"
"$ADB" exec-out screencap -p > "$EVIDENCE_DIR/after.png"
cp "$EVIDENCE_DIR/after.png" "$EVIDENCE_DIR/android-e2e.png"

# Step 6: Android 15 Predictive Back (OnBackInvokedCallback) before soft keyboard opens
step "inject system Back keyevent (4)"
"$ADB" shell input keyevent 4
wait_for_log 'e2e_back count=' 'predictive back callback' 5

# Step 7: IME / text input commit on Catalog tab (SearchInput visible, case preserved)
tap_action "mobile:1" 'e2e_state .* tab=1 case=ergonomic-form-card '
step "inject IME text: FormaIME"
"$ADB" shell input text FormaIME
wait_for_log 'e2e_ime len=[1-9][0-9]* query=.*FormaIME' 'IME text commit (FormaIME)' 15

# Capture full FORMA_E2E logcat before exit/stop.
"$ADB" logcat -d -s FORMA_E2E:I > "$EVIDENCE_DIR/logcat.txt"
cp "$EVIDENCE_DIR/logcat.txt" "$EVIDENCE_DIR/interaction-log.txt"

# Extract latest live AX JSON from logcat chunks.
python3 - "$EVIDENCE_DIR/logcat.txt" "$EVIDENCE_DIR/ax-tree.json" <<'PY'
import json, re, sys
log_path, out_path = sys.argv[1], sys.argv[2]
text = open(log_path, "r", encoding="utf-8", errors="replace").read()
pat = re.compile(r"e2e_ax_json i=(\d+) n=(\d+) data=(.*)")
dumps = []
cur = {}
cur_n = None
for line in text.splitlines():
    m = pat.search(line)
    if not m:
        continue
    i, n, data = int(m.group(1)), int(m.group(2)), m.group(3)
    if i == 0:
        cur = {}
        cur_n = n
    cur[i] = data
    if cur_n is not None and len(cur) == cur_n:
        dumps.append("".join(cur[k] for k in range(cur_n)))
        cur = {}
        cur_n = None
if not dumps:
    sys.stderr.write("ERROR: no complete e2e_ax_json dump found in logcat\n")
    sys.exit(1)
obj = json.loads(dumps[-1])
with open(out_path, "w", encoding="utf-8") as f:
    json.dump(obj, f, indent=2, ensure_ascii=False)
    f.write("\n")
print(f"extracted ax-tree.json: {obj['shell']['node_count']} shell nodes, case={obj['preview'].get('case_id')}")
PY

# Wait cleanly for app auto-finish (or stop gracefully).
"$ADB" shell am force-stop "$PKG" >/dev/null 2>&1 || true

# ── 5. Evidence summary ──
step "5/5 evidence summary"
E2E_INPUTS=$(grep -c 'e2e_input' "$EVIDENCE_DIR/logcat.txt" || true)
E2E_IME=$(grep -cE 'e2e_ime len=[1-9][0-9]* query=.*FormaIME' "$EVIDENCE_DIR/logcat.txt" || true)
shasum -a 256 \
  "$EVIDENCE_DIR/before.png" \
  "$EVIDENCE_DIR/sim-default.png" \
  "$EVIDENCE_DIR/catalog.png" \
  "$EVIDENCE_DIR/knobs.png" \
  "$EVIDENCE_DIR/after.png" \
  "$EVIDENCE_DIR/android-e2e.png" \
  "$EVIDENCE_DIR/logcat.txt" \
  "$EVIDENCE_DIR/ax-tree.json" \
  "$EVIDENCE_DIR/elf-pt-load.txt" \
  "$EVIDENCE_DIR/forma-e2e.apk"
step "PASS: e2e_input=$E2E_INPUTS e2e_ime=$E2E_IME; evidence=$EVIDENCE_DIR"
