#!/usr/bin/env bash
set -euo pipefail

# shellcheck source=stack-common.sh
source "$(dirname "${BASH_SOURCE[0]}")/stack-common.sh"

require_owned_store() {
  [[ "$disposable" == 1 && "$owned" == 1 && "$project" =~ ^situate-sync-vm-[0-9a-f]{24}$ && "$1" =~ ^[0-9a-f]{64}$ ]] ||
    die 'PostgreSQL checks require the owned disposable synchronization store.'
}

verify_store() {
  local journey=$1 namespace=$2 observed
  require_owned_store "$namespace"
  observed="$(probe_compose exec -T postgres psql -X -U situate -d situate -Atq \
    -v ON_ERROR_STOP=1 -v expected_namespace="$namespace" -v journey="$journey" <<'SQL'
BEGIN READ ONLY;
SET LOCAL statement_timeout = '1s';
SELECT (SELECT pg_catalog.encode(namespace, 'hex') = :'expected_namespace' FROM public.v1_deployment WHERE id = 1)
   AND (:'journey' NOT IN ('--sync-workspace-copy-deletion', '--sync-workspace-account-deletion') OR
       ((SELECT ciphertext_bytes = 0 FROM public.limits WHERE id = 1)
        AND (SELECT count(*) = 0 FROM public.v1_staged_units)))
   AND (:'journey' <> '--sync-workspace-reconnect' OR
       ((SELECT count(*) = 1 FROM public.sessions)
        AND (SELECT count(*) = 1 FROM public.sessions s
             JOIN public.v1_reservations c ON (c.account_id, c.creator_id) = (s.account_id, s.device_id))
        AND (SELECT count(*) = 0 FROM public.v1_device_fences)))
   AND CASE (CASE :'journey' WHEN '--sync-workspace-reconnect' THEN '--sync-workspace-ongoing' ELSE :'journey' END)
     WHEN '--sync-workspace' THEN
       (SELECT count(*) = 2 FROM public.accounts)
       AND (SELECT count(DISTINCT account_id) = 2 FROM public.sessions)
       AND (SELECT count(*) = 1 FROM public.v1_reservations)
       AND (SELECT count(*) = 1 FROM public.v1_genesis)
       AND (SELECT count(*) = 1 AND bool_and(entry IS NOT NULL AND record IS NOT NULL)
            FROM public.v1_recovery_replacements)
       AND (SELECT count(*) = 1 AND bool_and(entry IS NOT NULL AND rejection IS NULL)
            FROM public.v1_first_publications)
       AND (SELECT count(*) >= 6 AND bool_and(retained AND unit IS NOT NULL)
            FROM public.v1_staged_units)
     WHEN '--sync-workspace-ongoing' THEN
       (SELECT count(*) = 1 FROM public.accounts)
       AND (SELECT count(*) = 1 AND bool_and(entry IS NOT NULL AND rejection IS NULL)
            FROM public.v1_first_publications)
       AND (SELECT count(*) = 2 AND bool_and(context IS NULL) FROM public.v1_pairing_attempts)
       AND (SELECT count(*) = 1 FROM public.v1_pairing_admissions)
       AND (SELECT count(*) = 0 FROM public.v1_pairing_phases)
       AND (SELECT count(*) = 0 FROM public.v1_recovery_admissions)
       AND (SELECT count(*) = 1 FROM public.v1_pairing_receipts)
       AND (SELECT count(*) = 1
            FROM public.v1_pairing_admissions a
            JOIN public.v1_pairing_attempts approved
              ON (approved.copy_id, approved.id) = (a.copy_id, a.attempt_id)
              AND approved.requester = a.device_id
            JOIN public.v1_pairing_attempts denied
              ON (denied.copy_id, denied.requester, denied.approver) =
                 (approved.copy_id, approved.requester, approved.approver)
              AND denied.id <> approved.id
            JOIN public.v1_reservations c ON c.copy_id = denied.copy_id AND c.creator_id = denied.approver
            JOIN public.v1_pairing_receipts r ON r.copy_id = denied.copy_id AND r.device_id = denied.requester
            WHERE r.action = 34 AND r.rejection IS NULL
              -- Cancellation receipts are keyed by operation, not attempt ID.
              AND r.operation = pg_catalog.sha256(
                pg_catalog.convert_to('situate-pairing-cancellation-v1', 'UTF8')
                || pg_catalog.decode(:'expected_namespace', 'hex')
                || pg_catalog.uuid_send(c.account_id::uuid)
                || pg_catalog.uuid_send(c.copy_id::uuid)
                || pg_catalog.uuid_send(denied.requester::uuid)
                || denied.id))
       AND (SELECT count(DISTINCT device_id) = 2 AND count(*) >= 3
            FROM public.v1_following_publications WHERE entry IS NOT NULL)
     WHEN '--sync-workspace-quota' THEN
       (SELECT count(*) = 1 FROM public.accounts)
       AND (SELECT count(*) = 1 FROM public.v1_genesis)
       AND (SELECT count(*) = 1 AND bool_and(entry IS NOT NULL AND rejection IS NULL)
            FROM public.v1_first_publications)
       AND (SELECT count(*) = 0 FROM public.v1_following_publications WHERE entry IS NOT NULL)
       AND (SELECT account_bytes = 8388608 AND staging_bytes = 8388608
            FROM public.limits WHERE id = 1)
       AND (SELECT count(*) > 0 FROM public.v1_staged_units WHERE NOT retained AND unit IS NOT NULL)
     WHEN '--sync-workspace-restart' THEN
       (SELECT count(*) = 1 FROM public.accounts)
       AND (SELECT count(*) = 1
            FROM public.v1_restart_cutovers c
            JOIN public.v1_genesis g ON g.copy_id = c.successor_id
            WHERE c.rejection IS NULL AND c.entry_hash IS NOT NULL
              AND EXISTS (SELECT FROM public.v1_staged_units u
                          WHERE u.copy_id = g.copy_id AND u.retained AND u.unit IS NOT NULL))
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
)" || die 'Could not verify the outcome in the disposable synchronization store.'
  [[ "$observed" == t ]] || die 'Disposable synchronization store did not match the expected outcome.'
}

authorization_state() {
  local checkpoint=$1 namespace=$2
  require_owned_store "$namespace"
  probe_compose exec -T postgres psql -X -U situate -d situate -Atq \
    -v ON_ERROR_STOP=1 -v expected_namespace="$namespace" -v checkpoint="$checkpoint" <<'SQL'
BEGIN READ ONLY;
SET LOCAL statement_timeout = '1s';
SELECT (SELECT pg_catalog.encode(namespace, 'hex') = :'expected_namespace' FROM public.v1_deployment WHERE id = 1)
   AND (SELECT count(*) = 1 FROM public.accounts)
   AND (SELECT count(*) = 2 FROM public.devices)
   AND (SELECT count(*) = 1 FROM public.v1_genesis)
   AND (SELECT count(*) = 1 AND bool_and(entry IS NOT NULL AND rejection IS NULL)
        FROM public.v1_first_publications)
   AND (SELECT count(*) = 0 FROM public.v1_recovery_admissions)
   AND CASE :'checkpoint'
     WHEN 'initial' THEN (SELECT count(*) = 2 FROM public.sessions)
     ELSE (SELECT count(*) = 1
           FROM public.v1_pairing_admissions a
           JOIN public.v1_pairing_attempts p ON (p.copy_id, p.id) = (a.copy_id, a.attempt_id)
           JOIN public.v1_reservations c ON c.copy_id = a.copy_id
           JOIN public.devices owner ON (owner.account_id, owner.id) = (c.account_id, c.creator_id)
           JOIN public.devices peer ON (peer.account_id, peer.id) = (c.account_id, a.device_id)
           WHERE p.approver = owner.id AND p.requester = peer.id AND p.context IS NULL
             AND CASE :'checkpoint'
               WHEN 'signed-out' THEN
                 (SELECT count(*) = 0 FROM public.sessions)
                 AND (SELECT count(*) = 0 FROM public.v1_device_fences)
               WHEN 'owner-signed-in' THEN
                 (SELECT count(*) = 1 AND bool_and(device_id = owner.id) FROM public.sessions)
                 AND (SELECT count(*) = 0 FROM public.v1_device_fences)
               WHEN 'fenced' THEN
                 (SELECT count(*) = 2 AND bool_and(device_id IN (owner.id, peer.id)) FROM public.sessions)
                 AND (SELECT count(*) = 1 AND bool_and(copy_id = c.copy_id AND device_id = peer.id)
                      FROM public.v1_device_fences)
                 AND (SELECT count(*) = 1 AND bool_and(copy_id = c.copy_id AND device_id = owner.id
                                                       AND action = 33 AND rejection IS NULL)
                      FROM public.v1_management_receipts)
                 AND (SELECT count(*) = 1 AND bool_and(copy_id = c.copy_id AND device_id = owner.id
                                                       AND entry IS NOT NULL)
                      FROM public.v1_following_publications)
                 AND (SELECT count(*) = 2 AND bool_and(context IS NULL) FROM public.v1_pairing_attempts)
                 AND (SELECT count(*) = 0 FROM public.v1_pairing_phases)
               ELSE false
             END)
   END;
ROLLBACK;
SQL
}

observe_authorization() {
  local namespace=$1 checkpoint observed
  for checkpoint in initial signed-out owner-signed-in; do
    while [[ -d "$work_dir" && ! -e "$work_dir/authorization-stop" ]]; do
      observed="$(authorization_state "$checkpoint" "$namespace")" || return 1
      if [[ "$observed" == t ]]; then
        printf '%s\n' "$checkpoint" >> "$work_dir/authorization-checkpoints"
        break
      fi
      sleep 2
    done
    [[ -d "$work_dir" && ! -e "$work_dir/authorization-stop" ]] || return 1
  done
}

usage() {
  die "Usage: ${0##*/} [--all | --ongoing | --reconnect | --quota | --authorization | --restart | --copy-deletion | --account-deletion] sha256:<local-sync-image-id>"
}

main() {
  local journey=--sync-workspace option script failed=0 status
  local -a arguments
  if [[ ${1:-} == --all ]]; then
    shift
    [[ $# == 1 && "$1" =~ ^sha256:[0-9a-f]{64}$ ]] || usage
    script="$stack_dir/native-vm-workspace-smoke.sh"
    for option in setup-and-restore --ongoing --reconnect --quota --authorization --restart --copy-deletion --account-deletion; do
      printf 'Native synchronization: %s\n' "${option#--}"
      arguments=("$1")
      [[ "$option" == setup-and-restore ]] || arguments=("$option" "$1")
      if bash "$script" "${arguments[@]}"; then
        printf 'Native synchronization passed: %s\n' "${option#--}"
      else
        status=$?
        if ((status >= 128)); then return "$status"; fi
        printf 'Native synchronization failed: %s (exit %s)\n' "${option#--}" "$status" >&2
        failed=1
      fi
    done
    return "$failed"
  fi
  case ${1:-} in
    --ongoing) journey=--sync-workspace-ongoing; shift ;;
    --reconnect) journey=--sync-workspace-reconnect; shift ;;
    --quota) journey=--sync-workspace-quota; shift ;;
    --authorization) journey=--sync-workspace-authorization; shift ;;
    --restart) journey=--sync-workspace-restart; shift ;;
    --copy-deletion) journey=--sync-workspace-copy-deletion; shift ;;
    --account-deletion) journey=--sync-workspace-account-deletion; shift ;;
  esac
  [[ $# == 1 && "$1" =~ ^sha256:[0-9a-f]{64}$ ]] || usage
  [[ "$(uname -s)" == Darwin ]] || die 'Native synchronization smoke requires macOS.'
  require openssl
  require node
  local root namespace ca_der handoff
  root="$(cd "$stack_dir/../.." && pwd -P)"
  project="situate-sync-vm-$(openssl rand -hex 12)"
  disposable=1
  export SITUATE_SYNC_ACCOUNT_BYTES=134217728 SITUATE_SYNC_STAGING_BYTES=134217728
  if [[ "$journey" == --sync-workspace-quota ]]; then
    export SITUATE_SYNC_ACCOUNT_BYTES=8388608 SITUATE_SYNC_STAGING_BYTES=8388608
  fi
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
  local native_status=0 observer=
  if [[ "$journey" == --sync-workspace-authorization ]]; then
    observe_authorization "$namespace" &
    observer=$!
  fi
  SITUATE_NATIVE_EXECUTOR=vm stack_run node client/scripts/test-native.mjs "$journey" "$handoff" || native_status=$?
  if [[ -n "$observer" ]]; then
    : > "$work_dir/authorization-stop"
    wait "$observer" || true
    if ((native_status != 0)); then return "$native_status"; fi
    if [[ ! -f "$work_dir/authorization-checkpoints" ]] ||
      ! grep -Fxq 'owner-signed-in' "$work_dir/authorization-checkpoints"; then
      die 'Did not observe the initial, signed-out, and single-device sign-in states in PostgreSQL.'
    fi
    [[ "$(authorization_state fenced "$namespace")" == t ]] ||
      die 'Disposable PostgreSQL state did not match the expected fence outcome.'
  else
    if ((native_status >= 128)); then return "$native_status"; fi
    verify_store "$journey" "$namespace"
  fi
  printf 'Disposable PostgreSQL state verified: %s\n' "$journey"
  return "$native_status"
}

main "$@"
