# Production infrastructure

Hetzner hosts `getsituate.com` on an immutable VM with a separate publication volume. The [immutable hosting runbook](immutable/README.md) covers image qualification, storage, recovery, backups and the production cutover.

The registrar, DNS zone, firewall, publisher public key and publication volume are existing resources. Manage them in Hetzner under separate review. Host replacement changes the existing apex A and AAAA records only; the aliases and mail records do not move. The production zone and publication volume retain deletion protection.

[ADR-0027](../../docs/architecture/09-architecture-decisions/ADR-0027-discover-production-hosting-in-hetzner.adoc) defines ownership. Do not initialize or apply the former Terraform configuration against the production project after the handoff.

## Production services and traffic activation

- [Host replacement and recovery](immutable/README.md#github-actions) use the existing protected GitHub environment and the Hetzner API.
- [Website publication](immutable/README.md#enable-automatic-website-publication) updates the static site without changing the app feed or replacing the host.
- [App publication](../releases/README.md) manages signed downloads and feed metadata independently.

## Verification

Run the offline hosting checks from the repository root:

```sh
node tools/hosting-checks.mjs
```

These checks do not contact Hetzner or qualify a production deployment.
