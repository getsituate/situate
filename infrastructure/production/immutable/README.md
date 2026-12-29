# Immutable production host operations

The production VM serves a separate publication volume. Host replacement, website content publication and app publication have distinct controls. Keep the existing host, volume and DNS intact until a replacement is qualified and a cutover is approved.

## Build and qualify an image

1. Select a reviewed Git commit. Export the image source with the exact `git archive` path list in [the snapshot builder](github-rehearsal.py), including the backend receiver, units, Compose definition and catalog query. Record the full Git revision and archive SHA-256. Verify the archive before extracting it on a disposable Ubuntu 24.04 amd64 builder. Start the builder from a reviewed, retained numeric base snapshot ID; confirm its ID from the provider. Exclude auto-updating snaps and agents from that base. Use only temporary builder access. Do not grant the builder production access or stage production content, certificates, private keys or credentials there.
2. Review and retain a separate input bundle for this revision and base with the files below. Obtain the complete `.deb` dependency closure from authenticated, versioned package sources; include the Docker Engine, Compose plugin, `age`, `python3-boto3` and any required runtime and OS updates. Verify repository signatures and package hashes when collecting packages. Establish the expected final inventory in a disposable trial; use the exact reviewed bundle for the final bake. Do not use a rolling package mirror during the bake.

   | File                                                | Contents (one value per file unless noted)                                                                                                                                |
   | --------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
   | `revision`                                          | Full Git commit                                                                                                                                                           |
   | `base-image-id`                                     | Numeric provider ID confirmed above                                                                                                                                       |
   | `base-packages-sha256`, `installed-packages-sha256` | SHA-256 of `dpkg-query -W -f='${db:Status-Abbrev}\t${binary:Package}\t${Version}\n' \| LC_ALL=C sort` on the expected base and on the fully installed build, respectively |
   | `packages.sha256`                                   | SHA-256, two spaces and one plain local `.deb` filename per line; retain the named files                                                                                  |
   | `packages-lock-sha256`                              | SHA-256 of the exact `packages.sha256` bytes                                                                                                                              |

3. Run `sudo ./infrastructure/production/immutable/bake.sh /path/to/inputs --confirm-disposable-builder` on the disposable builder. It installs only the locked packages, bakes the digest-pinned nginx, Caddy and PostgreSQL amd64 images and the serving configuration, records `/usr/local/lib/situate/image-provenance`, and clears instance identity. Restrict build egress to the registries needed for the pinned images; no package repository access is needed. Do not continue a failed bake. Remove temporary build inputs and transfer material; check service state, image provenance, access keys, cloud-init seed and disk contents before powering off. Capture a versioned snapshot of the stopped builder. Retain its provider ID, archive and input digests and provenance; use a new snapshot ID for every change. Never snapshot a serving host as an image.
4. On an isolated network, boot the **exact** candidate snapshot ID with the [access-only cloud-init](cloud-init.yaml.tmpl), test keys and no production secrets or endpoints. Deny package and registry egress. Verify the SSH host key through an independent channel before connecting. Run `sudo /usr/local/lib/situate/verify-boot.sh REVISION` to check the baked package set, container images, and refusal to serve without a volume. Then demonstrate successful start from those cached images and refusal to start with incorrect or unsettled storage. Exercise the steps below with synthetic website versions, two distinct app publications and isolated TLS material in Caddy's storage layout. Use client-local hostname overrides and test trust, not production DNS or `curl -k`. Verify HTTPS against the exact baked routes. Rehearse interruption, detach/attach, backup restore to a new volume, and failback **after** the second publication. Confirm the first host cannot write or serve stale bytes. Confirm website activation changes neither container IDs nor serving config, TLS state or application feed.

Keep evidence with the private qualification receipt. The wrapper checks receipt bytes and identity, not the quality of the exercise. Create the receipt only after review. It needs `schemaVersion: 1`, `imageId` (numeric ID as a string), `sourceRevision`, and a `gates` object with `offlineBoot`, `storageFence`, `httpsAndRedirects`, `publicationAndFailback`, and `independentRestore` each set to `true`. Keep the receipt private and immutable. Neither local tests nor a successful image bake qualify a snapshot.

## Website-only publication

Build a new static tree in an empty private staging directory using the existing website builder from the reviewed content revision. Use the approved public analytics configuration, if any. For an artifact with analytics disabled, run from the repository root:

```sh
node --input-type=module -e 'import { build } from "./website/site.mjs"; await build(process.argv[1], { analyticsToken: "" })' /new/private/site
```

Record the revision and run `python3 infrastructure/production/immutable/website.py digest /new/private/site`. Transfer only this reviewed static tree to a root-controlled staging directory. The SHA-256 covers paths, entry types and file bytes; symlinks, special files and release routes are rejected. Run on the mounted selected host:

```sh
sudo python3 /usr/local/lib/situate/website.py seed SITE_SHA /root/reviewed-site --confirm-website SITE_SHA
sudo python3 /usr/local/lib/situate/website.py activate SITE_SHA /root/reviewed-site --confirm-website SITE_SHA
```

Use `seed` only for an empty website during initial import; use `activate` for later content changes. Activation copies new bytes into a content-addressed directory and atomically changes `website/current`; omit the path to select a stored website version. It cannot modify app publication or proxy configuration. Verify HTTPS and confirm both current JSON digests are unchanged. `website.pending`, `current.next` or `.incoming-*` behind an interruption block activation. Inspect the journal, pointer and version digests against the original reviewed input. Preserve evidence and reconcile while writers are frozen; never delete a marker to force a retry.

### Enable automatic website publication

The [website workflow](../../../.github/workflows/deploy-website.yml) publishes
the checked build from the latest `main` after **Deploy hosting** succeeds. A
website-only change does not replace the host. A change to the receiver
requires a new image and a qualified host replacement.

Before the first rollout with the receiver, set these GitHub settings:

| Location                                  | Setting                       | Value                                                                                                          |
| ----------------------------------------- | ----------------------------- | -------------------------------------------------------------------------------------------------------------- |
| `hosting-production` environment variable | `WEBSITE_CONTENT_PUBLIC_KEY`  | Dedicated Ed25519 public key, without its comment. Enrolled on each replacement; never bake it into the image. |
| `website-production` environment secret   | `WEBSITE_CONTENT_SSH_KEY`     | Matching private key.                                                                                          |
| `website-production` environment variable | `WEBSITE_CONTENT_KNOWN_HOSTS` | Independently verified `@cert-authority getsituate.com` entry for the existing host CA.                        |
| Repository variable                       | `SITUATE_POSTHOG_TOKEN`       | Approved public PostHog project token shared by the website and macOS release builds.                          |
| Repository variable                       | `WEBSITE_DEPLOY_ENABLED`      | Set to `true` after reviewing the first public build and configuring the environment.                          |

Set `SITUATE_POSTHOG_TOKEN` at repository scope to enable analytics in the website and new macOS builds. Leave it unset to disable analytics in both builds.

Restrict `website-production` to `main`. Keep `PR verification` required on
`main`; no second routine approval is needed for website content. Hosting must
already be migrated and `HOSTING_PRODUCTION_ENABLED` enabled. Configure the
public key **before** deploying the first image with the receiver: changing a
GitHub variable alone does not replace the host. The CI key can invoke only the
website receiver and cannot access the app publisher or the operator shell.

The receiver uses the existing volume and holds the state lock through HTTPS
verification. A confirmed mismatch restores the previous website pointer.
An interrupted upload or inconclusive check may leave `website.pending`
behind and blocks further publication. Freeze writers and reconcile the
journal and both content digests before retrying. After a settled failure,
dispatch **Deploy website** against `main` to publish the checked build again.
Neither website deployment nor rollback changes the app update feed.

## Restart the serving VM

After retirement, the workflow records the verified instance and volume IDs in the root-only `/etc/situate/serving-boot.json`. Freezing publication revokes this permission before the handoff. A new VM has no permission to mount storage on boot.

After a reboot, check `systemctl status situate-recover.service` and `journalctl -b -u situate-recover.service`. A successful one-shot service exits. Confirm the new boot ID, the same provider instance and attachments, `state.sh writable`, the reissued boot permission and HTTPS for the website and feeds. With a backend, also check `backend-host.py check ID`, both timers and the expected public access state.

The service consumes its permission before mounting. It verifies the current website and release journals on the original volume, since publication can advance after a handoff. It starts serving with publication frozen, checks HTTPS, resumes any configured backend and verifies the store before enabling writes. An intentionally stopped backend stays stopped.

If recovery stops, do not reboot again or recreate the permission file. Check the last hosting operation, actual attachments, DNS, mounts, publication evidence and backend journal. Reconcile any interrupted operation before manual recovery. After verifying the sole serving host and its writable publication as below, an operator can run `sudo /usr/local/lib/situate/recover.py arm SERVER PUBLICATION [BACKEND]` with the verified IDs to authorize the next boot.

## Replace, fail back or restore

With a [synchronization backend](../../backend/README.md), set repository variable `BACKEND_VOLUME_ID` before resuming hosting changes. Before freezing publication, the workflow checks the replacement's backend Compose file and both Caddy files against the installed configuration and takes the backup lock. Only the [reviewed admin route change](#change-the-admin-route) can cross different ingress scopes. Do not override the stored binding. An active or failed backup blocks the transfer. With both protected volumes present, the workflow suspends the backend, stops its timers and includes the suspension digest in the private receipt. Verify both attachments after each transfer. Confirm the same backend namespace, publication heads and CA before switching DNS or retiring the predecessor. A deliberately stopped backend stays stopped. Verify the replacement's SSH certificate against the hosting CA and refresh any separate test tunnel pin. For manual observation include `backendVolumeId` alongside `volumeId`. Without a configured backend only the publication volume may be attached.

The GitHub workflow stages one qualified replacement, installs its SSH identity, and freezes the old publisher. Before detaching the volume it saves a root-only receipt at `/var/lib/situate-handoffs/<source-revision>.json` on both hosts. This binds the deployment ID, both hosts, publication volume, and frozen publication digests. The old host must be stopped and unmounted before the volume is detached. After attach, the new host mounts and serves the same bytes with publication still read-only. Only then does the workflow switch the existing apex A and AAAA records, one at a time. Mail, aliases, firewall rules and the volume are not recreated.

After public IPv4 and IPv6 HTTPS and publisher checks pass, the workflow resumes publication and automatically deletes only the fenced VM from this handoff. It checks the identities, DNS, volume attachments and previous snapshot before disabling delete and rebuild protection together and again before deletion. It confirms the remaining host before reporting success. The serving VM and volume retain their protection.

If retirement stops, inspect the operation record and live inventory before taking action. The predecessor may still be protected, may have lost both protections, or may already be gone. Never choose a deletion target by age or by excluding the current DNS addresses.

During manual recovery, before enabling writes or retiring a host, run `node infrastructure/production/immutable/probe.mjs < PRIVATE.json`. Provide `generation`, `serverId`, `imageId`, `sourceRevision`, `volumeId`, `ipv4`, `ipv6`, and the frozen `downloadSha256`, `updateSha256`, `updaterSha256`, and `signatureSha256`. Set `public: true` after the DNS switch. The probe reads Hetzner and checks HTTPS; it cannot confirm SSH publisher access or authorize a phase on its own.

The GitHub hosting check runs without production credentials. It does not build cloud images, deploy, or qualify a production rollout.

- Fail back only to a compatible qualified immutable host with the **same** authoritative volume, latest settled receipt and verified latest bytes. Never point DNS at a stale root-disk copy. If the same-volume failback is unavailable, keep traffic paused during recovery. Never switch app versions, copy the old VM's `/opt/situate` over current state, or restore an older feed to shorten downtime.
- Maintain encrypted off-device copies of site versions and pointer, the entire distribution tree (all versioned bytes, manifests, history, allocation/notary records and checkpoints), and Caddy `/data`. Take filesystem-consistent backups with writers stopped and Caddy stopped or from a verified consistent snapshot. Record the latest committed app version, both metadata hashes, artifact hashes and backup identity independently on each publication; keep original publisher journals and evidence when outcome is uncertain. Signing keys remain outside hosting.
- If the volume is lost, fence the old writer, prove which release last committed using independent publication evidence and recover its exact bytes and matching publisher state. Provision a separately authorized recovery volume, retain the old volume for investigation, and restore to the new ext4 volume with no serving bind. Verify the restored inventory, active site and TLS against the latest trusted evidence before binding. If you cannot establish or recover the latest state, or TLS cannot be safely restored, leave traffic and publishers paused. Do not use a snapshot solely because it mounts. No operation automatically retries, force-unmounts or restores an earlier active pointer.

On any uncertain mount, bind, unmount or serving operation, inspect `/run/situate-state`, exact `findmnt` sources/options, volume attachments, container/listener state and the pending publisher records. Host-local markers are not evidence that a provider operation failed. Resolve the state before any detach, remount, traffic or publication action.

### Change the admin route

Use this procedure only to move an **existing backend volume** between the two [reviewed ingress scopes](../../backend/host/runtime.py). A new installation records its scope during preparation and verifies it at bootstrap. An ordinary replacement with unchanged routes needs no ingress approval. Enabling or revoking [admin access](../../backend/README.md#manage-admin-access) after the route change needs no replacement.

Before merging, obtain approval for each replacement, the target update and the rollback plan. Each replacement interrupts the website, downloads, update feeds and synchronization while the volumes move. Schedule a maintenance window, drain deployments and pause other changes to `main`. Keep `BACKEND_VOLUME_ID` set. Confirm the last hosting operation has settled and the backend is in its expected running or stopped state. Verify the [latest encrypted backup](../../backend/backups.md#install-on-the-backend-host) is present and less than 26 hours old. Confirm that the matching recovery key is available off the host. The receiver rejects the transfer if `admin_email` is present, even when the backend is stopped.

Run the [offline checks](#offline-checks), `node tools/test.mjs --suite backend-preflight` and the [local gateway checks](../../backend/README.md#ingress-verification). Test both route configurations locally with synthetic data. Check that the sync-only configuration rejects the admin TLS handshake and that the portal configuration passes the browser checks. The offline tests cover both transfer directions, stopped services, mismatched receipts and failed resumes. They do not move live volumes. The production workflow still qualifies the candidate image before staging. After the move, verify the store, sync access, publication heads, website and feeds. Use the existing volumes for failback, not a database restore.

#### 1. Install compatible tooling on the old routes

The original receiver refuses any change to the proxy files. If the serving image already contains the compatible receiver, verify its recorded revision against the reviewed source and skip the intermediate replacement. Otherwise, first merge the updated receiver, hosting runner and workflow **without changing** `infrastructure/backend/host/{Caddyfile,compose.yaml,sync.caddy}`. Let **Deploy hosting** complete on this intermediate revision with `backend_ingress` empty. Do not merge the new routes until this host is serving.

On the authenticated serving host, use the backend volume ID for `ID`. Run these commands in a private operator session:

```sh
sudo /usr/local/lib/situate/backend-host.py check ID
sudo /usr/local/lib/situate/backend-host.py scope
sudo /usr/local/lib/situate/backend-host.py target ID
```

Compare the scope with the sync-only digest below. Check the target against the approved inventory and retain the verified JSON privately for comparison after the move. Resolve any discrepancy before continuing. Do not edit installed files or the deployment journal.

#### 2. Approve the exact route change

Coordinate the [approved DNS alias](../../backend/README.md#manage-admin-access) and certificate issuance. Merge the reviewed Caddy files, retaining the compatible tooling. The push run refuses a changed scope before staging. Confirm the run stopped at qualification without opening a production operation. If another step failed, investigate before continuing. In a clean checkout of the exact new protected `main` revision, run the following from the repository root:

```sh
SYNC=sha256:e1cc541dbed806dd4d7defac4bbc68c92b0ae760ffc47094bc47cb1dadc4d354
ADMIN=sha256:087a87d3813a933c0ee8bb61dd7d4a19ae66f99ddd447e3b8eac450dedb333fd
git rev-parse HEAD
(cd infrastructure/backend && python3 -B -c 'from host.runtime import ingress_scope; print(ingress_scope())')
```

The checkout must report `$ADMIN`. Compare the full commit ID and both digests with the approved change. Generate the **forward** input locally:

```sh
printf 'admin-v1:%s:%s:%s\n' "$(git rev-parse HEAD)" "$SYNC" "$ADMIN"
```

Start a **new** [Deploy hosting](../../../.github/workflows/deploy-hosting.yml) run on `main`. Paste the single output line into `backend_ingress`. Never rerun jobs. The runner checks the installed scope and receiver before staging. The candidate must match the checkout and baked revision before the old host freezes. Both private receipts and the suspended backend journal bind the approval. If any step fails, [reconcile the operation](#recover-an-interrupted-deployment) before another attempt.

#### Verify and re-pin the backend

After successful replacement, verify the sole serving host, both attachments, website, redirects, release feeds and publisher access. Repeat `backend-host.py check ID` and check both the backup and health timers. Verify the expected public sync response over IPv4 and IPv6. A stopped service must still be stopped.

In a private operator session run `sudo /usr/local/lib/situate/backend-host.py target ID`. Compare the full result with the private target recorded before the move. Only the independently verified server ID, SSH host key digest and approved ingress scope may differ. The inventory project, platform, Compose project and service, mount, volume and both PostgreSQL identifiers must match. Stop on any unexplained difference. Replace the `backend-production` secret `BACKEND_TARGET` with the verified JSON. Never put it in logs or workflow inputs. Until then, backend delivery rejects the new scope, even for a stopped service.

The host resumes the cached backend image. If image changes are outstanding, use a fresh **Deploy backend** `rollout` after re-pinning and any authorized restart. Do not bootstrap again. Verify the [portal while disabled](../../backend/README.md#manage-admin-access) before granting access.

#### Reverse a completed change

[Revoke access](../../backend/README.md#manage-admin-access) first. If only access needs to end, stop there. To remove the routes, record the current target as in step 1, then merge a reviewed revert of the two Caddy files on `main`, keeping the compatible tooling. Repeat step 2 with the installed scope `$ADMIN` and checkout scope `$SYNC`. For this **reverse** input use the new revert commit:

```sh
printf 'admin-v1:%s:%s:%s\n' "$(git rev-parse HEAD)" "$ADMIN" "$SYNC"
```

Repeat verification and re-pinning. Confirm sync is available if previously open and that the admin host no longer serves the portal. Retire the alias only with separate DNS approval. Keep the authoritative volumes and current data. This procedure cannot resume an interrupted transfer or roll back a backend image.

## GitHub Actions

Restrict the `hosting-production` GitHub environment to protected `main`. Supply `HCLOUD_TOKEN`, `HOSTING_OPERATOR_KEY`, `HOSTING_PUBLISHER_KEY` and `HOSTING_HOST_CA_KEY` as environment secrets. Use the existing dedicated production Hetzner project. **Deploy hosting** skips replacement when the last successful GitHub deployment matches the desired hosting inputs. Otherwise it reads the serving host, volume and apex records in Hetzner. The workflow qualifies the exact image using run-scoped hosts and synthetic state in that project, never the live volume.

Before merging the direct API cutover into `main`, retire the former infrastructure write path. Drain old runs and operator changes, keep any required historical state export private, and invalidate obsolete automation credentials. Verify the serving host, both apex records, its attached volume and the credentials in the protected environment. With the existing `HOSTING_PRODUCTION_ENABLED=true` setting, a merge that changes host inputs can start a replacement automatically. Website and release workflows continue to wait for a verified hosting deployment; they do not depend on Terraform or a Terraform state file.

Establish the first immutable host's SSH host CA trust during migration. Configure release publishers to connect to `deploy@getsituate.com` and trust that same host CA. The `deploy` account can forward to `127.0.0.1:24443` for private release qualification. That listener uses the existing production certificate but serves only the candidate view; it never falls back to the public feed. SSH enrollment authenticates each new host before it receives a certificate; the CA private key stays off the web hosts.

### Recover an interrupted deployment

Do not rerun an interrupted production change. After isolated image qualification and before staging, the serialized job opens a GitHub record in `hosting-production-operation`. An unresolved record blocks replacements and publication. If the run stops while opening the GitHub record, staging has not started, but GitHub may have created the record before the response was lost. Check the operation environment for the exact revision before retrying. Inspect the live Hetzner actions, exact host IDs and protections, attachment, mount flags from `findmnt`, pending publisher operations, authoritative A and AAAA, and HTTPS on both addresses. If the job reached the freeze, look for the private receipt on the replacement or the fenced predecessor. Match its GitHub deployment ID, revision and host/volume identities to the observed resources. An HTTP timeout is not evidence that a mutation did not happen.

For a backend move, reconcile both volumes, both timers, the backend journal and admission state. Compare `backendSuspension` and, for a route change, `backendIngress` in the private receipts. While suspended, match the approved direction and revision to the journal's `ingress_transition` and the candidate image provenance. A missing receipt after suspension or a journal stuck at `suspending` or `resuming` requires investigation. Keep writers fenced; do not edit the journal, replay a token, start a second backend or dispatch a reverse move to clear the failure.

A failure during image qualification creates no new production operation record. If a request or action has an unknown outcome, the runner stops making changes, including cleanup. Temporary resources may still incur charges.

After deleting temporary servers, the runner waits for Hetzner to report that each firewall is detached. It retries a rejected firewall deletion only for a temporary lock, conflict or in-use response. Before each attempt it checks the firewall ID, name, run label and attachments. A successful deletion must also be reflected in the run inventory before staging.

Check the action IDs in the job log and the affected resource's action history, including any queued start or delete. A missing server or an empty inventory does not prove that the actions have finished. If the records disagree or an action stays pending, ask Hetzner to reconcile them before deleting anything or starting another run.

Once the actions have settled, inspect only resources labeled `rehearsal=sit-prod-RUN_ID-RUN_ATTEMPT`. Verify that none is referenced by a live host or serving config before removing it. A new run uses a different label.

For a partial DNS switch, keep publication frozen. Verify the new host with the current authoritative volume before either completing both apex updates or performing a same-volume failback. Do not force-detach a mounted volume. If no host can serve the latest verified bytes, keep writers disabled and restore from separately verified evidence.

Restore one serving immutable generation with its verified current volume and DNS pointing to it. Do not restore an older release feed or lift the predecessor's delete protection just to unblock CI. Keep the GitHub record unresolved while making repairs. Once no job or writer is active and the repaired state is verified, an authorized operator can mark the **exact** unresolved record inactive:

```sh
gh api --method POST repos/getsituate/situate/deployments/DEPLOYMENT_ID/statuses \
  -f state=inactive -F auto_inactive=false
```

This clears the block for a fresh hosting run from settled state; it does not prove that the earlier host still serves. Website and macOS delivery require a new successful hosting verification before publishing.

## Offline checks

From the repository root:

```sh
node tools/hosting-checks.mjs
```

These checks use simulated provider responses and synthetic publication state. They do not exercise a cloud image, a mounted Hetzner volume, Caddy certificate recovery or a traffic switch.
