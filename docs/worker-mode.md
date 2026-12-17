# Worker mode

The application boots once and then serves requests, like any long-running
service. It is the only one of phrust's three models that does not rebuild your
application on every request — and therefore the only one that can be faster
than php-fpm rather than equal to it.

Regular workers reset PHP session state and clear the previous request's
diagnostic before parsing the next request. `error_get_last()` returns
`null` until the current request records its own error. See
[shared cache and sessions](shared-store.md) for the optional Rust store,
lock behavior and framework integration.

RC2 adds an optional [native request object](native-request.md). By default
the callback still uses the CGI contract below. Existing Laravel workers
should also adopt the [session reset](running-laravel.md#the-worker-script).

**[AMPHP (Experimental)](amphp.md)** uses a separate RC2 scheduler and
disables sessions. The example shows where handlers can pause and how to
keep each request's state separate. The following contract describes regular workers.

## The contract

`phrust_handle_request()` is a real PHP function, registered by phrust's SAPI at
module startup. Control is inverted: your script owns the loop.

```php
<?php
// Everything above the loop runs once per worker boot.
$kernel = require __DIR__ . '/bootstrap.php';

while (phrust_handle_request(static function () use ($kernel): void {
    $kernel->handle(Request::createFromGlobals())->send();
})) {
}
```

Each call blocks until a request arrives, installs its superglobals, invokes
your closure, sends whatever it wrote, and returns `true` — or `false` when the
worker should retire, which ends that instance of the script.

```toml
[php]
worker = "/srv/app/phrust-worker.php"

[pool]
mode     = "worker"
children = 16
```

phrust refuses to start in worker mode without a script, and says which setting
is missing.

## In-process workers

The experimental `--in-process` option runs HTTP and PHP under one PID.
It requires the [thread-safe PHP build](development.md#build-with-thread-safe-php).
After building the ZTS image, try the included worker from the repository root.

```bash
docker run --rm -p 127.0.0.1:8080:8080 \
  -u "$(id -u):$(id -g)" -v "$PWD:/work" phrust-dev-zts \
  target/zts/release/phrust serve --listen 0.0.0.0:8080 \
  --mode worker --in-process --children 4 \
  --handler fixtures/worker-loop/worker.php --worker fixtures/worker-loop/worker.php
```

Repeat `curl http://127.0.0.1:8080/` to see the same PID and different
worker boot IDs. Each of the four dedicated PHP threads boots its own
application and enters the same `phrust_handle_request()` loop. Existing
worker scripts and their application reset hooks still apply.

The [eight-hour RC1 soak](benchmark-history.md#2026-12-14-zts-worker-and-memory-cache-soak)
tested both continuous workers and workers that recycle every 5,000
requests. [Run both configurations](shared-store.md#stability-and-performance-checks)
when checking whether recycling masks memory growth in your application.

The HTTP server handles keep-alive connections, routing, static files and
body budgets. Each PHP thread takes its next request from a shared FIFO.
When work is waiting, the thread starts the next request without waiting
for the HTTP runtime to assign it. When the queue is empty, the thread
sleeps. An idle HTTP connection holds no PHP thread.

The HTTP task reserves response space before joining the queue. At most
`children + 4` requests can hold full reservations across queued work,
active workers and buffered responses. A slow reader continues to use
part of this budget until its response bytes are released.

Admission has a 10-second deadline, including the wait for response
space. If the HTTP task is cancelled before a worker claims its request,
the queue releases that request and its reservation. An expired request
returns 503 and never enters PHP. A worker that claims a request owns it
through completion. Graceful shutdown lets accepted requests finish.
When the grace period expires, the queue discards unclaimed work.

The engine starts once. Each worker attaches its own PHP thread resources,
including request globals and the shim's request strings. On a PHP fatal
error or a configured recycle, Phrust ends the PHP request, closes
persistent resources and boots the script again. PHP 8.4–8.6 keeps
the thread attached until it exits. Extension module globals can outlive
an application restart. See [thread attachment](internals/memory.md#why-thread-attachment-matters). A native crash in PHP or an extension affects the entire
server. Use thread-safe extensions and avoid changing process-wide state
such as the environment from a handler.

PHP's execution timer pauses while `phrust_handle_request()` waits for work.
If the worker uses `set_time_limit(30)`, the next handler starts with the
full 30 seconds even after an idle minute. The configured value persists
until the worker changes it. An idle worker can also leave the loop and
run shutdown code without inheriting an expired timer.

Phrust separately enforces the server's `request_timeout`. On that timeout
the HTTP caller receives 504. A monitor signals Zend's atomic
VM interrupt flag, even when the client has disconnected. Only the owning
thread invokes PHP. At a VM interrupt point the shim leaves the handler,
aborts the outstanding native session and retires the interpreter. Cleanup
unregisters the thread at thread exit before releasing its Zend globals. Existing database
writes, explicit session saves and other side effects can survive a timeout.

Native calls can delay interruption. A thread holds its slot until it
returns. If all live threads are overdue, readiness fails immediately and
the process exits after 30 seconds of continuous unavailability. Run with
a supervisor. For a hard per-request limit or independent crash recovery,
choose process workers. See [request limits](configuration.md#request-limits).

## What it is worth

An application whose bootstrap costs 250 ms, four workers each:

| | req/s | bootstraps over 12 requests |
|---|---|---|
| phrust, worker mode | **31,000 – 55,000** | 4 — one per child |
| nginx + php-fpm | 14.8 | 12 — one per request |

php-fpm's figure is simply the arithmetic: four workers divided by a 250 ms
bootstrap is about 16 requests a second. It cannot do better, because it rebuilds
the application every time.

The fixture deliberately makes bootstrap expensive. The gain depends on how
much work your application can reuse. An [early Magento experiment](benchmark-history.md#2026-08-19--what-worker-mode-would-be-worth-on-magento)
estimated an upper bound by timing a second launch. It did not measure
production throughput.

## Symfony

A working worker script is in
[`docs/fixtures/symfony/public/phrust-worker.php`](fixtures/symfony/public/phrust-worker.php).
Copy it into your application's `public/` and point phrust at it. Three things
in it are Symfony-specific and none of them are obvious:

**Require `autoload.php`, not `autoload_runtime.php`.** The runtime autoloader
*runs* the application — that is exactly what `public/index.php` wants and what a
worker must not have, because the worker owns the loop.

**Reset the container yourself.** Symfony resets stateful services between
requests only under Messenger; for HTTP it relies on the process dying, and it
no longer does. `services_resetter` is public precisely so a long-running
process can call it:

```php
$resetter = $kernel->getContainer()->get('services_resetter');
// ... per request, after $kernel->terminate():
$resetter->reset();
```

Skip it and anything tagged `kernel.reset` — the profiler, the token storage,
the validator's context — carries into the next request.

**Keep a copy of the environment.** phrust rebuilds the superglobals for every
request, so whatever Dotenv wrote into `$_ENV`/`$_SERVER` is gone by the second
one. An application resolving `%env(...)%` lazily would watch its configuration
disappear mid-life. Snapshot `$_ENV` after `bootEnv()` and restore it inside the
loop.

### Measured

`bench/worker-gain.sh <app-root> <path>`, four workers each, `ab -n 1000 -c 8`,
both modes interleaved on the same box and warmed first, `APP_ENV=prod`:

| | worker | request-cycle | gain |
|---|---|---|---|
| Symfony 7.4 | **11,375 – 11,617** req/s | 4,183 – 4,332 | 2.7× |
| Laravel 13 | **7,993 – 8,406** req/s | 2,640 – 3,021 | 2.8× |

Against phrust's own php-fpm-equivalent mode — same binary, same application,
same worker count, so the isolation model is the only variable. Both built 4
kernels across 12 requests under worker mode against 12 under request-cycle.

That this is 3× and not the fixture's 3,000× is the honest shape of the result:
the win is the bootstrap you stop paying, and Symfony's is milliseconds, not the
quarter-second the synthetic fixture spends. Measure your own before assuming
either number.

## exit() ends the request, not the worker

`exit()` and `die()` are ordinary PHP, not error handling: `wp_redirect()` ends
with one, so does `wp_die()`, and so does Symfony's Runtime at the end of every
successful response. In worker mode they must finish the request and leave the
application booted.

This is worth knowing about because it is invisible when it goes wrong. PHP 8
does not bail out on `exit()`; it throws an internal "unwind exit" sentinel that
propagates like an exception. Left uncleared it unwinds the worker's own loop —
but the response has already been sent by then, so the client sees a perfectly
good page. The only symptom is that the application boots again on every
request, and worker mode quietly degrades into something slower than
request-cycle while still looking like it works.

phrust clears the sentinel for a normal `exit()`, so the next request
keeps the same boot ID. An uncaught exception discards partial output,
returns a generic 500 unless an error status was already set, and retires
the worker. The next request receives a fresh child. The tests in
`worker_mode.rs` exercise both paths.

## WordPress: why there is no recipe

phrust ships no WordPress worker script. That is a measured conclusion, not an
omission.

WordPress runs perfectly under `request-cycle` — byte-identical pages, no
changes, nothing asked of it. Under worker mode it returns HTTP 200 with the
correct `<title>` and silently missing stylesheets:

```
request-cycle:  69255 71515 71515 69255 71515   ← stable
worker:         69255 71515 71515 14238 33643   ← degrades per child
```

WordPress records which styles and scripts it has already printed on the
`WP_Styles` and `WP_Scripts` singletons, which live in globals. On the second
request in a process every asset is already "done", so the page comes back
without its CSS. Dropping the registries per request does not fix it either:
that discards what the theme and its blocks registered at boot, and the output
settles at a consistently wrong ~38 kB instead of a progressively wrong one.

Getting it right means re-running WordPress's whole registration phase per
request — which is most of the bootstrap, and therefore most of what worker mode
exists to avoid. For a typical WordPress site the database is the bottleneck
anyway, not the bootstrap.

A worker script that serves subtly broken pages is worse than no worker script,
so there isn't one. `phrust init` says so in the generated `phrust.toml`, with
the reason.

## Magento: why there is no recipe

Magento runs unchanged under `request-cycle` — storefront, customer pages,
correct 404s, nothing asked of it. Under worker mode it does not run at all, and
the way it fails is the reason this is written down.

The first obstacle is the famous one:

```
LocalizedException: Area code is already set
  at App/State.php:132, from App/Http->launch()
```

`State::setAreaCode()` throws on a second call and nothing in Magento clears it —
`State` is not one of the 204 classes implementing `ResetAfterRequestInterface`.
Clearing `_areaCode` by reflection gets past it, and Magento then serves a
complete, correct-looking homepage on every request.

That is where it gets dangerous. The request object is a shared instance in the
object manager, built from the first request's `$_SERVER`. Every later URL is
served the *first* URL's page, with HTTP 200:

| URL | worker mode | request-cycle |
|---|---|---|
| `/` | Home page | Home page |
| `/customer/account/login/` | **Home page** | Customer Login |
| `/no-such-page-xyz` | **Home page, 200** | 404 Not Found |
| `/customer/account/create/` | **Home page** | Create New Customer Account |

Calling `_resetState()` on the request and response — both do implement the
interface — changes the bytes returned but not the routing. That is the point of
the 202: no small subset is enough.

### Correction, 2026-08-21: a worker script *can* do it

An earlier version of this section said Magento's own `Resetter` "is wired into
the object manager's construction rather than registered as a service, so a
worker script cannot reach it", and that a recipe would mean changing how Magento
builds its object manager. Both claims were wrong.

The production `ObjectManager` has no resetter at all — its constructor is
`(FactoryInterface, ConfigInterface, &$sharedInstances)`. `getResetter()` exists
only on `TestFramework\ApplicationStateComparator\ObjectManager`, which extends
the integration-test object manager and is unreachable in production.

And a recipe does not need it. Snapshot `_sharedInstances` after boot, when it
holds bootstrap objects and nothing request-shaped, and restore that snapshot
before each request: everything the previous request built is dropped, so the
request object is rebuilt from the current `$_SERVER` rather than reused. Ninety
lines and three reflection handles, with no changes to Magento.

Measured against `request-cycle` over twelve rounds of four URLs, comparing
title, status and byte size: **every URL matched, with no size drift.** The
table above becomes correct — the login page is the login page, and
`/no-such-page-xyz` is a 404. Throughput is about 1.5× `request-cycle`.

### Why it is still not shipped

It leaks about 2 MB per request. Ten consecutive rounds at ~200 req/s, against
`request-cycle` measured the same way:

| | RSS across ten rounds | req/s |
|---|---|---|
| `request-cycle` | 48–366 MB, flat | 135–140, flat |
| worker, container rollback | 11.1–32.8 GB, climbing | 231 falling to 181 |

Dropping phrust's reference to what a request built does not make it garbage:
objects retained from boot still hold references into it. That is exactly what
Magento's `Resetter` and its `WeakMap` exist to solve, and why the test framework
decorates the *factory* to track every instance rather than swapping the shared
array.

So the obstacle is not architectural. It is one named memory problem with a known
shape, and Magento ships the machinery for it in `lib/internal`. The next attempt
is to decorate the production `FactoryInterface` so every instance is registered
with a `Resetter`, then call `_resetState()` between requests.

The experiment is kept in `docs/fixtures/magento/phrust-worker-spike.php`. **It is
not a recipe and must not be pointed at a production store.**

### An application that already solves this runs on phrust unmodified

mcube (qoliber, private) is a resident-worker architecture for Magento built
against FrankenPHP. Its `ResidentObjectManager` extends Magento's own
`App\ObjectManager`, constructs a `Resetter`, and registers **every object the
factory builds** with it — the approach named above as the next attempt — and it
audits the result rather than assuming it: `unreset` counts how many live shared
instances would still hold the last customer's state, and healthy is exactly
zero.

Its coupling to FrankenPHP is two things: the loop function, and a boot guard on
`$_SERVER['FRANKENPHP_WORKER']`. `docs/fixtures/mcube/phrust-worker.php` supplies
both — phrust does not define `frankenphp_handle_request()`, so a plain PHP
function of that name can delegate to `phrust_handle_request()` — and requires
the application's own worker. **Nothing in the application is patched.**

Measured on phrust, one worker, Magento 2.4.9:

| URL | status | bytes | title |
|---|---|---|---|
| `/` | 200 | 111,553 | Home Page |
| `/customer/account/login/` | 200 | 45,006 | Customer Login |
| `/no-such-page-xyz` | **404** | 48,347 | 404 Not Found |
| `/customer/account/create/` | 200 | 49,128 | Create New Customer Account |
| `/` again | 200 | 111,553 | Home Page |

with `x-mcube-unreset: 0` and held memory sitting at its floor rather than
climbing. So Magento worker mode is not blocked by anything in phrust, and the
container-rollback spike above is superseded as an approach — registering
instances with Magento's `Resetter` is what actually holds.

Finding this also found a bug in phrust: see
[telling whether you are in worker mode](#telling-whether-you-are-in-worker-mode).
The marker was set per request but not for the worker's **boot**, which is where
a resident application checks it. The guard saw nothing, refused, and the child
exited — so the zygote respawned it forever while every request hung with
nothing logged.

`magento.rs` pins the property this breaks: different URLs must return different
pages. Any future recipe has to pass that *and* hold memory flat before it can be
believed.

## Telling whether you are in worker mode

`function_exists('phrust_handle_request')` does not answer this. The function is
registered by the extension in every mode, so it exists under `request-cycle`
too — the same trap FrankenPHP has with `frankenphp_handle_request()`.

phrust sets `$_SERVER['PHRUST_WORKER']` to `"1"`, and only in worker mode. An
application that must be resident can refuse to boot otherwise:

```php
if (($_SERVER['PHRUST_WORKER'] ?? null) !== '1') {
    http_response_code(500);
    echo "This application must run under phrust worker mode\n";
    return;
}
```

Calling `phrust_handle_request()` outside worker mode now throws an `Error`
naming the problem. It used to return `false`, which ended the script's loop
before its first iteration: the body never ran, the script fell off its end, and
the client got a **blank 200** with nothing logged. An operator with a worker
script and a misconfigured mode had no thread to pull.

## What it asks of your application

Everything the request touches survives it. That is the trade: phrust stops
resetting your application, so your application has to.

- **Global and static state persists.** A static cache that was correct under
  php-fpm because the process died may now serve one user's data to another.
- **Frameworks resist.** Magento raises `Area code is already set` on a second
  launch in one process. Symfony's `public/index.php` uses `require_once` and
  does nothing the second time. Both need a worker entry point rather than their
  standard front controller.
- **Sessions, output buffers, `setlocale`, the default timezone** — anything the
  application sets and does not reset is now shared with the next request.

This is the same contract FrankenPHP and RoadRunner ask for, and the same reason
neither can run stock Magento in worker mode. It is not a phrust limitation; it
is what "the application stays booted" means.

If you cannot meet it, use `request-cycle` — the default — which behaves exactly
like php-fpm and asks nothing of your code.

## Direct mode

```toml
[pool]
mode   = "worker"
direct = true
```

Every child binds the listening address itself with `SO_REUSEPORT`, and the
master drops out of the request path — it stays running only to keep children
alive. In the [direct-mode experiment](benchmark-history.md#direct-mode-children-accept-their-own-connections),
Symfony throughput reached 1.8× the rate of the process pool with master dispatch.

It applies to worker mode only, because only there does the application do its
own routing. Under the other models the master has to decide which script runs,
so it has to see the request. Setting it anyway logs a warning and changes
nothing.

Direct mode also disarms every setting the master would have acted on per
request, and phrust **warns about each at startup** rather than let a
documented feature silently do nothing: `pool.fallback_children` and
`pool.route` pools are not started — the master could never dispatch to them —
and a non-default `shutdown_grace` has no drain to run. The status listener
still serves: `/health`, `/ready`, children and zygote restarts are as real as
ever, while the per-request counters read zero because the master no longer
sees requests. On `SIGTERM` the master stops the process tree deliberately;
what it cannot do is drain, because the in-flight requests live in the
children, where the master cannot see them. Deploying direct mode gracefully
means draining at the layer that has the connections: take the instance out of
the balancer, wait, then signal.

A child in direct mode does everything the master used to: it applies the same
document-root rules, serves static files without waking PHP, and refuses the same
paths. That is why the resolution logic lives in its own crate — the security
boundary must not depend on which process answered.

### What direct mode costs you, and the bounds on it

Taking the master out of the request path gives up the thing the master was
there for. The design spec argued the master must terminate HTTP precisely
because "a keep-alive connection idle for 60 seconds pins an entire
interpreter", and in direct mode nothing stands between a client and a child any
more. **A connection a child is reading is a worker that is not serving anyone.**
Concurrency equals child count, so the arithmetic is unforgiving: four children
means four unhelpful connections are the whole pool.

A per-read timeout does not fix this, and it is worth being precise about why,
because it looks like it should. A read timeout bounds one `read()`. A client
that sends one byte just inside it resets it and starts again — 16 KB of request
line at one byte every 29 seconds is five days on one child. Slowloris is a
total-time attack, so only a total-time bound ends it.

The bounds a child now enforces, all of them wall-clock from the first byte:

| bound | value | what it stops |
|---|---|---|
| idle keep-alive | 5 s | a parked browser holding a worker between requests |
| request head | 10 s | a request line or header block fed a byte at a time |
| body | 30 s + `length` ÷ 32 KiB/s | a declared body that is never delivered |
| single read | 30 s | a client that connects and says nothing at all |

The body gets its own allowance because a 32 MB upload over a slow link is slow
for an honest reason; it gets about 17 minutes. A request that runs out of time
after it began is answered `408`, so a genuinely slow client learns why rather
than seeing a bare reset. One that never said anything is closed quietly.

**This bounds the exposure; it does not remove it.** N hostile connections can
still occupy N children for up to 10 seconds each, over and over. That is a load
problem rather than a permanent denial of service, which is the difference
between a server that recovers and one that does not — but it is not the same as
being safe. Direct mode is for deployments behind something that buffers
connections. If phrust is the only thing listening on a public address, either
leave `direct = false` and let the master absorb slow clients, or put a reverse
proxy in front of it.

These bounds are pinned by tests in `crates/phrust-zygote/src/direct.rs`,
including two that drip-feed a request and assert the child is released early.

### Where this request ends, and the next begins

The other half of a hand-written parser's job. phrust and whatever proxy sits
in front of it must agree, byte for byte, on where a request ends. Where they
can disagree, the attack is **request smuggling**: the front end sees one
request, the back end sees two, and the second one was written by the client —
past whatever the front end was enforcing.

Ambiguous framing is therefore refused rather than resolved by guessing. A
request is answered `400` (or `411` for an encoding) when it carries:

| | why it is not a preference |
|---|---|
| two `Content-Length` headers with different values | whichever one phrust believes, a front end believing the other leaves the rest of the body on the socket as the next request |
| a `Content-Length` that is not purely digits | Rust's own `parse` accepts `+5`; almost nothing else does, so the two ends would frame differently |
| any `Transfer-Encoding` | phrust decodes none of it, and accepting `identity` while refusing `chunked` only moves the guess |
| whitespace before a header's colon | `Content-Length : 5` is a body length to a parser that trims, and not one to a parser that does not |
| a folded header line (a value continued on a line starting with whitespace) | honouring the fold and ignoring it produce different values for the same bytes |
| a header line with no colon | it was previously skipped, which is safe for what phrust passes on and not safe for framing |

Repeating the same `Content-Length` value is allowed — RFC 7230 §3.3.3 permits
it and there is nothing ambiguous about it — and ordinary whitespace around a
header value is trimmed, because refusing conformant requests is its own bug.
Both are pinned by tests, alongside one that puts a whole request inside
another's body and asserts the smuggled one is never served.

The parser is also driven by generated input — arbitrary bytes and mutated
request shapes — asserting only that it always answers. That is not a
correctness property; it is the one that matters for a child that is a single
blocking thread, where a panic or a hang is a worker that is gone.

## Pre-booting the zygote

```toml
[pool]
mode    = "worker"
preboot = true
```

Worker mode boots the application once per child. Four workers hold four copies
of the container, and a child recycled for isolation pays the whole bootstrap
again — on Magento, about 1.2 seconds of a worker being unavailable, repeatedly.

With `preboot`, the zygote runs the worker script itself. PHP builds the
application and calls `phrust_handle_request()` for the first time, which is
exactly the moment the application is ready and no request state exists yet. The
pool is forked from inside that call, so every child resumes there with the
application already built and shared copy-on-write.

| | plain | preboot |
|---|---|---|
| Σ PSS, 8 workers | 151 MB | **130 MB** |
| per added worker | 12.3 MB | **8.6 MB** |
| recycle every 1000 | 1001 req/s | 1199 req/s |
| recycle every 50 | 317 req/s | **735 req/s** |

The last row is the point. Recycling is a security control — it bounds how many
requests one undetected state leak can reach — and on a server that cannot fork,
tightening it is paid for in bootstraps. Here it costs about half as much.

The memory saving is real and smaller than forking suggests: PHP refcounts every
object header it touches, so a worker dirties shared pages just by reading the
container. At one worker preboot is slightly *worse*, because the zygote holds a
copy nothing shares; it pays from about four workers up.

### What it asks of the worker script

**The same rule a boot script has: do not open a network connection.** Every
child inherits the zygote's open descriptors, so one database or Redis socket
opened above the loop is shared by all of them, and several processes writing
into one connection interleave their bytes — corruption that reads as a database
bug rather than a server bug.

phrust checks this. The zygote snapshots `/proc/self/fd` immediately before the
worker script runs and compares at the fork point — which is the only moment the
question is answerable and still actionable, because the application is built
and nothing has forked yet. If a socket appeared it **refuses to serve**, naming
the descriptor and resolving it against `/proc/net/{tcp,tcp6,unix}` so the
message says what is connected:

```
phrust refusing to serve: the pre-booted worker script left sockets open,
which every forked child would share:
  fd 12: socket:[52418] - TCP 127.0.0.1:6379
```

A refusal exits with `78` (`EX_CONFIG`), and the supervisor treats that as
final rather than restarting — a configuration mistake that restarts forever is
an outage that looks like a crash loop.

`preboot` remains off by default even so. The diagnostic catches a socket left
open; it cannot catch every way an application might assume it is alone in its
process.

## Keeping generated assets out of the worker

```toml
[pool]
mode              = "worker"
children          = 4
fallback_children = 2

[[routing.fallback]]
prefix        = "/static/"
script        = "static.php"
query         = "resource"
strip_version = true
```

A routing fallback generates a file that was not on disk — Magento hands a
missing asset to `static.php`, and missing media to `get.php`. That is
developer-mode work, and it must not run inside a resident worker: it builds
state in a process that never exits, and it is exactly the kind of code nobody
audited for state discipline.

`fallback_children` gives that work its own **request-cycle** pool. The master
already resolves routing, so it knows whether a request reached a script through
the document root or through a fallback, and sends the second kind to children
that tear down after every request. `requests_per_child` is 1 there and not
configurable: a generated asset is precisely the case a fresh process is for.

phrust runs both pools under one master, as two zygotes. It stays one binary and
one port, which is the whole argument for phrust on a Magento host.

Worker mode only. Under the other models the entire pool already tears down
between requests, so there is nothing to protect, and setting it logs a warning.

**It does not work with `pool.direct`.** Direct mode takes the master out of the
request path, and the master is what makes this decision. The two features are
mutually exclusive by construction; direct mode is for deployments whose worker
script does its own routing and needs no fallbacks. Setting both warns at
startup and the fallback pool is not started.

## One worker per area

Each route prefix must be unique. Phrust rejects identical prefixes at
startup so that each configured pool can receive requests and has a unique
metrics label. Nested prefixes are supported. `/rest` matches the bare
path and its descendants, while `/rest/` requires the trailing slash.

```toml
[php]
docroot = "/srv/shop/pub"
worker  = "/srv/shop/pub/storefront.php"   # everything not routed below

[pool]
mode     = "worker"
children = 4

[[pool.route]]
prefix   = "/rest/"
worker   = "/srv/shop/pub/webapi.php"
children = 2
env      = { MCUBE_AREA = "webapi_rest" }

[[pool.route]]
prefix   = "/graphql"
worker   = "/srv/shop/pub/graphql.php"
children = 2
env      = { MCUBE_AREA = "graphql" }
```

Magento binds an area for the life of a worker process, so a deployment needs
one worker per area and a request has to reach the right one. A route names the
prefix, the script, the pool size, and the environment.

**The environment is not decoration.** It is how the application is told which
area it serves, and there is nowhere later to say it: the pool is already booted
by the time a request arrives, and the area is fixed for the process's life.
Routing a path at a worker bound to the wrong area is a 404 with no other
symptom.

Matching is by **longest prefix, on segment boundaries**: `/rest` owns `/rest`
and `/rest/V1/orders` and does not own `/restaurant` — a raw byte-prefix match
would send `/restaurant` to a worker bound to the wrong area, which is the
404-with-no-other-symptom above. A more specific prefix can sit inside a
broader one. Written with its trailing slash, `/rest/` behaves as it does in
nginx: everything under the directory, not the bare `/rest`. A prefix that does
not start with `/` is refused at startup. A generated asset always goes to the
fallback pool, whatever its path, because that decision is about which script
runs rather than which area owns the URL.

Each route is its own zygote under the same master, so this stays one binary on
one port. Worker mode only, and not under `pool.direct` — the master would
never dispatch to the pools, so setting both warns at startup and the pools are
not started.

## Choosing a model

| | app rebuilt per request | needs from the application |
|---|---|---|
| `worker` | no | a worker script, and state discipline |
| `request-cycle` | yes | nothing |
| `fork-per-request` | no, but ~1 ms fork per request | an entry script that runs exactly once |

Worker mode is worth the discipline when the bootstrap is expensive.
Measure yours first: instrument a cold request and see how much of it is
bootstrap rather than work. On Symfony Demo that was 0.64 ms of 9 ms, and worker
mode would save nothing worth having.
