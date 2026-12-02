# Synchronization service container

Build and exercise the image from the repository root with a local Docker daemon and `curl`:

```sh
bash services/sync/docker-smoke.sh
```

The smoke test uses a disposable volume. It checks startup refusal on an uninitialized store, HTTP readiness after initialization, and startup with the same store in a replacement container.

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

`GET /healthz` checks liveness; `GET /readyz` checks readiness. Keep the volume when replacing or removing the container.
