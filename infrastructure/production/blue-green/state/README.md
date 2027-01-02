# Persistent state host

The state host owns both protected volumes, the only publication writer and the [PostgreSQL backup timer](../../../backend/backups.md). Never let two hosts claim the volumes or run duplicate Compose projects on the same daemon.

## Prepare the host

1. Rehearse on isolated storage first. Verify the pinned host and volume IDs, independent restore, publication receipt, PostgreSQL system ID, database OID, namespace and grants. Before reassigning either volume, pause deployments and publishers, fence the previous state host and prevent its services and backup timer from restarting. Confirm exclusive attachment. Verify the [publisher accounts and keys](../../immutable/README.md#enable-automatic-website-publication) and the [backup configuration](../../../backend/backups.md#install-on-the-state-host). Require Docker Engine 28 or later with normal bridge isolation, no direct routing and the three pinned images already loaded. Deny external access to container networks and all state ports.
2. Install this directory's `compose.yaml`, `postgres.yaml`, `Caddyfile` and `origin.py` as root-owned files in `/opt/situate-rollout/infrastructure/production/blue-green/state`. Restrict the `state/` directory to root (`0700`) so local accounts cannot reach the configuration through a shared group ID. Create its empty `origin/` subdirectory as root (`0755`) and keep it across deployments. Nginx reads the generated files (`root:101`, mode `0640`) through a read-only bind mount of `origin/`. Install `situate-serving.service` and `situate-postgres.service` in `/etc/systemd/system/` and `serving.conf` in `/etc/systemd/system/situate-serving.service.d/`. Run `systemctl daemon-reload`. Verify the [host files and accounts](#host-files-and-accounts) before starting either service.
3. Mount the separate existing backend volume at `/srv/situate-backend` by verified Hetzner device ID (ext4, `rw,nodev,nosuid,noexec`, root mode `0700`). Record its independently verified numeric Hetzner ID alone in root-owned `/etc/situate/backend-volume-id`. Require an existing PostgreSQL 17 cluster at `postgres/`, with password authentication for network clients. Start `situate-postgres.service`. The service checks the mount and runs PostgreSQL directly, without the image initialization script. Verify identity and authenticated access before admitting applications. Keep `/etc/situate/backup.env` bound to the verified namespace and `BACKUP_COMPOSE_PROJECT=situate-backend`. Start `situate-backup.timer` only here and verify a fresh backup and isolated restore.
4. Follow the [publication recovery checks](../../immutable/README.md#protect-the-publication-volume) before mounting restored data. Use `state.sh mount VOLUME_ID` and `state.sh bind SITE_SHA DOWNLOAD_SHA UPDATE_SHA` with the independently captured publication digests. Keep the existing `/srv/situate-state/website/current` and `/opt/situate` distribution bind. Retain the protected `tls/caddy` account and certificate directories: the publication verifier still checks them during binding and promotion. Provision a trusted `getsituate.com` full chain and matching private key as `fullchain.pem` and `key.pem` under `/srv/situate-state/tls/qualification/` (root only). This private Caddy listener does not request certificates. Between release operations, verify the renewed chain, name, expiry and key match. Replace both files before expiry, restart only `qualification` from the state Compose directory and repeat the HTTPS check below. This does not rotate [public certificates](../app/README.md#rotate-public-certificates).
5. With publication still frozen, run the following as root from a reviewed source checkout on the host. For a remote install, stream the same file to the command's stdin.

   ```sh
   python3 -IB /opt/situate-rollout/infrastructure/production/blue-green/state/origin.py prepare - < infrastructure/production/docker/nginx.conf
   systemctl start situate-serving.service
   curl -fsS --noproxy '*' http://127.0.0.1:18080/healthz
   curl -fsS --noproxy '*' --resolve getsituate.com:24443:127.0.0.1 -o /dev/null -w '%{http_code}\n' https://getsituate.com:24443/healthz
   ```

   Expect `ok` and `204`. Check the website and both platforms' published feeds against the receipt. Only then run `/usr/local/lib/situate/state.sh enable --confirm-publication`. Verify `state.sh writable` and `systemctl is-active situate-serving.service` and check the [deployment record](../README.md#failed-operations-and-return) before resuming publishers. `deploy` keeps its dedicated `127.0.0.1:24443` forward. The qualification route reads only `.qualification-view`, never the current feed.

After a reboot, reverify ownership, mounts and current publication evidence before restarting. Do not replay `prepare` or reuse an outdated receipt.

## Host files and accounts

Install these root-owned files in `/usr/local/lib/situate/` from the reviewed revision. Keep scripts invoked directly executable and preserve the `host/` subdirectory.

- From [publication storage](../../immutable/): `state.sh`, `verify-state.py`, `freeze-release.py`, `qualification-nginx.conf`, `website.py`, `website_content.py` and `website-ssh.sh`.
- From [release publication](../../../releases/remote.py): install `remote.py` as `release_storage.py`.
- From [the backend](../../../backend/): `preflight.py`, `host/runtime.py` and the [backup job](../../../backend/backups.md#install-on-the-state-host). Install [the catalog query](../../../../services/backend/src/catalog.sql) as `host/catalog.sql`.

Keep the unmounted directories `/srv/situate-state`, `/opt/situate` and `/srv/situate-backend` empty and root-owned (mode `0700`). Preserve the distribution tree's owner `deploy` (UID 1100) and mode `0755` on the volume. Restrict its SSH forwarding to local connections to `127.0.0.1:24443`. Keep the [website receiver](../../immutable/README.md#enable-automatic-website-publication) separate from `deploy` and `situate-ops`. Verify the account restrictions and host key before restoring SSH access.

## Application tunnels

Create a dedicated `situate-state` account with no password login, no privileged groups and a non-login shell. Add it to the host's `AllowUsers` list and install `tunnel.conf` as an SSH server drop-in. Install a distinct public key per application host in root-owned `/etc/ssh/situate-state.pub`, readable by the account. Restrict each entry with `from="APP_PRIVATE_IP",restrict,port-forwarding`. Allow application SSH only from the private network. Check `sshd -t` and `sshd -T -C user=situate-state,host=app,addr=APP_PRIVATE_IP` before reloading SSH. Verify both local forwards with pinned host keys; reject shells, remote forwarding and every other destination, including the qualification listener. Revoke retired keys.

## Reload the origin

Use [Deploy backend](../README.md#workflow-inputs) for routing changes. For manual recovery, pause deployments and both publishers and verify that neither publication lock is held. Send only the reviewed `infrastructure/production/docker/nginx.conf` bytes on stdin to this state-host command through the trusted operations channel, never the application tunnel account:

```sh
sudo -n python3 -IB /opt/situate-rollout/infrastructure/production/blue-green/state/origin.py reload -
```

The helper validates the rendered rules in the running, digest-checked container before replacing `origin/active.conf`. It signals a graceful reload and checks the new worker generation, site, feed bytes and private listener. Failed checks restore the previous rules without moving publication pointers. The command still fails. For a deliberate reversal, submit the previous reviewed source through the same command.

If `origin/pending` remains, stop deployment. Its lines identify the previous and attempted files. Compare `active.conf`, the live `X-Origin-Generation` header on `/healthz`, container logs and publication digests. Reconcile under the operations lock before clearing the marker; do not retry an uncertain change. Retain the numbered configuration files for recovery.

## Local verification

With Docker, Compose, OpenSSL and the pinned images available, run from the repository root:

```sh
node tools/run-coordinated.mjs -- python3 -B -m unittest discover -s infrastructure/production/blue-green/state -v
```
