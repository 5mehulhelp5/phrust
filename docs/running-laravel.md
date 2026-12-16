# Running Laravel on phrust

## Quick start

```bash
cd /srv/my-laravel-app
phrust init .
phrust serve --config phrust.toml
```

That serves your application on `127.0.0.1:8080` in `request-cycle` mode, which
rebuilds the application for every request exactly as php-fpm does. It asks
nothing of your code, so this step always works.

`init` also writes `public/phrust-worker.php` and leaves two commented lines in
`phrust.toml` that switch worker mode on.

## Turning on worker mode

Uncomment both lines:

```toml
[php]
docroot = "/srv/my-laravel-app/public"
index   = "index.php"
worker  = "/srv/my-laravel-app/public/phrust-worker.php"   # ← uncomment

[pool]
mode     = "worker"                                        # ← was "request-cycle"
children = 4
```

Restart. The application container is now built once per child instead of once
per request.

### What it is worth

Laravel 13, four workers each, `ab -n 1000 -c 8` against `/up`, both modes
interleaved on the same machine and warmed first:

| | req/s | containers built per 12 requests |
|---|---|---|
| worker | **8,000 – 8,400** | 4 — one per child |
| request-cycle | 2,640 – 3,020 | 12 |

About **2.8×**. Measure your own with `bench/worker-gain.sh /srv/my-laravel-app /up`.
A route that does real database work will show a smaller ratio, because the
bootstrap you skip is a smaller share of the total.

## The worker script

Use the [RC2 worker](fixtures/laravel/public/phrust-worker.php). Existing
installations must merge these changes into the copied worker script.
A binary upgrade alone leaves that file unchanged.

Laravel rebinds the request on every kernel call. Its session manager also
caches drivers, and a store merges newly loaded session data into existing
attributes. On a reused worker a later guest could inherit a previous
user's identity. This occurred with both CGI and native input on our
Laravel 13.26.1 fixture. The worker now drops those cached drivers and
store bindings after the response, clears resolved authentication guards
and releases scoped instances in a `finally` block. Laravel saves the
session through its own middleware before this cleanup.

The RC2 worker supports `request_format = "native"` under `[pool]` and
the default `"cgi"`. It uses `Request::capture()` in both cases. If you
have custom worker code, review how your services reset before enabling
worker mode. Keep request-cycle mode until you can verify guest and
signed-in requests on the same worker.

## What worker mode asks of your application

Laravel's container is built once and kept. Anything resolved from it that
holds request state now outlives the request unless Laravel itself rebinds it.

Worth checking in your own code:

- **Singletons capturing the request or the authenticated user.** `$this->app->
  singleton(...)` that stores `auth()->user()` at construction resolves once and
  keeps that user for the child's lifetime.
- **Static properties** used as per-request caches.
- **Long-lived database connections.** These survive, which is usually what you
  want, but a connection that dies is now dead for every following request on
  that child until Laravel reconnects.
- **Queued or deferred work** assuming the process exits after the response.

This is the same contract Laravel Octane asks for, and the same class of bug its
documentation warns about. Octane additionally patches framework internals that a
plain worker script cannot, so treat Octane's "things to watch" list as applying
here too.

phrust's tests run a real Laravel install this way and check that two users'
sessions stay separate across 25 interleaved requests, and that logging out is
not stranded in the shared container. They cannot check your services.

## Production notes

**Cache config and routes** before serving:

```bash
php artisan config:cache
php artisan route:cache
```

**Static files are served from the document root.** `/favicon.ico`,
`/robots.txt`, `/build/*` from Vite — phrust serves them directly and never
reaches PHP. Verified for both modes.

**`children` is your concurrency.** Each child serves one request at a time.
Start with the number of cores and measure; each child holds a booted
application, so more children cost memory.

**`exit()` is safe.** It finishes the request and leaves the application booted.

## Checking it is actually working

```bash
for i in $(seq 12); do
  curl -s -D - -o /dev/null http://127.0.0.1:8080/up | grep -i x-phrust-boot
done | sort -u | wc -l
```

The answer must equal your `children` count. If it equals 12, the container is
being rebuilt per request and you are not in worker mode.

## Troubleshooting

| Symptom | Cause |
|---|---|
| Server refuses to start, "worker mode needs a worker script" | `php.worker` is not set in `phrust.toml`. |
| 500 on every request after the first | Something in your container is holding request state. Fall back to `request-cycle` and bisect your singletons. |
| One user sees another's session | Same cause. `request-cycle` is safe while you find it. |
| Config changes have no effect | `config:cache` was run; re-run it, and remember the worker holds the cached config until restarted. |
| Boot id changes every request | Not in worker mode — check `pool.mode`. |
| Changes to code do nothing | Worker mode holds the booted application. Restart phrust after deploying. |

## See also

- [Worker mode](worker-mode.md) — the model itself, and what it asks
- [Configuration](configuration.md) — every option
- [Getting started](getting-started.md) — other frameworks
