# RC2 investigation into concurrent PHP requests

This is a local, loopback-only experiment for trusted handlers. The lab has its
own Cargo workspace and executable. Ordinary Phrust workers still finish
one request before taking the next. Production configuration and dependencies
are unchanged. The optional [AMPHP experiment](async/README.md) connects
the same queue to HTTP and SQL clients and exercises framework components.

See the [measurements and recommendation](../../docs/rc2-fibers.md),
[single-worker samples](../../bench/results/2026-12-16-rc2-fibers.csv)
and [multiple-worker controls](../../bench/results/2026-12-16-rc2-fiber-workers.csv).

## How one interpreter handles several requests

The following describes the standalone, single-worker probe. The
[multi-worker CLI](async/README.md#multiple-workers) uses the same
request and reply mechanism independently on each ZTS thread.

1. The [Rust executable](src/main.rs) starts the existing Phrust HTTP server,
   two Tokio threads and **one** PHP thread. The queue's capacity counts
   outstanding replies. Each request keeps its own output reservation until
   it finishes, even after an HTTP disconnect.
2. The PHP thread attaches to the engine, runs one script and owns one SAPI
   request for the entire experiment. The [private C bindings](src/bridge.c)
   register their functions at module startup so OPcache can resolve them
   when it compiles the worker. Only the main PHP context can
   subscribe to notifications, poll for work or complete a reply.
3. At pickup Rust retains a reply handle under a monotonically increasing ID.
   The bindings copy method, path, raw query, headers, body and peer into PHP
   memory before anything can suspend. Each handler receives its own readonly
   Input. The [scheduler](worker.php) keeps the ID outside the handler.
4. The [application](app.php) can explicitly suspend on a timer or on a socket
   becoming readable or writable. While one handler waits, another can run on
   the same thread. Each gets the same immutable App instance. The scheduler
   resumes only the Fibers that are ready, or throws a timeout into an overdue
   socket operation. At most one Fiber executes PHP code at any instant.
5. The handler returns a status and a JSON string. Rust consumes the matching
   reply handle exactly once. An exception becomes a 500 and a socket deadline
   becomes a 504. The example closes its socket in a finally block. After the
   HTTP queue closes, the scheduler drains any suspended work and exits.

The default driver (`RC2_DRIVER=fibers`) uses a condition variable. An idle scheduler sleeps until work or
shutdown arrives. At capacity it waits on sockets or the next timer. With
free slots and pending sockets it checks the queue for at most 500 µs at
a time, checking sockets between polls. This polling compromise adds latency
and wakeups under light load. The optional `RC2_DRIVER=amp` driver uses
one event loop to wait on both sources.

## Boundaries

- The executable binds to 127.0.0.1. RC2_PORT defaults to 8181. RC2_SLOTS
  defaults to 1 and accepts 1 through 32. The test runner supplies a temporary
  RC2_BACKEND_PORT for the loopback TCP fixture. No external service is needed.
- The lab rejects bodies over 64 KiB after HTTP pickup. JSON replies have a
  64 KiB limit and fixed content type. It has a 500 ms socket deadline, a
  three-second HTTP execution timeout and four seconds of shutdown grace.
  There is no cancellation of a running PHP Fiber when its client leaves.
- Every Fiber shares the interpreter, including globals, statics, INI settings,
  output buffering, extensions and error handlers. There is no per-Fiber PHP
  request startup, shutdown or reset. Native objects borrowed from the regular
  worker must never be retained across a yield. Session startup and common
  header and cookie functions are disabled. The handlers avoid superglobals,
  direct output and shared mutable application state. The runtime cannot
  enforce these conventions for arbitrary PHP applications.
- A blocking driver, CPU loop, fatal engine error or process crash can stall or
  terminate every in-flight request. The lab has no PHP watchdog or automatic
  restart. Blocking PDO and existing framework applications cannot be
  converted automatically. Do not send production traffic to it.

## Reproduce locally on Linux

Use the repository's ZTS build environment with embedded PHP 8.5, PHP headers,
Rust, Python 3 and oha 1.14.0 at bench/bin/oha. From the repository root,
build both executables in the same environment. Existing Docker users can
use the commands below. The lab is compiled with the absolute path to its
worker script, so keep the checkout mounted at /work.

~~~sh
docker build -t phrust-dev -f docker/Dockerfile .
docker build -t phrust-rc2-zts -f docker/Dockerfile.zts .
mkdir -p target/cargo target/zts
docker run --rm --init -u "$(id -u):$(id -g)" \
  -v "$PWD:/work" -v "$PWD/target/cargo:/usr/local/cargo/registry" \
  -e CARGO_BUILD_JOBS=4 phrust-rc2-zts bash -ec '
    cargo build --locked --release -p phrust --features amphp
    cargo build --locked --release --manifest-path experiments/rc2/Cargo.toml
    cargo test --locked -p phrust-master -- --test-threads=1
    cargo test --locked -p phrust-master --features queue-notifications -- --test-threads=1
  '
~~~

The next command uses only loopback. Supply the oha binary before running
the two benchmarks. The correctness suite works without oha. Change the
CPU ranges to suit the machine, or remove both CPU environment variables
and the taskset prefixes. LAB_BIN can point to another directory containing
both executables.

~~~sh
docker run --rm --init --network none --memory=3g -u "$(id -u):$(id -g)" \
  -v "$PWD:/work" phrust-rc2-zts bash -ec '
    python3 -B experiments/rc2/check.py
    export SERVER_CPUS=0-3 CLIENT_CPUS=8-15
    taskset -c 4-5 python3 -B experiments/rc2/bench.py > target/rc2-fibers.csv
    taskset -c 4-5 python3 -B experiments/rc2/bench.py --scale-out > target/rc2-fiber-workers.csv
  '
~~~

The [test fixture](lab.py) has a gate that keeps the first 20 distinct TCP
calls waiting until all have arrived, then releases them in reverse order.
A serial implementation would time out. The [checks](check.py) also compare
request fields and body hashes after suspension, verify client disconnects,
exercise a failing handler, and shut down the server while waiting for I/O.
The [benchmark](bench.py) verifies HTTP statuses, response sizes, probe
content and backend overlap. All tests require Python assertions enabled.
