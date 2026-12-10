# ADR-0020: Every request-framing refusal answers `400`, not `501`

**Status:** accepted
**Date:** 2026-12-10
**Issue:** #359, raised while fixing #328 in #334
**Amends:** `HTTP_CONTRACT.md` (request framing), which says to reject unsupported transfer codings without naming a status

## Context

#334 closed #328 by refusing any `Transfer-Encoding` other than exactly
`chunked`, with `400 Bad Request` and the existing `bad_request` outcome. The
defect it closed was real: `gzip, chunked` was accepted, Hyper removed the
chunking, and the still-gzipped content reached the upstream while the headers
said the body had been de-chunked.

RFC 9112 does not give one answer for the three inputs that refusal covers.
Read directly from
[rfc-editor.org/rfc/rfc9112.html](https://www.rfc-editor.org/rfc/rfc9112.html):

- Section 6.1: "A server that receives a request message with a transfer coding
  it does not understand SHOULD respond with 501 (Not Implemented)." A
  **SHOULD**.
- Section 6.1 also: "A sender MUST NOT apply the chunked transfer coding more
  than once to a message body". So `chunked, chunked` is a sender violation,
  and no status is prescribed for the recipient.
- Section 6.3, item 4: "If a Transfer-Encoding header field is present in a
  request and the chunked transfer coding is not the final encoding, the
  message body length cannot be determined reliably; the server MUST respond
  with the 400 (Bad Request) status code and then close the connection." A
  **MUST**, and `400`.

Section 7, which defines the transfer codings themselves, says nothing about
`501`.

So the specification already requires `400` for the neighbouring framing
failure, and prefers `501` for one sub-case of what the gateway refuses:

| input | ends in `chunked`? | specification |
|---|---|---|
| `chunked, gzip` | no | **MUST** `400` and close (section 6.3) |
| `gzip, chunked` | yes, coding unsupported | **SHOULD** `501` (section 6.1) |
| `identity, chunked` | yes, coding unsupported | **SHOULD** `501` (section 6.1) |
| `chunked, chunked` | yes, sender violated a MUST NOT | no status prescribed |
| `chunked` twice over two header lines | one list (RFC 9110 section 5.3) | as `chunked, chunked` |

The first row is enforced by Hyper before the gateway's handler sees the
request. The rest reach the check added in #334.

Answering `501` for the two middle rows is not a one-line change.
`GatewayError::NotImplemented` already maps to `501`, but its message is
"protocol upgrades are not implemented" and its only use is the upgrade
refusal at `src/lib.rs:838`. Returning it here would answer an operator with a
`501` whose body names the wrong cause. A correct `501` needs either a new
`GatewayError` variant, which adds an `outcome` to the error contract and a
counter label, or a reworded `NotImplemented` message, which changes an
existing operator-visible string.

## Decision

Every request-framing refusal answers **`400 Bad Request`** with the
`bad_request` outcome. This includes a `Transfer-Encoding` list that names any
coding other than `chunked`, which the specification would prefer to see
answered `501`.

The divergence is deliberate and is recorded here so it is a choice rather
than an oversight.

Reasons, in the order they carried weight:

1. `400` is what the specification **requires** for the adjacent case, a list
   not ending in `chunked` (section 6.3). Using it for every framing refusal
   gives one status and one outcome for "the framing of your request is not
   acceptable", instead of a status that changes with which part of the list
   is wrong.
2. No client can act differently on the distinction. "This coding is
   unsupported" and "this message is malformed" both mean: do not send this
   request again in this shape. Neither is retryable, and neither is
   negotiable — the gateway advertises no coding preferences for a client to
   fall back to.
3. The alternative costs operator-visible contract surface — a new `outcome`
   and counter label, or a changed message — to express a distinction nothing
   consumes.
4. It is a SHOULD, and RFC 9110 section 3 permits disregarding a SHOULD when
   the full implications are understood and weighed. They are, and they are
   written down here.

## Consequences

- One alert and one counter label cover every framing refusal. An operator
  looking for "requests this gateway would not frame" reads `bad_request`.
- An operator who expects `501` to distinguish an unsupported coding does not
  get it. The access log names the route and the outcome, but not which coding
  was unacceptable; a client debugging a rejected `Transfer-Encoding` has only
  its own request to inspect.
- If that distinction is ever needed, it requires a new `outcome` in the error
  contract, which is a contract change and needs its own ADR. This decision
  does not foreclose it; it declines to pay for it now.
- The MUST in section 6.3 — `400` and then close the connection — applies only
  to a list not ending in `chunked`, which Hyper rejects before the handler.
  The refusals added in #334 all end in `chunked`, so Hyper has already parsed
  the message framing and knows where the message ends; there is no ambiguity
  about where a following request would start, and no close is required for
  them.
- `chunked` alone remains accepted in any case and with surrounding
  whitespace, which `tests/framing_tests.rs` pins.

## Alternatives rejected

| Alternative | Why not |
|---|---|
| A new `GatewayError` variant mapping to `501` | Adds an `outcome` and a counter label to express a distinction no client can act on |
| Reword `NotImplemented` to cover upgrades and codings | Changes an operator-visible message, and makes one outcome mean two unrelated refusals |
| `501` for an unsupported coding, `400` for `chunked, chunked` | The status would depend on which part of the list is wrong, which is the least predictable option for an operator and the hardest to alert on |
| Keep accepting the list and strip what is understood | The #328 defect: the upstream receives content carrying a coding the headers no longer declare |
