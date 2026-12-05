# ADR-0014: `Content-Length` with `Transfer-Encoding` is resolved, not rejected

**Status:** accepted
**Date:** 2026-12-05
**Issue:** #200
**Amends:** `HTTP_CONTRACT.md` (request framing), `SECURITY.md` section 4.3

## Context

The v0.1.0 contract said a request carrying both `Content-Length` and
`Transfer-Encoding` is **rejected**. The handler had a check for it, and the
check could never fire: Hyper parses the head first, and when both headers are
present it

1. treats `Transfer-Encoding: chunked` as the framing,
2. removes `Content-Length` from the header map, in either header order, and
3. disables keep-alive, so the connection is closed after the response.

The handler therefore never sees both headers. Measured on 2026-12-05: both
orders were forwarded with `200`.

This is the behaviour RFC 9112 section 6.3 allows a server and requires of an
intermediary that forwards such a message: `Transfer-Encoding` overrides
`Content-Length`, the received `Content-Length` is removed before forwarding,
and the connection is closed after responding.

Rejecting instead would require seeing the raw request head. Hyper exposes no
hook for that, so the gateway would need its own head parser in front of
Hyper's, with its own notion of message boundaries on a keep-alive connection.
Two parsers disagreeing about a boundary is the defect class this rule exists
to prevent.

## Decision

The contract is amended to what is enforced and tested:

- a request with both headers is processed by `Transfer-Encoding` alone;
- the upstream never receives both headers: the outbound request is re-framed
  by the HTTP client and carries only `Transfer-Encoding: chunked`;
- the client connection is closed after the response, so no later request on
  that connection can be read at a disputed boundary;
- a `Transfer-Encoding` whose final coding is not `chunked` is rejected (`400`),
  as are `Content-Length` values that differ (`400`).

Repeated `Content-Length` headers with the **same** value are accepted as one,
as RFC 9110 section 8.6 permits.

The dead handler check is removed.

## Threat-model impact

Threat T1 (request smuggling through framing ambiguity) relies on two parties
framing one byte stream differently. Between the gateway and the upstream that
cannot happen: the gateway never forwards the inbound framing headers. Between
a proxy in front of the gateway and the gateway, the remaining exposure is a
front proxy that frames by `Content-Length` while the gateway frames by
`Transfer-Encoding`; closing the connection after the response bounds that to
the one message and discards any bytes after it.

## Consequences

- An operator who needs such requests refused outright must do it in the
  component in front of the gateway.
- The guarantee depends on the pinned HTTP library. `tests/framing_tests.rs`
  asserts all three properties in both header orders, so a library upgrade
  that changes any of them fails CI.

## Alternatives rejected

| Alternative | Why not |
|---|---|
| Keep the contract and the dead check | The contract states a behaviour the gateway does not have |
| Pre-parse the head in the I/O wrapper | A second parser with its own message boundaries |
| Fork or replace the HTTP library | Permanent maintenance for a case the library already handles as the RFC directs |
