# Configuration Contract — CONNDUIT v0.0.1

## 1. Format

TOML. The supported schema version is `1`.

Unknown fields must be rejected. A misspelled field must not be silently ignored.

## 2. Example

```toml
version = 1

[server]
address = "127.0.0.1:8080"

[[upstreams]]
id = "users"
url = "http://127.0.0.1:3001"

[[upstreams]]
id = "catalog"
url = "http://127.0.0.1:3002"

[[routes]]
id = "users-api"
path = "/api/users"
methods = ["GET", "POST"]
upstream = "users"

[[routes]]
id = "catalog-api"
path = "/api/catalog"
methods = ["GET"]
upstream = "catalog"
```

## 3. Field reference

### Root

| Field | Type | Required | Rule |
|---|---|---:|---|
| `version` | integer | yes | Must equal `1` |

### `[server]`

| Field | Type | Required | Rule |
|---|---|---:|---|
| `address` | string | yes | Valid `SocketAddr` |

The address is required. The example binds to `127.0.0.1:8080`; there is no implicit default.

### `[[upstreams]]`

| Field | Type | Required | Rule |
|---|---|---:|---|
| `id` | string | yes | Non-empty and unique |
| `url` | string | yes | Absolute origin-only `http://` URL |

An origin-only URL has a scheme and authority, with no path other than an optional `/`, no query, no fragment, and no user information. Examples:

- Valid: `http://127.0.0.1:3001`
- Valid: `http://users.internal:8080/`
- Invalid: `https://users.internal`
- Invalid: `http://user:pass@users.internal`
- Invalid: `http://users.internal/base`
- Invalid: `http://users.internal?mode=fast`

### `[[routes]]`

| Field | Type | Required | Rule |
|---|---|---:|---|
| `id` | string | yes | Non-empty and unique |
| `path` | string | yes | Absolute path beginning with `/` |
| `methods` | array of strings | yes | Non-empty valid HTTP method tokens |
| `upstream` | string | yes | References an existing upstream ID |

## 4. Validation rules

- Version must be supported.
- Listener address must parse as `SocketAddr`.
- At least one upstream and one route must exist.
- IDs must be non-empty and unique within their collection.
- Route paths must begin with `/`.
- Non-root route paths must not end with `/`.
- Route matching is case-sensitive and does not percent-decode request paths.
- Route paths must not contain a query or fragment.
- Route methods must be non-empty and valid.
- Duplicate route prefixes are rejected.
- Every route must reference an existing upstream.
- Upstream scheme must be `http`.
- Upstream must have a host.
- User information, non-root path, query, and fragment are rejected.
- Unknown fields are rejected.

## 5. Lifecycle

- Configuration is read once at startup.
- There is no hot reload.
- There is no environment-variable interpolation.
- The validated configuration is immutable for the process lifetime.
- Any parse or validation error prevents listener startup.

## 6. Diagnostics

Errors should identify the field or item, for example:

```text
configuration error: routes[1].upstream references unknown upstream "catalogue"
```

Do not return only `invalid config` when a precise explanation is available.
