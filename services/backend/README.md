# Situate Backend

The backend serves the synchronization API, accepts diagnostic reports and can host a support portal. The deferred plugin marketplace is planned for the same deployment, with separate authorization and data access.

## Local development

Use a matching client and backend. To keep an incompatible development database, start the new backend with a separate empty database.

Use Docker Engine 28 or newer with Compose and a local Unix socket, plus `curl`, `openssl`, Python 3 and [Volta](../../docs/development/README.md#install-volta). The image build compiles the portal even when the local stack runs without it. From the repository root:

```sh
node tools/npm-ci.mjs client
bash services/backend/local-stack.sh --project situate-sync-my-worktree --ready-file /tmp/situate-sync-my-worktree.urls
```

Choose a project name unique to the worktree and a readiness file that does not exist. The script builds the backend image and starts it with PostgreSQL and Mailpit. Once both endpoints are ready, it publishes a private file with four newline-terminated lines:

1. The sync API URL, `https://127.0.0.1:PORT`, without a trailing slash.
2. The Mailpit inbox URL, `http://127.0.0.1:PORT`, without a trailing slash.
3. The run's public CA certificate in DER form, encoded as standard base64 on a single line.
4. The v1 store namespace, encoded as exactly 64 lowercase hexadecimal characters. The script reads it directly from the run's PostgreSQL container. If the read fails or the result is invalid, the script does not publish the file.

Trust only the supplied CA for this API connection. Do not install it in system trust or reuse it for another run. Restart the stack before its seven-day certificate expires. PostgreSQL and Mailpit's SMTP listener are accessible only on the Docker network. By default, the service sends all codes to Mailpit, which does not forward them to the recipient's inbox. Use `example.test` addresses for routine testing.

Keep the script running while you use the stack. Ctrl-C stops and removes its containers but retains the PostgreSQL volume by default. Reuse the same project in the same worktree to reconnect to that volume. Use a new readiness file for each run.

After an interrupted shutdown, the next start can remove stopped containers and their unused network if they belong to one run of this worktree and the retained volume has no other users. If startup refuses to proceed, check both running and stopped containers with `docker ps -a --filter "label=com.docker.compose.project=<project>"`. Remove a stale `/tmp/situate-sync-<project>.lock` directory only after verifying that no supervisor still owns the project. You do not need to reset the database to clear stopped containers.

Each start builds the current checkout using Docker's build cache. The development console uses the same project for both actions:

- **Backend + admin UI** (`S`) keeps the existing database. Startup never migrates or resets an incompatible store.
- **Reset backend DB** (`B`) asks for confirmation and passes `--reset-database`. After the build succeeds, the script deletes the project's PostgreSQL volume and starts with an empty replacement. The new volume persists across restarts. **The script itself does not prompt.** Once deleted, the old data is gone even if startup fails.

For a separate temporary database, run the script with `--disposable` and an unused project name. Shutdown removes only that run's volume.

### Inspect local reports and accounts

Press `Shift+S` in the [development terminal](../../docs/development/README.md#development-terminal) to start the backend and open the admin portal. Both the normal start and a confirmed database reset open the portal when using Mailpit. With a real SMTP relay, the portal stays disabled. Only `admin@support.test` receives a portal code. The usual support limits apply: wait at least 60 seconds between requests and request at most two codes per rolling hour. Restarting the stack does not reset the delivery budget.

The console starts Mailpit stacks with a separate private file for the Vite proxy. It contains the two loopback addresses, the temporary CA and a per-run token. The proxy checks the browser origin, forwards only portal API calls over TLS and keeps the backend session cookie in memory. The browser receives a separate HTTP-only session handle for the loopback server. The standalone command above leaves the admin API disabled. Use the [hosted portal test](#test-the-hosted-portal) to check Caddy and the production cookie in a browser.

### Read the server logs

Use the stack's project name to select its backend container:

```sh
docker logs --follow "$(docker ps --quiet \
  --filter 'label=com.docker.compose.project=situate-sync-my-worktree' \
  --filter 'label=com.docker.compose.service=backend')"
```

The server writes one JSON event per line to stdout. Set `SITUATE_BACKEND_LOG_LEVEL=debug` before starting `local-stack.sh` to include routine health checks, mail acceptance, and transport diagnostics. `SITUATE_SYNC_LOG_LEVEL` still works when the backend setting is unset. The default is `info`; `warn`, `error`, `trace`, and `off` are also accepted. Startup errors also go to stderr. The local Compose stack rotates logs and can drop entries if its log buffer fills.

Filter by `event`, `level`, or `span.route`. An `http_request_completed` event records the status and time to produce the HTTP response, not whether the client received it. `span.request_id` correlates events within one server process. For `/v1/sync/records`, `span.operation` identifies the decoded operation, and `span.outcome` and `span.reason`, when present, distinguish results such as rejected publications from HTTP transport errors. A `committed` receipt may describe an operation accepted earlier.

Logs use route templates and bounded categories rather than raw paths, addresses, headers, request bodies, workspace identifiers, or secrets. Collectors can consume the JSON stream without changing the service. The service does not send logs to an external destination.

### Notification stream

After a publication commits, `GET /v1/sync/events` can wake other authorized devices through server-sent events (SSE). The client sends its bearer token in the authorization header, never in the URL. The stream carries no workspace IDs or content. Clients still use `POST /v1/sync/records` to check for changes and transfer data. If the stream is unavailable, the client polls instead.

The [listener registry](src/events.rs) and [HTTP handler](src/http/events.rs) set these limits per backend process by default. In [overlap mode](#replacing-a-hosted-instance), authentication attempts and replacement limits apply across both processes:

| Resource                | Limit                                   |
| ----------------------- | --------------------------------------- |
| Active listeners        | 128, at most one per account and device |
| Concurrent handshakes   | 2                                       |
| Authentication attempts | 132 per rolling 10 seconds              |
| Listener replacements   | 4 per rolling 10 seconds                |

Reconnecting the same device replaces its previous listener. Otherwise, when full, the service replaces the oldest listener. Both count against the replacement limit. The departing stream can send a `reconnect` event before closing. If admission is busy or a limit prevents replacement, the new request receives HTTP 429 with `Retry-After: 10`. Neither response throttles the records endpoint.

To diagnose frequent reconnects, compare `sync_listener_opened` and `sync_listener_closed` with `sync_listener_replaced` (including its `duplicate` flag), `sync_listener_deferred` and `sync_listener_attempts_limited`. The `active` count tracks registered listeners, not all open sockets. HTTP 200 confirms only that the stream opened. If `sync_listener_check_failed` appears, the service could not verify the affected sessions and drops those listeners. This does not roll back a committed publication.

### Preview verification emails

With a standalone Mailpit SMTP listener on `127.0.0.1:1025`, run `cargo run --locked --example preview_emails -- 1025` from `services/backend`. Substitute the local SMTP port if it differs. Use a capture-only instance without forwarding. The example sends all five messages to `reader@example.test` with synthetic codes. It does not create an account or contact the synchronization service.

Open each message in Mailpit and compare the HTML, text and HTML Check results against [the email client support tiers](../../docs/architecture/09-architecture-decisions/ADR-0036-support-transactional-email-clients.adoc). The default score includes clients outside those tiers.

### Compare verification email screenshots

From the repository root, run `node tools/test.mjs --suite backend-email-visual`. The locked Linux/amd64 container renders all five synthetic messages in Chromium at 320 and 800 pixels, in light and dark mode. The test reads the HTML and inline images from the generated MIME messages without sending mail. It does not need a running Mailpit instance.

Open `test-results/email-visual/html/index.html` to compare expected and actual images. On a failed PR check, download the `email-visual-report` artifact. For an intentional change, run `python3 tools/pipeline-container.py email update` locally, review the changed PNGs in `services/backend/tests/visual/baselines/`, and rerun the comparison before committing them.

### Deliver codes to a real inbox

For an intentional delivery test, set `SITUATE_SYNC_LOCAL_SMTP_FILE` to the absolute path of a private JSON file when launching `./dev.sh` or `local-stack.sh`. Keep the file outside the repository with mode `0600`. It must contain these fields:

| Field                  | Value                                                                                                   |
| ---------------------- | ------------------------------------------------------------------------------------------------------- |
| `host`, `port`         | Authenticated relay hostname and implicit TLS port.                                                     |
| `caDerHex`             | The trusted relay CA certificate in DER form, encoded as hex without whitespace.                        |
| `sender`               | An address the relay authorizes as a sender.                                                            |
| `username`, `password` | Credentials for that relay.                                                                             |
| `recipients`           | A nonempty array of email addresses allowed to receive codes. Add only inboxes authorized for the test. |

Once the stack is **Ready**, open a client and enter an allowed address. The service sends the code to that address through the relay; the message does not appear in Mailpit. The service verifies the relay name and certificate and does not fall back to plaintext or Mailpit if delivery fails. Unset the variable before starting the stack again to return to capture-only mail. Use this option only with the loopback-published development stack. It does not enable hosted account routes.

## Smoke tests

Run `bash services/backend/docker-smoke.sh` with the local stack prerequisites, `jq`, and curl 7.82 or newer. The test builds, saves and reloads the backend image. It checks TLS trust, requires explicit database initialization and creates two synthetic accounts with Mailpit.

The test submits signed records and encrypted units to `/v1/sync/records`. It checks account isolation, retries and session revocation. After replacing both containers but keeping the PostgreSQL volume, it verifies the publication receipts, downloaded bytes and store identity. It also checks that the old CA no longer works and that an expired upload no longer counts against the quota. A second disposable store must reject the first store’s namespace even with a valid session.

Pass `--image sha256:<local-image-id>` to run the same smoke test without rebuilding, reloading, or modifying that image. In both modes, the script runs the `postgres-tests` Cargo feature against a separate database on the disposable PostgreSQL instance and removes its test data on exit. The route tests check that only authorized peers receive change hints after a new publication, that sign-out closes the listener and that repeated connections can be deferred without interrupting the active stream.

On macOS, run `bash services/backend/native-workspace-smoke.sh` with the local stack prerequisites and the client Rust and Volta toolchains. It uses two native client sessions with separate application data and test vaults. One publishes an encrypted workspace; the other signs in to the same account, uses the recovery key, and restores the verified workspace to a separate new folder. The test reopens it through the storage APIs and checks file history, conversations, and detached drafts. It waits for the email resend interval. No app window opens or workspace registers, and no existing PostgreSQL volume or real credentials are used.

### Test the hosted portal

Use a clean checkout with the client dependencies installed and the [pinned dependencies](../../infrastructure/backend/README.md#ingress-verification) cached locally. The following commands build the current checkout and run Chromium against two local HTTPS sites, PostgreSQL and a capture-only Mailpit relay. Install the client's Playwright Chromium build first. The browser uses a temporary certificate and loopback routing. No system trust or DNS change is needed.

```sh
(
  set -eu
  work=$(mktemp -d "${TMPDIR:-/tmp}/situate-sync.XXXXXXXX")
  trap 'rm -rf "$work"' EXIT
  export STACK_WORK="$(cd "$work" && pwd -P)"
  python3 services/backend/docker-command.py 0 admin
  docker build --build-context "admin=$STACK_WORK/admin" \
    --iidfile "$work/image" services/backend
  node tools/run-coordinated.mjs -- python3 -B infrastructure/backend/hosted_smoke.py \
    "$(cat "$work/image")" --browser
)
```

Add `--previous "$PREVIOUS_IMAGE_ID"` to the smoke command to check an upgrade and rollback against the same disposable database. Use the full local image ID of a compatible predecessor. The test verifies that the original sync session still works after rollback. With portal routes enabled, it first starts the candidate without the staff mailbox to revoke active tokens. After rollback, it reinstates the candidate and the original mailbox and checks that the old token still fails.

The local HTTPS proxy marks the portal as **Test** even though the browser uses the production hostname. Omit `--browser` to run only the HTTP checks.

## Running the image with PostgreSQL

The image runs as UID and GID `65532`. Set `SITUATE_SYNC_DATABASE_URL` to the PostgreSQL connection URL. Use `--listen 0.0.0.0:8080 --initialize` when initializing a new database; omit `--initialize` for regular starts. Do not enable local mail in a deployment. For local mail, set `SITUATE_SYNC_LOCAL_TLS_CERT_FILE` and `SITUATE_SYNC_LOCAL_TLS_KEY_FILE` to absolute paths to PEM files, or use `--allow-local-http` with a loopback listener for standalone tests. Compose always uses TLS.

When initializing a new store with the image or `local-stack.sh`, set `SITUATE_SYNC_ACCOUNT_BYTES` to a positive decimal byte count to override the default of 1,000,000,000 bytes per account. `SITUATE_SYNC_STAGING_BYTES` caps unpublished bytes within that total. It defaults to the account limit and cannot exceed it. Both limits are stored in PostgreSQL at initialization; changing the environment does not change an existing store.

`GET /healthz` checks liveness; `GET /readyz` checks readiness. If startup refuses a store, verify the database connection before attempting recovery. Normal startup does not upgrade or replace an incompatible store.

<a id="closed-hosted-mode"></a>

### Hosted mode

By default the backend serves only probes. To enable accounts, sync records, diagnostic reports and the event stream behind Caddy, set `SITUATE_SYNC_DATABASE_URL`, `SITUATE_SYNC_CODE_KEY` (32 random bytes as 64 hex digits) and `SITUATE_SYNC_HOSTED_FILE`. Keep the code key stable across restarts. Leave all `SITUATE_SYNC_LOCAL_*` settings unset and omit `--allow-local-http`.

Point `SITUATE_SYNC_HOSTED_FILE` at a private JSON file of at most 64 KiB. Mount it read-only and restrict access to the service user. The file requires these fields:

- `trusted_peer`: Caddy’s direct socket IP. The [application stack](../../infrastructure/production/blue-green/app/README.md) uses `127.0.0.1` on a dedicated host. Restrict access to that listener.
- `allowed_emails`: set `"allowed_emails": "all"` to let anyone with a valid email address request a code, or supply a nonempty array such as `["Owner@example.test"]` to restrict access. Only the domain is case-insensitive. Both modes require email verification. A missing, empty or invalid value stops startup.
- `smtp`: an object with `host`, numeric `port`, `ca_der_base64` (one DER trust anchor encoded in standard Base64), `sender`, `username` and `password`. Use authenticated implicit TLS, not STARTTLS. Invalid configuration stops startup. Delivery failures never fall back to plaintext or Mailpit.

Terminate HTTPS at Caddy and keep the backend’s plain HTTP listener private. Caddy must replace any incoming `X-Situate-Source` headers with one verified client IP, without a port or list. Every request, including `/healthz` and `/readyz`, requires both the configured peer and that header. Other forwarding headers do not establish identity. Restrict probe access at the edge.

Each source gets 60 attempts per 60-second window across sign-in, session and account deletion routes and verification requests for copy deletion and sync restart. The backend tracks up to 4,096 sources per window and returns HTTP 429 when the budget is exhausted. Ordinary record transfers, streams and probes do not spend this budget.

After changing `allowed_emails`, stop the old process completely before starting the replacement. This closes existing streams. Removed addresses cannot use outstanding codes, creation tickets or existing sessions, including for records or stream reconnects. Removal does not delete accounts or revoke stored sessions; adding an address back can restore access through a still-valid session.

### Replacing a hosted instance

Without `SITUATE_SYNC_OVERLAP`, the service takes an exclusive PostgreSQL session lock. For a qualified pair of hosted images, set `SITUATE_SYNC_OVERLAP=v1` on **both** instances. Stop any exclusive instance first. Do not pass `--initialize`. Both instances need the same initialized database, code key, normalized email policy and staff mailbox setting. Each needs its own trusted ingress peer. Use a session-preserving database connection and an authenticated, encrypted tunnel between hosts.

The first instance needs permission to create the separate `admission` schema. The service verifies the store, diagnostics and support schemas before joining. It refuses to join if any are missing or incompatible. A third process, a different overlap version or incompatible settings prevent startup. PostgreSQL serializes writes and elects one cleanup worker. Unlogged tables share limits on source requests, staff sign-in attempts, report token reads and listener attempts using keyed tags instead of raw addresses. A PostgreSQL crash can clear these temporary counters. Staff challenges, staff sessions and event streams stay local; staff may need to sign in again after a switch.

Remove the retiring host from new traffic. In overlap mode on Linux, `SIGUSR1` closes event streams while the backend still accepts requests from draining proxies. Use it only with a qualified overlap image. Once the proxies have exited, send the backend `SIGTERM`. It stops accepting connections, closes any remaining event streams and waits for ordinary requests and running workers. Wait for successful process exit before retiring the host. A timeout or forced stop does not confirm whether a pending write committed.

### Support portal

In hosted mode, the optional private setting `"admin_email": "staff@example.test"` selects one mailbox. Omit the field to disable the portal. A list, wildcard or invalid address prevents startup. Only the domain is case-insensitive. Neither `allowed_emails` nor a sync session grants support access. See the [operator guide](../../infrastructure/backend/README.md) before changing the proxy or enabling access.

The service loads the Vite bundle from `/usr/share/situate-admin`. Only the portal origin at `https://admin.getsituate.com` serves the sign-in page and its assets. The browser posts JSON to the same origin. A code request returns a challenge even for an unlisted address; only the configured mailbox can receive a support code. The six-digit code expires after ten minutes or five failed attempts. Wait at least 60 seconds before requesting another. If the service cannot send a replacement, you can still enter the previous code in the same form until it expires. The portal can send at most two codes per rolling hour, including failed deliveries. Changing the mailbox or restarting the process does not reset that limit. See [mail capacity](../../infrastructure/backend/README.md#grant-or-revoke-access) before selecting a domain.

A successful sign-in replaces the previous session. The host-only cookie is inaccessible to JavaScript. The session expires after 30 minutes even if the portal stays open. Signing out or restarting the process invalidates it. Signing out does not revoke report tokens. To revoke all support access, [remove the mailbox from both application hosts and restart a token-capable backend](../../infrastructure/backend/README.md#grant-or-revoke-access).

The service checks the session and the required permission on every browser read. A separate read-only connection returns up to 25 reports or accounts per page. Reports older than 30 days are hidden even before cleanup. There is no account link. Account lists mask addresses. Search by full address or account ID for device, session and active copy counts and storage usage. Sessions do not indicate whether a device is online. Staged bytes are part of the total. The portal cannot change accounts, retrieve workspace content or display recovery keys.

Signed-in staff with report access manage their own credentials through `POST /api/session`. An empty object checks the session. The `action` values `listTokens`, `createToken` and `revokeToken` return current token metadata; `revokeToken` requires the token `id`. Only `createToken` returns the new token’s ID and one-time secret in `created.id` and `created.secret`. The server binds the owner to the authenticated staff identity, never to a request field. It stores only the token digest, an opaque owner identifier, ID and timestamps in the independent `support` schema. Initialization and exclusive service startup create the schema if absent and reject unexpected layouts.

The [support CLI](../../infrastructure/backend/README.md#read-bug-reports-from-the-command-line) can use a separate bearer token for `POST /api/reports` (optional `after` cursor) and `POST /api/report` (required `id`). It sends JSON to the portal origin with the same origin and CSRF headers as the browser, without cookies. Tokens cannot access accounts or create a session. Both clients use the same report queries and visibility window.

### Diagnostic reports

`POST /v1/account/diagnostic-reports` accepts up to 64 KiB of JSON without a sign-in. Hosted deployments allow five attempts per source per hour, separately from sign-in limits. The [report format](src/reports.rs) includes a random submission ID, a description (up to 4,000 characters, possibly empty) and structured technical details. HTTP 204 confirms storage. Repeating the same ID and payload returns 204 without another row. Changing the payload under the same ID returns 409. At 10,000 retained reports, new submissions return 429. The sync host has no report read endpoint.

The service creates the [diagnostics schema](src/diagnostics.sql) on initialization or on first exclusive service startup against a compatible older store. Grant schema creation rights for that startup. The service checks this schema separately and refuses an unexpected layout. Rolling back to a version without reports leaves the table intact.

Treat `diagnostics.reports` as private, untrusted support data. Unlike encrypted workspace copies, reports are readable by the operator. They have no account link and account deletion does not remove them. At startup and once a minute, the service deletes up to 500 reports older than 30 days. Backups have their own retention schedule.

### Optional PostHog analytics

Hosted mode sends no analytics by default. In production, [configure both application hosts](../../infrastructure/backend/README.md#synchronization-analytics).

For a standalone deployment, add `posthog_token` to the private hosted JSON file, set it to the public project token (`phc_…`) for the intended PostHog EU project and restart the service. A personal API key or malformed token stops startup. Remove the field and restart to disable delivery. Remove it before rolling back to a version that rejects the field.

The setting applies to the whole service, independently of app and website preferences.

The backend sends these events to the [PostHog EU capture endpoint](https://posthog.com/docs/api/capture) after the database commits a new outcome. Reading a receipt or replaying a recorded operation does not count again.

- `sync_account_created`: registration confirmed for a new account.
- `sync_copy_published`: first successful publication of an ordinary copy. Reservations and restarts do not count.
- `sync_device_admitted`: a device joined through pairing. This does not confirm that the device downloaded or applied any changes.
- `sync_pairing_rejected`: the service recorded a pairing admission rejection. The `reason` is `stale_state` or `unusable_proof`.
- `sync_publication_rejected`: the service recorded a publication rejection. The `phase` is `initial` or `update`; the `reason` is `stale_state`, `missing_material`, `capacity` or `invalid_transition`.

Count events, not unique users. All events use the same service identity, `situate-sync-service`, with person profiles and GeoIP enrichment disabled. The backend sends no client IP addresses, account, device or workspace identifiers, content or logs. Delivery uses a bounded in-memory queue without retries. A full queue, shutdown or delivery failure can lower the counts without interrupting synchronization.

### Database layout

[The initial schema](src/schema.sql) separates account access from synchronization:

- `account` holds accounts, devices, sessions, sign-in codes, creation tickets and account deletion proofs.
- `sync.workspaces` tracks each server copy from reservation through deletion. The reservation deadline limits setup, not access to a published copy.
- `sync.workspace_log` orders signed entries by copy and counter. Counter 0 establishes the copy; counter 1 publishes it. Later entries publish revisions, admit devices or replace recovery keys. A signed entry also proves that the operation succeeded. For rejections and actions outside the log, consult `sync.operation_receipts` or, for a restart, `sync.restarts`.
- `sync.encrypted_objects` tracks uploads, retained ciphertext and identifiers whose bytes have been reclaimed. Download leases protect revisions in use.
- `public.service_state` holds the service namespace, clock floors and storage limits and usage. After account deletion, `public.retired_identifiers` prevents reuse of account and copy IDs. The layout version in `public.store_format` is independent of the wire protocol.

Initialization requires an empty database and permission to create schemas. It creates all tables in one transaction. On startup the backend checks the PostgreSQL 17 or 18 catalog and the stored fingerprint. It refuses incompatible databases. To preserve an earlier development database, use a different local project name for the new store.

### Publication history

Each signed publication names a Git target commit. The first publication has no base. Each later base must match the preceding publication’s target, even when device admissions or recovery key changes intervene. The service checks this chain without decrypting workspace content. Clients verify that the encrypted manifest names the signed target and lists only Git packs.

### Unpublished uploads

The service checks for expired uploads on startup and once a minute while running. Each pass removes up to 64 expired units and releases their account and staging usage. On `/v1/sync/records`, staged units expire after 24 hours or, for a provisional copy, at reservation expiry if earlier. An exact retry does not extend a live staging deadline. While a copy accepts uploads, an expired unit ID remains bound to its original length and digest. Inspection never extends a deadline.

### Superseded payloads

The service also sweeps up to 64 eligible payloads per pass. It releases ciphertext only once a later publication no longer needs it and no active download lease protects it. A download lease expires after 15 minutes without renewal. Collection releases both account and server capacity but keeps the unit identities, signed manifests and publication receipts. It does not remove any content referenced by the current revision.

## Publishing the image

[Deploy backend](../../.github/workflows/deploy-backend.yml) publishes and deploys a `linux/amd64` image for application rollouts on protected `main`. The same workflow reloads Nginx for origin-only changes without switching application hosts. See [deployment checks](../../infrastructure/backend/README.md#deploy-and-test) and [recovery](../../infrastructure/production/blue-green/README.md#failed-operations-and-return).

Only the publisher gets `packages: write`. Grant this repository write access to `ghcr.io/getsituate/situate-backend` under **Manage Actions access**. Verify anonymous pulls by digest on both application hosts. The verification job needs read access to pull the installed image for the [upgrade and rollback rehearsal](../../infrastructure/backend/README.md#ingress-verification).

The workflow builds the portal from the same revision and supplies its HTML, assets and license notices as a separate Docker build context. It runs Cargo checks and tests, then exercises the exact image in Compose and through both Caddy proxies with an isolated TLS relay. The publisher loads the tested archive without checking out or rebuilding the source. It checks the registry manifest and records the source SHA, platform, tested image ID and immutable digest in `backend-image-provenance-<run-id>-1`. This receipt is a workflow record, not a signed attestation.

If publication stops after a possible push, inspect `sha-<source-sha>-<run-id>-1` and compare the registry digest with the Docker push receipt in the log. A tag alone does not establish that verification or deployment completed.
