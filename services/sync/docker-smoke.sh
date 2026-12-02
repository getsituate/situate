#!/usr/bin/env bash
set -euo pipefail

readonly DATA_DIR=/var/lib/situate-sync
readonly MISSING_STORE='synchronization store is not initialized'
work_dir=
image=
built_tag=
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
  if [[ -n "$built_tag" ]]; then
    docker image rm "$built_tag" >/dev/null || status=1
  fi
  if [[ -n "$work_dir" ]]; then
    rm -f -- "$work_dir/image.tar" || status=1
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
  local usage="Usage: ${0##*/} [--image sha256:<local-image-id>]"
  if [[ $# == 1 && "$1" == --help ]]; then
    printf '%s\nCheck startup and store reuse with a disposable Docker volume. Build, save and reload the image unless a local image ID is supplied.\n' "$usage"
    return
  fi
  if [[ $# != 0 ]]; then
    [[ $# == 2 && "$1" == --image && "$2" =~ ^sha256:[0-9a-f]{64}$ ]] || die "$usage"
    image="$2"
  fi
  command -v docker >/dev/null || die 'Docker is required.'
  command -v curl >/dev/null || die 'curl is required.'
  command -v grep >/dev/null || die 'grep is required.'

  trap cleanup EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
  trap 'exit 129' HUP
  if [[ -z "$image" ]]; then
    local context tag
    context="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
    work_dir="$(mktemp -d "${TMPDIR:-/tmp}/situate-sync.XXXXXXXX")"
    tag="situate-sync-smoke:${work_dir##*.}"
    docker build --provenance=false --sbom=false --tag "$tag" "$context"
    built_tag="$tag"
    image="$(docker image inspect --format '{{.Id}}' "$built_tag")"
    docker image save --output "$work_dir/image.tar" "$built_tag"
    docker image rm "$built_tag" >/dev/null
    docker image load --input "$work_dir/image.tar"
    [[ "$(docker image inspect --format '{{.Id}}' "$built_tag")" == "$image" ]] ||
      die 'The reloaded image does not match the built image.'
  fi
  [[ "$(docker image inspect --format '{{.Id}}' "$image")" == "$image" ]] ||
    die 'The requested local image is not available.'
  volume="$(docker volume create)"

  require_store_refusal
  require_ready --initialize
  require_ready

  printf '%s\n' 'Sync startup and store reuse passed.'
}

main "$@"
