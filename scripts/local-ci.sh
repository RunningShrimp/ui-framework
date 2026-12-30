#!/usr/bin/env bash
# Local CI mirror for `.github/workflows/ci.yml` and `branch-flow.yml` (via `act`)
# plus workflow/script linting.
# Compatible with Bash 3.2 (macOS default `/bin/bash`) and Bash 5+.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

readonly ALL_JOBS=(
  lint
  act
  gates-macos
  gates-linux
  android-ndk
  cross-check
  standalone
  embedded
)

readonly STRAY_LOCKS=(
  "bindings/forma-ohos-napi/Cargo.lock"
  "examples/forma-embedded-mcu/Cargo.lock"
  "examples/forma-embedded-rpi/Cargo.lock"
)

SELECTED_JOBS=""
JOB_FLAG_SEEN=0
ACT_EXPLICIT=0
ACT_TMP_DIR=""
SKIP_PODMAN=0
SKIP_ANDROID=0

SUMMARY_JOBS=()
SUMMARY_STATUS=()
SUMMARY_ELAPSED=()

usage() {
  cat <<'EOF'
Usage: scripts/local-ci.sh [OPTIONS]

Run FormaUI local CI stages mirroring .github/workflows/ci.yml.

Options:
  -h, --help         Show this help message and exit.
  --job <list>       Run a comma-separated (or repeatable) subset of jobs.
                     Valid names: all, lint, act, gates-macos, gates-linux,
                                  android-ndk, cross-check, standalone, embedded,
                                  release (opt-in; excluded from 'all')
                     Default: all
  --skip-podman      Skip act and gates-linux (marked SKIP) and pass
                     CROSS_CHECK_SKIP_PODMAN=1 to cross-check.
  --skip-android     Skip android-ndk (marked SKIP).

Jobs:
  lint               actionlint, shellcheck, AGENTS.md budget, forma-kernel LOC,
                     and root Cargo.lock uniffi isolation.
  act                Podman/Docker-backed act executing .github/workflows/branch-flow.yml
                     across positive & negative PR cases (SKIP under --skip-podman
                     or when act is not installed during --job all).
  gates-macos        gate.sh, platform gpu / no-default-features tests,
                     iOS sim check, wasm32 build, JS/MJS syntax checks, forma-ts tests.
  gates-linux        Single podman container (rust:1.99-trixie, --offline, -j 1)
                     running all 8 Linux CI checks (rc1..rc8).
                     Note: rust:1.99-trixie omits cargo-clippy; -D warnings enforces rustc warnings.
  android-ndk        Auto-discover Android NDK and run scripts/check-android.sh.
  cross-check        Run scripts/cross-check.sh with offline/-j 1 settings.
  standalone         Test all 6 standalone manifests (7 commands, --offline).
  embedded           Build no_std release artifacts for thumbv8m.main, thumbv7em,
                     and riscv32imac and report libforma_*.rlib sizes.
  release            Opt-in release-readiness gate (scripts/check-release.sh);
                     not included in --job all.
EOF
}

cleanup_stray_locks() {
  local lock
  for lock in "${STRAY_LOCKS[@]}"; do
    if [[ -f "$REPO_ROOT/$lock" ]] && ! git -C "$REPO_ROOT" ls-files --error-unmatch -- "$lock" >/dev/null 2>&1; then
      rm -f "$REPO_ROOT/$lock"
    fi
  done
}

on_int() {
  cleanup_stray_locks
  exit 130
}

on_term() {
  cleanup_stray_locks
  exit 143
}

trap cleanup_stray_locks EXIT
trap on_int INT
trap on_term TERM

add_job() {
  local name="$1"
  local from_all="${2:-0}"
  local j
  case "$name" in
    all)
      for j in "${ALL_JOBS[@]}"; do
        add_job "$j" 1
      done
      ;;
    lint|act|gates-macos|gates-linux|android-ndk|cross-check|standalone|embedded|release)
      if [[ "$name" == "act" && "$from_all" -eq 0 ]]; then
        ACT_EXPLICIT=1
      fi
      if ! job_selected "$name"; then
        SELECTED_JOBS="${SELECTED_JOBS} ${name} "
      fi
      ;;
    "")
      echo "[local-ci] ERROR: empty job name in --job" >&2
      exit 1
      ;;
    *)
      echo "[local-ci] ERROR: unknown job '$name' (run --help for valid names)" >&2
      exit 1
      ;;
  esac
}

add_job_list() {
  local raw="$1"
  if [[ -z "$raw" || "$raw" == ,* || "$raw" == *, || "$raw" == *,,* ]]; then
    echo "[local-ci] ERROR: invalid --job list '$raw'" >&2
    exit 1
  fi
  local part
  local parts=()
  IFS=',' read -r -a parts <<< "$raw"
  if [[ "${#parts[@]}" -eq 0 ]]; then
    echo "[local-ci] ERROR: empty --job list" >&2
    exit 1
  fi
  for part in "${parts[@]}"; do
    add_job "$part"
  done
}

job_selected() {
  case "$SELECTED_JOBS" in
    *" $1 "*) return 0 ;;
    *) return 1 ;;
  esac
}

parse_args() {
  while [[ $# -gt 0 ]]; do
    case "$1" in
      -h|--help)
        usage
        exit 0
        ;;
      --job)
        if [[ $# -lt 2 ]]; then
          echo "[local-ci] ERROR: --job requires a value" >&2
          exit 1
        fi
        JOB_FLAG_SEEN=1
        add_job_list "$2"
        shift 2
        ;;
      --job=*)
        JOB_FLAG_SEEN=1
        add_job_list "${1#--job=}"
        shift
        ;;
      --skip-podman)
        SKIP_PODMAN=1
        shift
        ;;
      --skip-android)
        SKIP_ANDROID=1
        shift
        ;;
      *)
        echo "[local-ci] ERROR: unknown option '$1' (run --help for usage)" >&2
        exit 1
        ;;
    esac
  done

  if [[ "$JOB_FLAG_SEEN" -eq 0 ]]; then
    add_job all
  fi
}

sort_versions() {
  if printf '1.0\n2.0\n' | sort -V >/dev/null 2>&1; then
    sort -V
  else
    sort -t. -k1,1n -k2,2n -k3,3n
  fi
}

record_summary() {
  SUMMARY_JOBS+=("$1")
  SUMMARY_STATUS+=("$2")
  SUMMARY_ELAPSED+=("$3")
}

print_summary() {
  echo ""
  printf '%-16s %-8s %s\n' "JOB" "STATUS" "ELAPSED_S"
  printf '%-16s %-8s %s\n' "----------------" "--------" "---------"
  local i=0
  local count="${#SUMMARY_JOBS[@]}"
  while [[ "$i" -lt "$count" ]]; do
    printf '%-16s %-8s %s\n' "${SUMMARY_JOBS[$i]}" "${SUMMARY_STATUS[$i]}" "${SUMMARY_ELAPSED[$i]}"
    i=$((i + 1))
  done
}

job_lint() {
  if command -v actionlint >/dev/null 2>&1; then
    echo "-- actionlint .github/workflows/*.yml"
    actionlint .github/workflows/*.yml
  else
    echo "WARN: actionlint not installed; skipping workflow lint" >&2
  fi

  local sc_files=(
    scripts/gate.sh
    scripts/cross-check.sh
    scripts/check-ios-sim.sh
    scripts/check-web-e2e.sh
    scripts/check-android-run.sh
    scripts/check-android.sh
    scripts/build-ohos-host.sh
    scripts/local-ci.sh
    scripts/check-release.sh
  )
  if command -v shellcheck >/dev/null 2>&1; then
    echo "-- shellcheck -S warning (${#sc_files[@]} scripts)"
    shellcheck -S warning "${sc_files[@]}"
  else
    echo "WARN: shellcheck not installed; skipping script lint" >&2
  fi

  local agents_chars
  agents_chars=$(wc -m < AGENTS.md | tr -d '[:space:]')
  echo "-- AGENTS.md chars: $agents_chars / 3000"
  test "$agents_chars" -le 3000

  local kernel_loc
  kernel_loc=$(find crates/forma-kernel -name '*.rs' -print0 | xargs -0 wc -l | tail -1 | awk '{print $1}')
  echo "-- forma-kernel LOC: $kernel_loc / 15000"
  test "$kernel_loc" -le 15000

  local uniffi_count
  uniffi_count=$(grep -c 'name = "uniffi' Cargo.lock || true)
  echo "-- uniffi entries in root Cargo.lock: $uniffi_count"
  test "$uniffi_count" -eq 0
}

_run_act() {
  local docker_host="$1"
  shift
  if [[ -n "$docker_host" ]]; then
    DOCKER_HOST="$docker_host" act "$@"
  else
    act "$@"
  fi
}

job_act() {
  if ! command -v act >/dev/null 2>&1; then
    echo "[local-ci] ERROR: act is required for --job act (install via 'brew install act')" >&2
    return 1
  fi

  local docker_host=""
  local runtime=""
  local sock=""
  if [[ -n "${DOCKER_HOST:-}" ]]; then
    docker_host="$DOCKER_HOST"
    case "$docker_host" in
      *podman*)
        if command -v podman >/dev/null 2>&1; then
          runtime="podman"
        fi
        ;;
      *)
        if command -v docker >/dev/null 2>&1; then
          runtime="docker"
        fi
        ;;
    esac
  elif command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1; then
    docker_host=""
    runtime="docker"
  elif command -v podman >/dev/null 2>&1; then
    if sock="$(podman machine inspect --format '{{.ConnectionInfo.PodmanSocket.Path}}' 2>/dev/null)" && [[ -n "$sock" && -S "$sock" ]]; then
      docker_host="unix://${sock}"
      runtime="podman"
    elif [[ -S "/run/user/$(id -u)/podman/podman.sock" ]]; then
      docker_host="unix:///run/user/$(id -u)/podman/podman.sock"
      runtime="podman"
    fi
  fi

  if [[ -z "$docker_host" && -z "$runtime" ]]; then
    echo "[local-ci] ERROR: neither Docker daemon nor Podman socket found (start Docker or 'podman machine start', or set DOCKER_HOST; or pass --skip-podman)" >&2
    return 1
  fi

  local arch=""
  case "$(uname -m)" in
    arm64|aarch64) arch="linux/arm64" ;;
    x86_64|amd64) arch="linux/amd64" ;;
    *)
      echo "[local-ci] ERROR: unsupported host architecture '$(uname -m)' for act container" >&2
      return 1
      ;;
  esac

  local image="docker.io/library/rust:1.99-trixie"
  if [[ "$runtime" == "podman" ]]; then
    if ! podman image exists "$image"; then
      echo "[local-ci] ERROR: cached image '$image' not found in Podman (run 'podman pull $image')" >&2
      return 1
    fi
  elif [[ "$runtime" == "docker" ]]; then
    if ! docker image inspect "$image" >/dev/null 2>&1; then
      echo "[local-ci] ERROR: cached image '$image' not found in Docker (run 'docker pull $image')" >&2
      return 1
    fi
  fi

  # Non-local so the subshell EXIT trap can still read it after job_act returns.
  ACT_TMP_DIR="$(mktemp -d)"
  trap 'if [[ -n "${ACT_TMP_DIR:-}" ]]; then rm -rf "$ACT_TMP_DIR"; fi' EXIT

  local act_args=(
    --container-architecture "$arch"
    --container-daemon-socket -
    -P "ubuntu-latest=${image}"
    --pull=false
    --rm
  )

  echo "-- act --list (.github/workflows)"
  _run_act "$docker_host" --list -W .github/workflows "${act_args[@]}"

  local cases=(
    "pass:feat/local-ci-act:dev:branch-flow: OK"
    "pass:dev:main:branch-flow: OK"
    "fail:feat/local-ci-act:main:Invalid merge target"
    "fail:main:dev:Invalid merge target"
  )
  local idx=0
  local spec expect head_ref base_ref marker event_json log_file rc
  for spec in "${cases[@]}"; do
    idx=$((idx + 1))
    expect="${spec%%:*}"
    spec="${spec#*:}"
    head_ref="${spec%%:*}"
    spec="${spec#*:}"
    base_ref="${spec%%:*}"
    marker="${spec#*:}"

    event_json="${ACT_TMP_DIR}/event-${idx}.json"
    log_file="${ACT_TMP_DIR}/case-${idx}.log"
    cat >"$event_json" <<EOF
{"pull_request":{"head":{"ref":"${head_ref}","repo":{"full_name":"RunningShrimp/ui-framework"}},"base":{"ref":"${base_ref}"}},"repository":{"full_name":"RunningShrimp/ui-framework"}}
EOF

    echo "-- act branch-flow [${expect}]: ${head_ref} -> ${base_ref}"
    set +e
    _run_act "$docker_host" pull_request \
      -W .github/workflows/branch-flow.yml \
      "${act_args[@]}" \
      -e "$event_json" >"$log_file" 2>&1
    rc=$?
    set -e

    if [[ "$expect" == "pass" ]]; then
      if [[ "$rc" -ne 0 ]] || ! grep -qF "$marker" "$log_file"; then
        echo "[local-ci] ERROR: act branch-flow expected exit 0 and '${marker}' for ${head_ref} -> ${base_ref} (got exit ${rc})" >&2
        cat "$log_file" >&2
        return 1
      fi
    else
      if [[ "$rc" -eq 0 ]] || ! grep -qF "$marker" "$log_file"; then
        echo "[local-ci] ERROR: act branch-flow expected non-zero exit and '${marker}' for ${head_ref} -> ${base_ref} (got exit ${rc})" >&2
        cat "$log_file" >&2
        return 1
      fi
    fi
    echo "   OK (exit ${rc})"
  done
}

job_gates_macos() {
  bash scripts/gate.sh
  RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-D warnings" cargo test -p forma-platform --features gpu
  RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-D warnings" cargo test -p forma-design --no-default-features --lib
  RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-D warnings" cargo test -p forma-text --no-default-features --lib
  bash scripts/check-ios-sim.sh
  cargo build -p forma-platform --target wasm32-unknown-unknown

  node --check tests/e2e/e2e.mjs
  local js_count=0
  local f
  for f in packages/forma-ts/src/*.js packages/forma-ts/src/*.mjs; do
    if [[ -f "$f" ]]; then
      node --check "$f"
      js_count=$((js_count + 1))
    fi
  done
  if [[ "$js_count" -eq 0 ]]; then
    echo "[local-ci] ERROR: no .js/.mjs files found in packages/forma-ts/src/" >&2
    return 1
  fi

  npm --prefix packages/forma-ts test
}

job_gates_linux() {
  if ! command -v podman >/dev/null 2>&1; then
    echo "[local-ci] ERROR: podman is required for gates-linux (or pass --skip-podman)" >&2
    return 1
  fi

  podman run --rm \
    -v "$REPO_ROOT:/work" \
    -v forma-cc-registry:/usr/local/cargo/registry \
    -v forma-cc-target:/target \
    -e CARGO_TARGET_DIR=/target \
    -e RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-D warnings" \
    -w /work \
    docker.io/library/rust:1.99-trixie \
    bash -c '
      set -u
      run_check() {
        local label="$1"
        shift
        echo "== linux: $label"
        "$@"
      }
      rc1=0; rc2=0; rc3=0; rc4=0; rc5=0; rc6=0; rc7=0; rc8=0
      run_check "workspace tests" cargo test --workspace --offline -j 1 || rc1=$?
      run_check "forma-platform linux-wayland,fbdev tests" cargo test -p forma-platform --features linux-wayland,fbdev --offline -j 1 || rc2=$?
      run_check "forma-render gpu check" cargo check -p forma-render --features gpu --offline -j 1 || rc3=$?
      run_check "forma-workbench linux-wayland check" cargo check -p forma-workbench --features linux-wayland --offline -j 1 || rc4=$?
      run_check "forma-hmi-twin linux-wayland check" cargo check --manifest-path apps/forma-hmi-twin/Cargo.toml --features linux-wayland --offline -j 1 || rc5=$?
      run_check "forma-inspect linux-wayland check" cargo check --manifest-path apps/forma-inspect/Cargo.toml --features linux-wayland --offline -j 1 || rc6=$?
      run_check "forma-design no-default-features lib tests" cargo test -p forma-design --no-default-features --lib --offline -j 1 || rc7=$?
      run_check "forma-text no-default-features lib tests" cargo test -p forma-text --no-default-features --lib --offline -j 1 || rc8=$?
      echo "SUMMARY: rc1=$rc1 rc2=$rc2 rc3=$rc3 rc4=$rc4 rc5=$rc5 rc6=$rc6 rc7=$rc7 rc8=$rc8"
      if [ "$rc1" -ne 0 ] || [ "$rc2" -ne 0 ] || [ "$rc3" -ne 0 ] || [ "$rc4" -ne 0 ] || \
         [ "$rc5" -ne 0 ] || [ "$rc6" -ne 0 ] || [ "$rc7" -ne 0 ] || [ "$rc8" -ne 0 ]; then
        exit 1
      fi
    '
}

job_android_ndk() {
  local ndk=""
  if [[ -n "${ANDROID_NDK_HOME:-}" && -d "$ANDROID_NDK_HOME" ]]; then
    ndk="$ANDROID_NDK_HOME"
  elif [[ -n "${ANDROID_NDK_ROOT:-}" && -d "$ANDROID_NDK_ROOT" ]]; then
    ndk="$ANDROID_NDK_ROOT"
  else
    local numeric_candidates=""
    local other_candidates=""
    local d
    local base
    for d in "$HOME/android-env/sdk/ndk/"* "$HOME/Library/Android/sdk/ndk/"*; do
      if [[ -d "$d" ]]; then
        base="$(basename "$d")"
        if [[ "$base" =~ ^[0-9]+(\.[0-9]+)*$ ]]; then
          if [[ -z "$numeric_candidates" ]]; then
            numeric_candidates="${base}"$'\t'"${d}"
          else
            numeric_candidates="${numeric_candidates}"$'\n'"${base}"$'\t'"${d}"
          fi
        else
          if [[ -z "$other_candidates" ]]; then
            other_candidates="${base}"$'\t'"${d}"
          else
            other_candidates="${other_candidates}"$'\n'"${base}"$'\t'"${d}"
          fi
        fi
      fi
    done
    if [[ -n "$numeric_candidates" ]]; then
      ndk=$(printf '%s\n' "$numeric_candidates" | sort_versions | tail -n 1 | cut -f2-)
    elif [[ -n "$other_candidates" ]]; then
      ndk=$(printf '%s\n' "$other_candidates" | sort_versions | tail -n 1 | cut -f2-)
    fi
  fi

  if [[ -z "$ndk" || ! -d "$ndk" ]]; then
    echo "[local-ci] ERROR: Android NDK not found (checked ANDROID_NDK_HOME, ANDROID_NDK_ROOT, \$HOME/android-env/sdk/ndk/*, \$HOME/Library/Android/sdk/ndk/*)" >&2
    return 1
  fi

  echo "-- android-ndk: using $ndk"
  ANDROID_NDK_HOME="$ndk" bash scripts/check-android.sh
}

job_cross_check() {
  CROSS_CHECK_OFFLINE=1 \
  CROSS_CHECK_JOBS=1 \
  CROSS_CHECK_SKIP_PODMAN="$SKIP_PODMAN" \
    bash scripts/cross-check.sh
}

job_standalone() {
  local rf="${RUSTFLAGS:+$RUSTFLAGS }-D warnings"

  echo "=== apps/forma-inspect/Cargo.toml ==="
  RUSTFLAGS="$rf" cargo test --offline --manifest-path apps/forma-inspect/Cargo.toml

  echo "=== apps/forma-hmi-twin/Cargo.toml (default console) ==="
  RUSTFLAGS="$rf" cargo test --offline --manifest-path apps/forma-hmi-twin/Cargo.toml

  echo "=== apps/forma-hmi-twin/Cargo.toml (device) ==="
  RUSTFLAGS="$rf" cargo test --offline --manifest-path apps/forma-hmi-twin/Cargo.toml --no-default-features --features device

  echo "=== bindings/forma-ohos-napi/Cargo.toml ==="
  RUSTFLAGS="$rf" cargo test --offline --manifest-path bindings/forma-ohos-napi/Cargo.toml
  cleanup_stray_locks

  echo "=== bindings/forma-uniffi/Cargo.toml ==="
  RUSTFLAGS="$rf" cargo test --offline --manifest-path bindings/forma-uniffi/Cargo.toml

  echo "=== examples/forma-embedded-mcu/Cargo.toml ==="
  RUSTFLAGS="$rf" cargo test --offline --manifest-path examples/forma-embedded-mcu/Cargo.toml
  cleanup_stray_locks

  echo "=== examples/forma-embedded-rpi/Cargo.toml ==="
  RUSTFLAGS="$rf" cargo test --offline --manifest-path examples/forma-embedded-rpi/Cargo.toml
  cleanup_stray_locks
}

job_embedded() {
  local rf="${RUSTFLAGS:+$RUSTFLAGS }-D warnings"
  local target_dir="${CARGO_TARGET_DIR:-target}"
  local target
  local rlib
  local rlib_found
  local bytes

  for target in thumbv8m.main-none-eabihf thumbv7em-none-eabihf riscv32imac-unknown-none-elf; do
    echo "=== target: ${target} ==="
    RUSTFLAGS="$rf" cargo build --offline --target "$target" --release \
      -p forma-kernel -p forma-layout -p forma-design --no-default-features
    RUSTFLAGS="$rf" cargo build --offline --target "$target" --release \
      --manifest-path packages/forma-render-embedded/Cargo.toml --no-default-features

    rlib_found=0
    for rlib in "${target_dir}/${target}/release"/libforma_*.rlib; do
      if [[ -f "$rlib" ]]; then
        bytes=$(wc -c < "$rlib" | tr -d '[:space:]')
        echo "  artifact: ${rlib} (${bytes} bytes)"
        rlib_found=1
      fi
    done
    if [[ "$rlib_found" -eq 0 ]]; then
      echo "  WARN: no libforma_*.rlib found in ${target_dir}/${target}/release" >&2
    fi

    if command -v rust-size >/dev/null 2>&1; then
      find "${target_dir}/${target}/release" -maxdepth 1 -name 'libforma_*.rlib' -exec rust-size {} +
    elif command -v size >/dev/null 2>&1; then
      if size --version 2>/dev/null | grep -qi gnu; then
        # Host-only GNU binutils fails (exit 3) on foreign-arch ELF .rlib archives.
        if ! find "${target_dir}/${target}/release" -maxdepth 1 -name 'libforma_*.rlib' -exec size -t {} +; then
          echo "[embedded] GNU size could not inspect ${target} archives; reporting artifact byte lengths"
          ls -lh "${target_dir}/${target}/release"/libforma_*.rlib
        fi
      else
        echo "[embedded] non-GNU size detected; reporting artifact byte lengths"
        ls -lh "${target_dir}/${target}/release"/libforma_*.rlib
      fi
    else
      echo "[embedded] size tool not available; reporting artifact byte lengths"
      ls -lh "${target_dir}/${target}/release"/libforma_*.rlib
    fi
  done
}

job_release() {
  bash "$REPO_ROOT/scripts/check-release.sh"
}

run_stage() {
  local job="$1"
  local fn="$2"
  local start end elapsed rc status

  if ! job_selected "$job"; then
    return 0
  fi

  if [[ "$job" == "act" && "$SKIP_PODMAN" -eq 1 ]]; then
    echo "[local-ci] === $job: SKIP (--skip-podman) ==="
    record_summary "$job" "SKIP" "0"
    return 0
  fi
  if [[ "$job" == "act" && "$ACT_EXPLICIT" -eq 0 ]] && ! command -v act >/dev/null 2>&1; then
    echo "[local-ci] === $job: SKIP (act not installed; install via 'brew install act') ==="
    record_summary "$job" "SKIP" "0"
    return 0
  fi
  if [[ "$job" == "gates-linux" && "$SKIP_PODMAN" -eq 1 ]]; then
    echo "[local-ci] === $job: SKIP (--skip-podman) ==="
    record_summary "$job" "SKIP" "0"
    return 0
  fi
  if [[ "$job" == "android-ndk" && "$SKIP_ANDROID" -eq 1 ]]; then
    echo "[local-ci] === $job: SKIP (--skip-android) ==="
    record_summary "$job" "SKIP" "0"
    return 0
  fi

  echo "[local-ci] === $job: START ==="
  start=$(date +%s)
  set +e
  (
    set -euo pipefail
    "$fn"
  )
  rc=$?
  set -e
  end=$(date +%s)
  elapsed=$((end - start))

  if [[ "$rc" -eq 0 ]]; then
    status="PASS"
    echo "[local-ci] === $job: PASS (${elapsed}s) ==="
  else
    status="FAIL"
    echo "[local-ci] === $job: FAIL (exit ${rc}, ${elapsed}s) ===" >&2
  fi
  record_summary "$job" "$status" "$elapsed"
  return "$rc"
}

main() {
  parse_args "$@"

  local overall_rc=0
  local rc=0
  local job
  local fn

  local dispatch_jobs=("${ALL_JOBS[@]}" release)
  for job in "${dispatch_jobs[@]}"; do
    case "$job" in
      lint) fn=job_lint ;;
      act) fn=job_act ;;
      gates-macos) fn=job_gates_macos ;;
      gates-linux) fn=job_gates_linux ;;
      android-ndk) fn=job_android_ndk ;;
      cross-check) fn=job_cross_check ;;
      standalone) fn=job_standalone ;;
      embedded) fn=job_embedded ;;
      release) fn=job_release ;;
    esac
    set +e
    run_stage "$job" "$fn"
    rc=$?
    set -e
    if [[ "$rc" -ne 0 ]]; then
      overall_rc=1
      break
    fi
  done

  print_summary
  if [[ "$overall_rc" -eq 0 ]]; then
    echo ""
    echo "[local-ci] PASS"
  else
    echo ""
    echo "[local-ci] FAIL" >&2
    exit 1
  fi
}

main "$@"
