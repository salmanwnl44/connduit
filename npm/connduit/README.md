# @connduit/connduit

npm launcher for the [Connduit](https://github.com/salmanwnl44/connduit) HTTP
reverse proxy.

Current release: [v0.1.0](https://github.com/salmanwnl44/connduit/releases/tag/v0.1.0).
Each release publishes this launcher, the platform packages below, the source
crate on [crates.io](https://crates.io/crates/connduit), and the prebuilt
archives with checksums and provenance.

```bash
npm install --global @connduit/connduit
connduit --version
connduit --config /etc/connduit/connduit.toml
```

## How it finds the binary

The launcher installs a small platform package alongside itself
(`@connduit/linux-x64-gnu`, `@connduit/linux-arm64-gnu`, or
`@connduit/darwin-arm64`) and spawns the binary from it with inherited stdio.

Set `CONNDUIT_BINARY` to run a local build instead:

```bash
CONNDUIT_BINARY=/usr/local/bin/connduit connduit --config ./connduit.toml
```

## Behaviour

- The child inherits stdin, stdout, and stderr.
- `SIGINT`, `SIGTERM`, and `SIGHUP` are forwarded to the child, so a container
  stop drains the gateway rather than killing the shim and orphaning it.
- The child's exit code becomes the launcher's exit code.
- The binary must report a version matching this package; a mismatch is refused
  rather than running a gateway the launcher does not understand.

## Supported platforms

| Platform | Package |
|---|---|
| Linux x64 (glibc) | `@connduit/linux-x64-gnu` |
| Linux ARM64 (glibc) | `@connduit/linux-arm64-gnu` |
| macOS ARM64 | `@connduit/darwin-arm64` |

Windows and macOS x64 are not v0.1.0 release targets. The launcher prints the
supported list and exits non-zero instead of guessing.

## Configuration

The launcher does not read configuration. `connduit --config <path>` behaves
exactly as the binary does; see the
[operations runbook](https://github.com/salmanwnl44/connduit/blob/main/docs/operations/RUNBOOK.md).
