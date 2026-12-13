# The master/child protocol

## Why there is no PHP-side library

RoadRunner and similar designs require the application to adopt a PHP runtime
package that speaks their protocol. phrust deliberately does not: **both ends of
this protocol are Rust.** The master encodes a frame, a forked child decodes it
and calls into the embedded interpreter directly.

That is what allows an unmodified application to run. Nothing in this document
is visible to PHP code.

## Framing

Before each request the child sends a one-byte version acknowledgement
(`3`). The master waits for this before sending work, so an expired request
in the listener backlog cannot run later. In worker mode the child only
acknowledges another request when PHP calls `phrust_handle_request()` again.
Each frame uses this layout and has a 34 MiB payload limit.


```
┌────────────────┬──────────────────────────────┐
│ 4-byte LE u32  │ postcard-encoded Frame       │
│ payload length │                              │
└────────────────┴──────────────────────────────┘
```

`postcard` was chosen over hand-rolled encoding because a hand-rolled binary
codec is exactly the kind of code that is easy to get subtly wrong and hard to
test. The codec is property-tested for round-trip equality in
`crates/phrust-proto/tests/roundtrip.rs`.

## The crate performs no IO

`phrust-proto` defines the wire constants, frame types and codecs. It never touches a socket.

This is deliberate. The child reads with blocking `std::io`, and the master reads
with async tokio. If the codec owned its IO, one of the two would have to adopt
the other's model. Keeping the crate IO-free lets each side use what suits it,
and makes the protocol exhaustively testable without a socket in sight.

## Frames

| Frame | Direction | Meaning |
|---|---|---|
| `Request(PhpRequest)` | master → child | Serve this request. |
| `ResponseHead { status, headers }` | child → master | Status line and headers. |
| `ResponseChunk(Vec<u8>)` | child → master | A piece of the buffered body, capped at 32 MiB in total. |
| `ResponseEnd { child_exiting }` | child → master | Response complete. |
| `Fatal(String)` | child → master | PHP bailed out; the child is about to exit. |

## Completion

The child batches the head, body and end frames in one write. The master
requires `ResponseEnd` and keeps at most one exchange in flight per socket.
After a complete response it returns the socket to the pool unless the
child set `child_exiting`. The zygote replaces children on exit.

The pool rotates idle sockets in arrival order. If a socket has closed or
the child has yet to acknowledge another request, the master discards that
socket and looks for another ready child. A queued request can use a
returned socket even while a replacement child is starting. Once the master
starts sending a request, it never retries it. A timeout, malformed frame
or missing final frame fails the exchange and discards the socket.
