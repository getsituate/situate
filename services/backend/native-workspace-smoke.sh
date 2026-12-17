#!/usr/bin/env bash
set -euo pipefail

# shellcheck source=stack-common.sh
source "$(dirname "${BASH_SOURCE[0]}")/stack-common.sh"

main() {
  [[ $# == 0 ]] || die "Usage: ${0##*/}"
  [[ "$(uname -s)" == Darwin ]] || die 'Native workspace reconstruction requires macOS.'
  require openssl
  require node
  local root namespace ca_der
  root="$(cd "$stack_dir/../.." && pwd -P)"
  project="situate-sync-smoke-$(openssl rand -hex 12)"
  disposable=1
  export SITUATE_SYNC_ACCOUNT_BYTES=8388608 SITUATE_SYNC_STAGING_BYTES=8388608
  prepare_stack
  prepare_image '' 1
  make_tls_authority "$SYNC_STACK_TLS_DIR"
  start_dependencies
  start_backend
  namespace="$(read_store_namespace '')"
  ca_der="$(openssl x509 -in "$SYNC_STACK_TLS_DIR/ca.crt" -outform DER | openssl base64 -A)"
  cd "$root/client"
  SITUATE_DEV_SYNC_API_URL="$api_url" \
    SITUATE_DEV_SYNC_API_CA="$ca_der" \
    SITUATE_DEV_SYNC_SERVICE_NAMESPACE="$namespace" \
    SITUATE_SYNC_WORKSPACE_SMOKE_MAIL="$mail_url" \
    SITUATE_RELEASE_VERSION=2026.12.39 \
    SITUATE_MIGRATION_MINIMUM_VERSIONS='{"3":"2026.11.27"}' \
    stack_run node "$root/tools/run-coordinated.mjs" -- cargo test --locked -p situate-client --lib \
    sync_account::client::tests::workspace_smoke::two_native_sessions_publish_and_restore_a_workspace -- --ignored --exact
}

main "$@"
