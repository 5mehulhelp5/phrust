# Changelog

## 1.0.1 (2026-12-17)

- Clear stale PHP diagnostics between warm requests, rebuild lazy globals
  and restore bootstrap settings after per-directory overrides.
- Keep existing worker scripts during `phrust init --force` and quote paths
  in generated configuration.
- Add atomic cache insertion for memory, LMDB and TTL-bound Laravel adds.
  Retry failed first opens and reclaim expired LMDB rows under pressure.
- Resolve worker request metadata from the public script and reject duplicate
  route prefixes. Restart after switching a document-root symlink.
- Correct direct HTTP handling for HEAD, 100 Continue and connection closure.
- Reinitialize PHP timers after fork and apply a fresh time limit to active
  work in reused children.
- Keep the experimental AMPHP scheduler alive across idle periods when a PHP
  execution timer is configured.

Update the runtime before the Laravel adapter. Roll back the adapter first.
Both eight-hour tests passed with 112,376,782 requests combined. Throughput
in the longer framework comparisons fell by about 0.25%. See the
[1.0.1 measurements and verification notes](docs/1.0.1.md#release-checks).

## 1.0.0 (2026-12-17)

- Verify the packaged Linux binary in CI with HTTPS installer, rollback,
  Chromium, PHP lifecycle and scheduled cache tests.
- Add the experimental AMPHP scheduler for stateless handlers. Source builds
  can enable it explicitly with `--features amphp`. It is off by default.
- Select CGI or native worker callbacks with `pool.request_format`,
  per-route overrides or `--request-format`. CGI remains the default.
- Add a scoped `Phrust\Request`, an optional [PSR-7 bridge](php/psr7/README.md)
  and updated Symfony and Laravel worker recipes.
- Clear Laravel's cached session drivers, authentication guards and scoped
  instances after a request. Upgrade the copied PHP worker script as well as
  the binary. Earlier scripts could carry attributes into a guest request.
- Pause the PHP execution timer while workers wait for the next request.

## 1.0.0-rc1

### Fixed
- A PHP worker can write a response again after serving a HEAD request.
  Update earlier RC1 installations using the [installation guide](https://phrust.dev/docs#install).

### Added
- Process-isolated workers and experimental in-process workers for ZTS PHP.
- Session cleanup, optional shared memory and LMDB stores, and PHP adapters.
- PHP startup configuration, worker deadlines, recycling and pool metrics.
- [Server-rendered documentation](https://phrust.dev), Linux x86-64 installer,
  configuration reference and worker benchmarks with memory and CPU measurements.
- Dev container (Fedora 44, PHP 8.5 NTS with `php-embedded`, Rust 1.97) and cargo workspace scaffold.
- `phrust-proto` crate stub with a stable protocol version constant.
- `phrust-sys`: embeds the PHP engine through a C shim that owns the SAPI struct
  and every version-sensitive call, so PHP API drift is a build error rather
  than undefined behaviour. Two such drifts were caught this way on PHP 8.5:
  `SAPI_OPTION_NO_HEADERS` no longer exists, and `php_execute_script` now
  returns `bool` rather than `zend_result`.
- `phrust-sys`: script execution with output capture and contained PHP fatals.
- `phrust-php`: safe `Interpreter` and `Request` handles, including
  `Request::leak` — the API that keeps a PHP request open across `fork()`.
- `phrust-proto`: frame codec with property-tested round-trips.
- `phrust-zygote`: boots PHP once and forks children that inherit the warm heap.
  Verified: eight requests across forked children observe a single `boot_id`,
  and a 300ms bootstrap is paid exactly once.
- `phrust-master`: HTTP/1 termination with hyper, dispatching to children.
- `phrust`: `serve` and `zygote` subcommands. The walking skeleton runs
  end to end; see [the demo](docs/demo.md).
- Fixed: relative script paths failed to open, because `php_execute_script()`
  chdirs into the script's own directory before opening it, resolving a
  relative path twice. Paths are now canonicalised before reaching PHP.

### Superglobals and the request contract

- `$_SERVER`, `$_GET`, `$_POST`, `$_COOKIE` and `$_FILES` are built per request
  by PHP's own parsers, from request info the child supplies. phrust never
  parses a query string, cookie header or multipart body itself.
- `header()` and `http_response_code()` reach the client.
- `$_SESSION` works, and a **cross-user session leak was fixed**: a reused child
  never runs ext/session's RSHUTDOWN, so PHP reported "a session is already
  active", ignored the incoming cookie and served the *previous* request's
  session. The shim now closes the session and releases `PS(id)` between
  requests, as ext/session does itself.
- `auto_globals_jit` is forced off. With it on, superglobal callbacks fire at
  compile time, so a cached script kept the first request's superglobals for the
  life of the child.
- `SG(server_context)` is set, without which `sapi_activate()` never creates the
  request-body stream and `$_POST` is silently always empty.
- New `RequestEnd::{Reuse, Final}`: a child's last request runs PHP's full
  shutdown, so sessions are written, destructors run and shutdown functions
  fire. Earlier requests cannot, because request shutdown frees the arena the
  booted application lives in.
- Documented in [the warm request mechanism](docs/internals/warm-request-mechanism.md)
  and [superglobals](docs/internals/superglobals.md).

### Crash resilience

- A PHP fatal now returns **500 carrying PHP's own error message**, not a
  generic 502. The child serves that response and then exits, because engine
  state after a bailout is not trustworthy.
- The master **supervises the zygote** and restarts it if it dies. Previously a
  dead zygote meant every request returned 502 forever.
- Restarting the zygote first kills its process group. Without that, its forked
  children were orphaned and kept a full warm heap each, indefinitely
  (measured: 5 worker processes before a restart, 9 after).
- The zygote and every child carry `PR_SET_PDEATHSIG`, so a `kill -9` of the
  master no longer leaves the whole worker tree running.
- A failing test no longer leaves its server process behind.
- Documented in [the failure model](docs/internals/failure-model.md).

Verified by `crates/phrust/tests/resilience.rs`: killing two children under
concurrent load fails exactly the two requests they were serving and no others.

### Differential testing

- Request variables are now verified against a reference PHP SAPI rather than
  against our own expectations: the same fixture runs through phrust and through
  `php-cgi`, and `$_SERVER`, `$_GET`, `$_POST`, `$_COOKIE` and `$_FILES` are
  diffed. Covers repeated keys, nested array syntax, percent-encoding, `+` as
  space, empty values, multi-cookie headers, and multipart uploads with array
  field names. The diff is empty.
- The comparison is itself tested, and the harness carries vacuity guards — one
  of which immediately caught `curl` silently dropping every array parameter
  through URL globbing.
- Documented in [differential testing](docs/internals/differential-testing.md).

### Memory

- Copy-on-write sharing measured at **86.8%** across a zygote and eight
  children holding an ~80 MB application heap, against spec §14.2's 40% kill
  criterion. `crates/phrust/tests/memory.rs` fails the build if it regresses.
- For comparison, eight independent PHP processes booting the same application
  share 14% — libraries and opcache SHM only. Same apparent footprint
  (773 MB vs 772 MB Σ RSS), **6.5× the real cost** (669 MB vs 102 MB Σ PSS).
- **This is a mechanism validation, not an advantage over php-fpm.** On real
  Magento, fpm workers share 64.2% by themselves — Magento's opcache segment is
  large and every worker maps it — and Σ PSS comes out a tie (89 MB fpm against
  80 MB phrust). The fixture reaches 86.8% because its heap is pure PHP objects
  with no opcache contribution. Quote it with 64.2% beside it or not at all.
- Documented in [memory](docs/internals/memory.md), including what erodes
  sharing over a child's lifetime.

### File descriptor hygiene

- The zygote snapshots `/proc/self/fd` either side of the boot script and
  refuses to start if a socket appeared, naming the descriptor and resolving it
  against `/proc/net/{tcp,tcp6,unix}` so the message says *what* is connected.
  Children inherit such a socket, and several processes writing into one
  connection interleave their bytes — corruption that looks like a database bug
  rather than a server bug.
- Files are deliberately not reported: an inherited log file is harmless.
- Added [troubleshooting](docs/troubleshooting.md).

### Browser demo

- Added `fixtures/demo/`: a live dashboard served by phrust, showing the boot id
  holding steady while child pids change, the worker tree's RSS/PSS and
  copy-on-write sharing read straight from `/proc`, a session counter, and forms
  exercising `$_GET`, `$_POST` and file upload. `docker compose run --rm
  --service-ports dev cargo run --release -p phrust -- serve --boot
  fixtures/demo/boot.php --handler fixtures/demo/app.php` then open port 8080.
- Documented a constraint the demo uncovered: a reused child re-executes the
  handler file with PHP's function table still populated, so a top-level
  `function` or `class` in the handler fatals with "Cannot redeclare" from the
  second request. Declarations belong in the boot script. The default
  `requests_per_child=1` is immune, and both halves are now tested.

### Document root

- New `--docroot` and `--index` options: request paths resolve against a
  document root, so secondary entry points (`/wp-admin/index.php`) and static
  assets work, and unknown paths fall through to the front controller with
  `PATH_INFO` set — the `try_files ... /index.php` behaviour frameworks expect.
  `--handler` remains for single-entry-point services.
- Static files are served by the master and never reach PHP. Content types come
  from an allow-list; unknown types are `application/octet-stream`, never
  guessed as `text/html`.
- Resolution is the security boundary and is tested as one: traversal refused on
  the decoded, component-split path (so `%2e%2e%2f` is caught, which string
  matching misses), NUL bytes refused, dotfiles invisible, and symlinks followed
  then checked against the real root.
- Fixed an inconsistency found by the symlink test: a path that existed but
  resolved outside the document root fell through to the front controller
  instead of being refused, while `../` was refused. Both are refused now.
- Documented in [serving applications](docs/serving-applications.md).

### Verified against Symfony

- `crates/phrust/tests/symfony_security.rs` runs a real Symfony 7 application
  with the security bundle: session isolation under concurrency across four
  workers, per-identity authorization (200 / 403 / 302), session fixation, and
  logout. All hold.
- Fixed: **every response was a 500**. Symfony's Runtime calls `exit()` at the
  end of each request and the shim treated any bailout as a fatal, turning a 302
  into a 500. PHP 8.5's `php_execute_script` catches the bailout itself and
  returns `false` either way, so the two are now told apart by
  `PG(last_error_type)`.
- Fixed: **status codes leaked between requests on a reused child**.
  `sapi_activate()` does not reset `http_response_code`, so a redirect stayed in
  place for the next request, and any response not setting a status inherited it.
- phrust now warns at startup when children are reused, because framework front
  controllers are not re-executable and fail *silently* with an empty 200.
- Logs now go to stderr rather than stdout.
- Added [testing real applications](docs/testing-real-applications.md).

### Fixed a per-request memory leak

- A reused child leaked **6.87 kB on every request** — `php_hash_environment()`
  zeroes the six `PG(http_globals)` slots without releasing the superglobal
  arrays already in them, and a warm child never runs the request shutdown that
  would otherwise free the arena. At 100 requests a second that was ~59 GB a
  day. Now 0.00 kB per request, with a test that fails the build above 1 kB.
  The default `requests_per_child = 1` was never affected.

### Routing is configurable

- `Routing { discover, static_files }`: with discovery on, the document root is
  probed so secondary entry points (Magento's `pub/static.php`) and static
  assets work. With it off, every request runs the front controller — what a
  single-front-controller application such as Symfony or Sylius wants, with one
  fewer `stat` per request and nothing else reachable.
- `static_files` can be turned off independently, so a CDN or reverse proxy can
  own assets while secondary entry points still resolve.
- The path refusals (traversal, NUL bytes, dotfiles) are pure string checks and
  apply in both modes: a traversal attempt never arrives at the application as
  `PATH_INFO`.

### Configuration file

- `phrust serve --config phrust.toml`. Every setting has a flag that overrides
  the file; an unknown key or section is an error naming it, rather than a
  silent no-op.
- `[routing] discover` turns document-root discovery on or off — Magento needs
  it on for `pub/static.php`, Symfony and Sylius are better with it off.
  `static_files` is separate, so a CDN can own assets while secondary entry
  points still resolve.
- Documented in [configuration](docs/configuration.md).

### Memory, corrected

The earlier "fixed a per-request memory leak" entry was only half right. What
the fix actually covers, measured with `memory_get_usage()` inside a reused
child:

| request shape | before | after |
|---|---|---|
| plain | 3,687 B | **0 B** |
| 10 headers of 400 B | 9,859 B | **0 B** |
| 30 query parameters | — | 3,504 B (**not fixed**) |
| 30 POST fields | — | 4,669 B (**not fixed**) |
| 20 cookies | — | 2,781 B (**not fixed**) |
| file upload | — | 440 B (**not fixed**) |

The `$_SERVER` half is fixed. A second leak underneath it is not: it is inside
PHP's own heap, it is not the superglobal arrays (deleting them from the symbol
table changes nothing and instrumentation shows nothing then holds them), it is
not `$_REQUEST`, opcache accounts for about 960 B of it, and root cause is not
yet found. All of it is confined to `requests_per_child != 1`.

- **`requests_per_child = 1`, the default, has no leak at all** — verified flat
  across query strings, POST bodies, cookies, headers and uploads over 800
  requests. `the_default_pool_does_not_grow_for_any_request_shape` fails the
  build if that changes.
- `a_reused_child_leaks_when_a_request_carries_parameters` pins the size of the
  remaining leak so a regression is visible.
- The startup warning for reused children now names the leak.
- Fixed the measurement itself: `worker_pids_of()` filters on the master's
  socket path. Matching every phrust zygote on the machine counted other tests'
  servers and produced a convincing 16 kB per request that did not exist.

### Warm boot measured against a real Symfony application

- Added a Symfony warm-boot adapter (`docs/fixtures/symfony-demo/`): a boot
  script that builds the kernel in the zygote, and a front controller that
  handles a request with the kernel it inherited through `fork()`.
- Symfony 8.1 demo runs correctly on it — homepage, login, blog, firewall.
- **It is no faster.** Cold 14/16 ms, warm 14/15 ms. Instrumenting a cold
  request shows why: autoload 0.19 ms, kernel boot 0.64 ms, handle 7.86 ms. The
  bootstrap is 0.6 ms of a 9 ms request, because opcache already caches the
  compiled container and php-fpm gets that too. A standalone `$kernel->boot()`
  measures 18.4 ms only because a fresh CLI process has a cold opcache.
- Recorded honestly in [warm boot](docs/warm-boot.md), including that Magento —
  whose bootstrap executes rather than merely compiles — is the case that has to
  be measured before any claim about warm boot is worth making.
- Found while doing it: a boot script's `$_SERVER`/`$_ENV` entries are wiped by
  the per-request superglobal rebuild, so Dotenv's values vanish and the
  container throws `EnvNotFoundException`. The adapter snapshots and restores
  them; documented as a general constraint.

### Direct mode: bounded in wall-clock time, not just in length

- A child in direct mode enforces **total-time** deadlines, which the previous
  hardening pass did not. It set a 30-second read timeout, and a read timeout
  bounds one `read()`: a client sending one byte just inside it resets it and
  starts again. Sixteen kilobytes of request line at a byte every 29 seconds is
  five days on one child, and four such connections were a four-child pool.
  Two tests now drip-feed a request and assert the child is released early;
  before the fix they measured the child held for the client's full drip and
  released only by the *length* cap, as `414`/`431`.
- Three separate budgets, because they are three different situations. An idle
  kept-alive connection is dropped after **5 s** — a child is one interpreter,
  so a parked browser costs a whole worker. A request head must arrive within
  **10 s** of its first byte. A declared body gets **30 s + length ÷ 32 KiB/s**,
  so a 32 MB upload over a slow link has about 17 minutes and is not mistaken
  for an attack.
- The deadline lives *below* the `BufReader`, in a `TimedStream` that every
  refill passes through. Checking after `read_line` returns cannot work: it
  loops on refills internally, so a drip-fed client never lets the check run.
- A request that runs out of time after it began is answered `408`; one that
  never said anything is closed quietly.
- Fixed: `413`, `414`, `431`, `411` and `408` were all rendered with the reason
  phrase "OK", because `reason()` had no arm for them. A refusal that reads
  `413 OK` tells the client the opposite of what happened. A test now asserts
  every status the parser can refuse with has a phrase.
- Documented in [worker mode](docs/worker-mode.md#what-direct-mode-costs-you-and-the-bounds-on-it),
  including the part the bounds do *not* fix: N hostile connections can still
  occupy N children for 10 s at a time. That is a load problem rather than a
  permanent denial of service, and it is why direct mode belongs behind
  something that buffers connections.

### Design v2, and the measurements that forced it

- Added [design v2](docs/superpowers/specs/2026-08-21-phrust-v2.md), superseding
  v1. Everything in v1 that could be measured has been, and the measurements
  disagreed with the design: the warm-heap zygote that was the whole thesis is
  the slowest way phrust runs anything real, while the modes that win —
  `request-cycle`, and `worker` with `direct` — are barely in v1 at all.
- **Magento is now benchmarked against nginx + php-fpm**, which was missing from
  `bench/magento.sh` entirely. It is the stack a Magento shop actually runs, so
  the previous "30% faster than FrankenPHP" headline was measured against the
  alternative nobody is migrating from. Ten rotated rounds, shared ini,
  identical 108,448-byte pages: **phrust ties nginx + php-fpm** (136.5 against
  136.8 req/s, ranges overlapping) and is ~1.87× ahead of FrankenPHP classic.
- All three servers now read **one shared php.ini**, verified through a probe
  page served by each rather than trusted from an environment variable.
  Previously phrust ran on container defaults and FrankenPHP on its own, so
  every Magento comparison contained an unnoticed tuning difference.
- Investigated and **withdrew** a claim made in the same session: that the tuned
  ini makes FrankenPHP slower (73 req/s against 90 on its own bundled one). A
  controlled bisect — FrankenPHP alone, one directive at a time, each variant
  verified to be serving the real 108,448-byte page — shows no directive matters:
  all five land between 100 and 111 req/s, with the between-variant spread no
  larger than the within-variant spread. The original claim rested on two
  three-way runs against one control run, which is not a controlled test.
- What remains unexplained is the level, not the ini: FrankenPHP measures ~105
  req/s alone and 73–90 inside `bench/magento.sh`, where three servers are
  resident at once. That is an environment effect and applies to whichever server
  is measured, so the phrust-against-php-fpm tie is unaffected — but **no
  absolute number transfers between harnesses**, only ratios within one run.
- Found by the probe: **phrust does not read `.user.ini`.** There is no
  `PHP_INI_PERDIR` handling anywhere in the codebase. Magento ships
  `pub/.user.ini` setting `memory_limit`, `max_execution_time` and
  `session.auto_start`; php-fpm applies it and phrust silently does not. A
  compatibility gap in the project whose stated advantage is compatibility.
- **Retracted** the 2026-08-19 "worker mode reaches parity with php-fpm"
  benchmark. It measured Magento under worker mode, which does not work — every
  URL returns the first URL's page — so it was fast because it was wrong. Its
  own giveaway was in the text: "identical 27,201-byte responses", where the
  homepage is 108,449 bytes. Worker mode was benchmarked before it was verified
  to be correct, and a throughput harness cannot tell you the pages were wrong.

### Magento in worker mode: the documented conclusion was wrong

- `docs/worker-mode.md` said a recipe would mean "changing how Magento builds
  its object manager, not writing a better entry script". Both halves were
  wrong. The production `ObjectManager` has **no resetter at all** — its
  constructor is `(FactoryInterface, ConfigInterface, &$sharedInstances)`, and
  `getResetter()` exists only on a *test-framework* subclass unreachable in
  production.
- A worker script does it in ~90 lines with no Magento changes: snapshot
  `_sharedInstances` after boot, restore it before each request, so the request
  object is rebuilt from the current `$_SERVER` instead of reused.
  **Correctness passes** — twelve rounds over four URLs against `request-cycle`,
  matching title, status and byte size with no drift, at ~1.5× the throughput.
- **It leaks ~2 MB per request** and is therefore not shipped. Ten rounds at
  ~200 req/s took the worker tree from 11.1 GB to 32.8 GB; `request-cycle`
  measured the same way stays between 48 and 366 MB. Dropping our reference to
  what a request built does not make it garbage, because objects retained from
  boot still point into it — which is what Magento's `Resetter` and its
  `WeakMap` exist to solve.
- Kept as `docs/fixtures/magento/phrust-worker-spike.php`, labelled an
  experiment, so the next attempt starts from a known position.

### A worker script can tell which mode it is in

- `$_SERVER['PHRUST_WORKER']` is `"1"` in worker mode and absent everywhere
  else. There was previously no way for a script to know:
  `function_exists('phrust_handle_request')` is true in every mode, because the
  extension registers the function unconditionally — the same trap FrankenPHP
  has with `frankenphp_handle_request()`. Applications that must be resident
  refuse to boot in the wrong mode, and they need something to refuse on.
- Calling `phrust_handle_request()` outside worker mode now **throws** instead
  of returning `false`. Returning false ended the script's loop before its first
  iteration, so the body never ran, the script fell off its end, and the client
  got a **blank 200** with nothing in the log. The Rust side now distinguishes
  "no worker bridge installed" from "this child is retiring", which had been
  collapsed into the same `false`.
- Documented in [worker mode](docs/worker-mode.md#telling-whether-you-are-in-worker-mode).

### The worker marker has to exist before the loop, not only per request

- `$_SERVER['PHRUST_WORKER']` was set when a request arrived, but not for the
  worker script's own boot — which is where a resident application checks it.
  The guard saw nothing, refused, and returned before its loop; the child then
  exited, the zygote respawned it forever, and every request hung with **nothing
  logged anywhere**. `run_worker` now installs the marker into the boot request
  context before executing the script.
- Found by pointing an unmodified mcube resident Magento worker at phrust, which
  is exactly the guard the first implementation failed to satisfy. A fixture that
  refuses at boot the same way now pins it.
- Added `docs/fixtures/mcube/phrust-worker.php`: an adapter that runs an
  application written for FrankenPHP's worker mode on phrust **without patching
  it**, by defining `frankenphp_handle_request()` as a delegate to
  `phrust_handle_request()`. Verified against Magento 2.4.9: different URLs
  return different pages, a missing page 404s, `unreset` is 0 and held memory
  sits at its floor.

### A resident Magento worker, measured

- mcube (qoliber, private), a resident-worker architecture for Magento written
  against FrankenPHP, runs on phrust **unmodified** and is **7.4× nginx +
  php-fpm** on the workload phrust exists for: Magento 2.4.9, production, full
  page cache on, four workers each, six rotated rounds, identical
  111,553-byte pages.

  | | req/s (median) |
  |---|---|
  | phrust, mcube resident worker | **957.5** |
  | nginx + php-fpm | 129.2 |
  | phrust `request-cycle` | 115.1 |

- Full page cache does not close that gap, which is the point: it saves the
  rendering, not the bootstrap, and a per-request model pays the bootstrap
  before it can discover the page was cached.
- `x-mcube-unreset: 0` was checked before any speed number was taken — no live
  shared instance still held the previous request's state.
- This retires the phrust worker spike shipped yesterday. Registering every
  instance with Magento's own `Resetter` is what holds; snapshotting
  `_sharedInstances` is not.
- Recorded with its limits in [benchmark history](docs/benchmark-history.md#2026-08-22--a-resident-magento-worker-and-what-it-is-worth): the harness does
  not pin one ini across servers, it is one warm URL, the spread is wide, and
  `unreset: 0` has been sampled rather than soaked.
- `bench/mcube.sh` runs it against any store via `MCUBE_ROOT`.

### Isolation soaked, and routing now records why it chose a script

- The 7.4× resident-worker result was checked against a soak rather than a
  sample: eight rounds of sustained load across four URLs, one worker.
  `unreset` was **0 on every sample**, tracked instances stable at 306, held
  memory pinned to its floor at 16 MB, and the URL set re-verified *after* each
  load burst — correct-then-degrading is how WordPress failed, and a throughput
  harness cannot see it. `bench/mcube-soak.sh`.
- `Resolution::Script` now carries an `Origin`: `Docroot` for the front
  controller or a directly addressed script, `Fallback` for one produced by a
  routing fallback such as Magento's `static.php`. No behaviour change yet; it
  is what lets the master tell generated-asset work from a front-controller hit
  before it dispatches, which is the first step toward keeping asset generation
  out of a resident worker.

### The same resident application on both servers: a tie

- mcube runs on FrankenPHP and phrust alike, byte-identically (111,553 bytes,
  `unreset: 0` on both), and the two are **level**: FrankenPHP 1132.5 req/s
  against phrust's 1120.9, medians of six rotated rounds, ranges overlapping and
  the lead changing hands three times.
- phrust was on its **slower** path — the master relay, because direct mode
  cannot serve the static/media fallbacks — and still tied.
- This does not contradict the Symfony result, where FrankenPHP is 1.37× ahead
  of direct mode. The deficit is a roughly fixed per-request cost: it decides the
  benchmark when the server is the bottleneck and disappears when the
  application is. Design spec §2's claim that phrust would "not be faster than
  FrankenPHP in worker mode" is amended — it is workload-dependent, not
  directional.
- `bench/mcube-vs-frankenphp.sh`. It aborts rather than reports if either server
  returns under 50,000 bytes, if the two return different sizes, or if either
  reports `unreset` ≠ 0 — a server that leaks the request boundary is merely
  faster at being wrong.

### `pool.preboot`: boot the application in the zygote, fork the pool into it

- Worker mode boots the application once **per child**, so N workers hold N
  copies of the container and a recycled child rebuilds it from scratch —
  measured at 1.1–1.2 s for Magento. With `pool.preboot` the zygote runs the
  worker script itself and forks the pool at the point PHP first asks for a
  request, which is after the application is built and before any request state
  exists. Every child resumes inside that call, sharing the application
  copy-on-write.
- **Recycling gets about twice as cheap**, which is the point. mcube recycles a
  worker every `MCUBE_MAX_REQUESTS` requests to bound how many customers one
  undetected state leak can reach. At twenty times the default isolation
  (recycle every 50): 317 req/s plain against **735 with preboot**, ranges
  disjoint. Retained throughput goes from 32% to 61%.
- Memory: Σ PSS at 8 workers falls from 151 MB to 130 MB, and the marginal cost
  of a worker from 12.3 MB to 8.6 MB. Smaller than forking a warm heap suggests,
  because PHP refcounts every object header it touches and so dirties shared
  pages just by reading the container — v1 spec §15's stated risk, confirmed.
  At one worker preboot is slightly worse; it pays from about four up.
- **Off by default, and not yet safe to recommend.** It subjects a worker script
  to the boot script's no-network-connections rule, and phrust's fd-hygiene
  diagnostic wraps only the boot script — nothing will warn you. Extending it is
  required before this can be a default.
- Also fixed a test that lied about its own name: `every_field_can_be_set`
  covered neither `pool.direct` nor `pool.preboot`.
- Documented in [worker mode](docs/worker-mode.md#pre-booting-the-zygote) and
  [benchmark history](docs/benchmark-history.md#2026-08-22--what-pre-booting-the-zygote-is-worth).

### File-descriptor hygiene covers a pre-booted worker script

- `pool.preboot` subjects a worker script to the boot script's rule — a socket
  opened above the loop is opened once in the zygote and inherited by every
  child, and several processes writing into one connection interleave their
  bytes. The zygote now snapshots `/proc/self/fd` immediately before the worker
  script runs and compares at the fork point, refusing to serve if a socket
  appeared. The report names the descriptor and what it is connected to.
- The snapshot is taken just before the script executes rather than earlier,
  because phrust opens descriptors of its own in between — the cloned listener,
  the bound TCP socket — and those read as the script's otherwise. That was a
  false positive the first implementation produced.
- **A refusal now exits `78` (`EX_CONFIG`) and the supervisor treats it as
  final.** It previously restarted the zygote unconditionally, so a
  deterministic refusal spun forever: the same message repeating while every
  request answered 502. A configuration mistake should not present as a crash
  loop.
- Two refusal tests could hang rather than fail. Both read the server's stderr
  with `read_to_string`, which waits for EOF, while the process was still
  running — so a regression in either refusal would have hung the suite instead
  of failing it. They kill first, then read.

### Mixed isolation: fallback scripts get their own pool

- `pool.fallback_children` runs routing fallback scripts — Magento's
  `static.php` and `get.php` — in a second, **request-cycle** pool, so
  generating a missing asset never happens inside a resident worker holding a
  booted application. Until now isolation was a property of the whole pool, so
  one phrust instance was worker *or* request-cycle and a missing asset reached
  the worker.
- Implemented as two zygotes under one master, which keeps it **one binary and
  one port** — the argument for phrust on a Magento host, and what the
  alternative design (two instances behind a router) would have given away.
  The master already resolves routing, so it knows whether a script was reached
  through the document root or through a fallback: that is what
  `Resolution::Origin` was added for.
- `requests_per_child` is 1 in the fallback pool and not configurable. A
  generated asset is exactly the case a fresh process exists for.
- Worker mode only; setting it under the other models warns, because they
  already tear down between requests. **Mutually exclusive with `pool.direct`**,
  which takes the master out of the request path and so removes the thing that
  makes the decision.
- Documented in [worker mode](docs/worker-mode.md#keeping-generated-assets-out-of-the-worker).

### A soak that runs for hours

- Added `bench/soak.sh`. Everything measured until now runs for minutes, and a
  resident server's failures are not minute-shaped: a leak of a few kilobytes a
  request is invisible for an hour and fatal overnight, and a state leak that
  only appears after a worker has recycled a few hundred times cannot be seen at
  all in a ten-minute run.
- It records a **time series** rather than a summary — throughput, `unreset`,
  tracked instances, PHP-reported memory, the worker tree's Σ PSS from `/proc`,
  and the request counter — so a trend is a fact rather than a recollection.
- It **aborts** the moment isolation or correctness breaks, rather than
  finishing and reporting an average: if `unreset` leaves zero, if the homepage
  changes size or title, if the login page stops differing from the homepage, or
  if a missing page stops returning 404. Correctness is re-checked *after* each
  load slice, because correct-then-degrading is how WordPress failed under
  worker mode — HTTP 200, right title, silently missing stylesheets.

### `[[pool.route]]`: one worker per area, in one process tree

- A URL prefix can now have its own worker pool, with its own script, size and
  **environment**. Magento binds an area for the life of a worker process, so a
  real store needs one per area — storefront, REST, GraphQL, admin — and until
  now that meant one phrust process per area, which gave back the single-binary
  advantage that is the argument for running it.
- The environment carries the area. There is nowhere later to say it: the pool
  is booted before any request arrives, and routing a path at a worker bound to
  the wrong area is a 404 with no other symptom.
- Matching is by longest prefix, so a specific route can sit inside a broader
  one. A generated asset still goes to the fallback pool whatever its path,
  because that decision is about which script runs rather than which area owns
  the URL.
- Each route is its own zygote under the same master, so one binary and one port
  still serves the whole store.
- `spawn_zygote` and `Supervisor` take an environment for this; `Supervisor::new`
  keeps its old signature and `with_env` is the new one.
- Documented in [worker mode](docs/worker-mode.md#one-worker-per-area).

### Health and metrics

- `[server] status_listen` serves `/health`, `/ready` and `/metrics` on its own
  listener. A resident server that cannot report its queue depth cannot be
  operated, and phrust reported nothing at all.
- The metric that matters is `phrust_pool_busy` against `phrust_pool_children`.
  Equal means saturated and requests are waiting for a child — and **nothing
  else can see that**: by the time PHP runs the waiting is over, so a request
  that queued for four seconds looks instantaneous from inside the application.
  Every pool is labelled, so a fallback or route pool saturating is
  distinguishable from the default.
- Also `phrust_requests_total`, `phrust_request_failures_total` and
  `phrust_zygote_restarts_total` — the last above zero means the application
  crashed and was replaced, which is an alert rather than a dashboard.
- A separate listener rather than a path under the application's URL space. An
  application owns its paths, and restricting a status path by source address is
  a documented way to take a cluster down: block it and every replica's health
  check 404s, so the balancer marks all upstreams unhealthy and answers 503 with
  healthy replicas behind it. It is not authenticated — bind it somewhere only
  the operator can reach.

### Graceful shutdown

- `SIGTERM` and `SIGINT` now stop the listener, let in-flight requests finish,
  and exit. Previously the process group was killed outright, so every request
  being served at that moment was dropped — during a deploy, that is every
  customer mid-request.
- Bounded by `[server] shutdown_grace`, 30 seconds by default. **Unbounded is
  the other failure and a worse one**: the process releases its listener, drains
  most of the way, then waits on a few long-lived connections for as long as
  they live. Nothing notices, because the port is free and the replacement
  started cleanly, so drained-but-running processes accumulate — each holding a
  full copy of the application — until a healthy cluster starts answering 503.
- If the grace expires with work outstanding, phrust logs how many requests it
  abandoned and how long it allowed. Those are the two numbers that decide
  whether to raise the grace or fix the slow path.
- The drain is keyed on the pool's own busy count, which the metrics work added:
  a child holds a permit for as long as it is serving, so a pool with no busy
  children has nothing left in flight.

### `.user.ini`, and a `DOCUMENT_ROOT` that was wrong

- phrust now reads `.user.ini` from the document root down to the script's own
  directory, as php-fpm does: a closer file overrides one above it, and a
  setting it does not mention is inherited. Magento ships one setting
  `memory_limit` and `max_execution_time`, and phrust ignored it entirely.
  PHP's own `php_parse_user_ini_file` and `php_ini_activate_config` do the work,
  so what a file may change at this stage is PHP's decision, not phrust's.
- Applied in **both** execution paths. They do not share a request-startup call
  — worker mode cycles the SAPI, request-cycle runs a full PHP request — and
  wiring it into one applied a store's limits under one isolation model and
  silently ignored them under the other.
- **Fixed: `$_SERVER['DOCUMENT_ROOT']` reported the script's own directory**
  rather than the document root. For `/sub/index.php` it named `<root>/sub`.
  Anything reading it got the wrong answer, and the `.user.ini` walk starts
  there, so a nested file was applied without the one above it. Found by the
  inheritance half of the new test.
- Not cached. PHP caches for `user_ini.cache_ttl`; phrust re-reads per request.
  Documented rather than hidden.

### Benchmarks rebuild before they measure

- Every `bench/*.sh` that runs the release binary now builds it first, and
  aborts if it cannot. Two "failures" in this repository were measurements of a
  **stale binary**: an fd-hygiene check present in the source, absent from the
  binary, and therefore absent from the result. A three-hour soak and an
  88-minute one were both re-runs of already-fixed code.
- The fd-hygiene check itself is correct. Against mcube it detects the two Redis
  connections its worker opens at boot and refuses to start — which is the
  designed behaviour, and means **`preboot` cannot be used with a worker script
  that connects at boot**. That is an application constraint, not a phrust bug.

### A deployment guide, and one claim withdrawn

- Added [deployment](docs/deployment.md): what to put in front of phrust, how to
  stop it without dropping requests, what to alert on, how to size it, and the
  constraints worth knowing before committing a site to it. There was no
  document telling an operator how to actually run this.
- It says plainly that **phrust is not the outermost thing on a public
  address** — HTTP/1.1 only, no TLS — and that the orchestrator's kill timeout
  must exceed `shutdown_grace` or the drain is pointless.
- **Shopware and Sylius are no longer claimed.** The v1 spec named them as
  targets; neither has ever been installed, started or measured here. Both are
  Symfony-based, so the Symfony recipe is where anyone trying them should start,
  but "should work" is not a result. phrust makes claims about the four
  applications it runs in CI against real installations: Symfony, Laravel,
  WordPress and Magento.

### Review fixes: metrics that undercounted, and settings direct mode disarmed

- `phrust_request_failures_total` counted only a refused connect. Every other
  way a dispatch can fail — a dead child, an undecodable frame, and above all a
  **PHP fatal**, the canonical case the metric documents — returned early
  without touching the counter. Failures are now counted once at the dispatch
  boundary, whatever the path.
- `phrust_zygote_restarts_total` was wired to the default pool's supervisor
  only, so a route or fallback zygote crash-looping left the alerting counter
  at zero forever. Every supervisor now reports, labelled per pool like the
  other metrics; the unlabelled series is the **sum**, so the documented
  `> 0` alert fires whichever zygote is the one crashing.
- Pool names now pass through Prometheus label escaping. One unescaped quote in
  a route prefix made the whole scrape unparseable, and Prometheus drops the
  entire scrape over one malformed line — a monitoring blackout, not a blemish.
- Route prefixes match on **segment boundaries**: `/rest` no longer captures
  `/restaurant` and sends it to a worker bound to the wrong area, the exact
  "404 with no other symptom" the routing documentation warns about. A prefix
  without a leading `/` is refused at startup. Trailing-slash prefixes behave
  as in nginx.
- `pool.direct` silently disarmed `pool.fallback_children`, `pool.route`,
  `server.shutdown_grace` and the status listener: the pools were spawned but
  the master-side dispatch that feeds them never ran, and `SIGTERM` killed the
  master with default disposition, taking every child down mid-request. Now
  each disarmed setting is **warned about at startup** and the useless pools
  are not started; the status listener serves in direct mode (children,
  restarts, `/health`, `/ready` — the per-request counters read zero because
  the master no longer sees requests); and a stop signal ends the tree
  deliberately instead of by parent-death signal. What direct mode still cannot
  do is drain — in-flight requests live in the children, where the master
  cannot see them — and the startup warning says so.
- Route pools under a non-worker isolation model were warned about as
  "ignoring" but spawned anyway. The warning is now true: the pools are not
  started.
- A pipelined request whose head was served from the connection buffer had its
  **body allowance replaced by the 10-second head budget** — the idle→head
  transition fired on the first underlying socket read, which on such a
  connection happens during the body. A slow legitimate upload behind a
  pipelined POST was cut off with a spurious 408 instead of getting its
  documented `30 s + length ÷ 32 KiB/s`. Pinned by a test that pipelines two
  requests and delivers the second body slowly.

### The docs render as a book

- The Markdown under `docs/` is now also an mdBook: `mdbook build` at the
  repository root renders every guide, the internals pages and the design
  history into `target/book/` as a navigable HTML site. `docs/SUMMARY.md` is
  the table of contents; `book.toml` the configuration. Nothing about the
  Markdown changed — the files stay readable in place and on GitHub, which is
  why mdBook and not a format that owns the source.
- Documented in [development](docs/development.md#the-docs-as-html).

### Ready to be released

- **`LICENSE`.** The workspace has declared `license = "MIT"` since the first
  commit and the README has said MIT since it existed, but the licence text was
  never in the repository — so the one thing a reader needs in order to use any
  of this was the one thing missing.
- **CI.** `.github/workflows/ci.yml` builds the dev image and runs the whole
  suite in it, `--test-threads=1`, on every pull request and every push to
  `main`, plus a second job that builds the book. The documentation has been
  claiming verification in CI; now that claim is true where anyone can check it.
  The pool-growth memory test runs as its own step rather than inside the suite:
  it measures a PSS plateau over 800 requests and a contended back-to-back run
  perturbs it, which has produced a false regression alarm before.
- **`docs/benchmarks.md` opens with what currently stands.** The document is a
  chronological notebook and some of its headlines have been withdrawn by later
  runs — the "30% faster on Magento" became a tie once all three servers shared
  one php.ini — so a reader skimming from the top could quote a number the
  project no longer claims. The summary is dated, links each row to the run and
  its caveats, and says outright that unmodified Magento gains one binary rather
  than requests per second, while the order of magnitude belongs to the resident
  worker architecture that phrust runs unpatched.
- The FrankenPHP comparison in [development](docs/development.md) said phrust
  was 1.2-1.4x behind and recommended taking the master out of the request path.
  That change shipped as `pool.direct`; the paragraph now says so, scopes the
  figure to Symfony and Laravel, and notes that the same comparison on a real
  Magento page is a tie.

### The direct-mode parser refuses ambiguous framing

Hand-written HTTP parsers are where this class of server gets its CVEs, and
phrust's had never been reviewed for the framing question or driven by
generated input. Six ways a client could make phrust and a front-end proxy
disagree about where a request ends — the request-smuggling shape — were
found by reading it, and each one was a request phrust accepted:

- **Two `Content-Length` headers with different values.** The first won; the
  rest of the body stayed on the socket to be read as the next request. This is
  the classic CL.CL desync and the most serious of the six. Repeating the *same*
  value is still allowed, as RFC 7230 §3.3.3 permits.
- **A `Content-Length` that is not purely digits.** `str::parse::<usize>`
  accepts a leading `+`, so `Content-Length: +5` framed a five-byte body here
  and was refused by almost anything else in the path.
- **`Transfer-Encoding` other than chunked.** Chunked was already refused, for
  the right reason; `identity` and everything else was accepted, which only
  moved the guess. phrust decodes none of it, so all of it is refused.
- **Whitespace before a header's colon.** `Content-Length : 5` was trimmed into
  a body length here and is not one to a parser that does not trim.
- **Folded header lines.** The continuation was skipped, so the same bytes meant
  `5` to phrust and `50` to anything honouring the fold.
- **Header lines with no colon** were skipped rather than refused. Skipping is
  safe for what phrust passes on — it never invents a header — and not safe for
  framing.

Ordinary whitespace around a header value is still trimmed, because refusing
conformant requests is its own bug, and that is now pinned by a test too.

Also added: a test that puts a complete request inside another request's body
and asserts the smuggled one is never served, and two property tests that drive
the parser with arbitrary bytes and mutated request shapes. Those assert only
that it always answers — not a correctness property, but the one that matters
for a child that is a single blocking thread, where a panic or a hang is a
worker that is gone.

Only direct mode is affected: with the master in the request path, hyper parses.
Documented in [worker mode](docs/worker-mode.md#where-this-request-ends-and-the-next-begins).

### A security review of the boundary, and five things it found

The routing crate is the security boundary — it decides whether a URL becomes a
file, a script, or a refusal, and both the master and a direct-mode child call
it — and it had never been reviewed as one. Nor had the master's response path.
Each finding below was reproduced by a test that failed first.

- **A symlink inside a fallback directory escaped the document root.** The main
  path asks the filesystem where a path really leads and refuses anything
  outside the root; the fallback path never did, so it returned the file and
  the master read it. That is an arbitrary file read, and a fallback directory
  is the worst place to have one: it is exactly where the application is
  allowed to write, so on Magento the store itself owns `pub/media`. A symlink
  planted there reached `app/etc/env.php` — database password and crypt key —
  through a URL. `docs/configuration.md` claimed this refusal already applied
  and named a test for it; the test covered `../` only.
- **The path handed to a fallback script could carry an injected parameter.**
  It arrives as `resource=<path>`, built by concatenation from the raw URL tail,
  and `&` and `=` are structural in a query string. `/static/a.css&resource=/etc/passwd`
  therefore wrote a second `resource=`, which PHP's last-one-wins parsing
  prefers — so the asset generator read a path the client chose. Those
  characters are now escaped, and the escaping is deliberately narrow: the tail
  is still passed through encoded exactly once, because PHP decodes it once.
- **PHP could frame the master's responses.** Every header the application set
  was copied onto the response, `Content-Length` included, so hyper wrote the
  application's number while framing the body that actually existed. A
  keep-alive client or a proxy then read the remainder as the start of the next
  response — response splitting, against whoever's request came next on that
  connection. A child serving its own socket has always stripped these headers,
  with a comment saying why; the master did not. The two now agree.
- **The master had no header-read timeout.** hyper has a 30-second default and
  drops it silently unless a timer is installed, which phrust never did — so a
  connection that sent half a header block held a task and its buffers
  indefinitely, with nothing above the accept loop capping how many could
  exist. It now enforces ten seconds, the same bound a child calls the request
  head.
- **An over-sized or aborted body was served as an empty one.** A chunked upload
  past the 32 MB ceiling declares no `Content-Length`, so the early refusal
  never fired, and the error path replaced the body with an empty vector and ran
  the request anyway — a truncated checkout arriving as a deliberate one. It is
  refused with `413` now, and the comment that claimed truncation says what
  actually happens.

Also fixed, from the same review: a direct-mode child routed on the whole of an
absolute-form target (`GET http://host/path`, which a server has to accept) and
kept URL fragments, where the master takes the path hyper resolved. One request
could therefore name a different script depending on which of them answered it,
which is the one thing sharing the resolution crate exists to prevent.

Still open from that review, and not fixed here: a static file is read whole
into memory with no ceiling, so a large asset plus concurrency can exhaust the
master; and any `.php` under the document root executes, including one written
into an upload directory, where Apache deployments rely on a `.htaccess` phrust
deliberately cannot see. Both need design rather than a patch.

### A review of the engine and fork paths, and one bug that would have exited a child

The FFI shim and the fork paths had never been reviewed either. The worst thing
it found is a single token.

- **`phrust_handle_request()` used `zend_first_try`, which destroyed PHP's
  bailout address.** Every entry point *called from Rust* must use it, and
  `docs/internals/sapi-lifecycle.md` states that rule with no exceptions. This
  entry point is not called from Rust: it is a PHP function, called by the VM,
  underneath `php_execute_script`'s own `zend_try`. `zend_first_try` expands to
  `EG(bailout)=NULL; zend_try`, so the address `zend_try` saved was `NULL` and
  `zend_end_try` restored `NULL` — the outer bailout address was destroyed by
  the first request and never came back. A later `zend_bailout()` not inside a
  nested `zend_try` would then reach `if (!EG(bailout))` in `_zend_bailout()`,
  print *"Bailed out without a bailout address!"* and call `exit(-1)` — running
  atexit handlers and PHP's module shutdown **inside a forked child**, which is
  exactly what the zygote uses `_exit()` everywhere else to prevent. The window
  is real: superglobals are built before that guard, which is where a request
  that exhausts `memory_limit` bails out. Now `zend_try`, which saves and
  restores whatever the caller had.
- **A comment described protection that was not there.** It said snapshotting
  and restoring the VM stack is what lets the worker loop keep running; there is
  no such code and never was — the `zend_catch` is empty. Worse, the failure
  model documented that a child exits after a PHP fatal, which is true in
  `request-cycle` and `fork-per-request` and false in `worker`, where the child
  keeps serving from an interpreter this project's own documentation calls
  untrustworthy. Both now say what actually happens, including why worker mode
  makes that trade and what bounds it. **The behaviour is unchanged and the
  question is open**: retiring a worker after a fatal costs a full bootstrap,
  so whether to do it is a decision about the application, not the server.

Reported by the same review and **not addressed here**, because each needs a
decision rather than a patch: `.user.ini` directives are activated per request
and never deactivated in a child that is reused without a request shutdown, so
one request to a directory with an `auto_prepend_file` applies it to every
later request that child serves; a
direct-mode child configured with `php.handler` and no docroot runs the handler
and then discards the response for `Connection: close` clients; a single
transient `wait()` or `fork()` failure in the zygote's supervise loop takes the
whole pool down; and the same longjmp that motivates the fix above can unwind
through Rust frames holding a `RefCell` borrow.
- The document-root prefix test for `.user.ini` compared bytes without a path
  boundary, so a root of `/srv/app` also matched a script under `/srv/apple`.
  Routing should never hand it one, but a prefix test that can be wrong about
  which tree a script is in should not be what stands between them.
- **A direct-mode worker with a fixed handler discarded the response for any
  client that asked to close.** With `php.handler` and no document root nothing
  is resolved per request, so the "answered without PHP" path is *every*
  request — and it dropped the connection before running the handler. PHP then
  ran to completion, side effects included, and the response had nowhere to go:
  the client saw a bare EOF. Keep-alive requests were fine, so it presented as
  intermittent. The connection is now closed after the response is written,
  where keep-alive was already being handled.

### The rest of what the reviews found

The five findings the previous entries documented rather than fixed, now fixed.

- **`[routing] no_execute`.** Every `.php` under a document root was executable,
  which is php-fpm's rule too — and the reason Apache deployments ship a
  `.htaccess` turning the engine off in the directories an application writes
  to. phrust cannot read those files, because dotfiles are invisible to it by
  design, so an upload that landed a `.php` in Magento's `pub/media` or
  WordPress's `wp-content/uploads` was remote code execution. Those directories
  can now be named, matching on a directory boundary against the script's own
  path so it holds however the file was addressed, and a match is refused
  rather than served as source. **`phrust init` writes it for Magento and
  WordPress**, because this is a default rather than an advanced setting: an
  operator who never reads the deployment guide should still not be one upload
  away from arbitrary code execution.
- **Static files stream.** `tokio::fs::read` put the whole file in the master's
  memory before sending a byte, with no ceiling and nothing capping concurrency
  above it, so one large asset times however many clients asked for it at once
  was the master's resident size — and `HEAD` was the cheapest way to ask,
  because hyper discards the body only after it has been produced. It is read
  64 kB at a time now, which bounds that to the chunk size per in-flight
  response whatever the file.
- **`.user.ini` directives are put back between requests.** They are applied per
  request and undone by PHP's request shutdown, which a reused child never runs
  — so a directive applied for one directory stayed applied for every later
  request that child served, and one hit on a directory carrying
  `auto_prepend_file` would prepend that script to the whole site. Restored by
  name rather than with `zend_ini_deactivate()`, deliberately: that reverts
  every modified entry, including an `ini_set()` a worker made once at boot,
  which it is entitled to keep.
- **The zygote survives a transient failure.** A single `wait()` returning `-1`
  — `EINTR` included — or one failed `fork()` ended the zygote, and every
  remaining child carries `PR_SET_PDEATHSIG`, so one interrupted syscall killed
  a pool that was serving perfectly well. Both are retried now. A run of
  resident children exiting immediately also backs off instead of re-forking at
  full speed forever, so a worker script that returns before its loop leaves its
  own error visible rather than buried under restarts.
- **A bailout can no longer unwind through Rust frames.** `sapi_activate()` and
  the superglobal build both allocate, so a request that exhausts `memory_limit`
  there calls `zend_error_noreturn()`; unguarded, that `longjmp` ran through the
  Rust frames that called them without running a single destructor. One of those
  frames held a `RefCell` borrow, which would then never be released, and the
  next request would panic inside an `extern "C"` function — an abort rather
  than an error. The activation is guarded on the C side now, and the borrow is
  released before each call into PHP rather than held across it.
- `no_execute` also refuses to serve a `.php` as a *static file* from a fallback
  directory. Magento's `/static/` is both a fallback prefix and a directory the
  deploy writes into, so the two settings meet there — and "PHP in this
  directory is not to be run" is not satisfied by printing the code instead.
