# RC2 AMPHP benchmarks with Symfony and Laravel

The [multi-worker follow-up](rc2-multi.md) compares one, two and four
AMPHP workers with 96 client connections. This first study used 32.

One PHP worker with 20 slots came close to 20 regular workers when each
request waited 20 ms for an HTTP service and then read a MariaDB row.
Server memory on that workload was **46.1% lower on Symfony**
and **58.6% lower on Laravel**. For immediate JSON responses,
multiple regular workers delivered substantially higher throughput.

These are two small, stateless applications built with **Symfony FrameworkBundle
7.4.16** and **Laravel Foundation 13.26.1**. The PHP worker boots the application
once and reuses the kernel. A separate [component check](rc2-async.md) exercised
request stacks and routers. No framework session or authentication middleware
was benchmarked.

## Median requests per second

| Configuration | Symfony JSON | Symfony lookup | Laravel JSON | Laravel lookup |
|---|---:|---:|---:|---:|
| 1 regular worker | 12,379.2 | 44.9 | 7,988.6 | 44.9 |
| 1 AMPHP worker · 4 slots | 12,510.2 | 176.1 | 8,058.1 | 172.9 |
| 4 regular workers | 39,317.0 | 182.3 | 27,731.9 | 180.2 |
| 1 AMPHP worker · 20 slots | 12,523.0 | 880.8 | 7,985.7 | 851.2 |
| 20 regular workers | 41,502.1 | 874.8 | 27,987.3 | 873.6 |

- `/bench/json` dispatches a request through the warm kernel to a JSON
  controller. It does no network or database work.
- `/bench/lookup` first calls a loopback HTTP service with a controlled
  20 ms delay, verifies the digest, then reads a row by primary key using
  the AMPHP MySQL driver. The worker passes that result into the framework
  request. The controller checks it and returns JSON. The SQL query has
  no artificial delay. The timed client repeatedly requests the same key
  in a synthetic table of 256 rows. No response cache is used.

The 20-slot worker achieved 19.6× the throughput of one regular
worker on the Symfony lookup and 19.0× on Laravel. This is the
effect of overlapping a deliberate wait. It does not predict an improvement
for an application using blocking HTTP or PDO calls inside its controllers.

## Symfony lookup

| Configuration | Requests/s | p95 latency | Server CPU µs/req | Server PSS |
|---|---:|---:|---:|---:|
| 1 regular worker | 44.9 | 714.6 ms | 1,500 | 52.2 MiB |
| 1 AMPHP worker · 4 slots | 176.1 | 183.5 ms | 750 | 52.2 MiB |
| 4 regular workers | 182.3 | 176.7 ms | 1,025 | 61.0 MiB |
| 1 AMPHP worker · 20 slots | 880.8 | 41.8 ms | 600 | 53.2 MiB |
| 20 regular workers | 874.8 | 46.8 ms | 720 | 98.6 MiB |

## Laravel lookup

| Configuration | Requests/s | p95 latency | Server CPU µs/req | Server PSS |
|---|---:|---:|---:|---:|
| 1 regular worker | 44.9 | 715.8 ms | 1,600 | 51.4 MiB |
| 1 AMPHP worker · 4 slots | 172.9 | 184.9 ms | 850 | 51.3 MiB |
| 4 regular workers | 180.2 | 179.6 ms | 1,175 | 67.3 MiB |
| 1 AMPHP worker · 20 slots | 851.2 | 42.6 ms | 670 | 53.1 MiB |
| 20 regular workers | 873.6 | 47.0 ms | 815 | 128.2 MiB |

## Where concurrency happens

The AMPHP worker allows several outgoing requests to wait at the same time.
After the HTTP and SQL work finishes, the worker enters the application
kernel, dispatches the controller and calls the termination hooks. A guard
rejects overlapping entry into a shared kernel. Symfony resets its services.
Laravel clears scoped instances and facade resolutions. Only one handler
executes PHP code at any instant in this interpreter.

The regular workers use the same application, AMPHP clients and PHP script.
Each interpreter processes one request at a time. Twenty workers can execute
PHP simultaneously subject to the available CPUs. Both configurations allow
up to 20 HTTP and 20 SQL connections at the highest concurrency setting.

**Keep AMPHP experimental.** These application fixtures do not suspend inside
shared middleware or controllers. Globals, extension state and mutable
singletons are shared. Enabling this driver on an arbitrary application
cannot make it concurrency-safe. There is no long-term stability evidence
for the new driver. See the [TOML example and restrictions](configuration.md#amphp-and-amphp_concurrency-rc2-experiment).

## Validation and method

Each application passed 1,024 binary POST checks on one warm interpreter.
The HTTP service held 20 calls until all arrived, then released them in reverse
order. The controller returned the expected route, header, query value, body
hash and database marker. Both serial controls also passed a smaller check.

The 60 timed samples covered **1,218,338 HTTP 200 responses** with zero
reported transport errors. The load harness compared the full response
before and after each interval, and checked aggregate response bytes and
status counts during load. Single-worker samples also checked the boot ID
and exact number of framework calls. The service counted outbound HTTP
calls and simultaneous waits.

- Local Linux Docker loopback, Intel Core Ultra 7 265K, 16 December 2026.
  The server ran on CPUs 0–3 with two Tokio threads. The HTTP fixture used
  CPUs 4–5, MariaDB 10.6.28 used 6–7 and oha 1.14.0 used 8–15.
- One feature-enabled build of Phrust based on RC2, PHP 8.5.13 ZTS,
  OPcache on, JIT off. Only TOML selected the worker mode. All profiles
  used native input and 32 HTTP/1.1 keep-alive connections. The package
  throttle counter remained at zero.
- Three rounds rotated the configuration order and alternated framework order.
  Each sample used a new server. JSON warmed for 0.6 seconds and ran for
  two seconds with ongoing requests drained. Lookup warmed with 25 requests
  per worker or slot, at least 32, then measured 100 per worker or slot.
  Samples were separated by a one-second pause. Each metric is the median
  of three measurements. Small differences are inconclusive.
- The client measured p95 including queueing. CPU time sums server user
  and system ticks divided by requests. A tick is 10 ms, limiting precision
  for small samples. PSS is the server process's proportional resident memory
  sampled 0.8 seconds into a run. It excludes the database, HTTP service
  and load generator.

Raw samples are in `bench/results/2026-12-16-rc2-kernels.csv`. The branch's
`experiments/rc2/async/README.md` lists build, fixture and reproduction steps.
