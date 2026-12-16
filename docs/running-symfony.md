# Running Symfony on phrust

## Quick start

```bash
cd /srv/my-symfony-app
phrust init .
phrust serve --config phrust.toml
```

That serves your application on `127.0.0.1:8080` in `request-cycle` mode, which
rebuilds the kernel for every request exactly as php-fpm does. It asks nothing of
your code, so this step always works. Making it fast is the next section.

`init` also writes `public/phrust-worker.php` and leaves two commented lines in
`phrust.toml` that switch worker mode on.

## Turning on worker mode

Uncomment both lines:

```toml
[php]
docroot = "/srv/my-symfony-app/public"
index   = "index.php"
worker  = "/srv/my-symfony-app/public/phrust-worker.php"   # ← uncomment

[pool]
mode     = "worker"                                        # ← was "request-cycle"
children = 4
```

Restart. The kernel is now built once per child instead of once per request.

### Optional native input in RC2

The [RC2 worker](fixtures/symfony/public/phrust-worker.php) accepts either
format. Compare it with an older copy before enabling
`request_format = "native"` under `[pool]`. It adapts server fields before
`Request::createFromGlobals()`, restores the boot environment, and retains
the existing termination and service-reset steps. Restart with
`--request-format cgi` to switch back. See [measurements](native-request.md).

### What it is worth

```bash
bench/worker-gain.sh /srv/my-symfony-app /
```

Symfony 7.4 with `APP_ENV=prod`, four workers each, `ab -n 1000 -c 8`, both modes
interleaved on the same machine and warmed first:

| | req/s | kernels built per 12 requests |
|---|---|---|
| worker | **11,375 – 11,617** | 4 — one per child |
| request-cycle | 4,183 – 4,332 | 12 |

About **2.7×**. Run it against your own application before believing it: the win
is the bootstrap you stop paying, and how big that is depends entirely on what
your bootstrap does. A route doing real database work will show a smaller ratio,
because the bootstrap is then a smaller share of the total.

## The worker script

Three lines in it are Symfony-specific and none of them are obvious.

**It requires `autoload.php`, not `autoload_runtime.php`.** The runtime
autoloader *runs* your application — which is exactly what `public/index.php`
wants, and exactly what a worker must not have, because the worker owns the loop.

**It resets the container itself.**

```php
$resetter = $kernel->getContainer()->get('services_resetter');
// ... per request, after $kernel->terminate():
$resetter->reset();
```

Symfony resets stateful services between requests only under Messenger; for HTTP
it relies on the process dying, and it no longer does. `services_resetter` is a
public service precisely so a long-running process can call it. Without this,
anything tagged `kernel.reset` — the profiler, the token storage, the validator's
context — carries into the next request.

**It keeps a copy of the environment.** phrust rebuilds the superglobals for
every request, so whatever Dotenv wrote into `$_ENV` and `$_SERVER` is gone by
the second one. An application resolving `%env(...)%` lazily would watch its
configuration disappear mid-life. The script snapshots `$_ENV` after `bootEnv()`
and restores it inside the loop.

The `X-Phrust-Boot` and `X-Phrust-Requests` headers it sets are there so you can
see which booted kernel answered. Harmless in production, but there is no reason
to keep them there.

## What worker mode asks of your application

Everything the request touches survives it. That is the trade.

- **Static and global state persists.** A static cache that was safe under
  php-fpm *because the process died* may now serve one user's data to another.
- **Services holding the request, the user, or a database handle** are now shared
  between requests unless they are tagged `kernel.reset`.
- **`setlocale`, the default timezone, `ini_set`** — anything you set and do not
  reset is now set for the next request too.

phrust's own tests run a real Symfony install this way and check that session
isolation and authorization still hold across interleaved users. They cannot
check *your* services. If you are unsure, start in `request-cycle`: it is the
same speed as php-fpm, which is what you have today.

## Production notes

**Set `APP_ENV=prod` and warm the cache** before serving:

```bash
APP_ENV=prod php bin/console cache:warmup
```

**Static files are served from the document root.** `/robots.txt`, `/build/*`,
uploaded media — phrust serves them directly and never reaches PHP. Verified for
both modes.

**`children` is your concurrency.** Each child serves one request at a time, so
four children means four concurrent PHP requests. Start with the number of cores
and measure; more children cost memory, since each holds a booted kernel.

**`exit()` is safe.** Symfony's Runtime ends every response with one, and in
worker mode it finishes the request and leaves the kernel booted.

## Checking it is actually working

```bash
for i in $(seq 12); do
  curl -s -D - -o /dev/null http://127.0.0.1:8080/ | grep -i x-phrust-boot
done | sort -u | wc -l
```

The answer must equal your `children` count. If it equals 12, the kernel is being
rebuilt per request and you are not in worker mode.

## Troubleshooting

| Symptom | Cause |
|---|---|
| Every response is an empty 200 | The worker script requires `autoload_runtime.php`. Use `autoload.php`. |
| Server refuses to start, "worker mode needs a worker script" | `php.worker` is not set in `phrust.toml`. |
| Config from `.env` vanishes after the first request | The `$_ENV` snapshot is missing from the loop. |
| One user sees another's data | A service holds request state and is not tagged `kernel.reset`. Fall back to `request-cycle` and fix the service. |
| Boot id changes every request | Not in worker mode — check `pool.mode`. |
| "a boot script only works under fork-per-request" | `php.boot` is set. Worker mode boots through the worker script, not a boot script. |

## See also

- [Worker mode](worker-mode.md) — the model itself, and what it asks
- [Configuration](configuration.md) — every option
- [Getting started](getting-started.md) — other frameworks
