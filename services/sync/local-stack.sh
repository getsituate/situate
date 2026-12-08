#!/usr/bin/env bash
set -euo pipefail

# shellcheck source=stack-common.sh
source "$(dirname "${BASH_SOURCE[0]}")/stack-common.sh"

main() {
  local usage="Usage: ${0##*/} [--disposable] --project <worktree-unique slug> --ready-file <new path>
       ${0##*/} --project <existing slug> <--migrate-v1-to-v2|--migrate-v2-to-v3|--migrate-v3-to-v4|--migrate-v4-to-v5|--migrate-v5-to-v6|--migrate-v6-to-v7|--migrate-v7-to-v8|--migrate-v8-to-v9|--migrate-v9-to-v10|--migrate-v10-to-v11|--migrate-v11-to-v12|--migrate-v12-to-v13|--migrate-v13-to-v14|--migrate-v14-to-v15>"
  local ready_file='' ready_dir ca_der namespace migrate=''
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
      --migrate-v1-to-v2|--migrate-v2-to-v3|--migrate-v3-to-v4|--migrate-v4-to-v5|--migrate-v5-to-v6|--migrate-v6-to-v7|--migrate-v7-to-v8|--migrate-v8-to-v9|--migrate-v9-to-v10|--migrate-v10-to-v11|--migrate-v11-to-v12|--migrate-v12-to-v13|--migrate-v13-to-v14|--migrate-v14-to-v15)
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
  if [[ -n "$migrate" ]]; then
    [[ -z "$ready_file" && "$disposable" == 0 ]] || die "$usage"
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
  prepare_image ''
  start_stack
  namespace="$(read_store_namespace)"
  ca_der="$(openssl x509 -in "$SYNC_STACK_TLS_DIR/ca.crt" -outform DER | openssl base64 -A)"
  printf '%s\n' "$api_url" "$mail_url" "$ca_der" "$namespace" > "$ready_tmp"
  python3 -c 'import os, sys; os.link(sys.argv[1], sys.argv[2])' "$ready_tmp" "$ready_file"
  rm -f -- "$ready_tmp"
  ready_tmp=
  while true; do
    sleep 1
    assert_running
  done
}

main "$@"
