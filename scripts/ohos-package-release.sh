#!/usr/bin/env bash
# AGC release signing & packaging script for HarmonyOS NEXT (.hap / .app).
# SPEC-V3-03-R4: zero checked-in keys/certificates/passwords; strictly env-driven.
set -euo pipefail

SET_OUT=0
SET_MODULE=0
SET_COMPAT_API=0
SET_BUNDLE=0
SET_UDID=0
SET_MODE=0
DRY_RUN=0
OUTPUT_DIR="${OHOS_OUTPUT_DIR:-build/ohos-release}"
HAP_MODULE="${OHOS_HAP_MODULE:-entry}"
UNSIGNED_HAP_ARG=""
COMPAT_API="12"
GEN_DEV_CERTS_DIR=""
BUNDLE_NAME="com.forma.demo"
DEVICE_UDID=""
DEV_CERT_MODE="self-signed"
DEVECO_ROOT="${DEVECO_STUDIO_HOME:-/Applications/DevEco-Studio.app/Contents}"
TMP_VERIFY=""

cleanup() {
  if [[ -n "${TMP_VERIFY:-}" && -d "$TMP_VERIFY" ]]; then
    rm -rf "$TMP_VERIFY"
  fi
}
trap cleanup EXIT
trap 'cleanup; exit 130' INT
trap 'cleanup; exit 143' TERM

usage() {
  cat <<'EOF'
Usage:
  scripts/ohos-package-release.sh [--dry-run] [--out <dir>] [--module <name>] [--unsigned-hap <path>] [--compat-api <api>]
  scripts/ohos-package-release.sh --gen-dev-certs <external-dir> [--bundle <name>] [--udid <udid>] [--mode self-signed|openharmony-sdk]

Modes:
  Signing mode (default):
    Requires all AGC signing environment variables below.
    --dry-run                Validate env/paths without building or signing
    --out <dir>              Output directory for signed HAP (default: build/ohos-release)
    --module <name>          HAP module name (default: entry)
    --unsigned-hap <path>    Skip hvigorw and sign an existing unsigned .hap directly
    --compat-api <api>       Minimum compatible API version for sign-app (default: 12)

  Opt-in dev/test cert generation mode:
    --gen-dev-certs <dir>    Generate ephemeral dev certs outside the Git repo, verify profile,
                             write <dir>/dev-sign.env (chmod 600), and exit 0
    --bundle <name>          Bundle name for the debug profile (default: com.forma.demo)
    --udid <udid>            Optional device UDID for debug-info.device-ids
                             (if omitted, retains sample UDIDs from the SDK template)
    --mode <mode>            self-signed (default) or openharmony-sdk

Required environment variables for signing mode (inject via CI secrets or local shell; never commit):
  OHOS_SIGN_STORE_FILE      Path to release .p12 keystore file
  OHOS_SIGN_STORE_PASSWORD  Keystore password
  OHOS_SIGN_KEY_ALIAS       Signing key alias inside the keystore
  OHOS_SIGN_PROFILE         Path to AGC release .p7b provisioning profile
  OHOS_SIGN_CERT_PATH       Path to AGC release .cer certificate chain

Optional environment variables:
  OHOS_SIGN_KEY_PASSWORD    Key password (defaults to OHOS_SIGN_STORE_PASSWORD)
  DEVECO_STUDIO_HOME        DevEco Studio Contents dir (default: /Applications/DevEco-Studio.app/Contents)
  JAVA_HOME                 Override bundled DevEco JBR for hap-sign-tool.jar / keytool
  OHOS_SDK_STORE_PASSWORD   Override public OpenHarmony SDK test keystore password in openharmony-sdk
                            mode (default: 123456; test only, never for commercial/production signing)
EOF
}

shell_quote() {
  local sq="'\\''"
  printf "'%s'" "${1//\'/$sq}"
}

canonical_path() {
  local target="$1"
  if command -v python3 >/dev/null 2>&1; then
    python3 -c 'import os, sys; print(os.path.realpath(sys.argv[1]))' "$target"
    return 0
  fi
  local resolved
  if command -v readlink >/dev/null 2>&1 && resolved="$(readlink -f "$target" 2>/dev/null)" && [[ -n "$resolved" ]]; then
    printf '%s\n' "$resolved"
    return 0
  fi
  if [[ -L "$target" ]]; then
    echo "ERROR: cannot canonicalize symlink '$target' without python3 or readlink -f." >&2
    exit 1
  fi
  local dir="$target"
  local suffix=""
  while [[ ! -d "$dir" ]]; do
    if [[ -L "$dir" ]]; then
      echo "ERROR: cannot canonicalize symlink '$dir' without python3 or readlink -f." >&2
      exit 1
    fi
    local base
    base="$(basename "$dir")"
    local parent
    parent="$(dirname "$dir")"
    if [[ "$parent" == "$dir" ]]; then
      break
    fi
    suffix="/${base}${suffix}"
    dir="$parent"
  done
  local abs_dir
  abs_dir="$(cd "$dir" && pwd -P)"
  if [[ "$abs_dir" == "/" ]]; then
    printf '%s\n' "${suffix:-/}"
  else
    printf '%s%s\n' "$abs_dir" "$suffix"
  fi
}

scan_single_repo_secrets() {
  local REPO_ROOT="$1"
  if git -C "$REPO_ROOT" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    if git -C "$REPO_ROOT" grep -nE '(BEGIN.*PRIVATE KEY|\.p12|\.cer)' -- ':!scripts/ohos-package-release.sh' ':!docs/' >/dev/null 2>&1; then
      echo "ERROR: detected potential signing material or private key pattern in repository." >&2
      exit 1
    fi
  fi
}

check_repo_secrets() {
  scan_single_repo_secrets "$SCRIPT_REPO_ROOT"
  if [[ -n "$CALLER_REPO_ROOT_REAL" && "$CALLER_REPO_ROOT_REAL" != "$SCRIPT_REPO_ROOT_REAL" ]]; then
    scan_single_repo_secrets "$CALLER_REPO_ROOT"
  fi
}

reject_if_in_root() {
  local label="$1"
  local abs_target="$2"
  local root="$3"
  local root_real="$4"
  case "$abs_target" in
    "$root"|"$root"/*|"$root_real"|"$root_real"/*)
      echo "ERROR: $label must reside outside the Git repository root ($root)." >&2
      exit 1
      ;;
  esac
}

reject_if_in_repo() {
  local label="$1"
  local target="$2"
  local abs_target
  abs_target="$(canonical_path "$target")"
  reject_if_in_root "$label" "$abs_target" "$SCRIPT_REPO_ROOT" "$SCRIPT_REPO_ROOT_REAL"
  if [[ -n "$CALLER_REPO_ROOT_REAL" && "$CALLER_REPO_ROOT_REAL" != "$SCRIPT_REPO_ROOT_REAL" ]]; then
    reject_if_in_root "$label" "$abs_target" "$CALLER_REPO_ROOT" "$CALLER_REPO_ROOT_REAL"
  fi
}

resolve_java_bin() {
  local candidate="${JAVA_HOME:-$DEVECO_ROOT/jbr/Contents/Home}/bin/java"
  if [[ -x "$candidate" ]]; then
    printf '%s\n' "$candidate"
  elif command -v java >/dev/null 2>&1; then
    command -v java
  else
    return 1
  fi
}

resolve_keytool_bin() {
  local candidate="${JAVA_HOME:-$DEVECO_ROOT/jbr/Contents/Home}/bin/keytool"
  if [[ -x "$candidate" ]]; then
    printf '%s\n' "$candidate"
  elif command -v keytool >/dev/null 2>&1; then
    command -v keytool
  else
    return 1
  fi
}

HAP_SIGN_JAR="$DEVECO_ROOT/sdk/default/openharmony/toolchains/lib/hap-sign-tool.jar"
JAVA_BIN=""

ensure_hap_sign_tool() {
  if command -v hap-sign-tool >/dev/null 2>&1; then
    return 0
  fi
  if [[ ! -f "$HAP_SIGN_JAR" ]]; then
    echo "ERROR: hap-sign-tool not found in PATH and '$HAP_SIGN_JAR' does not exist." >&2
    exit 1
  fi
  if ! JAVA_BIN="$(resolve_java_bin)"; then
    echo "ERROR: java not found in JAVA_HOME, DevEco JBR ($DEVECO_ROOT/jbr/Contents/Home), or PATH." >&2
    exit 1
  fi
}

# NOTE (residual CLI argv risk): `hap-sign-tool` expects `-keystorePwd` / `-keyPwd` on argv
# without a documented stdin/env-var password flag in current DevEco CLI releases.
# Never run with `set -x` or echo the expanded command line.
hap_sign_tool() {
  if command -v hap-sign-tool >/dev/null 2>&1; then
    hap-sign-tool "$@"
  else
    "$JAVA_BIN" -jar "$HAP_SIGN_JAR" "$@"
  fi
}

ensure_hvigorw() {
  if command -v hvigorw >/dev/null 2>&1; then
    return 0
  fi
  local node_bin="$DEVECO_ROOT/tools/node/bin"
  local hvigor_bin="$DEVECO_ROOT/tools/hvigor/bin"
  if [[ -x "$hvigor_bin/hvigorw" ]]; then
    export PATH="$node_bin:$hvigor_bin:$PATH"
    export DEVECO_SDK_HOME="$DEVECO_ROOT/sdk"
  fi
  if ! command -v hvigorw >/dev/null 2>&1; then
    echo "ERROR: hvigorw (HarmonyOS DevEco Command Line Tools) not found in PATH or $hvigor_bin." >&2
    exit 1
  fi
}

patch_debug_profile() {
  local template_path="$1"
  local app_cert_chain_path="$2"
  local out_json_path="$3"
  local bundle_name="$4"
  local device_udid="$5"

  python3 - "$template_path" "$app_cert_chain_path" "$out_json_path" "$bundle_name" "$device_udid" <<'PY'
import json
import sys
import time
import uuid

template_path, cert_chain_path, out_path, bundle_name, device_udid = sys.argv[1:6]

with open(cert_chain_path, "r", encoding="utf-8") as fh:
    pem_text = fh.read()

begin_marker = "-----BEGIN CERTIFICATE-----"
end_marker = "-----END CERTIFICATE-----"
start = pem_text.find(begin_marker)
if start == -1:
    raise SystemExit("ERROR: no BEGIN CERTIFICATE block found in app certificate chain")
end = pem_text.find(end_marker, start)
if end == -1:
    raise SystemExit("ERROR: unterminated certificate block in app certificate chain")
leaf_pem = pem_text[start : end + len(end_marker)] + "\n"

with open(template_path, "r", encoding="utf-8") as fh:
    profile = json.load(fh)

now = int(time.time())
profile["uuid"] = str(uuid.uuid4())
profile["validity"] = {
    "not-before": now - 3600,
    "not-after": now + 365 * 86400,
}
profile.setdefault("bundle-info", {})
profile["bundle-info"]["bundle-name"] = bundle_name
profile["bundle-info"]["development-certificate"] = leaf_pem
if device_udid:
    profile.setdefault("debug-info", {})
    profile["debug-info"]["device-ids"] = [device_udid]
    profile["debug-info"]["device-id-type"] = "udid"

with open(out_path, "w", encoding="utf-8") as fh:
    json.dump(profile, fh, indent=4)
    fh.write("\n")
PY
}

write_dev_sign_env() {
  local env_file="$1"
  local store_file="$2"
  local store_pwd="$3"
  local key_pwd="$4"
  local key_alias="$5"
  local profile_file="$6"
  local cert_file="$7"

  {
    printf 'export OHOS_SIGN_STORE_FILE=%s\n' "$(shell_quote "$store_file")"
    printf 'export OHOS_SIGN_STORE_PASSWORD=%s\n' "$(shell_quote "$store_pwd")"
    printf 'export OHOS_SIGN_KEY_PASSWORD=%s\n' "$(shell_quote "$key_pwd")"
    printf 'export OHOS_SIGN_KEY_ALIAS=%s\n' "$(shell_quote "$key_alias")"
    printf 'export OHOS_SIGN_PROFILE=%s\n' "$(shell_quote "$profile_file")"
    printf 'export OHOS_SIGN_CERT_PATH=%s\n' "$(shell_quote "$cert_file")"
  } > "$env_file"
  chmod 600 "$env_file"
}

gen_dev_certs() {
  local ext_dir_raw="$1"
  check_repo_secrets
  reject_if_in_repo "--gen-dev-certs directory" "$ext_dir_raw"

  local ext_dir
  ext_dir="$(canonical_path "$ext_dir_raw")"

  local toolchains_lib="$DEVECO_ROOT/sdk/default/openharmony/toolchains/lib"
  local profile_template="$toolchains_lib/UnsgnedDebugProfileTemplate.json"
  if [[ ! -f "$profile_template" ]]; then
    echo "ERROR: debug profile template not found at '$profile_template'." >&2
    exit 1
  fi
  if ! command -v python3 >/dev/null 2>&1; then
    echo "ERROR: python3 is required for --gen-dev-certs." >&2
    exit 1
  fi
  ensure_hap_sign_tool

  umask 077
  if [[ -e "$ext_dir" && ! -d "$ext_dir" ]]; then
    echo "ERROR: --gen-dev-certs target exists and is not a directory: $ext_dir" >&2
    exit 1
  fi
  if [[ ! -d "$ext_dir" ]]; then
    mkdir -p "$ext_dir"
    chmod 700 "$ext_dir"
  elif [[ ! -O "$ext_dir" ]]; then
    echo "ERROR: refusing to write dev signing assets into existing directory not owned by current user: $ext_dir" >&2
    exit 1
  else
    echo "WARNING: reusing existing directory '$ext_dir'; leaving directory permissions unchanged." >&2
  fi

  local unsigned_profile="$ext_dir/unsigned-profile.json"
  local signed_profile="$ext_dir/dev-profile.p7b"
  local app_cert="$ext_dir/dev-app.cer"
  local env_file="$ext_dir/dev-sign.env"

  case "$DEV_CERT_MODE" in
    self-signed)
      if ! command -v openssl >/dev/null 2>&1; then
        echo "ERROR: openssl is required for --mode self-signed." >&2
        exit 1
      fi
      local dev_pwd
      dev_pwd="$(openssl rand -hex 12)"

      local ca_keystore="$ext_dir/dev-ca.p12"
      local app_keystore="$ext_dir/dev-app.p12"
      local profile_keystore="$ext_dir/dev-profile.p12"
      local root_ca_cer="$ext_dir/root-ca.cer"
      local sub_app_ca_cer="$ext_dir/sub-app-ca.cer"
      local sub_profile_ca_cer="$ext_dir/sub-profile-ca.cer"
      local profile_cert="$ext_dir/dev-profile.cer"

      rm -f "$ca_keystore" "$app_keystore" "$profile_keystore" \
        "$root_ca_cer" "$sub_app_ca_cer" "$sub_profile_ca_cer" \
        "$app_cert" "$profile_cert" "$unsigned_profile" "$signed_profile" "$env_file"

      hap_sign_tool generate-ca \
        -keyAlias "forma-dev-root-ca" \
        -keyPwd "$dev_pwd" \
        -keyAlg "ECC" \
        -keySize "NIST-P-256" \
        -subject "C=CN,O=FormaUI,OU=Dev,CN=FormaUI Dev Root CA" \
        -validity 3650 \
        -signAlg "SHA256withECDSA" \
        -keystoreFile "$ca_keystore" \
        -keystorePwd "$dev_pwd" \
        -outFile "$root_ca_cer"

      hap_sign_tool generate-ca \
        -keyAlias "forma-dev-app-ca" \
        -keyPwd "$dev_pwd" \
        -keyAlg "ECC" \
        -keySize "NIST-P-256" \
        -issuer "C=CN,O=FormaUI,OU=Dev,CN=FormaUI Dev Root CA" \
        -issuerKeyAlias "forma-dev-root-ca" \
        -issuerKeyPwd "$dev_pwd" \
        -issuerKeystoreFile "$ca_keystore" \
        -issuerKeystorePwd "$dev_pwd" \
        -subject "C=CN,O=FormaUI,OU=Dev,CN=FormaUI Dev App CA" \
        -validity 3650 \
        -signAlg "SHA256withECDSA" \
        -keystoreFile "$ca_keystore" \
        -keystorePwd "$dev_pwd" \
        -outFile "$sub_app_ca_cer"

      hap_sign_tool generate-ca \
        -keyAlias "forma-dev-profile-ca" \
        -keyPwd "$dev_pwd" \
        -keyAlg "ECC" \
        -keySize "NIST-P-256" \
        -issuer "C=CN,O=FormaUI,OU=Dev,CN=FormaUI Dev Root CA" \
        -issuerKeyAlias "forma-dev-root-ca" \
        -issuerKeyPwd "$dev_pwd" \
        -issuerKeystoreFile "$ca_keystore" \
        -issuerKeystorePwd "$dev_pwd" \
        -subject "C=CN,O=FormaUI,OU=Dev,CN=FormaUI Dev Profile CA" \
        -validity 3650 \
        -signAlg "SHA256withECDSA" \
        -keystoreFile "$ca_keystore" \
        -keystorePwd "$dev_pwd" \
        -outFile "$sub_profile_ca_cer"

      hap_sign_tool generate-keypair \
        -keyAlias "forma-dev-app" \
        -keyPwd "$dev_pwd" \
        -keyAlg "ECC" \
        -keySize "NIST-P-256" \
        -keystoreFile "$app_keystore" \
        -keystorePwd "$dev_pwd"

      hap_sign_tool generate-keypair \
        -keyAlias "forma-dev-profile" \
        -keyPwd "$dev_pwd" \
        -keyAlg "ECC" \
        -keySize "NIST-P-256" \
        -keystoreFile "$profile_keystore" \
        -keystorePwd "$dev_pwd"

      hap_sign_tool generate-app-cert \
        -keyAlias "forma-dev-app" \
        -keyPwd "$dev_pwd" \
        -issuer "C=CN,O=FormaUI,OU=Dev,CN=FormaUI Dev App CA" \
        -issuerKeyAlias "forma-dev-app-ca" \
        -issuerKeyPwd "$dev_pwd" \
        -issuerKeystoreFile "$ca_keystore" \
        -issuerKeystorePwd "$dev_pwd" \
        -subject "C=CN,O=FormaUI,OU=Dev,CN=FormaUI Dev App" \
        -validity 365 \
        -signAlg "SHA256withECDSA" \
        -keystoreFile "$app_keystore" \
        -keystorePwd "$dev_pwd" \
        -outForm "certChain" \
        -rootCaCertFile "$root_ca_cer" \
        -subCaCertFile "$sub_app_ca_cer" \
        -outFile "$app_cert"

      hap_sign_tool generate-profile-cert \
        -keyAlias "forma-dev-profile" \
        -keyPwd "$dev_pwd" \
        -issuer "C=CN,O=FormaUI,OU=Dev,CN=FormaUI Dev Profile CA" \
        -issuerKeyAlias "forma-dev-profile-ca" \
        -issuerKeyPwd "$dev_pwd" \
        -issuerKeystoreFile "$ca_keystore" \
        -issuerKeystorePwd "$dev_pwd" \
        -subject "C=CN,O=FormaUI,OU=Dev,CN=FormaUI Dev Profile" \
        -validity 365 \
        -signAlg "SHA256withECDSA" \
        -keystoreFile "$profile_keystore" \
        -keystorePwd "$dev_pwd" \
        -outForm "certChain" \
        -rootCaCertFile "$root_ca_cer" \
        -subCaCertFile "$sub_profile_ca_cer" \
        -outFile "$profile_cert"

      chmod 600 "$ca_keystore" "$app_keystore" "$profile_keystore"

      patch_debug_profile "$profile_template" "$app_cert" "$unsigned_profile" "$BUNDLE_NAME" "$DEVICE_UDID"

      hap_sign_tool sign-profile \
        -mode "localSign" \
        -keyAlias "forma-dev-profile" \
        -keyPwd "$dev_pwd" \
        -profileCertFile "$profile_cert" \
        -inFile "$unsigned_profile" \
        -signAlg "SHA256withECDSA" \
        -keystoreFile "$profile_keystore" \
        -keystorePwd "$dev_pwd" \
        -outFile "$signed_profile"

      hap_sign_tool verify-profile -inFile "$signed_profile"

      write_dev_sign_env "$env_file" "$app_keystore" "$dev_pwd" "$dev_pwd" "forma-dev-app" "$signed_profile" "$app_cert"
      ;;
    openharmony-sdk)
      local sdk_keystore_src="$toolchains_lib/OpenHarmony.p12"
      local sdk_profile_cert="$toolchains_lib/OpenHarmonyProfileDebug.pem"
      if [[ ! -f "$sdk_keystore_src" || ! -f "$sdk_profile_cert" ]]; then
        echo "ERROR: OpenHarmony SDK signing assets missing under '$toolchains_lib'." >&2
        exit 1
      fi
      local keytool_bin
      if ! keytool_bin="$(resolve_keytool_bin)"; then
        echo "ERROR: keytool not found in JAVA_HOME, DevEco JBR ($DEVECO_ROOT/jbr/Contents/Home), or PATH." >&2
        exit 1
      fi
      if ! command -v openssl >/dev/null 2>&1; then
        echo "ERROR: openssl is required for --mode openharmony-sdk certificate chain verification." >&2
        exit 1
      fi
      # Public OpenHarmony SDK test keystore password only; never use for commercial/production signing.
      local sdk_pwd="${OHOS_SDK_STORE_PASSWORD:-123456}"
      local dev_keystore="$ext_dir/dev-keystore.p12"
      rm -f "$dev_keystore" "$app_cert" "$unsigned_profile" "$signed_profile" "$env_file"

      cp "$sdk_keystore_src" "$dev_keystore"
      chmod 600 "$dev_keystore"

      TMP_VERIFY="$(mktemp -d)"
      local ks_leaf="$TMP_VERIFY/ks-leaf.pem"
      local sub_ca="$TMP_VERIFY/sub-ca.pem"
      local root_ca="$TMP_VERIFY/root-ca.pem"
      local leaf_cert="$ks_leaf"

      OHOS_INTERNAL_KEYSTORE_PWD="$sdk_pwd" "$keytool_bin" \
        -exportcert -rfc -keystore "$dev_keystore" -storetype PKCS12 \
        -alias "openharmony application release" -storepass:env OHOS_INTERNAL_KEYSTORE_PWD > "$ks_leaf"
      OHOS_INTERNAL_KEYSTORE_PWD="$sdk_pwd" "$keytool_bin" \
        -exportcert -rfc -keystore "$dev_keystore" -storetype PKCS12 \
        -alias "openharmony application ca" -storepass:env OHOS_INTERNAL_KEYSTORE_PWD > "$sub_ca"
      OHOS_INTERNAL_KEYSTORE_PWD="$sdk_pwd" "$keytool_bin" \
        -exportcert -rfc -keystore "$dev_keystore" -storetype PKCS12 \
        -alias "openharmony application root ca" -storepass:env OHOS_INTERNAL_KEYSTORE_PWD > "$root_ca"

      # DevEco's OpenHarmony.p12 stores a self-signed leaf under "openharmony application release";
      # the CA-signed leaf sharing the same public key lives in UnsgnedDebugProfileTemplate.json.
      if ! openssl verify -CAfile "$root_ca" -untrusted "$sub_ca" "$ks_leaf" >/dev/null 2>&1; then
        local tpl_leaf="$TMP_VERIFY/tpl-leaf.pem"
        python3 - "$profile_template" "$tpl_leaf" <<'PY'
import json
import sys

with open(sys.argv[1], "r", encoding="utf-8") as fh:
    profile = json.load(fh)
cert = profile["bundle-info"]["development-certificate"]
with open(sys.argv[2], "w", encoding="utf-8") as fh:
    fh.write(cert)
PY
        local ks_pub tpl_pub
        ks_pub="$(openssl x509 -in "$ks_leaf" -noout -pubkey)"
        tpl_pub="$(openssl x509 -in "$tpl_leaf" -noout -pubkey)"
        if [[ "$ks_pub" != "$tpl_pub" ]] || ! openssl verify -CAfile "$root_ca" -untrusted "$sub_ca" "$tpl_leaf" >/dev/null 2>&1; then
          echo "ERROR: could not build a verified OpenHarmony SDK application certificate chain." >&2
          exit 1
        fi
        leaf_cert="$tpl_leaf"
      fi

      # Concatenate leaf -> sub CA -> root CA order expected by hap-sign-tool.
      cat "$leaf_cert" "$sub_ca" "$root_ca" > "$app_cert"

      patch_debug_profile "$profile_template" "$app_cert" "$unsigned_profile" "$BUNDLE_NAME" "$DEVICE_UDID"

      hap_sign_tool sign-profile \
        -mode "localSign" \
        -keyAlias "openharmony application profile debug" \
        -keyPwd "$sdk_pwd" \
        -profileCertFile "$sdk_profile_cert" \
        -inFile "$unsigned_profile" \
        -signAlg "SHA256withECDSA" \
        -keystoreFile "$dev_keystore" \
        -keystorePwd "$sdk_pwd" \
        -outFile "$signed_profile"

      hap_sign_tool verify-profile -inFile "$signed_profile"

      write_dev_sign_env "$env_file" "$dev_keystore" "$sdk_pwd" "$sdk_pwd" "openharmony application release" "$signed_profile" "$app_cert"
      ;;
    *)
      echo "ERROR: invalid --mode '$DEV_CERT_MODE' (expected self-signed or openharmony-sdk)." >&2
      exit 2
      ;;
  esac

  echo "Generated and verified HarmonyOS dev/test signing assets (mode=$DEV_CERT_MODE, bundle=$BUNDLE_NAME) in $ext_dir"
  echo "Wrote signing environment file to $env_file (chmod 600; passwords redacted)."
  exit 0
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    --out)
      if [[ $# -lt 2 || -z "$2" ]]; then
        echo "ERROR: --out requires a directory argument" >&2
        exit 2
      fi
      OUTPUT_DIR="$2"
      SET_OUT=1
      shift 2
      ;;
    --module)
      if [[ $# -lt 2 || -z "$2" ]]; then
        echo "ERROR: --module requires a module name argument" >&2
        exit 2
      fi
      HAP_MODULE="$2"
      SET_MODULE=1
      shift 2
      ;;
    --unsigned-hap)
      if [[ $# -lt 2 || -z "$2" ]]; then
        echo "ERROR: --unsigned-hap requires a file path argument" >&2
        exit 2
      fi
      UNSIGNED_HAP_ARG="$2"
      shift 2
      ;;
    --compat-api)
      if [[ $# -lt 2 || ! "$2" =~ ^[0-9]+$ ]]; then
        echo "ERROR: --compat-api requires a numeric API version argument" >&2
        exit 2
      fi
      COMPAT_API="$2"
      SET_COMPAT_API=1
      shift 2
      ;;
    --gen-dev-certs)
      if [[ $# -lt 2 || -z "$2" ]]; then
        echo "ERROR: --gen-dev-certs requires an external directory argument" >&2
        exit 2
      fi
      GEN_DEV_CERTS_DIR="$2"
      shift 2
      ;;
    --bundle)
      if [[ $# -lt 2 || -z "$2" ]]; then
        echo "ERROR: --bundle requires a bundle name argument" >&2
        exit 2
      fi
      BUNDLE_NAME="$2"
      SET_BUNDLE=1
      shift 2
      ;;
    --udid)
      if [[ $# -lt 2 || -z "$2" ]]; then
        echo "ERROR: --udid requires a UDID argument" >&2
        exit 2
      fi
      DEVICE_UDID="$2"
      SET_UDID=1
      shift 2
      ;;
    --mode)
      if [[ $# -lt 2 || -z "$2" ]]; then
        echo "ERROR: --mode requires self-signed or openharmony-sdk" >&2
        exit 2
      fi
      DEV_CERT_MODE="$2"
      SET_MODE=1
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

if [[ -n "$GEN_DEV_CERTS_DIR" ]]; then
  if [[ "$DRY_RUN" -eq 1 || -n "$UNSIGNED_HAP_ARG" || "$SET_OUT" -eq 1 || "$SET_MODULE" -eq 1 || "$SET_COMPAT_API" -eq 1 ]]; then
    echo "ERROR: --gen-dev-certs cannot be combined with --dry-run, --unsigned-hap, --out, --module, or --compat-api." >&2
    exit 2
  fi
else
  if [[ "$SET_BUNDLE" -eq 1 || "$SET_UDID" -eq 1 || "$SET_MODE" -eq 1 ]]; then
    echo "ERROR: --bundle, --udid, and --mode are only valid with --gen-dev-certs." >&2
    exit 2
  fi
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
SCRIPT_REPO_ROOT="$(git -C "$SCRIPT_DIR" rev-parse --show-toplevel 2>/dev/null || dirname "$SCRIPT_DIR")"
SCRIPT_REPO_ROOT_REAL="$(canonical_path "$SCRIPT_REPO_ROOT")"
CALLER_REPO_ROOT="$(git rev-parse --show-toplevel 2>/dev/null || true)"
CALLER_REPO_ROOT_REAL=""
if [[ -n "$CALLER_REPO_ROOT" ]]; then
  CALLER_REPO_ROOT_REAL="$(canonical_path "$CALLER_REPO_ROOT")"
fi

if [[ -n "$GEN_DEV_CERTS_DIR" ]]; then
  gen_dev_certs "$GEN_DEV_CERTS_DIR"
fi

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

check_repo_secrets

for path_var in OHOS_SIGN_STORE_FILE OHOS_SIGN_PROFILE OHOS_SIGN_CERT_PATH; do
  file_path="${!path_var}"
  if [[ ! -f "$file_path" || ! -s "$file_path" ]]; then
    echo "ERROR: $path_var does not point to a non-empty file: $file_path" >&2
    exit 1
  fi
  reject_if_in_repo "$path_var" "$file_path"
done

if [[ -n "$UNSIGNED_HAP_ARG" ]]; then
  if [[ ! -f "$UNSIGNED_HAP_ARG" || ! -s "$UNSIGNED_HAP_ARG" ]]; then
    echo "ERROR: --unsigned-hap does not point to a non-empty file: $UNSIGNED_HAP_ARG" >&2
    exit 1
  fi
  UNSIGNED_HAP="$UNSIGNED_HAP_ARG"
else
  UNSIGNED_HAP="$OUTPUT_DIR/${HAP_MODULE}-unsigned.hap"
fi

if [[ "$DRY_RUN" -eq 1 ]]; then
  if [[ -n "$UNSIGNED_HAP_ARG" ]]; then
    echo "DRY-RUN: AGC signing env validated; would sign '$UNSIGNED_HAP' (compat API $COMPAT_API) into '$OUTPUT_DIR' (secrets redacted)."
  else
    echo "DRY-RUN: AGC signing env validated; would build module '$HAP_MODULE' (compat API $COMPAT_API) into '$OUTPUT_DIR' (secrets redacted)."
  fi
  exit 0
fi

mkdir -p "$OUTPUT_DIR"

if [[ -z "$UNSIGNED_HAP_ARG" ]]; then
  ensure_hvigorw
fi
ensure_hap_sign_tool

SIGNED_HAP="$OUTPUT_DIR/${HAP_MODULE}-signed.hap"

if [[ -z "$UNSIGNED_HAP_ARG" ]]; then
  hvigorw --mode module -p "module=${HAP_MODULE}@default" -p product=default assembleHap --no-daemon

  if [[ ! -f "$UNSIGNED_HAP" ]]; then
    echo "ERROR: expected unsigned HAP at '$UNSIGNED_HAP' was not produced by hvigorw." >&2
    exit 1
  fi
fi

# NOTE (residual CLI argv risk): `hap-sign-tool sign-app` expects `-keystorePwd` and `-keyPwd`
# on argv without a documented stdin/env-var password flag in current DevEco CLI releases.
# Never run with `set -x` or echo the expanded command line; restrict CI logs and prefer
# ephemeral runner credentials until an upstream env/stdin option is available.
hap_sign_tool sign-app \
  -keyAlias "$OHOS_SIGN_KEY_ALIAS" \
  -signAlg "SHA256withECDSA" \
  -mode "localSign" \
  -appCertFile "$OHOS_SIGN_CERT_PATH" \
  -profileFile "$OHOS_SIGN_PROFILE" \
  -inFile "$UNSIGNED_HAP" \
  -keystoreFile "$OHOS_SIGN_STORE_FILE" \
  -outFile "$SIGNED_HAP" \
  -compatibleVersion "$COMPAT_API" \
  -signCode "1" \
  -keystorePwd "${OHOS_SIGN_STORE_PASSWORD}" \
  -keyPwd "${OHOS_SIGN_KEY_PASSWORD:-$OHOS_SIGN_STORE_PASSWORD}"

TMP_VERIFY="$(mktemp -d)"
hap_sign_tool verify-profile -inFile "$OHOS_SIGN_PROFILE"
hap_sign_tool verify-app \
  -inFile "$SIGNED_HAP" \
  -outCertChain "$TMP_VERIFY/chain.cer" \
  -outProfile "$TMP_VERIFY/profile.p7b"

echo "Signed and verified HarmonyOS package written to $SIGNED_HAP"
