#!/usr/bin/env bash
# Reproducible HarmonyOS NEXT signed Stage .hap AppSpawn verification harness.
# Proves inside u:r:normal_hap:s0 (AppSpawn):
#   1. dlopen/dlsym resolution of OH_ArkUI_XComponent_GetNativeWindow (libace_ndk.z.so),
#      OH_NativeWindow_NativeWindowRequestBuffer (libnative_window.so), and
#      OH_CursorInfo_Create / OH_CursorInfo_Destroy / OH_InputMethodProxy_NotifyCursorUpdate
#      (libohinputmethod.so).
#   2. Honest execve probe on bundled forma-platform lib test binary (bundle libs/arm64 + cacheDir).
#   3. In-process dlopen execution of all 26 harmonyos::* tests (5 ffi + 7 surface + 14 core)
#      via forma_ohos_run_ffi_selftest (libforma_platform.so) and forma_ohos_run_pub_selftest
#      (temporary /tmp cdylib wrapper).
#
# Zero checked-in keys/certs/passwords; all ephemeral certs/artifacts live strictly outside the repo.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd -P)"
DEVECO_ROOT="${DEVECO_STUDIO_HOME:-/Applications/DevEco-Studio.app/Contents}"

EMU_NAME="Mate 90 Pro"
EMU_PORT="10002"
BUNDLE_NAME="com.forma.ohostest"
COMPAT_API="12"
KEEP_RUNNING=0
RUN_WAIT_SECS=10

usage() {
  cat <<'EOF'
Usage:
  scripts/test-ohos-hap.sh [--emulator <name>] [--hdc-port <port>] [--bundle <name>] [--compat-api <api>] [--keep-running]

Options:
  --emulator <name>    DevEco emulator name (default: "Mate 90 Pro")
  --hdc-port <port>    Local hdc TCP port (default: 10002)
  --bundle <name>      Test HAP bundle name (default: com.forma.ohostest)
  --compat-api <api>   Compatible API version for sign-app (default: 12)
  --keep-running       Do not stop the emulator on exit
  -h, --help           Show this help

Environment:
  DEVECO_STUDIO_HOME   DevEco Studio Contents dir (default: /Applications/DevEco-Studio.app/Contents)
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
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
        echo "ERROR: --bundle must match reverse-DNS bundle format (e.g. com.forma.ohostest): ${2:-<empty>}" >&2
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
    --keep-running)
      KEEP_RUNNING=1
      shift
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

for tool in "$EMULATOR" "$HDC" "$RESTOOL" "$ES2ABC" "$CLANG" "$CLANGXX" "$LLVM_AR" "$LLVM_STRIP" "$JAVA_BIN"; do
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

# RAM safety guard: refuse to boot HarmonyOS emulator alongside any running Parallels VM.
if command -v prlctl >/dev/null 2>&1; then
  PRL_STATE="$(prlctl list -a 2>/dev/null || true)"
  if echo "$PRL_STATE" | awk 'NR>1 {print $2}' | grep -qx 'running'; then
    echo "ERROR: at least one Parallels VM is running; suspend it before booting '$EMU_NAME'." >&2
    echo "$PRL_STATE" >&2
    exit 1
  fi
fi

TARGET="127.0.0.1:${EMU_PORT}"
TMP_BASE="${TMPDIR:-/tmp}"
WORK_DIR="$(mktemp -d "${TMP_BASE%/}/forma-ohos-hap.XXXXXX")"
CERTS_DIR="$(mktemp -d "${TMP_BASE%/}/forma-ohos-certs.XXXXXX")"
PKG_DIR="$WORK_DIR/pkg"
OUT_DIR="$WORK_DIR/out"
EMU_PID=""
STARTED_EMU=0

cleanup() {
  local rc=$?
  set +e
  if [[ -x "$HDC" ]]; then
    "$HDC" -t "$TARGET" shell "rm -f /data/local/tmp/forma_w23_probe.txt /data/local/tmp/forma_w23.hap" >/dev/null 2>&1 || true
    "$HDC" -t "$TARGET" uninstall "$BUNDLE_NAME" >/dev/null 2>&1 || true
    "$HDC" tconn "$TARGET" -remove >/dev/null 2>&1 || true
  fi
  rm -rf "$CERTS_DIR" "$WORK_DIR"
  if [[ "$KEEP_RUNNING" -eq 0 && "$STARTED_EMU" -eq 1 && -x "$EMULATOR" ]]; then
    "$EMULATOR" -stop "$EMU_NAME" >/dev/null 2>&1 || true
    for _ in $(seq 1 15); do
      local is_running=""
      local emu_details
      emu_details="$("$EMULATOR" -list -details 2>/dev/null || true)"
      if command -v python3 >/dev/null 2>&1; then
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
      else
        is_running="$(printf '%s\n' "$emu_details" | awk -v name="$EMU_NAME" '
          /^[[:space:]]*\{/ { cur_run = ""; cur_name = "" }
          /"isRunning"[[:space:]]*:/ {
            v = $0
            sub(/.*"isRunning"[[:space:]]*:[[:space:]]*"?/, "", v)
            sub(/["},[:space:]].*/, "", v)
            cur_run = tolower(v)
          }
          /"name"[[:space:]]*:/ {
            n = $0
            sub(/.*"name"[[:space:]]*:[[:space:]]*"/, "", n)
            sub(/".*/, "", n)
            cur_name = n
          }
          /^[[:space:]]*\}/ {
            if (cur_name == name && cur_run != "") { print cur_run; exit }
          }
        ')"
      fi
      if [[ "$is_running" == "false" ]]; then
        break
      fi
      sleep 1
    done
    if [[ -n "$EMU_PID" ]]; then
      kill "$EMU_PID" >/dev/null 2>&1 || true
    fi
  fi
  exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

mkdir -p "$PKG_DIR/ets" "$PKG_DIR/libs/arm64-v8a" "$OUT_DIR" \
  "$WORK_DIR/res-in/resources/base/element" \
  "$WORK_DIR/res-in/resources/base/media" \
  "$WORK_DIR/res-in/resources/base/profile" \
  "$WORK_DIR/res-out" \
  "$WORK_DIR/selftest-crate/src"

# Clang wrapper for Rust aarch64-unknown-linux-ohos linking without hardcoding user paths.
cat > "$WORK_DIR/ohos-clang.sh" <<EOF
#!/usr/bin/env bash
exec "${CLANG}" --target=aarch64-linux-ohos --sysroot="${SYSROOT}" "\$@"
EOF
chmod +x "$WORK_DIR/ohos-clang.sh"

export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_OHOS_LINKER="$WORK_DIR/ohos-clang.sh"
export CC_aarch64_unknown_linux_ohos="$WORK_DIR/ohos-clang.sh"
export CXX_aarch64_unknown_linux_ohos="$CLANGXX"
export AR_aarch64_unknown_linux_ohos="$LLVM_AR"

echo "=== [1/6] Building libforma_platform.so (cdylib) + test binary (aarch64-unknown-linux-ohos) ==="
cargo rustc --manifest-path "$REPO_ROOT/Cargo.toml" \
  --release -p forma-platform --lib --crate-type cdylib \
  --features ohos-selftest \
  --target aarch64-unknown-linux-ohos
cp "$REPO_ROOT/target/aarch64-unknown-linux-ohos/release/libforma_platform.so" \
  "$PKG_DIR/libs/arm64-v8a/libforma_platform.so"
"$LLVM_STRIP" "$PKG_DIR/libs/arm64-v8a/libforma_platform.so"

TEST_BIN_JSON="$(cargo test --manifest-path "$REPO_ROOT/Cargo.toml" \
  --release -p forma-platform --lib --no-run \
  --target aarch64-unknown-linux-ohos --message-format=json \
  | python3 -c '
import json, sys
exe = ""
for line in sys.stdin:
    try:
        obj = json.loads(line)
    except Exception:
        continue
    if obj.get("reason") == "compiler-artifact" and obj.get("profile", {}).get("test") and obj.get("target", {}).get("name") in ("forma-platform", "forma_platform"):
        cand = obj.get("executable")
        if cand:
            exe = cand
print(exe)
')"
if [[ -z "$TEST_BIN_JSON" || ! -f "$TEST_BIN_JSON" ]]; then
  echo "ERROR: could not locate compiled forma-platform OHOS test executable" >&2
  exit 1
fi
cp "$TEST_BIN_JSON" "$PKG_DIR/libs/arm64-v8a/libforma_platform_tests.so"
"$LLVM_STRIP" "$PKG_DIR/libs/arm64-v8a/libforma_platform_tests.so"

echo "=== [2/6] Building temporary pub harmonyos::* selftest cdylib ==="
cat > "$WORK_DIR/selftest-crate/Cargo.toml" <<EOF
[workspace]

[package]
name = "forma-ohos-pub-selftest"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
forma-kernel = { path = "${REPO_ROOT}/crates/forma-kernel" }
forma-runtime = { path = "${REPO_ROOT}/crates/forma-runtime", default-features = false }
forma-platform = { path = "${REPO_ROOT}/crates/forma-platform" }
EOF

cat > "$WORK_DIR/selftest-crate/src/lib.rs" <<'EOF'
use std::sync::Arc;

use forma_kernel::{
    AccessibilityTree, FormaError, KeyModifiers, NodeId, PixelBuffer, PointerButton, Rect,
    RecordedSceneFrame, Role,
};
use forma_platform::harmonyos::continuity::{ContinuityEnvelope, MAX_CONTINUITY_BYTES};
use forma_platform::harmonyos::desktop_2in1::{ImmersiveTitlebarChain, UdmfDropPayload};
use forma_platform::harmonyos::framebuffer::{HarmonyFormFactor, copy_rgba_rows_by_stride};
use forma_platform::harmonyos::ime_a11y::{
    ImeCursorRect, OhosA11yInput, OhosAccessibilityBridge, OhosImeAction, OhosImeBridge,
    OhosImeEvent, OhosSemanticAction, a11y_action_code, element_id_to_i32, map_ohos_a11y_action,
    packed_element_id_to_i32, project_accesskit_to_ohos_elements, scale_a11y_rect_to_px,
};
use forma_platform::harmonyos::keymap::{
    KEYCODE_DEL, KEYCODE_DPAD_DOWN, KEYCODE_DPAD_LEFT, KEYCODE_DPAD_RIGHT, KEYCODE_DPAD_UP,
    KEYCODE_ENTER, KEYCODE_ESCAPE, KEYCODE_FORWARD_DEL, KEYCODE_MOVE_END, KEYCODE_MOVE_HOME,
    KEYCODE_SPACE, KEYCODE_TAB, map_harmonyos_key,
};
use forma_platform::harmonyos::stage::{
    HarmonyAvoidArea, HarmonyAvoidAreaType, HarmonySafeInsets, HarmonySurfaceAdapter,
    HarmonySurfaceHolderState, OhosPresentPath, TitlebarAvoidRect,
};
use forma_platform::harmonyos::HarmonyosSurface;
use forma_runtime::native::{NativeEvent, NativeKey};
use forma_runtime::{
    ImeEvent, PlatformCapabilities, PresentDecision, PresentFrame, PresentOutcome, PresentTarget,
    ShellEvent, Size, Surface, WindowId, WindowSpec, encode_tree_update,
};

type CheckResult = Result<(), &'static str>;

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn test_frame(width: u32, height: u32) -> PresentFrame {
    PresentFrame::CpuPixels {
        pixels: Arc::new(PixelBuffer {
            width,
            height,
            rgba: vec![0x33; (width * height * 4) as usize],
        }),
        damage: Vec::new(),
    }
}

fn t_surface_capabilities() -> CheckResult {
    let mobile = HarmonyosSurface::new();
    if mobile.form_factor() != HarmonyFormFactor::Mobile
        || mobile.capabilities() != PlatformCapabilities::PRESENT_PIXELS
        || mobile.present_path().is_some()
        || mobile.capabilities().contains(PlatformCapabilities::MULTI_WINDOW)
        || mobile.capabilities().contains(PlatformCapabilities::SAFE_AREA)
        || !format!("{mobile:?}").contains("HarmonyosSurface")
    {
        return Err("mobile capabilities mismatch");
    }
    let pc = HarmonyosSurface::with_form_factor(HarmonyFormFactor::Pc2In1);
    if pc.form_factor() != HarmonyFormFactor::Pc2In1
        || pc.capabilities() != PlatformCapabilities::PRESENT_PIXELS
        || pc.capabilities().contains(PlatformCapabilities::MULTI_WINDOW)
        || pc.capabilities().contains(PlatformCapabilities::SAFE_AREA)
    {
        return Err("pc2in1 capabilities mismatch");
    }
    Ok(())
}

fn t_surface_open_requires_window() -> CheckResult {
    let mut surface = HarmonyosSurface::new();
    if !matches!(
        surface.open(&WindowSpec::new("ohos", 400, 800)),
        Err(FormaError::InvalidOperation { .. })
    ) {
        return Err("open without window succeeded");
    }
    Ok(())
}

fn t_surface_unknown_window_guards() -> CheckResult {
    let mut surface = HarmonyosSurface::new();
    let unknown = WindowId(999);
    if Surface::size(&surface, unknown).is_some()
        || surface.scale_factor(unknown).is_some()
        || surface.is_open(unknown)
        || !matches!(surface.close(unknown), Err(FormaError::InvalidOperation { .. }))
        || !matches!(surface.set_title(unknown, "x"), Err(FormaError::InvalidOperation { .. }))
        || !matches!(surface.request_redraw(unknown), Err(FormaError::InvalidOperation { .. }))
    {
        return Err("unknown window guard failed");
    }
    Ok(())
}

fn t_surface_lifecycle_hide_skip_close() -> CheckResult {
    // SAFETY: Dummy non-null handle is never dereferenced (hidden skip + SceneDirect reject + close).
    let win = unsafe {
        forma_platform::harmonyos::window_handle_from_raw(std::ptr::without_provenance_mut(0x2000))
    }
    .ok_or("dummy handle failed")?;
    let mut surface = HarmonyosSurface::new();
    surface.attach_window(win).map_err(|_| "attach_window failed")?;
    let id = surface.open(&WindowSpec::new("ohos", 400, 800)).map_err(|_| "open failed")?;
    if surface.present_path() != Some(OhosPresentPath::NativeWindowCpu)
        || surface.poll() != vec![ShellEvent::Opened { id }]
    {
        return Err("open state mismatch");
    }
    surface.on_surface_hidden().map_err(|_| "hide failed")?;
    let skipped = surface.present_frame(id, test_frame(4, 4)).map_err(|_| "skip present failed")?;
    if skipped != PresentOutcome::SkippedStatic {
        return Err("hidden present did not skip");
    }
    surface.on_surface_shown().map_err(|_| "show failed")?;
    let scene_res = surface.present_frame(
        id,
        PresentFrame::SceneDirect {
            scene: Arc::new(RecordedSceneFrame {
                frame_index: 0,
                items: Vec::new(),
            }),
            damage: Vec::new(),
            viewport: Size {
                width: 400.0,
                height: 800.0,
            },
            scale_factor: 1.0,
        },
    );
    if !matches!(scene_res, Err(FormaError::CapabilityDenied { .. })) {
        return Err("SceneDirect not denied");
    }
    surface.resize(800, 400);
    if !matches!(
        surface.poll().as_slice(),
        [ShellEvent::Resized { id: ev_id, width: 800, height: 400, .. }] if *ev_id == id
    ) {
        return Err("resize event mismatch");
    }
    surface.close(id).map_err(|_| "close failed")?;
    if surface.is_open(id) {
        return Err("surface still open after close");
    }
    surface.close(id).map_err(|_| "idempotent close failed")?;
    if !matches!(surface.on_surface_shown(), Err(FormaError::InvalidOperation { .. }))
        || !matches!(surface.on_surface_hidden(), Err(FormaError::InvalidOperation { .. }))
    {
        return Err("post-close show/hide not rejected");
    }
    Ok(())
}

fn t_surface_events_avoid_area_a11y() -> CheckResult {
    let mut surface = HarmonyosSurface::with_form_factor(HarmonyFormFactor::Pc2In1);
    surface
        .set_avoid_area(
            HarmonyAvoidAreaType::System,
            HarmonySafeInsets { top: 32.0, right: 0.0, bottom: 16.0, left: 0.0 },
        )
        .map_err(|_| "valid avoid area rejected")?;
    if !matches!(
        surface.set_avoid_area(
            HarmonyAvoidAreaType::System,
            HarmonySafeInsets { top: f32::NAN, right: 0.0, bottom: 0.0, left: 0.0 },
        ),
        Err(FormaError::InvalidOperation { .. })
    ) {
        return Err("NaN avoid area not rejected");
    }
    let id = WindowId(1);
    surface.push_key_code(id, 999_999, false);
    surface.push_key_code(id, KEYCODE_ENTER, false);
    surface.push_touch_down(id, 1.0, 2.0);
    surface.push_pointer_moved(id, 3.0, 4.0);
    surface.push_touch_up(id, 5.0, 6.0);
    surface.push_wheel(id, 7.0, 8.0, -12.0);
    let expected = vec![
        NativeEvent::KeyPressed { id, key: NativeKey::Enter, shift: false },
        NativeEvent::PointerPressed { id, x: 1.0, y: 2.0 },
        NativeEvent::PointerMoved { id, x: 3.0, y: 4.0 },
        NativeEvent::PointerReleased { id, x: 5.0, y: 6.0 },
        NativeEvent::Wheel { id, x: 7.0, y: 8.0, delta_y: -12.0 },
    ];
    if surface.take_native_events() != expected {
        return Err("native events mismatch");
    }
    let action = surface
        .map_a11y_action(7, a11y_action_code::CLICK, None)
        .map_err(|_| "a11y click failed")?;
    if action.node_id != 7
        || action.action != OhosSemanticAction::Press
        || !matches!(surface.map_a11y_action(7, a11y_action_code::SET_TEXT, None), Err(FormaError::InvalidOperation { .. }))
        || !matches!(surface.map_a11y_action(7, 0xBEEF, None), Err(FormaError::InvalidOperation { .. }))
    {
        return Err("a11y action guard failed");
    }
    Ok(())
}

fn t_keymap_dpad() -> CheckResult {
    if map_harmonyos_key(KEYCODE_DPAD_UP) != Some(NativeKey::ArrowUp)
        || map_harmonyos_key(KEYCODE_DPAD_DOWN) != Some(NativeKey::ArrowDown)
        || map_harmonyos_key(KEYCODE_DPAD_LEFT) != Some(NativeKey::ArrowLeft)
        || map_harmonyos_key(KEYCODE_DPAD_RIGHT) != Some(NativeKey::ArrowRight)
    {
        return Err("dpad mismatch");
    }
    Ok(())
}

fn t_keymap_editing() -> CheckResult {
    if map_harmonyos_key(KEYCODE_TAB) != Some(NativeKey::Tab)
        || map_harmonyos_key(KEYCODE_ENTER) != Some(NativeKey::Enter)
        || map_harmonyos_key(KEYCODE_SPACE) != Some(NativeKey::Space)
        || map_harmonyos_key(KEYCODE_ESCAPE) != Some(NativeKey::Escape)
        || map_harmonyos_key(KEYCODE_DEL) != Some(NativeKey::Backspace)
        || map_harmonyos_key(KEYCODE_FORWARD_DEL) != Some(NativeKey::Delete)
        || map_harmonyos_key(KEYCODE_MOVE_HOME) != Some(NativeKey::Home)
        || map_harmonyos_key(KEYCODE_MOVE_END) != Some(NativeKey::End)
    {
        return Err("editing key mismatch");
    }
    Ok(())
}

fn t_keymap_unknown() -> CheckResult {
    if map_harmonyos_key(0).is_some()
        || map_harmonyos_key(9999).is_some()
        || map_harmonyos_key(2017).is_some()
    {
        return Err("unknown key mapped");
    }
    Ok(())
}

fn t_framebuffer_stride() -> CheckResult {
    let src = [
        10, 20, 30, 255, 40, 50, 60, 255,
        70, 80, 90, 255, 100, 110, 120, 255,
    ];
    let mut dst = vec![0xAAu8; 24];
    copy_rgba_rows_by_stride(&src, 2, 2, &mut dst, 12).map_err(|_| "stride copy failed")?;
    if dst[0..8] != src[0..8]
        || dst[8..12] != [0xAA, 0xAA, 0xAA, 0xAA]
        || dst[12..20] != src[8..16]
        || dst[20..24] != [0xAA, 0xAA, 0xAA, 0xAA]
        || copy_rgba_rows_by_stride(&src, 2, 2, &mut dst, 4).is_ok()
    {
        return Err("stride copy mismatch");
    }
    let mut tiny = vec![0u8; 10];
    if copy_rgba_rows_by_stride(&src, 2, 2, &mut tiny, 12).is_ok() {
        return Err("tiny dst not rejected");
    }
    Ok(())
}

fn t_framebuffer_caps() -> CheckResult {
    let mobile = HarmonyFormFactor::Mobile.capabilities();
    let pc = HarmonyFormFactor::Pc2In1.capabilities();
    if mobile != PlatformCapabilities::PRESENT_PIXELS
        || pc != PlatformCapabilities::PRESENT_PIXELS
        || mobile.contains(PlatformCapabilities::SAFE_AREA)
        || mobile.contains(PlatformCapabilities::MULTI_WINDOW)
        || pc.contains(PlatformCapabilities::SAFE_AREA)
        || pc.contains(PlatformCapabilities::MULTI_WINDOW)
    {
        return Err("form factor caps mismatch");
    }
    Ok(())
}

fn t_ime_and_a11y() -> CheckResult {
    let mut ime = OhosImeBridge::new();
    if ime.apply_event(OhosImeEvent::Begin).map_err(|_| "begin failed")? != OhosImeAction::Ime(ImeEvent::Begin)
        || !ime.is_composing()
    {
        return Err("ime begin mismatch");
    }
    if ime
        .apply_event(OhosImeEvent::Preedit { text: "你好".to_owned(), cursor_offset: 2 })
        .map_err(|_| "preedit failed")?
        != OhosImeAction::Ime(ImeEvent::Preedit("你好".to_owned()))
        || ime.apply_event(OhosImeEvent::Preedit { text: "你好".to_owned(), cursor_offset: 3 }).is_ok()
    {
        return Err("ime preedit mismatch");
    }
    let cursor = ImeCursorRect::new(12.0, 48.0, 2.0, 20.0).map_err(|_| "cursor rect failed")?;
    if ime.apply_event(OhosImeEvent::CursorRect(cursor)).map_err(|_| "cursor update failed")?
        != OhosImeAction::UpdateCursorRect(cursor)
        || ime.cursor_rect() != Some(cursor)
        || ime.apply_event(OhosImeEvent::Commit { text: "你好世界".to_owned() }).map_err(|_| "commit failed")?
            != OhosImeAction::Ime(ImeEvent::Commit("你好世界".to_owned()))
        || ime.is_composing()
        || !ime.preedit().is_empty()
        || ime.apply_event(OhosImeEvent::DeleteSurrounding { before_len: 1, after_len: 0 }).map_err(|_| "del failed")?
            != (OhosImeAction::DeleteSurrounding { before_len: 1, after_len: 0 })
        || ime.apply_event(OhosImeEvent::DeleteSurrounding { before_len: 0, after_len: 0 }).is_ok()
    {
        return Err("ime state mismatch");
    }

    let mut tree = AccessibilityTree::default();
    let node = NodeId { index: 7, generation: 2 };
    tree.register(node, Role::Button, "确认").map_err(|_| "register failed")?;
    tree.update_rect(node, Rect { x: 10.0, y: 20.0, width: 120.0, height: 44.0 }).map_err(|_| "rect failed")?;
    let update = tree.take_tree_update().ok_or("missing tree update")?;
    let bytes = encode_tree_update(&update, &tree);

    let mut ax = OhosAccessibilityBridge::new();
    if ax.apply_accesskit_update(&bytes).map_err(|_| "apply update failed")? != 1 {
        return Err("ax element count mismatch");
    }
    let elements = ax.elements();
    if elements.len() != 1
        || elements[0].component_type != "Button"
        || elements[0].text != "确认"
        || elements[0].rect != Some([10.0, 20.0, 120.0, 44.0])
        || !elements[0].enabled
    {
        return Err("ax element fields mismatch");
    }
    let projected = project_accesskit_to_ohos_elements(&bytes).map_err(|_| "project failed")?;
    if projected != elements {
        return Err("projected elements mismatch");
    }
    let mapped = map_ohos_a11y_action(elements[0].element_id, a11y_action_code::CLICK, None)
        .map_err(|_| "click map failed")?;
    if mapped != (OhosA11yInput { node_id: elements[0].element_id, action: OhosSemanticAction::Press })
        || map_ohos_a11y_action(elements[0].element_id, a11y_action_code::SET_TEXT, None).is_ok()
        || map_ohos_a11y_action(elements[0].element_id, 0xFFFF, None).is_ok()
        || ax.apply_accesskit_update(&[0xFF]).is_ok()
    {
        return Err("a11y reverse guard failed");
    }
    Ok(())
}

fn t_desktop_titlebar_chain() -> CheckResult {
    for (width, height) in [(1920.0, 1080.0), (2560.0, 1600.0)] {
        let mut chain = ImmersiveTitlebarChain::new(width, height).map_err(|_| "chain init failed")?;
        let control = TitlebarAvoidRect::new(width - 138.0, 0.0, 138.0, 40.0).map_err(|_| "rect failed")?;
        if chain.step_set_decor_height(40.0).is_ok() || chain.content_rect().is_ok() {
            return Err("step order not enforced");
        }
        chain.step_hide_window_decor().map_err(|_| "step1 failed")?;
        if chain.step_report_avoid_rect(control).is_ok() {
            return Err("step3 allowed before step2");
        }
        chain.step_set_decor_height(40.0).map_err(|_| "step2 failed")?;
        chain.step_report_avoid_rect(control).map_err(|_| "step3 failed")?;
        let overlap = TitlebarAvoidRect::new(0.0, 0.0, width, 40.0).map_err(|_| "overlap rect failed")?;
        if chain.step_bind_drag_region(overlap).is_ok() {
            return Err("overlapping drag region allowed");
        }
        let safe = TitlebarAvoidRect::new(0.0, 0.0, width - 138.0, 40.0).map_err(|_| "safe rect failed")?;
        chain.step_bind_drag_region(safe).map_err(|_| "step4 failed")?;
        if chain.step_apply_safe_padding(24.0).is_ok() {
            return Err("insufficient padding allowed");
        }
        chain.step_apply_safe_padding(40.0).map_err(|_| "step5 failed")?;
        let content = chain.content_rect().map_err(|_| "content_rect failed")?;
        if !chain.is_complete() || content.intersects(&control) || (content.y - 40.0).abs() > f32::EPSILON {
            return Err("content rect mismatch");
        }
        let mut avoid = HarmonyAvoidArea::new();
        chain.apply_to_avoid_area(&mut avoid).map_err(|_| "apply_to_avoid_area failed")?;
        if (avoid.merged_insets().top - 40.0).abs() > f32::EPSILON || avoid.titlebar_avoid_rect() != Some(control) {
            return Err("avoid area mismatch");
        }
    }
    Ok(())
}

fn t_desktop_udmf_drop() -> CheckResult {
    let payload = UdmfDropPayload {
        mime_types: vec!["text/plain".to_owned(), "text/uri-list".to_owned()],
        text: Some("hello harmony".to_owned()),
        uri_list: vec!["file:///tmp/demo.png".to_owned()],
        point: (320.0, 180.0),
    };
    let ev = payload.into_drag_drop_event().map_err(|_| "udmf convert failed")?;
    if (ev.x - 320.0).abs() > f32::EPSILON
        || (ev.y - 180.0).abs() > f32::EPSILON
        || ev.text.as_deref() != Some("hello harmony")
        || ev.uri_list != vec!["file:///tmp/demo.png".to_owned()]
    {
        return Err("udmf event mismatch");
    }
    let bad = UdmfDropPayload {
        mime_types: vec!["text/plain".to_owned()],
        text: Some("x".to_owned()),
        uri_list: Vec::new(),
        point: (f32::NAN, 1.0),
    };
    let empty = UdmfDropPayload { mime_types: Vec::new(), text: None, uri_list: Vec::new(), point: (0.0, 0.0) };
    if bad.into_drag_drop_event().is_ok() || empty.into_drag_drop_event().is_ok() {
        return Err("invalid udmf payload allowed");
    }
    Ok(())
}

fn t_stage_vulkan_fallback() -> CheckResult {
    let mut adapter = HarmonySurfaceAdapter::new();
    if adapter.holder().state() != HarmonySurfaceHolderState::Detached || adapter.holder().can_present() {
        return Err("initial holder state invalid");
    }
    let path = adapter
        .on_surface_created_with_probe(1080, 2400, 0xCAFE, |_| {
            Err(FormaError::InvalidOperation { reason: "VK_OHOS_SURFACE missing".to_owned() })
        })
        .map_err(|_| "fallback create failed")?;
    if path != OhosPresentPath::NativeWindowCpu
        || adapter.active_present_path() != Some(OhosPresentPath::NativeWindowCpu)
        || !adapter.last_vulkan_error().is_some_and(|e| e.contains("VK_OHOS_SURFACE missing"))
        || adapter.plan_present((1080, 2400), &[]) != PresentDecision::Skip
    {
        return Err("fallback state mismatch");
    }
    adapter.on_surface_shown().map_err(|_| "show failed")?;
    if !adapter.holder().can_present()
        || adapter.plan_present((1080, 2400), &[]) != PresentDecision::Full
        || adapter.plan_present((1080, 2400), &[]) != PresentDecision::Skip
    {
        return Err("present plan mismatch");
    }
    adapter.on_surface_resized(2400, 1080).map_err(|_| "resize failed")?;
    if adapter.holder().surface_size() != Some((2400, 1080))
        || adapter.plan_present((2400, 1080), &[]) != PresentDecision::Full
    {
        return Err("resize plan mismatch");
    }
    adapter.on_surface_hidden().map_err(|_| "hide failed")?;
    if adapter.holder().can_present() || adapter.plan_present((2400, 1080), &[]) != PresentDecision::Skip {
        return Err("hide plan mismatch");
    }
    adapter.on_surface_destroyed();
    if adapter.holder().state() != HarmonySurfaceHolderState::Destroyed
        || adapter.active_present_path().is_some()
        || adapter.holder().native_window_ptr().is_some()
        || adapter.on_surface_shown().is_ok()
        || adapter.on_surface_created(800, 600, 0xBEEF, false).is_ok()
    {
        return Err("destroy state mismatch");
    }
    Ok(())
}

fn t_stage_vulkan_direct() -> CheckResult {
    let mut adapter = HarmonySurfaceAdapter::new();
    let path = adapter.on_surface_created_with_probe(1920, 1080, 0x1234, |_| Ok(())).map_err(|_| "vk create failed")?;
    if path != OhosPresentPath::VulkanDirect || adapter.last_vulkan_error().is_some() {
        return Err("vk direct state mismatch");
    }
    adapter.fallback_to_cpu("VK_ERROR_SURFACE_LOST_KHR");
    if adapter.active_present_path() != Some(OhosPresentPath::NativeWindowCpu)
        || !adapter.last_vulkan_error().is_some_and(|e| e.contains("SURFACE_LOST"))
    {
        return Err("vk runtime fallback mismatch");
    }
    Ok(())
}

fn t_stage_avoid_area() -> CheckResult {
    let mut area = HarmonyAvoidArea::new();
    area.set_area(HarmonyAvoidAreaType::System, HarmonySafeInsets { top: 32.0, right: 0.0, bottom: 0.0, left: 0.0 })
        .map_err(|_| "system area failed")?;
    area.set_area(HarmonyAvoidAreaType::Cutout, HarmonySafeInsets { top: 44.0, right: 0.0, bottom: 0.0, left: 12.0 })
        .map_err(|_| "cutout area failed")?;
    area.set_area(HarmonyAvoidAreaType::Ime, HarmonySafeInsets { top: 0.0, right: 0.0, bottom: 280.0, left: 0.0 })
        .map_err(|_| "ime area failed")?;
    if area.merged_insets() != (HarmonySafeInsets { top: 44.0, right: 0.0, bottom: 280.0, left: 12.0 })
        || area.set_area(HarmonyAvoidAreaType::Ime, HarmonySafeInsets { top: -1.0, right: 0.0, bottom: 0.0, left: 0.0 }).is_ok()
    {
        return Err("avoid area merge/reject failed");
    }
    area.clear_area(HarmonyAvoidAreaType::Ime);
    if area.merged_insets().bottom != 0.0 {
        return Err("clear area failed");
    }
    Ok(())
}

fn t_continuity_fhmc() -> CheckResult {
    let allowed = ["/home", "/editor", "/settings"];
    let env = ContinuityEnvelope::new("/editor", br#"{"docId":"abc","cursor":42}"#.to_vec());
    let wire = env.encode(&allowed).map_err(|_| "encode failed")?;
    if wire.len() > MAX_CONTINUITY_BYTES {
        return Err("wire exceeded max");
    }
    let decoded = ContinuityEnvelope::decode(&wire, &allowed).map_err(|_| "decode failed")?;
    if decoded != env {
        return Err("roundtrip mismatch");
    }
    let mut bad_magic = wire.clone();
    bad_magic[0] = b'X';
    let mut bad_ver = wire.clone();
    bad_ver[4] = 2;
    bad_ver[5] = 0;
    let body_end = bad_ver.len() - 8;
    let sum = fnv1a_64(&bad_ver[..body_end]).to_le_bytes();
    bad_ver[body_end..].copy_from_slice(&sum);
    let mut tampered = wire.clone();
    tampered[12 + 2] ^= 0x01;
    let evil = ContinuityEnvelope::new("/admin/../shell", br#"{}"#.to_vec());
    let mut huge_json = Vec::with_capacity(MAX_CONTINUITY_BYTES);
    huge_json.extend_from_slice(br#"{"pad":""#);
    huge_json.resize(MAX_CONTINUITY_BYTES - 2, b'a');
    huge_json.extend_from_slice(br#""}"#);
    let huge = ContinuityEnvelope::new("/home", huge_json);
    let oversize_wire = vec![0u8; MAX_CONTINUITY_BYTES + 1];
    if ContinuityEnvelope::decode(&bad_magic, &allowed).is_ok()
        || ContinuityEnvelope::decode(&bad_ver, &allowed).is_ok()
        || ContinuityEnvelope::decode(&tampered, &allowed).is_ok()
        || evil.encode(&allowed).is_ok()
        || ContinuityEnvelope::decode(&wire, &["/home"]).is_ok()
        || huge.encode(&allowed).is_ok()
        || ContinuityEnvelope::decode(&oversize_wire, &allowed).is_ok()
    {
        return Err("continuity rejection guard failed");
    }
    Ok(())
}

fn t_a11y_action_codes_ndk_api26() -> CheckResult {
    if a11y_action_code::CLICK != 0x10
        || a11y_action_code::LONG_CLICK != 0x20
        || a11y_action_code::GAIN_FOCUS != 0x40
        || a11y_action_code::CLEAR_FOCUS != 0x80
        || a11y_action_code::SCROLL_FORWARD != 0x100
        || a11y_action_code::SCROLL_BACKWARD != 0x200
        || a11y_action_code::SET_TEXT != 0x4000
    {
        return Err("a11y action code constants mismatch");
    }
    let id = (7u64 << 32) | 2;
    if map_ohos_a11y_action(id, 0x10, None).map_err(|_| "click failed")?.action != OhosSemanticAction::Press
        || map_ohos_a11y_action(id, 0x20, None).map_err(|_| "long click failed")?.action != OhosSemanticAction::LongPress
        || map_ohos_a11y_action(id, 0x40, None).map_err(|_| "gain focus failed")?.action != OhosSemanticAction::Focus
        || map_ohos_a11y_action(id, 0x80, None).map_err(|_| "clear focus failed")?.action != OhosSemanticAction::ClearFocus
        || map_ohos_a11y_action(id, 0x100, None).map_err(|_| "scroll fwd failed")?.action != OhosSemanticAction::ScrollForward
        || map_ohos_a11y_action(id, 0x200, None).map_err(|_| "scroll back failed")?.action != OhosSemanticAction::ScrollBackward
        || map_ohos_a11y_action(id, 0x4000, Some("hi".to_owned())).map_err(|_| "set text failed")?.action
            != OhosSemanticAction::SetText("hi".to_owned())
    {
        return Err("a11y action mapping mismatch");
    }
    for legacy in [1u32, 2, 4, 8] {
        if map_ohos_a11y_action(id, legacy, None).is_ok() {
            return Err("legacy bit position accepted");
        }
    }
    Ok(())
}

fn t_element_id_and_scaled_rect_helpers() -> CheckResult {
    if element_id_to_i32(0).map_err(|_| "id 0 failed")? != 0
        || element_id_to_i32(i32::MAX as u64).map_err(|_| "id MAX failed")? != i32::MAX
        || element_id_to_i32(i32::MAX as u64 + 1).is_ok()
        || element_id_to_i32((7u64 << 32) | 2).is_ok()
        || packed_element_id_to_i32((7u64 << 32) | 2).map_err(|_| "packed 7 failed")? != 7
        || packed_element_id_to_i32(((i32::MAX as u64) << 32) | 9).map_err(|_| "packed MAX failed")? != i32::MAX
        || packed_element_id_to_i32(((i32::MAX as u64 + 1) << 32) | 1).is_ok()
    {
        return Err("element id helper mismatch");
    }
    if scale_a11y_rect_to_px([10.0, 20.0, 100.0, 40.0], 3.0).map_err(|_| "scale rect failed")? != [30, 60, 330, 180] {
        return Err("scaled rect mismatch");
    }
    for bad_scale in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        if scale_a11y_rect_to_px([0.0, 0.0, 10.0, 10.0], bad_scale).is_ok() {
            return Err("invalid scale accepted");
        }
    }
    if scale_a11y_rect_to_px([0.0, 0.0, -1.0, 10.0], 2.0).is_ok()
        || scale_a11y_rect_to_px([f32::NAN, 0.0, 10.0, 10.0], 2.0).is_ok()
        || scale_a11y_rect_to_px([1e12, 0.0, 10.0, 10.0], 2.0).is_ok()
    {
        return Err("invalid rect accepted");
    }
    Ok(())
}

fn t_surface_multi_window_isolation() -> CheckResult {
    let mut surface = HarmonyosSurface::with_form_factor(HarmonyFormFactor::Pc2In1);
    // SAFETY: Dummy non-null handles are never dereferenced (resize/hide/close checks only).
    let h1 = unsafe {
        forma_platform::harmonyos::window_handle_from_raw(std::ptr::without_provenance_mut(0x3000))
    }
    .ok_or("dummy handle h1 failed")?;
    // SAFETY: Dummy non-null handles are never dereferenced (resize/hide/close checks only).
    let h2 = unsafe {
        forma_platform::harmonyos::window_handle_from_raw(std::ptr::without_provenance_mut(0x4000))
    }
    .ok_or("dummy handle h2 failed")?;
    surface.attach_window(h1).map_err(|_| "attach h1 failed")?;
    let w1 = surface.open(&WindowSpec::new("win-1", 800, 600)).map_err(|_| "open w1 failed")?;
    surface.attach_window(h2).map_err(|_| "attach h2 failed")?;
    let w2 = surface.open(&WindowSpec::new("win-2", 1280, 720)).map_err(|_| "open w2 failed")?;
    if w1 == w2 {
        return Err("duplicate window ids");
    }
    let _ = surface.poll();
    surface.resize_window(w1, 1024, 768).map_err(|_| "resize w1 failed")?;
    if surface.resize_window(w1, 0, 768).is_ok()
        || Surface::size(&surface, w1) != Some(Size { width: 1024.0, height: 768.0 })
        || Surface::size(&surface, w2) != Some(Size { width: 1280.0, height: 720.0 })
        || surface.window_adapter(w1).and_then(|a| a.holder().surface_size()) != Some((1024, 768))
        || surface.window_adapter(w2).and_then(|a| a.holder().surface_size()) != Some((1280, 720))
        || surface.poll() != vec![ShellEvent::Resized { id: w1, width: 1024, height: 768, scale_factor: 1.0 }]
    {
        return Err("resize isolation failed");
    }
    surface.on_window_surface_hidden(w1).map_err(|_| "hide w1 failed")?;
    if surface.present_frame(w1, test_frame(4, 4)).map_err(|_| "present w1 failed")? != PresentOutcome::SkippedStatic
        || !surface.window_adapter(w2).is_some_and(|a| a.holder().can_present())
    {
        return Err("hide isolation failed");
    }
    surface.close(w1).map_err(|_| "close w1 failed")?;
    if surface.is_open(w1)
        || surface.window_adapter(w1).is_some()
        || surface.resize_window(w1, 640, 480).is_ok()
        || !surface.is_open(w2)
        || surface.present_path() != Some(OhosPresentPath::NativeWindowCpu)
        || !surface.window_adapter(w2).is_some_and(|a| a.holder().can_present())
    {
        return Err("close isolation failed");
    }
    Ok(())
}

fn t_surface_desktop_inputs_modifiers_wheel_2d() -> CheckResult {
    let mut surface = HarmonyosSurface::with_form_factor(HarmonyFormFactor::Pc2In1);
    let id = WindowId(42);
    let ctrl_shift = KeyModifiers::from_bits(KeyModifiers::CTRL | KeyModifiers::SHIFT);
    surface.push_key_with_modifiers(id, KEYCODE_ENTER, ctrl_shift, true);
    surface.push_key_with_modifiers(id, 999_999, ctrl_shift, false);
    if surface.last_modifiers() != ctrl_shift
        || surface.take_key_modifier_events()
            != vec![(id, Some(NativeKey::Enter), ctrl_shift, true), (id, None, ctrl_shift, false)]
    {
        return Err("modifier events mismatch");
    }
    surface.push_text_input(id, "");
    surface.push_text_input(id, "鸿蒙");
    if surface.poll() != vec![ShellEvent::TextInput { id, text: "鸿蒙".to_owned() }] {
        return Err("text input mismatch");
    }
    surface.push_pointer_button(id, PointerButton::Secondary, 10.0, 20.0, true);
    surface.push_pointer_button(id, PointerButton::Primary, 30.0, 40.0, true);
    if surface.last_pointer_button() != Some(PointerButton::Primary)
        || surface.take_pointer_button_events()
            != vec![
                (id, PointerButton::Secondary, 10.0, 20.0, true),
                (id, PointerButton::Primary, 30.0, 40.0, true),
            ]
    {
        return Err("pointer button events mismatch");
    }
    surface.push_wheel_2d(id, 5.0, 6.0, 12.0, 0.0);
    surface.push_wheel_2d(id, 5.0, 6.0, -3.0, 24.0);
    if surface.take_wheel_2d_events() != vec![(id, 5.0, 6.0, 12.0, 0.0), (id, 5.0, 6.0, -3.0, 24.0)] {
        return Err("wheel 2d events mismatch");
    }
    if surface.take_native_events()
        != vec![
            NativeEvent::KeyPressed { id, key: NativeKey::Enter, shift: true },
            NativeEvent::PointerPressed { id, x: 30.0, y: 40.0 },
            NativeEvent::Wheel { id, x: 5.0, y: 6.0, delta_y: 24.0 },
        ]
    {
        return Err("legacy native events mismatch");
    }
    Ok(())
}

#[unsafe(no_mangle)]
pub extern "C" fn forma_ohos_run_pub_selftest(index: u32) -> i32 {
    let res = match index {
        0 => t_surface_capabilities(),
        1 => t_surface_open_requires_window(),
        2 => t_surface_unknown_window_guards(),
        3 => t_surface_lifecycle_hide_skip_close(),
        4 => t_surface_events_avoid_area_a11y(),
        5 => t_keymap_dpad(),
        6 => t_keymap_editing(),
        7 => t_keymap_unknown(),
        8 => t_framebuffer_stride(),
        9 => t_framebuffer_caps(),
        10 => t_ime_and_a11y(),
        11 => t_desktop_titlebar_chain(),
        12 => t_desktop_udmf_drop(),
        13 => t_stage_vulkan_fallback(),
        14 => t_stage_vulkan_direct(),
        15 => t_stage_avoid_area(),
        16 => t_continuity_fhmc(),
        17 => t_a11y_action_codes_ndk_api26(),
        18 => t_element_id_and_scaled_rect_helpers(),
        19 => t_surface_multi_window_isolation(),
        20 => t_surface_desktop_inputs_modifiers_wheel_2d(),
        _ => return -1,
    };
    i32::from(res.is_ok())
}
EOF

cp "$REPO_ROOT/Cargo.lock" "$WORK_DIR/selftest-crate/Cargo.lock"
CARGO_TARGET_DIR="$WORK_DIR/selftest-target" \
  cargo build --offline --manifest-path "$WORK_DIR/selftest-crate/Cargo.toml" \
  --release --target aarch64-unknown-linux-ohos
cp "$WORK_DIR/selftest-target/aarch64-unknown-linux-ohos/release/libforma_ohos_pub_selftest.so" \
  "$PKG_DIR/libs/arm64-v8a/libforma_pub_tests.so"
"$LLVM_STRIP" "$PKG_DIR/libs/arm64-v8a/libforma_pub_tests.so"

echo "=== [3/6] Compiling NAPI probe + Stage EntryAbility + packaging unsigned HAP ==="
cat > "$WORK_DIR/probe.c" <<'EOF'
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <hilog/log.h>
#include <napi/native_api.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

#define W23_DOMAIN 0xF023
#define W23_TAG "FORMA_W23"
#define LOGW(...) ((void)OH_LOG_Print(LOG_APP, LOG_WARN, W23_DOMAIN, W23_TAG, __VA_ARGS__))
#define LOGE(...) ((void)OH_LOG_Print(LOG_APP, LOG_ERROR, W23_DOMAIN, W23_TAG, __VA_ARGS__))

typedef int32_t (*selftest_fn)(uint32_t);

static const char *const FFI_TEST_NAMES[] = {
    "ffi::tests::wait_and_close_fence_negative_fd_is_immediate_noop",
    "ffi::tests::wait_fence_fd_negative_fd_times_out_without_blocking",
    "ffi::tests::null_handle_guards_reject_null_pointers_with_error",
    "ffi::tests::dispatch_a11y_action_rejects_unknown_code_and_missing_text",
    "ffi::tests::stride_and_buffer_dimension_validation_handles_alignment_edge_cases",
};

static const char *const PUB_TEST_NAMES[] = {
    "surface::tests::harmonyos_surface_capabilities_honest_for_both_form_factors",
    "surface::tests::harmonyos_surface_open_requires_attached_window",
    "surface::tests::harmonyos_surface_unknown_window_close_and_query_guards",
    "surface::tests::harmonyos_surface_lifecycle_hide_skip_and_close_idempotent",
    "surface::tests::harmonyos_surface_events_avoid_area_and_a11y_action_guards",
    "keymap::tests::dpad_codes_map_to_arrow_variants",
    "keymap::tests::editing_codes_map_to_tab_enter_space_escape",
    "keymap::tests::unknown_key_maps_to_none_not_escape",
    "framebuffer::tests::harmonyos_stride_copy_writes_expected_pixels",
    "framebuffer::tests::form_factor_capability_profiles_differ_for_mobile_and_pc",
    "ime_a11y::tests::ohos_ime_and_a11y_abi_stubs_map_roundtrip",
    "desktop_2in1::tests::titlebar_chain_rejects_out_of_order_and_protects_control_buttons",
    "desktop_2in1::tests::udmf_drop_converts_to_engine_drag_drop",
    "stage::tests::harmonyos_surface_falls_back_to_cpu_when_vulkan_unavailable",
    "stage::tests::harmonyos_surface_selects_vulkan_when_probe_succeeds",
    "stage::tests::avoid_area_merges_max_insets_and_rejects_invalid_values",
    "continuity::tests::fhmc_roundtrip_and_rejects_bad_magic_version_oversize_and_route",
    "ime_a11y::tests::a11y_action_codes_match_ndk_api26_and_reject_old_bit_positions",
    "ime_a11y::tests::element_id_and_scaled_rect_helpers_reject_overflow_and_invalid_scale",
    "surface::tests::harmonyos_multi_window_isolates_resize_hide_and_close_per_window",
    "surface::tests::harmonyos_desktop_inputs_preserve_modifiers_text_buttons_and_wheel_2d",
};

static void log_selinux_and_id(void) {
    char attr[256];
    memset(attr, 0, sizeof(attr));
    int fd = open("/proc/self/attr/current", O_RDONLY);
    if (fd >= 0) {
        ssize_t n = read(fd, attr, sizeof(attr) - 1);
        close(fd);
        if (n > 0) {
            while (n > 0 && (attr[n - 1] == '\n' || attr[n - 1] == '\0')) {
                attr[--n] = '\0';
            }
        } else {
            snprintf(attr, sizeof(attr), "<read_err:%d>", errno);
        }
    } else {
        snprintf(attr, sizeof(attr), "<open_err:%d:%s>", errno, strerror(errno));
    }
    LOGW("CTX pid=%{public}d uid=%{public}u euid=%{public}u selinux=%{public}s",
         (int)getpid(), (unsigned)getuid(), (unsigned)geteuid(), attr);
}

static int check_symbol(const char *lib, const char *sym) {
    dlerror();
    void *h = dlopen(lib, RTLD_NOW);
    if (!h) {
        const char *err = dlerror();
        LOGE("DLSYM lib=%{public}s dlopen=FAIL err=%{public}s", lib, err ? err : "<null>");
        return 0;
    }
    dlerror();
    void *p = dlsym(h, sym);
    const char *err = dlerror();
    if (!p || err) {
        LOGE("DLSYM lib=%{public}s sym=%{public}s dlsym=FAIL err=%{public}s",
             lib, sym, err ? err : "<null>");
        return 0;
    }
    LOGW("DLSYM lib=%{public}s sym=%{public}s handle=%{public}p addr=%{public}p OK",
         lib, sym, h, p);
    return 1;
}

static int find_self_lib_dir(char *out, size_t out_sz) {
    Dl_info info;
    if (dladdr((void *)&find_self_lib_dir, &info) && info.dli_fname) {
        const char *slash = strrchr(info.dli_fname, '/');
        if (slash && (size_t)(slash - info.dli_fname) < out_sz) {
            size_t len = (size_t)(slash - info.dli_fname);
            memcpy(out, info.dli_fname, len);
            out[len] = '\0';
            LOGW("LIBPATH dir=%{public}s", out);
            return 1;
        }
    }
    return 0;
}

static int try_exec_test_bin(const char *path, const char *label) {
    struct stat st;
    if (stat(path, &st) != 0) {
        LOGE("EXEC[%{public}s] stat failed errno=%{public}d (%{public}s)",
             label, errno, strerror(errno));
        return -1;
    }
    int ax = access(path, X_OK);
    int ax_err = (ax == 0) ? 0 : errno;
    LOGW("EXEC[%{public}s] path=%{public}s size=%{public}lld mode=%{public}o access_x=%{public}d errno=%{public}d",
         label, path, (long long)st.st_size, (unsigned)(st.st_mode & 07777), ax, ax_err);

    int pipefd[2];
    if (pipe(pipefd) != 0) {
        LOGE("EXEC[%{public}s] pipe failed errno=%{public}d", label, errno);
        return -1;
    }
    pid_t pid = fork();
    if (pid < 0) {
        LOGE("EXEC[%{public}s] fork failed errno=%{public}d (%{public}s)",
             label, errno, strerror(errno));
        close(pipefd[0]);
        close(pipefd[1]);
        return -1;
    }
    if (pid == 0) {
        close(pipefd[0]);
        dup2(pipefd[1], STDOUT_FILENO);
        dup2(pipefd[1], STDERR_FILENO);
        close(pipefd[1]);
        char *const argv[] = {(char *)path, "--test-threads=1", NULL};
        char *const envp[] = {NULL};
        execve(path, argv, envp);
        int e = errno;
        dprintf(STDERR_FILENO, "EXECVE_ERR errno=%d (%s)\n", e, strerror(e));
        _exit(127);
    }
    close(pipefd[1]);
    char buf[1024];
    ssize_t n = read(pipefd[0], buf, sizeof(buf) - 1);
    while (n > 0) {
        buf[n] = '\0';
        char *nl = strpbrk(buf, "\r\n");
        if (nl) *nl = '\0';
        if (buf[0] != '\0') {
            LOGW("EXEC_OUT[%{public}s] %{public}s", label, buf);
        }
        n = read(pipefd[0], buf, sizeof(buf) - 1);
    }
    close(pipefd[0]);
    int status = 0;
    waitpid(pid, &status, 0);
    int code = WIFEXITED(status) ? WEXITSTATUS(status) : -1;
    LOGW("EXEC[%{public}s] exited code=%{public}d", label, code);
    return code;
}

static void run_selftest_so(
    const char *so_path,
    const char *sym_name,
    const char *const *names,
    uint32_t expected_count,
    int *passed,
    int *failed
) {
    dlerror();
    void *h = dlopen(so_path, RTLD_NOW);
    if (!h) {
        LOGE("SELFTEST_DLOPEN FAIL path=%{public}s err=%{public}s", so_path, dlerror());
        *failed += (int)expected_count;
        return;
    }
    dlerror();
    selftest_fn fn = (selftest_fn)dlsym(h, sym_name);
    const char *err = dlerror();
    if (!fn || err) {
        LOGE("SELFTEST_DLSYM FAIL sym=%{public}s err=%{public}s", sym_name, err ? err : "<null>");
        *failed += (int)expected_count;
        return;
    }
    uint32_t idx = 0;
    for (; idx < expected_count; idx++) {
        int32_t rc = fn(idx);
        if (rc == 1) {
            (*passed)++;
            LOGW("TEST %{public}s ... ok", names[idx]);
        } else {
            (*failed)++;
            LOGE("TEST %{public}s ... FAILED (rc=%{public}d)", names[idx], (int)rc);
        }
    }
    if (fn(expected_count) != -1) {
        LOGE("SELFTEST_SENTINEL WARN sym=%{public}s unexpected extra case", sym_name);
    }
}

static int run_all_checks(const char *cache_dir) {
    LOGW("PROBE_START");
    log_selinux_and_id();

    int sym_ok = 0;
    sym_ok += check_symbol("libace_ndk.z.so", "OH_ArkUI_XComponent_GetNativeWindow");
    sym_ok += check_symbol("libnative_window.so", "OH_NativeWindow_NativeWindowRequestBuffer");
    sym_ok += check_symbol("libohinputmethod.so", "OH_CursorInfo_Create");
    sym_ok += check_symbol("libohinputmethod.so", "OH_CursorInfo_Destroy");
    sym_ok += check_symbol("libohinputmethod.so", "OH_InputMethodProxy_NotifyCursorUpdate");
    LOGW("DLSYM_SUMMARY ok=%{public}d/5", sym_ok);

    char libdir[512];
    int exec_rc = -1;
    int passed = 0;
    int failed = 0;
    if (find_self_lib_dir(libdir, sizeof(libdir))) {
        char path[768];

        snprintf(path, sizeof(path), "%s/libforma_platform_tests.so", libdir);
        exec_rc = try_exec_test_bin(path, "TESTBIN_BUNDLE");
        if (exec_rc != 0 && cache_dir && cache_dir[0] != '\0') {
            char dst[768];
            snprintf(dst, sizeof(dst), "%s/forma_platform_tests", cache_dir);
            int in_fd = open(path, O_RDONLY);
            int out_fd = open(dst, O_WRONLY | O_CREAT | O_TRUNC, 0755);
            if (in_fd >= 0 && out_fd >= 0) {
                char cbuf[16384];
                ssize_t rn;
                while ((rn = read(in_fd, cbuf, sizeof(cbuf))) > 0) {
                    (void)write(out_fd, cbuf, (size_t)rn);
                }
                close(in_fd);
                close(out_fd);
                chmod(dst, 0755);
                exec_rc = try_exec_test_bin(dst, "TESTBIN_CACHE");
            } else {
                if (in_fd >= 0) close(in_fd);
                if (out_fd >= 0) close(out_fd);
            }
        }

        snprintf(path, sizeof(path), "%s/libforma_platform.so", libdir);
        run_selftest_so(
            path,
            "forma_ohos_run_ffi_selftest",
            FFI_TEST_NAMES,
            (uint32_t)(sizeof(FFI_TEST_NAMES) / sizeof(FFI_TEST_NAMES[0])),
            &passed,
            &failed
        );

        snprintf(path, sizeof(path), "%s/libforma_pub_tests.so", libdir);
        run_selftest_so(
            path,
            "forma_ohos_run_pub_selftest",
            PUB_TEST_NAMES,
            (uint32_t)(sizeof(PUB_TEST_NAMES) / sizeof(PUB_TEST_NAMES[0])),
            &passed,
            &failed
        );
    } else {
        LOGE("LIBPATH not found");
        failed = 26;
    }

    LOGW("FORMA_TEST_RESULT passed=%{public}d failed=%{public}d exec_rc=%{public}d sym_ok=%{public}d/5",
         passed, failed, exec_rc, sym_ok);
    return (sym_ok == 5 && failed == 0 && passed == 26) ? 0 : 1;
}

static napi_value RunProbe(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1];
    char cache_dir[512];
    memset(cache_dir, 0, sizeof(cache_dir));
    if (napi_get_cb_info(env, info, &argc, args, NULL, NULL) == napi_ok && argc >= 1) {
        size_t len = 0;
        napi_get_value_string_utf8(env, args[0], cache_dir, sizeof(cache_dir), &len);
    }
    int rc = run_all_checks(cache_dir);
    napi_value res;
    napi_create_int32(env, rc, &res);
    return res;
}

static napi_value Init(napi_env env, napi_value exports) {
    LOGW("NAPI_INIT entered");
    napi_property_descriptor desc[] = {
        {"runProbe", NULL, RunProbe, NULL, NULL, NULL, napi_default, NULL},
    };
    napi_define_properties(env, exports, 1, desc);
    return exports;
}

static napi_module g_module = {
    .nm_version = 1,
    .nm_flags = 0,
    .nm_filename = NULL,
    .nm_register_func = Init,
    .nm_modname = "probe",
    .nm_priv = ((void *)0),
    .reserved = {0},
};

__attribute__((constructor)) static void RegisterProbeModule(void) {
    napi_module_register(&g_module);
}
EOF

"$CLANG" --target=aarch64-linux-ohos --sysroot="$SYSROOT" \
  -shared -fPIC -O2 -Wall -Wextra \
  -o "$PKG_DIR/libs/arm64-v8a/libprobe.so" \
  "$WORK_DIR/probe.c" \
  -lace_napi.z -lhilog_ndk.z -ldl

cat > "$WORK_DIR/EntryAbility.js" <<EOF
import UIAbility from '@ohos:app.ability.UIAbility';
import hilog from '@ohos:hilog';

export default class EntryAbility extends UIAbility {
  onCreate(want, launchParam) {
    try {
      const cacheDir = (this.context && this.context.cacheDir) ? String(this.context.cacheDir) : '';
      let probe = globalThis.requireNapi('probe', true, '${BUNDLE_NAME}/entry');
      if (!probe || typeof probe.runProbe !== 'function') {
        probe = globalThis.requireNapi('probe', true);
      }
      if (!probe || typeof probe.runProbe !== 'function') {
        probe = globalThis.requireNapi('probe');
      }
      if (probe && typeof probe.runProbe === 'function') {
        const rc = probe.runProbe(cacheDir);
        hilog.warn(0xF023, 'FORMA_W23', 'JS_RUNPROBE rc=%{public}d', rc);
      } else {
        hilog.error(0xF023, 'FORMA_W23', 'JS_ERR requireNapi(probe) unavailable');
      }
    } catch (err) {
      hilog.error(0xF023, 'FORMA_W23', 'JS_CATCH %{public}s', String(err));
    }
  }
  onDestroy() {}
  onWindowStageCreate(windowStage) {}
  onWindowStageDestroy() {}
  onForeground() {}
  onBackground() {}
}
EOF

cat > "$WORK_DIR/filesInfo.txt" <<EOF
$WORK_DIR/EntryAbility.js;ets/entryability/EntryAbility;esm;ets/entryability/EntryAbility.js;entry
EOF
"$ES2ABC" @"$WORK_DIR/filesInfo.txt" --module --merge-abc --target-api-version "$COMPAT_API" --output "$PKG_DIR/ets/modules.abc"

cat > "$WORK_DIR/res-in/resources/base/element/string.json" <<'EOF'
{
  "string": [
    { "name": "app_name", "value": "FormaOHOSTest" },
    { "name": "entry_desc", "value": "FormaUI AppSpawn Verification Probe" },
    { "name": "ability_label", "value": "FormaTest" }
  ]
}
EOF
cat > "$WORK_DIR/res-in/resources/base/element/color.json" <<'EOF'
{ "color": [ { "name": "start_window_background", "value": "#FFFFFF" } ] }
EOF
cat > "$WORK_DIR/res-in/resources/base/profile/main_pages.json" <<'EOF'
{ "src": [] }
EOF
python3 - "$WORK_DIR/res-in/resources/base/media/app_icon.png" <<'PY'
import struct, sys, zlib
def chunk(tag, data):
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
w, h = 64, 64
raw = b"".join(b"\x00" + b"\x3b\x82\xf6\xff" * w for _ in range(h))
png = (
    b"\x89PNG\r\n\x1a\n"
    + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
    + chunk(b"IDAT", zlib.compress(raw))
    + chunk(b"IEND", b"")
)
with open(sys.argv[1], "wb") as f:
    f.write(png)
PY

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
    "compileSdkVersion": "5.0.0.71",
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

"$JAVA_BIN" -jar "$PACK_JAR" \
  --mode hap \
  --json-path "$PKG_DIR/module.json" \
  --resources-path "$PKG_DIR/resources" \
  --index-path "$PKG_DIR/resources.index" \
  --ets-path "$PKG_DIR/ets" \
  --lib-path "$PKG_DIR/libs" \
  --pack-info-path "$PKG_DIR/pack.info" \
  --out-path "$WORK_DIR/entry-unsigned.hap" \
  --force true

echo "=== [4/6] Starting emulator '$EMU_NAME' (port $EMU_PORT) & verifying hdc ==="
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

# Verify hdc file channel is responsive before sending the signed HAP.
printf 'probe\n' > "$WORK_DIR/probe.txt"
python3 - "$HDC" "$TARGET" "$WORK_DIR/probe.txt" <<'PY'
import subprocess, sys, time
hdc, target, src = sys.argv[1], sys.argv[2], sys.argv[3]
for attempt in range(1, 7):
    try:
        r = subprocess.run([hdc, "-t", target, "file", "send", src, "/data/local/tmp/forma_w23_probe.txt"],
                           capture_output=True, text=True, timeout=10)
        if r.returncode == 0 and "finish" in r.stdout.lower():
            print(f"hdc file channel ready (attempt {attempt})")
            sys.exit(0)
        print(f"hdc file channel probe failed (attempt {attempt}): {r.stdout.strip()} {r.stderr.strip()}", file=sys.stderr)
    except subprocess.TimeoutExpired:
        print(f"hdc file channel probe timeout (attempt {attempt})", file=sys.stderr)
    subprocess.run([hdc, "tconn", target, "-remove"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if attempt == 3:
        targets = subprocess.run([hdc, "list", "targets"], capture_output=True, text=True).stdout
        active = [ln.strip() for ln in targets.splitlines() if ln.strip() and "[Empty]" not in ln]
        if len(active) <= 1:
            subprocess.run([hdc, "kill", "-r"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(2)
    subprocess.run([hdc, "tconn", target], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
sys.exit(1)
PY

echo "=== [5/6] Signing HAP with ephemeral UDID-bound dev certs & installing ==="
API_OUT="$("$HDC" -t "$TARGET" shell "param get const.ohos.apiversion; param get const.ohos.fullname; echo RC=\$?")"
echo "$API_OUT"
UDID_RAW="$("$HDC" -t "$TARGET" shell "bm get -u; echo RC=\$?")"
UDID="$(echo "$UDID_RAW" | grep -E '^[0-9A-Fa-f]{32,}$' | head -n 1 | tr -d '\r\n')"
if [[ -z "$UDID" ]]; then
  echo "ERROR: failed to extract device UDID from: $UDID_RAW" >&2
  exit 1
fi
echo "Device UDID: $UDID"

"$SCRIPT_DIR/ohos-package-release.sh" --gen-dev-certs "$CERTS_DIR" \
  --mode self-signed --bundle "$BUNDLE_NAME" --udid "$UDID" >/dev/null
(
  # shellcheck disable=SC1091
  source "$CERTS_DIR/dev-sign.env"
  "$SCRIPT_DIR/ohos-package-release.sh" \
    --unsigned-hap "$WORK_DIR/entry-unsigned.hap" \
    --out "$OUT_DIR" \
    --module entry \
    --compat-api "$COMPAT_API" >/dev/null
)

python3 - "$HDC" "$TARGET" "$OUT_DIR/entry-signed.hap" <<'PY'
import subprocess, sys
r = subprocess.run([sys.argv[1], "-t", sys.argv[2], "file", "send", sys.argv[3], "/data/local/tmp/forma_w23.hap"],
                   capture_output=True, text=True, timeout=60)
print(r.stdout.strip())
if r.returncode != 0 or "finish" not in r.stdout.lower():
    print(r.stderr.strip(), file=sys.stderr)
    sys.exit(1)
PY

INSTALL_OUT="$("$HDC" -t "$TARGET" shell "bm install -p /data/local/tmp/forma_w23.hap; echo RC=\$?")"
echo "$INSTALL_OUT"
"$HDC" -t "$TARGET" shell "rm -f /data/local/tmp/forma_w23.hap /data/local/tmp/forma_w23_probe.txt; echo RC=\$?" >/dev/null
if ! echo "$INSTALL_OUT" | grep -q 'install bundle successfully'; then
  echo "ERROR: bm install failed" >&2
  exit 1
fi

echo "=== [6/6] Launching EntryAbility & collecting AppSpawn hilog ==="
"$HDC" -t "$TARGET" shell "hilog -b I; hilog -G 16M; hilog -r; echo RC=\$?" >/dev/null
START_OUT="$("$HDC" -t "$TARGET" shell "aa start -a EntryAbility -b $BUNDLE_NAME; echo RC=\$?")"
echo "$START_OUT"
if ! echo "$START_OUT" | grep -q 'start ability successfully'; then
  echo "ERROR: aa start failed" >&2
  exit 1
fi

HILOG_OUT=""
for _ in $(seq 1 "$RUN_WAIT_SECS"); do
  sleep 1
  HILOG_OUT="$("$HDC" -t "$TARGET" shell "hilog -x | grep 'FORMA_W23'; echo RC=\$?" || true)"
  if echo "$HILOG_OUT" | grep -q 'FORMA_TEST_RESULT'; then
    break
  fi
done

echo "--- FORMA_W23 hilog ---"
echo "$HILOG_OUT"

"$HDC" -t "$TARGET" uninstall "$BUNDLE_NAME"

if ! echo "$HILOG_OUT" | grep -q 'DLSYM_SUMMARY ok=5/5'; then
  echo "ERROR: missing DLSYM_SUMMARY ok=5/5 in hilog" >&2
  exit 1
fi
MIN_PASSED=26
NORM_HILOG="$(printf '%s\n' "$HILOG_OUT" | tr -d '\r')"
RESULT_LINES="$(grep 'FORMA_TEST_RESULT' <<< "$NORM_HILOG" || true)"
if [[ -z "$RESULT_LINES" ]]; then
  echo "ERROR: missing FORMA_TEST_RESULT line in hilog" >&2
  exit 1
fi
RESULT_RE='FORMA_TEST_RESULT[[:space:]]+passed=([0-9]+)[[:space:]]+failed=([0-9]+)([[:space:]]|$)'
PASSED_COUNT=""
while IFS= read -r result_line; do
  [[ -n "$result_line" ]] || continue
  if [[ ! "$result_line" =~ $RESULT_RE ]]; then
    echo "ERROR: malformed FORMA_TEST_RESULT line: $result_line" >&2
    exit 1
  fi
  line_passed="${BASH_REMATCH[1]}"
  line_failed="${BASH_REMATCH[2]}"
  trimmed_passed="${line_passed#"${line_passed%%[!0]*}"}"
  [[ -n "$trimmed_passed" ]] || trimmed_passed="0"
  # Reject >9 digits after stripping leading zeros to avoid Bash 3.2 64-bit wrap.
  if (( ${#trimmed_passed} > 9 )); then
    echo "ERROR: FORMA_TEST_RESULT passed count exceeds 9 digits: $line_passed" >&2
    exit 1
  fi
  if [[ ! "$line_failed" =~ ^0+$ ]] || (( 10#$trimmed_passed < MIN_PASSED )); then
    echo "ERROR: FORMA_TEST_RESULT check failed (passed=${line_passed}, failed=${line_failed}, expected passed>=${MIN_PASSED} and failed==0)" >&2
    exit 1
  fi
  PASSED_COUNT="$((10#$trimmed_passed))"
done <<< "$RESULT_LINES"
# Reject any non-zero failed= marker anywhere in hilog without grep -q SIGPIPE fail-open.
if grep -E '(^|[^[:alnum:]_])failed=0*[1-9][0-9]*([^0-9]|$)' <<< "$NORM_HILOG" >/dev/null; then
  echo "ERROR: unexpected non-zero failed= count detected in hilog" >&2
  exit 1
fi

echo "PASS: HarmonyOS NEXT AppSpawn signed .hap verification succeeded (5/5 dlsym, ${PASSED_COUNT} passed; 0 failed)."
