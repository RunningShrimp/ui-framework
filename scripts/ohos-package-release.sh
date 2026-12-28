#!/usr/bin/env bash
# AGC release signing & packaging script for HarmonyOS NEXT (.hap / .app).
# SPEC-V3-03-R4: zero checked-in keys/certificates/passwords; strictly env-driven.
set -euo pipefail

DRY_RUN=0
OUTPUT_DIR="${OHOS_OUTPUT_DIR:-build/ohos-release}"
HAP_MODULE="${OHOS_HAP_MODULE:-entry}"

usage() {
  cat <<'EOF'
Usage: scripts/ohos-package-release.sh [--dry-run] [--out <dir>] [--module <name>]

Required environment variables (inject via CI secrets or local shell; never commit):
  OHOS_SIGN_STORE_FILE      Path to release .p12 keystore file
  OHOS_SIGN_STORE_PASSWORD  Keystore password
  OHOS_SIGN_KEY_ALIAS       Signing key alias inside the keystore
  OHOS_SIGN_PROFILE         Path to AGC release .p7b provisioning profile
  OHOS_SIGN_CERT_PATH       Path to AGC release .cer certificate chain
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    --out)
      if [[ $# -lt 2 ]]; then
        echo "ERROR: --out requires a directory argument" >&2
        exit 2
      fi
      OUTPUT_DIR="$2"
      shift 2
      ;;
    --module)
      if [[ $# -lt 2 ]]; then
        echo "ERROR: --module requires a module name argument" >&2
        exit 2
      fi
      HAP_MODULE="$2"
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

REQUIRED_VARS=(
  OHOS_SIGN_STORE_FILE
  OHOS_SIGN_STORE_PASSWORD
  OHOS_SIGN_KEY_ALIAS
  OHOS_SIGN_PROFILE
  OHOS_SIGN_CERT_PATH
)

MISSING_VARS=()
for var in "${REQUIRED_VARS[@]}"; do
  if [[ -z "${!var:-}" ]]; then
    MISSING_VARS+=("$var")
  fi
done

if [[ ${#MISSING_VARS[@]} -gt 0 ]]; then
  echo "ERROR: missing required HarmonyOS AGC signing environment variables:" >&2
  for var in "${MISSING_VARS[@]}"; do
    echo "  - $var" >&2
  done
  echo "Refusing to fall back to any debug or checked-in signing key." >&2
  exit 1
fi

REPO_ROOT="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
if git -C "$REPO_ROOT" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  if git -C "$REPO_ROOT" grep -nE '(BEGIN.*PRIVATE KEY|\.p12|\.cer)' -- ':!scripts/ohos-package-release.sh' ':!docs/' >/dev/null 2>&1; then
    echo "ERROR: detected potential signing material or private key pattern in repository." >&2
    exit 1
  fi
fi

for path_var in OHOS_SIGN_STORE_FILE OHOS_SIGN_PROFILE OHOS_SIGN_CERT_PATH; do
  file_path="${!path_var}"
  if [[ ! -f "$file_path" || ! -s "$file_path" ]]; then
    echo "ERROR: $path_var does not point to a non-empty file: $file_path" >&2
    exit 1
  fi
  abs_path="$(cd "$(dirname "$file_path")" && pwd)/$(basename "$file_path")"
  case "$abs_path" in
    "$REPO_ROOT"/*)
      echo "ERROR: $path_var must reside outside the Git repository root ($REPO_ROOT)." >&2
      exit 1
      ;;
  esac
done

mkdir -p "$OUTPUT_DIR"

if [[ "$DRY_RUN" -eq 1 ]]; then
  echo "DRY-RUN: AGC signing env validated; would build module '$HAP_MODULE' into '$OUTPUT_DIR' (secrets redacted)."
  exit 0
fi

if ! command -v hvigorw >/dev/null 2>&1; then
  echo "ERROR: hvigorw (HarmonyOS DevEco Command Line Tools) not found in PATH." >&2
  exit 1
fi

if ! command -v hap-sign-tool >/dev/null 2>&1; then
  echo "ERROR: hap-sign-tool not found in PATH." >&2
  exit 1
fi

UNSIGNED_HAP="$OUTPUT_DIR/${HAP_MODULE}-unsigned.hap"
SIGNED_HAP="$OUTPUT_DIR/${HAP_MODULE}-signed.hap"

hvigorw --mode module -p "module=${HAP_MODULE}@default" -p product=default assembleHap --no-daemon

if [[ ! -f "$UNSIGNED_HAP" ]]; then
  echo "ERROR: expected unsigned HAP at '$UNSIGNED_HAP' was not produced by hvigorw." >&2
  exit 1
fi

# NOTE (residual CLI argv risk): `hap-sign-tool sign-app` expects `-keystorePwd` and `-keyPwd`
# on argv without a documented stdin/env-var password flag in current DevEco CLI releases.
# Never run with `set -x` or echo the expanded command line; restrict CI logs and prefer
# ephemeral runner credentials until an upstream env/stdin option is available.
hap-sign-tool sign-app \
  -keyAlias "$OHOS_SIGN_KEY_ALIAS" \
  -signAlg "SHA256withECDSA" \
  -mode "localSign" \
  -appCertFile "$OHOS_SIGN_CERT_PATH" \
  -profileFile "$OHOS_SIGN_PROFILE" \
  -inFile "$UNSIGNED_HAP" \
  -keystoreFile "$OHOS_SIGN_STORE_FILE" \
  -outFile "$SIGNED_HAP" \
  -keystorePwd "${OHOS_SIGN_STORE_PASSWORD}" \
  -keyPwd "${OHOS_SIGN_KEY_PASSWORD:-$OHOS_SIGN_STORE_PASSWORD}"

echo "Signed HarmonyOS package written to $SIGNED_HAP"
