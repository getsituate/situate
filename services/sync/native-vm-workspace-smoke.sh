#!/usr/bin/env bash
set -euo pipefail

# shellcheck source=stack-common.sh
source "$(dirname "${BASH_SOURCE[0]}")/stack-common.sh"

main() {
  local journey=--sync-workspace
  case ${1:-} in
    --ongoing) journey=--sync-workspace-ongoing; shift ;;
    --restart) journey=--sync-workspace-restart; shift ;;
  esac
  [[ $# == 1 && "$1" =~ ^sha256:[0-9a-f]{64}$ ]] ||
    die "Usage: ${0##*/} [--ongoing | --restart] sha256:<local-sync-image-id>"
  [[ "$(uname -s)" == Darwin ]] || die 'Native synchronization smoke requires macOS.'
  require openssl
  require node
  local root namespace ca_der handoff
  root="$(cd "$stack_dir/../.." && pwd -P)"
  project="situate-sync-vm-$(openssl rand -hex 12)"
  disposable=1
  export SITUATE_SYNC_ACCOUNT_BYTES=8388608 SITUATE_SYNC_STAGING_BYTES=8388608
  prepare_stack
  prepare_image "$1"
  make_tls_authority "$SYNC_STACK_TLS_DIR"
  owned=1
  stack_compose up --detach --no-build --pull never --wait --wait-timeout 60 postgres mailpit
  start_backend
  namespace="$(read_store_namespace)"
  ca_der="$(openssl x509 -in "$SYNC_STACK_TLS_DIR/ca.crt" -outform DER | openssl base64 -A)"
  handoff="$work_dir/native-vm-handoff.json"
  (umask 077; printf '{"apiPort":%s,"mailPort":%s,"ca":"%s","namespace":"%s"}\n' \
    "${api_url##*:}" "${mail_url##*:}" "$ca_der" "$namespace" > "$handoff")
  cd "$root"
  SITUATE_NATIVE_EXECUTOR=vm stack_run node client/scripts/test-native.mjs "$journey" "$handoff"
}

main "$@"
