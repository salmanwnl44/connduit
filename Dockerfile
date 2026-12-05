# syntax=docker/dockerfile:1.7

# Build with the stable toolchain, the same channel the release archives use,
# then ship only the binary. The builder is the same Debian release as the
# runtime image (bookworm, Debian 12): a binary built against a newer glibc
# than the one it runs on does not start. Both base images are pinned by
# digest; dependabot proposes the updates.
FROM rust:1-slim-bookworm@sha256:e7e97f5b70b6b2ddad4aa07a235d2cf56863618ea254483aebf9e93fbac6f3bc AS builder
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
