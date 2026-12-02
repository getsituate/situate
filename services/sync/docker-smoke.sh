#!/usr/bin/env bash
set -euo pipefail

# shellcheck source=stack-common.sh
source "$(dirname "${BASH_SOURCE[0]}")/stack-common.sh"

require_store_refusal() {
  local container attempt state logs
  stack_compose up --detach --no-build --no-deps sync
  container="$(compose ps --all --quiet sync)"
  [[ "$container" =~ ^[0-9a-f]{12,64}$ ]] || die 'Missing sync test container.'
  for (( attempt=0; attempt<30; attempt++ )); do
    state="$(docker_local inspect --format '{{.State.Status}}:{{.State.ExitCode}}:{{.State.OOMKilled}}:{{.State.Error}}' "$container")"
    if [[ "$state" == exited:* ]]; then
      [[ "$state" == 'exited:1:false:' ]] || die "Unexpected empty-store exit: $state."
      logs="$(docker_local logs "$container" 2>&1)"
      grep -Fxq -- 'situate-sync: cannot open store: synchronization store is not initialized' <<< "$logs" ||
        die 'The service exited without reporting a missing store.'
      return
    fi
    sleep 0.5
  done
  die 'The service did not exit on an uninitialized store.'
}

post() {
  local route="$1" payload="$2" expected="$3" status
  shift 3
  status="$(http --max-time 12 --output "$response" --write-out '%{http_code}' \
    --header 'Content-Type: application/json' --data "$payload" "$@" "$api_url/v1/account/$route")"
  [[ "$status" == "$expected" ]] || die "POST $route: expected HTTP $expected, got $status."
}

mail_code() {
  local email="$1" attempt messages id message code
  for (( attempt=0; attempt<30; attempt++ )); do
    messages="$(http --fail "$mail_url/api/v1/messages")"
    id="$(jq -r --arg email "$email" \
      '[.messages[]? | select(any(.To[]?; .Address == $email))][0].ID // empty' <<< "$messages")"
    if [[ -n "$id" ]]; then
      [[ "$id" =~ ^[a-zA-Z0-9_-]+$ ]] || die 'Mailpit returned an invalid message ID.'
      message="$(http --fail "$mail_url/api/v1/message/$id")"
      code="$(jq -er --arg email "$email" '
        select(.From.Address == "sync@example.test" and [.To[].Address] == [$email])
        | .Text | scan("(?<![0-9])[0-9]{6}(?![0-9])")' <<< "$message")"
      [[ "$code" =~ ^[0-9]{6}$ ]] || die 'Expected one six-digit code in the Mailpit message.'
      printf '%s\n' "$code"
      return
    fi
    sleep 0.5
  done
  die 'Mailpit did not receive mail for the test account.'
}

account_round_trip() {
  local email=smoke@example.test device challenge code wrong payload ticket bearer
  device="$(openssl rand -hex 32)"
  post email-code "$(jq -cn --arg email "$email" '{$email}')" 200
  challenge="$(jq -er '.challengeId | strings | select(length > 0)' "$response")"
  code="$(mail_code "$email")"
  wrong=000000
  [[ "$code" != "$wrong" ]] || wrong=000001
  payload="$(jq -cn --arg email "$email" --arg challengeId "$challenge" --arg deviceCredential "$device" \
    '{$email, $challengeId, $deviceCredential}')"
  post verify-code "$(jq -c --arg code "$wrong" '. + {$code}' <<< "$payload")" 403
  post verify-code "$(jq -c --arg code "$code" '. + {$code}' <<< "$payload")" 200
  ticket="$(jq -er 'select(.kind == "creationRequired") | .ticket | strings | select(length > 0)' "$response")"
  post confirm-creation "$(jq -cn --arg ticket "$ticket" --arg deviceCredential "$device" '{$ticket, $deviceCredential}')" 200
  bearer="$(jq -er '.bearer | strings | select(test("^[0-9a-f]{64}$"))' "$response")"

  recreate_postgres
  start_backend
  post sign-out-all '' 204 --header "Authorization: Bearer $bearer"
  post sign-out-all '' 401 --header "Authorization: Bearer $bearer"
}

postgres_id() {
  local id
  id="$(compose ps --quiet postgres)"
  [[ "$id" =~ ^[0-9a-f]{12,64}$ ]] || die 'Missing PostgreSQL test container.'
  printf '%s\n' "$id"
}

require_postgres_volume() {
  local mounted
  mounted="$(docker_local inspect --format \
    '{{range .Mounts}}{{if eq .Destination "/var/lib/postgresql/data"}}{{.Name}}{{end}}{{end}}' "$1")"
  [[ "$mounted" == "${project}_pgdata" ]] || die 'PostgreSQL did not mount the named test volume.'
}

recreate_postgres() {
  local before after
  before="$(postgres_id)"
  require_postgres_volume "$before"
  stack_compose stop --timeout 1 sync
  stack_compose up --detach --no-build --no-deps --force-recreate --timeout 1 \
    --wait --wait-timeout 60 postgres
  after="$(postgres_id)"
  [[ "$before" != "$after" ]] || die 'PostgreSQL container was not replaced.'
  require_postgres_volume "$after"
}

postgres_tests() {
  local builder postgres proxy runtime_proxy_env=()
  for proxy in "${proxy_names[@]}"; do runtime_proxy_env+=(--env "$proxy="); done
  builder="$(awk '/^FROM .* AS build$/ {print $2}' "$stack_dir/Dockerfile")"
  [[ "$builder" =~ @sha256:[0-9a-f]{64}$ ]] || die 'Missing pinned sync build image.'
  postgres="$(postgres_id)"
  compose exec -T postgres createdb -U situate situate_test
  compose exec -T postgres psql -X -U situate -d situate_test -v ON_ERROR_STOP=1     -c 'CREATE TABLE public.situate_sync_test_runner (id integer)' >/dev/null
  # Share the database network namespace so tests use numeric loopback without a host port.
  stack_run docker --host "$endpoint" run --rm --network "container:$postgres" \
    --label "com.docker.compose.project=$project" --label "$run_label=$SYNC_STACK_RUN" \
    --volume "$stack_dir:/src:ro" --workdir /src "${runtime_proxy_env[@]}" \
    --env SITUATE_SYNC_TEST_DATABASE_URL=postgres://situate:local-only@127.0.0.1:5432/situate_test \
    "$builder" cargo test --locked --features postgres-tests --target-dir /tmp/sync-target
}

main() {
  local usage="Usage: ${0##*/} [--image sha256:<local-image-id>]" image='' health
  if [[ $# == 1 && "$1" == --help ]]; then
    printf '%s\nTest local account creation and store reuse with disposable Docker resources.\n' "$usage"
    return
  fi
  if [[ $# != 0 ]]; then
    [[ $# == 2 && "$1" == --image && "$2" =~ ^sha256:[0-9a-f]{64}$ ]] || die "$usage"
    image="$2"
  fi
  require jq
  require openssl
  project="situate-sync-smoke-$(openssl rand -hex 12)"
  disposable=1
  prepare_stack
  prepare_image "$image"
  if [[ -z "$work_dir" ]]; then work_dir="$(mktemp -d "${TMPDIR:-/tmp}/situate-sync.XXXXXXXX")"; fi
  response="$work_dir/response.json"
  start_dependencies
  require_store_refusal
  start_backend
  health="$(http --output /dev/null --write-out '%{http_code}' "$api_url/healthz")"
  [[ "$health" == 200 ]] || die "Expected HTTP 200 on /healthz, got $health."
  account_round_trip
  postgres_tests
  printf '%s\n' 'Sync account creation and store reuse passed.'
}

main "$@"
