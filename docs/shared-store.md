# Shared cache and sessions

A warm PHP worker serves many requests. The runtime resets PHP session state
between them, even with no shared store configured. A framework must still
reset its own services. See [the request lifecycle](internals/warm-request-mechanism.md).

Use the optional store to share **explicitly selected values** across workers.
It never captures a request, a container, or the PHP heap. A deployment has
one cache and one separate session table. All pools that use the same LMDB
directory share those tables. Use a private directory per application and
environment, outside the document root.

For the Rust and C call paths, see [store internals](internals/shared-store.md).

## Choose a backend

| | Memory | LMDB |
|---|---|---|
| Scope | One Phrust process, across ZTS threads | Workers and processes on one host |
| Survives PHP worker recycling | Yes | Yes |
| Survives server restart | No | Yes, if the directory persists |
| Typical use | Rebuildable values and disposable sessions | Local persistence and process workers |
| Write cost | Table mutex | LMDB write transaction and disk sync |

The store is disabled unless you configure `[store]`. Cache and session
limits apply independently. You can enable the cache and leave your current
PHP session handler in place. Switching handlers starts a new session store.
There is no automatic migration or fallback.

For an in-process server with four workers, add the following settings to
your existing `phrust.toml`. Merge any existing `[php]`, `[php.directives]` and
`[pool]` tables. See [PHP startup configuration](configuration.md#php-startup-configuration)
for how file settings and directives combine.

```toml
[php]
docroot = "/srv/app/public"
worker = "/srv/app/public/phrust-worker.php"

[php.directives]
"session.save_handler" = "phrust"
"session.gc_maxlifetime" = 7200
"session.use_strict_mode" = true

[pool]
mode = "worker"
in_process = true
children = 4

[store]
backend = "memory"
cache_mib = 64
session_mib = 64
lock_timeout_ms = 2000
```

For separate worker processes, use `in_process = false` and replace the
`[store]` section. LMDB also works with in-process workers.

```toml
[store]
backend = "lmdb"
path = "/var/lib/phrust/my-app"
cache_mib = 128
session_mib = 256
lock_timeout_ms = 2000
```

The path must be absolute, writable and on a local filesystem. Phrust creates
the directories with mode 0700 and new database and lock files with mode 0600.
Use a private parent directory. Existing directory permissions are unchanged.
Avoid shared network filesystems and keep map sizes identical across processes.
To change map sizes, stop all users of the directory first. Never remove lock
files, replace the data directories or copy live database files while serving.
For several hosts, keep a networked service such as Redis.

### Capacity and expiration

- Each table defaults to 64 MiB. Memory charges the key and value lengths
  plus 192 bytes per record. Heap capacity, allocator overhead, temporary
  copies and PHP variables are additional. Process RSS can exceed this budget. LMDB uses the specified map size including pages, metadata,
  indexes and copy-on-write space. Near the limit, Phrust checks for 64 KiB
  of working space before accepting a write that reclaims no expired records.
  Cleanup needs room to update both indexes. On small or fragmented maps
  writes can therefore fail before the configured size is reached. Leave
  headroom for transactions and monitor rejected writes.
- The memory backend uses a hash table with a sorted expiration index. LMDB
  stores the expiry and payload together and updates a separate sorted index
  in the same transaction. Expired values are invisible to readers. Each
  normal write can reclaim up to 32 expired records, and a session GC call
  handles up to 256. When a full map blocks a write, Phrust attempts a
  separate cleanup, halving the batch if necessary. After reclaiming entries
  it retries the write once. This still needs space for a small transaction.
  Idle stores can retain expired bytes until later writes.
- By default full tables reject writes. Live entries stay intact. Monitor the server
  log for `phrust store:` errors and check cache return values. Increase
  capacity or remove stale cache data before retrying. Cache clear never
  deletes sessions. A failed native session write fails the response.
- Deadlines use wall-clock time in milliseconds. API TTLs are integer seconds.
  Session TTLs must be positive. Use PHP's `session.gc_maxlifetime` for native
  sessions and Laravel's configured lifetime for its driver.

For a memory cache, set `cache_eviction = "earliest-expiry"` in `[store]`
to reclaim expiring cache keys on pressure. Phrust examines up to 256
deadline entries per write. A replacement preserves the previous value
and its neighbours if space still falls short. Permanent cache entries
and live sessions are exempt. The default `"reject"` works on both backends.
LMDB rejects the eviction setting.

The status listener reports `phrust_store_limit_bytes` per `table`
(`cache` and `sessions`). Memory tables expose `phrust_store_memory_bytes`,
`phrust_store_entries` and `phrust_store_evictions_total`. LMDB exposes
`phrust_store_lmdb_file_bytes` including reusable pages, so the file
length alone cannot predict remaining write capacity. In-process workers
also report `phrust_store_rejected_sets_total` for capacity failures and
`phrust_store_grouped_writes_total` for LMDB sets sharing a commit.
Separate process workers have independent counters that the master
cannot aggregate.

## Session flow

PHP manages session cookies, encoding, ID generation, strict ID validation,
regeneration and abort. The native `phrust` handler stores opaque bytes.
Keep the same cookie, serialization and handler settings across workers.

1. `session_start()` opens the handler. With strict mode, a supplied ID must
   refer to an unexpired entry. A read takes the session lock before loading
   the bytes. A new session starts with an empty value.
2. Application code runs without holding a table mutex or an LMDB transaction.
   Requests for the same ID wait for the lease. Independent IDs can proceed.
   Memory uses per-ID coordination. LMDB uses 4,096 file lock stripes, so
   unrelated IDs occasionally share a lock. A timeout fails the operation.
   Set `lock_timeout_ms` from 1 to 60,000, below the request deadline.
3. `session_write_close()` writes the value and releases the lock. The PHP
   lazy-write callback refreshes the deadline by writing the supplied bytes.
   Use `session_abort()` to discard changes, or `read_and_close` for early
   release on a read. Long-running responses should close as soon as possible.
4. For a warm worker, Phrust flushes any still-active session after output
   handlers run. It releases engine references, the ID, lazy-write snapshot,
   start location and `$_SESSION`. A bootstrap-registered handler remains
   installed. The next request receives its own cookies and session state.
   Ordinary request-cycle shutdown uses PHP's native teardown.

In process mode the master checks the LMDB directory at startup. Each child
opens its own environments on first use after fork. If that first open fails,
the next operation retries it. Do not access the store
from the zygote's boot script or before a preboot worker has forked. Leave
`session.auto_start` off in those modes. Memory mode requires
`pool.in_process = true` so processes cannot silently diverge.

## Cache API

The embedded functions work without Composer. Keys are binary strings of
1–480 bytes and values are binary strings. Zero TTL means no expiry.

```php
if (!phrust_cache_set('homepage', $html, 30)) {
    error_log('Cache write failed');
}
$html = phrust_cache_get('homepage'); // null on miss
$inserted = phrust_cache_add('first-visitor', $visitorId, 60);
$visits = phrust_cache_increment('visits', 1, 60);
phrust_cache_touch('homepage', 60); // atomically update the remaining lifetime
phrust_cache_delete('homepage');
```

`phrust_cache_add` and `Phrust\Cache::add` insert only if the key is missing
or expired. The check and the write share one memory lock or LMDB transaction.
For a live key, the existing value and expiration remain unchanged. The call
returns false on a conflict or a write failure. A stored null counts as present.

Increment is atomic and starts at zero on a miss. Existing counters keep
their original expiration. A non-integer, overflow or unavailable store raises
an error. Reads raise on backend errors. Set returns false on failure, and
delete returns false for a missing key or failure. `phrust_cache_clear()`
clears the **whole cache**, including raw and framework keys.

For typed values, load `php/src/Cache.php` once during bootstrap. The optional
Composer package in `php/` also provides all adapters. For a local checkout
configure a Composer path repository in the application and require the package.

```bash
composer config repositories.phrust-store path /path/to/phrust/php
composer require 'phrust/store:@dev'
```

```php
use Phrust\Cache;

Cache::set('post.42', ['title' => 'Welcome'], 120);
$post = Cache::get('post.42');
$count = Cache::increment('views.42');
$menu = Cache::remember('navigation', 30, fn () => loadMenu());
```

The helper defaults to 300 seconds for set and increment. It reserves
`phrust:v1:` and accepts 1–470 byte keys. It serializes PHP values including
objects and preserves integers as decimals for atomic operations. Use only
trusted writers and compatible classes. Never write arbitrary input as a
serialized record into this namespace. Concurrent misses may run the
`remember` callback more than once. A failed cache fill still returns the
freshly computed value.

## Symfony

With the native handler selected in PHP, use Symfony's native storage and
let PHP choose its save handler in `config/packages/framework.yaml`.

```yaml
framework:
    session:
        handler_id: null
```

Register `Phrust\SimpleCache` as a service for PSR-16. For a PSR-6 consumer
use `new Symfony\Component\Cache\Adapter\Psr16Adapter(new Phrust\SimpleCache())`.
The [PSR-16](https://www.php-fig.org/psr/psr-16/) API treats a null lifetime
as indefinite and a nonpositive explicit lifetime as deletion. Bulk operations
execute one key at a time. Continue resetting the kernel between requests.
See [Symfony session configuration](https://symfony.com/doc/7.4/session.html).

## Laravel

Laravel calls its own session handler directly. Install the Composer package
and register both extensions in a service provider's `boot()` method.

```php
use Illuminate\Support\Facades\Cache;
use Illuminate\Support\Facades\Session;
use Phrust\LaravelSessionHandler;
use Phrust\LaravelStore;

Cache::extend('phrust', fn ($app, $config) => Cache::repository(new LaravelStore()));
Session::extend('phrust', fn ($app) => new LaravelSessionHandler(
    60 * (int) $app['config']['session.lifetime']
));
```

Add `'phrust' => ['driver' => 'phrust']` to `stores` in `config/cache.php`.
Select `CACHE_STORE=phrust` and/or `SESSION_DRIVER=phrust`, rebuild any cached
configuration, and restart the workers. Laravel's driver only requires
`[store]`. It uses a separate session key space from native PHP. A write or
destroy releases the lease, and Phrust releases an outstanding lease when a
request ends early. The adapter implements the cache store contract. Laravel
distributed locks require a different driver.

Pass a positive TTL to Laravel's `Cache::add('key', $value, 60)` to use the
atomic insert. Laravel 13 bypasses the store's add method when the TTL is
omitted. For an indefinite atomic insert use `Phrust\Cache::add('key', $value, 0)`.
Upgrade both the runtime and adapter before using this operation.

The native PHP functions are available inside Phrust. Use a separate CLI
configuration for Artisan, Symfony console commands and queue processes that
run with ordinary PHP. See Laravel's [session](https://laravel.com/docs/13.x/session)
and [cache](https://laravel.com/docs/13.x/cache) extension guides.

## Verify the installation

Run the following checks after building the ZTS binary. The adapter check
uses the disposable apps from `tests/setup-apps.sh`.

```bash
cargo test --locked -p phrust-store
python3 tests/store.py target/zts/release/phrust
python3 tests/store_adapters.py target/zts/release/phrust
```

For a direct comparison, run the same single-worker lifecycle fixture under
FrankenPHP files, Phrust files, Phrust memory and Phrust LMDB. The fixture
checks explicit and implicit close, abort, read-and-close, manual superglobals,
cookie changes, ID rotation and destruction. It also checks a subsequent
request that never starts a session.

```bash
FRANKENPHP=bench/bin/frankenphp python3 tests/session_parity.py target/zts/release/phrust
```

The [storage benchmark](benchmark-history.md#2026-12-13-worker-session-cleanup-and-shared-storage) separates requests that never use the store
from PHP session updates and cache hits. Run `bench/store_bench.py` from the
repository root with a ZTS binary and `oha` installed. Adapt CPU sets to
your host.

```bash
CLIENT=8-19 ROUNDS=3 SECONDS_PER_RUN=5 \
  taskset -c 0-7 python3 bench/store_bench.py target/zts/release/phrust
```

Set `FRANKENPHP` to a local binary to include file sessions under FrankenPHP.
To include extension comparisons, load matching ZTS extensions via
`PHP_INI_SCAN_DIR`, set `PHRUST_BENCH_APCU=1` and point
`PHRUST_BENCH_REDIS_PORT` at a disposable loopback Redis instance. The
benchmark creates a unique Redis key with a one-hour TTL. It writes raw
`oha` results to `OUTPUT` or `target/store-benchmark`.

## Stability and performance checks

CI runs a 20-second smoke test for each worker lifetime. To reproduce the
[eight-hour RC1 soak](benchmark-history.md#2026-12-14-zts-worker-and-memory-cache-soak),
build the release inside the Linux ZTS development image and run these
commands in separate terminals. Specify 86,400 seconds for a full day.

```bash
python3 tests/store_soak.py target/zts/release/phrust 28800 > target/recycling.jsonl
python3 tests/store_soak.py target/zts/release/phrust 28800 --requests-per-child 0 > target/continuous.jsonl
```

Each run has its own server, four in-process PHP threads and eight clients
with distinct native sessions. By default, each PHP worker boots the script
again after 5,000 requests. Setting `--requests-per-child 0` keeps the
same four instances alive so regular recycling cannot hide memory growth.
The test counts worker boots on the first request each instance serves.

A 2 MiB cache forces eviction of expiring keys. A permanent counter must
match the exact number of successful responses. The test checks session
continuity, table budgets, rejected writes, dispatch failures, timeouts
and queue rejections. For long runs, it samples the server every 30
seconds. After the first minute it fails at 16 MiB of additional
anonymous PSS or more than 12 extra open file descriptors. The final
JSON line records `"passed": true` only after the counter checks,
readiness check and graceful shutdown succeed.

Keep the JSON lines and inspect the trend even if the run passes. A small
steady increase can stay below the limit for hours. Repeat the test with
your own application and its extensions before deploying.

For a performance gate, run the store benchmark twice on the same host,
PHP build, CPU assignment and storage device. Use distinct output directories.
The comparison requires at least three measured rounds per workload.
Choose a tolerance appropriate to the runner. This example fails on a
throughput drop greater than 5 percent.

```bash
OUTPUT=target/previous python3 bench/store_bench.py /path/to/previous
OUTPUT=target/candidate python3 bench/store_bench.py target/zts/release/phrust
python3 bench/compare_store.py target/previous target/candidate --max-loss 5
```
