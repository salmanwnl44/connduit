# syntax=docker/dockerfile:1.7

# Build with the pinned toolchain, then ship only the binary. Both base images
# are pinned by digest; dependabot proposes the updates.
FROM rust:1.85-slim@sha256:9f841bbe9e7d8e37ceb96ed907265a3a0df7f44e3737d0b100e7907a679acb36 AS builder
WORKDIR /build

# Copy the manifests first so a source-only change reuses the dependency layer.
COPY Cargo.toml Cargo.lock ./
COPY src ./src

RUN cargo build --release --locked

# Distroless: no shell, no package manager, runs as the nonroot user (65532).
FROM gcr.io/distroless/cc-debian12:nonroot@sha256:9dac0a79194e45a7da0158a9c6da57b217585af0786db3845d1f0ec1a0dd182f

COPY --from=builder /build/target/release/connduit /usr/local/bin/connduit

# Public and admin listeners. The admin port is loopback by default; a
# container that needs it exposed must set admin.allow_remote explicitly.
EXPOSE 8080 9901

ENTRYPOINT ["/usr/local/bin/connduit"]
