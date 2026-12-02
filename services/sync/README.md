# Synchronization service container

Build and exercise the image from the repository root with a local Docker daemon and `curl`:

```sh
bash services/sync/docker-smoke.sh
```

The smoke test builds once, saves and reloads the image locally, and checks that its image ID is unchanged. With a disposable volume, it checks startup refusal on an uninitialized store, HTTP readiness after initialization, and startup with the same store in a replacement container. To test an existing local image without rebuilding, reloading, or removing it, pass its image ID with `--image sha256:<id>`.

To keep a local store beyond the smoke test, build the image and create a named volume:

```sh
docker build --tag situate-sync:local services/sync
docker volume create situate-sync-data
```

For a **new** store, start the container once with `--initialize`:

```sh
docker run --rm --read-only --cap-drop=ALL --security-opt no-new-privileges \
  --mount type=volume,source=situate-sync-data,target=/var/lib/situate-sync \
  --publish 127.0.0.1:8080:8080 situate-sync:local --initialize
```

Use the same volume and omit `--initialize` for all later starts. If startup refuses the store, check the volume name and mount before taking any recovery action. If an interrupted initialization left files but no database, preserve the volume for inspection. Use a new empty volume only after confirming that the old one contains no usable server data. The service runs as UID and GID `65532`; a bind-mounted directory must already be writable by that identity.

An incompatible store is not upgraded or replaced. Keep its volume and use a build that supports that schema to inspect it.

`GET /healthz` checks liveness; `GET /readyz` checks readiness. Keep the volume when replacing or removing the container.

## Publishing the image

**Publish sync image** publishes a `linux/amd64` image to `ghcr.io/getsituate/situate-sync`. It runs the sync service's Cargo checks and tests, then checks startup and store reuse with the image it will publish. It does not verify authenticated sync, deploy the image, or authorize a hosted pilot.

Before enabling publication in `getsituate/situate`:

- Keep `main` as the protected default branch. Require review of changes to the workflow and service, and disallow force pushes.
- Create the `sync-image-publication` environment. Under **Deployment branches and tags**, choose **Selected branches and tags** and add one branch rule for `main`, with no tag rules. Require at least one reviewer, enable **Prevent self-review**, and disallow administrator bypass. The workflow checks the environment and branch rules through GitHub's API before and after the build, and requires a recorded approval from someone other than the dispatcher. It does not use a configuration variable to enable publication.
- The workflow's `GITHUB_TOKEN` uses `actions: read` to inspect environment rules and approval history and `contents: read` to verify the source. Only the publisher gets `packages: write`. If the dedicated GHCR package already exists, grant this repository write access under **Manage Actions access**. Confirm the intended package visibility separately. No additional token, registry secret, or host credentials are needed.

Dispatch **Publish sync image** on `main` and review the source SHA and successful verification job before approving `sync-image-publication`. GitHub's **Re-run jobs** actions cannot publish; dispatch a fresh run if you need to try again. The tag `sha-<source-sha>-<run-id>-<attempt>` identifies the attempt. Use the immutable `ghcr.io/getsituate/situate-sync@sha256:…` reference from the successful run's summary. The `sync-image-provenance` artifact (named with the run ID and attempt) records the source SHA, target platform, tested image ID, registry digest, and checks. This is a workflow record, not a signed attestation.

If the push or subsequent verification fails, inspect the attempt tag printed in the job log and summary. Compare its registry digest with the Docker push receipt in the log, if one is available, before dispatching again. A tag alone does not establish that publication verification completed.
