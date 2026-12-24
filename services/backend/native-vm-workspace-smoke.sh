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
  observed="$(STACK_NAMESPACE="$namespace" STACK_JOURNEY="$journey" probe_compose verify-store <<'SQL'
BEGIN READ ONLY;
SET LOCAL statement_timeout = '1s';
SELECT (SELECT pg_catalog.encode(namespace, 'hex') = :'expected_namespace' FROM public.service_state WHERE id = 1)
   AND (:'journey' NOT IN ('--sync-workspace-copy-deletion', '--sync-workspace-account-deletion') OR
       ((SELECT ciphertext_bytes = 0 FROM public.service_state WHERE id = 1)
        AND (SELECT count(*) = 0 FROM sync.encrypted_objects)))
   AND (:'journey' <> '--sync-workspace-reconnect' OR
       ((SELECT count(*) = 1 FROM account.sessions)
        AND (SELECT count(*) = 1 FROM account.sessions s
             JOIN sync.workspaces c ON (c.account_id, c.creator_id) = (s.account_id, s.device_id))))
   AND CASE (CASE :'journey' WHEN '--sync-workspace-reconnect' THEN '--sync-workspace-ongoing' ELSE :'journey' END)
     WHEN '--sync-workspace' THEN
       (SELECT count(*) = 2 FROM account.accounts)
       AND (SELECT count(DISTINCT account_id) = 2 FROM account.sessions)
       AND (SELECT count(*) = 1 FROM sync.workspaces)
       AND (SELECT count(*) = 1 FROM sync.workspace_log WHERE counter = 0)
       AND (SELECT count(*) = 1 AND bool_and(entry IS NOT NULL AND record IS NOT NULL)
            FROM sync.workspace_log WHERE kind = 'replace')
       AND (SELECT count(*) = 1 AND bool_and(entry IS NOT NULL)
            FROM sync.workspace_log WHERE counter = 1)
       AND (SELECT count(*) FILTER (WHERE NOT compactable) = 1
                   AND count(*) FILTER (WHERE compactable) >= 1
                   AND bool_and(retained AND unit IS NOT NULL AND retired_at IS NULL)
            FROM sync.encrypted_objects)
     WHEN '--sync-workspace-ongoing' THEN
       (SELECT count(*) = 1 FROM account.accounts)
       AND (SELECT count(*) = 1 AND bool_and(entry IS NOT NULL)
            FROM sync.workspace_log WHERE counter = 1)
       AND (SELECT count(*) = 2 AND bool_and(context IS NULL) FROM sync.pairing_attempts)
       AND (SELECT count(*) = 1 FROM sync.workspace_log WHERE kind = 'pair')
       AND (SELECT count(*) = 0 FROM sync.pairing_messages)
       AND (SELECT count(*) = 0 FROM sync.workspace_log WHERE kind = 'recover')
       AND (SELECT count(*) = 1 FROM sync.operation_receipts WHERE action IN ('pair','cancel_pairing'))
       AND (SELECT count(*) = 1
            FROM sync.workspace_log a
            JOIN sync.pairing_attempts approved
              ON (approved.copy_id, approved.id) = (a.copy_id, a.attempt_id)
              AND approved.requester = a.device_id
            JOIN sync.pairing_attempts denied
              ON (denied.copy_id, denied.requester, denied.approver) =
                 (approved.copy_id, approved.requester, approved.approver)
              AND denied.id <> approved.id
            JOIN sync.workspaces c ON c.copy_id = denied.copy_id AND c.creator_id = denied.approver
            JOIN sync.operation_receipts r ON r.copy_id = denied.copy_id AND r.device_id = denied.requester
            WHERE a.kind = 'pair' AND r.action = 'cancel_pairing' AND r.rejection IS NULL
              -- Cancellation receipts are keyed by operation, not attempt ID.
              AND r.operation = pg_catalog.sha256(
                pg_catalog.convert_to('situate-pairing-cancellation-v1', 'UTF8')
                || pg_catalog.decode(:'expected_namespace', 'hex')
                || pg_catalog.uuid_send(c.account_id::uuid)
                || pg_catalog.uuid_send(c.copy_id::uuid)
                || pg_catalog.uuid_send(denied.requester::uuid)
                || denied.id))
       AND (SELECT count(DISTINCT device_id) = 2 AND count(*) >= 3
            FROM sync.workspace_log WHERE kind = 'publish' AND counter > 1)
     WHEN '--sync-workspace-quota' THEN
       (SELECT count(*) = 1 FROM account.accounts)
       AND (SELECT count(*) = 1 FROM sync.workspace_log WHERE counter = 0)
       AND (SELECT count(*) = 1 AND bool_and(entry IS NOT NULL)
            FROM sync.workspace_log WHERE counter = 1)
       AND (SELECT count(*) = 0 FROM sync.workspace_log WHERE kind = 'publish' AND counter > 1)
       AND (SELECT account_bytes = 8388608 AND staging_bytes = 8388608
            FROM public.service_state WHERE id = 1)
       AND (SELECT count(*) > 0 FROM sync.encrypted_objects WHERE NOT retained AND unit IS NOT NULL)
     WHEN '--sync-workspace-restart' THEN
       (SELECT count(*) = 1 FROM account.accounts)
       AND (SELECT count(*) = 1
            FROM sync.restarts c
            JOIN sync.workspace_log g ON g.copy_id = c.successor_id AND g.counter = 1
            WHERE c.entry_hash = g.entry_hash
              AND EXISTS (SELECT FROM sync.encrypted_objects u
                          WHERE u.copy_id = g.copy_id AND u.retained AND u.unit IS NOT NULL))
     WHEN '--sync-workspace-copy-deletion' THEN
       (SELECT count(*) = 1 FROM account.accounts)
       AND (SELECT count(*) = 1 FROM sync.workspaces WHERE deleted)
       AND (SELECT count(*) = 1 AND bool_and(recovery_attachment IS NULL) FROM sync.workspaces)
     WHEN '--sync-workspace-account-deletion' THEN
       (SELECT count(*) = 1 FROM public.retired_identifiers WHERE kind = 'account')
       AND (SELECT count(*) = 1 FROM public.retired_identifiers WHERE kind = 'workspace')
       AND (SELECT count(*) = 0 FROM account.accounts)
       AND (SELECT count(*) = 0 FROM account.sessions)
       AND (SELECT count(*) = 0 FROM sync.workspaces)
       AND (SELECT count(*) = 0 FROM sync.workspace_log)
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
  STACK_NAMESPACE="$namespace" STACK_CHECKPOINT="$checkpoint" probe_compose verify-access <<'SQL'
BEGIN READ ONLY;
SET LOCAL statement_timeout = '1s';
SELECT (SELECT pg_catalog.encode(namespace, 'hex') = :'expected_namespace' FROM public.service_state WHERE id = 1)
   AND (SELECT count(*) = 1 FROM account.accounts)
   AND (SELECT count(*) = 2 FROM account.devices)
   AND (SELECT count(*) = 1 FROM sync.workspace_log WHERE counter = 0)
   AND (SELECT count(*) = 1 AND bool_and(entry IS NOT NULL)
        FROM sync.workspace_log WHERE counter = 1)
   AND (SELECT count(*) = 0 FROM sync.workspace_log WHERE kind = 'recover')
   AND CASE :'checkpoint'
     WHEN 'initial' THEN (SELECT count(*) = 2 FROM account.sessions)
     ELSE (SELECT count(*) = 1
           FROM sync.workspace_log a
           JOIN sync.pairing_attempts p ON (p.copy_id, p.id) = (a.copy_id, a.attempt_id)
           JOIN sync.workspaces c ON c.copy_id = a.copy_id
           JOIN account.devices owner ON (owner.account_id, owner.id) = (c.account_id, c.creator_id)
           JOIN account.devices peer ON (peer.account_id, peer.id) = (c.account_id, a.device_id)
           WHERE a.kind = 'pair' AND p.approver = owner.id AND p.requester = peer.id AND p.context IS NULL
             AND CASE :'checkpoint'
               WHEN 'signed-out' THEN
                 (SELECT count(*) = 0 FROM account.sessions)
               WHEN 'owner-signed-in' THEN
                 (SELECT count(*) = 1 AND bool_and(device_id = owner.id) FROM account.sessions)
               WHEN 'remote-sign-out' THEN
                 (SELECT count(*) = 1 AND bool_and(device_id = owner.id) FROM account.sessions)
                 AND EXISTS (SELECT FROM sync.workspace_log WHERE copy_id = c.copy_id
                             AND device_id = owner.id AND kind = 'publish' AND counter > 1)
                 AND NOT EXISTS (SELECT FROM sync.workspace_log WHERE copy_id = c.copy_id
                                 AND device_id = peer.id AND kind = 'publish')
               WHEN 'resumed' THEN
                 (SELECT count(*) = 2 AND bool_and(device_id IN (owner.id, peer.id)) FROM account.sessions)
                 AND (SELECT count(*) = 5 FROM account.email_requests)
                 AND NOT EXISTS (SELECT FROM account.email_challenges)
                 AND (SELECT count(DISTINCT device_id) = 2 AND bool_and(entry IS NOT NULL)
                      FROM sync.workspace_log WHERE kind = 'publish' AND counter > 1)
                 AND (SELECT count(*) = 1 FROM sync.workspace_log WHERE kind = 'pair')
                 AND (SELECT count(*) = 2 AND bool_and(context IS NULL) FROM sync.pairing_attempts)
                 AND (SELECT count(*) = 0 FROM sync.pairing_messages)
               ELSE false
             END)
   END;
ROLLBACK;
SQL
}

observe_authorization() {
  local namespace=$1 checkpoint observed
  for checkpoint in initial signed-out owner-signed-in remote-sign-out; do
    while [[ -d "$work_dir" && ! -e "$work_dir/authorization-stop" ]]; do
      # A timed-out read proves nothing. Keep polling the same checkpoint until the journey ends.
      if observed="$(authorization_state "$checkpoint" "$namespace")" && [[ "$observed" == t ]]; then
        printf '%s\n' "$checkpoint" >> "$work_dir/authorization-checkpoints"
        break
      fi
      sleep 2
    done
    [[ -d "$work_dir" && ! -e "$work_dir/authorization-stop" ]] || return 1
  done
}

usage() {
  die "Usage: ${0##*/} [--windows [--ongoing | --reconnect] | --all | --ongoing | --reconnect | --quota | --authorization | --aging-small | --aging-chat | --aging-calibration | --aging-extreme | --aging-five-years | --restart | --copy-deletion | --account-deletion] sha256:<local-sync-image-id>"
}

main() {
  local journey=--sync-workspace option script failed=0 status
  local -a arguments
  local windows_step=''
  if [[ ${1:-} == --windows ]]; then
    shift
    case ${1:-} in
      --ongoing) windows_step=ongoing ;;
      --reconnect) windows_step=reconnect ;;
      sha256:*) windows_step=setup ;;
      *) usage ;;
    esac
  fi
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
    --aging-small | --aging-chat | --aging-calibration | --aging-extreme | --aging-five-years) journey="--sync-workspace-${1#--}"; shift ;;
    --restart) journey=--sync-workspace-restart; shift ;;
    --copy-deletion) journey=--sync-workspace-copy-deletion; shift ;;
    --account-deletion) journey=--sync-workspace-account-deletion; shift ;;
  esac
  [[ $# == 1 && "$1" =~ ^sha256:[0-9a-f]{64}$ ]] || usage
  if [[ -n "$windows_step" ]]; then
    [[ -n "${WSL_INTEROP:-}" ]] || die 'Windows synchronization smoke requires WSL with Windows interoperability.'
    require pwsh.exe
    require wslpath
  else
    [[ "$(uname -s)" == Darwin ]] || die 'Native synchronization smoke requires macOS.'
    require node
  fi
  require openssl
  local root namespace ca_der handoff
  root="$(cd "$stack_dir/../.." && pwd -P)"
  if [[ "$journey" == --sync-workspace-aging-extreme ]]; then
    local free_kib volume
    for volume in "$root" "${TART_HOME:-$HOME/.tart}"; do
      free_kib="$(df -Pk "$volume" | awk 'END {print $4}')"
      if ! [[ "$free_kib" =~ ^[0-9]+$ ]] || ((free_kib < 256 * 1024 * 1024)); then
        die 'Extreme load requires 256 GiB free on the checkout and Tart volumes.'
      fi
    done
  fi
  project="situate-sync-vm-$(openssl rand -hex 12)"
  disposable=1
  export SITUATE_SYNC_ACCOUNT_BYTES=134217728 SITUATE_SYNC_STAGING_BYTES=134217728
  if [[ "$journey" == --sync-workspace-aging-extreme ]]; then
    export SITUATE_SYNC_ACCOUNT_BYTES=1000000000 SITUATE_SYNC_STAGING_BYTES=1000000000
  elif [[ "$journey" == --sync-workspace-quota ]]; then
    export SITUATE_SYNC_ACCOUNT_BYTES=8388608 SITUATE_SYNC_STAGING_BYTES=8388608
  fi
  prepare_stack
  prepare_image "$1"
  make_tls_authority "$SYNC_STACK_TLS_DIR"
  owned=1
  stack_compose vm-dependencies
  start_backend
  namespace="$(read_store_namespace '')"
  ca_der="$(openssl x509 -in "$SYNC_STACK_TLS_DIR/ca.crt" -outform DER | openssl base64 -A)"
  handoff="$work_dir/native-vm-handoff.json"
  (umask 077; printf '{"apiPort":%s,"mailPort":%s,"ca":"%s","namespace":"%s"}\n' \
    "${api_url##*:}" "${mail_url##*:}" "$ca_der" "$namespace" > "$handoff")
  cd "$root"
  local native_status=0 observer=
  if [[ "$journey" == --sync-workspace-authorization || "$journey" == --sync-workspace-aging-* ]]; then
    observe_authorization "$namespace" &
    observer=$!
  fi
  if [[ -n "$windows_step" ]]; then
    local script_path
    script_path="$(wslpath -w "$root/tools/test-windows-sync.ps1")"
    [[ "$script_path" =~ ^[A-Za-z]: ]] || die 'Use a Windows checkout on a local drive.'
    pwsh.exe -NoProfile -NonInteractive -File "$script_path" -Journey "$windows_step" \
      -Revision "$(git rev-parse HEAD)" < "$handoff" || native_status=$?
  else
    SITUATE_NATIVE_EXECUTOR=vm STACK_JOURNEY="$journey" stack_run native-vm || native_status=$?
  fi
  if [[ -n "$observer" ]]; then
    : > "$work_dir/authorization-stop"
    wait "$observer" || true
    if ((native_status != 0)); then return "$native_status"; fi
    if [[ ! -f "$work_dir/authorization-checkpoints" ]] ||
      ! grep -Fxq 'remote-sign-out' "$work_dir/authorization-checkpoints"; then
      die 'Did not observe the expected sign-ins, remote sign-out and owner publication in PostgreSQL.'
    fi
    [[ "$(authorization_state resumed "$namespace")" == t ]] ||
      die 'Disposable PostgreSQL state did not match the expected publications after signing in again.'
  else
    if ((native_status >= 128)); then return "$native_status"; fi
    verify_store "$journey" "$namespace"
  fi
  printf 'Disposable PostgreSQL state verified: %s\n' "$journey"
  return "$native_status"
}

main "$@"
