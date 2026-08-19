# phrust — design

**Status:** approved for v1 implementation
**Date:** 2026-08-19
**Author:** Jakub Winkler

## 1. Summary

phrust is a Rust HTTP/1 application server that embeds the PHP interpreter and
eliminates per-request application bootstrap. It is an alternative to FrankenPHP
built on a process model Go cannot use: a single-threaded **zygote** process boots
the PHP application exactly once, then `fork()`s children that inherit the warm
heap copy-on-write.

The long-term goal is to make Magento, Shopware, Sylius and WordPress behave as
long-running applications rather than scripts re-executed from zero on every
request.

## 2. Goals

- Delete the application bootstrap cost (100–300ms for Magento) from the request path.
- Run existing applications **unmodified** in the default configuration.
- Preserve php-fpm's isolation guarantees by default: no state may leak between requests.
- Survive interpreter crashes: one worker segfaulting must not affect any other request.
- Ship as a container image with a purpose-built PHP.

## 3. Non-goals for v1

- HTTP/2, HTTP/3, TLS termination (put a reverse proxy in front).
- Framework-specific adapters or a state-reset engine.
- Windows or macOS support (`fork()` semantics are Linux-first).
- Beating FrankenPHP on raw throughput. See §4.

## 4. Positioning — the honest version

The memory-management argument for Rust over Go is weaker than it appears.
A FrankenPHP process's RSS is dominated by PHP itself: per-interpreter arenas,
opcache shared memory, per-request `memory_limit`. Go's garbage collector touches
only the HTTP layer. Rewriting that layer in Rust does not move the large number,
and **PHP remains the bottleneck in every configuration**.

What Rust genuinely provides:

- No GC assist stealing CPU from request handling, which shows up in p99/p999.
- No cgo boundary. FrankenPHP must `runtime.LockOSThread()` for every
  PHP-executing goroutine because TSRM state is thread-local, surrendering Go's
  scheduler exactly where it would help. Rust's `extern "C"` is a direct call.
- A single-threaded process can safely `fork()`. This is the decisive one — see §6.

The defensible advantage of phrust is **application compatibility**, not
microseconds. A runtime that runs unmodified Magento with zero bootstrap cost is
worth more than one that is 8% faster on a synthetic benchmark.

## 5. Architecture

```
┌─ phrust master ──────────────────── tokio, multithreaded ─┐
│  HTTP/1 termination: keep-alive, timeouts, slowloris,     │
│  static files, request framing                            │
│  worker pool: idle queue, dispatch, health, respawn       │
└───────────────┬───────────────────────────────────────────┘
                │ unix socketpair per child (phrust-proto)
                │
┌─ zygote ──────┴────────────── single-threaded, NTS libphp ─┐
│  php_module_startup() once  →  application boot once       │
│  then: fork() on demand, nothing else, for its lifetime    │
└───────┬────────────────┬───────────────┬───────────────────┘
     fork()           fork()          fork()      ← copy-on-write
        │                │               │
   ┌────┴────┐      ┌────┴────┐     ┌────┴────┐
   │ child 1 │      │ child 2 │     │ child N │  blocking loop,
   │ warm PHP│      │ warm PHP│     │ warm PHP│  one request at a time
   └─────────┘      └─────────┘     └─────────┘
```

### 5.1 Master is async, children are strictly blocking

There is no tokio inside a child. PHP is synchronous, so a child is
`loop { read request; run PHP; write response }`. This removes the entire class
of async-meets-FFI defects and matches the model php-fpm and RoadRunner both
converged on independently.

### 5.2 Why the master terminates HTTP

If children `accept()` directly, a keep-alive connection idle for 60 seconds pins
an entire interpreter. With the master owning HTTP, a slow client cannot consume a
worker and slowloris defence is a Rust problem, not a PHP one.

**Cost, stated plainly:** one IPC hop per request that FrankenPHP does not pay,
since its threads share memory. Expect 20–40µs over a unix socket against a warm
Magento request of 15–30ms — roughly 0.1–0.2%. Crash isolation is judged worth it.

### 5.3 Concurrency

Concurrency equals child count. One child serves one request at a time, exactly
like a static php-fpm pool.

## 6. Execution mechanism

### 6.1 One knob, not two modes

"fork per request" and "fork once, serve many" differ only in how many requests a
child serves before exiting. This is configuration, not architecture:

| `requests_per_child` | Behaviour |
|---|---|
| `1` (default) | Every request starts from the pristine post-boot heap. Zero leakage. Unmodified apps work. |
| `500` | Bounded leakage: warm speed, with leaks structurally unable to outlive 500 requests. |
| `0` | Never recycle. Maximum speed. Requires application state discipline. |

The child's loop is `for _ in 0..limit { serve() }` then `_exit()`. There is one
code path, not two.

### 6.2 Pre-forked ready pool

Forking on request arrival would put 1–3ms on the critical path. Instead the
zygote maintains `ready_pool` children already forked and idle. A request is
handed to a ready child immediately; the zygote forks a replacement afterwards,
off the hot path. Fork cost becomes background CPU rather than latency.

### 6.3 Huge pages

`fork()` cost is dominated by page-table copying — one entry per 4KB page. If fork
proves expensive, `madvise(MADV_HUGEPAGE)` on the zygote heap reduces entry count
by up to 512×. This is a lever to pull if measurements demand it, not a redesign.

### 6.4 The A0 → A1 ladder

The warm-heap mechanism carries the project's principal technical risk, so it is
built in two rungs.

**A0 — compile warm (low risk, ships first)**

```
zygote: php_module_startup() + opcache.preload
child:  full php_request_startup() → index.php → php_request_shutdown()
```

Saves compilation cost. Works with 100% of applications, unmodified. Does **not**
save bootstrap cost. Its purpose is to prove the SAPI implementation is correct
before attempting anything clever.

**A1 — bootstrap warm (the actual product)**

```
zygote: php_module_startup()
        php_request_startup()
        execute boot script  →  DI container, config, autoloader all live
        (request context deliberately never shut down)
child:  fork into the warm heap
        re-point SG(request_info) at the real request
        re-populate superglobals
        execute the entry script
        php_request_shutdown() on exit
```

The uncertain step is re-populating superglobals inside an already-started request
context — re-running `php_hash_environment()` against freshly written
`SG(request_info)`. This must be verified against php-src before anything is built
on top of it, and it is therefore the first implementation task.

### 6.5 File descriptor hygiene

Children inherit the zygote's open descriptors. If the boot script opens a MySQL
or Redis connection, every child shares that socket and they corrupt each other's
protocol streams.

Rule: **the boot script must not open network connections.** Enforcement in v1 is
a documented constraint plus a diagnostic — the zygote snapshots `/proc/self/fd`
before and after boot and refuses to start, with a clear message naming the
offending descriptor, if a socket appears. Automatic reconnection hooks are
deferred beyond v1.

## 7. FFI and SAPI layer

### 7.1 Custom SAPI

phrust registers its own `sapi_module_struct` named `phrust`. `php_embed` is
unsuitable: it writes to stdout and owns module startup.

Implemented callbacks: `startup`, `ub_write`, `flush`, `send_headers`,
`header_handler`, `read_post`, `read_cookies`, `register_server_variables`,
`log_message`, `sapi_error`.

### 7.2 Bindings

`phrust-sys` generates bindings with `bindgen` over the include directory reported
by `php-config --include-dir`, plus a small C shim compiled by the `cc` crate for
the macros bindgen cannot express (`SG()`, `PG()`, zval manipulation).
`ext-php-rs` is prior art worth reading for zval helpers, but it targets extension
authoring rather than SAPI embedding and is not a dependency in v1.

### 7.3 The unsafe boundary

`unsafe` is permitted only in `phrust-sys`, `phrust-php` and `phrust-zygote`.
Every other crate carries `#![forbid(unsafe_code)]`. This is enforced by the
compiler, not by review convention.

## 8. Wire protocol (`phrust-proto`)

Both ends are Rust, so the protocol is internal and requires no PHP-side library —
this preserves the "unmodified application" property.

Length-prefixed binary frames over a `SOCK_SEQPACKET` unix socketpair:

- `Request { method, uri, query, headers, body }`
- `ResponseHead { status, headers }`
- `ResponseChunk { bytes }` (streaming, so `ub_write` need not buffer whole responses)
- `ResponseEnd { }`
- `Fatal { message }` — child reporting a PHP fatal before exiting

## 9. Configuration

```toml
[server]
listen        = "0.0.0.0:8080"
document_root = "/app/pub"

[php]
ini         = "/etc/php/php.ini"
entry       = "index.php"
boot_script = "/app/phrust-boot.php"   # optional; enables A1

[pool]
children           = 16   # max concurrent requests; one child serves one request
ready_pool         = 4    # additional pre-forked idle children absorbing arrival bursts
requests_per_child = 1    # 1 = perfect isolation, 0 = never recycle
```

`children` bounds concurrency. `ready_pool` is an additional reserve of already-forked
idle children, so a burst does not wait on `fork()`. Total live children is therefore
at most `children + ready_pool`.

## 10. Failure model

| Failure | Handling |
|---|---|
| Child segfaults mid-request | Master returns 502 for that request only, marks the child dead, zygote forks a replacement. No other connection is affected. |
| Child exceeds memory limit | Same path as segfault; RSS ceiling enforced with `setrlimit` in the child. |
| PHP fatal error | Child sends `Fatal`, master returns 500, child exits and is replaced. |
| Zygote dies | Master restarts it and re-forks the pool. Requests in flight fail; new requests queue briefly. |
| Boot script fails | Server refuses to start with the PHP error on stderr. Never serves traffic from a half-booted zygote. |

## 11. Repository layout

```
phrust-sys      bindgen + C shim over php-config headers    [unsafe]
phrust-php      safe wrappers: interpreter + SAPI lifecycle [unsafe, audited]
phrust-zygote   boot, fork, ready pool                      [unsafe: fork/_exit]
phrust-proto    master↔child wire protocol                  [forbid(unsafe)]
phrust-master   tokio HTTP/1, pool supervision              [forbid(unsafe)]
phrust          binary, config, CLI
xtask           dev tasks: bench, docker, differential tests
docker/         PHP build (NTS + --enable-embed), app test beds
docs/           user and developer documentation
```

## 12. Documentation strategy

Documentation is written inside each implementation step, never retrofitted.
A step is complete when the code runs, is tested, **and** is documented.

- Every crate carries `#![warn(missing_docs)]`; public items are documented at
  the point they are added.
- `docs/` holds user-facing pages: installation, configuration reference,
  execution modes, tuning, troubleshooting.
- `docs/internals/` holds the SAPI lifecycle, the fork model, and the protocol.
- `docs/benchmarks.md` holds committed measurements, regenerated by `cargo xtask bench`.
- `CHANGELOG.md` is updated per step.

## 13. Test strategy

**Differential testing against php-fpm.** "Is our SAPI correct?" is otherwise
unanswerable. The same fixture is served through php-fpm and through phrust, and
`$_SERVER`, `$_GET`, `$_POST`, `$_FILES`, `$_COOKIE`, response headers and status
codes are diffed. php-fpm is a mechanical correctness oracle.

Layers:

1. **Unit** — per crate, standard `cargo test`.
2. **Property** — `proptest` round-trips on `phrust-proto` framing.
3. **Integration** — docker-compose harness with a real PHP build and fixture apps.
4. **Differential** — as above, against php-fpm.
5. **Resilience** — `SIGSEGV` injected into a child mid-request; asserts zero
   dropped connections and correct respawn.
6. **Memory** — RSS accounting across N children; **fails the build** if
   copy-on-write sharing regresses below threshold.
7. **Benchmark** — `wrk`/`oha` against phrust, php-fpm and FrankenPHP; results committed.

CI runs layers 1–6 on every commit; layer 7 on demand.

## 14. v1 scope

In scope: HTTP/1 server, static file serving, custom SAPI, zygote, fork pool,
ready pool, `requests_per_child`, A0 and A1, supervision and respawn, config file,
docker image, the full test strategy above.

Out of scope: framework adapters, state-reset engine, TLS, HTTP/2, FastCGI
compatibility, multi-application hosting.

### 14.1 Acceptance criteria

The fixture application performs an artificially expensive bootstrap and exposes
a boot identifier plus a per-child request counter:

```php
// boot: $boot_id = bin2hex(random_bytes(8)); $n = 0;
// request: echo "$boot_id $n"; $n++;
```

1. `boot_id` is **constant** across 10,000 requests → bootstrap ran once. This is
   the entire thesis.
2. With `requests_per_child = 1`, `n` is **always 0** → isolation holds.
3. With `requests_per_child = 0`, `n` **increments** → warm state works.
4. `SIGSEGV` delivered to a child during a request → replacement forked, no
   connection dropped, no other request affected.
5. Copy-on-write sharing measured as `1 - (sum of children's PSS / sum of children's RSS)`,
   read from `/proc/<pid>/smaps_rollup`, is **at least 40%** with 16 children after
   1,000 requests each. PSS is used because it is the only metric that attributes
   shared pages correctly.
6. Differential tests green against php-fpm for the fixture.
7. Benchmarks vs php-fpm and FrankenPHP published in `docs/benchmarks.md`.

### 14.2 Kill criteria

Stated in advance so they cannot be rationalised away later:

- **Copy-on-write sharing below 40%**, measured as defined in acceptance criterion 5
  → the memory argument is false; stop and rethink.
- **Ready pool fails to hide fork cost** (p99 penalty above 5ms at
  `requests_per_child = 1`) → the default cannot be perfect isolation; reconsider.
- **A1 superglobal repopulation proves unreliable** → ship A0 plus worker mode
  only, and say so publicly rather than shipping something subtly wrong.

## 15. Principal risks

| Risk | Severity | Mitigation |
|---|---|---|
| A1 superglobal repopulation is not viable | Highest | Verified against php-src as implementation task #1, before anything depends on it. A0 is the fallback rung. |
| `fork()` cost scales worse than expected with Magento's RSS | High | Ready pool removes it from latency; huge pages reduce it. Measured in v1. |
| Boot-time descriptors shared across children | High | Boot script constraint plus `/proc/self/fd` diagnostic that refuses to start. |
| Copy-on-write sharing eroded by PHP writing to shared pages (refcounts) | Medium | Measured directly in acceptance criterion 5. PHP's immutable/interned strings help; opcache SHM is genuinely shared. |
| Extension incompatibility | Low | NTS is the best-tested PHP build; every PECL extension supports it. |

## 16. Beyond v1

Framework adapters (Magento first), a state-reset layer for `requests_per_child = 0`,
static file performance work, TLS, HTTP/2, metrics endpoint, multi-application hosting.
