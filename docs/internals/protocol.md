# The master/child protocol

## Why there is no PHP-side library

RoadRunner and similar designs require the application to adopt a PHP runtime
package that speaks their protocol. phrust deliberately does not: **both ends of
this protocol are Rust.** The master encodes a frame, a forked child decodes it
and calls into the embedded interpreter directly.

That is what allows an unmodified application to run. Nothing in this document
is visible to PHP code.

## Framing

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

`phrust-proto` exposes `encode`, `decode`, `payload_len` and `HEADER_LEN`, and
nothing else. It never touches a socket.

This is deliberate. The child reads with blocking `std::io`, and the master reads
with async tokio. If the codec owned its IO, one of the two would have to adopt
the other's model. Keeping the crate IO-free lets each side use what suits it,
and makes the protocol exhaustively testable without a socket in sight.

## Frames

| Frame | Direction | Meaning |
|---|---|---|
| `Request(PhpRequest)` | master → child | Serve this request. |
| `ResponseHead { status, headers }` | child → master | Status line and headers. |
| `ResponseChunk(Vec<u8>)` | child → master | A piece of the body. Repeatable, so responses can stream. |
| `ResponseEnd { child_exiting }` | child → master | Response complete. |
| `Fatal(String)` | child → master | PHP bailed out; the child is about to exit. |

## The `child_exiting` handshake

When a child reaches its `requests_per_child` limit, it must not simply
disappear — the master would see a truncated stream and could not distinguish
"orderly recycle" from "the interpreter crashed".

Instead the child sets `child_exiting: true` on its final `ResponseEnd`. The
master finishes serving that response normally and then knows not to reuse the
connection. The zygote's `wait()` loop forks a replacement.

This is the difference between a clean recycle and an incident, and it is one
boolean.

## Versioning

`protocol_version()` is a compile-time constant. The master and its children are
always the same binary, so a mismatch can only happen mid-upgrade; the constant
exists so that case becomes a clear error rather than a corrupted frame stream.
