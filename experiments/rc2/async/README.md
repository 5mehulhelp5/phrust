# AMPHP (Experimental) in RC2

Start with the [PHP handler and cleanup guide](../../../docs/amphp.md).
The [quote example](quote.php) and its [configuration](quote.toml) need no
database. Run `python3 -B experiments/rc2/async/check_quote.py` with the
feature-enabled binary in `target/zts/release` or set `LAB_BIN` to its directory.

This optional driver runs the [local RC2 worker](../README.md) with one
Revolt event loop per PHP thread. Phrust handles inbound HTTP in Rust. AMPHP supplies
outgoing HTTP and SQL clients. Only the lab uses Composer dependencies.
The regular Phrust server keeps its existing lifecycle. On this branch
`phrust serve --config` supports the optional [TOML driver](../../../docs/configuration.md)
when built with `--features amphp`. The [standalone example](phrust.toml)
and [demo worker](demo.php) need no database. Change only `pool.amphp`
and restart to compare the two modes. A worker can check for
`function_exists('phrust_amphp_concurrency')` to choose the loop. Calling
the function in concurrent mode returns the validated slot count.

See the [comparison](../../../docs/rc2-async.md) and
[raw samples](../../../bench/results/2026-12-16-rc2-async.csv).

## Run the experiment

From the repository root, build both executables using the
[ZTS instructions](../README.md#reproduce-locally-on-linux). Use Composer
with PHP 8.5 to install the pinned packages. The integration checks need
Docker and the MariaDB 10.6 image. They work without a running database,
framework installation or load generator.

~~~sh
composer install --working-dir=experiments/rc2/async --no-dev --no-plugins --no-scripts
bash experiments/rc2/async/run.sh
~~~

[run.sh](run.sh) starts a temporary MariaDB instance with its data directory
in memory. It creates a private database with 256 synthetic rows. The PHP
server and a Python HTTP/1.1 fixture join the database container's network
namespace. Only loopback is available, no ports are published, and the source
tree is mounted read-only. The runner removes the database on exit.
RC2_IMAGE defaults to phrust-rc2-zts. The measured checkout used the local
phrust-rc2-zts-jit:local image with PHP 8.5.13 ZTS and JIT disabled at
runtime. RC2_SHOW_LOG=1 prints the last lines of each server log for troubleshooting.

The benchmark needs oha 1.14.0 at bench/bin/oha. OHA_DIR can point to an
alternate directory containing the binary. Adapt the CPU ranges to the host
or omit all affinity settings and the taskset prefix.

~~~sh
SERVER_CPUS=0-3 CLIENT_CPUS=8-15 DB_CPUS=6-7 bash experiments/rc2/async/run.sh \
  taskset -c 4-5 python3 -B experiments/rc2/async/bench_clients.py > target/rc2-async.csv
~~~

## How requests flow

1. The amphp feature enables queue-notifications in phrust-master. PHP boots
   once, then each ZTS thread attaches to that engine and runs its own
   script. Every worker registers a private nonblocking stream. An empty
   poll puts the worker on the waiting list under the queue lock. Admission
   wakes the oldest waiting worker. A worker that finishes an earlier call
   can claim a job first, so wakeups are hints. Closing the queue wakes all
   waiting workers. Only notification bytes cross these streams.
2. [AmpScheduler.php](AmpScheduler.php) registers the reader with Revolt.
   The main context checks the Rust queue until empty or at capacity. Only
   this context can call rc2_poll() and rc2_reply(). Revolt callbacks receive
   PHP-owned inputs and return a status and JSON body. There is no timer
   polling for new requests when idle.
3. When a client needs to wait, AMPHP yields to the same event loop. Another
   callback can run. When one finishes, the main context completes the
   matching reply and checks the queue again, even if several notifications
   were combined. A full worker polls again when a handler finishes.
   TOML sets the per-worker cap from 1 through 32. The standalone single-thread
   driver uses RC2_SLOTS.
4. [clients.php](clients.php) creates one HTTP pool and one MariaDB pool per
   PHP interpreter. Each pool has its own cap equal to the slot count. Twenty
   slots could keep 20 HTTP and 20 SQL connections open simultaneously.
   The regular worker uses one connection of each type per interpreter.
   Connections can be reused across calls. No application responses are cached.

The handler contract is deliberately small. The scheduler calls a closure
with a readonly Input and expects a pair of status code and JSON string.
The driver accepts up to 64 KiB of input and output per call. For example,
a handler in the lab can await a parameterized AMPHP lookup as follows.

~~~php
$handle = static function (Input $input) use ($db): array {
    $id = (int) $input->header('X-Item');
    $row = $db->execute('SELECT title FROM items WHERE id = ?', [$id])->fetchRow();
    return [$row ? 200 : 404, json_encode($row, JSON_THROW_ON_ERROR)];
};
(new AmpScheduler($slots, $handle))->run();
~~~

## What is actually tested

| Route | Work per request |
|---|---|
| /http | An HTTP/1.1 GET with a controlled 20 ms delay and a verified response digest |
| /sql | A parameterized indexed lookup plus 20 ms of database-side sleep |
| /combined | The HTTP call followed by the indexed lookup without SQL sleep |
| /read | A parameterized indexed lookup without an artificial delay |
| /sql-timeout | A one-second wait interrupted by MariaDB's 500 ms statement deadline |
| /state | Worker boot ID, PHP settings, heap, stream and connection counts |

[check_clients.py](check_clients.py) uses unique request markers. The HTTP
fixture holds the first 20 distinct calls until all arrive, then releases
them in reverse order. Database overlap is measured independently using
MariaDB connection IDs and statement start timestamps. The checks include
timeouts on every occupied slot, resumption of queued work, a 503 from the
service, a disconnect during a wait, idle CPU and graceful drain.
The benchmark uses a fixed response body and validates the
HTTP echo and the returned SQL row inside every handler.

## Optional framework component tests

Use the repository's existing [Composer fixtures](../../../tests/setup-apps.sh)
in a disposable checkout. Only their vendor directories are required. Copy
them into fresh target directories in this checkout, then run the checks.

~~~sh
for framework in symfony laravel; do
    mkdir -p "target/rc2-frameworks/$framework/vendor"
    cp -a "apps/$framework/vendor/." "target/rc2-frameworks/$framework/vendor/"
done
bash experiments/rc2/async/run.sh python3 -B experiments/rc2/async/check_frameworks.py
~~~

[FrameworkProbe.php](FrameworkProbe.php) creates a fresh Symfony HttpKernel
and RequestStack or a fresh Laravel Router and Container per dispatch. Each
framework runs in its own server. The controller checks request identity and
route binding after both HTTP and SQL work. The probe bypasses the full
application bootstrap, global service container, middleware, session handling
and response emission. It only forwards the fields this synthetic route uses.

## Warm Symfony and Laravel application benchmarks

The [application comparison](../../../docs/rc2-kernels.md) uses real
application kernels and [a separate dataset](../../../bench/results/2026-12-16-rc2-kernels.csv).
Use the same vendor directories as the component checks. The demo can
also run the configuration check directly in the ZTS build environment
with `python3 -B experiments/rc2/async/check_config.py`. Build the Phrust
CLI with the amphp feature as described in the ZTS setup. The benchmark
runs the same binary and PHP worker for both modes. Temporary TOML files
select the driver. RC2_DRIVER and RC2_SLOTS are removed from the environment.

~~~sh
bash experiments/rc2/async/run.sh python3 -B experiments/rc2/async/check_config.py
bash experiments/rc2/async/run.sh python3 -B experiments/rc2/async/check_kernels.py
SERVER_CPUS=0-3 CLIENT_CPUS=8-15 DB_CPUS=6-7 bash experiments/rc2/async/run.sh \
  taskset -c 4-5 python3 -B experiments/rc2/async/bench_kernels.py > target/rc2-kernels.csv
~~~

[KernelApp.php](KernelApp.php) boots a minimal Symfony FrameworkBundle or
Laravel Foundation application per interpreter. Both have a fast JSON
route and a route that gets data from HTTP and MariaDB. Only the explicit
lookup before kernel entry can yield. A guard checks for overlapping
kernel calls. The controller reads the result from the framework request.
The worker invokes termination hooks and resets Symfony services or
clears Laravel scoped instances and facade resolutions. These checks do
not cover an application that suspends inside shared middleware.

## Multiple workers

Set `pool.children` and `pool.amphp_concurrency` in the same TOML file.
Four workers with five slots each can execute four PHP handlers at the same
time and hold 20 requests in flight. The pool reserves reply capacity for
the product of those settings. Each thread owns its PHP data, handles and
connection pools. All threads share one process. If a worker exits unexpectedly
the server stops, closes the queue and waits for the remaining workers before
shutting down PHP.

Use the same PHP build and framework fixtures as above. The
[multi-worker report](../../../docs/rc2-multi.md) includes the
[raw runs](../../../bench/results/2026-12-16-rc2-multi.csv).

~~~sh
bash experiments/rc2/async/run.sh python3 -B experiments/rc2/async/check_multi.py
SERVER_CPUS=0-3 CLIENT_CPUS=8-15 DB_CPUS=6-7 bash experiments/rc2/async/run.sh \
  taskset -c 4-5 python3 -B experiments/rc2/async/bench_kernels.py --multi > target/rc2-multi.csv
~~~

The multi-worker benchmark uses 96 HTTP connections and reports the measured
peak number of HTTP calls and per-worker high-water mark. The minimum and
maximum served counts include readiness checks, warmup and timed traffic.
Only timed traffic contributes to requests per second.

## Request-cycle, process workers, in-process workers and AMPHP

The [RC2 throughput report](../../../docs/rc2-modes.md) uses the same
framework dependencies and image as the multi-worker test above. Run
from the repository root. Adjust CPU affinity to your hardware.

~~~sh
export SERVER_CPUS=0-3 CLIENT_CPUS=8-15 DB_CPUS=6-7
bash experiments/rc2/async/run.sh taskset -c 4-5 \
  python3 -B experiments/rc2/async/bench_modes.py --check
bash experiments/rc2/async/run.sh taskset -c 4-5 \
  python3 -B experiments/rc2/async/bench_modes.py > target/web-modes.csv
~~~

The first command checks boot IDs and 24 distinct POSTs per configuration.
The second records 72 samples. With four PHP workers, the ordinary modes
allow one request per worker. The AMPHP driver uses one, five or twenty slots
per worker. Request-cycle uses CGI input and rebuilds the kernel and clients in
[cycle.php](cycle.php). Resident configurations use the native request format
with [worker.php](worker.php). Only the explicit pre-dispatch I/O may overlap.

The separate Magento fixture uses a private storefront and database.
The public [99-row CSV](../../../bench/results/2026-12-16-rc2-modes.csv)
includes its 27 samples. To combine both datasets locally, run
`python3 -B experiments/rc2/async/export_modes.py target/web-modes.csv "$STORE_LOG" > target/modes.csv`.
The exporter requires a passed storefront run bracketed by two disabled
`full_page` checks. It copies only timing and count fields from the private log.
Keep that log and the shop outside the repository. The website serves an
identical copy of the exported CSV at `/benchmarks/modes.csv`.

## Limits

This is a local experiment. Never serve production traffic with this binary.
Handlers on one worker share PHP globals, static properties and output buffers.
A blocking call stalls that worker. Some extension state is process-wide.
A fatal engine error can stop all workers.
The HTTP client disables redirects and retries and has 500 ms connection and
transfer timeouts. The database statement deadline comes from the disposable
MariaDB server. It does not bound connection establishment or pool waits.
A disconnected HTTP caller does not cancel an in-progress SQL operation.
No transaction or session isolation guarantees follow from these tests.
