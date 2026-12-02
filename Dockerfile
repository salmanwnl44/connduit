# syntax=docker/dockerfile:1.7

# Build with the pinned toolchain, then ship only the binary.
FROM rust:1.85-slim AS builder
WORKDIR /build

# Copy the manifests first so a source-only change reuses the dependency layer.
COPY Cargo.toml Cargo.lock ./
COPY src ./src

RUN cargo build --release --locked

# Distroless: no shell, no package manager, runs as the nonroot user (65532).
FROM gcr.io/distroless/cc-debian12:nonroot

COPY --from=builder /build/target/release/connduit /usr/local/bin/connduit

# Public and admin listeners. The admin port is loopback by default; a
# container that needs it exposed must set admin.allow_remote explicitly.
EXPOSE 8080 9901

ENTRYPOINT ["/usr/local/bin/connduit"]
