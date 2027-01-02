# Application host

Use one stack per dedicated Linux amd64 VM. These commands do not change DNS, load balancer membership, the publication tree or the database schema. The controller must verify host identity, serialize operations and confirm target removal before draining or reusing a host.

## Provision once

Install Docker with Compose, Python 3, curl, systemd with `LoadCredential` and OpenSSH. Copy this directory and the two [gateway files](../../../backend/host/) (`Caddyfile` and `sync.caddy`) with their repository-relative paths intact. Install `situate-tunnel@.service` in `/etc/systemd/system/` and run `systemctl daemon-reload`. Preload the Caddy digest in `compose.yaml`. The controller must preload and verify the backend image ID for `ghcr.io/getsituate/situate-backend@sha256:…`. Neither service pulls at startup.

Keep `/etc/situate-app` root-owned, mode `0700`. Provision these files privately outside the checkout:

- `app.json` (root, `0600`): one JSON object with six distinct string values. `APP_IP`, `LB_IP` and `STATE_IP` are exact private IPv4 addresses of this host, the load balancer and the state host. `DB_PASSWORD` and `CODE_KEY` must match the initialized store and existing backend. Use a separate `PROBE_KEY` per host. Each key or password is 32 random bytes encoded as 64 lowercase hex characters.
- `hosted.json` (UID 65532, `0400`): [hosted backend configuration](../../../../services/backend/README.md#hosted-mode) with `trusted_peer` set to `127.0.0.1`. Host networking makes the VM a single trust boundary. Do not grant untrusted shell access, port forwarding or co-tenancy. In particular, do not forward the backend listener at `127.0.0.1:18081`.
- `identity` and `known_hosts` (root, `0600`): a dedicated noninteractive SSH key and an independently verified `situate-state ssh-ed25519 …` host key entry. Authorize the client public key only for the restricted `situate-state` account on `STATE_IP:22`. The unit forwards `127.0.0.1:15432` (PostgreSQL) and `127.0.0.1:18080` (website) to the same loopback endpoints on the state host. Keep these ports reserved. Rotate the key and stop the old unit before changing state hosts.
- `tls/fullchain.pem` and `tls/key.pem` (root, `0600`): a trusted certificate chain and matching private key covering `getsituate.com` and the `www`, `reboot`, `sync` and `admin` subdomains. [Rotate the pair](#rotate-public-certificates) before expiry. The edge does not obtain certificates or expose a Caddy admin endpoint.

Allow incoming TCP 80 and 443 on `APP_IP` **only from `LB_IP`** in the host firewall, including on the private network. Configure both Hetzner services as TCP with the same destination port and PROXY protocol enabled. For both, check HTTP on port 80, host `getsituate.com`, path `/healthz`, expected status 200 and body `ok` followed by a newline. This checks backend readiness and the origin. Caddy accepts PROXY metadata only from `LB_IP/32`; plain HTTP health checks and loopback probes do not need a PROXY preamble. The listener policy does not replace the firewall.

If the SSH tunnel breaks, systemd reconnects it. A backend readiness probe that detects a closed PostgreSQL session makes the overlap process exit with an error. Docker restarts that container with the same image and settings. The process must reacquire its locks and pass readiness before taking traffic. A slow probe alone does not trigger a restart. If startup keeps failing, check the tunnel, database identity and admission policy before intervening.

## Controller interface

Run as root from this directory. Exit zero indicates success. A failure or lost response requires reconciliation against the actual target set, `/var/lib/situate-app/deployment.json`, container states and tunnel unit. Do not automatically retry, force-remove containers or admit a partially staged host.

| Command                                          | When to run and what it does                                                                                                                                                                                                                    |
| ------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `python3 app.py stage sha256:<64 lowercase hex>` | On a verified inactive host without a deployment record. Starts the pinned tunnel and stack, records the digest and full container IDs, then runs the private probes. Requires an initialized overlap-compatible database.                      |
| `python3 app.py probe`                           | Before admission or return. Checks running identities, the tunnel, key-protected HTTPS on loopback port 25443, certificates, public route restrictions, redirects and both current release feeds. All edge checks resolve directly to loopback. |
| `python3 app.py drain`                           | Only after confirmed removal. Stops new edge connections, drains the backend and proxies, then marks the retained record drained after all three exit zero.                                                                                     |
| `python3 app.py restart`                         | On a drained host with unchanged files. Restarts the same containers against current state and probes again. Confirm health behind the balancer before withdrawing the other host.                                                              |
| `python3 app.py retire`                          | When return is no longer needed. Removes only the recorded, cleanly drained containers and then the record. Leaves the tunnel, credentials, gateway CA and images in place for reuse.                                                           |

After target removal, the edge stops accepting connections. The backend closes event streams on `SIGUSR1` but continues to accept requests from the proxies. The controller waits for the edge to finish uploads and downloads, then drains the gateway and finally stops the backend. The 900-second wait deadline stops the command without forcing termination or granting retirement. Container exits cannot prove that the balancer preserved existing connections or that a client received every byte. Verify a concurrent authenticated exchange and download through the balancer before retiring the old target.

## Rotate public certificates

Renew externally with enough time to qualify both slots. Verify the chain, names, expiry and key match. Install the pair together on an empty, unregistered slot before staging. Keep the serving stack and any retained return stack unchanged. Replacing files alone does not reload the running edge.

Use the [application rollout](../README.md#workflow-inputs) to qualify the new stack. Check the certificate it serves privately before admission and publicly over IPv4 and IPv6 after withdrawal. Update the other slot after clean drain and retirement, before its next use. If no application change is due before expiry, arrange approved maintenance; an unchanged push need not stage a stack. The [private qualification listener](../state/README.md#prepare-the-host) uses a separate pair.

## Local checks

From the repository root, with the pinned Caddy image cached and OpenSSL available:

```sh
node tools/run-coordinated.mjs -- python3 -B -m unittest discover -s infrastructure/production/blue-green/app
```

The Docker tests use synthetic certificates and an isolated network with a stand-in backend and origin. They do not start a system unit, contact Hetzner or qualify a real database overlap.
