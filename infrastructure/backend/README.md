# Synchronization backend deployment

[Deploy backend](../../.github/workflows/deploy-backend.yml) builds, tests and installs the backend on the existing hosting VM when its image inputs change on protected `main`. The public API uses `https://sync.getsituate.com`. Once the route opens, anyone can request a sign-in code, even when released apps do not offer synchronization. Use synthetic workspaces for qualification.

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
- `BACKEND_TARGET`: the private JSON from `prepare` for first installation. After bootstrap, replace it once with the complete binding from `sudo /usr/local/lib/situate/backend-host.py target ID`, including the PostgreSQL identifiers.

With hosting enabled and the empty target prepared, set repository variable `BACKEND_DEPLOY_ENABLED=true`. Run **Deploy backend** on current `main` with `bootstrap`. Only this operation initializes an empty store. It restarts the backend without initialization. Verify `sudo /usr/local/lib/situate/backend-host.py check ID`, update `BACKEND_TARGET` and verify the [first backup and isolated restore](backups.md). Ordinary pushes cannot initialize a store and will fail until the complete binding is in place.

### Synchronization analytics

The [PostHog events](../../services/backend/README.md#optional-posthog-analytics) are off by default. Before enabling them, publish the privacy notice for [server-side analytics](../../website/legal/review.md#synchronization-service-analytics) and verify that the [hosting image](../production/immutable/README.md) includes the deployment receiver that updates `hosted.json`.

To enable delivery, set `BACKEND_POSTHOG_ENABLED=true` in the `backend-production` GitHub environment. The protected deploy step uses the existing `SITUATE_POSTHOG_TOKEN` repository variable for the Situate PostHog EU project. This is a public project token, not a personal API key. The step sends it over SSH to the host, which replaces the private `hosted.json` before starting the backend. The image build, publication and smoke tests do not need the token.

When analytics is enabled, the host checks the live privacy page before switching images and again before reopening access. Each check allows three minutes for the synchronization analytics section to appear. If the first check fails, the current service stays in place. Verify the website deployment before starting a fresh `rollout`. If the second check fails, access stays closed and the deployment remains pending. Inspect the host and reconcile the journal before taking further action.

Unset the flag to disable delivery. A change to either variable takes effect only at the next bootstrap or rollout that installs an image. Changing a variable alone does not trigger a deployment, and a rollout with unchanged image inputs skips installation. A rollback always removes the token before starting the previous image.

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

### Automatic updates

On each push to `main`, the workflow waits for verified hosting. The inventory job uses the existing `HCLOUD_TOKEN` in `hosting-production` for GET requests only. Keep this write-capable token in that environment. The deployment job receives a digest binding the hosting operation, server and volume. A replacement VM needs a valid hosting certificate and a matching inventory. The database, mount, volume and ingress must still match the pinned target.

The workflow compares the Dockerfile, build context rules, Cargo manifests, lockfile and Rust source trees with the last delivery revision in the host journal. A later push picks up an outstanding change even if the latest commit touched only documentation. When the inputs match or an operator has stopped the backend, no image is built or published and no service restarts.

For an update, the workflow rehearses the upgrade and rollback with the installed image and a disposable store. It publishes only the tested image and deploys its immutable digest in the same run. The host pulls and verifies the candidate before shutting down the running service. It keeps the installed image archive until the candidate passes the live checks. No separate release, approval or per-image secret is needed. A push never triggers a rollback. A planned `rollback` records the current `main` as the comparison point so an unrelated push does not reinstall the reverted image.

If a run fails, inspect the attempt tag, hosting operation and host journal before retrying. Use a fresh `rollout` on current `main` for an outstanding change, not **Re-run jobs**. A pending operation blocks delivery. For [planned rollback](#planned-rollback-and-failed-readiness), select `rollback` in the same workflow. Keep the predecessor's image and original provenance artifact available; missing or expired evidence blocks rollback.

### Test the private connection

Obtain only the public CA certificate (`tls/caddy/pki/authorities/local/root.crt` on the backend volume) and the namespace from the settled journal through an authenticated operator channel. Verify the CA digest against the journal. Using a separately pinned host key, open the test tunnel:

```sh
ssh -N -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes -o ExitOnForwardFailure=yes \
  -i "$TEST_KEY" -L 127.0.0.1:25443:127.0.0.1:25443 situate-sync@getsituate.com
```

Run the [two-profile macOS VM journey](../../docs/development/testing.md#private-service-upgrade-with-two-vm-profiles) only with approval for real test email. The tunnel account has no shell. Its peers share a source budget; the forwarded address does not identify a person.

## Stop, restart and handoff

Use `sudo /usr/local/lib/situate/backend-host.py stop ID` to close access and stop the private gateway and backend. PostgreSQL, nightly backups and public hosting remain running. Use `start ID` to resume. After public activation this reopens the public route. Stopping the service does not delete accounts or revoke sessions.

On the verified serving VM, [boot recovery](../production/immutable/README.md#restart-the-serving-vm) mounts the existing volumes and checks the store automatically. If it stops, inspect the mounts, journal, Docker state and volume ownership before intervening. Use `boot ID` manually only after reconciling the host and confirming an empty backend mountpoint and a running website. Both reboot recovery and host replacement preserve an intentional stop: PostgreSQL, monitoring and backups run, but only `start ID` reopens access. After starting, use `rollout` or the next push to pick up outstanding changes. Do not use it to recover an interrupted deployment. For replacement, the [hosting workflow](../production/immutable/README.md) suspends the writer and timers, transfers the original volume and resumes from its cached image. A failed or interrupted transfer requires reconciliation of both volumes and the private receipt. Never attach a second writer or initialize a replacement database.

## Delivery gates

1. **Authenticate the publication evidence.** The deployment job takes the tested image ID and observed store format from verification, and the digest and receipt hash from publication. It downloads `backend-image-provenance-<run-id>-1` from the same **Deploy backend** run, checks the extracted receipt bytes and verifies the raw registry manifest against both the digest and the tested ID. For rollback it uses the journal's saved evidence and the original successful run. For an offline check, obtain the expected values separately from the files under test. Consistent local files alone do not prove their origin.
2. **Select the target.** Review the Hetzner project and server, the independently verified SSH host key, the named Compose project and service, the PostgreSQL instance and storage mount, and the intended ingress authority, route and TLS trust. Verify network isolation, free space and account quota. Determine the infrastructure owner and, if Terraform manages the target, verify workspace identity, state and lock before proposing changes. Plan review and apply authorization are separate. Do not infer the sync endpoint from website DNS or reuse the website or update publisher's credentials, state, or approval.
3. **Check compatibility.** The [gateway test](#ingress-verification) verifies the candidate with synthetic accounts. The host compares PostgreSQL version, schema version and both fingerprints with the live store before switching. Test schema or data migrations separately on representative retained data, including recovery after interruption. The service does not migrate at startup. Initialization cannot recover an incompatible store.
4. **Fence changes, then check live state.** The deploy workflow serializes with hosting and uses an exclusive target lock. The service's PostgreSQL lock only guards service instances. Under the deployment fence, observe the named Compose service's actual container and image ID, matching it to the running image's immutable manifest rather than the configured reference. Independently follow the effective database connection from that container to the authoritative database and its mounted volume; verify ingress targets that same container, and reconcile the journal against the same observation. Keep the fence through the change and persist a pending operation before mutation. Transfer traffic only after liveness, readiness and an authenticated HTTPS smoke through the intended route. Verify that the website, redirects, and current download and update feeds are unchanged. Keep a sync-only stop path. Scope pull, deploy and runtime access separately; keep secrets and evidence out of Git and logs.
5. **Verify readiness before public activation.** Without an explicit mail mode, the HTTP service exposes probes only. Do not expose local mail routes. Before external access, verify source and email limits, quota and storage alarms, privacy-safe diagnostics, a support contact and the [independent protocol review and compatibility checks](../../docs/architecture/08-cross-cutting-concepts/encrypted-git-synchronization.adoc). The desktop flag only changes visibility. Verify the [nightly backup and isolated restore](backups.md) before opening access. Keeping a volume across deployments does not protect against its loss.

## Notification stream at the ingress

Before enabling [server-sent events](../../services/backend/README.md#notification-stream) on a hosted route, test the exact ingress and backend image with synthetic sessions. Forward `GET /v1/sync/events` and its authorization header over the trusted connection without logging credentials. Disable caching, response buffering and compression for this route. Keep the records API’s request and size limits in place.

Verify that `ready` arrives promptly and that heartbeat comments reach an idle client every 20 seconds. The macOS client allows 12 seconds for response headers and closes a stream after 60 seconds without a complete event or heartbeat. Test a publication, sign-out, backend restart and loss of the stream while ordinary transfers continue.

Measure memory, file descriptors, reconnect rates and records latency at the listener limit. Leave room for new handshakes and ordinary traffic on both sides of the proxy. The offline preflight does not exercise streaming or establish capacity.

## Ingress verification

The [public Caddy route](host/sync.caddy) terminates HTTPS, strips the probe header and replaces the source header with the socket peer's IP. It forwards account, record and event requests to the backend gateway over a root-only Unix socket. The public proxy mounts the socket directory read-only. The gateway also serves private HTTPS on host loopback, replacing the source header there with its own peer's IP.

[Compose](host/compose.yaml) publishes no application or database ports. Verify that only the gateway and backend occupy the ingress network. The backend accepts source addresses only from the gateway. The source limiter resets on restart; mail budgets persist in PostgreSQL.

With the pinned PostgreSQL, Caddy and Mailpit images cached on a local Docker Engine, run `python3 -B infrastructure/backend/hosted_smoke.py IMAGE_ID` against the full local image ID. It uses disposable volumes and an isolated TLS mail relay. For an update, append `--previous PREVIOUS_IMAGE_ID` to initialize with the predecessor, upgrade, then return to the predecessor at the same store. The test verifies session continuity and the event stream after each replacement. On success it prints the observed PostgreSQL format for the qualification record. This test does not send external mail or exercise the production host.

## Offline checker

Run from the repository root with Python 3 (standard library only):

```sh
python3 -B infrastructure/backend/preflight.py backend-image-provenance.json manifest.json preflight-input.json
python3 -B -m unittest discover -s infrastructure/backend -p 'test_*.py'
```

Pass the unmodified workflow receipt, the raw registry manifest, and a private JSON object containing independently reviewed and observed evidence. Use the same deployment fence and journal generation for the live observations, not two copies of unchecked inventory. Do not include credentials, connection strings or private key material.

| Field      | Value                                                                                                                               |
| ---------- | ----------------------------------------------------------------------------------------------------------------------------------- |
| `action`   | `rollout` or `rollback`.                                                                                                            |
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

## Planned rollback and failed readiness

New rollouts use `ghcr.io/getsituate/situate-backend`. The offline checker also recognizes legacy evidence; the deployment workflow accepts only the current repository and workflow. A historical `ghcr.io/getsituate/situate-sync` reference can appear in the deployment journal and can be a rollback candidate only if it is the exact recorded predecessor. Review its original **Publish sync image** run, `sync-image-provenance.json` and `sync-image-publication` approval, not a relabeled receipt. A change of repository name does not make an already used digest eligible for rollout.

Planned `rollback` starts with a settled, running deployment. It selects only the journal's immediate predecessor, and the predecessor's recorded image and PostgreSQL format must still match the reviewed image and live store. `rollout` cannot select the predecessor or any older digest in the verified journal. Neither action can bootstrap or migrate the store.

If a candidate fails readiness, disappears or displaces the prior container while the journal is pending, neither action applies. Keep sync traffic and writers fenced. An authorized operator must reconcile the pending record, actual runtime and route, writer state, and authoritative database and storage under the deployment fence. A recovery decision may return to the last known image only with separate evidence that the store and retained data are still compatible. Do not clear the record to retry or fall back to an older volume. If compatibility cannot be established, leave traffic closed and correct forward with the same store. Resume normal preflight only after verifying and recording a settled state.
