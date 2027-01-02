# Blue-green hosting

The load balancer directs traffic to application hosts. The state host owns the database and [publication data](../immutable/README.md) and sends [encrypted backups](../../backend/backups.md) to a separate bucket. See [traffic switching](../../../docs/architecture/09-architecture-decisions/ADR-0043-route-traffic-between-application-hosts.adoc) and [backend compatibility](../../../docs/architecture/09-architecture-decisions/ADR-0044-overlap-compatible-backends.adoc).

## Prepare and rehearse

Rehearse on isolated infrastructure with synthetic data, private certificates and test credentials. Do not run the production workflow against a test project. The controller only changes membership of an existing load balancer. It cannot provision machines, change firewall rules, issue certificates, attach volumes or edit DNS.

1. Prepare one [state VM](state/README.md) and two [application VMs](app/README.md) on one private Hetzner network in the EU. Verify both IP families and the exact SSH host keys independently. Use different host keys. The state VM alone owns the two delete-protected volumes in `nbg1`. Retain the `getsituate-publication-` and `getsituate-backend-` name prefixes and the labels `application=getsituate` and `environment=production`. Keep both application VMs free of volumes and untrusted local users. Both slots stay allocated between updates.
2. Install the root-owned runtime files under `/opt/situate-rollout` with repository-relative paths. Retain the publisher and backup helpers described in the state guide. On the inactive slot install the qualified application files for the intended revision, including the tunnel unit. Review route, firewall, trusted peer and TLS changes separately before installing new host files. The controller checks hashes, not just filenames. A backend image change requires no new host files.
3. On a restored, isolated copy, verify the PostgreSQL system ID, database OID, namespace and publication hashes. Check that the `diagnostics` and `support` schemas exist and match both images. Never initialize the retained database. Verify that both images can run with `SITUATE_SYNC_OVERLAP=v1` and that the previous binary can still read new writes. A schema change outside that contract needs a separate migration.
4. Configure both load balancer services as described in the [application guide](app/README.md). Check source addresses, forwarded header handling and readiness from the real balancer. Under continuous load, withdraw a target while a download, upload, authentication request and authenticated event stream are active. Compare response bytes and committed operation counts. A dropped stream must recover through the records API. Reject a configuration that resets ordinary transfers, serves stale feeds or exposes private routes. Repeat in reverse and interrupt the controller between each membership change.
5. Verify the [DNS records](../README.md#dns-records), public TLS, website, both desktop feeds, sign-in and synchronization. Keep staff access disabled unless separately authorized. Pin the website and release SSH keys independently. Set `WEBSITE_DEPLOY_HOST` to the state host's release publisher, not the public load balancer.
6. Verify that only the state host runs the backup timer. Check a fresh backup and [restore it in isolation](../../backend/backups.md#rehearse-recovery) before opening access. Confirm that exactly one application host serves traffic and the other is empty or cleanly drained.

## Workflow inputs

[Deploy backend](../../../.github/workflows/deploy-backend.yml) handles both application and origin changes on protected `main`. Restrict `hosting-production` and `backend-image-publication` to that branch. Check [package access](../../backend/README.md#deploy-and-test). Configure these inputs in `hosting-production`:

- `BACKEND_VOLUME_ID` (variable): independently verified backend volume ID.
- `HCLOUD_TOKEN` and `HOSTING_OPERATOR_KEY` (secrets): provider access for the intended project and the private key for `situate-ops` on these three hosts. Do not reuse the tunnel or publisher keys.
- `BLUE_GREEN_TARGET` (secret): private JSON inventory. Use positive integers for `balancer`, `network`, `publication_volume` and `backend_volume`. Set `ipv4` and `ipv6` to the balancer addresses, `pg_system_id` and `database_oid` to decimal strings, and `namespace` to the 64 lowercase hex characters from the verified store. Set `state` to one server object and `apps` to an array of two. Each object has an integer `id`, a public IPv4 string `ip` and the exact Ed25519 host public key `key` without a comment. Array order does not select the active host.

On a push to current `main`, the workflow compares rollout inputs with the latest operation only if it succeeded. Otherwise, follow [recovery](#failed-operations-and-return). Unchanged inputs need no rollout. Nginx-only changes use a validated reload. Application changes use the verified image receipt, registry digest and disposable overlap test. Candidate startup does not switch traffic.

The controller takes the website lock (`/run/situate-state/lock`) and release lock (`/opt/situate/release.lock`) before opening a GitHub deployment and holds them through verification and recording the revision on the host. If a publisher holds either lock, wait for it to finish before starting a new run. A lost lock or an unresolved journal requires inspection.

Allow for two full downloads of the current DMG per application switch. Both start before admission. The controller resumes the IPv4 download after target removal and the IPv6 download after the old edge receives its shutdown signal. Both must match the published size and SHA-256. A failure during drain blocks completion. Do not readmit a partially stopped stack. Exercise authenticated requests and uploads in the isolated rehearsal; the production controller does not use a customer session.

## Failed operations and return

An unresolved GitHub operation blocks publication and further changes. Pause other operators. Check the deployment ID, source revision, target membership and health on both ports, both application journals, running image IDs, origin generation and volume attachments. Check the current database identity, not a pre-deployment dump. Do not clear the gate to retry a timed-out request.

- **Before admission:** keep the healthy predecessor. Inspect and retire the failed candidate only after confirming it receives no traffic. A partially staged stack requires manual inspection.
- **During overlap:** keep at least one privately verified, healthy target. If admission times out or the candidate fails a probe, the controller verifies the predecessor, withdraws the candidate and drains it after confirming removal. An uncertain provider response stops the operation instead of repeating it.
- **After withdrawal:** if the candidate loses health or a transfer fails before drain, the controller can add the privately verified predecessor even when the candidate is unhealthy. It verifies the predecessor behind the balancer before removing the candidate. After drain, use the [restart procedure](app/README.md) only with the recorded compatible image and unchanged settings. Confirm both roles before reversing the switch. Never revert the database or release pointers.
- **After an origin failure:** follow [origin recovery](state/README.md#reload-the-origin). A successful return to the previous rules does not mean the requested change was delivered.

### Requalify after repair

Keep the operation unresolved while making repairs ([ADR-0020](../../../docs/architecture/09-architecture-decisions/ADR-0020-stop-failed-hosting-deployments.adoc)). Before requesting another rollout:

1. Independently restore one serving target. Check its image against the receipt and run the [private probes](app/README.md#controller-interface). Verify that it is the **only** registered target and healthy on both ports. Confirm the other slot is empty or cleanly drained. A reboot or missing host journal does not authorize admission.
2. Verify current publication bytes, database identity, volume ownership and settled journals. Match the exact `hosting-production-operation` deployment ID and revision to the failed run.
3. Stop all deployment and publication jobs and confirm that no writer can change the verified state. Only then may an authorized operator mark that record inactive:

```sh
gh api --method POST repos/getsituate/situate/deployments/DEPLOYMENT_ID/statuses \
  -f state=inactive -F auto_inactive=false
```

Marking the operation inactive records the reconciliation, not a successful deployment. Only a **manual dispatch of Deploy backend on current protected `main`** can requalify the independently restored sole target. A push cannot do this. Keep publication paused until the new operation succeeds. Never fall back to an earlier success.

If the deployment journal is missing, stop and investigate the missing evidence. Absence is not an inactive record or permission to activate automatically. Do not fabricate a record to unblock delivery.

## Local verification

With the pinned PostgreSQL, Nginx and Caddy images cached, run `node tools/run-coordinated.mjs -- node tools/hosting-checks.mjs`. Use the [two-image ingress test](../../backend/README.md#ingress-verification) to exercise authenticated requests, overlap and rollback on a disposable store.
