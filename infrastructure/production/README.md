# Production infrastructure

Hetzner hosts `getsituate.com` on an immutable VM with a separate publication volume. The [immutable hosting runbook](immutable/README.md) covers image qualification, storage, recovery, backups and the production cutover.

The registrar, DNS zone, firewall, publisher public key and publication volume are existing resources. Manage them in Hetzner under separate review. Host replacement changes the existing apex A and AAAA records only; the aliases and mail records do not move. The production zone and publication volume retain deletion protection.

[ADR-0027](../../docs/architecture/09-architecture-decisions/ADR-0027-discover-production-hosting-in-hetzner.adoc) defines ownership. Do not initialize or apply the former Terraform configuration against the production project after the handoff.

## Admin DNS alias

The [admin DNS configuration](admin-dns/main.tf) manages only the CNAME from `admin.getsituate.com` to `getsituate.com.` in the existing Hetzner zone. Host replacement still owns the apex addresses. It neither runs Terraform nor needs its state.

Use Terraform 1.5 or later in the 1.x series. Supply `HCLOUD_TOKEN` through the operator environment for the verified production project. Use one operator at a time: the local lock does not coordinate separate machines. Keep this state outside the checkout, separate from all previous infrastructure state.

```sh
umask 077
state="$HOME/.local/state/situate/admin-dns"
mkdir -p "$state"
cd infrastructure/production/admin-dns
terraform init -lockfile=readonly -backend-config="path=$state/terraform.tfstate"
terraform validate
```

Check all record types at `admin` in Hetzner. If an existing CNAME already points to the intended target and is missing from this state, import it with `terraform import hcloud_zone_rrset.admin getsituate.com/admin/CNAME`. Stop on conflicting records or another state owner.

Run `terraform plan`. For a free name, expect only the creation of `hcloud_zone_rrset.admin`. For an existing alias, review any differences separately. During the [approved route change](immutable/README.md#change-the-admin-route), run `terraform apply` and check its proposed changes again before confirming. Verify that a subsequent plan shows no changes, then check [both public address families](../backend/README.md#manage-admin-access). Revoking portal access does not require deleting the alias.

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
