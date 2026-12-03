#!/usr/bin/env bash
set -euo pipefail

# shellcheck source=stack-common.sh
source "$(dirname "${BASH_SOURCE[0]}")/stack-common.sh"

verify_deletion() {
  local journey=$1 namespace=$2 observed
  [[ "$disposable" == 1 && "$owned" == 1 && "$project" =~ ^situate-sync-vm-[0-9a-f]{24}$ && "$namespace" =~ ^[0-9a-f]{64}$ ]] ||
    die 'Deletion checks require the owned disposable synchronization store.'
  observed="$(probe_compose exec -T postgres psql -X -U situate -d situate -Atq \
    -v ON_ERROR_STOP=1 -v expected_namespace="$namespace" -v journey="$journey" <<'SQL'
BEGIN READ ONLY;
SET LOCAL statement_timeout = '1s';
SELECT (SELECT pg_catalog.encode(namespace, 'hex') = :'expected_namespace' FROM public.v1_deployment WHERE id = 1)
   AND (SELECT ciphertext_bytes = 0 FROM public.limits WHERE id = 1)
   AND (SELECT count(*) = 0 FROM public.v1_staged_units)
   AND CASE :'journey'
     WHEN '--sync-workspace-copy-deletion' THEN
       (SELECT count(*) = 1 FROM public.accounts)
       AND (SELECT count(*) = 1 FROM public.v1_deleted_copies)
       AND (SELECT count(*) = 1 AND bool_and(attachment IS NULL) FROM public.v1_genesis)
     WHEN '--sync-workspace-account-deletion' THEN
       (SELECT count(*) = 1 FROM public.deleted_accounts)
       AND (SELECT count(*) = 1 FROM public.account_deleted_copies)
       AND (SELECT count(*) = 0 FROM public.accounts)
       AND (SELECT count(*) = 0 FROM public.sessions)
       AND (SELECT count(*) = 0 FROM public.v1_reservations)
       AND (SELECT count(*) = 0 FROM public.v1_genesis)
     ELSE false
   END;
ROLLBACK;
SQL
)" || die 'Could not verify deletion in the disposable synchronization store.'
  [[ "$observed" == t ]] || die 'Disposable synchronization store did not match the confirmed deletion.'
}

main() {
  local journey=--sync-workspace
  case ${1:-} in
    --ongoing) journey=--sync-workspace-ongoing; shift ;;
    --restart) journey=--sync-workspace-restart; shift ;;
    --copy-deletion) journey=--sync-workspace-copy-deletion; shift ;;
    --account-deletion) journey=--sync-workspace-account-deletion; shift ;;
  esac
  [[ $# == 1 && "$1" =~ ^sha256:[0-9a-f]{64}$ ]] ||
    die "Usage: ${0##*/} [--ongoing | --restart | --copy-deletion | --account-deletion] sha256:<local-sync-image-id>"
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
  case $journey in
    --sync-workspace-copy-deletion | --sync-workspace-account-deletion) verify_deletion "$journey" "$namespace" ;;
  esac
}

main "$@"
