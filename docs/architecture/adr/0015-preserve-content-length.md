# ADR-0015: Forward a declared `Content-Length` when the body is relayed unchanged

**Status:** accepted
**Date:** 2026-12-05
**Issue:** #203

## Context

The header filters treated `Content-Length` as hop-by-hop in both directions.
Every proxied request and response was therefore chunked, whatever the peer
sent. The stated reason was that "a copied length would describe the wrong
bytes".

That reason does not hold: the gateway relays bodies byte for byte. It does not
compress, decompress, or transform them, and the request-body cap either
refuses a declared length outright (`413`) or never triggers.

The costs were real:

- a `HEAD` response carried no `Content-Length`, which is the main thing `HEAD`
  reports;
- clients could not show progress or pre-allocate for a download;
- origin servers that do not accept chunked request bodies could not be
  proxied for uploads;
- a `GET` or `HEAD` request with a body lost it, because the HTTP client does
  not send a chunked body for those methods;
- with chunked framing a body that ends early is indistinguishable from a
  complete one unless the terminating chunk is withheld, whereas a declared
  length is checked by the receiver.

The design's rule is that "the HTTP library owns outbound framing" and the
gateway "must not blindly forward inbound framing headers after changing the
message". The message is not changed.

## Decision

Both filters forward `Content-Length` when it is unambiguous:

- exactly one value, made only of decimal digits, that fits in a `u64`;
- no `Transfer-Encoding` on the same message;
- not nominated by `Connection`.

Otherwise it is dropped and the body is chunked, as before. `Transfer-Encoding`
is still never forwarded.

The HTTP library still owns the framing: given a body of unknown size and a
`Content-Length` header, it writes exactly that many bytes and fails the
exchange if the body ends early or runs long.

## Consequences

- A fixed-length upload reaches the upstream with its length; a chunked upload
  stays chunked.
- A fixed-length response reaches the client with its length, including for
  `HEAD`.
- A body that ends before its declared length aborts the exchange on the
  receiving side instead of completing.
- If the gateway ever transforms bodies, this rule must be revisited for the
  transformed direction.

## Alternatives rejected

| Alternative | Why not |
|---|---|
| Keep re-framing everything as chunked | Loses `HEAD` lengths, breaks origins without chunked support, hides truncation |
| Preserve only for `HEAD` | Leaves the upload and download cases, with a method-specific special case |
| Buffer bodies to compute a length | Contradicts the streaming contract |
