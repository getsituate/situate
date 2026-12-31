# Production infrastructure

[Blue-green hosting](blue-green/README.md) separates public traffic from storage. A Hetzner load balancer routes requests to the application hosts. The state host owns the publication and PostgreSQL volumes. Application updates move traffic, not data.

The [migration](blue-green/README.md#before-switching-production) requires separate approval. Keep the DNS zone and both volumes protected from deletion. Manage registration, DNS, firewall rules and publisher access separately from deployments.

## DNS records

After migration, point the apex A and AAAA records at the load balancer and `state.getsituate.com` at the state host for publisher SSH. Application rollouts change neither record. Hetzner maintains NS and SOA. Manage these records in the `getsituate.com` zone. Names are relative to the zone; `@` denotes the apex.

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

- Use [blue-green delivery and recovery](blue-green/README.md) to change targets or reload the publication origin.
- [Website publication](immutable/README.md#enable-automatic-website-publication) updates the static site without changing the app feed.
- [App publication](../releases/README.md) manages signed downloads and feed metadata independently.

## Verification

Run the hosting checks from the repository root with Docker, Compose and the [pinned test images](blue-green/README.md#local-verification) available:

```sh
node tools/run-coordinated.mjs -- node tools/hosting-checks.mjs
```

These checks do not contact Hetzner or qualify a production deployment.
