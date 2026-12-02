# Synchronization service container

## Local development

Use Docker Engine 28 or newer with Compose and a local Unix socket, plus `curl`, `openssl`, and Python 3. From the repository root:

```sh
bash services/sync/local-stack.sh --project situate-sync-my-worktree --ready-file /tmp/situate-sync-my-worktree.urls
```

Choose a project name unique to the worktree and a readiness file that does not exist. The script builds the sync image and starts it with PostgreSQL and Mailpit. Once both HTTP endpoints are ready, the file contains the loopback API URL on the first line and the Mailpit inbox URL on the second. PostgreSQL and SMTP are accessible only on the Docker network. Use `example.test` addresses; do not use real email addresses or deployment credentials.

Keep the script running while you use the stack. Ctrl-C stops and removes its containers but retains the PostgreSQL volume. Reuse the same project in the same worktree to reconnect to that volume. Use a new readiness file for each run. After an abrupt termination, inspect the project before restarting. The script refuses to take over existing containers or networks. If no supervisor is still running, remove any stale `/tmp/situate-sync-<project>.lock` directory before starting again.

### Upgrade an existing local store

Stop the local stack with Ctrl-C and wait for it to exit. In the same worktree, use the same project name:

```sh
bash services/sync/local-stack.sh --project situate-sync-my-worktree --migrate-v1-to-v2
```

This runs a one-shot upgrade against the existing volume and stops PostgreSQL when it finishes. After it succeeds, start the stack normally with a new readiness file. If it fails, keep the volume and check the reported error. Do not remove the volume or try `--initialize` on it.

## Smoke tests

Run `bash services/sync/docker-smoke.sh` with the local stack prerequisites, `jq`, and curl 7.82 or newer. The test builds, saves and reloads the sync image. It checks that an empty database requires explicit initialization and creates two synthetic accounts with Mailpit. It stages synthetic binary units, checks publication and retry behavior, and reads back the published head, receipts, and bytes after replacing the PostgreSQL and backend containers while keeping the data volume. It also checks account isolation and session revocation. These checks cover the service HTTP interface, not client encryption or recovery from a network failure.

Pass `--image sha256:<local-image-id>` to run the same smoke test without rebuilding, reloading, or modifying that image. In both modes, the script runs the `postgres-tests` Cargo feature against a separate database on the disposable PostgreSQL instance and removes its test data on exit.

To check the smoke script against loopback HTTP fixtures without Docker, run `python3 services/sync/tests/workspace_smoke_test.py`. This does not exercise the service or PostgreSQL.

## Running the image with PostgreSQL

The image runs as UID and GID `65532`. Set `SITUATE_SYNC_DATABASE_URL` to the PostgreSQL connection URL. Use `--listen 0.0.0.0:8080 --initialize` when initializing a new database; omit `--initialize` for regular starts. Do not enable local mail in a deployment.

When initializing a new store with the image or `local-stack.sh`, set `SITUATE_SYNC_ACCOUNT_BYTES` to a positive decimal byte count to override the default of 1,000,000,000 bytes per account. `SITUATE_SYNC_STAGING_BYTES` caps unpublished bytes within that total. It defaults to the account limit and cannot exceed it. Both limits are stored in PostgreSQL at initialization; changing the environment does not change an existing store.

`GET /healthz` checks liveness; `GET /readyz` checks readiness. If startup refuses a store, verify the database connection before attempting recovery. Normal startup does not upgrade or replace an incompatible store.

To upgrade a v1 database outside the local stack, stop all sync processes that use it, then run the new image with the same database URL and `--migrate-v1-to-v2` as its only argument. It does not open an HTTP listener. The upgrade rejects a running service, a different version, or an unrecognized schema. It preserves stored limits, sessions, ciphertext and publication outcomes. Existing unpublished bytes receive seven days before they are eligible for cleanup. A failed transaction leaves v1 intact; if the upgrade's outcome is uncertain, check `SELECT version FROM public.store_format WHERE id = 1` before retrying. Start the new image after confirming v2. A v1 image cannot open v2.

## Publishing the image

**Publish sync image** publishes a `linux/amd64` image to `ghcr.io/getsituate/situate-sync`. It runs the sync service's Cargo checks and tests, then runs the Compose smoke test with the image it will publish. It does not verify client synchronization, deploy the image, or authorize a hosted pilot.

Before enabling publication in `getsituate/situate`:

- Keep `main` as the protected default branch. Require review of changes to the workflow and service, and disallow force pushes.
- Create the `sync-image-publication` environment. Under **Deployment branches and tags**, choose **Selected branches and tags** and add one branch rule for `main`, with no tag rules. Require at least one reviewer, enable **Prevent self-review**, and disallow administrator bypass. The workflow checks the environment and branch rules through GitHub's API before and after the build, and requires a recorded approval from someone other than the dispatcher. It does not use a configuration variable to enable publication.
- The workflow's `GITHUB_TOKEN` uses `actions: read` to inspect environment rules and approval history and `contents: read` to verify the source. Only the publisher gets `packages: write`. If the dedicated GHCR package already exists, grant this repository write access under **Manage Actions access**. Confirm the intended package visibility separately. No additional token, registry secret, or host credentials are needed.

Dispatch **Publish sync image** on `main` and review the source SHA and successful verification job before approving `sync-image-publication`. GitHub's **Re-run jobs** actions cannot publish; dispatch a fresh run if you need to try again. The tag `sha-<source-sha>-<run-id>-<attempt>` identifies the attempt. Use the immutable `ghcr.io/getsituate/situate-sync@sha256:…` reference from the successful run's summary. The `sync-image-provenance` artifact (named with the run ID and attempt) records the source SHA, target platform, tested image ID, registry digest, and checks. This is a workflow record, not a signed attestation.

If the push or subsequent verification fails, inspect the attempt tag printed in the job log and summary. Compare its registry digest with the Docker push receipt in the log, if one is available, before dispatching again. A tag alone does not establish that publication verification completed.
