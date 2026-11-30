# Spike S3: exact versus prefix route precedence

- **Issue:** #86 (M00-04)
- **Date:** 2026-12-01
- **Status:** Complete
- **Evidence:** [`tests/spike_s3_precedence.rs`](../../../tests/spike_s3_precedence.rs) — 3 passing tests, 10 table cases

## Question

v0.1.0 adds exact matching next to prefix matching. Which wins when both match
the same path, and can normalization happen exactly once?

## Method

The rule is modelled in the spike test — deliberately **not** in `src/`, because
M03-04 owns the implementation. A table of 10 cases pins the behaviour before any
production code exists.

## The rule

1. **Exact matches are considered first.** An exact match is by definition the
   most specific route for that path, so it always wins over a prefix.
2. **Otherwise the longest prefix wins**, as in v0.0.1.
3. **A trailing slash defeats exact matching** but does not affect prefix
   matching. `HTTP_CONTRACT.md` states both halves explicitly.
4. **A method denial is final for the selected route.** It is `405`, never a
   fall-through to a broader route.

## Evidence

| Path | Method | Result |
|---|---|---|
| `/api/users` | GET | `exact-users` (exact beats prefix of the same path) |
| `/api/users/7` | GET | `prefix-users` (exact does not match a child) |
| `/api/users/` | GET | `prefix-users` (**exact does not match the trailing slash**) |
| `/api/orders` | GET | `prefix-api` (longest prefix among prefixes) |
| `/health` | GET | `prefix-root` |
| `/api/users` | POST | `405` on `exact-users`, no fall-through |
| `/api/orders` | POST | `405` on `prefix-api` |
| `/api/users` | DELETE | `405` on `exact-users` |

## A wrong test, caught by the table

The first version of this spike asserted that `/api/users/` and `/api/users`
resolve identically. It failed — and it was wrong: the table already said exact
matching distinguishes the two forms, matching `HTTP_CONTRACT.md`. The test was
corrected to assert the contract instead of my assumption.

That is the value of writing the table before the code: the disagreement surfaced
now, not during M03-04.

## Consequences for implementation

- `routing` needs two lookups, not one: exact map hit first, then the sorted
  prefix scan that already exists.
- The prefix scan can reuse `matches_prefix` with one trailing slash stripped;
  exact comparison is plain equality.
- `RouteMatch` gains no new variant: precedence is resolved before the method
  decision, so `Matched` / `MethodNotAllowed` / `NotFound` still cover the space.
- Normalization runs once, before both lookups, and its output is what gets
  forwarded. S3 does not implement normalization; M03-03 does.

## Not answered here

- Whether exact routes should permit a trailing-slash alias. The contract says no.
- Interaction with `strip_prefix` on exact routes, which M03-05 owns.
