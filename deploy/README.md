# Container image

The image is a multi-stage build: `rust:1.85-slim` compiles the binary, and
`gcr.io/distroless/cc-debian12:nonroot` runs it.

- **No shell, no package manager.** Distroless gives an operator nothing to
  exec into, which is deliberate.
- **Non-root.** The image's configured user is `nonroot` (UID 65532).
- **One binary.** Nothing else is copied into the runtime stage.

## Build

```bash
docker build --tag connduit:dev .
```

## Run

```bash
docker run --rm \
  --publish 8080:8080 \
  --publish 9901:9901 \
  --volume "$PWD/deploy/container-smoke.toml:/etc/connduit.toml:ro" \
  connduit:dev --config /etc/connduit.toml
```

The configuration is not baked into the image: it is mounted, validated at
startup, and never read from a default path.

## Listener addresses inside a container

`127.0.0.1` inside a container is the container's own loopback, not the host's.
To publish a listener, bind `0.0.0.0` **inside** the container.

The admin listener defaults to loopback. Binding it to `0.0.0.0` requires
`admin.allow_remote = true`; see
`docs/security/ADMIN_EXPOSURE.md`.
`deploy/container-smoke.toml` does exactly that, for the CI smoke test only.

## Health and drain

```bash
curl -fsS http://127.0.0.1:19901/livez
curl -fsS http://127.0.0.1:19901/readyz
```

`docker stop` sends `SIGTERM`; the process stops accepting, drains within the
10-second bound, and exits 0. A non-zero exit means the drain bound expired.

## What the CI job proves

`.github/workflows/ci.yml` (job `Container`) builds the image and checks:

1. the configured user is `nonroot`;
2. the binary runs (`--version`) in the distroless image;
3. the container starts with a mounted configuration;
4. `/livez` and `/readyz` answer on the published admin port;
5. an unmatched path returns `404` on the published public port;
6. `SIGTERM` drains and the container exits 0.

The smoke test uses `deploy/container-smoke.toml` and a published port, so the
loopback-default admin listener is opened deliberately with `allow_remote`.
