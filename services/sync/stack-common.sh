#!/usr/bin/env bash
set -euo pipefail

stack_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
readonly stack_dir
readonly run_label=org.getsituate.sync.run
readonly volume_label=org.getsituate.sync.volume-owner
project='' lock_dir='' work_dir='' ready_tmp='' child='' endpoint='' image_tag=''
owned=0 disposable=0

die() { printf '%s\n' "$*" >&2; exit 1; }
require() { command -v "$1" >/dev/null || die "Missing command: $1"; }

docker_local() { docker --host "$endpoint" "$@"; }
compose() {
  "${compose_command[@]}" "$@"
}

select_local_docker() {
  local context variable
  if [[ -n "${DOCKER_HOST:-}" && ! "$DOCKER_HOST" =~ ^unix:///[^[:cntrl:]]+$ ]]; then
    die 'The synchronization stack requires a local Docker Unix socket.'
  fi
  context="${DOCKER_CONTEXT:-$(docker context show)}"
  if [[ "$context" == default && -n "${DOCKER_HOST:-}" ]]; then
    endpoint="$DOCKER_HOST"
  else
    endpoint="$(docker context inspect --format '{{.Endpoints.docker.Host}}' "$context")"
  fi
  [[ "$endpoint" =~ ^unix:///[^[:cntrl:]]+$ ]] ||
    die 'The synchronization stack requires a local Docker Unix socket.'
  unset DOCKER_CONTEXT DOCKER_HOST DOCKER_TLS DOCKER_TLS_VERIFY DOCKER_CERT_PATH \
    DOCKER_DEFAULT_PLATFORM BUILDX_BUILDER BUILDKIT_HOST
  for variable in ${!COMPOSE_@}; do unset "$variable"; done
  export DOCKER_BUILDKIT=1
  docker_local compose version >/dev/null
  compose_command=(docker --host "$endpoint" compose --env-file /dev/null
    --project-directory "$stack_dir" --file "$stack_dir/compose.yaml" --project-name "$project")
}

stack_run() {
  python3 "$stack_dir/docker-command.py" 0 "$@" &
  child=$!
  local status=0
  wait "$child" || status=$?
  child=
  return "$status"
}

before_deadline() { python3 "$stack_dir/docker-command.py" "$@"; }

cleanup_docker() { before_deadline "$cleanup_deadline" docker --host "$endpoint" "$@"; }

stack_cleanup() {
  local status=$? ids id volume_owner attempt child_status=0 cleanup_deadline
  trap '' INT TERM HUP
  # Reserve time for an in-flight readiness probe within the caller's five-second grace period.
  cleanup_deadline="$(python3 -c 'import time; print(time.monotonic() + 3.0)')"
  if [[ -n "$child" ]]; then
    kill -TERM "$child" 2>/dev/null || true
    for (( attempt=0; attempt<5; attempt++ )); do
      kill -0 "$child" 2>/dev/null || break
      sleep 0.1
    done
    if kill -KILL "$child" 2>/dev/null; then status=1; fi
    wait "$child" 2>/dev/null || child_status=$?
    if (( child_status == 125 )); then status=1; fi
  fi
  if (( owned )); then
    if ids="$(cleanup_docker ps -aq --filter "label=com.docker.compose.project=$project" \
      --filter "label=$run_label=$SYNC_STACK_RUN")"; then
      if [[ -n "$ids" ]]; then
        local containers=()
        while IFS= read -r id; do containers+=("$id"); done <<< "$ids"
        if (( status != 0 && status < 128 )); then
          for id in "${containers[@]}"; do cleanup_docker logs --tail 30 "$id" >&2 || true; done
        fi
        cleanup_docker stop --time 1 "${containers[@]}" >/dev/null || status=1
        cleanup_docker rm -f "${containers[@]}" >/dev/null || status=1
      fi
    else
      status=1
    fi
    if ids="$(cleanup_docker network ls -q --filter "label=com.docker.compose.project=$project" \
      --filter "label=$run_label=$SYNC_STACK_RUN")"; then
      while IFS= read -r id; do
        [[ -z "$id" ]] || cleanup_docker network rm "$id" >/dev/null || status=1
      done <<< "$ids"
    else
      status=1
    fi
    if (( disposable )); then
      if volume_owner="$(existing_volume_owner cleanup_docker)"; then
        if [[ "$volume_owner" == "$project/$SYNC_STACK_VOLUME_OWNER" ]]; then
          cleanup_docker volume rm "${project}_pgdata" >/dev/null || status=1
        fi
      else
        status=1
      fi
    fi
  fi
  if [[ -n "$image_tag" ]]; then
    if ids="$(cleanup_docker image ls --quiet --filter "reference=$image_tag")"; then
      [[ -z "$ids" ]] || cleanup_docker image rm "$image_tag" >/dev/null || status=1
    else
      status=1
    fi
  fi
  if [[ -n "$ready_tmp" ]]; then rm -f -- "$ready_tmp" || status=1; fi
  if [[ -n "$work_dir" ]]; then rm -rf -- "$work_dir" || status=1; fi
  if [[ -n "$lock_dir" ]]; then rmdir "$lock_dir" || status=1; fi
  exit "$status"
}

existing_volume_owner() {
  "$1" volume ls --filter "name=^${project}_pgdata\$" \
    --format "{{.Label \"com.docker.compose.project\"}}/{{.Label \"$volume_label\"}}"
}

prepare_stack() {
  local lock existing
  [[ "$project" =~ ^[a-z0-9][a-z0-9_-]{0,62}$ ]] || die 'Invalid Compose project name.'
  require docker
  require openssl
  require curl
  require python3
  umask 077
  trap stack_cleanup EXIT
  if (( disposable )); then
    trap 'exit 130' INT
    trap 'exit 143' TERM
  else
    trap 'exit 0' INT TERM
  fi
  trap 'exit 1' HUP
  select_local_docker
  lock="/tmp/situate-sync-$project.lock"
  mkdir "$lock" || die "Cannot acquire the synchronization project lock: $lock"
  lock_dir="$lock"
  SYNC_STACK_RUN="$(openssl rand -hex 16)"
  SYNC_STACK_CODE_KEY="$(openssl rand -hex 32)"
  if (( disposable )); then
    SYNC_STACK_VOLUME_OWNER="$SYNC_STACK_RUN"
  else
    SYNC_STACK_VOLUME_OWNER="$(printf '%s' "$stack_dir" | openssl dgst -sha256 -r)"
    SYNC_STACK_VOLUME_OWNER="${SYNC_STACK_VOLUME_OWNER%% *}"
  fi
  export SYNC_STACK_RUN SYNC_STACK_CODE_KEY SYNC_STACK_VOLUME_OWNER
  export SYNC_STACK_INITIALIZE=''
  existing="$(docker_local ps -aq --filter "label=com.docker.compose.project=$project")"
  [[ -z "$existing" ]] || die "Compose project already has containers: $project"
  existing="$(docker_local network ls -q --filter "name=^${project}_default\$")"
  [[ -z "$existing" ]] || die "Compose project network already exists: $project"
  existing="$(existing_volume_owner docker_local)"
  [[ -z "$existing" || ( "$disposable" == 0 && "$existing" == "$project/$SYNC_STACK_VOLUME_OWNER" ) ]] ||
    die "Compose project volume belongs to another stack: $project"
}

prepare_image() {
  local supplied="$1" image_id
  if [[ -n "$supplied" ]]; then
    image_id="$(docker_local image inspect --format '{{.Id}}' "$supplied")"
    [[ "$image_id" == "$supplied" ]] || die 'The requested local image is not available.'
    export SYNC_STACK_IMAGE="$supplied"
    return
  fi
  image_tag="situate-sync-stack:$SYNC_STACK_RUN"
  stack_run docker --host "$endpoint" build --provenance=false --sbom=false --tag "$image_tag" "$stack_dir"
  if (( disposable )); then
    image_id="$(docker_local image inspect --format '{{.Id}}' "$image_tag")"
    work_dir="$(mktemp -d "${TMPDIR:-/tmp}/situate-sync.XXXXXXXX")"
    stack_run docker --host "$endpoint" image save --output "$work_dir/image.tar" "$image_tag"
    docker_local image rm "$image_tag" >/dev/null
    stack_run docker --host "$endpoint" image load --input "$work_dir/image.tar"
    [[ "$(docker_local image inspect --format '{{.Id}}' "$image_tag")" == "$image_id" ]] ||
      die 'The reloaded image does not match the built image.'
  fi
  export SYNC_STACK_IMAGE="$image_tag"
}

probe_compose() {
  local deadline
  deadline="$(python3 -c 'import time; print(time.monotonic() + 1.5)')"
  before_deadline "$deadline" "${compose_command[@]}" "$@"
}

assert_running() {
  local services service
  services="$(probe_compose ps --status running --services)"
  for service in sync postgres mailpit; do
    grep -Fxq -- "$service" <<< "$services" || die "Synchronization stack service stopped: $service"
  done
}

loopback_url() {
  local address
  address="$(probe_compose port "$@")"
  [[ "$address" =~ ^127\.0\.0\.1:[1-9][0-9]{0,4}$ ]] || die 'Missing loopback port.'
  printf 'http://%s\n' "$address"
}

http() { curl --disable --silent --show-error --noproxy '*' --max-time 2 "$@"; }

wait_ready() {
  local attempt api_status mail_status
  api_url="$(loopback_url sync 8080)"
  mail_url="$(loopback_url mailpit 8025)"
  for (( attempt=0; attempt<60; attempt++ )); do
    assert_running
    api_status="$(http --max-time 1.5 --output /dev/null --write-out '%{http_code}' "$api_url/readyz" 2>/dev/null)" || api_status=
    mail_status="$(http --max-time 1.5 --output /dev/null --write-out '%{http_code}' "$mail_url/readyz" 2>/dev/null)" || mail_status=
    if [[ "$api_status" == 200 && "$mail_status" == 200 ]]; then return; fi
    sleep 0.5
  done
  die 'Synchronization API or Mailpit did not become ready.'
}

start_dependencies() {
  owned=1
  stack_run "${compose_command[@]}" up --detach --no-build --wait --wait-timeout 60 postgres mailpit
}

start_backend() {
  local initialized
  initialized="$(probe_compose exec -T postgres psql -X -U situate -d situate -Atqc \
    "SELECT to_regclass('public.store_format') IS NOT NULL")"
  case "$initialized" in
    f) export SYNC_STACK_INITIALIZE=--initialize ;;
    t) export SYNC_STACK_INITIALIZE='' ;;
    *) die 'Could not determine whether the synchronization store exists.' ;;
  esac
  # Only the backend can decide whether an empty or existing store is safe to open.
  stack_run "${compose_command[@]}" up --detach --no-build --no-deps --force-recreate --timeout 1 sync
  wait_ready
}

start_stack() {
  start_dependencies
  start_backend
}
