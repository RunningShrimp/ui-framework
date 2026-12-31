#!/usr/bin/env bash
# Build (and optionally sign + smoke-test) the HarmonyOS NEXT Stage-model ArkTS + XComponent host
# (`examples/forma-ohos-host`) backed by `bindings/forma-ohos-napi`.
#
# Zero checked-in keys/certs/passwords (`SPEC-V3-03-R4`); all ephemeral certs and scratch workdirs
# live strictly outside the repository and are cleaned up on EXIT.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd -P)"
HOST_DIR="$REPO_ROOT/examples/forma-ohos-host"
NAPI_MANIFEST="$REPO_ROOT/bindings/forma-ohos-napi/Cargo.toml"
NAPI_LOCK="$REPO_ROOT/bindings/forma-ohos-napi/Cargo.lock"
DEVECO_ROOT="${DEVECO_STUDIO_HOME:-/Applications/DevEco-Studio.app/Contents}"

OUT_DIR="/tmp/forma-ohos-host-build"
SIGN_AND_TEST=0
EMU_NAME="Mate 90 Pro"
EMU_PORT="10002"
BUNDLE_NAME="com.forma.ohoshost"
COMPAT_API="12"
RUN_WAIT_SECS=20

usage() {
  cat <<'EOF'
Usage:
  scripts/build-ohos-host.sh [--out <dir>] [--bundle <name>] [--compat-api <api>]
  scripts/build-ohos-host.sh --sign-and-test --emulator <name> [--hdc-port <port>] [--out <dir>] [--bundle <name>] [--compat-api <api>]

Options:
  --out <dir>            Output directory for entry-unsigned.hap (and entry-signed.hap in --sign-and-test)
                         (default: /tmp/forma-ohos-host-build)
  --sign-and-test        Generate ephemeral external dev certs, sign HAP, boot emulator, install, launch,
                         verify rust_so=1 + SURFACE_CREATED + dark=0 ax=4 + dark=1 ax=4 + AVOID_AREA ok=true + IME_COMPOSITION began=1 updated=1 ended=1 cancelled=1 ok=true + TEXT_INPUT rc=1 ok=true + FHMC_ROUNDTRIP ok=true,
                         uninstall, and stop emulator
  --emulator <name>      DevEco emulator name (default: "Mate 90 Pro")
  --hdc-port <port>      Local hdc TCP port (default: 10002)
  --bundle <name>        Bundle name (default: com.forma.ohoshost)
  --compat-api <api>     Compatible API version (default: 12)
  -h, --help             Show this help

Environment:
  DEVECO_STUDIO_HOME     DevEco Studio Contents dir (default: /Applications/DevEco-Studio.app/Contents)
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --out)
      [[ $# -ge 2 && -n "$2" ]] || { echo "ERROR: --out requires a directory" >&2; exit 2; }
      OUT_DIR="$2"
      shift 2
      ;;
    --sign-and-test)
      SIGN_AND_TEST=1
      shift
      ;;
    --emulator)
      [[ $# -ge 2 && -n "$2" ]] || { echo "ERROR: --emulator requires a value" >&2; exit 2; }
      EMU_NAME="$2"
      shift 2
      ;;
    --hdc-port)
      [[ $# -ge 2 && "$2" =~ ^[0-9]+$ ]] || { echo "ERROR: --hdc-port requires a numeric port" >&2; exit 2; }
      EMU_PORT="$2"
      shift 2
      ;;
    --bundle)
      [[ $# -ge 2 && "$2" =~ ^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z0-9_]+)+$ ]] || {
        echo "ERROR: --bundle must match reverse-DNS format: ${2:-<empty>}" >&2
        exit 2
      }
      BUNDLE_NAME="$2"
      shift 2
      ;;
    --compat-api)
      [[ $# -ge 2 && "$2" =~ ^[0-9]+$ ]] || { echo "ERROR: --compat-api requires a numeric API" >&2; exit 2; }
      COMPAT_API="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "ERROR: unknown argument: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

EMULATOR="$DEVECO_ROOT/tools/emulator/Emulator"
HDC="$DEVECO_ROOT/sdk/default/openharmony/toolchains/hdc"
RESTOOL="$DEVECO_ROOT/sdk/default/openharmony/toolchains/restool"
PACK_JAR="$DEVECO_ROOT/sdk/default/openharmony/toolchains/lib/app_packing_tool.jar"
ES2ABC="$DEVECO_ROOT/sdk/default/openharmony/ets/build-tools/ets-loader/bin/ark/build-mac/bin/es2abc"
LLVM_BIN="$DEVECO_ROOT/sdk/default/openharmony/native/llvm/bin"
CLANG="$LLVM_BIN/clang"
CLANGXX="$LLVM_BIN/clang++"
LLVM_AR="$LLVM_BIN/llvm-ar"
LLVM_STRIP="$LLVM_BIN/llvm-strip"
SYSROOT="$DEVECO_ROOT/sdk/default/openharmony/native/sysroot"
JAVA_BIN="${JAVA_HOME:-$DEVECO_ROOT/jbr/Contents/Home}/bin/java"
if [[ ! -x "$JAVA_BIN" ]]; then
  JAVA_BIN="$(command -v java || true)"
fi

for tool in "$RESTOOL" "$ES2ABC" "$CLANG" "$CLANGXX" "$LLVM_AR" "$LLVM_STRIP" "$JAVA_BIN"; do
  if [[ -z "$tool" || ! -x "$tool" ]]; then
    echo "ERROR: required executable not found: ${tool:-<empty>}" >&2
    exit 1
  fi
done
if [[ ! -f "$PACK_JAR" ]]; then
  echo "ERROR: app_packing_tool.jar not found at '$PACK_JAR'" >&2
  exit 1
fi
for host_cmd in cargo python3; do
  command -v "$host_cmd" >/dev/null 2>&1 || { echo "ERROR: $host_cmd not found in PATH" >&2; exit 1; }
done

if [[ "$SIGN_AND_TEST" -eq 1 ]]; then
  for tool in "$EMULATOR" "$HDC"; do
    if [[ ! -x "$tool" ]]; then
      echo "ERROR: required emulator tool not found: $tool" >&2
      exit 1
    fi
  done
  # RAM safety guard: refuse to boot HarmonyOS emulator alongside any running Parallels VM.
  if command -v prlctl >/dev/null 2>&1; then
    PRL_STATE="$(prlctl list -a 2>/dev/null || true)"
    if echo "$PRL_STATE" | awk 'NR>1 {print $2}' | grep -qx 'running'; then
      echo "ERROR: at least one Parallels VM is running; suspend it before booting '$EMU_NAME'." >&2
      echo "$PRL_STATE" >&2
      exit 1
    fi
  fi
fi

HAD_NAPI_LOCK=0
if [[ -f "$NAPI_LOCK" ]]; then
  HAD_NAPI_LOCK=1
fi

TMP_BASE="${TMPDIR:-/tmp}"
WORK_DIR="$(mktemp -d "${TMP_BASE%/}/forma-ohos-host.XXXXXX")"
CERTS_DIR=""
PKG_DIR="$WORK_DIR/pkg"
TARGET="127.0.0.1:${EMU_PORT}"
EMU_PID=""
STARTED_EMU=0

stop_emulator() {
  "$EMULATOR" -stop "$EMU_NAME" >/dev/null 2>&1 || true
  for _ in $(seq 1 20); do
    local emu_details is_running
    emu_details="$("$EMULATOR" -list -details 2>/dev/null || true)"
    is_running="$(printf '%s' "$emu_details" | python3 -c '
import json, sys
target = sys.argv[1]
try:
    data = json.load(sys.stdin)
except Exception:
    sys.exit(0)
if isinstance(data, list):
    for entry in data:
        if isinstance(entry, dict) and entry.get("name") == target:
            val = entry.get("isRunning")
            if isinstance(val, bool):
                print("true" if val else "false")
            elif val is not None:
                print(str(val).strip().lower())
            break
' "$EMU_NAME" 2>/dev/null || true)"
    if [[ "$is_running" == "false" ]]; then
      break
    fi
    sleep 1
  done
  if [[ -n "$EMU_PID" ]]; then
    kill "$EMU_PID" >/dev/null 2>&1 || true
  fi
}

cleanup() {
  local rc=$?
  set +e
  if [[ "$SIGN_AND_TEST" -eq 1 && -x "$HDC" ]]; then
    "$HDC" -t "$TARGET" shell "rm -f /data/local/tmp/forma_ohos_probe.txt /data/local/tmp/forma_ohos_host.hap" >/dev/null 2>&1 || true
    "$HDC" -t "$TARGET" uninstall "$BUNDLE_NAME" >/dev/null 2>&1 || true
    "$HDC" tconn "$TARGET" -remove >/dev/null 2>&1 || true
  fi
  if [[ "$STARTED_EMU" -eq 1 && -x "$EMULATOR" ]]; then
    stop_emulator
  fi
  if [[ -n "$CERTS_DIR" && -d "$CERTS_DIR" ]]; then
    rm -rf "$CERTS_DIR"
  fi
  if [[ -d "$WORK_DIR" ]]; then
    rm -rf "$WORK_DIR"
  fi
  if [[ "$HAD_NAPI_LOCK" -eq 0 && -f "$NAPI_LOCK" ]]; then
    rm -f "$NAPI_LOCK"
  fi
  exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

mkdir -p "$OUT_DIR" "$PKG_DIR/ets" "$PKG_DIR/libs/arm64-v8a" "$WORK_DIR/res-in" "$WORK_DIR/res-out"

cat > "$WORK_DIR/ohos-clang.sh" <<EOF
#!/usr/bin/env bash
exec "${CLANG}" --target=aarch64-linux-ohos --sysroot="${SYSROOT}" "\$@"
EOF
chmod +x "$WORK_DIR/ohos-clang.sh"

export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_OHOS_LINKER="$WORK_DIR/ohos-clang.sh"
export CC_aarch64_unknown_linux_ohos="$WORK_DIR/ohos-clang.sh"
export CXX_aarch64_unknown_linux_ohos="$CLANGXX"
export AR_aarch64_unknown_linux_ohos="$LLVM_AR"

cat > "$WORK_DIR/discard-eh.lds" <<'EOF'
SECTIONS {
  /DISCARD/ : {
    *(.eh_frame)
    *(.eh_frame.*)
    *(.eh_frame_hdr)
    *(.gcc_except_table)
    *(.gcc_except_table.*)
  }
} INSERT AFTER .text;
EOF

echo "=== [1/4] Building libforma_ohos_napi.so (aarch64-unknown-linux-ohos cdylib) ==="
# LLD discards unwind sections for release-small (panic = "abort") to stay <= 2,500,000 B;
# capi.rs maps recoverable errors via explicit Result -> i32/i64 codes with zero catch_unwind.
RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-C force-unwind-tables=no" \
cargo rustc --offline --manifest-path "$NAPI_MANIFEST" \
  --profile release-small --lib --crate-type cdylib \
  --target aarch64-unknown-linux-ohos -- \
  -C link-arg=-Wl,--no-eh-frame-hdr \
  -C link-arg=-Wl,-T,"$WORK_DIR/discard-eh.lds"
cp "$REPO_ROOT/bindings/forma-ohos-napi/target/aarch64-unknown-linux-ohos/release-small/libforma_ohos_napi.so" \
  "$PKG_DIR/libs/arm64-v8a/libforma_ohos_napi.so"
"$LLVM_STRIP" "$PKG_DIR/libs/arm64-v8a/libforma_ohos_napi.so"
MAX_OHOS_NAPI_SO_BYTES=2500000
OHOS_NAPI_SO_BYTES=$(wc -c < "$PKG_DIR/libs/arm64-v8a/libforma_ohos_napi.so" | tr -d '[:space:]')
echo "libforma_ohos_napi.so stripped: ${OHOS_NAPI_SO_BYTES} / ${MAX_OHOS_NAPI_SO_BYTES} B"
if [[ "$OHOS_NAPI_SO_BYTES" -gt "$MAX_OHOS_NAPI_SO_BYTES" ]]; then
  echo "ERROR: libforma_ohos_napi.so stripped (${OHOS_NAPI_SO_BYTES} B) > ${MAX_OHOS_NAPI_SO_BYTES} B" >&2
  exit 1
fi

echo "=== [2/4] Building libforma_ohos_host.so (OH_NativeXComponent + NAPI glue) ==="
"$CLANGXX" --target=aarch64-linux-ohos --sysroot="$SYSROOT" \
  -std=c++17 -shared -fPIC -Os -fno-exceptions -fno-rtti -ffunction-sections -fdata-sections -Wl,--gc-sections -Wall -Wextra -Werror \
  -nostdlib++ \
  -o "$PKG_DIR/libs/arm64-v8a/libforma_ohos_host.so" \
  "$HOST_DIR/entry/src/main/cpp/forma_xcomponent_napi.cpp" \
  -lace_ndk.z -lace_napi.z -lnative_window -lhilog_ndk.z -ldl
"$LLVM_STRIP" "$PKG_DIR/libs/arm64-v8a/libforma_ohos_host.so"

echo "=== [3/4] Compiling ArkTS bytecode (es2abc) + resources (restool) ==="
cat > "$WORK_DIR/EntryAbility.js" <<EOF
import UIAbility from '@ohos:app.ability.UIAbility';
import deviceInfo from '@ohos:deviceInfo';
import display from '@ohos:display';
import hilog from '@ohos:hilog';
import window from '@ohos:window';

const LOG_DOMAIN = 0xF026;
const LOG_TAG = 'FORMA_OHOS';
const MAX_PC_WINDOWS = 32;
const MAX_WINDOW_NAME_LEN = 128;
const MAX_WINDOW_TITLE_LEN = 256;
const MAX_PC_WINDOW_DIM = 8192;

function hasControlChar(value) {
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (code <= 0x1f || code === 0x7f) {
      return true;
    }
  }
  return false;
}

function loadFormaHost() {
  try {
    let mod = globalThis.requireNapi('forma_ohos_host', true, '${BUNDLE_NAME}/entry');
    if (!mod || typeof mod.onAvoidArea !== 'function') {
      mod = globalThis.requireNapi('forma_ohos_host', true);
    }
    if (!mod || typeof mod.onAvoidArea !== 'function') {
      mod = globalThis.requireNapi('forma_ohos_host');
    }
    if (!mod || typeof mod.onAvoidArea !== 'function') {
      hilog.warn(LOG_DOMAIN, LOG_TAG, 'requireNapi(forma_ohos_host) returned %{public}s', String(mod));
    }
    return mod;
  } catch (err) {
    hilog.error(LOG_DOMAIN, LOG_TAG, 'requireNapi(forma_ohos_host) failed: %{public}s', String(err));
    return undefined;
  }
}

function avoidAreaTypeName(areaType) {
  if (window && window.AvoidAreaType) {
    if (areaType === window.AvoidAreaType.TYPE_SYSTEM) return 'system';
    if (areaType === window.AvoidAreaType.TYPE_CUTOUT) return 'cutout';
    if (areaType === window.AvoidAreaType.TYPE_KEYBOARD) return 'ime';
    if (areaType === window.AvoidAreaType.TYPE_NAVIGATION_INDICATOR) return 'navigation';
  }
  return 'system';
}

function isPcDeviceType(raw) {
  if (typeof raw !== 'string') return false;
  const normalized = raw.trim().toLowerCase();
  return normalized === '2in1' || normalized === 'pc';
}

function foldStateCode(status) {
  if (display && display.FoldStatus) {
    if (status === display.FoldStatus.FOLD_STATUS_EXPANDED) return 1;
    if (status === display.FoldStatus.FOLD_STATUS_HALF_FOLDED) return 2;
    if (status === display.FoldStatus.FOLD_STATUS_FOLDED) return 3;
  }
  return 0;
}

export default class EntryAbility extends UIAbility {
  onCreate(want, launchParam) {
    this.formaHost = loadFormaHost();
    let rawDeviceType = '';
    try {
      rawDeviceType = (deviceInfo && typeof deviceInfo.deviceType === 'string')
        ? deviceInfo.deviceType
        : '';
    } catch (err) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'deviceInfo.deviceType failed: %{public}s', String(err));
    }
    this.isPcFormFactor = isPcDeviceType(rawDeviceType);
    this.contentLoaded = false;
    this.pcDecorConfigured = false;
    this.childWindows = new Map();
    this.pendingChildWindows = new Set();
    this.windowStageEpoch = 0;
    const isDark = Boolean(this.context && this.context.config && this.context.config.colorMode === 0);
    this.syncAppearance(isDark);
    hilog.warn(
      LOG_DOMAIN,
      LOG_TAG,
      'FORMA_OHOS_FORM_FACTOR pc=%{public}d',
      this.isPcFormFactor ? 1 : 0
    );
    hilog.warn(
      LOG_DOMAIN,
      LOG_TAG,
      'EntryAbility onCreate reason=%{public}d deviceType=%{public}s pc=%{public}s',
      launchParam ? launchParam.launchReason : -1,
      rawDeviceType,
      String(this.isPcFormFactor)
    );
    if (this.formaHost && want && want.parameters && want.parameters.fhmc instanceof ArrayBuffer) {
      const ok = this.formaHost.restoreContinuity(want.parameters.fhmc);
      hilog.warn(LOG_DOMAIN, LOG_TAG, 'FHMC restore ok=%{public}s', String(ok));
    }
  }

  onContinue(wantParam) {
    if (!this.formaHost || typeof this.formaHost.exportContinuity !== 'function') {
      return 1;
    }
    const packet = this.formaHost.exportContinuity();
    if (packet && packet.byteLength > 0) {
      wantParam.fhmc = packet;
      hilog.warn(LOG_DOMAIN, LOG_TAG, 'FHMC export bytes=%{public}d', packet.byteLength);
      return 0;
    }
    return 1;
  }

  // DevEco SDK @ohos.app.ability.Configuration exposes colorMode only (no contrastMode or
  // reducedMotion getters/observers), so contrastMode=0 (Standard) and reducedMotion=false
  // are passed honestly until OHOS exposes OS getters.
  syncAppearance(dark) {
    if (!this.formaHost) return;
    if (typeof this.formaHost.setAppearance === 'function') {
      this.formaHost.setAppearance(this.isPcFormFactor, dark, 0, false);
      return;
    }
    if (typeof this.formaHost.setFormFactor === 'function') {
      this.formaHost.setFormFactor(this.isPcFormFactor);
    }
    if (typeof this.formaHost.setDarkMode === 'function') {
      this.formaHost.setDarkMode(dark);
    }
  }

  onConfigurationUpdate(newConfig) {
    if (!this.formaHost || !newConfig) return;
    const isDark = newConfig.colorMode === 0;
    this.syncAppearance(isDark);
  }

  onWindowStageCreate(windowStage) {
    if (this.formaHost && this.context && this.context.config) {
      this.syncAppearance(this.context.config.colorMode === 0);
    }
    try {
      windowStage.getMainWindow((err, win) => {
        if (err && err.code !== 0) {
          hilog.error(LOG_DOMAIN, LOG_TAG, 'getMainWindow failed code=%{public}d', err.code);
          return;
        }
        if (!win) return;
        this.mainWindow = win;
        const sendArea = (areaType, area) => {
          if (!this.formaHost || !area) return;
          const payload = JSON.stringify({
            type: avoidAreaTypeName(areaType),
            top: area.topRect ? area.topRect.height : 0,
            right: area.rightRect ? area.rightRect.width : 0,
            bottom: area.bottomRect ? area.bottomRect.height : 0,
            left: area.leftRect ? area.leftRect.width : 0
          });
          this.formaHost.onAvoidArea(payload);
        };
        try {
          if (window && window.AvoidAreaType) {
            [
              window.AvoidAreaType.TYPE_SYSTEM,
              window.AvoidAreaType.TYPE_CUTOUT,
              window.AvoidAreaType.TYPE_KEYBOARD,
              window.AvoidAreaType.TYPE_NAVIGATION_INDICATOR
            ].forEach((t) => {
              try { sendArea(t, win.getWindowAvoidArea(t)); } catch (_) {}
            });
          }
          win.on('avoidAreaChange', (data) => {
            if (data) sendArea(data.type, data.area);
          });
          win.on('windowSizeChange', (size) => {
            if (this.formaHost && size) {
              this.formaHost.onWindowResize(size.width, size.height);
            }
          });
          if (display && typeof display.isFoldable === 'function' &&
              this.formaHost && typeof this.formaHost.onFoldPosture === 'function') {
            const pushFold = (status) => {
              try {
                let x = 0, y = 0, w = 0, h = 0;
                const region = typeof display.getCurrentFoldCreaseRegion === 'function'
                  ? display.getCurrentFoldCreaseRegion()
                  : undefined;
                if (region && region.creaseRects && region.creaseRects.length > 0) {
                  const first = region.creaseRects[0];
                  x = first.left || 0;
                  y = first.top || 0;
                  w = first.width || 0;
                  h = first.height || 0;
                }
                this.formaHost.onFoldPosture(true, foldStateCode(status), x, y, w, h);
              } catch (_) {}
            };
            try {
              if (display.isFoldable()) {
                pushFold(display.getFoldStatus());
                display.on('foldStatusChange', (status) => pushFold(status));
                this.foldListenerRegistered = true;
              }
            } catch (_) {}
          }
        } catch (err2) {
          hilog.error(LOG_DOMAIN, LOG_TAG, 'window listener setup failed: %{public}s', String(err2));
        }
        this.applyPcWindowChrome();
      });
    } catch (err) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'getMainWindow threw: %{public}s', String(err));
    }

    windowStage.loadContent('pages/Index', (err) => {
      if (err && err.code !== 0) {
        hilog.error(LOG_DOMAIN, LOG_TAG, 'loadContent failed code=%{public}d', err.code);
        return;
      }
      this.contentLoaded = true;
      this.applyPcWindowChrome();
      hilog.warn(LOG_DOMAIN, LOG_TAG, 'FORMA_OHOS_PAGE_LOADED');
    });
  }

  onWindowStageDestroy() {
    this.windowStageEpoch = (this.windowStageEpoch || 0) + 1;
    this.contentLoaded = false;
    this.pcDecorConfigured = false;
    if (this.childWindows) {
      const children = Array.from(this.childWindows.entries());
      this.childWindows.clear();
      children.forEach((entry) => {
        const childName = entry[0];
        const child = entry[1];
        if (child && typeof child.destroyWindow === 'function') {
          child.destroyWindow().catch((err) => {
            hilog.error(LOG_DOMAIN, LOG_TAG, 'destroyWindow failed name=%{public}s err=%{public}s', childName, String(err));
          });
        }
      });
    }
    if (this.pendingChildWindows) {
      this.pendingChildWindows.clear();
    }
    if (this.foldListenerRegistered) {
      try {
        display.off('foldStatusChange');
      } catch (_) {}
      this.foldListenerRegistered = false;
    }
    if (this.mainWindow) {
      try {
        this.mainWindow.off('avoidAreaChange');
        this.mainWindow.off('windowSizeChange');
      } catch (_) {}
      this.mainWindow = undefined;
    }
  }

  async createPcWindow(name, options) {
    if (!this.isPcFormFactor) {
      hilog.warn(LOG_DOMAIN, LOG_TAG, 'FORMA_OHOS_PC_WINDOW_REJECTED formFactor=mobile name=%{public}s', String(name));
      return undefined;
    }
    if (typeof name !== 'string') {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow invalid name type');
      return undefined;
    }
    const trimmed = name.trim();
    if (trimmed.length === 0 || trimmed !== name || trimmed.length > MAX_WINDOW_NAME_LEN || hasControlChar(trimmed)) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow invalid name=%{public}s', name);
      return undefined;
    }
    const opts = options || {};
    const hasWidth = opts.width !== undefined;
    const hasHeight = opts.height !== undefined;
    if (hasWidth !== hasHeight) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow requires both width and height name=%{public}s', trimmed);
      return undefined;
    }
    if (hasWidth && (typeof opts.width !== 'number' || typeof opts.height !== 'number' ||
        !Number.isFinite(opts.width) || !Number.isFinite(opts.height) ||
        opts.width <= 0 || opts.height <= 0 ||
        opts.width > MAX_PC_WINDOW_DIM || opts.height > MAX_PC_WINDOW_DIM)) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow invalid size name=%{public}s', trimmed);
      return undefined;
    }
    const hasX = opts.x !== undefined;
    const hasY = opts.y !== undefined;
    if (hasX !== hasY) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow requires both x and y name=%{public}s', trimmed);
      return undefined;
    }
    if (hasX && (typeof opts.x !== 'number' || typeof opts.y !== 'number' ||
        !Number.isFinite(opts.x) || !Number.isFinite(opts.y))) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow invalid position name=%{public}s', trimmed);
      return undefined;
    }
    if (opts.decorEnabled !== undefined && typeof opts.decorEnabled !== 'boolean') {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow invalid decorEnabled name=%{public}s', trimmed);
      return undefined;
    }
    if (opts.title !== undefined && (typeof opts.title !== 'string' ||
        opts.title.length > MAX_WINDOW_TITLE_LEN || hasControlChar(opts.title))) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow invalid title name=%{public}s', trimmed);
      return undefined;
    }
    if (opts.displayId !== undefined && (typeof opts.displayId !== 'number' ||
        !Number.isFinite(opts.displayId) || opts.displayId < 0)) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow invalid displayId name=%{public}s', trimmed);
      return undefined;
    }
    if (!this.childWindows) this.childWindows = new Map();
    if (!this.pendingChildWindows) this.pendingChildWindows = new Set();
    if (this.childWindows.has(trimmed) || this.pendingChildWindows.has(trimmed)) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow duplicate name=%{public}s', trimmed);
      return undefined;
    }
    if (this.childWindows.size + this.pendingChildWindows.size >= MAX_PC_WINDOWS) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow cap reached max=%{public}d', MAX_PC_WINDOWS);
      return undefined;
    }
    if (!this.mainWindow) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow missing mainWindow name=%{public}s', trimmed);
      return undefined;
    }
    if (!window || typeof window.createWindow !== 'function') {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'window.createWindow unavailable name=%{public}s', trimmed);
      return undefined;
    }
    const epoch = this.windowStageEpoch || 0;
    let parentId = undefined;
    try {
      if (typeof this.mainWindow.getWindowProperties === 'function') {
        const props = this.mainWindow.getWindowProperties();
        if (props && typeof props.id === 'number') {
          parentId = props.id;
        }
      }
    } catch (err) {
      hilog.warn(LOG_DOMAIN, LOG_TAG, 'getWindowProperties failed name=%{public}s err=%{public}s', trimmed, String(err));
    }
    // Note: title is ignored by OHOS when decorEnabled is false (@ohos.window.d.ts:1466-1472).
    // Both window.createWindow overloads list SYSTEM_FLOAT_WINDOW in SDK docs (d.ts:1921-1925,1954-1958);
    // TYPE_DIALOG without that permission is tracked as PENDING-HARDWARE-OHOS.
    const config = {
      name: trimmed,
      windowType: (window.WindowType && typeof window.WindowType.TYPE_DIALOG === 'number')
        ? window.WindowType.TYPE_DIALOG
        : 16,
      ctx: this.context,
      decorEnabled: opts.decorEnabled === true
    };
    if (parentId !== undefined) config.parentId = parentId;
    if (opts.displayId !== undefined) config.displayId = opts.displayId;
    if (opts.title !== undefined) config.title = opts.title;

    this.pendingChildWindows.add(trimmed);
    try {
      const child = await window.createWindow(config);
      if (!this.mainWindow || (this.windowStageEpoch || 0) !== epoch) {
        try {
          await child.destroyWindow();
        } catch (destroyErr) {
          hilog.error(LOG_DOMAIN, LOG_TAG, 'destroyWindow after teardown failed name=%{public}s err=%{public}s', trimmed, String(destroyErr));
        }
        return undefined;
      }
      try {
        // PENDING-HARDWARE-OHOS: forma_xcomponent_napi.cpp:156 holds a single global HostState g_state;
        // secondary window XComponent surface routing is deferred beyond Wave 43 Task 4.
        if (typeof child.setUIContent === 'function') {
          await child.setUIContent('pages/Index');
        } else if (typeof child.loadContent === 'function') {
          await child.loadContent('pages/Index');
        } else {
          throw new Error('child window lacks setUIContent/loadContent');
        }
        if (hasWidth && hasHeight) {
          await child.resize(opts.width, opts.height);
        }
        if (hasX && hasY) {
          await child.moveWindowTo(opts.x, opts.y);
        }
        await child.showWindow();
      } catch (setupErr) {
        try {
          await child.destroyWindow();
        } catch (destroyErr) {
          hilog.error(LOG_DOMAIN, LOG_TAG, 'destroyWindow after setup failure name=%{public}s err=%{public}s', trimmed, String(destroyErr));
        }
        throw setupErr;
      }
      if (!this.mainWindow || (this.windowStageEpoch || 0) !== epoch) {
        try {
          await child.destroyWindow();
        } catch (destroyErr) {
          hilog.error(LOG_DOMAIN, LOG_TAG, 'destroyWindow before register failed name=%{public}s err=%{public}s', trimmed, String(destroyErr));
        }
        return undefined;
      }
      this.childWindows.set(trimmed, child);
      hilog.warn(LOG_DOMAIN, LOG_TAG, 'FORMA_OHOS_PC_WINDOW_CREATED name=%{public}s count=%{public}d', trimmed, this.childWindows.size);
      return child;
    } catch (err) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow failed name=%{public}s err=%{public}s', trimmed, String(err));
      return undefined;
    } finally {
      if ((this.windowStageEpoch || 0) === epoch && this.pendingChildWindows) {
        this.pendingChildWindows.delete(trimmed);
      }
    }
  }

  async closePcWindow(name) {
    if (!this.isPcFormFactor) {
      hilog.warn(LOG_DOMAIN, LOG_TAG, 'FORMA_OHOS_PC_WINDOW_REJECTED formFactor=mobile name=%{public}s', String(name));
      return false;
    }
    if (!this.childWindows) return false;
    const child = this.childWindows.get(name);
    if (!child) return false;
    try {
      await child.destroyWindow();
      if (this.childWindows.get(name) === child) {
        this.childWindows.delete(name);
      }
      hilog.warn(LOG_DOMAIN, LOG_TAG, 'FORMA_OHOS_PC_WINDOW_CLOSED name=%{public}s count=%{public}d', name, this.childWindows.size);
      return true;
    } catch (err) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'closePcWindow failed name=%{public}s err=%{public}s', name, String(err));
      return false;
    }
  }

  applyPcWindowChrome() {
    if (!this.isPcFormFactor || !this.mainWindow || !this.contentLoaded || this.pcDecorConfigured) {
      return;
    }
    this.pcDecorConfigured = true;
    try {
      if (typeof this.mainWindow.setWindowDecorVisible === 'function') {
        this.mainWindow.setWindowDecorVisible(false);
      }
      if (typeof this.mainWindow.setWindowTitleButtonVisible === 'function') {
        this.mainWindow.setWindowTitleButtonVisible(true, true, true);
      }
      // Note: WindowLimits defaults to px (@ohos.window.d.ts; pixelUnit is API 22+).
      if (typeof this.mainWindow.setWindowLimits === 'function') {
        this.mainWindow.setWindowLimits({
          minWidth: 640,
          minHeight: 480
        }).catch((err) => {
          hilog.error(LOG_DOMAIN, LOG_TAG, 'setWindowLimits failed: %{public}s', String(err));
        });
      }
    } catch (err) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'PC window chrome setup failed: %{public}s', String(err));
    }
  }
}
EOF

cat > "$WORK_DIR/Index.js" <<EOF
import hilog from '@ohos:hilog';

const LOG_DOMAIN = 0xF026;
const LOG_TAG = 'FORMA_OHOS';
const RUN_E2E_PROBE = ${SIGN_AND_TEST};
const BUNDLE_NAME = '${BUNDLE_NAME}';
EOF
cat >> "$WORK_DIR/Index.js" <<'EOF'

let e2eProbeStarted = false;
let e2eProbeDone = false;
let e2eProbeTimer = undefined;

function loadFormaHost() {
  try {
    let mod = globalThis.requireNapi('forma_ohos_host', true, BUNDLE_NAME + '/entry');
    if (!mod || typeof mod.onAvoidArea !== 'function') {
      mod = globalThis.requireNapi('forma_ohos_host', true);
    }
    if (!mod || typeof mod.onAvoidArea !== 'function') {
      mod = globalThis.requireNapi('forma_ohos_host');
    }
    if (!mod || typeof mod.onAvoidArea !== 'function') {
      hilog.warn(LOG_DOMAIN, LOG_TAG, 'requireNapi(forma_ohos_host) returned %{public}s', String(mod));
    }
    return mod;
  } catch (err) {
    hilog.error(LOG_DOMAIN, LOG_TAG, 'requireNapi(forma_ohos_host) failed: %{public}s', String(err));
    return undefined;
  }
}

function readHostStatus(host) {
  if (!host || typeof host.getStatus !== 'function') {
    return { raw: '', parsed: undefined };
  }
  try {
    const raw = host.getStatus();
    let parsed = undefined;
    if (typeof raw === 'string' && raw.length > 0) {
      try {
        parsed = JSON.parse(raw);
      } catch (_) {}
    }
    return { raw: String(raw), parsed };
  } catch (err) {
    hilog.error(LOG_DOMAIN, LOG_TAG, 'FORMA_OHOS_E2E_PROBE getStatus failed: %{public}s', String(err));
    return { raw: '', parsed: undefined };
  }
}

function runE2eProbe(attempt) {
  e2eProbeTimer = undefined;
  if (e2eProbeDone) {
    return;
  }
  const host = loadFormaHost();
  if (!host) {
    if (attempt < 40) {
      e2eProbeTimer = setTimeout(() => runE2eProbe(attempt + 1), 250);
      return;
    }
    e2eProbeDone = true;
    hilog.error(LOG_DOMAIN, LOG_TAG, 'FORMA_OHOS_E2E_PROBE host unavailable');
    return;
  }

  // Wait for OnSurfaceCreatedCB to present the initial light frame (dark=0) before toggling dark mode.
  const preStatus = readHostStatus(host);
  const preFrames = preStatus.parsed && typeof preStatus.parsed.frames === 'number'
    ? preStatus.parsed.frames
    : 0;
  if (preFrames < 1 && attempt < 40) {
    e2eProbeTimer = setTimeout(() => runE2eProbe(attempt + 1), 250);
    return;
  }
  if (preFrames < 1) {
    e2eProbeDone = true;
    hilog.error(LOG_DOMAIN, LOG_TAG, 'FORMA_OHOS_E2E_PROBE timed out waiting for initial frame');
    return;
  }

  e2eProbeDone = true;
  try {
    let darkOk = false;
    if (typeof host.setDarkMode === 'function') {
      darkOk = host.setDarkMode(true) === true;
    }
    let avoidOk = false;
    if (typeof host.onAvoidArea === 'function') {
      avoidOk = Boolean(host.onAvoidArea('{"type":"system","top":88,"right":0,"bottom":88,"left":0}'));
    }
    hilog.warn(
      LOG_DOMAIN,
      LOG_TAG,
      'FORMA_OHOS_AVOID_AREA ok=%{public}s',
      avoidOk ? 'true' : 'false'
    );
    let tabRc = -102;
    if (typeof host.onKey === 'function') {
      const rawTabRc = host.onKey(2049, 0, true);
      if (typeof rawTabRc === 'number' && Number.isInteger(rawTabRc)) {
        tabRc = rawTabRc;
      }
      if (tabRc === 0) {
        const rawTabUpRc = host.onKey(2049, 0, false);
        tabRc = (typeof rawTabUpRc === 'number' && Number.isInteger(rawTabUpRc)) ? rawTabUpRc : -102;
      }
    }
    let imeBegan = -102;
    let imeUpdated = -102;
    let imeEnded = -102;
    let imeCancelled = -102;
    if (tabRc === 0 && typeof host.onComposition === 'function') {
      const r0 = host.onComposition(0, '');
      const r1 = host.onComposition(1, 'ni');
      const r2 = host.onComposition(2, '你');
      const r3b = host.onComposition(0, '');
      const r3 = r3b === 1 ? host.onComposition(3, '') : r3b;
      if (typeof r0 === 'number' && Number.isInteger(r0)) imeBegan = r0;
      if (typeof r1 === 'number' && Number.isInteger(r1)) imeUpdated = r1;
      if (typeof r2 === 'number' && Number.isInteger(r2)) imeEnded = r2;
      if (typeof r3 === 'number' && Number.isInteger(r3)) imeCancelled = r3;
    }
    const imeOk = imeBegan === 1 && imeUpdated === 1 && imeEnded === 1 && imeCancelled === 1;
    hilog.warn(
      LOG_DOMAIN,
      LOG_TAG,
      'FORMA_OHOS_IME_COMPOSITION began=%{public}d updated=%{public}d ended=%{public}d cancelled=%{public}d ok=%{public}s',
      imeBegan,
      imeUpdated,
      imeEnded,
      imeCancelled,
      imeOk ? 'true' : 'false'
    );
    let textRc = -102;
    let textOk = false;
    if (typeof host.onTextInput === 'function') {
      const rawTextRc = host.onTextInput('Forma鸿蒙');
      if (typeof rawTextRc === 'number' && Number.isInteger(rawTextRc)) {
        textRc = rawTextRc;
        textOk = textRc === 1;
      }
    }
    hilog.warn(
      LOG_DOMAIN,
      LOG_TAG,
      'FORMA_OHOS_TEXT_INPUT rc=%{public}d ok=%{public}s',
      textRc,
      textOk ? 'true' : 'false'
    );
    let fhmcBytes = 0;
    let fhmcRestored = false;
    if (typeof host.exportContinuity === 'function' && typeof host.restoreContinuity === 'function') {
      const pkt = host.exportContinuity();
      if (pkt && typeof pkt.byteLength === 'number' && pkt.byteLength > 0) {
        fhmcBytes = pkt.byteLength;
        fhmcRestored = host.restoreContinuity(pkt) === true;
      }
    }
    const fhmcOk = fhmcBytes > 0 && fhmcRestored;
    hilog.warn(
      LOG_DOMAIN,
      LOG_TAG,
      'FORMA_OHOS_FHMC_ROUNDTRIP bytes=%{public}d ok=%{public}s',
      fhmcBytes,
      fhmcOk ? 'true' : 'false'
    );
    const postStatus = readHostStatus(host);
    hilog.warn(
      LOG_DOMAIN,
      LOG_TAG,
      'FORMA_OHOS_E2E_STATS darkOk=%{public}s status=%{public}s',
      darkOk ? 'true' : 'false',
      postStatus.raw
    );
  } catch (err) {
    hilog.error(LOG_DOMAIN, LOG_TAG, 'FORMA_OHOS_E2E_PROBE threw: %{public}s', String(err));
  }
}

if (!('finalizeConstruction' in ViewPU.prototype)) {
  Reflect.set(ViewPU.prototype, 'finalizeConstruction', () => {});
}

class Index extends ViewPU {
  constructor(parent, params, __localStorage, elmtId = -1, paramsLambda = undefined, extraInfo) {
    super(parent, __localStorage, elmtId, extraInfo);
    if (typeof paramsLambda === 'function') {
      this.paramsGenerator_ = paramsLambda;
    }
    this.setInitiallyProvidedValue(params);
    this.finalizeConstruction();
  }
  setInitiallyProvidedValue(params) {}
  updateStateVars(params) {}
  purgeVariableDependenciesOnElmtId(rmElmtId) {}
  aboutToBeDeleted() {
    SubscriberManager.Get().delete(this.id__());
    this.aboutToBeDeletedInternal();
  }
  initialRender() {
    this.observeComponentCreation2((elmtId, isInitialRender) => {
      Column.create();
      Column.width('100%');
      Column.height('100%');
      Column.expandSafeArea([SafeAreaType.SYSTEM], [SafeAreaEdge.TOP, SafeAreaEdge.BOTTOM]);
    }, Column);
    this.observeComponentCreation2((elmtId, isInitialRender) => {
      XComponent.create({
        id: 'forma_surface',
        type: XComponentType.SURFACE,
        libraryname: 'forma_ohos_host'
      });
      XComponent.width('100%');
      XComponent.height('100%');
      XComponent.onLoad(() => {
        hilog.warn(LOG_DOMAIN, LOG_TAG, 'FORMA_OHOS_XCOMPONENT_ONLOAD');
        if (RUN_E2E_PROBE === 1 && !e2eProbeStarted) {
          e2eProbeStarted = true;
          runE2eProbe(0);
        }
      });
      XComponent.onDestroy(() => {
        if (e2eProbeTimer !== undefined) {
          clearTimeout(e2eProbeTimer);
          e2eProbeTimer = undefined;
        }
        hilog.warn(LOG_DOMAIN, LOG_TAG, 'FORMA_OHOS_XCOMPONENT_ONDESTROY');
      });
    }, XComponent);
    XComponent.pop();
    Column.pop();
  }
  rerender() {
    this.updateDirtyElements();
  }
}

loadDocument(new Index(undefined, {}));
EOF

cat > "$WORK_DIR/filesInfo.txt" <<EOF
$WORK_DIR/EntryAbility.js;ets/entryability/EntryAbility;esm;ets/entryability/EntryAbility.js;entry
$WORK_DIR/Index.js;ets/pages/Index;esm;ets/pages/Index.js;entry
EOF

"$ES2ABC" @"$WORK_DIR/filesInfo.txt" --module --merge-abc \
  --target-api-version "$COMPAT_API" \
  --output "$PKG_DIR/ets/modules.abc"

cp -R "$HOST_DIR/entry/src/main/resources" "$WORK_DIR/res-in/resources"

cat > "$WORK_DIR/module.json" <<EOF
{
  "app": {
    "bundleName": "${BUNDLE_NAME}",
    "vendor": "formaui",
    "versionCode": 1000000,
    "versionName": "1.0.0",
    "icon": "\$media:app_icon",
    "label": "\$string:app_name",
    "apiReleaseType": "Release",
    "compileSdkVersion": "26.0.1.130",
    "compileSdkType": "HarmonyOS",
    "targetAPIVersion": ${COMPAT_API},
    "minAPIVersion": ${COMPAT_API}
  },
  "module": {
    "name": "entry",
    "type": "entry",
    "packageName": "entry",
    "compileMode": "esmodule",
    "description": "\$string:entry_desc",
    "mainElement": "EntryAbility",
    "deviceTypes": ["phone", "tablet", "2in1"],
    "deliveryWithInstall": true,
    "installationFree": false,
    "pages": "\$profile:main_pages",
    "abilities": [
      {
        "name": "EntryAbility",
        "srcEntry": "./ets/entryability/EntryAbility.js",
        "description": "\$string:entry_desc",
        "icon": "\$media:app_icon",
        "label": "\$string:ability_label",
        "startWindowIcon": "\$media:app_icon",
        "startWindowBackground": "\$color:start_window_background",
        "exported": true,
        "continuable": true,
        "skills": [
          {
            "entities": ["entity.system.home"],
            "actions": ["action.system.home"]
          }
        ]
      }
    ]
  }
}
EOF

"$RESTOOL" -i "$WORK_DIR/res-in" -j "$WORK_DIR/module.json" -p "$BUNDLE_NAME" \
  -o "$WORK_DIR/res-out" -r "$WORK_DIR/res-out/ResourceTable.h" -f
cp -R "$WORK_DIR/res-out/resources" "$PKG_DIR/resources"
cp "$WORK_DIR/res-out/resources.index" "$PKG_DIR/resources.index"
python3 - "$WORK_DIR/res-out/module.json" "$PKG_DIR/module.json" <<'PY'
import json, sys
with open(sys.argv[1], "r", encoding="utf-8") as fh:
    data = json.load(fh)
data["module"]["compileMode"] = "esmodule"
data["module"]["packageName"] = "entry"
with open(sys.argv[2], "w", encoding="utf-8") as fh:
    json.dump(data, fh, indent=2)
PY

cat > "$PKG_DIR/pack.info" <<EOF
{
  "summary": {
    "app": {
      "bundleName": "${BUNDLE_NAME}",
      "bundleType": "app",
      "version": { "code": 1000000, "name": "1.0.0" }
    },
    "modules": [
      {
        "mainAbility": "EntryAbility",
        "deviceType": ["phone", "tablet", "2in1"],
        "abilities": [{ "name": "EntryAbility", "label": "\$string:ability_label" }],
        "extensionAbilities": [],
        "distro": {
          "moduleType": "entry",
          "installationFree": false,
          "deliveryWithInstall": true,
          "moduleName": "entry"
        },
        "apiVersion": { "compatible": ${COMPAT_API}, "releaseType": "Release", "target": ${COMPAT_API} }
      }
    ]
  },
  "packages": [
    {
      "deviceType": ["phone", "tablet", "2in1"],
      "moduleType": "entry",
      "deliveryWithInstall": true,
      "name": "entry-default"
    }
  ]
}
EOF

echo "=== [4/4] Packing unsigned HAP ==="
UNSIGNED_HAP="$OUT_DIR/entry-unsigned.hap"
"$JAVA_BIN" -jar "$PACK_JAR" \
  --mode hap \
  --json-path "$PKG_DIR/module.json" \
  --resources-path "$PKG_DIR/resources" \
  --index-path "$PKG_DIR/resources.index" \
  --ets-path "$PKG_DIR/ets" \
  --lib-path "$PKG_DIR/libs" \
  --pack-info-path "$PKG_DIR/pack.info" \
  --out-path "$UNSIGNED_HAP" \
  --force true

echo "Built unsigned HAP: $UNSIGNED_HAP"
SO_BYTES="$(wc -c < "$PKG_DIR/libs/arm64-v8a/libforma_ohos_napi.so" | tr -d '[:space:]')"
HOST_SO_BYTES="$(wc -c < "$PKG_DIR/libs/arm64-v8a/libforma_ohos_host.so" | tr -d '[:space:]')"
HAP_BYTES="$(wc -c < "$UNSIGNED_HAP" | tr -d '[:space:]')"
HAP_HEADROOM_3MIB=$((3145728 - HAP_BYTES))
echo "OHOS_SLIM_SIZE so_bytes=${SO_BYTES} host_so_bytes=${HOST_SO_BYTES} hap_bytes=${HAP_BYTES} hap_headroom_3mib=${HAP_HEADROOM_3MIB}"
if [[ "$SIGN_AND_TEST" -eq 0 ]]; then
  exit 0
fi

echo "=== [sign-and-test] Booting emulator '$EMU_NAME' (port $EMU_PORT) ==="
"$HDC" tconn "$TARGET" -remove >/dev/null 2>&1 || true
"$HDC" tconn "$TARGET" >/dev/null 2>&1 || true
BOOT="$("$HDC" -t "$TARGET" shell "param get bootevent.boot.completed; echo RC=\$?" 2>/dev/null || true)"
if ! echo "$BOOT" | grep -q 'true'; then
  STARTED_EMU=1
  "$EMULATOR" -start "$EMU_NAME" -noWindow -hdcPort "$EMU_PORT" >"$WORK_DIR/emulator.log" 2>&1 &
  EMU_PID=$!
  for i in $(seq 1 90); do
    "$HDC" tconn "$TARGET" >/dev/null 2>&1 || true
    BOOT="$("$HDC" -t "$TARGET" shell "param get bootevent.boot.completed; echo RC=\$?" 2>/dev/null || true)"
    if echo "$BOOT" | grep -q 'true'; then
      echo "Emulator booted at poll $i"
      break
    fi
    if [[ "$i" -eq 90 ]]; then
      echo "ERROR: emulator boot timed out" >&2
      exit 1
    fi
    sleep 2
  done
fi

printf 'probe\n' > "$WORK_DIR/probe.txt"
python3 - "$HDC" "$TARGET" "$WORK_DIR/probe.txt" <<'PY'
import subprocess, sys, time
hdc, target, src = sys.argv[1], sys.argv[2], sys.argv[3]
max_attempts = 15
last_rc = "unknown"
last_stdout = ""
last_stderr = ""
for attempt in range(1, max_attempts + 1):
    try:
        r = subprocess.run(
            [hdc, "-t", target, "file", "send", src, "/data/local/tmp/forma_ohos_probe.txt"],
            capture_output=True,
            text=True,
            timeout=10,
        )
        last_rc = r.returncode
        last_stdout = r.stdout.strip()
        last_stderr = r.stderr.strip()
        if r.returncode == 0 and "finish" in r.stdout.lower():
            sys.exit(0)
    except subprocess.TimeoutExpired as exc:
        last_rc = "timeout"
        last_stdout = (
            exc.stdout.decode("utf-8", "replace").strip()
            if isinstance(exc.stdout, bytes)
            else (exc.stdout or "").strip()
        )
        last_stderr = (
            exc.stderr.decode("utf-8", "replace").strip()
            if isinstance(exc.stderr, bytes)
            else (exc.stderr or "").strip()
        )
    print(
        f"WARN: hdc probe attempt {attempt}/{max_attempts} failed "
        f"rc={last_rc} stdout={last_stdout!r} stderr={last_stderr!r}",
        file=sys.stderr,
    )
    if attempt < max_attempts:
        backoff = min(2 + attempt // 3, 5)
        try:
            subprocess.run(
                [hdc, "tconn", target, "-remove"],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=10,
            )
        except subprocess.TimeoutExpired:
            print(
                f"WARN: hdc tconn -remove timed out on attempt {attempt}/{max_attempts}",
                file=sys.stderr,
            )
        time.sleep(backoff)
        try:
            subprocess.run(
                [hdc, "tconn", target],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=10,
            )
        except subprocess.TimeoutExpired:
            print(
                f"WARN: hdc tconn timed out on attempt {attempt}/{max_attempts}",
                file=sys.stderr,
            )
print(
    f"ERROR: hdc probe exhausted {max_attempts} attempts "
    f"rc={last_rc} stdout={last_stdout!r} stderr={last_stderr!r}",
    file=sys.stderr,
)
sys.exit(1)
PY

UDID_RAW="$("$HDC" -t "$TARGET" shell "bm get -u; echo RC=\$?")"
UDID="$(echo "$UDID_RAW" | grep -E '^[0-9A-Fa-f]{32,}$' | head -n 1 | tr -d '\r\n')"
if [[ -z "$UDID" ]]; then
  echo "ERROR: failed to extract device UDID from: $UDID_RAW" >&2
  exit 1
fi

CERTS_DIR="$(mktemp -d "${TMP_BASE%/}/forma-ohos-host-certs.XXXXXX")"
"$SCRIPT_DIR/ohos-package-release.sh" --gen-dev-certs "$CERTS_DIR" \
  --mode self-signed --bundle "$BUNDLE_NAME" --udid "$UDID" >/dev/null
(
  # shellcheck disable=SC1091
  source "$CERTS_DIR/dev-sign.env"
  "$SCRIPT_DIR/ohos-package-release.sh" \
    --unsigned-hap "$UNSIGNED_HAP" \
    --out "$OUT_DIR" \
    --module entry \
    --compat-api "$COMPAT_API" >/dev/null
)

SIGNED_HAP="$OUT_DIR/entry-signed.hap"
python3 - "$HDC" "$TARGET" "$SIGNED_HAP" <<'PY'
import subprocess, sys
r = subprocess.run([sys.argv[1], "-t", sys.argv[2], "file", "send", sys.argv[3], "/data/local/tmp/forma_ohos_host.hap"],
                   capture_output=True, text=True, timeout=60)
print(r.stdout.strip())
if r.returncode != 0 or "finish" not in r.stdout.lower():
    print(r.stderr.strip(), file=sys.stderr)
    sys.exit(1)
PY

INSTALL_OUT="$("$HDC" -t "$TARGET" shell "bm install -p /data/local/tmp/forma_ohos_host.hap; echo RC=\$?")"
echo "$INSTALL_OUT"
"$HDC" -t "$TARGET" shell "rm -f /data/local/tmp/forma_ohos_host.hap /data/local/tmp/forma_ohos_probe.txt; echo RC=\$?" >/dev/null
if ! echo "$INSTALL_OUT" | grep -q 'install bundle successfully'; then
  echo "ERROR: bm install failed" >&2
  exit 1
fi

"$HDC" -t "$TARGET" shell "hilog -b I; hilog -G 16M; hilog -r; echo RC=\$?" >/dev/null
START_OUT="$("$HDC" -t "$TARGET" shell "aa start -a EntryAbility -b $BUNDLE_NAME; echo RC=\$?")"
echo "$START_OUT"
if ! echo "$START_OUT" | grep -q 'start ability successfully'; then
  echo "ERROR: aa start failed" >&2
  exit 1
fi

HILOG_OUT=""
ALL_OK=0
for _ in $(seq 1 "$RUN_WAIT_SECS"); do
  sleep 1
  HILOG_OUT="$("$HDC" -t "$TARGET" shell "hilog -x | grep 'FORMA_OHOS'; echo RC=\$?" || true)"
  if echo "$HILOG_OUT" | grep -q 'FORMA_OHOS_HOST_READY rust_so=1' \
    && echo "$HILOG_OUT" | grep -q 'FORMA_OHOS_SURFACE_CREATED' \
    && echo "$HILOG_OUT" | grep -Eq 'FORMA_OHOS_FRAME_PRESENTED source=rust_cpu_backend.*dark=0 ax=4([^0-9]|$)' \
    && echo "$HILOG_OUT" | grep -Eq 'FORMA_OHOS_FRAME_PRESENTED source=rust_cpu_backend.*dark=1 ax=4([^0-9]|$)' \
    && echo "$HILOG_OUT" | grep -q 'FORMA_OHOS_AVOID_AREA ok=true' \
    && echo "$HILOG_OUT" | grep -q 'FORMA_OHOS_IME_COMPOSITION began=1 updated=1 ended=1 cancelled=1 ok=true' \
    && echo "$HILOG_OUT" | grep -q 'FORMA_OHOS_TEXT_INPUT rc=1 ok=true' \
    && echo "$HILOG_OUT" | grep -Eq 'FORMA_OHOS_FHMC_ROUNDTRIP bytes=[1-9][0-9]* ok=true'; then
    ALL_OK=1
    break
  fi
done

echo "$HILOG_OUT"
STATS_LINE="$(echo "$HILOG_OUT" | grep 'FORMA_OHOS_E2E_STATS' | tail -n 1 || true)"
if [[ -n "$STATS_LINE" ]]; then
  echo "$STATS_LINE"
fi
if [[ "$ALL_OK" -ne 1 ]]; then
  MISSING=""
  echo "$HILOG_OUT" | grep -q 'FORMA_OHOS_HOST_READY rust_so=1' || MISSING="${MISSING} rust_so=1"
  echo "$HILOG_OUT" | grep -q 'FORMA_OHOS_SURFACE_CREATED' || MISSING="${MISSING} SURFACE_CREATED"
  echo "$HILOG_OUT" | grep -Eq 'FORMA_OHOS_FRAME_PRESENTED source=rust_cpu_backend.*dark=0 ax=4([^0-9]|$)' || MISSING="${MISSING} dark=0_ax=4"
  echo "$HILOG_OUT" | grep -Eq 'FORMA_OHOS_FRAME_PRESENTED source=rust_cpu_backend.*dark=1 ax=4([^0-9]|$)' || MISSING="${MISSING} dark=1_ax=4"
  echo "$HILOG_OUT" | grep -q 'FORMA_OHOS_AVOID_AREA ok=true' || MISSING="${MISSING} AVOID_AREA_ok=true"
  echo "$HILOG_OUT" | grep -q 'FORMA_OHOS_IME_COMPOSITION began=1 updated=1 ended=1 cancelled=1 ok=true' || MISSING="${MISSING} IME_COMPOSITION_ok=true"
  echo "$HILOG_OUT" | grep -q 'FORMA_OHOS_TEXT_INPUT rc=1 ok=true' || MISSING="${MISSING} TEXT_INPUT_rc=1_ok=true"
  echo "$HILOG_OUT" | grep -Eq 'FORMA_OHOS_FHMC_ROUNDTRIP bytes=[1-9][0-9]* ok=true' || MISSING="${MISSING} FHMC_ROUNDTRIP_ok=true"
  echo "=== diagnostic hilog ===" >&2
  "$HDC" -t "$TARGET" shell "hilog -x | grep -E 'NativeModuleManager|dlopen|forma_ohos_host|Error|JSERROR|FORMA_OHOS' | tail -n 200; echo RC=\$?" >&2 || true
  echo "ERROR: missing required FORMA_OHOS E2E markers in hilog:${MISSING}" >&2
  exit 1
fi

echo "PASS: rust_so=1, SURFACE_CREATED, dark=0 ax=4, dark=1 ax=4, AVOID_AREA ok=true, IME_COMPOSITION began=1 updated=1 ended=1 cancelled=1 ok=true, TEXT_INPUT rc=1 ok=true, and FHMC_ROUNDTRIP ok=true observed on $EMU_NAME"
