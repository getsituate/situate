# Blue-green hosting

Use this workflow only after an approved migration. The load balancer directs traffic to application hosts. The state host keeps the database, [backups](../../backend/backups.md) and [publication data](../immutable/README.md) in place. See [traffic switching](../../../docs/architecture/09-architecture-decisions/ADR-0043-route-traffic-between-application-hosts.adoc) and [backend compatibility](../../../docs/architecture/09-architecture-decisions/ADR-0044-overlap-compatible-backends.adoc).

## Before switching production

Rehearse on isolated infrastructure with synthetic data, private certificates and test credentials. Do not run the production workflow against a test project. The controller only changes membership of an existing load balancer. It cannot provision machines, change firewall rules, issue certificates, attach volumes or edit DNS.

1. Prepare one [state VM](state/README.md) and two [application VMs](app/README.md) on one private Hetzner network in the EU. Verify both IP families and the exact SSH host keys independently. Use different host keys. The state VM alone owns the two delete-protected volumes in `nbg1`. Retain the `getsituate-publication-` and `getsituate-backend-` name prefixes and the labels `application=getsituate` and `environment=production`. Keep both application VMs free of volumes and untrusted local users. Both slots stay allocated between updates.
2. Install the root-owned runtime files under `/opt/situate-rollout` with repository-relative paths. Retain the publisher and backup helpers described in the state guide. On the inactive slot install the qualified application files for the intended revision, including the tunnel unit. Review route, firewall, trusted peer and TLS changes separately before installing new host files. The controller checks hashes, not just filenames. A backend image change requires no new host files.
3. Rehearse the transition from the exclusive service on a restored copy. Record the PostgreSQL system ID, database OID, namespace and publication hashes. Verify that the `diagnostics` and `support` schemas are present and compatible. If either is missing, qualify an exclusive startup of the bridge image first. Overlap mode will not create them. Stop the exclusive process before starting the verified bridge image with `SITUATE_SYNC_OVERLAP=v1`. Never initialize the retained database. Verify the pair can overlap and that the previous binary can still read new writes. A schema change outside that contract needs a separate migration.
4. Configure both load balancer services as described in the [application guide](app/README.md). Check source addresses, forwarded header handling and readiness from the real balancer. Under continuous load, withdraw a target while a download, upload, authentication request and authenticated event stream are active. Compare response bytes and committed operation counts. A dropped stream must recover through the records API. Reject a configuration that resets ordinary transfers, serves stale feeds or exposes private routes. Repeat in reverse and interrupt the controller between each membership change.
5. For the approved migration, freeze publishers and deployments. Verify current backups and restoration, disable automatic recovery on the source VM and fence its writers before assigning storage. Use a maintenance window for the initial move. Verify the state host and start one app stack. Confirm that only this application is a healthy private target. Keep the second slot empty or cleanly drained. Change public DNS once to the load balancer, not to an application VM. Retain a safe path for cached legacy addresses until they expire. Do not allow the old host to publish or serve stale bytes.
6. Verify public TLS, the website, both desktop feeds, sign-in, synchronization and backup ownership. Keep staff access disabled unless separately authorized. Point `state.getsituate.com` and the publication SSH identities at the state VM. Update the pinned website and release SSH keys and set `WEBSITE_DEPLOY_HOST` to the state publisher. The public website and release URLs do not change.

## Workflow inputs

Set the repository variable `HOSTING_TOPOLOGY` to `blue-green` only after migration. An unset value still selects single-host deployment. Do not override it in individual environments. Keep `HOSTING_PRODUCTION_ENABLED` and `BACKEND_DEPLOY_ENABLED` set to `true`. Restrict the `hosting-production` environment to the protected `main` branch. Keep the backend image publication environment and package permissions from the [backend guide](../../backend/README.md).

The [Deploy backend workflow](../../../.github/workflows/deploy-backend.yml) now owns both application and origin changes in this mode. Configure the following in `hosting-production`:

- `BLUE_GREEN_MIGRATION_REVISION` (variable): exact approved 40-character main revision for the first operation. Remove it after success.
- `BACKEND_VOLUME_ID` (variable): independently verified backend volume ID.
- `HCLOUD_TOKEN` and `HOSTING_OPERATOR_KEY` (secrets): provider access for the intended project and the private key for `situate-ops` on these three hosts. Do not reuse the tunnel or publisher keys.
- `BLUE_GREEN_TARGET` (secret): private JSON inventory. Use positive integers for `balancer`, `network`, `publication_volume` and `backend_volume`. Set `ipv4` and `ipv6` to the balancer addresses, `pg_system_id` and `database_oid` to decimal strings, and `namespace` to the 64 lowercase hex characters from the verified store. Set `state` to one server object and `apps` to an array of two. Each object has an integer `id`, a public IPv4 string `ip` and the exact Ed25519 host public key `key` without a comment. Array order does not select the active host.

Dispatch **Deploy backend → rollout** on the approved revision. Keep publication paused until a successful blue-green operation exists. The first run verifies the installed bridge image against the candidate. Subsequent runs compare inputs against the last successful deployment. Nginx-only changes use a validated reload. Application changes use the verified image receipt, registry digest and disposable overlap test. Candidate startup does not switch traffic.

The controller takes the website and release locks before opening a GitHub deployment and holds them through verification and recording the revision. If a publisher holds either lock, wait for it to finish before starting a new run. A lost lock or an unresolved journal requires inspection.

Allow for two full downloads of the current DMG per application switch. Both start before admission. The controller resumes the IPv4 download after target removal and the IPv6 download after the old edge receives its shutdown signal. Both must match the published size and SHA-256. A failure during drain blocks completion. Do not readmit a partially stopped stack. Exercise authenticated requests and uploads in the isolated rehearsal; the production controller does not use a customer session.

## Failed operations and return

An unresolved GitHub operation blocks publication and further changes. Pause other operators. Check the deployment ID, source revision, target membership and health on both ports, both application journals, running image IDs, origin generation and volume attachments. Check the current database identity, not a pre-deployment dump. Do not clear the gate to retry a timed-out request.

- **Before admission:** keep the healthy predecessor. Inspect and retire the failed candidate only after confirming it receives no traffic. A partially staged stack requires manual inspection.
- **During overlap:** keep at least one privately verified, healthy target. If admission times out or the candidate fails a probe, the controller verifies the predecessor, withdraws the candidate and drains it after confirming removal. An uncertain provider response stops the operation instead of repeating it.
- **After withdrawal:** if the candidate loses health or a transfer fails before drain, the controller can add the privately verified predecessor even when the candidate is unhealthy. It verifies the predecessor behind the balancer before removing the candidate. After drain, use the [restart procedure](app/README.md) only with the recorded compatible image and unchanged settings. Confirm both roles before reversing the switch. Never revert the database or release pointers.
- **After an origin failure:** follow [origin recovery](state/README.md#reload-the-origin). A successful return to the previous rules does not mean the requested change was delivered.

Under [ADR-0020](../../../docs/architecture/09-architecture-decisions/ADR-0020-stop-failed-hosting-deployments.adoc), keep the operation unresolved while making repairs. Verify a single healthy target, current publication bytes, data ownership and settled journals. Match the exact `hosting-production-operation` deployment ID and revision to the failed run. Only after all writers and jobs have stopped may an authorized operator mark that record inactive:

```sh
gh api --method POST repos/getsituate/situate/deployments/DEPLOYMENT_ID/statuses \
  -f state=inactive -F auto_inactive=false
```

This does not certify the revision. An inactive record requires a new approved `BLUE_GREEN_MIGRATION_REVISION` and a successful rollout before publication.

## Local verification

With the pinned PostgreSQL, Nginx and Caddy images cached, run `node tools/run-coordinated.mjs -- node tools/hosting-checks.mjs`. Use the [two-image ingress test](../../backend/README.md#ingress-verification) to exercise authenticated requests, overlap and rollback on a disposable store.
