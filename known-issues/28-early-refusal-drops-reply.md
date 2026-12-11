# 28 — A request refused before its body is read can lose its reply, and its connection

Status: fixed in this change. The server code involved is unchanged from the stock v4.2.9 release (upstream
`4b8fa30e`); measured on two builds of this fork, of 29 November and 8 December 2026, with the same results.

## What goes wrong

The server refuses some requests before it reads their body: the admin-auth layer refuses a missing or untrusted
admin token, and the data-token extractor refuses a missing or invalid data token, both before the handler's body
extractor runs. The refusal itself is right (HTTP 401). What follows is not:

1. The connection is closed after the 401 is written, because the body was never read. The 401 carries no
   `Connection: close`, so a client that keeps connections open puts it back in its pool, and its next request on
   it fails with no reply ("header parser received no bytes" in Java's `HttpClient`).
2. Most clients write the request head and the body separately. When the body arrives after the server has
   refused the request and closed, the server's system answers it with a TCP reset. On Linux a reset discards any
   reply the client has received but not yet read, so the client sees a dropped connection instead of the 401.
   The client cannot tell a refused write from one whose outcome is unknown.

Both are intermittent: they depend on whether the body arrives before the refusal is written. In an application
test suite that sends about a dozen deliberately refused requests to one server on a Linux CI runner, one reply
was lost in three of four runs; the suite never failed on macOS, where a reset leaves a received reply readable.

## Measured scope

`early_refusal_probe.py` posts a ledger creation with an invalid admin token, 200 times per case, on macOS
(recorded outputs beside it, identical in shape for both builds):

| Case | Result |
|---|---|
| A. Small body, head then body | 200 of 200 replies are 401 (macOS keeps them readable) |
| A. 200 KB body, head then body | 200 replies are 401; 7 and 29 body writes reset by the server |
| B. Reuse after the refusal, head then body | 100 of 100 connections closed: the second request fails to send |
| C. Reuse after the refusal, one write (control) | 100 of 100 connections stay open: the second request gets its 401 |

The control shows the cause: when the whole request has arrived before the refusal, the connection survives.

## Cause in the source

`fluree-db-server/src/routes/admin_auth.rs`, `require_admin_token`, returns its 401 response without reading
`request`'s body. `fluree-db-server/src/extract/data_bearer.rs`, `MaybeDataBearer`, is a `FromRequestParts`
extractor; its rejection is returned before the route's body extractor runs. The server is `axum::serve` over
hyper 1, which closes an HTTP/1.1 connection whose request body the service did not read, rather than reading
and discarding it; nothing adds `Connection: close` to the response first, and the close is immediate.

## Standards and Fluree's docs

RFC 9112 §9.6 defines the `close` connection option as the sender's signal that it will close the connection
after the response, and warns that a server which closes immediately risks the client never reading the last
response, because the client's further data draws a reset that can erase it; it advises closing in stages (stop
writing, keep reading until the client finishes or a timeout passes).

## Fix

`fluree-db-server/src/unread_body.rs`, applied by `routes::build_router` as the outermost layer of the public
router, wraps every HTTP/1 request body. When the service has produced its response and dropped a body it had not
read to its end, the rest is read and discarded before the response is returned, so the reply reaches the client
and the connection stays usable. This covers the two refusals above and every other response produced before the
body is read (parts-extractor rejections, early `400`s); a body the service reads, or still holds while its
response streams, is not touched.

The drain is bounded by the configured body limit and five seconds. Past either, and for an
`Expect: 100-continue` request whose body was never asked for, the response says `Connection: close` instead, so
a client never reuses a connection the server is about to close. A client that keeps sending a body larger than
the limit after the refusal can still meet a reset; that case is unchanged.

Regression tests in `fluree-db-server/tests/early_refusal_reply.rs` (group `grp_http`) run the router on a real
TCP listener: a refused request whose body arrives after its head leaves the connection usable for the next
request (it failed before the fix), an `Expect: 100-continue` refusal says it closes without asking for the body,
and a refused body over the limit says it closes.

## Workaround (before the fix)

A client can send `Expect: 100-continue`, so the body is not sent until the server asks for it, and treat a
connection that served a `4xx` as unusable. Neither makes a lost reply distinguishable from a lost write.

## History

Found on 9 December 2026 while tracing an intermittent "no reply" from an integration suite on Linux CI: the
server's log showed it had refused the request ("Admin token verification failed") at the moment the client
reported no reply.

## Reproduce

```sh
python3 -I known-issues/28-early-refusal-drops-reply/early_refusal_probe.py <fluree-binary>
```

It starts and removes its own in-memory server. On Linux, case A can also show lost replies. With the fix, case B
matches the control C: every connection stays open.
