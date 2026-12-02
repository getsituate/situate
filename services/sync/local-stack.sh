#!/usr/bin/env bash
set -euo pipefail

# shellcheck source=stack-common.sh
source "$(dirname "${BASH_SOURCE[0]}")/stack-common.sh"

main() {
  local usage="Usage: ${0##*/} --project <worktree-unique slug> --ready-file <new path>"
  local ready_file='' ready_dir
  if [[ $# == 1 && "$1" == --help ]]; then printf '%s\n' "$usage"; return; fi
  while (( $# )); do
    [[ $# -ge 2 && -n "$2" ]] || die "$usage"
    case "$1" in
      --project) [[ -z "$project" ]] || die "$usage"; project="$2" ;;
      --ready-file) [[ -z "$ready_file" ]] || die "$usage"; ready_file="$2" ;;
      *) die "$usage" ;;
    esac
    shift 2
  done
  [[ -n "$project" && -n "$ready_file" ]] || die "$usage"
  [[ ! -e "$ready_file" && ! -L "$ready_file" ]] || die 'The readiness file already exists.'
  ready_dir="$(dirname -- "$ready_file")"
  [[ -d "$ready_dir" && -w "$ready_dir" ]] || die 'The readiness file needs a writable parent directory.'
  prepare_stack
  ready_tmp="$(mktemp "$ready_dir/.situate-sync.XXXXXXXX")"
  prepare_image ''
  start_stack
  printf '%s\n%s\n' "$api_url" "$mail_url" > "$ready_tmp"
  python3 -c 'import os, sys; os.link(sys.argv[1], sys.argv[2])' "$ready_tmp" "$ready_file"
  rm -f -- "$ready_tmp"
  ready_tmp=
  while true; do
    sleep 1
    assert_running
  done
}

main "$@"
