#!/usr/bin/env bash
set -euo pipefail

# shellcheck source=stack-common.sh
source "$(dirname "${BASH_SOURCE[0]}")/stack-common.sh"

follow_sync_logs() {
  local container deadline
  deadline="$(python3 -c 'import time; print(time.monotonic() + 1.5)')"
  if ! container="$(before_deadline "$deadline" docker --host "$endpoint" ps --quiet --no-trunc \
    --filter "label=com.docker.compose.project=$project" --filter "label=$run_label=$SYNC_STACK_RUN" \
    --filter 'label=com.docker.compose.service=backend')" || [[ ! "$container" =~ ^[0-9a-f]{64}$ ]]; then
    printf '%s\n' 'Could not find the backend container to follow its logs.' >&2
    return
  fi
  python3 "$stack_dir/docker-command.py" 0 docker --host "$endpoint" logs --follow "$container" &
  log_child=$!
}

main() {
  local usage="Usage: ${0##*/} [--disposable|--reuse-image] [--debug-logs] --project <worktree-unique slug> --ready-file <new path>
       ${0##*/} --project <existing slug> <--migrate-v1-to-v2|--migrate-v2-to-v3|--migrate-v3-to-v4|--migrate-v4-to-v5|--migrate-v5-to-v6|--migrate-v6-to-v7|--migrate-v7-to-v8|--migrate-v8-to-v9|--migrate-v9-to-v10|--migrate-v10-to-v11|--migrate-v11-to-v12|--migrate-v12-to-v13|--migrate-v13-to-v14|--migrate-v14-to-v15|--migrate-v15-to-v16>"
  local ready_file='' ready_dir ca_der namespace migrate='' debug_logs=0 reuse_image=0
  local cache_tag cache_owner cached metadata image_id remember_image=0
  local smtp_file="${SITUATE_SYNC_LOCAL_SMTP_FILE:-}"
  unset SITUATE_SYNC_LOCAL_SMTP_FILE
  if [[ $# == 1 && "$1" == --help ]]; then printf '%s\n' "$usage"; return; fi
  while (( $# )); do
    case "$1" in
      --disposable)
        (( ! disposable )) || die "$usage"
        disposable=1
        shift
        continue ;;
      --reuse-image)
        (( ! reuse_image )) || die "$usage"
        reuse_image=1
        shift
        continue ;;
      --debug-logs)
        (( ! debug_logs )) || die "$usage"
        debug_logs=1
        shift
        continue ;;
      --migrate-v1-to-v2|--migrate-v2-to-v3|--migrate-v3-to-v4|--migrate-v4-to-v5|--migrate-v5-to-v6|--migrate-v6-to-v7|--migrate-v7-to-v8|--migrate-v8-to-v9|--migrate-v9-to-v10|--migrate-v10-to-v11|--migrate-v11-to-v12|--migrate-v12-to-v13|--migrate-v13-to-v14|--migrate-v14-to-v15|--migrate-v15-to-v16)
        [[ -z "$migrate" ]] || die "$usage"
        migrate="$1"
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
  (( ! disposable || ! reuse_image )) || die "$usage"
  if [[ -n "$migrate" ]]; then
    [[ -z "$ready_file" && "$disposable" == 0 && "$debug_logs" == 0 && "$reuse_image" == 0 ]] || die "$usage"
    prepare_stack
    trap 'exit 130' INT
    trap 'exit 143' TERM
    [[ "$(existing_volume_owner docker_local)" == "$project/$SYNC_STACK_VOLUME_OWNER" ]] ||
      die 'No PostgreSQL volume found for this project in this worktree.'
    prepare_image ''
    migrate_store "$migrate"
    return
  fi
  [[ -n "$ready_file" ]] || die "$usage"
  [[ ! -e "$ready_file" && ! -L "$ready_file" ]] || die 'The readiness file already exists.'
  ready_dir="$(dirname -- "$ready_file")"
  [[ -d "$ready_dir" && -w "$ready_dir" ]] || die 'The readiness file needs a writable parent directory.'
  prepare_stack supervisor
  if [[ -n "$smtp_file" ]]; then stage_smtp_config "$smtp_file"; fi
  ready_tmp="$(mktemp "$ready_dir/.situate-sync.XXXXXXXX")"
  if (( reuse_image )); then
    cache_tag="situate-backend-dev:$project"
    cache_owner="$project/$SYNC_STACK_VOLUME_OWNER"
    cached="$(docker_local image ls --quiet --filter "reference=$cache_tag")"
    if [[ -z "$cached" ]]; then
      prepare_image '' 0 "$cache_owner"
      remember_image=1
    else
      metadata="$(docker_local image inspect --format "{{.Id}} {{index .Config.Labels \"$image_label\"}}" "$cache_tag")"
      image_id="${metadata%% *}"
      [[ "$image_id" =~ ^sha256:[0-9a-f]{64}$ && "$metadata" == "$image_id $cache_owner" ]] ||
        die 'The cached synchronization image belongs to another stack.'
      prepare_image "$image_id"
    fi
  else
    prepare_image ''
  fi
  if (( debug_logs )); then export SITUATE_BACKEND_LOG_LEVEL=debug; fi
  start_stack
  namespace="$(read_store_namespace)"
  if (( remember_image )); then
    cached="$(docker_local image ls --quiet --filter "reference=$cache_tag")"
    [[ -z "$cached" ]] || die 'The synchronization image reference appeared during startup.'
    docker_local image tag "$SYNC_STACK_IMAGE" "$cache_tag"
  fi
  if (( debug_logs )); then follow_sync_logs; fi
  ca_der="$(openssl x509 -in "$SYNC_STACK_TLS_DIR/ca.crt" -outform DER | openssl base64 -A)"
  printf '%s\n' "$api_url" "$mail_url" "$ca_der" "$namespace" > "$ready_tmp"
  python3 -c 'import os, sys; os.link(sys.argv[1], sys.argv[2])' "$ready_tmp" "$ready_file"
  rm -f -- "$ready_tmp"
  ready_tmp=
  while true; do
    sleep 1
    assert_running
    if [[ -n "$log_child" ]] && ! kill -0 "$log_child" 2>/dev/null; then
      wait "$log_child" || true
      log_child=
      printf '%s\n' 'Could not continue following the backend logs.' >&2
    fi
  done
}

main "$@"
