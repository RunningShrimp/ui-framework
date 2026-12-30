#!/usr/bin/env bash
# FormaUI release-readiness verification gate (Wave 35B1).
# Compatible with Bash 3.2 (macOS default `/bin/bash`) and Bash 5+.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

readonly STRAY_LOCKS=(
  "bindings/forma-ohos-napi/Cargo.lock"
  "examples/forma-embedded-mcu/Cargo.lock"
  "examples/forma-embedded-rpi/Cargo.lock"
)

readonly CORE_CRATES=(
  forma-kernel
  forma-layout
  forma-text
  forma-render
  forma-design
  forma-runtime
  forma-platform
  forma-rust-dsl
  forma-runtime-ts
  forma-ax
  forma-cli
)

readonly MAX_AGENTS_CHARS=3000
readonly MAX_KERNEL_LOC=15000
readonly MAX_CRATE_BYTES=10485760
readonly MAX_INSPECT_STRIPPED_BYTES=8388608

TMP_DIR=""
METADATA_JSON=""
TARGET_DIR=""

usage() {
  cat <<'EOF'
Usage: scripts/check-release.sh [OPTIONS]

Run FormaUI's 6 release-readiness verification checks:
  1. OSS Governance & Agent Discovery (required files, skills index, action.yml,
     AGENTS.md <= 3000 chars, forma-kernel <= 15000 LOC)
  2. Dependency License & Isolation Audit (SPDX expression audit, zero missing
     licenses, zero MPL-2.0 or uniffi in root Cargo.lock / metadata graph)
  3. Topological crates.io Tarball Packaging (all 11 L0->L4 crates < 10 MiB,
     plus compile-verified cargo package for forma-kernel)
  4. Flagship Release Budget & HIL (stripped forma-inspect < 8 MiB, HMI-twin HIL)
  5. DX CLI User-Journey Smoke (matrix-dlp, arch-lint, codegen-ir --check,
     forma new + forma add in isolated temp directory)
  6. v1.0 Contract Freeze (forma-parity v1_contract_freeze integration tests)

Options:
  -h, --help         Show this help message and exit.
EOF
}

parse_args() {
  while [[ $# -gt 0 ]]; do
    case "$1" in
      -h|--help)
        usage
        exit 0
        ;;
      *)
        echo "[check-release] ERROR: unknown option '$1' (run --help for usage)" >&2
        exit 1
        ;;
    esac
  done
}

cleanup_stray_locks() {
  local lock
  for lock in "${STRAY_LOCKS[@]}"; do
    if [[ -f "$REPO_ROOT/$lock" ]] && ! git -C "$REPO_ROOT" ls-files --error-unmatch -- "$lock" >/dev/null 2>&1; then
      rm -f "$REPO_ROOT/$lock"
    fi
  done
}

cleanup() {
  if [[ -n "$TMP_DIR" && -d "$TMP_DIR" ]]; then
    rm -rf "$TMP_DIR"
  fi
  cleanup_stray_locks
}

on_int() {
  trap - EXIT
  cleanup
  exit 130
}

on_term() {
  trap - EXIT
  cleanup
  exit 143
}

trap cleanup EXIT
trap on_int INT
trap on_term TERM

run_check_1_governance() {
  echo "[check-release] === 1/6 OSS Governance & Agent Discovery ==="
  local required_files=(
    "LICENSE-MIT"
    "LICENSE-APACHE"
    "CONTRIBUTING.md"
    "SECURITY.md"
    "llms.txt"
    "docs/acceptance/BENCHMARK-VS-PLAYWRIGHT-ELECTRON.md"
    ".well-known/skills/index.json"
    ".github/actions/forma-test/action.yml"
  )
  local file
  for file in "${required_files[@]}"; do
    if [[ ! -s "$file" ]]; then
      echo "[check-release] FAIL: missing or empty required file: $file" >&2
      return 1
    fi
  done

  python3 - ".well-known/skills/index.json" <<'PY'
import json
import os
import sys

index_path = sys.argv[1]
with open(index_path, "r", encoding="utf-8") as fh:
    data = json.load(fh)

skills = data.get("skills")
if not isinstance(skills, list) or not skills:
    raise SystemExit(f"[check-release] FAIL: {index_path} must contain a non-empty 'skills' array")

missing = []
for entry in skills:
    if not isinstance(entry, dict):
        raise SystemExit(f"[check-release] FAIL: invalid skill entry in {index_path}: {entry!r}")
    rel = entry.get("path")
    if not isinstance(rel, str) or not rel or rel.startswith("/") or ".." in rel.split("/"):
        raise SystemExit(f"[check-release] FAIL: unsafe or missing skill path: {rel!r}")
    if not os.path.isfile(rel) or os.path.getsize(rel) == 0:
        missing.append(rel)

if missing:
    raise SystemExit(f"[check-release] FAIL: missing or empty skill files: {missing}")

print(f"  [ok] skills index valid: {len(skills)} referenced SKILL.md files exist")
PY

  ruby -ryaml -e '
    doc = YAML.load_file(ARGV[0])
    abort("[check-release] FAIL: action.yml must define a YAML mapping with name and runs") unless doc.is_a?(Hash) && doc["name"] && doc["runs"]
    puts "  [ok] action.yml YAML valid (name=#{doc["name"]})"
  ' ".github/actions/forma-test/action.yml"

  local agents_chars
  agents_chars=$(wc -m < AGENTS.md | tr -d '[:space:]')
  echo "  [ok] AGENTS.md chars: $agents_chars / $MAX_AGENTS_CHARS"
  if [[ "$agents_chars" -gt "$MAX_AGENTS_CHARS" ]]; then
    echo "[check-release] FAIL: AGENTS.md exceeds $MAX_AGENTS_CHARS chars ($agents_chars)" >&2
    return 1
  fi

  local kernel_loc
  kernel_loc=$(find crates/forma-kernel -name '*.rs' -print0 | xargs -0 wc -l | tail -1 | awk '{print $1}')
  echo "  [ok] forma-kernel LOC: $kernel_loc / $MAX_KERNEL_LOC"
  if [[ "$kernel_loc" -gt "$MAX_KERNEL_LOC" ]]; then
    echo "[check-release] FAIL: forma-kernel exceeds $MAX_KERNEL_LOC LOC ($kernel_loc)" >&2
    return 1
  fi

  echo "[check-release] PASS 1/6 (${#required_files[@]} files, AGENTS.md=${agents_chars} chars, forma-kernel=${kernel_loc} LOC)"
}

run_check_2_licenses() {
  echo "[check-release] === 2/6 Dependency License & Isolation Audit ==="
  cargo metadata --format-version 1 --locked --offline > "$METADATA_JSON"

  local uniffi_count grep_rc=0
  uniffi_count=$(grep -c 'name = "uniffi' Cargo.lock) || grep_rc=$?
  if [[ "$grep_rc" -gt 1 ]]; then
    echo "[check-release] FAIL: grep Cargo.lock failed (exit $grep_rc)" >&2
    return 1
  fi
  if [[ -z "$uniffi_count" ]]; then
    uniffi_count=0
  fi
  if ! test "$uniffi_count" -eq 0; then
    echo "[check-release] FAIL: found $uniffi_count uniffi entries in root Cargo.lock" >&2
    return 1
  fi

  python3 - "$METADATA_JSON" <<'PY'
import json
import re
import sys

# Minimal permissive allowlist covering only licenses present in the root workspace graph.
# Copyleft licenses (GPL/AGPL/LGPL/MPL) are intentionally excluded; any `MPL` substring in
# root metadata is unconditionally rejected regardless of `OR`, while non-MPL dual-licensed
# crates such as self_cell (`Apache-2.0 OR GPL-2.0-only`) pass via their permissive OR branch.
# MPL-2.0 (uniffi) is physically isolated in bindings/forma-uniffi.
ALLOWED_LICENSES = {
    "0BSD",
    "Apache-2.0",
    "Apache-2.0 WITH LLVM-exception",
    "BSL-1.0",
    "BSD-3-Clause",
    "ISC",
    "MIT",
    "Unicode-3.0",
    "Unlicense",
    "Zlib",
}

TOKEN_RE = re.compile(r"\s*(\(|\)|/|[^\s()/]+)")


def tokenize(expr: str) -> list[str]:
    tokens = []
    pos = 0
    while pos < len(expr):
        if expr[pos].isspace():
            pos += 1
            continue
        match = TOKEN_RE.match(expr, pos)
        if not match:
            raise ValueError(f"unexpected character at offset {pos} in {expr!r}")
        tokens.append(match.group(1))
        pos = match.end()
    return tokens


def eval_spdx(expr: str) -> bool:
    tokens = tokenize(expr)
    if not tokens:
        raise ValueError("empty SPDX expression")
    idx = 0

    def peek():
        return tokens[idx] if idx < len(tokens) else None

    def consume():
        nonlocal idx
        tok = tokens[idx]
        idx += 1
        return tok

    def parse_or() -> bool:
        val = parse_and()
        while peek() in ("OR", "/"):
            consume()
            rhs = parse_and()
            val = val or rhs
        return val

    def parse_and() -> bool:
        val = parse_atom()
        while peek() == "AND":
            consume()
            rhs = parse_atom()
            val = val and rhs
        return val

    def parse_atom() -> bool:
        tok = peek()
        if tok is None:
            raise ValueError(f"unexpected end of SPDX expression {expr!r}")
        if tok == "(":
            consume()
            val = parse_or()
            if peek() != ")":
                raise ValueError(f"missing closing ')' in SPDX expression {expr!r}")
            consume()
            return val
        if tok in (")", "AND", "OR", "/", "WITH"):
            raise ValueError(f"unexpected token {tok!r} in SPDX expression {expr!r}")
        ident = consume()
        if peek() == "WITH":
            consume()
            exc = peek()
            if exc is None or exc in ("(", ")", "AND", "OR", "/", "WITH"):
                raise ValueError(f"missing exception after WITH in SPDX expression {expr!r}")
            consume()
            ident = f"{ident} WITH {exc}"
        return ident in ALLOWED_LICENSES

    result = parse_or()
    if idx != len(tokens):
        raise ValueError(f"trailing token {tokens[idx]!r} in SPDX expression {expr!r}")
    return result


with open(sys.argv[1], "r", encoding="utf-8") as fh:
    meta = json.load(fh)

packages = meta["packages"]
missing = []
rejected = []
uniffi_pkgs = []
mpl_pkgs = []
dual_copyleft_notes = []

for pkg in packages:
    name = pkg["name"]
    version = pkg["version"]
    if "uniffi" in name.lower():
        uniffi_pkgs.append(f"{name} {version}")
    lic = pkg.get("license")
    if not isinstance(lic, str) or not lic.strip():
        missing.append(f"{name} {version} (license_file={pkg.get('license_file')!r})")
        continue
    if "MPL" in lic:
        mpl_pkgs.append(f"{name} {version}: {lic}")
    try:
        ok = eval_spdx(lic)
    except ValueError as err:
        rejected.append(f"{name} {version}: invalid SPDX ({err})")
        continue
    if not ok:
        rejected.append(f"{name} {version}: {lic}")
    elif any(term in lic for term in ("GPL", "LGPL", "AGPL", "MPL")):
        dual_copyleft_notes.append(f"{name} {version}: {lic}")

for note in dual_copyleft_notes:
    print(f"  [note] dual-licensed permissive branch satisfied: {note}")

if missing or rejected or uniffi_pkgs or mpl_pkgs:
    if missing:
        print(f"[check-release] FAIL: missing license field: {missing}", file=sys.stderr)
    if rejected:
        print(f"[check-release] FAIL: disallowed SPDX licenses: {rejected}", file=sys.stderr)
    if uniffi_pkgs:
        print(f"[check-release] FAIL: uniffi packages in root metadata: {uniffi_pkgs}", file=sys.stderr)
    if mpl_pkgs:
        print(f"[check-release] FAIL: MPL packages in root metadata: {mpl_pkgs}", file=sys.stderr)
    raise SystemExit(1)

print(
    f"  [ok] audited {len(packages)} packages "
    f"(missing=0, rejected=0, uniffi=0, mpl=0, dual_notes={len(dual_copyleft_notes)})"
)
PY

  echo "[check-release] PASS 2/6 (root Cargo.lock uniffi=${uniffi_count})"
}

lookup_crate_version() {
  local crate="$1"
  python3 - "$METADATA_JSON" "$crate" <<'PY'
import json
import sys

meta_path, target = sys.argv[1], sys.argv[2]
with open(meta_path, "r", encoding="utf-8") as fh:
    meta = json.load(fh)

ws_ids = set(meta["workspace_members"])
for pkg in meta["packages"]:
    if pkg["id"] in ws_ids and pkg["name"] == target:
        print(pkg["version"])
        raise SystemExit(0)

raise SystemExit(f"[check-release] FAIL: workspace crate not found in metadata: {target}")
PY
}

run_check_3_packaging() {
  echo "[check-release] === 3/6 Topological crates.io Tarball Packaging ==="
  local crate
  local ver
  local crate_file
  local bytes
  local total_bytes=0

  for crate in "${CORE_CRATES[@]}"; do
    ver=$(lookup_crate_version "$crate")
    # --exclude-lockfile avoids offline resolution of unpublished sibling crates against the registry index.
    cargo package --offline --no-verify --allow-dirty --exclude-lockfile -p "$crate"
    crate_file="${TARGET_DIR}/package/${crate}-${ver}.crate"
    if [[ ! -s "$crate_file" ]]; then
      echo "[check-release] FAIL: expected packaged tarball missing or empty: $crate_file" >&2
      return 1
    fi
    bytes=$(wc -c < "$crate_file" | tr -d '[:space:]')
    echo "  [ok] ${crate}-${ver}.crate (${bytes} bytes)"
    if [[ "$bytes" -ge "$MAX_CRATE_BYTES" ]]; then
      echo "[check-release] FAIL: ${crate}-${ver}.crate exceeds ${MAX_CRATE_BYTES} bytes (${bytes})" >&2
      return 1
    fi
    total_bytes=$((total_bytes + bytes))
  done

  echo "  -- compile-verified package: forma-kernel"
  cargo package --offline --allow-dirty -p forma-kernel
  echo "[check-release] PASS 3/6 (${#CORE_CRATES[@]} crates, total=${total_bytes} bytes, each < ${MAX_CRATE_BYTES})"
}

run_check_4_inspect_and_hil() {
  echo "[check-release] === 4/6 Flagship Release Budget & HIL ==="
  cargo build --offline --locked --release --manifest-path apps/forma-inspect/Cargo.toml

  local inspect_target_dir="${CARGO_TARGET_DIR:-$REPO_ROOT/apps/forma-inspect/target}"
  local inspect_bin="${inspect_target_dir}/release/forma-inspect"
  if [[ ! -f "$inspect_bin" ]]; then
    echo "[check-release] FAIL: built binary not found: $inspect_bin" >&2
    return 1
  fi

  local inspect_copy="$TMP_DIR/forma-inspect"
  cp "$inspect_bin" "$inspect_copy"
  # apps/forma-inspect/Cargo.toml already sets strip = "symbols" in [profile.release].
  local pre_strip_bytes
  pre_strip_bytes=$(wc -c < "$inspect_copy" | tr -d '[:space:]')
  strip "$inspect_copy"
  local stripped_bytes
  stripped_bytes=$(wc -c < "$inspect_copy" | tr -d '[:space:]')
  echo "  [ok] forma-inspect pre_strip_bytes=${pre_strip_bytes} bytes, stripped=${stripped_bytes} bytes (budget < ${MAX_INSPECT_STRIPPED_BYTES})"
  if [[ "$stripped_bytes" -ge "$MAX_INSPECT_STRIPPED_BYTES" ]]; then
    echo "[check-release] FAIL: stripped forma-inspect exceeds ${MAX_INSPECT_STRIPPED_BYTES} bytes (${stripped_bytes})" >&2
    return 1
  fi

  echo "  -- HIL unittest: apps/forma-hmi-twin/hil"
  python3 -m unittest discover -s apps/forma-hmi-twin/hil -v
  echo "[check-release] PASS 4/6 (forma-inspect stripped=${stripped_bytes} bytes)"
}

run_check_5_dx_smoke() {
  echo "[check-release] === 5/6 DX CLI User-Journey Smoke ==="
  cargo build --offline --locked -p forma-cli

  local cli_bin="${TARGET_DIR}/debug/forma"
  if [[ ! -x "$cli_bin" ]]; then
    echo "[check-release] FAIL: built forma CLI not found or not executable: $cli_bin" >&2
    return 1
  fi

  echo "  -- forma test --matrix-dlp"
  "$cli_bin" test --matrix-dlp
  echo "  -- forma arch-lint"
  "$cli_bin" arch-lint
  echo "  -- forma codegen-ir --check"
  "$cli_bin" codegen-ir --check

  local smoke_root="$TMP_DIR/dx-smoke"
  local app_dir="$smoke_root/release-smoke"
  mkdir -p "$smoke_root"
  echo "  -- forma new release-smoke --dir $app_dir"
  "$cli_bin" new release-smoke --dir "$app_dir"
  echo "  -- forma add settings-shell --registry $REPO_ROOT/recipes --target $app_dir --no-verify"
  "$cli_bin" add settings-shell --registry "$REPO_ROOT/recipes" --target "$app_dir" --no-verify

  local expected
  for expected in \
    "$app_dir/Cargo.toml" \
    "$app_dir/src/main.rs" \
    "$app_dir/tokens.dtcg.json" \
    "$app_dir/AGENTS.md" \
    "$app_dir/src/features/settings/mod.rs" \
    "$app_dir/.forma/llms-cache/recipes/settings-shell/SKILL.md"; do
    if [[ ! -s "$expected" ]]; then
      echo "[check-release] FAIL: missing expected DX smoke artifact: $expected" >&2
      return 1
    fi
  done

  echo "[check-release] PASS 5/6 (matrix-dlp, arch-lint, codegen-ir --check, new + add)"
}

run_check_6_v1_contract_freeze() {
  echo "[check-release] === 6/6 v1.0 Contract Freeze ==="
  cargo test --offline --locked -p forma-parity --test v1_contract_freeze
  echo "[check-release] PASS 6/6 (forma-parity::v1_contract_freeze)"
}

main() {
  parse_args "$@"

  TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/forma-check-release.XXXXXX")"
  METADATA_JSON="$TMP_DIR/cargo-metadata.json"
  TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"

  local start end elapsed
  start=$(date +%s)

  run_check_1_governance
  run_check_2_licenses
  run_check_3_packaging
  run_check_4_inspect_and_hil
  run_check_5_dx_smoke
  run_check_6_v1_contract_freeze

  end=$(date +%s)
  elapsed=$((end - start))
  echo "[check-release] PASS: all 6 release checks succeeded (${elapsed}s)"
}

main "$@"
