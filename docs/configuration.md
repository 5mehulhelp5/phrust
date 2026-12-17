# Configuration

Configure the server in `phrust.toml`. Command-line flags override corresponding
file settings. Unknown Phrust configuration keys fail validation. The optional
[shared cache and session store](shared-store.md) uses a `[store]` table.
Omit it to keep PHP's existing session backend and disable shared storage.
See the [section-by-section reference](https://phrust.dev/docs/configuration)
for all keys, default values and examples, including routed pools and their
environment variables.

```bash
phrust serve --config /etc/phrust.toml
phrust serve --config /etc/phrust.toml --children 32   # flag wins
```

## A complete file

```toml
[server]
listen = "0.0.0.0:8080"
request_timeout = 60
shutdown_grace = 30

[php]
# Serve a document root, or a single handler script. One or the other.
docroot = "/srv/app/public"
index   = "index.php"
# handler = "/srv/app/index.php"

# For worker mode, set pool.mode to "worker" and enable this line.
# worker = "/srv/app/public/phrust-worker.php"

# For fork-per-request only. Boot scripts must leave sockets closed.
# boot = "/srv/app/phrust-boot.php"

# Optional primary PHP file, relative to phrust.toml.
# ini_file = "php.ini"

[php.directives]
memory_limit = "512M"
"opcache.enable" = true

[routing]
discover     = true
static_files = true

[pool]
children = 16
mode     = "request-cycle"

# Optional with mode = "worker" and a ZTS build.
# in_process = true
# Optional with an RC2-compatible worker script. Default is "cgi".
# request_format = "native"

# Optional. Unset, it follows the model: never recycle under "worker",
# once under "fork-per-request".
# requests_per_child = 500
# Optional soft PHP heap threshold in worker mode.
# recycle_memory_mib = 256
```

Minimal is two lines:

```toml
[php]
docroot = "/srv/app/public"
```

## PHP startup configuration

Use `[php.directives]` for named settings, `php.ini_file` to select a main
PHP configuration file, or both. The existing `php.ini` string continues to
accept raw PHP INI syntax. All three are optional.

```toml
[php]
docroot = "/srv/app/public"
ini_file = "config/production.ini"
ini = """
; Raw INI supports PHP constants and expressions.
error_reporting = E_ALL & ~E_DEPRECATED
"""

[php.directives]
memory_limit = "512M"
upload_max_filesize = "32M"
post_max_size = "40M"
"opcache.enable" = true
"opcache.memory_consumption" = 256
"session.gc_maxlifetime" = 7200
```

**Quote directive names that contain dots.** TOML interprets an unquoted
`opcache.enable` as a nested table. Put `ini_file`, `ini`, `worker` and
the other server settings in `[php]` before opening `[php.directives]`.

A relative `ini_file` is resolved from the directory containing `phrust.toml`.
The command-line flag `--php-ini` takes precedence over that path. Relative
command-line paths use the directory where you run the command.

```bash
phrust serve --config /etc/phrust/phrust.toml --php-ini /etc/phrust/staging.ini
```

Phrust checks the selected file is readable and is a regular file before
starting workers. PHP loads it as its primary file, so
`php_ini_loaded_file()` returns its actual path. When no file is specified,
PHP uses its [usual discovery rules](https://www.php.net/manual/en/configuration.file.php),
including `PHPRC`.

### Precedence

For ordinary settings, later entries in this list win.

1. PHP loads the main file selected by the flag, TOML or PHP discovery.
2. PHP reads additional INI files using `PHP_INI_SCAN_DIR` or the scan
   directory compiled into PHP. Use `php_ini_scanned_files()` to list them.
3. Phrust applies its embedded defaults, including `display_errors=0`,
   `log_errors=1`, `max_execution_time=0`, `output_buffering=0`,
   `implicit_flush=1`, `register_argc_argv=0` and `auto_globals_jit=0`.
4. PHP parses the raw `ini` string from `[php]`. Use `;` for comments inside it.
5. The values in `[php.directives]` follow the raw string in key order.

The settings apply to every pool, including route and fallback pools.
Restart Phrust to pick up changes. These settings are prepared at startup
and reused across requests. At request time, [`.user.ini`](#userini) and PHP
code can still change directives that PHP permits at those stages.

The default `auto_globals_jit=0` builds PHP's superglobals together. With
`auto_globals_jit=1`, warm workers explicitly initialize `$_SERVER`, `$_ENV`
and `$_REQUEST` for each call because the handler was compiled at boot.
PHP's `variables_order` and `request_order` still control their contents.

### Typed values

| TOML value | PHP startup value |
|---|---|
| `true` or `false` | `1` or `0` |
| Integer or finite float | Decimal number |
| Single-line string | Literal text with quotes, backslashes and dollar signs preserved |
| Empty string | An explicit empty value |

Use strings for quantities such as `"512M"`. Use the raw `ini` block or an
external file when you need repeated directives, INI expressions, constants
or environment expansion. A literal string such as `"off"` stays a string
in the INI parser. PHP then applies the receiving directive's own rules.

Phrust rejects invalid key syntax, nested tables, arrays, dates, non-finite
numbers, line breaks and NUL bytes in typed values. During startup Phrust
also checks the selected primary file, the scanned `.ini` files and the
combined inline settings with Zend's parser. A syntax error such as
`precision=)` fails startup even when PHP accepts earlier lines. Scanned
files are checked directly because PHP can omit invalid files from its
loaded-file list. Deploy immutable configuration and restart to apply changes.

Syntax validation allows custom keys and extension-specific settings.
The linked PHP build and its loaded extensions determine which directives exist and what values
they accept. Check `ini_get('memory_limit')` or another setting in the
served application to confirm its effective value.

## `[routing]` — the one worth thinking about

The server resolves the configured document root to an absolute path at
startup. If your deployment switches the root symlink to a new release,
restart Phrust so the worker and the public scripts use the same release.

With a document root, the selected public script determines `SCRIPT_FILENAME`,
`DOCUMENT_ROOT` and the directories searched for `.user.ini`. A worker can
boot from a different directory. Its own `__FILE__` still identifies that
bootstrap script.

### `discover`

Whether a request path is looked up in the document root.

**`true`** — the path is resolved against the filesystem. An existing file is
served; an existing `.php` file runs; anything else falls through to the front
controller with `PATH_INFO` set.

Magento needs this. `pub/static.php` and `pub/get.php` are real entry points,
not routes through `index.php`, and turning discovery off makes them
unreachable.

**`false`** — nothing is probed. Every request runs the front controller,
whatever the path.

Symfony and Sylius want this. It is one fewer filesystem lookup per request, and
no file in the document root is reachable except through the application — the
smallest surface you can give a single-front-controller app.

| | `discover = true` | `discover = false` |
|---|---|---|
| `/` | front controller | front controller |
| `/wp-admin/index.php` | that script runs | front controller, `PATH_INFO=/wp-admin/index.php` |
| `/assets/app.css` | served as a file | front controller |
| `/blog/hello` | front controller, `PATH_INFO=/blog/hello` | front controller, `PATH_INFO=/blog/hello` |
| `/../Cargo.toml` | **404** | **404** |
| `/.env` | **404** | **404** |

The refusals in the last two rows are pure string checks costing no filesystem
access, so they apply in both modes. A traversal attempt never reaches your
application as `PATH_INFO`.

### `static_files`

Only consulted when `discover` is on. Turn it off when a CDN or reverse proxy
already serves assets: a request for a real file then falls through to the
application instead of being served here, while secondary entry points still
resolve.

### `[[routing.fallback]]`

Directories where a missing file is generated by a script rather than being a
404. Zero or more tables:

```toml
[[routing.fallback]]
prefix        = "/static/"     # URL prefix, both slashes
script        = "static.php"   # relative to the document root
query         = "resource"     # the path arrives as ?resource=...
strip_version = true           # drop a leading "version.../" segment
```

Inside `prefix`, phrust serves the file if it exists and otherwise runs `script`
— it never falls through to the front controller, which would answer a request
for a stylesheet with an HTML error page.

Magento is the motivating case and states the rules in its own
`pub/static/.htaccess`: strip the deployment version a signed URL carries, serve
the file, else hand the path to `static.php`. Its media directory works the same
way through `get.php`, which reads the request URI and so needs no `query`.

`strip_version` exists because Magento signs asset URLs with a deployment
version — `/static/version1787286318/…` — so they can be cached forever and
busted on deploy. That segment is not part of the path on disk, and without
stripping it every asset 404s.

A fallback directory is not an exemption from the document root: the same
traversal, symlink and dotfile refusals apply, and there is a test for each.
The symlink half of that was a claim before it was true — the fallback path
resolved the file without asking the filesystem where it actually led, so a
symlink planted inside the prefix was followed out of the document root. That
matters more here than anywhere else, because a fallback directory is exactly
where the application is allowed to write: on Magento, the store owns
`pub/media`.

The path handed to `script` is escaped where it has to be. It reaches PHP
percent-encoded exactly as the client sent it, decoded once by `$_GET`, with
the characters that are structural in a query string — `&`, `=`, `+`, `#`, `;`
— escaped so the value stays a single parameter. Without that, a request for
`/static/a.css&resource=/etc/passwd` wrote a second `resource=` that PHP's
last-one-wins parsing preferred, and the generator read a path the client
chose rather than the one it was asked for.

### `no_execute`

```toml
[routing]
no_execute = ["/media", "/static"]     # Magento
# no_execute = ["/wp-content/uploads"] # WordPress
```

Directories, relative to the document root, where a `.php` file must never be
executed.

Every `.php` under a document root is executable. That is the same rule php-fpm
follows, and it is why Apache deployments ship a `.htaccess` turning the engine
off in the directories the application writes to — Magento's `pub/media`,
WordPress's `wp-content/uploads`. **phrust cannot read those files**, because
dotfiles are invisible to it by design, so the protection has to be named here.
Without it, any upload that lands a `.php` in a writable directory is remote
code execution.

`phrust init` writes this for Magento and WordPress. A hand-written
configuration for an application that accepts uploads needs it too.

Matching is on a directory boundary against the script's own path under the
document root — so `/media` covers `/media/x.php` and not `/mediaxyz/x.php`,
and it holds however the file was addressed. Write it with or without either
slash: `/media`, `media/` and `media` all mean the same directory, because a
security setting that quietly does nothing over a missing slash is the worst
way for one to fail. A matching path is refused with 404
rather than served as a static file, which would hand out the source instead of
running it.

The rule applies in the master and inside a child serving its own socket, like
every other resolution rule: the boundary does not depend on which of them
answered.

### `.user.ini`

phrust reads `.user.ini` from the document root down to the script's own
directory, as php-fpm does. A closer file overrides one above it, and a setting
it does not mention is inherited. The settings take effect before PHP parses
query strings, form fields and cookies.

Magento ships one in `pub/` setting `memory_limit` and `max_execution_time`.
Until this existed those were silently ignored, so a store's own limits did not
apply. Note **FrankenPHP does not read it either** — measured on the same store,
it reports the ini's `memory_limit` where php-fpm reports the store's.

PHP's own parser and activator do the work, so which directives may be changed
at this stage is PHP's decision rather than phrust's.

Warm workers remember the value each directive had before the first
`.user.ini` in the directory chain changed it. For example, if PHP starts
at `192M`, the worker sets `memory_limit` to `170M` at boot and a directory
sets it to `160M`, the next request outside that directory gets `170M`.
Changes made with `ini_set()` to unrelated settings can persist across calls.

**No caching yet.** PHP caches these files for `user_ini.cache_ttl` seconds;
phrust re-reads them per request, which is a `stat` and a small read on the hot
path. Set `user_ini.filename=` (empty) to turn the feature off entirely if that
cost matters more than the compatibility.

## Request limits

`server.request_timeout` (also `--request-timeout`) defaults to 60 seconds
and must be positive. The Linux child watchdog measures elapsed time including
blocked I/O in process-isolated pools. On expiry the kernel kills that child. The master usually returns
502, and direct mode closes the socket. The zygote replaces the child.
The server never retries the request. An application may already have committed
changes. Set this above legitimate request durations including cleanup.

PHP's `max_execution_time` applies independently. In `fork-per-request`
mode the zygote pauses PHP's timer after bootstrap. Each child starts a
fresh execution timer using the effective PHP settings for that script,
including any `.user.ini` overrides. Idle time between requests on a reused
child does not count towards the next script's limit.

With `pool.in_process = true`, the timeout starts when a PHP thread claims
the request from the [shared queue](worker-mode.md#in-process-workers).
The server returns 504 on timeout. A monitor checks the monotonic deadline
every 10 ms and asks Zend to interrupt the worker. At the next VM interrupt
point the worker aborts the request and boots a fresh interpreter. A native
call may block the thread beyond the deadline. If every live thread is
overdue, `/ready` returns 503. After 30 seconds with all workers overdue the
server exits with failure. Configure a service manager to restart it. A
single blocked thread in a healthy pool still reduces capacity. Alert on
`phrust_pool_overdue`.

The master accepts up to 1,024 concurrent HTTP connections. Request headers
have 10 seconds, dynamic bodies 30 seconds, and admission to a child 10
seconds. A stalled upload returns 408. An oversized upload returns 413.
A full upload budget or expired queue wait returns 503. If the IPC exchange
itself exceeds the watchdog time plus five seconds, the master returns 504.

PHP input and buffered output each have a 32 MiB limit. Response headers are
limited to 256 KiB and 1,024 entries. Exceeding an output limit discards the
response and retires the child. PHP `flush()` cannot stream through this
buffer. Serve larger downloads as static files, which stream in both modes.

## Stopping

```toml
[server]
shutdown_grace = 30   # seconds
```

On `SIGTERM` or `SIGINT` the master stops accepting, marks readiness false,
and drains active connections including uploads, pending PHP work and response
writes. Idle keep-alive connections close. A zero grace period drops work in
flight. Direct mode always stops immediately.

**The bound is the point.** An unbounded grace period does not end: the process
releases its listener, drains most of the way, and then waits on a couple of
long-lived connections for as long as they live. Nothing notices, because the
port is already free and the replacement started cleanly — so the dead
processes accumulate, each holding a full copy of the application, until the
host runs out of memory and a healthy cluster starts answering 503.

If the grace expires with requests still running, phrust logs how many it
abandoned and how long it allowed, because those are the two numbers that decide
whether to raise the grace or fix the slow path.

Set it above your slowest legitimate request and below your deployment's
patience. A long-running admin operation and a resident storefront want
different values; if both live behind one phrust, the larger one wins and a
deploy can cut the admin job short.

## Health and metrics

```toml
[server]
listen        = "0.0.0.0:8080"
status_listen = "127.0.0.1:9090"
```

Three endpoints on a **separate listener**:

| | |
|---|---|
| `/health` | the master is answering. Liveness, and it claims nothing more. |
| `/ready` | Each pool has a live worker within its deadline and the master is accepting traffic. Saturation alone keeps readiness green. |
| `/metrics` | Prometheus text format. |

`phrust_pool_live` counts children that have reached the request loop.
Compare it with configured capacity in `phrust_pool_children`. The supervisor
stops the service if a required pool has no live child for 120 seconds.

Compare `phrust_pool_busy` against `phrust_pool_children`.
Equal values mean the pool is saturated. Check `phrust_pool_queued` to see
whether additional requests are waiting. Each pool is labelled so the
default, fallback and route pools can be monitored separately.

`phrust_zygote_restarts_total` above zero means the application crashed and was
replaced. That is worth an alert rather than a dashboard. It is labelled per
pool like the others, and the unlabelled series is the **sum** across every
zygote, so an alert on it fires whichever pool's application is crashing.

Startup fails if Phrust cannot bind the configured status address. The
status listener allows 128 connections and 10 seconds for request headers.
Keep it on a private interface.

Each new dispatch metric has a `pool` label. Use the actual queue gauge to
distinguish saturation from waiting requests.

| Metric | What to watch |
|---|---|
| `phrust_pool_queued` | Requests waiting for worker pickup or output space |
| `phrust_pool_overdue` | ZTS workers that crossed a deadline and have yet to finish |
| `phrust_queue_rejections_total` | Work refused before pickup, including queue timeouts |
| `phrust_worker_timeouts_total` | HTTP dispatches that reached the response deadline |
| `phrust_dispatch_seconds` | Histogram from entering the pool through response or failure, including queue time |

Dispatch metrics exclude static files, client uploads, interrupted HTTP
waits and direct mode. A process killed by the kernel can appear as an
exchange failure before the master's own deadline. See [store
metrics](shared-store.md#capacity-and-expiration) for table usage.

### Why a separate listener rather than a path

Two reasons, and the second is the expensive one.

An application owns its URL space, and a server that claims `/metrics` will
eventually collide with an application that means something else by it.

And serving status on the main listener means restricting it, which is usually
done by path — which takes a cluster down in one step. Every replica serves the
same paths, so blocking `/metrics` outright makes the load balancer's health
check start returning 404, every upstream is marked unhealthy, and the balancer
answers 503 with healthy replicas behind it.

**It is not authenticated.** Bind it to an address only the operator can reach.
A status endpoint that needs credentials is one that ends up scraped with
credentials in a config file.

## `[pool]`

### `request_format`

The RC2 worker pool accepts `"cgi"` (default) or `"native"`. The CLI
option `--request-format cgi|native` overrides the pool default. An explicit
`[[pool.route]]` value wins for that route. Restart to apply a change.

```toml
[php]
docroot = "/srv/app/public"
worker = "/srv/app/public/phrust-worker.php"

[pool]
mode = "worker"
request_format = "native"

[[pool.route]]
prefix = "/legacy"
worker = "/srv/legacy/worker.php"
request_format = "cgi"
```

With native input, `phrust_handle_request()` passes one `Phrust\Request`
to the callback and PHP gets a minimal `$_SERVER`. With CGI input the
callback receives no arguments and the full CGI environment is built.
Use an optional argument to support both. See the [worker example](native-request.md).
`PHRUST_REQUEST_FORMAT` exposes the configured format to PHP.

Native format requires worker mode and a worker script. It works with
process workers, direct workers, preboot and in-process ZTS workers.
Route overrides require master dispatch in a process-based worker pool.
Request-cycle fallback pools keep their normal CGI environment.
A script that explicitly calls `phrust_handle_native_request()` always
selects native input, independent of this setting.

### `in_process`

Set `pool.in_process = true` or pass `--in-process` to enable
[in-process workers](worker-mode.md#in-process-workers). The default is
`false`. This requires ZTS PHP, `pool.mode = "worker"` and `php.worker`.
Use one pool. Configuration with `direct`, `preboot`, `php.boot`,
`pool.route` or nonzero `fallback_children` is rejected.

```toml
[php]
docroot = "/srv/app/public"
worker = "/srv/app/public/phrust-worker.php"

[pool]
mode = "worker"
in_process = true
children = 4
requests_per_child = 10000
```

Here `children` counts PHP threads. Each thread recycles its interpreter
after 10,000 requests without restarting HTTP. Leave `requests_per_child`
unset for unlimited use. After the HTTP drain the server allows one more
second for PHP threads to finish shutdown before exiting with an error.

### `amphp` and `amphp_concurrency` (RC2 experiment)

Start with **[AMPHP (Experimental)](amphp.md)** for a runnable two-request
example and the cleanup rules for shared framework services.

`pool.amphp` defaults to `false`. This branch includes an optional driver
for explicitly asynchronous PHP workers. Build with ZTS PHP and
`cargo build --locked --release -p phrust --features amphp`. A regular
build rejects an enabled AMPHP configuration before listening.

The runnable example is `experiments/rc2/async/phrust.toml`. From the
repository root in the ZTS build environment, install the example's PHP
dependencies and start it.

```sh
composer install --working-dir=experiments/rc2/async --no-dev --no-plugins --no-scripts
"${CARGO_TARGET_DIR:-target}/release/phrust" serve --config experiments/rc2/async/phrust.toml
```

```toml
[server]
listen = "127.0.0.1:8181"

[php]
handler = "experiments/rc2/async/demo.php"
worker = "experiments/rc2/async/demo.php"

[pool]
mode = "worker"
in_process = true
request_format = "native"
children = 1
amphp = true
amphp_concurrency = 20
```

Visit `http://127.0.0.1:8181/wait` for a 20 ms timer. The example reports
the selected driver and slot count. Change only `amphp` to `false` and
restart to try the regular worker. The cap can remain in the file. It
defaults to 1 and must be an integer from 1 through 32. The cap alone
never enables concurrency. A slot holds one request until its reply.

With AMPHP enabled, `children` counts PHP worker threads and
`amphp_concurrency` is the maximum number of active requests **per thread**.
For example, the following pool allows 20 simultaneous requests across
four PHP threads. It can replace the pool section above.

```toml
[pool]
mode = "worker"
in_process = true
request_format = "native"
children = 4
amphp = true
amphp_concurrency = 5
```

Each worker has its own application, event loop and client pools. Only
one handler executes PHP at a time in each thread. Setting the cap to 20
with four workers permits up to 80 active requests. In the example
application this could also open up to 80 SQL and 80 HTTP connections.
Check upstream capacity first. See the [multi-worker measurements](rc2-multi.md).

This driver requires a loopback listener and in-process ZTS workers
using native input. All standard in-process restrictions apply. The
experiment also rejects worker recycling, the status listener, shared
store configuration, a custom INI file and overrides of `disable_functions`.
The driver disables PHP session startup and common header and cookie
functions. It has a 64 KiB body and response limit and sends JSON only.

The worker script must implement the asynchronous loop, for example
with the supplied AmpScheduler. Turning the option on cannot convert
ordinary PHP workers or blocking PDO calls. Handlers on the same thread
share globals and application services. Extension state can also be shared.
See the [Symfony and Laravel measurements](rc2-kernels.md) for a stateless
pattern and its limits. Use this branch only for local testing.

### `direct`

Boolean, default off, worker mode only. Each child binds the listening address
with `SO_REUSEPORT` and serves its own connections; the master stays alive to
supervise but handles no requests. About 1.85× on Symfony.

The trade is that `SO_REUSEPORT` balances connections rather than requests: a
long-lived keep-alive connection stays with the child that accepted it, so an
uneven spread of connections is an uneven spread of load.

With the master out of the request path, settings the master would have acted
on per request are disarmed, and phrust warns about each at startup:
`pool.fallback_children` and `pool.route` pools are not started, and a
non-default `server.shutdown_grace` has no drain to run. See
[worker mode](worker-mode.md#direct-mode) and
[deployment](deployment.md#stopping-and-why-the-grace-matters).

### `mode`

How a request is isolated from the next one — really, *what gets torn down*
between them. This is the setting that decides phrust's performance character.

**`worker`** — nothing is torn down. The application boots once and drives the
loop itself through `phrust_handle_request()`; only SAPI state cycles between
requests. The only model that avoids rebuilding your application, and the only
one that can beat php-fpm. Needs a worker script and an application that
tolerates its own state surviving. See [worker mode](worker-mode.md).

**`request-cycle`** (the default) — children persist and each request runs a complete
PHP request cycle: `php_request_startup`, the script, `php_request_shutdown`.
The shutdown destroys everything userland created, so an application that
assumes one request per process works unchanged. This is what php-fpm does, and
it measures **456 req/s on Magento against php-fpm's 437**.

**`fork-per-request`** — the whole process is torn down: a child is forked per request from a zygote holding a
booted application, skipping the bootstrap entirely. Costs about 1 ms per
request in `fork()` and copy-on-write faults, and requires an entry script that
tolerates being the only thing the process ever runs — which rules out Symfony's
`public/index.php` and Magento's `pub/index.php`. Worth it only when the
bootstrap is expensive enough to beat that millisecond.

`php.boot` is accepted only with `fork-per-request`. Worker mode requires `php.worker`.

### `requests_per_child`

How many requests a child serves before exiting. **Leave it unset unless you
have a reason** — it then follows the isolation model:

| `mode` | default | why |
|---|---|---|
| `request-cycle` | `0` | PHP shuts down each request |
| `worker` | `0` — never recycle | matches php-fpm's `pm.max_requests = 0` |
| `fork-per-request` | `1` | serving exactly one request *is* that model |

Setting it to `1` under `worker` rebuilds the application for every request.
Setting it above `1` under
`fork-per-request` reuses a warm child, which requires a re-executable entry
script — almost no framework has one — and phrust warns when you do.

A finite value under `worker` is the useful case: it bounds any leak an
application has, exactly as `pm.max_requests` does for php-fpm.

### `recycle_memory_mib`

This optional positive integer applies to worker mode, including direct
and in-process workers. Phrust samples live Zend heap bytes after request
cleanup. At or above the threshold it sends the response and ends the
worker loop normally. The request count and heap thresholds operate
independently. Set this above the measured warm application footprint
to avoid recycling on every request.

The threshold excludes some native allocations and shared memory. It
does not limit an executing request. Use PHP's `memory_limit` and an
operating system memory budget as well.

### `children`

The concurrency limit: one child serves one request at a time, exactly like a
static php-fpm pool.

In worker mode with the HTTP master, phrust sizes the Tokio runtime at one
thread per eight PHP children, rounding up. It counts the main pool, route
pools and fallback pool together and caps that count at the number of
available CPUs before rounding. For example, four PHP children use one
master runtime thread. The PHP processes still run in parallel.

Set `TOKIO_WORKER_THREADS` in the server environment to override the thread
count. If the master also serves substantial static traffic, benchmark that
traffic together with PHP requests when choosing the setting.
