# Website and release storage

The [state host](../blue-green/state/README.md) holds the website and signed application releases on the publication volume. Website activation changes only `website/current`. The [release publisher](../../releases/README.md) owns the release tree and feed pointers. Nginx reads both trees without write access.

## Website-only publication

Build a new static tree in an empty private staging directory using the existing website builder from the reviewed content revision. Use the approved public analytics configuration, if any. For an artifact with analytics disabled, run from the repository root:

```sh
node --input-type=module -e 'import { build } from "./website/site.mjs"; await build(process.argv[1], { analyticsToken: "" })' /new/private/site
```

Record the revision and run `python3 infrastructure/production/immutable/website.py digest /new/private/site`. Transfer only this reviewed static tree to a root-controlled staging directory. The SHA-256 covers paths, entry types and file bytes; symlinks, special files and release routes are rejected. Pause automatic publication and verify the mount on the state host. Use `seed` only for an empty website before service startup, or `activate` to update a running website:

```sh
sudo python3 /usr/local/lib/situate/website.py seed SITE_SHA /root/reviewed-site --confirm-website SITE_SHA
sudo python3 /usr/local/lib/situate/website.py activate SITE_SHA /root/reviewed-site --confirm-website SITE_SHA
```

Activation copies new bytes into a content-addressed directory and atomically changes `website/current`; omit the path to select a stored website version. It cannot modify app publication or proxy configuration. Verify HTTPS and confirm both current JSON digests are unchanged. `website.pending`, `current.next` or `.incoming-*` behind an interruption block activation. Inspect the journal, pointer and version digests against the original reviewed input. Preserve evidence and reconcile while writers are frozen; never delete a marker to force a retry.

### Enable automatic website publication

The [website workflow](../../../.github/workflows/deploy-website.yml) checks hosting readiness before building the latest `main` and again before publication. It sends the checked tree to `situate-website@state.getsituate.com`, not to the public load balancer.

1. Restrict the `website-production` environment to protected `main`. On the state host, verify the dedicated `situate-website` account, [forced SSH command](website-ssh.sh) and [sudo policy](website.sudoers). The key must grant access only to the website receiver.
2. Enroll a dedicated Ed25519 public key. For first enrollment, pass the public key without its comment on standard input to `sudo python3 /usr/local/lib/situate/website_content.py install-key`. Do not replace an existing key during a deployment.
3. In `website-production`, set the secret `WEBSITE_CONTENT_SSH_KEY` to the matching private key and the variable `WEBSITE_CONTENT_KNOWN_HOSTS` to the independently verified SSH host entry for `state.getsituate.com`.
4. Review the build and the optional repository variable `SITUATE_POSTHOG_TOKEN`, which also affects macOS builds. Leave it unset to disable analytics. After [hosting activation](../blue-green/README.md#workflow-inputs), set the repository variable `WEBSITE_DEPLOY_ENABLED=true`.

The receiver uses the existing volume and holds the state lock through HTTPS
verification. A confirmed mismatch restores the previous website pointer.
An interrupted upload or inconclusive check can leave a `website.pending` marker that blocks further publication. Freeze writers and reconcile the
journal and both content digests before retrying. After a settled failure,
dispatch **Deploy website** against `main` to publish the checked build again.
Neither website deployment nor rollback changes the app update feed.

## Protect the publication volume

Keep encrypted off-host copies of the website versions and pointer, the full distribution tree (including manifests, publication history, journals and checkpoints) and TLS state. Take a consistent snapshot or stop writers and certificate updates during the backup. Keep signing keys off the hosts. Independently record the latest committed version, feed and artifact hashes and backup identity at each publication.

If publication storage is lost:

1. Stop publication and fence the writer. Compare the provider attachments, `findmnt` sources and mount flags, `/run/situate-state`, publisher journals and independent evidence. A timeout does not establish whether an operation took effect.
2. Retain the affected volume for investigation. Restore the exact latest committed bytes and publisher state to a separately approved ext4 volume without a serving bind.
3. Verify both desktop feeds, release inventory, website pointer and TLS material against the independent records before [mounting and enabling publication](../blue-green/state/README.md#prepare-the-host). If the latest state cannot be proved, keep traffic and publishers paused. Never restore an older feed to bring the site back online.

For an interrupted release, follow [publication reconciliation](../../releases/README.md#when-a-hosted-release-fails). For an unresolved deployment, follow [traffic recovery](../blue-green/README.md#failed-operations-and-return).
