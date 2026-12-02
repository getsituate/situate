#!/usr/bin/env bash
set -euo pipefail

readonly DATA_DIR=/var/lib/situate-sync
readonly MISSING_STORE='synchronization store is not initialized'
work_dir=
image=
volume=
container=

die() { printf '%s\n' "$*" >&2; exit 1; }

cleanup() {
  local status=$?
  if [[ -n "$container" ]]; then
    if (( status != 0 )); then
      docker logs "$container" >&2 || true
    fi
    docker rm -f "$container" >/dev/null || status=1
  fi
  if [[ -n "$volume" ]]; then
    docker volume rm "$volume" >/dev/null || status=1
  fi
  if [[ -n "$image" ]]; then
    docker image rm "$image" >/dev/null || status=1
  fi
  if [[ -n "$work_dir" ]]; then
    rmdir "$work_dir" || status=1
  fi
  exit "$status"
}

create_container() {
  container="$(docker create --pull=never --read-only --cap-drop=ALL \
    --security-opt no-new-privileges \
    --mount "type=volume,source=$volume,target=$DATA_DIR" \
    --publish 127.0.0.1::8080 "$image" "$@")"
  docker start "$container" >/dev/null
}

remove_container() {
  docker rm -f "$container" >/dev/null
  container=
}

require_store_refusal() {
  local attempt logs status
  create_container
  for (( attempt=0; attempt<30; attempt++ )); do
    status="$(docker inspect --format '{{.State.Status}}' "$container")"
    if [[ "$status" == exited ]]; then
      status="$(docker inspect --format '{{.State.ExitCode}}:{{.State.OOMKilled}}:{{.State.Error}}' "$container")"
      [[ "$status" == '1:false:' ]] ||
        die "Expected the service to reject an uninitialized store; got $status."
      logs="$(docker logs "$container" 2>&1)"
      grep -Fxq -- "situate-sync: cannot open store: $MISSING_STORE" <<< "$logs" ||
        die 'The service exited without reporting a missing store.'
      remove_container
      return
    fi
    sleep 1
  done
  die 'The service did not exit on an uninitialized store.'
}

http_ok() {
  local status
  status="$(curl --disable --silent --noproxy '*' --max-time 2 --output /dev/null \
    --write-out '%{http_code}' "http://$1/$2")" && [[ "$status" == 200 ]]
}

require_ready() {
  local address attempt state
  create_container "$@"
  address="$(docker port "$container" 8080/tcp)"
  [[ "$address" =~ ^127\.0\.0\.1:[0-9]+$ ]] || die 'Missing loopback port.'
  for (( attempt=0; attempt<30; attempt++ )); do
    state="$(docker inspect --format '{{.State.Status}}' "$container")"
    [[ "$state" == running ]] || die "The service stopped: $state."
    if http_ok "$address" healthz && http_ok "$address" readyz; then
      remove_container
      return
    fi
    sleep 1
  done
  die 'The service did not return HTTP 200 on /healthz and /readyz.'
}

main() {
  if [[ "${1:-}" == --help ]]; then
    printf 'Usage: %s\nBuild the sync image and check startup and store reuse with a disposable Docker volume.\n' "${0##*/}"
    return
  fi
  [[ $# == 0 ]] || die "Usage: ${0##*/}"
  command -v docker >/dev/null || die 'Docker is required.'
  command -v curl >/dev/null || die 'curl is required.'
  command -v grep >/dev/null || die 'grep is required.'

  local context tag
  context="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
  trap cleanup EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
  trap 'exit 129' HUP
  work_dir="$(mktemp -d "${TMPDIR:-/tmp}/situate-sync.XXXXXXXX")"
  tag="situate-sync-smoke:${work_dir##*.}"
  docker build --tag "$tag" "$context"
  image="$tag"
  volume="$(docker volume create)"

  require_store_refusal
  require_ready --initialize
  require_ready

  printf '%s\n' 'Sync startup and store reuse passed.'
}

main "$@"
