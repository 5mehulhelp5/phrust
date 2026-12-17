# Concurrent PHP requests with AMPHP and MariaDB

**One PHP worker can keep 20 HTTP calls or 20 database queries in flight.**
On a request that waited 20 ms for HTTP and then read a MariaDB row,
one experimental worker handled **890.1 requests/s**. Twenty regular workers
handled **890.6 requests/s**. The experimental server used **40.6% less
proportional memory** and **25% less server CPU time per request** in this comparison.

The result depends on the work. For a local indexed read with no added delay,
four regular PHP workers handled 2.5 times as many requests as the
single 20-slot worker. Keep the existing worker mode for general PHP code.
The experimental driver is most useful for stateless handlers that spend
much of their time waiting on an asynchronous client.

## Throughput

All values are median completed HTTP requests per second. Regular rows use
RC2 native workers. Every AMPHP row uses **one PHP interpreter**. Both use
the same PHP handler and AMPHP clients. The load generator used 32 HTTP/1.1
keep-alive connections.

| Configuration | HTTP with 20 ms delay | SQL with 20 ms delay | HTTP then SQL | Indexed SQL read |
|---|---:|---:|---:|---:|
| RC2 native · 1 worker | 47.6 | 47.3 | 45.8 | 7,589.8 |
| RC2 AMPHP · 1 slot | 47.6 | 47.2 | 45.8 | 7,285.6 |
| RC2 native · 4 workers | 190.2 | 189.5 | 184.1 | 23,374.2 |
| RC2 AMPHP · 4 slots | 185.4 | 188.3 | 180.8 | 9,095.1 |
| RC2 native · 20 workers | 932.4 | 948.0 | 890.6 | 26,356.8 |
| RC2 AMPHP · 20 slots | 932.8 | 876.5 | 890.1 | 9,351.4 |

- **HTTP** makes a real loopback GET and verifies a 64-byte digest returned
  by a Python service after a controlled 20 ms wait.
- **Delayed SQL** executes a parameterized primary key lookup with an
  additional 20 ms of database-side sleep. The delay models waiting.
- **HTTP then SQL** uses the delayed HTTP call followed by one ordinary
  indexed SQL read. This is the combined workload.
- **Indexed SQL read** runs the parameterized query without the artificial
  delay. The table contains 256 synthetic rows. The timed client repeatedly
  asks for the same key. No application response is cached.

## Combined workload costs

| Configuration | Requests/s | p95 latency | Server CPU µs/req | Server PSS |
|---|---:|---:|---:|---:|
| RC2 native · 1 worker | 45.8 | 702.2 ms | 1,100 | 32.5 MiB |
| RC2 AMPHP · 1 slot | 45.8 | 700.9 ms | 1,000 | 30.1 MiB |
| RC2 native · 4 workers | 184.1 | 175.4 ms | 750 | 36.9 MiB |
| RC2 AMPHP · 4 slots | 180.8 | 177.9 ms | 475 | 30.7 MiB |
| RC2 native · 20 workers | 890.6 | 44.9 ms | 500 | 54.4 MiB |
| RC2 AMPHP · 20 slots | 890.1 | 43.2 ms | 375 | 32.3 MiB |

At 20 slots, the experimental worker sustained 19.5 times the throughput
of one regular worker by overlapping waits. The upstream service still takes
20 ms to answer. One PHP thread executes the handlers. The result
against 20 regular workers is close enough that these short runs cannot
establish a throughput winner.

Each slot can use one connection from each of two independent pools. The
20-slot process can therefore keep up to 20 HTTP connections and 20 database
connections open. Its memory number excludes the database, HTTP service
and client. The executables have different startup and response paths.
Memory savings depend on the application.

## What was checked

The integration tests are separate from the benchmark.

- One application boot served 2,048 unique binary requests. The HTTP fixture
  withheld the first 20 replies until all the calls arrived and then released
  them in reverse order. Body hashes, headers, query strings, database
  markers and indexed rows matched the expected requests.
- MariaDB returned 20 distinct connection IDs with start times inside one
  20 ms interval for successful statements that each waited at least 20 ms.
  All 20 connections returned to the idle pool.
- The worker continued serving after an upstream 503, HTTP timeout, database
  statement timeout and client disconnect. A request still waiting for HTTP
  completed its SQL lookup and response during graceful shutdown.
- With all 20 slots waiting on stalled HTTP calls, the worker returned 20
  timeout responses, rejected an oversized queued request and completed a
  queued database read without another request arriving to wake it up.
- Symfony HttpKernel 7.4.16 and Laravel Router 13.26.1 each passed 1,024
  distinct route checks at up to 20 concurrent requests. Each request got
  its own Symfony request stack or Laravel router and container. The tests
  verified route parameters, request identity, headers, body hashes and SQL
  markers across suspension points.

**These checks cover individual framework components.** The performance
tables here use the plain PHP handler. The [Symfony and Laravel application
benchmarks](rc2-kernels.md) cover warm stateless kernels. Authentication,
session middleware and concurrent use of shared services remain untested. PHP
globals, static properties, output buffering and extensions are still
shared. A blocking call can stall all active requests. The driver cannot
cancel a running SQL operation on client disconnect. It has no production
watchdog or extended soak results.

## Method and reproduction

On 16 December 2026 the lab ran in local Docker containers with a private
loopback network on an Intel Core Ultra 7 265K. Both servers used the same
PHP 8.5.13 ZTS build, OPcache enabled and JIT disabled, with two Tokio
threads. AMPHP HTTP Client 5.3.8 connected to the HTTP fixture and AMPHP
MySQL 3.1.2 connected to MariaDB 10.6.28 with an in-memory data directory.
The server used CPUs 0–3, the fixture 4–5, MariaDB 6–7 and oha 1.14.0
8–15. The CPU package throttle counter stayed at zero.

Each configuration ran three times in rotating order with a new server
process per sample. For the delayed workloads the harness warmed up with
20 requests per parallel slot or 32 requests, whichever was larger, then
measured 100 requests per parallel slot. For indexed reads it warmed up for
0.5 seconds and measured two seconds plus the final in-flight responses.
A one-second pause followed each sample. Medians are calculated independently
for each metric.

Latency includes queueing and comes from the client. CPU is the change in
server process user and system ticks divided by completed requests. The
10 ms tick resolution makes small samples coarse. PSS is the server's
proportional share of resident memory 0.8 seconds into the sample.

The 72 samples cover **542,898 HTTP 200 responses** with zero reported
transport errors. The harness verifies probe content before and after each
interval, total response bytes and status counts. The handler checks each
outgoing HTTP echo and SQL result. Small throughput differences need
longer tests on representative applications.

The local branch contains the raw measurements in
`bench/results/2026-12-16-rc2-async.csv` and the setup and test commands in
`experiments/rc2/async/README.md`. The [earlier Fiber experiment](rc2-fibers.md)
measures the cost of the original scheduler on immediate and blocking handlers.
