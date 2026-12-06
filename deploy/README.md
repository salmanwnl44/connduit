# Container image

**No image is published.** The repository ships a `Dockerfile`; build the image
yourself. Publishing a versioned image is not part of the release workflow yet.

The image is a multi-stage build: `rust:1-slim-bookworm` (the stable toolchain,
the same channel the release archives are built with, on the runtime image's
Debian release) compiles the binary, and
`gcr.io/distroless/cc-debian12:nonroot` runs it. Both base images are pinned by
digest.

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
  --network host \
  --volume "$PWD/deploy/container-smoke.toml:/etc/connduit.toml:ro" \
  connduit:dev --config /etc/connduit.toml
```

The configuration is not baked into the image: it is mounted, validated at
startup, and never read from a default path.

## Listener addresses inside a container

`127.0.0.1` inside a container is the container's own loopback, not the host's.
To publish a listener, bind `0.0.0.0` **inside** the container.

The admin listener defaults to loopback. In a container that means it is
reachable only from inside the container. To expose it deliberately, bind
`0.0.0.0` and set `admin.allow_remote = true`; see
`docs/security/ADMIN_EXPOSURE.md`.

The smoke configuration keeps the admin listener on `127.0.0.1` and the CI job
runs the container with `--network host`, so the runner can reach it without
opening the port.

## Health and drain

```bash
curl -fsS http://127.0.0.1:9901/livez
curl -fsS http://127.0.0.1:9901/readyz
```

`docker stop` sends `SIGTERM`; the process stops accepting, drains within the
10-second bound, and exits 0. A non-zero exit means the drain bound expired.

## What the CI job proves

`.github/workflows/ci.yml` (job `Container`) builds the image and checks:

1. the configured user is not root;
2. the binary runs (`--version`) in the distroless image;
3. the container starts with a mounted configuration;
4. `/livez` and `/readyz` answer on the loopback admin port through host
   networking;
5. an unmatched path returns `404` on the public port;
6. a request to `/api/users` is forwarded to an upstream on the runner and its
   body comes back unchanged;
7. `SIGTERM` drains and the container exits 0.

The smoke test uses `deploy/container-smoke.toml` and `--network host`, so the
loopback admin port is reachable from the runner without being published.
