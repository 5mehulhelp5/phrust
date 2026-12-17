# Can one PHP worker handle several requests at once?

**Yes, when the handlers can yield while they wait.** One Phrust worker
kept 20 TCP calls in flight and served 921 requests per second. Twenty
regular workers reached 938. The single worker used about 36% less server
memory in this small example.

The experimental worker runs one piece of PHP code at a time. When the
handler asks to wait on a nonblocking socket, PHP can pause it, serve another
request, and come back when the socket is ready. This requires explicit
support in the handler and the client library. Ordinary blocking calls still
occupy the entire worker.

**Recommendation for RC2** — Keep the regular worker as the default. The
[AMPHP follow-up](rc2-async.md) tests stateless handlers with a real HTTP
client and MariaDB. The current lab has no independent PHP
sessions or per-request framework reset. It is unsuitable for production.

## Waiting on a TCP service

Every request opens a loopback socket, sends a digest, waits for the service
to delay its reply by 20 ms, verifies the echo and returns JSON. The service
records the number of simultaneous calls. All profiles use 32 HTTP connections.

| PHP workers | Slots per worker | Simultaneous TCP calls | Requests/s | p95 latency | Server PSS |
|---|---:|---:|---:|---:|---:|
| 1 regular | 1 | 1 | 48.21 | 664.8 ms | 26.2 MiB |
| 1 experimental | 1 | 1 | 47.81 | 667.9 ms | 24.4 MiB |
| 1 experimental | 4 | 4 | 190.69 | 168.4 ms | 24.6 MiB |
| 4 regular | 1 | 4 | 190.98 | 170.6 ms | 28.5 MiB |
| **1 experimental** | **20** | **20** | **921.14** | **43.5 ms** | **24.5 MiB** |
| 20 regular | 1 | 20 | 937.87 | 42.7 ms | 38.2 MiB |

The 19.1× throughput increase over a single regular worker comes from
overlapping waits. The TCP service still takes 20 ms per call. At equal
concurrency, the experimental worker delivered 98.2% of the throughput of
20 regular workers. PSS covers the whole server process, including the
different executables and startup costs. The application is tiny. Memory
savings will depend on application state and the size of suspended requests.

## When does it cost more?

All numbers below are requests per second with one PHP interpreter.

| Work per request | RC2 native | 1 Fiber slot | 4 Fiber slots | 20 Fiber slots |
|---|---:|---:|---:|---:|
| Nonblocking TCP with 20 ms delay | 48.21 | 47.81 | 190.69 | 921.14 |
| Blocking 20 ms sleep | 49.57 | 49.31 | 49.27 | 49.31 |
| 750 SHA-256 operations | 22,039 | 20,409 | 21,212 | 21,388 |
| Immediate JSON response | 258,885 | 163,103 | 163,846 | 165,376 |

The 20-slot prototype handled 36% fewer immediate responses and 3% fewer
CPU-heavy requests than RC2. On immediate JSON the median server CPU time
rose from 11.05 to 15.08 µs per request. These figures include snapshot
construction, the PHP scheduler, Fiber creation and a different response
path. This comparison cannot assign the entire cost to Fibers alone.
Fast responses also showed more variability, with the 20-slot JSON samples
ranging from 127,541 to 167,643 requests per second.

A blocking sleep demonstrates the cost of a synchronous dependency.
Twenty regular PHP workers could handle 991 blocking sleeps per second.
One PHP worker with 20 Fibers still handled 49. This experiment provides
no evidence of an automatic speedup for Laravel, Symfony or blocking PDO.

## What the tests establish

- A controlled TCP service withheld all 20 responses until all 20 distinct
  calls had arrived, then released them in reverse order. One PHP application
  boot handled the entire test.
- The test compared 1,024 binary POSTs with their expected query strings,
  methods, peer addresses, custom headers, body hashes and upstream results.
  An immediate response could finish while a slow call was still waiting.
- The checks cover an oversized body, an exception after suspension, a socket
  timeout, a disconnected client, a duplicate reply, a poll from a handler
  Fiber and shutdown during a wait. The stream count returned to baseline.
- This verifies request routing for the explicit inputs in this example.
  Mutable globals, static properties, extension state and output buffering
  remain shared. Session startup and common header functions are disabled.
  A hung handler can still block every request. There is no long-duration
  stability evidence for this prototype.

## Measurements and reproduction

Local Linux loopback on 16 December 2026, Intel Core Ultra 7 265K. Docker
networking was disabled. The server used CPUs 0–3 and two Tokio threads.
The fixture used CPUs 4–5. The oha 1.14.0 client used CPUs 8–15, HTTP/1.1
and 32 keep-alive connections. The package throttle counter stayed at zero.

Both executables used the same embedded PHP 8.5.13 ZTS build with OPcache
on and JIT off. The local image included JIT support at compile time. The
repository ZTS Dockerfile disables it at compile time. The baseline uses
the regular native worker on the RC2 experiment branch based on 64b7312.
Both executables call the same PHP application. There is no response cache,
external network, framework or database in this test.

Each row reports independent medians over three rounds with rotating profile
order. The 4- and 20-worker controls ran as a separate series. Each sample
starts a fresh process, warms up with 20% of the request count or 32 requests,
whichever is larger, and measures a fixed amount of work. The waits use
120 requests per effective concurrent slot. CPU uses 40,000 requests and
immediate JSON uses 400,000. Measured intervals lasted about 1.5–3.2 seconds.
These are short local measurements.

P95 includes HTTP queueing as observed by the client. PSS is the proportional
share of resident memory sampled 0.8 seconds into each measured interval.
CPU time sums user and system ticks for all server threads and divides by
completed requests. The tick counter has 10 ms resolution, so CPU values
for short low-volume runs are coarse. The client and test service are excluded.

The two series cover **5,308,080 HTTP 200 responses** in 60 timed samples with no reported
transport errors. The harness checks content before and after each sample
and aggregate response bytes during load.

The local experiment branch includes the following files.

- `experiments/rc2/README.md` explains the architecture, operating limits and reproduction steps.
- `bench/results/2026-12-16-rc2-fibers.csv` contains the 48 single-worker samples.
- `bench/results/2026-12-16-rc2-fiber-workers.csv` contains the 12 multiple-worker controls.
