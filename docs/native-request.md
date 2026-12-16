# Native worker requests in RC2

The [worker API](worker-mode.md) uses CGI by default. Choose native
input to pass HTTP data directly to a callback. Start with a worker
that accepts both formats so you can switch back without a code change.

```toml
[php]
docroot = "/srv/app/public"
worker = "/srv/app/public/worker.php"

[pool]
mode = "worker"
request_format = "native"
children = 4
```

Save this as `public/worker.php`.

```php
<?php
$handle = static function (?Phrust\Request $input = null): void {
    header('Content-Type: application/json');
    echo json_encode([
        'method' => $input?->method() ?? $_SERVER['REQUEST_METHOD'],
        'path' => $input?->path() ?? explode('?', $_SERVER['REQUEST_URI'], 2)[0],
        'trace' => $input ? $input->header('X-Trace') : ($_SERVER['HTTP_X_TRACE'] ?? null),
    ], JSON_THROW_ON_ERROR);
};

while (phrust_handle_request($handle)) {}
```

Start with `phrust serve --config phrust.toml`. Restart with
`--request-format cgi` for the default behavior. With CGI the callback
gets zero arguments. With native it receives one `Phrust\Request`.
`PHRUST_REQUEST_FORMAT` exposes the configured format. The low-level
`phrust_handle_native_request()` always requests native input, even if
the configured format is CGI. Prefer `phrust_handle_request()` for
configuration-driven switching.

- [Symfony](running-symfony.md) and [Laravel](running-laravel.md) worker
  scripts shipped by RC2 adapt input before using the framework request
  factory. Upgrade older copies of the scripts. The Laravel session reset
  matters in both formats.
- For PSR-7 applications, the optional [Composer adapter](../php/psr7/README.md)
  handles requests, uploads and responses. Pass a callable to
  `Phrust\Psr7\Worker::run()`.
- See [pool settings](configuration.md#request_format) for route overrides.
  Process workers, direct workers, preboot and ZTS workers support native
  input. Request-cycle scripts do not own a worker loop.

## Request lifetime

| Method | Value while the callback is running |
|---|---|
| `method()` | HTTP method |
| `path()` | Request path without the query |
| `queryString()` | Raw query without `?`, or an empty string |
| `remoteAddress()` | Connecting peer IP, without proxy interpretation |
| `header(string $name)` | First case-insensitive match, or `null` |
| `headers()` | List of name and value pairs, including repeated fields |
| `body()` | Complete buffered body as a binary-safe string |
| `serverParams()` | HTTP and script CGI fields for framework adapters, built on demand |

Read a field once if you need it repeatedly. Each accessor returns a
PHP-owned value. `header()` scans the header list. `headers()` materializes
all pairs, and `body()` copies the full body on each call. Normal HTTP body
limits still apply. The object has no streaming interface.

Keep any values you need after returning. Retained objects throw `Error` on
access once their callback ends, even if the worker has picked up another
request. The class is final, construction and cloning are private, and PHP
serialization and nested dispatch are disabled.

## What changes inside Phrust

1. The PHP loop selects the input format when it asks Rust for work. Standard
   calls still build CGI entries. Native calls pass HTTP headers through in
   reusable per-thread buffers and skip CGI key formatting and the process
   environment import into `$_SERVER`.
2. PHP receives the method, path, query, content type, cookies and body
   needed by its SAPI. Phrust still supplies the script path and document
   root for per-directory PHP settings. Native callbacks get
   `$_SERVER['PHRUST_WORKER']` and PHP's request timing fields. Calling
   `$input->serverParams()` returns a separate array without importing the
   environment or mutating globals. Choose CGI if your app depends on
   process environment variables in `$_SERVER`.
3. The C shim creates a request object and checks its identity against
   the active object on this worker thread. Rust owns the backing bytes.
   The shim clears the object on return or bailout before the next request
   can reuse the buffers.

The worker still crosses the Rust–PHP boundary and runs one callback at a
time. PHP's normal request input processing, session cleanup, output buffering,
timeouts, fatal-error handling and worker recycling remain in place. The
application still owns resets of its own globals, statics and services.
Frameworks that build a request from globals need an adapter to opt in.

## Symfony and Laravel measurements

See the [RC2 worker comparison](rc2-workers.md) for the application routes,
server CPU, throughput and raw measurements.

## Earlier prototype measurements

These are short loopback experiments on one Intel Core Ultra 7 265K.
Four PHP workers, 64 persistent HTTP/1.1 connections and one load stream at
a time. The servers shared the same CPU affinity (0–7). The client used
8–19. Each mode warmed up for two seconds per route. The runner rotated
the first mode between rounds. All tables show medians. The
[per-round measurements](../bench/results/2026-12-15-native-request.csv)
include throughput, p95 latency, server CPU ticks (100 Hz) and CPU time.
An earlier control attempt stopped when the host heated up and the
package thermal throttle counter increased. We discarded those samples.
The replacement control includes 1.5 seconds of idle time before each
load interval. The throttle counter stayed flat during the replacement
run. Host temperatures varied across the series, so treat small
differences cautiously.

Server CPU in µs/req is the change in Linux process user and system ticks
divided by the tick rate and completed requests. It includes all threads,
or the supervisor and all four AMPHP children. It excludes the client.
It measures the entire server, including HTTP and the PHP application.
It cannot isolate the time spent crossing the language boundary.

### Small handlers

Phrust uses PHP 8.5.13 ZTS with OPcache enabled and JIT disabled. Results
below use four Tokio threads and four rounds of four seconds. The baseline
is local commit `e3f15e5`, which includes the same idle timer fix. Standard
and native use the same executable from `645c88b`. Native input cut server
CPU by 10.5–15.2% on these handlers. Throughput changed by between −0.3%
and +4.4%.

| Handler | Baseline req/s | Standard req/s | Native req/s | Standard µs/req | Native µs/req |
|---|---:|---:|---:|---:|---:|
| Echo `ok` | 275,601 | 275,946 | 275,015 | 20.97 | 18.76 |
| GET to JSON | 277,344 | 274,022 | 279,770 | 22.55 | 19.52 |
| POST with JSON decode | 258,083 | 256,834 | 268,073 | 24.98 | 21.18 |

For context, the bundled FrankenPHP worker served 238,796 req/s at
25.75 µs/req for the echo handler here. The cost on this machine does
not reproduce a universal 40 µs figure. The PHP builds differ as described
below.

With Phrust's default single Tokio thread for this pool, three rounds of
three seconds produced the following results.

| Handler | Baseline req/s | Standard req/s | Native req/s | Standard µs/req | Native µs/req |
|---|---:|---:|---:|---:|---:|
| Echo `ok` | 101,987 | 101,022 | 104,813 | 15.94 | 13.51 |
| GET to JSON | 105,654 | 106,286 | 112,036 | 16.92 | 13.59 |
| POST with JSON decode | 96,198 | 96,139 | 100,248 | 19.81 | 15.76 |

### Kinetis

The [fixture](../bench/kinetis/) runs Kinetis 1.38.0 in production mode
with two small controller actions, no database and no external I/O.
Phrust standard uses Kinetis's `SuperglobalsBridge`. FrankenPHP uses
Kinetis's FrankenPHP adapter. Native uses a small loopback-only Nyholm PSR-7
mapping for GET requests. It omits proxy handling, uploads and the general
body stream handling in the standard bridge. Do not deploy the fixture.

Five rounds of four seconds with four Tokio threads for Phrust.

| Server and adapter | Text req/s | JSON req/s | Text µs/req | JSON µs/req |
|---|---:|---:|---:|---:|
| Phrust standard | 95,909 | 94,853 | 58.14 | 58.51 |
| Phrust native, simplified adapter | 148,328 | 148,707 | 42.00 | 41.77 |
| FrankenPHP worker | 89,607 | 89,617 | 62.40 | 62.30 |
| Kinetis AMPHP | 73,083 | 72,821 | 54.72 | 54.92 |
| Kinetis AMPHP with tracing JIT | 140,596 | 140,485 | 28.43 | 28.45 |

AMPHP used PHP 8.5.13 NTS, four processes and the official Kinetis
AMPHP adapter 1.3.0 with amphp/http-server 3.4.10. The optional CLI JIT
run used a 64 MiB JIT buffer. The embedded ZTS build has JIT compiled
out. FrankenPHP 1.12.7 bundles PHP 8.5.9 ZTS. Extension sets also differ.
AMPHP's pre-fork warmup skipped three optional PHPStan rules and a
deprecated HTTPlug factory. Both endpoints passed all response checks.

The native path served about 5–6% more requests per second than AMPHP
with JIT. AMPHP with JIT used about 32% less CPU per request and had
lower p95 latency on both routes. Four AMPHP processes used about four
cores under load. Phrust also ran HTTP threads and used about six cores.
These results cover one small app and hardware configuration. They do
not establish a general performance ceiling for any of the runtimes.

### Controlling for the PHP adapter

The first comparison changed both the runtime input and the PHP mapping.
The control repeats both Phrust modes and adds the same simplified PSR-7
mapping on top of CGI for Phrust and FrankenPHP. For this control, the
original native mapping now shares a callback with the CGI mapping.
The CGI version reads `$_SERVER` and `php://input`. The native version
uses the request object. Both feed the same Nyholm constructor, Kinetis
kernel, response emitter and event-loop cleanup. Each route ran for four
rounds of two seconds.

| Server and adapter | Text req/s | JSON req/s | Text µs/req | JSON µs/req |
|---|---:|---:|---:|---:|
| Phrust standard | 94,410 | 95,252 | 58.59 | 58.15 |
| Phrust CGI, simplified | 120,029 | 122,827 | 48.82 | 48.43 |
| Phrust native, simplified | 147,976 | 149,259 | 41.78 | 41.47 |
| FrankenPHP CGI, simplified | 114,799 | 115,324 | 51.43 | 51.17 |

On Phrust the simpler CGI adapter alone raised throughput by 27–29%.
Holding that mapping constant, native input added **23.3% on text and
21.5% on JSON** while lowering server CPU per request by 14.4% on both.
This includes the cost of extracting CGI data in PHP. An adapter with
full proxy and body handling would need a separate comparison.

## Reproduce

Use the [ZTS development image](development.md#build-with-thread-safe-php)
from the repository root. The benchmark requires Linux, `taskset` and
`oha` (tested with 1.14.0). Adjust the two CPU sets to fit your machine.
Use a fresh `OUTPUT` directory per invocation. Put the executable load
generator in `bench/bin/oha` and the optional FrankenPHP executable in
`bench/bin/frankenphp`. The CLI JIT run requires a PHP CLI build with
tracing JIT available. Omit `AMP_JIT` to skip it. The microbenchmarks
also need a baseline binary. The Kinetis tests can run independently.

To prepare the baseline sources, run this once on the host.

```bash
mkdir -p target/native-baseline-src
git archive e3f15e5 | tar -x -C target/native-baseline-src
```

Build and run inside the image. For longer runs on a workstation, set
`COOLDOWN` to the desired idle seconds between samples.

```bash
cargo build --locked --release -p phrust
bin=target/zts/release/phrust
python3 -B tests/native_request.py "$bin"
# In the NTS image, build there and run the process and direct checks.
# python3 -B tests/native_request.py target/release/phrust --process-only

# Prepare a disposable Kinetis install. Only Composer needs network access.
mkdir -p target/kinetis
cp -R bench/kinetis/. target/kinetis/
(
  cd target/kinetis
  COMPOSER_HOME=/tmp/composer composer install --no-dev --no-plugins --no-scripts -o
  APP_ENV=production php vendor/bin/kinetis build
)

export RUST_LOG=warn CLIENT=8-19 TOKIO_WORKER_THREADS=4
export OHA=bench/bin/oha
# Optional fixed reference binary. Omit to skip FrankenPHP.
export FRANKENPHP=bench/bin/frankenphp
KINETIS=target/kinetis AMP_JIT=1 ROUNDS=5 SECONDS_PER_RUN=4 \
  OUTPUT=target/kinetis-bench taskset -c 0-7 python3 -B bench/native_request.py "$bin"
KINETIS=target/kinetis KINETIS_CONTROL=1 ROUNDS=4 SECONDS_PER_RUN=2 COOLDOWN=1.5 \
  OUTPUT=target/kinetis-paced taskset -c 0-7 python3 -B bench/native_request.py "$bin"

CARGO_TARGET_DIR="$PWD/target/native-baseline-build" cargo build --locked --release \
  -p phrust --manifest-path target/native-baseline-src/Cargo.toml
export BASELINE=target/native-baseline-build/release/phrust
ROUNDS=4 SECONDS_PER_RUN=4 OUTPUT=target/native-bench \
  taskset -c 0-7 python3 -B bench/native_request.py "$bin"
unset TOKIO_WORKER_THREADS FRANKENPHP
ROUNDS=3 SECONDS_PER_RUN=3 OUTPUT=target/native-default \
  taskset -c 0-7 python3 -B bench/native_request.py "$bin"
```

Across all four retained series, 157 measured intervals completed
87,970,425 requests with HTTP 200 and zero reported client errors.
The [runner](../bench/native_request.py) checks the exact response before
and after each sample, verifies successful statuses, zero client errors and
aggregate response bytes under load, and checks that AMPHP workers survived
each sample. It saves the run parameters and hashes in `config.json`,
per-round metrics in `runs.json` and each raw oha report. Round zero is warmup.
