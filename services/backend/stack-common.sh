#!/usr/bin/env bash
set -euo pipefail
set +x

stack_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
readonly stack_dir
readonly run_label=org.getsituate.sync.run
readonly volume_label=org.getsituate.sync.volume-owner
project='' lock_dir='' work_dir='' ready_tmp='' child='' log_child='' endpoint='' image_tag=''
owned=0 disposable=0 stop_requested=0
readonly proxy_names=(HTTP_PROXY http_proxy HTTPS_PROXY https_proxy FTP_PROXY ftp_proxy
  NO_PROXY no_proxy ALL_PROXY all_proxy)

die() { printf '%s\n' "$*" >&2; exit 1; }
require() { command -v "$1" >/dev/null || die "Missing command: $1"; }

docker_local() { docker --host "$endpoint" "$@"; }
compose() {
  SYNC_STACK_CODE_KEY="$code_key" SYNC_STACK_DB_PASSWORD="$db_password" "${compose_command[@]}" "$@"
}

select_local_docker() {
  local context variable server_version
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
  server_version="$(docker_local version --format '{{.Server.Version}}')"
  # Older engines can expose loopback-published ports to peers on the same network segment.
  [[ "$server_version" =~ ^([1-9][0-9]{0,2})\.[0-9]+\.[0-9]+(\+[[:alnum:].-]+)?$ && "${BASH_REMATCH[1]}" -ge 28 ]] ||
    die 'The synchronization stack requires Docker Engine 28 or newer.'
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

stack_compose() {
  SYNC_STACK_CODE_KEY="$code_key" SYNC_STACK_DB_PASSWORD="$db_password" stack_run "${compose_command[@]}" "$@"
}

before_deadline() { python3 "$stack_dir/docker-command.py" "$@"; }

cleanup_docker() { before_deadline "$cleanup_deadline" docker --host "$endpoint" "$@"; }

stack_cleanup() {
  local status=$? ids id volume_owner attempt pid child_status cleanup_deadline cleanup_seconds=3
  trap '' INT TERM HUP
  # The dev terminal supervises retained stacks. Disposable tests also remove a volume.
  if (( disposable && status == 0 )); then cleanup_seconds=15; fi
  cleanup_deadline="$(python3 -c 'import sys, time; print(time.monotonic() + int(sys.argv[1]))' "$cleanup_seconds")"
  for pid in "$child" "$log_child"; do
    [[ -n "$pid" ]] || continue
    kill -TERM "$pid" 2>/dev/null || true
    for (( attempt=0; attempt<5; attempt++ )); do
      kill -0 "$pid" 2>/dev/null || break
      sleep 0.1
    done
    if kill -KILL "$pid" 2>/dev/null; then status=1; fi
    child_status=0
    wait "$pid" 2>/dev/null || child_status=$?
    if (( child_status == 125 )); then status=1; fi
  done
  if (( stop_requested && ! owned )); then status=1; fi
  if (( owned )); then
    if ids="$(cleanup_docker ps -aq --filter "label=com.docker.compose.project=$project" \
      --filter "label=$run_label=$SYNC_STACK_RUN")"; then
      if [[ -n "$ids" ]]; then
        local containers=()
        while IFS= read -r id; do containers+=("$id"); done <<< "$ids"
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
        case "$volume_owner" in
          '') ;;
          "$project/$SYNC_STACK_VOLUME_OWNER")
            cleanup_docker volume rm "${project}_pgdata" >/dev/null || status=1 ;;
          *) status=1 ;;
        esac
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

project_containers() {
  docker_local ps -aq --no-trunc --filter "label=com.docker.compose.project=$project"
}

project_network() {
  docker_local network ls -q --no-trunc --filter "name=^${project}_default\$"
}

remove_stopped_run() {
  local ids="$1" network="$2" id info run service state name mode mount directory
  local previous='' postgres='' services='' attached members containers=()
  local format='{{index .Config.Labels "org.getsituate.sync.run"}} {{index .Config.Labels "com.docker.compose.service"}}'
  format+=' {{.State.Status}} {{.Name}} {{.HostConfig.NetworkMode}}'
  format+=' volumes:{{range .Mounts}}{{if eq .Type "volume"}}{{.Name}}:{{.Destination}}{{end}}{{end}}'
  format+=' {{index .Config.Labels "com.docker.compose.project.working_dir"}}'
  local network_format='{{.Name}} {{index .Labels "com.docker.compose.project"}} {{index .Labels "com.docker.compose.network"}} {{index .Labels "org.getsituate.sync.run"}} {{len .Containers}}'

  [[ "$network" =~ ^[0-9a-f]{64}$ ]] || die "Cannot verify the Compose project network: $project"
  while IFS= read -r id; do
    [[ "$id" =~ ^[0-9a-f]{64}$ ]] || die "Invalid Compose project container ID: $project"
    info="$(docker_local container inspect --format "$format" "$id")"
    IFS=' ' read -r run service state name mode mount directory <<< "$info"
    [[ "$run" =~ ^[0-9a-f]{32}$ && "$run" == "${previous:-$run}" &&
       "$service" =~ ^(backend|postgres|mailpit)$ && "$services" != *"/$service/"* &&
       "$state" == exited && "$name" == "/$project-$service-1" && "$mode" == "${project}_default" &&
       "$directory" == "$stack_dir" && "$info" != *$'\n'* ]] ||
      die "Compose project has active or unrecognized containers: $project"
    previous="$run"
    services+="/$service/"
    if [[ "$service" == postgres ]]; then
      [[ "$mount" == "volumes:${project}_pgdata:/var/lib/postgresql/data" ]] ||
        die "Unexpected PostgreSQL data volume: $project"
      postgres="$id"
    else
      [[ "$mount" == volumes: ]] || die "Unexpected Compose project volume: $project"
    fi
    containers+=("$id")
  done <<< "$ids"

  attached="$(docker_local ps -aq --no-trunc --filter "volume=${project}_pgdata")"
  [[ "$attached" == "$postgres" ]] || die "Unexpected Compose project volume attachment: $project"
  members="$(docker_local ps -aq --no-trunc --filter "network=$network")"
  while IFS= read -r id; do
    [[ -z "$id" || ( "$id" =~ ^[0-9a-f]{64}$ && "$ids" == *"$id"* ) ]] ||
      die "Unexpected Compose project network attachment: $project"
  done <<< "$members"
  info="$(docker_local network inspect --format "$network_format" "$network")"
  [[ "$info" == "${project}_default $project default $previous 0" ]] ||
    die "Cannot verify an unused Compose project network: $project"

  # Full IDs and non-forced removal protect replacements and containers that restarted.
  docker_local rm "${containers[@]}" >/dev/null
  docker_local network rm "$network" >/dev/null
  printf '%s\n' 'Removed stopped backend containers and their unused network.'
}

check_idle_project() {
  local existing network
  project_volume_owner="$(existing_volume_owner docker_local)"
  if [[ -n "$project_volume_owner" ]]; then
    [[ "$disposable" == 0 && "$project_volume_owner" == "$project/$SYNC_STACK_VOLUME_OWNER" ]] ||
      die "Compose project volume belongs to another stack: $project"
  fi
  existing="$(project_containers)"
  network="$(project_network)"
  if [[ "${1:-}" == supervisor && -n "$existing" && -n "$project_volume_owner" ]]; then
    remove_stopped_run "$existing" "$network"
    existing="$(project_containers)"
    network="$(project_network)"
    local owner
    owner="$(existing_volume_owner docker_local)"
    [[ "$owner" == "$project_volume_owner" ]] || die 'The project volume changed during cleanup.'
  fi
  [[ -z "$existing" ]] || die "Compose project already has containers: $project"
  [[ -z "$network" ]] || die "Compose project network already exists: $project"
  if [[ -n "$project_volume_owner" ]]; then
    existing="$(docker_local ps -aq --filter "volume=${project}_pgdata")"
    [[ -z "$existing" ]] || die "Compose project volume is already attached to a container: $project"
  fi
}

prepare_stack() {
  local lock supervisor="${1:-}"
  [[ "$project" =~ ^[a-z0-9][a-z0-9_-]{0,62}$ ]] || die 'Invalid Compose project name.'
  require docker
  require openssl
  require curl
  require python3
  umask 077
  trap stack_cleanup EXIT
  if [[ "$supervisor" == supervisor ]] || (( ! disposable )); then
    trap 'stop_requested=1; exit 0' INT TERM
  else
    trap 'exit 130' INT
    trap 'exit 143' TERM
  fi
  trap 'exit 1' HUP
  unset db_password SYNC_STACK_DB_PASSWORD code_key SYNC_STACK_CODE_KEY SITUATE_SYNC_CODE_KEY SITUATE_SYNC_DATABASE_URL \
    SITUATE_SYNC_LOCAL_MAIL SITUATE_SYNC_TEST_DATABASE_URL
  select_local_docker
  lock="/tmp/situate-sync-$project.lock"
  mkdir "$lock" || die "Cannot acquire the synchronization project lock: $lock"
  lock_dir="$lock"
  SYNC_STACK_RUN="$(openssl rand -hex 16)"
  code_key="$(openssl rand -hex 32)"
  db_password="$(openssl rand -hex 32)"
  if (( disposable )); then
    SYNC_STACK_VOLUME_OWNER="$SYNC_STACK_RUN"
  else
    # Keep the original ownership derivation so the move does not orphan retained volumes.
    SYNC_STACK_VOLUME_OWNER="$(printf '%s' "${stack_dir%/*}/sync" | openssl dgst -sha256 -r)"
    SYNC_STACK_VOLUME_OWNER="${SYNC_STACK_VOLUME_OWNER%% *}"
  fi
  export SYNC_STACK_RUN SYNC_STACK_VOLUME_OWNER
  export SYNC_STACK_INITIALIZE=''
  check_idle_project "$supervisor"
  work_dir="$(mktemp -d "${TMPDIR:-/tmp}/situate-sync.XXXXXXXX")"
  work_dir="$(cd "$work_dir" && pwd -P)"
  export SYNC_STACK_TLS_DIR="$work_dir/tls"
}

stage_smtp_config() {
  export SYNC_STACK_SMTP_FILE="$work_dir/smtp.json"
  python3 - "$1" "$SYNC_STACK_SMTP_FILE" <<'PY' || die 'The SMTP configuration must be a private regular file at an absolute path (at most 16 KiB).'
import os
import stat
import sys

source, destination = sys.argv[1:]
try:
    if not os.path.isabs(source):
        sys.exit(1)
    with os.fdopen(os.open(source, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), 'rb') as config:
        info = os.fstat(config.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
            sys.exit(1)
        content = config.read(16 * 1024 + 1)
    if not content or len(content) > 16 * 1024:
        sys.exit(1)
    with open(destination, 'xb') as copy:
        copy.write(content)
    # The host directory is private; only the staged file is mounted for the nonroot service.
    os.chmod(destination, 0o444)
except OSError:
    sys.exit(1)
PY
  compose_command+=(--file "$stack_dir/compose.smtp.yaml")
}

make_tls_authority() {
  local dir="$1" serial
  mkdir -m 700 -- "$dir" "$dir/empty-trust"
  openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:prime256v1 -out "$dir/ca.key"
  openssl req -new -x509 -sha256 -days 7 -key "$dir/ca.key" -out "$dir/ca.crt" \
    -subj '/CN=Situate local sync CA' -config /dev/stdin -extensions ca <<'EOF'
[req]
distinguished_name = dn
[dn]
[ca]
basicConstraints = critical,CA:TRUE,pathlen:0
keyUsage = critical,keyCertSign
EOF
  openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:prime256v1 -out "$dir/tls.key"
  openssl req -new -sha256 -key "$dir/tls.key" -out "$dir/tls.csr" \
    -subj '/CN=127.0.0.1' -config /dev/stdin <<'EOF'
[req]
distinguished_name = dn
[dn]
EOF
  serial="$(openssl rand -hex 16)"
  openssl x509 -req -sha256 -days 7 -in "$dir/tls.csr" -out "$dir/tls.crt" \
    -CA "$dir/ca.crt" -CAkey "$dir/ca.key" -set_serial "0x$serial" \
    -extfile /dev/stdin -extensions server 2>/dev/null <<'EOF'
[server]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = serverAuth
subjectAltName = IP:127.0.0.1
EOF
  rm -f -- "$dir/ca.key" "$dir/tls.csr"
  # The private parent blocks host traversal; the nonroot container receives only these files.
  chmod 0444 "$dir/tls.crt" "$dir/tls.key"
}

prepare_image() {
  local supplied="$1" verify_round_trip="${2:-0}" image_id proxy build_args=()
  for proxy in "${proxy_names[@]}"; do build_args+=(--build-arg "$proxy="); done
  if [[ -n "$supplied" ]]; then
    image_id="$(docker_local image inspect --format '{{.Id}}' "$supplied")"
    [[ "$image_id" == "$supplied" ]] || die 'The requested local image is not available.'
    export SYNC_STACK_IMAGE="$supplied"
    return
  fi
  image_tag="situate-backend-stack:$SYNC_STACK_RUN"
  stack_run docker --host "$endpoint" build --provenance=false --sbom=false \
    "${build_args[@]}" --tag "$image_tag" "$stack_dir"
  if (( verify_round_trip )); then
    image_id="$(docker_local image inspect --format '{{.Id}}' "$image_tag")"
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
  SYNC_STACK_CODE_KEY="$code_key" SYNC_STACK_DB_PASSWORD="$db_password" \
    before_deadline "$deadline" "${compose_command[@]}" "$@"
}

service_stopped() {
  local service="$1" logs
  logs="$(probe_compose logs --no-color --tail 20 "$service" 2>&1)" || true
  printf '%s\n' "$logs" >&2
  if [[ "$service" == backend && "$logs" == *store_incompatible* ]]; then
    die 'Incompatible backend database. Use a matching backend to keep the data, or reset the database to discard it.'
  fi
  die "Synchronization stack service stopped: $service"
}

assert_running() {
  local services service
  services="$(probe_compose ps --status running --services)"
  for service in backend postgres mailpit; do
    grep -Fxq -- "$service" <<< "$services" || service_stopped "$service"
  done
}

loopback_address() {
  local address
  if ! address="$(probe_compose port "$@")"; then
    assert_running
    die 'Could not read the loopback port.'
  fi
  [[ "$address" =~ ^127\.0\.0\.1:[1-9][0-9]{0,4}$ ]] || die 'Missing loopback port.'
  printf '%s\n' "$address"
}

http() { curl --disable --silent --show-error --noproxy '*' --max-time 2 "$@"; }

api() {
  http --proto '=https' --cacert "$SYNC_STACK_TLS_DIR/ca.crt" \
    --capath "$SYNC_STACK_TLS_DIR/empty-trust" "$@"
}

wait_ready() {
  local attempt api_status mail_status
  api_url="$(loopback_address backend 8080)"
  api_url="https://$api_url"
  mail_url="$(loopback_address mailpit 8025)"
  mail_url="http://127.0.0.1:${mail_url##*:}"
  for (( attempt=0; attempt<60; attempt++ )); do
    assert_running
    api_status="$(api --max-time 1.5 --output /dev/null --write-out '%{http_code}' "$api_url/readyz" 2>/dev/null)" || api_status=
    mail_status="$(http --proto '=http' --max-time 1.5 --output /dev/null --write-out '%{http_code}' \
      "$mail_url/readyz" 2>/dev/null)" || mail_status=
    if [[ "$api_status" == 200 && "$mail_status" == 200 ]]; then return; fi
    sleep 0.5
  done
  die 'Synchronization API or Mailpit did not become ready.'
}

start_dependencies() {
  owned=1
  stack_compose up --detach --no-build --wait --wait-timeout 60 postgres mailpit
  # POSTGRES_PASSWORD only initializes new volumes. Rotate over the local socket on reuse.
  if [[ -n "$project_volume_owner" ]]; then
    printf '%s\n' "$db_password" "$db_password" | probe_compose exec -T postgres \
      psql -X -U situate -d situate -v ON_ERROR_STOP=1 -c '\password situate' >/dev/null
  fi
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
  stack_compose up --detach --no-build --no-deps --force-recreate --timeout 1 backend
  wait_ready
}

read_store_namespace() {
  local deadline postgres namespace
  deadline="$(python3 -c 'import time; print(time.monotonic() + 1.5)')"
  postgres="$(before_deadline "$deadline" docker --host "$endpoint" ps --quiet --no-trunc \
    --filter "label=com.docker.compose.project=$project" --filter "label=$run_label=$SYNC_STACK_RUN" \
    --filter 'label=com.docker.compose.service=postgres' --filter "volume=${project}_pgdata")" &&
    [[ "$postgres" =~ ^[0-9a-f]{64}$ ]] ||
    die 'Could not identify the running PostgreSQL container for this synchronization stack.'
  namespace="$(before_deadline "$deadline" docker --host "$endpoint" exec "$postgres" \
    psql -X -U situate -d situate -Atq -v ON_ERROR_STOP=1 -c \
    "SELECT pg_catalog.encode(namespace, 'hex') FROM public.service_state WHERE id = 1")" &&
    [[ "$namespace" =~ ^[0123456789abcdef]{64}$ ]] ||
    die 'Could not read the v1 namespace from the synchronization store.'
  if [[ -n "${1:-}" ]]; then
    (set -C; umask 077; printf '%s\n' "$endpoint" "$postgres" > "$1")
  fi
  printf '%s\n' "$namespace"
}
