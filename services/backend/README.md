# Situate Backend

The backend currently runs the synchronization API. The deferred plugin marketplace is planned for the same deployment, with separate authorization and data access.

## Local development

Use Docker Engine 28 or newer with Compose and a local Unix socket, plus `curl`, `openssl`, and Python 3. From the repository root:

```sh
bash services/backend/local-stack.sh --project situate-sync-my-worktree --ready-file /tmp/situate-sync-my-worktree.urls
```

Choose a project name unique to the worktree and a readiness file that does not exist. The script builds the backend image and starts it with PostgreSQL and Mailpit. Once both endpoints are ready, it publishes a private file with four newline-terminated lines:

1. The sync API URL, `https://127.0.0.1:PORT`, without a trailing slash.
2. The Mailpit inbox URL, `http://127.0.0.1:PORT`, without a trailing slash.
3. The run's public CA certificate in DER form, encoded as standard base64 on a single line.
4. The v1 store namespace, encoded as exactly 64 lowercase hexadecimal characters. The script reads it directly from the run's PostgreSQL container. If the read fails or the result is invalid, the script does not publish the file.

Trust only the supplied CA for this API connection. Do not install it in system trust or reuse it for another run. Restart the stack before its seven-day certificate expires. PostgreSQL and Mailpit's SMTP listener are accessible only on the Docker network. By default, the service sends all codes to Mailpit, which does not forward them to the recipient's inbox. Use `example.test` addresses for routine testing.

Keep the script running while you use the stack. Ctrl-C stops and removes its containers but retains the PostgreSQL volume by default. Reuse the same project in the same worktree to reconnect to that volume. Use a new readiness file for each run. After an abrupt termination, inspect the project before restarting. The script refuses to take over existing containers or networks. If no supervisor is still running, remove any stale `/tmp/situate-sync-<project>.lock` directory before starting again.

Each start builds the current checkout using Docker's build cache. The development console uses the same project for both actions:

- **Situate Backend** (`S`) keeps the existing database. Startup never migrates or resets an incompatible store.
- **Reset backend DB** (`B`) asks for confirmation and passes `--reset-database`. After the build succeeds, the script deletes the project's PostgreSQL volume and starts with an empty replacement. The new volume persists across restarts. **The script itself does not prompt.** Once deleted, the old data is gone even if startup fails.

For a separate temporary database, run the script with `--disposable` and an unused project name. Shutdown removes only that run's volume.

### Read the server logs

Use the stack's project name to select its backend container:

```sh
docker logs --follow "$(docker ps --quiet \
  --filter 'label=com.docker.compose.project=situate-sync-my-worktree' \
  --filter 'label=com.docker.compose.service=backend')"
```

The server writes one JSON event per line to stdout. Set `SITUATE_BACKEND_LOG_LEVEL=debug` before starting `local-stack.sh` to include routine health checks, mail acceptance, and transport diagnostics. `SITUATE_SYNC_LOG_LEVEL` still works when the backend setting is unset. The default is `info`; `warn`, `error`, `trace`, and `off` are also accepted. Startup and migration errors still print a CLI diagnostic to stderr. The local Compose stack rotates logs and can drop entries if its log buffer fills.

Filter by `event`, `level`, or `span.route`. An `http_request_completed` event records the status and time to produce the HTTP response, not whether the client received it. `span.request_id` correlates events within one server process. For `/v1/sync/records`, `span.operation` identifies the decoded operation, and `span.outcome` and `span.reason`, when present, distinguish results such as rejected publications from HTTP transport errors. A `committed` receipt may describe an operation accepted earlier.

Logs use route templates and bounded categories rather than raw paths, addresses, headers, request bodies, workspace identifiers, or secrets. Collectors can consume the JSON stream without changing the service. The service does not send logs to an external destination.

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

### Upgrade an existing local store

The current backend cannot open a v16 test store that predates workspace names and hostnames. Use a new local stack project to preserve the old volume. If you no longer need its data, choose **Reset backend DB** in the development console.

To upgrade a supported earlier store, stop the local stack with Ctrl-C and wait for it to exit. In the same worktree, use the same project name:

```sh
bash services/backend/local-stack.sh --project situate-sync-my-worktree --migrate-v15-to-v16
```

For an earlier store, finish each preceding step in order, starting at its current schema version. Each command reads the database identity from the PostgreSQL container that mounts the project's volume, runs a one-shot upgrade, and stops PostgreSQL when it finishes. Normal startup does not migrate the store. After the last step succeeds, restart the stack with a new readiness file or press `S` in DevTUI. If an upgrade fails, keep the volume and check the reported error. Do not remove the volume or try `--initialize` on it.

## Smoke tests

Run `bash services/backend/docker-smoke.sh` with the local stack prerequisites, `jq`, and curl 7.82 or newer. The test builds, saves and reloads the backend image. It verifies HTTPS with the run's CA, rejects an unrelated CA, checks that an empty database requires explicit initialization, and creates two synthetic accounts with Mailpit. It stages synthetic binary units, checks publication and retry behavior, and replaces both the PostgreSQL and backend containers without replacing the volume. It verifies that the replacement rejects the previous CA, that cleanup released an abandoned upload's quota, and that the published head, receipts, bytes, and v1 store identity survived. A second disposable store accepts its own namespace and rejects the first store's for v1 identification and reservation, even with working TLS and an active session. The smoke test also checks account isolation and session revocation. These checks cover the service API, not client encryption or recovery from a network failure.

Pass `--image sha256:<local-image-id>` to run the same smoke test without rebuilding, reloading, or modifying that image. In both modes, the script runs the `postgres-tests` Cargo feature against a separate database on the disposable PostgreSQL instance and removes its test data on exit.

To check the smoke script against loopback HTTPS fixtures without Docker, run `python3 services/backend/tests/workspace_smoke_test.py`. This does not exercise the service or PostgreSQL.

On macOS, run `bash services/backend/native-workspace-smoke.sh` with the local stack prerequisites and the client Rust and Volta toolchains. It uses two native client sessions with separate application data and test vaults. One publishes an encrypted workspace; the other signs in to the same account, uses the recovery key, and restores the verified workspace to a separate new folder. The test reopens it through the storage APIs and checks file history, conversations, and detached drafts. It waits for the email resend interval. No app window opens or workspace registers, and no existing PostgreSQL volume or real credentials are used.

## Running the image with PostgreSQL

The image runs as UID and GID `65532`. Set `SITUATE_SYNC_DATABASE_URL` to the PostgreSQL connection URL. Use `--listen 0.0.0.0:8080 --initialize` when initializing a new database; omit `--initialize` for regular starts. Do not enable local mail in a deployment. For local mail, set `SITUATE_SYNC_LOCAL_TLS_CERT_FILE` and `SITUATE_SYNC_LOCAL_TLS_KEY_FILE` to absolute paths to PEM files, or use `--allow-local-http` with a loopback listener for standalone tests. Compose always uses TLS.

When initializing a new store with the image or `local-stack.sh`, set `SITUATE_SYNC_ACCOUNT_BYTES` to a positive decimal byte count to override the default of 1,000,000,000 bytes per account. `SITUATE_SYNC_STAGING_BYTES` caps unpublished bytes within that total. It defaults to the account limit and cannot exceed it. Both limits are stored in PostgreSQL at initialization; changing the environment does not change an existing store.

`GET /healthz` checks liveness; `GET /readyz` checks readiness. If startup refuses a store, verify the database connection before attempting recovery. Normal startup does not upgrade or replace an incompatible store.

### Upgrade an existing database

Stop all sync processes that use the database. From a trusted admin connection to the intended database, independent of the upgrade URL, run:

```sql
SELECT c.system_identifier || ':' || d.oid
FROM pg_catalog.pg_control_system() c, pg_catalog.pg_database d
WHERE d.datname = pg_catalog.current_database();
```

Run the new image with `--migrate-v15-to-v16 <system-identifier>:<database-oid>` and a direct `SITUATE_SYNC_DATABASE_URL` to that server, not a transaction pooler. For earlier stores, run each preceding step in order (`--migrate-v1-to-v2`, `--migrate-v2-to-v3`, `--migrate-v3-to-v4`, `--migrate-v4-to-v5`, `--migrate-v5-to-v6`, `--migrate-v6-to-v7`, `--migrate-v7-to-v8`, `--migrate-v8-to-v9`, `--migrate-v9-to-v10`, `--migrate-v10-to-v11`, `--migrate-v11-to-v12`, `--migrate-v12-to-v13`, `--migrate-v13-to-v14`, `--migrate-v14-to-v15`, as applicable) with the same identity and URL. These commands open no HTTP listener. Each compares both identity values on the upgrade connection. A physical clone or promoted replica can share both values with the original; independently verify the server and volume as well.

Run the upgrade as the owner of the affected PostgreSQL objects or a role with equivalent permissions. The upgrade creates, alters, or removes schema objects depending on the starting version. It also requires `EXECUTE` on `pg_catalog.pg_control_system()`. A lookup failure, identity mismatch, running service, wrong schema version, or unrecognized schema stops the upgrade.

All steps preserve limits, sessions, ciphertext and publication outcomes. The v1-to-v2 step gives existing unpublished bytes a fresh seven-day grace period. The v2-to-v3 step adds a separate reservation store without converting legacy copies or grants. The v3-to-v4 step adds ordinary genesis storage without rewriting reservations, their deadlines, or the deployment namespace. The v4-to-v5 step adds v1 staging. It preserves committed genesis and replaces any rejected genesis attachment with an exact request digest so receipts remain usable without retaining the rejected ciphertext. The v5-to-v6 step adds signed first-publication records and preserves unpublished units and their deadlines. The v6-to-v7 step adds storage for recovery challenges and admissions. The v7-to-v8 step adds subsequent publication receipts and permits recovery admissions to follow those publications. The v8-to-v9 step adds restart reservations and scoped verification records without rewriting existing signed entries or staged bytes. The v9-to-v10 step adds restart cutover receipts and supersession records. The v10-to-v11 step adds pairing attempts, receipts, and signed admissions without rewriting existing entries. The v11-to-v12 step adds copy management receipts. The v12-to-v13 step adds scoped copy deletion and its verification records. The v13-to-v14 step verifies and saves genesis recovery descriptors separately from the current attachments, so a replacement can discard obsolete ciphertext without invalidating the signed log. The v14-to-v15 step adds account deletion verification and non-reuse records without deleting existing accounts or copies. The v15-to-v16 step adds download leases, tracking for superseded payloads, and tables for display names. It does not mark existing payloads for collection. Each step commits as a single transaction. If the outcome is uncertain, check `SELECT version FROM public.store_format WHERE id = 1` on the intended database before retrying. Start the new image after confirming v16; older images cannot open it. Use a client that supports download leases.

### Unpublished uploads

The service checks for expired uploads on startup and once a minute while running. Each pass removes up to 64 expired units and releases their account and staging usage. On `/v1/sync/records`, staged units expire after 24 hours or, for a provisional copy, at reservation expiry if earlier. An exact retry does not extend a live staging deadline. While a copy accepts uploads, an expired unit ID remains bound to its original length and digest. On `/v1/copies`, unpublished units have a seven-day lifetime that an accepted exact retry can refresh. Inspection never extends a deadline.

### Superseded payloads

The service also sweeps up to 64 eligible payloads per pass. It releases ciphertext only once a later publication no longer needs it and no active download lease protects it. A download lease expires after 15 minutes without renewal. Collection releases the corresponding account usage but keeps the unit identities, signed manifests and publication receipts. It does not remove any content referenced by the current revision.

## Publishing the image

**Publish backend image** publishes a `linux/amd64` image to `ghcr.io/getsituate/situate-backend`. It runs the backend's Cargo checks and tests, then runs the Compose smoke test with the image it will publish. It does not verify client synchronization, deploy the image, or authorize a hosted pilot.

Before enabling publication in `getsituate/situate`:

- Keep `main` as the protected default branch. Require review of changes to the workflow and service, and disallow force pushes.
- Create the `backend-image-publication` environment. Under **Deployment branches and tags**, choose **Selected branches and tags** and add one branch rule for `main`, with no tag rules. Require at least one reviewer, enable **Prevent self-review**, and disallow administrator bypass. The workflow checks the environment and branch rules through GitHub's API before and after the build, and requires a recorded approval from someone other than the dispatcher. It does not use a configuration variable to enable publication.
- The workflow's `GITHUB_TOKEN` uses `actions: read` to inspect environment rules and approval history and `contents: read` to verify the source. Only the publisher gets `packages: write`. If the dedicated GHCR package already exists, grant this repository write access under **Manage Actions access**. Confirm the intended package visibility separately. No additional token, registry secret, or host credentials are needed.

Dispatch **Publish backend image** on `main` and review the source SHA and successful verification job before approving `backend-image-publication`. GitHub's **Re-run jobs** actions cannot publish; dispatch a fresh run if you need to try again. The tag `sha-<source-sha>-<run-id>-<attempt>` identifies the attempt. Use the immutable `ghcr.io/getsituate/situate-backend@sha256:…` reference from the successful run's summary. The `backend-image-provenance` artifact (named with the run ID and attempt) records the source SHA, target platform, tested image ID, registry digest, and checks. This is a workflow record, not a signed attestation.

If the push or subsequent verification fails, inspect the attempt tag printed in the job log and summary. Compare its registry digest with the Docker push receipt in the log, if one is available, before dispatching again. A tag alone does not establish that publication verification completed.
