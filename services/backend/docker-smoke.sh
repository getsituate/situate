#!/usr/bin/env bash
set -euo pipefail
set +x # Keep codes and bearer tokens out of shell traces.

# shellcheck source=stack-common.sh
source "$(dirname "${BASH_SOURCE[0]}")/stack-common.sh"

require_store_refusal() {
  local container attempt state logs
  stack_compose up --detach --no-build --no-deps backend
  container="$(compose ps --all --quiet backend)"
  [[ "$container" =~ ^[0-9a-f]{12,64}$ ]] || die 'Missing backend test container.'
  for (( attempt=0; attempt<30; attempt++ )); do
    state="$(docker_local inspect --format '{{.State.Status}}:{{.State.ExitCode}}:{{.State.OOMKilled}}:{{.State.Error}}' "$container")"
    if [[ "$state" == exited:* ]]; then
      [[ "$state" == 'exited:1:false:' ]] || die "Unexpected empty-store exit: $state."
      logs="$(docker_local logs "$container" 2>&1)"
      grep -Fxq -- 'situate-backend: cannot open store: synchronization store is not initialized' <<< "$logs" ||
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
  status="$(printf '%s' "$payload" | api --max-time 12 --output "$response" --write-out '%{http_code}' \
    --header 'Content-Type: application/json' --data-binary @- "$@" "$api_url/v1/account/$route")"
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
        | .Text | scan("(?<![0-9])[0-9]{6}(?![0-9])")' <<< "$message" 2>/dev/null)" ||
        die 'Could not extract the code from Mailpit.'
      [[ "$code" =~ ^[0-9]{6}$ ]] || die 'Expected one six-digit code in the Mailpit message.'
      printf '%s\n' "$code"
      return
    fi
    sleep 0.5
  done
  die 'Mailpit did not receive mail for the test account.'
}

response_value() {
  jq -er "$@" "$response" 2>/dev/null || die 'Unexpected JSON response.'
}

save_session_header() {
  local bearer
  bearer="$(response_value '.bearer | strings | select(test("^[0-9a-f]{64}$"))')"
  printf 'Authorization: Bearer %s\n' "$bearer" > "$1"
}

create_account() {
  local email="$1" session_header="$2" device challenge code attempt expected payload ticket
  device="$(openssl rand -hex 32)"
  post email-code "$(jq -cn --arg email "$email" '{$email}')" 200
  challenge="$(response_value '.challengeId | strings | select(length > 0)')"
  code="$(mail_code "$email")"
  attempt=000000
  [[ "$code" != "$attempt" ]] || attempt=000001
  for expected in 403 200; do
    payload="$(printf '%s\n' "$email" "$challenge" "$device" "$attempt" | jq -Rnc \
      'input as $email | input as $challengeId | input as $deviceCredential | input as $code
       | {$email, $challengeId, $deviceCredential, $code}')"
    post verify-code "$payload" "$expected"
    attempt="$code"
  done
  ticket="$(response_value 'select(.kind == "creationRequired") | .ticket | strings | select(length > 0)')"
  post confirm-creation "$(printf '%s\n' "$ticket" "$device" | jq -Rnc 'input as $ticket | input as $deviceCredential | {$ticket, $deviceCredential}')" 200
  save_session_header "$session_header"
}

require_header() {
  local name="$1" expected="$2" actual
  actual="$(awk -v name="$name" 'index(tolower($0), name ":") == 1 {
    sub(/^[^:]*:[[:space:]]*/, ""); sub(/[[:space:]]+$/, ""); print
  }' "$work_dir/headers")"
  [[ "$actual" == "$expected" ]] || die "$last_workspace_request: unexpected $name header."
}

workspace_request() {
  local session_header="$1" method="$2" path="/v1/copies$3" expected="$4" status method_args
  shift 4
  last_workspace_request="$method $path"
  if [[ "$method" == HEAD ]]; then method_args=(--head); else method_args=(--request "$method"); fi
  status="$(api --max-time 12 --path-as-is --output "$response" --dump-header "$work_dir/headers" \
    --write-out '%{http_code}' --header "@$session_header" \
    "${method_args[@]}" "$@" "$api_url$path")" || die "$last_workspace_request failed."
  [[ "$status" == "$expected" ]] || die "$last_workspace_request: expected HTTP $expected, got $status."
  require_header cache-control no-store
}

require_json() {
  jq -es --argjson expected "$1" 'length == 1 and .[0] == $expected' "$response" >/dev/null 2>&1 ||
    die "$last_workspace_request: unexpected response JSON."
}

v1_request() {
  local session_header="$1" namespace="$2" expected="$3" identity_file="${4:-}" status
  # The v1 envelope carries the namespace, optional account UUID, and operation kind.
  python3 - "$namespace" "$identity_file" > "$work_dir/request.cbor" <<'PY'
from pathlib import Path
import sys

service, identity_file = sys.argv[1:]
envelope = bytes.fromhex("8401835820" + service)
if identity_file:
    identity = Path(identity_file).read_bytes()
    if (len(identity) != 76 or identity[:5] != bytes.fromhex("8401835820")
            or identity[37:43] != bytes.fromhex("f6f618348250") or identity[59] != 0x50):
        sys.exit("Unexpected v1 identity reply")
    account = identity[43:59]
    payload = b"\x50" + account + bytes.fromhex("f61820825820") + b"\x01" * 32 + b"\x80"
else:
    payload = bytes.fromhex("f6f6183480")
sys.stdout.buffer.write(envelope + payload)
PY
  status="$(api --max-time 12 --output "$response" --write-out '%{http_code}' \
    --header "@$session_header" --header 'Content-Type: application/vnd.situate.sync+cbor' \
    --data-binary "@$work_dir/request.cbor" "$api_url/v1/sync/records")"
  [[ "$status" == "$expected" ]] ||
    die "POST /v1/sync/records: expected HTTP $expected, got $status."
}

sha256() {
  local digest
  digest="$(openssl dgst -sha256 -r < "$1")"
  printf '%s\n' "${digest%% *}"
}

upload() {
  workspace_request "$1" PUT "$2" "$3" --header 'Content-Type: application/octet-stream' \
    --header "X-Situate-Sha256: $4" --data-binary "@$5"
}

workspace_round_trip() {
  local owner="$1" other="$2" copy creation created discovered revision committed publication unit file route head old_ca
  local -r missing='{"kind":"rejected","reason":"missingMaterial"}'
  local -r stale='{"kind":"rejected","reason":"staleHead"}'
  creation='{"creationId":"smoke-creation","recoveryRecordHex":"00adff"}'
  publication='{"expectedHead":null,"manifest":"manifest","payloads":["payload-b","payload-a"]}'

  workspace_request "$owner" POST '' 200 --json "$creation"
  created="$(response_value -c '{copyId: (.copyId | strings | select(length > 0))}')"
  require_json "$created"
  copy="$(jq -r '.copyId | @uri' <<< "$created")"
  discovered="$(jq -c '{copies:[.copyId]}' <<< "$created")"
  workspace_request "$owner" POST '' 200 --json "$creation"
  require_json "$created"
  workspace_request "$owner" GET "/$copy/head" 200
  require_json '{"head":null}'
  workspace_request "$owner" GET '' 200
  require_json '{"copies":[]}'

  printf '\000\377\001\n' > "$work_dir/manifest"
  printf '\002\000\200' > "$work_dir/payload-a"
  printf '\003\376\000\n\004' > "$work_dir/payload-b"
  route="/$copy/units/manifest"
  upload "$owner" "$route" 400 "$(sha256 "$work_dir/payload-a")" "$work_dir/manifest"
  workspace_request "$owner" HEAD "$route" 404
  upload "$owner" "$route" 204 "$(sha256 "$work_dir/manifest")" "$work_dir/manifest"
  upload "$owner" "$route" 204 "$(sha256 "$work_dir/manifest")" "$work_dir/manifest"
  upload "$owner" "$route" 409 "$(sha256 "$work_dir/payload-a")" "$work_dir/payload-a"
  workspace_request "$owner" HEAD "$route" 200
  require_header x-situate-sha256 "$(sha256 "$work_dir/manifest")"
  require_header x-situate-unit-length 4
  workspace_request "$owner" GET "$route" 404
  upload "$owner" "/$copy/units/payload-a" 204 "$(sha256 "$work_dir/payload-a")" "$work_dir/payload-a"

  workspace_request "$owner" GET "/$copy/publications/first" 200
  require_json '{"kind":"notRecorded"}'
  workspace_request "$owner" PUT "/$copy/publications/incomplete" 200 --json "$publication"
  require_json "$missing"
  upload "$owner" "/$copy/units/payload-b" 204 "$(sha256 "$work_dir/payload-b")" "$work_dir/payload-b"
  workspace_request "$owner" PUT "/$copy/publications/incomplete" 200 --json "$publication"
  require_json "$missing"
  workspace_request "$owner" GET "/$copy/head" 200
  require_json '{"head":null}'
  workspace_request "$owner" GET '' 200
  require_json '{"copies":[]}'
  workspace_request "$owner" PUT "/$copy/publications/first" 200 --json "$publication"
  revision="$(response_value 'select(.kind == "committed") | .revision | strings | select(length > 0)')"
  committed="$(jq -cn --arg revision "$revision" '{kind:"committed",$revision}')"
  require_json "$committed"
  workspace_request "$owner" GET '' 200
  require_json "$discovered"

  route="/$copy/units/abandoned"
  upload "$owner" "$route" 204 "$(sha256 "$work_dir/payload-a")" "$work_dir/payload-a"
  upload "$owner" "/$copy/units/extra" 507 "$(sha256 "$work_dir/payload-a")" "$work_dir/payload-a"
  assert_request_logs "$owner" "$copy"
  age_abandoned_unit
  recreate_postgres
  old_ca="$SYNC_STACK_TLS_DIR"
  SYNC_STACK_TLS_DIR="$work_dir/replacement-tls"
  make_tls_authority "$SYNC_STACK_TLS_DIR"
  start_backend
  require_untrusted "$old_ca" 'the replaced backend CA'
  workspace_request "$owner" HEAD "$route" 404
  upload "$owner" "$route" 204 "$(sha256 "$work_dir/payload-a")" "$work_dir/payload-a"
  workspace_request "$owner" GET "/$copy/publications/first" 200
  require_json "$committed"
  workspace_request "$owner" GET "/$copy/publications/incomplete" 200
  require_json "$missing"
  head="$(jq -cn --arg revision "$revision" \
    '{head:{manifest:"manifest",payloads:["payload-b","payload-a"],$revision}}')"
  workspace_request "$owner" GET "/$copy/head" 200
  require_json "$head"
  workspace_request "$owner" GET '' 200
  require_json "$discovered"
  for unit in manifest payload-a payload-b; do
    file="$work_dir/$unit"
    workspace_request "$owner" GET "/$copy/units/$unit" 200
    require_header content-type application/octet-stream
    require_header x-situate-sha256 "$(sha256 "$file")"
    require_header x-situate-unit-length "$(wc -c < "$file" | awk '{print $1}')"
    cmp -s "$file" "$response" || die "Downloaded $unit does not match the uploaded bytes."
  done

  workspace_request "$owner" PUT "/$copy/publications/first" 200 --json "$publication"
  require_json "$committed"
  workspace_request "$owner" PUT "/$copy/publications/first" 409 \
    --json '{"expectedHead":null,"manifest":"manifest","payloads":["payload-a","payload-b"]}'
  workspace_request "$owner" PUT "/$copy/publications/stale" 200 --json "$publication"
  require_json "$stale"
  workspace_request "$owner" GET "/$copy/publications/stale" 200
  require_json "$stale"
  workspace_request "$owner" GET "/$copy/head" 200
  require_json "$head"

  workspace_request "$other" GET '' 200
  require_json '{"copies":[]}'
  workspace_request "$other" GET "/$copy/units/manifest" 403
  workspace_request "$other" PUT "/$copy/publications/stale" 403 --json "$publication"
  post sign-out-all '' 204 --header "@$owner"
  workspace_request "$owner" GET "/$copy/units/manifest" 401
  post sign-out-all '' 401 --header "@$owner"
}

assert_request_logs() {
  local session_header="$1" copy="$2" container logs="$work_dir/sync-logs.jsonl" attempt observed=0
  container="$(compose ps --quiet backend)"
  [[ "$container" =~ ^[0-9a-f]{12,64}$ ]] || die 'Missing backend test container.'
  for (( attempt=0; attempt<20; attempt++ )); do
    docker_local logs "$container" > "$logs" 2>&1
    if jq -es '
      any(.[]; .event == "service_listening" and .transport == "https")
      and any(.[]; .event == "http_request_completed" and .span.route == "/v1/sync/records"
        and .span.operation == "identify_session" and .status_code == 200
        and (.span.request_id | type) == "number")
      and any(.[]; .event == "http_request_completed" and .status_code == 200
        and .span.route == "/v1/copies/{copy}/publications/{operation}"
        and .span.outcome == "rejected" and .span.reason == "missing_material")
      and any(.[]; .level == "WARN" and .status_code == 507 and .span.reason == "capacity")
      and all(.[]; .status_code != 200 or (.span.route != "/healthz" and .span.route != "/readyz"))
    ' "$logs" >/dev/null 2>&1; then
      observed=1
      break
    fi
    sleep 0.1
  done
  (( observed )) || die 'Expected structured startup, request, rejection and capacity logs.'
  if grep -Fqf <(printf '%s\n' 'smoke@example.test' 'smoke-creation' "$copy";
    awk '{print $3}' "$session_header") "$logs"; then
    die 'Sync logs contained a request identifier, email address, or credential.'
  fi
}

age_abandoned_unit() {
  (( disposable )) || die 'Upload expiry requires a disposable smoke store.'
  local count
  count="$(compose exec -T postgres psql -X -U situate -d situate -Atq -v ON_ERROR_STOP=1 -c \
    "WITH aged AS (UPDATE units SET expires_at = clock_timestamp() - interval '1 second'
                   WHERE id = 'abandoned'::bytea AND NOT retained RETURNING id)
     SELECT count(*) FROM aged")"
  [[ "$count" == 1 ]] || die 'Missing abandoned upload in the smoke store.'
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
  stack_compose stop --timeout 1 backend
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
  [[ "$builder" =~ @sha256:[0-9a-f]{64}$ ]] || die 'Missing pinned backend build image.'
  (( disposable )) || die 'PostgreSQL tests require a disposable smoke store.'
  [[ "$(existing_volume_owner docker_local)" == "$project/$SYNC_STACK_VOLUME_OWNER" ]] ||
    die 'PostgreSQL test volume belongs to another stack.'
  postgres="$(postgres_id)"
  require_postgres_volume "$postgres"
  compose exec -T postgres createdb -U situate situate_test
  compose exec -T postgres psql -X -U situate -d situate_test -v ON_ERROR_STOP=1 \
    -c 'CREATE TABLE public.situate_sync_test_runner (id integer)' >/dev/null
  # Share the database network namespace so tests use numeric loopback without a host port.
  SITUATE_SYNC_TEST_DATABASE_URL=postgres://situate:local-only@127.0.0.1:5432/situate_test \
    stack_run docker --host "$endpoint" run --rm --network "container:$postgres" \
    --label "com.docker.compose.project=$project" --label "$run_label=$SYNC_STACK_RUN" \
    --volume "$stack_dir:/src:ro" --workdir /src "${runtime_proxy_env[@]}" \
    --env SITUATE_SYNC_TEST_DATABASE_URL \
    "$builder" cargo test --locked --features postgres-tests --target-dir /tmp/sync-target
}

require_untrusted() {
  # Curl's TLS backends can report an invalid chain as a generic handshake error.
  python3 - "$1/ca.crt" "${api_url##*:}" <<'PY' || die "Expected TLS trust failure with $2."
import socket
import ssl
import sys

host = "127.0.0.1"
context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
context.load_verify_locations(cafile=sys.argv[1])
with socket.create_connection((host, int(sys.argv[2])), timeout=2) as tcp:
    try:
        with context.wrap_socket(tcp, server_hostname=host):
            sys.exit("TLS accepted an untrusted CA")
    except ssl.SSLCertVerificationError:
        pass
PY
}

main() {
  local usage="Usage: ${0##*/} [--image sha256:<local-image-id>]" image='' health owner_header other_header namespace
  if [[ $# == 1 && "$1" == --help ]]; then
    printf '%s\nTest account access, workspace transfer and store reuse with disposable Docker resources.\n' "$usage"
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
  export SITUATE_SYNC_ACCOUNT_BYTES=15 SITUATE_SYNC_STAGING_BYTES=12 SITUATE_SYNC_LOG_LEVEL=info
  prepare_stack
  prepare_image "$image" 1
  response="$work_dir/response.json"
  make_tls_authority "$SYNC_STACK_TLS_DIR"
  start_dependencies
  require_store_refusal
  start_backend
  health="$(api --output /dev/null --write-out '%{http_code}' "$api_url/healthz")"
  [[ "$health" == 200 ]] || die "Expected HTTP 200 on /healthz, got $health."
  make_tls_authority "$work_dir/unrelated-tls"
  require_untrusted "$work_dir/unrelated-tls" 'an unrelated CA'
  owner_header="$work_dir/owner.header"
  other_header="$work_dir/other.header"
  create_account smoke@example.test "$owner_header"
  create_account smoke-other@signup.example.test "$other_header"
  namespace="$(read_store_namespace)"
  v1_request "$other_header" "$namespace" 200
  cp "$response" "$work_dir/original-identity"
  workspace_round_trip "$owner_header" "$other_header"
  [[ "$(read_store_namespace)" == "$namespace" ]] || die 'Restart changed the v1 namespace.'
  v1_request "$other_header" "$namespace" 200
  cmp -s "$work_dir/original-identity" "$response" || die 'Restart changed the v1 session identity.'
  replacement_store "$namespace" "$(docker_local image inspect --format '{{.Id}}' "$SYNC_STACK_IMAGE")" "$SYNC_STACK_TLS_DIR"
  postgres_tests
  printf '%s\n' 'Sync TLS trust, account access, workspace transfer, and v1 store identity passed.'
}

replacement_store() (
  local stale="$1" image_id="$2" test_ca="$3" fresh session_header response
  local project lock_dir='' work_dir='' image_tag='' owned=0 disposable=1 SYNC_STACK_TLS_DIR
  # Use a second disposable project and the same CA so TLS cannot mask a namespace rejection.
  project="situate-sync-smoke-$(openssl rand -hex 12)"
  prepare_stack
  prepare_image "$image_id"
  SYNC_STACK_TLS_DIR="$test_ca"
  response="$work_dir/response.json"
  start_dependencies
  start_backend
  fresh="$(read_store_namespace)"
  [[ "$fresh" != "$stale" ]] || die 'A new test store reused the previous namespace.'
  session_header="$work_dir/replacement.header"
  create_account replacement@example.test "$session_header"
  v1_request "$session_header" "$stale" 400
  v1_request "$session_header" "$fresh" 200
  cp "$response" "$work_dir/identity"
  v1_request "$session_header" "$stale" 400 "$work_dir/identity"
  v1_request "$session_header" "$fresh" 200 "$work_dir/identity"
)

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then main "$@"; fi
