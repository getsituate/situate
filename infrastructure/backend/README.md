# Synchronization backend deployment

[Deploy backend](../../.github/workflows/deploy-backend.yml) builds, tests and installs the backend on the existing hosting VM when its image inputs change on protected `main`. The public sync API uses `https://sync.getsituate.com`. Once the route opens, anyone can request a sign-in code, even when released apps do not offer synchronization. Use synthetic workspaces for qualification.

## Create the public package before the first installation

GitHub creates container packages as private. If `ghcr.io/getsituate/situate-backend` does not exist, create it before attaching storage so the host can pull it without registry credentials.

1. Restrict `backend-image-publication` to the branch `main` only. Leave `BACKEND_VOLUME_ID` and `BACKEND_DEPLOY_ENABLED` unset.
2. Set repository variable `BACKEND_PACKAGE_SETUP_SHA` to the full current protected `main` commit. Dispatch **Deploy backend** on `main` with `prepare-package`. This runs the normal image checks and publisher without contacting the hosting VM.
3. Remove `BACKEND_PACKAGE_SETUP_SHA` after the run. Check the [publication receipt](../../services/backend/README.md#publishing-the-image) and all package versions before [making the package public](https://docs.github.com/en/packages/learn-github-packages/configuring-a-packages-access-control-and-visibility). GitHub does not allow reversing this change.
4. Verify an anonymous pull of the recorded digest with an empty Docker configuration. The later `bootstrap` run tests and publishes its own image before installing it.

## Prepare the host

1. Before merging changes to [hosting inputs](../production/hosting-inputs.mjs), check `HOSTING_PRODUCTION_ENABLED`. A push to main can replace the VM. Qualify the [immutable host](../production/immutable/README.md) and obtain separate cutover approval first. The image contains the receiver, pinned PostgreSQL and Caddy images, but no backend keys, database or active timer.
2. Pause hosting changes during initial setup. Confirm CPU, memory, disk, SMTP egress and backup capacity. Allow for the 8 GiB ciphertext ceiling, PostgreSQL and WAL overhead, temporary files, image archives, and a complete encrypted dump on the system disk. Reserve capacity for public traffic. Do not proceed if the ingress subnet `172.30.94.0/29` overlaps another route.
3. After cost and storage approval, attach one new delete-protected volume in `nbg1` to the verified host, with automount off. Use a name starting with `getsituate-backend-`, labels `application=getsituate` and `environment=production`, and an empty ext4 filesystem. Never reformat an existing device. Verify the provider ID against `/dev/disk/by-id/scsi-0HC_Volume_ID`. Mount it at `/srv/situate-backend` with `rw,nodev,nosuid,noexec` and set the mounted root and its new `private/` directory to root-owned mode `0700`. Set repository variable `BACKEND_VOLUME_ID` to the decimal ID for both workflows. Keep it set through every host change.
4. Provision the following files in `private/` outside Git, initially owned by root with mode `0600`:
   - `project-id`: stable inventory identifier. `sync.pub` and `rollout.pub`: distinct, dedicated Ed25519 public keys, without comments. Never reuse a hosting or publisher key.
   - `keys.json`: a JSON object with `CODE_KEY`, `DB_PASSWORD` and `PROBE_KEY`. Generate each independently from 32 random bytes encoded as 64 lowercase hex digits. Keep a recoverable copy outside the host. Reuse the same values across updates and host replacements.
   - `hosted.json`: [hosted configuration](../../services/backend/README.md#hosted-mode) with `trusted_peer` set to `172.30.94.2`, `"allowed_emails": "all"` and an authenticated EU SMTP relay. Verify implicit TLS egress (usually 465), relay name and CA, domain authentication, processing terms and disabled tracking before sending. Port 587 with STARTTLS is not interchangeable.
   - `backup.env` and `backup-alert.env`: [backup settings](backups.md), omitting the generated namespace and Compose project. For a private GHCR package, supply a Docker `config.json` with read-only access to that package. Do not use a publisher token.
5. On the host, run `sudo /usr/local/lib/situate/backend-host.py prepare ID` once. It checks the mount and supplied keys, grants UID 65532 read access to the hosted file and records the empty target. Treat its JSON output as private. Compare it with the approved inventory; the database IDs exist only after bootstrap.

## Deploy and test

Restrict both `backend-image-publication` and `backend-production` to the branch `main`, with no tags or required reviewers. Check [GHCR access](../../services/backend/README.md#publishing-the-image). Set these secrets in `backend-production`:

- `BACKEND_HOST_CA`: the independently verified Ed25519 **public** key of the hosting SSH certificate authority, without a comment. Never copy the signing key.
- `BACKEND_DEPLOY_KEY`: the private key corresponding to `rollout.pub`. SSH forces the deployment receiver and denies forwarding.
- `BACKEND_TARGET`: the private JSON from `prepare` for first installation. After bootstrap, replace it with the complete binding from `sudo /usr/local/lib/situate/backend-host.py target ID`, including the PostgreSQL identifiers. An approved [ingress change](../production/immutable/README.md#change-the-admin-route) requires a new, independently verified binding.

With hosting enabled and the empty target prepared, set repository variable `BACKEND_DEPLOY_ENABLED=true`. Run **Deploy backend** on current `main` with `bootstrap`. Only this operation initializes an empty store. It restarts the backend without initialization. Verify `sudo /usr/local/lib/situate/backend-host.py check ID`, update `BACKEND_TARGET` and verify the [first backup and isolated restore](backups.md). Ordinary pushes cannot initialize a store and will fail until the complete binding is in place.

### Synchronization analytics

The [PostHog events](../../services/backend/README.md#optional-posthog-analytics) are off by default. Before enabling them, publish the privacy notice for [server-side analytics](../../website/legal/review.md#synchronization-service-analytics) and verify that the [hosting image](../production/immutable/README.md) includes the deployment receiver that updates `hosted.json`.

To enable delivery, set `BACKEND_POSTHOG_ENABLED=true` in the `backend-production` GitHub environment. The protected deploy step uses the existing `SITUATE_POSTHOG_TOKEN` repository variable for the Situate PostHog EU project. This is a public project token, not a personal API key. The step sends it over SSH to the host, which replaces the private `hosted.json` before starting the backend. The image build, publication and smoke tests do not need the token.

Unset the flag to disable delivery. A change to either variable takes effect only at the next bootstrap or rollout that installs an image. Changing a variable alone does not trigger a deployment, and a rollout with unchanged image inputs skips installation.

To disable analytics without changing images, unset the flag first and wait for any active deployment to finish. On the serving host, run the following commands with the backend volume ID. This briefly interrupts synchronization. The `disable-analytics` command only works while the service is stopped and removes just the analytics token. If any step fails, inspect the host before proceeding.

```sh
sudo /usr/local/lib/situate/backend-host.py stop ID
sudo /usr/local/lib/situate/backend-host.py disable-analytics ID
sudo /usr/local/lib/situate/backend-host.py start ID
sudo /usr/local/lib/situate/backend-host.py check ID
```

### Open the public route once

Bootstrap leaves the public route closed. Complete the [delivery gates](#delivery-gates) and obtain approval for production DNS and public access before proceeding.

1. Check for existing records at `sync.getsituate.com`. Create a CNAME to `getsituate.com.` only if the name is unused. Do not copy the VM addresses: the alias follows the apex A and AAAA records during host replacement.
2. Check the certificate and source address handling for both IP families. Before activation, an unauthenticated HTTPS GET of `/v1/sync/events` must return 503. Public `/readyz` and `/healthz` must return 404. Do not disable certificate checks or send real sign-in requests to test reachability.
3. Confirm the SMTP provider's sending limits and abuse response. The service permits up to five code requests per address and 512 across the store per hour. Provider limits may be lower. Confirm the privacy notice and support contact cover account processing, email delivery, storage and backups.
4. After the first verified upload and isolated restore, run `sudo /usr/local/lib/situate/backend-host.py open-public ID` as the operator. This checks the running deployment, monitoring and closed HTTPS route, records activation in the journal and expects 401 from the unauthenticated event route. Verify that result externally over IPv4 and IPv6 and check the website and both feeds.
5. If activation fails, inspect the journal, gate files, socket and TLS state before taking further action. Use `stop ID` on a settled service to suspend access. Do not edit the journal or create gate files manually.

### Manage admin access

When enabled, the portal at `https://admin.getsituate.com/` lets one authorized operator read bug reports and sync account metadata in a normal browser. The portal shares the backend process and public admission gate with sync, but uses a separate sign-in and session. The private test tunnel cannot serve the portal. Neither a sync account nor `allowed_emails` grants admin access. Leave `admin_email` **absent** until activation.

#### Verify the route with access disabled

1. Obtain separate approval for the hostname, DNS, certificate issuance and access to diagnostic reports and sync account metadata. Check for existing records and conflicting uses of `admin.getsituate.com`. If the name is unused, create the [admin CNAME](../production/README.md#dns-records) in Hetzner. If it already points to `getsituate.com.`, leave it in place. Stop on any conflict.
2. For an existing sync-only host, follow the [two-stage route change](../production/immutable/README.md#change-the-admin-route), including the target update. Verify that the installed backend image supports the portal and that the [public route](#open-the-public-route-once) is open. Do not repeat `open-public` or change the journal.
3. From an authorized external client, confirm the alias resolves to the serving host over **both IPv4 and IPv6**. Verify that the certificate covers the admin hostname and chains to a trusted root. Run the checks below without cookies. Do not follow redirects or disable certificate checks. A closed public gate returns 503, which does not tell you whether the mailbox is configured.

```sh
for family in -4 -6; do
  curl -q "$family" --noproxy '*' -sS --max-time 12 -o /dev/null -w '%{http_code}\n' \
    https://admin.getsituate.com/
  curl -q "$family" --noproxy '*' -sS --max-time 12 -o /dev/null -w '%{http_code}\n' \
    -H 'Origin: https://admin.getsituate.com' -H 'X-Situate-CSRF: 1' \
    -H 'Content-Type: application/json' --data '{}' https://admin.getsituate.com/api/session
done
```

With access disabled, expect **404, 404** for each address family. With access enabled, expect **200, 401**: the sign-in page is public, but there is no session. Neither request sends mail. Check that the admin host returns 404 for `GET /v1/sync/events`, `/readyz` and `/healthz`. The sync host must still return 401 for unauthenticated `GET /v1/sync/events` and 404 for the same session POST.

#### Grant or revoke access

Use a publicly known company domain, not a shared email provider. While the portal is enabled, the service reserves two of the 512 hourly sends for support. Sync can use 510 sends per hour, up to three per address on the staff domain and five per address elsewhere. The lower limit applies to every address on the staff domain, so throttling can reveal the domain but not which mailbox has access. Confirm these limits before activation. Existing sends can delay the first code. Failed deliveries count toward the limit.

Schedule a brief customer sync outage. Stopping the backend also interrupts sign-in and report submission. Wait for deployments to finish and keep other operators and automation from changing the host. On the verified serving VM, substitute the backend volume ID for `ID`:

1. Run `sudo /usr/local/lib/situate/backend-host.py check ID`, then `sudo /usr/local/lib/situate/backend-host.py stop ID` if running. Confirm `operation` is `stopped` in the private journal `/srv/situate-backend/deployment.json` before editing.
2. Privately edit `/srv/situate-backend/private/hosted.json`. To grant access, add one top-level field with the approved individual mailbox, for example `"admin_email": "operator@example.test"`. Match the case of the part before `@` when signing in. To revoke all access, **remove `admin_email`**. The next hosted startup deletes tokens that no longer belong to the configured mailbox. A list, wildcard, bare domain or `null` makes the configuration invalid. Preserve all other settings.
3. Validate the JSON and mailbox before restarting. A malformed file can keep sync offline. Verify UID and GID `65532` and mode `0400` on the replacement, then rename it atomically in the same root-only directory. Keep the file, address, codes and cookies out of command lines, logs, tickets and Git.
4. When authorized to resume, run `sudo /usr/local/lib/situate/backend-host.py start ID`, then `sudo /usr/local/lib/situate/backend-host.py check ID`. Do not start a deliberately paused service without approval. Repeat the checks above. If startup fails, follow [recovery](#recovery); never create gate files by hand.
5. After activation, use the approved mailbox to request a code in a normal browser. With authorized test data, verify read-only access and sign-out. After revocation, reload a previously signed-in browser and verify that the old session cannot read data. Confirm sync still works. Removing DNS alone does not revoke access.

Changing the mailbox needs no new image or VM. Updates to the analytics setting preserve `admin_email`. Before reverting the proxy routes or downgrading to a backend without report tokens, remove `admin_email` and start the **token-capable** backend once. Verify readiness and that the portal is unavailable before switching versions. Older images cannot delete tokens and may reject the setting. If you already rolled back without this step, start the next token-capable image **without** `admin_email` before granting access again. Otherwise, restoring the same mailbox can reactivate unexpired tokens. For a planned downgrade, allow an hour after revocation for the last support sends to expire. Older images count them against the store limit but not the individual address limit. For a route rollback, follow [the reverse handoff](../production/immutable/README.md#reverse-a-completed-change).

#### Read bug reports from the command line

Use the [support CLI](../../tools/situate-support.mjs) from a trusted checkout with the repository’s pinned Node.js version. Each token grants the portal operator read access to **all reports from the last 30 days**, not just one report. It grants no account access. Check that the workstation, agent and model provider are approved for private diagnostic data. The CLI writes JSON to stdout without caching it. Terminal scrollback, shell history and agent sessions can retain identifiers and report content.

1. Sign in at `https://admin.getsituate.com`. Open **Report tokens** and select **Create token**. Each token expires after 30 days. You can have up to 16 active tokens.
2. Set `SITUATE_SUPPORT_TOKEN` in the [worktree root’s private `.env`](../../docs/development/README.md#local-environment-files-in-worktrees). An environment variable takes precedence, even when empty. CI uses only the environment. Never paste the token into a command, issue or chat.
3. Close the dialog and clear the clipboard. The portal shows the secret only once. If you lose it, revoke the token and create another. Use the commands below to read summaries or open one report. Replace the sample ID with the requested report ID.

```sh
node tools/situate-support.mjs reports list
node tools/situate-support.mjs reports list --since 7d --platform macos
node tools/situate-support.mjs reports show 00000000-0000-4000-8000-000000000001
```

Each list request reads one page of up to 25 summaries, newest first. Filters apply to that page. Repeat the same options with `--after=CURSOR` using the returned `next` value until it is null, even if a filtered page is empty. The service limits bearer reads to 60 per key, 120 per source and 600 overall per rolling minute. HTTP 429 indicates throttling. Request logs include `report_key_id` for recognized, unexpired credentials.

Record the token ID shown at creation so you can identify the credential later. To revoke one token, open **Report tokens**, find it by ID and creation time, then select **Revoke** and confirm. New requests with that token return HTTP 401. Signing out or unsetting the variable does not revoke a token. To rotate, update each worktree and verify the replacement before revoking the old token. Neither operation requires a backend restart.

### Automatic updates

On each push to `main`, the workflow waits for verified hosting. The inventory job uses the existing `HCLOUD_TOKEN` in `hosting-production` for GET requests only. Keep this write-capable token in that environment. The deployment job receives a digest binding the hosting operation, server and volume. A replacement VM needs a valid hosting certificate and a matching inventory. The database, mount, volume and ingress must still match the pinned target.

The workflow compares [backend image inputs](deploy.py) with the last delivery revision in the host journal. These include the Rust sources, Dockerfile, portal sources, build tools and shared client lockfile. The backend image serves the compiled portal. Publishing the website does not update it. A later push picks up an outstanding change even if the latest commit touched only documentation. When the inputs match or an operator has stopped the backend, no image is built or published and no service restarts.

For an update, the workflow rehearses the upgrade and rollback with the installed image and a disposable store. It publishes only the tested image and deploys its immutable digest in the same run. The host pulls and verifies the candidate before shutting down the running service. It keeps the installed image archive until the candidate passes the live checks. No separate release, approval or per-image secret is needed.

If a run fails, inspect the attempt tag, hosting operation and host journal before retrying. Use a fresh `rollout` on current `main` for an outstanding change, not **Re-run jobs**. A pending operation blocks delivery. See [Recovery](#recovery) before intervening.

### Test the private connection

Obtain only the public CA certificate (`tls/caddy/pki/authorities/local/root.crt` on the backend volume) and the namespace from the settled journal through an authenticated operator channel. Verify the CA digest against the journal. Using a separately pinned host key, open the test tunnel:

```sh
ssh -N -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes -o ExitOnForwardFailure=yes \
  -i "$TEST_KEY" -L 127.0.0.1:25443:127.0.0.1:25443 situate-sync@getsituate.com
```

Run the [two-profile macOS VM journey](../../docs/development/testing.md#private-service-upgrade-with-two-vm-profiles) only with approval for real test email. The tunnel account has no shell. Its peers share a source budget; the forwarded address does not identify a person.

## Stop, restart and handoff

Use `sudo /usr/local/lib/situate/backend-host.py stop ID` to close access and stop the private gateway and backend. PostgreSQL, nightly backups and public hosting remain running. Use `start ID` to resume. After public activation this reopens the public route. Stopping the service preserves customer accounts and sync sessions. The admin session expires after 30 minutes. Signing out, signing in again or stopping the backend ends it sooner.

On the verified serving VM, [boot recovery](../production/immutable/README.md#restart-the-serving-vm) mounts the existing volumes and checks the store automatically. If it stops, inspect the mounts, journal, Docker state and volume ownership before intervening. Use `boot ID` manually only after reconciling the host and confirming an empty backend mountpoint and a running website. Both reboot recovery and host replacement preserve an intentional stop: PostgreSQL, monitoring and backups run, but only `start ID` reopens access. After starting, use `rollout` or the next push to pick up outstanding changes. Do not use it to recover an interrupted deployment. For replacement, the [hosting workflow](../production/immutable/README.md) suspends the writer and timers, transfers the original volume and resumes from its cached image. A failed or interrupted transfer requires reconciliation of both volumes and the private receipt. Never attach a second writer or initialize a replacement database.

## Delivery gates

1. **Authenticate the publication evidence.** The deployment job takes the tested image ID and observed store format from verification, and the digest and receipt hash from publication. It downloads `backend-image-provenance-<run-id>-1` from the same **Deploy backend** run, checks the extracted receipt bytes and verifies the raw registry manifest against both the digest and the tested ID. For an offline check, obtain the expected values separately from the files under test. Consistent local files alone do not prove their origin.
2. **Select the target.** Review the Hetzner project and server, the independently verified SSH host key, the named Compose project and service, the PostgreSQL instance and storage mount, and the intended ingress authority, route and TLS trust. Verify network isolation, free space and account quota. Determine the infrastructure owner and, if Terraform manages the target, verify workspace identity, state and lock before proposing changes. Plan review and apply authorization are separate. Do not infer the sync endpoint from website DNS or reuse the website or update publisher's credentials, state, or approval.
3. **Check compatibility.** The [gateway test](#ingress-verification) verifies the candidate with synthetic accounts. The host compares PostgreSQL version, schema version and both fingerprints with the live store before switching. Test schema or data migrations separately on representative retained data, including recovery after interruption. Startup does not migrate the account or synchronization schema. It creates the separate [diagnostic report](../../services/backend/README.md#diagnostic-reports) and [support credential](../../services/backend/README.md#support-portal) schemas if absent. Initialization cannot recover an incompatible store.
4. **Fence changes, then check live state.** The deploy workflow serializes with hosting and uses an exclusive target lock. The service's PostgreSQL lock only guards service instances. Under the deployment fence, observe the named Compose service's actual container and image ID, matching it to the running image's immutable manifest rather than the configured reference. Independently follow the effective database connection from that container to the authoritative database and its mounted volume; verify ingress targets that same container, and reconcile the journal against the same observation. Keep the fence through the change and persist a pending operation before mutation. Transfer traffic only after liveness, readiness and an authenticated HTTPS smoke through the intended route. Verify that the website, redirects, and current download and update feeds are unchanged. Keep a sync-only stop path. Scope pull, deploy and runtime access separately; keep secrets and evidence out of Git and logs.
5. **Verify readiness before public activation.** Without an explicit mail mode, the HTTP service exposes probes only. Do not expose local mail routes. Before external access, verify source and email limits, quota and storage alarms, privacy-safe diagnostics, a support contact and the [independent protocol review and compatibility checks](../../docs/architecture/08-cross-cutting-concepts/encrypted-git-synchronization.adoc). The desktop flag only changes visibility. Verify the [nightly backup and isolated restore](backups.md) before opening access. Keeping a volume across deployments does not protect against its loss.

## Notification stream at the ingress

Before enabling [server-sent events](../../services/backend/README.md#notification-stream) on a hosted route, test the exact ingress and backend image with synthetic sessions. Forward `GET /v1/sync/events` and its authorization header over the trusted connection without logging credentials. Disable caching, response buffering and compression for this route. Keep the records API’s request and size limits in place.

Verify that `ready` arrives promptly and that heartbeat comments reach an idle client every 20 seconds. The macOS client allows 12 seconds for response headers and closes a stream after 60 seconds without a complete event or heartbeat. Test a publication, sign-out, backend restart and loss of the stream while ordinary transfers continue.

Measure memory, file descriptors, reconnect rates and records latency at the listener limit. Leave room for new handshakes and ordinary traffic on both sides of the proxy. The offline preflight does not exercise streaming or establish capacity.

## Ingress verification

The [public proxy](host/sync.caddy) terminates HTTPS for sync and forwards account, record and event requests over a root-only Unix socket. It mounts the socket directory read-only. The [backend gateway](host/Caddyfile) also has a private HTTPS listener on host loopback. That listener uses its peer's IP and does not provide admin access.

- **Before the switch or after reversal (sync only):** The public proxy sets the client IP and strips the probe header. It does not serve the admin hostname.
- **After the switch (sync and portal):** The proxy also sets the canonical host and strips incoming admin and forwarding headers. On the admin hostname it forwards only the sign-in page, approved assets and specific API POST requests. The gateway adds the admin marker only for these public admin routes.

[Compose](host/compose.yaml) publishes no application or database ports. Verify that only the gateway and backend occupy the ingress network. The backend accepts source addresses only from the gateway. The source limiter resets on restart; customer mail budgets persist in PostgreSQL.

Cache the pinned PostgreSQL, Caddy and Mailpit images and the two distinct Linux backend images on the local Docker Engine. Run the command that matches the checked-out routes from the repository root. Use full local `sha256:` image IDs. For a first installation, omit `--previous` and its value.

**Sync-only routes** (before the switch or after reversal): the test checks that the admin site does not accept a TLS connection. Do not pass `--browser`.

```sh
node tools/run-coordinated.mjs -- python3 -B infrastructure/backend/hosted_smoke.py \
  "$IMAGE_ID" --previous "$PREVIOUS_IMAGE_ID"
```

**Portal routes:** install the client dependencies and matching Playwright Chromium to check sign-in and the report and account views in the browser.

```sh
node tools/run-coordinated.mjs -- python3 -B infrastructure/backend/hosted_smoke.py \
  "$IMAGE_ID" --previous "$PREVIOUS_IMAGE_ID" --browser
```

Omit `--browser` for HTTP checks alone. Both configurations use disposable storage, local TLS and isolated Mailpit delivery. The portal test enables the mailbox on the candidate, creates and revokes a token, compares bearer and browser session results and removes the mailbox setting before returning to the predecessor. Both update checks verify the same sync session and event stream across the switch. On success it prints the observed PostgreSQL format. This does not test public DNS, certificate issuance or a host replacement.

## Offline checker

Run from the repository root with Python 3 (standard library only):

```sh
python3 -B infrastructure/backend/preflight.py backend-image-provenance.json manifest.json preflight-input.json
python3 -B -m unittest discover -s infrastructure/backend -p 'test_*.py'
```

Pass the unmodified workflow receipt, the raw registry manifest, and a private JSON object containing independently reviewed and observed evidence. Use the same deployment fence and journal generation for the live observations, not two copies of unchecked inventory. Do not include credentials, connection strings or private key material.

| Field      | Value                                                                                                                               |
| ---------- | ----------------------------------------------------------------------------------------------------------------------------------- |
| `action`   | `rollout`.                                                                                                                          |
| `review`   | Independently pinned `image_ref`, `source_sha`, `run`, `receipt_sha256`, and a `qualification` object.                              |
| `target`   | Reviewed binding: the host, Compose, storage and ingress fields listed below.                                                       |
| `fence`    | `observation_id` unique to the fenced capture, and `journal_generation` read from the settled journal.                              |
| `live`     | `host`, `container`, `store`, `ingress`, and `journal` observation objects. Each includes the `fence` object.                       |
| `current`  | Last settled deployment: `target`, `journal_generation`, `container_id`, `image_id`, `image_ref`, `postgres_version_num`, `schema`. |
| `previous` | Immediate predecessor in the same journal, using the same fields as `current`, or `null` if there is none.                          |

| Evidence object        | Fields in addition to `fence` for live observations                                                                                                                                   |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `live.host`            | `project_id` (stable private inventory identifier), `server_id`, `host_key_sha256`, `platform`.                                                                                       |
| `live.container`       | `compose_project`, `compose_service`, `container_id`, `image_id`, `image_ref`.                                                                                                        |
| `live.store`           | `volume_id`, `storage_mount`, `pg_system_id`, `database_oid`, `container_id` of the sync service using the database, and the observed PostgreSQL format.                              |
| `live.ingress`         | `ingress_scope_sha256`, `container_id` of the observed sync upstream.                                                                                                                 |
| `live.journal`         | `operation` (`settled` only if no operation remains unresolved), `previous_sha256`, and `older_image_refs` (complete list of historical image references before `previous`, or `[]`). |
| `review.qualification` | `image_ref`, `image_id`, and the observed PostgreSQL format from the retained rehearsal evidence. No `fence` field.                                                                   |

The `target` object contains `project_id`, `server_id`, `host_key_sha256`, `platform`, `compose_project`, `compose_service`, `volume_id`, `storage_mount`, `pg_system_id`, `database_oid`, and `ingress_scope_sha256`. `storage_mount` is the canonical absolute path of the mounted volume backing PostgreSQL. Use ASCII letters, digits, `._-` and path separators; omit `.` and `..` segments. `ingress_scope_sha256` hashes the backend gateway Caddyfile, backend Compose definition and public `sync.caddy` in that order, separated by NUL bytes. The changing instance ID is tracked separately. No domain or path is assumed by the checker.

Provider and PostgreSQL IDs are positive decimal strings. The project, service, observation and journal identifiers start with an ASCII letter or digit and may contain `._-`; Compose project names use lowercase ASCII letters, digits, underscores and hyphens and start with a letter or digit. `host_key_sha256` hashes the SSH host public-key blob, not a `known_hosts` line. `host_key_sha256`, `ingress_scope_sha256`, `receipt_sha256` and `image_id` use `sha256:` followed by 64 lowercase hex characters. `container_id` is the full 64-character lowercase hex Docker container ID. A rollout's `image_ref` uses `ghcr.io/getsituate/situate-backend@sha256:` followed by 64 lowercase hex characters. The publication and host platforms must both be `linux/amd64`.

The observed PostgreSQL format contains `postgres_version_num` (an integer from PostgreSQL), `schema` (`version` and `fingerprint` from `public.store_format`) and an independently computed `catalog_fingerprint` using the service's catalog algorithm. `version` is a positive integer; both fingerprints are 64 lowercase hex characters without a prefix and must agree. The workflow receipt does not carry this evidence.

Take `previous_sha256` from the immediate predecessor in the same fenced journal observation, not from the record supplied separately as `previous`. Hash the full journal predecessor object as `sha256:` plus the lowercase SHA-256 of `json.dumps(record, sort_keys=True, ensure_ascii=True, separators=(",", ":"))` encoded as ASCII, without a trailing newline. If the journal has no predecessor, both `previous_sha256` and `previous` must be `null`.

The checker prints `Offline input checks passed.` only for consistent supplied evidence. It does not acquire or verify a lock, prove the completeness or freshness of the journal, establish health or authorizations, or detect replacement or restoration of data that preserves the compared identifiers. The collector and operator must establish those facts before relying on these checks. Matching formats do not prove that a change to retained data or its meaning is reversible.

## Recovery

If a deployed change causes a problem, merge a fix or a Git revert into `main`. When the image inputs change, the workflow builds and tests a new image. It rejects digests already in the deployment journal, including those recorded under the former package name.

If the journal shows a pending operation, keep traffic and writers blocked. Under the deployment lock, reconcile the journal with the running containers, active route, database and mounted volume. Do not clear the journal to retry. Resume delivery only after an operator verifies and records a settled state.

Keep older images in GHCR for emergency use. Before using one, verify its digest and origin, and confirm that it supports the current configuration, database format and retained data. If compatibility is uncertain, keep access closed. Never restore a backup or switch volumes to change the backend image.
