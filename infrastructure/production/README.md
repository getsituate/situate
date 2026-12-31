# Production infrastructure

Hetzner hosts `getsituate.com` on an immutable VM with a separate publication volume. The [immutable hosting runbook](immutable/README.md) covers image qualification, storage, recovery, backups and the production cutover.

The registrar, DNS zone, firewall, publisher public key and publication volume are existing resources. Manage them in Hetzner under separate review. Host replacement changes the existing apex A and AAAA records only; the aliases and mail records do not move. The production zone and publication volume retain deletion protection.

[ADR-0027](../../docs/architecture/09-architecture-decisions/ADR-0027-discover-production-hosting-in-hetzner.adoc) defines ownership. Do not initialize or apply the former Terraform configuration against the production project after the handoff.

## DNS records

The single-host workflow updates only the A and AAAA records at `getsituate.com` when it replaces the server. After [blue-green migration](blue-green/README.md), the apex points to the load balancer and `state.getsituate.com` identifies the publication host for SSH. Application rollouts change neither record. Hetzner maintains NS and SOA. Manage the following records manually in the Hetzner zone for `getsituate.com`. Names are relative to the zone; `@` denotes the zone itself.

| Name                  | Type  | Target or purpose                                               | TTL (seconds) |
| --------------------- | ----- | --------------------------------------------------------------- | ------------: |
| `www`                 | CNAME | `getsituate.com.`                                               |           900 |
| `reboot`              | CNAME | `getsituate.com.`                                               |           300 |
| `sync`                | CNAME | `getsituate.com.`                                               |           300 |
| `admin`               | CNAME | `getsituate.com.`                                               |           300 |
| `@`                   | MX    | `1 smtp.google.com.`                                            |            60 |
| `@`                   | TXT   | SPF and Google site verification (two values in one record set) |            60 |
| `google._domainkey`   | TXT   | Google DKIM                                                     |            60 |
| `_dmarc`              | TXT   | Domain DMARC policy                                             |           300 |
| `mail`                | TXT   | Outbound mail SPF                                               |           300 |
| `mta._domainkey.mail` | TXT   | Outbound mail DKIM                                              |           300 |

Before changing a record, check all record types at that name. Save the output of `hcloud zone export-zonefile getsituate.com` privately after each change. Recover individual records from the latest verified export. Do not import the whole zone: the saved A and AAAA records may point to a retired server. Check TXT values against the current mail and verification settings. Preserve both values at `@` when editing either one.

After restoring an alias, query the authoritative nameservers and confirm that the alias resolves to the same IPv4 and IPv6 addresses as the zone apex. Never copy a VM address into an alias. DNS alone does not grant [admin access](../backend/README.md#manage-admin-access).

## Production services and traffic activation

- Use [host replacement and recovery](immutable/README.md#github-actions) for single-host installations only.
- After migration, use [blue-green delivery and recovery](blue-green/README.md) to change targets or reload the publication origin.
- [Website publication](immutable/README.md#enable-automatic-website-publication) updates the static site without changing the app feed or replacing the host.
- [App publication](../releases/README.md) manages signed downloads and feed metadata independently.

## Verification

Run the hosting checks from the repository root with Docker, Compose and the [pinned test images](blue-green/README.md#local-verification) available:

```sh
node tools/run-coordinated.mjs -- node tools/hosting-checks.mjs
```

These checks do not contact Hetzner or qualify a production deployment.
