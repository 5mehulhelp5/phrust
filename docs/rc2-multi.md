# Running multiple AMPHP workers

**Four PHP workers with five slots each** are a useful starting point for
this experiment. They kept the same limit of 20 active requests as one
20-slot worker. With four CPUs available to the server, JSON throughput
rose **3.29× on Symfony** and **3.58× on Laravel**. Four regular workers
were already close on JSON. The benefit there comes from running PHP on
more threads.

For the route with a 20 ms HTTP wait, 20 total slots delivered similar
throughput across worker counts. **Four workers with 20 slots each** raised
that limit to 80 and reached **3,602 lookups/s on Symfony** and
**3,577 on Laravel**. The HTTP fixture recorded 80 simultaneous calls in
all six runs at that setting. Check the capacity of your upstream services
before increasing the limit.

## Requests per second

Medians of three runs with 96 HTTP/1.1 connections. Each AMPHP row gives
the worker count multiplied by the number of slots per worker.

| Pool | Active request limit | Symfony JSON | Laravel JSON | Symfony lookup | Laravel lookup |
|---|---:|---:|---:|---:|---:|
| 4 regular workers | 4 | 40,151 | 27,864 | 182 | 181 |
| AMPHP 1 × 20 | 20 | 12,542 | 8,019 | 887 | 860 |
| AMPHP 2 × 10 | 20 | 24,433 | 15,688 | 885 | 886 |
| AMPHP 4 × 5 | 20 | 41,257 | 28,705 | 866 | 858 |
| AMPHP 4 × 20 | 80 | 41,776 | 28,565 | 3,602 | 3,577 |

The JSON route dispatches directly to a controller. The lookup route
first makes a loopback HTTP request with a deliberate 20 ms delay, verifies
the result and reads one row by primary key from MariaDB. The SQL has no
added delay. The timed client repeats one key in a 256-row table. There is
no response cache.

The worker completes both asynchronous operations **before entering the
framework kernel**. Each thread boots a small stateless Symfony FrameworkBundle
7.4.16 or Laravel Foundation 13.26.1 application once and dispatches one
controller at a time. The regular workers use the same PHP code and clients
with one active request each. These numbers cannot predict how much faster
a controller using blocking PDO or HTTP calls would run.

## Lookup latency and server cost

| Pool | Symfony p95 | Laravel p95 | Symfony CPU µs/req | Laravel CPU µs/req | Symfony PSS | Laravel PSS |
|---|---:|---:|---:|---:|---:|---:|
| 4 regular workers | 528.2 ms | 531.2 ms | 950 | 1,075 | 62.1 MiB | 68.1 MiB |
| AMPHP 1 × 20 | 111.1 ms | 114.4 ms | 575 | 655 | 55.1 MiB | 54.6 MiB |
| AMPHP 2 × 10 | 111.9 ms | 112.3 ms | 590 | 680 | 58.3 MiB | 59.1 MiB |
| AMPHP 4 × 5 | 115.9 ms | 117.6 ms | 630 | 715 | 63.8 MiB | 68.7 MiB |
| AMPHP 4 × 20 | 31.9 ms | 31.7 ms | 596 | 679 | 70.3 MiB | 73.5 MiB |

With the total limit fixed at 20, one worker used the least memory on
lookups. Increasing the limit from 20 to 80 on four workers reduced p95
latency to about 32 ms because fewer requests had to queue.

## Configuration

Use the [RC2 build and AMPHP worker example](configuration.md#amphp-and-amphp_concurrency-rc2-experiment).
Replace its pool section with the following.

```toml
[pool]
mode = "worker"
in_process = true
request_format = "native"
children = 4
amphp = true
amphp_concurrency = 5
```

Set `amphp_concurrency = 20` to try 80 total slots. There is one shared
Rust queue and one event loop, application and set of clients per PHP
thread. In the lookup fixture, 80 slots allow up to 80 HTTP connections
to the service and up to 80 SQL connections. These are separate limits.

**Local experiment only.** This requires a ZTS build with
`--features amphp`, a loopback listener and an AMPHP-aware worker. Requests
on a thread share PHP globals and application services. A blocking call
stalls that worker. All threads share one process. Session startup is
disabled and these tests do not establish isolation for authentication,
mutable middleware or database transactions. A worker that exits early
stops the server.

## Validation and method

- The 60 timed samples returned **1,702,707 HTTP 200 responses** with
  zero reported transport errors. The harness checked aggregate bytes
  and status counts, compared full responses before and after each load
  interval and counted outbound HTTP requests.
- Each AMPHP layout also passed 1,024 distinct binary POST requests per
  framework. The fixture held the first wave until all slots filled, then
  released the calls in reverse order. The checks matched worker boot IDs,
  route, label, query value, body digest and SQL marker.
- With four workers and five slots each, checks covered simultaneous
  timeouts, admission after saturation, a client disconnect and shutdown
  with 20 requests pending. All four workers finished five replies each.
  A separate check forced one script to exit early and verified that the
  other three idle loops exited cleanly.
- Local Docker loopback on an Intel Core Ultra 7 265K, 16 December 2026.
  One RC2 experimental binary, PHP 8.5.13 ZTS, OPcache enabled,
  JIT disabled. Phrust ran on CPUs 0–3 with two Tokio threads, the HTTP
  fixture on 4–5, MariaDB 10.6.28 on 6–7 and oha 1.14.0 on 8–15.
- Each sample started a fresh server. JSON warmed for 0.6 seconds and ran
  for two seconds plus drain. Lookup warmed with 25 requests per active
  slot, at least 96, and measured 100 requests per slot. The harness rotated
  pool order, alternated framework order and paused one second between
  samples. These short runs cannot establish small differences or long-term
  stability. The [earlier study](rc2-kernels.md) used 32 connections.
- Client p95 includes queueing. Server CPU time counts user and system
  ticks at 10 ms resolution. PSS is proportional resident memory sampled
  0.8 seconds into each run. Both exclude the HTTP fixture, database and
  load generator.

See `experiments/rc2/async/README.md` for the reproduction commands and
`bench/results/2026-12-16-rc2-multi.csv` for all samples. In the CSV,
`slots = 0` means regular workers. The peak and per-worker counts include
warmup and probes. Only timed responses contribute to throughput.
