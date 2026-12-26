#!/usr/bin/env bash
set -euo pipefail

# shellcheck source=stack-common.sh
source "$(dirname "${BASH_SOURCE[0]}")/stack-common.sh"

follow_sync_logs() {
  local container deadline
  deadline="$(python3 -c 'import time; print(time.monotonic() + 1.5)')"
  if ! container="$(before_deadline "$deadline" backend-id)" || [[ ! "$container" =~ ^[0-9a-f]{64}$ ]]; then
    printf '%s\n' 'Could not find the backend container to follow its logs.' >&2
    return
  fi
  STACK_ENDPOINT="$endpoint" STACK_PROJECT="$project" STACK_WORK="$work_dir" STACK_CONTAINER="$container" \
    python3 "$stack_dir/docker-command.py" 0 follow &
  log_child=$!
}

check_services() {
  local deadline states service state seen='' stopped=''
  deadline="$(python3 -c 'import time; print(time.monotonic() + 1.5)')" || return 1
  # Only an explicit exit in this run warrants cleanup. A failed query can still print rows.
  states="$(before_deadline "$deadline" states 2>/dev/null)" || return 1
  while read -r service state; do
    [[ "$service" =~ ^(backend|postgres|mailpit)$ && "$seen" != *"/$service/"* ]] || return 1
    seen+="/$service/"
    case "$state" in
      running) ;;
      exited|dead) stopped="$service" ;;
      *) return 1 ;;
    esac
  done <<< "$states"
  [[ "$seen" == */backend/* && "$seen" == */postgres/* && "$seen" == */mailpit/* ]] || return 1
  [[ -z "$stopped" ]] || service_stopped "$stopped"
}

main() {
  local usage="Usage: ${0##*/} [--disposable|--reset-database] [--debug-logs] --project <worktree-unique slug> --ready-file <new path>"
  local ready_file='' ready_dir ca_der namespace debug_logs=0 reset_database=0
  local smtp_file="${SITUATE_SYNC_LOCAL_SMTP_FILE:-}"
  local admin_target="${SITUATE_DEV_ADMIN_TARGET:-}" admin_token=''
  unset SITUATE_SYNC_LOCAL_SMTP_FILE SITUATE_DEV_ADMIN_TARGET
  [[ -z "$admin_target" || -z "$smtp_file" ]] || die 'The local admin portal requires Mailpit.'
  if [[ $# == 1 && "$1" == --help ]]; then printf '%s\n' "$usage"; return; fi
  while (( $# )); do
    case "$1" in
      --disposable)
        (( ! disposable )) || die "$usage"
        disposable=1
        shift
        continue ;;
      --reset-database)
        (( ! reset_database )) || die "$usage"
        reset_database=1
        shift
        continue ;;
      --debug-logs)
        (( ! debug_logs )) || die "$usage"
        debug_logs=1
        shift
        continue ;;
    esac
    [[ $# -ge 2 && -n "$2" ]] || die "$usage"
    case "$1" in
      --project) [[ -z "$project" ]] || die "$usage"; project="$2" ;;
      --ready-file) [[ -z "$ready_file" ]] || die "$usage"; ready_file="$2" ;;
      *) die "$usage" ;;
    esac
    shift 2
  done
  [[ -n "$project" ]] || die "$usage"
  (( ! disposable || ! reset_database )) || die "$usage"
  [[ -n "$ready_file" ]] || die "$usage"
  [[ ! -e "$ready_file" && ! -L "$ready_file" ]] || die 'The readiness file already exists.'
  ready_dir="$(dirname -- "$ready_file")"
  [[ -d "$ready_dir" && -w "$ready_dir" ]] || die 'The readiness file needs a writable parent directory.'
  prepare_stack supervisor
  if [[ -n "$smtp_file" ]]; then stage_smtp_config "$smtp_file"; fi
  ready_tmp="$(mktemp "$ready_dir/.situate-sync.XXXXXXXX")"
  prepare_image ''
  make_tls_authority "$SYNC_STACK_TLS_DIR"
  # Never take over resources that appeared while the image was building.
  local previous_owner="$project_volume_owner"
  check_idle_project
  [[ "$previous_owner" == "$project_volume_owner" ]] || die 'The project volume changed during the build.'
  if (( reset_database )) && [[ -n "$project_volume_owner" ]]; then
    docker_local volume rm "${project}_pgdata" >/dev/null
    printf '%s\n' 'Deleted the previous backend database.'
  fi
  if (( debug_logs )); then export SITUATE_BACKEND_LOG_LEVEL=debug; fi
  start_dependencies
  if [[ -n "$admin_target" ]]; then admin_token="$(openssl rand -hex 32)"; fi
  start_backend "$admin_token"
  namespace="$(read_store_namespace "${SITUATE_DEV_DBGATE_TARGET:-}")"
  if (( debug_logs )); then follow_sync_logs; fi
  ca_der="$(openssl x509 -in "$SYNC_STACK_TLS_DIR/ca.crt" -outform DER | openssl base64 -A)"
  if [[ -n "$admin_target" ]]; then
    (set -C; printf '%s\n' "$api_url" "$mail_url" "$ca_der" "$admin_token" > "$admin_target")
  fi
  printf '%s\n' "$api_url" "$mail_url" "$ca_der" "$namespace" > "$ready_tmp"
  python3 -c 'import os, sys; os.link(sys.argv[1], sys.argv[2])' "$ready_tmp" "$ready_file"
  rm -f -- "$ready_tmp"
  ready_tmp=
  local warned=0
  while true; do
    sleep 1
    if check_services; then
      if (( warned )); then printf '%s\n' 'All backend services are running.' >&2; fi
      warned=0
    elif (( ! warned )); then
      printf '%s\n' 'Could not verify the backend services in Docker. Retrying without stopping them.' >&2
      warned=1
    fi
    if [[ -n "$log_child" ]] && ! kill -0 "$log_child" 2>/dev/null; then
      wait "$log_child" || true
      log_child=
      printf '%s\n' 'Could not continue following the backend logs.' >&2
    fi
  done
}

main "$@"
