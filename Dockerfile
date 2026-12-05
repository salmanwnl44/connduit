# syntax=docker/dockerfile:1.7

# Build with the stable toolchain, the same channel the release archives use,
# then ship only the binary. Both base images
# are pinned by digest; dependabot proposes the updates.
FROM rust:1-slim@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578 AS builder
WORKDIR /build

# Copy the manifests first so a source-only change reuses the dependency layer.
COPY Cargo.toml Cargo.lock ./
COPY src ./src

RUN cargo build --release --locked

# Distroless: no shell, no package manager, runs as the nonroot user (65532).
FROM gcr.io/distroless/cc-debian12:nonroot@sha256:9dac0a79194e45a7da0158a9c6da57b217585af0786db3845d1f0ec1a0dd182f

COPY --from=builder /build/target/release/connduit /usr/local/bin/connduit

# The public listener. The admin listener is loopback by default, so its port is
# not advertised; exposing it takes a deliberate admin.allow_remote = true.
EXPOSE 8080

ENTRYPOINT ["/usr/local/bin/connduit"]
