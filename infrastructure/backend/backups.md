# Hosted backend backups

The [timer](situate-backup.timer) runs at 02:15 UTC and catches up after downtime. The [job](backup.py) finds the running Compose service `postgres`, checks its store namespace and uses the container's own `pg_dump`. It streams a custom-format dump to age and uploads only the completed ciphertext. A successful run checks the remote object's size, not whether it can be restored.

These units are separate from the website image and local development stack. They do not provision storage, install themselves or enable the hosted service.

## Prepare a private bucket

1. Use a dedicated, private, never-versioned bucket in a separate Hetzner project. Check the region, project, bucket ownership, access policy and cost before provisioning. Keep the bucket and the host in the EU.
2. With administrative credentials **off the host**, check that no other objects or lifecycle rules use the bucket. Applying a [lifecycle configuration](https://docs.hetzner.com/storage/object-storage/howto-protect-objects/manage-lifecycle/) replaces its rules and can expire existing objects. Only after approval, run from this directory with the intended `LOCATION` and `BUCKET`:

   ```sh
   aws --region "$LOCATION" --endpoint-url "https://$LOCATION.your-objectstorage.com" \
     s3api put-bucket-lifecycle-configuration --bucket "$BUCKET" \
     --lifecycle-configuration file://backup-lifecycle.json
   aws --region "$LOCATION" --endpoint-url "https://$LOCATION.your-objectstorage.com" \
     s3api get-bucket-lifecycle-configuration --bucket "$BUCKET"
   ```

3. Confirm that only `backend/` expires after seven days and incomplete multipart uploads expire after one day. Expiration is asynchronous and continues during outages. This is not a rolling minimum of seven successful backups. Versioning would retain old data behind delete markers.
4. Restrict the host's separate S3 credentials to uploads, multipart abort and object metadata checks under that prefix. Verify the effective bucket policy, including denial of deletion and policy changes. Do not reuse project administration credentials.
5. On a separate recovery machine, run `age-keygen -o identity` in protected storage and obtain the public recipient with `age-keygen -y identity`. Keep the private identity and a recoverable copy outside the host and bucket. Use a classic X25519 recipient for Ubuntu 24.04's age 1.1. With age 1.4 or newer, add `-pq=false` to the key-generation command for compatibility. Verify the recipient independently before installation. Retain old identities until all corresponding objects have expired.

## Install on the backend host

The reviewed host build includes Python 3 with Boto3, Docker CLI and age. Use AWS CLI v2 only on the administrative machine for bucket setup. Use a local Docker socket and reserve space in `/var/tmp` for one complete encrypted dump. PostgreSQL must allow the container's OS user `postgres` to connect over its Unix socket as database owner `situate` to database `situate` without prompting. Do not publish a database port.

Supply the following environment variables via root-owned systemd environment files (mode `0600`, directory `0700`) **after** image creation. Use one literal assignment per line. Keep them out of source control, the VM image and the publication volume.

| File                            | Variables                                                                                                                                                          |
| ------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `/etc/situate/backup.env`       | `BACKUP_COMPOSE_PROJECT`, `BACKUP_NAMESPACE` (independently verified 64 lowercase hex characters from `public.service_state`), `BACKUP_AGE_RECIPIENT` (public key) |
| Same file                       | `BACKUP_LOCATION` (`fsn1`, `nbg1` or `hel1`), `BACKUP_BUCKET`, `BACKUP_ACCESS_KEY_ID`, `BACKUP_SECRET_ACCESS_KEY`                                                  |
| `/etc/situate/backup-alert.env` | `BACKUP_SLACK_WEBHOOK_URL` (dedicated incoming webhook for operations)                                                                                             |

The immutable build installs the units. Bootstrap and handoff copy the private environment files from the backend volume, add the observed namespace and Compose project, start the first backup on a new host and enable both timers. Check `systemctl list-timers situate-backup.timer situate-backend-health.timer` and `journalctl -u situate-backup.service -n 10`.

Check the new object with independent read access and rehearse a restore. In an isolated deployment, test an incorrect namespace: the job must fail without uploading and the alert must arrive without database or provider details. Restore the correct configuration. The hourly monitor checks readiness, the 2 GB free-space reserve, 90% usage of account and store quotas, and whether a verified upload finished within 26 hours.

A failed run triggers the [Slack alert](situate-backup-alert.service). If the host, timer or network is down, no alert may arrive. Check the newest verified object's age independently each day. Investigate missing backups before the last good copy expires. Check both unit journals and reconcile the bucket before repeating an interrupted upload.

Schedule a host handoff outside the backup window. The backup service and host transfer take the same exclusive lock. An active or failed backup blocks the handoff before publication freezes or the backend shuts down. After HTTPS verification, the host rechecks the frozen publication and reacquires the lock before suspending the backend. A backup that started during verification leaves the backend running and publication frozen for reconciliation. Reconcile any failed upload first. Verify the same store and repeat the first-run checks on the replacement. Never run both timers against the same store.

## Rehearse recovery

For a local test with the cached PostgreSQL image from [Compose](../../services/backend/compose.yaml), Docker, age and age-keygen, run from the repository root:

```sh
node tools/run-coordinated.mjs -- python3 -B infrastructure/backend/restore_smoke.py
```

The test uses synthetic rows and an isolated container without external networking. It checks a publication and a session revoked after the dump. It does not test the provider or qualify a live restore.

For an actual object, use an isolated recovery host with no application traffic, mail delivery or connection to a serving database. Verify the object identity and size against the successful job. Download the ciphertext with read-only credentials. Use the same PostgreSQL major version and an empty disposable cluster. With Bash, a local Unix socket, a fresh database owner and the private identity available only on the recovery host:

```bash
set -o pipefail
createdb -h /var/run/postgresql -T template0 situate_restore &&
  age --decrypt -i "$IDENTITY" "$ARCHIVE" |
    pg_restore -h /var/run/postgresql --exit-on-error --single-transaction \
      --no-owner --no-acl -d situate_restore
```

Discard the isolated result if either command fails. Verify the store namespace, schema marker and catalog fingerprint, account and grant state, and latest publication against independent evidence. For a synthetic drill, read the expected publication and confirm that a session revoked after the dump is still present in the restored copy. Database roles, deployment configuration and service secrets are not part of this dump.

**Do not route clients to the restored database.** A passing readiness probe cannot detect later revocations, account deletions, key replacements or lost publications. A restore can also revive revoked report tokens. Start the restored service without `admin_email` to invalidate all report tokens before re-enabling support. Keep writers and traffic fenced if current state cannot be established. A backend image rollback uses the existing authoritative store, never a backup.
