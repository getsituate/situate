# Synchronization backend deployment

[Deploy backend](../../.github/workflows/deploy-backend.yml) qualifies a candidate image against the serving image before changing traffic. Use the [blue-green operations guide](../production/blue-green/README.md) for migration, workflow inputs and recovery. Public access to `https://sync.getsituate.com` allows sign-in requests independently of client feature settings. Use synthetic workspaces for qualification.

## Create the public package before the first installation

GitHub creates container packages as private. If `ghcr.io/getsituate/situate-backend` does not exist, create it before migration so both application hosts can pull it without registry credentials.

1. Restrict `backend-image-publication` to the branch `main` only. Leave `BACKEND_VOLUME_ID` and `BACKEND_DEPLOY_ENABLED` unset.
2. Set repository variable `BACKEND_PACKAGE_SETUP_SHA` to the full current protected `main` commit. Dispatch **Deploy backend** on `main` with `prepare-package`. This runs the normal image checks and publisher without contacting the application hosts.
3. Remove `BACKEND_PACKAGE_SETUP_SHA` after the run. Check the [publication receipt](../../services/backend/README.md#publishing-the-image) and all package versions before [making the package public](https://docs.github.com/en/packages/learn-github-packages/configuring-a-packages-access-control-and-visibility). GitHub does not allow reversing this change.
4. Verify an anonymous pull of the recorded digest with an empty Docker configuration.

## Deploy and test

Restrict `backend-image-publication` and `hosting-production` to protected `main`. Check [GHCR access](../../services/backend/README.md#publishing-the-image) and the [application host settings](../production/blue-green/app/README.md#provision-once) on both slots. Keep the database password and code key stable across deployments. Use a distinct probe key per host.

Verify the namespace from `public.service_state` on the [state host](../production/blue-green/state/README.md) against the approved inventory. The 64 lowercase hexadecimal digits identify the store for both application hosts and [client builds](../../client/README.md#sync-pilot). A changed namespace is not an image update.

Before public access, check [delivery gates](#delivery-gates), the authenticated EU mail relay and its sending limits. Verify implicit TLS, the relay name and trust anchor, sender authentication and disabled tracking. Do not substitute STARTTLS. Check the [sync and admin DNS records](../production/README.md#dns-records), certificate and forwarded source addresses over IPv4 and IPv6.

### Synchronization analytics

[Server-side analytics](../../services/backend/README.md#optional-posthog-analytics) are off by default. Before enabling them, publish the [privacy notice](../../website/legal/review.md#synchronization-service-analytics). Configure the same approved public project token in the private `hosted.json` on each application host. Omit `posthog_token` to disable delivery. The process reads its settings at startup; changing a file does not update a running process.

### Manage admin access

When enabled, the portal at `https://admin.getsituate.com/` lets one authorized operator read bug reports and sync account metadata in a normal browser. The portal shares the backend process and public admission gate with sync, but uses a separate sign-in and session. The private gateway listener cannot serve the portal. Neither a sync account nor `allowed_emails` grants admin access. Leave `admin_email` **absent** until activation.

#### Verify the route with access disabled

Obtain separate approval for the hostname, certificate and staff access. Verify the approved routes on each application host before admission. From an authorized external client, confirm the [admin alias](../production/README.md#dns-records) resolves to the balancer over both address families. Check the certificate chain and hostname. Run these checks without cookies or redirects:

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

Both application slots must agree on `admin_email`. A mailbox change cannot use an overlapping rollout. Schedule a maintenance window, pause deployments and confirm that no backend process is serving requests before changing the setting. Stopping the processes ends staff sessions and interrupts sync, sign-in and report submission.

Edit `/etc/situate-app/hosted.json` privately on **both** application hosts. To grant access, set `"admin_email": "operator@example.test"` to the approved mailbox. To revoke all support access, remove the field. Preserve all other settings, UID 65532 and mode `0400`. Keep addresses, codes, tokens and cookies out of logs and Git. Validate the configuration before starting a stack with the updated file mounted.

Repeat the route checks. After activation, verify sign-in, read-only access and sign-out using authorized test data. After revocation, confirm that the old browser session and report tokens no longer work. Verify synchronization separately. Removing DNS alone does not revoke access.

Hosted startup deletes expired report tokens and tokens whose owner no longer matches the mailbox and service code key. Before downgrading to a version without token support, remove `admin_email` from both slots and start a token-capable backend once. Verify readiness and that the portal is unavailable. If you already downgraded without this step, start the next token-capable image **without** `admin_email` before restoring access. Otherwise unexpired tokens can become valid again. Allow an hour after revocation for the last support sends to expire before a planned downgrade. Older images count them against the store limit but not the individual address limit.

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

## Delivery gates

1. **Authenticate the publication evidence.** The deployment job takes the tested image ID and observed store format from verification, and the digest and receipt hash from publication. It downloads `backend-image-provenance-<run-id>-1` from the same **Deploy backend** run, checks the extracted receipt bytes and verifies the raw registry manifest against both the digest and the tested ID. For an offline check, obtain the expected values separately from the files under test. Consistent local files alone do not prove their origin.
2. **Verify the target.** Match the [private inventory](../production/blue-green/README.md#workflow-inputs) to the live network, load balancer, host keys, volumes and PostgreSQL identity. Check storage and backup capacity. Keep operator, publisher and tunnel keys separate.
3. **Check compatibility.** The [gateway test](#ingress-verification) verifies the candidate with synthetic accounts. The controller compares the PostgreSQL version, schema version and both fingerprints with the live store before switching. Test schema or data migrations separately on representative retained data, including recovery after interruption. Startup does not migrate the account or synchronization schema. Initialization or exclusive startup creates the [diagnostic report](../../services/backend/README.md#diagnostic-reports) and [support credential](../../services/backend/README.md#support-portal) schemas if absent. Overlap requires both schemas to exist and match the expected formats. Initialization cannot recover an incompatible store.
4. **Verify the traffic switch.** Rehearse both directions under load. Keep the current database, grants and committed publications. Verify authenticated requests, source limits and session revocation across both images. Keep website redirects and release feeds unchanged.
5. **Verify readiness before public activation.** Without an explicit mail mode, the HTTP service exposes probes only. Do not expose local mail routes. Before external access, verify source and email limits, quota and storage alarms, privacy-safe diagnostics, a support contact and the [independent protocol review and compatibility checks](../../docs/architecture/08-cross-cutting-concepts/encrypted-git-synchronization.adoc). The desktop flag only changes visibility. Verify the [nightly backup and isolated restore](backups.md) before opening access. Keeping a volume across deployments does not protect against its loss.

## Notification stream at the ingress

Before enabling [server-sent events](../../services/backend/README.md#notification-stream) on a hosted route, test the exact ingress and backend image with synthetic sessions. Forward `GET /v1/sync/events` and its authorization header over the trusted connection without logging credentials. Disable caching, response buffering and compression for this route. Keep the records API’s request and size limits in place.

Verify that `ready` arrives promptly and that heartbeat comments reach an idle client every 20 seconds. The macOS client allows 12 seconds for response headers and closes a stream after 60 seconds without a complete event or heartbeat. Test a publication, sign-out, backend restart and loss of the stream while ordinary transfers continue.

Measure memory, file descriptors, reconnect rates and records latency at the listener limit. Leave room for new handshakes and ordinary traffic on both sides of the proxy. A successful startup probe does not establish streaming capacity.

## Ingress verification

The [public proxy](host/sync.caddy) terminates HTTPS for sync and forwards account, record and event requests over a root-only Unix socket. It mounts the socket directory read-only. The [backend gateway](host/Caddyfile) also has a private HTTPS listener on host loopback. That listener uses its peer's IP and does not provide admin access.

Verify that the proxy strips client-supplied forwarding, probe and staff headers. Only approved routes on the admin hostname may receive the gateway's staff marker. Neither public hostname may serve backend readiness probes.

Cache the pinned PostgreSQL, Caddy and Mailpit images and two compatible Linux backend images on the local Docker Engine. Use full local `sha256:` image IDs. Run from the repository root:

```sh
VERIFY_OVERLAP=true node tools/run-coordinated.mjs -- python3 -B infrastructure/backend/hosted_smoke.py \
  "$IMAGE_ID" --previous "$PREVIOUS_IMAGE_ID"
```

The test uses disposable storage, local TLS and Mailpit. It starts sign-in on one version, verifies the code on the other and checks that a session revoked by the candidate stays revoked after rollback. It also checks event streaming. With the portal enabled, it compares browser and token access, revokes a token and verifies that removing and restoring the staff mailbox across rollback does not restore access. Add `--browser` with the [portal test prerequisites](../../services/backend/README.md#test-the-hosted-portal) to verify sign-in and the report and account views in Chromium. This does not qualify public DNS, certificate issuance or the load balancer.

## Recovery

Follow the [traffic recovery procedure](../production/blue-green/README.md#failed-operations-and-return). Keep the previous image and its receipt available. Before returning traffic, verify its digest and compatibility with the current configuration, database and retained data. If compatibility is uncertain, keep access closed. Never restore a backup or switch volumes to change the backend image.
